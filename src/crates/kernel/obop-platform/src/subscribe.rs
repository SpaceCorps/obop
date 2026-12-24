//! A free trial becomes a paid plan in place, with everything that is in it (D115, on the payments
//! of D114; `docs/DEPLOY.md` "A trial that becomes a plan").
//!
//! The person picks a plan on the card of the trial and pays on Stripe's page. The page and the
//! payment are those of every other instance (`pay`, `settle`): the record names the one page that
//! can be paid, a finished page puts its subscription on the record, and what Stripe says of that
//! subscription *now* decides what becomes of the trial ([`judge_trial`]). Until the money is there
//! the trial is what it was: a page that is closed, left open or given up changes nothing, and
//! neither does a payment that fails. When it is paid, one write under the instance lock makes the
//! record a plan (its end is cleared, the plan is set, and the settings the service still has to
//! get are written down as owed), and a thread makes the AI key and hands it to the running service
//! (`Provisioner::configure`: the same image and the same database, started again with the plan's
//! settings).
//!
//! Three things on the record keep that right when a step is late or lost:
//!
//! * `checkout_until`: the page may still be paid. The trial is not deleted before then, even when
//!   its time is up. A page takes a payment for an hour and can only be opened while the trial
//!   lives, so opening pages is not a way to keep a trial for ever.
//! * `payment_until`: Stripe says that a payment is on its way (a bank debit takes days). The trial
//!   is kept for it, at most [`PAYMENT_ON_ITS_WAY_SECS`] past its end.
//! * `settings_due`: the service does not have the settings of its plan yet. The reconciler tries
//!   again until it has them, at the waits of a paid set-up. The instance and its data are never
//!   taken down for it.
//!
//! One instance has one subscription and one page. Another page is made only when the one before
//! it is over, so two tabs cannot both be paid; a second subscription that comes all the same (a
//! link somebody made by hand) is ended and flagged for a refund, as for any other instance.

use crate::alerts::told;
use crate::keys::{number, raw, text};
use crate::pay::{self, Finished, has_ended, with_id};
use crate::plans::{self, Plan};
use crate::settle::{KEPT_CHANGING, ROUNDS, Terms, Verdict, failed_payment};
use crate::{Instance, Platform, TABLE, billing, recovery, status_of, trial};
use obop_storage::Fields;
use obop_stripe_read::{Page, Standing, Subscription};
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

/// Whether the service still has to get the settings of its plan.
fn settings_owed(f: &Fields) -> bool {
    f.get("settings_due").and_then(J::as_bool) == Some(true)
}

/// Whether the record is a free trial's.
pub(crate) fn is_trial(f: &Fields) -> bool {
    text(f, "plan") == plans::TRIAL
}

/// Whether the record is a free trial that runs, so that a payment makes it a plan. One whose
/// deletion failed half way is not: there may be no service and no data left to sell.
pub(crate) fn can_be_bought(f: &Fields) -> bool {
    is_trial(f) && status_of(f) == "running"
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

/// Until when a trial is kept whose payment failed at `at`: a day from then, and no longer than for
/// a payment that is on its way.
pub(crate) fn time_to_pay_again(f: &Fields, at: u64) -> u64 {
    (at + AFTER_A_FAILED_PAYMENT_SECS).min(number(f, "trial_ends_at") + PAYMENT_ON_ITS_WAY_SECS)
}

/// The plan that was bought with the paid subscription `sub` on a trial: the one its price stands
/// for, when an invoice that charged for it is paid. When that cannot be said (the subscription
/// was moved to another price before it was read, or the price is not what the plan table says),
/// it is the plan the page was opened for, and never a dearer one than the price stands for.
/// `None` when the price is none of the plans': whoever pays for something else, on a link with
/// the reference of the trial, has bought no plan.
fn plan_bought(f: &Fields, sub: &Subscription, t: &Terms) -> Option<&'static Plan> {
    let sold = t.sold?;
    if t.right && sub.price_is_paid() {
        return Some(sold);
    }
    let chosen = plans::plan(text(f, "checkout_plan"))?;
    Some(if sold.price_eur < chosen.price_eur {
        sold
    } else {
        chosen
    })
}

