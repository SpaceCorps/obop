//! The runner against SQLite files (and PostgreSQL when `OBOP_TEST_POSTGRES_URL` is set), on the
//! real clock: leases are one to two seconds, so these tests take a few seconds each.

use super::*;
use crate::{Backoff, Clock, JobStore, NewJob, NewSchedule, Options, PgJobs, SqliteJobs, State};
use obop_storage::Ddl;
use obop_storage::testing::{TempPath, TestDb};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// A store on a scratch backing, on the real clock.
struct Rig {
    store: Arc<dyn JobStore>,
    _keep: Box<dyn std::any::Any + Send + Sync>,
}

fn sqlite() -> Rig {
    let path = TempPath::new("obop-jobs-runner");
    let file = path.path().to_string_lossy().to_string();
    let store = Arc::new(SqliteJobs::open(&file).unwrap()) as Arc<dyn JobStore>;
    Rig {
        store,
        _keep: Box::new(path),
    }
}

fn postgres() -> Option<Rig> {
    let db = TestDb::new()?;
    let store = Arc::new(PgJobs::open_with(db.url(), Ddl::IfMissing, Options::default()).unwrap())
        as Arc<dyn JobStore>;
    Some(Rig {
        store,
        _keep: Box::new(db),
    })
}

/// Run `body` on SQLite, and on PostgreSQL when a server is named.
fn both(body: impl Fn(&Rig)) {
    body(&sqlite());
    if let Some(r) = postgres() {
        body(&r);
    }
}

fn quiet(owner: &str) -> Config {
    let mut c = Config::new(owner);
    c.scheduler = false;
    c.poll = Duration::from_millis(50);
    c.lease = Duration::from_secs(2);
    c.log = Arc::new(|_| {});
    c
}

