//! Schedules (D100, J2): the types, and the pure rules both stores share. What a schedule is,
//! which of its slots are due, and what to do about the ones that were missed.
//!
//! A schedule is a row: a timetable read in a zone, and the job to enqueue at each slot. Its
//! `next_slot_ms` is the first slot that nobody has handled. A scheduler that finds that slot due
//! takes the row, enqueues one job for the latest due slot under the idempotency key
//! `schedule:<id>:<slot>`, writes one row of `schedule_fire` and moves `next_slot_ms` past `now`,
//! all in one transaction.

use crate::plan::{check_name, check_payload};
use crate::timetable::{Timetable, Zone};
use crate::types::{JobError, Ms};
use serde_json::Value;

/// What a scheduler does with slots that came due while nothing ran (or while it ran late).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Missed {
    /// Drop them. The latest due slot still fires if it is no more than the grace period late;
    /// an older one is recorded as skipped. The default: a schedule that fires late with nobody
    /// to ask is rarely what a person wants.
    Skip,
    /// Run once for the latest due slot, however late it is, and drop the earlier ones. The one
    /// exception: when more than 10,000 slots were due and none fell in the last day, the latest
    /// slot is not known and nothing runs (the fire log says so).
    CatchUp,
}

impl Missed {
    pub fn as_str(self) -> &'static str {
        match self {
            Missed::Skip => "skip",
            Missed::CatchUp => "catch_up",
        }
    }

    pub fn parse(s: &str) -> Result<Missed, JobError> {
        match s {
            "skip" => Ok(Missed::Skip),
            "catch_up" => Ok(Missed::CatchUp),
            _ => Err(JobError::Invalid(
                "the missed-run policy is skip or catch_up".into(),
            )),
        }
    }
}

/// How late a slot may be and still fire under [`Missed::Skip`], when the schedule names no other.
pub const DEFAULT_GRACE_MS: u64 = 60_000;
/// The longest grace period.
pub const MAX_GRACE_MS: u64 = 24 * 3_600_000;
/// `next_slot_ms` of a schedule that has no slot left (the year 9999).
pub const NEVER_MS: Ms = 253_402_300_799_000;
/// The most due slots one fire counts one by one; beyond it the scheduler looks only at the last
/// day before now.
pub(crate) const MAX_STEPS: u64 = 10_000;
/// The most schedules one `fire_due` call handles.
pub const MAX_FIRE_BATCH: usize = 1_000;

/// A schedule to create or declare.
#[derive(Debug, Clone, PartialEq)]
pub struct NewSchedule {
    /// A name of 1 to 64 characters from `a-z 0-9 _ . : -`, unique among schedules.
    pub id: String,
    /// The queue and the kind of the job enqueued at each slot.
    pub queue: String,
    pub kind: String,
    pub payload: Value,
    /// Five cron fields, a macro, or `@every <duration>`.
    pub timetable: String,
    /// An IANA zone name, in which a cron timetable is read.
    pub zone: String,
    pub missed: Missed,
    /// Under [`Missed::Skip`], how late the latest due slot may be and still fire.
    pub grace_ms: u64,
}

impl NewSchedule {
    /// A schedule in UTC with no payload, the policy [`Missed::Skip`] and the default grace.
    pub fn new(id: &str, queue: &str, kind: &str, timetable: &str) -> NewSchedule {
        NewSchedule {
            id: id.into(),
            queue: queue.into(),
            kind: kind.into(),
            payload: Value::Object(serde_json::Map::new()),
            timetable: timetable.into(),
            zone: "UTC".into(),
            missed: Missed::Skip,
            grace_ms: DEFAULT_GRACE_MS,
        }
    }

    pub fn zone(mut self, zone: &str) -> NewSchedule {
        self.zone = zone.into();
        self
    }

    pub fn payload(mut self, p: Value) -> NewSchedule {
        self.payload = p;
        self
    }

