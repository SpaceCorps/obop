//! The schedule tests both stores must pass, run by `sqlite_tests.rs` and `pg_tests.rs` like the
//! tests of `conformance.rs`, on the same rig and its manual clock.

use crate::conformance::Rig;
use crate::{FireOutcome, JobError, JobStore, Missed, NewSchedule, State, slot_key};
use serde_json::json;
use std::sync::{Arc, Barrier, Mutex};
use std::time::Duration;

fn at(s: &str) -> u64 {
    s.parse::<jiff::Timestamp>().unwrap().as_millisecond() as u64
}

fn show(ms: u64) -> String {
    jiff::Timestamp::from_millisecond(ms as i64)
        .unwrap()
        .to_string()
}

fn set(r: &Rig, s: &str) {
    r.clock.set_ms(at(s));
}

fn queued(s: &dyn JobStore, queue: &str) -> u64 {
    s.stats()
        .unwrap()
        .into_iter()
        .find(|q| q.queue == queue)
        .map_or(0, |q| q.queued)
}

fn none_fire(s: &dyn JobStore) {
    let f = s.fire_due(100).unwrap();
    assert!(f.is_empty(), "nothing is due, got {f:?}");
}

pub(crate) fn one_job_per_slot(r: &Rig) {
    set(r, "2026-11-28T10:00:30Z");
    let s = r.store();
    let made = s
        .create_schedule(
            NewSchedule::new("health.freshness", "health", "freshness", "*/5 * * * *")
                .payload(json!({"scope": "all"})),
        )
        .unwrap();
    assert_eq!(show(made.next_slot_ms), "2026-11-28T10:05:00Z");
    assert!(!made.paused && !made.declared && made.zone == "UTC");
    // A new schedule never fires for the past, and nothing is due before its slot.
    none_fire(&*s);
    set(r, "2026-11-28T10:04:59Z");
    none_fire(&*s);
    set(r, "2026-11-28T10:05:00Z");
    let fired = s.fire_due(100).unwrap();
    assert_eq!(fired.len(), 1);
    let f = &fired[0];
    assert_eq!(
        (f.schedule_id.as_str(), f.outcome, f.missed),
        ("health.freshness", FireOutcome::Enqueued, 0)
    );
    assert_eq!(show(f.slot_ms), "2026-11-28T10:05:00Z");
    // The job is the slot's: its key, queue, kind and payload.
    let job = s.get(&f.job_id).unwrap().unwrap();
    assert_eq!(
        job.key.as_deref(),
        Some(slot_key("health.freshness", f.slot_ms).as_str())
    );
    assert_eq!(
        (
            job.queue.as_str(),
            job.kind.as_str(),
            job.payload,
            job.state
        ),
        (
            "health",
            "freshness",
            json!({"scope": "all"}),
            State::Queued
        )
    );
    assert_eq!(job.run_at_ms, r.now());
    // The slot is handled: asking again changes nothing, and the cursor moved.
    none_fire(&*s);
    let after = s.schedule("health.freshness").unwrap().unwrap();
    assert_eq!(show(after.next_slot_ms), "2026-11-28T10:10:00Z");
    assert_eq!(after.last_slot_ms, f.slot_ms);
    assert_eq!(queued(&*s, "health"), 1);
    // The job can be claimed like any other.
    let got = s
        .claim(&["health"], "w", Duration::from_secs(30), 5)
        .unwrap();
    assert_eq!(got.len(), 1);
    // The log shows the slot.
    let log = s.fires("health.freshness", 10).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].job_id, f.job_id);
}

pub(crate) fn a_slot_whose_job_exists_makes_no_second_job(r: &Rig) {
    set(r, "2026-11-28T10:00:30Z");
    let s = r.store();
    s.create_schedule(NewSchedule::new("a", "q", "k", "0 * * * *"))
        .unwrap();
    // Somebody (a crashed scheduler's transaction cannot leave this, but an operator can) has
    // already enqueued the job of the slot with its key.
    let slot = at("2026-11-28T11:00:00Z");
    let there = s
        .enqueue(crate::NewJob::new("q", "k", json!({})).key(&slot_key("a", slot)))
        .unwrap();
    set(r, "2026-11-28T11:00:00Z");
    let f = s.fire_due(10).unwrap();
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].job_id, there.id, "the existing job is the slot's job");
    assert!(f[0].note.contains("already existed"), "{:?}", f[0].note);
    assert_eq!(queued(&*s, "q"), 1, "no second job");
}

