//! Stopping a turn (D119, PROPOSED): `ai.stop` marks the turn that runs in a chat, and the turn reads
//! the mark before each call to the model and while it waits for one. The mark is an expiring entry of
//! the shared store that names the turn, so it holds across processes and never stops a later one.
//!
//! A step whose tools are running is finished and kept, because a change that is half told is worse
//! than one that was made: a stop keeps the next step from starting. The turn then ends like any
//! other that has no answer, with a message that says so and what had changed by then.

use crate::chat;
use crate::llm::{Allowance, Llm, LlmError, LlmReply, LlmRequest};
use obop_storage::{Backend, fault};

/// What the chat says of a turn that the person stopped.
pub const STOPPED_NOTICE: &str = "You stopped this answer.";

fn stop_key(session: &str) -> String {
    format!("ai:turn:stop:{session}")
}

/// Ask the turn that runs in `session` to stop. `false`: none is running.
pub fn ask(b: &dyn Backend, session: &str) -> Result<bool, String> {
    let Some(turn) = chat::running_turn(b, session)? else {
        return Ok(false);
    };
    b.kv_put(&stop_key(session), &turn, Some(chat::LEASE_TTL_MS))?;
    Ok(true)
}

/// Whether `turn` of `session` was asked to stop. A store that cannot say is no reason to stop, and
/// the question leaves no mark on the request (what the turn writes next rests on nothing read here).
pub fn asked(b: &dyn Backend, session: &str, turn: &str) -> bool {
    fault::allow(|| b.kv_get(&stop_key(session)))
        .ok()
        .flatten()
        .is_some_and(|t| t == turn)
}

/// The model of a turn that can be stopped: every call is given up when `stopped` says so.
pub struct Stoppable<'a> {
    pub model: &'a dyn Llm,
    pub stopped: &'a (dyn Fn() -> bool + Send + Sync),
}

impl Llm for Stoppable<'_> {
    fn complete(&self, req: &LlmRequest) -> Result<LlmReply, LlmError> {
        self.model.complete_unless(req, self.stopped)
    }

    fn endpoint_host(&self) -> Option<String> {
        self.model.endpoint_host()
    }

    fn allowance(&self) -> Option<Allowance> {
        self.model.allowance()
    }
}
