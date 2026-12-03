//! The job runner (D100, J3): a pool of workers that claim, run a handler and settle, a scheduler
//! thread that calls `fire_due`, and a graceful shutdown.
//!
//! What it promises:
//!
//! - **Bounded work.** At most [`Config::max_concurrent`] handlers run at once in this process,
//!   and at most [`Config::queue_limits`] of one queue. [`effective_concurrency`] takes the HTTP
//!   reserve off the size of the record store's connection pool, so that requests are answered
//!   while every worker is busy. The limits are per process; a limit across processes is not
//!   built.
//! - **No dead worker.** A handler runs under `catch_unwind`; a panic is a retriable failure with
//!   the panic message as the reason, and the worker takes the next job. A store that does not
//!   answer is waited out with a growing pause; no worker thread ends because of one.
//! - **Leases stay alive.** One heartbeat thread renews the lease of every running job at a third
//!   of its length. When a renewal finds the lease lost (another process holds the job), the
//!   job's handler sees [`JobCtx::lease_lost`] and its late settle is dropped, not tried.
//! - **Shutdown.** [`Runner::shutdown`] stops claiming, waits up to the deadline for the running
//!   handlers, then gives back the leases it still holds (`Blocked` until now: no failure
//!   counted, the job is due at once). The give-back is fenced like every settle: a job another
//!   process has already taken is left alone.
//! - **A job nobody here can run waits.** A job whose kind has no handler in this process is
//!   parked for a minute with `Blocked` (no failure counted), so a process that lacks a module
//!   never dead-letters the work of one that has it.
//!
//! The runner takes no database connection of its own: every call is one short transaction of the
//! [`JobStore`], and a handler that needs the database gets its own (the store never holds a
//! connection while a handler runs).

