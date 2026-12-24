//! What Stripe says now decides what an instance is (`settle`, D114; ISSUES Z27, Z28): late,
//! repeated and same-second events, readings that overtake each other, events that never come,
//! changes of plan by every way there is, and what an instance that has not paid keeps. With a
//! fake Stripe and a fake llmproxy: nothing here touches a network.

use super::*;
use billing::{Call as StripeCall, FakeStripe, Upgrade};
use llmproxy::{Call as ProxyCall, FakeProxy};
use obop_http::platform_billing::HookError;
use obop_stripe_read::Bill;
use provision::Fake;

const T0: u64 = 1_900_000_000;
const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

struct Rig {
    p: Arc<Platform>,
    stripe: Arc<FakeStripe>,
    proxy: Arc<FakeProxy>,
    tok: String,
}

fn rig() -> Rig {
    let backend = obop_storage::open("memory:").unwrap();
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        Arc::new(Fake::default()),
    );
    let stripe = Arc::new(FakeStripe::new());
    let proxy = Arc::new(FakeProxy::default());
    p.set_retry_policy(recovery::RetryPolicy::instant());
    p.set_billing(Some(stripe.clone()));
    p.set_llmproxy(Some(proxy.clone()));
    p.set_clock(T0);
    let tok = p
        .signup("ada@example.test", "correct horse battery")
        .unwrap();
    Rig {
        p,
        stripe,
        proxy,
        tok,
    }
}

