//! Queued work with leases and fencing tokens (D100, J1).
//!
//! A job is a row. A process that wants work *claims* due jobs under a lease: while the lease runs
//! nobody else takes the job, and if the process dies the lease runs out and another takes it.
//! Every claim raises the job's *fence*, and every write of the holder names the fence it was
//! given, so a holder that was paused past its lease (and whose job another process has taken)
//! cannot complete the job, extend the lease or pass the guard: its writes are refused with
//! [`JobError::LeaseLost`].
//!
//! Two stores implement [`JobStore`]: [`PgJobs`] (PostgreSQL, schema `obop_jobs`, `FOR UPDATE SKIP
//! LOCKED`) and [`SqliteJobs`] (one `BEGIN IMMEDIATE` writer; `:memory:` for tests). Both decide
//! with the same pure rules (`plan`), and the same tests run against both.
//!
//! Schedules (J2) put jobs in the queue on a timetable: a cron expression read in a named IANA
//! zone, or `@every 5m`. Every process may run a scheduler; the slot of a schedule is the key of
//! its job (`schedule:<id>:<slot>`), so a slot makes one job however many schedulers race, and a
//! slot that came due while nothing ran is dropped or caught up once, as the schedule says.
//!
//! The runner (J3, [`Runner`]) is a pool of workers that claim, run the handler registered for a
//! queue and a kind, and settle, with a scheduler thread that calls `fire_due`. `obop serve
//! --roles` starts it in a process; the commands of `queue`, `job` and `schedule` (the `jobs`
//! module) work on the store that the host attaches. What this crate does not do yet, and where
//! it goes (D100): the move of the connector queue onto it (J4), and what the record lists under
//! "Not delivered".
//!
//! A native module reaches the store only through its own [`ModuleJobs`] (D100 Decision 12): it
//! enqueues into and reads the queues of its namespace, and its handlers see their job through
//! [`HandlerCtx`].
//!
//! Delivery is at least once. A handler whose side effect cannot be made safe to repeat must make
//! it idempotent itself; a handler that writes to PostgreSQL calls [`PgJobs::guard`] in the same
//! transaction as its write.

mod clock;
mod pg;
mod plan;
mod runner;
mod schedule;
mod scoped;
mod sqlite;
mod timetable;
mod types;

#[cfg(test)]
mod conformance;
#[cfg(test)]
mod pg_tests;
#[cfg(test)]
mod schedule_conformance;
#[cfg(test)]
mod scoped_conformance;
#[cfg(test)]
mod sqlite_tests;

pub use clock::{Clock, Jitter, ManualClock, Options, SystemClock};
pub use pg::{Grants, PgJobs, schema_digest, schema_sql};
pub use plan::backoff_delay_ms;
pub use runner::{
    Config as RunnerConfig, HandlerFn, Handlers, JobCtx, Runner, Shutdown, effective_concurrency,
    parse_queue_limits,
};
pub use schedule::{
    DEFAULT_GRACE_MS, Fire, FireOutcome, MAX_FIRE_BATCH, MAX_GRACE_MS, Missed, NEVER_MS,
    NewSchedule, Schedule, slot_key,
};
pub use scoped::{
    HandlerCtx, MAX_MODULE_HANDLERS, MAX_MODULE_SCHEDULES, ModuleJobs, StoreSource,
    check_module_handler, check_module_schedule, in_namespace, is_schedule_of, panic_reason,
};
pub use sqlite::{SqliteJobs, sqlite_schema_digest, sqlite_schema_sql};
pub use timetable::{MAX_EVERY_MS, MIN_EVERY_MS, Timetable, Zone};
pub use types::{
    Backoff, Claim, Enqueued, Job, JobError, MAX_BLOCK_MS, MAX_CLAIM, MAX_LEASE_MS,
    MAX_PAYLOAD_BYTES, MAX_RETRY_AFTER_MS, MAX_TEXT_CHARS, MIN_LEASE_MS, Ms, NewJob, Outcome,
    QueueStats, RetryClass, Run, Settled, State,
};

use std::time::Duration;

/// The job store. Every method is one short transaction.
pub trait JobStore: Send + Sync {
    /// Create a job, or return the job that the idempotency key already names.
    fn enqueue(&self, job: NewJob) -> Result<Enqueued, JobError>;

