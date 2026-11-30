//! Real processes, really killed (D100, J3): 50 times a worker process is killed at a random
//! moment while others work, and every job still ends `done`, with one effect and no dead letter.
//! `Child::kill` is SIGKILL on Unix and `TerminateProcess` on Windows: the process gets no chance
//! to give a lease back, so the lease has to run out and another process has to take the job.
//!
//! The workers are `obop-jobs-trial` (a helper binary of this crate): a runner with one handler
//! that records its effect in a table, behind the fence guard on PostgreSQL. SQLite runs always;
//! PostgreSQL runs when `OBOP_TEST_POSTGRES_URL` names a server.

use obop_jobs::{JobStore, NewJob, PgJobs, SqliteJobs, State};
use obop_storage::Ddl;
use obop_storage::testing::{TempPath, TestDb};
use serde_json::json;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_obop-jobs-trial");
const LEASE_MS: u64 = 1_000;

struct Worker(Child);

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(url: &str, n: usize) -> Worker {
    let mut child = Command::new(BIN)
        .args([
            url,
            &LEASE_MS.to_string(),
            "2",
            &format!("trial-worker-{n}"),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the trial worker");
    let out = child.stdout.take().expect("stdout");
    let mut line = String::new();
    BufReader::new(out)
        .read_line(&mut line)
        .expect("ready line");
    assert_eq!(line.trim(), "ready", "the trial worker did not start");
    Worker(child)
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
    let mut spawned = 3;
    for _ in 0..kills {
        std::thread::sleep(Duration::from_millis(150 + rng.next() % 250));
        let victim = (rng.next() % workers.len() as u64) as usize;
        drop(workers.remove(victim));
        workers.push(spawn(url, spawned));
        spawned += 1;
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
