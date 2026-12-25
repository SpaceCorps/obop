//! A payment that is under way (a bank debit, M158) and an order marked paid by hand (M161).

use crate::shop::*;
use obop_commands::HookReply;
use serde_json::{Value as J, json};

/// An order of two teapots at Stripe: the order, its total and the session.
fn ordered(e: &Env) -> (String, i64, String) {
    let r = e.buy("stoneware-teapot", "2", "stripe", &[]);
    assert_eq!(r.status, 303, "{}", r.body_str());
    let (oid, order) = e.last_order();
    let (sid, _) = e.stand.sessions().remove(0);
    (oid, order["total"].as_i64().unwrap(), sid)
}

fn now_is(e: &Env, order: &str) -> String {
    let p = e.payment_of(order);
    format!(
        "order {}, payment {}, returned at Stripe {}",
        e.order_state(order),
        p["state"].as_str().unwrap(),
        e.stand.refunded()
    )
}

/// The buyer finished Stripe's page with a bank debit: the money is under way.
fn debit_started(e: &Env, sid: &str) {
    e.stand.set(sid, |s| {
        s.status = "complete";
        s.payment_status = "unpaid";
        s.pi = Some("pi_debit".into());
    });
}

/// The time the order waits for its payment is over, and the sweep runs.
fn time_passed(e: &Env, order: &str) {
    e.set(ORDER, order, &[("reserved_until", json!(1))]);
    e.pay.sweep_expired();
}

#[test]
fn an_order_paid_by_bank_debit_waits_for_the_bank() {
    for notified in [true, false] {
        let e = env("stripe");
        let before = e.stock("stoneware-teapot");
        let (oid, _, sid) = ordered(&e);
        debit_started(&e, &sid);
        if notified {
            e.told("evt_done", "checkout.session.completed", &sid, "unpaid");
            let until = e.record(ORDER, &oid)["reserved_until"].as_u64().unwrap();
            assert!(until > now() + 20 * 86_400, "held for the bank: {until}");
        } else {
            // The notification was lost: the sweep asks Stripe.
            time_passed(&e, &oid);
        }
        // Another buyer's checkout runs the sweep later.
        e.pay.sweep_expired();
        assert_eq!(
            now_is(&e, &oid),
            "order pending, payment open, returned at Stripe 0"
        );
        assert_eq!(
            e.stock("stoneware-teapot"),
            before - 2,
            "the units are held"
        );
        // The buyer's page waits and offers no second payment.
        let page = e.get(&format!("/shop/pay/{}", e.token(&oid))).body_str();
        assert!(page.contains("We are waiting for the payment"), "{page}");
        assert!(!page.contains("Continue to payment"), "{page}");
        // Days later the bank paid.
        e.stand.set(&sid, |s| s.payment_status = "paid");
        let h = e.told(
            "evt_ok",
            "checkout.session.async_payment_succeeded",
            &sid,
            "paid",
        );
        assert_eq!(h, HookReply::Done);
        assert_eq!(
            now_is(&e, &oid),
            "order paid, payment succeeded, returned at Stripe 0"
        );
        assert_eq!(e.stock("stoneware-teapot"), before - 2);
    }
}

#[test]
fn a_refused_bank_debit_gives_the_units_back() {
    let e = env("stripe");
    let before = e.stock("stoneware-teapot");
    let (oid, _, sid) = ordered(&e);
    debit_started(&e, &sid);
    e.told("evt_done", "checkout.session.completed", &sid, "unpaid");
    e.told(
        "evt_no",
        "checkout.session.async_payment_failed",
        &sid,
        "unpaid",
    );
    assert_eq!(
        now_is(&e, &oid),
        "order cancelled, payment failed, returned at Stripe 0"
    );
    assert_eq!(e.stock("stoneware-teapot"), before);
}

