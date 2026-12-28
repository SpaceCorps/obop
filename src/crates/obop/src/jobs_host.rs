//! The job runner inside `obop serve` (D100, J3): the process roles, the ledger step that installs
//! the job schema, the job store the commands read, and the runner that claims jobs and fires
//! schedules.
//!
//! **Roles** (`obop serve --roles http,scheduler,workers`, or `OBOP_ROLES`; D37 and Q93):
//! `http` serves the REST API, MCP and the back office, and keeps the other background services of
//! the server (outbound mail and connector deliveries, scheduled backups, the upload clean-up);
//! `scheduler` calls `fire_due`; `workers` claims and runs jobs; `jobs` is both of those and the
//! name D37's `cron` becomes if Q93 is answered yes (`cron` is accepted as the scheduler); `all`
//! is every role. With no `--roles` and no `OBOP_ROLES` the process is `http` and nothing else
//! changes. `bus`, `ext` and `hub` of D37 are not built and are refused by name.
//!
//! **The schema step** `jobs/0001` is a row of the migration ledger written by this module (as
//! `mileage/0001` is), not a core step of the gated plan: the tables are new and empty, so the DDL
//! is instant and has nothing to back up or rehearse. It is applied by `obop migrate jobs`, and by
//! `obop serve` when a jobs role is on and the database may migrate itself (SQLite by default,
//! PostgreSQL with `--auto-migrate`); otherwise a jobs role refuses to start and says which command
//! to run. The ledger row holds the digest of the schema SQL: a build whose SQL differs from the
//! recorded digest refuses to start the jobs roles, so an edited step never reaches a database
//! unannounced.
//!
//! The row alone is not believed: it is a record, so a restore brings it into a new database,
//! while the job tables are not in a backup. A row without the tables counts as a step that has not
//! run, and the step runs again.
//!
//! **The jobs of native modules** (D100 Decision 12). The handlers that the native modules of the
//! build declare (`NativeModule::job_handlers`) are the runner's handlers on a process with the
//! `workers` role, each run with its module's own context. A process with the `scheduler` role
//! declares the modules' schedules when it starts (`declare_schedules`), and pauses a declared
//! schedule that the build no longer declares (its module is switched off, or dropped it); it
//! resumes such a schedule when a build declares it again. A schedule a person paused stays paused.
//!
//! **Which processes have the store.** A process with a jobs role has it. A process with only
//! `http` has it too when the step has run (a worker node made the schema), so that the Jobs page
//! and the commands work on every web node, and so do `obop call` and `obop mcp`. Without the step
//! the commands answer that the job store is not started. A process without a jobs role that cannot
//! open the store (a PostgreSQL role with no grant on it, say) says why and goes on without it.

use crate::App;
use obop_jobs::{
    HandlerCtx, Handlers, JobError, JobStore, PgJobs, Runner, RunnerConfig, Shutdown, SqliteJobs,
    effective_concurrency, schema_digest, sqlite_schema_digest,
};
use obop_migrate::ledger::{self, Entry};
use obop_storage::{Backend, Ddl};
use std::sync::Arc;
use std::time::Duration;

/// The ledger id of the step that installs the job schema.
pub const STEP_ID: &str = "jobs/0001";
const STEP_NAME: &str =
    "jobs: install the job schema (queue, job, job_run, schedule, schedule_fire)";

/// The roles of one `obop serve` process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Roles {
    pub http: bool,
    pub scheduler: bool,
    pub workers: bool,
}

impl Roles {
    /// What a process is when no role is named: today's server.
    pub const DEFAULT: Roles = Roles {
        http: true,
        scheduler: false,
        workers: false,
    };

