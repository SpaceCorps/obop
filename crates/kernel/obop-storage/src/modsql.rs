//! Module-owned SQL, first package (D99, S1): the roles, the grants and the pool that a native
//! module's own SQL runs on.
//!
//! A native module that declares SQL (`NativeModule::declares_sql`) owns the schema `mod_<id>` in
//! the instance's PostgreSQL database. Its statements run on a pool of their own, opened with a
//! login role of their own, and never on the connection that serves obop's records. The roles:
//!
//! - **The login role** of the instance (`OBOP_MODULE_DATABASE_URL` names it). It is made by the
//!   operator, can log in, and has no privilege of its own on any table.
//! - **One NOLOGIN group role per module**, `<login role>__<module id>`. It has USAGE on its own
//!   schema, SELECT, INSERT, UPDATE and DELETE on the tables in it and USAGE, SELECT and UPDATE on
//!   its sequences, and nothing else: no CREATE anywhere, no table outside its schema, no
//!   `SECURITY DEFINER` function of obop's.
//! - The login role is a member of the group of each module, with `INHERIT FALSE, SET TRUE`
//!   (PostgreSQL 16 and later): it holds the privileges of a group only inside a transaction that
//!   ran `SET LOCAL ROLE` to that group, which [`ModuleSql`] does for every statement.
//!
//! The owner role (the one that owns the schema and runs migrations) makes the groups, the
//! schemas and the grants: [`provision`]. The serving process checks, when it starts, that the
//! roles are what this module says they are ([`isolation_problems`]) and refuses to start when a
//! role could read an obop table, create an object, or become another role.
//!
//! Nothing here runs a module's statement with obop's own credentials, and nothing here makes a
//! table: creating tables is a migration step of the module (D99, S2).

use crate::modsession::FoundLocale;
pub use crate::modsession::{DatabaseLocale, SqlSession};
use crate::pgpool::{Class, PErr, PgPool, PgPoolConfig, Pooler, number, tune};
use crate::tls::PgConnector;
use crate::trip::{bigs, text, texts};
pub use postgres::Row;
pub use postgres::types::ToSql;
use postgres::{Client, GenericClient};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Longest identifier PostgreSQL keeps.
const NAMEDATALEN: usize = 63;

/// How many names a problem line lists before it says "and N more".
const LISTED: usize = 8;

/// The statement limit of a backup's read of a module's rows (D99, S3a): one statement counts and
/// digests a whole table. The backup's main transaction waits that long at most between two of its
/// own statements, so its idle limit is raised to cover it.
pub(crate) const SNAPSHOT_STATEMENT_MS: u64 = 3_600_000;

/// The login role, the pool and the time limits of the module SQL of one instance, as an operator
/// sets them (docs/DEPLOY.md, "Module SQL"). A customer's binary gets it as
/// `obop::ModuleSqlConfig`, makes it with [`ModuleSqlConfig::new`] and changes a field after that:
/// it is `#[non_exhaustive]`, so a setting added later does not break the customer's code.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModuleSqlConfig {
    /// `OBOP_MODULE_DATABASE_URL`: the address of the same database, logged in as the module
    /// login role. It carries a password, so [`std::fmt::Debug`] never prints it.
    pub url: String,
    /// `OBOP_MODULE_DB_POOL_SIZE`: connections of the module pool, 1 to 64, default 4.
    pub size: usize,
    /// `OBOP_MODULE_DB_STATEMENT_TIMEOUT_MS`: the time limit of one statement, 100 to
    /// 3,600,000, default 10,000.
    pub statement_timeout_ms: u64,
    /// `OBOP_MODULE_DB_LOCK_TIMEOUT_MS`: how long a statement waits for a lock, 100 to 600,000,
    /// default 2,000.
    pub lock_timeout_ms: u64,
}

impl std::fmt::Debug for ModuleSqlConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleSqlConfig")
            .field("url", &"(not shown)")
            .field("size", &self.size)
            .field("statement_timeout_ms", &self.statement_timeout_ms)
            .field("lock_timeout_ms", &self.lock_timeout_ms)
            .finish()
    }
}

impl ModuleSqlConfig {
    /// The defaults for the database at `url`.
    pub fn new(url: &str) -> Self {
        Self {
            url: url.trim().to_string(),
            size: 4,
            statement_timeout_ms: 10_000,
            lock_timeout_ms: 2_000,
        }
    }

    /// The settings from the process environment: `None` when `OBOP_MODULE_DATABASE_URL` is not
    /// set (an instance whose modules own no SQL needs none), an error that names the variable
    /// when a value is not a number in range.
    pub fn from_env() -> Result<Option<Self>, String> {
        Self::from_lookup(&|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let Some(url) = get("OBOP_MODULE_DATABASE_URL")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
        else {
            return Ok(None);
        };
        let d = Self::new(&url);
        Ok(Some(Self {
            size: number(get, "OBOP_MODULE_DB_POOL_SIZE", d.size as u64, 1, 64)? as usize,
            statement_timeout_ms: number(
                get,
                "OBOP_MODULE_DB_STATEMENT_TIMEOUT_MS",
                d.statement_timeout_ms,
                100,
                3_600_000,
            )?,
            lock_timeout_ms: number(
                get,
                "OBOP_MODULE_DB_LOCK_TIMEOUT_MS",
                d.lock_timeout_ms,
                100,
                600_000,
            )?,
            url,
        }))
    }
}

// ---- names ---------------------------------------------------------------------------------

/// A module id is the namespace of a module: lowercase letters, digits and underscores, starting
/// with a letter, at most 40 characters (the rule of `Build`, and the rule that keeps the names of
/// the schema and the group role inside PostgreSQL's limit). A module that declares SQL may not
/// have two underscores in a row in its id: the group role's name is split on `__`, and the name
/// must tell the login role and the module id apart.
pub fn check_module_id(id: &str) -> Result<(), String> {
    let ok = !id.is_empty()
        && id.len() <= 40
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && !id.contains("__")
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "the module id {id:?} cannot name a schema: use lowercase letters, digits and single underscores, starting with a letter, at most 40 characters"
        ))
    }
}

