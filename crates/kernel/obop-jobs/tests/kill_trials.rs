//! Real processes, really killed (D100, J3): 50 times a worker process is killed at a random
//! moment while others work, and every job still ends `done`, with one effect and no dead letter.
//! `Child::kill` is SIGKILL on Unix and `TerminateProcess` on Windows: the process gets no chance
//! to give a lease back, so the lease has to run out and another process has to take the job.
//!
//! The workers are this test executable itself, started again with `OBOP_JOBS_TRIAL` set: the test
//! `worker_process` then runs a runner with one handler that records its effect in a table, behind
//! the fence guard on PostgreSQL, until it is killed. (A separate helper binary would give the
//! workspace a second binary and break a plain `cargo run`.) SQLite runs always; PostgreSQL runs
//! when `OBOP_TEST_POSTGRES_URL` names a server.

use obop_jobs::{
    Handlers, JobCtx, JobError, JobStore, NewJob, Outcome, PgJobs, Runner, RunnerConfig,
    SqliteJobs, State,
};
use obop_storage::Ddl;
use obop_storage::testing::{TempPath, TestDb};
use serde_json::json;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const LEASE_MS: u64 = 1_000;
/// Set in the environment of a worker process: `STORE|LEASE_MS|WORKERS|OWNER`.
const WORKER_ENV: &str = "OBOP_JOBS_TRIAL";

struct Worker(Child);

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(url: &str, n: usize) -> Worker {
    let spec = format!("{url}|{LEASE_MS}|2|trial-worker-{n}");
    let child = Command::new(std::env::current_exe().expect("this test executable"))
        .args([
            "--exact",
            "worker_process",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(WORKER_ENV, spec)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the trial worker");
    let mut worker = Worker(child);
    let out = worker.0.stdout.take().expect("stdout");
    // Read on a thread, so that a worker that never says "ready" fails the test and does not hang it.
    // The test harness prints "test worker_process ... " without a line end, so the worker's word
    // arrives at the end of that line.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            if line.trim_end().ends_with("ready") {
                let _ = tx.send(());
                break;
            }
        }
    });
    rx.recv_timeout(Duration::from_secs(60))
        .expect("the trial worker did not say ready within 60 s");
    worker
}

fn pause_ms(job_id: &str) -> u64 {
    // 20 to 80 ms, from the id, so that a re-run takes about as long as the first run.
    20 + job_id
        .bytes()
        .fold(0u64, |a, b| a.wrapping_mul(31).wrapping_add(u64::from(b)))
        % 61
}

