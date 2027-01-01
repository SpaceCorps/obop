//! A free trial that becomes a paid plan in place (docs/ISSUES.md AA6): what changes when it is paid
//! for, what does not change until then, and what happens when a step is late, lost or refused. A
//! fake provisioner, a fake Stripe and a fake llmproxy; nothing here touches a network and nothing
//! sleeps for a backoff.

use super::*;
use billing::{Call as StripeCall, FakeStripe};
use llmproxy::{Call as ProxyCall, FakeProxy};
use obop_stripe_read::{Bill, Price};
use provision::Fake;
use subscribe::{
    AFTER_A_FAILED_PAYMENT_SECS, HAS_A_PLAN, LATE_EVENT_SECS, NOT_RUNNING, PAGE_SECS,
    PAYMENT_ON_ITS_WAY, PAYMENT_ON_ITS_WAY_SECS, TRIAL_IS_OVER,
};
use trial::TrialPolicy;

const T0: u64 = 1_800_000_000;
const DAY: u64 = 86_400;
const ENDS: u64 = T0 + 14 * DAY;

struct Rig {
    p: Arc<Platform>,
    fake: Arc<Fake>,
    stripe: Arc<FakeStripe>,
    proxy: Arc<FakeProxy>,
    tok: String,
}

fn plane(
    backend: Arc<dyn Backend>,
    fake: &Arc<Fake>,
    stripe: &Arc<FakeStripe>,
    proxy: &Arc<FakeProxy>,
) -> Arc<Platform> {
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        fake.clone(),
    );
    p.set_retry_policy(recovery::RetryPolicy::instant());
    p.set_clock(T0);
    p.set_billing(Some(stripe.clone()));
    p.set_llmproxy(Some(proxy.clone()));
    p.set_trial(Some(TrialPolicy {
        days: 14,
        max_instances: 10,
        per_account_per_day: 5,
    }));
    p
}

/// A control plane that offers the trial beside the plans, and an account on it.
fn rig() -> Rig {
    let (fake, stripe, proxy) = (
        Arc::new(Fake::default()),
        Arc::new(FakeStripe::new()),
        Arc::new(FakeProxy::default()),
    );
    let p = plane(
        obop_storage::open("memory:").unwrap(),
        &fake,
        &stripe,
        &proxy,
    );
    let tok = p
        .signup("ada@example.test", "correct horse battery")
        .unwrap();
    Rig {
        p,
        fake,
        stripe,
        proxy,
        tok,
    }
}

fn wait_for(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..3000 {
        if ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("never happened: {what}");
}

fn trial(r: &Rig, name: &str) -> Instance {
    let (i, _) =
        r.p.create_instance_with(&r.tok, name, plans::TRIAL, 2, true)
            .unwrap();
    wait_for("the trial runs", || {
        r.p.get(&r.tok, &i.id).unwrap().status == "running"
    });
    r.p.get(&r.tok, &i.id).unwrap()
}

fn record(r: &Rig, id: &str) -> Fields {
    r.p.backend.get(TABLE, id).unwrap().unwrap()
}

fn deliver(p: &Arc<Platform>, id: &str, kind: &str, object: J) {
    let body = json!({"id": id, "type": kind, "data": {"object": object}}).to_string();
    let sig = FakeStripe::signed(&body, now());
    p.stripe_webhook(
        &|n| (n == "stripe-signature").then(|| sig.clone()),
        body.as_bytes(),
    )
    .unwrap();
}

/// What Stripe says about a completed page: `status` is `paid`, or `unpaid` for a bank debit.
fn session(i: &Instance, sub: &str, status: &str, plan: &str) -> J {
    json!({
        "client_reference_id": i.id, "customer": "cus_1", "subscription": sub,
        "mode": "subscription", "payment_status": status,
        "metadata": {"instance": i.id, "plan": plan},
    })
}

fn pay(r: &Rig, i: &Instance, sub: &str, plan: &str) {
    deliver(
        &r.p,
        &format!("evt_{sub}"),
        "checkout.session.completed",
        session(i, sub, "paid", plan),
    );
}

/// The person finishes the page that is open, and no event says so.
fn finished_without_an_event(r: &Rig, i: &Instance, sub: &str) {
    let page = r.stripe.page_of(&i.id).unwrap().id;
    assert!(r.stripe.finish(&page, sub, true));
}

/// The service has the settings of the plan and nothing is owed any more.
fn wait_settled(r: &Rig, id: &str) {
    wait_for("the service has its settings", || {
        let f = record(r, id);
        f["settings_due"] == J::Bool(false) && f["lease_until"] == 0u64
    });
}

fn cancelled(r: &Rig) -> Vec<String> {
    r.stripe
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            StripeCall::Cancel(s) => Some(s),
            _ => None,
        })
        .collect()
}