/// A role name that is safe to put between double quotes: lowercase letters, digits and
/// underscores, starting with a letter, and short enough to leave room for the group names built
/// from it. No `__` and no final `_`, so that the group name `<login>__<module>` has one reading
/// only and two instances on one server never make the same group.
pub fn check_login_role(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() < NAMEDATALEN - 2
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.contains("__")
        && !name.ends_with('_')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "the login role {name:?} is not a name this uses: lowercase letters, digits and single underscores, starting with a letter and not ending in an underscore"
        ))
    }
}

/// The schema of a module: `mod_<id>`.
pub fn schema_of(module_id: &str) -> String {
    format!("mod_{module_id}")
}

/// The NOLOGIN group role of a module: `<login role>__<module id>`. The login role is part of the
/// name so that two instances on one PostgreSQL server (roles belong to the server, not to a
/// database) never share a group.
pub fn group_role_of(login_role: &str, module_id: &str) -> Result<String, String> {
    check_login_role(login_role)?;
    check_module_id(module_id)?;
    let name = format!("{login_role}__{module_id}");
    if name.len() > NAMEDATALEN {
        return Err(format!(
            "the group role of module {module_id} would be {} characters long and PostgreSQL keeps {NAMEDATALEN}: use a shorter login role name",
            name.len()
        ));
    }
    Ok(name)
}

/// What a migration step of a module re-grants its group role when it has run (D99, S2): the
/// same DML as `provision` gave on the schema's tables and sequences, for the objects that the
/// role that ran the step made (the default privileges of `provision` cover only the role that ran
/// `provision`).
pub(crate) fn grants_after_step(schema: &str, group: &str) -> Result<Vec<String>, String> {
    let (s, g) = (q(schema), q(group));
    Ok(vec![
        format!("GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {s} TO {g}"),
        format!("GRANT USAGE, SELECT, UPDATE ON ALL SEQUENCES IN SCHEMA {s} TO {g}"),
    ])
}

/// What a role's name looks like in a message.
fn q(name: &str) -> String {
    format!("\"{name}\"")
}

// ---- the statements the owner role runs -----------------------------------------------------

/// The statements that make the group role of one module, its schema and its grants, in the order
/// they run. Names are checked first, so quoting them is enough. `create_group` is false when the
/// group already exists. Every statement can be run again.
///
/// Tables made later by the role that runs these statements (the owner role, in the migration
/// steps of S2) get the module's grants by `ALTER DEFAULT PRIVILEGES`; the `ALL TABLES` forms
/// cover what exists. TRUNCATE, REFERENCES and TRIGGER are not granted, and CREATE is granted on
/// nothing.
pub fn provision_sql(
    login_role: &str,
    module_id: &str,
    create_group: bool,
) -> Result<Vec<String>, String> {
    let group = group_role_of(login_role, module_id)?;
    let schema = schema_of(module_id);
    let (g, s, l) = (q(&group), q(&schema), q(login_role));
    let mut v = Vec::new();
    if create_group {
        v.push(format!(
            "CREATE ROLE {g} NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS"
        ));
    }
    v.extend([
        format!("CREATE SCHEMA IF NOT EXISTS {s}"),
        format!("REVOKE ALL ON SCHEMA {s} FROM PUBLIC"),
        format!("GRANT USAGE ON SCHEMA {s} TO {g}"),
        format!("GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {s} TO {g}"),
        format!("GRANT USAGE, SELECT, UPDATE ON ALL SEQUENCES IN SCHEMA {s} TO {g}"),
        format!(
            "ALTER DEFAULT PRIVILEGES IN SCHEMA {s} GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO {g}"
        ),
        format!(
            "ALTER DEFAULT PRIVILEGES IN SCHEMA {s} GRANT USAGE, SELECT, UPDATE ON SEQUENCES TO {g}"
        ),
        format!("GRANT {g} TO {l} WITH INHERIT FALSE, SET TRUE"),
    ]);
    Ok(v)
}

/// The same statements as [`provision_sql`], for an operator who runs them by hand: the group is
/// made only when it does not exist yet (PostgreSQL has no `CREATE ROLE IF NOT EXISTS`), so the
/// script can be run again when a module is added. Not the check of the real command: that one
/// also asks the database whether the result is isolated, and this one does not.
pub fn provision_sql_repeatable(login_role: &str, module_id: &str) -> Result<Vec<String>, String> {
    let group = group_role_of(login_role, module_id)?;
    let mut v = provision_sql(login_role, module_id, true)?;
    // Names are checked: letters, digits and underscores only, so single quotes are safe.
    let create = v.remove(0);
    v.insert(
        0,
        format!(
            "DO $do$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{group}') THEN {create}; END IF; END $do$"
        ),
    );
    Ok(v)
}

/// Make the roles, schemas and grants of `modules` for the instance whose database `owner_url`
/// reaches as the owner role, in one transaction, and check the result with
/// [`isolation_problems`] before it is committed. Nothing is changed when anything is refused.
/// Returns one line per module for the operator.
///
/// The login role must exist already and must be a plain login (no superuser, no CREATEROLE, no
/// CREATEDB, no BYPASSRLS, no REPLICATION) that is not the owner role: the operator makes it, with
/// its own password, because obop never handles that password. The owner role needs CREATEROLE (or
/// to be a superuser) to make the groups.
pub fn provision(
    owner_url: &str,
    login_role: &str,
    modules: &[String],
) -> Result<Vec<String>, String> {
    provision_linked(owner_url, login_role, modules, None)
}

