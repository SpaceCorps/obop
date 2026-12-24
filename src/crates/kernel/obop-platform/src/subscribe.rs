//! A free trial becomes a paid plan in place, with everything that is in it (D115;
//! `docs/DEPLOY.md` "A trial that becomes a plan").
//!
//! The person picks a plan on the card of the trial and pays on Stripe's page. The trial is what it
//! was until a signed event of Stripe says that the money is there: a page that is closed, left
//! open or given up changes nothing, and neither does a payment that fails. When it is paid, one
//! write under the instance lock makes the record a plan (its end is cleared, the subscription and
//! the plan are set, and the settings the service still has to get are written down as owed), and a
//! thread makes the AI key and hands it to the running service (`Provisioner::configure`: the same
//! image and the same database, started again with the plan's settings).
//!
//! Three things on the record keep that right when a step is late or lost:
//!
//! * `checkout_until`: a page may still be paid. The trial is not deleted before then, even when
//!   its time is up. A page takes a payment for an hour and can only be opened while the trial
//!   lives, so opening pages is not a way to keep a trial for ever.
//! * `payment_until`: Stripe says that a payment is on its way (a bank debit takes days). The trial
//!   is kept for it, at most [`PAYMENT_ON_ITS_WAY_SECS`] past its end.
//! * `settings_due`: the service does not have the settings of its plan yet. The reconciler tries
//!   again until it has them, at the waits of a paid set-up. The instance and its data are never
//!   taken down for it.
//!
//! One instance has one subscription. A second page that is paid as well (two tabs) is ended and
//! flagged for a refund, as a payment for a deleted instance is.

use crate::{Instance, Outcome, Platform, TABLE, billing, plans, recovery, status_of};
use obop_storage::{Fields, LockGuard};
use serde_json::Value as J;
use std::sync::Arc;

/// How long the payment page of a trial takes a payment. Stripe allows 30 minutes to 24 hours.
pub const PAGE_SECS: u64 = 3_600;
/// How long after its page has closed a trial is still kept: the event that says it was paid can
/// come a little later than the payment.
pub const LATE_EVENT_SECS: u64 = 3_600;
/// How long past its end a trial is kept, at most, for a payment that Stripe says is on its way.
pub const PAYMENT_ON_ITS_WAY_SECS: u64 = recovery::AWAITING_PAYMENT_WITH_SUBSCRIPTION_MAX_AGE_SECS;
/// How long a trial that is past its end is kept after such a payment failed, so that the person
/// can pay in another way.
pub const AFTER_A_FAILED_PAYMENT_SECS: u64 = 86_400;

/// What a person reads when a trial cannot become a plan now. The sign-up app has a rule for each
/// (`web/apps/platform/src/serverMessage.ts`), so a change here is a change there.
pub const HAS_A_PLAN: &str = "this instance already has a plan";
pub const NOT_RUNNING: &str = "only a free trial that is running can become a plan";
pub const PAYMENT_ON_ITS_WAY: &str = "a payment for this instance is already on its way; it becomes your plan when the payment arrives";
pub const TRIAL_IS_OVER: &str = "this free trial has ended";
/// The phase text while the service gets the settings of its plan.
pub const SETTING_UP_THE_PLAN: &str = "Setting up your plan";

fn text<'a>(f: &'a Fields, k: &str) -> &'a str {
    f.get(k).and_then(J::as_str).unwrap_or("")
}

fn number(f: &Fields, k: &str) -> u64 {
    f.get(k).and_then(J::as_u64).unwrap_or(0)
}

/// Whether the service still has to get the settings of its plan.
fn settings_owed(f: &Fields) -> bool {
    f.get("settings_due").and_then(J::as_bool) == Some(true)
}

/// Whether the record is a free trial's.
pub(crate) fn is_trial(f: &Fields) -> bool {
    text(f, "plan") == plans::TRIAL
}

/// When the deletion of a trial is due: its end, or later while a payment for it may still come.
/// 0 for a record that is not a trial with an end.
pub(crate) fn kept_until(f: &Fields) -> u64 {
    let ends = number(f, "trial_ends_at");
    if ends == 0 || !is_trial(f) {
        return 0;
    }
    ends.max(number(f, "payment_until"))
        .max(number(f, "checkout_until"))
}