#[test]
fn a_debit_nobody_heard_about_again_is_given_up_after_the_banks_time() {
    let e = env("stripe");
    let before = e.stock("stoneware-teapot");
    let (oid, _, sid) = ordered(&e);
    debit_started(&e, &sid);
    e.told("evt_done", "checkout.session.completed", &sid, "unpaid");
    // The bank's time has passed: the payment's own deadline, not only the order's.
    let pid = e.payment_of_id(&oid);
    let events: String = e.record(PAYMENT, &pid)["event_ids"]
        .as_str()
        .unwrap()
        .to_string();
    let past = events
        .split("processing-until:")
        .enumerate()
        .map(|(i, part)| match i {
            0 => part.to_string(),
            _ => format!("1{}", part.trim_start_matches(|c: char| c.is_ascii_digit())),
        })
        .collect::<Vec<_>>()
        .join("processing-until:");
    e.set(PAYMENT, &pid, &[("event_ids", json!(past))]);
    time_passed(&e, &oid);
    assert_eq!(
        now_is(&e, &oid),
        "order cancelled, payment expired, returned at Stripe 0"
    );
    assert_eq!(e.stock("stoneware-teapot"), before);
}

#[test]
fn a_page_nobody_paid_is_still_given_up() {
    let e = env("stripe");
    let before = e.stock("stoneware-teapot");
    let (oid, _, _) = ordered(&e);
    time_passed(&e, &oid);
    assert_eq!(
        now_is(&e, &oid),
        "order cancelled, payment expired, returned at Stripe 0"
    );
    assert_eq!(e.stock("stoneware-teapot"), before);
}

// ---- marked paid by hand -----------------------------------------------------------------------

#[test]
fn marking_an_order_paid_by_hand_closes_the_page_at_stripe() {
    let e = env("stripe");
    let (oid, _, sid) = ordered(&e);
    e.act(&e.manager(), "ecommerce_order.mark_paid", &oid)
        .unwrap();
    assert_eq!(e.stand.session(&sid).status, "expired");
    assert_eq!(e.order_state(&oid), "paid");
}

#[test]
fn a_second_payment_for_an_order_marked_paid_by_hand_is_returned() {
    let e = env("stripe");
    let (oid, total, sid) = ordered(&e);
    e.act(&e.manager(), "ecommerce_order.mark_paid", &oid)
        .unwrap();
    // The buyer paid the page in the moment before it was closed.
    e.stand.pay(&sid);
    e.told("evt_2nd", "checkout.session.completed", &sid, "paid");
    assert_eq!(
        (e.order_state(&oid).as_str(), e.stand.refunded()),
        ("paid", total)
    );
    // A redelivery returns nothing more.
    e.told("evt_2nd_again", "checkout.session.completed", &sid, "paid");
    assert_eq!(e.stand.refunded(), total);
    // The order's own refund is made by hand: that money did not go through Stripe.
    e.act(&e.manager(), "ecommerce_order.refund", &oid).unwrap();
    assert_eq!(
        now_is(&e, &oid),
        format!("order refunded, payment refunded, returned at Stripe {total}")
    );
}

#[test]
fn an_order_marked_paid_by_hand_can_be_refunded() {
    let e = env("stripe");
    let before = e.stock("stoneware-teapot");
    let (oid, _, _) = ordered(&e);
    e.act(&e.manager(), "ecommerce_order.mark_paid", &oid)
        .unwrap();
    e.act(&e.manager(), "ecommerce_order.refund", &oid).unwrap();
    // The bank transfer goes back by hand, as every manual payment (D62); nothing at Stripe.
    assert_eq!(
        now_is(&e, &oid),
        "order refunded, payment refunded, returned at Stripe 0"
    );
    assert_eq!(e.stock("stoneware-teapot"), before);
}

