//! A job handler that acts as a named account (D100 Decision 13): a scheduled job writes a
//! read-only model as the account that holds its write group by name, on memory, SQLite and
//! PostgreSQL; a missing, disabled or administrative account fails the attempt as permanent with
//! the reason; an account that goes away during an attempt ends it; a schedule a person made does
//! not run as the account; the calls are the account's own, narrowed (not a person); the build
//! refuses a bad name and one account for two modules; and the security log names the account and
//! the job.

use super::*;
use crate::Build;
use obop_commands::{CallError, Principal, Store, Value};
use obop_jobs::{NewJob, NewSchedule, Outcome, State};
use obop_native::{Ctx, HandlerCtx, JobAccount, JobHandler, NATIVE_API_VERSION, NativeModule};
use obop_registry::{FieldDef, ModelDef, Module, ModuleMeta};
use obop_types::DataClass;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ID: &str = "feed";
const MODEL: &str = "feed_item";
const READER: &str = "feed.reader";
const LOADER: &str = "feed.loader";
const QUEUE: &str = "feed";
const KIND: &str = "publish";
const ACCOUNT: &str = "feed-loader";
const SCHEDULE: &str = "feed.tick";

type Notes = Arc<Mutex<Vec<String>>>;

/// A module with one read-only model, `feed_item`, written only by a direct holder of
/// `feed.loader`, and the handlers and schedules the test gives it.
struct Feed {
    handlers: Vec<JobHandler>,
    schedules: Vec<NewSchedule>,
}

fn model() -> ModelDef {
    ModelDef {
        name: MODEL,
        description: "An item a job publishes",
        read_group: READER,
        write_group: LOADER,
        access: None,
        fields: vec![
            FieldDef::new("title", "The title", DataClass::None, false, READER).required(),
        ],
        commands: vec![],
        ext: Default::default(),
    }
    .read_only()
}

impl NativeModule for Feed {
    fn native_api(&self) -> u32 {
        NATIVE_API_VERSION
    }
    fn module(&self) -> Module {
        Module {
            id: ID.into(),
            name: "Feed".into(),
            description: "A module of a test build whose job publishes as an account".into(),
            models: vec![model()],
            meta: ModuleMeta::customer("Example", "LicenseRef-Example", "A test module"),
            ..Module::default()
        }
    }
    fn register(&self, ctx: &Ctx) {
        ctx.dispatcher.register_crud(&self.module(), &ctx.store);
    }
    fn job_handlers(&self) -> Vec<JobHandler> {
        self.handlers.clone()
    }
    fn schedules(&self) -> Vec<NewSchedule> {
        self.schedules.clone()
    }
}

/// The handler: one item named after the job, written as the account; what each call answered
/// goes to `notes`.
fn publisher(notes: &Notes) -> JobHandler {
    let notes = notes.clone();
    JobHandler::acting_as(
        QUEUE,
        KIND,
        ACCOUNT,
        move |_ctx, job: &HandlerCtx<'_>, account: &JobAccount| {
            let title = format!("item of job {}", job.job().id);
            let input = Value::map([("title", Value::text(&title))]);
            let answer = account.call(&format!("{MODEL}.create"), &input);
            notes
                .lock()
                .unwrap()
                .push(format!("{}:{}", account.name(), answer.is_ok()));
            match answer {
                Ok(_) => Outcome::Done,
                Err(e) => Outcome::retriable(&format!("{e:?}")),
            }
        },
    )
}

fn build(handlers: Vec<JobHandler>, schedules: Vec<NewSchedule>) -> Build {
    Build::stock().module(Feed {
        handlers,
        schedules,
    })
}

fn add_account(app: &App, name: &str, groups: &[&str]) {
    let groups: Vec<String> = groups.iter().map(|g| g.to_string()).collect();
    obop_auth::Auth::with_test_params(app.store.backend())
        .create_user(name, "a long password for a test", &groups)
        .unwrap();
}

fn set_disabled(backend: &Arc<dyn obop_storage::Backend>, name: &str, disabled: bool) {
    let mut patch = obop_storage::Fields::new();
    patch.insert("disabled".into(), json!(disabled));
    assert!(backend.update("auth_user", name, &patch).unwrap());
}

