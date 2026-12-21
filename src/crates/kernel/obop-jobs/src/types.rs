//! The types of the job store (D100).

use serde_json::Value;
use std::fmt;
use std::time::Duration;

/// Milliseconds since the Unix epoch, the unit of every time in a job.
pub type Ms = u64;

/// The longest payload, as serialised JSON.
pub const MAX_PAYLOAD_BYTES: usize = 256 * 1024;
/// The longest stored reason or error text, in characters.
pub const MAX_TEXT_CHARS: usize = 1_000;
/// The longest `Retry-After` that is honoured; a longer one is cut to this.
pub const MAX_RETRY_AFTER_MS: u64 = 24 * 3_600_000;
/// How far ahead a `Blocked` job may be parked.
pub const MAX_BLOCK_MS: u64 = 7 * 24 * 3_600_000;
/// The shortest and the longest lease.
pub const MIN_LEASE_MS: u64 = 1_000;
pub const MAX_LEASE_MS: u64 = 24 * 3_600_000;
/// The most jobs one claim takes.
pub const MAX_CLAIM: usize = 1_000;
/// Jitter never takes off more than this many thousandths of a backoff.
pub const MAX_JITTER_PER_MILLE: u32 = 200;

/// Why a store call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum JobError {
    /// The caller no longer holds the job: another process took it (a higher fence), or it is
    /// not running. Nothing was changed; the caller must stop work on it.
    LeaseLost,
    /// No such job (or schedule).
    NotFound,
    /// The request itself is wrong (a bad name, a payload that is too large, a job that is not
    /// dead being revived). Retrying it unchanged fails again.
    Invalid(String),
    /// The database refused or did not answer. The message never holds a connection URL.
    Unavailable(String),
}

impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JobError::LeaseLost => {
                f.write_str("the job lease was lost: another holder has the job")
            }
            JobError::NotFound => f.write_str("no such job or schedule"),
            JobError::Invalid(m) => write!(f, "invalid job request: {m}"),
            JobError::Unavailable(m) => write!(f, "the job store is unavailable: {m}"),
        }
    }
}

impl std::error::Error for JobError {}

/// The state of a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum State {
    Queued,
    Running,
    Done,
    Dead,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Queued => "queued",
            State::Running => "running",
            State::Done => "done",
            State::Dead => "dead",
        }
    }

    pub(crate) fn parse(s: &str) -> Result<State, JobError> {
        match s {
            "queued" => Ok(State::Queued),
            "running" => Ok(State::Running),
            "done" => Ok(State::Done),
            "dead" => Ok(State::Dead),
            other => Err(JobError::Unavailable(format!(
                "a job has the unknown state {other:?}"
            ))),
        }
    }
}

/// How long to wait before the retry that follows failure number `n`: `base * factor^(n-1)`, at
/// most `max`, then shortened by jitter. Kept on each job, so that a change of the defaults does
/// not move jobs that are already queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backoff {
    pub base_ms: u64,
    pub factor: u32,
    pub max_ms: u64,
}

impl Default for Backoff {
    /// 5 s, then 20 s, 80 s, about 5 min, 21 min, 85 min, then 2 h at most.
    fn default() -> Self {
        Backoff {
            base_ms: 5_000,
            factor: 4,
            max_ms: 2 * 3_600_000,
        }
    }
}

impl Backoff {
    pub(crate) fn check(&self) -> Result<(), JobError> {
        if self.base_ms == 0 || self.base_ms > MAX_BLOCK_MS {
            return Err(JobError::Invalid(
                "the backoff base must be 1 ms to 7 days".into(),
            ));
        }
        if !(1..=10).contains(&self.factor) {
            return Err(JobError::Invalid(
                "the backoff factor must be 1 to 10".into(),
            ));
        }
        if self.max_ms < self.base_ms || self.max_ms > MAX_BLOCK_MS {
            return Err(JobError::Invalid(
                "the backoff cap must be at least the base and at most 7 days".into(),
            ));
        }
        Ok(())
    }
}

/// A job to enqueue.
#[derive(Debug, Clone, PartialEq)]
pub struct NewJob {
    pub queue: String,
    pub kind: String,
    pub payload: Value,
    /// Unique within the queue for as long as the job row exists (Decision 3).
    pub key: Option<String>,
    /// When to run; `None` is now.
    pub run_at_ms: Option<Ms>,
    /// How many failed attempts end in a dead letter (1 to 100).
    pub max_attempts: u32,
    /// Higher runs first.
    pub priority: i32,
    pub backoff: Backoff,
}

impl NewJob {
    pub fn new(queue: &str, kind: &str, payload: Value) -> NewJob {
        NewJob {
            queue: queue.into(),
            kind: kind.into(),
            payload,
            key: None,
            run_at_ms: None,
            max_attempts: 5,
            priority: 0,
            backoff: Backoff::default(),
        }
    }

    pub fn key(mut self, key: &str) -> NewJob {
        self.key = Some(key.into());
        self
    }

    pub fn run_at(mut self, ms: Ms) -> NewJob {
        self.run_at_ms = Some(ms);
        self
    }

