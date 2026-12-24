//! Paying for an instance: the page it can be paid on, paying again, and what becomes of money
//! that comes for something that is gone (D114; audit SGN8, DOC7, Z45, Z47).
//!
//! **One page at a time.** The record names the Checkout page whose address was given out
//! (`stripe_checkout`), and the name is written before the address is given. Another page is made
//! only when Stripe says that this one is over, so there are never two pages a person could pay
//! on for one instance.
//!
//! **A page ends with its instance.** Whatever ends an instance that was not paid for (the person
//! deletes it, or it waited too long) writes the debt `checkout_sync` in the same step, and the
//! page is expired at Stripe right after; what Stripe refuses is tried again at every pass of the
//! timer. A page that turns out to be finished was paid in the last moment, and is treated like
//! any payment that comes too late.
//!
//! **Money for nothing is said out loud.** A payment for an instance that was never made, for one
//! that is gone, or for a subscription that was over by then is flagged on the record
//! (`refund_due`, `refund_for`) with one `ALERT` line. The control plane refunds nothing by
//! itself. A payment for an instance the person had, whose event comes late or twice, is not such
//! a payment and changes nothing.

use crate::alerts::told;
use crate::billing::{Billing, CheckoutRequest};
use crate::keys::{OLD_DEBT_SECS, number, raw, text};
use crate::settle::{KEPT_CHANGING, ROUNDS, failed_payment};
use crate::{
    BILLING_UNAVAILABLE, Change, Instance, Outcome, Platform, TABLE, alerts, plans, recovery,
    status_of, subscribe,
};
use obop_storage::Fields;
use obop_stripe_read::{Bill, Page, Session, Standing, Subscription};
use serde_json::Value as J;
use std::sync::Arc;

/// What a person reads who asks to pay while the payment is on its way.
pub const PAYMENT_ON_ITS_WAY: &str = "Your payment is on its way. A bank payment can take a few days; your instance is set up when it arrives.";
/// What a person reads when no payment page could be made.
pub const PAYMENT_NOT_STARTED: &str = "payment could not be started, try again in a minute";

/// Ids kept in a list on a record (`ended_subscriptions`, `refund_for`): the newest ones.
const IDS_KEPT: usize = 8;

/// The list of ids `list` (space between them) with `id` at its end.
pub(crate) fn with_id(list: &str, id: &str) -> J {
    let mut ids: Vec<&str> = list.split_whitespace().filter(|s| *s != id).collect();
    ids.push(id);
    let from = ids.len().saturating_sub(IDS_KEPT);
    J::from(ids[from..].join(" "))
}

fn has_id(list: &str, id: &str) -> bool {
    !id.is_empty() && list.split_whitespace().any(|s| s == id)
}

/// Whether `subscription` ended on this record before.
pub(crate) fn has_ended(f: &Fields, subscription: &str) -> bool {
    has_id(text(f, "ended_subscriptions"), subscription)
}

/// The field that stands for the address of an instance on a record that no longer has it: the
/// account it belonged to was deleted (`account_end`). It names nobody.
pub(crate) const WAS_MADE: &str = "was_made";

/// Something that is paid for is running, or was: the service of the instance came up at least
/// once (the record has its address, or the mark in its place), and not only as a free trial. Money
/// that comes for a trial that never became a plan was for nothing, however long the trial ran.
fn was_made(f: &Fields) -> bool {
    let up = !text(f, "url").is_empty() || f.get(WAS_MADE).and_then(J::as_bool) == Some(true);
    up && !subscribe::is_trial(f)
}

/// The record waits for a payment to be what somebody wants to buy: an instance that was not paid
/// for yet, or a free trial that runs (`subscribe`).
fn waits_for_its_payment(f: &Fields) -> bool {
    status_of(f) == "awaiting_payment" || subscribe::can_be_bought(f)
}

/// A finished Checkout page: what of it matters.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Finished<'a> {
    pub page: &'a str,
    pub customer: &'a str,
    pub subscription: &'a str,
}

