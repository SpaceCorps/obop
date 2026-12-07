//! Schema versioning and `obop migrate` (B5, D59, D73).
//!
//! A database carries its schema version in one record (`obop_meta/schema`). Today the schema is
//! the JSON-document layout of `obop-storage` plus the shapes the modules store in it; a change
//! to any stored shape gets a *step*: a Rust function registered, in order, in [`steps`]. Steps
//! are numbered from 1 without gaps, run in order, and must be idempotent.
//!
//! Two kinds of step:
//!
//! - [`Run::Ops`] returns the writes it wants; the runner applies them together with the step's
//!   version record and its ledger row in **one transaction**. A failure leaves nothing of the
//!   step behind.
//! - [`Run::Direct`] does its own writes (and none when `Ctx::dry_run` is set), in batches, for work too large for one transaction (the
//!   re-sealing of secrets). It must be safe to stop at any point and run again; the runner
//!   writes a `partial` ledger row before it starts and records the version only after it
//!   returns.
//!
//! Every step that runs leaves a row in the migration ledger ([`ledger`], model `obop_migration`)
//! with the SHA-256 of its definition, how long it took, who ran it and what backup preceded it.
//! A step whose definition changed after it ran (drift) stops the server from starting
//! ([`Migrator::check_for_serve`]) and is reported by `obop migrate verify`.
//!
//! Runners take the cross-process lock `obop.migrate` and re-read the version inside it, so two
//! processes started together apply each step once. A binary refuses to serve a database whose
//! schema is newer than it knows (a downgrade cannot be done safely), and by default runs
//! pending steps itself only when asked to (`--auto-migrate`; the default is on for SQLite and
//! off for PostgreSQL, where an operator runs `obop migrate run` before the new version starts).

use obop_keys::KeyRing;
use obop_storage::{Backend, Fields, Op};
use serde_json::Value as J;
use std::sync::Arc;
use std::time::Instant;

pub mod ddl;
pub mod ledger;
pub mod modsteps;
pub mod plan;
pub mod sqllint;
mod steps;

pub use ddl::Class as DdlClass;
pub use ledger::{Class, Entry, Status as EntryStatus};
pub use modsteps::{ModuleMigration, ModuleStatus, ModuleSteps, PlanModuleStep, SqlStep};
pub use plan::{Plan, PlanStep};
pub use sqllint::{Problem, SELF_SCHEMA, SqlKind};

pub const META_MODEL: &str = "obop_meta";
pub const META_ID: &str = "schema";
/// The record that names this database (see [`Migrator::ensure_instance_id`]).
pub const INSTANCE_ID: &str = "instance";
const LOCK: &str = obop_storage::MIGRATION_LOCK;

/// Models only the operator commands write: a database that holds nothing else is still new. The
/// catalogue models are named in `obop-ops` (`catalog.rs`), which cannot be imported here; a test
/// there keeps this list equal to them.
pub const OPERATOR_MODELS: [&str; 6] = [
    ledger::PLAN_MODEL,
    "security_event",
    "obop_backup",
    "obop_restore_drill",
    "obop_storage_attestation",
    META_MODEL,
];

/// What a step may use.
pub struct Ctx<'a> {
    pub backend: &'a Arc<dyn Backend>,
    pub ring: &'a KeyRing,
    pub dry_run: bool,
}

pub type OpsFn = fn(&Ctx) -> Result<Vec<Op>, String>;
pub type DirectFn = fn(&Ctx) -> Result<String, String>;

#[derive(Clone, Copy)]
pub enum Run {
    Ops(OpsFn),
    Direct(DirectFn),
}

#[derive(Clone, Copy)]
pub struct Step {
    pub version: u32,
    pub name: &'static str,
    pub run: Run,
    /// Expand, backfill or contract (ENGINEERING 4.3). A contract step never ships in the release
    /// of its expand.
    pub class: Class,
    /// The cost of the DDL the step issues, if any (OBR-DAT-051 item 4).
    pub ddl: DdlClass,
    /// The previous release keeps serving against the schema this step leaves. A step that is not
    /// must declare `downtime`.
    pub compat_n_minus_1: bool,
    pub downtime: bool,
    /// The text of the step's source file; part of its checksum.
    pub source: &'static str,
    /// The models the step reads or writes at scale, for the plan's row counts and the window rule.
    pub tables: &'static [&'static str],
}

impl Step {
    pub const fn new(version: u32, name: &'static str, run: Run) -> Step {
        Step {
            version,
            name,
            run,
            class: Class::Expand,
            ddl: DdlClass::None,
            compat_n_minus_1: true,
            downtime: false,
            source: "",
            tables: &[],
        }
    }

    pub const fn class(mut self, c: Class) -> Step {
        self.class = c;
        self
    }

    pub const fn ddl(mut self, d: DdlClass) -> Step {
        self.ddl = d;
        self
    }

    pub const fn source(mut self, s: &'static str) -> Step {
        self.source = s;
        self
    }