    pub fn max_attempts(mut self, n: u32) -> NewJob {
        self.max_attempts = n;
        self
    }

    pub fn priority(mut self, p: i32) -> NewJob {
        self.priority = p;
        self
    }

    pub fn backoff(mut self, b: Backoff) -> NewJob {
        self.backoff = b;
        self
    }
}

/// What `enqueue` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enqueued {
    pub id: String,
    /// `false` when the idempotency key already named a job: that job's id is returned and
    /// nothing was created.
    pub created: bool,
}

/// A job as the store holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub id: String,
    pub queue: String,
    pub kind: String,
    pub key: Option<String>,
    pub payload: Value,
    pub state: State,
    pub priority: i32,
    pub run_at_ms: Ms,
    /// Attempts started so far.
    pub attempts: u32,
    /// Failed attempts since the last progress (`More`) or revive.
    pub failures: u32,
    pub max_attempts: u32,
    pub backoff: Backoff,
    /// Counts the claims of this job. A holder's writes name the fence it was given.
    pub fence: u64,
    pub lease_owner: String,
    pub lease_until_ms: Ms,
    pub last_error: String,
    pub dead_reason: String,
    pub created_ms: Ms,
    pub updated_ms: Ms,
    pub finished_ms: Ms,
}

impl Job {
    /// The class of the last failure the job had: `Permanent` when it was dead-lettered by a
    /// permanent failure, `Retriable` when its last failure was one that may succeed on a retry (a
    /// retriable failure, a lease that ran out, retries exhausted), `None` when it never failed.
    /// Derived from the stored texts; nothing new is stored.
    pub fn last_error_class(&self) -> Option<RetryClass> {
        if self.state == State::Dead && self.dead_reason.starts_with(crate::plan::PERMANENT_PREFIX)
        {
            Some(RetryClass::Permanent)
        } else if !self.last_error.is_empty() || self.state == State::Dead {
            Some(RetryClass::Retriable)
        } else {
            None
        }
    }
}

/// A job taken under a lease. Every write of the holder names `fence`.
#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    pub job: Job,
    pub fence: u64,
    pub owner: String,
    pub lease_until_ms: Ms,
}

impl Claim {
    pub fn id(&self) -> &str {
        &self.job.id
    }
}

/// Can a retry succeed?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RetryClass {
    /// Maybe: a timeout, a 5xx, a rate limit, a lock. Retried with backoff until the maximum.
    Retriable,
    /// No: the input is invalid, the provider refused for good, a rule was broken. Dead-lettered
    /// at once.
    Permanent,
}

/// How a holder ends an attempt.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Outcome {
    /// The work is finished.
    Done,
    /// Progress was made and more remains: back to the queue after `after` (at most 7 days, as
    /// for `Blocked`), with a new payload (the next cursor) when one is given. The failure count
    /// restarts.
    More {
        payload: Option<Value>,
        after: Duration,
    },
    /// The job cannot run now for a reason outside itself (a gate is closed, a provider said to
    /// come back later). Back to the queue at `until_ms` (at most 7 days ahead); no failure.
    Blocked { until_ms: Ms, reason: String },
    /// The attempt failed.
    Failed {
        class: RetryClass,
        reason: String,
        /// A server's `Retry-After`, honoured as a floor and cut to 24 hours.
        retry_after: Option<Duration>,
    },
}

impl Outcome {
    pub fn retriable(reason: &str) -> Outcome {
        Outcome::Failed {
            class: RetryClass::Retriable,
            reason: reason.into(),
            retry_after: None,
        }
    }

    pub fn permanent(reason: &str) -> Outcome {
        Outcome::Failed {
            class: RetryClass::Permanent,
            reason: reason.into(),
            retry_after: None,
        }
    }

    /// Adds a server's `Retry-After` to a failure; other outcomes are returned unchanged.
    pub fn retry_after(self, wait: Duration) -> Outcome {
        match self {
            Outcome::Failed {
                class,
                reason,
                retry_after: _,
            } => Outcome::Failed {
                class,
                reason,
                retry_after: Some(wait),
            },
            other => other,
        }
    }
}

/// What `complete` did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Settled {
    Done,
    Requeued { run_at_ms: Ms },
    Dead { reason: String },
}

/// One attempt of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub attempt: u32,
    pub fence: u64,
    pub owner: String,
    pub started_ms: Ms,
    /// 0 while the attempt is open.
    pub ended_ms: Ms,
    /// `running`, `done`, `more`, `blocked`, `retry`, `dead` or `lease_expired`.
    pub outcome: String,
    pub error: String,
    /// When the next attempt is due, for `more`, `blocked` and `retry`.
    pub next_run_ms: Ms,
}

/// The state of a queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueStats {
    pub queue: String,
    pub paused: bool,
    pub pause_reason: String,
    pub queued: u64,
    pub running: u64,
    pub done: u64,
    pub dead: u64,
    /// The run time of the oldest queued job.
    pub oldest_queued_ms: Option<Ms>,
}
