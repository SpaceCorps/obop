//! The roles, the schema step and the start of the job side of `obop serve` (D100, J3).

use super::*;
use obop_commands::Store;
use obop_jobs::{NewJob, Outcome};
use serde_json::json;

fn app_on(path: &obop_storage::testing::TempPath) -> (App, String) {
    let url = path.url();
    (App::with_store(Store::open(&url).unwrap()), url)
}

/// What `background_work.status` says about this process (U041).
fn work(app: &App) -> serde_json::Value {
    app.dispatcher
        .call(
            obop_commands::Surface::Cli,
            &obop_commands::Principal::user("ada", &["jobs.admin"]),
            &mut obop_commands::Vault::new(),
            "background_work.status",
            &obop_commands::Value::from_json(&json!({})),
        )
        .unwrap()
        .value
        .to_json()
}

#[test]
fn the_roles_are_read_and_the_default_is_http_only() {
    assert_eq!(Roles::DEFAULT.describe(), "http");
    let r = |t: &str| Roles::parse(t).unwrap();
    assert_eq!(r("http").describe(), "http");
    assert_eq!(r("workers").describe(), "workers");
    assert_eq!(r("scheduler").describe(), "scheduler");
    assert_eq!(
        r("cron").describe(),
        "scheduler",
        "D37's name for scheduled work"
    );
    assert_eq!(r("jobs").describe(), "scheduler,workers");
    assert_eq!(r("http, jobs").describe(), "http,scheduler,workers");
    assert_eq!(r("ALL").describe(), "http,scheduler,workers");
    assert_eq!(r("workers,workers").describe(), "workers");
    assert!(r("jobs").jobs() && !r("http").jobs());
    // The flag wins over the environment; with neither, the default.
    assert_eq!(
        Roles::from_args_env(Some("workers")).unwrap().describe(),
        "workers"
    );
}

#[test]
fn a_bad_role_is_refused_by_name_and_so_is_an_empty_list() {
    for t in ["bus", "ext", "hub"] {
        let e = Roles::parse(t).unwrap_err();
        assert!(e.contains("is not built"), "{t}: {e}");
    }
    let e = Roles::parse("http,worker").unwrap_err();
    assert!(e.contains("unknown role \"worker\""), "{e}");
    assert!(Roles::parse("").is_err());
    assert!(Roles::parse(" , ").is_err());
}

#[test]
fn the_step_installs_the_schema_once_and_the_ledger_says_so() {
    let path = obop_storage::testing::TempPath::new("obop-jobs-host-step");
    let (app, url) = app_on(&path);
    let db = app.store.backend();
    assert_eq!(step_state(&db), Ok(StepState::Missing));
    // Without the step the job store does not open: nothing is made behind the operator's back.
    assert!(open_store(&url, "sqlite").is_err());

    assert_eq!(install(&db, &url, "operator"), Ok(true));
    assert_eq!(step_state(&db), Ok(StepState::Applied));
    assert_eq!(install(&db, &url, "operator"), Ok(false), "once");
    let row = db
        .get(ledger::MODEL, STEP_ID)
        .unwrap()
        .expect("the ledger row");
    let e = Entry::from_fields(STEP_ID, &row).unwrap();
    assert_eq!(
        (
            e.module.as_str(),
            e.kind.as_str(),
            e.step.as_str(),
            e.by.as_str()
        ),
        ("jobs", "rust", "0001", "operator")
    );
    assert_eq!(e.status, ledger::Status::Applied);
    // The store opens and works.
    let store = open_store(&url, "sqlite").unwrap();
    store.enqueue(NewJob::new("q", "k", json!({}))).unwrap();
}

#[test]
fn a_schema_whose_sql_changed_after_the_step_ran_refuses_the_job_roles() {
    let path = obop_storage::testing::TempPath::new("obop-jobs-host-drift");
    let (app, url) = app_on(&path);
    let db = app.store.backend();
    install(&db, &url, "operator").unwrap();
    // Stand in for a later build whose SQL differs: the row carries another digest.
    let mut row = db.get(ledger::MODEL, STEP_ID).unwrap().unwrap();
    row.insert("checksum".into(), json!("0".repeat(64)));
    db.apply(&[obop_storage::Op::Put {
        model: ledger::MODEL.into(),
        id: STEP_ID.into(),
        fields: row,
    }])
    .unwrap();
    assert!(matches!(step_state(&db), Ok(StepState::Drifted(_))));
    assert!(install(&db, &url, "operator").is_err());
    let roles = Roles::parse("workers").unwrap();
    let e = start(&app, &url, &roles, settings(&roles).unwrap(), true)
        .err()
        .expect("refused");
    assert!(e.contains("will not start the job roles"), "{e}");
    // A web node only says so and goes on.
    let host = start(&app, &url, &Roles::DEFAULT, None, true).unwrap();
    assert!(!host.has_runner() && !app.jobs.attached());
}

