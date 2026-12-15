//! Reads between modules (D99 Decision 17): a module exports a versioned view, another module
//! imports it by name, and the importer's group role is granted `SELECT` on that view and nothing
//! else of the exporter's.
//!
//! **The declaration.** A module that owns SQL says what it exports and imports in code, through
//! `NativeModule::sql_exports` and `NativeModule::sql_imports`. An export is a name and a major
//! version ([`SqlExport`]); the view that provides it is `_v<version>_<name>` in the exporter's
//! schema `mod_<id>`, made by one of the exporter's own migration steps and owned by the role that
//! runs the steps. An import names the exporter, the name and the version ([`SqlImport`]).
//!
//! **What is checked, and where.**
//! - *Declarations* ([`Links::problems`], pure): the exporter is a module of the build and is on,
//!   it declares that name at that version, a module does not import its own export, names are
//!   plain. Refused when an app is made, by `obop modules check` and before `obop migrate run`
//!   writes anything.
//! - *The catalogue* ([`check`], PostgreSQL): every declared export is there, is a plain view (not a
//!   table, not `security_invoker`) and depends on relations and functions of the exporter's own
//!   schema only; every declared import is there and the importer's group can `SELECT` it. Asked at
//!   start (the pool refuses to open otherwise) and at the end of `obop migrate run`; a migration
//!   step also refuses to remove an export that was there, and the last step of a module refuses
//!   to leave one out ([`ModuleRole`]).
//! - *The grant* ([`sync`], PostgreSQL, as the owner role): `USAGE` on the exporter's schema and
//!   `SELECT` on the exact view, for each declared import whose view exists; everything of
//!   another module's schema that a group holds and that is not a declared import is revoked. It
//!   runs at the end of `obop migrate run`, in `obop modules sql provision` and at the end of a
//!   restore, in one transaction, and the isolation check of Decision 4 (with the declared imports
//!   allowed, and `SELECT` as the only right) runs before it is committed.
//!
//! Nothing here lets a module read another module's table, write a view that crosses, or read a
//! table through a view that the exporter did not declare.

use crate::modread::{ReadAllow, ReadPlan, SqlRead};
use crate::modsql::{db_text, isolation_problems_reads};
use crate::trip::{text, texts};
use postgres::GenericClient;

/// The highest major version of an export.
pub const MAX_VERSION: u32 = 999;

/// A view a module exports: a name and a major version. Made with [`SqlExport::new`]; the fields
/// are private so that the type can grow without a bump of the native API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SqlExport {
    name: &'static str,
    version: u32,
}

impl SqlExport {
    /// The export `name` at major version `version`: the view `_v<version>_<name>` of the module's
    /// schema. `name` is lowercase letters, digits and underscores, starts with a letter and has at
    /// most 40 characters; `version` is 1 to 999. A breaking change of the view's columns is a new
    /// version, and the old one stays while a module imports it.
    pub const fn new(name: &'static str, version: u32) -> Self {
        Self { name, version }
    }

    pub const fn name(&self) -> &'static str {
        self.name
    }

    pub const fn version(&self) -> u32 {
        self.version
    }

    /// The view's name in the exporter's schema.
    pub fn view(&self) -> String {
        view_name(self.version, self.name)
    }
}

/// A view a module imports: the exporter's id, the name and the major version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SqlImport {
    module: &'static str,
    name: &'static str,
    version: u32,
}

impl SqlImport {
    /// The export `name` at major version `version` of module `module`. The importer's SQL names it
    /// `mod_<module>._v<version>_<name>`, and only for reading.
    pub const fn new(module: &'static str, name: &'static str, version: u32) -> Self {
        Self {
            module,
            name,
            version,
        }
    }

    pub const fn module(&self) -> &'static str {
        self.module
    }

    pub const fn name(&self) -> &'static str {
        self.name
    }

    pub const fn version(&self) -> u32 {
        self.version
    }

    /// The view's name in the exporter's schema.
    pub fn view(&self) -> String {
        view_name(self.version, self.name)
    }

    /// The name a statement writes: `mod_<module>._v<version>_<name>`.
    pub fn qualified(&self) -> String {
        format!("mod_{}.{}", self.module, self.view())
    }
}

/// `_v<version>_<name>`.
pub fn view_name(version: u32, name: &str) -> String {
    format!("_v{version}_{name}")
}

fn check_part(what: &str, name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{what} {name:?} is not a plain name: lowercase letters, digits and underscores, starting with a letter, at most 40 characters"
        ))
    }
}