#[test]
fn a_trial_that_is_paid_for_becomes_the_plan_in_place_with_its_data_and_an_ai_key() {
    let r = rig();
    let i = trial(&r, "acme");
    let before = record(&r, &i.id);

    let url = r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    assert!(url.starts_with("https://checkout.stripe.test/"), "{url}");
    let StripeCall::Checkout(c) = r.stripe.calls()[0].clone() else {
        panic!()
    };
    assert_eq!((c.instance_id.as_str(), c.plan), (i.id.as_str(), "team"));
    assert_eq!(c.expires_at, Some(T0 + PAGE_SECS));
    assert_eq!(
        c.key,
        format!("obop-checkout-{}-team-first-{}", i.id, T0 / 60)
    );
    assert!(
        c.success_url
            .ends_with(&format!("/app/?checkout=plan&instance={}", i.id)),
        "{}",
        c.success_url
    );
    // The page alone changes nothing a person can see, and makes no key.
    assert_eq!(r.p.get(&r.tok, &i.id).unwrap(), i);
    assert!(r.proxy.calls().is_empty());

    pay(&r, &i, "sub_1", "team");
    wait_settled(&r, &i.id);
    let now = r.p.get(&r.tok, &i.id).unwrap();
    assert_eq!((now.plan.as_str(), now.trial_ends_at), ("team", 0));
    assert!(now.ai && now.billing);
    assert_eq!((now.phase.as_str(), now.error.as_str()), ("", ""));
    // The same instance: the same service at the same address, made once and never taken down.
    let after = record(&r, &i.id);
    for k in [
        "slug",
        "url",
        "external_id",
        "status",
        "created_at",
        "image",
    ] {
        assert_eq!(after.get(k), before.get(k), "{k}");
    }
    assert_eq!(r.fake.created.lock().unwrap().len(), 1);
    assert!(r.fake.deleted.lock().unwrap().is_empty());
    // The running service was given the key and the limits of the plan.
    let configured = r.fake.configured.lock().unwrap().clone();
    assert_eq!(configured.len(), 1);
    let (slug, vars) = &configured[0];
    let var = |k: &str| {
        vars.iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
            .unwrap_or("")
    };
    assert_eq!(slug, "acme");
    assert_eq!(var("OBOP_AI_KEY"), FakeProxy::secret_of(1));
    assert_eq!(var("OBOP_AI_PLAN"), "team");
    assert_eq!(var("OBOP_AI_MODELS"), "claude-haiku-5-5,claude-sonnet-5-6");
    // It was made with the limits of a trial, and may call other services from now on (D117).
    let made = r.fake.created.lock().unwrap()[0].state_env.clone();
    assert_eq!(
        made,
        [
            ("OBOP_CONNECTORS_OUTBOUND", "trial".to_string()),
            ("OBOP_REQUIRE_MFA_FOR_ADMINS", "0".to_string())
        ]
    );
    assert_eq!(var("OBOP_REQUIRE_MFA_FOR_ADMINS"), "1");
    assert_eq!(var("OBOP_CONNECTORS_OUTBOUND"), "on");
    let ProxyCall::Generate(k) = r.proxy.calls()[0].clone() else {
        panic!()
    };
    assert_eq!(k.limits.max_budget_usd, 12.0);
    // The end of the trial comes and goes.
    r.p.set_clock(ENDS + DAY);
    assert_eq!(r.p.recover(), 0);
    assert_eq!(r.p.get(&r.tok, &i.id).unwrap().status, "running");
    // It is a plan like any other now: its place among the trials is free, and it has a portal.
    assert_eq!(
        r.p.subscribe(&r.tok, &i.id, "solo").unwrap_err(),
        HAS_A_PLAN
    );
    assert!(r.p.billing_portal(&r.tok, &i.id).is_ok());
    trial(&r, "second");
}

