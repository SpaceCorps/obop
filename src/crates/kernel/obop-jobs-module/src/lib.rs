//! The `jobs` module (D100, J2): the commands that list, create, pause, resume and delete
//! schedules. The model `schedule` is declared in the registry like any other, so REST, MCP and
//! the CLI (`obop call schedule create ...`) are generated from it and carry the same permission
//! group (`jobs.admin`), the approval rule for agents and the security log.
//!
//! The store behind the commands is the job store of `obop-jobs`. A host attaches it with
//! [`Jobs::attach`]; until it does, the writes answer that the job store is not started.
//! `obop serve` attaches one when the instance runs a jobs role, or when the job schema already
//! exists (the ledger step `jobs/0001`, D73). Without a store the reads (`list`, `search`) answer that there are no schedules, so the back office and
//! the command palette, which read every model, show an empty list and not an error; `get` says
//! there is no such schedule, and the writes say the store is not started.
//!
//! `background_work.status` says whether the store is attached and which of the jobs roles the
//! answering process runs, for the Jobs page (U041). It is a model without records.
//!
//! `schedule` is a computed model: the rows are read from the job store, not from the record
//! store, so a change to a schedule is not a record write. `list` and `search` still follow every
//! rule of the generated reads (`Dispatcher::list_rows` and `search_rows`): filter, order,
//! `limit` and `offset`, the cursor paging of D78 (`after`, `next`, `total`) and `aggregate`. A
//! schedule that does not exist is `record_not_found`, as for any model. Each command that changes one writes
//! an event to the security log (`schedule_created`, `schedule_paused`, `schedule_resumed` and
//! `schedule_deleted`) with who asked, the schedule's id and its timetable.

use obop_commands::{Actor, Dispatcher, Store, Value, audit};
use obop_jobs::{JobError, JobStore, Missed, NewSchedule, Schedule};
use obop_registry::{CommandDef, FieldDef as F, FieldKind, ModelDef, Module, ModuleMeta};
use obop_storage::Fields;
use obop_types::DataClass::{Internal, None as NoClass};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, Weak};

mod job;
mod queue;

pub use job::JOB;
pub use queue::QUEUE;

/// Who may see and change schedules. `platform.admin` holds every group.
pub const ADMIN: &str = "jobs.admin";
/// The model of a schedule.
pub const SCHEDULE: &str = "schedule";
/// The model of what this process does with background work: no records, one command `status`.
pub const WORK: &str = "background_work";

/// The job store the commands work on, attached by the host.
#[derive(Default)]
pub struct Jobs {
    store: RwLock<Option<Arc<dyn JobStore>>>,
    /// Whether this process runs the scheduler and the workers.
    roles: RwLock<(bool, bool)>,
    /// Whether this build has a job handler: with none, no queue's job can run here.
    handlers: AtomicBool,
}

impl Jobs {
    pub fn new() -> Arc<Jobs> {
        Arc::new(Jobs::default())
    }

    /// Use `store` for every command from now on.
    pub fn attach(&self, store: Arc<dyn JobStore>) {
        *self.store.write().unwrap_or_else(|e| e.into_inner()) = Some(store);
    }

    /// Say which of the jobs roles this process runs, once the host has started them
    /// (`background_work.status` answers with it). `workers` is whether worker threads were
    /// started, which a build with no job handler never does.
    pub fn runs(&self, scheduler: bool, workers: bool) {
        *self.roles.write().unwrap_or_else(|e| e.into_inner()) = (scheduler, workers);
    }

    /// Say whether this build has a job handler, with or without a jobs role.
    pub fn handles(&self, any: bool) {
        self.handlers.store(any, Ordering::Relaxed);
    }

