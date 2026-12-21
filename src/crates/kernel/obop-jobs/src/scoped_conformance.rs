//! The tests of a module's handle (D100 Decision 12) that both stores must pass: run against
//! SQLite (a file and `:memory:`) by `sqlite_tests.rs` and against PostgreSQL by `pg_tests.rs`.

use crate::conformance::Rig;
use crate::{JobError, JobStore, ModuleJobs, NewJob, NewSchedule, Outcome, RetryClass, State};
use serde_json::json;
use std::time::Duration;

const LEASE: Duration = Duration::from_secs(30);

fn keyed(queue: &str, kind: &str, key: &str) -> NewJob {
    NewJob::new(queue, kind, json!({"k": key})).key(key)
}

/// Claim the one due job of `queue` and end it with `outcome`.
fn settle_one(s: &dyn JobStore, queue: &str, outcome: Outcome) -> String {
    let mut got = s.claim(&[queue], "w", LEASE, 1).expect("claim");
    assert_eq!(got.len(), 1, "one due job in {queue}");
    let c = got.remove(0);
    s.complete(&c, outcome).expect("complete");
    c.job.id
}

pub(crate) fn enqueue_only_own(r: &Rig) {
    let store = r.store();
    let a = ModuleJobs::over("alpha", store.clone());
    // Its own queues: the id, and the id with a dot and more.
    let first = a.enqueue(keyed("alpha", "pull", "one")).unwrap();
    assert!(first.created);
    assert!(
        a.enqueue(keyed("alpha.feed", "pull", "one"))
            .unwrap()
            .created
    );
    // The key makes a second enqueue the same job.
    let again = a.enqueue(keyed("alpha", "pull", "one")).unwrap();
    assert!(!again.created);
    assert_eq!(again.id, first.id);
    // Another module's queue, a queue that only starts with the same letters, a bad name.
    for q in ["beta", "beta.feed", "alphabet", "alpha_x.feed", "alpha."] {
        let e = a.enqueue(keyed(q, "pull", "x")).unwrap_err();
        assert!(matches!(e, JobError::Invalid(_)), "{q}: {e}");
    }
    // No key, or an empty one.
    let e = a
        .enqueue(NewJob::new("alpha", "pull", json!({})))
        .unwrap_err();
    assert!(matches!(e, JobError::Invalid(_)), "{e}");
    let e = a
        .enqueue(NewJob::new("alpha", "pull", json!({})).key(""))
        .unwrap_err();
    assert!(matches!(e, JobError::Invalid(_)), "{e}");
    // Nothing reached another queue.
    let queues: Vec<String> = store
        .stats()
        .unwrap()
        .into_iter()
        .map(|q| q.queue)
        .collect();
    assert_eq!(queues, ["alpha", "alpha.feed"]);
}

pub(crate) fn read_only_own(r: &Rig) {
    let store = r.store();
    let a = ModuleJobs::over("alpha", store.clone());
    let b = ModuleJobs::over("beta", store.clone());
    let mine = a.enqueue(keyed("alpha", "pull", "a1")).unwrap().id;
    let theirs = b.enqueue(keyed("beta", "pull", "b1")).unwrap().id;
    // A job a person or core put in a queue of nobody's namespace.
    let loose = store
        .enqueue(NewJob::new("loose", "pull", json!({})))
        .unwrap()
        .id;
    store
        .declare_schedule(NewSchedule::new("alpha.hourly", "alpha", "pull", "@hourly"))
        .unwrap();
    store
        .declare_schedule(NewSchedule::new("beta.hourly", "beta", "pull", "@hourly"))
        .unwrap();
    // A schedule whose id looks like alpha's but that fills beta's queue is beta's to read.
    store
        .create_schedule(NewSchedule::new("alpha.trap", "beta", "pull", "@hourly"))
        .unwrap();

    assert_eq!(a.job(&mine).unwrap().unwrap().queue, "alpha");
    assert_eq!(a.job(&theirs).unwrap(), None, "another module's job");
    assert_eq!(a.job(&loose).unwrap(), None, "a job of no module");
    assert_eq!(a.job("no-such-job").unwrap(), None);
    assert_eq!(a.history(&mine).unwrap().len(), 0);
    assert_eq!(a.history(&theirs).unwrap_err(), JobError::NotFound);

    assert_eq!(a.jobs("alpha", None, 10).unwrap().len(), 1);
    assert!(matches!(
        a.jobs("beta", None, 10).unwrap_err(),
        JobError::Invalid(_)
    ));
    assert!(matches!(
        a.last_done("beta", "pull").unwrap_err(),
        JobError::Invalid(_)
    ));

    let qs: Vec<String> = a.queues().unwrap().into_iter().map(|q| q.queue).collect();
    assert_eq!(qs, ["alpha"]);
    let ss: Vec<String> = a.schedules().unwrap().into_iter().map(|s| s.id).collect();
    assert_eq!(ss, ["alpha.hourly"]);
    let ss: Vec<String> = b.schedules().unwrap().into_iter().map(|s| s.id).collect();
    assert_eq!(ss, ["alpha.trap", "beta.hourly"]);
    assert!(a.fires("alpha.hourly", 10).unwrap().is_empty());
    assert_eq!(a.fires("beta.hourly", 10).unwrap_err(), JobError::NotFound);
    assert_eq!(a.fires("alpha.trap", 10).unwrap_err(), JobError::NotFound);
    assert_eq!(a.fires("no.such", 10).unwrap_err(), JobError::NotFound);

    // A schedule's next slot is what the module reads to know when it runs next.
    let next = a.schedules().unwrap()[0].next_slot_ms;
    assert!(next > r.now(), "the next slot is after now");
}