#[test]
fn a_web_node_has_no_store_until_the_schema_is_installed_and_then_has_it() {
    let path = obop_storage::testing::TempPath::new("obop-jobs-host-web");
    let (app, url) = app_on(&path);
    let host = start(&app, &url, &Roles::DEFAULT, None, true).unwrap();
    assert!(
        !host.has_runner() && !app.jobs.attached(),
        "nothing was made for a web node"
    );
    assert!(open_store(&url, "sqlite").is_err());

    install(&app.store.backend(), &url, "operator").unwrap();
    let host = start(&app, &url, &Roles::DEFAULT, None, true).unwrap();
    assert!(!host.has_runner(), "a web node starts no runner");
    assert!(app.jobs.attached(), "but it reads the queues");
    assert_eq!(
        work(&app),
        json!({"attached": true, "scheduler": false, "workers": false, "handlers": false})
    );

    // A web node of a build with a handler says that the build can run jobs.
    let mut handlers = Handlers::new();
    handlers.register("busy", "hold", |_| Outcome::Done);
    start_with(&app, &url, &Roles::DEFAULT, None, true, handlers).unwrap();
    assert_eq!(
        work(&app),
        json!({"attached": true, "scheduler": false, "workers": false, "handlers": true})
    );
}

#[test]
fn a_jobs_role_installs_the_schema_when_the_database_may_migrate_and_refuses_when_it_may_not() {
    let path = obop_storage::testing::TempPath::new("obop-jobs-host-roles");
    let (app, url) = app_on(&path);
    let roles = Roles::parse("scheduler").unwrap();
    let e = start(&app, &url, &roles, settings(&roles).unwrap(), false)
        .err()
        .expect("refused without --auto-migrate");
    assert!(e.contains("obop migrate jobs"), "{e}");
    assert!(!app.jobs.attached());

    let host = start(&app, &url, &roles, settings(&roles).unwrap(), true).unwrap();
    assert!(host.has_runner() && app.jobs.attached());
    assert_eq!(step_state(&app.store.backend()), Ok(StepState::Applied));
    // What the Jobs page says about this process (U041).
    assert_eq!(
        work(&app),
        json!({"attached": true, "scheduler": true, "workers": false, "handlers": false})
    );
    let report = host.shutdown().unwrap();
    assert_eq!((report.finished, report.released), (0, 0));

    // The stock build has no handler, so the workers role starts no worker thread, and the status
    // does not claim that this server runs jobs.
    let both = Roles::parse("jobs").unwrap();
    let host = start(&app, &url, &both, settings(&both).unwrap(), true).unwrap();
    assert_eq!(
        work(&app),
        json!({"attached": true, "scheduler": true, "workers": false, "handlers": false})
    );
    host.shutdown().unwrap();
}

#[test]
fn the_scheduler_role_fires_a_schedule_into_the_queue_of_the_attached_store() {
    let path = obop_storage::testing::TempPath::new("obop-jobs-host-fire");
    let (app, url) = app_on(&path);
    let roles = Roles::parse("scheduler").unwrap();
    // A tick of 100 ms keeps the test short; the environment is not touched.
    let (mut cfg, reserve) = settings(&roles).unwrap().unwrap();
    cfg.schedule_tick = std::time::Duration::from_millis(100);
    let host = start(&app, &url, &roles, Some((cfg, reserve)), true).unwrap();
    let store = open_store(&url, "sqlite").unwrap();
    store
        .create_schedule(obop_jobs::NewSchedule::new("tick", "q", "k", "@every 1s"))
        .unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if store
            .stats()
            .unwrap()
            .iter()
            .any(|q| q.queue == "q" && q.queued >= 2)
        {
            break;
        }
        assert!(std::time::Instant::now() < until, "no job was made");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    host.shutdown();
    let _ = Outcome::Done;
}