pub(crate) fn stockholm_dst_days(r: &Rig) {
    set(r, "2026-03-27T12:00:00Z");
    let s = r.store();
    // 02:30 local, every day, in Stockholm.
    let made = s
        .create_schedule(NewSchedule::new("daily", "q", "k", "30 2 * * *").zone("Europe/Stockholm"))
        .unwrap();
    assert_eq!(show(made.next_slot_ms), "2026-03-28T01:30:00Z");
    let mut seen: Vec<String> = Vec::new();
    // Walk the clock across both days, to the second before and to the second of each slot.
    let probes = [
        ("2026-03-28T01:29:59Z", false),
        ("2026-03-28T01:30:00Z", true),
        // 2026-03-29: 02:30 does not exist; the slot is the first instant after the gap.
        ("2026-03-29T00:59:59Z", false),
        ("2026-03-29T01:00:00Z", true),
        // The next day, 02:30 CEST is 00:30 UTC.
        ("2026-03-30T00:29:59Z", false),
        ("2026-03-30T00:30:00Z", true),
    ];
    for (when, fires) in probes {
        set(r, when);
        let f = s.fire_due(10).unwrap();
        assert_eq!(f.len(), usize::from(fires), "at {when}: {f:?}");
        seen.extend(f.iter().map(|x| show(x.slot_ms)));
    }
    assert_eq!(
        seen,
        [
            "2026-03-28T01:30:00Z",
            "2026-03-29T01:00:00Z",
            "2026-03-30T00:30:00Z"
        ]
    );

    // The autumn day: 02:30 happens twice on 2026-10-25 and the schedule fires at the first.
    // Seven months have passed with no scheduler: the slots in between are dropped (policy skip).
    set(r, "2026-10-24T12:00:00Z");
    let f = s.fire_due(10).unwrap();
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].outcome, FireOutcome::Skipped, "months late: dropped");
    assert_eq!(
        show(s.schedule("daily").unwrap().unwrap().next_slot_ms),
        "2026-10-25T00:30:00Z"
    );
    let probes = [
        ("2026-10-25T00:29:59Z", 0),
        ("2026-10-25T00:30:00Z", 1),
        // The second 02:30 (CET) is at 01:30 UTC: not a slot.
        ("2026-10-25T01:30:00Z", 0),
        ("2026-10-26T01:29:59Z", 0),
        ("2026-10-26T01:30:00Z", 1),
    ];
    let mut seen = Vec::new();
    for (when, n) in probes {
        set(r, when);
        let f = s.fire_due(10).unwrap();
        assert_eq!(f.len(), n, "at {when}: {f:?}");
        seen.extend(f.iter().map(|x| show(x.slot_ms)));
    }
    assert_eq!(seen, ["2026-10-25T00:30:00Z", "2026-10-26T01:30:00Z"]);
}