use crate::{Claim, Job, JobError, JobStore, MAX_FIRE_BATCH, Ms, Outcome};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A handler: runs one job and says how it ended. It may block; it runs on a worker thread of its
/// own and holds no connection of the job store.
pub type HandlerFn = dyn Fn(&JobCtx<'_>) -> Outcome + Send + Sync;

/// The handlers of a process, by queue and kind.
#[derive(Clone, Default)]
pub struct Handlers {
    map: BTreeMap<(String, String), Arc<HandlerFn>>,
}

impl Handlers {
    pub fn new() -> Handlers {
        Handlers::default()
    }

    /// Run the jobs of `kind` in `queue` with `f`. A second registration of the same pair replaces
    /// the first. The queue and the kind follow the name rules of the store; a bad name is
    /// refused when the job is enqueued, not here.
    pub fn register<F>(&mut self, queue: &str, kind: &str, f: F) -> &mut Handlers
    where
        F: Fn(&JobCtx<'_>) -> Outcome + Send + Sync + 'static,
    {
        self.map.insert((queue.into(), kind.into()), Arc::new(f));
        self
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// The queues that have a handler, by name.
    pub fn queues(&self) -> Vec<String> {
        let mut q: Vec<String> = self.map.keys().map(|(q, _)| q.clone()).collect();
        q.dedup();
        q
    }

    fn get(&self, queue: &str, kind: &str) -> Option<Arc<HandlerFn>> {
        self.map
            .get(&(queue.to_string(), kind.to_string()))
            .cloned()
    }
}

/// What a handler gets: the claim and ways to keep the lease and to know it should stop.
pub struct JobCtx<'a> {
    claim: &'a Claim,
    store: &'a Arc<dyn JobStore>,
    lost: &'a AtomicBool,
    stopping: &'a AtomicBool,
    lease: Duration,
}

impl JobCtx<'_> {
    pub fn claim(&self) -> &Claim {
        self.claim
    }

    pub fn job(&self) -> &Job {
        &self.claim.job
    }

    pub fn payload(&self) -> &Value {
        &self.claim.job.payload
    }

    pub fn store(&self) -> &Arc<dyn JobStore> {
        self.store
    }

    /// Whether another process now holds the job. The handler should stop writing: its guard (on
    /// PostgreSQL) refuses its writes, and its settle is dropped.
    pub fn lease_lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    /// Whether the process is shutting down. A handler that can stop early should: it returns
    /// `Outcome::More` with its cursor.
    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Renew the lease now. The runner's heartbeat does it too; a handler that is about to do a
    /// long step may not want to wait for the next beat.
    pub fn extend(&self) -> Result<Ms, JobError> {
        let r = self.store.extend(self.claim, self.lease);
        if matches!(r, Err(JobError::LeaseLost)) {
            self.lost.store(true, Ordering::SeqCst);
        }
        r
    }
}

/// How the runner is set up.
#[derive(Clone)]
pub struct Config {
    /// The name of this process in `lease_owner`; each worker adds `/w<n>`.
    pub owner: String,
    /// Run workers (they claim and run jobs).
    pub workers: bool,
    /// Run the scheduler thread (`fire_due`).
    pub scheduler: bool,
    /// The most handlers that run at once in this process (1 to 256).
    pub max_concurrent: usize,
    /// The most handlers of one queue that run at once in this process; a queue not named here
    /// has no limit of its own.
    pub queue_limits: BTreeMap<String, usize>,
    /// How long a lease is. The heartbeat renews it at a third of this.
    pub lease: Duration,
    /// Renew the leases of running jobs. Only a test turns it off, to make a worker that stalls
    /// and loses its jobs.
    pub heartbeat: bool,
    /// How long all workers together wait after a claim that found nothing.
    pub poll: Duration,
    /// How long [`Runner::shutdown`] waits for running handlers when the caller names no deadline.
    pub drain: Duration,
    /// How often the scheduler looks for due schedules.
    pub schedule_tick: Duration,
    /// How long a job without a handler here is parked.
    pub unknown_kind_wait: Duration,
    /// Where the runner reports what it did that nobody asked it for (a failed settle, a store that
    /// does not answer). The default writes to standard error.
    pub log: Arc<dyn Fn(&str) + Send + Sync>,
}

impl Config {
    pub fn new(owner: &str) -> Config {
        Config {
            owner: owner.into(),
            workers: true,
            scheduler: true,
            max_concurrent: 4,
            queue_limits: BTreeMap::new(),
            lease: Duration::from_secs(60),
            heartbeat: true,
            poll: Duration::from_millis(1_000),
            drain: Duration::from_secs(30),
            schedule_tick: Duration::from_millis(1_000),
            unknown_kind_wait: Duration::from_secs(60),
            log: Arc::new(|l| eprintln!("{l}")),
        }
    }

    /// The settings of the environment, over the defaults: `OBOP_JOBS_MAX_CONCURRENT` (1 to 256,
    /// default 4), `OBOP_JOBS_QUEUE_LIMITS` (`queue=n,queue=n`), `OBOP_JOBS_LEASE_SECS` (1 to
    /// 86,400, default 60), `OBOP_JOBS_POLL_MS` (50 to 60,000, default 1,000),
    /// `OBOP_JOBS_DRAIN_SECS` (0 to 3,600, default 30) and `OBOP_JOBS_SCHEDULE_TICK_MS` (100 to
    /// 60,000, default 1,000). A value that is not a number in its range is an error that names
    /// the variable, so that a typo stops the start.
    pub fn from_env_with(
        owner: &str,
        get: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Config, String> {
        let mut c = Config::new(owner);
        let num = |name: &str, lo: u64, hi: u64, dflt: u64| -> Result<u64, String> {
            match get(name).map(|v| v.trim().to_string()) {
                None => Ok(dflt),
                Some(v) if v.is_empty() => Ok(dflt),
                Some(v) => match v.parse::<u64>() {
                    Ok(n) if (lo..=hi).contains(&n) => Ok(n),
                    _ => Err(format!("{name} must be a whole number from {lo} to {hi}")),
                },
            }
        };
        c.max_concurrent = num("OBOP_JOBS_MAX_CONCURRENT", 1, 256, 4)? as usize;
        c.lease = Duration::from_secs(num("OBOP_JOBS_LEASE_SECS", 1, 86_400, 60)?);
        c.poll = Duration::from_millis(num("OBOP_JOBS_POLL_MS", 50, 60_000, 1_000)?);
        c.drain = Duration::from_secs(num("OBOP_JOBS_DRAIN_SECS", 0, 3_600, 30)?);
        c.schedule_tick =
            Duration::from_millis(num("OBOP_JOBS_SCHEDULE_TICK_MS", 100, 60_000, 1_000)?);
        if let Some(v) = get("OBOP_JOBS_QUEUE_LIMITS") {
            c.queue_limits = parse_queue_limits(&v)?;
        }
        Ok(c)
    }

    pub fn from_env(owner: &str) -> Result<Config, String> {
        Config::from_env_with(owner, &|k| std::env::var(k).ok())
    }
}

/// `queue=n,queue=n`: the limits of queues, each 1 to 256.
pub fn parse_queue_limits(text: &str) -> Result<BTreeMap<String, usize>, String> {
    let mut out = BTreeMap::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let bad =
            || format!("OBOP_JOBS_QUEUE_LIMITS: {part:?} is not queue=n with n from 1 to 256");
        let (q, n) = part.split_once('=').ok_or_else(bad)?;
        let n: usize = n.trim().parse().map_err(|_| bad())?;
        if !(1..=256).contains(&n) || q.trim().is_empty() {
            return Err(bad());
        }
        out.insert(q.trim().to_string(), n);
    }
    Ok(out)
}

/// How many handlers may run at once when the record store's pool has `pool` connections (`None`
/// when the database has no such pool, as SQLite): the configured number, but never so many that
/// fewer than `reserve` connections are left for requests. At least one.
pub fn effective_concurrency(configured: usize, pool: Option<usize>, reserve: usize) -> usize {
    let cap = pool.map_or(configured, |p| p.saturating_sub(reserve));
    configured.min(cap).max(1)
}

/// What [`Runner::shutdown`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shutdown {
    /// Handlers that finished while the runner waited.
    pub finished: usize,
    /// Leases given back at the deadline, of handlers that were still running (the job is due
    /// again at once; the handler's late result is dropped).
    pub released: usize,
    /// Leases that could not be given back: lost to another process (fine), or the store did not
    /// answer (the lease runs out by itself).
    pub left: usize,
}