/// [`provision`], and with `links` the grants between modules too (D99 Decision 17): for each
/// declared import whose view exists, `USAGE` on the exporter's schema and `SELECT` on the view for
/// the importer's group, and a revoke of whatever a group holds of another module's schema that is
/// not a declared import. The isolation check then lets exactly those imports through. A view that
/// does not exist yet is left for `obop migrate run`, which makes the grant when the exporting
/// module's steps have run. Without `links` nothing between modules is granted or revoked.
pub fn provision_linked(
    owner_url: &str,
    login_role: &str,
    modules: &[String],
    links: Option<&crate::modlink::Links>,
) -> Result<Vec<String>, String> {
    check_login_role(login_role)?;
    if let Some(l) = links {
        let declared = l.problems();
        if !declared.is_empty() {
            return Err(declared.join("; "));
        }
    }
    let mut groups = Vec::new();
    for m in modules {
        groups.push((m.clone(), group_role_of(login_role, m)?));
    }
    let mut client = crate::tls::connect(owner_url)?;
    let mut tx = client.transaction().map_err(|e| e.to_string())?;
    let owner: String = tx
        .query_one("SELECT current_user::text", &[])
        .map_err(|e| e.to_string())?
        .get(0);
    if owner == login_role {
        return Err(format!(
            "the login role of the module pool is the role this ran as ({owner}): the module pool needs a login role of its own, with no right to create or own anything"
        ));
    }
    let exists = |tx: &mut postgres::Transaction<'_>, name: &str| -> Result<bool, String> {
        Ok(tx
            .query_opt("SELECT 1 FROM pg_roles WHERE rolname = $1", &[&name])
            .map_err(|e| e.to_string())?
            .is_some())
    };
    if !exists(&mut tx, login_role)? {
        return Err(format!(
            "the login role {login_role} does not exist: make it first, for example CREATE ROLE {login_role} LOGIN PASSWORD '...' NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS (with a password of your own, which obop never sees), and put its address in OBOP_MODULE_DATABASE_URL"
        ));
    }
    let mut lines = Vec::new();
    for (module, group) in &groups {
        let schema = schema_of(module);
        let group_exists = exists(&mut tx, group)?;
        // A schema that is not the owner's is somebody else's: grants in it would not be ours to
        // make and default privileges would not reach what its owner creates.
        let schema_owner: Option<String> = tx
            .query_opt(
                "SELECT pg_get_userbyid(nspowner)::text FROM pg_namespace WHERE nspname = $1",
                &[&schema],
            )
            .map_err(|e| e.to_string())?
            .map(|r| r.get(0));
        if let Some(o) = &schema_owner
            && *o != owner
        {
            return Err(format!(
                "the schema {schema} exists and belongs to {o}, not to {owner}; run this as the role that owns it"
            ));
        }
        for sql in provision_sql(login_role, module, !group_exists)? {
            tx.batch_execute(&sql)
                .map_err(|e| format!("module {module}: {}: {}", sql_head(&sql), db_text(&e)))?;
        }
        lines.push(format!(
            "module {module}: schema {schema}, group role {group} ({}, {})",
            if group_exists { "kept" } else { "made" },
            if schema_owner.is_some() {
                "schema kept"
            } else {
                "schema made"
            }
        ));
    }
    let plan = match links {
        Some(l) => Some(l.plan(login_role)?),
        None => None,
    };
    if let Some(plan) = &plan {
        let done = crate::modlink::sync(&mut tx, plan, false)
            .map_err(|e| format!("the grants between modules: {e}"))?;
        for g in &done.granted {
            lines.push(format!("link: {g}"));
        }
        for r in &done.revoked {
            lines.push(format!("link: revoked {r}"));
        }
        for w in &done.waiting {
            lines.push(format!(
                "link: {w}; `obop migrate run` grants it once the exporting module's steps have run"
            ));
        }
    }
    // The whole result is checked before anything is kept.
    let mut problems = Vec::new();
    let allowed: Vec<(String, String)> = groups
        .iter()
        .map(|(m, g)| (g.clone(), schema_of(m)))
        .collect();
    problems.extend(isolation_problems(&mut tx, login_role, &allowed, true)?);
    for (g, _) in &allowed {
        let imports = plan
            .as_ref()
            .map(|p| p.allowed_imports(g))
            .unwrap_or_default();
        let reads = plan
            .as_ref()
            .map(|p| p.allowed_reads(g))
            .unwrap_or_default();
        problems.extend(isolation_problems_reads(
            &mut tx, g, &allowed, false, &imports, &reads,
        )?);
    }
    if !problems.is_empty() {
        return Err(format!(
            "nothing was changed, because the roles would not be isolated: {}",
            problems.join("; ")
        ));
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(lines)
}

fn sql_head(sql: &str) -> String {
    sql.split_whitespace().take(3).collect::<Vec<_>>().join(" ")
}

/// The server's own words for an error: the code and the message, never the driver's bare
/// "db error".
pub(crate) fn db_text(e: &postgres::Error) -> String {
    match e.as_db_error() {
        Some(d) => format!("{} (SQLSTATE {})", d.message(), d.code().code()),
        None => e.to_string(),
    }
}

// ---- the check that the roles are isolated --------------------------------------------------