    /// `http,scheduler` and the like: names separated by commas, spaces allowed.
    pub fn parse(text: &str) -> Result<Roles, String> {
        let mut r = Roles {
            http: false,
            scheduler: false,
            workers: false,
        };
        let mut any = false;
        for name in text.split(',').map(|n| n.trim().to_ascii_lowercase()) {
            if name.is_empty() {
                continue;
            }
            any = true;
            match name.as_str() {
                "http" => r.http = true,
                "scheduler" | "cron" => r.scheduler = true,
                "workers" => r.workers = true,
                "jobs" => {
                    r.scheduler = true;
                    r.workers = true;
                }
                "all" => {
                    r.http = true;
                    r.scheduler = true;
                    r.workers = true;
                }
                "bus" | "ext" | "hub" => {
                    return Err(format!(
                        "the role {name} of D37 is not built; the roles are http, scheduler (or cron), workers, jobs (scheduler and workers) and all"
                    ));
                }
                other => {
                    return Err(format!(
                        "unknown role {other:?}: the roles are http, scheduler (or cron), workers, jobs (scheduler and workers) and all"
                    ));
                }
            }
        }
        if any {
            Ok(r)
        } else {
            Err("--roles needs at least one role: http, scheduler, workers, jobs or all".into())
        }
    }

    /// The roles of the flag, else of `OBOP_ROLES`, else the default.
    pub fn from_args_env(flag: Option<&str>) -> Result<Roles, String> {
        match flag.map(String::from).or_else(|| {
            std::env::var("OBOP_ROLES")
                .ok()
                .filter(|v| !v.trim().is_empty())
        }) {
            Some(t) => Roles::parse(&t).map_err(|e| format!("error: {e}")),
            None => Ok(Roles::DEFAULT),
        }
    }

    /// Whether this process runs the scheduler or the workers.
    pub fn jobs(&self) -> bool {
        self.scheduler || self.workers
    }

    pub fn describe(&self) -> String {
        let mut v = Vec::new();
        if self.http {
            v.push("http");
        }
        if self.scheduler {
            v.push("scheduler");
        }
        if self.workers {
            v.push("workers");
        }
        v.join(",")
    }
}

/// What the ledger says about the schema step.
#[derive(Debug, PartialEq, Eq)]
pub enum StepState {
    Missing,
    Applied,
    /// Recorded, but the SQL of this build is not the SQL that was applied.
    Drifted(String),
}

/// What the ledger row of this build must carry: the digest of the schema SQL of the store kind.
fn checksum(kind: &str) -> String {
    let digest = if kind == "postgres" {
        schema_digest()
    } else {
        sqlite_schema_digest()
    };
    ledger::sha256_hex(format!("obop-jobs-schema/v1\nstore={kind}\ndigest={digest}\n").as_bytes())
}

pub fn step_state(db: &Arc<dyn Backend>) -> Result<StepState, String> {
    let Some(row) = db.get(ledger::MODEL, STEP_ID)? else {
        return Ok(StepState::Missing);
    };
    let Some(entry) = Entry::from_fields(STEP_ID, &row) else {
        return Ok(StepState::Missing);
    };
    if entry.status != ledger::Status::Applied {
        return Ok(StepState::Missing);
    }
    if entry.checksum != checksum(db.kind()) {
        return Ok(StepState::Drifted(format!(
            "the migration ledger says {STEP_ID} installed a job schema that is not the one this build carries (the SQL of the schema changed after the step ran): a change to the schema is a new step, so this build will not start the job roles on this database"
        )));
    }
    Ok(StepState::Applied)
}

fn sqlite_path(url: &str) -> Option<&str> {
    url.strip_prefix("sqlite://")
        .or_else(|| url.strip_prefix("sqlite:"))
}

fn unsupported(kind: &str) -> String {
    format!("the job store needs SQLite or PostgreSQL (this database is {kind})")
}

/// What the database holds: [`step_state`], and `Missing` when the ledger has the row but the job
/// tables are not there (a restore into a new database brings the records and not the tables).
pub fn schema_state(db: &Arc<dyn Backend>, url: &str) -> Result<StepState, String> {
    let state = step_state(db)?;
    if state != StepState::Applied {
        return Ok(state);
    }
    let present = match db.kind() {
        "postgres" => PgJobs::installed(url),
        "sqlite" => SqliteJobs::installed(sqlite_path(url).ok_or_else(|| unsupported("sqlite"))?),
        k => return Err(unsupported(k)),
    }
    .map_err(|e| e.to_string())?;
    Ok(if present {
        StepState::Applied
    } else {
        StepState::Missing
    })
}