/// A job this process holds.
struct Taken {
    claim: Claim,
    lost: Arc<AtomicBool>,
    released: Arc<AtomicBool>,
}

struct Slot {
    claim: Claim,
    lost: Arc<AtomicBool>,
    released: Arc<AtomicBool>,
}

#[derive(Default)]
struct Inner {
    /// Keyed by the job and the fence of the claim: a job that is settled as due at once can be
    /// claimed again (with a higher fence) before the first run has left the table.
    running: HashMap<(String, u64), Slot>,
    per_queue: BTreeMap<String, usize>,
    finished_while_draining: usize,
    /// A claim is on its way to the store: shutdown waits for it, so that what it takes is given
    /// back before the process ends. The claim gate lets one through at a time.
    claiming: bool,
    /// Jobs whose claim came back after the stop began, given back without being started, and
    /// those the store would not take back.
    unstarted_released: usize,
    unstarted_left: usize,
}

struct Gate {
    next_poll: Instant,
    busy: bool,
}

struct Shared {
    store: Arc<dyn JobStore>,
    handlers: Handlers,
    cfg: Config,
    workers: usize,
    stopping: AtomicBool,
    inner: Mutex<Inner>,
    /// Signalled when a handler ends and when the runner stops.
    changed: Condvar,
    gate: Mutex<Gate>,
    gate_cv: Condvar,
    /// Sleeping threads wait here; shutdown wakes them.
    sleep: Mutex<()>,
    sleep_cv: Condvar,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> Ms {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl Shared {
    fn log(&self, line: &str) {
        (self.cfg.log)(line);
    }

    fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Sleep up to `d`, or until the runner is told to stop.
    fn nap(&self, d: Duration) {
        let g = lock(&self.sleep);
        if self.stopping() {
            return;
        }
        let _ = self
            .sleep_cv
            .wait_timeout(g, d)
            .unwrap_or_else(PoisonError::into_inner);
    }

    /// The queues with a handler whose limit has room, and the room of the process.
    fn open_queues(&self) -> Vec<String> {
        let inner = lock(&self.inner);
        if inner.running.len() >= self.workers {
            return Vec::new();
        }
        self.handlers
            .queues()
            .into_iter()
            .filter(|q| {
                let used = inner.per_queue.get(q).copied().unwrap_or(0);
                self.cfg.queue_limits.get(q).is_none_or(|l| used < *l)
            })
            .collect()
    }

    /// Wait for the right to claim, claim one job and note it as running. `None` when there was
    /// nothing to take (the gate is then closed for `poll`) or the runner stops.
    fn claim_one(&self, owner: &str) -> Result<Option<Taken>, JobError> {
        let mut g = lock(&self.gate);
        loop {
            if self.stopping() {
                return Ok(None);
            }
            let now = Instant::now();
            if g.busy {
                g = self.gate_cv.wait(g).unwrap_or_else(PoisonError::into_inner);
            } else if now < g.next_poll {
                let wait = g.next_poll - now;
                g = self
                    .gate_cv
                    .wait_timeout(g, wait)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            } else {
                g.busy = true;
                break;
            }
        }
        drop(g);
        let open = self.open_queues();
        let queues: Vec<&str> = open.iter().map(String::as_str).collect();
        // Shutdown sets the stop and then takes this lock, so it either sees the claim in flight
        // or this reads the stop and makes none.
        let may = {
            let mut inner = lock(&self.inner);
            inner.claiming = !self.stopping();
            inner.claiming
        };
        let got = if !may || queues.is_empty() {
            Ok(Vec::new())
        } else {
            guarded(|| self.store.claim(&queues, owner, self.cfg.lease, 1))
        };
        let mut late = None;
        let mut g = lock(&self.gate);
        g.busy = false;
        let out = match got {
            Ok(mut v) if !v.is_empty() => {
                g.next_poll = Instant::now();
                let claim = v.remove(0);
                let (lost, released) = (
                    Arc::new(AtomicBool::new(false)),
                    Arc::new(AtomicBool::new(false)),
                );
                let mut inner = lock(&self.inner);
                // Read under this lock: shutdown sets the stop and then takes it.
                if self.stopping() {
                    late = Some(claim);
                    Ok(None)
                } else {
                    *inner.per_queue.entry(claim.job.queue.clone()).or_default() += 1;
                    inner.running.insert(
                        (claim.job.id.clone(), claim.fence),
                        Slot {
                            claim: claim.clone(),
                            lost: lost.clone(),
                            released: released.clone(),
                        },
                    );
                    Ok(Some(Taken {
                        claim,
                        lost,
                        released,
                    }))
                }
            }
            Ok(_) => {
                g.next_poll = Instant::now() + self.cfg.poll;
                Ok(None)
            }
            Err(e) => {
                g.next_poll = Instant::now() + self.cfg.poll;
                Err(e)
            }
        };
        self.gate_cv.notify_all();
        drop(g);
        if let Some(claim) = late {
            self.give_back_unstarted(&claim);
        }
        // Only after the claim is in the table of running jobs, or given back: shutdown waits
        // for the one or the other.
        lock(&self.inner).claiming = false;
        self.changed.notify_all();
        out
    }

    /// A claim that came back after the stop began: no handler is started, and the job is due
    /// again at once with no failure counted. It is never in the table of running jobs.
    fn give_back_unstarted(&self, claim: &Claim) {
        match guarded(|| self.store.complete(claim, released_at_shutdown())) {
            Ok(_) => lock(&self.inner).unstarted_released += 1,
            Err(e) => {
                lock(&self.inner).unstarted_left += 1;
                self.log(&format!(
                    "job {}: the lease could not be given back ({e}); it runs out by itself",
                    claim.job.id
                ));
            }
        }
    }

    fn finish(&self, claim: &Claim) {
        let mut inner = lock(&self.inner);
        if inner
            .running
            .remove(&(claim.job.id.clone(), claim.fence))
            .is_some()
        {
            if let Some(n) = inner.per_queue.get_mut(&claim.job.queue) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    inner.per_queue.remove(&claim.job.queue);
                }
            }
            if self.stopping() {
                inner.finished_while_draining += 1;
            }
        }
        drop(inner);
        self.changed.notify_all();
        // A queue that was full may have room now: open the gate for the next claim.
        lock(&self.gate).next_poll = Instant::now();
        self.gate_cv.notify_all();
    }