impl<'a> Finished<'a> {
    pub fn of(s: &'a Session) -> Finished<'a> {
        Finished {
            page: &s.id,
            customer: &s.customer,
            subscription: &s.subscription,
        }
    }
}

impl Platform {
    // ---- the page an instance is paid on --------------------------------------------------

    fn page_request(
        &self,
        b: &dyn Billing,
        id: &str,
        plan: &'static str,
        key: String,
    ) -> CheckoutRequest {
        let back = b.public_url();
        CheckoutRequest {
            instance_id: id.into(),
            plan,
            success_url: format!("{back}/app/?checkout=success&instance={id}"),
            cancel_url: format!("{back}/app/?checkout=cancelled&instance={id}"),
            key,
            expires_at: None,
        }
    }

    /// Write the page `page` on the record `f` of an instance that waits for its payment, before
    /// anybody gets its address. False when the record moved on (it was paid, deleted, or got
    /// another page).
    fn keep_page(&self, id: &str, f: &Fields, page: &str) -> Result<bool, String> {
        let mut p = Fields::new();
        p.insert("stripe_checkout".into(), J::from(page));
        p.insert("checkout_at".into(), J::from(self.clock()));
        p.insert("checkout_sync".into(), J::from(""));
        p.insert("checkout_sync_since".into(), J::from(0u64));
        let expect = ["status", "stripe_subscription", "stripe_checkout"].map(|k| (k, raw(f, k)));
        self.patch_if(id, &p, &expect)
    }

    /// The first page of the new instance with the record `f`: made, written down, and only then
    /// given out.
    pub(crate) fn first_page(
        &self,
        b: &dyn Billing,
        id: &str,
        f: &Fields,
        plan: &'static str,
    ) -> Result<String, String> {
        let c = b.checkout(&self.page_request(b, id, plan, format!("obop-checkout-{id}")))?;
        match self.keep_page(id, f, &c.id) {
            Ok(true) => Ok(c.url),
            other => {
                // Nobody has seen its address, so nobody can pay on it; it is closed all the same.
                let _ = b.expire(&c.id);
                Err(other
                    .err()
                    .unwrap_or_else(|| "the instance is gone again".into()))
            }
        }
    }

    /// Where the person can pay what instance `id` waits for: the open Checkout page of an
    /// instance that was not paid for, a new page when that one is over, or the invoice of a
    /// change of plan that waits for its payment. `None` when nothing is to be paid (the payment
    /// came meanwhile).
    pub fn pay(
        self: &Arc<Self>,
        token: &str,
        id: &str,
    ) -> Result<(Instance, Option<String>), String> {
        let told = |e: String| {
            eprintln!(
                "platform: the payment page of instance {id} could not be had: {}",
                recovery::redact(&e)
            );
            BILLING_UNAVAILABLE.to_string()
        };
        for _ in 0..ROUNDS {
            let (i, mut f) = self.owned(token, id)?;
            if i.status != "awaiting_payment" {
                return self.pay_the_change(token, i, &f).map_err(told);
            }
            let b = self.billing().ok_or("billing is not set up")?;
            let subscription = text(&f, "stripe_subscription");
            if !subscription.is_empty() {
                // The page was finished. What became of the payment is Stripe's to say.
                self.settle(id).map_err(told)?;
                let (now, g) = self.owned(token, id)?;
                if now.status != "awaiting_payment"
                    || text(&g, "stripe_subscription") != subscription
                {
                    continue;
                }
                if text(&g, "billing_sync") != "cancel" {
                    return Err(PAYMENT_ON_ITS_WAY.into());
                }
                // It failed. Its subscription ends first, so that the one of the next page is the
                // only one.
                if !self.cancel_subscription(id) {
                    return Err(BILLING_UNAVAILABLE.into());
                }
                continue;
            }
            let page = text(&f, "stripe_checkout").to_string();
            let first = format!("obop-checkout-{id}");
            let minute = self.clock() / 60;
            let mut keys = vec![first.clone(), format!("{first}-first-{minute}")];
            if !page.is_empty() {
                match b.session(&page).map_err(told)? {
                    Some(s) if s.page == Page::Open && s.url.is_some() => return Ok((i, s.url)),
                    // It was finished and the event has not come yet, or it is a page whose
                    // subscription ended before it was paid: that one is over.
                    Some(s) if s.page == Page::Complete => {
                        self.page_finished(id, &Finished::of(&s), false)
                            .map_err(told)?;
                        let (now, g) = self.owned(token, id)?;
                        let over = now.status == "awaiting_payment"
                            && text(&g, "stripe_subscription").is_empty()
                            && has_ended(&g, &s.subscription);
                        if !over {
                            continue;
                        }
                        f = g;
                    }
                    Some(s) if s.page != Page::Expired => {
                        return Err(told("the page is in a state that says nothing".into()));
                    }
                    _ => {}
                }
                // Two clicks in one minute ask for the same page. A key that Stripe answered with
                // a failure gives that failure for a day, so the next minute asks with another.
                keys = vec![format!("{first}-{page}-{minute}")];
            }
            let plan = plans::plan(&i.plan).ok_or("the plan is unknown")?;
            self.may_sell(plan, PAYMENT_NOT_STARTED)?;
            // A record from before the page was kept has none on it: the first key gives that
            // very page back while it is young, and the next round reads what became of it.
            let mut made = Err(String::new());
            for key in keys {
                made = b.checkout(&self.page_request(&*b, id, plan.id, key));
                if made.is_ok() {
                    break;
                }
            }
            let c = made.map_err(|e| {
                told(e);
                PAYMENT_NOT_STARTED.to_string()
            })?;
            let kept = self.keep_page(id, &f, &c.id);
            if !matches!(kept, Ok(true)) {
                // Somebody was faster: another click, the payment, a delete. The page is closed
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
                kept.map_err(told)?;
            }
        }
        Err(KEPT_CHANGING.into())
    }

