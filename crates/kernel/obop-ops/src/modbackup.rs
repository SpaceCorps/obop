//! Module tables in a backup (D99, S3a): what `obop backup` and `obop restore` do for the schemas of
//! the native modules that own SQL. The reading and the loading are in `obop_storage::modbackup`;
//! this is what a backup and a restore decide.
//!
//! **A backup** takes the rows of every table of every module's schema that the module has not
//! declared `Derived` or `Cache`, in the same snapshot as the records, as pseudo-rows after them
//! (`sql.<schema>.<table>`), with a count and an md5 digest per table in the manifest. The
//! manifest also names each module and the step its schema was at. A backup of a database that
//! holds module tables, made without the module pool, is refused.
//!
//! **A restore** is in the order D99 decides: the records (one transaction, unchanged), then for
//! each module its schema (the module's steps 1 to k replayed without the statements that write
//! rows, so the tables exist exactly as the steps make them), then its rows (one transaction that
//! counts and digests every table and is kept only if they equal the backup's), then the grants of
//! the module's group role. Before anything is written, a restore checks that every module of the
//! backup is in the build and not newer than it, that the schema and the group role exist (made by
//! `obop modules sql provision`), and that the target holds no module table, or that `--force` was
//! given, which wipes the module's schema first.
//!
//! A restore touches the schema of a module only when the backup's manifest names that module. A
//! backup made before backups held module tables (it has no `modules` section), or by a build
//! without the module, holds nothing of its tables: the restore leaves that schema as it is, with
//! `--force` too, and says so.

use crate::backup::Manifest;
use obop_migrate::ddl::Policy;
use obop_migrate::{ModuleSteps, SqlKind};
use obop_storage::modbackup::{self, Chunk, ModuleExport, ModuleExportSpec, ModuleLoad};
use obop_storage::modlink::{Links, ModuleRole};
use obop_storage::modsql::{ModuleSqlPool, group_role_of};
use obop_storage::{Backend, DdlLimits, TableClass, TableFacts};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The stable code of the error for a restore whose records were restored but whose module
/// tables were not (all of them, or one, and the rows of that one are not in).
pub const MODULES_FAILED: &str = "restore_modules_failed";

/// How many rows a chunk of the restore holds.
const CHUNK: usize = 1000;

/// One module of the build: its steps and what it says about its tables.
#[derive(Clone)]
pub struct ModuleDef {
    pub steps: ModuleSteps,
    /// Tables the module declared, with their class. A table that is not listed is
    /// `Authoritative`.
    pub classes: Vec<(String, TableClass)>,
}

/// What a backup or a restore knows of the modules of the build (see the module text).
#[derive(Clone)]
pub struct ModuleBackup {
    modules: Vec<ModuleDef>,
    login_role: Option<String>,
    export: Option<ModuleExport>,
    lock_timeout_ms: u64,
    statement_timeout_ms: u64,
    records_only: bool,
    /// What the modules export and import (D99 Decision 17): a restore makes the grants between
    /// modules when every module's schema is back.
    links: Links,
}

impl std::fmt::Debug for ModuleBackup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleBackup")
            .field(
                "modules",
                &self
                    .modules
                    .iter()
                    .map(|m| m.steps.module.as_str())
                    .collect::<Vec<_>>(),
            )
            .field("login_role", &self.login_role)
            .field("can_export", &self.export.is_some())
            .finish()
    }
}

impl ModuleBackup {
    /// The modules of the build and the module login role the groups are named after
    /// (`OBOP_DB_MODULE_ROLE`; without it a restore grants nothing to a group role).
    pub fn new(modules: Vec<ModuleDef>, login_role: Option<String>) -> Self {
        let p = Policy::default();
        Self {
            modules,
            login_role,
            export: None,
            lock_timeout_ms: p.lock_timeout.as_millis() as u64,
            statement_timeout_ms: p.statement_timeout.as_millis() as u64,
            records_only: false,
            links: Links::default(),
        }
    }

