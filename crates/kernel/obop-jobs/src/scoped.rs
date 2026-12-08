//! A module's own view of the job store (D100 Decision 12, J04 and J07): the handle a native
//! module is given to enqueue its work and read its own job state, the context its handlers see,
//! and the namespace rule that keeps one module out of another's queues.
//!
//! **The namespace rule.** A module's queues are named after the module: the queue is the
//! module's id itself, or starts with the id and a dot (`visits`, `visits.reminders`). The kind is
//! free within the queue, so the pair (queue, kind) of a handler belongs to exactly one module.
//! The id of a schedule a module declares starts with the id and a dot as well
//! (`visits.daily`), so that a module's declaration never rewrites a schedule of another module
//! or one a person made under another name. Module ids are lowercase letters, digits and
//! underscores (D98), and the dot is not one of them, so `feed` never owns `feed_x.a`.
//!
//! **What is enforced, and where.** [`ModuleJobs`] refuses an enqueue into, and a read of, a queue
//! outside the namespace, and answers a job or a schedule of another module as not found. A
//! module's handlers are bound to queues of its namespace (the build refuses another), and the
//! runner claims only the queues it has handlers for, so a module's handler is never handed
//! another module's job. A handler sees its job through [`HandlerCtx`], which has no way to the
//! store. A native module is trusted code that runs in obop's process (D98, threat model): these
//! checks keep a module's own mistakes inside its namespace; they are not a sandbox against a
//! module that sets out to break them.

use crate::plan::{check_name, clean_text};
use crate::runner::JobCtx;
use crate::schedule::{check_schedule, first_slot};
use crate::{
    Claim, Enqueued, Fire, Job, JobError, JobStore, Ms, NewJob, NewSchedule, QueueStats, Run,
    Schedule, State,
};
use serde_json::Value;
use std::sync::Arc;

/// Whether `name` (a queue) is in the namespace of the module `module`: the id itself, or the id
/// and a dot followed by more.
pub fn in_namespace(module: &str, name: &str) -> bool {
    !module.is_empty()
        && (name == module
            || name
                .strip_prefix(module)
                .is_some_and(|rest| rest.len() > 1 && rest.starts_with('.')))
}

/// Whether `id` (a schedule) is a schedule id of the module `module`: the id, a dot and more.
pub fn is_schedule_of(module: &str, id: &str) -> bool {
    in_namespace(module, id) && id != module
}

/// The most handlers and the most schedules one module may declare. A module that needs more is
/// doing something the record did not foresee; the limits keep a mistake (a loop that declares a
/// schedule per record) from reaching the store.
pub const MAX_MODULE_HANDLERS: usize = 64;
pub const MAX_MODULE_SCHEDULES: usize = 64;

fn outside(module: &str, what: &str, name: &str) -> JobError {
    JobError::Invalid(format!(
        "the {what} {name:?} is not in the namespace of the module {module}: it must be {module} or start with \"{module}.\""
    ))
}

/// Check one handler a module declares: valid names, and the queue in the module's namespace.
pub fn check_module_handler(module: &str, queue: &str, kind: &str) -> Result<(), JobError> {
    check_name("queue", queue)?;
    check_name("kind", kind)?;
    if !in_namespace(module, queue) {
        return Err(outside(module, "queue", queue));
    }
    Ok(())
}

/// Check one schedule a module declares, as the store would when it is declared, plus the
/// namespace rule for its id and its queue. `now` is the time the first slot is looked for from:
/// a timetable with no slot in the next twelve years is refused.
pub fn check_module_schedule(module: &str, s: &NewSchedule, now: Ms) -> Result<(), JobError> {
    let p = check_schedule(s)?;
    if !is_schedule_of(module, &s.id) {
        return Err(JobError::Invalid(format!(
            "the schedule id {:?} is not in the namespace of the module {module}: it must start with \"{module}.\"",
            s.id
        )));
    }
    if !in_namespace(module, &s.queue) {
        return Err(outside(module, "queue", &s.queue));
    }
    first_slot(&p.timetable, &p.zone, now, now).map(drop)
}

/// Where a [`ModuleJobs`] finds the store: the host attaches one after the app is made (`obop
/// serve` with the job schema installed), so the handle asks each time and says the store is not
/// started until then.
pub type StoreSource = Arc<dyn Fn() -> Option<Arc<dyn JobStore>> + Send + Sync>;

/// A module's handle to the job store: its own queues, its own schedules, nothing else.
#[derive(Clone)]
pub struct ModuleJobs {
    module: String,
    source: StoreSource,
}

impl std::fmt::Debug for ModuleJobs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleJobs")
            .field("module", &self.module)
            .finish_non_exhaustive()
    }
}

impl ModuleJobs {
    /// The handle of `module` over the store `source` gives. For obop's own app; a module is
    /// handed one in its context.
    pub fn new(module: &str, source: StoreSource) -> ModuleJobs {
        ModuleJobs {
            module: module.to_string(),
            source,
        }
    }

