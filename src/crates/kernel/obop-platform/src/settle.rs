//! What Stripe says *now* decides what an instance is (D114; audit BIL4 to BIL7, PRX8).
//!
//! An event of Stripe only says where to look. Stripe sends events late, twice and in any order,
//! and two of one second cannot be told apart, so nothing is concluded from what an event says a
//! thing was. The subscription is read from Stripe when an event arrives, and again from time to
//! time without one (`compare`), and the record is made to say what was read (`settle`).
//!
//! **Two readings never mix.** The record carries a number, `stripe_seq`, that every reading
//! raises by one, also one that finds nothing to change. A reading notes the number, asks Stripe
//! with no lock held, and is written only while the number is still the one it noted, in one
//! compare-and-set with everything it means. One that lost is thrown away and Stripe is asked
//! again. So a reading that is written began after the one before it was written, and an older
//! answer never comes after a newer one, however slow it was.
//!
//! **What a reading means** is one function (`judge`), so a late event, a repeated one, a click
//! and the comparison all come to the same result:
//!
//! * Money that arrived starts an instance, or brings a suspended one back. A live subscription
//!   whose money is on its way (a bank debit) keeps what is there and gives nothing new.
//! * A failed payment makes the instance `past_due`. It keeps running, and its AI for some days
//!   (`OBOP_PAST_DUE_AI_DAYS`, PROPOSED); then the AI key is blocked until the money comes.
//! * A subscription that is over, unpaid or paused suspends the instance and blocks its key.
//! * A cheaper plan counts at once. A dearer one counts when an invoice that charged for it is
//!   paid, whoever asked for it: the sign-up app, the API or Stripe's customer portal.
//! * A free trial runs without a payment, so only money that is there changes it: it becomes the
//!   plan that was bought, in place (`subscribe::judge_trial`).

use crate::alerts::told;
use crate::billing::Billing;
use crate::keys::{number, raw, text};
use crate::pay::{Finished, has_ended, with_id};
use crate::plans::{self, Plan};
use crate::{Outcome, Platform, TABLE, recovery, status_of, subscribe};
use obop_storage::Fields;
use obop_stripe_read::{Page, Price, Standing, Subscription};
use serde_json::Value as J;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

/// Days a `past_due` instance keeps its AI unless the operator sets another number.
pub const PAST_DUE_AI_DAYS: u64 = 7;
const DAY: u64 = 86_400;

/// How often an instance that waits for its payment is compared with Stripe, and any other one
/// that has a subscription. Events do the work; this catches the ones that never came.
pub(crate) const COMPARE_WAITING_SECS: u64 = 15 * 60;
pub(crate) const COMPARE_SECS: u64 = 6 * 3600;
/// Instances one pass of the timer compares, so that a long list never holds up the rest of it.
const COMPARE_AT_MOST: usize = 50;
/// Questions Stripe may leave unanswered in one pass before the pass gives up.
const COMPARE_FAILURES: usize = 3;

/// Readings that may lose to another one before the caller is told to try again.
pub(crate) const ROUNDS: usize = 12;

/// What a caller is told that lost every round.
pub(crate) const KEPT_CHANGING: &str =
    "the instance changed while the change was being made; try again";

/// What a reading makes of a record.
#[derive(Default)]
pub(crate) struct Verdict {
    patch: Fields,
    /// The change of the AI key that goes with it.
    key: Option<&'static str>,
    /// The money is there: the set-up starts.
    start: bool,
    /// The money is there for a free trial that runs: it is on this plan now.
    pub bought: Option<&'static Plan>,
    /// What the operator has to hear once it is written, and what the operator's address is told
    /// (`alerts::told`).
    alert: Option<(&'static str, String)>,
}

impl Verdict {
    pub(crate) fn set(&mut self, k: &str, v: impl Into<J>) {
        self.patch.insert(k.into(), v.into());
    }