    fn run(&self, claim: Claim, lost: &AtomicBool, released: &AtomicBool) {
        let outcome = match self.handlers.get(&claim.job.queue, &claim.job.kind) {
            None => Outcome::Blocked {
                until_ms: now_ms().saturating_add(self.cfg.unknown_kind_wait.as_millis() as u64),
                reason: format!(
                    "no handler for the kind {} in the queue {} on this process",
                    claim.job.kind, claim.job.queue
                ),
            },
            Some(h) => {
                let ctx = JobCtx {
                    claim: &claim,
                    store: &self.store,
                    lost,
                    stopping: &self.stopping,
                    lease: self.cfg.lease,
                };
                match catch_unwind(AssertUnwindSafe(|| h(&ctx))) {
                    Ok(o) => o,
                    Err(p) => {
                        Outcome::retriable(&format!("the handler panicked: {}", panic_text(&*p)))
                    }
                }
            }
        };
        if released.load(Ordering::SeqCst) {
            // Shutdown gave the lease back while this handler was still running.
            self.log(&format!(
                "job {}: finished after the lease was given back at shutdown; its result is dropped",
                claim.job.id
            ));
        } else if lost.load(Ordering::SeqCst) {
            self.log(&format!(
                "job {}: the lease was lost to another process; its result is dropped",
                claim.job.id
            ));
        } else {
            self.settle(&claim, outcome);
        }
        self.finish(&claim);
    }