    /// What the modules export and import (D99 Decision 17). A restore replays each module's
    /// steps, loads its rows and, when all of them are back, makes the grants between modules and
    /// checks them; the views are made by the steps and the grants are not in a backup.
    pub fn with_links(mut self, links: Links) -> Self {
        self.links = links;
        self
    }

    /// A restore that puts the records back and leaves the modules' schemas and rows out, and
    /// does not mind that the backup has them. For a rehearsal, which replays the schema itself
    /// from the steps (`gates::rehearse`).
    pub fn records_only() -> Self {
        let mut m = Self::new(Vec::new(), None);
        m.records_only = true;
        m
    }

    /// Give it the module pool, so that a backup can read the modules' rows. The pool's login
    /// role names the groups.
    pub fn with_pool(mut self, pool: ModuleSqlPool) -> Self {
        self.login_role = Some(pool.login_role().to_string());
        self.export = Some(ModuleExport {
            modules: self
                .modules
                .iter()
                .map(|d| ModuleExportSpec {
                    module: d.steps.module.clone(),
                    skip: d
                        .classes
                        .iter()
                        .filter(|(_, c)| *c != TableClass::Authoritative)
                        .map(|(t, _)| t.clone())
                        .collect(),
                })
                .collect(),
            pool,
        });
        self
    }

    pub fn modules(&self) -> &[ModuleDef] {
        &self.modules
    }

    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }

    pub(crate) fn export(&self) -> Option<&ModuleExport> {
        self.export.as_ref()
    }

    /// The limits a replayed step runs under, and the module's own session settings (time zone,
    /// date style, locale), so a step reads a time or a date as it did when `obop migrate run`
    /// made the schema (D99 Decision 5). The rows are not read under them: they go in under the
    /// fixed settings of the backup.
    fn limits(&self, def: &ModuleDef) -> DdlLimits {
        DdlLimits {
            session: def.steps.session,
            lock_timeout_ms: self.lock_timeout_ms,
            statement_timeout_ms: self.statement_timeout_ms,
        }
    }

    fn def(&self, module: &str) -> Option<&ModuleDef> {
        self.modules.iter().find(|d| d.steps.module == module)
    }

    fn group(&self, module: &str) -> Result<Option<String>, String> {
        match &self.login_role {
            Some(l) => group_role_of(l, module).map(Some),
            None => Ok(None),
        }
    }

    /// The role a replayed step of `module` runs for: its group and the imports it may reach. The
    /// exports are looked at only in the final check of the module (`exports` true): a replay
    /// passes through states in which a view is not made yet. `last_step` says the schema is at
    /// the build's last step, so every export must be there.
    fn role(
        &self,
        module: &str,
        exports: bool,
        last_step: bool,
    ) -> Result<Option<ModuleRole>, String> {
        let Some(group) = self.group(module)? else {
            return Ok(None);
        };
        Ok(Some(ModuleRole {
            group,
            imports: self
                .links
                .imports_of(module)
                .iter()
                .map(|v| v.qualified())
                .collect(),
            exports: if exports {
                self.links.exports_of(module)
            } else {
                Vec::new()
            },
            reads: self.links.read_allowances_of(module),
            last_step,
        }))
    }
}

/// What a manifest says about the module tables of a backup.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModulesManifest {
    /// The modules whose rows follow, in the order they were written.
    pub order: Vec<String>,
    /// The step each module's schema was at, from the version records in the backup.
    pub versions: BTreeMap<String, u32>,
    /// The tables whose rows are in the backup, with their count and digest.
    pub tables: Vec<TableFacts>,
    /// `schema.table` of the tables left out because their module declared them `Derived` or
    /// `Cache`.
    pub left_out: Vec<String>,
    pub sequences: usize,
}