    pub(crate) fn alert(&mut self, told: &'static str, what: String) {
        self.alert = Some((told, what));
    }
}

/// What `judge` knows besides the record and the subscription.
pub(crate) struct Terms {
    /// The plan the subscription's price stands for.
    pub sold: Option<&'static Plan>,
    /// That price is what the plan table says it should be.
    pub right: bool,
    /// The plan of a change that waits for its payment.
    next: Option<&'static Plan>,
    /// Now.
    pub at: u64,
    /// Seconds a `past_due` instance keeps its AI.
    grace: u64,
    /// The service of a free trial that becomes a plan has settings to get.
    pub settings: bool,
}

/// The text of the alert about a delayed payment that failed before anything was bought: an
/// instance that was never made, or a free `trial` that goes on as it was. What the operator's
/// address is told of it comes first.
pub(crate) fn failed_payment(id: &str, trial: bool) -> (&'static str, String) {
    let (told, what) = if trial {
        (
            told::TRIAL_PAYMENT_FAILED,
            "the instance stays a free trial",
        )
    } else {
        (told::DELAYED_PAYMENT_FAILED, "nothing is provisioned")
    };
    let line = format!(
        "a delayed payment failed, {what} and the subscription is being cancelled (instance {id})"
    );
    (told, line)
}

/// What the subscription, as Stripe has it now, makes of the record `f` of instance `id`.
fn judge(id: &str, f: &Fields, sub: &Subscription, t: &Terms) -> Verdict {
    let mut v = Verdict::default();
    let status = status_of(f);
    let standing = sub.standing();
    v.set("stripe_says", sub.status.as_str());
    if standing == Standing::Unknown {
        return v;
    }
    if standing == Standing::Paid
        && let Some(end) = sub.period_end
        && end > number(f, "paid_until")
    {
        v.set("paid_until", end);
    }
    if subscribe::is_trial(f) {
        subscribe::judge_trial(id, f, sub, t, &mut v);
        return v;
    }

    // ---- the status ----
    let nothing_made = text(f, "url").is_empty();
    let became = match (status, standing) {
        ("awaiting_payment", Standing::Paid) if t.sold.is_none() => {
            v.alert(told::PAID_AT_ANOTHER_PRICE, format!(
                "instance {id} waits for its payment and its subscription ({}) is paid at a price that is none of the plans': nothing is started; look at it in Stripe",
                sub.id
            ));
            status
        }
        ("awaiting_payment", Standing::Paid) => "provisioning",
        // The payment failed, or the subscription stopped before it was ever paid. It is ended,
        // and the person can pay again.
        ("awaiting_payment", Standing::Late | Standing::Stopped) => {
            if text(f, "billing_sync") != "cancel" {
                v.set("billing_sync", "cancel");
                v.set("billing_sync_since", t.at);
                let (told, what) = failed_payment(id, false);
                v.alert(told, what);
            }
            status
        }
        // Nothing was ever running to suspend. The id goes, so that nothing later cancels or
        // renews a subscription that is gone, and the status stays: a suspended record is one
        // the timer never ends, and this one gives its name back after the 48 hours of an unpaid
        // instance. When it was paid before it ended, the person paid for nothing.
        ("awaiting_payment", Standing::Ended) => {
            v.set("stripe_subscription", "");
            v.set(
                "ended_subscriptions",
                with_id(text(f, "ended_subscriptions"), &sub.id),
            );
            v.set("billing_sync", "");
            v.set("billing_sync_since", 0u64);
            if sub.paid.is_some() {
                v.set("refund_due", true);
                v.set("refund_for", with_id(text(f, "refund_for"), &sub.id));
                v.set("refund_flagged_at", t.at);
                v.alert(told::PAID_FOR_NOTHING, format!(
                    "instance {id} was paid for and its subscription ended before anything was set up, refund due (subscription {})",
                    sub.id
                ));
            }
            status
        }
        ("running", Standing::Late) => "past_due",
        ("past_due", Standing::Paid | Standing::Waiting) => "running",
        // Its payments stopped before it was made, so there is nothing to bring back: it is set
        // up, with every attempt a new instance has.
        ("suspended", Standing::Paid) if nothing_made => {
            v.set("provision_attempts", 0u64);
            "provisioning"
        }
        ("suspended", Standing::Paid) => "running",
        // A set-up that was given up ends its subscription itself: that is the end it wanted.
        ("failed", Standing::Stopped | Standing::Ended) if nothing_made => status,
        (
            "provisioning" | "running" | "past_due" | "failed",
            Standing::Stopped | Standing::Ended,
        ) => "suspended",
        _ => status,
    };
    let held = f.get("ai_held").and_then(J::as_bool).unwrap_or(false);
    let (mut block, mut unblock) = (false, false);
    if became != status {
        v.set("status", became);
        if became == "provisioning" {
            v.start = true;
            // The money has come: a cancellation that a failed delayed payment left to do belongs
            // to a payment that is no longer the last word, and must not end the subscription
            // that was just paid for.
            v.set("billing_sync", "");
            v.set("billing_sync_since", 0u64);
        } else {
            // Nothing is set up from any of the others: the hash chosen for the administrator of
            // the instance has nothing left to do.
            v.set("admin_hash", "");
        }
        if became == "suspended" {
            v.set("suspended_at", t.at);
            block = true;
        }
        // Only money leads on from `suspended`. A set-up that begins anew replaces the key, but one
        // that was still under way ends with the key that was blocked, so it is opened here too.
        unblock = status == "suspended" || (status == "past_due" && held && became == "running");
    }
    // What a `past_due` instance keeps: its AI, for the days the operator gives it.
    let since = match number(f, "past_due_since") {
        s if became != "past_due" => {
            if s > 0 {
                v.set("past_due_since", 0u64);
            }
            0
        }
        s if s == 0 || status != "past_due" => {
            v.set("past_due_since", t.at);
            t.at
        }
        s => s,
    };
    let hold = became == "past_due" && t.at >= since + t.grace;
    if hold != held {
        v.set("ai_held", hold);
        if became == "past_due" {
            block = hold;
            unblock = !hold;
        }
    }

    // ---- the plan ----
    let (mut wanted, mut plan) = (None, plans::plan(text(f, "plan")));
    let mut changed = false;
    if !matches!(standing, Standing::Ended | Standing::Stopped) {
        match (plan, t.sold) {
            (Some(have), Some(sold)) if sold.id == have.id => {}
            (Some(have), Some(sold)) if sold.price_eur < have.price_eur => {
                plan = Some(sold);
                changed = true;
            }
            (_, Some(sold)) if standing == Standing::Paid && t.right && sub.price_is_paid() => {
                plan = Some(sold);
                changed = true;
            }
            (_, sold) => wanted = sold,
        }
        if t.next.is_some() && t.next.map(|p| p.id) != plan.map(|p| p.id) {
            wanted = t.next;
        }
    }
    if changed && let Some(p) = plan {
        v.set("plan", p.id);
    }
    let pay = match wanted {
        None => "",
        // Stripe has an invoice for it that the person can pay on Stripe's own page.
        Some(_) if sub.pending.is_some() => "due",
        Some(_) => "on_its_way",
    };
    let wanted = wanted.map_or("", |p| p.id);
    if text(f, "pending_plan") != wanted || text(f, "pending_pay") != pay {
        v.set("pending_plan", wanted);
        v.set("pending_pay", pay);
    }

    // The strongest change of the key covers the others: an `unblock` puts the limits of the plan
    // on the key first, and a blocked key takes them when it is opened.
    v.key = if block {
        Some("block")
    } else if unblock {
        Some("unblock")
    } else if changed {
        Some("update")
    } else {
        None
    };
    v
}

impl Platform {
    /// How long a `past_due` instance keeps its AI, in days (0: not at all).
    pub fn set_past_due_ai_days(&self, days: u64) {
        self.past_due_days.store(days, Relaxed);
    }