    /// Whether a store is attached.
    pub fn attached(&self) -> bool {
        self.store
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// The attached store, if any. What a native module's jobs handle asks (D100 Decision 12).
    pub fn current(&self) -> Option<Arc<dyn JobStore>> {
        self.store.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn get(&self) -> Result<Arc<dyn JobStore>, String> {
        self.store
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| {
                "the job store is not started on this instance: schedules, queues and jobs need it (D100)"
                    .into()
            })
    }
}

pub(crate) fn t(name: &'static str, desc: &'static str) -> F {
    F::new(name, desc, NoClass, false, ADMIN)
}

fn schedule_model() -> ModelDef {
    ModelDef {
        name: SCHEDULE,
        description: "A timetable that puts a job in a queue at each slot: five cron fields or @every, read in a named time zone. The id of a record is its name",
        read_group: ADMIN,
        write_group: ADMIN,
        access: None,
        fields: vec![
            t("name", "The name of the schedule: 1 to 64 characters from a-z 0-9 _ . : -")
                .required(),
            t("queue", "The queue the jobs go to").required(),
            t("kind", "The kind of the jobs").required(),
            t("timetable", "Five cron fields (minute hour day-of-month month day-of-week), a macro (@hourly, @daily, @weekly, @monthly, @yearly) or @every followed by a duration such as 90s, 5m or 1h30m")
                .required(),
            t("zone", "The IANA time zone a cron timetable is read in, such as Europe/Stockholm; the instance's zone when not given"),
            t("missed", "What to do with slots that came due while nothing ran: skip drops them (the latest still runs when it is at most the grace period late), catch_up runs once for the latest")
                .select(&["skip", "catch_up"]),
            t("grace_seconds", "Under skip, how late the latest due slot may be and still run (default 60, at most 86,400)")
                .kind(FieldKind::Number),
            F::new("payload", "The input of every job, as JSON text (default {}); ids and cursors, never personal data", Internal, false, ADMIN)
                .kind(FieldKind::LongText),
            t("next_slot", "The next slot that has not been handled").datetime().readonly(),
            t("last_slot", "The latest slot that was handled").datetime().readonly(),
            t("paused", "A paused schedule does not fire").kind(FieldKind::Bool).readonly(),
            t("paused_by", "Who paused it").readonly(),
            t("paused_reason", "Why it was paused").readonly(),
            t("reason", "Input of pause: why the schedule is paused; stored as paused_reason"),
            t("declared", "Made by code that declares its schedules, not by a command; deleting it lasts until the code declares it again")
                .kind(FieldKind::Bool)
                .readonly(),
            t("recorded_at", "When it was made").datetime().readonly(),
            t("modified_at", "When it last changed").datetime().readonly(),
        ],
        commands: vec![
            // Stopping work is the safe direction and the kill switch of a feed: an agent may do
            // it without a person's approval. Starting it again needs one.
            CommandDef::new(
                "pause",
                "Stop a schedule from firing; the reason is kept. Slots that pass meanwhile are not caught up",
                ADMIN,
            )
            .needs(&["reason"]),
            CommandDef::new(
                "resume",
                "Let a paused schedule fire again from its next slot after now",
                ADMIN,
            )
            .approval(),
        ],
        ext: Default::default(),
    }
}

fn work_model() -> ModelDef {
    let flag =
        |name: &'static str, desc: &'static str| t(name, desc).kind(FieldKind::Bool).readonly();
    ModelDef {
        name: WORK,
        description: "What the server that answers does with background work: whether it has the job store, whether its build has jobs that can run, and whether it runs the scheduler and the workers. It has no records",
        read_group: ADMIN,
        write_group: ADMIN,
        access: None,
        fields: vec![
            flag(
                "attached",
                "The job store is set up here: schedules, queues and jobs work",
            ),
            flag(
                "scheduler",
                "This server puts the jobs of the schedules in their queues",
            ),
            flag("workers", "This server runs the jobs"),
            flag(
                "handlers",
                "An app of this server has jobs that the workers can run",
            ),
        ],
        commands: vec![CommandDef::new(
            "status",
            "Whether background work is set up, and whether this server runs it",
            ADMIN,
        )],
        ext: Default::default(),
    }
}

/// The module: the models `queue`, `job`, `schedule` and `background_work`.
pub fn module() -> Module {
    let m = Module {
        id: "jobs".into(),
        name: "Jobs".into(),
        models: vec![queue::model(), job::model(), schedule_model(), work_model()],
        network_destinations: vec![],
        description: "Queued and scheduled work: schedules in a time zone that put a job in a queue at each slot, once however many processes run a scheduler.".into(),
        translations: Default::default(),
        meta: ModuleMeta::first_party(
            "Schedules for background work: cron or every-N timetables in a named time zone, with a missed-run policy.",
            &["platform"],
            &["jobs", "schedule", "cron"],
            "clock",
            &[],
        )
        .home("overview"),
    };
    m.translated(&[
        include_str!("../../../../packages/labels/en/jobs.toml"),
        include_str!("../../../../packages/labels/de/jobs.toml"),
        include_str!("../../../../packages/labels/fr/jobs.toml"),
        include_str!("../../../../packages/labels/pl/jobs.toml"),
        include_str!("../../../../packages/labels/fi/jobs.toml"),
        include_str!("../../../../packages/labels/sv/jobs.toml"),
        include_str!("../../../../packages/labels/es/jobs.toml"),
    ])
}

pub(crate) type M = BTreeMap<String, Value>;

pub(crate) fn map(v: &Value) -> Result<&M, String> {
    match v {
        Value::Map(m) => Ok(m),
        _ => Err("expected an object".into()),
    }
}

pub(crate) fn txt<'a>(m: &'a M, k: &str) -> &'a str {
    match m.get(k) {
        Some(Value::Text(t)) => t.trim(),
        _ => "",
    }
}