    /// The settle, tried again when the store does not answer. A `LeaseLost` is final.
    fn settle(&self, claim: &Claim, outcome: Outcome) {
        let mut wait = Duration::from_millis(200);
        for attempt in 1..=4 {
            match guarded(|| self.store.complete(claim, outcome.clone())) {
                Ok(_) => return,
                Err(JobError::LeaseLost) => {
                    self.log(&format!(
                        "job {}: the lease was lost before the result was recorded; the other holder decides",
                        claim.job.id
                    ));
                    return;
                }
                Err(e) if attempt < 4 => {
                    self.log(&format!(
                        "job {}: recording the result failed ({e}); trying again",
                        claim.job.id
                    ));
                    std::thread::sleep(wait);
                    wait *= 2;
                }
                Err(e) => {
                    self.log(&format!(
                        "job {}: the result could not be recorded ({e}); the lease will run out and the job runs again",
                        claim.job.id
                    ));
                }
            }
        }
    }
}

/// How long shutdown waits at least for a claim that is on its way to the store.
const CLAIM_WAIT: Duration = Duration::from_secs(5);

/// The answer for a lease given back at a stop: due at once, no failure counted.
fn released_at_shutdown() -> Outcome {
    Outcome::Blocked {
        until_ms: now_ms(),
        reason: "released: the process is shutting down".into(),
    }
}

/// A store call that panics is an error of the store, not the end of the thread that made it: a
/// worker that died inside `claim` would leave the claim gate shut and stop every other worker.
fn guarded<T>(f: impl FnOnce() -> Result<T, JobError>) -> Result<T, JobError> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|p| {
        Err(JobError::Unavailable(format!(
            "the job store panicked: {}",
            panic_text(&*p)
        )))
    })
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    let t = p
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".into());
    t.chars().take(300).collect()
}

