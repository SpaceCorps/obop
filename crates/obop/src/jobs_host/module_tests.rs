//! The jobs of native modules (D100 Decision 12, J04 and J07): a module's handlers run on the
//! worker role with its own context and only on its own queues, a panic is a failed attempt of
//! the handler's class, the scheduler declares the module's schedules and pauses those of a module
//! that is switched off, the build refuses what is outside a module's namespace, and a handler
//! that waits holds no connection of the job store.

use super::*;
use crate::Build;
use obop_commands::Store;
use obop_jobs::{
    Clock, ManualClock, Missed, NewJob, NewSchedule, Options, RetryClass, State, SystemClock,
};
use obop_native::{Ctx, HandlerCtx, JobHandler, NATIVE_API_VERSION, NativeModule, Outcome};
use obop_registry::{Module, ModuleMeta};
use serde_json::json;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Seen = Arc<Mutex<Vec<String>>>;

/// A native module with no model whose jobs are given by the test.
struct Jobbed {
    id: &'static str,
    handlers: Vec<JobHandler>,
    schedules: Vec<NewSchedule>,
}

impl Jobbed {
    fn new(id: &'static str) -> Jobbed {
        Jobbed {
            id,
            handlers: Vec::new(),
            schedules: Vec::new(),
        }
    }

    fn handler(mut self, h: JobHandler) -> Jobbed {
        self.handlers.push(h);
        self
    }

    fn schedule(mut self, s: NewSchedule) -> Jobbed {
        self.schedules.push(s);
        self
    }
}

impl NativeModule for Jobbed {
    fn native_api(&self) -> u32 {
        NATIVE_API_VERSION
    }
    fn module(&self) -> Module {
        Module {
            id: self.id.into(),
            name: self.id.into(),
            description: "A module of a test build that has jobs".into(),
            meta: ModuleMeta::customer("Example", "LicenseRef-Example", "A test module"),
            ..Module::default()
        }
    }
    fn register(&self, _: &Ctx) {}
    fn job_handlers(&self) -> Vec<JobHandler> {
        self.handlers.clone()
    }
    fn schedules(&self) -> Vec<NewSchedule> {
        self.schedules.clone()
    }
}

/// A handler that notes which module's context it ran with, and the job's kind.
fn noting(queue: &str, kind: &str, seen: &Seen) -> JobHandler {
    let seen = seen.clone();
    JobHandler::new(queue, kind, move |ctx, job| {
        let module = ctx.jobs.as_ref().map_or("none", |j| j.module()).to_string();
        seen.lock()
            .unwrap()
            .push(format!("{module}:{}:{}", job.job().queue, job.job().kind));
        Outcome::Done
    })
}

fn app_of(url: &str, build: &Build) -> App {
    App::with_build(Store::open(url).unwrap(), build).unwrap_or_else(|e| panic!("{e}"))
}

fn start_all(app: &App, url: &str) -> Host {
    let roles = Roles::parse("jobs").unwrap();
    let (mut cfg, reserve) = settings(&roles).unwrap().unwrap();
    cfg.poll = Duration::from_millis(20);
    cfg.schedule_tick = Duration::from_millis(100);
    start(app, url, &roles, Some((cfg, reserve)), true).unwrap()
}

