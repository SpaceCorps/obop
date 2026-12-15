//! A module's SQL reads the typed tables of its own models (D99 Decision 18, S5).
//!
//! A native module that owns SQL may declare, per model it owns, that its SQL reads that model's
//! typed table (D104) and which columns ([`SqlRead`], `NativeModule::sql_reads`). Nothing else of
//! obop's is ever readable by a module role.
//!
//! **What obop makes.** For each declared read, when the model is on the typed layout:
//! 1. `SELECT (c1, c2, ...)` on the declared columns of the typed table to the module's group role,
//!    and no other right on it: not a column more, not `INSERT`, `UPDATE`, `DELETE`, `TRUNCATE`,
//!    `REFERENCES` or `TRIGGER`.
//! 2. A view `_own_<model>` in the module's own schema, with exactly the declared columns, made
//!    `WITH (security_invoker = true)` and owned by the owner role, and `SELECT` on it for the
//!    group. It is the stable name: a step and a statement of the module write
//!    `{schema}._own_<model>` (or `_own_<model>`, the search path being the module's schema) and
//!    never the name of obop's table, which lives in whatever schema the store uses. Because the
//!    view runs with the caller's rights, the column grants of 1 still decide what is read; the
//!    view adds that no statement of the module can even name a column that was not declared.
//!
//! 3. Three rules on the view, for `INSERT`, `UPDATE` and `DELETE`, each `DO INSTEAD` an error
//!    ([`GUARD_RULES`], [`RULE_MESSAGE`]), and no write right on the view for the owner role and
//!    PUBLIC. The view is a simple view, which PostgreSQL lets a write go through to the typed
//!    table, and the owner role (the role that runs a step) owns that table. For an owner role
//!    that is not a superuser the missing right stops a write (`42501`). A superuser holds every
//!    right, so the rules stop it: a write to the view, or to a view over it, fails with the
//!    message of the rule, whatever the role. A rule belongs to the view: it goes when the view
//!    goes, it is made with the view, and it is no object of its own that can go stale (as an
//!    `INSTEAD OF` trigger and its function can). A read plans as before. What a superuser can
//!    still do on purpose: `DROP RULE`, or `SET session_replication_role = replica`, which
//!    switches rules off for the session. The lint refuses both in a step (and in a function
//!    body), and the owner role is trusted code (Decision 11).
//!
//! **What is checked, and where.** The declaration without a database ([`SqlRead::problems`], and in
//! `obop-registry` the check against the module's models); the catalogue ([`check_reads`], asked at
//! start and at the end of `obop migrate run`); and the isolation check of D99 Decision 4, which
//! lets exactly the declared columns of the table that obop's view reads through
//! ([`ReadAllow`]), and nothing else outside the module's schema.
//!
//! **What is not applied.** Row rules, field groups and masking (D40, D58, D79) are applied by the
//! command layer, not by SQL: the module sees every row of the columns it was given.

use crate::modsql::db_text;
use crate::trip::{big, text};
use postgres::GenericClient;

/// The prefix of the views obop makes in a module's schema for its reads.
pub const OWN_PREFIX: &str = "_own_";

/// The comment obop puts on a view it made, so that it is told from a module's own relation of
/// the same name: a relation without it is never changed or dropped.
pub const MARKER: &str = "obop: read view of the model ";

/// The rules obop makes on a read view: the name, the event and the code of the event in
/// `pg_rewrite.ev_type`. Each is `DO INSTEAD SELECT (RULE_MESSAGE::text)::integer`, with no
/// condition: the cast of a text that is not a number is an error with the text in it, and no
/// function of obop's is needed (a `NOTHING` rule would let a write pass without a word).
pub const GUARD_RULES: [(&str, &str, &str); 3] = [
    ("obop_own_no_insert", "INSERT", "3"),
    ("obop_own_no_update", "UPDATE", "2"),
    ("obop_own_no_delete", "DELETE", "4"),
];

/// The text of the error that a write to a read view raises (it is the text of the rule's action,
/// and the start checks for it).
pub const RULE_MESSAGE: &str = "obop: the read view of a typed model is read only: write the model with its commands, and keep what the module writes itself in a table of the module";

/// The longest identifier PostgreSQL keeps.
const NAMEDATALEN: usize = 63;

/// A read a module declares: the typed table of one of its own models, and the columns. Made with
/// [`SqlRead::new`] (and [`SqlRead::with_personal`]); the fields are private so that the type can
/// grow without a bump of the native API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SqlRead {
    model: &'static str,
    columns: &'static [&'static str],
    personal: &'static [&'static str],
}

impl SqlRead {
    /// The module's SQL reads `columns` of the typed table of its own model `model`. A column is
    /// `id` or the name of a stored field. A field that is secret, unclassified, hidden or computed
    /// is refused, whatever the list (the registry has no sealed kind of field, so an opaque value
    /// in a field of another class is not told from any other: class such a field secret); a field
    /// of personal or sensitive data, or one with a permission group of its own, must be named in
    /// [`SqlRead::with_personal`] and not here. `id` has no class and may stand in either list.
    pub const fn new(model: &'static str, columns: &'static [&'static str]) -> Self {
        Self {
            model,
            columns,
            personal: &[],
        }
    }

    /// The columns that the module reads and that the command layer restricts: a field with
    /// `personal_data` set, or of the class `confidential_hr`, `special_category` or `financial`,
    /// or with a permission group other than the model's read group. (The name says "personal":
    /// it is kept so that the surface of the native API is as it was; the second kind is the same
    /// acknowledgement.) SQL applies no row rule, field group or masking, so the module sees these
    /// values of every row: naming them here, apart from the others, is the acknowledgement of
    /// it. A module whose key is a personal identifier names `id` here too.
    pub const fn with_personal(mut self, personal: &'static [&'static str]) -> Self {
        self.personal = personal;
        self
    }

