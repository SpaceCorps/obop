//! The two shapes Stripe has used for the same things, and what each state means.

use obop_stripe_read::{Bill, Invoice, Page, Price, Session, Standing, Subscription};
use serde_json::{Value as J, json};

fn price(id: &str, cents: i64) -> J {
    json!({"id": id, "active": true, "currency": "eur", "unit_amount": cents, "billing_scheme": "per_unit",
        "recurring": {"interval": "month", "interval_count": 1, "usage_type": "licensed"}, "transform_quantity": null})
}

fn invoice(status: &str, lines: &[(&str, i64)]) -> J {
    json!({"id": "in_1", "status": status, "hosted_invoice_url": "https://invoice.stripe.test/i/1",
        "lines": {"data": lines.iter().map(|(p, a)| json!({"amount": a, "price": {"id": p}})).collect::<Vec<_>>()}})
}

fn subscription(status: &str, invoice: J) -> J {
    json!({"id": "sub_1", "customer": "cus_1", "status": status, "latest_invoice": invoice,
        "items": {"data": [{"id": "si_1", "price": price("price_solo", 1900), "current_period_end": 1_900_000_000u64}]},
        "default_payment_method": {"type": "card"}})
}

fn standing(status: &str, invoice: J) -> Standing {
    Subscription::read(&subscription(status, invoice))
        .unwrap()
        .standing()
}

#[test]
fn a_page_is_open_finished_or_over_and_a_word_nobody_knows_says_nothing() {
    let read = |status: J| {
        Session::read(
            &json!({"id": "cs_1", "status": status, "url": "https://checkout.stripe.test/c/1",
            "customer": {"id": "cus_1"}, "subscription": "sub_1"}),
        )
        .unwrap()
    };
    assert_eq!(read(json!("open")).page, Page::Open);
    assert_eq!(read(json!("complete")).page, Page::Complete);
    assert_eq!(read(json!("expired")).page, Page::Expired);
    assert_eq!(read(json!("something_new")).page, Page::Unknown);
    assert_eq!(read(J::Null).page, Page::Unknown);
    // An expanded customer and a plain id read the same.
    let s = read(json!("open"));
    assert_eq!(
        (s.customer.as_str(), s.subscription.as_str()),
        ("cus_1", "sub_1")
    );
    assert_eq!(s.url.as_deref(), Some("https://checkout.stripe.test/c/1"));
    // An error body, or anything else, is not a page.
    assert_eq!(
        Session::read(&json!({"error": {"message": "no such session"}})),
        None
    );
    assert_eq!(
        Session::read(&json!({"id": "sub_1", "status": "open"})),
        None
    );
}

#[test]
fn a_live_subscription_is_paid_up_only_with_an_invoice_that_is_paid() {
    let line = [("price_solo", 1900)];
    assert_eq!(standing("active", invoice("paid", &line)), Standing::Paid);
    // A bank debit on its way, and a renewal that is about to be charged.
    assert_eq!(
        standing("active", invoice("open", &line)),
        Standing::Waiting
    );
    assert_eq!(
        standing("active", invoice("draft", &line)),
        Standing::Waiting
    );
    // A void or written-off invoice proves nothing by itself.
    assert_eq!(
        standing("active", invoice("void", &line)),
        Standing::Waiting
    );
    assert_eq!(
        standing("active", invoice("uncollectible", &line)),
        Standing::Waiting
    );
    assert_eq!(standing("active", J::Null), Standing::Waiting);
    assert_eq!(
        standing("active", json!("in_1")),
        Standing::Waiting,
        "an id says nothing"
    );
    assert_eq!(standing("trialing", J::Null), Standing::Paid);
}

