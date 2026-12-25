//! The currency of the shop's own amounts (delivery prices, the values and minimums of codes) and
//! of what a cart holds: nothing is compared or added across currencies.

use crate::shop::{Env, LISTING, ORDER, SHIPPING, env};
use obop_commands::Value;
use serde_json::{Value as J, json};

const TEA: &str = "sencha-green-tea";
const POT: &str = "stoneware-teapot";

/// The tea priced at 60.00 SEK in a shop whose other listings are in EUR.
fn shop_with_a_swedish_tea() -> Env {
    let e = env("manual");
    e.set(
        LISTING,
        &e.listing(TEA),
        &[("currency", json!("SEK")), ("price", json!(6000))],
    );
    e
}

fn code(e: &Env, code: &str, kind: &str, value: i64, minimum: Option<i64>) {
    let mut input = std::collections::BTreeMap::from([
        ("code".to_string(), Value::text(code)),
        ("kind".to_string(), Value::text(kind)),
        ("value".to_string(), Value::Int(value)),
        ("active".to_string(), Value::Bool(true)),
    ]);
    if let Some(m) = minimum {
        input.insert("minimum_order".to_string(), Value::Int(m));
    }
    e.command(
        &e.manager(),
        "ecommerce_discount_code.create",
        Value::Map(input),
    )
    .unwrap();
}

fn codes(e: &Env) {
    code(e, "TEN", "fixed", 1000, None);
    code(e, "PCT", "percent", 1000, None);
    code(e, "BIG", "percent", 1000, Some(5000));
}

#[test]
fn delivery_prices_of_the_shop_are_not_charged_in_another_currency() {
    let e = shop_with_a_swedish_tea();
    let refused = e.buy(TEA, "1", "manual", &[]);
    assert_eq!(refused.status, 400);
    assert!(
        refused.body_str().contains("cannot work out delivery"),
        "{}",
        refused.body_str()
    );
    assert!(e.orders().is_empty());
    // A delivery that costs nothing needs no amount.
    e.set(
        SHIPPING,
        &e.standard(),
        &[("price", json!(0)), ("free_over", J::Null)],
    );
    let r = e.buy(TEA, "1", "manual", &[]);
    assert_eq!(r.status, 303, "{}", r.body_str());
    let (_, o) = e.last_order();
    assert_eq!(
        (&o["currency"], &o["shipping_total"], &o["total"]),
        (&json!("SEK"), &json!(0), &json!(6000))
    );
}

#[test]
fn a_fixed_code_or_a_minimum_of_the_shop_does_not_touch_another_currency() {
    let e = shop_with_a_swedish_tea();
    codes(&e);
    e.free_delivery();
    for refused in ["TEN", "BIG"] {
        let r = e.buy(TEA, "1", "manual", &[("code", refused)]);
        assert_eq!(r.status, 400, "{refused}");
        assert!(
            r.body_str().contains("This code cannot be applied"),
            "{refused}: {}",
            r.body_str()
        );
    }
    let r = e.buy(TEA, "1", "manual", &[("code", "PCT")]);
    assert_eq!(r.status, 303, "{}", r.body_str());
    assert_eq!(e.last_order().1["discount_total"], 600);
    // In the shop's own currency the same codes work.
    let r = e.buy(POT, "2", "manual", &[("code", "BIG")]);
    assert_eq!(r.status, 303, "{}", r.body_str());
    assert_eq!(e.last_order().1["discount_total"], 960);
    let r = e.buy(POT, "1", "manual", &[("code", "TEN")]);
    assert_eq!(r.status, 303, "{}", r.body_str());
    assert_eq!(e.last_order().1["discount_total"], 1000);
}

#[test]
fn a_cart_of_two_currencies_names_the_item_it_cannot_order() {
    let e = env("manual");
    let (tea, pot) = (e.listing(TEA), e.listing(POT));
    e.set(LISTING, &pot, &[("currency", json!("USD"))]);
    let name = e.record(LISTING, &pot)["title"]
        .as_str()
        .unwrap()
        .to_string();
    let page = e.get(&format!("/cart?items={tea}.1~{pot}.2")).body_str();
    assert!(page.contains("same currency"), "{page}");
    assert!(page.contains(&format!("{name} is priced in another one")));
    // Both stay in the cart, so that one can be removed, and nothing can be ordered until then.
    assert!(
        page.contains(&format!("data-items=\"{tea}.1~{pot}.2\"")),
        "{page}"
    );
    assert!(page.contains("type=\"submit\" disabled>"));
    let alone = e.get(&format!("/cart?items={tea}.1")).body_str();
    assert!(!alone.contains("disabled>") && !alone.contains("same currency"));
}

#[test]
fn a_shop_that_names_no_currency_sells_in_the_instances() {
    let e = env("manual");
    e.d.set_currency("SEK").unwrap();
    for (id, _) in e.list(LISTING) {
        e.set(LISTING, &id, &[("currency", J::Null)]);
    }
    let r = e.buy(TEA, "1", "manual", &[]);
    assert_eq!(r.status, 303, "{}", r.body_str());
    let (id, _) = e.last_order();
    let o = e.record(ORDER, &id);
    assert_eq!(
        (&o["currency"], &o["shipping_total"], &o["total"]),
        (&json!("SEK"), &json!(490), &json!(1740))
    );
}

#[test]
fn a_shop_whose_listings_all_name_one_currency_is_in_it() {
    let e = env("manual");
    for (id, _) in e.list(LISTING) {
        e.set(LISTING, &id, &[("currency", json!("SEK"))]);
    }
    let r = e.buy(TEA, "1", "manual", &[]);
    assert_eq!(r.status, 303, "{}", r.body_str());
    assert_eq!(
        (
            &e.last_order().1["currency"],
            &e.last_order().1["shipping_total"]
        ),
        (&json!("SEK"), &json!(490))
    );
}