pub(crate) fn present(m: &M, k: &str) -> bool {
    match m.get(k) {
        None | Some(Value::Null) => false,
        Some(Value::Text(t)) => !t.trim().is_empty(),
        Some(_) => true,
    }
}

pub(crate) fn failed(e: JobError) -> String {
    e.to_string()
}

pub(crate) fn instant(ms: u64) -> J {
    if ms == 0 || ms >= obop_jobs::NEVER_MS {
        J::Null
    } else {
        // The canonical text of a stored instant (`YYYY-MM-DDTHH:MM:SS.ffffffZ`, D72): the one
        // spelling that filters and order on a datetime field read (`stored_instant`).
        i64::try_from(ms)
            .ok()
            .and_then(|m| m.checked_mul(1_000))
            .and_then(obop_values::Instant::from_micros)
            .map_or(J::Null, |i| J::from(i.canonical()))
    }
}

fn fields_of(s: &Schedule) -> Fields {
    let mut f = Fields::new();
    let mut put = |k: &str, v: J| {
        if !v.is_null() {
            f.insert(k.into(), v);
        }
    };
    put("name", json!(s.id));
    put("queue", json!(s.queue));
    put("kind", json!(s.kind));
    put("timetable", json!(s.timetable));
    put("zone", json!(s.zone));
    put("missed", json!(s.missed.as_str()));
    put("grace_seconds", json!(s.grace_ms / 1_000));
    put("payload", json!(s.payload.to_string()));
    put("next_slot", instant(s.next_slot_ms));
    put("last_slot", instant(s.last_slot_ms));
    put("paused", json!(s.paused));
    put("paused_by", json!(s.paused_by));
    put("paused_reason", json!(s.paused_reason));
    put("declared", json!(s.declared));
    put("recorded_at", instant(s.created_ms));
    put("modified_at", instant(s.updated_ms));
    f
}

fn row(s: &Schedule) -> Value {
    let mut o = fields_of(s);
    o.insert("id".into(), J::from(s.id.as_str()));
    Value::from_json(&J::Object(o))
}