/// The lines of the security log of `kind`, as `user|actor|detail`.
fn events(app: &App, kind: &str) -> Vec<String> {
    app.store
        .backend()
        .list(obop_commands::audit::EVENT_TABLE)
        .unwrap()
        .into_iter()
        .filter(|(_, f)| f["kind"] == json!(kind))
        .map(|(_, f)| {
            format!(
                "{}|{}|{}",
                f["user"].as_str().unwrap_or(""),
                f["actor"].as_str().unwrap_or(""),
                f["detail"].as_str().unwrap_or("")
            )
        })
        .collect()
}

fn titles(app: &App) -> Vec<String> {
    app.store
        .backend()
        .list(MODEL)
        .unwrap()
        .into_iter()
        .filter_map(|(_, f)| f["title"].as_str().map(String::from))
        .collect()
}

fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(30);
    while !ok() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A runner over the app's handlers on a job store the test gives (the memory app has none of its
/// own: as the test kit does, its jobs are in SQLite in memory).
fn runner(app: &App, store: Arc<dyn obop_jobs::JobStore>) -> obop_jobs::Runner {
    app.jobs.attach(store.clone());
    declare_schedules(app, &*store).unwrap();
    let mut cfg = obop_jobs::RunnerConfig::new("account-tests");
    cfg.max_concurrent = 2;
    cfg.poll = Duration::from_millis(20);
    cfg.schedule_tick = Duration::from_millis(100);
    obop_jobs::Runner::start(store, handlers(app), cfg)
}

fn memory_rig(b: &Build) -> (App, Arc<dyn obop_jobs::JobStore>, obop_jobs::Runner) {
    let app = App::with_build(Store::new(), b).unwrap_or_else(|e| panic!("{e}"));
    let store: Arc<dyn obop_jobs::JobStore> =
        Arc::new(obop_jobs::SqliteJobs::open(":memory:").unwrap());
    let r = runner(&app, store.clone());
    (app, store, r)
}

fn stop(r: obop_jobs::Runner) {
    r.shutdown(Duration::from_secs(5));
}

fn dead_reason(store: &dyn obop_jobs::JobStore, id: &str) -> String {
    let mut reason = String::new();
    wait("the job to be dead", || {
        let j = store.get(id).unwrap().expect("the job");
        reason = j.dead_reason.clone();
        j.state == State::Dead
    });
    reason
}

/// The scheduled run on one store: the scheduler declares `feed.tick`, its slot makes a job, the
/// handler writes `feed_item` as `feed-loader`, which holds `feed.loader` by name, the instance
/// administrator cannot write the model, and the log names the account and the job.
fn scheduled_job_writes_a_read_only_model_as_its_account(
    app: &App,
    store: &dyn obop_jobs::JobStore,
    notes: &Notes,
) {
    wait("a published item", || {
        store.last_done(QUEUE, KIND).unwrap().is_some()
    });
    let done = store.last_done(QUEUE, KIND).unwrap().unwrap();
    assert_eq!(
        done.key
            .as_deref()
            .map(|k| k.starts_with(&format!("schedule:{SCHEDULE}:"))),
        Some(true)
    );
    assert!(
        titles(app).contains(&format!("item of job {}", done.id)),
        "{:?}",
        titles(app)
    );
    assert!(notes.lock().unwrap().contains(&format!("{ACCOUNT}:true")));
    // The model is read-only: the administrator does not write it by being one (D103, P2).
    let admin = Principal::user("root", &[obop_commands::ADMIN_GROUP]);
    let refused = app.dispatcher.call(
        obop_commands::Surface::Rest,
        &admin,
        &mut obop_commands::Vault::new(),
        &format!("{MODEL}.create"),
        &Value::map([("title", Value::text("by hand"))]),
    );
    assert!(refused.is_err(), "{refused:?}");
    let ran = events(app, "job_ran_as");
    assert!(
        ran.iter()
            .any(|e| e.starts_with(&format!("{ACCOUNT}|job:{}|", done.id))
                && e.contains("1 call(s), 0 refused")),
        "{ran:?}"
    );
}

#[test]
fn a_scheduled_job_writes_a_read_only_model_as_its_account_on_memory() {
    let notes: Notes = Arc::default();
    let b = build(
        vec![publisher(&notes)],
        vec![NewSchedule::new(SCHEDULE, QUEUE, KIND, "@every 1s")],
    );
    let app = App::with_build(Store::new(), &b).unwrap();
    add_account(&app, ACCOUNT, &[LOADER, READER]);
    let store: Arc<dyn obop_jobs::JobStore> =
        Arc::new(obop_jobs::SqliteJobs::open(":memory:").unwrap());
    let r = runner(&app, store.clone());
    scheduled_job_writes_a_read_only_model_as_its_account(&app, &*store, &notes);
    stop(r);
}