impl Rig {
    /// An instance on `plan` that was paid for and runs; what its subscription says is set by the
    /// test from here on.
    fn running(&self, name: &str, plan: &str) -> (Instance, String) {
        let (i, _) = self
            .p
            .create_instance_with(&self.tok, name, plan, 2, true)
            .unwrap();
        let (page, sub) = (
            self.stripe.page_of(&i.id).unwrap().id,
            format!("sub_{name}"),
        );
        assert!(self.stripe.finish(&page, &sub, true));
        self.p.pay(&self.tok, &i.id).unwrap();
        for _ in 0..3000 {
            if self.get(&i.id).status == "running" && !self.p.is_active(&i.id) {
                return (self.get(&i.id), sub);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("never ran: {}", self.get(&i.id).status);
    }

    fn get(&self, id: &str) -> Instance {
        self.p.get(&self.tok, id).unwrap()
    }

    fn record(&self, id: &str) -> Fields {
        self.p.backend.get(TABLE, id).unwrap().unwrap()
    }

    fn deliver(&self, id: &str, ty: &str, created: u64, object: J) -> Result<(), HookError> {
        let body = json!({"id": id, "type": ty, "created": created, "data": {"object": object}})
            .to_string();
        let sig = FakeStripe::signed(&body, now());
        self.p.stripe_webhook(
            &|n| (n == "stripe-signature").then(|| sig.clone()),
            body.as_bytes(),
        )
    }

    /// Any event of the subscription: all it says is which subscription to look at.
    fn nudge(&self, event: &str, sub: &str) {
        self.deliver(
            event,
            "customer.subscription.updated",
            self.p.clock(),
            json!({"id": sub}),
        )
        .unwrap();
    }

    fn clock(&self, secs: u64) {
        self.p.set_clock(secs);
        self.stripe.set_clock(secs);
    }

    fn proxy_calls(&self, f: impl Fn(&ProxyCall) -> bool) -> usize {
        self.proxy.calls().iter().filter(|c| f(c)).count()
    }

    fn blocks(&self) -> usize {
        self.proxy_calls(|c| matches!(c, ProxyCall::Block(_)))
    }

    fn unblocks(&self) -> usize {
        self.proxy_calls(|c| matches!(c, ProxyCall::Unblock(_)))
    }

    /// The budget the key was given last.
    fn budget(&self) -> f64 {
        self.proxy
            .calls()
            .iter()
            .rev()
            .find_map(|c| match c {
                ProxyCall::Update(_, l) => Some(l.max_budget_usd),
                ProxyCall::Generate(k) => Some(k.limits.max_budget_usd),
                _ => None,
            })
            .unwrap()
    }

    fn questions(&self, sub: &str) -> usize {
        let what = format!("subscription {sub}");
        self.stripe.reads().iter().filter(|r| **r == what).count()
    }
}

// ---- Z28: events --------------------------------------------------------------------------------

/// Every kind of event about a subscription, each telling a story of its own.
fn stories(sub: &str) -> Vec<(&'static str, J)> {
    vec![
        ("invoice.payment_failed", json!({"subscription": sub})),
        ("invoice.paid", json!({"subscription": sub})),
        (
            "customer.subscription.deleted",
            json!({"id": sub, "status": "canceled"}),
        ),
        (
            "customer.subscription.updated",
            json!({"id": sub, "status": "active", "items": {"data": [{"price": {"id": "price_business"}}]}}),
        ),
    ]
}

#[test]
fn whatever_the_events_say_and_in_whatever_order_the_instance_is_what_stripe_says_now() {
    for (says, want, blocked) in [
        ("active", "running", false),
        ("past_due", "past_due", false),
        ("unpaid", "suspended", true),
        ("canceled", "suspended", true),
    ] {
        // Every order of the four, all of the same second, then one from an hour before.
        for turn in 0..4 {
            for back in [false, true] {
                let r = rig();
                let (i, sub) = r.running("acme-shop", "solo");
                r.stripe.tell(&sub, |s| s.status = says.into());
                let mut told = stories(&sub);
                told.rotate_left(turn);
                if back {
                    told.reverse();
                }
                for (n, (ty, o)) in told.iter().enumerate() {
                    r.deliver(&format!("evt_{n}"), ty, T0, o.clone()).unwrap();
                }
                r.deliver("evt_old", told[0].0, T0 - HOUR, told[0].1.clone())
                    .unwrap();
                let now = r.get(&i.id);
                let which = format!("{says}, turn {turn}, back {back}");
                assert_eq!(now.status, want, "{which}");
                assert_eq!(now.plan, "solo", "{which}: no event gives a plan");
                assert_eq!(r.blocks(), usize::from(blocked), "{which}");
                assert_eq!(r.unblocks(), 0, "{which}");
            }
        }
    }
}

#[test]
fn a_reading_that_was_overtaken_is_thrown_away_and_stripe_is_asked_again() {
    let r = rig();
    let (i, sub) = r.running("acme-shop", "solo");
    let asked = r.questions(&sub);
    // The first answer says "active" and is slow. Before it is here, the subscription ends, and
    // the event of that is applied by another thread.
    let (p, stripe, s) = (r.p.clone(), r.stripe.clone(), sub.clone());
    r.stripe.after_the_next("subscription", move || {
        stripe.tell(&s, |x| x.status = "canceled".into());
        p.settle(&p.backend.list(TABLE).unwrap()[0].0).unwrap();
    });
    r.nudge("evt_slow", &sub);
    assert_eq!(r.get(&i.id).status, "suspended");
    assert_eq!((r.blocks(), r.unblocks()), (1, 0));
    assert_eq!(
        r.questions(&sub),
        asked + 3,
        "the slow one, the fast one, and the slow one again"
    );
    // The same when the overtaking answer finds nothing to change: it is newer all the same.
    let (i, sub) = {
        let other =
            r.p.signup("bo@example.test", "another long password")
                .unwrap();
        let r = Rig {
            p: r.p.clone(),
            stripe: r.stripe.clone(),
            proxy: r.proxy.clone(),
            tok: other,
        };
        r.running("beta-shop", "solo")
    };
    r.stripe.tell(&sub, |x| x.status = "past_due".into());
    let (p, stripe, s, id) = (r.p.clone(), r.stripe.clone(), sub.clone(), i.id.clone());
    r.stripe.after_the_next("subscription", move || {
        // "past due" is on its way to the record; meanwhile the money comes.
        stripe.tell(&s, |x| x.status = "active".into());
        p.settle(&id).unwrap();
    });
    r.nudge("evt_slow_2", &sub);
    assert_eq!(r.record(&i.id)["status"], "running");
}

#[test]
fn events_that_never_came_are_made_good_by_the_comparison() {
    let r = rig();
    let (i, sub) = r.running("acme-shop", "solo");
    r.p.reconcile();
    let asked = r.questions(&sub);
    // It is not asked at every pass.
    r.clock(T0 + 5 * HOUR);
    r.p.reconcile();
    assert_eq!(r.questions(&sub), asked);
    r.stripe.tell(&sub, |s| s.status = "unpaid".into());
    r.clock(T0 + 6 * HOUR);
    r.p.reconcile();
    assert_eq!(r.get(&i.id).status, "suspended");
    assert_eq!(r.blocks(), 1);
    // It paid, and that event was lost as well.
    r.stripe.tell(&sub, |s| s.status = "active".into());
    r.clock(T0 + 12 * HOUR);
    r.p.reconcile();
    assert_eq!(r.get(&i.id).status, "running");
    assert_eq!(r.unblocks(), 1);
    // The end is the end: a subscription that is over is not asked about any more.
    r.stripe.tell(&sub, |s| s.status = "canceled".into());
    r.nudge("evt_end", &sub);
    let asked = r.questions(&sub);
    r.clock(T0 + 30 * DAY);
    r.p.reconcile();
    assert_eq!(r.questions(&sub), asked);
}

#[test]
fn a_record_that_does_not_fit_what_stripe_said_is_looked_at_in_the_next_pass() {
    let r = rig();
    let (i, sub) = r.running("acme-shop", "solo");
    // The reading was right when it was made: the payment failed while the instance was still
    // being set up, and it was made `running` after that.
    r.p.patch(&i.id, &[("stripe_says", J::from("past_due"))])
        .unwrap();
    r.stripe.tell(&sub, |s| s.status = "past_due".into());
    r.p.reconcile();
    assert_eq!(r.get(&i.id).status, "past_due");
}

#[test]
fn a_stripe_that_does_not_answer_changes_nothing_and_the_event_comes_again() {
    let r = rig();
    let (i, sub) = r.running("acme-shop", "solo");
    r.stripe.tell(&sub, |s| s.status = "canceled".into());
    *r.stripe.fail.lock().unwrap() = Some("stripe down".into());
    let gone = json!({"id": sub});
    let sent = || r.deliver("evt_1", "customer.subscription.deleted", T0, gone.clone());
    assert!(matches!(sent(), Err(HookError::Failed(_))));
    assert_eq!(r.get(&i.id).status, "running");
    r.stripe.fail.lock().unwrap().take();
    sent().unwrap();
    assert_eq!(r.get(&i.id).status, "suspended");
    let asked = r.questions(&sub);
    sent().unwrap();
    assert_eq!(
        r.questions(&sub),
        asked,
        "an event that was applied is done"
    );
}

#[test]
fn a_busy_store_never_makes_an_event_one_of_nobody() {
    use obop_storage::testing::{Flaky, Mode};
    let (flaky, backend) = Flaky::memory();
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        Arc::new(Fake::default()),
    );
    let stripe = Arc::new(FakeStripe::new());
    p.set_billing(Some(stripe));
    flaky.set(Mode::All);
    // "No instance has this subscription" would be answered with 200, and the event lost.
    assert!(p.subscription_event("sub_1", None).is_err());
    flaky.set(Mode::Healthy);
    assert_eq!(p.subscription_event("sub_1", None), Ok(Outcome::Unmatched));
}

#[test]
fn a_subscription_stripe_does_not_know_changes_nothing_and_is_said_once() {
    let r = rig();
    let (i, _) = r.running("acme-shop", "solo");
    r.p.patch(
        &i.id,
        &[("stripe_subscription", J::from("sub_of_test_mode"))],
    )
    .unwrap();
    for n in 1..4 {
        r.clock(T0 + n * 6 * HOUR);
        r.p.reconcile();
    }
    assert_eq!(r.get(&i.id).status, "running");
    assert_eq!(r.blocks(), 0);
    let said = r.p.alerts();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("does not know the subscription"));
    // A word Stripe did not have when this was written: nothing is concluded from it.
    let r = rig();
    let (i, sub) = r.running("acme-shop", "solo");
    r.stripe.tell(&sub, |s| s.status = "hibernating".into());
    r.nudge("evt_1", &sub);
    r.nudge("evt_2", &sub);
    assert_eq!(r.get(&i.id).status, "running");
    assert_eq!(r.p.alerts().len(), 1);
}