    pub const fn model(&self) -> &'static str {
        self.model
    }

    /// The columns not marked personal.
    pub const fn columns(&self) -> &'static [&'static str] {
        self.columns
    }

    /// The columns acknowledged as personal or sensitive.
    pub const fn personal(&self) -> &'static [&'static str] {
        self.personal
    }

    /// Every declared column, the plain ones first, in the order written.
    pub fn all_columns(&self) -> Vec<&'static str> {
        self.columns
            .iter()
            .chain(self.personal.iter())
            .copied()
            .collect()
    }

    /// The view's name in the module's schema: `_own_<model>`.
    pub fn view(&self) -> String {
        view_name(self.model)
    }

    /// What is wrong with the declaration, without a database. One line each.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let what = format!("the read of the model {:?}", self.model);
        if !plain(self.model) {
            out.push(format!(
                "{what}: not a plain model name (lowercase letters, digits and underscores, starting with a letter)"
            ));
        } else if view_name(self.model).len() > NAMEDATALEN {
            out.push(format!(
                "{what}: the model's name is too long to read in SQL: the view {OWN_PREFIX}<model> must fit {NAMEDATALEN} bytes, so the name has at most {} bytes",
                NAMEDATALEN - OWN_PREFIX.len()
            ));
        }
        let all = self.all_columns();
        if all.is_empty() {
            out.push(format!(
                "{what}: names no column; a read names each column it needs (there is no wildcard)"
            ));
        }
        for (i, c) in all.iter().enumerate() {
            if !plain(c) || c.len() > NAMEDATALEN {
                out.push(format!("{what}: the column {c:?} is not a plain name"));
            } else if *c == "obop_seq" {
                out.push(format!(
                    "{what}: obop_seq is obop's own column and is not readable"
                ));
            } else if all[..i].contains(c) {
                out.push(format!("{what}: the column {c:?} is named twice"));
            }
        }
        out
    }
}

fn plain(name: &str) -> bool {
    !name.is_empty()
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// `_own_<model>`.
pub fn view_name(model: &str) -> String {
    format!("{OWN_PREFIX}{model}")
}

/// One read of a module in the plan: the model, the view that names it and the columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadPlan {
    pub model: String,
    pub view: String,
    pub columns: Vec<String>,
}

impl ReadPlan {
    pub fn of(r: &SqlRead) -> Self {
        Self {
            model: r.model().to_string(),
            view: r.view(),
            columns: r.all_columns().iter().map(|c| c.to_string()).collect(),
        }
    }
}

/// What the isolation check lets a group hold outside its own schema for one read: `SELECT` on
/// `columns` of the table that the view `view_schema.view` reads through, which is named `model`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadAllow {
    pub view_schema: String,
    pub view: String,
    pub model: String,
    pub columns: Vec<String>,
}

fn quote(name: &str) -> String {
    format!("\"{name}\"")
}

fn names(v: &[String]) -> String {
    v.iter().map(|c| quote(c)).collect::<Vec<_>>().join(", ")
}

/// A typed table, as the owner role finds it.
struct TypedTable {
    oid: i64,
    schema: String,
    name: String,
    module: String,
}

fn catalogue_there(c: &mut impl GenericClient) -> Result<bool, String> {
    Ok(
        c.query_one("SELECT to_regclass('obop_layout') IS NOT NULL", &[])
            .map_err(|e| db_text(&e))?
            .get(0),
    )
}

/// The typed table of `model` in the schema of this connection, and the module the catalogue says
/// owns it; `None` when the model holds documents (or its table was never made).
fn typed_table(c: &mut impl GenericClient, model: &str) -> Result<Option<TypedTable>, String> {
    if !catalogue_there(c)? {
        return Ok(None);
    }
    let r = c
        .query_opt(
            "SELECT t.oid::bigint, n.nspname::text, t.relname::text, l.module::text \
               FROM obop_layout l \
               JOIN pg_class t ON t.relname = l.tbl AND t.relkind = 'r' \
               JOIN pg_namespace n ON n.oid = t.relnamespace \
              WHERE l.model = $1::text AND l.state = 'typed' \
                AND t.relnamespace = current_schema()::regnamespace",
            &[&model],
        )
        .map_err(|e| db_text(&e))?;
    Ok(r.map(|r| TypedTable {
        oid: r.get(0),
        schema: r.get(1),
        name: r.get(2),
        module: r.get(3),
    }))
}

/// The columns of a relation, in order.
fn columns_of(c: &mut impl GenericClient, oid: i64) -> Result<Vec<String>, String> {
    Ok(c.query_typed(
        "SELECT attname::text FROM pg_attribute \
          WHERE attrelid = $1::bigint::oid AND attnum > 0 AND NOT attisdropped ORDER BY attnum",
        &[big(&oid)],
    )
    .map_err(|e| db_text(&e))?
    .iter()
    .map(|r| r.get(0))
    .collect())
}