    /// The handle of `module` over one store. For tests.
    pub fn over(module: &str, store: Arc<dyn JobStore>) -> ModuleJobs {
        ModuleJobs::new(module, Arc::new(move || Some(store.clone())))
    }

    /// The id of the module this handle belongs to.
    pub fn module(&self) -> &str {
        &self.module
    }

    /// Whether `queue` is one of this module's queues.
    pub fn owns_queue(&self, queue: &str) -> bool {
        in_namespace(&self.module, queue)
    }

    fn store(&self) -> Result<Arc<dyn JobStore>, JobError> {
        (self.source)().ok_or_else(|| {
            JobError::Unavailable(
                "the job store is not started on this instance (D100): `obop migrate jobs`, then a process with a jobs role"
                    .into(),
            )
        })
    }

    fn own(&self, queue: &str) -> Result<(), JobError> {
        check_name("queue", queue)?;
        if self.owns_queue(queue) {
            Ok(())
        } else {
            Err(outside(&self.module, "queue", queue))
        }
    }

    /// Put a job in one of the module's queues. The job must carry an idempotency key
    /// (`NewJob::key`): a second enqueue with the same key in the same queue creates nothing and
    /// answers the first job's id with `created = false`, so a module that enqueues again after a
    /// crash or a retry does not double its work.
    pub fn enqueue(&self, job: NewJob) -> Result<Enqueued, JobError> {
        self.own(&job.queue)?;
        if job.key.as_deref().is_none_or(str::is_empty) {
            return Err(JobError::Invalid(
                "a module's job needs an idempotency key (NewJob::key)".into(),
            ));
        }
        self.store()?.enqueue(job)
    }

    /// A job of one of the module's queues; `None` for a job that does not exist and for a job of
    /// another module (the two answers are the same on purpose).
    pub fn job(&self, id: &str) -> Result<Option<Job>, JobError> {
        Ok(self.store()?.get(id)?.filter(|j| self.owns_queue(&j.queue)))
    }

    /// The attempts of one of the module's jobs, oldest first. `NotFound` for a job of another
    /// module, as for one that does not exist.
    pub fn history(&self, id: &str) -> Result<Vec<Run>, JobError> {
        let store = self.store()?;
        match store.get(id)? {
            Some(j) if self.owns_queue(&j.queue) => store.history(id),
            _ => Err(JobError::NotFound),
        }
    }

    /// Jobs of one of the module's queues (and of one state, when given), the most recently
    /// changed first; `limit` is 1 to 1,000. Each carries its state, its attempts and its last
    /// error, and [`Job::last_error_class`] says whether that error may pass on a retry.
    pub fn jobs(
        &self,
        queue: &str,
        state: Option<State>,
        limit: usize,
    ) -> Result<Vec<Job>, JobError> {
        self.own(queue)?;
        self.store()?.jobs(state, Some(queue), limit)
    }

    /// The job of `kind` in one of the module's queues that finished as done most recently.
    pub fn last_done(&self, queue: &str, kind: &str) -> Result<Option<Job>, JobError> {
        self.own(queue)?;
        self.store()?.last_done(queue, kind)
    }

    /// The module's queues that have a job or a pause row, by name, with their counts.
    pub fn queues(&self) -> Result<Vec<QueueStats>, JobError> {
        Ok(self
            .store()?
            .stats()?
            .into_iter()
            .filter(|q| self.owns_queue(&q.queue))
            .collect())
    }

    /// The schedules that put jobs in the module's queues, by id, each with its next slot
    /// (`next_slot_ms`), its last handled slot and whether it is paused.
    pub fn schedules(&self) -> Result<Vec<Schedule>, JobError> {
        Ok(self
            .store()?
            .schedules()?
            .into_iter()
            .filter(|s| self.owns_queue(&s.queue))
            .collect())
    }

    /// The handled slots of one of those schedules, newest first. `NotFound` for a schedule of
    /// another module, as for one that does not exist.
    pub fn fires(&self, schedule_id: &str, limit: usize) -> Result<Vec<Fire>, JobError> {
        let store = self.store()?;
        match store.schedule(schedule_id)? {
            Some(s) if self.owns_queue(&s.queue) => store.fires(schedule_id, limit),
            _ => Err(JobError::NotFound),
        }
    }
}

/// What a module's handler sees of the job it runs: the job, its payload, the lease, and whether
/// to stop. It has no way to the store: a handler reads and enqueues through its module's
/// [`ModuleJobs`], which keeps it in its namespace.
pub struct HandlerCtx<'a> {
    inner: &'a JobCtx<'a>,
}