/// What a completed payment page, or the invoice behind it, says about a trial.
pub(crate) struct Payment<'a> {
    pub customer: &'a str,
    pub subscription: &'a str,
    /// The money is there. A bank debit completes the page days before that.
    pub paid: bool,
    /// The plan the page was for, when the event names one.
    pub plan: Option<&'a str>,
}

impl Platform {
    /// Open Stripe's payment page for the plan `plan_id` on the trial `id` and answer its address.
    /// Nothing changes on the trial but the time its deletion waits for the page. The account's
    /// instance count must fit the plan, as for a new instance.
    pub fn subscribe(
        self: &Arc<Self>,
        token: &str,
        id: &str,
        plan_id: &str,
    ) -> Result<String, String> {
        let (i, f) = self.owned(token, id)?;
        let billing = self.billing().ok_or("billing is not set up")?;
        let plan = plans::plan(plan_id).ok_or("choose a plan: solo, team or business")?;
        // The subscription of a payment that failed is ended before another one is bought.
        if is_trial(&f) && text(&f, "billing_sync") == "cancel" && !self.cancel_subscription(id) {
            return Err(crate::BILLING_UNAVAILABLE.into());
        }
        let now = self.clock();
        let page = {
            let _held = self.backend.lock("platform.instances")?;
            let all = self.backend.list(TABLE)?;
            let f = all
                .iter()
                .find(|(other, _)| other == id)
                .map(|(_, f)| f)
                .ok_or("no such instance")?;
            if !is_trial(f) {
                return Err(HAS_A_PLAN.into());
            }
            if status_of(f) != "running" {
                return Err(NOT_RUNNING.into());
            }
            if !text(f, "stripe_subscription").is_empty() {
                return Err(PAYMENT_ON_ITS_WAY.into());
            }
            // A page that is still open does not count here: it would let the next one be opened,
            // and that one the next.
            if now >= number(f, "trial_ends_at").max(number(f, "payment_until")) {
                return Err(TRIAL_IS_OVER.into());
            }
            let all: Vec<Instance> = all
                .iter()
                .map(|(other, f)| Instance::from_fields(other, f))
                .collect();
            crate::room_for(&all, &i.owner, plan)?;
            let page = number(f, "checkout_pages") + 1;
            self.patch(
                id,
                &[
                    ("checkout_pages", J::from(page)),
                    ("checkout_plan", J::from(plan.id)),
                    ("checkout_until", J::from(now + PAGE_SECS + LATE_EVENT_SECS)),
                ],
            )?;
            page
        };
        let back = billing.public_url();
        billing
            .checkout(&billing::CheckoutRequest {
                instance_id: id.to_string(),
                plan: plan.id,
                success_url: format!("{back}/app/?checkout=plan&instance={id}"),
                cancel_url: format!("{back}/app/?checkout=kept&instance={id}"),
                page,
                expires_at: Some(now + PAGE_SECS),
            })
            .map(|c| c.url)
            .map_err(|e| {
                eprintln!(
                    "platform: Stripe refused a payment page for the trial of instance {id}: {e}"
                );
                "payment could not be started, try again in a minute".to_string()
            })
    }