    pub fn missed(mut self, m: Missed) -> NewSchedule {
        self.missed = m;
        self
    }

    pub fn grace_ms(mut self, ms: u64) -> NewSchedule {
        self.grace_ms = ms;
        self
    }
}

/// A schedule as the store holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct Schedule {
    pub id: String,
    pub queue: String,
    pub kind: String,
    pub payload: Value,
    /// The cleaned text of the timetable.
    pub timetable: String,
    /// The canonical name of the zone.
    pub zone: String,
    pub missed: Missed,
    pub grace_ms: u64,
    /// Where an `@every` timetable counts from: the moment the timetable was set.
    pub anchor_ms: Ms,
    /// The first slot nobody has handled yet; [`NEVER_MS`] when the timetable has no slot left.
    pub next_slot_ms: Ms,
    /// The latest slot that was handled (fired or skipped); 0 when none was.
    pub last_slot_ms: Ms,
    pub paused: bool,
    pub paused_by: String,
    pub paused_reason: String,
    pub paused_ms: Ms,
    /// Made by [`crate::JobStore::declare_schedule`] (code), not by a person's command. Deleting
    /// a declared schedule lasts until the code declares it again.
    pub declared: bool,
    pub created_ms: Ms,
    pub updated_ms: Ms,
}

/// What a fire did with a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FireOutcome {
    /// A job was enqueued (or the slot's job already existed).
    Enqueued,
    /// The slot was dropped by the missed-run policy.
    Skipped,
}

impl FireOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            FireOutcome::Enqueued => "enqueued",
            FireOutcome::Skipped => "skipped",
        }
    }

    pub(crate) fn parse(s: &str) -> Result<FireOutcome, JobError> {
        match s {
            "enqueued" => Ok(FireOutcome::Enqueued),
            "skipped" => Ok(FireOutcome::Skipped),
            other => Err(JobError::Unavailable(format!(
                "a schedule fire has the unknown outcome {other:?}"
            ))),
        }
    }
}

/// One handled slot of a schedule: the row of `schedule_fire`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fire {
    pub schedule_id: String,
    /// The slot, a UTC instant.
    pub slot_ms: Ms,
    /// When the scheduler handled it.
    pub fired_ms: Ms,
    pub outcome: FireOutcome,
    /// The job of the slot; empty when it was skipped.
    pub job_id: String,
    /// Earlier slots that came due with this one and were dropped.
    pub missed: u32,
    pub note: String,
}

/// A note with a sentence added.
pub(crate) fn add_note(note: &str, more: &str) -> String {
    if note.is_empty() {
        more.to_string()
    } else {
        format!("{note}; {more}")
    }
}

/// The idempotency key of the job of a slot.
pub fn slot_key(schedule_id: &str, slot_ms: Ms) -> String {
    format!("schedule:{schedule_id}:{slot_ms}")
}

/// A schedule request, checked and read.
pub(crate) struct Prepared {
    pub timetable: Timetable,
    pub zone: Zone,
    pub payload_text: String,
}

pub(crate) fn check_schedule(s: &NewSchedule) -> Result<Prepared, JobError> {
    check_name("schedule", &s.id)?;
    check_name("queue", &s.queue)?;
    check_name("kind", &s.kind)?;
    if s.grace_ms > MAX_GRACE_MS {
        return Err(JobError::Invalid(
            "the grace period is at most 24 hours".into(),
        ));
    }
    let payload_text = check_payload(&s.payload)?;
    Ok(Prepared {
        timetable: Timetable::parse(&s.timetable)?,
        zone: Zone::get(&s.zone)?,
        payload_text,
    })
}

/// The slot after `now` of a timetable that was just set. A timetable with no slot in sight is
/// refused, so that it does not sit in the table for ever.
pub(crate) fn first_slot(
    tt: &Timetable,
    zone: &Zone,
    anchor_ms: Ms,
    now: Ms,
) -> Result<Ms, JobError> {
    tt.next_after(zone, anchor_ms, now).ok_or_else(|| {
        JobError::Invalid("this timetable has no slot within the next twelve years".into())
    })
}