impl ModulesManifest {
    pub(crate) fn is_empty(&self) -> bool {
        self.order.is_empty() && self.versions.is_empty() && self.tables.is_empty()
    }

    /// No step of any module had run and there is no row or sequence: nothing here needs
    /// PostgreSQL or a module's steps to be restored. `order` alone only says which modules the
    /// build had.
    pub(crate) fn holds_nothing(&self) -> bool {
        self.tables.is_empty() && self.sequences == 0 && self.versions.values().all(|v| *v == 0)
    }

    /// Whether the backup was made knowing `module`: what it holds of the module's tables (which
    /// may be nothing) is what they were.
    pub(crate) fn covers(&self, module: &str) -> bool {
        self.order.iter().any(|m| m == module)
    }

    /// The modules that a restore of what is held needs, for a refusal.
    fn named_modules(&self) -> String {
        let mut names: std::collections::BTreeSet<&str> = self
            .versions
            .iter()
            .filter(|(_, v)| **v > 0)
            .map(|(m, _)| m.as_str())
            .collect();
        if names.is_empty() {
            names = self.order.iter().map(String::as_str).collect();
        }
        names.into_iter().collect::<Vec<_>>().join(", ")
    }

    pub(crate) fn to_json(&self) -> J {
        json!({
            "order": self.order,
            "versions": self.versions,
            "tables": self.tables.iter().map(|t| json!({
                "schema": t.schema, "table": t.table, "rows": t.rows, "md5": t.md5,
            })).collect::<Vec<_>>(),
            "left_out": self.left_out,
            "sequences": self.sequences,
            "row_format": "whole-row text, DateStyle ISO MDY, TimeZone UTC, bytea hex",
        })
    }

    pub(crate) fn from_json(j: &J) -> Result<Self, String> {
        let bad = |what: &str| format!("the manifest's modules section has no usable {what}");
        let strings = |k: &str| -> Result<Vec<String>, String> {
            j[k].as_array()
                .ok_or_else(|| bad(k))?
                .iter()
                .map(|x| x.as_str().map(String::from).ok_or_else(|| bad(k)))
                .collect()
        };
        let mut tables = Vec::new();
        for t in j["tables"].as_array().ok_or_else(|| bad("tables"))? {
            let s = |k: &str| t[k].as_str().map(String::from).ok_or_else(|| bad(k));
            tables.push(TableFacts {
                schema: s("schema")?,
                table: s("table")?,
                rows: t["rows"].as_u64().ok_or_else(|| bad("rows"))?,
                md5: s("md5")?,
            });
        }
        Ok(ModulesManifest {
            order: strings("order")?,
            versions: j["versions"]
                .as_object()
                .ok_or_else(|| bad("versions"))?
                .iter()
                .map(|(k, v)| Ok((k.clone(), v.as_u64().ok_or_else(|| bad("versions"))? as u32)))
                .collect::<Result<_, String>>()?,
            tables,
            left_out: strings("left_out")?,
            sequences: j["sequences"].as_u64().unwrap_or(0) as usize,
        })
    }
}

/// What a restore did for one module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleRestored {
    pub module: String,
    /// The step the schema was replayed to.
    pub version: u32,
    /// The tables whose rows were put back and checked: count and digest equal the backup's.
    pub tables: Vec<TableFacts>,
    /// `Derived` and `Cache` tables of the module that exist and are empty: the module's job
    /// rebuilds the first kind, the second starts empty.
    pub left_empty: Vec<String>,
    /// The backup holds nothing of this module's tables, so nothing in its schema was changed.
    /// `version` is then the step the restored records name, which the schema may not be at.
    pub not_in_backup: bool,
}

/// The lines of a backup after the records, one at a time.
pub(crate) trait Source {
    /// The next line, parsed; `None` at the end marker.
    fn pull(&mut self) -> Result<Option<J>, String>;
    /// Give a line back, to be the next one pulled.
    fn push_back(&mut self, line: J);
}

