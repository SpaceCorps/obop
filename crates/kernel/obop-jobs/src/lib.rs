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
//! What this crate does not do yet, and where it goes (D100): schedules in a time zone (J2), the
//! worker pool, process roles, graceful shutdown and the Jobs page (J3), and the move of the
//! connector queue onto it (J4). Nothing in the server calls it.
//!
//! Delivery is at least once. A handler whose side effect cannot be made safe to repeat must make
//! it idempotent itself; a handler that writes to PostgreSQL calls [`PgJobs::guard`] in the same
//! transaction as its write.

mod clock;
mod pg;
mod plan;
mod sqlite;
mod types;

#[cfg(test)]
mod conformance;
#[cfg(test)]
mod pg_tests;
#[cfg(test)]
mod sqlite_tests;

pub use clock::{Clock, Jitter, ManualClock, Options, SystemClock};
pub use pg::{Grants, PgJobs, schema_digest, schema_sql};
pub use plan::backoff_delay_ms;
pub use sqlite::SqliteJobs;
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

    /// Put a dead job back in its queue, now, with a fresh failure budget. Refused for a job that
    /// is not dead.
    fn revive(&self, id: &str) -> Result<(), JobError>;

    /// Stop claims from a queue. It still takes enqueues; running jobs finish.
    fn pause(&self, queue: &str, by: &str, reason: &str) -> Result<(), JobError>;

    fn resume(&self, queue: &str) -> Result<(), JobError>;

    /// Every queue that has a job or a pause row, by name.
    fn stats(&self) -> Result<Vec<QueueStats>, JobError>;
}