#[test]
fn a_page_that_is_never_paid_leaves_the_trial_with_the_end_it_had() {
    let r = rig();
    let i = trial(&r, "acme");
    r.p.subscribe(&r.tok, &i.id, "solo").unwrap();
    r.p.set_clock(ENDS - 1);
    assert_eq!(r.p.recover(), 0);
    assert_eq!(r.p.get(&r.tok, &i.id).unwrap(), i, "nothing changed");
    r.p.set_clock(ENDS);
    assert_eq!(r.p.recover(), 1, "the page closed long ago");
    wait_for("the trial is deleted", || {
        status_of(&record(&r, &i.id)) == "deleted"
    });
    assert!(cancelled(&r).is_empty() && r.proxy.calls().is_empty());
}

#[test]
fn a_trial_is_not_deleted_under_a_person_who_is_paying_and_pages_do_not_prolong_it() {
    let r = rig();
    let i = trial(&r, "acme");
    // Ten minutes before the end the person opens the page, and pays when the end has passed.
    r.p.set_clock(ENDS - 600);
    r.p.subscribe(&r.tok, &i.id, "solo").unwrap();
    r.p.set_clock(ENDS + 1_200);
    assert_eq!(r.p.recover(), 0, "the page may still be paid");
    // Another page is not to be had after the end, or a trial could be kept for ever.
    assert_eq!(
        r.p.subscribe(&r.tok, &i.id, "solo").unwrap_err(),
        TRIAL_IS_OVER
    );
    pay(&r, &i, "sub_1", "solo");
    wait_settled(&r, &i.id);
    r.p.set_clock(ENDS + 30 * DAY);
    assert_eq!(r.p.recover(), 0);
    assert_eq!(r.p.get(&r.tok, &i.id).unwrap().plan, "solo");

    // The same without a payment: the wait for the page has an end.
    let r = rig();
    let i = trial(&r, "acme");
    r.p.set_clock(ENDS - 600);
    r.p.subscribe(&r.tok, &i.id, "solo").unwrap();
    let kept = ENDS - 600 + PAGE_SECS + LATE_EVENT_SECS;
    r.p.set_clock(kept - 1);
    assert_eq!(r.p.recover(), 0);
    r.p.set_clock(kept);
    assert_eq!(r.p.recover(), 1);
}

#[test]
fn a_bank_debit_keeps_the_trial_until_the_money_is_there() {
    for by_invoice in [false, true] {
        let r = rig();
        let i = trial(&r, "acme");
        r.p.set_clock(ENDS - 600);
        r.p.subscribe(&r.tok, &i.id, "team").unwrap();
        deliver(
            &r.p,
            "evt_open",
            "checkout.session.completed",
            session(&i, "sub_1", "unpaid", "team"),
        );
        // Still a trial, with the end it had, and no key; a payment is on its way (`billing`).
        let waiting = r.p.get(&r.tok, &i.id).unwrap();
        assert_eq!(
            (waiting.plan.as_str(), waiting.trial_ends_at),
            ("trial", ENDS)
        );
        assert!(waiting.billing && !waiting.ai);
        assert!(r.proxy.calls().is_empty());
        assert_eq!(
            r.p.subscribe(&r.tok, &i.id, "solo").unwrap_err(),
            PAYMENT_ON_ITS_WAY
        );
        // What an event says about a subscription that is not paid yet does not make it a plan:
        // it only says where to look, and there the money is still on its way.
        r.stripe.tell("sub_1", |_| ());
        deliver(
            &r.p,
            "evt_upd",
            "customer.subscription.updated",
            json!({"id": "sub_1", "items": {"data": [{"price": {"id": "price_team"}}]}, "current_period_end": T0 + 60 * DAY}),
        );
        deliver(
            &r.p,
            "evt_no",
            "invoice.payment_failed",
            json!({"subscription": "sub_1"}),
        );
        assert_eq!(r.p.get(&r.tok, &i.id).unwrap(), waiting);
        // Days after the end the money is there.
        r.p.set_clock(ENDS + 5 * DAY);
        assert_eq!(r.p.recover(), 0, "kept for the payment");
        r.stripe.bill("sub_1", Bill::Paid);
        if by_invoice {
            deliver(
                &r.p,
                "evt_paid",
                "invoice.paid",
                json!({"subscription": "sub_1", "lines": {"data": [{"period": {"end": T0 + 60 * DAY}}]}}),
            );
        } else {
            deliver(
                &r.p,
                "evt_paid",
                "checkout.session.async_payment_succeeded",
                session(&i, "sub_1", "paid", "team"),
            );
        }
        wait_settled(&r, &i.id);
        let now = r.p.get(&r.tok, &i.id).unwrap();
        assert_eq!((now.plan.as_str(), now.trial_ends_at), ("team", 0));
        assert!(now.ai);
        assert!(cancelled(&r).is_empty());
    }
}