/// Run the step: make the schema when it is not there, then record it. `true` when it
/// ran now, `false` when it had run already. Idempotent and safe for several processes at once (the
/// DDL is `IF NOT EXISTS` under the schema lock; two rows of the same id are one row).
pub fn install(db: &Arc<dyn Backend>, url: &str, by: &str) -> Result<bool, String> {
    match schema_state(db, url)? {
        StepState::Applied => return Ok(false),
        StepState::Drifted(m) => return Err(m),
        StepState::Missing => {}
    }
    let began = ledger::now_ms();
    match db.kind() {
        "postgres" => {
            PgJobs::open(url, Ddl::IfMissing).map_err(|e| e.to_string())?;
        }
        "sqlite" => {
            let path = sqlite_path(url).ok_or_else(|| unsupported("sqlite"))?;
            SqliteJobs::open(path).map_err(|e| e.to_string())?;
        }
        k => return Err(unsupported(k)),
    }
    let entry = Entry {
        id: STEP_ID.into(),
        module: "jobs".into(),
        kind: "rust".into(),
        step: "0001".into(),
        version: None,
        name: STEP_NAME.into(),
        class: ledger::Class::Expand,
        ddl: ledger::Ddl::Instant,
        checksum: checksum(db.kind()),
        status: ledger::Status::Applied,
        at: ledger::now_secs(),
        duration_ms: ledger::now_ms().saturating_sub(began),
        by: by.into(),
        role: "application".into(),
        app_version: obop_types::CORE_VERSION.into(),
        backup_id: None,
        restore_point: None,
        note: String::new(),
        attempts: 1,
    };
    db.apply(&[entry.put()])?;
    Ok(true)
}

/// Open the job store on a database whose schema exists; nothing is created.
pub fn open_store(url: &str, kind: &str) -> Result<Arc<dyn JobStore>, JobError> {
    match kind {
        "postgres" => Ok(Arc::new(PgJobs::open(url, Ddl::Never)?)),
        "sqlite" => {
            let path =
                sqlite_path(url).ok_or_else(|| JobError::Unavailable(unsupported("sqlite")))?;
            Ok(Arc::new(SqliteJobs::open_existing(
                path,
                obop_jobs::Options::default(),
            )?))
        }
        k => Err(JobError::Unavailable(unsupported(k))),
    }
}

/// The error of an open, with where to look when it is a missing grant (SQLSTATE 42501).
fn explain(e: &JobError) -> String {
    let text = e.to_string();
    if text.contains("(42501)") {
        format!("{text}: grant this role the job tables (docs/DEPLOY.md, \"Background jobs\")")
    } else {
        text
    }
}

/// `obop migrate jobs [--db URL]`: install the job schema.
pub fn migrate_jobs(url: &str, db: &Arc<dyn Backend>) -> Result<String, String> {
    let ran = install(db, url, &crate::ops::operator_name())?;
    if ran {
        crate::ops::record_event(db, "migration_run", &format!("ran {STEP_ID}: {STEP_NAME}"));
        Ok(format!("ran {STEP_ID}: {STEP_NAME}"))
    } else {
        Ok(format!("{STEP_ID} has run already; nothing to do"))
    }
}

/// What `serve` keeps of the job side: the runner, when this process has a jobs role.
pub struct Host {
    runner: Option<Runner>,
    drain: Duration,
}

impl Host {
    pub fn none() -> Host {
        Host {
            runner: None,
            drain: Duration::ZERO,
        }
    }

    pub fn has_runner(&self) -> bool {
        self.runner.is_some()
    }

    /// Stop claiming and scheduling, wait for the running handlers up to the drain time, and give
    /// back the leases that are still held.
    pub fn shutdown(&self) -> Option<Shutdown> {
        self.runner.as_ref().map(|r| r.shutdown(self.drain))
    }
}

