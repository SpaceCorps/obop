//! Module-owned SQL migration steps (D99, S2): what a native module declares, the checks on it, and
//! how the migrator runs it with the gates of D73.
//!
//! A native module that owns SQL (`NativeModule::declares_sql`) lists its steps in
//! `NativeModule::migrations`, in order. The step's number is its place in that list, counted from
//! 1 with no gaps, and the module's schema version is the number of the last step that ran. Each
//! step is SQL text (normally an `include_str!` of a file `sql/NNNN_<what>.sql` of the module's
//! crate) that has passed the lint of [`crate::sqllint`].
//!
//! **The ledger.** Every step that runs leaves a row in the migration ledger (`obop_migration`,
//! [`ledger`]) with the id `sql/<module>/<NNNN>`, `module` the module's id and `kind` `sql`, the
//! SHA-256 of the step's definition, who ran it, the database role it ran under, the backup that
//! preceded the run and how long it took. The module's version is one record, `obop_meta/sql-<module>`.
//! A step whose text changed after it ran (drift) stops the server from starting and is reported
//! by `obop migrate verify`, exactly as for a step of obop's own.
//!
//! **Atomicity.** A step of kind [`SqlKind::Sql`] runs all its statements, writes its ledger row and
//! moves the module's version in ONE PostgreSQL transaction (`Backend::module_ddl_step`): a failure
//! leaves nothing of the step. A step of kind [`SqlKind::SqlConcurrent`] (D99 amends D59 for these)
//! runs one statement per transaction, because `CREATE INDEX CONCURRENTLY` cannot run in one. It
//! writes a `partial` ledger row first, runs its statements, and writes `applied` and the version
//! in one transaction at the end. If the process dies in between, the ledger says `partial` and the
//! next run resumes the step from its first statement, so each statement is written to be run again
//! (the lint requires `IF NOT EXISTS` and `IF EXISTS`). Before it runs, an index that an earlier
//! `CONCURRENTLY` build left invalid in the module's schema is dropped.
//!
//! **The edited-step rule** of D73 holds for both kinds: the checksum is over the step's kind, name,
//! class, tables and the normalised text of its SQL, and an applied step whose checksum differs from
//! its row is drift.
//!
//! **The session.** A step runs under the module's [`SqlSession`] (time zone, date style and the
//! fixed settings of D99 Decision 5), as the module's calls do, so a time or a date written in a
//! step is read the same way whatever the operator's connection is configured with.
//!
//! **The role.** The steps run on the connection that runs the migrator. For `obop migrate run` that
//! is the owner role (`--db` its address). The ledger row names `current_user`. The group role of S1
//! receives its grants in the same transaction as the step (`GRANT ... ON ALL TABLES IN SCHEMA`),
//! so a table that this role did not make still reaches the module role. A server that migrates
//! itself at start (`--auto-migrate`) needs to be connected as the owner role to run module steps.

use crate::ddl::{self, Policy};
use crate::ledger::{self, Class, Entry, Status as EntryStatus};
use crate::sqllint::{self, SqlKind, Statement};
use crate::{Drift, Migrator, RunOptions, RunReport, Verify};
use obop_storage::ModuleRole;
use obop_storage::modsql::SqlSession;
use obop_storage::{DdlLimits, Fields, Op, SchemaFacts};
use serde_json::Value as J;
use std::time::Instant;

/// The ledger `kind` of a module's SQL step.
pub const KIND: &str = "sql";

/// One step as the module's author writes it. The version is its place in the list. It is made
/// with `sql` or `concurrent` and the builder methods, never by a struct literal: its fields are
/// private so that the API can grow without a bump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleMigration {
    /// A short name for the plan and the ledger: what the step does.
    pub(crate) name: &'static str,
    /// The SQL text. `{schema}` is the module's schema.
    pub(crate) sql: &'static str,
    pub(crate) kind: SqlKind,
    /// Expand, backfill or contract (ENGINEERING 4.3).
    pub(crate) class: Class,
    /// The previous release keeps serving against the schema this step leaves. A step that is not
    /// must say it needs downtime.
    pub(crate) compat_n_minus_1: bool,
    pub(crate) downtime: bool,
    /// The tables of the module's schema that the step reads or writes at scale, for the plan's
    /// row counts (`sql_tables`) and the window rule. Bare names, without the schema.
    pub(crate) tables: &'static [&'static str],
}

impl ModuleMigration {
    /// A transactional step.
    pub const fn sql(name: &'static str, sql: &'static str) -> Self {
        Self {
            name,
            sql,
            kind: SqlKind::Sql,
            class: Class::Expand,
            compat_n_minus_1: true,
            downtime: false,
            tables: &[],
        }
    }

    /// A step that runs one statement per transaction and can be resumed.
    pub const fn concurrent(name: &'static str, sql: &'static str) -> Self {
        let mut m = Self::sql(name, sql);
        m.kind = SqlKind::SqlConcurrent;
        m
    }

