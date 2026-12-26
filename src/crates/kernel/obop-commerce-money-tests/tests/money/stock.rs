//! A cancelled order gives back exactly what the checkout took (M028, M029, M171).

use crate::shop::*;
use serde_json::{Value as J, json};

const LINE: &str = "ecommerce_order_line";
const SLUG: &str = "stoneware-teapot";

fn ten(e: &Env, policy: &str) {
    let l = e.listing(SLUG);
    e.set(
        LISTING,
        &l,
        &[
            ("stock_quantity", json!(10)),
            ("stock_policy", json!(policy)),
        ],
    );
}

fn policy(e: &Env, policy: &str) {
    let l = e.listing(SLUG);
    e.set(LISTING, &l, &[("stock_policy", json!(policy))]);
}

/// An order of `qty` placed in the shop: the order and its line.
fn ordered(e: &Env, qty: &str) -> (String, String) {
    let r = e.buy(SLUG, qty, "manual", &[]);
    assert_eq!(r.status, 303, "{}", r.body_str());
    let (oid, _) = e.last_order();
    let line = e
        .list(LINE)
        .into_iter()
        .find(|(_, l)| l["order_id"] == oid.as_str())
        .expect("a line")
        .0;
    (oid, line)
}

fn cancel(e: &Env, order: &str) {
    e.act(&e.manager(), "ecommerce_order.cancel", order)
        .unwrap();
}

#[test]
fn the_units_go_back_as_they_were_taken_whatever_the_policy_says_now() {
    for (at_the_order, later, qty) in [
        ("always_available", "block_when_out", "2"),
        ("block_when_out", "always_available", "3"),
        ("always_available", "allow_backorder", "2"),
        ("allow_backorder", "always_available", "3"),
    ] {
        let e = env("manual");
        ten(&e, at_the_order);
        let (oid, line) = ordered(&e, qty);
        let taken = if at_the_order == "always_available" {
            0
        } else {
            qty.parse().unwrap()
        };
        assert_eq!(e.record(LINE, &line)["reserved_quantity"], taken);
        assert_eq!(e.stock(SLUG), 10 - taken);
        policy(&e, later);
        cancel(&e, &oid);
        assert_eq!(e.stock(SLUG), 10, "{at_the_order} then {later}");
    }
}

#[test]
fn a_line_that_changed_after_the_order_does_not_change_what_goes_back() {
    // The commands refuse this for a placed order; a line written another way must not either.
    let e = env("manual");
    ten(&e, "block_when_out");
    let (oid, line) = ordered(&e, "2");
    e.set(LINE, &line, &[("quantity", json!(5))]);
    cancel(&e, &oid);
    assert_eq!(e.stock(SLUG), 10);
}

#[test]
fn a_line_from_before_the_record_of_taken_units_is_read_as_it_is() {
    let e = env("manual");
    ten(&e, "block_when_out");
    let (oid, line) = ordered(&e, "2");
    e.set(LINE, &line, &[("reserved_quantity", J::Null)]);
    cancel(&e, &oid);
    assert_eq!(e.stock(SLUG), 10);
}