fn stored_version(backend: &Arc<dyn Backend>, module: &str) -> Result<u32, String> {
    Ok(backend
        .get(obop_migrate::META_MODEL, &format!("sql-{module}"))?
        .and_then(|f| f.get("version").and_then(J::as_u64))
        .unwrap_or(0) as u32)
}

/// Everything a restore can find out before it writes, and refuse on.
pub(crate) fn preflight(
    backend: &Arc<dyn Backend>,
    modules: Option<&ModuleBackup>,
    manifest: &Manifest,
    force: bool,
) -> Result<(), String> {
    let empty = ModulesManifest::default();
    let mm = manifest.modules.as_ref().unwrap_or(&empty);
    if modules.is_some_and(|m| m.records_only) {
        return Ok(());
    }
    // Module tables live in PostgreSQL only. A target of another kind takes a backup that holds
    // none (the modules of the build have nothing to restore), and refuses one that holds some.
    if backend.kind() != "postgres" {
        if mm.holds_nothing() {
            return Ok(());
        }
        return Err(format!(
            "the backup holds module SQL ({}), and module tables can only be restored into PostgreSQL; this target is {} (D44, D99)",
            mm.named_modules(),
            backend.kind()
        ));
    }
    let Some(mb) = modules else {
        if !mm.holds_nothing() {
            return Err(format!(
                "the backup holds module SQL ({}), and this restore was given the steps of no module: restore it with the build that has these modules (D99)",
                mm.named_modules()
            ));
        }
        return Ok(());
    };
    for (name, k) in &mm.versions {
        let def = mb.def(name).ok_or_else(|| {
            format!(
                "the backup holds module {name} (at SQL step {k}), and this build has no such module; restore it with the build that has it"
            )
        })?;
        if *k > def.steps.latest() {
            return Err(format!(
                "the backup is from module {name} at SQL step {k}, newer than this build's step {}; restore it with the build that wrote it, or a newer one",
                def.steps.latest()
            ));
        }
    }
    // A module the backup does not cover is not touched, so there is nothing to ask of it.
    for def in mb.modules().iter().filter(|d| mm.covers(&d.steps.module)) {
        let (name, schema) = (&def.steps.module, &def.steps.schema);
        let k = mm.versions.get(name).copied().unwrap_or(0);
        let group = mb.group(name)?;
        // Without the login role no group role is named, so the grants and the isolation check
        // after the replay would be skipped without a word. `migrate run` refuses in the same
        // state; a restore fails closed too.
        if k > 0 && group.is_none() {
            return Err(format!(
                "module {name}: the module login role is not named (OBOP_DB_MODULE_ROLE), so a restore could not grant its group role or check isolation; set it, then restore"
            ));
        }
        // A time zone the server does not list would make the replayed steps run under what
        // PostgreSQL makes of the word, and `migrate run` refuses it for the same reason.
        if k > 0
            && let Some(zone) = backend.module_unlisted_time_zone(&def.steps.session)?
        {
            return Err(format!(
                "module {name}: declares the time zone {zone:?}, which this database server does not list in pg_timezone_names: nothing was restored"
            ));
        }
        let facts = backend.module_schema_facts(schema, &[], group.as_deref())?;
        if facts.exists {
            let held = backend.module_tables(schema)?;
            if !held.is_empty() && !force {
                return Err(format!(
                    "the target database is not empty (the schema {schema} holds {} relations). Restore into an empty database, or pass --force to replace its contents",
                    held.len()
                ));
            }
        } else if k > 0 {
            return Err(format!(
                "module {name}: the schema {schema} does not exist in the target database. Make the module's schema and roles first with `obop modules sql provision` (the owner role), then restore"
            ));
        }
        if k > 0 && facts.group_exists == Some(false) {
            return Err(format!(
                "module {name}: the group role {} does not exist in the target. Make it with `obop modules sql provision` (the owner role), then restore",
                group.as_deref().unwrap_or("?")
            ));
        }
    }
    Ok(())
}

