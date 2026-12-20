//! Lines the operator reads in the control plane's log about Stripe events.
//!
//! An `ALERT obop-platform: ...` line is a thing someone has to look at (a webhook that was
//! refused, a payment that needs a refund). An `info` line is only a note. Neither ever carries
//! a body, a header, a secret or a customer's data: the reason class and, where the operator
//! needs it to find the thing in Stripe's dashboard, a Stripe object id.

/// A line the operator must see: `ALERT obop-platform: <what>`.
pub(crate) fn alert(what: &str) {
    emit(format!("ALERT obop-platform: {what}"));
}

/// A note that is not an alarm: `platform: <what>`.
pub(crate) fn info(what: &str) {
    emit(format!("platform: {what}"));
}

fn emit(line: String) {
    // One line, whatever the text carried (a Stripe id is signed data, but never trust a log).
    let line: String = line.chars().filter(|c| !c.is_control()).collect();
    eprintln!("{line}");
    #[cfg(test)]
    LINES.with(|l| l.borrow_mut().push(line));
}

#[cfg(test)]
thread_local! {
    static LINES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The lines this thread has written since the last call (tests only).
#[cfg(test)]
pub(crate) fn take() -> Vec<String> {
    LINES.with(|l| std::mem::take(&mut *l.borrow_mut()))
}
