//! The Stripe events of the control plane (audit BIL1, BIL4 to BIL7, BIL9, BIL10, BIL12, BIL14,
//! DOC7, SGN7) with a fake Stripe and a fake llmproxy: nothing here touches a network. The fake
//! signs with a secret of the shape Stripe hands out (`whsec_` and 64 hexadecimal characters,
//! valid base64), so every delivery below goes through the key derivation that used to fail.

use super::*;
use crate::alerts;
use billing::{Billing, Call as StripeCall, FakeStripe};
use llmproxy::{Call as ProxyCall, FakeProxy};
use obop_http::platform_billing::HookError;
use provision::Fake;

/// An arbitrary event time (seconds); events carry `created` so their order can be judged.
const T0: u64 = 1_900_000_000;

struct Rig {
    p: Arc<Platform>,
    fake: Arc<Fake>,
    stripe: Arc<FakeStripe>,
    proxy: Arc<FakeProxy>,
}

fn rig_with(stripe: FakeStripe, backend: Arc<dyn Backend>) -> Rig {
    // Every test starts on its own thread: keep the alert lines this one writes.
    alerts::keep();
    let fake = Arc::new(Fake::default());
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        fake.clone(),
    );
    let stripe = Arc::new(stripe);
    let proxy = Arc::new(FakeProxy::default());
    p.set_billing(Some(stripe.clone()));
    p.set_llmproxy(Some(proxy.clone()));
    Rig {
        p,
        fake,
        stripe,
        proxy,
    }
}

fn rig() -> Rig {
    rig_with(FakeStripe::new(), obop_storage::open("memory:").unwrap())
}

fn account(r: &Rig) -> String {
    r.p.signup("ada@example.test", "correct horse battery")
        .unwrap()
}