/// The slots of a schedule that are due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Due {
    /// The latest due slot.
    pub slot_ms: Ms,
    /// Due slots before it.
    pub missed: u64,
    /// The next slot after `now`.
    pub next_ms: Ms,
    /// More than [`MAX_STEPS`] slots were due, so only the last day was looked at.
    pub overflow: bool,
    /// No slot was found in that last day: `slot_ms` is the first due slot and must be skipped.
    pub stale: bool,
}

/// Walk the due slots of a schedule from `first` (the stored `next_slot_ms`, which must be at or
/// before `now`) to the latest one at or before `now`.
pub(crate) fn find_due(tt: &Timetable, zone: &Zone, anchor_ms: Ms, first: Ms, now: Ms) -> Due {
    let mut latest = first;
    let mut count: u64 = 1;
    let mut overflow = false;
    let mut is_slot = true;
    loop {
        match tt.next_after(zone, anchor_ms, latest) {
            Some(n) if n <= now => {
                latest = n;
                is_slot = true;
                count += 1;
                if count > MAX_STEPS && !overflow {
                    // A schedule that was down for ages: do not count them all. The slot that
                    // matters is within the last day for any timetable that is that dense.
                    overflow = true;
                    latest = now.saturating_sub(86_400_000).max(latest);
                    is_slot = false;
                    count = 0;
                }
            }
            next => {
                return Due {
                    slot_ms: if is_slot { latest } else { first },
                    missed: if overflow {
                        count.max(MAX_STEPS)
                    } else {
                        count - 1
                    },
                    next_ms: next.unwrap_or(NEVER_MS),
                    overflow,
                    stale: !is_slot,
                };
            }
        }
    }
}

/// Whether the latest due slot is run.
pub(crate) fn runs(missed: Missed, grace_ms: u64, slot_ms: Ms, now: Ms) -> bool {
    match missed {
        Missed::CatchUp => true,
        Missed::Skip => now.saturating_sub(slot_ms) <= grace_ms,
    }
}

/// What a scheduler does for one schedule at `now`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FirePlan {
    pub slot_ms: Ms,
    pub next_ms: Ms,
    pub enqueue: bool,
    pub missed: u32,
    pub note: String,
}