/// What would let a module's role reach more than its own schema, as one line per problem; empty
/// when the role is as D99 says. `role` is the login role (`login` true) or the group role of one
/// module; `modules` pairs every group role of the instance with its schema. The checks are made
/// with the server's own functions, so they count what a role inherits and what is granted to
/// PUBLIC:
///
/// - the role is a superuser, may create roles or databases, bypasses row security or replicates;
/// - the login role cannot log in, or a group role can;
/// - the role may CREATE in the database or in any schema (so it cannot make a table, a type, or a
///   `SECURITY DEFINER` function anywhere), its own schema included;
/// - the role has a privilege on a table, view or sequence outside its own schema, in `public`
///   above all, where obop's records live; for the login role no schema counts as its own;
/// - the role may execute a `SECURITY DEFINER` function outside its own schema (obop's own history
///   functions are such, and have EXECUTE revoked from PUBLIC);
/// - the role is a member of a role other than the groups of the modules (a login role may be a
///   member of the groups; a group is a member of none), which `SET ROLE` could become.
pub fn isolation_problems(
    c: &mut impl GenericClient,
    role: &str,
    modules: &[(String, String)],
    login: bool,
) -> Result<Vec<String>, String> {
    isolation_problems_with(c, role, modules, login, &[])
}

/// [`isolation_problems`] with the views the role may read of other modules' schemas (D99
/// Decision 17), as `schema.view`. A privilege on one of them is no finding when the object is a
/// view and the privilege is `SELECT` and nothing more: no `INSERT`, `UPDATE`, `DELETE`,
/// `TRUNCATE`, `REFERENCES` or `TRIGGER`, on the view or on any column of it. Every other privilege
/// outside the role's own schema is a finding, a table of the same module included.
pub fn isolation_problems_with(
    c: &mut impl GenericClient,
    role: &str,
    modules: &[(String, String)],
    login: bool,
    imports: &[String],
) -> Result<Vec<String>, String> {
    isolation_problems_reads(c, role, modules, login, imports, &[])
}