/// What the subscription on the record of a free trial makes of it. `settle::judge` does this for
/// everything else; a trial is another thing, because it runs without a payment: only money that
/// is there changes it, and one that is not paid for is never suspended or past due.
pub(crate) fn judge_trial(id: &str, f: &Fields, sub: &Subscription, t: &Terms, v: &mut Verdict) {
    let ends = number(f, "trial_ends_at");
    let mut waits = None;
    let for_nothing = |v: &mut Verdict| {
        v.set("refund_due", true);
        v.set("refund_for", with_id(text(f, "refund_for"), &sub.id));
        v.set("refund_flagged_at", t.at);
    };
    match sub.standing() {
        Standing::Unknown => return,
        Standing::Paid if !can_be_bought(f) => {
            if text(f, "billing_sync") != "cancel" {
                v.set("billing_sync", "cancel");
                v.set("billing_sync_since", t.at);
                for_nothing(v);
                v.alert(told::PAID_FOR_NOTHING, format!(
                    "payment for a trial that is {}, the subscription is being cancelled, refund due (instance {id}, subscription {})",
                    status_of(f),
                    sub.id
                ));
            }
        }
        Standing::Paid => match plan_bought(f, sub, t) {
            Some(plan) => {
                v.set("plan", plan.id);
                for k in [
                    "trial_ends_at",
                    "payment_until",
                    "checkout_until",
                    "settings_attempts",
                    "next_attempt_at",
                    "billing_sync_since",
                ] {
                    v.set(k, 0u64);
                }
                v.set("checkout_plan", "");
                // A cancellation that a failed payment left to do belongs to a payment that is no
                // longer the last word.
                v.set("billing_sync", "");
                v.set("settings_due", true);
                // Said at once, so that a page that asks now goes on asking until they are there.
                v.set("phase", SETTING_UP_THE_PLAN);
                v.bought = Some(plan);
            }
            None => {
                // It is kept, as for a payment that is on its way, until somebody has looked at it;
                // when it goes all the same, its subscription ends and the refund is flagged.
                v.set("payment_until", ends + PAYMENT_ON_ITS_WAY_SECS);
                v.alert(told::PAID_AT_ANOTHER_PRICE, format!(
                    "the free trial of instance {id} has a paid subscription ({}) at a price that is none of the plans': it stays a trial; look at it in Stripe",
                    sub.id
                ));
            }
        },
        // The money is on its way: the trial goes on as it was, and is kept for it.
        Standing::Waiting => {
            v.set("payment_until", ends + PAYMENT_ON_ITS_WAY_SECS);
            waits = t.sold.or_else(|| plans::plan(text(f, "checkout_plan")));
        }
        // It did not come. The subscription is ended, and the person can pay in another way.
        Standing::Late | Standing::Stopped => {
            if text(f, "billing_sync") != "cancel" {
                v.set("billing_sync", "cancel");
                v.set("billing_sync_since", t.at);
                v.set("payment_until", time_to_pay_again(f, t.at));
                let (told, what) = failed_payment(id, true);
                v.alert(told, what);
            }
        }
        // Nothing brings it back. The id goes, so that nothing later cancels or renews it. When it
        // was paid before it ended, the person paid for nothing.
        Standing::Ended => {
            v.set("stripe_subscription", "");
            v.set(
                "ended_subscriptions",
                with_id(text(f, "ended_subscriptions"), &sub.id),
            );
            v.set("billing_sync", "");
            v.set("billing_sync_since", 0u64);
            v.set("payment_until", time_to_pay_again(f, t.at));
            if sub.paid.is_some() {
                for_nothing(v);
                v.alert(told::PAID_FOR_NOTHING, format!(
                    "the free trial of instance {id} was paid for and the subscription ended before it became a plan, refund due (subscription {})",
                    sub.id
                ));
            }
        }
    }
    v.set("pending_plan", waits.map_or("", |p| p.id));
    v.set(
        "pending_pay",
        if waits.is_some() { "on_its_way" } else { "" },
    );
}