    pub fn past_due_ai_days(&self) -> u64 {
        self.past_due_days.load(Relaxed)
    }

    /// The plan a price stands for: the one that costs just that, or, for a price that costs
    /// what none of them does, the one it is configured for. What it costs comes first, so two
    /// ids mixed up in the settings take no plan from a person who pays for it, and a price that
    /// is configured no more (the operator made new ones) is known all the same.
    fn plan_sold(&self, b: &dyn Billing, price: &Price) -> Option<&'static Plan> {
        plans::PLANS
            .iter()
            .find(|p| price.unlike_monthly(p.cents(), plans::CURRENCY).is_empty())
            .or_else(|| b.plan_of(&price.id).and_then(plans::plan))
    }

    /// Read the subscription of instance `id` from Stripe and make the record say what it says
    /// (see the module text). Answers the subscription as it was read, or nothing when the
    /// instance has none that matters. An error is Stripe's or the store's: nothing was written,
    /// and whoever asked asks again.
    pub(crate) fn settle(self: &Arc<Self>, id: &str) -> Result<Option<Subscription>, String> {
        for _ in 0..ROUNDS {
            let Some(f) = self.backend.get(TABLE, id)? else {
                return Ok(None);
            };
            let subscription = text(&f, "stripe_subscription");
            // An instance that is being deleted ends its subscription itself.
            if subscription.is_empty() || matches!(status_of(&f), "deleting" | "deleted") {
                return Ok(None);
            }
            let b = self.billing().ok_or("billing is not set up")?;
            let Some(sub) = b.subscription(subscription)? else {
                // The key of another account or of the other mode, most likely: with it every
                // subscription would look gone, so nothing is concluded from it.
                self.alert_once(told::STRIPE_IS_UNCLEAR, format!(
                    "Stripe does not know the subscription of instance {id} ({subscription}): is the secret key the one of the right account and mode? Nothing was changed"
                ));
                self.checked(id, &f)?;
                return Ok(None);
            };
            if sub.standing() == Standing::Unknown {
                self.alert_once(told::STRIPE_IS_UNCLEAR, format!(
                    "the subscription of instance {id} ({subscription}) has a status this control plane does not know; nothing was changed"
                ));
            }
            let sold = self.plan_sold(&*b, &sub.price);
            let next = sub.pending.as_ref().and_then(|p| b.plan_of(&p.price));
            let terms = Terms {
                sold,
                right: sold.is_some_and(|p| {
                    sub.price
                        .unlike_monthly(p.cents(), plans::CURRENCY)
                        .is_empty()
                }),
                next: next.and_then(plans::plan),
                at: self.clock(),
                grace: self.past_due_ai_days() * DAY,
                settings: self.llm().is_some(),
            };
            let verdict = judge(id, &f, &sub, &terms);
            if self.write(id, &f, verdict)? {
                return Ok(Some(sub));
            }
        }
        Err(KEPT_CHANGING.into())
    }