    /// The page of the invoice a waiting change of plan is paid on, if there is one.
    fn pay_the_change(
        self: &Arc<Self>,
        token: &str,
        i: Instance,
        f: &Fields,
    ) -> Result<(Instance, Option<String>), String> {
        if text(f, "pending_pay") != "due" {
            return Ok((i, None));
        }
        let read = self.settle(&i.id)?;
        Ok((
            self.get(token, &i.id)?,
            read.and_then(invoice_of_the_change),
        ))
    }

    // ---- a finished page ------------------------------------------------------------------

    /// A Checkout page of `instance` was finished: an event says so, or a click, the comparison
    /// or the closing of the page found it. The subscription goes on the record and is read from
    /// Stripe, which says whether it was paid; `failed` is the one thing an event adds, that the
    /// delayed payment behind it did not come.
    pub(crate) fn page_finished(
        self: &Arc<Self>,
        instance: &str,
        done: &Finished,
        failed: bool,
    ) -> Result<Outcome, String> {
        for _ in 0..ROUNDS {
            let Some(f) = self.backend.get(TABLE, instance)? else {
                alerts::info(
                    "ignored a Checkout Session for an instance this control plane does not know",
                );
                return Ok(Outcome::Unmatched);
            };
            let (status, held) = (status_of(&f), text(&f, "stripe_subscription"));
            let ours = held == done.subscription || done.subscription.is_empty();
            if status == "deleted" {
                return self.late_payment(instance, &f, done.subscription);
            }
            if status == "deleting" && ours {
                return self.paid_while_deleting(instance, &f, held);
            }
            if ours {
                let read = self.settle(instance)?;
                if failed && read.is_some_and(|s| s.standing() != Standing::Paid) {
                    self.the_payment_failed(instance, held)?;
                }
                return Ok(Outcome::Handled);
            }
            let b = self.billing().ok_or("billing is not set up")?;
            let waits = (waits_for_its_payment(&f) || status == "deleting")
                && !has_ended(&f, done.subscription);
            if waits
                && (held.is_empty()
                    || b.subscription(held)?
                        .is_none_or(|s| s.standing() == Standing::Ended)
                    || self.pays_before_the_other(instance, &f, done.subscription)?)
            {
                // The ids are kept whatever became of the payment, so that later events find the
                // instance; whether it was paid is read in the next round.
                self.adopt(instance, &f, done)?;
                continue;
            }
            return self.second_subscription(instance, &f, done.subscription);
        }
        Err(KEPT_CHANGING.into())
    }

