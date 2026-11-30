//! A test helper, not part of obop: a process that runs the job runner against a store and does a
//! small piece of guarded work per job, so that the kill trials of D100 (J3) can stop it with
//! SIGKILL at a random moment. `cargo test -p obop-jobs` starts it; nothing ships it.
//!
//! ```text
//! obop-jobs-trial STORE LEASE_MS WORKERS [OWNER]
//! ```
//!
//! `STORE` is `postgres://...` or `sqlite:PATH`. The handler of the kind `trial.work` in the
//! queue `trial` sleeps 20 to 80 ms, then in one transaction (on PostgreSQL after the fence guard)
//! records its effect in `trial_effect` (one row per job, `ON CONFLICT DO NOTHING`) and appends a
//! row to `trial_run` (one row per execution). The tables are made by the test.

use obop_jobs::{
    Handlers, JobCtx, JobError, JobStore, Outcome, PgJobs, Runner, RunnerConfig, SqliteJobs,
};
use obop_storage::Ddl;
use std::sync::Arc;
use std::time::Duration;

fn pause_ms(job_id: &str) -> u64 {
    // 20 to 80 ms, from the id, so that a re-run takes about as long as the first run.
    20 + job_id
        .bytes()
        .fold(0u64, |a, b| a.wrapping_mul(31).wrapping_add(u64::from(b)))
        % 61
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: obop-jobs-trial STORE LEASE_MS WORKERS [OWNER]");
        std::process::exit(2);
    }
    let (url, lease_ms, workers) = (
        args[0].clone(),
        args[1].parse::<u64>().expect("LEASE_MS"),
        args[2].parse::<usize>().expect("WORKERS"),
    );
    let owner = args
        .get(3)
        .cloned()
        .unwrap_or_else(|| format!("trial-{}", std::process::id()));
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
    cfg.log = Arc::new(|l| eprintln!("{l}"));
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