#[test]
fn an_earlier_paid_invoice_speaks_for_a_live_subscription_when_the_newest_asks_for_nothing() {
    let with_paid = |newest: &str, pending: bool| {
        let mut v = subscription("active", invoice(newest, &[("price_business", 11_000)]));
        if pending {
            v["pending_update"] = json!({"expires_at": 1_800_000_000u64,
                "subscription_items": [{"id": "si_1", "price": price("price_business", 12_900)}]});
        }
        let mut s = Subscription::read(&v).unwrap();
        assert!(s.asks_for_the_paid_one(), "{newest}");
        s.paid = Invoice::read(&invoice("paid", &[("price_solo", 1900)]));
        s
    };
    // The invoice of a change that was never paid was voided: the old plan is still paid for.
    assert_eq!(with_paid("void", false).standing(), Standing::Paid);
    // The change waits for its payment: the same.
    let waiting = with_paid("open", true);
    assert_eq!(waiting.standing(), Standing::Paid);
    let p = waiting.pending.clone().unwrap();
    assert_eq!(
        (p.price.as_str(), p.expires_at),
        ("price_business", 1_800_000_000)
    );
    // A renewal that is being charged is not paid because the month before was.
    assert_eq!(with_paid("open", false).standing(), Standing::Waiting);
    assert_eq!(with_paid("draft", false).standing(), Standing::Waiting);
    // A paid newest invoice needs no second question.
    let paid = Subscription::read(&subscription(
        "active",
        invoice("paid", &[("price_solo", 1900)]),
    ))
    .unwrap();
    assert!(!paid.asks_for_the_paid_one());
    // Nor does one that is over.
    let over = Subscription::read(&subscription("canceled", invoice("open", &[]))).unwrap();
    assert!(!over.asks_for_the_paid_one());
}

#[test]
fn every_word_of_stripe_has_its_meaning_and_a_new_one_has_none() {
    let paid = || invoice("paid", &[("price_solo", 1900)]);
    for (status, want) in [
        ("incomplete", Standing::Waiting),
        ("past_due", Standing::Late),
        ("unpaid", Standing::Stopped),
        ("paused", Standing::Stopped),
        ("canceled", Standing::Ended),
        ("incomplete_expired", Standing::Ended),
        ("a_status_stripe_adds_later", Standing::Unknown),
        ("", Standing::Unknown),
    ] {
        assert_eq!(standing(status, paid()), want, "{status}");
    }
}

#[test]
fn a_dearer_price_counts_only_on_a_paid_invoice_that_charges_for_it() {
    let sub = |newest: J| {
        let mut v = subscription("active", newest);
        v["items"]["data"][0]["price"] = price("price_business", 12_900);
        Subscription::read(&v).unwrap()
    };
    // The change was billed (the rest of the old price as a credit, the new one charged) and paid.
    let billed = [("price_solo", -900), ("price_business", 6_100)];
    assert!(sub(invoice("paid", &billed)).price_is_paid());
    assert!(!sub(invoice("open", &billed)).price_is_paid());
    // A switch in the customer portal that nothing was charged for: the paid invoice is last
    // month's, for the old price.
    assert!(!sub(invoice("paid", &[("price_solo", 1900)])).price_is_paid());
    // Only a credit of that price is no payment for it.
    assert!(
        !sub(invoice(
            "paid",
            &[("price_business", -6_100), ("price_solo", 900)]
        ))
        .price_is_paid()
    );
    // A renewal under a full discount was charged, at nothing.
    assert!(sub(invoice("paid", &[("price_business", 0)])).price_is_paid());
    assert!(!sub(J::Null).price_is_paid());
}

#[test]
fn both_shapes_of_an_invoice_and_of_a_subscription_read_the_same() {
    let old = json!({"id": "in_1", "status": "paid", "subscription": "sub_1", "amount_paid": 1900,
        "status_transitions": {"paid_at": 1_800_000_000u64},
        "lines": {"data": [{"amount": 1900, "price": {"id": "price_solo"}}]}});
    let new = json!({"id": "in_1", "status": "paid", "amount_paid": 1900,
        "parent": {"subscription_details": {"subscription": "sub_1"}},
        "status_transitions": {"paid_at": 1_800_000_000u64},
        "lines": {"data": [{"amount": 1900, "pricing": {"price_details": {"price": "price_solo"}}}]}});
    for v in [&old, &new] {
        assert_eq!(Invoice::subscription(v), "sub_1");
        assert_eq!(Invoice::paid_at(v), Some(1_800_000_000));
        let i = Invoice::read(v).unwrap();
        assert_eq!(i.bill, Bill::Paid);
        assert_eq!(i.lines, [("price_solo".to_string(), 1900)]);
    }
    // One that is not paid, and one of no subscription.
    assert_eq!(
        Invoice::paid_at(&json!({"id": "in_2", "status": "open"})),
        None
    );
    assert_eq!(
        Invoice::subscription(&json!({"id": "in_2", "subscription": null})),
        ""
    );

    let mut top = subscription("active", J::Null);
    top["items"]["data"][0]["current_period_end"] = J::Null;
    top["current_period_end"] = json!(1_900_000_000u64);
    for v in [subscription("active", J::Null), top] {
        let s = Subscription::read(&v).unwrap();
        assert_eq!(s.period_end, Some(1_900_000_000));
        assert_eq!((s.item.as_str(), s.customer.as_str()), ("si_1", "cus_1"));
    }
    assert_eq!(Subscription::read(&json!({"error": {}})), None);
}

