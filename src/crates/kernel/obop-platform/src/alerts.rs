//! Lines the operator reads in the control plane's log about Stripe events.
//!
//! An `ALERT obop-platform: ...` line is a thing someone has to look at (a webhook that was
//! refused, a payment that needs a refund). An `info` line is only a note. Neither ever carries
//! a body, a header, a secret or a customer's data: the reason class and, where the operator
//! needs it to find the thing in Stripe's dashboard, a Stripe object id.

use std::cell::RefCell;

thread_local! {
    /// The lines this thread keeps for a test that asked for them with [`keep`]. `None` in a
    /// server, which keeps nothing: the lines go to stderr and nowhere else.
    static KEPT: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

/// A line the operator must see: `ALERT obop-platform: <what>`. The line as written is given
/// back, for a caller that keeps its own copy (the recovery threads, which are not the test thread).
pub(crate) fn alert(what: &str) -> String {
    emit(format!("ALERT obop-platform: {what}"))
}

/// A note that is not an alarm: `platform: <what>`.
pub(crate) fn info(what: &str) {
    emit(format!("platform: {what}"));
}

fn emit(line: String) -> String {
    // One line, whatever the text carried (a Stripe id is signed data, but never trust a log).
    let line: String = line.chars().filter(|c| !c.is_control()).collect();
    eprintln!("{line}");
    KEPT.with(|k| {
        if let Some(lines) = k.borrow_mut().as_mut() {
            lines.push(line.clone());
        }
    });
    line
}

/// Start keeping this thread's lines, from now on, for [`take`]. Only the tests read them.
#[allow(dead_code)]
pub(crate) fn keep() {
    KEPT.with(|k| *k.borrow_mut() = Some(Vec::new()));
}

/// The lines this thread has written since [`keep`] or the last call to this function.
#[allow(dead_code)]
pub(crate) fn take() -> Vec<String> {
    KEPT.with(|k| {
        k.borrow_mut()
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    })
}
