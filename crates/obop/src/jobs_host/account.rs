//! A job handler that acts as a named account (D100 Decision 13): the runner's side.
//!
//! For each job of a handler made with `JobHandler::acting_as`, before the handler runs:
//!
//! 1. A job that a schedule made (its key is `schedule:<id>:<slot>`, J2) must come from a schedule
//!    that the handler's module declares, and the job must be what that declaration makes: the
//!    same queue, kind and payload, and the stored schedule of that id must still be a declared
//!    one (`declared`), not one a person made with `schedule.create` (group `jobs.admin`) after
//!    deleting the declared row with `schedule.delete`. So holding `jobs.admin` is not a way to
//!    run code as an account one does not hold, nor to give the account's job an input or a
//!    timetable of one's own.
//! 2. The account is read from the instance's accounts (`Auth::try_principal`): it must exist, be
//!    enabled and hold no administrative group. A store that does not answer is a retriable
//!    failure; anything else is permanent, with the reason, and the attempt does not run.
//!
//! The handler then runs with a `JobAccount`, which reads the account again at each call. After
//! the attempt the security log gets one line, `job_ran_as`, with the job, the attempt, the
//! number of calls and refusals; an attempt that was refused, or that lost its account on the
//! way, gets `job_account_refused` with the reason, and an attempt that lost its account ends as a
//! permanent failure whatever the handler answered.

use crate::App;
use crate::build::NativeJobs;
use obop_jobs::{HandlerCtx, JobCtx, NewSchedule, Outcome, RetryClass};
use obop_native::{JobAccount, JobHandler};
use obop_storage::Backend;
use std::collections::BTreeMap;
use std::sync::Arc;

/// How an account's name becomes its principal: the instance's accounts, read at each call.
type Resolve = dyn Fn(&str) -> Result<Option<obop_commands::Principal>, String> + Send + Sync;

/// The resolver of the app: `Auth::try_principal` over the app's store. A disabled account holds
/// no principal (`Ok(None)`), as for its sessions.
pub(crate) fn resolver(app: &App) -> Arc<Resolve> {
    let auth = Arc::new(obop_auth::Auth::new(app.store.backend()));
    Arc::new(move |name: &str| auth.try_principal(name))
}

/// The schedule a job came from, when its key says it was made by one (`schedule:<id>:<slot>`).
fn schedule_of(key: Option<&str>) -> Option<&str> {
    let rest = key?.strip_prefix("schedule:")?;
    let (id, slot) = rest.rsplit_once(':')?;
    slot.parse::<u64>().ok().map(|_| id)
}

/// Whether a job that the schedule `id` made is the module's own: the module declares that
/// schedule, the job is what the declaration makes (queue, kind, payload), and the stored schedule
/// is still a declared one. A schedule a person made under the id of a declared one (after
/// deleting it) is a row with `declared = false`; a job it made before the scheduler declared the
/// row again carries the person's payload or queue and kind. A store that does not answer is
/// retriable.
fn check_schedule(
    declared: &BTreeMap<String, NewSchedule>,
    job: &JobCtx<'_>,
    id: &str,
) -> Result<(), (RetryClass, String)> {
    let perm = |why: String| Err((RetryClass::Permanent, format!("not run: {why}")));
    let Some(want) = declared.get(id) else {
        return perm(format!(
            "the schedule {id} made it, and the module does not declare that schedule; a job that acts as an account comes from the module's own schedules or its own enqueue"
        ));
    };
    let j = job.job();
    if want.queue != j.queue || want.kind != j.kind || want.payload != j.payload {
        return perm(format!(
            "the schedule {id} made it, and the job is not what the module's declaration of that schedule makes (queue, kind or payload differ): a schedule made by a command under that name is not the module's"
        ));
    }
    match job.store().schedule(id) {
        Err(e) => Err((
            RetryClass::Retriable,
            format!("not run: the schedule {id} could not be read: {e}"),
        )),
        Ok(None) => perm(format!(
            "the schedule {id} that made it no longer exists; it runs again when the build declares it"
        )),
        Ok(Some(s)) if !s.declared => perm(format!(
            "the schedule {id} that made it was made by a command, not declared by the module"
        )),
        Ok(Some(_)) => Ok(()),
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The run of one job of a handler that acts as `account`.
pub(crate) fn run(
    m: &NativeJobs,
    handler: &JobHandler,
    account: &str,
    declared: &BTreeMap<String, NewSchedule>,
    resolve: &Arc<Resolve>,
    log: &Arc<dyn Backend>,
    job: &JobCtx<'_>,
) -> Outcome {
    let j = job.job();
    let what = format!(
        "job {} ({}/{}, attempt {}) of the module {}",
        j.id, j.queue, j.kind, j.attempts, m.module
    );
    let actor = format!("job:{}", j.id);
    let refuse = |class: RetryClass, why: String| {
        obop_commands::audit::record_event(
            &**log,
            now_secs(),
            account,
            "job_account_refused",
            &actor,
            &format!("{what} as {account}: {why}"),
        );
        match class {
            RetryClass::Permanent => Outcome::permanent(&why),
            _ => Outcome::retriable(&why),
        }
    };
    if let Some(id) = schedule_of(j.key.as_deref())
        && let Err((class, why)) = check_schedule(declared, job, id)
    {
        return refuse(class, why);
    }
    let handle = match JobAccount::open(account, &j.id, m.ctx.dispatcher.clone(), resolve.clone()) {
        Ok(h) => h,
        Err((class, why)) => return refuse(class, format!("not run: {why}")),
    };
    let outcome = handler.run_as(&m.ctx, &HandlerCtx::new(job), &handle);
    let used = handle.used();
    let detail = format!(
        "{what} ran as {account}: {} call(s), {} refused",
        used.calls, used.refused
    );
    obop_commands::audit::record_event(&**log, now_secs(), account, "job_ran_as", &actor, &detail);
    match used.lost {
        Some(why) => refuse(
            RetryClass::Permanent,
            format!("stopped: the account could no longer act during the attempt: {why}"),
        ),
        None => outcome,
    }
}