    pub const fn class(mut self, c: Class) -> Self {
        self.class = c;
        self
    }

    pub const fn tables(mut self, t: &'static [&'static str]) -> Self {
        self.tables = t;
        self
    }

    /// Not compatible with the previous release: the service must be stopped.
    pub const fn needs_downtime(mut self) -> Self {
        self.compat_n_minus_1 = false;
        self.downtime = true;
        self
    }
}

/// A step that has passed the lint.
#[derive(Debug, Clone)]
pub struct SqlStep {
    pub module: String,
    pub schema: String,
    pub version: u32,
    pub name: &'static str,
    pub kind: SqlKind,
    pub class: Class,
    /// What the statements cost, the worst of them (`ddl::classify`).
    pub ddl: ddl::Class,
    pub compat_n_minus_1: bool,
    pub downtime: bool,
    pub tables: Vec<String>,
    /// The imports of other modules the step's text names (`schema.view`), for the hint of a
    /// step that fails because the view is not there yet. Not part of the checksum.
    pub reads: Vec<String>,
    pub statements: Vec<Statement>,
    digest: String,
}

/// The command that gives a typed model its table, and with it the read view `_own_<model>` that
/// a step may read (D99 Decision 18). A step that fails because the view is not there says it
/// ([`SqlStep::missing_read_view_hint`]), in a run of the migrator and in the replay of a restore,
/// and `obop-ops` recognises the failure of a restore by this text.
pub const LAYOUT_APPLY_COMMAND: &str = "obop storage layout apply MODEL";

impl SqlStep {
    /// What to add to the error `e` of this step when it failed because the read view of one of the
    /// module's own typed models is not there (the model has no table in this database): the
    /// views the step reads, and the command that makes the table. `None` for any other failure.
    pub fn missing_read_view_hint(&self, e: &str) -> Option<String> {
        if !(e.contains("does not exist") || e.contains("42P01")) {
            return None;
        }
        let prefix = format!("{}._own_", crate::sqllint::SELF_SCHEMA);
        let own: Vec<&str> = self
            .reads
            .iter()
            .filter(|r| r.starts_with(&prefix))
            .map(String::as_str)
            .collect();
        if own.is_empty() {
            return None;
        }
        // D99 Decision 18: the view of a model that is not on the typed layout is not made.
        Some(format!(
            "; the step reads {}, the view of a typed model of this module: it exists only when the model has its own table (`{LAYOUT_APPLY_COMMAND}` makes it) and `obop migrate run` has made the view, which it does before the module's steps",
            own.join(", ")
        ))
    }

    /// SHA-256 of the step's definition, hex: what the ledger records and compares.
    pub fn checksum(&self) -> String {
        let text = format!(
            "obop-step/v1\nmodule={}\nstep={:04}\nkind={}\nname={}\nclass={}\ntables={}\nsql={}\n",
            self.module,
            self.version,
            self.kind.as_str(),
            self.name,
            self.class.as_str(),
            self.tables.join(","),
            self.digest,
        );
        ledger::sha256_hex(text.as_bytes())
    }

    /// The statements that make or change objects, as the database gets them (`{schema}`
    /// replaced), without those that only write rows: what a restore replays, because the rows
    /// come from the backup (D99, S3a).
    pub fn schema_texts(&self) -> Vec<String> {
        self.statements
            .iter()
            .filter(|s| !s.writes_rows)
            .map(|s| s.text.replace("{schema}", &self.schema))
            .collect()
    }

    /// The statements as the database gets them: `{schema}` replaced.
    pub fn texts(&self) -> Vec<String> {
        self.statements
            .iter()
            .map(|s| s.text.replace("{schema}", &self.schema))
            .collect()
    }
}

/// All the steps of one module, linted and numbered.
#[derive(Debug, Clone)]
pub struct ModuleSteps {
    pub module: String,
    pub schema: String,
    pub steps: Vec<SqlStep>,
    /// What the module's statements run under (D99 Decision 5): the steps run under it too. It
    /// is not part of a step's checksum.
    pub session: SqlSession,
}

impl ModuleSteps {
    /// Lint and number a module's steps. The error says which module and step and lists every
    /// problem the lint found, one per line.
    pub fn new(module: &str, migrations: &[ModuleMigration]) -> Result<ModuleSteps, String> {
        Self::new_linked(module, migrations, &[])
    }

