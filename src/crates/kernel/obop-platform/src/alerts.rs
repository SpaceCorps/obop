//! Lines the operator reads in the control plane's log about Stripe events.
//!
//! An `ALERT obop-platform: ...` line is a thing someone has to look at (a webhook that was
//! refused, a payment that needs a refund). An `info` line is only a note. Neither ever carries
//! a body, a header, a secret or a customer's data: the reason class and, where the operator
//! needs it to find the thing in Stripe's dashboard, a Stripe object id.
//!
//! An operator who has no monitoring system can have one address told of the alerts as well
//! (`OBOP_PLATFORM_ALERT_URL`, D116). It gets one of the sentences of [`told`] and never the line:
//! the ids stay in the log.

/// What the operator's address is told. Each alert names one of these.
pub(crate) mod told {
    pub(crate) const STARTED: &str = "It has started. This address is told when something needs a look, each thing once an hour at most.";
    pub(crate) const WEBHOOK_REFUSED: &str = "A webhook of Stripe was refused. If customers are paying, check the webhook secret and the Stripe key first.";
    pub(crate) const WEBHOOK_NOT_APPLIED: &str = "A webhook of Stripe arrived and could not be applied. Stripe sends it again. If this message comes again, a payment or a cancellation is waiting.";
    pub(crate) const PAID_SETUP_FAILED: &str =
        "A customer paid for an instance that could not be set up. A refund is due.";
    pub(crate) const LATE_PAYMENT: &str = "A customer paid too late: the instance is deleted or its subscription has ended. A refund is due.";
    pub(crate) const DELETION_FAILED: &str = "An instance could not be deleted. It still runs or still holds data, and a subscription behind it may still be charged.";
    pub(crate) const ACCOUNT_DELETION_WAITS: &str = "An account that was to be deleted more than a day ago is still there: one of its instances could not be taken down.";
    pub(crate) const DELAYED_PAYMENT_FAILED: &str =
        "A delayed payment failed. Nothing was set up, and the subscription is being cancelled.";
    pub(crate) const TRIAL_PAYMENT_FAILED: &str = "A delayed payment for a free trial failed. It stays a trial, and the subscription is being cancelled.";
    pub(crate) const SECOND_PAYMENT: &str = "An instance was paid for a second time. The second subscription is being ended, and a refund is due.";
    pub(crate) const PAID_FOR_NOTHING: &str =
        "Money came for a subscription that was over or bought nothing. A refund is due.";
    pub(crate) const PAID_AT_ANOTHER_PRICE: &str = "A customer paid at a price that is none of the plans'. Nothing was given for it: look at the subscription in Stripe.";
    pub(crate) const STRIPE_IS_UNCLEAR: &str = "Stripe does not know a subscription, or says of it what the control plane does not know. Check that the Stripe key is the one of the right account and mode.";
    pub(crate) const PRICE_DIFFERS: &str = "The price of a plan at Stripe is not the one it is offered for. The plan is not sold until it is.";
    pub(crate) const STRIPE_END_WAITS: &str = "A subscription or a payment page that has to be ended has waited for more than an hour: Stripe refuses it or cannot be reached.";
    pub(crate) const PLAN_SETTINGS_WAIT: &str = "A customer paid for a plan, and the instance still has the settings of a free trial. It is tried again.";
    pub(crate) const UNPAID_EXPIRED: &str = "An instance with a subscription was never paid for and has expired. Check Stripe for a payment that needs a refund.";
    pub(crate) const SERVICE_WITHOUT_INSTANCE: &str = "The hosting provider has a service that is named like an instance and belongs to none. Look at it there, and delete it if nobody needs it.";
    pub(crate) const KEY_CHANGE_WAITS: &str = "The AI key of an instance has waited for a change for more than an hour: the llmproxy refuses it or cannot be reached.";

    /// What `Platform::alert` can be about, and the word each is counted under in `/metrics`
    /// (`watch`). A webhook that is refused is counted by its result instead.
    pub(crate) const COUNTED: [(&str, &str); 16] = [
        (PAID_SETUP_FAILED, "paid_setup_failed"),
        (LATE_PAYMENT, "late_payment"),
        (SECOND_PAYMENT, "second_payment"),
        (PAID_FOR_NOTHING, "paid_for_nothing"),
        (PAID_AT_ANOTHER_PRICE, "paid_at_another_price"),
        (DELAYED_PAYMENT_FAILED, "delayed_payment_failed"),
        (TRIAL_PAYMENT_FAILED, "trial_payment_failed"),
        (STRIPE_IS_UNCLEAR, "stripe_is_unclear"),
        (PRICE_DIFFERS, "price_differs"),
        (STRIPE_END_WAITS, "stripe_end_waits"),
        (PLAN_SETTINGS_WAIT, "plan_settings_wait"),
        (UNPAID_EXPIRED, "unpaid_expired"),
        (DELETION_FAILED, "deletion_failed"),
        (ACCOUNT_DELETION_WAITS, "account_deletion_waits"),
        (SERVICE_WITHOUT_INSTANCE, "service_without_instance"),
        (KEY_CHANGE_WAITS, "key_change_waits"),
    ];
}

#[cfg(test)]
thread_local! {
    /// The lines this thread keeps for a test that asked for them with [`keep`].
    static KEPT: std::cell::RefCell<Option<Vec<String>>> =
        const { std::cell::RefCell::new(None) };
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
    #[cfg(test)]
    KEPT.with(|k| {
        if let Some(lines) = k.borrow_mut().as_mut() {
            lines.push(line.clone());
        }
    });
    line
}

/// Start keeping this thread's lines, from now on, for [`take`].
#[cfg(test)]
pub(crate) fn keep() {
    KEPT.with(|k| *k.borrow_mut() = Some(Vec::new()));
}

/// The lines this thread has written since [`keep`] or the last call to this function.
#[cfg(test)]
pub(crate) fn take() -> Vec<String> {
    KEPT.with(|k| {
        k.borrow_mut()
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    })
}