fn worker(sh: Arc<Shared>, n: usize) {
    let owner = format!("{}/w{n}", sh.cfg.owner);
    let mut failures = 0u32;
    while !sh.stopping() {
        match sh.claim_one(&owner) {
            Ok(Some(t)) => {
                failures = 0;
                sh.run(t.claim, &t.lost, &t.released);
            }
            Ok(None) => {}
            Err(e) => {
                failures += 1;
                if failures == 1 || failures.is_multiple_of(30) {
                    sh.log(&format!("the job store did not answer a claim: {e}"));
                }
                sh.nap(Duration::from_millis(
                    500u64.saturating_mul(1 << failures.min(6)).min(30_000),
                ));
            }
        }
    }
}

fn heartbeat(sh: Arc<Shared>) {
    let beat = (sh.cfg.lease / 3).max(Duration::from_millis(100));
    while !sh.stopping() {
        sh.nap(beat);
        if sh.stopping() {
            break;
        }
        let slots: Vec<(Claim, Arc<AtomicBool>, Arc<AtomicBool>)> = lock(&sh.inner)
            .running
            .values()
            .map(|s| (s.claim.clone(), s.lost.clone(), s.released.clone()))
            .collect();
        for (claim, lost, released) in slots {
            if lost.load(Ordering::SeqCst) || released.load(Ordering::SeqCst) {
                continue;
            }
            match guarded(|| sh.store.extend(&claim, sh.cfg.lease)) {
                Ok(_) => {}
                Err(JobError::LeaseLost) => {
                    lost.store(true, Ordering::SeqCst);
                    sh.log(&format!(
                        "job {}: the lease is lost to another process",
                        claim.job.id
                    ));
                }
                Err(e) => sh.log(&format!(
                    "job {}: the lease was not renewed ({e})",
                    claim.job.id
                )),
            }
        }
    }
}

fn scheduler(sh: Arc<Shared>) {
    let mut failures = 0u32;
    while !sh.stopping() {
        match guarded(|| sh.store.fire_due(MAX_FIRE_BATCH)) {
            Ok(fired) if fired.len() >= MAX_FIRE_BATCH => {
                failures = 0;
                continue;
            }
            Ok(_) => {
                failures = 0;
                sh.nap(sh.cfg.schedule_tick);
            }
            Err(e) => {
                failures += 1;
                if failures == 1 || failures.is_multiple_of(30) {
                    sh.log(&format!("the scheduler could not read the schedules: {e}"));
                }
                sh.nap(Duration::from_millis(
                    500u64.saturating_mul(1 << failures.min(6)).min(30_000),
                ));
            }
        }
    }
}

/// A running pool. Dropping it stops it without waiting for handlers (see [`Runner::shutdown`]).
pub struct Runner {
    sh: Arc<Shared>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    done: AtomicBool,
}

impl Runner {
    /// Start the threads the configuration asks for. `workers` is the number of worker threads
    /// (use [`effective_concurrency`] to take the HTTP reserve off it); without handlers no
    /// worker thread is started, whatever the number.
    pub fn start(store: Arc<dyn JobStore>, handlers: Handlers, cfg: Config) -> Runner {
        let workers = cfg.max_concurrent.clamp(1, 256);
        let sh = Arc::new(Shared {
            store,
            handlers,
            cfg,
            workers,
            stopping: AtomicBool::new(false),
            inner: Mutex::new(Inner::default()),
            changed: Condvar::new(),
            gate: Mutex::new(Gate {
                next_poll: Instant::now(),
                busy: false,
            }),
            gate_cv: Condvar::new(),
            sleep: Mutex::new(()),
            sleep_cv: Condvar::new(),
        });
        let mut threads = Vec::new();
        let spawn = |name: String, f: Box<dyn FnOnce() + Send>| {
            std::thread::Builder::new()
                .name(name)
                .spawn(f)
                .expect("a thread for the job runner")
        };
        if sh.cfg.workers && !sh.handlers.is_empty() {
            for n in 0..workers {
                let s = sh.clone();
                threads.push(spawn(
                    format!("obop-jobs-w{n}"),
                    Box::new(move || worker(s, n)),
                ));
            }
            if sh.cfg.heartbeat {
                let s = sh.clone();
                threads.push(spawn(
                    "obop-jobs-heartbeat".into(),
                    Box::new(move || heartbeat(s)),
                ));
            }
        }
        if sh.cfg.scheduler {
            let s = sh.clone();
            threads.push(spawn(
                "obop-jobs-scheduler".into(),
                Box::new(move || scheduler(s)),
            ));
        }
        Runner {
            sh,
            threads: Mutex::new(threads),
            done: AtomicBool::new(false),
        }
    }