/// The failure of a replayed step: its number and name, the error, and (D99 Decision 18) the hint
/// of the migrator when the step failed because the read view of a typed model is not there.
fn replay_failed(step: &obop_migrate::modsteps::SqlStep, e: &str) -> String {
    format!(
        "step {:04} ({}): {e}{}",
        step.version,
        step.name,
        step.missing_read_view_hint(e).unwrap_or_default()
    )
}

fn failed(module: &str, e: &str, records: usize) -> String {
    // A step that reads the view of a typed model fails when the model has no table in the target
    // (the hint of `SqlStep::missing_read_view_hint`, which the replay adds, names the command):
    // `--force` writes the schema again and fails the same way, so the message says what to do
    // first.
    let tail = if e.contains(obop_migrate::modsteps::LAYOUT_APPLY_COMMAND) {
        "the model that a step reads has no table in this database: declare the model so that the app makes its empty table, or run `obop storage layout apply MODEL`, then run the same command again with --force"
    } else {
        "run the same command again with --force, which wipes the module's schema and writes it again"
    };
    format!(
        "{MODULES_FAILED}: the {records} records are restored, but module {module} could not be: {e}. Its tables are not complete; {tail}"
    )
}

/// The second phase of a restore: for each module, its schema and its rows. `records` is for the
/// message of a failure. The records were restored before this.
pub(crate) fn restore(
    backend: &Arc<dyn Backend>,
    modules: Option<&ModuleBackup>,
    manifest: &Manifest,
    force: bool,
    records: usize,
    src: &mut dyn Source,
) -> Result<Vec<ModuleRestored>, String> {
    let empty = ModulesManifest::default();
    let mm = manifest.modules.as_ref().unwrap_or(&empty);
    let mut done = Vec::new();
    if modules.is_some_and(|m| m.records_only) {
        while let Some(j) = src.pull()? {
            if !j["m"].as_str().is_some_and(modbackup::is_pseudo) {
                src.push_back(j);
                break;
            }
        }
        return Ok(done);
    }
    // A target that is not PostgreSQL got past the preflight only with a backup that holds no
    // module SQL: there is nothing to restore, and its modules' schemas cannot be asked about.
    if let Some(mb) = modules.filter(|_| backend.kind() == "postgres") {
        // The modules whose rows are in the stream go first, in its order; then the others.
        let mut order: Vec<&ModuleDef> = Vec::new();
        for id in &mm.order {
            if let Some(d) = mb.def(id)
                && !order.iter().any(|o| o.steps.module == *id)
            {
                order.push(d);
            }
        }
        for d in mb.modules() {
            if !order.iter().any(|o| o.steps.module == d.steps.module) {
                order.push(d);
            }
        }
        // --force: every module the backup covers is wiped before any is replayed, the last of
        // the order first. A view of one covered module that reads another (D99 Decision 17) goes
        // with the wipe and is made again when its module is replayed, which happens after the
        // module it reads; a view of a module the backup does not cover is not dropped: the wipe
        // is refused, and nothing is replayed.
        if force {
            let covered: Vec<String> = order
                .iter()
                .filter(|d| mm.covers(&d.steps.module))
                .map(|d| d.steps.schema.clone())
                .collect();
            for d in order.iter().rev().filter(|d| mm.covers(&d.steps.module)) {
                backend
                    .module_wipe(&d.steps.schema, &covered)
                    .map_err(|e| failed(&d.steps.module, &e, records))?;
            }
        }
        // D99 Decision 18: a step of a module may read the view of one of its own typed models
        // (`{schema}._own_<model>`), so the views and the grants of the reads are made before the
        // steps are replayed (the wipe above took the views with the schemas). A model that is not
        // typed in the target is waiting, not a failure: the records were restored into the layout
        // the target has.
        if let Some(login) = &mb.login_role
            && mb.links.modules().iter().any(|d| !d.reads.is_empty())
        {
            let plan = mb
                .links
                .plan(login)
                .map_err(|e| failed("(reads)", &e, records))?;
            backend
                .module_links_sync(&plan, false)
                .map_err(|e| failed("(reads)", &e, records))?;
        }
        for def in order {
            let name = def.steps.module.clone();
            if let Some(r) =
                one(backend, mb, def, mm, src).map_err(|e| failed(&name, &e, records))?
            {
                done.push(r);
            }
        }
        // Every module's schema is back: the grants between modules, which a backup does not
        // hold, are made and checked (D99 Decision 17). Only when the backup covers all the
        // modules that take part: a restore of some does not guess at the others.
        if let Some(login) = &mb.login_role
            && !mb.links.modules().is_empty()
            && mb
                .links
                .modules()
                .iter()
                .filter(|d| mb.def(&d.module).is_some())
                .all(|d| done.iter().any(|r| r.module == d.module))
        {
            let plan = mb
                .links
                .plan(login)
                .map_err(|e| failed("(links)", &e, records))?;
            // A module restored from an older step has not made every view yet: `obop migrate
            // run` does, and grants then; until then a missing view is not a failure.
            let current = mb.modules().iter().all(|d| {
                !mb.links
                    .modules()
                    .iter()
                    .any(|l| l.module == d.steps.module)
                    || done
                        .iter()
                        .any(|r| r.module == d.steps.module && r.version == d.steps.latest())
            });
            backend
                .module_links_sync(&plan, current)
                .map_err(|e| failed("(links)", &e, records))?;
        }
    }
    // Nothing of the module rows may be left unread: a row that was not put back is a loss.
    if let Some(j) = src.pull()? {
        if let Some(m) = j["m"].as_str()
            && modbackup::is_pseudo(m)
        {
            return Err(failed(
                m.split('.').nth(1).unwrap_or("?"),
                &format!("the backup has rows for {m} and nothing in this build owns them"),
                records,
            ));
        }
        src.push_back(j);
    }
    Ok(done)
}