impl<'a> HandlerCtx<'a> {
    /// For obop's own runner.
    pub fn new(inner: &'a JobCtx<'a>) -> HandlerCtx<'a> {
        HandlerCtx { inner }
    }

    /// The job, as it was when it was claimed: queue, kind, payload, attempts, last error.
    pub fn job(&self) -> &Job {
        self.inner.job()
    }

    pub fn payload(&self) -> &Value {
        self.inner.payload()
    }

    /// The claim: the job, the fence and the end of the lease.
    pub fn claim(&self) -> &Claim {
        self.inner.claim()
    }

    /// Whether another process now holds the job. The handler should stop: its result is dropped.
    pub fn lease_lost(&self) -> bool {
        self.inner.lease_lost()
    }

    /// Whether the process is shutting down. A handler that can stop early returns
    /// `Outcome::More` with its cursor.
    pub fn stopping(&self) -> bool {
        self.inner.stopping()
    }

    /// Renew the lease now, before a long step. The runner renews it at a third of its length
    /// anyway.
    pub fn extend(&self) -> Result<Ms, JobError> {
        self.inner.extend()
    }
}

/// The reason of a failed attempt whose handler panicked, from the panic's payload: its message,
/// at most 300 characters.
pub fn panic_reason(p: &(dyn std::any::Any + Send)) -> String {
    let t = p
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".into());
    clean_text(&format!(
        "the handler panicked: {}",
        t.chars().take(300).collect::<String>()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_namespace_is_the_id_or_the_id_and_a_dot() {
        assert!(in_namespace("feed", "feed"));
        assert!(in_namespace("feed", "feed.notices"));
        assert!(in_namespace("feed", "feed.a.b"));
        assert!(!in_namespace("feed", "feed."));
        assert!(!in_namespace("feed", "feed_x"));
        assert!(!in_namespace("feed", "feed_x.a"));
        assert!(!in_namespace("feed", "feeds"));
        assert!(!in_namespace("feed", "fee"));
        assert!(!in_namespace("feed", "other.feed"));
        assert!(!in_namespace("feed", "feed:x"));
        assert!(!in_namespace("", "x"));
        assert!(is_schedule_of("feed", "feed.daily"));
        assert!(!is_schedule_of("feed", "feed"));
        assert!(!is_schedule_of("feed", "feedx.daily"));
    }

    #[test]
    fn a_module_handler_and_schedule_are_checked_against_the_namespace() {
        assert!(check_module_handler("feed", "feed", "pull").is_ok());
        assert!(check_module_handler("feed", "feed.notices", "pull").is_ok());
        assert!(check_module_handler("feed", "other", "pull").is_err());
        assert!(check_module_handler("feed", "feed", "Bad Kind").is_err());
        let now = 1_700_000_000_000;
        let ok = NewSchedule::new("feed.hourly", "feed", "pull", "@hourly");
        assert!(check_module_schedule("feed", &ok, now).is_ok());
        let foreign_id = NewSchedule::new("other.hourly", "feed", "pull", "@hourly");
        assert!(check_module_schedule("feed", &foreign_id, now).is_err());
        let bare_id = NewSchedule::new("feed", "feed", "pull", "@hourly");
        assert!(check_module_schedule("feed", &bare_id, now).is_err());
        let foreign_queue = NewSchedule::new("feed.hourly", "other", "pull", "@hourly");
        assert!(check_module_schedule("feed", &foreign_queue, now).is_err());
        let bad_cron = NewSchedule::new("feed.x", "feed", "pull", "61 * * * *");
        assert!(check_module_schedule("feed", &bad_cron, now).is_err());
        let bad_zone = NewSchedule::new("feed.x", "feed", "pull", "@daily").zone("Mars/Crater");
        assert!(check_module_schedule("feed", &bad_zone, now).is_err());
        let never = NewSchedule::new("feed.x", "feed", "pull", "0 0 30 2 *");
        assert!(check_module_schedule("feed", &never, now).is_err());
    }

    #[test]
    fn a_handle_without_a_store_says_the_store_is_not_started() {
        let h = ModuleJobs::new("feed", Arc::new(|| None));
        let e = h
            .enqueue(NewJob::new("feed", "pull", serde_json::json!({})).key("k"))
            .unwrap_err();
        assert!(matches!(e, JobError::Unavailable(_)), "{e}");
        // The namespace is checked before the store is asked.
        let e = h
            .enqueue(NewJob::new("other", "pull", serde_json::json!({})).key("k"))
            .unwrap_err();
        assert!(matches!(e, JobError::Invalid(_)), "{e}");
    }

    #[test]
    fn the_panic_reason_holds_the_message() {
        let p: Box<dyn std::any::Any + Send> = Box::new("boom");
        assert_eq!(panic_reason(&*p), "the handler panicked: boom");
        let p: Box<dyn std::any::Any + Send> = Box::new(String::from("bang"));
        assert_eq!(panic_reason(&*p), "the handler panicked: bang");
        let p: Box<dyn std::any::Any + Send> = Box::new(7u8);
        assert_eq!(panic_reason(&*p), "the handler panicked: no message");
    }
}