    /// [`ModuleSteps::new`] for a module that declares imports (D99 Decision 17): `imports` are
    /// the views of other modules it may read, each as the exporter's schema and the view. The
    /// steps that name one are noted (`SqlStep::reads`), so that a step that fails because the
    /// exporting module's step has not run yet can say so.
    pub fn new_linked(
        module: &str,
        migrations: &[ModuleMigration],
        imports: &[(String, String)],
    ) -> Result<ModuleSteps, String> {
        let schema = format!("mod_{module}");
        if module.is_empty()
            || module.len() > 40
            || !module.starts_with(|c: char| c.is_ascii_lowercase())
            || module.contains("__")
            || !module
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return Err(format!("the module id {module:?} cannot name a schema"));
        }
        let mut steps = Vec::new();
        let mut errors = Vec::new();
        for (i, m) in migrations.iter().enumerate() {
            let version = i as u32 + 1;
            if !m.compat_n_minus_1 && !m.downtime {
                errors.push(format!(
                    "migration {version:04} ({}): not compatible with the previous release; declare downtime or make it expand-only",
                    m.name
                ));
            }
            for t in m.tables {
                if t.is_empty()
                    || !t
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                {
                    errors.push(format!(
                        "migration {version:04} ({}): the table name {t:?} must be a bare name in lowercase letters, digits and underscores",
                        m.name
                    ));
                }
            }
            match sqllint::lint_linked(module, imports, m.sql, m.kind) {
                Ok(statements) => {
                    let lowered = m.sql.to_lowercase();
                    let reads: Vec<String> = imports
                        .iter()
                        .map(|(s, v)| format!("{s}.{v}"))
                        .filter(|q| lowered.contains(q.as_str()))
                        .collect();
                    let ddl = statements
                        .iter()
                        .map(|s| s.class)
                        .max()
                        .unwrap_or(ddl::Class::None);
                    steps.push(SqlStep {
                        module: module.to_string(),
                        schema: schema.clone(),
                        version,
                        name: m.name,
                        kind: m.kind,
                        class: m.class,
                        ddl,
                        compat_n_minus_1: m.compat_n_minus_1,
                        downtime: m.downtime,
                        tables: m.tables.iter().map(|t| t.to_string()).collect(),
                        reads,
                        statements,
                        digest: ledger::sha256_hex(sqllint::normalise(m.sql).as_bytes()),
                    });
                }
                Err(problems) => {
                    for p in problems {
                        errors.push(format!("migration {version:04} ({}): {p}", m.name));
                    }
                }
            }
        }
        if errors.is_empty() {
            Ok(ModuleSteps {
                module: module.to_string(),
                schema,
                steps,
                session: SqlSession::new(),
            })
        } else {
            Err(errors.join("\n"))
        }
    }

    /// The session settings the module declared, for its steps to run under.
    pub fn with_session(mut self, session: SqlSession) -> ModuleSteps {
        self.session = session;
        self
    }

    pub fn latest(&self) -> u32 {
        self.steps.len() as u32
    }
}

/// Where one module stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleStatus {
    pub module: String,
    pub stored: u32,
    pub latest: u32,
    pub pending: Vec<(u32, &'static str)>,
    /// The database is newer than this build, for this module.
    pub ahead: bool,
}

impl ModuleStatus {
    pub fn describe(&self) -> String {
        let mut s = format!(
            "module {}: sql step {} of {}",
            self.module, self.stored, self.latest
        );
        if self.ahead {
            s.push_str("; the database is NEWER than this build");
        } else if self.pending.is_empty() {
            s.push_str("; up to date");
        } else {
            s.push_str(&format!("; {} step(s) pending", self.pending.len()));
        }
        s
    }
}

/// A pending step of a module in a plan.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanModuleStep {
    pub module: String,
    pub version: u32,
    pub name: String,
    /// `sql` or `sql_concurrent`.
    pub kind: String,
    pub class: Class,
    pub ddl: ddl::Class,
    pub compat_n_minus_1: bool,
    pub downtime: bool,
    pub checksum: String,
    /// The tables the step names and how many rows each holds now (`sql_tables`).
    pub sql_tables: Vec<(String, u64)>,
    /// A long-lock statement on a table above `ddl::WINDOW_ROWS` rows: runs only with `--window`.
    pub needs_window: bool,
}