    pub const fn tables(mut self, t: &'static [&'static str]) -> Step {
        self.tables = t;
        self
    }

    /// Not compatible with the previous release: the service must be stopped.
    pub const fn needs_downtime(mut self) -> Step {
        self.compat_n_minus_1 = false;
        self.downtime = true;
        self
    }

    /// SHA-256 of the step's definition, hex: what the ledger records and compares.
    pub fn checksum(&self) -> String {
        let run = match self.run {
            Run::Ops(_) => "ops",
            Run::Direct(_) => "direct",
        };
        let text = format!(
            "obop-step/v1\nmodule=core\nstep={:04}\nkind=rust\nname={}\nclass={}\nddl={}\nrun={run}\ncompat={}\ndowntime={}\ntables={}\nsource={}\n",
            self.version,
            self.name,
            self.class.as_str(),
            self.ddl.as_str(),
            self.compat_n_minus_1,
            self.downtime,
            self.tables.join(","),
            ledger::source_digest(self.source),
        );
        ledger::sha256_hex(text.as_bytes())
    }
}

/// The steps of this build, in order. Version 1 is the layout of today.
pub fn steps() -> Vec<Step> {
    vec![
        Step::new(
            1,
            "adopt: record the schema version of a database created before versioning",
            Run::Direct(steps::s0001_adopt::run),
        )
        .source(include_str!("steps/s0001_adopt.rs")),
        Step::new(
            2,
            "seal_format: re-seal secrets stored in the first envelope formats",
            Run::Direct(steps::s0002_seal_format::run),
        )
        .class(Class::Backfill)
        .source(include_str!("steps/s0002_seal_format.rs")),
    ]
}