pub(crate) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Bind the commands of the module to the dispatcher. `store` is the record store: the security
/// log lives in it.
pub fn register(d: &Arc<Dispatcher>, store: &Store, jobs: &Arc<Jobs>) {
    let m = module();
    queue::register(d, store, jobs, &m);
    job::register(d, store, jobs, &m);
    let j = jobs.clone();
    d.register_read(
        &m,
        WORK,
        "status",
        Box::new(move |_| {
            let (scheduler, workers) = *j.roles.read().unwrap_or_else(|e| e.into_inner());
            Ok(Value::map([
                ("attached", Value::Bool(j.attached())),
                ("scheduler", Value::Bool(scheduler)),
                ("workers", Value::Bool(workers)),
                ("handlers", Value::Bool(j.handlers.load(Ordering::Relaxed))),
            ]))
        }),
    );
    let backend = store.backend();
    let def = m
        .models
        .iter()
        .find(|x| x.name == SCHEDULE)
        .expect("declared")
        .clone();

    // Reads: computed from the job store, with the paging, cursor and aggregate rules of the
    // generated reads (D78, D76).
    let j = jobs.clone();
    d.register(
        &m,
        SCHEDULE,
        "get",
        Box::new(move |input| {
            let id = txt(map(input)?, "id").to_string();
            let found = match j.current() {
                Some(store) => store.schedule(&id).map_err(failed)?,
                None => None,
            };
            match found {
                Some(s) => Ok(row(&s)),
                None => Err(no_schedule(&id)),
            }
        }),
    );
    let (j, dd, st, w) = (jobs.clone(), def.clone(), store.clone(), Arc::downgrade(d));
    d.register_with_actor(
        &m,
        SCHEDULE,
        "list",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            let rows = j
                .current()
                .map_or(Ok(Vec::new()), |store| rows_of(&*store))?;
            Ok(Value::List(d.list_rows(&st, &dd, input, rows)?))
        }),
    );
    let (j, dd, st, w) = (jobs.clone(), def.clone(), store.clone(), Arc::downgrade(d));
    d.register_with_actor(
        &m,
        SCHEDULE,
        "search",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            let rows = j
                .current()
                .map_or(Ok(Vec::new()), |store| rows_of(&*store))?;
            d.search_rows(&st, &dd, input, rows)
        }),
    );

    // Writes.
    let (j, b, w): (_, _, Weak<Dispatcher>) = (jobs.clone(), backend.clone(), Arc::downgrade(d));
    d.register_with_actor(
        &m,
        SCHEDULE,
        "create",
        Box::new(move |input| {
            let who = Actor::from_input(input);
            let m = map(input)?;
            let zone = if present(m, "zone") {
                txt(m, "zone").to_string()
            } else {
                // The instance's own zone (OBOP_ZONE), as a person who names none expects.
                w.upgrade()
                    .map(|d| d.zones().platform().name().to_string())
                    .unwrap_or_else(|| "UTC".into())
            };
            let missed = if present(m, "missed") {
                Missed::parse(txt(m, "missed")).map_err(failed)?
            } else {
                Missed::Skip
            };
            let grace_ms = match m.get("grace_seconds") {
                None | Some(Value::Null) => obop_jobs::DEFAULT_GRACE_MS,
                Some(Value::Int(n)) if (0..=86_400).contains(n) => *n as u64 * 1_000,
                Some(_) => return Err("grace_seconds is a whole number from 0 to 86400".into()),
            };
            let payload: J = if present(m, "payload") {
                serde_json::from_str(txt(m, "payload"))
                    .map_err(|e| format!("the payload is not JSON text: {e}"))?
            } else {
                json!({})
            };
            let new = NewSchedule {
                id: txt(m, "name").to_string(),
                queue: txt(m, "queue").to_string(),
                kind: txt(m, "kind").to_string(),
                payload,
                timetable: txt(m, "timetable").to_string(),
                zone,
                missed,
                grace_ms,
            };
            let made = j.get()?.create_schedule(new).map_err(failed)?;
            audit::record_event(
                &*b,
                now_secs(),
                &made.id,
                "schedule_created",
                &who.caller,
                &format!("{} on queue {}", timetable_of(&made), made.queue),
            );
            Ok(row(&made))
        }),
    );

    let (j, b) = (jobs.clone(), backend.clone());
    d.register_with_actor(
        &m,
        SCHEDULE,
        "pause",
        Box::new(move |input| {
            let who = Actor::from_input(input);
            let m = map(input)?;
            let id = txt(m, "id");
            let reason = txt(m, "reason");
            let store = j.get()?;
            // A schedule that is paused already stays as it is: the first who and why stand,
            // and a change that did not happen writes no event (D100 Decision 8).
            let before = read_one(&*store, id)?;
            if before.paused {
                return Ok(row(&before));
            }
            store
                .pause_schedule(id, &who.caller, reason)
                .map_err(|e| not_found_or(e, id))?;
            let s = read_one(&*store, id)?;
            audit::record_event(
                &*b,
                now_secs(),
                id,
                "schedule_paused",
                &who.caller,
                &format!("{}; reason: {reason}", timetable_of(&s)),
            );
            Ok(row(&s))
        }),
    );

    let (j, b) = (jobs.clone(), backend.clone());
    d.register_with_actor(
        &m,
        SCHEDULE,
        "resume",
        Box::new(move |input| {
            let who = Actor::from_input(input);
            let id = txt(map(input)?, "id");
            let store = j.get()?;
            // A schedule that is not paused has nothing to resume: no change, so no event.
            let before = read_one(&*store, id)?;
            if !before.paused {
                return Ok(row(&before));
            }
            store.resume_schedule(id).map_err(|e| not_found_or(e, id))?;
            let s = read_one(&*store, id)?;
            audit::record_event(
                &*b,
                now_secs(),
                id,
                "schedule_resumed",
                &who.caller,
                &timetable_of(&s),
            );
            Ok(row(&s))
        }),
    );

    let (j, b) = (jobs.clone(), backend);
    d.register_with_actor(
        &m,
        SCHEDULE,
        "delete",
        Box::new(move |input| {
            let who = Actor::from_input(input);
            let id = txt(map(input)?, "id");
            let store = j.get()?;
            let old = store.schedule(id).map_err(failed)?;
            store.delete_schedule(id).map_err(|e| not_found_or(e, id))?;
            audit::record_event(
                &*b,
                now_secs(),
                id,
                "schedule_deleted",
                &who.caller,
                &old.map(|s| timetable_of(&s)).unwrap_or_default(),
            );
            Ok(Value::map([("id", Value::text(id))]))
        }),
    );
}