#[test]
fn the_comparison_gives_up_on_a_stripe_that_is_down_and_nobody_loses_the_turn_for_good() {
    let r = rig();
    let mut ids = Vec::new();
    for n in 0..5 {
        let tok =
            r.p.signup(&format!("p{n}@example.test"), "another long password")
                .unwrap();
        let one = Rig {
            p: r.p.clone(),
            stripe: r.stripe.clone(),
            proxy: r.proxy.clone(),
            tok,
        };
        ids.push(one.running(&format!("shop-{n}"), "solo").1);
    }
    r.p.reconcile();
    r.clock(T0 + 6 * HOUR);
    // Three subscriptions Stripe always fails on would come first at every pass, and the others
    // never: they go to the end of the line instead.
    let before = r.stripe.reads().len();
    *r.stripe.fail.lock().unwrap() = Some("stripe down".into());
    r.p.compare();
    assert_eq!(r.stripe.reads().len(), before, "nothing was answered");
    r.stripe.fail.lock().unwrap().take();
    r.p.compare();
    let asked: Vec<&String> = ids.iter().filter(|s| r.questions(s) > 0).collect();
    assert_eq!(asked.len(), 5);
    let second: usize = r.stripe.reads().len() - before;
    assert_eq!(second, 2, "the three that failed wait for their next turn");
}