/// What a view is: its oid, whether it carries obop's marker for `model`, whether it is
/// `security_invoker`, and its columns; `None` when there is no relation of that name. The kind
/// is returned for a relation that is not a view.
struct ViewFacts {
    oid: i64,
    kind: char,
    marked: bool,
    invoker: bool,
    columns: Vec<String>,
}

fn view_facts(
    c: &mut impl GenericClient,
    schema: &str,
    view: &str,
    model: &str,
) -> Result<Option<ViewFacts>, String> {
    let marker = format!("{MARKER}{model}");
    let r = c
        .query_typed_opt(
            "SELECT c.oid::bigint, c.relkind::text, \
                    coalesce(obj_description(c.oid, 'pg_class') = $3::text, false), \
                    EXISTS (SELECT 1 FROM unnest(coalesce(c.reloptions, '{}'::text[])) o \
                             WHERE o ~* '^security_invoker=(true|on|1|yes|t|y)$') \
               FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
              WHERE n.nspname = $1::text AND c.relname = $2::text",
            &[text(&schema), text(&view), text(&marker)],
        )
        .map_err(|e| db_text(&e))?;
    let Some(r) = r else { return Ok(None) };
    let oid: i64 = r.get(0);
    let kind = r.get::<_, String>(1).chars().next().unwrap_or('?');
    Ok(Some(ViewFacts {
        oid,
        kind,
        marked: r.get(2),
        invoker: r.get(3),
        columns: columns_of(c, oid)?,
    }))
}

/// The one relation a view reads through (what its rewrite rule depends on, by oid): the relations
/// other than the view itself.
fn view_bases(
    c: &mut impl GenericClient,
    view_oid: i64,
) -> Result<Vec<(i64, String, char)>, String> {
    Ok(c.query_typed(
        "SELECT DISTINCT t.oid::bigint, t.relname::text, t.relkind::text \
           FROM pg_rewrite r \
           JOIN pg_depend d ON d.classid = 'pg_rewrite'::regclass AND d.objid = r.oid \
                           AND d.refclassid = 'pg_class'::regclass \
           JOIN pg_class t ON t.oid = d.refobjid \
          WHERE r.ev_class = $1::bigint::oid AND t.oid <> r.ev_class \
          ORDER BY 1",
        &[big(&view_oid)],
    )
    .map_err(|e| db_text(&e))?
    .iter()
    .map(|r| {
        (
            r.get(0),
            r.get(1),
            r.get::<_, String>(2).chars().next().unwrap_or('?'),
        )
    })
    .collect())
}

/// Whether the server knows the table privilege `MAINTAIN` (PostgreSQL 17 and later): it lets a
/// role `VACUUM`, `ANALYZE`, `REINDEX`, `CLUSTER`, `REFRESH` and `LOCK` the table, so it is one of
/// the rights that the group may not hold on a typed table or on a view of it.
pub(crate) fn has_maintain(c: &mut impl GenericClient) -> Result<bool, String> {
    let n: i32 = c
        .query_typed_one("SELECT current_setting('server_version_num')::int", &[])
        .map_err(|e| db_text(&e))?
        .get(0);
    Ok(n >= 170_000)
}

/// `sql` with the right `MAINTAIN` added where it has `{M}` (inside a quoted list of table
/// privileges, `'..., TRIGGER{M}'`) and `{MA}` (after the last name of a list of quoted names,
/// `'TRIGGER'{MA}`), when the server has it: asking about a privilege that the server does not know
/// is an error.
pub(crate) fn with_maintain(c: &mut impl GenericClient, sql: &str) -> Result<String, String> {
    let m = has_maintain(c)?;
    Ok(sql
        .replace("{M}", if m { ", MAINTAIN" } else { "" })
        .replace("{MA}", if m { ", 'MAINTAIN'" } else { "" }))
}

/// Whether the group holds a right on a relation beyond `SELECT` of the given columns.
struct Held {
    table_level: bool,
    write_column: bool,
    selectable: Vec<String>,
}

fn held(c: &mut impl GenericClient, group: &str, oid: i64) -> Result<Held, String> {
    let sql = with_maintain(
        c,
        "SELECT has_table_privilege($1::text, $2::bigint::oid, \
                        'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER{M}'), \
                    has_any_column_privilege($1::text, $2::bigint::oid, 'INSERT, UPDATE, REFERENCES'), \
                    (SELECT array_agg(a.attname::text ORDER BY a.attnum) FROM pg_attribute a \
                      WHERE a.attrelid = $2::bigint::oid AND a.attnum > 0 AND NOT a.attisdropped \
                        AND has_column_privilege($1::text, $2::bigint::oid, a.attnum, 'SELECT'))",
    )?;
    let r = c
        .query_typed_one(&sql, &[text(&group), big(&oid)])
        .map_err(|e| db_text(&e))?;
    Ok(Held {
        table_level: r.get(0),
        write_column: r.get(1),
        selectable: r.get::<_, Option<Vec<String>>>(2).unwrap_or_default(),
    })
}

fn same_set(a: &[String], b: &[String]) -> bool {
    let (mut a, mut b) = (a.to_vec(), b.to_vec());
    a.sort();
    b.sort();
    a == b
}