fn wait_for(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < until {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for {what}");
}

fn counts(s: &dyn JobStore, queue: &str) -> (u64, u64, u64, u64) {
    s.stats()
        .unwrap()
        .into_iter()
        .find(|q| q.queue == queue)
        .map_or((0, 0, 0, 0), |q| (q.queued, q.running, q.done, q.dead))
}

fn fast_retry() -> Backoff {
    Backoff {
        base_ms: 20,
        factor: 1,
        max_ms: 20,
    }
}

#[test]
fn the_pool_runs_every_job_and_never_more_than_its_limit() {
    both(|r| {
        let (now, peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let mut h = Handlers::new();
        let (n, p) = (now.clone(), peak.clone());
        h.register("q", "work", move |_| {
            let at = n.fetch_add(1, Ordering::SeqCst) + 1;
            p.fetch_max(at, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(30));
            n.fetch_sub(1, Ordering::SeqCst);
            Outcome::Done
        });
        for i in 0..40 {
            r.store
                .enqueue(NewJob::new("q", "work", json!({"i": i})))
                .unwrap();
        }
        let mut cfg = quiet("limit");
        cfg.max_concurrent = 3;
        let runner = Runner::start(r.store.clone(), h, cfg);
        wait_for("40 done", 30, || counts(&*r.store, "q").2 == 40);
        let report = runner.shutdown(Duration::from_secs(5));
        assert_eq!(report.released, 0);
        let peak = peak.load(Ordering::SeqCst);
        assert!((2..=3).contains(&peak), "the peak was {peak}, the limit 3");
    });
}

#[test]
fn a_queue_limit_holds_while_the_pool_has_room() {
    both(|r| {
        let (slow_now, slow_peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let other = Arc::new(AtomicUsize::new(0));
        let mut h = Handlers::new();
        let (n, p) = (slow_now.clone(), slow_peak.clone());
        h.register("slow", "work", move |_| {
            let at = n.fetch_add(1, Ordering::SeqCst) + 1;
            p.fetch_max(at, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(120));
            n.fetch_sub(1, Ordering::SeqCst);
            Outcome::Done
        });
        let o = other.clone();
        h.register("fast", "work", move |_| {
            o.fetch_add(1, Ordering::SeqCst);
            Outcome::Done
        });
        for _ in 0..8 {
            r.store
                .enqueue(NewJob::new("slow", "work", json!({})))
                .unwrap();
        }
        for _ in 0..8 {
            r.store
                .enqueue(NewJob::new("fast", "work", json!({})))
                .unwrap();
        }
        let mut cfg = quiet("qlimit");
        cfg.max_concurrent = 4;
        cfg.queue_limits.insert("slow".into(), 1);
        let runner = Runner::start(r.store.clone(), h, cfg);
        wait_for("all done", 30, || {
            counts(&*r.store, "slow").2 == 8 && counts(&*r.store, "fast").2 == 8
        });
        runner.shutdown(Duration::from_secs(5));
        assert_eq!(
            slow_peak.load(Ordering::SeqCst),
            1,
            "the slow queue ran one at a time"
        );
        assert_eq!(other.load(Ordering::SeqCst), 8);
    });
}

#[test]
fn the_http_reserve_is_taken_off_the_pool() {
    assert_eq!(effective_concurrency(4, Some(8), 2), 4);
    assert_eq!(effective_concurrency(8, Some(8), 2), 6);
    assert_eq!(effective_concurrency(64, Some(8), 2), 6);
    assert_eq!(effective_concurrency(4, Some(3), 2), 1);
    assert_eq!(
        effective_concurrency(4, Some(2), 2),
        1,
        "at least one worker"
    );
    assert_eq!(effective_concurrency(4, Some(1), 5), 1);
    assert_eq!(effective_concurrency(4, None, 2), 4, "no pool, no reserve");
    assert_eq!(effective_concurrency(9, Some(64), 0), 9);
}

#[test]
fn a_panic_in_a_handler_is_a_retriable_failure_and_the_pool_goes_on() {
    both(|r| {
        let mut h = Handlers::new();
        let tries = Arc::new(AtomicUsize::new(0));
        let t = tries.clone();
        h.register("q", "boom", move |ctx| {
            if ctx.job().payload["panic"] == json!(true) && t.fetch_add(1, Ordering::SeqCst) == 0 {
                panic!("the handler broke");
            }
            Outcome::Done
        });
        let bad = r
            .store
            .enqueue(NewJob::new("q", "boom", json!({"panic": true})).backoff(fast_retry()))
            .unwrap()
            .id;
        let mut ids = vec![bad.clone()];
        for _ in 0..6 {
            ids.push(
                r.store
                    .enqueue(NewJob::new("q", "boom", json!({})))
                    .unwrap()
                    .id,
            );
        }
        let mut cfg = quiet("panic");
        cfg.max_concurrent = 1;
        let runner = Runner::start(r.store.clone(), h, cfg);
        wait_for("all done", 30, || counts(&*r.store, "q").2 == 7);
        // The same one worker took every job after the panic.
        let hist = r.store.history(&bad).unwrap();
        assert_eq!(hist.len(), 2);
        assert_eq!(hist[0].outcome, "retry");
        assert!(
            hist[0]
                .error
                .contains("the handler panicked: the handler broke"),
            "{}",
            hist[0].error
        );
        assert_eq!(hist[1].outcome, "done");
        assert_eq!(runner.shutdown(Duration::from_secs(2)).released, 0);
    });
}

#[test]
fn a_job_of_an_unknown_kind_waits_and_is_not_failed() {
    both(|r| {
        let mut h = Handlers::new();
        h.register("q", "known", |_| Outcome::Done);
        let id = r
            .store
            .enqueue(NewJob::new("q", "stranger", json!({})))
            .unwrap()
            .id;
        let ok = r
            .store
            .enqueue(NewJob::new("q", "known", json!({})))
            .unwrap()
            .id;
        let runner = Runner::start(r.store.clone(), h, quiet("unknown"));
        wait_for("the known job", 20, || {
            r.store.get(&ok).unwrap().unwrap().state == State::Done
        });
        wait_for("the stranger parked", 20, || {
            r.store
                .history(&id)
                .unwrap()
                .iter()
                .any(|h| h.outcome == "blocked")
        });
        runner.shutdown(Duration::from_secs(2));
        let j = r.store.get(&id).unwrap().unwrap();
        assert_eq!((j.state, j.failures), (State::Queued, 0));
        assert!(
            j.run_at_ms > crate::SystemClock.now_ms() + 30_000,
            "parked for a minute"
        );
        let h = r.store.history(&id).unwrap();
        assert!(
            h[0].error.contains("no handler for the kind stranger"),
            "{}",
            h[0].error
        );
    });
}

#[test]
fn the_lease_of_a_long_job_is_renewed_by_the_heartbeat() {
    both(|r| {
        let mut h = Handlers::new();
        h.register("q", "long", |ctx| {
            // Longer than two leases of 3 s; nothing but the heartbeat keeps the job ours.
            std::thread::sleep(Duration::from_millis(6_500));
            assert!(!ctx.lease_lost());
            Outcome::Done
        });
        let id = r
            .store
            .enqueue(NewJob::new("q", "long", json!({})))
            .unwrap()
            .id;
        let mut cfg = quiet("beat");
        cfg.max_concurrent = 1;
        cfg.lease = Duration::from_secs(3);
        let runner = Runner::start(r.store.clone(), h, cfg);
        wait_for("the job to be taken", 10, || runner.running() == 1);
        // A second process that would take the job if the lease ran out.
        let thief_took = Arc::new(AtomicBool::new(false));
        let (s, t) = (r.store.clone(), thief_took.clone());
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let thief = std::thread::spawn(move || {
            while !st.load(Ordering::SeqCst) {
                if !s
                    .claim(&["q"], "thief", Duration::from_secs(2), 1)
                    .unwrap()
                    .is_empty()
                {
                    t.store(true, Ordering::SeqCst);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        wait_for("done", 30, || {
            r.store.get(&id).unwrap().unwrap().state == State::Done
        });
        stop.store(true, Ordering::SeqCst);
        thief.join().unwrap();
        runner.shutdown(Duration::from_secs(2));
        assert!(
            !thief_took.load(Ordering::SeqCst),
            "the lease ran out under the heartbeat"
        );
        assert_eq!(r.store.get(&id).unwrap().unwrap().fence, 1);
    });
}

#[test]
fn shutdown_waits_for_a_running_job_that_ends_in_time() {
    both(|r| {
        let started = Arc::new(AtomicBool::new(false));
        let mut h = Handlers::new();
        let s = started.clone();
        h.register("q", "work", move |_| {
            s.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(600));
            Outcome::Done
        });
        let id = r
            .store
            .enqueue(NewJob::new("q", "work", json!({})))
            .unwrap()
            .id;
        let runner = Runner::start(r.store.clone(), h, quiet("drain"));
        wait_for("start", 10, || started.load(Ordering::SeqCst));
        // A job that arrives after shutdown began is not claimed.
        let report = std::thread::scope(|sc| {
            let t = sc.spawn(|| runner.shutdown(Duration::from_secs(10)));
            std::thread::sleep(Duration::from_millis(100));
            let late = r
                .store
                .enqueue(NewJob::new("q", "work", json!({})))
                .unwrap()
                .id;
            let report = t.join().unwrap();
            assert_eq!(r.store.get(&late).unwrap().unwrap().state, State::Queued);
            report
        });
        assert_eq!((report.finished, report.released, report.left), (1, 0, 0));
        assert_eq!(r.store.get(&id).unwrap().unwrap().state, State::Done);
    });
}

#[test]
fn shutdown_gives_the_lease_back_of_a_job_that_will_not_end() {
    both(|r| {
        let started = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        let mut h = Handlers::new();
        let (s, rel) = (started.clone(), release.clone());
        h.register("q", "stuck", move |ctx| {
            s.store(true, Ordering::SeqCst);
            while !rel.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(20));
            }
            // Its late answer must not reach the store.
            assert!(ctx.stopping());
            Outcome::Done
        });
        let id = r
            .store
            .enqueue(NewJob::new("q", "stuck", json!({})).max_attempts(1))
            .unwrap()
            .id;
        let runner = Runner::start(r.store.clone(), h, quiet("release"));
        wait_for("start", 10, || started.load(Ordering::SeqCst));
        let t0 = Instant::now();
        let report = runner.shutdown(Duration::from_millis(300));
        assert!(t0.elapsed() < Duration::from_secs(5));
        assert_eq!((report.finished, report.released, report.left), (0, 1, 0));
        // The job is back in the queue, due now, with no failure counted.
        let j = r.store.get(&id).unwrap().unwrap();
        assert_eq!((j.state, j.failures), (State::Queued, 0));
        assert!(j.run_at_ms <= crate::SystemClock.now_ms());
        let h = r.store.history(&id).unwrap();
        assert_eq!(h[0].outcome, "blocked");
        assert!(h[0].error.contains("shutting down"), "{}", h[0].error);
        // Another process takes it at once, with a higher fence.
        let next = r
            .store
            .claim(&["q"], "next", Duration::from_secs(30), 1)
            .unwrap();
        assert_eq!((next.len(), next[0].fence), (1, 2));
        // The stuck handler ends later: its answer is dropped, the new holder's job is untouched.
        release.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(300));
        let j = r.store.get(&id).unwrap().unwrap();
        assert_eq!((j.state, j.fence), (State::Running, 2));
    });
}

#[test]
fn the_scheduler_thread_puts_a_job_in_the_queue_for_each_slot() {
    both(|r| {
        r.store
            .create_schedule(NewSchedule::new("tick", "q", "work", "@every 1s"))
            .unwrap();
        let mut h = Handlers::new();
        h.register("q", "work", |_| Outcome::Done);
        let mut cfg = quiet("sched");
        cfg.scheduler = true;
        cfg.schedule_tick = Duration::from_millis(100);
        let runner = Runner::start(r.store.clone(), h, cfg);
        wait_for("three jobs done", 30, || counts(&*r.store, "q").2 >= 3);
        runner.shutdown(Duration::from_secs(2));
        let fires = r.store.fires("tick", 50).unwrap();
        let slots: std::collections::BTreeSet<u64> = fires.iter().map(|f| f.slot_ms).collect();
        assert_eq!(slots.len(), fires.len(), "one fire per slot");
        let (queued, running, done, dead) = counts(&*r.store, "q");
        assert_eq!(
            queued + running + done + dead,
            fires.len() as u64,
            "one job per fire"
        );
    });
}

#[test]
fn the_settings_of_the_environment_are_read_and_a_typo_is_refused() {
    let get = |pairs: &'static [(&'static str, &'static str)]| {
        move |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    };
    let c = Config::from_env_with("x", &get(&[])).unwrap();
    assert_eq!(
        (
            c.max_concurrent,
            c.lease.as_secs(),
            c.drain.as_secs(),
            c.poll.as_millis()
        ),
        (4, 60, 30, 1_000)
    );
    let c = Config::from_env_with(
        "x",
        &get(&[
            ("OBOP_JOBS_MAX_CONCURRENT", "9"),
            ("OBOP_JOBS_DRAIN_SECS", "5"),
            ("OBOP_JOBS_LEASE_SECS", "120"),
            ("OBOP_JOBS_QUEUE_LIMITS", "mail=2, sync=1"),
        ]),
    )
    .unwrap();
    assert_eq!(
        (c.max_concurrent, c.drain.as_secs(), c.lease.as_secs()),
        (9, 5, 120)
    );
    assert_eq!(c.queue_limits.get("mail"), Some(&2));
    assert_eq!(c.queue_limits.get("sync"), Some(&1));
    for (k, v) in [
        ("OBOP_JOBS_MAX_CONCURRENT", "0"),
        ("OBOP_JOBS_MAX_CONCURRENT", "many"),
        ("OBOP_JOBS_MAX_CONCURRENT", "257"),
        ("OBOP_JOBS_LEASE_SECS", "0"),
        ("OBOP_JOBS_DRAIN_SECS", "-1"),
        ("OBOP_JOBS_POLL_MS", "5"),
        ("OBOP_JOBS_QUEUE_LIMITS", "mail"),
        ("OBOP_JOBS_QUEUE_LIMITS", "mail=0"),
        ("OBOP_JOBS_QUEUE_LIMITS", "=3"),
    ] {
        let pairs: &'static [(&'static str, &'static str)] = Box::leak(Box::new([(k, v)]));
        let e = Config::from_env_with("x", &get(pairs)).err();
        assert!(
            e.as_deref().is_some_and(|m| m.contains("OBOP_JOBS_")),
            "{k}={v}: {e:?}"
        );
    }
}

#[test]
fn a_worker_that_stalls_past_its_lease_loses_the_job_and_its_late_answer_is_dropped() {
    both(|r| {
        let mut h = Handlers::new();
        let first = Arc::new(AtomicBool::new(true));
        let ran = Arc::new(AtomicUsize::new(0));
        let (f, n) = (first.clone(), ran.clone());
        h.register("q", "work", move |ctx| {
            n.fetch_add(1, Ordering::SeqCst);
            if f.swap(false, Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2_500));
                assert!(!ctx.lease_lost(), "no heartbeat, so nothing marked it");
            }
            Outcome::Done
        });
        let id = r
            .store
            .enqueue(NewJob::new("q", "work", json!({})))
            .unwrap()
            .id;
        let mut cfg = quiet("stall");
        cfg.max_concurrent = 2;
        cfg.lease = Duration::from_secs(1);
        cfg.heartbeat = false;
        let runner = Runner::start(r.store.clone(), h, cfg);
        wait_for("the second run", 20, || {
            r.store.get(&id).unwrap().unwrap().state == State::Done
        });
        // The stalled worker answers late; the answer is refused and changes nothing.
        std::thread::sleep(Duration::from_millis(2_000));
        runner.shutdown(Duration::from_secs(5));
        let j = r.store.get(&id).unwrap().unwrap();
        assert_eq!((j.state, j.fence), (State::Done, 2));
        let outcomes: Vec<String> = r
            .store
            .history(&id)
            .unwrap()
            .into_iter()
            .map(|x| x.outcome)
            .collect();
        assert_eq!(outcomes, ["lease_expired", "done"]);
        assert_eq!(ran.load(Ordering::SeqCst), 2);
    });
}