#[test]
fn money_that_is_on_its_way_keeps_what_is_there_and_starts_nothing() {
    let r = rig();
    let (i, sub) = r.running("acme-shop", "solo");
    // A renewal by bank debit: the subscription is active and its newest invoice open.
    r.stripe.bill(&sub, Bill::Open);
    r.nudge("evt_1", &sub);
    assert_eq!(r.get(&i.id).status, "running");
    // It fails, is tried again and comes.
    r.stripe.tell(&sub, |s| s.status = "past_due".into());
    r.nudge("evt_2", &sub);
    assert_eq!(r.get(&i.id).status, "past_due");
    r.stripe.tell(&sub, |s| s.status = "active".into());
    r.stripe.bill(&sub, Bill::Paid);
    r.nudge("evt_3", &sub);
    assert_eq!(r.get(&i.id).status, "running");
    assert_eq!((r.blocks(), r.unblocks()), (0, 0));
    // A suspended one is not brought back by money that is only on its way.
    r.stripe.tell(&sub, |s| s.status = "unpaid".into());
    r.nudge("evt_4", &sub);
    r.stripe.tell(&sub, |s| s.status = "active".into());
    r.stripe.bill(&sub, Bill::Open);
    r.nudge("evt_5", &sub);
    assert_eq!(r.get(&i.id).status, "suspended");
    r.stripe.bill(&sub, Bill::Paid);
    r.nudge("evt_6", &sub);
    assert_eq!(r.get(&i.id).status, "running");
}