    /// Put the customer and the subscription of a finished page on the record `f`, if it has not
    /// moved on. The page is over with that; another page the record names has to be closed.
    fn adopt(&self, id: &str, f: &Fields, done: &Finished) -> Result<bool, String> {
        let mut p = Fields::new();
        p.insert("stripe_customer".into(), J::from(done.customer));
        p.insert("stripe_subscription".into(), J::from(done.subscription));
        let held = text(f, "stripe_subscription");
        if !held.is_empty() {
            p.insert(
                "ended_subscriptions".into(),
                with_id(text(f, "ended_subscriptions"), held),
            );
            p.insert("billing_sync".into(), J::from(""));
            p.insert("billing_sync_since".into(), J::from(0u64));
        }
        let page = text(f, "stripe_checkout");
        if page == done.page {
            p.insert("stripe_checkout".into(), J::from(""));
            p.insert("checkout_sync".into(), J::from(""));
            p.insert("checkout_sync_since".into(), J::from(0u64));
        } else if !page.is_empty() {
            p.insert("checkout_sync".into(), J::from("expire"));
            p.insert("checkout_sync_since".into(), J::from(self.clock()));
        }
        let expect = [
            "status",
            "stripe_subscription",
            "stripe_checkout",
            "ended_subscriptions",
        ]
        .map(|k| (k, raw(f, k)));
        self.patch_if(id, &p, &expect)
    }

    /// Stripe says that the delayed payment of a finished page did not come. Stripe may still
    /// call its subscription "incomplete" for a day; it is ended now, so that the person can pay
    /// again. Only while the instance waits for just this payment.
    fn the_payment_failed(&self, id: &str, subscription: &str) -> Result<(), String> {
        let at = self.clock();
        let owed = self.change_if(id, |f| {
            let waits = waits_for_its_payment(f)
                && !subscription.is_empty()
                && text(f, "stripe_subscription") == subscription
                && text(f, "billing_sync") != "cancel";
            waits.then(|| {
                let mut c = Change::of(&[
                    ("billing_sync", J::from("cancel")),
                    ("billing_sync_since", J::from(at)),
                ]);
                c.expect
                    .push(("stripe_subscription", J::from(subscription)));
                if subscribe::is_trial(f) {
                    // The trial goes on, with nothing on its way and time to pay in another way.
                    c.expect.push(("plan", raw(f, "plan")));
                    for (k, v) in [
                        (
                            "payment_until",
                            J::from(subscribe::time_to_pay_again(f, at)),
                        ),
                        ("pending_plan", J::from("")),
                        ("pending_pay", J::from("")),
                    ] {
                        c.patch.insert(k.into(), v);
                    }
                }
                c
            })
        })?;
        if let Some(f) = owed {
            let (told, what) = failed_payment(id, subscribe::is_trial(&f));
            self.alert(told, what);
        }
        Ok(())
    }

    /// A page was finished while its instance is being deleted. The deletion ends the
    /// subscription it finds on the record (it reads the record again when the service is gone).
    /// Money for an instance that was never made is to be given back.
    fn paid_while_deleting(
        &self,
        id: &str,
        f: &Fields,
        subscription: &str,
    ) -> Result<Outcome, String> {
        if subscription.is_empty() || was_made(f) {
            return Ok(Outcome::Handled);
        }
        let b = self.billing().ok_or("billing is not set up")?;
        let paid = b
            .subscription(subscription)?
            .is_some_and(|s| s.paid.is_some());
        if paid && self.flag_refund(id, subscription, None)? {
            self.alert(told::LATE_PAYMENT, format!(
                "payment for an instance that is being deleted, its subscription ends with it, refund due (subscription {subscription})"
            ));
        }
        Ok(Outcome::Handled)
    }