fn wait_for(p: &Platform, tok: &str, id: &str, status: &str) -> Instance {
    for _ in 0..3000 {
        let i = p.get(tok, id).unwrap();
        if i.status == status {
            return i;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!(
        "never reached {status}: {:?}",
        p.get(tok, id).map(|i| i.status)
    );
}

fn gone(p: &Platform, tok: &str, id: &str) {
    for _ in 0..3000 {
        if p.get(tok, id).is_err() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("instance never disappeared");
}

fn event(id: &str, ty: &str, created: u64, object: J) -> String {
    json!({"id": id, "type": ty, "created": created, "data": {"object": object}}).to_string()
}

/// A `checkout.session.completed` for `instance`; `status` is the session's `payment_status`
/// (`None`: the field is missing).
fn completed(id: &str, instance: &str, sub: &str, status: Option<&str>) -> String {
    let mut o = json!({"client_reference_id": instance, "customer": "cus_1", "subscription": sub, "mode": "subscription"});
    if let Some(s) = status {
        o["payment_status"] = json!(s);
    }
    event(id, "checkout.session.completed", T0, o)
}

fn deliver(p: &Arc<Platform>, body: &str) -> Result<(), HookError> {
    let sig = FakeStripe::signed(body, now());
    p.stripe_webhook(
        &|n| (n == "stripe-signature").then(|| sig.clone()),
        body.as_bytes(),
    )
}

fn awaiting(r: &Rig, tok: &str, name: &str, plan: &str) -> Instance {
    let (i, url) = r.p.create_instance_with(tok, name, plan, 2, true).unwrap();
    assert!(url.is_some());
    assert_eq!(i.status, "awaiting_payment");
    i
}

/// An instance that was paid for and is running, and its subscription id.
fn running(r: &Rig, tok: &str, name: &str, plan: &str) -> (Instance, String) {
    let i = awaiting(r, tok, name, plan);
    let sub = format!("sub_{name}");
    deliver(
        &r.p,
        &completed(&format!("evt_done_{name}"), &i.id, &sub, Some("paid")),
    )
    .unwrap();
    (wait_for(&r.p, tok, &i.id, "running"), sub)
}

fn record(r: &Rig, id: &str) -> Fields {
    r.p.backend.get(TABLE, id).unwrap().unwrap()
}

fn set_status(r: &Rig, id: &str, status: &str) {
    r.p.patch(id, &[("status", J::from(status))]).unwrap();
}

fn cancels(r: &Rig) -> usize {
    r.stripe
        .calls()
        .iter()
        .filter(|c| matches!(c, StripeCall::Cancel(_)))
        .count()
}

fn generates(r: &Rig) -> usize {
    r.proxy
        .calls()
        .iter()
        .filter(|c| matches!(c, ProxyCall::Generate(_)))
        .count()
}

fn made(r: &Rig) -> usize {
    r.fake.created.lock().unwrap().len()
}

// ---- BIL7: an event is written down only after it was applied ------------------------------

#[test]
fn an_event_that_failed_is_applied_by_the_retry_and_one_that_was_applied_is_not_applied_again() {
    let r = rig();
    let tok = account(&r);
    let i = awaiting(&r, &tok, "acme-shop", "solo");
    r.p.delete_instance(&tok, &i.id).unwrap();
    gone(&r.p, &tok, &i.id);
    // Its Checkout page stayed open and was paid: the subscription has to be cancelled.
    let late = event(
        "evt_late",
        "checkout.session.completed",
        T0,
        json!({"client_reference_id": i.id, "customer": "cus_9", "subscription": "sub_9", "mode": "subscription", "payment_status": "paid"}),
    );
    // Stripe is down: the event cannot be applied, the sender is told to try again (500) ...
    *r.stripe.fail.lock().unwrap() = Some("stripe down".into());
    assert!(matches!(deliver(&r.p, &late), Err(HookError::Failed(_))));
    assert_eq!(cancels(&r), 0);
    use obop_connectors::webhook::Seen;
    assert_eq!(
        Seen::seen(&*r.p.backend, "platform-stripe", "evt_late"),
        Ok(false),
        "a failed event leaves no claim behind"
    );
    // ... and the retry, with Stripe back, is applied, which a claim made first would have blocked.
    r.stripe.fail.lock().unwrap().take();
    deliver(&r.p, &late).unwrap();
    assert_eq!(cancels(&r), 1);
    assert_eq!(
        Seen::seen(&*r.p.backend, "platform-stripe", "evt_late"),
        Ok(true)
    );
    // The same event again (Stripe's second delivery, a resend from the Dashboard) is answered
    // and not applied twice.
    deliver(&r.p, &late).unwrap();
    deliver(&r.p, &late).unwrap();
    assert_eq!(cancels(&r), 1);
}

#[test]
fn an_event_applied_by_a_process_that_stopped_before_writing_it_down_is_applied_again_harmlessly() {
    let r = rig();
    let tok = account(&r);
    let i = awaiting(&r, &tok, "acme-shop", "solo");
    let done = completed("evt_1", &i.id, "sub_1", Some("paid"));
    // The process applied the event and was killed before it wrote the id down: simulate with
    // the apply alone, then deliver the event the way Stripe's retry would.
    let ev = r.stripe.verify(
        &|n| (n == "stripe-signature").then(|| FakeStripe::signed(&done, now())),
        done.as_bytes(),
        now(),
    );
    r.p.apply_event(&ev.unwrap()).unwrap();
    wait_for(&r.p, &tok, &i.id, "running");
    deliver(&r.p, &done).unwrap();
    deliver(&r.p, &done).unwrap();
    assert_eq!(made(&r), 1);
    assert_eq!(generates(&r), 1);
}

#[test]
fn a_busy_store_tells_stripe_to_retry_and_nothing_is_taken_for_a_replay() {
    use obop_storage::testing::{Flaky, Mode};
    let (flaky, backend) = Flaky::memory();
    let r = rig_with(FakeStripe::new(), backend);
    let tok = account(&r);
    let i = awaiting(&r, &tok, "acme-shop", "solo");
    let done = completed("evt_1", &i.id, "sub_1", Some("paid"));
    flaky.set(Mode::All);
    assert!(matches!(
        deliver(&r.p, &done),
        Err(HookError::Unavailable(_))
    ));
    flaky.set(Mode::Healthy);
    assert_eq!(r.p.get(&tok, &i.id).unwrap().status, "awaiting_payment");
    deliver(&r.p, &done).unwrap();
    wait_for(&r.p, &tok, &i.id, "running");
    assert_eq!(made(&r), 1);
}

#[test]
fn two_deliveries_of_one_event_at_the_same_time_start_provisioning_once() {
    let r = rig();
    let tok = account(&r);
    let i = awaiting(&r, &tok, "acme-shop", "team");
    let done = completed("evt_1", &i.id, "sub_1", Some("paid"));
    let gate = std::sync::Barrier::new(6);
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                gate.wait();
                deliver(&r.p, &done).unwrap();
            });
        }
    });
    wait_for(&r.p, &tok, &i.id, "running");
    assert_eq!(made(&r), 1, "one instance made");
    assert_eq!(generates(&r), 1, "one AI key made");
}