pub(crate) fn last_done_and_error_class(r: &Rig) {
    let store = r.store();
    let a = ModuleJobs::over("alpha", store.clone());
    assert_eq!(a.last_done("alpha", "pull").unwrap(), None);

    a.enqueue(keyed("alpha", "pull", "p1")).unwrap();
    let first = settle_one(&*store, "alpha", Outcome::Done);
    r.advance(5);
    a.enqueue(keyed("alpha", "pull", "p2")).unwrap();
    let second = settle_one(&*store, "alpha", Outcome::Done);
    r.advance(5);
    // A later done job of another kind does not count for `pull`.
    a.enqueue(keyed("alpha", "photo", "f1")).unwrap();
    let photo = settle_one(&*store, "alpha", Outcome::Done);
    // Nor does a done job of the same kind in another module's queue.
    r.advance(5);
    store
        .enqueue(NewJob::new("beta", "pull", json!({})).key("b"))
        .unwrap();
    settle_one(&*store, "beta", Outcome::Done);

    let last = a.last_done("alpha", "pull").unwrap().unwrap();
    assert_eq!(last.id, second);
    assert_ne!(last.id, first);
    assert_eq!(last.state, State::Done);
    assert_eq!(a.last_done("alpha", "photo").unwrap().unwrap().id, photo);
    assert_eq!(a.last_done("alpha.other", "pull").unwrap(), None);
    // A job that is done and never failed has no error class.
    assert_eq!(last.last_error_class(), None);

    // A retriable failure: queued again, attempts and the last error kept.
    a.enqueue(keyed("alpha", "retry", "r1")).unwrap();
    let id = settle_one(&*store, "alpha", Outcome::retriable("timeout"));
    let j = a.job(&id).unwrap().unwrap();
    assert_eq!(j.state, State::Queued);
    assert_eq!(j.attempts, 1);
    assert_eq!(j.last_error, "timeout");
    assert_eq!(j.last_error_class(), Some(RetryClass::Retriable));
    // A permanent failure: dead at once.
    r.advance(3_600);
    settle_one(&*store, "alpha", Outcome::Done);
    a.enqueue(keyed("alpha", "bad", "x1")).unwrap();
    let id = settle_one(&*store, "alpha", Outcome::permanent("no such office"));
    let j = a.job(&id).unwrap().unwrap();
    assert_eq!(j.state, State::Dead);
    assert_eq!(j.last_error_class(), Some(RetryClass::Permanent));
    // The dead letters of a queue are read through `jobs` with a state.
    assert_eq!(a.jobs("alpha", Some(State::Dead), 10).unwrap().len(), 1);
    // Retries exhausted is a retriable class that ran out.
    a.enqueue(keyed("alpha", "flaky", "e1").max_attempts(1))
        .unwrap();
    let id = settle_one(&*store, "alpha", Outcome::retriable("still down"));
    let j = a.job(&id).unwrap().unwrap();
    assert_eq!(j.state, State::Dead);
    assert_eq!(j.last_error_class(), Some(RetryClass::Retriable));
}

macro_rules! scoped_tests {
    ($rig:expr) => {
        #[test]
        fn a_module_enqueues_only_into_its_own_queues_and_with_a_key() {
            let Some(r) = $rig else { return };
            crate::scoped_conformance::enqueue_only_own(&r);
        }
        #[test]
        fn a_module_reads_only_its_own_jobs_queues_schedules_and_fires() {
            let Some(r) = $rig else { return };
            crate::scoped_conformance::read_only_own(&r);
        }
        #[test]
        fn a_module_reads_the_last_done_run_per_queue_and_kind_and_the_last_error_class() {
            let Some(r) = $rig else { return };
            crate::scoped_conformance::last_done_and_error_class(&r);
        }
    };
}

pub(crate) use scoped_tests;