    /// A page of an instance that is gone was finished: the subscription ends, but ending a
    /// subscription refunds nothing. Refunds stay manual, in Stripe's Dashboard, until one has
    /// been rehearsed in Stripe's test mode: the flag on the record and the alert are what tell
    /// the operator to make it. Nothing is provisioned from a deleted record: its name may belong
    /// to somebody else by now.
    ///
    /// The event of an instance that was made, used and deleted can come late or twice: that
    /// money was for something the person had, and only the end of the subscription is made sure.
    fn late_payment(&self, id: &str, f: &Fields, subscription: &str) -> Result<Outcome, String> {
        if subscription.is_empty() {
            return Ok(Outcome::Handled);
        }
        let own = has_ended(f, subscription) || text(f, "stripe_subscription") == subscription;
        let b = self.billing().ok_or("billing is not set up")?;
        // The flag comes first, so a Stripe that is down fails the event (it is sent again) and
        // nobody has to wait for it to hear that this customer may have paid for nothing.
        let not_yet = |e: String| {
            self.alert(told::LATE_PAYMENT, format!(
                "late payment for deleted instance, refund due, and the subscription could not be cancelled yet; the event is sent again (subscription {subscription})"
            ));
            e
        };
        let sub = match b.subscription(subscription) {
            Ok(Some(s)) => s,
            Ok(None) => {
                alerts::info("ignored a Checkout Session whose subscription Stripe does not know");
                return Ok(Outcome::Unmatched);
            }
            Err(e) if own && was_made(f) => return Err(e),
            Err(e) => {
                self.flag_refund(id, subscription, None)?;
                return Err(not_yet(e));
            }
        };
        let over = sub.standing() == Standing::Ended;
        // A record from before the list was kept does not say which subscriptions were its own.
        let own = own || (over && !f.contains_key("ended_subscriptions"));
        let for_nothing = sub.paid.is_some() && !(own && was_made(f));
        let news = for_nothing && self.flag_refund(id, subscription, None)?;
        if !over {
            b.cancel(subscription)
                .map_err(|e| if for_nothing { not_yet(e) } else { e })?;
        }
        self.subscription_is_over(id, subscription);
        if for_nothing && (news || !over) {
            self.alert(told::LATE_PAYMENT, format!(
                "late payment for deleted instance, subscription cancelled, refund due (subscription {subscription})"
            ));
        } else if !over {
            alerts::info("the subscription of a deleted instance was still there and was ended");
        }
        Ok(Outcome::Handled)
    }

    /// A finished page brought a subscription to an instance that has one, or that waits for none
    /// (a Payment Link with the reference of an instance, for example). The one that serves the
    /// instance stays, this one ends, and what was paid on it is to be given back.
    fn second_subscription(
        &self,
        id: &str,
        f: &Fields,
        subscription: &str,
    ) -> Result<Outcome, String> {
        // One that ended on this record was dealt with when it did.
        if has_ended(f, subscription) {
            alerts::info("ignored a Checkout Session whose subscription is over");
            return Ok(Outcome::Handled);
        }
        let b = self.billing().ok_or("billing is not set up")?;
        let Some(sub) = b.subscription(subscription)? else {
            alerts::info("ignored a Checkout Session whose subscription Stripe does not know");
            return Ok(Outcome::Unmatched);
        };
        let flag = |s: &Subscription| -> Result<(), String> {
            if s.paid.is_some() && self.flag_refund(id, subscription, None)? {
                if subscribe::is_trial(f) && !subscribe::can_be_bought(f) {
                    // Its deletion failed half way: there may be nothing left to sell.
                    self.alert(told::PAID_FOR_NOTHING, format!(
                        "payment for a trial that is {}, the subscription is being ended, refund due (instance {id}, subscription {subscription})",
                        status_of(f)
                    ));
                } else {
                    self.alert(told::SECOND_PAYMENT, format!(
                        "instance {id} was paid for a second time, the second subscription is being ended, refund due (subscription {subscription})"
                    ));
                }
            }
            Ok(())
        };
        flag(&sub)?;
        if sub.standing() != Standing::Ended {
            b.cancel(subscription)?;
            // The money may have come in the last moment. The subscription takes nothing more
            // now, so this answer is the last one.
            if let Some(last) = b.subscription(subscription)? {
                flag(&last)?;
            }
        }
        self.subscription_is_over(id, subscription);
        Ok(Outcome::Handled)
    }