// ---- BIL6: payment status and the delayed methods --------------------------------------------

#[test]
fn only_a_paid_or_free_checkout_starts_provisioning() {
    for (status, starts) in [
        (Some("paid"), true),
        (Some("no_payment_required"), true),
        (Some("unpaid"), false),
        (Some("a_status_stripe_adds_later"), false),
        (None, false),
    ] {
        let r = rig();
        let tok = account(&r);
        let i = awaiting(&r, &tok, "acme-shop", "solo");
        deliver(&r.p, &completed("evt_1", &i.id, "sub_1", status)).unwrap();
        if starts {
            wait_for(&r.p, &tok, &i.id, "running");
            assert_eq!(made(&r), 1, "{status:?}");
        } else {
            assert_eq!(
                r.p.get(&tok, &i.id).unwrap().status,
                "awaiting_payment",
                "{status:?}"
            );
            assert_eq!(made(&r) + generates(&r), 0, "{status:?}: nothing made");
            // The ids are kept, so the payment that follows finds the instance.
            let f = record(&r, &i.id);
            assert_eq!(
                (
                    f["stripe_customer"].as_str(),
                    f["stripe_subscription"].as_str()
                ),
                (Some("cus_1"), Some("sub_1")),
                "{status:?}"
            );
        }
    }
}

#[test]
fn a_bank_debit_that_fails_never_provisions_and_one_that_succeeds_does_so_once() {
    let r = rig();
    let tok = account(&r);
    let i = awaiting(&r, &tok, "acme-shop", "team");
    deliver(&r.p, &completed("evt_1", &i.id, "sub_1", Some("unpaid"))).unwrap();
    alerts::take();
    deliver(
        &r.p,
        &event(
            "evt_2",
            "checkout.session.async_payment_failed",
            T0 + 5,
            json!({"client_reference_id": i.id, "customer": "cus_1", "subscription": "sub_1", "mode": "subscription", "payment_status": "unpaid"}),
        ),
    )
    .unwrap();
    let said = alerts::take();
    assert!(
        said.iter().any(|l| l.starts_with("ALERT obop-platform: ")
            && l.contains("delayed payment failed")),
        "{said:?}"
    );
    assert_eq!(r.p.get(&tok, &i.id).unwrap().status, "awaiting_payment");
    assert_eq!(made(&r) + generates(&r), 0);

    // The same instance, the debit going through this time: `async_payment_succeeded` is the
    // same start as a completed checkout, and the first paid invoice after it changes nothing.
    deliver(
        &r.p,
        &event(
            "evt_3",
            "checkout.session.async_payment_succeeded",
            T0 + 9,
            json!({"client_reference_id": i.id, "customer": "cus_1", "subscription": "sub_1", "mode": "subscription", "payment_status": "paid"}),
        ),
    )
    .unwrap();
    wait_for(&r.p, &tok, &i.id, "running");
    deliver(
        &r.p,
        &event(
            "evt_4",
            "invoice.paid",
            T0 + 10,
            json!({"subscription": "sub_1"}),
        ),
    )
    .unwrap();
    assert_eq!(made(&r), 1);
    assert_eq!(generates(&r), 1);
}