    /// Stripe says something about the payment of the trial `id` (its record is `f`, read under the
    /// event lock `held`): the money is there, and the trial is a plan from now on; or it is on
    /// its way, and the trial is kept for it.
    pub(crate) fn trial_payment(
        self: &Arc<Self>,
        id: &str,
        f: &Fields,
        pay: &Payment,
        held: LockGuard,
    ) -> Result<Outcome, String> {
        let own = text(f, "stripe_subscription").to_string();
        let another = !own.is_empty() && own != pay.subscription;
        if !pay.paid {
            if another {
                // Two bank debits for one trial: the first keeps its place. Nothing was taken for
                // this one, and with its subscription ended nothing will be.
                drop(held);
                self.billing()
                    .ok_or("billing is not set up")?
                    .cancel(pay.subscription)?;
                return Ok(Outcome::Handled);
            }
            if own == pay.subscription && text(f, "billing_sync") == "cancel" {
                // The payment has failed already and its subscription is being ended: this event
                // is older than that.
                return Ok(Outcome::Handled);
            }
        }
        if status_of(f) != "running" {
            // Its deletion failed half way: there may be no service and no data left to sell.
            return self.unwanted_payment(
                id,
                pay.subscription,
                &format!("payment for a trial that is {}", status_of(f)),
                pay.paid,
                held,
            );
        }
        let held = if another {
            // The money that is here counts, and not the one that may come: that subscription ends
            // first, or the customer would have two. No lock is held while Stripe is asked. When
            // it cannot be reached the event fails and is sent again.
            drop(held);
            self.billing()
                .ok_or("billing is not set up")?
                .cancel(&own)?;
            self.event_lock(id)?
        } else {
            held
        };
        // Under the lock that a deletion and the end of a trial take: they either come first, and
        // the event finds the instance `deleting` when it is sent again, or they find a plan.
        let names = self.backend.lock("platform.instances")?;
        let f = self.backend.get(TABLE, id)?.ok_or("no such instance")?;
        if !is_trial(&f) || status_of(&f) != "running" {
            return Err("the trial changed while its payment was being written down".into());
        }
        let mut p = Fields::new();
        p.insert("stripe_subscription".into(), J::from(pay.subscription));
        if !pay.customer.is_empty() {
            p.insert("stripe_customer".into(), J::from(pay.customer));
        }
        p.insert("billing_sync".into(), J::from(""));
        if !pay.paid {
            if let Some(plan) = pay.plan {
                p.insert("checkout_plan".into(), J::from(plan));
            }
            p.insert(
                "payment_until".into(),
                J::from(number(&f, "trial_ends_at") + PAYMENT_ON_ITS_WAY_SECS),
            );
            self.backend.update(TABLE, id, &p)?;
            crate::alerts::info(
                "a payment page of a free trial completed with its payment still open: waiting",
            );
            return Ok(Outcome::Handled);
        }
        let plan = pay
            .plan
            .and_then(plans::plan)
            .or_else(|| plans::plan(text(&f, "checkout_plan")));
        let plan = plan.unwrap_or_else(|| {
            // Every page of ours names its plan, and so does the record: only a page that somebody
            // made by hand ends here. The smallest plan never gives more than was paid for.
            self.alert(format!(
                "a payment for the trial of instance {id} names no plan (subscription {}); it was put on {}: check in Stripe what was bought",
                pay.subscription,
                plans::PLANS[0].name
            ));
            &plans::PLANS[0]
        });
        let due = self.llm().is_some();
        p.insert("plan".into(), J::from(plan.id));
        for k in [
            "trial_ends_at",
            "payment_until",
            "checkout_until",
            "settings_attempts",
            "next_attempt_at",
        ] {
            p.insert(k.into(), J::from(0u64));
        }
        p.insert("settings_due".into(), J::from(due));
        // Said at once, so that a page that asks now goes on asking until the settings are there.
        p.insert(
            "phase".into(),
            J::from(if due { SETTING_UP_THE_PLAN } else { "" }),
        );
        self.backend.update(TABLE, id, &p)?;
        drop(names);
        drop(held);
        eprintln!(
            "platform: the trial of instance {id} was paid for and is on the {} plan now",
            plan.id
        );
        if due {
            self.spawn_settings(id);
        }
        Ok(Outcome::Handled)
    }

    /// The payment for the trial `id` will not come (it failed, or its subscription ended before it
    /// was paid). The trial goes on as it was. One that is past its end already is kept for a day,
    /// so that the person can pay in another way. With `cancel`, the subscription is still to be
    /// ended at Stripe; without, it is gone. False when the event is about a payment that is not
    /// the one on the record.
    pub(crate) fn trial_payment_failed(
        &self,
        id: &str,
        f: &Fields,
        subscription: &str,
        cancel: bool,
    ) -> Result<bool, String> {
        let own = text(f, "stripe_subscription");
        if own != subscription && !(own.is_empty() || subscription.is_empty()) {
            return Ok(false);
        }
        let (left, owed) = match (cancel, subscription) {
            (true, "") => (own, "cancel"),
            (true, s) => (s, "cancel"),
            (false, _) => ("", ""),
        };
        let grace = (self.clock() + AFTER_A_FAILED_PAYMENT_SECS)
            .min(number(f, "trial_ends_at") + PAYMENT_ON_ITS_WAY_SECS);
        self.patch(
            id,
            &[
                ("payment_until", J::from(grace)),
                ("stripe_subscription", J::from(left)),
                ("billing_sync", J::from(owed)),
            ],
        )?;
        Ok(true)
    }

