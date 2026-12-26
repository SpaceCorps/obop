//! What Stripe is asked for and gives back is the money the shop shows (M157). Stripe counts ISK
//! and UGX with two decimals although they have none, and MGA with none although it has two
//! (docs.stripe.com/currencies).

use crate::shop::*;
use serde_json::json;

/// `(currency, price in obop's minor units, the same money in Stripe's units)`.
const MONEY: [(&str, i64, i64); 6] = [
    ("EUR", 5000, 5000),
    ("JPY", 5000, 5000),
    ("KWD", 5120, 5120),
    ("ISK", 5000, 500_000),
    ("UGX", 50_000, 5_000_000),
    ("MGA", 500_000, 5000),
];

/// A shop that sells the sencha for `minor` of `cur`, with free delivery, and one paid order.
fn ordered(cur: &str, minor: i64) -> (Env, String, String) {
    let e = env("stripe");
    e.free_delivery();
    let l = e.listing("sencha-green-tea");
    e.set(
        LISTING,
        &l,
        &[("price", json!(minor)), ("currency", json!(cur))],
    );
    let r = e.buy("sencha-green-tea", "1", "stripe", &[]);
    assert_eq!(r.status, 303, "{cur}: {}", r.body_str());
    let (oid, order) = e.last_order();
    assert_eq!(order["total"], minor, "{cur}");
    let (sid, _) = e.stand.sessions().remove(0);
    (e, oid, sid)
}

#[test]
fn stripe_is_asked_for_the_money_the_shop_shows_and_gives_back_the_same() {
    for by in ["webhook", "return page"] {
        for (cur, minor, stripe) in MONEY {
            let (e, oid, sid) = ordered(cur, minor);
            assert_eq!(
                e.stand.session(&sid).amount,
                stripe,
                "{cur}: asked at Stripe"
            );
            // The buyer pays what the page asks for, and Stripe reports exactly that.
            e.stand.pay(&sid);
            if by == "webhook" {
                e.told("evt_1", "checkout.session.completed", &sid, "paid");
            } else {
                e.get(&format!("/shop/pay/{}", e.token(&oid)));
            }
            assert_eq!(e.order_state(&oid), "paid", "{cur} by {by}");
            e.act(&e.manager(), "ecommerce_order.refund", &oid).unwrap();
            assert_eq!(
                e.stand.refunded(),
                stripe,
                "{cur} by {by}: returned at Stripe"
            );
            let p = e.payment_of(&oid);
            assert_eq!(
                p["refunded_amount"], minor,
                "{cur} by {by}: recorded as returned"
            );
        }
    }
}

#[test]
fn an_amount_stripe_cannot_charge_is_refused_before_the_buyer_is_sent_there() {
    // 5,000.50 ariary: Stripe takes whole ariary only.
    let e = env("stripe");
    e.free_delivery();
    let l = e.listing("sencha-green-tea");
    e.set(
        LISTING,
        &l,
        &[("price", json!(500_050)), ("currency", json!("MGA"))],
    );
    let r = e.buy("sencha-green-tea", "1", "stripe", &[]);
    assert_ne!(r.status, 303, "the buyer is not sent to Stripe");
    assert!(e.stand.sessions().is_empty(), "nothing was asked of Stripe");
    assert!(
        e.orders().iter().all(|(_, o)| o["state"] == "cancelled"),
        "no order is left waiting"
    );
}

#[test]
fn a_charge_stripe_took_in_another_amount_is_not_refunded_as_if_it_were_the_whole() {
    // A charge made while the unit was wrong: Stripe holds another amount than the order's. A
    // refund of the recorded amount would give back a part and call it all.
    let (e, oid, sid) = ordered("EUR", 5000);
    e.stand.pay(&sid);
    e.told("evt_1", "checkout.session.completed", &sid, "paid");
    assert_eq!(e.order_state(&oid), "paid");
    e.stand.set(&sid, |s| s.amount = 500_000);
    let r = e.act(&e.manager(), "ecommerce_order.refund", &oid);
    assert!(r.is_err(), "{r:?}");
    assert_eq!(e.stand.refunded(), 0);
    assert_eq!(e.order_state(&oid), "paid");
    assert_eq!(e.payment_of(&oid)["state"], "succeeded");
}