#[test]
fn the_first_paid_invoice_starts_an_instance_whose_checkout_was_unpaid() {
    let r = rig();
    let tok = account(&r);
    let i = awaiting(&r, &tok, "acme-shop", "solo");
    deliver(&r.p, &completed("evt_1", &i.id, "sub_1", Some("unpaid"))).unwrap();
    assert_eq!(r.p.get(&tok, &i.id).unwrap().status, "awaiting_payment");
    deliver(
        &r.p,
        &event(
            "evt_2",
            "invoice.paid",
            T0 + 3,
            json!({"subscription": "sub_1", "lines": {"data": [{"period": {"end": 1_902_000_000u64}}]}}),
        ),
    )
    .unwrap();
    let up = wait_for(&r.p, &tok, &i.id, "running");
    assert_eq!(up.paid_until, 1_902_000_000);
    assert_eq!(made(&r), 1);
}

// ---- BIL14: a Checkout Session that is not ours -----------------------------------------------

#[test]
fn a_checkout_session_that_is_not_ours_is_answered_and_ignored_without_an_alert() {
    let r = rig();
    let tok = account(&r);
    let i = awaiting(&r, &tok, "acme-shop", "solo");
    alerts::take();
    // A Payment Link or another integration on the same Stripe account: no instance reference.
    let foreign = event(
        "evt_f1",
        "checkout.session.completed",
        T0,
        json!({"customer": "cus_x", "subscription": "sub_x", "mode": "subscription", "payment_status": "paid"}),
    );
    deliver(&r.p, &foreign).unwrap();
    // An instance id this control plane never made.
    deliver(
        &r.p,
        &completed("evt_f2", "no-such-instance", "sub_y", Some("paid")),
    )
    .unwrap();
    // A one-off payment.
    deliver(
        &r.p,
        &event(
            "evt_f3",
            "checkout.session.completed",
            T0,
            json!({"client_reference_id": i.id, "mode": "payment", "payment_status": "paid"}),
        ),
    )
    .unwrap();
    let said = alerts::take();
    assert!(said.iter().all(|l| !l.contains("ALERT")), "{said:?}");
    assert_eq!(
        said.iter()
            .filter(|l| l.contains("not ours") || l.contains("does not know"))
            .count(),
        2,
        "{said:?}"
    );
    assert_eq!(r.p.get(&tok, &i.id).unwrap().status, "awaiting_payment");
    assert_eq!(made(&r) + generates(&r) + cancels(&r), 0);
}

// ---- the refusals are visible ---------------------------------------------------------------