fn wait(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(secs);
    while !ok() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The scheduled run on one database: the scheduler declares `feed.tick`, its slot makes a job,
/// the module's handler runs it with the module's context and enqueues a follow-up through its
/// own handle, and the follow-up runs too.
fn scheduled_run_with_the_module_context(url: &str) {
    let seen: Seen = Arc::default();
    let follow = seen.clone();
    let module = Jobbed::new("feed")
        .handler(JobHandler::new("feed", "pull", move |ctx, job| {
            let jobs = ctx.jobs.as_ref().expect("the module's jobs handle");
            follow
                .lock()
                .unwrap()
                .push(format!("{}:feed:pull", jobs.module()));
            // The cursor of the next step is the job's own id: one follow-up per pull.
            let next = NewJob::new("feed.photos", "fetch", json!({"after": job.job().id}))
                .key(&format!("after:{}", job.job().id));
            match jobs.enqueue(next) {
                Ok(_) => Outcome::Done,
                Err(e) => Outcome::retriable(&e.to_string()),
            }
        }))
        .handler(noting("feed.photos", "fetch", &seen))
        .schedule(NewSchedule::new("feed.tick", "feed", "pull", "@every 1s"));
    let app = app_of(url, &Build::stock().module(module));
    let host = start_all(&app, url);
    let store = open_store(url, app.store.backend().kind()).unwrap();
    let s = store
        .schedule("feed.tick")
        .unwrap()
        .expect("declared at start");
    assert!(s.declared);
    wait("a pull and its follow-up", 30, || {
        store.last_done("feed.photos", "fetch").unwrap().is_some()
    });
    host.shutdown();
    let seen = seen.lock().unwrap().clone();
    assert!(seen.contains(&"feed:feed:pull".to_string()), "{seen:?}");
    assert!(
        seen.contains(&"feed:feed.photos:fetch".to_string()),
        "{seen:?}"
    );
    let pull = store.last_done("feed", "pull").unwrap().unwrap();
    assert!(pull.key.unwrap().starts_with("schedule:feed.tick:"));
}

#[test]
fn a_module_handler_runs_a_scheduled_job_with_the_module_context_on_sqlite() {
    let path = obop_storage::testing::TempPath::new("obop-module-jobs-run");
    scheduled_run_with_the_module_context(&path.url());
}

#[test]
fn a_module_handler_runs_a_scheduled_job_with_the_module_context_on_postgres() {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("skipped: OBOP_TEST_POSTGRES_URL is not set");
        return;
    };
    scheduled_run_with_the_module_context(db.url());
}

#[test]
fn a_module_handler_is_never_handed_another_modules_job() {
    let path = obop_storage::testing::TempPath::new("obop-module-jobs-own");
    let url = path.url();
    let seen: Seen = Arc::default();
    // Two modules, each with a handler of its own; and a queue that only looks like alpha's.
    let build = Build::stock()
        .module(Jobbed::new("alpha").handler(noting("alpha", "pull", &seen)))
        .module(Jobbed::new("beta").handler(noting("beta", "pull", &seen)));
    let app = app_of(&url, &build);
    let host = start_all(&app, &url);
    let store = open_store(&url, "sqlite").unwrap();
    let a = store
        .enqueue(NewJob::new("alpha", "pull", json!({})))
        .unwrap()
        .id;
    let b = store
        .enqueue(NewJob::new("beta", "pull", json!({})))
        .unwrap()
        .id;
    let loose = store
        .enqueue(NewJob::new("alphabet", "pull", json!({})))
        .unwrap()
        .id;
    wait("both modules' jobs", 30, || {
        [&a, &b]
            .iter()
            .all(|id| store.get(id).unwrap().unwrap().state == State::Done)
    });
    // A queue of no handler is never claimed: its job has not been tried.
    std::thread::sleep(Duration::from_millis(300));
    host.shutdown();
    let loose = store.get(&loose).unwrap().unwrap();
    assert_eq!((loose.state, loose.attempts), (State::Queued, 0));
    let mut seen = seen.lock().unwrap().clone();
    seen.sort();
    assert_eq!(seen, ["alpha:alpha:pull", "beta:beta:pull"]);
}