/// The worker process: a runner with the handler `trial.work` in the queue `trial`. It sleeps 20 to
/// 80 ms, then in one transaction (on PostgreSQL after the fence guard) records its effect in
/// `trial_effect` (one row per job, `ON CONFLICT DO NOTHING`) and appends a row to `trial_run` (one
/// row per execution). A normal run of the suite does nothing here: the variable is not set.
#[test]
fn worker_process() {
    let Ok(spec) = std::env::var(WORKER_ENV) else {
        return;
    };
    let parts: Vec<&str> = spec.split('|').collect();
    let (url, lease_ms, workers, owner) = (
        parts[0].to_string(),
        parts[1].parse::<u64>().expect("LEASE_MS"),
        parts[2].parse::<usize>().expect("WORKERS"),
        parts[3].to_string(),
    );
    let store: Arc<dyn JobStore> = if let Some(path) = url.strip_prefix("sqlite:") {
        Arc::new(SqliteJobs::open(path).expect("open the SQLite store"))
    } else {
        Arc::new(PgJobs::open(&url, Ddl::IfMissing).expect("open the PostgreSQL store"))
    };
    let mut handlers = Handlers::new();
    let work_url = url.clone();
    handlers.register("trial", "trial.work", move |ctx| work(&work_url, ctx));
    let mut cfg = RunnerConfig::new(&owner);
    cfg.scheduler = false;
    cfg.max_concurrent = workers;
    cfg.lease = Duration::from_millis(lease_ms);
    cfg.poll = Duration::from_millis(50);
    cfg.log = Arc::new(|_| {});
    let _runner = Runner::start(store, handlers, cfg);
    println!("ready");
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

fn work(url: &str, ctx: &JobCtx<'_>) -> Outcome {
    std::thread::sleep(Duration::from_millis(pause_ms(&ctx.job().id)));
    let id = ctx.job().id.clone();
    let fence = ctx.claim().fence as i64;
    let owner = ctx.claim().owner.clone();
    let done = if let Some(path) = url.strip_prefix("sqlite:") {
        sqlite_effect(path, &id, fence, &owner)
    } else {
        pg_effect(url, ctx, &id, fence, &owner)
    };
    match done {
        Ok(()) => Outcome::Done,
        // Another process holds the job now: it will do the work; ours is dropped.
        Err(JobError::LeaseLost) => Outcome::Done,
        Err(e) => Outcome::retriable(&e.to_string()),
    }
}

fn pg_effect(
    url: &str,
    ctx: &JobCtx<'_>,
    id: &str,
    fence: i64,
    owner: &str,
) -> Result<(), JobError> {
    let bad = |e: postgres::Error| JobError::Unavailable(e.to_string());
    let mut c = postgres::Client::connect(url, postgres::NoTls).map_err(bad)?;
    let mut tx = c.transaction().map_err(bad)?;
    PgJobs::guard(&mut tx, ctx.claim())?;
    tx.execute(
        "INSERT INTO trial_effect (job_id, fence, owner) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        &[&id, &fence, &owner],
    )
    .map_err(bad)?;
    tx.execute(
        "INSERT INTO trial_run (job_id, fence, owner) VALUES ($1, $2, $3)",
        &[&id, &fence, &owner],
    )
    .map_err(bad)?;
    tx.commit().map_err(bad)
}

fn sqlite_effect(path: &str, id: &str, fence: i64, owner: &str) -> Result<(), JobError> {
    let bad = |e: rusqlite::Error| JobError::Unavailable(e.to_string());
    let mut c = rusqlite::Connection::open(path).map_err(bad)?;
    c.busy_timeout(Duration::from_secs(30)).map_err(bad)?;
    let tx = c
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(bad)?;
    tx.execute(
        "INSERT OR IGNORE INTO trial_effect (job_id, fence, owner) VALUES (?1, ?2, ?3)",
        rusqlite::params![id, fence, owner],
    )
    .map_err(bad)?;
    tx.execute(
        "INSERT INTO trial_run (job_id, fence, owner) VALUES (?1, ?2, ?3)",
        rusqlite::params![id, fence, owner],
    )
    .map_err(bad)?;
    tx.commit().map_err(bad)
}

/// A small, repeatable source of "random" numbers.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

enum Backing {
    Sqlite(String),
    Pg(String),
}

fn make_tables(b: &Backing) {
    match b {
        Backing::Sqlite(path) => {
            let c = rusqlite::Connection::open(path).unwrap();
            c.execute_batch(
                "CREATE TABLE trial_effect (job_id TEXT PRIMARY KEY, fence INTEGER NOT NULL, owner TEXT NOT NULL);
                 CREATE TABLE trial_run (n INTEGER PRIMARY KEY AUTOINCREMENT, job_id TEXT NOT NULL, fence INTEGER NOT NULL, owner TEXT NOT NULL);",
            )
            .unwrap();
        }
        Backing::Pg(url) => {
            let mut c = postgres::Client::connect(url, postgres::NoTls).unwrap();
            c.batch_execute(
                "CREATE TABLE trial_effect (job_id TEXT PRIMARY KEY, fence BIGINT NOT NULL, owner TEXT NOT NULL);
                 CREATE TABLE trial_run (n BIGSERIAL PRIMARY KEY, job_id TEXT NOT NULL, fence BIGINT NOT NULL, owner TEXT NOT NULL);",
            )
            .unwrap();
        }
    }
}

fn counts(b: &Backing) -> (i64, i64) {
    match b {
        Backing::Sqlite(path) => {
            let c = rusqlite::Connection::open(path).unwrap();
            c.busy_timeout(Duration::from_secs(30)).unwrap();
            let q = |t: &str| {
                c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
            };
            (q("trial_effect"), q("trial_run"))
        }
        Backing::Pg(url) => {
            let mut c = postgres::Client::connect(url, postgres::NoTls).unwrap();
            let q = |c: &mut postgres::Client, t: &str| {
                c.query_one(&format!("SELECT count(*) FROM {t}"), &[])
                    .unwrap()
                    .get::<_, i64>(0)
            };
            (q(&mut c, "trial_effect"), q(&mut c, "trial_run"))
        }
    }
}

fn trials(url: &str, backing: &Backing, store: Arc<dyn JobStore>, kills: usize, jobs: usize) {
    make_tables(backing);
    let mut ids = Vec::new();
    for i in 0..jobs {
        let id = store
            .enqueue(NewJob::new("trial", "trial.work", json!({"i": i})).max_attempts(100))
            .unwrap()
            .id;
        ids.push(id);
    }
    let mut workers: Vec<Worker> = (0..3).map(|n| spawn(url, n)).collect();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for spawned in (3..).take(kills) {
        std::thread::sleep(Duration::from_millis(150 + rng.next() % 250));
        let victim = (rng.next() % workers.len() as u64) as usize;
        drop(workers.remove(victim));
        workers.push(spawn(url, spawned));
    }
    // Let the survivors finish the rest.
    let until = Instant::now() + Duration::from_secs(180);
    loop {
        let done: u64 = store
            .stats()
            .unwrap()
            .iter()
            .filter(|q| q.queue == "trial")
            .map(|q| q.done)
            .sum();
        if done == jobs as u64 {
            break;
        }
        assert!(
            Instant::now() < until,
            "only {done} of {jobs} jobs finished after {kills} kills"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    drop(workers);

    let stats = store.stats().unwrap();
    let q = stats.iter().find(|q| q.queue == "trial").unwrap();
    assert_eq!(
        (q.done, q.dead, q.queued, q.running),
        (jobs as u64, 0, 0, 0)
    );
    let mut expired = 0;
    for id in &ids {
        let j = store.get(id).unwrap().unwrap();
        assert_eq!(j.state, State::Done, "{id}");
        let h = store.history(id).unwrap();
        let done = h.iter().filter(|r| r.outcome == "done").count();
        assert_eq!(done, 1, "job {id} was settled done {done} times: {h:?}");
        expired += h.iter().filter(|r| r.outcome == "lease_expired").count();
    }
    let (effects, runs) = counts(backing);
    assert_eq!(effects, jobs as i64, "one effect per job");
    assert!(runs >= jobs as i64, "every job ran at least once");
    // The kills were not all spent on idle moments: some killed process held a job.
    assert!(
        expired >= 1,
        "no lease ran out, so no kill hit a running job ({runs} runs)"
    );
    eprintln!(
        "{kills} kills, {jobs} jobs: {runs} executions, {expired} leases ran out and were taken over"
    );
}

#[test]
fn fifty_kill_trials_on_sqlite() {
    let path = TempPath::new("obop-jobs-kill");
    let file = path.path().to_string_lossy().to_string();
    let store = Arc::new(SqliteJobs::open(&file).unwrap()) as Arc<dyn JobStore>;
    trials(
        &format!("sqlite:{file}"),
        &Backing::Sqlite(file),
        store,
        50,
        400,
    );
}

#[test]
fn fifty_kill_trials_on_postgres() {
    let Some(db) = TestDb::new() else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run the PostgreSQL kill trials");
        return;
    };
    let url = db.url().to_string();
    let store = Arc::new(PgJobs::open(&url, Ddl::IfMissing).unwrap()) as Arc<dyn JobStore>;
    trials(&url, &Backing::Pg(url.clone()), store, 50, 600);
}