#[test]
fn every_refused_webhook_writes_one_alert_line_with_the_reason_class_only() {
    let r = rig();
    let body = event(
        "evt_1",
        "customer.subscription.deleted",
        now(),
        json!({"id": "sub_1", "note": "MARKER_BODY_TEXT"}),
    );
    let good = FakeStripe::signed(&body, now());
    let v1 = good.split("v1=").nth(1).unwrap().to_string();
    let send = |header: Option<String>, body: &str| {
        alerts::take();
        let out = r.p.stripe_webhook(
            &|n| header.clone().filter(|_| n == "stripe-signature"),
            body.as_bytes(),
        );
        (out, alerts::take())
    };
    let signed = |b: &str| Some(FakeStripe::signed(b, now()));
    let not_json = "MARKER_BODY_TEXT is not json";
    let no_id = json!({"type": "invoice.paid", "note": "MARKER_BODY_TEXT"}).to_string();
    let no_sub = event(
        "evt_2",
        "checkout.session.completed",
        now(),
        json!({"client_reference_id": "i-1", "mode": "subscription", "note": "MARKER_BODY_TEXT"}),
    );
    for (header, body, want, class) in [
        (
            None,
            body.as_str(),
            HookError::Unauthorized,
            "missing signature header",
        ),
        (
            Some(good.replace("v1=", "v1=00")),
            body.as_str(),
            HookError::Unauthorized,
            "bad signature",
        ),
        (
            Some(FakeStripe::signed(&body, now() - 3600)),
            body.as_str(),
            HookError::Unauthorized,
            "stale timestamp",
        ),
        (
            Some(format!("t=yesterday,v1={v1}")),
            body.as_str(),
            HookError::Unauthorized,
            "bad signature timestamp",
        ),
        (
            signed(not_json),
            not_json,
            HookError::Malformed,
            "malformed event",
        ),
        (
            signed(&no_id),
            no_id.as_str(),
            HookError::Malformed,
            "malformed event",
        ),
        (
            signed(&no_sub),
            no_sub.as_str(),
            HookError::Malformed,
            "malformed event",
        ),
    ] {
        let (out, said) = send(header, body);
        assert_eq!(out, Err(want), "{class}");
        assert_eq!(
            said,
            [format!(
                "ALERT obop-platform: stripe webhook refused ({class})"
            )],
            "{class}"
        );
        // The reason class and nothing of the request: no body, no signature, no secret.
        let line = said.join("\n");
        assert!(
            !line.contains("MARKER_BODY_TEXT") && !line.contains(&v1) && !line.contains("whsec_"),
            "{line}"
        );
    }
    // A good delivery is silent.
    let (out, said) = send(Some(good), &body);
    assert_eq!(out, Ok(()));
    assert!(said.is_empty(), "{said:?}");
}

#[test]
fn an_event_of_the_other_stripe_mode_changes_nothing_and_says_so() {
    for key in ["sk_test_fake", "sk_live_fake"] {
        // A test-mode key hears test events (livemode false), a live key hears live ones.
        let key_is_live = key.starts_with("sk_live_");
        let r = rig_with(
            FakeStripe::with_key(key),
            obop_storage::open("memory:").unwrap(),
        );
        let tok = account(&r);
        let i = awaiting(&r, &tok, "acme-shop", "solo");
        let of = |live: bool, id: &str| {
            let mut ev: J =
                serde_json::from_str(&completed(id, &i.id, "sub_1", Some("paid"))).unwrap();
            ev["livemode"] = json!(live);
            ev.to_string()
        };
        alerts::take();
        // The wrong mode: answered, ignored, an alert.
        deliver(&r.p, &of(!key_is_live, "evt_wrong")).unwrap();
        let said = alerts::take();
        assert_eq!(
            said,
            [
                "ALERT obop-platform: stripe webhook refused (livemode does not match the Stripe key)"
            ],
            "{key}"
        );
        assert_eq!(r.p.get(&tok, &i.id).unwrap().status, "awaiting_payment");
        assert_eq!(made(&r), 0);
        // The right mode is applied.
        deliver(&r.p, &of(key_is_live, "evt_right")).unwrap();
        wait_for(&r.p, &tok, &i.id, "running");
        assert!(alerts::take().is_empty());
    }
    // An event that does not say (older shapes) is taken as before.
    let r = rig();
    let tok = account(&r);
    let i = awaiting(&r, &tok, "acme-shop", "solo");
    deliver(&r.p, &completed("evt_1", &i.id, "sub_1", Some("paid"))).unwrap();
    wait_for(&r.p, &tok, &i.id, "running");
}

// ---- DOC7: the late payment --------------------------------------------------------------------