/// The handlers this build registers: those of its native modules that are on (D100 Decision 12),
/// each run with its module's own context, and a handler that acts as an account with that
/// account's handle (Decision 13, `account`). Core has none of its own.
pub(crate) fn handlers(app: &App) -> Handlers {
    let mut out = Handlers::new();
    let resolve = account::resolver(app);
    let log = app.store.backend();
    for m in &app.native_jobs {
        let declared: Arc<std::collections::BTreeMap<String, obop_jobs::NewSchedule>> = Arc::new(
            m.schedules
                .iter()
                .map(|s| (s.id.clone(), s.clone()))
                .collect(),
        );
        for h in &m.handlers {
            let (ctx, handler) = (m.ctx.clone(), h.clone());
            match h.account() {
                None => {
                    out.register(h.queue(), h.kind(), move |job| {
                        handler.run(&ctx, &HandlerCtx::new(job))
                    });
                }
                Some(name) => {
                    let (m, name, declared) = (m.clone(), name.to_string(), declared.clone());
                    let (resolve, log) = (resolve.clone(), log.clone());
                    out.register(h.queue(), h.kind(), move |job| {
                        account::run(&m, &handler, &name, &declared, &resolve, &log, job)
                    });
                }
            }
        }
    }
    out
}

/// Who pauses a declared schedule that the build does not declare. A schedule paused by anyone
/// else (a person, an agent) is left as it is.
pub const NOT_DECLARED_BY: &str = "obop: not declared by this build";
const NOT_DECLARED_REASON: &str = "the build of the scheduler that started does not declare this schedule: its module is switched off or no longer declares it; it is resumed when a build declares it again";

/// What [`declare_schedules`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Declared {
    /// Schedules of the build's modules, made or brought to their definition.
    pub declared: usize,
    /// Declared schedules the build does not declare, paused now.
    pub paused: usize,
    /// Schedules this rule had paused that the build declares again, resumed now.
    pub resumed: usize,
}

/// Declare the schedules of the build's native modules (D100 Decision 12), the step of a process
/// with the `scheduler` role when it starts. Idempotent: every process may run it at every start.
pub fn declare_schedules(app: &App, store: &dyn JobStore) -> Result<Declared, String> {
    let mut out = Declared::default();
    let mut ours = std::collections::BTreeSet::new();
    for m in &app.native_jobs {
        for s in &m.schedules {
            let made = store
                .declare_schedule(s.clone())
                .map_err(|e| format!("module {}: schedule {}: {e}", m.module, s.id))?;
            ours.insert(made.id.clone());
            out.declared += 1;
            if made.paused && made.paused_by == NOT_DECLARED_BY {
                store
                    .resume_schedule(&made.id)
                    .map_err(|e| format!("module {}: schedule {}: {e}", m.module, s.id))?;
                out.resumed += 1;
            }
        }
    }
    for s in store.schedules().map_err(|e| e.to_string())? {
        if s.declared && !s.paused && !ours.contains(&s.id) {
            store
                .pause_schedule(&s.id, NOT_DECLARED_BY, NOT_DECLARED_REASON)
                .map_err(|e| format!("schedule {}: {e}", s.id))?;
            out.paused += 1;
        }
    }
    Ok(out)
}

/// How many connections of the record store's pool the runner leaves to requests
/// (`OBOP_JOBS_HTTP_RESERVE`, 0 to 32, default 2).
fn http_reserve() -> Result<usize, String> {
    match std::env::var("OBOP_JOBS_HTTP_RESERVE") {
        Err(_) => Ok(2),
        Ok(v) if v.trim().is_empty() => Ok(2),
        Ok(v) => match v.trim().parse::<usize>() {
            Ok(n) if n <= 32 => Ok(n),
            _ => Err("OBOP_JOBS_HTTP_RESERVE must be a whole number from 0 to 32".into()),
        },
    }
}

/// The runner settings of the environment, checked before the database is opened so that a typo
/// stops the start with nothing written.
pub fn settings(roles: &Roles) -> Result<Option<(RunnerConfig, usize)>, String> {
    if !roles.jobs() {
        return Ok(None);
    }
    let cfg = RunnerConfig::from_env(&format!("obop-{}", std::process::id()))?;
    Ok(Some((cfg, http_reserve()?)))
}

/// Attach the job store to the app and start the runner for the roles of this process.
pub fn start(
    app: &App,
    url: &str,
    roles: &Roles,
    settings: Option<(RunnerConfig, usize)>,
    auto_migrate: bool,
) -> Result<Host, String> {
    start_with(app, url, roles, settings, auto_migrate, handlers(app))
}