fn check_version(v: u32) -> Result<(), String> {
    if (1..=MAX_VERSION).contains(&v) {
        Ok(())
    } else {
        Err(format!(
            "the major version {v} is not between 1 and {MAX_VERSION}"
        ))
    }
}

/// What one module of the build declares. `module` is its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkDecl {
    pub module: String,
    pub exports: Vec<SqlExport>,
    pub imports: Vec<SqlImport>,
    /// The typed tables of the module's own models that its SQL reads (D99 Decision 18).
    pub reads: Vec<SqlRead>,
}

/// What the modules of a build that own SQL and are on declare, and the ids of the modules that
/// are in the build and off (an optional module that the instance does not name, D98 C3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Links {
    mods: Vec<LinkDecl>,
    off: Vec<String>,
    /// The modules whose steps have not all run on the database being checked (its version is
    /// below the build's latest step): their exports may wait for the step that makes them.
    pending: Vec<String>,
}

/// A view of another module's schema, by the two parts of its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewRef {
    pub schema: String,
    pub view: String,
}

impl ViewRef {
    /// `schema.view`, unquoted (both are plain names).
    pub fn qualified(&self) -> String {
        format!("{}.{}", self.schema, self.view)
    }
}

impl Links {
    /// `mods`: the modules that own SQL and are on, in the order of the build, each with what it
    /// declares (possibly nothing). `off`: the ids of modules of the build that own SQL and are off.
    pub fn new(mods: Vec<LinkDecl>, off: Vec<String>) -> Self {
        Self {
            mods,
            off,
            pending: Vec::new(),
        }
    }

    /// The ids of the modules of the build that own SQL and are off (D98 C3).
    pub fn off(&self) -> &[String] {
        &self.off
    }

    /// The same links, for a database on which the modules `ids` still have steps to run (a
    /// backup before `obop migrate run`): the pool's check lets an export of such a module, and
    /// an import of it, wait for its step ([`check_waiting`]). A module that is not named keeps
    /// the strict check.
    pub fn with_pending(mut self, ids: Vec<String>) -> Self {
        self.pending = ids;
        self
    }

    /// The modules named by [`Links::with_pending`].
    pub fn pending(&self) -> &[String] {
        &self.pending
    }

    /// No module declares an export or an import.
    pub fn is_empty(&self) -> bool {
        self.mods
            .iter()
            .all(|m| m.exports.is_empty() && m.imports.is_empty() && m.reads.is_empty())
    }

    pub fn modules(&self) -> &[LinkDecl] {
        &self.mods
    }

    fn decl(&self, module: &str) -> Option<&LinkDecl> {
        self.mods.iter().find(|m| m.module == module)
    }