#[test]
fn a_bank_debit_that_fails_ends_its_subscription_and_the_trial_goes_on() {
    let r = rig();
    let i = trial(&r, "acme");
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    deliver(
        &r.p,
        "evt_open",
        "checkout.session.completed",
        session(&i, "sub_1", "unpaid", "team"),
    );
    // It fails when the trial is past its end: the person has a day to pay in another way.
    r.p.set_clock(ENDS + 3 * DAY);
    deliver(
        &r.p,
        "evt_failed",
        "checkout.session.async_payment_failed",
        session(&i, "sub_1", "unpaid", "team"),
    );
    assert!(
        r.p.alerts()
            .iter()
            .any(|a| a.contains("stays a free trial"))
    );
    r.p.reconcile();
    assert_eq!(cancelled(&r), ["sub_1"]);
    let still = r.p.get(&r.tok, &i.id).unwrap();
    assert_eq!((still.plan.as_str(), still.billing), ("trial", false));
    assert_eq!(still.status, "running");
    r.p.subscribe(&r.tok, &i.id, "solo").unwrap();
    // The day is over, and so is the page that was opened in it.
    r.p.set_clock(ENDS + 3 * DAY + AFTER_A_FAILED_PAYMENT_SECS);
    assert_eq!(r.p.recover(), 1);

    // One of which nothing more is heard does not keep the trial for ever.
    let r = rig();
    let i = trial(&r, "acme");
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    deliver(
        &r.p,
        "evt_open",
        "checkout.session.completed",
        session(&i, "sub_1", "unpaid", "team"),
    );
    r.p.set_clock(ENDS + PAYMENT_ON_ITS_WAY_SECS - 1);
    assert_eq!(r.p.recover(), 0);
    r.p.set_clock(ENDS + PAYMENT_ON_ITS_WAY_SECS);
    assert_eq!(r.p.recover(), 1);
    wait_for("its subscription ends with it", || {
        cancelled(&r) == ["sub_1"]
    });
    assert!(r.p.alerts()[0].contains("check Stripe"));
}

#[test]
fn a_second_page_that_is_paid_as_well_is_ended_and_flagged_for_a_refund() {
    let r = rig();
    let i = trial(&r, "acme");
    // Two tabs: the page of the first one is closed before the second one is given out.
    r.p.subscribe(&r.tok, &i.id, "business").unwrap();
    let first = r.stripe.page_of(&i.id).unwrap().id;
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    assert_eq!(r.stripe.open_pages(&i.id), 1);
    assert!(!r.stripe.finish(&first, "sub_0", true), "it takes no money");
    pay(&r, &i, "sub_1", "team");
    wait_settled(&r, &i.id);
    // Another payment comes all the same, on a link that somebody made by hand.
    pay(&r, &i, "sub_2", "business");
    let now = r.p.get(&r.tok, &i.id).unwrap();
    assert_eq!(now.plan, "team", "the first payment counts");
    let f = record(&r, &i.id);
    assert_eq!(f["stripe_subscription"], J::from("sub_1"));
    assert_eq!(f["refund_due"], J::Bool(true));
    assert_eq!(cancelled(&r), ["sub_2"]);
    assert!(r.p.alerts()[0].contains("second time") && r.p.alerts()[0].contains("refund due"));
    // The same event again, and the first one again, change nothing.
    pay(&r, &i, "sub_2", "business");
    pay(&r, &i, "sub_1", "team");
    assert_eq!(cancelled(&r), ["sub_2"]);
    assert_eq!(r.p.get(&r.tok, &i.id).unwrap(), now);
}