    // ---- money that comes for nothing -------------------------------------------------------

    /// Flag that money was taken for nothing on `subscription`. True when that is news: the flag
    /// covers every payment made until it was written, and one that came later counts anew.
    pub(crate) fn flag_refund(
        &self,
        id: &str,
        subscription: &str,
        money_at: Option<u64>,
    ) -> Result<bool, String> {
        let at = self.clock().max(money_at.unwrap_or(0));
        let written = self.change_if(id, |f| {
            (!is_flagged(f, subscription, money_at)).then(|| {
                let list = text(f, "refund_for");
                let mut c = Change::of(&[
                    ("refund_due", J::from(true)),
                    ("refund_for", with_id(list, subscription)),
                    ("refund_flagged_at", J::from(at)),
                ]);
                c.expect.push(("refund_for", raw(f, "refund_for")));
                c
            })
        })?;
        Ok(written.is_some())
    }

    /// Money came for a subscription (`invoice.paid`, at the time `at`); `read` is what Stripe
    /// said of the subscription a moment ago, when it serves an instance. If the subscription or
    /// the instance was over by then, or nothing was ever made for it, the person paid for
    /// nothing: an open invoice of a cancelled subscription can still be paid by hand, a bank
    /// debit that was on its way arrives after the deletion, and a subscription that could not be
    /// ended at once is renewed.
    pub(crate) fn money_came(
        &self,
        id: &str,
        subscription: &str,
        at: u64,
        read: Option<Subscription>,
    ) -> Result<(), String> {
        let Some(f) = self.backend.get(TABLE, id)? else {
            return Ok(());
        };
        let gone = matches!(status_of(&f), "deleted" | "deleting");
        if !gone && text(&f, "stripe_subscription") == subscription {
            // The usual case: it serves an instance.
            match &read {
                Some(sub) if sub.standing() == Standing::Ended => {}
                _ => return Ok(()),
            }
        }
        if is_flagged(&f, subscription, Some(at)) {
            return Ok(());
        }
        let sub = match read {
            Some(sub) => sub,
            None => {
                let b = self.billing().ok_or("billing is not set up")?;
                match b.subscription(subscription)? {
                    Some(sub) => sub,
                    None => return Ok(()),
                }
            }
        };
        let deleted = Some(number(&f, "deleted_at")).filter(|t| *t > 0);
        let over = [sub.ended_at, deleted].into_iter().flatten().min();
        if was_made(&f) && over.is_none_or(|end| at <= end) {
            return Ok(());
        }
        if self.flag_refund(id, subscription, Some(at))? {
            self.alert(told::PAID_FOR_NOTHING, format!(
                "money came for a subscription that was over, refund due (instance {id}, subscription {subscription})"
            ));
        }
        Ok(())
    }

    // ---- ending a subscription ------------------------------------------------------------

    /// End the instance's Stripe subscription; a refusal is remembered and retried. True when
    /// no subscription is left to end.
    pub(crate) fn cancel_subscription(&self, id: &str) -> bool {
        let Ok(Some(f)) = self.backend.get(TABLE, id) else {
            return false;
        };
        let sub = text(&f, "stripe_subscription");
        if sub.is_empty() {
            // Nothing to end: a debt that an earlier end already paid is forgotten.
            self.subscription_is_over(id, "");
            return true;
        }
        let ended = self
            .billing()
            .ok_or("billing is not set up".to_string())
            .and_then(|b| b.cancel(sub));
        if let Err(e) = ended {
            eprintln!(
                "platform: the subscription of instance {id} could not be ended: {}",
                recovery::redact(&e)
            );
            if text(&f, "billing_sync") != "cancel" {
                let mut p = Fields::new();
                p.insert("billing_sync".into(), J::from("cancel"));
                p.insert("billing_sync_since".into(), J::from(self.clock()));
                self.finish_record_if(
                    id,
                    &p,
                    &[("stripe_subscription", raw(&f, "stripe_subscription"))],
                );
            }
            return false;
        }
        self.subscription_is_over(id, sub);
        // The money may have come in the last moment, for an instance that was never made or for a
        // trial that did not become a plan. The subscription takes nothing more now, so this
        // answer is the last one.
        if !was_made(&f)
            && (subscribe::is_trial(&f) || matches!(status_of(&f), "awaiting_payment" | "deleted"))
            && let Some(b) = self.billing()
            && b.subscription(sub)
                .ok()
                .flatten()
                .is_some_and(|s| s.paid.is_some())
            && self.flag_refund(id, sub, None).unwrap_or(false)
        {
            self.alert(told::PAID_FOR_NOTHING, format!(
                "money came for a subscription that was over, refund due (instance {id}, subscription {sub})"
            ));
        }
        true
    }