#[test]
fn a_panic_in_a_module_handler_is_a_failed_attempt_of_its_class_and_the_worker_goes_on() {
    let path = obop_storage::testing::TempPath::new("obop-module-jobs-panic");
    let url = path.url();
    let seen: Seen = Arc::default();
    let build = Build::stock().module(
        Jobbed::new("boom")
            .handler(JobHandler::new("boom", "flaky", |_, _| {
                panic!("the provider answered nonsense")
            }))
            .handler(
                JobHandler::new("boom", "fatal", |_, _| {
                    panic!("a record that cannot be read")
                })
                .on_panic(RetryClass::Permanent),
            )
            .handler(noting("boom", "fine", &seen)),
    );
    let app = app_of(&url, &build);
    let host = start_all(&app, &url);
    let store = open_store(&url, "sqlite").unwrap();
    let flaky = store
        .enqueue(NewJob::new("boom", "flaky", json!({})))
        .unwrap()
        .id;
    let fatal = store
        .enqueue(NewJob::new("boom", "fatal", json!({})))
        .unwrap()
        .id;
    wait("the two panics to be recorded", 30, || {
        store.get(&flaky).unwrap().unwrap().attempts == 1
            && store.get(&fatal).unwrap().unwrap().state == State::Dead
    });
    // The worker that ran them is still there.
    let fine = store
        .enqueue(NewJob::new("boom", "fine", json!({})))
        .unwrap()
        .id;
    wait("a job after the panics", 30, || {
        store.get(&fine).unwrap().unwrap().state == State::Done
    });
    host.shutdown();
    let flaky = store.get(&flaky).unwrap().unwrap();
    assert_eq!(flaky.state, State::Queued, "retried with backoff");
    assert_eq!(
        flaky.last_error,
        "the handler panicked: the provider answered nonsense"
    );
    assert_eq!(flaky.last_error_class(), Some(RetryClass::Retriable));
    let fatal = store.get(&fatal).unwrap().unwrap();
    assert_eq!(fatal.last_error_class(), Some(RetryClass::Permanent));
    assert!(
        fatal.dead_reason.contains("a record that cannot be read"),
        "{}",
        fatal.dead_reason
    );
}

#[test]
fn a_switched_off_module_has_no_handler_and_its_declared_schedules_are_paused_until_it_is_on_again()
{
    let clock = Arc::new(ManualClock::new(SystemClock.now_ms()));
    let store =
        obop_jobs::SqliteJobs::open_with(":memory:", Options::default().with_clock(clock.clone()))
            .unwrap();
    let seen: Seen = Arc::default();
    let build = |on: &str| {
        Build::stock()
            .optional(
                Jobbed::new("feed")
                    .handler(noting("feed", "pull", &seen))
                    .schedule(NewSchedule::new("feed.hourly", "feed", "pull", "@hourly")),
            )
            .with_optional_modules(on)
    };
    // A schedule a person made and paused, which the rule must leave alone.
    store
        .create_schedule(NewSchedule::new("manual", "other", "k", "@daily"))
        .unwrap();
    store
        .pause_schedule("manual", "ops", "maintenance")
        .unwrap();

    let on = App::with_build(Store::new(), &build("feed")).unwrap();
    assert!(!handlers(&on).is_empty());
    let d = declare_schedules(&on, &store).unwrap();
    assert_eq!((d.declared, d.paused, d.resumed), (1, 0, 0));
    // Declaring again changes nothing.
    assert_eq!(declare_schedules(&on, &store).unwrap(), d);

    let off = App::with_build(Store::new(), &build("")).unwrap();
    assert!(
        handlers(&off).is_empty(),
        "a module that is off has no handler"
    );
    let d = declare_schedules(&off, &store).unwrap();
    assert_eq!((d.declared, d.paused, d.resumed), (0, 1, 0));
    let s = store.schedule("feed.hourly").unwrap().unwrap();
    assert!(s.paused);
    assert_eq!(s.paused_by, NOT_DECLARED_BY);
    // An hour later nothing has fired for it.
    clock.advance_ms(3_600_000);
    assert!(store.fire_due(100).unwrap().is_empty());
    // Started again with the module off: nothing more to pause.
    assert_eq!(
        declare_schedules(&off, &store).unwrap(),
        Declared::default()
    );

    let again = App::with_build(Store::new(), &build("feed")).unwrap();
    let d = declare_schedules(&again, &store).unwrap();
    assert_eq!((d.declared, d.paused, d.resumed), (1, 0, 1));
    let s = store.schedule("feed.hourly").unwrap().unwrap();
    assert!(!s.paused);
    assert!(
        s.next_slot_ms > clock.now_ms(),
        "no catch-up of the hour it was off"
    );
    let manual = store.schedule("manual").unwrap().unwrap();
    assert!(
        manual.paused && manual.paused_by == "ops",
        "a person's pause stays"
    );
}