#[test]
fn paid_until_follows_what_was_paid_and_only_moves_forward() {
    let r = rig();
    let (i, sub) = r.running("acme-shop", "solo");
    let mut n = 0;
    let mut told = |status: &str, end: u64, bill: Bill| {
        n += 1;
        r.stripe.tell(&sub, |s| {
            s.status = status.into();
            s.period_end = Some(end);
        });
        r.stripe.bill(&sub, bill);
        r.nudge(&format!("evt_{n}"), &sub);
        r.get(&i.id).paid_until
    };
    assert_eq!(told("active", T0 + 30 * DAY, Bill::Paid), T0 + 30 * DAY);
    // The next period has begun at Stripe and is not paid.
    assert_eq!(told("past_due", T0 + 60 * DAY, Bill::Open), T0 + 30 * DAY);
    assert_eq!(told("active", T0 + 60 * DAY, Bill::Paid), T0 + 60 * DAY);
    assert_eq!(told("active", T0 + 40 * DAY, Bill::Paid), T0 + 60 * DAY);
}

// ---- Z27: a change of plan, whoever makes it ----------------------------------------------------

#[test]
fn a_plan_switched_in_the_customer_portal_gives_the_dearer_plan_only_when_it_was_paid() {
    let r = rig();
    let (i, sub) = r.running("acme-shop", "solo");
    // The portal moved the price and charged nothing: it is billed with the next invoice.
    r.stripe
        .tell(&sub, |s| s.price = FakeStripe::right_price("business"));
    r.nudge("evt_1", &sub);
    let now = r.get(&i.id);
    assert_eq!(
        (now.plan.as_str(), now.pending_plan.as_str(), now.payment),
        ("solo", "business", "on_its_way")
    );
    assert_eq!(r.budget(), 4.0, "the key keeps the allowance that was paid");
    // An invoice for the old plan that is paid late does not pay for the new one.
    r.nudge("evt_2", &sub);
    assert_eq!(r.get(&i.id).plan, "solo");
    // The next invoice charges the new price and is paid.
    r.stripe.bill(&sub, Bill::Paid);
    r.nudge("evt_3", &sub);
    let now = r.get(&i.id);
    assert_eq!(
        (now.plan.as_str(), now.pending_plan.as_str(), now.payment),
        ("business", "", "")
    );
    assert_eq!(r.budget(), 35.0);
    // Down again: at once, whoever does it.
    r.stripe
        .tell(&sub, |s| s.price = FakeStripe::right_price("team"));
    r.nudge("evt_4", &sub);
    assert_eq!(r.get(&i.id).plan, "team");
    assert_eq!(r.budget(), 12.0);
}

#[test]
fn a_dearer_plan_at_a_wrong_price_is_not_given() {
    let r = rig();
    let (i, sub) = r.running("acme-shop", "solo");
    r.stripe.tell(&sub, |s| {
        s.price = FakeStripe::right_price("business");
        s.price.amount = Some(1900);
    });
    r.stripe.bill(&sub, Bill::Paid);
    r.nudge("evt_1", &sub);
    assert_eq!(r.get(&i.id).plan, "solo");
    assert_eq!(r.budget(), 4.0);
}

#[test]
fn two_price_ids_mixed_up_in_the_settings_take_no_plan_from_anybody() {
    let r = rig();
    // The setting of Solo names the price of Business, and the other way round.
    for (name, plan, id) in [
        ("acme-shop", "business", "price_solo"),
        ("beta-shop", "solo", "price_business"),
    ] {
        let (i, sub) = r.running(name, plan);
        r.stripe.tell(&sub, |s| s.price.id = id.into());
        r.nudge(&format!("evt_{name}"), &sub);
        let now = r.get(&i.id);
        assert_eq!(
            (now.plan.as_str(), now.pending_plan.as_str(), now.payment),
            (plan, "", ""),
            "everybody has what they pay for"
        );
    }
    assert_eq!(r.proxy_calls(|c| matches!(c, ProxyCall::Update(..))), 0);
}