    /// Note on the record that `subscription` is over (empty: that none is left to end), and
    /// forget the debt of ending it. Another subscription the record holds by now is not touched.
    fn subscription_is_over(&self, id: &str, subscription: &str) {
        for _ in 0..ROUNDS {
            let Ok(Some(f)) = self.backend.get(TABLE, id) else {
                return;
            };
            let held = text(&f, "stripe_subscription");
            let mut p = Fields::new();
            if !subscription.is_empty() && !has_ended(&f, subscription) {
                let list = text(&f, "ended_subscriptions");
                p.insert("ended_subscriptions".into(), with_id(list, subscription));
            }
            if held == subscription {
                if !held.is_empty() {
                    p.insert("stripe_subscription".into(), J::from(""));
                }
                if !text(&f, "billing_sync").is_empty() {
                    p.insert("billing_sync".into(), J::from(""));
                    p.insert("billing_sync_since".into(), J::from(0u64));
                }
                // A set-up that was given up while its subscription could not be ended told the
                // person "is being cancelled". Once the subscription is ended that sentence is no
                // longer true and would stay for ever: the plain failure text takes its place
                // (audit BIL3).
                if status_of(&f) == "failed"
                    && text(&f, "error") == recovery::SETUP_FAILED_CANCELLING
                {
                    p.insert("error".into(), J::from(recovery::SETUP_FAILED_REFUNDED));
                }
            }
            let expect = [
                "status",
                "error",
                "stripe_subscription",
                "ended_subscriptions",
            ]
            .map(|k| (k, raw(&f, k)));
            if p.is_empty() || self.finish_record_if(id, &p, &expect) {
                return;
            }
        }
    }

    /// End the subscription an instance owes the end of, if it still does on the record as it is
    /// now and nothing works on it: a payment that arrived since the list was read clears the debt
    /// with the set-up it starts, and a subscription that was just paid for must not end (Z46). One
    /// that still waits for its payment is read first: the money may have come since the debt was
    /// written. True when one was owed.
    pub(crate) fn end_what_is_owed(self: &Arc<Self>, id: &str) -> bool {
        let Ok(Some(f)) = self.backend.get(TABLE, id) else {
            return false;
        };
        if text(&f, "billing_sync") != "cancel" || self.is_busy(id, &f) {
            return false;
        }
        if waits_for_its_payment(&f) {
            if let Err(e) = self.settle(id) {
                eprintln!(
                    "platform: instance {id} could not be compared with Stripe: {}",
                    recovery::redact(&e)
                );
                self.alert_if_debt_is_old(id, &f, "billing_sync");
                return true;
            }
            let owed = self.backend.get(TABLE, id).ok().flatten();
            if owed.is_none_or(|f| text(&f, "billing_sync") != "cancel") {
                return true;
            }
        }
        if !self.cancel_subscription(id) {
            self.alert_if_debt_is_old(id, &f, "billing_sync");
        }
        true
    }

    // ---- closing a page -------------------------------------------------------------------