/// A release check: a step that is not compatible with the previous release must say that the
/// release needs downtime (OBR-DAT-053 item 4).
pub fn check_declarations(steps: &[Step]) -> Result<(), String> {
    for s in steps {
        if !s.compat_n_minus_1 && !s.downtime {
            return Err(format!(
                "step {} ({}) is not compatible with the previous release; declare downtime or make it expand-only",
                s.version, s.name
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The version in the database; `None` when it has no version record.
    pub stored: Option<u32>,
    /// The version this build writes.
    pub latest: u32,
    /// The database holds no records at all.
    pub empty: bool,
    /// Steps that have not run: `(version, name)`.
    pub pending: Vec<(u32, &'static str)>,
    /// The database is newer than this build.
    pub ahead: bool,
}

impl Status {
    pub fn describe(&self) -> String {
        let at = self.stored.map_or_else(
            || "none (older than versioning)".to_string(),
            |v| v.to_string(),
        );
        let mut s = format!(
            "schema version {at}; this build writes version {}",
            self.latest
        );
        if self.empty && self.stored.is_none() {
            s = format!("empty database; this build writes version {}", self.latest);
        }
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

#[derive(Debug, Clone, Default)]
pub struct RunReport {
    /// `(version, name, what it did)` for each step that ran (or would run).
    pub applied: Vec<(u32, &'static str, String)>,
    /// `(module, version, name, what it did)` for each SQL step of a native module (D99, S2).
    pub module_applied: Vec<(String, u32, &'static str, String)>,
    /// What the run granted and revoked between modules (D99 Decision 17), one line each.
    pub module_links: Vec<String>,
    pub dry_run: bool,
}

/// What is about to run, told to [`RunOptions::before`].
#[derive(Debug, Clone)]
pub struct Pending {
    /// The schema version the database is at now.
    pub stored: u32,
    /// The steps that will run: `(version, name)`.
    pub steps: Vec<(u32, &'static str)>,
    /// The SQL steps of native modules that will run: `(module, version, name)`.
    pub module_steps: Vec<(String, u32, &'static str)>,
}

/// The work a run does once it knows steps will run and nothing else stops it, under the lock and
/// before the first write: a server that migrates itself takes its backup here. It returns the id
/// of the backup, if one was taken; an error stops the run before anything is written.
pub type Before = Arc<dyn Fn(&Pending) -> Result<Option<String>, String> + Send + Sync>;

/// What a run records and how it behaves beyond the steps themselves.
#[derive(Clone, Default)]
pub struct RunOptions {
    pub dry_run: bool,
    /// The verified backup taken before this run: written to every ledger row of the run.
    pub backup_id: Option<String>,
    /// The PostgreSQL restore point created before this run.
    pub restore_point: Option<String>,
    /// Allow a long-lock statement on a table above `ddl::WINDOW_ROWS` records (a named window).
    pub window: bool,
    /// Called under the lock once steps are certain to run (see [`Before`]).
    pub before: Option<Before>,
    /// The run is a rehearsal on a copy of the records that holds no module tables: the module's
    /// schema is made first and the steps its version says have run are replayed without a ledger
    /// row (see `modsteps`).
    pub rehearsal: bool,
}

impl std::fmt::Debug for RunOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunOptions")
            .field("dry_run", &self.dry_run)
            .field("backup_id", &self.backup_id)
            .field("restore_point", &self.restore_point)
            .field("window", &self.window)
            .field("before", &self.before.as_ref().map(|_| "<fn>"))
            .field("rehearsal", &self.rehearsal)
            .finish()
    }
}

/// A step whose definition is no longer the one that ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drift {
    /// `core`, or the id of the module whose SQL step changed.
    pub module: String,
    pub version: u32,
    pub name: String,
    pub recorded: String,
    pub current: String,
}

impl Drift {
    pub fn message(&self) -> String {
        format!(
            "migration step {}{} ({}) was changed after it ran on this database (the ledger holds checksum {}, this build computes {}). An applied step is never edited: use the obop version that wrote the database, restore a backup, or put the step back as it was and add a new step",
            self.version,
            if self.module == "core" {
                String::new()
            } else {
                format!(" of module {}", self.module)
            },
            self.name,
            &self.recorded[..self.recorded.len().min(12)],
            &self.current[..self.current.len().min(12)]
        )
    }
}

/// What `obop migrate verify` found.
#[derive(Debug, Clone, Default)]
pub struct Verify {
    /// Things that are wrong; an empty list is a clean ledger.
    pub problems: Vec<String>,
    /// Things worth knowing that are not wrong.
    pub notes: Vec<String>,
}

impl Verify {
    pub fn ok(&self) -> bool {
        self.problems.is_empty()
    }
}

pub struct Migrator {
    backend: Arc<dyn Backend>,
    ring: KeyRing,
    steps: Vec<Step>,
    actor: String,
    window_rows: u64,
    /// The SQL steps of native modules, run after obop's own (D99, S2; see `modsteps`).
    modules: Vec<ModuleSteps>,
    /// The module login role, whose group roles receive grants after each module step.
    module_login: Option<String>,
    /// The limits and retries of module DDL.
    policy: ddl::Policy,
    /// What the modules export and import (D99 Decision 17; see `obop_storage::modlink`).
    links: obop_storage::modlink::Links,
}

fn now_secs() -> u64 {
    ledger::now_secs()
}

impl Migrator {
    pub fn new(backend: Arc<dyn Backend>, ring: KeyRing) -> Migrator {
        Self::with_steps(backend, ring, steps())
    }

    /// As `new`, with a different list of steps (tests). The list must be numbered 1, 2, 3 ...
    pub fn with_steps(backend: Arc<dyn Backend>, ring: KeyRing, steps: Vec<Step>) -> Migrator {
        for (i, s) in steps.iter().enumerate() {
            assert_eq!(
                s.version as usize,
                i + 1,
                "migration steps must be numbered 1, 2, 3 ... without gaps"
            );
        }
        Migrator {
            backend,
            ring,
            steps,
            actor: "operator".into(),
            window_rows: ddl::WINDOW_ROWS,
            modules: Vec::new(),
            module_login: None,
            policy: ddl::Policy::default(),
            links: obop_storage::modlink::Links::default(),
        }
    }

    /// The table size above which a long-lock step needs `--window` (tests lower it).
    pub fn with_window_rows(mut self, rows: u64) -> Migrator {
        self.window_rows = rows;
        self
    }

    /// Who the ledger names as running the steps (`operator` by default; a server that migrates
    /// at start says `server`).
    pub fn by(mut self, actor: &str) -> Migrator {
        self.actor = actor.to_string();
        self
    }

    pub fn latest(&self) -> u32 {
        self.steps.len() as u32
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    fn stored(&self) -> Result<Option<u32>, String> {
        Ok(self
            .backend
            .get(META_MODEL, META_ID)?
            .and_then(|f| f.get("version").and_then(J::as_u64))
            .map(|v| v as u32))
    }

    /// Whether the database holds nothing but what operator commands write (or nothing at all):
    /// a database like that is new, whatever `obop migrate plan` or `obop storage attest` stored
    /// in it before the first start.
    pub fn is_blank(&self) -> Result<bool, String> {
        let mut rest = self.backend.total()?;
        for m in OPERATOR_MODELS {
            rest = rest.saturating_sub(self.backend.count(m)?);
        }
        Ok(rest == 0)
    }

    pub fn status(&self) -> Result<Status, String> {
        let stored = self.stored()?;
        let empty = stored.is_none() && self.is_blank()?;
        let current = stored.unwrap_or(0);
        let latest = self.latest();
        Ok(Status {
            stored,
            latest,
            empty,
            pending: self
                .steps
                .iter()
                .filter(|s| s.version > current)
                .map(|s| (s.version, s.name))
                .collect(),
            ahead: current > latest,
        })
    }

    // ---- the ledger ----------------------------------------------------------------------

    fn entry(
        &self,
        s: &Step,
        status: ledger::Status,
        duration_ms: u64,
        note: &str,
        opts: &RunOptions,
    ) -> Entry {
        Entry {
            id: ledger::core_id(s.version),
            module: "core".into(),
            kind: "rust".into(),
            step: format!("{:04}", s.version),
            version: Some(s.version),
            name: s.name.to_string(),
            class: s.class,
            ddl: s.ddl,
            checksum: s.checksum(),
            status,
            at: now_secs(),
            duration_ms,
            by: self.actor.clone(),
            role: "application".into(),
            app_version: obop_types::CORE_VERSION.into(),
            attempts: 1,
            backup_id: opts.backup_id.clone(),
            restore_point: opts.restore_point.clone(),
            note: note.to_string(),
        }
    }

    /// Every row of the ledger, in the order written.
    pub fn ledger(&self) -> Result<Vec<Entry>, String> {
        ledger::read_all(&*self.backend)
    }

    /// The core steps that ran, per the ledger, whose definition is no longer this build's.
    pub fn drift(&self) -> Result<Vec<Drift>, String> {
        let current = self.stored()?.unwrap_or(0);
        let rows = self.ledger()?;
        let mut out = Vec::new();
        for s in self.steps.iter().filter(|s| s.version <= current) {
            let id = ledger::core_id(s.version);
            let Some(row) = rows.iter().find(|r| r.id == id) else {
                continue;
            };
            if matches!(
                row.status,
                ledger::Status::Applied | ledger::Status::Adopted
            ) && row.checksum != s.checksum()
            {
                out.push(Drift {
                    module: "core".into(),
                    version: s.version,
                    name: s.name.to_string(),
                    recorded: row.checksum.clone(),
                    current: s.checksum(),
                });
            }
        }
        out.extend(self.module_drift()?);
        Ok(out)
    }

    /// Compare the ledger with the code and the version: drift, a step that was recorded as
    /// unfinished, rows for steps this build does not know, steps below the version with no row.
    /// What it cannot compare yet is said in `notes`: the live catalogue (hand-made indexes and
    /// missing triggers) belongs to the DDL component of D77.
    pub fn verify(&self) -> Result<Verify, String> {
        let mut v = Verify::default();
        let current = self.stored()?.unwrap_or(0);
        if current > self.latest() {
            v.problems.push(format!(
                "the database is at schema version {current}, newer than this build ({})",
                self.latest()
            ));
        }
        let rows = self.ledger()?;
        for d in self.drift()? {
            v.problems.push(d.message());
        }
        let core_rows: Vec<&Entry> = rows.iter().filter(|r| r.module == "core").collect();
        for s in &self.steps {
            let row = core_rows
                .iter()
                .find(|r| r.id == ledger::core_id(s.version));
            match row {
                None if s.version <= current => v.notes.push(format!(
                    "step {} ({}) has no ledger row yet; the next run or start adopts it",
                    s.version, s.name
                )),
                Some(r) if r.status == ledger::Status::Partial && s.version <= current => {
                    v.problems.push(format!(
                        "step {} ({}) is recorded as unfinished but the schema version is past it",
                        s.version, s.name
                    ));
                }
                Some(r) if r.status == ledger::Status::Partial => v.notes.push(format!(
                    "step {} ({}) was interrupted; the next run resumes it",
                    s.version, s.name
                )),
                _ => {}
            }
        }
        for r in &core_rows {
            if let Some(n) = r.version
                && r.id == ledger::core_id(n)
                && n > self.latest()
            {
                v.problems.push(format!(
                    "the ledger holds step {n} ({}), which this build does not have",
                    r.name
                ));
            }
        }
        self.module_verify(&mut v)?;
        for r in rows.iter().filter(|r| r.status == ledger::Status::Failed) {
            v.notes.push(format!(
                "step {} ({}) failed {} time(s) for one reason, last at {}: {}",
                r.step, r.name, r.attempts, r.at, r.note
            ));
        }
        v.notes.push(format!(
            "{} ledger row(s); the live catalogue (indexes, triggers) is not compared yet (D77)",
            rows.len()
        ));
        Ok(v)
    }

    /// Record the steps up to `current` that have no row, without replaying them. `what` says why
    /// they have none.
    fn adopt_ops(&self, upto: u32, what: &str) -> Result<Vec<Op>, String> {
        let rows = self.ledger()?;
        let mut ops = Vec::new();
        for s in self.steps.iter().filter(|s| s.version <= upto) {
            if rows.iter().any(|r| r.id == ledger::core_id(s.version)) {
                continue;
            }
            // A database from before the ledger kept a line per step; use its time when it has one.
            let at = self
                .backend
                .get(META_MODEL, &format!("step-{:04}", s.version))?
                .and_then(|f| f.get("at").and_then(J::as_u64));
            let mut e = self.entry(s, ledger::Status::Adopted, 0, what, &RunOptions::default());
            if let Some(at) = at {
                e.at = at;
            }
            ops.push(e.put());
        }
        Ok(ops)
    }

    /// Write `adopted` rows for steps that ran before the ledger existed. Under the lock, once.
    fn adopt_missing(&self) -> Result<usize, String> {
        let current = self.stored()?.unwrap_or(0).min(self.latest());
        let ops = self.adopt_ops(
            current,
            "ran before the ledger existed; recorded without being replayed",
        )?;
        let n = ops.len();
        if n > 0 {
            self.backend.apply(&ops)?;
        }
        Ok(n)
    }

    // ---- plan ----------------------------------------------------------------------------

    /// The pending steps with their cost. Reads counts, writes nothing.
    pub fn plan(&self) -> Result<Plan, String> {
        let current = self.stored()?.unwrap_or(0);
        if current > self.latest() {
            return Err(format!(
                "the database is at schema version {current}, newer than this build ({})",
                self.latest()
            ));
        }
        let mut steps = Vec::new();
        for s in self.steps.iter().filter(|s| s.version > current) {
            let mut tables = Vec::new();
            for t in s.tables {
                tables.push((t.to_string(), self.backend.count(t)? as u64));
            }
            let big = tables.iter().map(|t| t.1).max().unwrap_or(0);
            steps.push(PlanStep {
                version: s.version,
                name: s.name.to_string(),
                class: s.class,
                ddl: s.ddl,
                compat_n_minus_1: s.compat_n_minus_1,
                downtime: s.downtime,
                checksum: s.checksum(),
                needs_window: s.ddl.holds_a_long_lock() && big > self.window_rows,
                tables,
            });
        }
        let core = obop_types::CORE_VERSION.to_string();
        let module_steps = self.module_plan()?;
        Ok(Plan {
            id: Plan::digest(current, self.latest(), &core, &steps, &module_steps),
            from: current,
            to: self.latest(),
            core_version: core,
            steps,
            module_steps,
            created_at: now_secs(),
        })
    }

    /// Keep a plan so that a production `run` can find it.
    pub fn store_plan(&self, plan: &Plan) -> Result<(), String> {
        self.backend.apply(&[Op::Put {
            model: ledger::PLAN_MODEL.into(),
            id: plan.id.clone(),
            fields: plan.to_fields(),
        }])
    }

    /// The stored plan with this id, if any.
    pub fn stored_plan(&self, id: &str) -> Result<Option<Plan>, String> {
        Ok(self
            .backend
            .get(ledger::PLAN_MODEL, id)?
            .and_then(|f| Plan::from_fields(id, &f)))
    }

    // ---- running -------------------------------------------------------------------------

    /// A database with no records is at the latest version by construction: stamp it so the
    /// first commands that fill it do not look like an old database. Returns whether it stamped.
    pub fn stamp_if_fresh(&self) -> Result<bool, String> {
        if self.stored()?.is_some() || !self.is_blank()? {
            return Ok(false);
        }
        let _g = self.backend.lock(LOCK)?;
        if self.stored()?.is_some() || !self.is_blank()? {
            return Ok(false);
        }
        let mut ops = self.adopt_ops(self.latest(), "created at this version; no step was run")?;
        ops.push(self.stamp(self.latest(), "created at this version"));
        if let Some(op) = self.instance_op()? {
            ops.push(op);
        }
        self.backend.apply(&ops)?;
        Ok(true)
    }

    // ---- the name of this database ---------------------------------------------------------

    /// The random id of this database, if it has one. Backups and rehearsal receipts carry it, so
    /// a gate can tell a backup of this database from a backup of another.
    pub fn instance_id(&self) -> Result<Option<String>, String> {
        Ok(self
            .backend
            .get(META_MODEL, INSTANCE_ID)?
            .and_then(|f| f.get("id").and_then(J::as_str).map(String::from)))
    }

    /// The write that gives this database its id, `None` when it has one.
    fn instance_op(&self) -> Result<Option<Op>, String> {
        if self.instance_id()?.is_some() {
            return Ok(None);
        }
        let mut f = Fields::new();
        f.insert(
            "id".into(),
            J::from(obop_keys::hex(&obop_keys::random::<16>())),
        );
        f.insert("created_at".into(), J::from(now_secs()));
        Ok(Some(Op::Put {
            model: META_MODEL.into(),
            id: INSTANCE_ID.into(),
            fields: f,
        }))
    }

    /// The id of this database, written once if it has none. Takes the migration lock; a database
    /// is named by whichever process gets there first and never renamed.
    pub fn ensure_instance_id(&self) -> Result<String, String> {
        if let Some(id) = self.instance_id()? {
            return Ok(id);
        }
        let _g = self.backend.lock(LOCK)?;
        if let Some(op) = self.instance_op()? {
            self.backend.apply(&[op])?;
        }
        self.instance_id()?
            .ok_or_else(|| "the database id was not stored".into())
    }

    /// Record the steps up to the stored version that have no ledger row (a database from before
    /// the ledger, or restored from a backup of one), under the lock. Returns how many rows.
    pub fn adopt(&self) -> Result<usize, String> {
        let _g = self.backend.lock(LOCK)?;
        self.adopt_missing()
    }

    fn stamp(&self, version: u32, what: &str) -> Op {
        let mut f = Fields::new();
        f.insert("version".into(), J::from(version));
        f.insert("core".into(), J::from(obop_types::CORE_VERSION));
        f.insert("step".into(), J::from(what));
        f.insert("at".into(), J::from(now_secs()));
        Op::Put {
            model: META_MODEL.into(),
            id: META_ID.into(),
            fields: f,
        }
    }

    fn history(&self, s: &Step, did: &str) -> Op {
        let mut f = Fields::new();
        f.insert("version".into(), J::from(s.version));
        f.insert("name".into(), J::from(s.name));
        f.insert("result".into(), J::from(did));
        f.insert("core".into(), J::from(obop_types::CORE_VERSION));
        f.insert("at".into(), J::from(now_secs()));
        Op::Put {
            model: META_MODEL.into(),
            id: format!("step-{:04}", s.version),
            fields: f,
        }
    }

    /// The message for a step that failed, after recording the attempt in the ledger.
    fn failed(&self, s: &Step, e: &str, started: Instant, opts: &RunOptions) -> String {
        if !opts.dry_run {
            let mut row = self.entry(
                s,
                ledger::Status::Failed,
                started.elapsed().as_millis() as u64,
                &e.chars().take(500).collect::<String>(),
                opts,
            );
            row.id = ledger::core_failed_id(s.version, ledger::now_ms());
            // Best effort: the failure itself is what the operator needs to see.
            let _ = self
                .backend
                .apply(&[ledger::failed_attempt(&*self.backend, row)]);
        }
        format!(
            "step {} ({}) failed: {e}; the database is at version {} and nothing of this step was kept",
            s.version,
            s.name,
            s.version - 1
        )
    }

    /// Run the pending steps in order. With `dry_run`, only say which would run and what each
    /// reports (an `Ops` step reports the number of writes it plans; later steps are planned
    /// against the database as it is, not as the earlier steps would leave it).
    pub fn run(&self, dry_run: bool) -> Result<RunReport, String> {
        self.run_with(&RunOptions {
            dry_run,
            ..RunOptions::default()
        })
    }

    pub fn run_with(&self, opts: &RunOptions) -> Result<RunReport, String> {
        let dry_run = opts.dry_run;
        let _g = self.backend.lock(LOCK)?;
        let mut report = RunReport {
            dry_run,
            ..RunReport::default()
        };
        // The version is read inside the lock: another process may have just finished.
        let current = self.stored()?.unwrap_or(0);
        if current > self.latest() {
            return Err(format!(
                "the database is at schema version {current}, newer than this build ({}); \
                 run a newer obop, or restore a backup taken before the upgrade",
                self.latest()
            ));
        }
        if !dry_run {
            self.adopt_missing()?;
        }
        if let Some(d) = self.drift()?.first() {
            return Err(d.message());
        }
        if !opts.window {
            let plan = self.plan()?;
            if let Some(s) = plan.steps.iter().find(|s| s.needs_window) {
                return Err(format!(
                    "step {} ({}) holds a long lock on a table of more than {} records; run it in a maintenance window with --window",
                    s.version, s.name, self.window_rows
                ));
            }
            if let Some(s) = plan.module_steps.iter().find(|s| s.needs_window) {
                return Err(format!(
                    "module {} sql step {:04} ({}) holds a long lock on a table of more than {} rows; run it in a maintenance window with --window",
                    s.module, s.version, s.name, self.window_rows
                ));
            }
        }
        // A rehearsal makes the schemas it needs itself; the sessions (time zone and database
        // locale) are asked about all the same, or it would pass steps that had run under
        // another zone or another locale than the declared one.
        let unready = if opts.rehearsal {
            self.module_session_problems()?
        } else {
            self.module_problems()?
        };
        if let Some(p) = unready.first() {
            return Err(format!("{p} (no step was run)"));
        }
        if let Some(st) = self.module_status()?.iter().find(|st| st.ahead) {
            return Err(format!(
                "module {} is at sql step {}, newer than this build ({}); run a newer build, or restore a backup taken before the upgrade",
                st.module, st.stored, st.latest
            ));
        }
        // Now it is certain that steps will run and nothing else stops them: the backup of a
        // server that migrates itself is taken here, under the lock, once, and only if needed.
        let mut hooked: Option<RunOptions> = None;
        if !dry_run && let Some(before) = &opts.before {
            let pending: Vec<(u32, &'static str)> = self
                .steps
                .iter()
                .filter(|s| s.version > current)
                .map(|s| (s.version, s.name))
                .collect();
            let module_steps = self.module_pending()?;
            if !pending.is_empty() || !module_steps.is_empty() {
                let id = before(&Pending {
                    stored: current,
                    steps: pending,
                    module_steps,
                })?;
                let mut o = opts.clone();
                o.backup_id = id.or_else(|| opts.backup_id.clone());
                hooked = Some(o);
            }
        }
        let opts = hooked.as_ref().unwrap_or(opts);
        if !dry_run && let Some(op) = self.instance_op()? {
            // The database gets its name before anything else is written.
            self.backend.apply(&[op])?;
        }
        let ctx = Ctx {
            backend: &self.backend,
            ring: &self.ring,
            dry_run,
        };
        for s in self.steps.iter().filter(|s| s.version > current) {
            let started = Instant::now();
            match s.run {
                Run::Ops(f) => {
                    let mut ops = f(&ctx).map_err(|e| self.failed(s, &e, started, opts))?;
                    let n = ops.len();
                    if dry_run {
                        report
                            .applied
                            .push((s.version, s.name, format!("{n} write(s) planned")));
                        continue;
                    }
                    let note = format!("{n} write(s)");
                    ops.push(
                        self.entry(
                            s,
                            ledger::Status::Applied,
                            started.elapsed().as_millis() as u64,
                            &note,
                            opts,
                        )
                        .put(),
                    );
                    ops.push(self.history(s, &note));
                    ops.push(self.stamp(s.version, s.name));
                    self.backend
                        .apply(&ops)
                        .map_err(|e| self.failed(s, &e, started, opts))?;
                    report.applied.push((s.version, s.name, note));
                }
                Run::Direct(f) => {
                    if !dry_run {
                        // Written before the work: if the process dies in the middle, the ledger
                        // says `partial` and the next run resumes (steps are idempotent).
                        self.backend
                            .apply(&[self
                                .entry(s, ledger::Status::Partial, 0, "started", opts)
                                .put()])
                            .map_err(|e| self.failed(s, &e, started, opts))?;
                    }
                    let did = f(&ctx).map_err(|e| self.failed(s, &e, started, opts))?;
                    if dry_run {
                        report
                            .applied
                            .push((s.version, s.name, format!("would run: {did}")));
                        continue;
                    }
                    self.backend
                        .apply(&[
                            self.entry(
                                s,
                                ledger::Status::Applied,
                                started.elapsed().as_millis() as u64,
                                &did,
                                opts,
                            )
                            .put(),
                            self.history(s, &did),
                            self.stamp(s.version, s.name),
                        ])
                        .map_err(|e| self.failed(s, &e, started, opts))?;
                    report.applied.push((s.version, s.name, did));
                }
            }
        }
        // A rehearsal makes every module's schema once, before the reads of the typed models
        // (they are views in those schemas), and replays the steps that have run after them.
        let rehearsed = opts.rehearsal && self.clear_rehearsal()?;
        self.sync_reads_first(opts, &mut report)?;
        if rehearsed {
            self.replay_rehearsal()?;
        }
        self.run_modules(opts, &mut report)?;
        self.sync_links(opts, &mut report)?;
        Ok(report)
    }

    /// What a server does at start: refuse a newer database or a changed step, run pending steps
    /// when `auto`, otherwise refuse with the exact command to run. Returns lines to print.
    pub fn check_for_serve(&self, auto: bool, db_hint: &str) -> Result<Vec<String>, String> {
        self.check_for_serve_with(auto, db_hint, &RunOptions::default())
    }

    /// As [`Migrator::check_for_serve`], with what a run records (a backup taken first).
    pub fn check_for_serve_with(
        &self,
        auto: bool,
        db_hint: &str,
        opts: &RunOptions,
    ) -> Result<Vec<String>, String> {
        let st = self.status()?;
        if st.ahead {
            return Err(format!(
                "the database is at schema version {}, newer than this build ({}). Run a newer \
                 obop, or restore a backup taken before the upgrade.",
                st.stored.unwrap_or(0),
                st.latest
            ));
        }
        if let Some(d) = self.drift()?.first() {
            return Err(d.message());
        }
        if let Some(m) = self.modules.first()
            && self.backend.kind() != "postgres"
        {
            return Err(format!(
                "module {}: declares SQL of its own, and module SQL needs PostgreSQL (D99); this instance's database is {}. Give the instance a postgres:// address (OBOP_DATABASE_URL), or take the module out of the build",
                m.module,
                self.backend.kind()
            ));
        }
        let modules = self.module_status()?;
        if let Some(m) = modules.iter().find(|m| m.ahead) {
            return Err(format!(
                "module {} is at sql step {}, newer than this build ({}). Run a newer build, or restore a backup taken before the upgrade.",
                m.module, m.stored, m.latest
            ));
        }
        let module_pending: usize = modules.iter().map(|m| m.pending.len()).sum();
        if module_pending > 0 {
            // D99 Decision 11: a server never runs module SQL, whatever `auto` says. The steps
            // make tables with the owner role's rights and need the gates of D73.
            return Err(format!(
                "{module_pending} SQL migration step(s) of native modules have not run ({}). `obop serve` never runs them: read the plan with
                   obop migrate plan --db {db_hint}
                 and run them as the owner role with `obop migrate run --db {db_hint}`; on PostgreSQL that is the gated procedure of docs/DEPLOY.md (a verified backup, `obop migrate rehearse`, then `obop migrate run --backup FILE --rehearsal RECEIPT --disk-ok`).",
                modules
                    .iter()
                    .filter(|m| !m.pending.is_empty())
                    .map(|m| format!("module {} is at sql step {} of {}", m.module, m.stored, m.latest))
                    .collect::<Vec<_>>()
                    .join("; ")
            ));
        }
        if st.pending.is_empty() {
            // A database from before the ledger, or restored from a backup of one: record the
            // steps that have no row, once. A rollback row in the ledger does not stand in for
            // them. A database without a name gets one.
            if let Some(stored) = st.stored {
                let current = stored.min(self.latest());
                let rows = self.ledger()?;
                let missing = self
                    .steps
                    .iter()
                    .filter(|s| s.version <= current)
                    .any(|s| !rows.iter().any(|r| r.id == ledger::core_id(s.version)));
                if missing {
                    self.adopt()?;
                }
                self.ensure_instance_id()?;
            }
            return Ok(Vec::new());
        }
        if !auto {
            return Err(format!(
                "the database needs {} migration step(s) before this version can serve it \
                 (it is at schema version {}, this build writes {}). Read the plan with\n  \
                 obop migrate plan --db {db_hint}\n\
                 and run the steps with `obop migrate run --db {db_hint}`; on PostgreSQL that is the \
                 gated procedure of docs/DEPLOY.md (a verified backup, `obop migrate rehearse`, then \
                 `obop migrate run --backup FILE --rehearsal RECEIPT --disk-ok`). Or start once with \
                 --auto-migrate (OBOP_AUTO_MIGRATE=1), which takes the backup first when \
                 OBOP_BACKUP_DIR is set.",
                st.pending.len(),
                st.stored.unwrap_or(0),
                st.latest
            ));
        }
        let r = self.run_with(opts)?;
        Ok(r.applied
            .iter()
            .map(|(v, n, d)| format!("migrated to {v}: {n} ({d})"))
            .collect())
    }

    /// Record a rollback by restore: why, from which backup, what the restored database held
    /// before and what the migration had written. Written into the restored database, so it is
    /// the first thing its ledger shows afterwards.
    pub fn record_rollback(
        &self,
        reason: &str,
        backup_id: &str,
        schema_before: Option<u32>,
        schema_after: Option<u32>,
        discarded: &[Entry],
    ) -> Result<(), String> {
        let (id, fields) =
            self.rollback_row(reason, backup_id, schema_before, schema_after, discarded);
        self.backend.apply(&[Op::Insert {
            model: ledger::MODEL.into(),
            id,
            fields,
        }])
    }

    /// The ledger row of a rollback, as `(id, fields)`, for a caller that writes it in the same
    /// transaction as the restore itself.
    pub fn rollback_row(
        &self,
        reason: &str,
        backup_id: &str,
        schema_before: Option<u32>,
        schema_after: Option<u32>,
        discarded: &[Entry],
    ) -> (String, Fields) {
        let id = format!("core/rollback-{}", ledger::now_ms());
        let mut f = Fields::new();
        f.insert("module".into(), J::from("core"));
        f.insert("kind".into(), J::from("rollback"));
        f.insert("step".into(), J::from("rollback"));
        f.insert(
            "name".into(),
            J::from("rollback by restore of a verified backup"),
        );
        f.insert("class".into(), J::from("contract"));
        f.insert("ddl".into(), J::from("none"));
        f.insert(
            "checksum".into(),
            J::from(ledger::sha256_hex(reason.as_bytes())),
        );
        f.insert("status".into(), J::from("applied"));
        f.insert("at".into(), J::from(now_secs()));
        f.insert("duration_ms".into(), J::from(0));
        f.insert("by".into(), J::from(self.actor.as_str()));
        f.insert("role".into(), J::from("application"));
        f.insert("app_version".into(), J::from(obop_types::CORE_VERSION));
        f.insert("backup_id".into(), J::from(backup_id));
        f.insert("restore_point".into(), J::Null);
        f.insert("version".into(), schema_after.map_or(J::Null, J::from));
        f.insert("note".into(), J::from(reason));
        f.insert(
            "schema_before".into(),
            schema_before.map_or(J::Null, J::from),
        );
        f.insert(
            "discarded".into(),
            J::Array(
                discarded
                    .iter()
                    .map(|e| {
                        serde_json::json!({"id": e.id, "name": e.name, "status": e.status.as_str(), "at": e.at})
                    })
                    .collect(),
            ),
        );
        (id, f)
    }
}

#[cfg(test)]
mod ledger_tests;
#[cfg(test)]
mod modlink_tests;
#[cfg(test)]
mod modread_tests;
#[cfg(test)]
mod modsteps_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod sqllint_escape_tests;
#[cfg(test)]
mod sqllint_forms_tests;
#[cfg(test)]
mod sqllint_round3_tests;
#[cfg(test)]
mod sqllint_round4_tests;
#[cfg(test)]
mod sqllint_round5_tests;
#[cfg(test)]
mod sqllint_tests;
#[cfg(test)]
mod tests;
