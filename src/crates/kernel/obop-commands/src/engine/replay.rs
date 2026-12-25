//! The guards of the single commands, run again for each row of a bulk write (D103).
//!
//! `bulk_create`, `bulk_upsert` and `bulk_delete` write the records of one model in one call. A
//! module protects its records with guards on `create`, `update` and `delete` (the signing package
//! refuses them to everyone but an administrator, the mileage package keeps its points to the
//! device that made them, the generated guards of D48, D77 and D89 refuse a governed move, a
//! frozen or a numbered record, and a record that is referred to). A bulk command that skipped
//! them would be a way round every one of those rules. So the dispatcher hands the guards of the
//! single commands to the handler for the length of the call, and the handler runs the right one
//! for each row, with the row as the input of that command: a row is refused exactly where the
//! same write by itself would be.
//!
//! A model whose `create`, `update` or `delete` is wrapped (`Dispatcher::around`, a `screen`) or is
//! bound to a handler of the module's own, which the bulk path would not run, refuses the bulk
//! command that would write it: the bulk command fails closed. The one exception is a
//! `bulk_create` that its module guards, wraps or screens itself: that code answers for the rows.

use super::unit::R;
use crate::{Guarded, Principal, Value, Verdict};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// What a bulk write of one model needs of the dispatcher: who calls, the guards of the single
/// commands and the single commands that the bulk path cannot stand in for.
pub(crate) struct Replay {
    pub principal: Principal,
    /// The guard of the single commands the bulk command stands in for, by command name.
    pub guards: HashMap<&'static str, Arc<Guarded>>,
    /// The single commands of the model that are wrapped or have a handler of the module's own.
    pub wrapped: Vec<&'static str>,
}

impl Replay {
    /// Run the guard of the single command `command` (`create`, `update` or `delete`) on `input`,
    /// as the dispatcher would for a call of that command. No guard is no objection.
    pub fn guard(&self, command: &'static str, input: &Value) -> R<Verdict> {
        match self.guards.get(command) {
            Some(g) => (g.guard)(&self.principal, input),
            None => Ok(Verdict::default()),
        }
    }

    /// The reason a bulk command that writes through `commands` is refused, if one of them cannot
    /// be stood in for.
    pub fn refusal(&self, model: &str, bulk: &str, commands: &[&'static str]) -> Option<String> {
        let c = commands.iter().find(|c| self.wrapped.contains(c))?;
        Some(format!(
            "{model}.{bulk} is not available: {model}.{c} is wrapped by its module or handled by it, \
             and a bulk call would skip that; use {model}.{c} for each record"
        ))
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<Replay>>> = const { RefCell::new(None) };
}

/// Ends the replay of [`enter`] when it is dropped.
#[must_use = "the replay is only available while the scope is alive"]
pub(crate) struct Scope {
    before: Option<Rc<Replay>>,
}

/// Make `replay` available to the handler this thread runs until the scope is dropped.
pub(crate) fn enter(replay: Replay) -> Scope {
    let before = CURRENT.with(|c| c.borrow_mut().replace(Rc::new(replay)));
    Scope { before }
}

impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.with(|c| *c.borrow_mut() = self.before.take());
    }
}

/// The replay of the call in progress, or `None` for a handler that was not started by the
/// dispatcher.
pub(crate) fn current() -> Option<Rc<Replay>> {
    CURRENT.with(|c| c.borrow().clone())
}