fn read_one(store: &dyn JobStore, id: &str) -> Result<Schedule, String> {
    store
        .schedule(id)
        .map_err(failed)?
        .ok_or_else(|| no_schedule(id))
}

/// The refusal for a schedule that does not exist: `record_not_found`, as for a record of any
/// other model (L30).
fn no_schedule(id: &str) -> String {
    obop_commands::errors::no_record(SCHEDULE, id)
}

/// A store's error, with "no such schedule" answered as [`no_schedule`].
fn not_found_or(e: JobError, id: &str) -> String {
    match e {
        JobError::NotFound => no_schedule(id),
        e => failed(e),
    }
}

/// The timetable of a schedule as the security log names it: `@daily in Europe/Stockholm`.
fn timetable_of(s: &Schedule) -> String {
    format!("{} in {}", s.timetable, s.zone)
}

fn rows_of(store: &dyn JobStore) -> Result<Vec<(String, Fields)>, String> {
    Ok(store
        .schedules()
        .map_err(failed)?
        .iter()
        .map(|s| (s.id.clone(), fields_of(s)))
        .collect())
}

pub(crate) fn with_id(id: &str, f: &Fields) -> Value {
    let mut o = f.clone();
    o.insert("id".into(), J::from(id));
    Value::from_json(&J::Object(o))
}

#[cfg(test)]
mod tests;