#[test]
fn a_payment_for_a_deleted_instance_cancels_the_subscription_and_asks_for_a_refund_by_hand() {
    let r = rig();
    let tok = account(&r);
    let i = awaiting(&r, &tok, "acme-shop", "solo");
    r.p.delete_instance(&tok, &i.id).unwrap();
    gone(&r.p, &tok, &i.id);
    alerts::take();
    deliver(&r.p, &completed("evt_late", &i.id, "sub_9", Some("paid"))).unwrap();
    assert!(
        r.stripe
            .calls()
            .contains(&StripeCall::Cancel("sub_9".into()))
    );
    assert_eq!(made(&r) + generates(&r), 0);
    assert_eq!(
        alerts::take(),
        [
            "ALERT obop-platform: late payment for deleted instance, subscription cancelled, refund due (subscription sub_9)"
        ]
    );
    // Cancelling is all this does: nothing asks Stripe for a refund.
    assert!(
        r.stripe
            .calls()
            .iter()
            .all(|c| matches!(c, StripeCall::Checkout(_) | StripeCall::Cancel(_)))
    );
}

// ---- BIL5: events arrive in any order ----------------------------------------------------------

#[test]
fn an_older_event_never_undoes_a_newer_one_and_paid_until_only_moves_forward() {
    let r = rig();
    let tok = account(&r);
    let (i, sub) = running(&r, &tok, "acme-shop", "team");
    let status = || r.p.get(&tok, &i.id).unwrap().status;
    let unblocks = || {
        r.proxy
            .calls()
            .iter()
            .filter(|c| matches!(c, ProxyCall::Unblock(_)))
            .count()
    };

    // The subscription ends at T0+200; an `invoice.paid` made at T0+100 is retried and arrives
    // afterwards: it must not bring the instance back.
    deliver(
        &r.p,
        &event(
            "evt_d",
            "customer.subscription.deleted",
            T0 + 200,
            json!({"id": sub}),
        ),
    )
    .unwrap();
    assert_eq!(status(), "suspended");
    assert!(r.proxy.calls().contains(&ProxyCall::Block("hash-1".into())));
    alerts::take();
    deliver(
        &r.p,
        &event(
            "evt_old_paid",
            "invoice.paid",
            T0 + 100,
            json!({"subscription": sub, "lines": {"data": [{"period": {"end": 5000u64}}]}}),
        ),
    )
    .unwrap();
    assert_eq!(
        status(),
        "suspended",
        "an older paid invoice does not revive it"
    );
    assert_eq!(unblocks(), 0, "the key stays blocked");
    assert!(
        alerts::take()
            .iter()
            .any(|l| l.contains("older than one already applied"))
    );
    assert_eq!(r.p.get(&tok, &i.id).unwrap().paid_until, 5000);

    // A paid invoice made after the cancellation is a payment, and is taken as one.
    deliver(
        &r.p,
        &event(
            "evt_new_paid",
            "invoice.paid",
            T0 + 300,
            json!({"subscription": sub, "lines": {"data": [{"period": {"end": 9000u64}}]}}),
        ),
    )
    .unwrap();
    assert_eq!(status(), "running");
    assert_eq!(unblocks(), 1);
    assert_eq!(r.p.get(&tok, &i.id).unwrap().paid_until, 9000);

    // A payment failure made before that paid invoice does not mark the instance past due.
    deliver(
        &r.p,
        &event(
            "evt_old_fail",
            "invoice.payment_failed",
            T0 + 250,
            json!({"subscription": sub}),
        ),
    )
    .unwrap();
    assert_eq!(status(), "running");
    // One made after it does.
    deliver(
        &r.p,
        &event(
            "evt_fail",
            "invoice.payment_failed",
            T0 + 400,
            json!({"subscription": sub}),
        ),
    )
    .unwrap();
    assert_eq!(status(), "past_due");

    // Plan events are ordered among themselves and not with the payment events: this one was
    // made before the payment failure above and still moves the plan (nothing newer was seen).
    let upd = |id: &str, at: u64, price: &str, period_end: Option<u64>| {
        let mut o = json!({"id": sub, "items": {"data": [{"price": {"id": price}}]}});
        if let Some(t) = period_end {
            o["current_period_end"] = json!(t);
        }
        event(id, "customer.subscription.updated", at, o)
    };
    deliver(&r.p, &upd("evt_upd_mid", T0 + 350, "price_business", None)).unwrap();
    assert_eq!(r.p.get(&tok, &i.id).unwrap().plan, "business");
    deliver(&r.p, &upd("evt_upd_new", T0 + 500, "price_solo", None)).unwrap();
    assert_eq!(r.p.get(&tok, &i.id).unwrap().plan, "solo");
    // An older one that arrives after it neither moves the plan back nor the paid period back.
    deliver(&r.p, &upd("evt_upd_old", T0 + 420, "price_team", Some(100))).unwrap();
    let now_i = r.p.get(&tok, &i.id).unwrap();
    assert_eq!((now_i.plan.as_str(), now_i.paid_until), ("solo", 9000));
    // And a later period end moves it forward.
    deliver(
        &r.p,
        &upd("evt_upd_later", T0 + 600, "price_solo", Some(12_000)),
    )
    .unwrap();
    assert_eq!(r.p.get(&tok, &i.id).unwrap().paid_until, 12_000);
}