/// Make the grants and the views of one live module's reads, on the transaction `c` (the owner
/// role): see the module text. A model that is not on the typed layout yet is reported as
/// waiting. Everything the group holds of a typed table that it does not declare is revoked, and
/// a view of this kind that the module no longer declares is dropped (which PostgreSQL refuses
/// while an object of the module reads it, and the message says so).
pub(crate) fn sync_reads(
    c: &mut impl GenericClient,
    module: &str,
    schema: &str,
    group: &str,
    reads: &[ReadPlan],
    done: &mut crate::modlink::LinkSynced,
) -> Result<(), String> {
    // 1. A typed table the group holds something on and the module does not declare.
    if catalogue_there(c)? {
        let sql = with_maintain(
            c,
            "SELECT t.oid::bigint, n.nspname::text, t.relname::text, l.model::text \
                   FROM obop_layout l \
                   JOIN pg_class t ON t.relname = l.tbl AND t.relkind = 'r' \
                   JOIN pg_namespace n ON n.oid = t.relnamespace \
                  WHERE l.state = 'typed' AND t.relnamespace = current_schema()::regnamespace \
                    AND (has_table_privilege($1::text, t.oid, \
                           'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER{M}') \
                         OR has_any_column_privilege($1::text, t.oid, 'SELECT, INSERT, UPDATE, REFERENCES')) \
                  ORDER BY 2, 3",
        )?;
        let rows = c.query(&sql, &[&group]).map_err(|e| db_text(&e))?;
        for r in rows {
            let (ns, rel, model): (String, String, String) = (r.get(1), r.get(2), r.get(3));
            if reads.iter().any(|d| d.model == model) {
                continue;
            }
            c.batch_execute(&format!(
                "REVOKE ALL ON TABLE {}.{} FROM {}",
                quote(&ns),
                quote(&rel),
                quote(group)
            ))
            .map_err(|e| db_text(&e))?;
            done.revoked.push(format!("{ns}.{rel} from {group}"));
        }
    }
    // 2. What is declared.
    for r in reads {
        let Some(t) = typed_table(c, &r.model)? else {
            done.waiting.push(format!(
                "the model {} is not on the typed layout yet (for module {module}): `obop storage layout apply {}` makes its table, and the read is made by the next `obop migrate run`",
                r.model, r.model
            ));
            continue;
        };
        if t.module != module {
            return Err(format!(
                "module {module}: the model {} belongs to the module {}, and a module reads its own models only",
                r.model, t.module
            ));
        }
        let have = columns_of(c, t.oid)?;
        let missing: Vec<&String> = r.columns.iter().filter(|x| !have.contains(x)).collect();
        if !missing.is_empty() {
            return Err(format!(
                "module {module}: the table of the model {} has no column {}: the module declares a column that the typed table does not have (a rename or a drop of a field is a breaking change for a reader)",
                r.model,
                missing
                    .iter()
                    .map(|m| m.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        let table = format!("{}.{}", quote(&t.schema), quote(&t.name));
        // The table: exactly the declared columns, for reading.
        let now = held(c, group, t.oid)?;
        if now.table_level || now.write_column || !same_set(&now.selectable, &r.columns) {
            c.batch_execute(&format!(
                "REVOKE ALL ON TABLE {table} FROM {g}; GRANT SELECT ({cols}) ON TABLE {table} TO {g}",
                g = quote(group),
                cols = names(&r.columns),
            ))
            .map_err(|e| db_text(&e))?;
            if now.selectable.iter().any(|x| !r.columns.contains(x))
                || now.table_level
                || now.write_column
            {
                done.revoked.push(format!(
                    "rights beyond the declared columns on {}.{} from {group}",
                    t.schema, t.name
                ));
            }
            if r.columns.iter().any(|x| !now.selectable.contains(x)) {
                done.granted.push(format!(
                    "select ({}) on {}.{} to {group}",
                    r.columns.join(", "),
                    t.schema,
                    t.name
                ));
            }
            // What `REVOKE` cannot take away: a right the group holds through PUBLIC, a role it
            // is a member of, default privileges or another grantor.
            let left = held(c, group, t.oid)?;
            if left.table_level || left.write_column || !same_set(&left.selectable, &r.columns) {
                return Err(still_held(
                    c,
                    module,
                    group,
                    t.oid,
                    &format!("{}.{}", t.schema, t.name),
                    "the declared columns of the table",
                )?);
            }
        }
        // The view.
        let vq = format!("{}.{}", quote(schema), quote(&r.view));
        let mut made = false;
        match view_facts(c, schema, &r.view, &r.model)? {
            None => {
                make_view(c, &vq, &table, r, false)?;
                made = true;
            }
            Some(f) if f.kind != 'v' || !f.marked => {
                return Err(format!(
                    "module {module}: {schema}.{} exists and is not the read view that obop makes for the model {}: the prefix {OWN_PREFIX} is obop's in a module's schema; rename or drop it",
                    r.view, r.model
                ));
            }
            Some(f) => {
                let bases = view_bases(c, f.oid)?;
                let on_table = bases.len() == 1 && bases[0].0 == t.oid;
                if f.columns == r.columns && f.invoker && on_table {
                    // as it should be
                } else if r.columns.starts_with(&f.columns) {
                    make_view(c, &vq, &table, r, true)?;
                    made = true;
                } else {
                    c.batch_execute(&format!("DROP VIEW {vq}")).map_err(|e| {
                        format!(
                            "module {module}: the read view {schema}.{} cannot be changed, because an object of the module reads it ({}): drop or change that object in a migration step first",
                            r.view,
                            db_text(&e)
                        )
                    })?;
                    make_view(c, &vq, &table, r, false)?;
                    made = true;
                }
            }
        }
        // Reading and nothing more: the executor of a step grants a module's group its DML on
        // every table and view of its schema, and the view is not for writing.
        let vid = view_facts(c, schema, &r.view, &r.model)?.map_or(0, |f| f.oid);
        // The guard comes first (it also takes a write right that PUBLIC holds, which the group
        // would inherit). The owner role runs the steps and owns the typed table, and the view
        // is a simple view, which PostgreSQL lets a write go through. A write through a view is
        // checked against the rights on the view first, so the owner holds no write right on it:
        // a step cannot write the typed table by the view, whatever the lint did not see (a
        // statement built in a function body, a view made over this one).
        if let Some(owner) = guard_view(c, &vq, vid)?
            && !made
        {
            done.revoked.push(format!(
                "write rights on the read view {schema}.{} from {owner}",
                r.view
            ));
        }
        // The rules come second: they stop a write that a superuser owner would be let through
        // by the rights. They are made again wherever they are missing or are not what obop makes.
        let fixed = guard_rules(c, &vq, vid)?;
        if !fixed.is_empty() && !made {
            done.granted.push(format!(
                "the rules that stop a write on the read view {schema}.{} ({})",
                r.view,
                fixed.join(", ")
            ));
        }
        let (can_select, extra) = view_rights(c, group, vid)?;
        if !can_select || extra {
            c.batch_execute(&format!(
                "REVOKE ALL ON TABLE {vq} FROM {g}; GRANT SELECT ON TABLE {vq} TO {g}",
                g = quote(group)
            ))
            .map_err(|e| db_text(&e))?;
            if extra && !made {
                done.revoked.push(format!(
                    "rights beyond select on {schema}.{} from {group}",
                    r.view
                ));
            }
            if view_rights(c, group, vid)?.1 {
                return Err(still_held(
                    c,
                    module,
                    group,
                    vid,
                    &format!("{schema}.{}", r.view),
                    "select",
                )?);
            }
        }
        if made || !can_select {
            done.granted.push(format!(
                "select on the read view {schema}.{} ({}) to {group}",
                r.view,
                r.columns.join(", ")
            ));
        }
    }
    // 3. A read view that the module does not declare any more.
    let stale: Vec<String> = c
        .query(
            "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
              WHERE n.nspname = $1::text AND c.relkind = 'v' \
                AND c.relname LIKE '\\_own\\_%' \
                AND obj_description(c.oid, 'pg_class') LIKE 'obop: read view of the model %' \
              ORDER BY 1",
            &[&schema],
        )
        .map_err(|e| db_text(&e))?
        .iter()
        .map(|r| r.get(0))
        .collect();
    for v in stale {
        if reads.iter().any(|r| r.view == v) {
            continue;
        }
        c.batch_execute(&format!("DROP VIEW {}.{}", quote(schema), quote(&v)))
            .map_err(|e| {
                format!(
                    "module {module}: the read view {schema}.{v} is not declared any more and cannot be dropped, because an object of the module reads it ({}): drop that object in a migration step first",
                    db_text(&e)
                )
            })?;
        done.revoked.push(format!("the read view {schema}.{v}"));
    }
    Ok(())
}

/// Whether the group may `SELECT` the view, and whether it holds anything more on it.
fn view_rights(c: &mut impl GenericClient, group: &str, oid: i64) -> Result<(bool, bool), String> {
    let sql = with_maintain(
        c,
        "SELECT has_table_privilege($1::text, $2::bigint::oid, 'SELECT'), \
                    has_table_privilege($1::text, $2::bigint::oid, \
                        'INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER{M}') \
                    OR has_any_column_privilege($1::text, $2::bigint::oid, 'INSERT, UPDATE, REFERENCES')",
    )?;
    let r = c
        .query_typed_one(&sql, &[text(&group), big(&oid)])
        .map_err(|e| db_text(&e))?;
    Ok((r.get(0), r.get(1)))
}

/// What the owner role (and PUBLIC) holds of the write rights on a view, by the view's own access
/// lists, of the table and of its columns: the owner's name, whether the owner holds one and
/// whether PUBLIC does. The lists are read, not asked for with `has_table_privilege`, which is
/// always true for a superuser.
fn owner_writes(c: &mut impl GenericClient, oid: i64) -> Result<(String, bool, bool), String> {
    let sql = with_maintain(
        c,
        "SELECT pg_get_userbyid(c.relowner)::text, \
                    EXISTS (SELECT 1 FROM aclexplode(coalesce(c.relacl, acldefault('r', c.relowner))) a \
                             WHERE a.grantee = c.relowner AND a.privilege_type IN \
                                   ('INSERT', 'UPDATE', 'DELETE', 'TRUNCATE', 'REFERENCES', 'TRIGGER'{MA})) \
                    OR EXISTS (SELECT 1 FROM pg_attribute att, aclexplode(att.attacl) a \
                                WHERE att.attrelid = c.oid AND att.attacl IS NOT NULL \
                                  AND a.grantee = c.relowner AND a.privilege_type IN \
                                      ('INSERT', 'UPDATE', 'REFERENCES')), \
                    EXISTS (SELECT 1 FROM aclexplode(coalesce(c.relacl, acldefault('r', c.relowner))) a \
                             WHERE a.grantee = 0 AND a.privilege_type IN \
                                   ('INSERT', 'UPDATE', 'DELETE', 'TRUNCATE', 'REFERENCES', 'TRIGGER'{MA})) \
                    OR EXISTS (SELECT 1 FROM pg_attribute att, aclexplode(att.attacl) a \
                                WHERE att.attrelid = c.oid AND att.attacl IS NOT NULL \
                                  AND a.grantee = 0 AND a.privilege_type IN \
                                      ('INSERT', 'UPDATE', 'REFERENCES')) \
               FROM pg_class c WHERE c.oid = $1::bigint::oid",
    )?;
    let r = c
        .query_typed_one(&sql, &[big(&oid)])
        .map_err(|e| db_text(&e))?;
    Ok((r.get(0), r.get(1), r.get(2)))
}

/// The rules of a view: those that are obop's guard and are as obop makes them, and the names of
/// the others (a rule that is not the view's `_RETURN` and not one of [`GUARD_RULES`], or one of
/// them that is not what obop makes: another event, a condition, an action, or switched off).
struct RuleState {
    /// The names of the guard rules that are missing or are not as obop makes them.
    wrong: Vec<&'static str>,
    /// Rules of the view that obop did not make.
    foreign: Vec<String>,
}

fn rule_state(c: &mut impl GenericClient, oid: i64) -> Result<RuleState, String> {
    let rows = c
        .query_typed(
            "SELECT rulename::text, ev_type::text, is_instead, ev_enabled::text, \
                    ev_qual::text, ev_action::text, pg_get_ruledef(oid)::text \
               FROM pg_rewrite WHERE ev_class = $1::bigint::oid AND rulename <> '_RETURN' \
              ORDER BY 1",
            &[big(&oid)],
        )
        .map_err(|e| db_text(&e))?;
    let mut wrong: Vec<&'static str> = Vec::new();
    for (name, _, code) in GUARD_RULES {
        let ok = rows.iter().any(|r| {
            let (n, ev, instead, enabled, qual, action, def): (
                String,
                String,
                bool,
                String,
                String,
                String,
                String,
            ) = (
                r.get(0),
                r.get(1),
                r.get(2),
                r.get(3),
                r.get(4),
                r.get(5),
                r.get(6),
            );
            // `DO INSTEAD SELECT (message)::integer`: one query of the kind SELECT (1) that holds
            // the message, no condition, switched on.
            n == name
                && ev == code
                && instead
                && enabled == "O"
                && qual == "<>"
                && action.starts_with("({QUERY :commandType 1 ")
                && action.matches(":commandType").count() == 1
                && def.contains(RULE_MESSAGE)
        });
        if !ok {
            wrong.push(name);
        }
    }
    let foreign = rows
        .iter()
        .map(|r| r.get::<_, String>(0))
        .filter(|n| !GUARD_RULES.iter().any(|g| g.0 == n))
        .collect();
    Ok(RuleState { wrong, foreign })
}

/// Make the guard rules that are missing or are not as obop makes them, on the view `vq`; returns
/// the names it made. `CREATE OR REPLACE RULE` puts a rule that was changed back, and switches a
/// rule that was disabled on again.
fn guard_rules(
    c: &mut impl GenericClient,
    vq: &str,
    oid: i64,
) -> Result<Vec<&'static str>, String> {
    let state = rule_state(c, oid)?;
    for (name, event, _) in GUARD_RULES {
        if !state.wrong.contains(&name) {
            continue;
        }
        c.batch_execute(&format!(
            "CREATE OR REPLACE RULE {name} AS ON {event} TO {vq} DO INSTEAD SELECT ('{RULE_MESSAGE}'::text)::integer"
        ))
        .map_err(|e| db_text(&e))?;
    }
    if !state.wrong.is_empty() && !rule_state(c, oid)?.wrong.is_empty() {
        return Err(format!(
            "the rules {} on {vq} are not as obop makes them after obop made them again: the view is not in order",
            state.wrong.join(", ")
        ));
    }
    Ok(state.wrong)
}

/// Take the write rights on the view, and on its columns, from the owner role and from PUBLIC
/// (D99 Decision 18, the defence in depth under the lint). Returns the owner's name when something
/// was revoked.
///
/// This binds an owner role that is not a superuser. A superuser holds every right: the rules on
/// the view ([`guard_rules`]) bind it. A role that can `GRANT` as the owner, or that drops the rules
/// or switches them off for its session, can still undo both: the owner role is trusted (Decision
/// 11), and the line is drawn for the owner's steps that the lint passed.
fn guard_view(c: &mut impl GenericClient, vq: &str, oid: i64) -> Result<Option<String>, String> {
    let (owner, by_owner, by_public) = owner_writes(c, oid)?;
    if !by_owner && !by_public {
        return Ok(None);
    }
    let writes = with_maintain(
        c,
        "INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER{M}",
    )?;
    let writes = writes.as_str();
    if by_owner {
        c.batch_execute(&format!(
            "REVOKE {writes} ON TABLE {vq} FROM {}",
            quote(&owner)
        ))
        .map_err(|e| db_text(&e))?;
    }
    if by_public {
        c.batch_execute(&format!("REVOKE {writes} ON TABLE {vq} FROM PUBLIC"))
            .map_err(|e| db_text(&e))?;
    }
    Ok(Some(owner))
}

/// The refusal for a right that the sync revoked and the group still holds: it comes to the group
/// by a way `REVOKE ... FROM group` does not reach. Says which way, from the catalogue, and what
/// to run to look and to remove it.
fn still_held(
    c: &mut impl GenericClient,
    module: &str,
    group: &str,
    oid: i64,
    name: &str,
    allowed: &str,
) -> Result<String, String> {
    let public: Vec<String> = c
        .query(
            "SELECT DISTINCT a.privilege_type::text \
               FROM pg_class t, aclexplode(coalesce(t.relacl, acldefault('r', t.relowner))) a \
              WHERE t.oid = $1::bigint::oid AND a.grantee = 0 \
             UNION \
             SELECT DISTINCT a.privilege_type::text || ' (column ' || att.attname || ')' \
               FROM pg_attribute att, aclexplode(att.attacl) a \
              WHERE att.attrelid = $1::bigint::oid AND att.attacl IS NOT NULL AND a.grantee = 0 \
              ORDER BY 1",
            &[&oid],
        )
        .map_err(|e| db_text(&e))?
        .iter()
        .map(|r| r.get(0))
        .collect();
    let roles_sql = with_maintain(
        c,
        "SELECT r.rolname::text FROM pg_roles r \
              WHERE r.rolname <> $1::text AND pg_has_role($1::text, r.oid, 'MEMBER') \
                AND r.rolname NOT LIKE 'pg\\_%' \
                AND (has_table_privilege(r.oid, $2::bigint::oid, \
                        'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER{M}') \
                     OR has_any_column_privilege(r.oid, $2::bigint::oid, 'SELECT, INSERT, UPDATE, REFERENCES')) \
              ORDER BY 1",
    )?;
    let roles: Vec<String> = c
        .query(&roles_sql, &[&group, &oid])
        .map_err(|e| db_text(&e))?
        .iter()
        .map(|r| r.get(0))
        .collect();
    let defaults: i64 = c
        .query_one(
            "SELECT count(*) FROM pg_default_acl d JOIN pg_class t ON t.oid = $1::bigint::oid \
              WHERE d.defaclobjtype = 'r' AND d.defaclnamespace IN (0, t.relnamespace)",
            &[&oid],
        )
        .map_err(|e| db_text(&e))?
        .get(0);
    let mut causes: Vec<String> = Vec::new();
    if !public.is_empty() {
        causes.push(format!(
            "PUBLIC holds {} on it (run `REVOKE ALL ON TABLE {name} FROM PUBLIC`)",
            public.join(", ")
        ));
    }
    if !roles.is_empty() {
        causes.push(format!(
            "the group is a member of {} and inherits what that role holds on it (revoke the right from that role, or take the group out of it)",
            roles.join(", ")
        ));
    }
    if defaults > 0 {
        causes.push(
            "default privileges (ALTER DEFAULT PRIVILEGES ... GRANT ... ON TABLES) give new tables to a role the group reaches (look with `\\ddp` in psql, and revoke the default)".to_string(),
        );
    }
    if causes.is_empty() {
        causes.push(
            "a grant made by another role than the owner (look with `\\dp` in psql: a REVOKE of the owner does not remove a right another grantor gave; the grantor revokes it)".to_string(),
        );
    }
    Ok(format!(
        "module {module}: the group {group} holds more than {allowed} on {name} after obop revoked what it could, so the right does not come to the group in its own name. Likely cause: {}. To look: `\\dp {name}` and `\\ddp` in psql, or `SELECT relacl FROM pg_class WHERE oid = '{name}'::regclass`. Then run `obop migrate run` again",
        causes.join("; or ")
    ))
}

fn make_view(
    c: &mut impl GenericClient,
    vq: &str,
    table: &str,
    r: &ReadPlan,
    replace: bool,
) -> Result<(), String> {
    c.batch_execute(&format!(
        "CREATE {or}VIEW {vq} WITH (security_invoker = true) AS SELECT {cols} FROM {table}",
        or = if replace { "OR REPLACE " } else { "" },
        cols = names(&r.columns),
    ))
    .map_err(|e| db_text(&e))?;
    c.batch_execute(&format!("COMMENT ON VIEW {vq} IS '{MARKER}{}'", r.model))
        .map_err(|e| db_text(&e))
}

/// Whether a table named `model` that is not a module's and not the server's is visible in the
/// catalogue: the typed table of a model (the role that asks may not read `obop_layout`).
fn typed_table_visible(c: &mut impl GenericClient, model: &str) -> Result<bool, String> {
    Ok(c.query_typed_one(
        "SELECT EXISTS (SELECT 1 FROM pg_class t JOIN pg_namespace n ON n.oid = t.relnamespace \
                         WHERE t.relname = $1::text AND t.relkind = 'r' \
                           AND n.nspname <> 'information_schema' \
                           AND n.nspname NOT LIKE 'pg\\_%' AND n.nspname NOT LIKE 'mod\\_%')",
        &[text(&model)],
    )
    .map_err(|e| db_text(&e))?
    .get(0))
}

/// What the catalogue says about the reads of one module, one line per problem: the view is there,
/// is obop's, is `security_invoker`, has exactly the declared columns and reads through the table
/// of the model and nothing else; the group may `SELECT` the view and every declared column of the
/// table, and may do nothing else with the view. `strict` false lets a view that does not exist
/// pass; a model with no table never is a problem, since the table is made by the app or by
/// `obop storage layout apply`, which must be able to start first.
pub(crate) fn check_reads(
    c: &mut impl GenericClient,
    module: &str,
    schema: &str,
    group: &str,
    reads: &[ReadPlan],
    strict: bool,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for r in reads {
        let what = format!("module {module}: the read of the model {}", r.model);
        let vname = format!("{schema}.{}", r.view);
        let Some(f) = view_facts(c, schema, &r.view, &r.model)? else {
            // A model that is not on the typed layout yet has no table, and so no view: that is
            // not a problem (the app that makes the table, or `obop storage layout apply`, must
            // be able to start). A table that is there without the view is.
            if strict && typed_table_visible(c, &r.model)? {
                out.push(format!(
                    "{what}: the typed table is there and the view {vname} is not: run `obop migrate run` (or `obop modules sql provision`), which makes the view and the grants"
                ));
            }
            continue;
        };
        if f.kind != 'v' || !f.marked {
            out.push(format!(
                "{what}: {vname} is not the read view that obop makes"
            ));
            continue;
        }
        if !f.invoker {
            out.push(format!(
                "{what}: {vname} is not a security_invoker view: it would run with the owner's rights and read what the group may not"
            ));
        }
        if f.columns != r.columns {
            out.push(format!(
                "{what}: {vname} has the columns ({}) and the module declares ({}): run `obop migrate run`",
                f.columns.join(", "),
                r.columns.join(", ")
            ));
        }
        let bases = view_bases(c, f.oid)?;
        let table = match bases.as_slice() {
            [(oid, name, 'r')] if *name == r.model => *oid,
            _ => {
                out.push(format!(
                    "{what}: {vname} does not read through the table of that model alone"
                ));
                continue;
            }
        };
        let (can_select, extra) = view_rights(c, group, f.oid)?;
        if !can_select {
            out.push(format!(
                "{what}: the group {group} cannot select from {vname}: run `obop migrate run` (or `obop modules sql provision`)"
            ));
        }
        if extra {
            out.push(format!(
                "{what}: the group {group} holds more than SELECT on {vname}: run `obop migrate run`"
            ));
        }
        let (owner, by_owner, by_public) = owner_writes(c, f.oid)?;
        if by_owner || by_public {
            out.push(format!(
                "{what}: {} holds a write right on {vname}, so a step (which runs as the owner role) could write the typed table through it: run `obop migrate run`, which takes the right away",
                if by_owner {
                    format!("the owner role {owner}")
                } else {
                    "PUBLIC".to_string()
                }
            ));
        }
        let rules = rule_state(c, f.oid)?;
        if !rules.wrong.is_empty() {
            out.push(format!(
                "{what}: {vname} lacks the rule{} {} that stop{} a write to it (INSERT, UPDATE and DELETE are errors), so a step run by an owner role that is a superuser could write the typed table through it: run `obop migrate run`, which makes {}",
                if rules.wrong.len() == 1 { "" } else { "s" },
                rules.wrong.join(", "),
                if rules.wrong.len() == 1 { "s" } else { "" },
                if rules.wrong.len() == 1 { "it" } else { "them" },
            ));
        }
        if !rules.foreign.is_empty() {
            out.push(format!(
                "{what}: {vname} has a rule that obop did not make ({}): obop makes no other rule on a read view, so drop it",
                rules.foreign.join(", ")
            ));
        }
        let on_table = held(c, group, table)?;
        let lacking: Vec<&String> = r
            .columns
            .iter()
            .filter(|x| !on_table.selectable.contains(x))
            .collect();
        if !lacking.is_empty() {
            out.push(format!(
                "{what}: the group {group} cannot select the column(s) {} of the table: run `obop migrate run` (or `obop modules sql provision`)",
                lacking.iter().map(|x| x.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    Ok(out)
}

/// The tables that the isolation check lets `role` hold `SELECT` on outside its own schema: for
/// each allowance, the table that obop's view reads through, when the role holds nothing on it but
/// `SELECT` of the declared columns. A table on which the role holds more is left out, so the
/// check names it.
pub(crate) fn allowed_tables(
    c: &mut impl GenericClient,
    role: &str,
    reads: &[ReadAllow],
) -> Result<Vec<i64>, String> {
    let mut out = Vec::new();
    for a in reads {
        let rows = c
            .query_typed(
                "SELECT DISTINCT t.oid::bigint \
                   FROM pg_rewrite r \
                   JOIN pg_class v ON v.oid = r.ev_class \
                   JOIN pg_namespace vn ON vn.oid = v.relnamespace \
                   JOIN pg_depend d ON d.classid = 'pg_rewrite'::regclass AND d.objid = r.oid \
                                   AND d.refclassid = 'pg_class'::regclass \
                   JOIN pg_class t ON t.oid = d.refobjid \
                  WHERE vn.nspname = $1::text AND v.relname = $2::text \
                    AND t.relname = $3::text AND t.relkind = 'r'",
                &[text(&a.view_schema), text(&a.view), text(&a.model)],
            )
            .map_err(|e| db_text(&e))?;
        for r in rows {
            let oid: i64 = r.get(0);
            let h = held(c, role, oid)?;
            if !h.table_level
                && !h.write_column
                && h.selectable.iter().all(|x| a.columns.contains(x))
            {
                out.push(oid);
            }
        }
    }
    Ok(out)
}