#[test]
fn a_free_order_can_be_refunded_and_its_units_go_back() {
    let e = env("stripe");
    e.free_delivery();
    let code = obop_storage::Fields::from_iter([
        ("code".to_string(), json!("ALLFREE")),
        ("kind".to_string(), json!("percent")),
        ("value".to_string(), json!(10_000)),
        ("active".to_string(), json!(true)),
    ]);
    e.store
        .backend()
        .insert(
            "ecommerce_discount_code",
            "01a2a800-0000-7000-8000-000000000001",
            &code,
        )
        .unwrap();
    let before = e.stock("stoneware-teapot");
    let r = e.buy("stoneware-teapot", "2", "stripe", &[("code", "ALLFREE")]);
    assert_eq!(r.status, 303, "{}", r.body_str());
    let (oid, order) = e.last_order();
    assert_eq!(order["total"], 0);
    // A session for nothing has no payment at Stripe (no-cost orders).
    let (sid, _) = e.stand.sessions().remove(0);
    e.stand.set(&sid, |s| {
        s.status = "complete";
        s.payment_status = "no_payment_required";
    });
    e.told(
        "evt_free",
        "checkout.session.completed",
        &sid,
        "no_payment_required",
    );
    assert_eq!(e.order_state(&oid), "paid");
    e.act(&e.manager(), "ecommerce_order.refund", &oid).unwrap();
    assert_eq!(
        now_is(&e, &oid),
        "order refunded, payment refunded, returned at Stripe 0"
    );
    assert_eq!(e.stock("stoneware-teapot"), before);
}

/// Staff see the payment in Stripe's dashboard and mark the order paid because the notification
/// was lost. When it comes at last it is THE payment, not a second one.
#[test]
fn a_late_notification_of_the_payment_staff_marked_by_hand_is_not_returned() {
    let e = env("stripe");
    let (oid, total, sid) = ordered(&e);
    e.stand.pay(&sid);
    e.act(&e.manager(), "ecommerce_order.mark_paid", &oid)
        .unwrap();
    e.told("evt_late", "checkout.session.completed", &sid, "paid");
    e.pay.sweep_expired();
    assert_eq!(
        (e.order_state(&oid).as_str(), e.stand.refunded()),
        ("paid", 0)
    );
    // And its refund goes through Stripe, once.
    e.act(&e.manager(), "ecommerce_order.refund", &oid).unwrap();
    assert_eq!(
        (e.order_state(&oid).as_str(), e.stand.refunded()),
        ("refunded", total)
    );
}

/// A record written before this change says `by-hand` and nothing about Stripe: the refund asks.
#[test]
fn a_payment_recorded_by_hand_before_is_refunded_through_stripe_if_stripe_has_the_money() {
    let e = env("stripe");
    let (oid, total, sid) = ordered(&e);
    e.act(&e.manager(), "ecommerce_order.mark_paid", &oid)
        .unwrap();
    let pid = e.payment_of_id(&oid);
    e.set(
        PAYMENT,
        &pid,
        &[("event_ids", J::String("[\"by-hand\"]".into()))],
    );
    e.stand.set(&sid, |s| {
        s.status = "complete";
        s.payment_status = "paid";
        s.pi = Some("pi_old".into());
    });
    e.act(&e.manager(), "ecommerce_order.refund", &oid).unwrap();
    assert_eq!(e.stand.refunded(), total);
    assert_eq!(e.order_state(&oid), "refunded");
}

#[test]
fn an_order_whose_bank_debit_is_on_its_way_is_not_marked_paid_by_hand() {
    let e = env("stripe");
    let (oid, _, sid) = ordered(&e);
    debit_started(&e, &sid);
    e.told("evt_done", "checkout.session.completed", &sid, "unpaid");
    let r = e.act(&e.manager(), "ecommerce_order.mark_paid", &oid);
    assert!(
        format!("{r:?}").contains("bank payment is on its way"),
        "{r:?}"
    );
    // In the language of the request.
    let _german = obop_commands::locale::scope(Some("de"));
    let r = e.act(&e.manager(), "ecommerce_order.mark_paid", &oid);
    assert!(format!("{r:?}").contains("Die Bankzahlung des K"), "{r:?}");
    assert_eq!(
        now_is(&e, &oid),
        "order pending, payment open, returned at Stripe 0"
    );
}