pub(crate) fn plan_fire(s: &Schedule, now: Ms) -> Result<FirePlan, String> {
    let tt = Timetable::parse(&s.timetable).map_err(|e| e.to_string())?;
    let zone = Zone::get(&s.zone).map_err(|e| e.to_string())?;
    let due = find_due(&tt, &zone, s.anchor_ms, s.next_slot_ms, now);
    let enqueue = !due.stale && runs(s.missed, s.grace_ms, due.slot_ms, now);
    let mut notes: Vec<String> = Vec::new();
    if due.overflow {
        notes.push(format!(
            "more than {MAX_STEPS} slots were due; only the last day was looked at"
        ));
    }
    if due.stale {
        notes.push("no slot fell in that last day".into());
    }
    if !enqueue && !due.stale {
        notes.push(format!(
            "the slot was {} s late and the policy is {} with a grace of {} s",
            now.saturating_sub(due.slot_ms) / 1_000,
            s.missed.as_str(),
            s.grace_ms / 1_000
        ));
    }
    if due.next_ms == NEVER_MS {
        notes.push("the timetable has no slot left within twelve years".into());
    }
    Ok(FirePlan {
        slot_ms: due.slot_ms,
        next_ms: due.next_ms,
        enqueue,
        missed: u32::try_from(due.missed).unwrap_or(u32::MAX),
        note: notes.join("; "),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tt(s: &str) -> Timetable {
        Timetable::parse(s).unwrap()
    }

    fn utc() -> Zone {
        Zone::get("UTC").unwrap()
    }

    #[test]
    fn the_latest_due_slot_and_the_ones_before_it_are_found() {
        // Slots at 60 s, 120 s, 180 s ... (every minute in UTC from an anchor of 0).
        let t = tt("@every 1m");
        let d = find_due(&t, &utc(), 0, 60_000, 60_000);
        assert_eq!(
            d,
            Due {
                slot_ms: 60_000,
                missed: 0,
                next_ms: 120_000,
                overflow: false,
                stale: false
            }
        );
        let d = find_due(&t, &utc(), 0, 60_000, 400_000);
        assert_eq!((d.slot_ms, d.missed, d.next_ms), (360_000, 5, 420_000));
    }

    #[test]
    fn a_huge_backlog_is_not_counted_slot_by_slot() {
        let t = tt("@every 1s");
        // 100,000 slots are due: the walk stops counting and looks at the last day.
        let now = 100_000_500;
        let d = find_due(&t, &utc(), 0, 1_000, now);
        assert!(d.overflow && !d.stale, "{d:?}");
        assert_eq!(d.slot_ms, 100_000_000, "the last slot at or before now");
        assert_eq!(d.next_ms, 100_001_000);
        assert!(d.missed >= MAX_STEPS);
    }

    #[test]
    fn a_backlog_of_daily_slots_that_overflows_still_finds_the_latest() {
        let t = tt("@every 1d");
        let now = 10_100 * 86_400_000u64;
        let d = find_due(&t, &utc(), 0, 86_400_000, now);
        assert!(d.overflow && !d.stale, "{d:?}");
        assert_eq!(d.slot_ms, now);
    }

    #[test]
    fn a_dense_burst_that_ended_days_ago_is_skipped_not_invented() {
        // Every minute of the first ten days of a month is 14,400 slots, more than are counted;
        // on the 25th none fell in the last day, so there is no latest slot to name.
        let t = tt("* * 1-10 * *");
        let first = "2026-11-01T00:00:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond() as u64;
        let now = "2026-11-25T00:00:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond() as u64;
        let d = find_due(&t, &utc(), 0, first, now);
        assert!(d.overflow && d.stale, "{d:?}");
        assert_eq!(d.slot_ms, first);
    }

    #[test]
    fn the_policy_decides_about_the_latest_slot() {
        assert!(runs(Missed::Skip, 60_000, 1_000_000, 1_000_000));
        assert!(runs(Missed::Skip, 60_000, 1_000_000, 1_060_000));
        assert!(!runs(Missed::Skip, 60_000, 1_000_000, 1_060_001));
        assert!(runs(Missed::CatchUp, 0, 1_000_000, 9_999_999_999));
    }

    #[test]
    fn a_schedule_request_is_checked() {
        let ok = NewSchedule::new("health.daily", "health", "summary", "0 5 * * *");
        assert!(check_schedule(&ok).is_ok());
        let zone_canon = check_schedule(&ok.clone().zone("europe/stockholm")).unwrap();
        assert_eq!(zone_canon.zone.name(), "Europe/Stockholm");
        for bad in [
            NewSchedule::new("Bad Id", "q", "k", "* * * * *"),
            NewSchedule::new("a", "Q", "k", "* * * * *"),
            NewSchedule::new("a", "q", "k k", "* * * * *"),
            NewSchedule::new("a", "q", "k", "nope"),
            NewSchedule::new("a", "q", "k", "* * * * *").zone("Mars/Base"),
            NewSchedule::new("a", "q", "k", "* * * * *").grace_ms(MAX_GRACE_MS + 1),
            NewSchedule::new("a", "q", "k", "* * * * *").payload(serde_json::json!("a\u{0}b")),
        ] {
            assert!(check_schedule(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_slot_key_names_the_schedule_and_the_slot() {
        assert_eq!(
            slot_key("health.daily", 1_700_000_000_000),
            "schedule:health.daily:1700000000000"
        );
    }
}