impl Platform {
    /// Open Stripe's payment page for the plan `plan_id` on the trial `id` and answer its address:
    /// the page that is open already when it is for that plan, else a new one, after the one before
    /// it was closed. Nothing changes on the trial but the page it names and the time its deletion
    /// waits for it. The account's instance count must fit the plan, as for a new instance.
    pub fn subscribe(
        self: &Arc<Self>,
        token: &str,
        id: &str,
        plan_id: &str,
    ) -> Result<String, String> {
        let neutral = |e: String| {
            eprintln!(
                "platform: no payment page could be had for the trial of instance {id}: {}",
                recovery::redact(&e)
            );
            pay::PAYMENT_NOT_STARTED.to_string()
        };
        for _ in 0..ROUNDS {
            let (i, mut f) = self.owned(token, id)?;
            let b = self.billing().ok_or("billing is not set up")?;
            let plan = plans::plan(plan_id).ok_or("choose a plan: solo, team or business")?;
            if !is_trial(&f) {
                return Err(HAS_A_PLAN.into());
            }
            if i.status != "running" {
                return Err(NOT_RUNNING.into());
            }
            let subscription = text(&f, "stripe_subscription");
            if !subscription.is_empty() {
                // A page was finished. What became of the payment is Stripe's to say.
                self.settle(id).map_err(neutral)?;
                let (_, g) = self.owned(token, id)?;
                if !is_trial(&g) || text(&g, "stripe_subscription") != subscription {
                    continue;
                }
                if text(&g, "billing_sync") != "cancel" {
                    return Err(PAYMENT_ON_ITS_WAY.into());
                }
                // It failed. Its subscription ends before another one is bought.
                if !self.cancel_subscription(id) {
                    return Err(crate::BILLING_UNAVAILABLE.into());
                }
                continue;
            }
            // A page that is still open does not count here: it would let the next one be opened,
            // and that one the next.
            let now = self.clock();
            if now >= number(&f, "trial_ends_at").max(number(&f, "payment_until")) {
                return Err(TRIAL_IS_OVER.into());
            }
            let all: Vec<Instance> = self
                .backend
                .list(TABLE)?
                .iter()
                .map(|(other, f)| Instance::from_fields(other, f))
                .collect();
            crate::room_for(&all, &i.owner, plan)?;
            self.may_sell(plan, pay::PAYMENT_NOT_STARTED)?;
            let page = text(&f, "stripe_checkout").to_string();
            if !page.is_empty() {
                let mut seen = b.session(&page).map_err(neutral)?;
                if let Some(s) = seen.as_ref().filter(|s| s.page == Page::Open) {
                    if text(&f, "checkout_plan") == plan.id
                        && text(&f, "checkout_sync") != "expire"
                        && let Some(url) = &s.url
                    {
                        return Ok(url.clone());
                    }
                    // The person chose another plan. The page before it is closed first, so there
                    // are never two that could both be paid.
                    seen = b.expire(&page).map_err(neutral)?;
                }
                match seen {
                    // It was finished, a moment ago perhaps: what was bought on it counts.
                    Some(s) if s.page == Page::Complete => {
                        self.page_finished(id, &Finished::of(&s), false)
                            .map_err(neutral)?;
                        let (_, g) = self.owned(token, id)?;
                        let over = is_trial(&g)
                            && text(&g, "stripe_subscription").is_empty()
                            && has_ended(&g, &s.subscription);
                        if !over {
                            continue;
                        }
                        f = g;
                    }
                    Some(s) if s.page != Page::Expired => {
                        return Err(neutral("the page is in a state that says nothing".into()));
                    }
                    _ => {}
                }
            }
            // Two clicks in one minute ask for the same page. Its end is part of what Stripe is
            // asked, so it is the same for both, too.
            let minute = now / 60;
            let closes = minute * 60 + PAGE_SECS;
            let back = b.public_url();
            let before = if page.is_empty() { "first" } else { &page };
            let c = b
                .checkout(&billing::CheckoutRequest {
                    instance_id: id.to_string(),
                    plan: plan.id,
                    success_url: format!("{back}/app/?checkout=plan&instance={id}"),
                    cancel_url: format!("{back}/app/?checkout=kept&instance={id}"),
                    key: format!("obop-checkout-{id}-{}-{before}-{minute}", plan.id),
                    expires_at: Some(closes),
                })
                .map_err(neutral)?;
            let kept = self.keep_page_of_a_trial(id, &f, &c.id, plan, closes);
            if !matches!(kept, Ok(true)) {
                // Somebody was faster: another click, a payment, a deletion. The page is closed
                // unless it is the very one the record has now; its address was given to nobody.
                let same = self
                    .backend
                    .get(TABLE, id)
                    .ok()
                    .flatten()
                    .is_some_and(|f| text(&f, "stripe_checkout") == c.id);
                if !same {
                    let _ = b.expire(&c.id);
                }
                kept.map_err(neutral)?;
            }
            // The next round reads the page that the record has and gives its address.
        }
        Err(KEPT_CHANGING.into())
    }