#[test]
fn the_end_of_a_subscription_is_when_it_ended_and_not_when_the_end_was_asked_for() {
    let mut v = subscription("active", J::Null);
    v["canceled_at"] = json!(1_800_000_000u64);
    v["cancel_at_period_end"] = json!(true);
    assert_eq!(Subscription::read(&v).unwrap().ended_at, None);
    v["status"] = json!("canceled");
    v["ended_at"] = json!(1_802_000_000u64);
    assert_eq!(
        Subscription::read(&v).unwrap().ended_at,
        Some(1_802_000_000)
    );
}

#[test]
fn a_bank_debit_is_known_by_its_payment_method() {
    let by = |kind: J| {
        let mut v = subscription("active", J::Null);
        v["default_payment_method"] = kind;
        Subscription::read(&v).unwrap().by_debit()
    };
    assert!(by(json!({"id": "pm_1", "type": "sepa_debit"})));
    assert!(by(json!({"id": "pm_1", "type": "us_bank_account"})));
    assert!(!by(json!({"id": "pm_1", "type": "card"})));
    assert!(!by(json!("pm_1")), "an id alone does not say");
    assert!(!by(J::Null));
}

#[test]
fn a_price_that_is_not_the_plans_says_what_differs_and_never_its_id() {
    let good = Price::read(&price("price_1Solo", 1900)).unwrap();
    assert!(good.unlike(1900, "eur").is_empty());
    assert!(good.unlike(1900, "EUR").is_empty());
    let with = |k: &str, v: J| {
        let mut p = price("price_1Solo", 1900);
        p[k] = v;
        Price::read(&p).unwrap().unlike(1900, "eur")
    };
    for (said, want) in [
        (
            with("unit_amount", json!(12_900)),
            "it costs 129.00 and not 19.00",
        ),
        (
            with("unit_amount", J::Null),
            "it has no single amount, not 19.00",
        ),
        (
            with("currency", json!("usd")),
            "its currency is USD and not EUR",
        ),
        (
            with("currency", J::Null),
            "its currency is missing and not EUR",
        ),
        (with("active", json!(false)), "it is not active"),
        (
            with("recurring", J::Null),
            "it is paid once and not every month",
        ),
        (
            with(
                "recurring",
                json!({"interval": "year", "interval_count": 1}),
            ),
            "it is charged every 1 year and not every month",
        ),
        (
            with(
                "recurring",
                json!({"interval": "month", "interval_count": 3}),
            ),
            "it is charged every 3 month and not every month",
        ),
        (
            with(
                "recurring",
                json!({"interval": "month", "interval_count": 1, "usage_type": "metered"}),
            ),
            "it is measured or tiered and not one flat amount",
        ),
        (
            with("billing_scheme", json!("tiered")),
            "it is measured or tiered and not one flat amount",
        ),
        (
            with(
                "transform_quantity",
                json!({"divide_by": 10, "round": "up"}),
            ),
            "it is measured or tiered and not one flat amount",
        ),
    ] {
        assert_eq!(said, [want], "{want}");
        assert!(!said.join(" ").contains("price_1Solo"));
    }
    // Everything at once: each difference is named.
    let all = Price::read(
        &json!({"id": "price_x", "active": false, "currency": "usd", "unit_amount": 5,
        "recurring": {"interval": "year", "interval_count": 1}}),
    )
    .unwrap();
    assert_eq!(all.unlike(1900, "eur").len(), 4);
    // An archived price goes on for the subscriptions that have it.
    let mut old = price("price_1Solo", 1900);
    old["active"] = json!(false);
    assert!(
        Price::read(&old)
            .unwrap()
            .unlike_monthly(1900, "eur")
            .is_empty()
    );
    assert_eq!(Price::read(&json!({"error": {}})), None);
}