#[test]
fn an_upgrade_that_wants_the_person_leads_to_stripes_page_and_counts_when_it_is_paid() {
    let r = rig();
    let (i, sub) = r.running("acme-shop", "solo");
    r.stripe.upgrades_are(Upgrade::WantsThePerson);
    let (now, url) = r.p.change_plan_paying(&r.tok, &i.id, "business").unwrap();
    let url = url.unwrap();
    assert!(url.starts_with("https://invoice.stripe.test/"), "{url}");
    assert_eq!(
        (now.plan.as_str(), now.pending_plan.as_str(), now.payment),
        ("solo", "business", "due")
    );
    assert_eq!(r.budget(), 4.0, "no allowance before the money");
    // The tab was closed: "Pay now" leads to the same page.
    assert_eq!(r.p.pay(&r.tok, &i.id).unwrap().1, Some(url));
    r.stripe.pay_the_change(&sub);
    // The event has not come yet, and there is nothing more to pay.
    let (now, url) = r.p.pay(&r.tok, &i.id).unwrap();
    assert_eq!(
        (now.plan.as_str(), now.payment, url),
        ("business", "", None)
    );
    assert_eq!(r.budget(), 35.0);
    r.nudge("evt_1", &sub);
    assert_eq!(
        r.proxy_calls(|c| matches!(c, ProxyCall::Update(..))),
        1,
        "the key was changed once"
    );
}

#[test]
fn an_upgrade_that_is_never_paid_lapses_and_one_that_is_taken_back_is_dropped() {
    let r = rig();
    let (i, sub) = r.running("acme-shop", "solo");
    r.stripe.upgrades_are(Upgrade::WantsThePerson);
    r.p.change_plan_paying(&r.tok, &i.id, "team").unwrap();
    // Stripe drops it after 23 hours and voids its invoice. The instance is paid for as before.
    r.stripe.drop_the_change(&sub);
    r.deliver(
        "evt_1",
        "customer.subscription.pending_update_expired",
        T0,
        json!({"id": sub}),
    )
    .unwrap();
    let now = r.get(&i.id);
    assert_eq!(
        (
            now.status.as_str(),
            now.plan.as_str(),
            now.pending_plan.as_str(),
            now.payment
        ),
        ("running", "solo", "", "")
    );
    // Asked for again and taken back by choosing the plan it is on.
    r.p.change_plan_paying(&r.tok, &i.id, "team").unwrap();
    assert_eq!(r.get(&i.id).pending_plan, "team");
    let (now, url) = r.p.change_plan_paying(&r.tok, &i.id, "solo").unwrap();
    assert_eq!((now.pending_plan.as_str(), url), ("", None));
    // With nothing waiting, choosing the plan it is on asks Stripe nothing.
    let calls = r.stripe.calls().len();
    r.p.change_plan_paying(&r.tok, &i.id, "solo").unwrap();
    assert_eq!(r.stripe.calls().len(), calls);
}

#[test]
fn an_upgrade_by_bank_debit_counts_when_the_money_is_there_and_not_before() {
    let r = rig();
    let (i, sub) = r.running("acme-shop", "solo");
    r.stripe.upgrades_are(Upgrade::Debit);
    let (now, url) = r.p.change_plan_paying(&r.tok, &i.id, "team").unwrap();
    assert_eq!(url, None, "there is nothing for the person to do");
    assert_eq!(
        (
            now.status.as_str(),
            now.plan.as_str(),
            now.pending_plan.as_str(),
            now.payment
        ),
        ("running", "solo", "team", "on_its_way")
    );
    assert_eq!(r.budget(), 4.0);
    // The bank refuses it: the instance owes the difference, and still has what it paid for.
    r.stripe.tell(&sub, |s| s.status = "past_due".into());
    r.nudge("evt_1", &sub);
    let now = r.get(&i.id);
    assert_eq!(
        (now.status.as_str(), now.plan.as_str()),
        ("past_due", "solo")
    );
    r.stripe.tell(&sub, |s| s.status = "active".into());
    r.stripe.bill(&sub, Bill::Paid);
    r.nudge("evt_2", &sub);
    let now = r.get(&i.id);
    assert_eq!(
        (
            now.status.as_str(),
            now.plan.as_str(),
            now.pending_plan.as_str()
        ),
        ("running", "team", "")
    );
    assert_eq!(r.budget(), 12.0);
}