/// [`isolation_problems_with`] and the typed tables of the module's own models that the role may
/// read (D99 Decision 18). A privilege on such a table is no finding when it is `SELECT` of the
/// declared columns and nothing more: the table is the one that obop's view of the model reads
/// through, the role holds no right on the table as a whole, no `INSERT`, `UPDATE`, `REFERENCES`
/// on any column, and no `SELECT` on a column that was not declared. A column more is a finding
/// that names the table.
pub fn isolation_problems_reads(
    c: &mut impl GenericClient,
    role: &str,
    modules: &[(String, String)],
    login: bool,
    imports: &[String],
    reads: &[crate::modread::ReadAllow],
) -> Result<Vec<String>, String> {
    let read_tables = crate::modread::allowed_tables(c, role, reads)?;
    let mut out = Vec::new();
    let sql_err = |e: postgres::Error| db_text(&e);
    let Some(r) = c
        .query_typed_opt(
            "SELECT rolcanlogin, rolsuper, rolcreaterole, rolcreatedb, rolbypassrls, rolreplication \
             FROM pg_roles WHERE rolname = $1::text",
            &[text(&role)],
        )
        .map_err(sql_err)?
    else {
        return Ok(vec![format!("the role {role} does not exist")]);
    };
    let flag = |i: usize| -> bool { r.get(i) };
    for (i, what) in [
        (1, "is a superuser"),
        (2, "may create roles"),
        (3, "may create databases"),
        (4, "bypasses row security"),
        (5, "may start replication"),
    ] {
        if flag(i) {
            out.push(format!("the role {role} {what}"));
        }
    }
    match (login, flag(0)) {
        (true, false) => out.push(format!("the login role {role} cannot log in")),
        (false, true) => out.push(format!(
            "the group role {role} can log in; a module's group has NOLOGIN"
        )),
        _ => {}
    }
    let own: Vec<String> = if login {
        Vec::new()
    } else {
        modules
            .iter()
            .filter(|(g, _)| g == role)
            .map(|(_, s)| s.clone())
            .collect()
    };
    let list = |names: Vec<String>| -> String {
        let n = names.len();
        let mut shown: Vec<String> = names.into_iter().take(LISTED).collect();
        if n > LISTED {
            shown.push(format!("and {} more", n - LISTED));
        }
        shown.join(", ")
    };

    let db_create: bool = c
        .query_typed_one(
            "SELECT has_database_privilege($1::text, current_database()::text, 'CREATE')",
            &[text(&role)],
        )
        .map_err(sql_err)?
        .get(0);
    if db_create {
        out.push(format!(
            "the role {role} may create schemas in the database"
        ));
    }
    let schemas: Vec<String> = c
        .query_typed(
            "SELECT nspname::text FROM pg_namespace \
             WHERE has_schema_privilege($1::text, oid, 'CREATE') \
               AND nspname !~ '^pg_(toast|temp)' ORDER BY 1",
            &[text(&role)],
        )
        .map_err(sql_err)?
        .iter()
        .map(|r| r.get(0))
        .collect();
    if !schemas.is_empty() {
        out.push(format!(
            "the role {role} may create objects in the schema(s) {}",
            list(schemas)
        ));
    }
    let tables_sql = crate::modread::with_maintain(
        c,
        "SELECT n.nspname::text || '.' || c.relname::text \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname NOT IN ('pg_catalog', 'information_schema') \
               AND n.nspname !~ '^pg_(toast|temp)' AND n.nspname::text <> ALL ($2::text[]) \
               AND ((c.relkind IN ('r', 'p', 'v', 'm', 'f') AND (has_table_privilege($1::text, c.oid, \
                      'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER{M}') \
                      OR has_any_column_privilege($1::text, c.oid, 'SELECT, INSERT, UPDATE, REFERENCES'))) \
                 OR (c.relkind = 'S' AND has_sequence_privilege($1::text, c.oid, 'USAGE, SELECT, UPDATE'))) \
               AND NOT (c.relkind = 'v' AND n.nspname::text || '.' || c.relname::text = ANY ($3::text[]) \
                        AND NOT has_table_privilege($1::text, c.oid, 'INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER{M}') \
                        AND NOT has_any_column_privilege($1::text, c.oid, 'INSERT, UPDATE, REFERENCES')) \
               AND c.oid::bigint <> ALL ($4::bigint[]) \
             ORDER BY 1",
    )?;
    let tables: Vec<String> = c
        .query_typed(
            &tables_sql,
            &[
                text(&role),
                texts(&own),
                texts(&imports),
                bigs(&read_tables),
            ],
        )
        .map_err(sql_err)?
        .iter()
        .map(|r| r.get(0))
        .collect();
    if !tables.is_empty() {
        // A right that reaches the role through PUBLIC, default privileges or a role it is a
        // member of is not one that a `REVOKE` from the role takes away: say where to look.
        let through_public: Vec<String> = c
            .query_typed(
                "SELECT n.nspname::text || '.' || c.relname::text \
                   FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                  WHERE n.nspname::text || '.' || c.relname::text = ANY ($1::text[]) \
                    AND (EXISTS (SELECT 1 FROM aclexplode(coalesce(c.relacl, acldefault('r', c.relowner))) a \
                                  WHERE a.grantee = 0) \
                         OR EXISTS (SELECT 1 FROM pg_attribute att, aclexplode(att.attacl) a \
                                     WHERE att.attrelid = c.oid AND att.attacl IS NOT NULL AND a.grantee = 0)) \
                  ORDER BY 1",
                &[texts(&tables)],
            )
            .map_err(sql_err)?
            .iter()
            .map(|r| r.get(0))
            .collect();
        let hint = if through_public.is_empty() {
            "; if the role holds nothing in its own name, the right comes from default privileges (ALTER DEFAULT PRIVILEGES) or from a role it is a member of: look with `\\dp` and `\\ddp` in psql".to_string()
        } else {
            format!(
                "; PUBLIC holds a right on {}, and the role has it through PUBLIC, which a REVOKE from the role does not remove: look with `\\dp` and `\\ddp` in psql, and run REVOKE ALL ON TABLE <table> FROM PUBLIC",
                list(through_public)
            )
        };
        out.push(format!(
            "the role {role} has privileges on {}, outside its own schema{hint}",
            list(tables)
        ));
    }
    let definers: Vec<String> = c
        .query_typed(
            "SELECT n.nspname::text || '.' || p.proname::text \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE p.prosecdef AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
               AND n.nspname::text <> ALL ($2::text[]) AND has_function_privilege($1::text, p.oid, 'EXECUTE') \
             ORDER BY 1",
            &[text(&role), texts(&own)],
        )
        .map_err(sql_err)?
        .iter()
        .map(|r| r.get(0))
        .collect();
    if !definers.is_empty() {
        out.push(format!(
            "the role {role} may run the SECURITY DEFINER function(s) {}",
            list(definers)
        ));
    }
    let may_be: BTreeSet<String> = if login {
        modules.iter().map(|(g, _)| g.clone()).collect()
    } else {
        BTreeSet::new()
    };
    let member_of: Vec<String> = c
        .query_typed(
            "SELECT r.rolname::text FROM pg_auth_members m \
             JOIN pg_roles r ON r.oid = m.roleid JOIN pg_roles u ON u.oid = m.member \
             WHERE u.rolname = $1::text ORDER BY 1",
            &[text(&role)],
        )
        .map_err(sql_err)?
        .iter()
        .map(|r| r.get(0))
        .filter(|n: &String| !may_be.contains(n))
        .collect();
    if !member_of.is_empty() {
        out.push(format!(
            "the role {role} is a member of {}, which it could become with SET ROLE (the group of a module taken out of the build is removed as docs/DEPLOY.md, \"Taking a module out\", says)",
            list(member_of)
        ));
    }
    Ok(out)
}

// ---- the pool -------------------------------------------------------------------------------

struct Inner {
    pool: PgPool,
    login_role: String,
    cfg: ModuleSqlConfig,
}

/// The pool of module SQL: its own connections, logged in as the module login role.
#[derive(Clone)]
pub struct ModuleSqlPool {
    inner: Arc<Inner>,
    modules: Vec<(String, String)>,
    /// The `SET LOCAL` statements of each module's session, in the order of `modules`.
    sessions: Vec<Arc<str>>,
}

impl std::fmt::Debug for ModuleSqlPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleSqlPool")
            .field("login_role", &self.inner.login_role)
            .field("config", &self.inner.cfg)
            .field("modules", &self.modules)
            .finish()
    }
}

impl ModuleSqlPool {
    /// Open the pool and check, before anything uses it, that it is what D99 says: each module's
    /// group exists and the login may become it, each schema exists and its group may use it, and
    /// [`isolation_problems`] finds nothing for the login role or any group. That check is also
    /// what proves the login is not the role the records are served with, nor the owner role (each
    /// of them reaches obop's tables or may create objects), and that the address is of the same
    /// database the owner role made the schemas in (the schemas are there). A refusal names what
    /// to fix and never the address. Every module runs under the default [`SqlSession`].
    pub fn open(cfg: &ModuleSqlConfig, modules: &[String]) -> Result<Self, String> {
        let modules: Vec<(String, SqlSession)> = modules
            .iter()
            .map(|m| (m.clone(), SqlSession::new()))
            .collect();
        Self::open_with(cfg, &modules)
    }

