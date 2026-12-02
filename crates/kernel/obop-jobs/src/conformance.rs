//! The tests both stores must pass: one body each, run against SQLite and against PostgreSQL by
//! `sqlite_tests.rs` and `pg_tests.rs` (a PostgreSQL run needs `OBOP_TEST_POSTGRES_URL`).

use crate::{Claim, JobError, JobStore, ManualClock, NewJob, Options, Outcome, Settled, State};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(crate) const START: u64 = 1_700_000_000_000;
const LEASE: Duration = Duration::from_secs(30);

/// A backing store that opens as many stores on it as a test wants, all on one clock.
pub(crate) struct Rig {
    pub clock: Arc<ManualClock>,
    opener: Box<dyn Fn(Options) -> Arc<dyn JobStore> + Send + Sync>,
    /// How many jobs the concurrency test makes.
    pub bulk: usize,
    /// Keeps the scratch database or file alive.
    pub _keep: Box<dyn std::any::Any + Send + Sync>,
}

impl Rig {
    pub fn new(
        opener: impl Fn(Options) -> Arc<dyn JobStore> + Send + Sync + 'static,
        bulk: usize,
        keep: impl std::any::Any + Send + Sync + 'static,
    ) -> Rig {
        Rig {
            clock: Arc::new(ManualClock::new(START)),
            opener: Box::new(opener),
            bulk,
            _keep: Box::new(keep),
        }
    }

    /// A new store on the same data, with the rig's clock and no jitter.
    pub fn store(&self) -> Arc<dyn JobStore> {
        (self.opener)(
            Options::default()
                .with_clock(self.clock.clone())
                .with_jitter(Arc::new(|| 0)),
        )
    }

    pub fn now(&self) -> u64 {
        use crate::Clock;
        self.clock.now_ms()
    }

    pub fn advance(&self, secs: u64) {
        self.clock.advance_ms(secs * 1_000);
    }
}

fn job(queue: &str) -> NewJob {
    NewJob::new(queue, "work", json!({"n": 1}))
}

fn take_one(s: &dyn JobStore, owner: &str) -> Claim {
    let mut got = s.claim(&[], owner, LEASE, 1).expect("claim");
    assert_eq!(got.len(), 1, "expected one due job for {owner}");
    got.remove(0)
}

fn none_due(s: &dyn JobStore, owner: &str) {
    let got = s.claim(&[], owner, LEASE, 10).expect("claim");
    assert!(got.is_empty(), "no job should be due for {owner}: {got:?}");
}

pub(crate) fn same_key(r: &Rig) {
    let s = r.store();
    let a = s.enqueue(job("q").key("k1")).unwrap();
    assert!(a.created);
    let b = s
        .enqueue(NewJob::new("q", "other", json!({"n": 2})).key("k1"))
        .unwrap();
    assert!(!b.created);
    assert_eq!(a.id, b.id);
    // The first job is untouched by the second request.
    let j = s.get(&a.id).unwrap().unwrap();
    assert_eq!((j.kind.as_str(), j.payload), ("work", json!({"n": 1})));
    assert_eq!(s.stats().unwrap()[0].queued, 1);
    // The key also holds for a finished job.
    let c = take_one(&*s, "w");
    s.complete(&c, Outcome::Done).unwrap();
    let again = s.enqueue(job("q").key("k1")).unwrap();
    assert!(!again.created && again.id == a.id);
    // And for a dead one.
    let d = s.enqueue(job("q").key("k2")).unwrap();
    let c = take_one(&*s, "w");
    s.complete(&c, Outcome::permanent("no")).unwrap();
    assert_eq!(s.get(&d.id).unwrap().unwrap().state, State::Dead);
    let again = s.enqueue(job("q").key("k2")).unwrap();
    assert!(!again.created && again.id == d.id);
}

pub(crate) fn key_per_queue(r: &Rig) {
    let s = r.store();
    let a = s.enqueue(job("one").key("k")).unwrap();
    let b = s.enqueue(job("two").key("k")).unwrap();
    assert!(a.created && b.created);
    assert_ne!(a.id, b.id);
    // No key: always a new job.
    let c = s.enqueue(job("one")).unwrap();
    let d = s.enqueue(job("one")).unwrap();
    assert!(c.created && d.created && c.id != d.id);
}