#[test]
fn money_that_is_there_counts_before_a_bank_debit_that_may_come() {
    let r = rig();
    let i = trial(&r, "acme");
    r.p.subscribe(&r.tok, &i.id, "solo").unwrap();
    // The first is paid on the page; the other two come on links that somebody made by hand.
    let open = |id: &str, sub: &str, plan: &str| {
        deliver(
            &r.p,
            id,
            "checkout.session.completed",
            session(&i, sub, "unpaid", plan),
        );
    };
    open("evt_a", "sub_a", "solo");
    // A second bank debit: the first keeps its place, and the second is ended before it is taken.
    open("evt_b", "sub_b", "team");
    assert_eq!(cancelled(&r), ["sub_b"]);
    assert_eq!(record(&r, &i.id)["stripe_subscription"], J::from("sub_a"));
    // A card pays at once: that subscription stays, and the one that waits for its debit ends.
    r.stripe
        .tell("sub_c", |s| s.price = FakeStripe::right_price("business"));
    r.stripe.bill("sub_c", Bill::Paid);
    pay(&r, &i, "sub_c", "business");
    wait_settled(&r, &i.id);
    assert_eq!(cancelled(&r), ["sub_b", "sub_a"]);
    let f = record(&r, &i.id);
    assert_eq!(f["stripe_subscription"], J::from("sub_c"));
    assert_eq!(f["plan"], J::from("business"));
    assert_eq!(f.get("refund_due"), None);
    // The debit goes through all the same: that money has to go back.
    r.stripe.bill("sub_a", Bill::Paid);
    deliver(
        &r.p,
        "evt_a2",
        "invoice.paid",
        json!({"subscription": "sub_a", "status_transitions": {"paid_at": now() + DAY}}),
    );
    let f = record(&r, &i.id);
    assert_eq!(f["plan"], J::from("business"));
    assert_eq!(f["refund_due"], J::Bool(true));
}

#[test]
fn a_payment_at_a_price_that_is_none_of_the_plans_makes_no_plan_of_a_trial() {
    let r = rig();
    let i = trial(&r, "acme");
    r.p.subscribe(&r.tok, &i.id, "business").unwrap();
    // The reference of the trial on a payment link for something else that costs one euro.
    r.stripe.tell("sub_1", |s| {
        s.price = Price {
            id: "price_sticker".into(),
            amount: Some(100),
            ..FakeStripe::right_price("solo")
        }
    });
    r.stripe.bill("sub_1", Bill::Paid);
    pay(&r, &i, "sub_1", "business");
    let still = r.p.get(&r.tok, &i.id).unwrap();
    assert_eq!((still.plan.as_str(), still.trial_ends_at), ("trial", ENDS));
    assert!(!still.ai && r.proxy.calls().is_empty() && cancelled(&r).is_empty());
    assert_eq!(r.p.alerts().len(), 1);
    assert!(r.p.alerts()[0].contains("none of the plans'"));
    // It is kept until somebody has looked at it, once said and not at every look.
    r.p.set_clock(ENDS + PAYMENT_ON_ITS_WAY_SECS - 1);
    r.p.reconcile();
    assert_eq!(status_of(&record(&r, &i.id)), "running");
    assert_eq!(r.p.alerts().len(), 1);
    // When it goes all the same, the money that came is flagged.
    r.p.set_clock(ENDS + PAYMENT_ON_ITS_WAY_SECS);
    assert_eq!(r.p.recover(), 1);
    wait_for("its subscription ends with it", || {
        cancelled(&r) == ["sub_1"]
    });
    wait_for("the money is flagged", || {
        record(&r, &i.id).get("refund_due") == Some(&J::Bool(true))
    });
}

#[test]
fn a_payment_whose_event_never_came_is_found() {
    // By the timer.
    let r = rig();
    let i = trial(&r, "acme");
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    finished_without_an_event(&r, &i, "sub_1");
    r.p.set_clock(T0 + settle::COMPARE_WAITING_SECS);
    r.p.reconcile();
    wait_settled(&r, &i.id);
    assert_eq!(r.p.get(&r.tok, &i.id).unwrap().plan, "team");

    // By the click of a person who wonders where the plan is: no second page.
    let r = rig();
    let i = trial(&r, "acme");
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    finished_without_an_event(&r, &i, "sub_1");
    assert_eq!(
        r.p.subscribe(&r.tok, &i.id, "team").unwrap_err(),
        HAS_A_PLAN
    );
    wait_settled(&r, &i.id);
    assert_eq!(r.p.get(&r.tok, &i.id).unwrap().plan, "team");

    // And at the latest before the trial is deleted.
    let r = rig();
    let i = trial(&r, "acme");
    r.p.set_clock(ENDS - 600);
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    finished_without_an_event(&r, &i, "sub_1");
    r.p.set_clock(ENDS + 2 * DAY);
    assert_eq!(r.p.recover(), 0, "it is a plan, and nothing is deleted");
    wait_settled(&r, &i.id);
    let now = r.p.get(&r.tok, &i.id).unwrap();
    assert_eq!(
        (now.plan.as_str(), now.status.as_str()),
        ("team", "running")
    );
    assert!(r.fake.deleted.lock().unwrap().is_empty() && cancelled(&r).is_empty());
}