    /// What `module` imports, by the two parts of each name.
    pub fn imports_of(&self, module: &str) -> Vec<ViewRef> {
        self.decl(module)
            .map(|d| {
                d.imports
                    .iter()
                    .map(|i| ViewRef {
                        schema: format!("mod_{}", i.module),
                        view: i.view(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// What `module` reads of its own models (D99 Decision 18), as the plan holds it.
    pub fn reads_of(&self, module: &str) -> Vec<ReadPlan> {
        self.decl(module)
            .map(|d| d.reads.iter().map(ReadPlan::of).collect())
            .unwrap_or_default()
    }

    /// What the isolation check lets `module`'s group hold of its own models' typed tables.
    pub fn read_allowances_of(&self, module: &str) -> Vec<ReadAllow> {
        let schema = crate::modsql::schema_of(module);
        self.reads_of(module)
            .into_iter()
            .map(|r| ReadAllow {
                view_schema: schema.clone(),
                view: r.view,
                model: r.model,
                columns: r.columns,
            })
            .collect()
    }

    /// The views `module` exports.
    pub fn exports_of(&self, module: &str) -> Vec<String> {
        self.decl(module)
            .map(|d| d.exports.iter().map(SqlExport::view).collect())
            .unwrap_or_default()
    }

    /// The imports of `module` as the qualified names its statements may use, for the lint.
    pub fn import_names(&self, module: &str) -> Vec<(String, String)> {
        self.imports_of(module)
            .into_iter()
            .map(|v| (v.schema, v.view))
            .collect()
    }

    /// Every problem with what the modules declare, one line each, naming the module. Empty when
    /// the declarations hold together. A cycle (A imports from B and B imports from A) is not a
    /// problem: the two read different views, and nothing at run time depends on which module's
    /// steps ran first (Decision 17 as amended, Q247).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for d in &self.mods {
            let m = &d.module;
            let mut seen_exports = Vec::new();
            for e in &d.exports {
                if let Err(x) = check_part("the name of an export", e.name())
                    .and_then(|()| check_version(e.version()))
                {
                    out.push(format!("module {m}: export {}: {x}", e.name()));
                    continue;
                }
                if seen_exports.contains(e) {
                    out.push(format!(
                        "module {m}: the export {} is declared twice",
                        e.view()
                    ));
                }
                seen_exports.push(*e);
            }
            let mut seen_imports = Vec::new();
            for i in &d.imports {
                let what = i.qualified();
                if let Err(x) = check_part("the module of an import", i.module())
                    .and_then(|()| check_part("the name of an import", i.name()))
                    .and_then(|()| check_version(i.version()))
                {
                    out.push(format!("module {m}: import {what}: {x}"));
                    continue;
                }
                if seen_imports.contains(i) {
                    out.push(format!("module {m}: the import {what} is declared twice"));
                    continue;
                }
                seen_imports.push(*i);
                if i.module() == m {
                    out.push(format!(
                        "module {m}: imports {what}, which is its own: a module reads its own schema directly"
                    ));
                    continue;
                }
                match self.decl(i.module()) {
                    None if self.off.iter().any(|o| o == i.module()) => out.push(format!(
                        "module {m}: imports {what}, but module {} is optional and off in this instance (D98 C3): switch it on, or take the import out",
                        i.module()
                    )),
                    None => out.push(format!(
                        "module {m}: imports {what}, but no module {} of this build owns SQL",
                        i.module()
                    )),
                    Some(exporter) => {
                        if !exporter
                            .exports
                            .iter()
                            .any(|e| e.name() == i.name() && e.version() == i.version())
                        {
                            let has: Vec<String> =
                                exporter.exports.iter().map(SqlExport::view).collect();
                            out.push(format!(
                                "module {m}: imports {what}, but module {} does not export {}{}",
                                i.module(),
                                i.view(),
                                if has.is_empty() {
                                    " (it exports nothing)".to_string()
                                } else {
                                    format!(" (it exports {})", has.join(", "))
                                }
                            ));
                        }
                    }
                }
            }
        }
        for d in &self.mods {
            let mut seen: Vec<&str> = Vec::new();
            for r in &d.reads {
                for p in r.problems() {
                    out.push(format!("module {}: {p}", d.module));
                }
                if seen.contains(&r.model()) {
                    out.push(format!(
                        "module {}: the model {:?} is read twice: one read names all the columns",
                        d.module,
                        r.model()
                    ));
                }
                seen.push(r.model());
            }
        }
        out
    }

    /// The plan for a login role: the group of each module, with what it imports and exports.
    pub fn plan(&self, login_role: &str) -> Result<LinkPlan, String> {
        let mut modules = Vec::new();
        for d in &self.mods {
            modules.push(PlanModule {
                module: d.module.clone(),
                schema: crate::modsql::schema_of(&d.module),
                group: crate::modsql::group_role_of(login_role, &d.module)?,
                imports: self.imports_of(&d.module),
                exports: self.exports_of(&d.module),
                reads: self.reads_of(&d.module),
            });
        }
        Ok(LinkPlan { modules })
    }
}

/// One module of the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanModule {
    pub module: String,
    pub schema: String,
    pub group: String,
    pub imports: Vec<ViewRef>,
    /// The views the module exports, bare names.
    pub exports: Vec<String>,
    /// The typed tables of the module's own models that it reads (D99 Decision 18).
    pub reads: Vec<ReadPlan>,
}

/// What the database is made to match: [`Links`] with the group roles named.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkPlan {
    pub modules: Vec<PlanModule>,
}

impl LinkPlan {
    fn pairs(&self) -> Vec<(String, String)> {
        self.modules
            .iter()
            .map(|m| (m.group.clone(), m.schema.clone()))
            .collect()
    }

    /// The imports of one group, as `schema.view`, for the isolation check.
    pub fn allowed_imports(&self, group: &str) -> Vec<String> {
        self.modules
            .iter()
            .filter(|m| m.group == group)
            .flat_map(|m| m.imports.iter().map(ViewRef::qualified))
            .collect()
    }

    /// What one group may hold of the typed tables of its own module's models, for the isolation
    /// check (D99 Decision 18).
    pub fn allowed_reads(&self, group: &str) -> Vec<ReadAllow> {
        self.modules
            .iter()
            .filter(|m| m.group == group)
            .flat_map(|m| {
                m.reads.iter().map(|r| ReadAllow {
                    view_schema: m.schema.clone(),
                    view: r.view.clone(),
                    model: r.model.clone(),
                    columns: r.columns.clone(),
                })
            })
            .collect()
    }
}

/// What the owner role's transaction needs to know about one module's role: its group, the views
/// it may read (`schema.view`) and the views it must provide. A migration step of the module
/// (`Backend::module_ddl_step`) is kept only if, with these, the group still reaches nothing but its
/// own schema and the declared imports, no export that was there is gone, and, in the module's last
/// step, every export is there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleRole {
    pub group: String,
    pub imports: Vec<String>,
    pub exports: Vec<String>,
    /// The typed tables of the module's own models that it may read (D99 Decision 18).
    pub reads: Vec<ReadAllow>,
    /// The step is the last one of the module: every export must exist after it.
    pub last_step: bool,
}

impl ModuleRole {
    /// A role with no imports and no exports: what a module that declares none has.
    pub fn plain(group: &str) -> Self {
        Self {
            group: group.to_string(),
            ..Self::default()
        }
    }
}

// ---- the catalogue ----------------------------------------------------------------------------

fn quote(name: &str) -> String {
    format!("\"{name}\"")
}

fn exists(c: &mut impl GenericClient, schema: &str, view: &str) -> Result<Option<char>, String> {
    let r = c
        .query_typed_opt(
            "SELECT c.relkind::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1::text AND c.relname = $2::text",
            &[text(&schema), text(&view)],
        )
        .map_err(|e| db_text(&e))?;
    Ok(r.and_then(|r| r.get::<_, String>(0).chars().next()))
}

/// What is wrong with an export that exists: it is not a view, it runs with the caller's rights
/// (`security_invoker`, so the importer would need rights on the exporter's tables), or it depends
/// on a relation or a function outside the exporter's schema. The database decides: the
/// dependencies are read from the catalogue, not from the text of the step.
pub fn export_problems(
    c: &mut impl GenericClient,
    module: &str,
    schema: &str,
    view: &str,
) -> Result<Vec<String>, String> {
    let facts = export_facts(c, schema, &[view.to_string()])?
        .pop()
        .flatten();
    export_problems_of(c, module, schema, view, facts)
}

/// What the catalogue says of each of `views` in `schema`, in the order asked, in one statement:
/// the kind of the relation and whether it is a `security_invoker` view; `None` when there is no
/// relation of that name.
fn export_facts(
    c: &mut impl GenericClient,
    schema: &str,
    views: &[String],
) -> Result<Vec<Option<(char, bool)>>, String> {
    let mut out = vec![None; views.len()];
    if views.is_empty() {
        return Ok(out);
    }
    let rows = c
        .query_typed(
            "SELECT u.ord::bigint, c.relkind::text, \
                    EXISTS (SELECT 1 FROM unnest(coalesce(c.reloptions, '{}'::text[])) o \
                             WHERE o ~* '^security_invoker=(true|on|1|yes|t|y)$') \
               FROM unnest($2::text[]) WITH ORDINALITY AS u(v, ord) \
               JOIN pg_namespace n ON n.nspname = $1::text \
               JOIN pg_class c ON c.relnamespace = n.oid AND c.relname = u.v",
            &[text(&schema), texts(&views)],
        )
        .map_err(|e| db_text(&e))?;
    for r in rows {
        let at = usize::try_from(r.get::<_, i64>(0) - 1).unwrap_or(usize::MAX);
        let kind = r.get::<_, String>(1).chars().next().unwrap_or('?');
        if let Some(slot) = out.get_mut(at) {
            *slot = Some((kind, r.get::<_, bool>(2)));
        }
    }
    Ok(out)
}

/// [`export_problems`] for a view whose kind and `security_invoker` flag were read already (by
/// [`export_facts`]).
fn export_problems_of(
    c: &mut impl GenericClient,
    module: &str,
    schema: &str,
    view: &str,
    facts: Option<(char, bool)>,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let what = format!("module {module}: the export {schema}.{view}");
    let Some((kind, invoker)) = facts else {
        return Ok(vec![format!("{what} does not exist")]);
    };
    if kind != 'v' {
        out.push(format!(
            "{what} is not a view (relkind {kind:?}): an export is a plain view, so that the importer never holds a right on a table"
        ));
        return Ok(out);
    }
    if invoker {
        out.push(format!(
            "{what} is a security_invoker view: it would run with the importer's rights, which hold nothing of this module's tables"
        ));
    }
    // What the view reads, and what the views of its own schema that it reads read in turn (a
    // helper view over an import is a read of the import). The walk stops at a relation of another
    // schema: that one is the finding.
    let outside: Vec<String> = c
        .query_typed(
            "WITH RECURSIVE closure(oid) AS ( \
                 SELECT v.oid FROM pg_class v JOIN pg_namespace vn ON vn.oid = v.relnamespace \
                  WHERE vn.nspname = $1::text AND v.relname = $2::text \
                 UNION \
                 SELECT d.refobjid \
                   FROM closure k \
                   JOIN pg_rewrite r ON r.ev_class = k.oid \
                   JOIN pg_depend d ON d.classid = 'pg_rewrite'::regclass AND d.objid = r.oid \
                                   AND d.refclassid = 'pg_class'::regclass AND d.refobjid <> k.oid \
                   JOIN pg_class dc ON dc.oid = d.refobjid \
                   JOIN pg_namespace dn ON dn.oid = dc.relnamespace \
                  WHERE dn.nspname::text = $1::text \
             ) \
             SELECT DISTINCT dn.nspname::text || '.' || dc.relname::text \
               FROM closure k \
               JOIN pg_rewrite r ON r.ev_class = k.oid \
               JOIN pg_depend d ON d.classid = 'pg_rewrite'::regclass AND d.objid = r.oid \
                               AND d.refclassid = 'pg_class'::regclass AND d.refobjid <> k.oid \
               JOIN pg_class dc ON dc.oid = d.refobjid \
               JOIN pg_namespace dn ON dn.oid = dc.relnamespace \
              WHERE dn.nspname::text NOT IN ($1::text, 'pg_catalog') \
             UNION \
             SELECT DISTINCT dn.nspname::text || '.' || p.proname::text \
               FROM closure k \
               JOIN pg_rewrite r ON r.ev_class = k.oid \
               JOIN pg_depend d ON d.classid = 'pg_rewrite'::regclass AND d.objid = r.oid \
                               AND d.refclassid = 'pg_proc'::regclass \
               JOIN pg_proc p ON p.oid = d.refobjid \
               JOIN pg_namespace dn ON dn.oid = p.pronamespace \
              WHERE dn.nspname::text NOT IN ($1::text, 'pg_catalog') \
             ORDER BY 1",
            &[text(&schema), text(&view)],
        )
        .map_err(|e| db_text(&e))?
        .iter()
        .map(|r| r.get(0))
        .collect();
    if !outside.is_empty() {
        out.push(format!(
            "{what} reads {}, outside the exporter's own schema: an export reads its own module's objects only",
            outside.join(", ")
        ));
    }
    Ok(out)
}

/// The relations outside `schema` that read something of `schema` (a view of another module over
/// an export, or over a function of the schema), as `(oid, schema.name)`. A statement that drops
/// an object of `schema` with `CASCADE` would drop these too, and the importer's ledger would still
/// say that its step ran.
pub fn dependents_outside(
    c: &mut impl GenericClient,
    schema: &str,
) -> Result<Vec<(i64, String)>, String> {
    Ok(c.query(
        "SELECT DISTINCT v.oid::bigint, vn.nspname::text || '.' || v.relname::text \
           FROM pg_rewrite r \
           JOIN pg_class v ON v.oid = r.ev_class \
           JOIN pg_namespace vn ON vn.oid = v.relnamespace \
           JOIN pg_depend d ON d.classid = 'pg_rewrite'::regclass AND d.objid = r.oid \
          WHERE vn.nspname::text <> $1::text \
            AND vn.nspname::text NOT IN ('pg_catalog', 'information_schema') \
            AND ( (d.refclassid = 'pg_class'::regclass AND EXISTS ( \
                       SELECT 1 FROM pg_class t JOIN pg_namespace tn ON tn.oid = t.relnamespace \
                        WHERE t.oid = d.refobjid AND tn.nspname::text = $1::text)) \
               OR (d.refclassid = 'pg_proc'::regclass AND EXISTS ( \
                       SELECT 1 FROM pg_proc p JOIN pg_namespace pn ON pn.oid = p.pronamespace \
                        WHERE p.oid = d.refobjid AND pn.nspname::text = $1::text)) ) \
          ORDER BY 2",
        &[&schema],
    )
    .map_err(|e| db_text(&e))?
    .iter()
    .map(|r| (r.get(0), r.get(1)))
    .collect())
}

/// Which of `before` (from [`dependents_outside`]) are no longer there.
pub fn dependents_gone(
    c: &mut impl GenericClient,
    before: &[(i64, String)],
) -> Result<Vec<String>, String> {
    if before.is_empty() {
        return Ok(Vec::new());
    }
    let oids: Vec<i64> = before.iter().map(|(o, _)| *o).collect();
    let alive: Vec<i64> = c
        .query(
            "SELECT oid::bigint FROM pg_class WHERE oid::bigint = ANY($1::bigint[])",
            &[&oids],
        )
        .map_err(|e| db_text(&e))?
        .iter()
        .map(|r| r.get(0))
        .collect();
    Ok(before
        .iter()
        .filter(|(o, _)| !alive.contains(o))
        .map(|(_, n)| n.clone())
        .collect())
}

/// Whether the group can read what it imports, as one line per import that it cannot: the view is
/// missing, or the group lacks `SELECT` on it or `USAGE` on the exporter's schema.
fn import_problems(
    c: &mut impl GenericClient,
    m: &PlanModule,
    strict: &dyn Fn(&ViewRef) -> bool,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    // The server refuses a privilege question about a role that is not there.
    let role_there: bool = c
        .query_typed_one(
            "SELECT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = $1::text)",
            &[text(&m.group)],
        )
        .map_err(|e| db_text(&e))?
        .get(0);
    if !role_there && !m.imports.is_empty() {
        return Ok(vec![format!(
            "module {}: the group role {} does not exist: run `obop modules sql provision` as the owner role",
            m.module, m.group
        )]);
    }
    // One statement for all the imports of the module: the kind of each view and, for a view, what
    // the group may do with it. By oid, from the catalogue: a name cast to `regclass` needs the
    // right to look in the schema, which the pool's login role does not have.
    let schemas: Vec<String> = m.imports.iter().map(|i| i.schema.clone()).collect();
    let views: Vec<String> = m.imports.iter().map(|i| i.view.clone()).collect();
    let mut found: Vec<Option<(char, bool, bool)>> = vec![None; m.imports.len()];
    if !m.imports.is_empty() {
        let rows = c
            .query_typed(
                "SELECT u.ord::bigint, c.relkind::text, \
                        CASE WHEN c.relkind = 'v' THEN has_schema_privilege($1::text, n.oid, 'USAGE') END, \
                        CASE WHEN c.relkind = 'v' THEN has_table_privilege($1::text, c.oid, 'SELECT') END \
                   FROM unnest($2::text[], $3::text[]) WITH ORDINALITY AS u(s, v, ord) \
                   JOIN pg_namespace n ON n.nspname = u.s \
                   JOIN pg_class c ON c.relnamespace = n.oid AND c.relname = u.v",
                &[text(&m.group), texts(&schemas), texts(&views)],
            )
            .map_err(|e| db_text(&e))?;
        for r in rows {
            let at = usize::try_from(r.get::<_, i64>(0) - 1).unwrap_or(usize::MAX);
            let kind = r.get::<_, String>(1).chars().next().unwrap_or('?');
            let usage: Option<bool> = r.get(2);
            let select: Option<bool> = r.get(3);
            if let Some(slot) = found.get_mut(at) {
                *slot = Some((kind, usage.unwrap_or(false), select.unwrap_or(false)));
            }
        }
    }
    for (i, f) in m.imports.iter().zip(found) {
        let what = format!("module {}: the import {}.{}", m.module, i.schema, i.view);
        match f {
            None if strict(i) => out.push(format!(
                "{what} does not exist: the exporting module has not made it (run `obop migrate run`)"
            )),
            None => {}
            Some(('v', usage, select)) => {
                if !(usage && select) {
                    out.push(format!(
                        "{what} is not granted to {}: run `obop modules sql provision` as the owner role (or `obop migrate run`)",
                        m.group
                    ));
                }
            }
            Some((k, _, _)) => out.push(format!(
                "{what} is not a view (relkind {k:?}): an import is a view the exporter declared"
            )),
        }
    }
    Ok(out)
}

/// Check the catalogue against the plan, without changing anything: the exports are there and are
/// plain views of their own schema, and the groups can read their imports. `strict` false lets an
/// import or an export that does not exist yet pass (a plan before the steps that make it have
/// run). One line per problem.
pub fn check(
    c: &mut impl GenericClient,
    plan: &LinkPlan,
    strict: bool,
) -> Result<Vec<String>, String> {
    check_by(c, plan, &|_| !strict)
}

/// [`check`], strict for every module but those of `waiting`, the modules whose steps have not
/// all run on this database: an export of such a module, the typed reads it declares and an
/// import of one of its exports may not exist yet (the step that makes it is pending); one that
/// exists is checked fully. This is what a backup before `obop migrate run` asks (item 3 of the
/// module SQL lifecycle): a module at its latest step whose export is gone is still refused.
pub fn check_waiting(
    c: &mut impl GenericClient,
    plan: &LinkPlan,
    waiting: &[String],
) -> Result<Vec<String>, String> {
    check_by(c, plan, &|m| waiting.iter().any(|w| w == m))
}

/// The check, with `waits(module)` true for a module whose views may not exist yet.
fn check_by(
    c: &mut impl GenericClient,
    plan: &LinkPlan,
    waits: &dyn Fn(&str) -> bool,
) -> Result<Vec<String>, String> {
    let exporter_waits = |i: &ViewRef| {
        plan.modules
            .iter()
            .find(|m| m.schema == i.schema)
            .map_or_else(
                || waits(i.schema.strip_prefix("mod_").unwrap_or(&i.schema)),
                |m| waits(&m.module),
            )
    };
    let mut out = Vec::new();
    for m in &plan.modules {
        let strict = !waits(&m.module);
        let facts = export_facts(c, &m.schema, &m.exports)?;
        for (v, f) in m.exports.iter().zip(facts) {
            if strict || f.is_some() {
                out.extend(export_problems_of(c, &m.module, &m.schema, v, f)?);
            }
        }
        out.extend(import_problems(c, m, &|i| !exporter_waits(i))?);
        if !m.reads.is_empty() {
            let role_there: bool = c
                .query_typed_one(
                    "SELECT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = $1::text)",
                    &[text(&m.group)],
                )
                .map_err(|e| db_text(&e))?
                .get(0);
            if role_there {
                out.extend(crate::modread::check_reads(
                    c, &m.module, &m.schema, &m.group, &m.reads, strict,
                )?);
            } else if m.imports.is_empty() {
                out.push(format!(
                    "module {}: the group role {} does not exist: run `obop modules sql provision` as the owner role",
                    m.module, m.group
                ));
            }
        }
    }
    Ok(out)
}

/// What a sync changed, one line per change (a grant that was already there is not a change).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkSynced {
    pub granted: Vec<String>,
    pub revoked: Vec<String>,
    /// Imports whose view does not exist yet (only when the sync is not strict).
    pub waiting: Vec<String>,
}