pub(crate) fn month_ends_and_the_leap_day(r: &Rig) {
    set(r, "2026-02-01T00:00:00Z");
    let s = r.store();
    let m31 = s
        .create_schedule(NewSchedule::new("m31", "q", "k", "0 0 31 * *"))
        .unwrap();
    assert_eq!(
        show(m31.next_slot_ms),
        "2026-03-31T00:00:00Z",
        "February has no 31st"
    );
    let last = s
        .create_schedule(NewSchedule::new("last", "q", "k", "0 0 $ * *"))
        .unwrap();
    assert_eq!(show(last.next_slot_ms), "2026-02-28T00:00:00Z");
    // Walk both through April: the 31st has no slot there, the last day is the 30th.
    set(r, "2026-04-30T23:59:59Z");
    // They were made on 1 February, so their first slots are months behind: the latest due slot
    // of each is dropped as late (policy skip) and the cursors move on.
    let f = s.fire_due(10).unwrap();
    assert!(f.iter().all(|x| x.outcome == FireOutcome::Skipped), "{f:?}");
    assert_eq!(
        show(s.schedule("m31").unwrap().unwrap().next_slot_ms),
        "2026-05-31T00:00:00Z"
    );
    assert_eq!(
        show(s.schedule("last").unwrap().unwrap().next_slot_ms),
        "2026-05-31T00:00:00Z"
    );
    // 29 February exists only in leap years; in Stockholm it starts an hour before UTC's.
    set(r, "2027-03-01T00:00:00Z");
    let leap = s
        .create_schedule(NewSchedule::new("leap", "q", "k", "0 0 29 2 *").zone("Europe/Stockholm"))
        .unwrap();
    assert_eq!(
        show(leap.next_slot_ms),
        "2028-02-28T23:00:00Z",
        "00:00 on 29 February in Stockholm"
    );
}

pub(crate) fn a_missed_slot_is_skipped_or_caught_up_once(r: &Rig) {
    set(r, "2026-11-28T12:00:30Z");
    let s = r.store();
    s.create_schedule(NewSchedule::new("skipper", "skip", "k", "0 * * * *"))
        .unwrap();
    s.create_schedule(
        NewSchedule::new("catcher", "catch", "k", "0 * * * *").missed(Missed::CatchUp),
    )
    .unwrap();
    // The scheduler restarts three and a half hours later: slots 13:00, 14:00 and 15:00 are due.
    drop(s);
    set(r, "2026-11-28T15:20:00Z");
    let s = r.store();
    let mut fired = s.fire_due(10).unwrap();
    fired.sort_by(|a, b| a.schedule_id.cmp(&b.schedule_id));
    assert_eq!(fired.len(), 2);
    let (catcher, skipper) = (&fired[0], &fired[1]);
    assert_eq!(catcher.schedule_id, "catcher");
    assert_eq!(
        (catcher.outcome, catcher.missed),
        (FireOutcome::Enqueued, 2)
    );
    assert_eq!(
        show(catcher.slot_ms),
        "2026-11-28T15:00:00Z",
        "once, for the latest slot"
    );
    assert_eq!(skipper.schedule_id, "skipper");
    assert_eq!((skipper.outcome, skipper.missed), (FireOutcome::Skipped, 2));
    assert!(skipper.job_id.is_empty());
    assert!(skipper.note.contains("late"), "{:?}", skipper.note);
    assert_eq!(queued(&*s, "catch"), 1);
    assert_eq!(queued(&*s, "skip"), 0);
    // Both moved to 16:00, and neither fires again for the slots it dropped.
    for id in ["catcher", "skipper"] {
        assert_eq!(
            show(s.schedule(id).unwrap().unwrap().next_slot_ms),
            "2026-11-28T16:00:00Z"
        );
    }
    none_fire(&*s);
    // A slot that is only a little late (within the grace period) still fires under skip.
    set(r, "2026-11-28T16:00:45Z");
    let f = s.fire_due(10).unwrap();
    assert_eq!(f.len(), 2);
    assert!(
        f.iter()
            .all(|x| x.outcome == FireOutcome::Enqueued && x.missed == 0),
        "{f:?}"
    );
    // A grace period of zero makes "a little late" a miss.
    s.create_schedule(NewSchedule::new("strict", "strict", "k", "0 * * * *").grace_ms(0))
        .unwrap();
    set(r, "2026-11-28T17:00:01Z");
    let f = s.fire_due(10).unwrap();
    let strict = f.iter().find(|x| x.schedule_id == "strict").unwrap();
    assert_eq!(strict.outcome, FireOutcome::Skipped);
}