#[test]
fn a_trial_is_not_deleted_while_stripe_cannot_say_whether_it_was_paid_for() {
    let r = rig();
    let i = trial(&r, "acme");
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    finished_without_an_event(&r, &i, "sub_1");
    *r.stripe.fail.lock().unwrap() = Some("Stripe is down".into());
    r.p.set_clock(ENDS + DAY);
    assert_eq!(r.p.recover(), 0);
    assert_eq!(status_of(&record(&r, &i.id)), "running");
    *r.stripe.fail.lock().unwrap() = None;
    assert_eq!(r.p.recover(), 0);
    wait_settled(&r, &i.id);
    assert_eq!(r.p.get(&r.tok, &i.id).unwrap().plan, "team");

    // A Stripe that never answers again does not keep a trial for ever.
    let r = rig();
    let i = trial(&r, "acme");
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    *r.stripe.fail.lock().unwrap() = Some("Stripe is down".into());
    r.p.set_clock(ENDS + PAYMENT_ON_ITS_WAY_SECS - 1);
    assert_eq!(r.p.recover(), 0);
    r.p.set_clock(ENDS + PAYMENT_ON_ITS_WAY_SECS);
    assert_eq!(r.p.recover(), 1);
    // One that nobody opened a page for needs no answer of Stripe's.
    let r = rig();
    let i = trial(&r, "acme");
    *r.stripe.fail.lock().unwrap() = Some("Stripe is down".into());
    r.p.set_clock(ENDS);
    assert_eq!(r.p.recover(), 1);
    wait_for("the trial is deleted", || {
        status_of(&record(&r, &i.id)) == "deleted"
    });
}

#[test]
fn a_trial_that_is_paid_for_while_its_end_is_decided_becomes_the_plan() {
    let r = rig();
    let i = trial(&r, "acme");
    r.p.set_clock(ENDS - 600);
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    deliver(
        &r.p,
        "evt_open",
        "checkout.session.completed",
        session(&i, "sub_1", "unpaid", "team"),
    );
    r.p.set_clock(ENDS + PAYMENT_ON_ITS_WAY_SECS);
    // The timer has read "the money is on its way" when the money comes, and its event with it.
    let (p, stripe, paid) = (
        r.p.clone(),
        r.stripe.clone(),
        session(&i, "sub_1", "paid", "team"),
    );
    r.stripe.after_the_next("subscription", move || {
        stripe.bill("sub_1", Bill::Paid);
        deliver(
            &p,
            "evt_paid",
            "checkout.session.async_payment_succeeded",
            paid,
        );
    });
    assert_eq!(r.p.recover(), 0);
    wait_settled(&r, &i.id);
    let now = r.p.get(&r.tok, &i.id).unwrap();
    assert_eq!(
        (now.plan.as_str(), now.status.as_str()),
        ("team", "running")
    );
    assert!(cancelled(&r).is_empty() && r.fake.deleted.lock().unwrap().is_empty());
}

#[test]
fn clicks_at_the_same_time_leave_one_page_that_can_be_paid() {
    let r = rig();
    let i = trial(&r, "acme");
    let urls: Vec<String> = std::thread::scope(|s| {
        let all: Vec<_> = (0..6)
            .map(|_| s.spawn(|| r.p.subscribe(&r.tok, &i.id, "team")))
            .collect();
        all.into_iter()
            .map(|t| t.join().unwrap().unwrap())
            .collect()
    });
    let open = r.stripe.page_of(&i.id).unwrap().url.unwrap();
    assert!(urls.iter().all(|u| *u == open), "{urls:?}");
    // Two plans at once: whoever got an address may find that page closed by the other, but there
    // are never two that take money, and the one that does is the one on the record.
    std::thread::scope(|s| {
        for plan in ["solo", "business", "team"] {
            let r = &r;
            let i = &i;
            s.spawn(move || {
                let _ = r.p.subscribe(&r.tok, &i.id, plan);
            });
        }
    });
    r.p.reconcile();
    assert!(r.stripe.open_pages(&i.id) <= 1);
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    assert_eq!(r.stripe.open_pages(&i.id), 1);
    pay(&r, &i, "sub_1", "team");
    wait_settled(&r, &i.id);
    assert_eq!(r.p.get(&r.tok, &i.id).unwrap().plan, "team");
}