/// The store for a command that runs without a server (`obop call`, `obop mcp`): what a web node
/// does. Nothing is made, claimed or scheduled.
pub fn attach(app: &App, url: &str) -> Result<(), String> {
    start(app, url, &Roles::DEFAULT, None, false).map(drop)
}

/// As [`start`], with the handlers given (the tests register their own).
pub fn start_with(
    app: &App,
    url: &str,
    roles: &Roles,
    settings: Option<(RunnerConfig, usize)>,
    auto_migrate: bool,
    handlers: Handlers,
) -> Result<Host, String> {
    let db = app.store.backend();
    let kind = db.kind();
    let state = match schema_state(&db, url) {
        Ok(state) => state,
        Err(e) if !roles.jobs() => {
            eprintln!("jobs: going on without the job store: {e}");
            return Ok(Host::none());
        }
        Err(e) => return Err(format!("error: {e}")),
    };
    if let StepState::Drifted(m) = &state {
        if roles.jobs() {
            return Err(format!("error: {m}"));
        }
        eprintln!("jobs: {m}");
        return Ok(Host::none());
    }
    if state == StepState::Missing {
        if !roles.jobs() {
            // A web node on a database nobody has installed the job schema in: the commands say
            // the store is not started.
            return Ok(Host::none());
        }
        if !auto_migrate {
            return Err(format!(
                "error: the job schema is not installed in this database: run `obop migrate jobs` once (or start with --auto-migrate); the roles {} need it",
                roles.describe()
            ));
        }
        if install(&db, url, "server")? {
            eprintln!("jobs: installed the job schema ({STEP_ID})");
        }
    }
    let store = match open_store(url, kind) {
        Ok(store) => store,
        // A web node must not stop for the job side: the commands say the store is not started.
        Err(e) if !roles.jobs() => {
            eprintln!("jobs: going on without the job store: {}", explain(&e));
            return Ok(Host::none());
        }
        Err(e) => return Err(format!("error: {}", explain(&e))),
    };
    app.jobs.attach(store.clone());
    // With no handler in the build, no queue's job runs, in this process or another (U041).
    let handled = !handlers.is_empty();
    app.jobs.handles(handled);
    let Some((mut cfg, reserve)) = settings else {
        return Ok(Host::none());
    };
    cfg.workers = roles.workers;
    cfg.scheduler = roles.scheduler;
    if roles.scheduler {
        let d = declare_schedules(app, &*store).map_err(|e| format!("error: jobs: {e}"))?;
        if d != Declared::default() {
            eprintln!(
                "jobs: scheduler: {} schedule(s) of the build's modules declared, {} paused that the build does not declare, {} resumed",
                d.declared, d.paused, d.resumed
            );
        }
    }
    let pool = (kind == "postgres")
        .then(|| obop_storage::PgPoolConfig::from_env().map(|p| p.size))
        .transpose()?;
    let wanted = cfg.max_concurrent;
    cfg.max_concurrent = effective_concurrency(wanted, pool, reserve);
    if cfg.max_concurrent < wanted {
        eprintln!(
            "jobs: {} handler(s) at most at once, not {wanted}: the record store's pool has {} connections and {reserve} are kept for requests (OBOP_JOBS_HTTP_RESERVE)",
            cfg.max_concurrent,
            pool.unwrap_or(0)
        );
    }
    if roles.workers && !handled {
        eprintln!(
            "jobs: workers: no job handler is registered in this build, so no worker thread was started"
        );
    }
    let drain = cfg.drain;
    // What `background_work.status` answers, and the Jobs page says (U041): without a handler no
    // worker thread was started, whatever the roles say.
    app.jobs.runs(roles.scheduler, roles.workers && handled);
    eprintln!(
        "jobs: roles {}; up to {} handler(s) at once, lease {} s, drain {} s",
        roles.describe(),
        cfg.max_concurrent,
        cfg.lease.as_secs(),
        drain.as_secs()
    );
    Ok(Host {
        runner: Some(Runner::start(store, handlers, cfg)),
        drain,
    })
}

mod account;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod account_tests;

#[cfg(test)]
mod module_tests;