#[test]
fn a_persons_pause_of_a_declared_module_schedule_stays_through_off_and_on() {
    let clock = Arc::new(ManualClock::new(SystemClock.now_ms()));
    let store =
        obop_jobs::SqliteJobs::open_with(":memory:", Options::default().with_clock(clock.clone()))
            .unwrap();
    let seen: Seen = Arc::default();
    let build = |on: &str| {
        Build::stock()
            .optional(
                Jobbed::new("feed")
                    .handler(noting("feed", "pull", &seen))
                    .schedule(NewSchedule::new("feed.hourly", "feed", "pull", "@hourly")),
            )
            .with_optional_modules(on)
    };
    let on = App::with_build(Store::new(), &build("feed")).unwrap();
    declare_schedules(&on, &store).unwrap();
    store
        .pause_schedule("feed.hourly", "ops", "maintenance")
        .unwrap();
    // Off: already paused, so the rule leaves it as the person made it.
    let off = App::with_build(Store::new(), &build("")).unwrap();
    let d = declare_schedules(&off, &store).unwrap();
    assert_eq!((d.paused, d.resumed), (0, 0));
    // On again: the schedule is declared, and it is not resumed.
    let again = App::with_build(Store::new(), &build("feed")).unwrap();
    let d = declare_schedules(&again, &store).unwrap();
    assert_eq!((d.declared, d.paused, d.resumed), (1, 0, 0));
    let s = store.schedule("feed.hourly").unwrap().unwrap();
    assert!(
        s.paused && s.paused_by == "ops",
        "a person's pause of a declared schedule stays"
    );
}

#[test]
fn a_module_schedule_that_was_down_for_a_day_makes_one_job_and_not_a_flood() {
    let clock = Arc::new(ManualClock::new(SystemClock.now_ms()));
    let store =
        obop_jobs::SqliteJobs::open_with(":memory:", Options::default().with_clock(clock.clone()))
            .unwrap();
    let build = Build::stock().module(Jobbed::new("feed").schedule(
        NewSchedule::new("feed.minutely", "feed", "pull", "* * * * *").missed(Missed::CatchUp),
    ));
    let app = App::with_build(Store::new(), &build).unwrap();
    declare_schedules(&app, &store).unwrap();
    clock.advance_ms(86_400_000);
    let fired = store.fire_due(100).unwrap();
    assert_eq!(fired.len(), 1);
    assert!(fired[0].missed >= 1_438, "{}", fired[0].missed);
    assert!(store.fire_due(100).unwrap().is_empty());
    let q = store.stats().unwrap();
    assert_eq!((q[0].queue.as_str(), q[0].queued), ("feed", 1));
}

#[test]
fn the_build_refuses_a_module_whose_jobs_are_outside_its_namespace() {
    let refused = |m: Jobbed| match App::with_build(Store::new(), &Build::stock().module(m)) {
        Ok(_) => panic!("the build was not refused"),
        Err(e) => e.to_string(),
    };
    let done = |_: &Ctx, _: &HandlerCtx<'_>| Outcome::Done;
    let e = refused(Jobbed::new("feed").handler(JobHandler::new("other", "pull", done)));
    assert!(e.contains("module feed") && e.contains("namespace"), "{e}");
    let e = refused(Jobbed::new("feed").handler(JobHandler::new("feeds", "pull", done)));
    assert!(e.contains("namespace"), "{e}");
    let e = refused(
        Jobbed::new("feed")
            .handler(JobHandler::new("feed", "pull", done))
            .handler(JobHandler::new("feed", "pull", done)),
    );
    assert!(e.contains("twice"), "{e}");
    let e = refused(Jobbed::new("feed").schedule(NewSchedule::new(
        "other.daily",
        "feed",
        "pull",
        "@daily",
    )));
    assert!(
        e.contains("schedule other.daily") && e.contains("namespace"),
        "{e}"
    );
    let e = refused(Jobbed::new("feed").schedule(NewSchedule::new(
        "feed.daily",
        "mail",
        "pull",
        "@daily",
    )));
    assert!(e.contains("namespace"), "{e}");
    let e = refused(Jobbed::new("feed").schedule(NewSchedule::new(
        "feed.daily",
        "feed",
        "pull",
        "0 25 * * *",
    )));
    assert!(e.contains("schedule feed.daily"), "{e}");
    let e =
        refused(Jobbed::new("feed").schedule(
            NewSchedule::new("feed.daily", "feed", "pull", "@daily").zone("Nowhere/Town"),
        ));
    assert!(e.contains("schedule feed.daily"), "{e}");
    let many = (0..65).fold(Jobbed::new("feed"), |m, n| {
        m.handler(JobHandler::new("feed", &format!("k{n}"), done))
    });
    assert!(refused(many).contains("at most 64"));
    // What is inside the namespace is accepted, and a module with no jobs adds nothing.
    let ok = Build::stock().module(
        Jobbed::new("feed")
            .handler(JobHandler::new("feed.notices", "pull", done))
            .schedule(NewSchedule::new(
                "feed.daily",
                "feed.notices",
                "pull",
                "@daily",
            )),
    );
    let app = App::with_build(Store::new(), &ok).unwrap();
    assert_eq!(app.native_jobs.len(), 1);
    let none = App::with_build(Store::new(), &Build::stock().module(Jobbed::new("quiet"))).unwrap();
    assert!(none.native_jobs.is_empty());
}