#[test]
fn a_scheduled_job_writes_a_read_only_model_as_its_account_on_sqlite() {
    let path = obop_storage::testing::TempPath::new("obop-job-account-run");
    let url = path.url();
    let notes: Notes = Arc::default();
    let b = build(
        vec![publisher(&notes)],
        vec![NewSchedule::new(SCHEDULE, QUEUE, KIND, "@every 1s")],
    );
    let app = App::with_build(Store::open(&url).unwrap(), &b).unwrap();
    add_account(&app, ACCOUNT, &[LOADER]);
    let host = start_all(&app, &url);
    let store = open_store(&url, "sqlite").unwrap();
    scheduled_job_writes_a_read_only_model_as_its_account(&app, &*store, &notes);
    host.shutdown();
}

#[test]
fn a_scheduled_job_writes_a_read_only_model_as_its_account_on_postgres() {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("skipped: OBOP_TEST_POSTGRES_URL is not set");
        return;
    };
    let notes: Notes = Arc::default();
    let b = build(
        vec![publisher(&notes)],
        vec![NewSchedule::new(SCHEDULE, QUEUE, KIND, "@every 1s")],
    );
    let app = App::with_build(Store::open(db.url()).unwrap(), &b).unwrap();
    add_account(&app, ACCOUNT, &[LOADER]);
    let host = start_all(&app, db.url());
    let store = open_store(db.url(), "postgres").unwrap();
    scheduled_job_writes_a_read_only_model_as_its_account(&app, &*store, &notes);
    host.shutdown();
}

fn start_all(app: &App, url: &str) -> Host {
    let roles = Roles::parse("jobs").unwrap();
    let (mut cfg, reserve) = settings(&roles).unwrap().unwrap();
    cfg.poll = Duration::from_millis(20);
    cfg.schedule_tick = Duration::from_millis(100);
    start(app, url, &roles, Some((cfg, reserve)), true).unwrap()
}

/// A job enqueued by the module's own handle, with the key it must carry.
fn enqueue(store: &dyn obop_jobs::JobStore, key: &str) -> String {
    store
        .enqueue(NewJob::new(QUEUE, KIND, json!({})).key(key))
        .unwrap()
        .id
}

#[test]
fn a_missing_or_disabled_account_fails_the_attempt_as_permanent_with_the_reason() {
    let notes: Notes = Arc::default();
    let (app, store, r) = memory_rig(&build(vec![publisher(&notes)], vec![]));
    // No such account: the handler is not run.
    let missing = enqueue(&*store, "k-missing");
    let why = dead_reason(&*store, &missing);
    assert!(why.starts_with("permanent failure: "), "{why}");
    assert!(
        why.contains("the account feed-loader does not exist or is disabled"),
        "{why}"
    );
    // A disabled account: the same, with the same reason (as a disabled account's sessions).
    add_account(&app, ACCOUNT, &[LOADER]);
    set_disabled(&app.store.backend(), ACCOUNT, true);
    let disabled = enqueue(&*store, "k-disabled");
    assert!(dead_reason(&*store, &disabled).contains("does not exist or is disabled"));
    assert!(notes.lock().unwrap().is_empty(), "the handler ran");
    let refused = events(&app, "job_account_refused");
    assert_eq!(refused.len(), 2, "{refused:?}");
    assert!(
        refused
            .iter()
            .all(|e| e.starts_with(&format!("{ACCOUNT}|job:")) && e.contains("not run:")),
        "{refused:?}"
    );
    // Enabled again: the next job runs as the account.
    set_disabled(&app.store.backend(), ACCOUNT, false);
    let ok = enqueue(&*store, "k-enabled");
    wait("the job to be done", || {
        store.get(&ok).unwrap().unwrap().state == State::Done
    });
    stop(r);
}