#[test]
fn a_change_stripe_made_and_could_not_confirm_is_read_when_it_answers_again() {
    let r = rig();
    let (i, sub) = r.running("acme-shop", "solo");
    // The change is made, and Stripe stops answering before what became of it is read.
    let stripe = r.stripe.clone();
    let made = r.stripe.calls().len();
    r.stripe.after_the_next("change", move || {
        *stripe.fail.lock().unwrap() = Some("stripe down".into());
    });
    assert_eq!(
        r.p.change_plan_paying(&r.tok, &i.id, "team").unwrap_err(),
        BILLING_UNAVAILABLE
    );
    assert_eq!(
        r.stripe.calls()[made..],
        [StripeCall::ChangePlan(sub.clone(), "team".into())]
    );
    assert_eq!(r.get(&i.id).plan, "solo");
    r.stripe.fail.lock().unwrap().take();
    r.nudge("evt_1", &sub);
    assert_eq!(r.get(&i.id).plan, "team");
    assert_eq!(r.budget(), 12.0);
}

// ---- Z27: what an instance that has not paid keeps ----------------------------------------------

#[test]
fn a_past_due_instance_keeps_its_ai_for_a_week_and_gets_it_back_when_it_pays() {
    let r = rig();
    assert_eq!(r.p.past_due_ai_days(), 7);
    let (i, sub) = r.running("acme-shop", "solo");
    r.stripe.tell(&sub, |s| s.status = "past_due".into());
    r.nudge("evt_1", &sub);
    assert_eq!((r.get(&i.id).status.as_str(), r.blocks()), ("past_due", 0));
    // Stripe tries the card again and it fails again: the week does not start anew.
    r.clock(T0 + 5 * DAY);
    r.nudge("evt_2", &sub);
    r.clock(T0 + 7 * DAY - 1);
    r.p.reconcile();
    assert_eq!(r.blocks(), 0);
    // The day comes without any event.
    r.clock(T0 + 7 * DAY);
    r.p.reconcile();
    assert_eq!(r.get(&i.id).status, "past_due", "the instance goes on");
    assert_eq!(r.blocks(), 1);
    r.p.reconcile();
    assert_eq!(r.blocks(), 1);
    r.stripe.tell(&sub, |s| s.status = "active".into());
    r.nudge("evt_3", &sub);
    assert_eq!(r.get(&i.id).status, "running");
    assert_eq!(r.unblocks(), 1);
    // The next time it has a week again.
    r.stripe.tell(&sub, |s| s.status = "past_due".into());
    r.nudge("evt_4", &sub);
    assert_eq!(r.blocks(), 1);
}

#[test]
fn how_long_a_past_due_instance_keeps_its_ai_is_a_setting_and_can_be_changed_meanwhile() {
    let r = rig();
    r.p.set_past_due_ai_days(0);
    let (i, sub) = r.running("acme-shop", "solo");
    r.stripe.tell(&sub, |s| s.status = "past_due".into());
    r.nudge("evt_1", &sub);
    assert_eq!((r.get(&i.id).status.as_str(), r.blocks()), ("past_due", 1));
    // The operator gives everybody two weeks: the ones that are held get theirs back.
    r.p.set_past_due_ai_days(14);
    r.nudge("evt_2", &sub);
    assert_eq!((r.blocks(), r.unblocks()), (1, 1));
    // It ends unpaid: suspended, and one block more.
    r.stripe.tell(&sub, |s| s.status = "unpaid".into());
    r.nudge("evt_3", &sub);
    assert_eq!((r.get(&i.id).status.as_str(), r.blocks()), ("suspended", 2));
}