    /// [`open`](Self::open) with what each module declared its SQL runs under (D99 Decision 5).
    /// Besides the roles, the pool is refused, with the module's name, when the server does not
    /// know the module's time zone or refuses a setting, and when the database was not created
    /// with the locale the module declared.
    pub fn open_with(
        cfg: &ModuleSqlConfig,
        modules: &[(String, SqlSession)],
    ) -> Result<Self, String> {
        Self::open_linked(cfg, modules, &crate::modlink::Links::default())
    }

    /// [`open_with`](Self::open_with) with what the modules declare they export and import
    /// (D99 Decision 17). Besides everything `open_with` refuses, the pool is refused when a
    /// declaration does not hold together, when a declared export is missing or is not a plain
    /// view of its own schema, when a declared import is missing or not granted to the importer's
    /// group, and when a group holds more of another module's schema than its declared imports
    /// (`SELECT` on the exact view, nothing else).
    ///
    /// The login may also be a member of the group of a module of the build that is off
    /// ([`Links::off`](crate::modlink::Links::off), D98 C3); that group is checked as every
    /// group is and gets no handle. The exports of the modules of
    /// [`Links::pending`](crate::modlink::Links::pending) may wait for their step
    /// ([`check_waiting`](crate::modlink::check_waiting)).
    pub fn open_linked(
        cfg: &ModuleSqlConfig,
        modules: &[(String, SqlSession)],
        links: &crate::modlink::Links,
    ) -> Result<Self, String> {
        let declared = links.problems();
        if !declared.is_empty() {
            return Err(declared.join("; "));
        }
        let mut sessions: Vec<Arc<str>> = Vec::new();
        for (m, session) in modules {
            let text = session
                .statements(true)
                .map_err(|e| format!("module {m}: {e}"))?;
            sessions.push(text.into());
        }
        let connector = PgConnector::new(&cfg.url)
            .map_err(|e| format!("OBOP_MODULE_DATABASE_URL: {}", scrub(&e, &cfg.url)))?;
        // The address of a pool that goes through a pooler in transaction mode is as good as a
        // direct one: no setting outlives a transaction here (see `run`). A temporary table or
        // function that a module's statement makes does outlive it, on that server connection:
        // PUBLIC holds TEMP and D99 does not revoke it (D99 Decision 5).
        let pcfg = Arc::new(PgPoolConfig {
            size: cfg.size,
            max_long: (cfg.size / 2).max(1),
            pooler: Pooler::Transaction,
            batch_ms: Some(cfg.statement_timeout_ms),
            ..PgPoolConfig::default()
        });
        let pool = PgPool::new("module", connector.clone(), cfg.size, &pcfg);
        // The first connection decides everything: who the login is, and what its groups reach.
        let mut c: Client = tune(connector, "obop-module", &pcfg)
            .connect()
            .map_err(|e| format!("OBOP_MODULE_DATABASE_URL: {}", scrub(&e, &cfg.url)))?;
        let login: String = c
            .query_typed_one("SELECT current_user::text", &[])
            .map_err(|e| db_text(&e))?
            .get(0);
        let mut pairs: Vec<(String, String)> = Vec::new();
        for (m, _) in modules {
            pairs.push((group_role_of(&login, m)?, schema_of(m)));
        }
        let plan = links.plan(&login)?;
        // The groups of the modules of the build that are off (D98 C3): `obop modules sql
        // provision` made them, so that the module can be switched on, and a module switched off
        // keeps its group. The login may be a member of such a group, and the group is checked as
        // every other group is (its own schema only, member of nothing); it gets no handle. A
        // group of a module that is not in the build at all stays a refusal (item 2 of the module
        // SQL lifecycle).
        let mut off_pairs: Vec<(String, String)> = Vec::new();
        for m in links.off() {
            let schema = schema_of(m);
            if pairs.iter().any(|(_, s)| *s == schema) {
                continue;
            }
            let group = group_role_of(&login, m)?;
            let there = c
                .query_typed_opt(
                    "SELECT 1 FROM pg_roles WHERE rolname = $1::text",
                    &[text(&group)],
                )
                .map_err(|e| db_text(&e))?
                .is_some();
            if there {
                off_pairs.push((group, schema));
            }
        }
        let known: Vec<(String, String)> = pairs.iter().chain(&off_pairs).cloned().collect();
        let mut problems = isolation_problems(&mut c, &login, &known, true)?;
        for (g, _) in &pairs {
            problems.extend(isolation_problems_reads(
                &mut c,
                g,
                &known,
                false,
                &plan.allowed_imports(g),
                &plan.allowed_reads(g),
            )?);
        }
        for (g, _) in &off_pairs {
            problems.extend(isolation_problems(&mut c, g, &known, false)?);
        }
        let mut unmet = Vec::new();
        for (((m, session), (g, s)), settings) in modules.iter().zip(&pairs).zip(&sessions) {
            let usage: Option<bool> = c
                .query_typed_one(
                    "SELECT CASE WHEN EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = $2::text) \
                                  AND EXISTS (SELECT 1 FROM pg_roles WHERE rolname = $1::text) \
                            THEN has_schema_privilege($1::text, $2::text, 'USAGE') END",
                    &[text(g), text(s)],
                )
                .map_err(|e| db_text(&e))?
                .get(0);
            if usage != Some(true) {
                problems.push(format!(
                    "module {m}: the group role {g} or the schema {s} is missing or not granted"
                ));
                continue;
            }
            // The login must be able to become the group, and only the group's own schema may be
            // reached once it has: this is the statement every call of the module begins with.
            c.batch_execute(&format!("BEGIN; SET LOCAL ROLE {}; ROLLBACK", q(g)))
                .map_err(|e| {
                    let _ = c.batch_execute("ROLLBACK");
                    format!(
                        "module {m}: the login role {login} cannot become {g}: {}",
                        db_text(&e)
                    )
                })?;
            unmet.extend(session_problems(&mut c, m, g, session, settings)?);
        }
        if problems.is_empty() {
            // Only when the roles are sound: a view is looked for with a role that may look.
            // A module whose steps have not all run (a backup before `obop migrate run`) may
            // still wait for the step that makes its export (D99, 2026-12-07, item 3).
            problems.extend(crate::modlink::check_waiting(
                &mut c,
                &plan,
                links.pending(),
            )?);
        }
        if !problems.is_empty() {
            return Err(format!(
                "the module roles are not as module SQL needs them ({}); the operator runs `obop modules sql provision` with the owner role, or fixes the roles by hand (docs/DEPLOY.md, \"Module SQL\")",
                problems.join("; ")
            ));
        }
        if !unmet.is_empty() {
            return Err(unmet.join("; "));
        }
        Ok(Self {
            inner: Arc::new(Inner {
                pool,
                login_role: login,
                cfg: cfg.clone(),
            }),
            modules: pairs,
            sessions,
        })
    }