/// 1,000 jobs, four workers, handlers that panic, fail, or stall past their lease (the heartbeat is
/// off, so a stalled worker is a dropped claim). Every job must still end done, settled once.
fn drop_trials(r: &Rig, jobs: usize) {
    let mut h = Handlers::new();
    h.register("trial", "work", |ctx| {
        // A fixed choice per job and attempt, so that a run can be repeated.
        let mut x = ctx
            .job()
            .id
            .bytes()
            .fold(ctx.job().attempts as u64 + 1, |a, b| {
                a.wrapping_mul(131).wrapping_add(u64::from(b))
            });
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^= x >> 31;
        match x % 100 {
            0..=2 => {
                // Stalls past the lease: the claim is dropped, another worker takes the job.
                std::thread::sleep(Duration::from_millis(1_300));
                Outcome::Done
            }
            3..=7 => panic!("a trial panic"),
            8..=14 => Outcome::retriable("a trial failure"),
            15..=19 => Outcome::More {
                payload: None,
                after: Duration::from_millis(10),
            },
            _ => Outcome::Done,
        }
    });
    let ids: Vec<String> = (0..jobs)
        .map(|i| {
            r.store
                .enqueue(
                    NewJob::new("trial", "work", json!({"i": i}))
                        .max_attempts(60)
                        .backoff(fast_retry()),
                )
                .unwrap()
                .id
        })
        .collect();
    let mut cfg = quiet("drop");
    cfg.max_concurrent = 4;
    cfg.lease = Duration::from_secs(1);
    cfg.heartbeat = false;
    let runner = Runner::start(r.store.clone(), h, cfg);
    wait_for("every job done", 600, || {
        counts(&*r.store, "trial").2 == jobs as u64
    });
    runner.shutdown(Duration::from_secs(5));
    let (queued, running, done, dead) = counts(&*r.store, "trial");
    assert_eq!((queued, running, done, dead), (0, 0, jobs as u64, 0));
    let (mut expired, mut panics, mut retries) = (0, 0, 0);
    for id in &ids {
        let hist = r.store.history(id).unwrap();
        let settled = hist.iter().filter(|x| x.outcome == "done").count();
        assert_eq!(settled, 1, "job {id} was settled done {settled} times");
        for x in &hist {
            match x.outcome.as_str() {
                "lease_expired" => expired += 1,
                "retry" if x.error.contains("panicked") => panics += 1,
                "retry" => retries += 1,
                _ => {}
            }
        }
    }
    assert!(
        expired > 0 && panics > 0 && retries > 0,
        "{expired} {panics} {retries}"
    );
    eprintln!(
        "{jobs} jobs: {expired} dropped claims, {panics} panics, {retries} failures, all done once"
    );
}