pub(crate) fn racing_enqueues(r: &Rig) {
    let created = Arc::new(Mutex::new(Vec::new()));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let s = r.store();
        let created = created.clone();
        handles.push(std::thread::spawn(move || {
            for round in 0..5 {
                let e = s.enqueue(job("q").key(&format!("race-{round}"))).unwrap();
                created.lock().unwrap().push((round, e.id, e.created));
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    let all = created.lock().unwrap();
    for round in 0..5 {
        let mine: Vec<_> = all.iter().filter(|(r, _, _)| *r == round).collect();
        assert_eq!(mine.len(), 8);
        assert_eq!(
            mine.iter().filter(|(_, _, c)| *c).count(),
            1,
            "round {round}"
        );
        assert!(
            mine.iter().all(|(_, id, _)| *id == mine[0].1),
            "round {round}"
        );
    }
    assert_eq!(r.store().stats().unwrap()[0].queued, 5);
}

pub(crate) fn four_claimers(r: &Rig) {
    let n = r.bulk;
    let s = r.store();
    for i in 0..n {
        s.enqueue(NewJob::new("bulk", "work", json!({"i": i})))
            .unwrap();
    }
    let ran: Arc<Mutex<HashMap<String, u32>>> = Arc::new(Mutex::new(HashMap::new()));
    let mut handles = Vec::new();
    for w in 0..4 {
        let store = r.store();
        let ran = ran.clone();
        handles.push(std::thread::spawn(move || {
            let owner = format!("worker-{w}");
            let mut mine = 0u32;
            loop {
                let got = store
                    .claim(&["bulk"], &owner, Duration::from_secs(600), 50)
                    .expect("claim");
                if got.is_empty() {
                    break;
                }
                for c in got {
                    // The work: counted by job id, so a job that two workers take shows as 2.
                    *ran.lock().unwrap().entry(c.job.id.clone()).or_insert(0) += 1;
                    store.complete(&c, Outcome::Done).expect("complete");
                    mine += 1;
                }
            }
            mine
        }));
    }
    let per_worker: Vec<u32> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let ran = ran.lock().unwrap();
    assert_eq!(ran.len(), n, "every job ran");
    assert!(ran.values().all(|c| *c == 1), "no job ran twice");
    assert_eq!(per_worker.iter().sum::<u32>() as usize, n);
    let st = &s.stats().unwrap()[0];
    assert_eq!(
        (st.queued, st.running, st.done, st.dead),
        (0, 0, n as u64, 0)
    );
}

pub(crate) fn expired_lease(r: &Rig) {
    let s = r.store();
    let id = s.enqueue(job("q")).unwrap().id;
    let a = take_one(&*s, "a");
    assert_eq!((a.fence, a.job.attempts), (1, 1));
    // Inside the lease nobody else gets it.
    none_due(&*s, "b");
    r.advance(29);
    none_due(&*s, "b");
    r.advance(2);
    let b = take_one(&*s, "b");
    assert_eq!(b.job.id, id);
    assert_eq!((b.fence, b.job.attempts, b.job.failures), (2, 2, 1));
    assert_eq!(b.job.lease_owner, "b");
    let h = s.history(&id).unwrap();
    assert_eq!(h.len(), 2);
    assert_eq!(h[0].outcome, "lease_expired");
    assert!(h[0].error.contains("ran out"));
    assert_eq!((h[1].outcome.as_str(), h[1].fence), ("running", 2));
    assert_eq!(s.complete(&b, Outcome::Done).unwrap(), Settled::Done);
}

pub(crate) fn lease_runs_out_every_time(r: &Rig) {
    let s = r.store();
    let id = s.enqueue(job("q").max_attempts(2)).unwrap().id;
    take_one(&*s, "a");
    r.advance(31);
    let second = take_one(&*s, "b");
    assert_eq!(second.job.failures, 1);
    r.advance(31);
    // The second attempt also ran out and was the last: dead, not run a third time.
    none_due(&*s, "c");
    let j = s.get(&id).unwrap().unwrap();
    assert_eq!(j.state, State::Dead);
    assert!(
        j.dead_reason
            .starts_with("retries exhausted after 2 attempts"),
        "{}",
        j.dead_reason
    );
    let h = s.history(&id).unwrap();
    assert_eq!(
        h.iter().map(|x| x.outcome.as_str()).collect::<Vec<_>>(),
        ["lease_expired", "lease_expired"]
    );
    assert_eq!(s.dead(Some("q"), 10).unwrap().len(), 1);
}

pub(crate) fn old_holder_cannot_complete(r: &Rig) {
    let s = r.store();
    let id = s.enqueue(job("q")).unwrap().id;
    let a = take_one(&*s, "a");
    r.advance(31);
    let b = take_one(&*s, "b");
    // The old holder wakes up and tries every kind of settlement.
    for outcome in [
        Outcome::Done,
        Outcome::retriable("late"),
        Outcome::permanent("late"),
        Outcome::More {
            payload: Some(json!({"cursor": 99})),
            after: Duration::from_secs(0),
        },
    ] {
        assert_eq!(s.complete(&a, outcome), Err(JobError::LeaseLost));
    }
    // Nothing of it reached the job.
    let j = s.get(&id).unwrap().unwrap();
    assert_eq!(
        (j.state, j.fence, j.payload),
        (State::Running, 2, json!({"n": 1}))
    );
    assert_eq!(j.lease_owner, "b");
    assert_eq!(s.complete(&b, Outcome::Done).unwrap(), Settled::Done);
    let h = s.history(&id).unwrap();
    assert_eq!(h[0].outcome, "lease_expired");
    assert_eq!(h[1].outcome, "done");
}

pub(crate) fn old_holder_cannot_extend(r: &Rig) {
    let s = r.store();
    s.enqueue(job("q")).unwrap();
    let a = take_one(&*s, "a");
    r.advance(31);
    let b = take_one(&*s, "b");
    assert_eq!(s.extend(&a, LEASE), Err(JobError::LeaseLost));
    let until = s.extend(&b, Duration::from_secs(120)).unwrap();
    assert_eq!(until, r.now() + 120_000);
    // The extension holds: still not due to anyone after the first lease would have run out.
    r.advance(100);
    none_due(&*s, "c");
}

pub(crate) fn late_holder_may_complete(r: &Rig) {
    let s = r.store();
    s.enqueue(job("q")).unwrap();
    let a = take_one(&*s, "a");
    // Nobody took the job after the lease ran out, so the fence is still the holder's.
    r.advance(1_000);
    assert_eq!(s.complete(&a, Outcome::Done).unwrap(), Settled::Done);
}

pub(crate) fn settled_is_settled(r: &Rig) {
    let s = r.store();
    s.enqueue(job("q")).unwrap();
    let a = take_one(&*s, "a");
    s.complete(&a, Outcome::Done).unwrap();
    assert_eq!(s.complete(&a, Outcome::Done), Err(JobError::LeaseLost));
    assert_eq!(s.extend(&a, LEASE), Err(JobError::LeaseLost));
    s.enqueue(job("q")).unwrap();
    let b = take_one(&*s, "b");
    s.complete(&b, Outcome::retriable("x")).unwrap();
    assert_eq!(s.complete(&b, Outcome::Done), Err(JobError::LeaseLost));
    let ghost = Claim {
        job: b.job.clone(),
        fence: b.fence,
        owner: "b".into(),
        lease_until_ms: 0,
    };
    let unknown = Claim {
        job: crate::Job {
            id: "no-such-job".into(),
            ..ghost.job.clone()
        },
        ..ghost
    };
    assert_eq!(s.complete(&unknown, Outcome::Done), Err(JobError::NotFound));
}

pub(crate) fn retry_after_backoff(r: &Rig) {
    let s = r.store();
    let id = s.enqueue(job("q")).unwrap().id;
    let t0 = r.now();
    let a = take_one(&*s, "a");
    assert_eq!(
        s.complete(&a, Outcome::retriable("HTTP 503")).unwrap(),
        Settled::Requeued {
            run_at_ms: t0 + 5_000
        }
    );
    let j = s.get(&id).unwrap().unwrap();
    assert_eq!(
        (j.state, j.failures, j.last_error.as_str()),
        (State::Queued, 1, "HTTP 503")
    );
    none_due(&*s, "b");
    r.advance(4);
    none_due(&*s, "b");
    r.advance(1);
    let b = take_one(&*s, "b");
    assert_eq!((b.job.attempts, b.job.failures), (2, 1));
    // The second failure waits four times as long.
    let t1 = r.now();
    assert_eq!(
        s.complete(&b, Outcome::retriable("HTTP 503")).unwrap(),
        Settled::Requeued {
            run_at_ms: t1 + 20_000
        }
    );
    let h = s.history(&id).unwrap();
    assert_eq!(h[0].outcome, "retry");
    assert_eq!(h[0].next_run_ms, t0 + 5_000);
    assert_eq!(h[0].error, "HTTP 503");
}

pub(crate) fn retry_after_header(r: &Rig) {
    let s = r.store();
    s.enqueue(job("q")).unwrap();
    let t0 = r.now();
    let a = take_one(&*s, "a");
    let wait = Outcome::retriable("429").retry_after(Duration::from_secs(600));
    assert_eq!(
        s.complete(&a, wait).unwrap(),
        Settled::Requeued {
            run_at_ms: t0 + 600_000
        }
    );
    r.advance(599);
    none_due(&*s, "b");
    r.advance(1);
    let b = take_one(&*s, "b");
    let absurd = Outcome::retriable("429").retry_after(Duration::from_secs(10_000_000_000));
    let t1 = r.now();
    assert_eq!(
        s.complete(&b, absurd).unwrap(),
        Settled::Requeued {
            run_at_ms: t1 + 24 * 3_600_000
        }
    );
}

pub(crate) fn dead_letter_after_retries(r: &Rig) {
    let s = r.store();
    let id = s.enqueue(job("q").max_attempts(3)).unwrap().id;
    let mut last = None;
    for round in 1..=3 {
        r.advance(10_000);
        let c = take_one(&*s, "a");
        assert_eq!(c.job.attempts, round);
        last = Some(
            s.complete(&c, Outcome::retriable(&format!("boom {round}")))
                .unwrap(),
        );
    }
    assert_eq!(
        last.unwrap(),
        Settled::Dead {
            reason: "retries exhausted after 3 attempts: boom 3".into()
        }
    );
    let j = s.get(&id).unwrap().unwrap();
    assert_eq!((j.state, j.failures), (State::Dead, 3));
    assert_eq!(j.dead_reason, "retries exhausted after 3 attempts: boom 3");
    assert!(j.finished_ms > 0);
    r.advance(10_000_000);
    none_due(&*s, "a");
    let st = &s.stats().unwrap()[0];
    assert_eq!((st.dead, st.queued, st.running), (1, 0, 0));
    let h = s.history(&id).unwrap();
    assert_eq!(
        h.iter().map(|x| x.outcome.as_str()).collect::<Vec<_>>(),
        ["retry", "retry", "dead"]
    );
    assert_eq!(h[2].error, "retries exhausted after 3 attempts: boom 3");
}

pub(crate) fn permanent_is_dead_at_once(r: &Rig) {
    let s = r.store();
    let id = s.enqueue(job("q").max_attempts(50)).unwrap().id;
    let a = take_one(&*s, "a");
    let done = s
        .complete(&a, Outcome::permanent("no such office"))
        .unwrap();
    assert_eq!(
        done,
        Settled::Dead {
            reason: "permanent failure: no such office".into()
        }
    );
    let j = s.get(&id).unwrap().unwrap();
    assert_eq!((j.state, j.attempts), (State::Dead, 1));
    r.advance(100_000_000);
    none_due(&*s, "a");
}

pub(crate) fn more_and_blocked(r: &Rig) {
    let s = r.store();
    let id = s
        .enqueue(NewJob::new("q", "chunk", json!({"cursor": 0})))
        .unwrap()
        .id;
    let a = take_one(&*s, "a");
    s.complete(&a, Outcome::retriable("flaky")).unwrap();
    r.advance(10);
    let b = take_one(&*s, "a");
    assert_eq!(b.job.failures, 1);
    // Progress: the next cursor is stored and the failures start again.
    let t = r.now();
    assert_eq!(
        s.complete(
            &b,
            Outcome::More {
                payload: Some(json!({"cursor": 50})),
                after: Duration::from_secs(2)
            }
        )
        .unwrap(),
        Settled::Requeued {
            run_at_ms: t + 2_000
        }
    );
    let j = s.get(&id).unwrap().unwrap();
    assert_eq!((j.failures, j.payload), (0, json!({"cursor": 50})));
    none_due(&*s, "a");
    r.advance(2);
    let c = take_one(&*s, "a");
    assert_eq!(c.job.payload, json!({"cursor": 50}));
    // Blocked: parked until the given time, no failure counted, the reason in the history.
    let until = r.now() + 3_600_000;
    s.complete(
        &c,
        Outcome::Blocked {
            until_ms: until,
            reason: "gate closed".into(),
        },
    )
    .unwrap();
    assert_eq!(s.get(&id).unwrap().unwrap().failures, 0);
    r.advance(3_599);
    none_due(&*s, "a");
    r.advance(1);
    let d = take_one(&*s, "a");
    assert_eq!(d.job.attempts, 4);
    let h = s.history(&id).unwrap();
    assert_eq!(
        h.iter().map(|x| x.outcome.as_str()).collect::<Vec<_>>(),
        ["retry", "more", "blocked", "running"]
    );
    assert_eq!(h[2].error, "gate closed");
    assert_eq!(h[2].next_run_ms, until);
}

pub(crate) fn history_is_complete(r: &Rig) {
    let s = r.store();
    let id = s.enqueue(job("q")).unwrap().id;
    let t0 = r.now();
    let a = take_one(&*s, "alpha");
    r.advance(5);
    s.complete(&a, Outcome::retriable("e1")).unwrap();
    r.advance(10);
    let b = take_one(&*s, "beta");
    r.advance(3);
    s.complete(&b, Outcome::Done).unwrap();
    let h = s.history(&id).unwrap();
    assert_eq!(h.len(), 2);
    assert_eq!(
        (h[0].attempt, h[0].fence, h[0].owner.as_str()),
        (1, 1, "alpha")
    );
    assert_eq!((h[0].started_ms, h[0].ended_ms), (t0, t0 + 5_000));
    assert_eq!(
        (h[1].attempt, h[1].fence, h[1].owner.as_str()),
        (2, 2, "beta")
    );
    assert_eq!(h[1].outcome, "done");
    assert_eq!(h[1].ended_ms, t0 + 18_000);
    assert!(s.history("unknown").unwrap().is_empty());
}

pub(crate) fn pause_and_resume(r: &Rig) {
    let s = r.store();
    let a = s.enqueue(job("one")).unwrap().id;
    let b = s.enqueue(job("two")).unwrap().id;
    s.pause("one", "an operator", "provider is down").unwrap();
    // A paused queue gives nothing, whether asked for by name or with all queues.
    assert!(s.claim(&["one"], "w", LEASE, 10).unwrap().is_empty());
    let got = s.claim(&[], "w", LEASE, 10).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].job.id, b);
    // It still takes jobs.
    s.enqueue(job("one")).unwrap();
    let st = s.stats().unwrap();
    let one = st.iter().find(|q| q.queue == "one").unwrap();
    assert!(one.paused);
    assert_eq!(one.pause_reason, "provider is down");
    assert_eq!(one.queued, 2);
    // A queue can be paused before any job names it.
    s.pause("empty", "x", "y").unwrap();
    assert!(
        s.stats()
            .unwrap()
            .iter()
            .any(|q| q.queue == "empty" && q.paused)
    );
    s.resume("one").unwrap();
    let got = s.claim(&["one"], "w", LEASE, 10).unwrap();
    assert_eq!(got.len(), 2);
    assert!(got.iter().any(|c| c.job.id == a));
    let one = s
        .stats()
        .unwrap()
        .into_iter()
        .find(|q| q.queue == "one")
        .unwrap();
    assert!(!one.paused && one.pause_reason.is_empty());
    s.resume("never-seen").unwrap();
}

pub(crate) fn revive_dead(r: &Rig) {
    let s = r.store();
    let id = s.enqueue(job("q").max_attempts(2)).unwrap().id;
    let a = take_one(&*s, "a");
    s.complete(&a, Outcome::permanent("bad input")).unwrap();
    assert_eq!(s.dead(None, 10).unwrap().len(), 1);
    s.revive(&id).unwrap();
    let j = s.get(&id).unwrap().unwrap();
    assert_eq!((j.state, j.failures, j.attempts), (State::Queued, 0, 1));
    assert!(j.dead_reason.is_empty());
    assert!(s.dead(None, 10).unwrap().is_empty());
    let b = take_one(&*s, "b");
    assert_eq!((b.job.attempts, b.fence), (2, 2));
    s.complete(&b, Outcome::Done).unwrap();
    // The history keeps the old attempt.
    let h = s.history(&id).unwrap();
    assert_eq!(
        (h[0].outcome.as_str(), h[1].outcome.as_str()),
        ("dead", "done")
    );
    assert!(matches!(s.revive(&id), Err(JobError::Invalid(_))));
    assert_eq!(s.revive("nope"), Err(JobError::NotFound));
}

pub(crate) fn listing_by_state_and_queue(r: &Rig) {
    let s = r.store();
    let a = s.enqueue(job("one")).unwrap().id;
    let b = s.enqueue(job("one").max_attempts(2)).unwrap().id;
    let c = s.enqueue(job("two")).unwrap().id;
    let ids = |v: Vec<crate::Job>| {
        let mut ids: Vec<String> = v.into_iter().map(|j| j.id).collect();
        ids.sort();
        ids
    };
    let mut all = vec![a.clone(), b.clone(), c.clone()];
    all.sort();
    assert_eq!(ids(s.jobs(None, None, 10).unwrap()), all);
    let mut one = vec![a.clone(), b.clone()];
    one.sort();
    assert_eq!(ids(s.jobs(None, Some("one"), 10).unwrap()), one);
    assert_eq!(
        ids(s.jobs(Some(State::Queued), Some("two"), 10).unwrap()),
        std::slice::from_ref(&c)
    );
    // One job runs, one is dead, one is done.
    let taken = s.claim(&["one"], "w", LEASE, 2).unwrap();
    assert_eq!(taken.len(), 2);
    let first = taken.iter().find(|t| t.job.id == a).unwrap();
    let second = taken.iter().find(|t| t.job.id == b).unwrap();
    s.complete(second, Outcome::permanent("no")).unwrap();
    assert_eq!(
        ids(s.jobs(Some(State::Running), None, 10).unwrap()),
        std::slice::from_ref(&a)
    );
    assert_eq!(
        ids(s.jobs(Some(State::Dead), None, 10).unwrap()),
        std::slice::from_ref(&b)
    );
    s.complete(first, Outcome::Done).unwrap();
    assert_eq!(
        ids(s.jobs(Some(State::Done), None, 10).unwrap()),
        std::slice::from_ref(&a)
    );
    assert!(s.jobs(Some(State::Running), None, 10).unwrap().is_empty());
    // The most recently changed first, and a limit.
    r.advance(5);
    s.revive(&b).unwrap();
    let recent = s.jobs(None, None, 1).unwrap();
    assert_eq!(recent[0].id, b);
    assert!(matches!(s.jobs(None, None, 0), Err(JobError::Invalid(_))));
    assert!(matches!(
        s.jobs(None, Some("Bad Name"), 5),
        Err(JobError::Invalid(_))
    ));
}

pub(crate) fn order_limit_and_filter(r: &Rig) {
    let s = r.store();
    let t = r.now();
    let late = s.enqueue(job("q").run_at(t - 1_000)).unwrap().id;
    let early = s.enqueue(job("q").run_at(t - 5_000)).unwrap().id;
    let urgent = s.enqueue(job("q").priority(10)).unwrap().id;
    let other = s.enqueue(job("other")).unwrap().id;
    let future = s.enqueue(job("q").run_at(t + 60_000)).unwrap().id;
    let got = s.claim(&["q"], "w", Duration::from_secs(3600), 2).unwrap();
    let ids: Vec<&str> = got.iter().map(|c| c.job.id.as_str()).collect();
    assert_eq!(
        ids,
        [urgent.as_str(), early.as_str()],
        "priority first, then the older"
    );
    let got = s.claim(&["q"], "w", Duration::from_secs(3600), 10).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].job.id, late);
    // The queue filter kept `other` out and the future job is not due.
    let got = s.claim(&[], "w", Duration::from_secs(3600), 10).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].job.id, other);
    r.advance(61);
    let got = s.claim(&[], "w", Duration::from_secs(3600), 10).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].job.id, future);
    let st = s.stats().unwrap();
    assert_eq!(
        st.iter().map(|q| q.queue.as_str()).collect::<Vec<_>>(),
        ["other", "q"]
    );
}