#[test]
fn events_without_a_time_are_taken_in_the_order_they_arrive() {
    let r = rig();
    let tok = account(&r);
    let (i, sub) = running(&r, &tok, "acme-shop", "solo");
    let plain =
        |id: &str, ty: &str, o: J| json!({"id": id, "type": ty, "data": {"object": o}}).to_string();
    deliver(
        &r.p,
        &plain(
            "evt_a",
            "invoice.payment_failed",
            json!({"subscription": sub}),
        ),
    )
    .unwrap();
    assert_eq!(r.p.get(&tok, &i.id).unwrap().status, "past_due");
    deliver(
        &r.p,
        &plain("evt_b", "invoice.paid", json!({"subscription": sub})),
    )
    .unwrap();
    assert_eq!(r.p.get(&tok, &i.id).unwrap().status, "running");
}

// ---- BIL4, PRX8: a plan change -----------------------------------------------------------------

#[test]
fn a_plan_can_only_be_changed_by_a_running_instance_that_is_paid_up() {
    let r = rig();
    let tok = account(&r);
    let (i, _) = running(&r, &tok, "acme-shop", "solo");
    let proxy_before = r.proxy.calls().len();
    for status in [
        "past_due",
        "suspended",
        "awaiting_payment",
        "provisioning",
        "failed",
        "deleting",
    ] {
        set_status(&r, &i.id, status);
        let e = r.p.change_plan(&tok, &i.id, "business").unwrap_err();
        assert!(
            e.contains("can only be changed while the instance is running"),
            "{status}: {e}"
        );
        assert!(!e.contains("Stripe") && !e.contains("sk_"), "{e}");
    }
    assert!(
        r.stripe
            .calls()
            .iter()
            .all(|c| !matches!(c, StripeCall::ChangePlan(..)))
    );
    assert_eq!(
        r.proxy.calls().len(),
        proxy_before,
        "the key was not touched"
    );
    set_status(&r, &i.id, "running");
    assert_eq!(
        r.p.change_plan(&tok, &i.id, "business").unwrap().plan,
        "business"
    );
}

#[test]
fn a_plan_change_stripe_refuses_changes_neither_the_plan_nor_the_key() {
    let r = rig();
    let tok = account(&r);
    let (i, _) = running(&r, &tok, "acme-shop", "solo");
    let proxy_before = r.proxy.calls().len();
    *r.stripe.fail.lock().unwrap() = Some("Your card was declined.".into());
    let e = r.p.change_plan(&tok, &i.id, "business").unwrap_err();
    assert_eq!(e, PLAN_CHANGE_FAILED);
    assert_eq!(r.p.get(&tok, &i.id).unwrap().plan, "solo");
    assert_eq!(
        r.proxy.calls().len(),
        proxy_before,
        "no bigger allowance without the payment"
    );
}

// ---- BIL12: what Stripe or the proxy said never reaches a customer -------------------------------

struct ProxyDown;