    /// Write what a reading means, if nothing about the instance moved since `f` was read: its
    /// status, its subscription, or another reading. False when something did.
    fn write(self: &Arc<Self>, id: &str, f: &Fields, v: Verdict) -> Result<bool, String> {
        let mut patch = v.patch;
        patch.insert("stripe_seq".into(), J::from(number(f, "stripe_seq") + 1));
        patch.insert("stripe_checked_at".into(), J::from(self.clock()));
        let mut expect = vec![
            ("status", raw(f, "status")),
            ("stripe_subscription", raw(f, "stripe_subscription")),
            ("stripe_seq", raw(f, "stripe_seq")),
        ];
        // The key's change is written in the same step and applied after it, with no lock held.
        if let Some(op) = v.key {
            self.owe_key(f, op, &mut patch, &mut expect);
        }
        // A delete reads the status and writes `deleting` under this lock, and so does the end of a
        // trial: the start of a set-up and a trial that is bought take it too, or a set-up could
        // begin behind a record that says it is gone, and a plan could be deleted as a trial.
        let names = if v.start || v.bought.is_some() {
            Some(self.backend.lock("platform.instances")?)
        } else {
            None
        };
        let written = self.patch_if(id, &patch, &expect)?;
        drop(names);
        if !written {
            return Ok(false);
        }
        if v.start {
            self.spawn_provision(id);
        }
        if let Some(plan) = v.bought {
            eprintln!(
                "platform: the trial of instance {id} was paid for and is on the {} plan now",
                plan.id
            );
            if patch.get("settings_due") == Some(&J::Bool(true)) {
                self.spawn_settings(id);
            }
        }
        if v.key.is_some() {
            self.apply_key(id);
        }
        if let Some((told, what)) = v.alert {
            self.alert_once(told, what);
        }
        Ok(true)
    }

    /// Note that Stripe was asked about the instance and had nothing to say.
    fn checked(&self, id: &str, f: &Fields) -> Result<(), String> {
        let mut p = Fields::new();
        p.insert("stripe_checked_at".into(), J::from(self.clock()));
        self.patch_if(id, &p, &[("status", raw(f, "status"))])
            .map(|_| ())
    }

    // ---- an event -------------------------------------------------------------------------

    /// The instance a subscription belongs to: the one that holds it, or the one it ended on (a
    /// payment can still come for it). Deleted ones are looked at too.
    fn find_subscription(&self, subscription: &str) -> Result<Option<(String, Fields)>, String> {
        let all = self.backend.list(TABLE)?;
        let holds = |f: &Fields| text(f, "stripe_subscription") == subscription;
        let at = all
            .iter()
            .position(|(_, f)| holds(f) && status_of(f) != "deleted")
            .or_else(|| all.iter().position(|(_, f)| holds(f)))
            .or_else(|| all.iter().position(|(_, f)| has_ended(f, subscription)));
        Ok(at.and_then(|i| all.into_iter().nth(i)))
    }