#[test]
fn a_thousand_jobs_with_dropped_claims_panics_and_failures_all_end_done_once() {
    drop_trials(&sqlite(), 1_000);
    if let Some(r) = postgres() {
        drop_trials(&r, 1_000);
    }
}

/// Four workers and 10,000 jobs through the runner; `OBOP_JOBS_NIGHT=100000` runs the the size of the plan's nightly run (no workflow runs it).
#[test]
fn four_workers_run_ten_thousand_jobs_through_the_runner() {
    let n: usize = std::env::var("OBOP_JOBS_NIGHT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000);
    let Some(r) = postgres() else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run the throughput test");
        return;
    };
    let ran = Arc::new(AtomicUsize::new(0));
    let mut h = Handlers::new();
    let c = ran.clone();
    h.register("bulk", "work", move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        Outcome::Done
    });
    for chunk in 0..(n / 1_000).max(1) {
        for i in 0..1_000.min(n) {
            r.store
                .enqueue(NewJob::new("bulk", "work", json!({"c": chunk, "i": i})))
                .unwrap();
        }
    }
    let total = (n / 1_000).max(1) * 1_000.min(n);
    let mut cfg = quiet("bulk");
    cfg.max_concurrent = 4;
    cfg.lease = Duration::from_secs(30);
    let t0 = Instant::now();
    let runner = Runner::start(r.store.clone(), h, cfg);
    wait_for("all done", 3_000, || {
        counts(&*r.store, "bulk").2 == total as u64
    });
    runner.shutdown(Duration::from_secs(5));
    assert_eq!(ran.load(Ordering::SeqCst), total, "each job ran once");
    eprintln!("{total} jobs in {:?} with four workers", t0.elapsed());
}