impl llmproxy::LlmProxy for ProxyDown {
    fn generate(&self, _: &llmproxy::NewKey) -> Result<llmproxy::GeneratedKey, String> {
        Err("the llmproxy answered 401: bad key sk-live-abcdef used".into())
    }
    fn update(&self, _: &str, _: &llmproxy::KeyLimits) -> Result<(), String> {
        Ok(())
    }
    fn block(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn unblock(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn delete(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn info(&self, _: &str) -> Result<llmproxy::KeyInfo, String> {
        Err("the llmproxy answered 401: bad key sk-live-abcdef used".into())
    }
    fn base_url(&self) -> String {
        "https://proxy.fake.test".into()
    }
}

#[test]
fn what_stripe_or_the_proxy_said_is_logged_and_never_shown_to_a_customer() {
    let r = rig();
    let tok = account(&r);
    let (i, _) = running(&r, &tok, "acme-shop", "solo");
    let stripe_said = "Stripe answered 401: Invalid API Key provided: sk_test_****abcd";
    *r.stripe.fail.lock().unwrap() = Some(stripe_said.into());
    let portal = r.p.billing_portal(&tok, &i.id).unwrap_err();
    let change = r.p.change_plan(&tok, &i.id, "team").unwrap_err();
    assert_eq!(portal, BILLING_UNAVAILABLE);
    assert_eq!(change, PLAN_CHANGE_FAILED);
    r.stripe.fail.lock().unwrap().take();

    r.p.set_llmproxy(Some(Arc::new(ProxyDown)));
    let usage = r.p.ai_usage(&tok, &i.id).unwrap_err();
    assert_eq!(usage, AI_USAGE_UNAVAILABLE);
    for said in [&portal, &change, &usage] {
        for leak in ["Stripe answered", "llmproxy", "sk_", "sk-", "abcd", "401"] {
            assert!(!said.contains(leak), "{leak} in {said}");
        }
    }
    // The same through the HTTP adapter the routes use.
    use obop_http::PlatformApi;
    let api = Api(r.p.clone());
    assert_eq!(api.ai_usage(&tok, &i.id).unwrap_err(), AI_USAGE_UNAVAILABLE);
}

// ---- BIL10, SGN7: the price ids ----------------------------------------------------------------

#[test]
fn the_control_plane_refuses_to_start_on_price_ids_that_are_the_same_or_not_prices() {
    let env = |solo: &str, team: &str, business: &str| {
        let m: std::collections::HashMap<String, String> = [
            ("OBOP_STRIPE_SECRET_KEY", "sk_test_x"),
            ("OBOP_STRIPE_WEBHOOK_SECRET", "whsec_x"),
            ("OBOP_PUBLIC_URL", "https://obop.test"),
            ("OBOP_STRIPE_PRICE_SOLO", solo),
            ("OBOP_STRIPE_PRICE_TEAM", team),
            ("OBOP_STRIPE_PRICE_BUSINESS", business),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        move |k: &str| m.get(k).cloned()
    };
    assert!(
        settings::billing_from(&env("price_1Solo", "price_2Team", "price_3Biz"))
            .unwrap()
            .is_some()
    );
    for (solo, team, business) in [
        ("price_1Same", "price_1Same", "price_3Biz"),
        ("price_1Solo", "price_2Team", "price_2Team"),
        ("price_1Solo", "prod_2Team", "price_3Biz"),
        ("price_1Solo", "price_2Team", "3Biz"),
    ] {
        let e = settings::billing_from(&env(solo, team, business))
            .err()
            .unwrap_or_else(|| panic!("{solo} {team} {business} was accepted"));
        for var in [
            "OBOP_STRIPE_PRICE_SOLO",
            "OBOP_STRIPE_PRICE_TEAM",
            "OBOP_STRIPE_PRICE_BUSINESS",
        ] {
            assert!(e.contains(var), "{var} in {e}");
        }
        for value in [solo, team, business] {
            assert!(!e.contains(value), "the value {value} is printed in {e}");
        }
    }
}