    // ---- the settings of the plan ---------------------------------------------------------

    /// Whether the service of instance `id` (record `f`) is due to get the settings of its plan
    /// now: they are owed, nothing is working on the instance and no attempt is to wait.
    pub(crate) fn settings_are_due(&self, id: &str, f: &Fields, at: u64) -> bool {
        settings_owed(f)
            && text(f, "update_state") != "running"
            && !self.is_busy(id, f)
            && number(f, "next_attempt_at") <= at
    }

    pub(crate) fn spawn_settings(self: &Arc<Self>, id: &str) {
        let (me, id) = (self.clone(), id.to_string());
        std::thread::spawn(move || me.run_settings(&id));
    }

    /// Give the service of a trial that became a plan the plan's settings. The claim keeps two
    /// threads, two processes and an update of the instance off the same service.
    fn run_settings(self: &Arc<Self>, id: &str) {
        let Some(claim) = self.claim(id, "running") else {
            return;
        };
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.settings(id)))
            .unwrap_or_else(|_| Err("the provisioner stopped unexpectedly".into()));
        let mut p = Fields::new();
        p.insert("phase".into(), J::from(""));
        p.insert("lease_until".into(), J::from(0u64));
        match done {
            Ok(()) => {
                p.insert("settings_due".into(), J::from(false));
                p.insert("settings_attempts".into(), J::from(0u64));
                p.insert("next_attempt_at".into(), J::from(0u64));
                p.insert("failure".into(), J::from(""));
            }
            // The subscription ended, or the person deletes the instance: nobody failed. What is
            // owed stays owed, for the day the subscription is paid again.
            Err(e) if e == crate::NO_LONGER_SET_UP => {}
            Err(e) => {
                let e = recovery::redact(&e);
                let n = self
                    .backend
                    .get(TABLE, id)
                    .ok()
                    .flatten()
                    .map_or(0, |f| number(&f, "settings_attempts"))
                    + 1;
                eprintln!(
                    "platform: instance {id} did not get the settings of its plan (attempt {n}): {e}"
                );
                p.insert("settings_attempts".into(), J::from(n));
                p.insert("failure".into(), J::from(e.as_str()));
                p.insert(
                    "next_attempt_at".into(),
                    J::from(self.clock() + self.retry_policy().delay_after(n)),
                );
                // Said when the quick attempts are used up, and then about once a day.
                if n == recovery::MAX_ATTEMPTS || n > recovery::MAX_ATTEMPTS && n.is_multiple_of(32)
                {
                    self.alert(format!(
                        "paid instance {id} still has the settings of a free trial after {n} attempts (no AI key, or a key its service does not have); it runs with its data and is tried again: {e}"
                    ));
                }
            }
        }
        self.finish_record(id, &p);
        drop(claim);
        // A deletion that was asked for meanwhile found the instance taken: it goes on now.
        if let Ok(Some(f)) = self.backend.get(TABLE, id)
            && status_of(&f) == "deleting"
        {
            self.spawn_delete(id);
        }
    }

    fn settings(&self, id: &str) -> Result<(), String> {
        let f = self.backend.get(TABLE, id)?.ok_or("no such instance")?;
        if !settings_owed(&f) {
            return Ok(());
        }
        // An AI proxy that was switched off since has nothing to hand over.
        let Some(llm) = self.llm() else {
            return Ok(());
        };
        let plan = plans::plan(text(&f, "plan")).ok_or("the plan is unknown")?;
        self.set_phase(id, SETTING_UP_THE_PLAN);
        let ai = self.make_key(id, &f, plan, &*llm, &["running", "past_due"])?;
        // The person sees one text for all of it: what the provisioner reports is about a service.
        let alive = |_: &str| self.set_phase(id, SETTING_UP_THE_PLAN);
        self.provisioner.configure(
            text(&f, "slug"),
            text(&f, "external_id"),
            &ai.vars(),
            &alive,
        )
    }
}