fn one(
    backend: &Arc<dyn Backend>,
    mb: &ModuleBackup,
    def: &ModuleDef,
    mm: &ModulesManifest,
    src: &mut dyn Source,
) -> Result<Option<ModuleRestored>, String> {
    let (name, schema) = (&def.steps.module, &def.steps.schema);
    // What the backup does not hold, a restore does not wipe, replay or load.
    if !mm.covers(name) {
        let version = stored_version(backend, name)?;
        if version == 0 && backend.module_tables(schema)?.is_empty() {
            return Ok(None);
        }
        return Ok(Some(ModuleRestored {
            module: name.clone(),
            version,
            tables: Vec::new(),
            left_empty: Vec::new(),
            not_in_backup: true,
        }));
    }
    let group = mb.role(name, false, false)?;
    // (With --force the schema was wiped before, also when it holds no relation: a restore that
    // failed early leaves types or functions, and the steps would not run over them.)
    let k = stored_version(backend, name)?;
    if k == 0 {
        return Ok(None);
    }
    if k > def.steps.latest() {
        return Err(format!(
            "its schema is at SQL step {k}, newer than this build's step {}",
            def.steps.latest()
        ));
    }
    // The steps of this build must be the steps the backup says were run: an applied step whose
    // text changed would make another schema than the one the rows were read from.
    let ledger = obop_migrate::ledger::read_all(&**backend)?;
    for step in def.steps.steps.iter().filter(|s| s.version <= k) {
        let id = obop_migrate::ledger::sql_id(name, step.version);
        if let Some(row) = ledger.iter().find(|e| e.id == id)
            && row.checksum != step.checksum()
        {
            return Err(format!(
                "step {:04} ({}) of this build is not the step the backup ran (its checksum differs from the ledger row {id}); restore with the build that wrote the backup",
                step.version, step.name
            ));
        }
    }
    // The schema: the steps 1 to k, without the statements that write rows, under the module's
    // session as `obop migrate run` ran them.
    let limits = mb.limits(def);
    for step in def.steps.steps.iter().filter(|s| s.version <= k) {
        let texts = step.schema_texts();
        match step.kind {
            SqlKind::Sql => {
                if !texts.is_empty() {
                    backend
                        .module_ddl_step(schema, &texts, &[], &limits, group.as_ref())
                        .map_err(|e| replay_failed(step, &e))?;
                }
            }
            SqlKind::SqlConcurrent => {
                for t in &texts {
                    backend
                        .module_ddl_statement(schema, t, &limits)
                        .map_err(|e| replay_failed(step, &e))?;
                }
            }
            other => {
                return Err(format!(
                    "step {:04} ({}) is of a kind this build cannot replay ({})",
                    step.version,
                    step.name,
                    other.as_str()
                ));
            }
        }
    }
    // The rows.
    let job = ModuleLoad {
        schema: schema.clone(),
        expect: mm
            .tables
            .iter()
            .filter(|t| t.schema == *schema)
            .cloned()
            .collect(),
    };
    let mut queued: std::collections::VecDeque<Chunk> = Default::default();
    let mut rows: Option<(String, Vec<String>)> = None;
    let mut over = false;
    let mut next = || -> Result<Option<Chunk>, String> {
        loop {
            if let Some(c) = queued.pop_front() {
                return Ok(Some(c));
            }
            if over {
                return Ok(None);
            }
            let Some(j) = src.pull()? else {
                over = true;
                flush(&mut rows, &mut queued);
                continue;
            };
            let model = j["m"].as_str().unwrap_or("").to_string();
            let own = modbackup::split_pseudo(&model).filter(|(s, _)| *s == schema.as_str());
            let Some((_, table)) = own else {
                src.push_back(j);
                over = true;
                flush(&mut rows, &mut queued);
                continue;
            };
            if table == modbackup::SEQUENCE {
                flush(&mut rows, &mut queued);
                queued.push_back(Chunk::Sequence {
                    name: j["i"].as_str().unwrap_or("").to_string(),
                    last: j["d"]["last"]
                        .as_i64()
                        .ok_or("a sequence has no position")?,
                    called: j["d"]["called"]
                        .as_bool()
                        .ok_or("a sequence has no position")?,
                });
                continue;
            }
            let text = j["d"]["row"]
                .as_str()
                .ok_or("a module row has no text")?
                .to_string();
            if rows.as_ref().is_some_and(|(t, _)| t != table) {
                flush(&mut rows, &mut queued);
            }
            let r = rows.get_or_insert_with(|| (table.to_string(), Vec::new()));
            r.1.push(text);
            if r.1.len() >= CHUNK {
                flush(&mut rows, &mut queued);
            }
        }
    };
    let tables = backend.module_load(&job, &mut next)?;
    // The grants of the module's group role, and the check that it still reaches its own schema
    // and nothing more.
    let group = mb.role(name, true, k == def.steps.latest())?;
    backend.module_ddl_step(schema, &[], &[], &limits, group.as_ref())?;
    let left_empty = def
        .classes
        .iter()
        .filter(|(_, c)| *c != TableClass::Authoritative)
        .map(|(t, c)| format!("{schema}.{t} ({})", c.as_str()))
        .collect();
    Ok(Some(ModuleRestored {
        module: name.clone(),
        version: k,
        tables,
        left_empty,
        not_in_backup: false,
    }))
}

fn flush(rows: &mut Option<(String, Vec<String>)>, queued: &mut std::collections::VecDeque<Chunk>) {
    if let Some((table, rows)) = rows.take() {
        queued.push_back(Chunk::Rows { table, rows });
    }
}

#[cfg(test)]
mod tests;