    /// Something happened to a subscription, or to an invoice of it: read it. `money_at` is the
    /// time of a payment (`invoice.paid`).
    pub(crate) fn subscription_event(
        self: &Arc<Self>,
        subscription: &str,
        money_at: Option<u64>,
    ) -> Result<Outcome, String> {
        let Some((id, f)) = self.find_subscription(subscription)? else {
            return Ok(Outcome::Unmatched);
        };
        let read = if text(&f, "stripe_subscription") == subscription {
            self.settle(&id)?
        } else {
            None
        };
        if let Some(at) = money_at {
            self.money_came(&id, subscription, at, read)?;
        }
        Ok(Outcome::Handled)
    }

    // ---- the comparison without an event ---------------------------------------------------

    /// When the instance is to be compared with Stripe next; `None` when there is nothing to
    /// compare.
    fn compare_at(&self, f: &Fields) -> Option<u64> {
        let subscription = !text(f, "stripe_subscription").is_empty();
        let last = number(f, "stripe_checked_at");
        let says = text(f, "stripe_says");
        match status_of(f) {
            // Stripe is asked about the page too: that is how a payment is found whose event
            // never came.
            "awaiting_payment" if subscription || !text(f, "stripe_checkout").is_empty() => {
                Some(last.max(number(f, "checkout_at")) + COMPARE_WAITING_SECS)
            }
            // The same for a free trial somebody opened a page for (`subscribe`).
            "running" | "failed" if subscribe::is_trial(f) => (subscription
                || !text(f, "stripe_checkout").is_empty())
            .then(|| last.max(number(f, "checkout_at")) + COMPARE_WAITING_SECS),
            s @ ("provisioning" | "running" | "past_due" | "suspended" | "failed")
                if subscription =>
            {
                let agrees = match s {
                    // The end: nothing brings the subscription back.
                    "suspended" if matches!(says, "canceled" | "incomplete_expired") => {
                        return None;
                    }
                    "running" => matches!(says, "active" | "trialing"),
                    "past_due" => says == "past_due",
                    _ => !says.is_empty(),
                };
                let mut at = if agrees { last + COMPARE_SECS } else { 0 };
                // The day the AI of an instance that has not paid is held back.
                let held = f.get("ai_held").and_then(J::as_bool).unwrap_or(false);
                let since = number(f, "past_due_since");
                if s == "past_due" && since > 0 && !held {
                    at = at.min(since + self.past_due_ai_days() * DAY);
                }
                Some(at)
            }
            _ => None,
        }
    }

    /// Compare the instances whose turn it is with Stripe, those that waited longest first. The
    /// events normally got there before: this is for the ones that never came.
    pub(crate) fn compare(self: &Arc<Self>) {
        if self.billing().is_none() {
            return;
        }
        let Ok(all) = self.backend.list(TABLE) else {
            return;
        };
        let at = self.clock();
        let mut due: Vec<(u64, String)> = all
            .into_iter()
            .filter(|(id, f)| {
                !self.is_active(id) && self.compare_at(f).is_some_and(|next| next <= at)
            })
            .map(|(id, f)| (number(&f, "stripe_checked_at"), id))
            .collect();
        due.sort();
        let mut failures = 0;
        for (_, id) in due.into_iter().take(COMPARE_AT_MOST) {
            let Err(e) = self.look(&id) else { continue };
            eprintln!(
                "platform: instance {id} could not be compared with Stripe: {}",
                recovery::redact(&e)
            );
            // It goes to the end of the line, so one that always fails never keeps the others
            // from their turn.
            if let Ok(Some(f)) = self.backend.get(TABLE, &id) {
                let _ = self.checked(&id, &f);
            }
            failures += 1;
            if failures >= COMPARE_FAILURES {
                return;
            }
        }
    }

    /// Ask Stripe about one instance: its subscription, or the page it waits for.
    pub(crate) fn look(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let Some(f) = self.backend.get(TABLE, id)? else {
            return Ok(());
        };
        let page = text(&f, "stripe_checkout");
        if !text(&f, "stripe_subscription").is_empty() || page.is_empty() {
            return self.settle(id).map(|_| ());
        }
        let b = self.billing().ok_or("billing is not set up")?;
        match b.session(page)? {
            Some(s) if s.page == Page::Complete => {
                self.page_finished(id, &Finished::of(&s), false).map(|_| ())
            }
            // A trial lives on for days after its page: nobody asks about that one again.
            None if subscribe::is_trial(&f) => self.page_of_a_trial_is_over(id, &f),
            Some(s) if s.page == Page::Expired && subscribe::is_trial(&f) => {
                self.page_of_a_trial_is_over(id, &f)
            }
            _ => self.checked(id, &f),
        }
    }
}