    /// A module's group role, its schema and its session statements, for an erase (D99 Decision
    /// 16), which runs the tables of several modules in one transaction.
    pub(crate) fn erase_session(&self, module_id: &str) -> Option<(String, String, Arc<str>)> {
        let i = self
            .modules
            .iter()
            .position(|(_, s)| *s == schema_of(module_id))?;
        let (group, schema) = self.modules[i].clone();
        Some((group, schema, self.sessions[i].clone()))
    }

    pub(crate) fn lock_timeout_ms(&self) -> u64 {
        self.inner.cfg.lock_timeout_ms
    }

    /// One transaction on the pool that `f` commits or not, with the batch class's time limit
    /// (the caller sets its own `SET LOCAL statement_timeout`).
    pub(crate) fn run_batch<T>(
        &self,
        f: impl FnOnce(&mut Client) -> crate::pgpool::PR<(T, bool)>,
    ) -> Result<T, String> {
        self.inner.pool.tx_decide(Class::Batch, false, f)
    }

    /// The login role the pool is connected as.
    pub fn login_role(&self) -> &str {
        &self.inner.login_role
    }

    /// The handle of one module that was named when the pool was opened.
    pub fn handle(&self, module_id: &str) -> Option<ModuleSql> {
        let i = self
            .modules
            .iter()
            .position(|(_, s)| *s == schema_of(module_id))?;
        let (group, schema) = self.modules[i].clone();
        Some(ModuleSql {
            pool: self.inner.clone(),
            group,
            schema,
            settings: self.sessions[i].clone(),
        })
    }
}

/// Whether the server lists `zone` in `pg_timezone_names`. PostgreSQL takes a text it does not
/// know as a zone for a POSIX rule when it can read it as one ("XYZ3", "UTC+2"), and says nothing,
/// so the name is looked up before anything runs under it: when the pool is opened, and before a
/// module's migration steps. The view reads every zone file, so the default is not asked about.
pub(crate) fn time_zone_listed(c: &mut Client, zone: &str) -> Result<bool, postgres::Error> {
    if zone == "UTC" {
        return Ok(true);
    }
    Ok(c.query_typed_one(
        "SELECT EXISTS (SELECT 1 FROM pg_timezone_names WHERE lower(name) = lower($1::text))",
        &[text(&zone)],
    )?
    .get(0))
}

/// The line to say when the database was created with another locale than the module declares,
/// and nothing when it did, or the module declares none. Asked when the pool is opened and before
/// a module's migration steps: a step builds indexes and keeps text, and that is ordered by the
/// locale of the database it is built in.
pub(crate) fn locale_problem(
    c: &mut Client,
    module: &str,
    session: &SqlSession,
) -> Result<Option<String>, postgres::Error> {
    let Some(wanted) = session.locale() else {
        return Ok(None);
    };
    let r = c.query_typed_one(
        "SELECT datlocprovider::text, datlocale::text, datcollate::text, datctype::text,                     daticurules::text, pg_encoding_to_char(encoding)::text              FROM pg_database WHERE datname = current_database()",
        &[],
    )?;
    let found = FoundLocale {
        provider: r.get(0),
        locale: r.get(1),
        collate: r.get(2),
        ctype: r.get(3),
        rules: r.get(4),
        encoding: r.get(5),
    };
    Ok((!wanted.is(&found)).then(|| format!(
        "module {module}: declares a database of the locale ({wanted}), and this database was created with ({found}). The locale of a database cannot be changed: make a database with the declared locale and move the instance into it (docs/DEPLOY.md, \"Module SQL\")"
    )))
}

/// What of one module's declared session this server and database do not meet, one line each.
pub(crate) fn session_problems(
    c: &mut Client,
    module: &str,
    group: &str,
    session: &SqlSession,
    settings: &str,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let zone = session.zone();
    if !time_zone_listed(c, zone).map_err(|e| db_text(&e))? {
        out.push(format!(
            "module {module}: declares the time zone {zone:?}, which this database server does not list in pg_timezone_names"
        ));
    } else {
        // As every call of the module will, so that a refusal stops the start and not a request.
        let tried = c.batch_execute(&format!(
            "BEGIN; SET LOCAL ROLE {}; {settings}; ROLLBACK",
            q(group)
        ));
        if let Err(e) = tried {
            let _ = c.batch_execute("ROLLBACK");
            out.push(format!(
                "module {module}: the database server refuses its session settings: {}",
                db_text(&e)
            ));
        }
    }
    out.extend(locale_problem(c, module, session).map_err(|e| db_text(&e))?);
    Ok(out)
}