#[tokio::test]
async fn the_http_surface_answers_while_every_worker_is_busy() {
    use axum::body::Body;
    use axum::http::Request;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tower::ServiceExt;

    let path = obop_storage::testing::TempPath::new("obop-jobs-host-busy");
    let (app, url) = app_on(&path);
    app.seed_demo();
    let started = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(AtomicBool::new(false));
    let mut handlers = Handlers::new();
    let (s, r) = (started.clone(), release.clone());
    handlers.register("busy", "hold", move |_| {
        s.fetch_add(1, Ordering::SeqCst);
        while !r.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Outcome::Done
    });
    let roles = Roles::parse("workers").unwrap();
    let (mut cfg, reserve) = settings(&roles).unwrap().unwrap();
    cfg.max_concurrent = 3;
    cfg.poll = std::time::Duration::from_millis(50);
    cfg.drain = std::time::Duration::from_millis(300);
    let host = start_with(&app, &url, &roles, Some((cfg, reserve)), true, handlers).unwrap();
    assert_eq!(
        work(&app),
        json!({"attached": true, "scheduler": false, "workers": true, "handlers": true})
    );
    let store = open_store(&url, "sqlite").unwrap();
    for _ in 0..6 {
        store
            .enqueue(NewJob::new("busy", "hold", json!({})))
            .unwrap();
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while started.load(Ordering::SeqCst) < 3 {
        assert!(
            std::time::Instant::now() < until,
            "the workers did not all start"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // Every worker is inside a handler. Requests, through the same dispatcher and the same store
    // that the handlers' process uses, are answered at once.
    let router = obop_http::router(
        obop_http::HttpState::with_mcp(
            app.dispatcher.clone(),
            Arc::new(crate::app::DevAuth::stock()),
            obop_http::mcp::McpConfig::default(),
        ),
        None,
    );
    for _ in 0..20 {
        let t0 = std::time::Instant::now();
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/queue/list")
                    .header("authorization", "Bearer dev-admin")
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        assert!(
            t0.elapsed() < std::time::Duration::from_secs(2),
            "a request waited for a worker"
        );
    }
    assert_eq!(
        started.load(Ordering::SeqCst),
        3,
        "no fourth handler started"
    );
    // Shutdown with the handlers still busy gives their three leases back.
    let r2 = release.clone();
    let report = tokio::task::spawn_blocking(move || {
        let rep = host.shutdown().unwrap();
        r2.store(true, Ordering::SeqCst);
        rep
    })
    .await
    .unwrap();
    assert_eq!((report.finished, report.released), (0, 3));
}

#[test]
fn a_ledger_row_without_the_job_tables_is_a_step_that_runs_again() {
    // What a restore into a new database leaves: the records, the ledger row among them, and no
    // job tables.
    let from = obop_storage::testing::TempPath::new("obop-jobs-host-from");
    let (old, old_url) = app_on(&from);
    install(&old.store.backend(), &old_url, "operator").unwrap();
    let row = old
        .store
        .backend()
        .get(ledger::MODEL, STEP_ID)
        .unwrap()
        .expect("the ledger row");
    let path = obop_storage::testing::TempPath::new("obop-jobs-host-restored");
    let (app, url) = app_on(&path);
    let db = app.store.backend();
    db.apply(&[obop_storage::Op::Put {
        model: ledger::MODEL.into(),
        id: STEP_ID.into(),
        fields: row,
    }])
    .unwrap();
    assert_eq!(step_state(&db), Ok(StepState::Applied), "the row says so");
    assert_eq!(schema_state(&db, &url), Ok(StepState::Missing));

    // A web node starts and has no store.
    let host = start(&app, &url, &Roles::DEFAULT, None, true).unwrap();
    assert!(!host.has_runner() && !app.jobs.attached());
    // A jobs role that may not migrate names the command.
    let roles = Roles::parse("workers").unwrap();
    let e = start(&app, &url, &roles, settings(&roles).unwrap(), false)
        .err()
        .expect("refused");
    assert!(e.contains("obop migrate jobs"), "{e}");
    // The step makes the tables again, once.
    assert_eq!(install(&db, &url, "operator"), Ok(true));
    assert_eq!(schema_state(&db, &url), Ok(StepState::Applied));
    assert_eq!(install(&db, &url, "operator"), Ok(false));
    start(&app, &url, &Roles::DEFAULT, None, true).unwrap();
    assert!(app.jobs.attached());
}

/// The grants DEPLOY.md gives for a serving role that does not own the job schema.
fn documented_grants(role: &str) -> String {
    let doc = include_str!("../../../../../docs/DEPLOY.md").replace("\r\n", "\n");
    let section = &doc[doc
        .find("## Background jobs")
        .expect("the section of the jobs")..];
    let from = section.find("```sql\n").expect("the SQL of the grants") + "```sql\n".len();
    let len = section[from..].find("```").expect("the end of the SQL");
    section[from..from + len].replace("obop_serving", role)
}

#[test]
fn a_postgres_role_without_a_grant_serves_without_the_store_until_the_documented_grant() {
    let Some(mut db) = obop_storage::testing::TestDb::new() else {
        return;
    };
    let role_url = db.role("serving", "NOSUPERUSER").unwrap();
    let role = db.role_name("serving");
    // The records are read by the owner's connection here: what is tried is the job side.
    let app = App::with_store(Store::open(db.url()).unwrap());
    install(&app.store.backend(), db.url(), "operator").unwrap();

    let host = start(&app, &role_url, &Roles::DEFAULT, None, false).expect("a web node starts");
    assert!(!host.has_runner() && !app.jobs.attached());
    let roles = Roles::parse("scheduler").unwrap();
    let e = start(&app, &role_url, &roles, settings(&roles).unwrap(), false)
        .err()
        .expect("a jobs role is refused");
    assert!(
        e.contains("42501") && e.contains("docs/DEPLOY.md"),
        "the error names the grant: {e}"
    );

    db.connect()
        .batch_execute(&documented_grants(&role))
        .unwrap();
    start(&app, &role_url, &Roles::DEFAULT, None, false).unwrap();
    assert!(app.jobs.attached());
    let store = open_store(&role_url, "postgres").unwrap();
    store.enqueue(NewJob::new("q", "k", json!({}))).unwrap();
    store.pause("q", "ada", "because").unwrap();
    assert_eq!(store.stats().unwrap().len(), 1);
    let host = start(&app, &role_url, &roles, settings(&roles).unwrap(), false).unwrap();
    assert!(host.has_runner());
    host.shutdown().unwrap();
}