pub(crate) fn bad_requests(r: &Rig) {
    let s = r.store();
    for bad in [
        NewJob::new("Bad Queue", "k", json!({})),
        NewJob::new("q", "", json!({})),
        NewJob::new("q", "k", json!({"x": "a\u{0}b"})),
        NewJob::new("q", "k", json!({})).key(""),
        NewJob::new("q", "k", json!({})).max_attempts(0),
        NewJob::new("q", "k", json!("x".repeat(300_000))),
    ] {
        assert!(matches!(s.enqueue(bad), Err(JobError::Invalid(_))));
    }
    assert!(
        s.stats().unwrap().is_empty(),
        "a refused request leaves nothing"
    );
    assert!(matches!(
        s.claim(&[], "", LEASE, 1),
        Err(JobError::Invalid(_))
    ));
    assert!(matches!(
        s.claim(&[], "w", Duration::from_millis(5), 1),
        Err(JobError::Invalid(_))
    ));
    assert!(matches!(
        s.claim(&[], "w", LEASE, 0),
        Err(JobError::Invalid(_))
    ));
    assert!(matches!(
        s.claim(&["a'b"], "w", LEASE, 1),
        Err(JobError::Invalid(_))
    ));
    assert!(matches!(
        s.pause("Bad", "x", "y"),
        Err(JobError::Invalid(_))
    ));
    // A reason with a NUL and a very long one are stored cleaned.
    s.pause("q", "x\u{0}y", &"é".repeat(5_000)).unwrap();
    let q = &s.stats().unwrap()[0];
    assert_eq!(q.pause_reason.chars().count(), 1_000);
}

