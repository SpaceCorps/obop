//! Real `obop serve --roles` processes (D100, J3): schedulers that race for one slot, a web node
//! and a worker node that both show the queues, the commands through HTTP, and an orderly stop on
//! SIGTERM. SQLite always (one machine, one file); PostgreSQL too when `OBOP_TEST_POSTGRES_URL`
//! names a server.

use obop_jobs::{JobStore, NewJob, NewSchedule, PgJobs, SqliteJobs};
use obop_storage::Ddl;
use obop_storage::testing::{TempPath, TestDb};
use serde_json::{Value as J, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const KEY: &str = "7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a";

fn obop() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_obop"));
    c.env("OBOP_SECRET_KEY", KEY)
        .env("OBOP_REQUIRE_MFA_FOR_ADMINS", "0")
        .env_remove("OBOP_DATABASE_URL")
        .env_remove("OBOP_DEV_INSECURE_KEY")
        .env_remove("OBOP_SECRET_KEY_PREVIOUS")
        .env_remove("OBOP_ROLES")
        .env_remove("OBOP_AUTO_MIGRATE")
        .env_remove("OBOP_BACKUP_DIR")
        .env_remove("OBOP_BACKUP_SCHEDULE");
    c
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// One process of `obop serve`, its standard error in a file.
struct Proc {
    child: Child,
    log: std::path::PathBuf,
    port: Option<u16>,
}

impl Proc {
    fn text(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn wait_for(&mut self, needle: &str, secs: u64) {
        let until = Instant::now() + Duration::from_secs(secs);
        loop {
            if self.text().contains(needle) {
                return;
            }
            if let Some(st) = self.child.try_wait().unwrap() {
                panic!(
                    "the process ended ({st}) before it said {needle:?}: {}",
                    self.text()
                );
            }
            assert!(
                Instant::now() < until,
                "the process did not say {needle:?}: {}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Ask the process to stop as an operator does and wait for it.
    #[cfg(unix)]
    fn terminate(&mut self, secs: u64) -> std::process::ExitStatus {
        let pid = self.child.id().to_string();
        assert!(
            Command::new("kill")
                .args(["-TERM", &pid])
                .status()
                .unwrap()
                .success(),
            "kill -TERM"
        );
        let until = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(st) = self.child.try_wait().unwrap() {
                return st;
            }
            assert!(
                Instant::now() < until,
                "the process did not stop on SIGTERM: {}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "a process (pid {}) wrote:\n{}",
                self.child.id(),
                self.text()
            );
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.log);
    }
}

fn spawn(db: &str, roles: Option<&str>, http: bool, extra: &[&str], env: &[(&str, &str)]) -> Proc {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let log = std::env::temp_dir().join(format!("obop-roles-{}-{n}.log", std::process::id()));
    let port = http.then(free_port);
    let mut cmd = obop();
    cmd.arg("serve");
    if let Some(p) = port {
        cmd.args(["--addr", &format!("127.0.0.1:{p}")]);
    } else {
        // Never listens; the address only has to be valid.
        cmd.args(["--addr", "127.0.0.1:0"]);
    }
    if let Some(r) = roles {
        cmd.args(["--roles", r]);
    }
    cmd.args(["--db", db])
        .args(extra)
        .envs(env.iter().copied())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap());
    let child = cmd.spawn().expect("spawn obop serve");
    let mut p = Proc { child, log, port };
    match port {
        Some(port) => {
            let until = Instant::now() + Duration::from_secs(90);
            loop {
                if let Some(st) = p.child.try_wait().unwrap() {
                    panic!("obop serve ended ({st}) before it came up: {}", p.text());
                }
                if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                    break;
                }
                assert!(
                    Instant::now() < until,
                    "obop serve did not come up: {}",
                    p.text()
                );
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        None => p.wait_for("(no HTTP server)", 90),
    }
    p
}

fn run(db: &str, args: &[&str]) -> (bool, String) {
    let out = obop()
        .args(args)
        .args(["--db", db])
        .output()
        .expect("run obop");
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

fn create_admin(db: &str) {
    let mut c = obop()
        .args(["admin", "create", "ada", "--all-groups", "--db", db])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(b"correct horse battery staple\n")
        .unwrap();
    assert!(c.wait().unwrap().success(), "admin create");
}

/// A request with the dev administrator token (`--dev-auth`, loopback only).
fn call(port: u16, path: &str, body: &J) -> (u16, J) {
    let body = body.to_string();
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(
        s,
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer dev-admin\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).unwrap();
    let status = raw
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let payload = raw.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    // The body may be chunked; take the JSON between the first brace or bracket and the last.
    let start = payload.find(['{', '[']).unwrap_or(0);
    let end = payload.rfind(['}', ']']).map_or(payload.len(), |i| i + 1);
    (
        status,
        serde_json::from_str(&payload[start..end]).unwrap_or(J::Null),
    )
}

struct Backing {
    db: String,
    store: Arc<dyn JobStore>,
    _keep: Box<dyn std::any::Any>,
}

fn sqlite_backing() -> Backing {
    let path = TempPath::new("obop-roles");
    let db = path.url();
    create_admin(&db);
    let (ok, out) = run(&db, &["migrate", "jobs"]);
    assert!(ok, "{out}");
    let file = path.path().to_string_lossy().to_string();
    let store = Arc::new(SqliteJobs::open_existing(&file, obop_jobs::Options::default()).unwrap());
    Backing {
        db,
        store,
        _keep: Box::new(path),
    }
}

fn pg_backing() -> Option<Backing> {
    let t = TestDb::new()?;
    let db = t.url().to_string();
    create_admin(&db);
    let (ok, out) = run(&db, &["migrate", "jobs"]);
    assert!(ok, "{out}");
    let store = Arc::new(PgJobs::open(&db, Ddl::Never).unwrap());
    Some(Backing {
        db,
        store,
        _keep: Box::new(t),
    })
}

fn both(body: impl Fn(&Backing)) {
    body(&sqlite_backing());
    if let Some(b) = pg_backing() {
        body(&b);
    }
}

#[test]
fn the_step_is_one_ledger_row_and_a_second_run_does_nothing() {
    both(|b| {
        let (ok, out) = run(&b.db, &["migrate", "jobs"]);
        assert!(ok && out.contains("has run already"), "{out}");
        let (ok, out) = run(&b.db, &["migrate", "status"]);
        assert!(
            ok && out.contains("jobs/0001") && out.contains("applied"),
            "{out}"
        );
        let (ok, out) = run(&b.db, &["migrate", "verify"]);
        assert!(
            ok,
            "the ledger row of a module step does not trip verify: {out}"
        );
    });
}

#[test]
fn a_jobs_role_refuses_a_postgres_database_without_the_step_and_names_the_command() {
    let Some(t) = TestDb::new() else { return };
    let db = t.url().to_string();
    create_admin(&db);
    let out = obop()
        .args([
            "serve",
            "--roles",
            "scheduler",
            "--addr",
            "127.0.0.1:0",
            "--db",
            &db,
        ])
        .env("OBOP_AUTO_MIGRATE", "0")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("obop migrate jobs"), "{err}");
}

#[test]
fn two_scheduler_processes_fire_each_slot_once() {
    both(|b| {
        let mut a = spawn(
            &b.db,
            Some("scheduler"),
            false,
            &[],
            &[("OBOP_JOBS_SCHEDULE_TICK_MS", "100")],
        );
        let mut c = spawn(
            &b.db,
            Some("scheduler"),
            false,
            &[],
            &[("OBOP_JOBS_SCHEDULE_TICK_MS", "100")],
        );
        a.wait_for("jobs: roles scheduler", 30);
        c.wait_for("jobs: roles scheduler", 30);
        b.store
            .create_schedule(NewSchedule::new("tick", "demo", "noop", "@every 1s"))
            .unwrap();
        std::thread::sleep(Duration::from_secs(12));
        drop((a, c));
        let fires = b.store.fires("tick", 100).unwrap();
        let slots: std::collections::BTreeSet<u64> = fires.iter().map(|f| f.slot_ms).collect();
        assert_eq!(
            slots.len(),
            fires.len(),
            "a slot was handled twice: {fires:?}"
        );
        assert!(fires.len() >= 8, "only {} slots in 12 s", fires.len());
        let q = b.store.stats().unwrap();
        let demo = q.iter().find(|x| x.queue == "demo").expect("the queue");
        assert_eq!(
            demo.queued + demo.running + demo.done + demo.dead,
            fires.len() as u64,
            "one job per slot, whichever process fired it"
        );
        // The owners of the jobs are not recorded; the slots are consecutive seconds.
        let mut v: Vec<u64> = slots.into_iter().collect();
        v.sort_unstable();
        assert!(v.windows(2).all(|w| w[1] - w[0] == 1_000), "{v:?}");
    });
}

#[test]
fn a_web_node_and_a_worker_node_both_show_the_queues_and_the_commands_work_through_http() {
    both(|b| {
        let web = spawn(&b.db, None, true, &["--dev-auth"], &[]);
        let worker = spawn(&b.db, Some("workers"), false, &[], &[]);
        let port = web.port.unwrap();
        let s = &b.store;
        let waiting = s
            .enqueue(NewJob::new("mail", "send", json!({"n": 1})))
            .unwrap()
            .id;
        let doomed = s
            .enqueue(NewJob::new("sync", "pull", json!({})).max_attempts(1))
            .unwrap()
            .id;
        let c = s.claim(&["sync"], "w", Duration::from_secs(60), 1).unwrap();
        s.complete(&c[0], obop_jobs::Outcome::permanent("provider said no"))
            .unwrap();

        let (st, queues) = call(port, "/api/queue/list", &json!({}));
        assert_eq!(st, 200, "{queues}");
        let mut names: Vec<&str> = queues["value"]
            .as_array()
            .unwrap()
            .iter()
            .map(|q| q["name"].as_str().unwrap())
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["mail", "sync"], "{queues}");
        let (st, found) = call(
            port,
            "/api/job/search",
            &json!({"filter": [{"field": "state", "op": "eq", "value": "dead"}]}),
        );
        assert_eq!(
            (st, found["value"]["total"].clone()),
            (200, json!(1)),
            "{found}"
        );
        assert_eq!(found["value"]["rows"][0]["id"], doomed.as_str());

        // Pause, revive: the web node changes what the worker node's store sees.
        let (st, paused) = call(
            port,
            "/api/queue/pause",
            &json!({"id": "mail", "reason": "e2e"}),
        );
        assert_eq!(
            (st, paused["value"]["paused"].clone()),
            (200, json!(true)),
            "{paused}"
        );
        assert!(
            s.claim(&["mail"], "w", Duration::from_secs(60), 5)
                .unwrap()
                .is_empty()
        );
        let (st, back) = call(port, "/api/job/revive", &json!({"id": doomed}));
        assert_eq!(
            (st, back["value"]["state"].clone()),
            (200, json!("queued")),
            "{back}"
        );
        assert_eq!(
            s.get(&doomed).unwrap().unwrap().state,
            obop_jobs::State::Queued
        );
        let (st, _) = call(port, "/api/queue/resume", &json!({"id": "mail"}));
        assert_eq!(st, 200);
        assert_eq!(
            s.claim(&["mail"], "w", Duration::from_secs(60), 5).unwrap()[0]
                .job
                .id,
            waiting
        );
        drop((web, worker));
    });
}

#[test]
fn the_command_line_pauses_a_queue_and_revives_a_dead_job() {
    both(|b| {
        let s = &b.store;
        s.enqueue(NewJob::new("mail", "send", json!({"n": 1})))
            .unwrap();
        let doomed = s
            .enqueue(NewJob::new("sync", "pull", json!({})).max_attempts(1))
            .unwrap()
            .id;
        let c = s.claim(&["sync"], "w", Duration::from_secs(60), 1).unwrap();
        s.complete(&c[0], obop_jobs::Outcome::permanent("provider said no"))
            .unwrap();

        // No server runs: `obop call` opens the job store itself.
        let (ok, out) = run(
            &b.db,
            &[
                "--dev-auth",
                "call",
                "queue",
                "pause",
                "id=mail",
                "reason=cli",
            ],
        );
        assert!(ok, "{out}");
        assert!(
            s.claim(&["mail"], "w", Duration::from_secs(60), 5)
                .unwrap()
                .is_empty()
        );
        let id = format!("id={doomed}");
        let (ok, out) = run(&b.db, &["--dev-auth", "call", "job", "revive", &id]);
        assert!(ok, "{out}");
        assert_eq!(
            s.get(&doomed).unwrap().unwrap().state,
            obop_jobs::State::Queued
        );
        let (ok, out) = run(&b.db, &["--dev-auth", "call", "job", "revive", "id=nope"]);
        assert!(!ok && out.contains("no job nope"), "{out}");
    });
}

#[test]
fn a_database_restored_into_a_new_one_serves_and_the_step_makes_the_tables_again() {
    let from = TempPath::new("obop-roles-backup");
    let to = TempPath::new("obop-roles-restored");
    let (src, dst) = (from.url(), to.url());
    create_admin(&src);
    let (ok, out) = run(&src, &["migrate", "jobs"]);
    assert!(ok, "{out}");
    // `--out` names a directory; a plain backup is the .gz file in it, beside its manifest.
    let dir = std::env::temp_dir().join(format!("obop-roles-backup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (ok, out) = run(&src, &["backup", "--out", dir.to_str().unwrap(), "--plain"]);
    assert!(ok, "{out}");
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "gz"))
        .expect("the backup file");
    let (ok, out) = run(
        &dst,
        &["restore", "--from", file.to_str().unwrap(), "--allow-plain"],
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{out}");

    // The ledger row came with the records and the tables did not: a server with no role named
    // still starts.
    {
        let web = spawn(&dst, None, true, &["--dev-auth"], &[]);
        let (st, err) = call(web.port.unwrap(), "/api/queue/pause", &json!({"id": "q"}));
        assert_ne!(st, 200);
        assert!(
            err.to_string().contains("job store is not started"),
            "{err}"
        );
    }
    let (ok, out) = run(&dst, &["migrate", "jobs"]);
    assert!(ok && out.contains("ran jobs/0001"), "{out}");
    let web = spawn(&dst, None, true, &["--dev-auth"], &[]);
    let (st, list) = call(web.port.unwrap(), "/api/queue/list", &json!({}));
    assert_eq!((st, list["value"].clone()), (200, json!([])), "{list}");
    let (st, paused) = call(web.port.unwrap(), "/api/queue/pause", &json!({"id": "q"}));
    assert_eq!(st, 200, "{paused}");
}

#[test]
fn a_web_node_on_a_database_without_the_step_says_the_store_is_not_started() {
    let path = TempPath::new("obop-roles-nostep");
    let db = path.url();
    create_admin(&db);
    let web = spawn(&db, None, true, &["--dev-auth"], &[]);
    let (st, list) = call(web.port.unwrap(), "/api/queue/list", &json!({}));
    assert_eq!((st, list["value"].clone()), (200, json!([])), "{list}");
    let (st, err) = call(web.port.unwrap(), "/api/queue/pause", &json!({"id": "q"}));
    assert_ne!(st, 200);
    assert!(
        err.to_string().contains("job store is not started"),
        "{err}"
    );
}

#[test]
fn a_bad_role_or_setting_stops_the_start_and_names_it() {
    let path = TempPath::new("obop-roles-bad");
    let db = path.url();
    for (roles, env, needle) in [
        ("bus", ("X", "1"), "not built"),
        ("http,worker", ("X", "1"), "unknown role"),
        (
            "jobs",
            ("OBOP_JOBS_MAX_CONCURRENT", "0"),
            "OBOP_JOBS_MAX_CONCURRENT",
        ),
        (
            "jobs",
            ("OBOP_JOBS_QUEUE_LIMITS", "mail"),
            "OBOP_JOBS_QUEUE_LIMITS",
        ),
        (
            "jobs",
            ("OBOP_JOBS_HTTP_RESERVE", "99"),
            "OBOP_JOBS_HTTP_RESERVE",
        ),
    ] {
        let out = obop()
            .args([
                "serve",
                "--roles",
                roles,
                "--addr",
                "127.0.0.1:0",
                "--db",
                &db,
            ])
            .env(env.0, env.1)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{roles}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(needle), "{roles}: {err}");
    }
}

#[cfg(unix)]
#[test]
fn sigterm_stops_a_process_with_every_role_in_order_and_it_says_what_it_gave_back() {
    both(|b| {
        let mut all = spawn(
            &b.db,
            Some("all"),
            true,
            &["--dev-auth"],
            &[("OBOP_JOBS_DRAIN_SECS", "5")],
        );
        all.wait_for("jobs: roles http,scheduler,workers", 30);
        let t0 = Instant::now();
        let st = all.terminate(20);
        assert!(st.success(), "{st:?}: {}", all.text());
        assert!(t0.elapsed() < Duration::from_secs(10));
        let log = all.text();
        assert!(log.contains("told to stop"), "{log}");
        assert!(log.contains("jobs: stopped:"), "{log}");
        // The port is closed.
        assert!(TcpStream::connect(("127.0.0.1", all.port.unwrap())).is_err());

        let mut only = spawn(&b.db, Some("jobs"), false, &[], &[]);
        let st = only.terminate(20);
        assert!(st.success(), "{st:?}: {}", only.text());
        assert!(only.text().contains("jobs: stopped:"), "{}", only.text());
    });
}