/// Make the grants of the plan, on the transaction `c` (the owner role): for each import whose view
/// exists, `USAGE` on the exporter's schema and `SELECT` on the view; and revoke what a group holds
/// of another module's schema that is not a declared import. Then check the result: the
/// isolation of every group with its imports allowed, and the catalogue ([`check`]). Returns the
/// problems as an error, and the caller rolls back.
pub fn sync(
    c: &mut impl GenericClient,
    plan: &LinkPlan,
    strict: bool,
) -> Result<LinkSynced, String> {
    let mut done = LinkSynced::default();
    // A group or a schema that is not there yet is for `provision` to make; it is left alone.
    let mut live = Vec::new();
    for m in &plan.modules {
        let there: bool = c
            .query_one(
                "SELECT EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = $1::text) \
                    AND EXISTS (SELECT 1 FROM pg_roles WHERE rolname = $2::text)",
                &[&m.schema, &m.group],
            )
            .map_err(|e| db_text(&e))?
            .get(0);
        if there {
            live.push(m);
        }
    }
    for m in &live {
        // What the group holds of another module's schema.
        let held: Vec<(String, String, String)> = c
            .query(
                "SELECT n.nspname::text, c.relname::text, c.relkind::text \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname LIKE 'mod\\_%' AND n.nspname::text <> $2::text \
                   AND c.relkind IN ('r', 'p', 'v', 'm', 'f', 'S') \
                   AND CASE WHEN c.relkind = 'S' \
                            THEN has_sequence_privilege($1::text, c.oid, 'USAGE, SELECT, UPDATE') \
                            ELSE has_table_privilege($1::text, c.oid, \
                                   'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER') \
                                 OR has_any_column_privilege($1::text, c.oid, \
                                   'SELECT, INSERT, UPDATE, REFERENCES') END \
                 ORDER BY 1, 2",
                &[&m.group, &m.schema],
            )
            .map_err(|e| db_text(&e))?
            .iter()
            .map(|r| (r.get(0), r.get(1), r.get(2)))
            .collect();
        for (s, r, kind) in held {
            if m.imports.iter().any(|i| i.schema == s && i.view == r) {
                continue;
            }
            let stmt = if kind == "S" {
                format!(
                    "REVOKE ALL ON SEQUENCE {}.{} FROM {}",
                    quote(&s),
                    quote(&r),
                    quote(&m.group)
                )
            } else {
                format!(
                    "REVOKE ALL ON TABLE {}.{} FROM {}",
                    quote(&s),
                    quote(&r),
                    quote(&m.group)
                )
            };
            c.batch_execute(&stmt).map_err(|e| db_text(&e))?;
            done.revoked.push(format!("{s}.{r} from {}", m.group));
        }
        // A schema the group may use that it imports nothing from.
        let usable: Vec<String> = c
            .query(
                "SELECT n.nspname::text FROM pg_namespace n \
                 WHERE n.nspname LIKE 'mod\\_%' AND n.nspname::text <> $2::text \
                   AND has_schema_privilege($1::text, n.oid, 'USAGE') ORDER BY 1",
                &[&m.group, &m.schema],
            )
            .map_err(|e| db_text(&e))?
            .iter()
            .map(|r| r.get(0))
            .collect();
        for s in usable {
            if !m.imports.iter().any(|i| i.schema == s) {
                c.batch_execute(&format!(
                    "REVOKE ALL ON SCHEMA {} FROM {}",
                    quote(&s),
                    quote(&m.group)
                ))
                .map_err(|e| db_text(&e))?;
                done.revoked.push(format!("usage of {s} from {}", m.group));
            }
        }
        for i in &m.imports {
            match exists(c, &i.schema, &i.view)? {
                Some('v') => {
                    // What the group holds now, so that the report (and the security log line
                    // made from it) names a change and not a grant that was already there.
                    let r = c
                        .query_one(
                            "SELECT has_schema_privilege($1::text, n.oid, 'USAGE'), \
                                    has_table_privilege($1::text, c.oid, 'SELECT'), \
                                    has_table_privilege($1::text, c.oid, \
                                        'INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER') \
                                    OR has_any_column_privilege($1::text, c.oid, \
                                        'INSERT, UPDATE, REFERENCES') \
                             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                             WHERE n.nspname = $2::text AND c.relname = $3::text",
                            &[&m.group, &i.schema, &i.view],
                        )
                        .map_err(|e| db_text(&e))?;
                    let (usage, select, extra): (bool, bool, bool) = (r.get(0), r.get(1), r.get(2));
                    // `SELECT` and nothing more: a right that was added by hand goes first.
                    c.batch_execute(&format!(
                        "REVOKE ALL ON TABLE {s}.{v} FROM {g}; GRANT USAGE ON SCHEMA {s} TO {g}; GRANT SELECT ON {s}.{v} TO {g}",
                        s = quote(&i.schema),
                        v = quote(&i.view),
                        g = quote(&m.group),
                    ))
                    .map_err(|e| db_text(&e))?;
                    if extra {
                        done.revoked.push(format!(
                            "rights beyond select on {}.{} from {}",
                            i.schema, i.view, m.group
                        ));
                    }
                    if !(usage && select) {
                        done.granted
                            .push(format!("select on {}.{} to {}", i.schema, i.view, m.group));
                    }
                }
                None => done.waiting.push(format!(
                    "{}.{} is not there yet (for {})",
                    i.schema, i.view, m.module
                )),
                Some(_) => {} // `check` below says what it is
            }
        }
        // D99 Decision 18: the typed tables of the module's own models.
        crate::modread::sync_reads(c, &m.module, &m.schema, &m.group, &m.reads, &mut done)?;
    }
    let pairs = plan.pairs();
    let mut problems = Vec::new();
    for m in &live {
        problems.extend(isolation_problems_reads(
            c,
            &m.group,
            &pairs,
            false,
            &plan.allowed_imports(&m.group),
            &plan.allowed_reads(&m.group),
        )?);
    }
    problems.extend(check(c, plan, strict)?);
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    Ok(done)
}

/// The statements an operator can run by hand for the grants of the plan (`obop modules sql
/// provision --dry-run`): each is guarded by the view's existence, so that the script can be run
/// before the exporting module's steps have run and again after.
pub fn sync_sql_repeatable(plan: &LinkPlan) -> Vec<String> {
    let mut v = Vec::new();
    for m in &plan.modules {
        for i in &m.imports {
            v.push(format!(
                "DO $do$ BEGIN IF to_regclass('{s}.{w}') IS NOT NULL THEN GRANT USAGE ON SCHEMA {s} TO {g}; GRANT SELECT ON {s}.{w} TO {g}; END IF; END $do$",
                s = quote(&i.schema),
                w = quote(&i.view),
                g = quote(&m.group),
            ));
        }
    }
    v
}

#[cfg(test)]
#[path = "modlink_tests.rs"]
mod tests;