/// The payload of `More` obeys the limits of a new job: a NUL or too many bytes is refused before
/// anything is written, the job stays with its holder, and the holder can settle again.
pub(crate) fn more_payload_is_checked(r: &Rig) {
    let s = r.store();
    let id = s.enqueue(job("q")).unwrap().id;
    let c = take_one(&*s, "a");
    let more = |p| Outcome::More {
        payload: Some(p),
        after: Duration::from_secs(0),
    };
    for bad in [
        json!({"cursor": "a\u{0}b"}),
        json!({"k\u{0}": 1}),
        json!("x".repeat(300_000)),
    ] {
        assert!(matches!(
            s.complete(&c, more(bad)),
            Err(JobError::Invalid(_))
        ));
    }
    // Nothing changed: still running, same payload, same fence, no failure counted.
    let j = s.get(&id).unwrap().unwrap();
    assert_eq!(
        (j.state, j.fence, j.failures, j.payload),
        (State::Running, 1, 0, json!({"n": 1}))
    );
    // The holder settles with a good payload and the next claim reads it.
    s.complete(&c, more(json!({"cursor": 7}))).unwrap();
    let again = take_one(&*s, "a");
    assert_eq!(again.job.payload, json!({"cursor": 7}));
}

/// 300 jobs, workers that drop their claim at random and sometimes wake up late: every job ends
/// `done` once, and the history says exactly what happened.
pub(crate) fn drop_trials(r: &Rig) {
    let store = r.store();
    let n = 300;
    let mut ids = Vec::new();
    for i in 0..n {
        ids.push(
            store
                .enqueue(NewJob::new("trial", "work", json!({"i": i})).max_attempts(100))
                .unwrap()
                .id,
        );
    }
    // A small deterministic generator, so a failure repeats.
    let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % 100
    };
    let mut ghosts: Vec<Claim> = Vec::new();
    let (mut dropped, mut late_ok, mut late_refused) = (0u32, 0u32, 0u32);
    for _round in 0..400 {
        let st = &store.stats().unwrap()[0];
        if st.done == n as u64 {
            break;
        }
        for c in store.claim(&["trial"], "w", LEASE, 25).unwrap() {
            if next() < 30 {
                dropped += 1;
                ghosts.push(c);
            } else {
                store
                    .complete(&c, Outcome::Done)
                    .expect("a live holder completes");
            }
        }
        // Some dropped holders wake up before the clock moves, some after.
        if next() < 50 {
            r.advance(31);
        }
        if !ghosts.is_empty() && next() < 70 {
            let g = ghosts.remove((next() as usize) % ghosts.len());
            match store.complete(&g, Outcome::Done) {
                Ok(_) => late_ok += 1,
                Err(JobError::LeaseLost) => late_refused += 1,
                Err(e) => panic!("a late holder got {e}"),
            }
        }
        r.advance(31);
    }
    let st = &store.stats().unwrap()[0];
    assert_eq!(
        (st.done, st.dead, st.queued, st.running),
        (n as u64, 0, 0, 0)
    );
    let (mut done_rows, mut expired_rows) = (0u32, 0u32);
    for id in &ids {
        let h = store.history(id).unwrap();
        let done = h.iter().filter(|x| x.outcome == "done").count();
        assert_eq!(done, 1, "job {id} was completed {done} times: {h:?}");
        let j = store.get(id).unwrap().unwrap();
        assert_eq!(j.fence, u64::from(j.attempts), "one fence per attempt");
        assert_eq!(h.len() as u32, j.attempts);
        done_rows += done as u32;
        expired_rows += h.iter().filter(|x| x.outcome == "lease_expired").count() as u32;
    }
    assert_eq!(done_rows as usize, n);
    // Every dropped claim is either a late completion that was accepted (nobody had replaced
    // the holder) or an expired lease; none vanished.
    assert_eq!(dropped, late_ok + expired_rows);
    assert!(
        dropped > 20 && late_refused > 0,
        "{dropped} {late_ok} {late_refused}"
    );
}