    /// Expire the Checkout page the record says is to go. True when none is left. A page that
    /// was finished before it could be closed is a payment like any other that comes too late.
    pub(crate) fn close_page(self: &Arc<Self>, id: &str) -> bool {
        let Ok(Some(f)) = self.backend.get(TABLE, id) else {
            return false;
        };
        if text(&f, "checkout_sync") != "expire" {
            return true;
        }
        let page = text(&f, "stripe_checkout");
        let closed = if page.is_empty() {
            Ok(())
        } else {
            self.billing()
                .ok_or("billing is not set up".to_string())
                .and_then(|b| b.expire(page))
                .and_then(|s| match s {
                    Some(s) if s.page == Page::Complete => {
                        self.page_finished(id, &Finished::of(&s), false).map(|_| ())
                    }
                    Some(s) if s.page != Page::Expired => {
                        Err("the page is in a state that says nothing".into())
                    }
                    _ => Ok(()),
                })
        };
        if let Err(e) = closed {
            eprintln!(
                "platform: the payment page of instance {id} could not be closed: {}",
                recovery::redact(&e)
            );
            return false;
        }
        let mut p = Fields::new();
        p.insert("stripe_checkout".into(), J::from(""));
        p.insert("checkout_sync".into(), J::from(""));
        p.insert("checkout_sync_since".into(), J::from(0u64));
        self.finish_record_if(id, &p, &[("stripe_checkout", raw(&f, "stripe_checkout"))])
    }

    /// The timer's share: close every page that is still to be closed.
    pub(crate) fn close_pages(self: &Arc<Self>) {
        let owing: Vec<(String, Fields)> = self
            .backend
            .list(TABLE)
            .unwrap_or_default()
            .into_iter()
            .filter(|(id, f)| text(f, "checkout_sync") == "expire" && !self.is_busy(id, f))
            .collect();
        for (id, f) in owing {
            if !self.close_page(&id) {
                self.alert_if_debt_is_old(&id, &f, "checkout_sync");
            }
        }
    }

    // ---- debts that grow old --------------------------------------------------------------

    /// A subscription that could not be ended, or a page that could not be closed, for more than
    /// an hour raises one alert for that debt. One from before the time was kept starts to count
    /// when it is first seen.
    fn alert_if_debt_is_old(&self, id: &str, f: &Fields, debt: &'static str) {
        let (since_field, what) = match debt {
            "billing_sync" => (
                "billing_sync_since",
                "has had a subscription waiting to be cancelled",
            ),
            _ => (
                "checkout_sync_since",
                "has had a payment page waiting to be closed",
            ),
        };
        let (since, at) = (number(f, since_field), self.clock());
        if since == 0 {
            let mut p = Fields::new();
            p.insert(since_field.into(), J::from(at));
            let _ = self.patch_if(
                id,
                &p,
                &[(debt, raw(f, debt)), (since_field, raw(f, since_field))],
            );
        } else if at.saturating_sub(since) >= OLD_DEBT_SECS {
            // The time of the debt is in the memory of what was said and not in the line, so a
            // later debt of the same instance is heard of again.
            self.alert_for(
                &format!("{id} {debt} {since}"),
                told::STRIPE_END_WAITS,
                format!(
                    "instance {id} {what} for more than an hour; Stripe refuses it or cannot be reached, a person may be charged for nothing, and it is tried again at every pass"
                ),
            );
        }
    }

    /// Raise an alert that is worth hearing once, not at every pass that finds the same thing.
    pub(crate) fn alert_once(&self, told: &'static str, what: String) {
        self.alert_for(&what.clone(), told, what);
    }

    fn alert_for(&self, about: &str, told: &'static str, what: String) {
        let mut said = self
            .alerted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if said.len() >= 1_000 {
            said.clear();
        }
        let news = said.insert(about.to_string());
        drop(said);
        if news {
            self.alert(told, what);
        }
    }
}

/// Whether the refund of a payment on `subscription` at `money_at` is flagged already.
fn is_flagged(f: &Fields, subscription: &str, money_at: Option<u64>) -> bool {
    has_id(text(f, "refund_for"), subscription)
        && money_at.is_none_or(|t| t <= number(f, "refund_flagged_at"))
}

/// The address of the open invoice a waiting change of plan is paid on.
pub(crate) fn invoice_of_the_change(sub: Subscription) -> Option<String> {
    sub.pending.as_ref()?;
    let i = sub.invoice?;
    (i.bill == Bill::Open).then_some(i.url).flatten()
}