#[test]
fn an_account_that_holds_an_administrative_group_is_refused() {
    for (n, group) in ["platform.admin", "jobs.admin", "api.device_admin"]
        .into_iter()
        .enumerate()
    {
        let notes: Notes = Arc::default();
        let (app, store, r) = memory_rig(&build(vec![publisher(&notes)], vec![]));
        add_account(&app, ACCOUNT, &[LOADER, group]);
        let id = enqueue(&*store, &format!("k-admin-{n}"));
        let why = dead_reason(&*store, &id);
        assert!(why.starts_with("permanent failure: "), "{why}");
        assert!(
            why.contains(&format!("holds the administrative group {group}")),
            "{why}"
        );
        assert!(
            notes.lock().unwrap().is_empty(),
            "the handler ran as {group}"
        );
        stop(r);
    }
}

#[test]
fn a_schedule_a_person_made_does_not_run_as_the_account() {
    let notes: Notes = Arc::default();
    let declared = NewSchedule::new(SCHEDULE, QUEUE, KIND, "@every 1h");
    let (app, store, r) = memory_rig(&build(vec![publisher(&notes)], vec![declared]));
    add_account(&app, ACCOUNT, &[LOADER]);
    // What `schedule.create` makes (a person with `jobs.admin`): a schedule the build does not
    // declare, for the handler's queue and kind.
    store
        .create_schedule(NewSchedule::new("by.hand", QUEUE, KIND, "@every 1s"))
        .unwrap();
    let mut dead = None;
    wait("the job of the person's schedule", || {
        dead = store.dead(Some(QUEUE), 10).unwrap().into_iter().next();
        dead.is_some()
    });
    let dead = dead.unwrap();
    assert!(
        dead.key
            .as_deref()
            .unwrap()
            .starts_with("schedule:by.hand:"),
        "{dead:?}"
    );
    assert!(
        dead.dead_reason.contains(
            "the schedule by.hand made it, and the module does not declare that schedule"
        ),
        "{}",
        dead.dead_reason
    );
    assert!(notes.lock().unwrap().is_empty(), "the handler ran");
    stop(r);
}

/// What a person with `jobs.admin` does through the commands: delete the declared schedule and
/// make one of the same id, for the handler's queue and kind, with the payload and the timetable
/// they choose (`payload` None: the declared payload, an empty object).
fn replace_by_hand(app: &App, payload: Option<&str>) {
    let ops = Principal::user("ops", &["jobs.admin"]);
    let call = |command: &str, input: Value| {
        app.dispatcher
            .call(
                obop_commands::Surface::Rest,
                &ops,
                &mut obop_commands::Vault::new(),
                command,
                &input,
            )
            .unwrap_or_else(|e| panic!("{command}: {e:?}"))
    };
    call(
        "schedule.delete",
        Value::map([("id", Value::text(SCHEDULE))]),
    );
    let base = |p: Option<&str>| match p {
        Some(p) => Value::map([
            ("name", Value::text(SCHEDULE)),
            ("queue", Value::text(QUEUE)),
            ("kind", Value::text(KIND)),
            ("timetable", Value::text("@every 1s")),
            ("payload", Value::text(p)),
        ]),
        None => Value::map([
            ("name", Value::text(SCHEDULE)),
            ("queue", Value::text(QUEUE)),
            ("kind", Value::text(KIND)),
            ("timetable", Value::text("@every 1s")),
        ]),
    };
    call("schedule.create", base(payload));
}

/// The first dead job of the queue, once there is one.
fn first_dead(store: &dyn obop_jobs::JobStore) -> obop_jobs::Job {
    let mut dead = None;
    wait("a dead job", || {
        dead = store.dead(Some(QUEUE), 10).unwrap().into_iter().next();
        dead.is_some()
    });
    dead.unwrap()
}