macro_rules! shared_tests {
    ($rig:expr) => {
        #[test]
        fn enqueue_with_the_same_key_is_one_job() {
            let Some(r) = $rig else { return };
            crate::conformance::same_key(&r);
        }
        #[test]
        fn a_key_belongs_to_its_queue() {
            let Some(r) = $rig else { return };
            crate::conformance::key_per_queue(&r);
        }
        #[test]
        fn concurrent_enqueues_with_one_key_make_one_job() {
            let Some(r) = $rig else { return };
            crate::conformance::racing_enqueues(&r);
        }
        #[test]
        fn concurrent_claimers_never_run_the_same_job_twice() {
            let Some(r) = $rig else { return };
            crate::conformance::four_claimers(&r);
        }
        #[test]
        fn an_expired_lease_is_reclaimed_with_a_higher_fence() {
            let Some(r) = $rig else { return };
            crate::conformance::expired_lease(&r);
        }
        #[test]
        fn a_job_whose_lease_keeps_running_out_is_dead_lettered() {
            let Some(r) = $rig else { return };
            crate::conformance::lease_runs_out_every_time(&r);
        }
        #[test]
        fn a_fenced_old_holder_cannot_complete_the_job() {
            let Some(r) = $rig else { return };
            crate::conformance::old_holder_cannot_complete(&r);
        }
        #[test]
        fn a_fenced_old_holder_cannot_extend_the_lease() {
            let Some(r) = $rig else { return };
            crate::conformance::old_holder_cannot_extend(&r);
        }
        #[test]
        fn a_late_holder_nobody_replaced_may_still_complete() {
            let Some(r) = $rig else { return };
            crate::conformance::late_holder_may_complete(&r);
        }
        #[test]
        fn a_settled_job_cannot_be_settled_again() {
            let Some(r) = $rig else { return };
            crate::conformance::settled_is_settled(&r);
        }
        #[test]
        fn a_retriable_failure_is_retried_after_the_backoff() {
            let Some(r) = $rig else { return };
            crate::conformance::retry_after_backoff(&r);
        }
        #[test]
        fn retry_after_is_honoured_and_capped() {
            let Some(r) = $rig else { return };
            crate::conformance::retry_after_header(&r);
        }
        #[test]
        fn retries_run_out_in_a_dead_letter_with_the_reason() {
            let Some(r) = $rig else { return };
            crate::conformance::dead_letter_after_retries(&r);
        }
        #[test]
        fn a_permanent_failure_is_dead_at_once() {
            let Some(r) = $rig else { return };
            crate::conformance::permanent_is_dead_at_once(&r);
        }
        #[test]
        fn more_resets_the_failures_and_blocked_counts_none() {
            let Some(r) = $rig else { return };
            crate::conformance::more_and_blocked(&r);
        }
        #[test]
        fn the_history_lists_every_attempt() {
            let Some(r) = $rig else { return };
            crate::conformance::history_is_complete(&r);
        }
        #[test]
        fn a_paused_queue_is_not_claimed_and_resumes() {
            let Some(r) = $rig else { return };
            crate::conformance::pause_and_resume(&r);
        }
        #[test]
        fn revive_puts_a_dead_job_back() {
            let Some(r) = $rig else { return };
            crate::conformance::revive_dead(&r);
        }
        #[test]
        fn claims_go_by_priority_then_time_and_honour_limit_filter_and_run_time() {
            let Some(r) = $rig else { return };
            crate::conformance::order_limit_and_filter(&r);
        }
        #[test]
        fn a_bad_request_is_refused_and_leaves_nothing() {
            let Some(r) = $rig else { return };
            crate::conformance::bad_requests(&r);
        }
        #[test]
        fn the_payload_of_more_is_checked_like_a_new_job() {
            let Some(r) = $rig else { return };
            crate::conformance::more_payload_is_checked(&r);
        }
        #[test]
        fn jobs_are_listed_by_state_and_queue_newest_change_first() {
            let Some(r) = $rig else { return };
            crate::conformance::listing_by_state_and_queue(&r);
        }
        #[test]
        fn drop_trials_run_every_job_to_done_once() {
            let Some(r) = $rig else { return };
            crate::conformance::drop_trials(&r);
        }
    };
}
pub(crate) use shared_tests;