    /// How many handlers run now.
    pub fn running(&self) -> usize {
        lock(&self.sh.inner).running.len()
    }

    /// How many worker threads this runner has (the limit of handlers at once).
    pub fn workers(&self) -> usize {
        self.sh.workers
    }

    /// Handlers running now, by queue.
    pub fn running_by_queue(&self) -> BTreeMap<String, usize> {
        lock(&self.sh.inner).per_queue.clone()
    }

    pub fn is_stopping(&self) -> bool {
        self.sh.stopping()
    }

    /// Stop claiming and scheduling, wait up to `deadline` for running handlers, give back the
    /// leases that are still held and return. Safe to call more than once; later calls report
    /// what they find.
    pub fn shutdown(&self, deadline: Duration) -> Shutdown {
        let sh = &self.sh;
        sh.stopping.store(true, Ordering::SeqCst);
        sh.sleep_cv.notify_all();
        sh.gate_cv.notify_all();
        let drain_until = Instant::now() + deadline;
        // A claim in flight is one short store call, and what it takes has to be given back: it
        // is waited for even when the drain time is shorter.
        let claim_until = Instant::now() + deadline.max(CLAIM_WAIT);
        {
            let mut inner = lock(&sh.inner);
            loop {
                if inner.running.is_empty() && !inner.claiming {
                    break;
                }
                let until = if inner.claiming {
                    claim_until
                } else {
                    drain_until
                };
                let now = Instant::now();
                if now >= until {
                    break;
                }
                inner = sh
                    .changed
                    .wait_timeout(inner, until - now)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
        }
        let mut report = {
            let inner = lock(&sh.inner);
            Shutdown {
                finished: inner.finished_while_draining,
                released: inner.unstarted_released,
                left: inner.unstarted_left,
            }
        };
        let leftover: Vec<(Claim, Arc<AtomicBool>)> = lock(&sh.inner)
            .running
            .values()
            .map(|s| (s.claim.clone(), s.released.clone()))
            .collect();
        for (claim, released) in leftover {
            if released.swap(true, Ordering::SeqCst) {
                continue;
            }
            match guarded(|| sh.store.complete(&claim, released_at_shutdown())) {
                Ok(_) => {
                    report.released += 1;
                }
                Err(JobError::LeaseLost) => report.left += 1,
                Err(e) => {
                    report.left += 1;
                    sh.log(&format!(
                        "job {}: the lease could not be given back ({e}); it runs out by itself",
                        claim.job.id
                    ));
                }
            }
        }
        // The idle threads end at once; a thread inside a handler that ignored the deadline is
        // left behind (the process is about to end).
        let handles: Vec<JoinHandle<()>> = std::mem::take(&mut *lock(&self.threads));
        let wait_until = Instant::now() + Duration::from_secs(2);
        for h in handles {
            while !h.is_finished() && Instant::now() < wait_until {
                std::thread::sleep(Duration::from_millis(5));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
        self.done.store(true, Ordering::SeqCst);
        report
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        if !self.done.load(Ordering::SeqCst) {
            self.shutdown(Duration::ZERO);
        }
    }
}

#[cfg(test)]
mod tests;