#[test]
fn a_payment_for_a_trial_that_was_deleted_meanwhile_is_ended_and_flagged() {
    let r = rig();
    let i = trial(&r, "acme");
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    r.p.delete_instance(&r.tok, &i.id).unwrap();
    wait_for("the trial is deleted", || {
        status_of(&record(&r, &i.id)) == "deleted"
    });
    pay(&r, &i, "sub_1", "team");
    assert_eq!(cancelled(&r), ["sub_1"]);
    assert_eq!(record(&r, &i.id)["refund_due"], J::Bool(true));
    assert!(r.proxy.calls().is_empty() && r.fake.configured.lock().unwrap().is_empty());

    // The deletion of another one failed: there may be nothing left to sell.
    let i = trial(&r, "beta");
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    *r.fake.delete_fail.lock().unwrap() = Some("the provider is down".into());
    r.p.delete_instance(&r.tok, &i.id).unwrap();
    wait_for("the deletion failed", || {
        status_of(&record(&r, &i.id)) == "failed"
    });
    assert_eq!(
        r.p.subscribe(&r.tok, &i.id, "team").unwrap_err(),
        NOT_RUNNING
    );
    pay(&r, &i, "sub_2", "team");
    let f = record(&r, &i.id);
    assert_eq!(
        (f["plan"].as_str(), f["refund_due"].as_bool()),
        (Some("trial"), Some(true))
    );
    assert_eq!(cancelled(&r), ["sub_1", "sub_2"]);
}

#[test]
fn a_plan_whose_settings_could_not_be_put_in_place_is_tried_again_and_keeps_its_data() {
    let r = rig();
    let i = trial(&r, "acme");
    *r.fake.configure_fail.lock().unwrap() = Some("the service did not come up in time".into());
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    pay(&r, &i, "sub_1", "team");
    let attempts = |n: u64| {
        wait_for("the attempt has ended", || {
            let f = record(&r, &i.id);
            f["settings_attempts"] == n && f["lease_until"] == 0u64
        });
    };
    attempts(1);
    // It is paid for and it runs, whatever the AI key does.
    let now = r.p.get(&r.tok, &i.id).unwrap();
    assert_eq!(
        (now.plan.as_str(), now.status.as_str()),
        ("team", "running")
    );
    assert_eq!((now.trial_ends_at, now.error.as_str()), (0, ""));
    for n in 2..=recovery::MAX_ATTEMPTS {
        assert!(r.p.alerts().is_empty(), "attempt {n}");
        wait_for("the reconciler takes it up", || r.p.recover() == 1);
        attempts(n);
    }
    assert!(r.p.alerts()[0].contains("still has the settings of a free trial"));
    // One key for all the attempts: the one before is gone each time.
    assert_eq!(r.proxy.live_keys().len(), 1);
    *r.fake.configure_fail.lock().unwrap() = None;
    wait_for("the reconciler takes it up", || r.p.recover() == 1);
    wait_settled(&r, &i.id);
    let configured = r.fake.configured.lock().unwrap().clone();
    let last = FakeProxy::secret_of(recovery::MAX_ATTEMPTS as u32 + 1);
    assert!(
        configured[0]
            .1
            .contains(&("OBOP_AI_KEY".to_string(), last.clone())),
        "the service has the key that is live"
    );
    assert_eq!(r.p.recover(), 0, "nothing is owed any more");
    assert_eq!(record(&r, &i.id)["failure"], J::from(""));
    assert!(r.fake.deleted.lock().unwrap().is_empty());
}

#[test]
fn a_restart_while_the_settings_are_put_in_place_is_taken_up_when_the_lease_runs_out() {
    let r = rig();
    let i = trial(&r, "acme");
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    // The first process stops in the middle of it.
    let held = r.fake.configuring.lock().unwrap();
    pay(&r, &i, "sub_1", "team");
    wait_for("the key is on the record", || {
        !record(&r, &i.id)["ai_key_id"].as_str().unwrap().is_empty()
    });
    let next = plane(r.p.backend.clone(), &r.fake, &r.stripe, &r.proxy);
    next.set_clock(T0 + 299);
    assert_eq!(next.recover(), 0, "the other process may still be at it");
    next.set_clock(T0 + 300);
    assert_eq!(next.recover(), 1);
    drop(held);
    wait_settled(&r, &i.id);
    assert_eq!(r.proxy.live_keys().len(), 1);
    assert_eq!(next.get(&r.tok, &i.id).unwrap().plan, "team");
}