/// What a message may say about a failure to connect: the driver's text with the address taken out
/// of it, in case the driver quoted it.
fn scrub(text: &str, url: &str) -> String {
    let mut t = text.replace(url, "(address)");
    if let Some((_, rest)) = url.split_once("://")
        && let Some((userinfo, _)) = rest.split_once('@')
        && !userinfo.is_empty()
    {
        t = t.replace(userinfo, "(login)");
    }
    t
}

/// A native module's way to its own SQL: the pool of the instance, narrowed to the module's group
/// role and schema. Every call is one transaction that begins with `SET LOCAL ROLE` to the group,
/// a `search_path` of the module's schema alone, so an unqualified name means the module's own
/// table and nothing of obop's can be reached by accident, and the module's [`SqlSession`]. The
/// statement is a `&'static str` with bound parameters (`$1`, `$2`): a value is never put into
/// the text, and SQL built at run time does not compile.
///
/// The module's code is trusted, as every native module is (D98): this narrows what a bug or an
/// injection in a statement can reach, and gives the credentials and the connections their own
/// budget; it is not a sandbox against the module itself.
#[derive(Clone)]
pub struct ModuleSql {
    pool: Arc<Inner>,
    group: String,
    schema: String,
    settings: Arc<str>,
}

impl std::fmt::Debug for ModuleSql {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleSql")
            .field("schema", &self.schema)
            .field("group_role", &self.group)
            .finish()
    }
}

impl ModuleSql {
    /// The module's schema, `mod_<id>`.
    pub fn schema(&self) -> &str {
        &self.schema
    }

    /// The module's group role.
    pub fn role(&self) -> &str {
        &self.group
    }

    /// Run one statement that changes rows and say how many it changed. It keeps the rule of the
    /// request guard (D74) as a change of a record does: in a request that has already hit a
    /// storage fault it is refused with that fault and sends nothing, and a change that commits
    /// is reported to the request (so the answer can say `applied`).
    pub fn execute(
        &self,
        sql: &'static str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<u64, String> {
        crate::fault::before_write()?;
        let n = self.run(|c| Ok((c.execute(sql, params)?, true)))?;
        if n > 0 {
            crate::fault::wrote();
        }
        Ok(n)
    }

    /// Run one statement and return its rows. Changes it makes are committed. The request guard
    /// does not see this call as a change, because a statement cannot tell here whether it is
    /// `INSERT ... RETURNING` or a plain read: a module changes rows with [`ModuleSql::execute`]
    /// when it can (D99 says what is not built).
    pub fn query(
        &self,
        sql: &'static str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>, String> {
        self.run(|c| Ok((c.query(sql, params)?, true)))
    }

    /// One read-only transaction at the instant of an exported snapshot (`pg_export_snapshot()` of
    /// the backup's main connection), as the module's group role (D99, S3a). The module's rows are
    /// read here for a backup: the group already has `SELECT` on them and nothing of obop's does.
    /// The statement limit is [`SNAPSHOT_STATEMENT_MS`], because a backup reads a whole table, and a transaction idle
    /// for ten minutes is ended.
    pub(crate) fn snapshot_read<T>(
        &self,
        snapshot: &str,
        f: impl FnOnce(&mut postgres::Transaction<'_>) -> crate::pgpool::PR<T>,
    ) -> Result<T, String> {
        // The name comes from the server; refuse anything that is not the shape of one rather than
        // put it into a statement.
        if snapshot.is_empty()
            || snapshot.len() > 64
            || !snapshot.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
        {
            return Err("the snapshot name is not one the server gives".into());
        }
        let prelude = format!(
            "SET LOCAL ROLE {}; SET LOCAL search_path = {}, pg_temp; SET LOCAL statement_timeout = {};              SET LOCAL idle_in_transaction_session_timeout = 600000; SET LOCAL lock_timeout = {}",
            q(&self.group),
            q(&self.schema),
            SNAPSHOT_STATEMENT_MS,
            self.pool.cfg.lock_timeout_ms
        );
        self.pool.pool.snapshot(Class::Batch, |tx| {
            // The first statement after BEGIN: it names the instant this transaction reads at.
            tx.batch_execute(&format!("SET TRANSACTION SNAPSHOT '{snapshot}'"))?;
            tx.batch_execute(&prelude)?;
            f(tx)
        })
    }

    /// The transaction every call is. The role, the search path, the two time limits and the
    /// module's session settings are `SET LOCAL`, so they end with it and a pooler that moves a
    /// client between server connections cannot carry them to another caller. Every call sets
    /// them, so they hold on a connection that was opened again and after a call that changed a
    /// setting of its session. A temporary object that the statement makes is not undone here: it
    /// stays on the server connection (D99 Decision 5).
    fn run<T>(
        &self,
        f: impl FnOnce(&mut Client) -> Result<(T, bool), postgres::Error>,
    ) -> Result<T, String> {
        let prelude = format!(
            "SET LOCAL ROLE {}; SET LOCAL search_path = {}, pg_temp; SET LOCAL lock_timeout = {}; {}",
            q(&self.group),
            q(&self.schema),
            self.pool.cfg.lock_timeout_ms,
            self.settings
        );
        self.pool.pool.tx_decide(Class::Batch, false, |c| {
            c.batch_execute(&prelude).map_err(PErr::Pg)?;
            f(c).map_err(PErr::Pg)
        })
    }
}