    /// Write the page `page`, which takes a payment for `plan` until `closes`, on the record `f` of
    /// a trial, before anybody gets its address. False when the record moved on.
    fn keep_page_of_a_trial(
        &self,
        id: &str,
        f: &Fields,
        page: &str,
        plan: &Plan,
        closes: u64,
    ) -> Result<bool, String> {
        let mut p = Fields::new();
        for (k, v) in [
            ("stripe_checkout", J::from(page)),
            ("checkout_at", J::from(self.clock())),
            ("checkout_plan", J::from(plan.id)),
            ("checkout_until", J::from(closes + LATE_EVENT_SECS)),
            ("checkout_sync", J::from("")),
            ("checkout_sync_since", J::from(0u64)),
        ] {
            p.insert(k.into(), v);
        }
        let expect =
            ["status", "plan", "stripe_subscription", "stripe_checkout"].map(|k| (k, raw(f, k)));
        self.patch_if(id, &p, &expect)
    }

    /// Stripe says that nobody can pay on the page of the trial `f` any more, and that nobody did:
    /// the trial does not wait for it, and Stripe is not asked about it again.
    pub(crate) fn page_of_a_trial_is_over(&self, id: &str, f: &Fields) -> Result<(), String> {
        let mut p = Fields::new();
        p.insert("stripe_checkout".into(), J::from(""));
        p.insert("checkout_sync".into(), J::from(""));
        for k in ["checkout_sync_since", "checkout_until"] {
            p.insert(k.into(), J::from(0u64));
        }
        p.insert("stripe_checked_at".into(), J::from(self.clock()));
        let expect = ["status", "plan", "stripe_checkout"].map(|k| (k, raw(f, k)));
        self.patch_if(id, &p, &expect).map(|_| ())
    }

    /// Whether the subscription `new`, which a finished page brought to the trial `f`, takes the
    /// place of the one on the record: money that is there counts, and not the money of a bank
    /// debit that may come. The one that waits is ended at Stripe first, or the person would have
    /// two; a Stripe that does not answer fails the event, which is sent again.
    pub(crate) fn pays_before_the_other(
        &self,
        id: &str,
        f: &Fields,
        new: &str,
    ) -> Result<bool, String> {
        if !can_be_bought(f) {
            return Ok(false);
        }
        let b = self.billing().ok_or("billing is not set up")?;
        let paid = |sub: &str| -> Result<bool, String> {
            Ok(b.subscription(sub)?
                .is_some_and(|s| s.standing() == Standing::Paid))
        };
        let held = text(f, "stripe_subscription");
        if paid(held)? || !paid(new)? {
            return Ok(false);
        }
        b.cancel(held)?;
        // Its money may have come in the last moment. It takes nothing more now.
        if b.subscription(held)?.is_some_and(|s| s.paid.is_some())
            && self.flag_refund(id, held, None)?
        {
            self.alert(told::PAID_FOR_NOTHING, format!(
                "money came for a subscription that was over, refund due (instance {id}, subscription {held})"
            ));
        }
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
                    self.alert(told::PLAN_SETTINGS_WAIT, format!(
                        "paid instance {id} still has the settings of a free trial after {n} attempts (no AI key, or a key its service does not have, and no mail or calls to other services); it runs with its data and is tried again: {e}"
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
        let plan = plans::plan(text(&f, "plan")).ok_or("the plan is unknown")?;
        self.set_phase(id, SETTING_UP_THE_PLAN);
        // With no AI proxy there is no key to hand over. What the instance may call from now on
        // changes all the same (D117).
        let mut vars = match self.llm() {
            Some(llm) => self
                .make_key(id, &f, plan, &*llm, &["running", "past_due"])?
                .vars(),
            None => Vec::new(),
        };
        vars.extend(trial::state_env(&f).into_iter().map(|(k, v)| (k, v, false)));
        // The person sees one text for all of it: what the provisioner reports is about a service.
        let alive = |_: &str| self.set_phase(id, SETTING_UP_THE_PLAN);
        self.provisioner
            .configure(text(&f, "slug"), text(&f, "external_id"), &vars, &alive)
    }
}