#[test]
fn a_plan_that_is_deleted_while_its_settings_are_put_in_place_leaves_nothing_behind() {
    let r = rig();
    let i = trial(&r, "acme");
    r.p.subscribe(&r.tok, &i.id, "team").unwrap();
    let held = r.fake.configuring.lock().unwrap();
    pay(&r, &i, "sub_1", "team");
    wait_for("the settings are being put in place", || {
        !record(&r, &i.id)["ai_key_id"].as_str().unwrap().is_empty()
    });
    r.p.delete_instance(&r.tok, &i.id).unwrap();
    drop(held);
    wait_for("the instance is deleted", || {
        status_of(&record(&r, &i.id)) == "deleted"
    });
    wait_for("its key and its subscription end with it", || {
        r.proxy.live_keys().is_empty() && cancelled(&r) == ["sub_1"]
    });
}

#[test]
fn what_cannot_be_bought_is_refused_before_stripe_is_asked() {
    let r = rig();
    let i = trial(&r, "acme");
    let mal =
        r.p.signup("mal@example.test", "correct horse battery")
            .unwrap();
    assert_eq!(
        r.p.subscribe(&mal, &i.id, "solo").unwrap_err(),
        "no such instance"
    );
    assert_eq!(
        r.p.subscribe("nobody", &i.id, "solo").unwrap_err(),
        "not signed in"
    );
    for plan in ["trial", "gold", ""] {
        assert_eq!(
            r.p.subscribe(&r.tok, &i.id, plan).unwrap_err(),
            "choose a plan: solo, team or business"
        );
    }
    // An account that holds an instance on Solo already: the plan has room for one.
    let (other, _) =
        r.p.create_instance_with(&r.tok, "other", "solo", 2, true)
            .unwrap();
    pay(&r, &other, "sub_other", "solo");
    let e = r.p.subscribe(&r.tok, &i.id, "solo").unwrap_err();
    assert_eq!(
        e,
        "the Solo plan allows 1 instance; choose a bigger plan to add more"
    );
    assert!(r.p.subscribe(&r.tok, &i.id, "business").is_ok());
    // Stripe says no: the trial is what it was.
    *r.stripe.fail.lock().unwrap() = Some("no such price".into());
    assert_eq!(
        r.p.subscribe(&r.tok, &i.id, "business").unwrap_err(),
        "payment could not be started, try again in a minute"
    );
    // Without Stripe there is nothing to buy, as on a control plane that only offers the trial.
    r.p.set_billing(None);
    assert_eq!(
        r.p.subscribe(&r.tok, &i.id, "business").unwrap_err(),
        "billing is not set up"
    );
    assert_eq!(r.p.get(&r.tok, &i.id).unwrap().plan, "trial");
}

/// A free trial is none of the instances a plan counts, for a change of plan as for a new instance.
#[test]
fn a_running_trial_does_not_stand_in_the_way_of_a_change_of_plan() {
    let r = rig();
    let (i, _) =
        r.p.create_instance_with(&r.tok, "shop", "solo", 2, true)
            .unwrap();
    pay(&r, &i, "sub_shop", "solo");
    wait_for("the instance runs", || {
        r.p.get(&r.tok, &i.id).unwrap().status == "running"
    });
    trial(&r, "acme");
    assert_eq!(r.p.change_plan(&r.tok, &i.id, "team").unwrap().plan, "team");
}

#[test]
fn without_an_ai_proxy_the_plan_is_set_and_the_service_may_call_out() {
    let r = rig();
    r.p.set_llmproxy(None);
    let i = trial(&r, "acme");
    r.p.subscribe(&r.tok, &i.id, "solo").unwrap();
    pay(&r, &i, "sub_1", "solo");
    let now = r.p.get(&r.tok, &i.id).unwrap();
    assert_eq!((now.plan.as_str(), now.trial_ends_at), ("solo", 0));
    assert!(now.billing && !now.ai);
    // There is no key to hand over, and the instance leaves the limits of a trial (D117).
    wait_settled(&r, &i.id);
    assert_eq!(
        *r.fake.configured.lock().unwrap(),
        [(
            "acme".to_string(),
            vec![
                ("OBOP_CONNECTORS_OUTBOUND".to_string(), "on".to_string()),
                ("OBOP_REQUIRE_MFA_FOR_ADMINS".to_string(), "1".to_string())
            ]
        )]
    );
    assert_eq!(r.p.recover(), 0);
}