/// A person with `jobs.admin` deletes the module's declared schedule and makes one of the same id
/// with a payload and a timetable of their own: the job of that schedule does not run as the
/// account (the declared row is gone, the new row is not a declared one, and the job's payload is
/// not the module's).
#[test]
fn a_schedule_made_by_hand_under_a_declared_id_does_not_run_as_the_account() {
    let notes: Notes = Arc::default();
    // Declared with a timetable that does not fire during the test: only the forged one does.
    let declared = NewSchedule::new(SCHEDULE, QUEUE, KIND, "@yearly");
    let (app, store, r) = memory_rig(&build(vec![publisher(&notes)], vec![declared]));
    add_account(&app, ACCOUNT, &[LOADER]);
    replace_by_hand(&app, Some(r#"{"chosen":"by the person"}"#));
    let dead = first_dead(&*store);
    assert!(
        dead.key
            .as_deref()
            .unwrap()
            .starts_with(&format!("schedule:{SCHEDULE}:")),
        "{dead:?}"
    );
    assert!(
        dead.dead_reason.starts_with("permanent failure: "),
        "{}",
        dead.dead_reason
    );
    assert!(
        dead.dead_reason
            .contains("payload that the module's declaration"),
        "{}",
        dead.dead_reason
    );
    assert!(notes.lock().unwrap().is_empty(), "the handler ran");
    assert!(titles(&app).is_empty(), "{:?}", titles(&app));
    let refused = events(&app, "job_account_refused");
    assert!(
        refused
            .iter()
            .any(|e| e.starts_with(&format!("{ACCOUNT}|job:"))),
        "{refused:?}"
    );
    stop(r);
}

/// The same with the module's own payload (nothing differs in the job): the schedule row is a
/// person's, so its timing is not the module's, and the job is refused.
#[test]
fn a_schedule_made_by_hand_with_the_declared_payload_is_still_not_the_modules() {
    let notes: Notes = Arc::default();
    let declared = NewSchedule::new(SCHEDULE, QUEUE, KIND, "@yearly");
    let (app, store, r) = memory_rig(&build(vec![publisher(&notes)], vec![declared]));
    add_account(&app, ACCOUNT, &[LOADER]);
    replace_by_hand(&app, None);
    let dead = first_dead(&*store);
    assert!(
        dead.dead_reason
            .contains("was made by a command, not declared by the module"),
        "{}",
        dead.dead_reason
    );
    assert!(notes.lock().unwrap().is_empty(), "the handler ran");
    stop(r);
}

/// A job of the module's own schedule whose row a person deleted is refused until a build
/// declares the schedule again.
#[test]
fn a_job_of_a_deleted_declared_schedule_does_not_run_as_the_account() {
    let notes: Notes = Arc::default();
    let declared = NewSchedule::new(SCHEDULE, QUEUE, KIND, "@yearly");
    let (app, store, r) = memory_rig(&build(vec![publisher(&notes)], vec![declared]));
    add_account(&app, ACCOUNT, &[LOADER]);
    let ops = Principal::user("ops", &["jobs.admin"]);
    app.dispatcher
        .call(
            obop_commands::Surface::Rest,
            &ops,
            &mut obop_commands::Vault::new(),
            "schedule.delete",
            &Value::map([("id", Value::text(SCHEDULE))]),
        )
        .unwrap();
    let id = enqueue(&*store, &format!("schedule:{SCHEDULE}:1"));
    let why = dead_reason(&*store, &id);
    assert!(why.contains("no longer exists"), "{why}");
    assert!(notes.lock().unwrap().is_empty(), "the handler ran");
    stop(r);
}

const PAGES: u64 = 3;

/// A handler that pages: each attempt writes one item as the account, for the page its payload
/// names (the declared payload, an empty object, is page 0), and answers `More` with the next page
/// as its resume cursor (D100 Decision 12) until the last page.
fn paging_publisher(notes: &Notes) -> JobHandler {
    let notes = notes.clone();
    JobHandler::acting_as(
        QUEUE,
        KIND,
        ACCOUNT,
        move |_ctx, job: &HandlerCtx<'_>, account: &JobAccount| {
            let page = job.job().payload["page"].as_u64().unwrap_or(0);
            let title = format!("item of job {} page {page}", job.job().id);
            let input = Value::map([("title", Value::text(&title))]);
            let answer = account.call(&format!("{MODEL}.create"), &input);
            notes
                .lock()
                .unwrap()
                .push(format!("page {page}:{}", answer.is_ok()));
            match answer {
                Err(e) => Outcome::retriable(&format!("{e:?}")),
                Ok(_) if page + 1 < PAGES => Outcome::More {
                    payload: Some(json!({ "page": page + 1 })),
                    after: Duration::from_millis(1),
                },
                Ok(_) => Outcome::Done,
            }
        },
    )
}

/// A job of a declared schedule that pages with a resume cursor in `More` runs every page as the
/// account: the cursor is the module's own payload, not a payload that differs from the
/// declaration (the check the module's schedule must pass before each attempt).
fn a_paged_scheduled_job_runs_every_page_as_its_account(
    app: &App,
    store: &dyn obop_jobs::JobStore,
    notes: &Notes,
) {
    wait("a paged job to be done", || {
        store.last_done(QUEUE, KIND).unwrap().is_some()
    });
    let done = store.last_done(QUEUE, KIND).unwrap().unwrap();
    assert!(
        done.key
            .as_deref()
            .is_some_and(|k| k.starts_with(&format!("schedule:{SCHEDULE}:"))),
        "{done:?}"
    );
    assert_eq!(done.attempts as u64, PAGES, "{done:?}");
    for page in 0..PAGES {
        assert!(
            titles(app).contains(&format!("item of job {} page {page}", done.id)),
            "{:?}",
            titles(app)
        );
    }
    assert!(
        store.dead(Some(QUEUE), 10).unwrap().is_empty(),
        "{:?}",
        store.dead(Some(QUEUE), 10).unwrap()
    );
    assert!(
        events(app, "job_account_refused").is_empty(),
        "{:?}",
        events(app, "job_account_refused")
    );
    assert!(notes.lock().unwrap().contains(&"page 2:true".to_string()));
}

fn paged_build(notes: &Notes) -> Build {
    build(
        vec![paging_publisher(notes)],
        vec![NewSchedule::new(SCHEDULE, QUEUE, KIND, "@every 1s")],
    )
}

#[test]
fn a_paged_scheduled_job_runs_every_page_as_its_account_on_memory() {
    let notes: Notes = Arc::default();
    let (app, store, r) = memory_rig(&paged_build(&notes));
    add_account(&app, ACCOUNT, &[LOADER]);
    a_paged_scheduled_job_runs_every_page_as_its_account(&app, &*store, &notes);
    stop(r);
}

#[test]
fn a_paged_scheduled_job_runs_every_page_as_its_account_on_sqlite() {
    let path = obop_storage::testing::TempPath::new("obop-job-account-paged");
    let url = path.url();
    let notes: Notes = Arc::default();
    let app = App::with_build(Store::open(&url).unwrap(), &paged_build(&notes)).unwrap();
    add_account(&app, ACCOUNT, &[LOADER]);
    let host = start_all(&app, &url);
    let store = open_store(&url, "sqlite").unwrap();
    a_paged_scheduled_job_runs_every_page_as_its_account(&app, &*store, &notes);
    host.shutdown();
}

#[test]
fn a_paged_scheduled_job_runs_every_page_as_its_account_on_postgres() {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("skipped: OBOP_TEST_POSTGRES_URL is not set");
        return;
    };
    let notes: Notes = Arc::default();
    let app = App::with_build(Store::open(db.url()).unwrap(), &paged_build(&notes)).unwrap();
    add_account(&app, ACCOUNT, &[LOADER]);
    let host = start_all(&app, db.url());
    let store = open_store(db.url(), "postgres").unwrap();
    a_paged_scheduled_job_runs_every_page_as_its_account(&app, &*store, &notes);
    host.shutdown();
}