fn is_lock_timeout(e: &str) -> bool {
    e.contains("lock timeout") || e.contains("55P03")
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

impl Migrator {
    /// The modules' steps this migrator runs after obop's own.
    pub fn with_module_steps(mut self, modules: Vec<ModuleSteps>) -> Migrator {
        self.modules = modules;
        self
    }

    /// The module login role (`OBOP_DB_MODULE_ROLE`): its group role for each module receives the
    /// grants at the end of each step, and a step is refused when that group does not exist.
    pub fn with_module_login(mut self, login: Option<String>) -> Migrator {
        self.module_login = login;
        self
    }

    /// Other time limits and retries for module DDL (tests).
    pub fn with_ddl_policy(mut self, policy: Policy) -> Migrator {
        self.policy = policy;
        self
    }

    /// The modules this migrator knows steps of.
    pub fn module_steps(&self) -> &[ModuleSteps] {
        &self.modules
    }

    /// What the modules declare they export and import (D99 Decision 17). The declarations are
    /// checked before a run writes anything, a step of an importer may name its imports, and when
    /// the steps have run the grants between modules are made and the catalogue is checked.
    pub fn with_module_links(mut self, links: obop_storage::modlink::Links) -> Migrator {
        self.links = links;
        self
    }

    /// The declared links.
    pub fn module_links(&self) -> &obop_storage::modlink::Links {
        &self.links
    }

    /// The role a step of `module` runs for: its group, the imports it may reach and the exports it
    /// must keep. `last` is true for the module's last step.
    fn role_of(&self, module: &str, last: bool) -> Result<Option<ModuleRole>, String> {
        let Some(group) = self.group_of(module)? else {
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
            exports: self.links.exports_of(module),
            reads: self.links.read_allowances_of(module),
            last_step: last,
        }))
    }

    /// The grants between modules, made when the steps have run (D99 Decision 17): `SELECT` on each
    /// declared import for the importer's group, a revoke of what a group holds of another
    /// module's schema that is not declared, and the check that every declared export is a plain
    /// view of its own schema and every group still reaches only its own schema and its imports.
    /// One transaction; nothing is kept when anything fails. Not run in a dry run, nor without the
    /// module login role (`module_problems` refused such a run before it began, for a module with
    /// steps to run), nor for a build whose modules declare no SQL.
    pub(crate) fn sync_links(
        &self,
        opts: &RunOptions,
        report: &mut RunReport,
    ) -> Result<(), String> {
        if opts.dry_run {
            return Ok(());
        }
        report.module_links.extend(self.sync_module_links()?);
        Ok(())
    }

    /// The reads of the modules' own typed models (D99 Decision 18), made before any module step
    /// runs: a step may create a view over `{schema}._own_<model>`, so the view and the grants
    /// must be there first. The same transaction as [`sync_module_links`], not strict (a model
    /// that is not typed yet is reported, and a step that needs it fails with the hint). Not run
    /// in a dry run, nor when no module declares a read.
    ///
    /// [`sync_module_links`]: Migrator::sync_module_links
    pub(crate) fn sync_reads_first(
        &self,
        opts: &RunOptions,
        report: &mut RunReport,
    ) -> Result<(), String> {
        if opts.dry_run
            || self.backend.kind() != "postgres"
            || self.links.modules().iter().all(|m| m.reads.is_empty())
        {
            return Ok(());
        }
        let Some(login) = &self.module_login else {
            return Ok(());
        };
        let declared = self.links.problems();
        if !declared.is_empty() {
            return Err(declared.join("; "));
        }
        let plan = self.links.plan(login)?;
        let done = self.backend.module_links_sync(&plan, false).map_err(|e| {
            format!("the reads of the modules' own typed models (D99 Decision 18) could not be made: {e}")
        })?;
        report.module_links.extend(
            done.granted
                .into_iter()
                .map(|g| format!("granted {g}"))
                .chain(done.revoked.into_iter().map(|r| format!("revoked {r}")))
                .chain(done.waiting.into_iter().map(|w| format!("waiting: {w}"))),
        );
        Ok(())
    }

    /// The grants between modules (D99 Decision 17), made now: the declarations are checked, then
    /// `SELECT` on each declared import for the importer's group is granted, what a group holds of
    /// another module's schema beyond its imports is revoked, and every declared export and import
    /// is checked in the catalogue. One transaction on the owner role's connection; nothing is kept
    /// when anything is wrong. Idempotent. Nothing happens for a build with no module that owns
    /// SQL, on a database that is not PostgreSQL, or without the module login role. `obop migrate
    /// run` calls it at the end of every run, also when no step was pending. One line per change.
    pub fn sync_module_links(&self) -> Result<Vec<String>, String> {
        if self.links.modules().is_empty() || self.backend.kind() != "postgres" {
            return Ok(Vec::new());
        }
        let Some(login) = &self.module_login else {
            return Ok(Vec::new());
        };
        let declared = self.links.problems();
        if !declared.is_empty() {
            return Err(declared.join("; "));
        }
        let plan = self.links.plan(login)?;
        let done = self.backend.module_links_sync(&plan, true).map_err(|e| {
            format!(
                "the grants between modules (D99 Decision 17) could not be made, and the module steps that ran are kept: {e}"
            )
        })?;
        Ok(done
            .granted
            .into_iter()
            .map(|g| format!("granted {g}"))
            .chain(done.revoked.into_iter().map(|r| format!("revoked {r}")))
            .collect())
    }

    fn group_of(&self, module: &str) -> Result<Option<String>, String> {
        match &self.module_login {
            Some(l) => obop_storage::modsql::group_role_of(l, module).map(Some),
            None => Ok(None),
        }
    }

    fn limits(&self, session: SqlSession) -> DdlLimits {
        DdlLimits {
            session,
            lock_timeout_ms: self.policy.lock_timeout.as_millis() as u64,
            statement_timeout_ms: self.policy.statement_timeout.as_millis() as u64,
        }
    }

    /// The version record of a module (`obop_meta/sql-<module>`), 0 when it has none.
    pub fn module_stored(&self, module: &str) -> Result<u32, String> {
        Ok(self
            .backend
            .get(crate::META_MODEL, &format!("sql-{module}"))?
            .and_then(|f| f.get("version").and_then(J::as_u64))
            .unwrap_or(0) as u32)
    }

    pub fn module_status(&self) -> Result<Vec<ModuleStatus>, String> {
        let mut out = Vec::new();
        for m in &self.modules {
            let stored = self.module_stored(&m.module)?;
            out.push(ModuleStatus {
                module: m.module.clone(),
                stored,
                latest: m.latest(),
                pending: m
                    .steps
                    .iter()
                    .filter(|s| s.version > stored)
                    .map(|s| (s.version, s.name))
                    .collect(),
                ahead: stored > m.latest(),
            });
        }
        Ok(out)
    }

    /// The steps of modules that have not run: `(module, version, name)`.
    pub(crate) fn module_pending(&self) -> Result<Vec<(String, u32, &'static str)>, String> {
        let mut out = Vec::new();
        for st in self.module_status()? {
            for (v, n) in st.pending {
                out.push((st.module.clone(), v, n));
            }
        }
        Ok(out)
    }

    fn stamp_module(&self, s: &SqlStep) -> Op {
        let mut f = Fields::new();
        f.insert("version".into(), J::from(s.version));
        f.insert("module".into(), J::from(s.module.as_str()));
        f.insert("step".into(), J::from(s.name));
        f.insert("core".into(), J::from(obop_types::CORE_VERSION));
        f.insert("at".into(), J::from(ledger::now_secs()));
        Op::Put {
            model: crate::META_MODEL.into(),
            id: format!("sql-{}", s.module),
            fields: f,
        }
    }

    fn module_entry(
        &self,
        s: &SqlStep,
        status: EntryStatus,
        duration_ms: u64,
        note: &str,
        role: &str,
        opts: &RunOptions,
    ) -> Entry {
        Entry {
            id: ledger::sql_id(&s.module, s.version),
            module: s.module.clone(),
            kind: KIND.into(),
            step: format!("{:04}", s.version),
            version: Some(s.version),
            name: s.name.to_string(),
            class: s.class,
            ddl: s.ddl,
            checksum: s.checksum(),
            status,
            at: ledger::now_secs(),
            duration_ms,
            by: self.actor.clone(),
            role: role.to_string(),
            app_version: obop_types::CORE_VERSION.into(),
            attempts: 1,
            backup_id: opts.backup_id.clone(),
            restore_point: opts.restore_point.clone(),
            note: note.to_string(),
        }
    }

    /// Applied module steps whose definition is no longer this build's.
    pub(crate) fn module_drift(&self) -> Result<Vec<Drift>, String> {
        let rows = self.ledger()?;
        let mut out = Vec::new();
        for m in &self.modules {
            let current = self.module_stored(&m.module)?;
            for s in m.steps.iter().filter(|s| s.version <= current) {
                let id = ledger::sql_id(&s.module, s.version);
                let Some(row) = rows.iter().find(|r| r.id == id) else {
                    continue;
                };
                if row.status == EntryStatus::Applied && row.checksum != s.checksum() {
                    out.push(Drift {
                        module: s.module.clone(),
                        version: s.version,
                        name: s.name.to_string(),
                        recorded: row.checksum.clone(),
                        current: s.checksum(),
                    });
                }
            }
        }
        Ok(out)
    }

    /// The part of `verify` that is about modules.
    pub(crate) fn module_verify(&self, v: &mut Verify) -> Result<(), String> {
        let rows = self.ledger()?;
        for m in &self.modules {
            let current = self.module_stored(&m.module)?;
            if current > m.latest() {
                v.problems.push(format!(
                    "module {} is at sql step {current}, newer than this build ({})",
                    m.module,
                    m.latest()
                ));
            }
            let mine: Vec<&Entry> = rows
                .iter()
                .filter(|r| r.kind == KIND && r.module == m.module)
                .collect();
            for s in &m.steps {
                let row = mine
                    .iter()
                    .find(|r| r.id == ledger::sql_id(&m.module, s.version));
                match row {
                    None if s.version <= current => v.problems.push(format!(
                        "module {}: sql step {:04} ({}) is below the module's version but has no ledger row",
                        m.module, s.version, s.name
                    )),
                    Some(r) if r.status == EntryStatus::Partial && s.version <= current => {
                        v.problems.push(format!(
                            "module {}: sql step {:04} ({}) is recorded as unfinished but the module's version is past it",
                            m.module, s.version, s.name
                        ));
                    }
                    Some(r) if r.status == EntryStatus::Partial => v.notes.push(format!(
                        "module {}: sql step {:04} ({}) was interrupted; the next run resumes it",
                        m.module, s.version, s.name
                    )),
                    _ => {}
                }
            }
            for r in &mine {
                if let Some(n) = r.version
                    && r.id == ledger::sql_id(&m.module, n)
                    && n > m.latest()
                {
                    v.problems.push(format!(
                        "the ledger holds sql step {n:04} ({}) of module {}, which this build does not have",
                        r.name, m.module
                    ));
                }
            }
        }
        Ok(())
    }

    /// One line per module with steps to run whose declared session the database does not meet:
    /// a time zone the server does not list, or another locale than the declared one.
    /// A step would run under what PostgreSQL makes of the word ("UTC+2" is two hours behind UTC
    /// to it), or build its indexes and keep its text in the order of another locale, its data
    /// would be kept, and the step's checksum does not cover the session, so fixing the
    /// declaration would not run it again. A rehearsal asks this too.
    pub(crate) fn module_session_problems(&self) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        for m in &self.modules {
            let current = self.module_stored(&m.module)?;
            if m.steps.iter().all(|s| s.version <= current) {
                continue;
            }
            if let Some(zone) = self.backend.module_unlisted_time_zone(&m.session)? {
                out.push(format!(
                    "module {}: declares the time zone {zone:?}, which this database server does not list in pg_timezone_names",
                    m.module
                ));
            }
            if let Some(line) = self.backend.module_locale_problem(&m.module, &m.session)? {
                out.push(line);
            }
        }
        Ok(out)
    }

    /// What a run needs to be true of the databases before it writes anything: the server lists
    /// each module's time zone and database locale, the module login role is named, and the
    /// schemas and the groups exist. One line per thing that is not ready.
    pub fn module_problems(&self) -> Result<Vec<String>, String> {
        let mut out = self.links.problems();
        out.extend(self.module_session_problems()?);
        for m in &self.modules {
            let current = self.module_stored(&m.module)?;
            let tables: Vec<String> = m
                .steps
                .iter()
                .filter(|s| s.version > current)
                .flat_map(|s| s.tables.clone())
                .collect();
            if m.steps.iter().all(|s| s.version <= current) {
                continue;
            }
            // Without the login role there is no group to grant to and no isolation check: the
            // steps would make tables that the module role cannot use. Refuse before any write.
            if self.module_login.is_none() {
                out.push(format!(
                    "module {}: OBOP_DB_MODULE_ROLE is not set: a module's SQL steps need the name of the module login role, to grant its group role the tables they make and to check that it reaches nothing else",
                    m.module
                ));
                continue;
            }
            let group = self.group_of(&m.module)?;
            let facts = self
                .backend
                .module_schema_facts(&m.schema, &tables, group.as_deref())?;
            if !facts.exists {
                out.push(format!(
                    "module {}: the schema {} does not exist: run `obop modules sql provision` as the owner role before its migration steps",
                    m.module, m.schema
                ));
            } else if facts.group_exists == Some(false) {
                out.push(format!(
                    "module {}: the group role {} does not exist: run `obop modules sql provision` as the owner role before its migration steps",
                    m.module,
                    group.unwrap_or_default()
                ));
            }
        }
        Ok(out)
    }

    /// The pending steps of every module, with the rows each names (`sql_tables`).
    pub(crate) fn module_plan(&self) -> Result<Vec<PlanModuleStep>, String> {
        let mut out = Vec::new();
        for m in &self.modules {
            let current = self.module_stored(&m.module)?;
            if current > m.latest() {
                return Err(format!(
                    "module {} is at sql step {current}, newer than this build ({}); run a newer build, or restore a backup taken before",
                    m.module,
                    m.latest()
                ));
            }
            let pending: Vec<&SqlStep> = m.steps.iter().filter(|s| s.version > current).collect();
            if pending.is_empty() {
                continue;
            }
            let all: Vec<String> = pending.iter().flat_map(|s| s.tables.clone()).collect();
            let facts = self.backend.module_schema_facts(&m.schema, &all, None)?;
            for s in pending {
                let counts: Vec<(String, u64)> = s
                    .tables
                    .iter()
                    .map(|t| {
                        (
                            t.clone(),
                            facts
                                .tables
                                .iter()
                                .find(|(n, _)| n == t)
                                .map_or(0, |(_, n)| *n),
                        )
                    })
                    .collect();
                let big = counts.iter().map(|t| t.1).max().unwrap_or(0);
                out.push(PlanModuleStep {
                    module: s.module.clone(),
                    version: s.version,
                    name: s.name.to_string(),
                    kind: s.kind.as_str().into(),
                    class: s.class,
                    ddl: s.ddl,
                    compat_n_minus_1: s.compat_n_minus_1,
                    downtime: s.downtime,
                    checksum: s.checksum(),
                    needs_window: s.ddl.holds_a_long_lock() && big > self.window_rows,
                    sql_tables: counts,
                });
            }
        }
        Ok(out)
    }

    fn module_failed(
        &self,
        s: &SqlStep,
        e: &str,
        started: Instant,
        role: &str,
        opts: &RunOptions,
        kept: &str,
    ) -> String {
        if !opts.dry_run {
            let mut row = self.module_entry(
                s,
                EntryStatus::Failed,
                started.elapsed().as_millis() as u64,
                &e.chars().take(500).collect::<String>(),
                role,
                opts,
            );
            row.id = ledger::sql_failed_id(&s.module, s.version, ledger::now_ms());
            let _ = self
                .backend
                .apply(&[ledger::failed_attempt(&*self.backend, row)]);
        }
        let missing = e.contains("does not exist") || e.contains("42P01");
        let hint = if let Some(h) = s.missing_read_view_hint(e) {
            h
        } else if !s.reads.is_empty() && missing {
            format!(
                "; the step reads {}: if the module that exports it has not made the view yet (its steps run in the order of the build, each module's steps all together), put that module before this one in the build, or read the import only inside a PL/pgSQL function body, which is not looked at until it runs",
                s.reads.join(", ")
            )
        } else {
            String::new()
        };
        format!(
            "module {} sql step {:04} ({}) failed: {e}{hint}; {kept}",
            s.module, s.version, s.name
        )
    }

    /// Run `f` again, with a pause, while it fails only because a lock was not free in time.
    fn with_lock_retries<T>(&self, mut f: impl FnMut() -> Result<T, String>) -> Result<T, String> {
        let mut attempt = 0;
        loop {
            match f() {
                Err(e) if is_lock_timeout(&e) && attempt < self.policy.max_retries => {
                    attempt += 1;
                    let jitter = ledger::now_ms() ^ (u64::from(attempt) << 7);
                    std::thread::sleep(self.policy.backoff(attempt, jitter));
                }
                other => return other,
            }
        }
    }

    /// Run the pending steps of every module, in the order the modules were given, under the
    /// migration lock the caller holds.
    pub(crate) fn run_modules(
        &self,
        opts: &RunOptions,
        report: &mut RunReport,
    ) -> Result<(), String> {
        let dry_run = opts.dry_run;
        for m in &self.modules {
            let current = self.module_stored(&m.module)?;
            let pending: Vec<&SqlStep> = m.steps.iter().filter(|s| s.version > current).collect();
            if pending.is_empty() {
                continue;
            }
            let group = self.group_of(&m.module)?;
            let tables: Vec<String> = pending.iter().flat_map(|s| s.tables.clone()).collect();
            let facts: SchemaFacts =
                self.backend
                    .module_schema_facts(&m.schema, &tables, group.as_deref())?;
            for s in pending {
                let started = Instant::now();
                let texts = s.texts();
                if dry_run {
                    report.module_applied.push((
                        s.module.clone(),
                        s.version,
                        s.name,
                        format!(
                            "would run {} statement(s) ({}, ddl {})",
                            texts.len(),
                            s.kind.as_str(),
                            s.ddl.as_str()
                        ),
                    ));
                    continue;
                }
                let limits = self.limits(m.session);
                let role = facts.current_user.clone();
                let module_role = self.role_of(&m.module, s.version == m.latest())?;
                match s.kind {
                    SqlKind::Sql => {
                        let note = format!("{} statement(s)", texts.len());
                        // The ledger row is written in the transaction of the step, before its
                        // time is known: it goes in with no time, and the time is written to it
                        // once the step has committed.
                        let mut entry =
                            self.module_entry(s, EntryStatus::Applied, 0, &note, &role, opts);
                        let ops = vec![entry.put(), self.stamp_module(s)];
                        let ran = Instant::now();
                        self.with_lock_retries(|| {
                            self.backend.module_ddl_step(
                                &m.schema,
                                &texts,
                                &ops,
                                &limits,
                                module_role.as_ref(),
                            )
                        })
                        .map_err(|e| {
                            self.module_failed(
                                s,
                                &e,
                                started,
                                &role,
                                opts,
                                "nothing of this step was kept",
                            )
                        })?;
                        // The rehearsal's `lock_time` gate reads this time. The step is kept
                        // whether or not this second write succeeds, so a failure of it is not
                        // the step's failure: the row then keeps its 0.
                        entry.duration_ms = ran.elapsed().as_millis() as u64;
                        let _ = self.backend.apply(&[entry.put()]);
                        report
                            .module_applied
                            .push((s.module.clone(), s.version, s.name, note));
                    }
                    SqlKind::SqlConcurrent => {
                        let again = "statements before the failing one stay as they are; every statement is written to run again, so run the migration again to resume the step";
                        self.backend
                            .apply(&[self
                                .module_entry(s, EntryStatus::Partial, 0, "started", &role, opts)
                                .put()])
                            .map_err(|e| self.module_failed(s, &e, started, &role, opts, again))?;
                        // An index a failed or killed CONCURRENTLY build left invalid is useless
                        // and costs every write: drop it before building again.
                        let invalid = self
                            .backend
                            .module_schema_facts(&m.schema, &[], None)?
                            .invalid_indexes;
                        for name in invalid {
                            let drop =
                                format!("DROP INDEX IF EXISTS {}.{}", m.schema, quote(&name));
                            self.with_lock_retries(|| {
                                self.backend.module_ddl_statement(&m.schema, &drop, &limits)
                            })
                            .map_err(|e| self.module_failed(s, &e, started, &role, opts, again))?;
                        }
                        for t in &texts {
                            self.with_lock_retries(|| {
                                self.backend.module_ddl_statement(&m.schema, t, &limits)
                            })
                            .map_err(|e| self.module_failed(s, &e, started, &role, opts, again))?;
                        }
                        let note = format!("{} statement(s), one per transaction", texts.len());
                        let ops = vec![
                            self.module_entry(
                                s,
                                EntryStatus::Applied,
                                started.elapsed().as_millis() as u64,
                                &note,
                                &role,
                                opts,
                            )
                            .put(),
                            self.stamp_module(s),
                        ];
                        let r = if module_role.is_none() {
                            self.backend.apply(&ops)
                        } else {
                            self.with_lock_retries(|| {
                                self.backend.module_ddl_step(
                                    &m.schema,
                                    &[],
                                    &ops,
                                    &limits,
                                    module_role.as_ref(),
                                )
                            })
                        };
                        r.map_err(|e| self.module_failed(s, &e, started, &role, opts, again))?;
                        report
                            .module_applied
                            .push((s.module.clone(), s.version, s.name, note));
                    }
                    kind => {
                        return Err(format!(
                            "unsupported module SQL step kind {}",
                            kind.as_str()
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// A rehearsal runs on a copy of the records that holds no module tables (it restores the
    /// records of a backup only, not its module rows). Before anything of the modules is made, the
    /// schemas that an earlier rehearsal left in the scratch database (it was killed, or its
    /// clean-up failed) are dropped, once, and the schema of EVERY module of the migrator is made,
    /// also of a module that has no step to run: a pending step may read another module's export
    /// when it runs. True when this was done; nothing is done, and false is returned, when no
    /// module has a step to run (the rehearsal then makes nothing of the modules).
    ///
    /// The schemas are dropped here and never again during the run, so the steps of one module do
    /// not take away what an earlier module's replay or steps made (item 1 of the module SQL
    /// lifecycle: a drop per module left only the last module's schema, so a step that reads
    /// another module's view at create time failed, and the rehearsal proved only the last
    /// module).
    pub(crate) fn clear_rehearsal(&self) -> Result<bool, String> {
        let mut pending = false;
        for m in &self.modules {
            let current = self.module_stored(&m.module)?;
            if m.steps.iter().any(|s| s.version > current) {
                pending = true;
                break;
            }
        }
        if !pending {
            return Ok(false);
        }
        self.drop_rehearsal_schemas()?;
        for m in &self.modules {
            self.backend.module_ddl_statement(
                &m.schema,
                &format!("CREATE SCHEMA IF NOT EXISTS {}", m.schema),
                &self.limits(m.session),
            )?;
        }
        Ok(true)
    }

    /// The second half of preparing a rehearsal, after the reads of the modules' own typed models
    /// are made ([`clear_rehearsal`](Self::clear_rehearsal) made the schemas): every module's
    /// steps that the copy's version says have run are run again, without a ledger row, in the
    /// order of the build and each module's steps in their order, as they ran on the database the
    /// copy was taken of. The steps still to run then find what they change and what they read.
    pub(crate) fn replay_rehearsal(&self) -> Result<(), String> {
        for m in &self.modules {
            let current = self.module_stored(&m.module)?;
            let limits = self.limits(m.session);
            for s in m.steps.iter().filter(|s| s.version <= current) {
                for t in s.texts() {
                    self.with_lock_retries(|| {
                        self.backend.module_ddl_statement(&m.schema, &t, &limits)
                    })?;
                }
            }
        }
        Ok(())
    }

    /// Drop the schema of every module this migrator has steps for, with what is in it. Only for
    /// the scratch database of a rehearsal: the records of that database are emptied when the
    /// rehearsal ends, but a schema is not a record, and the tool must leave nothing in a database
    /// the operator lent it. Never called on a database that holds anything of the operator's:
    /// the scratch database is required to be empty before the rehearsal starts.
    pub fn drop_rehearsal_schemas(&self) -> Result<(), String> {
        // Module SQL is PostgreSQL only: on another engine nothing was made, and `plan` says so.
        if self.backend.kind() != "postgres" {
            return Ok(());
        }
        let limits = self.limits(SqlSession::new());
        for m in &self.modules {
            self.backend.module_ddl_statement(
                &m.schema,
                &format!("DROP SCHEMA IF EXISTS {} CASCADE", m.schema),
                &limits,
            )?;
        }
        Ok(())
    }

    /// How long a module step may wait for a lock before it is tried again.
    pub fn ddl_policy(&self) -> Policy {
        self.policy
    }
}