pub(crate) fn pause_resume_delete(r: &Rig) {
    set(r, "2026-11-28T10:00:30Z");
    let s = r.store();
    s.create_schedule(NewSchedule::new("p", "q", "k", "* * * * *").missed(Missed::CatchUp))
        .unwrap();
    set(r, "2026-11-28T10:01:00Z");
    assert_eq!(s.fire_due(10).unwrap().len(), 1);
    s.pause_schedule("p", "ana", "maintenance").unwrap();
    let paused = s.schedule("p").unwrap().unwrap();
    assert!(paused.paused);
    assert_eq!(
        (paused.paused_by.as_str(), paused.paused_reason.as_str()),
        ("ana", "maintenance")
    );
    // A paused schedule does not fire, however many slots pass.
    set(r, "2026-11-28T10:30:00Z");
    none_fire(&*s);
    assert_eq!(queued(&*s, "q"), 1);
    // Resuming does not catch up: the next slot is the first after now, even under catch_up.
    s.resume_schedule("p").unwrap();
    let resumed = s.schedule("p").unwrap().unwrap();
    assert!(!resumed.paused && resumed.paused_by.is_empty());
    assert_eq!(show(resumed.next_slot_ms), "2026-11-28T10:31:00Z");
    none_fire(&*s);
    set(r, "2026-11-28T10:31:00Z");
    assert_eq!(s.fire_due(10).unwrap().len(), 1);
    // Pausing and resuming twice is harmless.
    s.pause_schedule("p", "ana", "again").unwrap();
    s.pause_schedule("p", "bo", "again").unwrap();
    s.resume_schedule("p").unwrap();
    s.resume_schedule("p").unwrap();
    // Delete takes the schedule and its log, not the jobs it made.
    s.delete_schedule("p").unwrap();
    assert!(s.schedule("p").unwrap().is_none());
    assert!(s.fires("p", 10).unwrap().is_empty());
    assert_eq!(queued(&*s, "q"), 2);
    // Unknown ids.
    assert_eq!(s.pause_schedule("p", "ana", "x"), Err(JobError::NotFound));
    assert_eq!(s.resume_schedule("p"), Err(JobError::NotFound));
    assert_eq!(s.delete_schedule("p"), Err(JobError::NotFound));
    // The same id may be made again.
    s.create_schedule(NewSchedule::new("p", "q", "k", "* * * * *"))
        .unwrap();
}