/// The rule that a handler holds no connection of the job store while it waits on a provider:
/// while the handler is blocked (as on a slow provider), another connection writes to the job
/// tables at once, which the one SQLite writer would not allow if the runner held a transaction.
#[test]
fn a_handler_that_waits_on_a_provider_holds_no_job_store_connection_on_sqlite() {
    let path = obop_storage::testing::TempPath::new("obop-module-jobs-wait");
    let url = path.url();
    let (entered_tx, entered) = mpsc::channel::<()>();
    let (release, released) = mpsc::channel::<()>();
    let entered_tx = Mutex::new(entered_tx);
    let released = Mutex::new(released);
    let build = Build::stock().module(Jobbed::new("slow").handler(JobHandler::new(
        "slow",
        "call",
        move |_, _| {
            let _ = entered_tx.lock().unwrap().send(());
            let _ = released
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(30));
            Outcome::Done
        },
    )));
    let app = app_of(&url, &build);
    let host = start_all(&app, &url);
    let store = open_store(&url, "sqlite").unwrap();
    let id = store
        .enqueue(NewJob::new("slow", "call", json!({})))
        .unwrap()
        .id;
    entered
        .recv_timeout(Duration::from_secs(30))
        .expect("the handler started");
    // A second store, its own connection: writes while the handler waits.
    let other = open_store(&url, "sqlite").unwrap();
    let t0 = Instant::now();
    other
        .enqueue(NewJob::new("elsewhere", "k", json!({})))
        .unwrap();
    other.pause("elsewhere", "test", "a write").unwrap();
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "the writes waited {:?}: a connection was held",
        t0.elapsed()
    );
    release.send(()).unwrap();
    wait("the slow job", 30, || {
        store.get(&id).unwrap().unwrap().state == State::Done
    });
    host.shutdown();
}

/// The same rule on PostgreSQL: while the handler waits, no session of the database is idle
/// inside a transaction.
#[test]
fn a_handler_that_waits_on_a_provider_holds_no_job_store_connection_on_postgres() {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("skipped: OBOP_TEST_POSTGRES_URL is not set");
        return;
    };
    let url = db.url().to_string();
    let (entered_tx, entered) = mpsc::channel::<()>();
    let (release, released) = mpsc::channel::<()>();
    let entered_tx = Mutex::new(entered_tx);
    let released = Mutex::new(released);
    let build = Build::stock().module(Jobbed::new("slow").handler(JobHandler::new(
        "slow",
        "call",
        move |_, _| {
            let _ = entered_tx.lock().unwrap().send(());
            let _ = released
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(30));
            Outcome::Done
        },
    )));
    let app = app_of(&url, &build);
    let host = start_all(&app, &url);
    let store = open_store(&url, "postgres").unwrap();
    let id = store
        .enqueue(NewJob::new("slow", "call", json!({})))
        .unwrap()
        .id;
    entered
        .recv_timeout(Duration::from_secs(30))
        .expect("the handler started");
    let mut c = db.connect();
    let held: i64 = c
        .query_one(
            "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() \
             AND pid <> pg_backend_pid() AND state LIKE 'idle in transaction%'",
            &[],
        )
        .unwrap()
        .get(0);
    release.send(()).unwrap();
    wait("the slow job", 30, || {
        store.get(&id).unwrap().unwrap().state == State::Done
    });
    host.shutdown();
    assert_eq!(
        held, 0,
        "a session was held inside a transaction while the handler waited"
    );
}