    /// Take up to `limit` due jobs of `queues` (all queues when empty) that are not paused, under a
    /// lease of `lease`. A job whose lease ran out is taken over with a higher fence; one that
    /// ran out on its last allowed attempt is dead-lettered instead.
    fn claim(
        &self,
        queues: &[&str],
        owner: &str,
        lease: Duration,
        limit: usize,
    ) -> Result<Vec<Claim>, JobError>;

    /// Renew a lease; returns the new end. `LeaseLost` when the fence is stale.
    fn extend(&self, claim: &Claim, lease: Duration) -> Result<Ms, JobError>;

    /// End the attempt. `LeaseLost` when the fence is stale or the job is not running; nothing is
    /// changed then. Call it after the holder's own writes have committed.
    fn complete(&self, claim: &Claim, outcome: Outcome) -> Result<Settled, JobError>;

    fn get(&self, id: &str) -> Result<Option<Job>, JobError>;

    /// The attempts of a job, oldest first.
    fn history(&self, id: &str) -> Result<Vec<Run>, JobError>;

    /// Dead letters, newest first.
    fn dead(&self, queue: Option<&str>, limit: usize) -> Result<Vec<Job>, JobError>;

    /// Jobs of one state and one queue (either may be left out), the most recently changed first.
    /// `limit` is 1 to 1,000. It is what the Jobs page and the `job` commands read.
    fn jobs(
        &self,
        state: Option<State>,
        queue: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Job>, JobError>;

    /// The job of `kind` in `queue` that finished as `done` most recently, if any. What a module
    /// reads to know when a piece of its work last succeeded (D100 Decision 12).
    fn last_done(&self, queue: &str, kind: &str) -> Result<Option<Job>, JobError>;

    /// Put a dead job back in its queue, now, with a fresh failure budget. Refused for a job that
    /// is not dead.
    fn revive(&self, id: &str) -> Result<(), JobError>;

    /// Stop claims from a queue. It still takes enqueues; running jobs finish.
    fn pause(&self, queue: &str, by: &str, reason: &str) -> Result<(), JobError>;

    fn resume(&self, queue: &str) -> Result<(), JobError>;

    /// Every queue that has a job or a pause row, by name.
    fn stats(&self) -> Result<Vec<QueueStats>, JobError>;

    /// Make a schedule. `Invalid` when the id is taken, or the timetable or the zone is wrong, or
    /// the timetable has no slot in sight. Its first slot is the first after now: a new
    /// schedule never fires for the past.
    fn create_schedule(&self, schedule: NewSchedule) -> Result<Schedule, JobError>;

    /// Make a schedule, or bring the one with this id to the definition given (the call of code
    /// that declares its schedules at start-up, on every process, every time). The pause and the
    /// cursor stay as they are, unless the timetable or the zone changed: then the cursor
    /// restarts from now.
    fn declare_schedule(&self, schedule: NewSchedule) -> Result<Schedule, JobError>;

    fn schedule(&self, id: &str) -> Result<Option<Schedule>, JobError>;

    /// Every schedule, by id.
    fn schedules(&self) -> Result<Vec<Schedule>, JobError>;

    /// Stop a schedule from firing. Slots that pass meanwhile are not caught up on resume.
    fn pause_schedule(&self, id: &str, by: &str, reason: &str) -> Result<(), JobError>;

    /// Let a schedule fire again from its next slot after now.
    fn resume_schedule(&self, id: &str) -> Result<(), JobError>;

    /// Remove a schedule and its fire log. Jobs it already enqueued stay.
    fn delete_schedule(&self, id: &str) -> Result<(), JobError>;

    /// The scheduler's step. For up to `limit` unpaused schedules whose next slot is due and that
    /// no other scheduler holds at this moment: enqueue one job for the latest due slot (or skip
    /// it, by the schedule's policy), log it and move the cursor past now, in one transaction.
    /// Any number of processes may call it as often as they like.
    fn fire_due(&self, limit: usize) -> Result<Vec<Fire>, JobError>;

    /// The handled slots of a schedule, newest first.
    fn fires(&self, id: &str, limit: usize) -> Result<Vec<Fire>, JobError>;
}