/// A store that answers like the real one but takes a while after it has recorded a `More`, to
/// make the gap between the settle and the end of a run as wide as a slow network would.
struct SlowSettle {
    inner: Arc<dyn JobStore>,
    /// When set, a claim that took something raises the flag and answers only after the pause.
    slow_claim: Option<(Arc<AtomicBool>, Duration)>,
}

impl JobStore for SlowSettle {
    fn enqueue(&self, job: NewJob) -> Result<crate::Enqueued, JobError> {
        self.inner.enqueue(job)
    }
    fn claim(
        &self,
        queues: &[&str],
        owner: &str,
        lease: Duration,
        limit: usize,
    ) -> Result<Vec<Claim>, JobError> {
        let got = self.inner.claim(queues, owner, lease, limit);
        if let Some((taken, pause)) = &self.slow_claim
            && got.as_ref().is_ok_and(|v| !v.is_empty())
        {
            taken.store(true, Ordering::SeqCst);
            std::thread::sleep(*pause);
        }
        got
    }
    fn extend(&self, claim: &Claim, lease: Duration) -> Result<crate::Ms, JobError> {
        self.inner.extend(claim, lease)
    }
    fn complete(&self, claim: &Claim, outcome: Outcome) -> Result<crate::Settled, JobError> {
        let more = matches!(outcome, Outcome::More { .. });
        let r = self.inner.complete(claim, outcome);
        if more {
            std::thread::sleep(Duration::from_millis(400));
        }
        r
    }
    fn get(&self, id: &str) -> Result<Option<Job>, JobError> {
        self.inner.get(id)
    }
    fn history(&self, id: &str) -> Result<Vec<crate::Run>, JobError> {
        self.inner.history(id)
    }
    fn dead(&self, queue: Option<&str>, limit: usize) -> Result<Vec<Job>, JobError> {
        self.inner.dead(queue, limit)
    }
    fn last_done(&self, queue: &str, kind: &str) -> Result<Option<Job>, JobError> {
        self.inner.last_done(queue, kind)
    }
    fn jobs(
        &self,
        state: Option<State>,
        queue: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Job>, JobError> {
        self.inner.jobs(state, queue, limit)
    }
    fn revive(&self, id: &str) -> Result<(), JobError> {
        self.inner.revive(id)
    }
    fn pause(&self, queue: &str, by: &str, reason: &str) -> Result<(), JobError> {
        self.inner.pause(queue, by, reason)
    }
    fn resume(&self, queue: &str) -> Result<(), JobError> {
        self.inner.resume(queue)
    }
    fn stats(&self) -> Result<Vec<crate::QueueStats>, JobError> {
        self.inner.stats()
    }
    fn create_schedule(&self, s: NewSchedule) -> Result<crate::Schedule, JobError> {
        self.inner.create_schedule(s)
    }
    fn declare_schedule(&self, s: NewSchedule) -> Result<crate::Schedule, JobError> {
        self.inner.declare_schedule(s)
    }
    fn schedule(&self, id: &str) -> Result<Option<crate::Schedule>, JobError> {
        self.inner.schedule(id)
    }
    fn schedules(&self) -> Result<Vec<crate::Schedule>, JobError> {
        self.inner.schedules()
    }
    fn pause_schedule(&self, id: &str, by: &str, reason: &str) -> Result<(), JobError> {
        self.inner.pause_schedule(id, by, reason)
    }
    fn resume_schedule(&self, id: &str) -> Result<(), JobError> {
        self.inner.resume_schedule(id)
    }
    fn delete_schedule(&self, id: &str) -> Result<(), JobError> {
        self.inner.delete_schedule(id)
    }
    fn fire_due(&self, limit: usize) -> Result<Vec<crate::Fire>, JobError> {
        self.inner.fire_due(limit)
    }
    fn fires(&self, id: &str, limit: usize) -> Result<Vec<crate::Fire>, JobError> {
        self.inner.fires(id, limit)
    }
}

#[test]
fn a_job_claimed_again_before_its_first_run_has_left_the_table_keeps_its_slot_and_count() {
    let r = sqlite();
    let store: Arc<dyn JobStore> = Arc::new(SlowSettle {
        inner: r.store.clone(),
        slow_claim: None,
    });
    let first = Arc::new(AtomicBool::new(true));
    let mut h = Handlers::new();
    h.register("q", "again", move |_| {
        if first.swap(false, Ordering::SeqCst) {
            // Due at once: the other worker takes it while this run is still leaving.
            Outcome::More {
                payload: None,
                after: Duration::ZERO,
            }
        } else {
            std::thread::sleep(Duration::from_millis(1_500));
            Outcome::Done
        }
    });
    let id = store
        .enqueue(NewJob::new("q", "again", json!({})))
        .unwrap()
        .id;
    let mut cfg = quiet("race");
    cfg.max_concurrent = 2;
    cfg.queue_limits.insert("q".into(), 2);
    cfg.lease = Duration::from_secs(5);
    let runner = Runner::start(store.clone(), h, cfg);
    // The second run (fence 2) is under way while the first is still being settled and ended;
    // once the first has ended the table must still hold the second.
    wait_for("the second run to start", 10, || {
        store.get(&id).unwrap().unwrap().fence == 2
    });
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(
        store.get(&id).unwrap().unwrap().state,
        State::Running,
        "the second run is still going"
    );
    assert_eq!(runner.running(), 1, "the second run left the table early");
    assert_eq!(runner.running_by_queue().get("q"), Some(&1));
    wait_for("done", 10, || {
        store.get(&id).unwrap().unwrap().state == State::Done
    });
    wait_for("the table to empty", 5, || runner.running() == 0);
    assert!(
        runner.running_by_queue().is_empty(),
        "the per-queue count leaked: {:?}",
        runner.running_by_queue()
    );
    runner.shutdown(Duration::from_secs(2));
}

#[test]
fn a_claim_in_flight_when_the_stop_begins_is_given_back_and_not_run() {
    both(|r| {
        // With a drain time, and with none.
        for (queue, drain) in [("late", Duration::from_secs(10)), ("late0", Duration::ZERO)] {
            let ran = Arc::new(AtomicBool::new(false));
            let flag = ran.clone();
            let mut h = Handlers::new();
            h.register(queue, "work", move |_| {
                flag.store(true, Ordering::SeqCst);
                Outcome::Done
            });
            let id = r
                .store
                .enqueue(NewJob::new(queue, "work", json!({})))
                .unwrap()
                .id;
            let taken = Arc::new(AtomicBool::new(false));
            let store = Arc::new(SlowSettle {
                inner: r.store.clone(),
                slow_claim: Some((taken.clone(), Duration::from_millis(500))),
            });
            let mut cfg = quiet(queue);
            cfg.max_concurrent = 1;
            cfg.lease = Duration::from_secs(30);
            let runner = Runner::start(store, h, cfg);
            wait_for("the claim", 10, || taken.load(Ordering::SeqCst));
            let report = runner.shutdown(drain);
            assert_eq!(
                (report.finished, report.released, report.left),
                (0, 1, 0),
                "{queue}"
            );
            assert!(!ran.load(Ordering::SeqCst), "{queue}: the handler ran");
            // Already due again when shutdown returns, and no failure counted.
            let job = r.store.get(&id).unwrap().unwrap();
            assert_eq!((job.state, job.failures), (State::Queued, 0), "{queue}");
            assert_eq!(runner.running(), 0);
        }
    });
}