pub(crate) fn create_and_declare(r: &Rig) {
    set(r, "2026-11-28T10:00:30Z");
    let s = r.store();
    let a = s
        .create_schedule(NewSchedule::new("a", "q", "k", "0 5 * * *").zone("europe/stockholm"))
        .unwrap();
    assert_eq!((a.zone.as_str(), a.declared), ("Europe/Stockholm", false));
    // A second create with the id is refused and changes nothing.
    let again = s.create_schedule(NewSchedule::new("a", "other", "k", "0 6 * * *"));
    assert!(matches!(again, Err(JobError::Invalid(m)) if m.contains("exists")));
    assert_eq!(s.schedule("a").unwrap().unwrap().queue, "q");
    // Declare: a new id is made; an existing one is brought to the definition and keeps its
    // pause and, when the timetable and zone are the same, its cursor.
    s.pause_schedule("a", "ana", "hold").unwrap();
    set(r, "2026-11-28T10:05:00Z");
    let d = s
        .declare_schedule(
            NewSchedule::new("a", "q2", "k2", "0 5 * * *")
                .zone("Europe/Stockholm")
                .payload(json!({"v": 2}))
                .missed(Missed::CatchUp),
        )
        .unwrap();
    assert!(d.declared && d.paused, "a declaration does not unpause");
    assert_eq!(
        (d.queue.as_str(), d.kind.as_str(), d.missed),
        ("q2", "k2", Missed::CatchUp)
    );
    assert_eq!(d.payload, json!({"v": 2}));
    assert_eq!(
        d.next_slot_ms, a.next_slot_ms,
        "same timetable: same cursor"
    );
    assert_eq!(d.anchor_ms, a.anchor_ms);
    // A new timetable restarts the cursor from now.
    let moved = s
        .declare_schedule(NewSchedule::new("a", "q2", "k2", "@every 10m"))
        .unwrap();
    assert_eq!(moved.timetable, "@every 10m");
    assert_eq!(moved.anchor_ms, r.now());
    assert_eq!(moved.next_slot_ms, r.now() + 600_000);
    let fresh = s
        .declare_schedule(NewSchedule::new("b", "q", "k", "@daily"))
        .unwrap();
    assert!(fresh.declared);
    assert_eq!(
        s.schedules()
            .unwrap()
            .iter()
            .map(|x| x.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
    // Bad requests leave nothing.
    for bad in [
        NewSchedule::new("c", "q", "k", "61 * * * *"),
        NewSchedule::new("c", "q", "k", "* * * * *").zone("Nowhere/Land"),
        NewSchedule::new("c", "q", "k", "0 0 31 2 *"),
        NewSchedule::new("C", "q", "k", "* * * * *"),
    ] {
        assert!(matches!(s.create_schedule(bad), Err(JobError::Invalid(_))));
    }
    assert_eq!(s.schedules().unwrap().len(), 2);
    assert!(matches!(s.fire_due(0), Err(JobError::Invalid(_))));
    assert!(matches!(s.fire_due(1_001), Err(JobError::Invalid(_))));
}

/// Three schedulers (three stores on one database, each on its own thread) step a
/// per-minute schedule through 24 injected hours, a round per minute: it fires exactly 1,440
/// times, once per slot, and every fire made one job.
pub(crate) fn three_schedulers_over_24_hours(r: &Rig) {
    set(r, "2026-06-10T00:00:00Z");
    let seed = r.store();
    seed.create_schedule(
        NewSchedule::new("minutely", "q", "k", "* * * * *").zone("Europe/Stockholm"),
    )
    .unwrap();
    // A second schedule on an `@every` timetable shares the rounds.
    seed.create_schedule(NewSchedule::new("tenth", "q2", "k", "@every 10m"))
        .unwrap();
    let stores: Vec<_> = (0..3).map(|_| r.store()).collect();
    let fired: Arc<Mutex<Vec<(String, u64, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let gate = Arc::new(Barrier::new(3));
    let rounds = 24 * 60;
    let mut handles = Vec::new();
    for (n, s) in stores.into_iter().enumerate() {
        let (fired, gate) = (fired.clone(), gate.clone());
        let clock = r.clock.clone();
        handles.push(std::thread::spawn(move || {
            for round in 0..rounds {
                // One of the three moves the clock, then all three step at once.
                if n == 0 {
                    clock.advance_ms(60_000);
                }
                gate.wait();
                for f in s.fire_due(10).unwrap() {
                    fired
                        .lock()
                        .unwrap()
                        .push((f.schedule_id, f.slot_ms, f.note));
                }
                gate.wait();
                let _ = round;
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    let all = fired.lock().unwrap();
    let minutely: Vec<_> = all.iter().filter(|(id, _, _)| id == "minutely").collect();
    assert_eq!(minutely.len(), 1_440, "one fire per minute of the day");
    let mut slots: Vec<u64> = minutely.iter().map(|(_, s, _)| *s).collect();
    slots.sort_unstable();
    slots.dedup();
    assert_eq!(slots.len(), 1_440, "no slot fired twice");
    assert!(
        all.iter()
            .all(|(_, _, note)| !note.contains("already existed")),
        "the key never had to rescue a second job"
    );
    let tenth = all.iter().filter(|(id, _, _)| id == "tenth").count();
    assert_eq!(tenth, 144);
    let s = r.store();
    assert_eq!(queued(&*s, "q"), 1_440);
    assert_eq!(queued(&*s, "q2"), 144);
}

/// Several schedulers calling at the same instant for the same due slots: the slot makes one job.
pub(crate) fn racing_schedulers_make_one_job_per_slot(r: &Rig) {
    set(r, "2026-11-28T09:59:30Z");
    let seed = r.store();
    for n in 0..5 {
        seed.create_schedule(NewSchedule::new(&format!("s{n}"), "q", "k", "0 * * * *"))
            .unwrap();
    }
    set(r, "2026-11-28T10:00:00Z");
    let total = Arc::new(Mutex::new(0usize));
    let mut handles = Vec::new();
    for _ in 0..6 {
        let s = r.store();
        let total = total.clone();
        handles.push(std::thread::spawn(move || {
            // Several steps each: whoever loses a schedule's row finds it handled or held.
            for _ in 0..5 {
                let f = s.fire_due(2).unwrap();
                *total.lock().unwrap() += f.len();
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(*total.lock().unwrap(), 5, "five schedules, one slot each");
    assert_eq!(queued(&*r.store(), "q"), 5);
}

/// Start-up code on every process declares the same new schedules at once: none of them may fail,
/// and a plain `create_schedule` race has one winner and losers told that the name exists.
pub(crate) fn racing_declares_and_creates(r: &Rig) {
    set(r, "2026-11-28T09:00:00Z");
    let racers = 4;
    for round in 0..8 {
        let declared = format!("d{round}");
        let created = format!("c{round}");
        let gate = Arc::new(Barrier::new(racers));
        let mut handles = Vec::new();
        for _ in 0..racers {
            let (s, gate) = (r.store(), gate.clone());
            let (declared, created) = (declared.clone(), created.clone());
            handles.push(std::thread::spawn(move || {
                gate.wait();
                let d = s.declare_schedule(NewSchedule::new(&declared, "q", "k", "0 * * * *"));
                gate.wait();
                let c = s.create_schedule(NewSchedule::new(&created, "q", "k", "0 * * * *"));
                (d, c)
            }));
        }
        let mut won = 0;
        for h in handles {
            let (d, c) = h.join().unwrap();
            assert!(d.is_ok(), "a declare of a new id failed: {d:?}");
            match c {
                Ok(_) => won += 1,
                Err(JobError::Invalid(m)) => assert!(m.contains("exists"), "{m}"),
                Err(e) => panic!("a losing create must say the name exists, got {e:?}"),
            }
        }
        assert_eq!(won, 1, "one create of {created} wins");
    }
    assert_eq!(r.store().schedules().unwrap().len(), 16);
}

macro_rules! schedule_tests {
    ($rig:expr) => {
        #[test]
        fn a_schedule_makes_one_job_per_slot_and_none_for_the_past() {
            let Some(r) = $rig else { return };
            crate::schedule_conformance::one_job_per_slot(&r);
        }
        #[test]
        fn a_slot_whose_job_exists_is_not_given_a_second() {
            let Some(r) = $rig else { return };
            crate::schedule_conformance::a_slot_whose_job_exists_makes_no_second_job(&r);
        }
        #[test]
        fn a_daily_0230_in_stockholm_over_both_daylight_saving_days() {
            let Some(r) = $rig else { return };
            crate::schedule_conformance::stockholm_dst_days(&r);
        }
        #[test]
        fn month_ends_and_29_february() {
            let Some(r) = $rig else { return };
            crate::schedule_conformance::month_ends_and_the_leap_day(&r);
        }
        #[test]
        fn a_restart_after_missed_slots_skips_or_catches_up_once() {
            let Some(r) = $rig else { return };
            crate::schedule_conformance::a_missed_slot_is_skipped_or_caught_up_once(&r);
        }
        #[test]
        fn pause_resume_and_delete_a_schedule() {
            let Some(r) = $rig else { return };
            crate::schedule_conformance::pause_resume_delete(&r);
        }
        #[test]
        fn create_and_declare_a_schedule() {
            let Some(r) = $rig else { return };
            crate::schedule_conformance::create_and_declare(&r);
        }
        #[test]
        fn racing_schedulers_make_one_job_per_slot() {
            let Some(r) = $rig else { return };
            crate::schedule_conformance::racing_schedulers_make_one_job_per_slot(&r);
        }
        #[test]
        fn racing_declares_and_creates_of_a_new_schedule_do_not_fail() {
            let Some(r) = $rig else { return };
            crate::schedule_conformance::racing_declares_and_creates(&r);
        }
        #[test]
        fn three_schedulers_fire_a_per_minute_schedule_1440_times_in_24_hours() {
            let Some(r) = $rig else { return };
            crate::schedule_conformance::three_schedulers_over_24_hours(&r);
        }
    };
}
pub(crate) use schedule_tests;