/// A person's job that was refused and is then revived (`job.revive` keeps the payload) is
/// refused again: a revive is not a page the module's handler asked for.
#[test]
fn a_revived_job_of_a_schedule_made_by_hand_is_refused_again() {
    let notes: Notes = Arc::default();
    let declared = NewSchedule::new(SCHEDULE, QUEUE, KIND, "@yearly");
    let (app, store, r) = memory_rig(&build(vec![publisher(&notes)], vec![declared]));
    add_account(&app, ACCOUNT, &[LOADER]);
    replace_by_hand(&app, Some(r#"{"chosen":"by the person"}"#));
    let dead = first_dead(&*store);
    // The person's schedule is paused so that no other job comes; then the dead one is revived.
    store.pause_schedule(SCHEDULE, "test", "test").unwrap();
    store.revive(&dead.id).unwrap();
    wait("the revived job to be refused again", || {
        let j = store.get(&dead.id).unwrap().unwrap();
        j.state == State::Dead && j.attempts >= 2
    });
    let j = store.get(&dead.id).unwrap().unwrap();
    assert!(
        j.dead_reason
            .contains("payload that the module's declaration"),
        "{}",
        j.dead_reason
    );
    assert!(notes.lock().unwrap().is_empty(), "the handler ran");
    assert!(titles(&app).is_empty(), "{:?}", titles(&app));
    stop(r);
}

/// The writes of a call carry the account as author, the surface `job` and the request
/// `job:<job id>` (the history of the record, which the model keeps for this test).
#[test]
fn the_writes_of_a_job_name_the_account_the_surface_and_the_job() {
    let notes: Notes = Arc::default();
    let (app, store, r) = memory_rig(&build(vec![publisher(&notes)], vec![]));
    add_account(&app, ACCOUNT, &[LOADER]);
    app.store.backend().track(
        MODEL,
        obop_storage::Track {
            history: true,
            fields: [("title".to_string(), obop_storage::Treat::Plain)].into(),
            ..obop_storage::Track::default()
        },
    );
    let id = enqueue(&*store, "k-history");
    wait("the job to be done", || {
        store.get(&id).unwrap().unwrap().state == State::Done
    });
    let rows = app.store.backend().list(MODEL).unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let record = rows[0].0.clone();
    let changes = app
        .store
        .backend()
        .history(&obop_storage::HistoryQuery::of(MODEL, &record, 10))
        .unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    let c = &changes[0];
    assert_eq!(c.actor, ACCOUNT, "{c:?}");
    assert_eq!(c.via.get("surface"), Some(&json!("job")), "{:?}", c.via);
    assert_eq!(
        c.via.get("request_id"),
        Some(&json!(format!("job:{id}"))),
        "{:?}",
        c.via
    );
    assert_eq!(
        c.via.get("command"),
        Some(&json!(format!("{MODEL}.create"))),
        "{:?}",
        c.via
    );
    stop(r);
}

/// A handler that panics: the attempt fails (as for any handler) and the security log still names
/// the account and the job.
#[test]
fn a_panicking_acting_handler_fails_the_attempt_and_is_logged() {
    let h = JobHandler::acting_as(QUEUE, KIND, ACCOUNT, |_, _, _| panic!("the handler broke"));
    let (app, store, r) = memory_rig(&build(vec![h], vec![]));
    add_account(&app, ACCOUNT, &[LOADER]);
    let id = store
        .enqueue(
            NewJob::new(QUEUE, KIND, json!({}))
                .key("k-panic")
                .max_attempts(1),
        )
        .unwrap()
        .id;
    let _ = dead_reason(&*store, &id);
    let ran = events(&app, "job_ran_as");
    assert!(
        ran.iter()
            .any(|e| e.starts_with(&format!("{ACCOUNT}|job:{id}|")) && e.contains("0 call(s)")),
        "{ran:?}"
    );
    stop(r);
}

#[test]
fn an_account_disabled_during_the_attempt_ends_it_as_permanent() {
    let seen: Notes = Arc::default();
    let log = seen.clone();
    let handler = JobHandler::acting_as(QUEUE, KIND, ACCOUNT, move |ctx, _job, account| {
        let first = account.call(
            &format!("{MODEL}.create"),
            &Value::map([("title", Value::text("first"))]),
        );
        // An administrator disables the account while the job runs (the test does it directly).
        set_disabled(&ctx.store.backend(), ACCOUNT, true);
        let second = account.call(
            &format!("{MODEL}.create"),
            &Value::map([("title", Value::text("second"))]),
        );
        log.lock()
            .unwrap()
            .push(format!("{}:{:?}", first.is_ok(), second.err()));
        // The handler says done; the attempt is still ended as permanent.
        Outcome::Done
    });
    let (app, store, r) = memory_rig(&build(vec![handler], vec![]));
    add_account(&app, ACCOUNT, &[LOADER]);
    let id = enqueue(&*store, "k-during");
    let why = dead_reason(&*store, &id);
    assert!(
        why.contains("the account could no longer act during the attempt")
            && why.contains("does not exist or is disabled"),
        "{why}"
    );
    assert_eq!(
        seen.lock().unwrap().clone(),
        [format!(
            "true:{:?}",
            Some(CallError::Forbidden(format!("{MODEL}.create")))
        )]
    );
    assert_eq!(titles(&app), ["first"]);
    let ran = events(&app, "job_ran_as");
    assert!(
        ran.iter().any(|e| e.contains("2 call(s), 1 refused")),
        "{ran:?}"
    );
    assert!(
        events(&app, "job_account_refused")
            .iter()
            .any(|e| e.contains("stopped:")),
    );
    stop(r);
}

/// The calls are the account's own, narrowed to its groups: a command of a group it does not hold
/// is forbidden, a command only a person may run does not exist for it, and a read works.
#[test]
fn the_calls_of_a_job_are_the_accounts_own_and_not_a_persons() {
    let seen: Arc<Mutex<BTreeMap<String, String>>> = Arc::default();
    let log = seen.clone();
    let handler = JobHandler::acting_as(QUEUE, KIND, ACCOUNT, move |_ctx, _job, account| {
        let mut m = log.lock().unwrap();
        let empty = Value::Map(Default::default());
        let answer = |r: Result<obop_commands::Response, CallError>| match r {
            Ok(_) => "ok".to_string(),
            Err(e) => format!("{e:?}"),
        };
        m.insert(
            "list".into(),
            answer(account.call(&format!("{MODEL}.list"), &empty)),
        );
        m.insert(
            "plan.approve".into(),
            answer(account.call("plan.approve", &Value::map([("id", Value::text("p1"))]))),
        );
        m.insert(
            "schedule.list".into(),
            answer(account.call("schedule.list", &empty)),
        );
        Outcome::Done
    });
    let (app, store, r) = memory_rig(&build(vec![handler], vec![]));
    add_account(&app, ACCOUNT, &[LOADER, READER]);
    let id = enqueue(&*store, "k-own");
    wait("the job to be done", || {
        store.get(&id).unwrap().unwrap().state == State::Done
    });
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen["list"], "ok");
    assert_eq!(
        seen["plan.approve"],
        format!("{:?}", CallError::UnknownCommand("plan.approve".into()))
    );
    assert_eq!(
        seen["schedule.list"],
        format!("{:?}", CallError::Forbidden("schedule.list".into()))
    );
    stop(r);
}

#[test]
fn the_build_refuses_a_bad_account_name_and_one_account_for_two_modules() {
    let notes: Notes = Arc::default();
    for bad in ["Feed-Loader", "feed loader", "service:feed", ""] {
        let h = JobHandler::acting_as(QUEUE, KIND, bad, |_, _, _| Outcome::Done);
        let e = App::with_build(Store::new(), &build(vec![h], vec![]))
            .err()
            .unwrap_or_else(|| panic!("{bad:?} was accepted"))
            .to_string();
        assert!(
            e.contains("module feed: job handler feed/publish: the account")
                && e.contains("is not the name of a local account"),
            "{e}"
        );
    }
    struct Other;
    impl NativeModule for Other {
        fn native_api(&self) -> u32 {
            NATIVE_API_VERSION
        }
        fn module(&self) -> Module {
            Module {
                id: "other".into(),
                name: "Other".into(),
                description: "A second module of a test build".into(),
                meta: ModuleMeta::customer("Example", "LicenseRef-Example", "A test module"),
                ..Module::default()
            }
        }
        fn register(&self, _: &Ctx) {}
        fn job_handlers(&self) -> Vec<JobHandler> {
            vec![JobHandler::acting_as(
                "other",
                "publish",
                ACCOUNT,
                |_, _, _| Outcome::Done,
            )]
        }
    }
    let two = build(vec![publisher(&notes)], vec![]).module(Other);
    let e = App::with_build(Store::new(), &two)
        .err()
        .unwrap()
        .to_string();
    assert!(
        e.contains("module other: a job handler acts as the account feed-loader, which a job handler of the module feed acts as"),
        "{e}"
    );
}

/// A handler made with `acting_as` and run without the account's handle (`JobHandler::run`, as a
/// runner that does not know accounts would) does not call its function: the attempt fails as
/// permanent and says why.
#[test]
fn an_acting_handler_run_without_its_handle_is_a_permanent_failure() {
    let h = JobHandler::acting_as(QUEUE, KIND, ACCOUNT, |_, _, _| panic!("ran"));
    assert_eq!(h.account(), Some(ACCOUNT));
    let app = App::with_build(Store::new(), &build(vec![], vec![])).unwrap();
    let ctx = Ctx::new(
        app.dispatcher.clone(),
        app.store.clone(),
        app.connectors.clone(),
    );
    let mut plain = obop_jobs::Handlers::new();
    plain.register(QUEUE, KIND, move |job| h.run(&ctx, &HandlerCtx::new(job)));
    let store: Arc<dyn obop_jobs::JobStore> =
        Arc::new(obop_jobs::SqliteJobs::open(":memory:").unwrap());
    let mut cfg = obop_jobs::RunnerConfig::new("account-tests-plain");
    cfg.poll = Duration::from_millis(20);
    let r = obop_jobs::Runner::start(store.clone(), plain, cfg);
    let id = enqueue(&*store, "k-plain");
    let why = dead_reason(&*store, &id);
    assert!(
        why.contains("acts as the account feed-loader and was run without its handle"),
        "{why}"
    );
    stop(r);
}
