//! Equipment: receipts and prices.
//!
//! - A manager enters a receipt: the vendor (a contact), the day, and one line per device with its
//!   price before VAT. obop numbers it (EQP-2026-0001) and adds up the total.
//! - Record adds one item per line, with its name, category, price, currency and day, all or none.
//! - A receipt without lines is not recorded, and a receipt is recorded once.
//! - A line names an active device category.
//! - The same transaction id is refused twice for one vendor. It may be left out.
//! - A price is set or corrected with Correct price only, which asks for a reason. It changes the item
//!   and its receipt line together and writes who, when, the old and the new price in a log that nobody
//!   edits or deletes. An item without a receipt gets its price the same way.
//! - A recorded receipt keeps its lines and currency. Its other details can still be edited.
//! - The link from an item to its receipt line is written by Record only.
//! - Receipts and prices are for managers: a user sees neither.
//! - A category has a yearly loss in percent of what is left. An item copies it when it is added and may
//!   differ. The item shows the loss of its first year; later years need the date, which a formula
//!   cannot count yet.

use crate::app::App;
use obop_commands::{ADMIN_GROUP, Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Marketplace};
use serde_json::{Value as J, json};

const USER_GROUP: &str = "equipment.user";
const MANAGER_GROUP: &str = "equipment.manager";

fn app() -> App {
    let app = App::new();
    app.installer
        .install(&Bundled.fetch("hr").unwrap(), "marketplace", "test")
        .unwrap_or_else(|e| panic!("hr: {e}"));
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/equipment.toml");
    let package = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    app.installer
        .install(&package, "upload", "test")
        .unwrap_or_else(|e| panic!("equipment does not install: {e}"));
    app
}

fn admin() -> Principal {
    Principal::user("ada", &[ADMIN_GROUP])
}

fn user() -> Principal {
    Principal::user("uma", &[USER_GROUP])
}

fn manager() -> Principal {
    Principal::user("mia", &[USER_GROUP, MANAGER_GROUP])
}

fn run(app: &App, p: &Principal, cmd: &str, input: J) -> Result<J, String> {
    app.dispatcher
        .call(
            Surface::Rest,
            p,
            &mut Vault::new(),
            cmd,
            &Value::from_json(&input),
        )
        .map(|r| r.value.to_json())
        .map_err(|e| format!("{e:?}"))
}

fn ok(app: &App, p: &Principal, cmd: &str, input: J) -> J {
    run(app, p, cmd, input).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

/// The call is refused, and not because the command or the model does not exist.
fn refused(app: &App, p: &Principal, cmd: &str, input: J) -> String {
    let e = match run(app, p, cmd, input.clone()) {
        Ok(v) => panic!("{cmd} accepted {input}: {v}"),
        Err(e) => e,
    };
    assert!(!e.contains("Unknown"), "{cmd}: {e}");
    e
}

fn category(app: &App, input: J) -> J {
    ok(app, &manager(), "equipment_category.create", input)["id"].clone()
}

fn laptops(app: &App) -> J {
    category(
        app,
        json!({"name": "Laptop", "kind": "device", "asset_threshold": 80_000,
               "yearly_loss_percent": 10}),
    )
}

fn vendor(app: &App, name: &str) -> J {
    ok(app, &admin(), "party.create", json!({"name": name}))["id"].clone()
}

fn receipt(app: &App, vendor: &J) -> J {
    ok(
        app,
        &manager(),
        "equipment_purchase.create",
        json!({"vendor_id": vendor, "bought_on": "2026-12-01", "currency": "SEK"}),
    )["id"]
        .clone()
}

fn line(app: &App, receipt: &J, category: &J, what: &str, price: i64) -> J {
    ok(
        app,
        &manager(),
        "equipment_purchase_line.create",
        json!({"purchase_id": receipt, "description": what, "category_id": category,
               "unit_price": price}),
    )["id"]
        .clone()
}

fn record(app: &App, receipt: &J) {
    ok(
        app,
        &manager(),
        "equipment_purchase.record",
        json!({"id": receipt}),
    );
}

fn rows(app: &App, p: &Principal, model: &str) -> Vec<J> {
    let found = ok(app, p, &format!("{model}.list"), json!({}));
    found["records"]
        .as_array()
        .or(found.as_array())
        .cloned()
        .unwrap_or_else(|| panic!("{model}: {found}"))
}

fn get(app: &App, p: &Principal, model: &str, id: &J) -> J {
    ok(app, p, &format!("{model}.get"), json!({"id": id}))
}

/// A receipt of two laptops, not recorded yet: the app, the receipt, the category and the vendor.
fn two_laptops() -> (App, J, J, J) {
    let app = app();
    let cat = laptops(&app);
    let shop = vendor(&app, "Example Computers AB");
    let id = receipt(&app, &shop);
    line(&app, &id, &cat, "MacBook Pro 14", 2_000_000);
    line(&app, &id, &cat, "ThinkPad X1", 1_500_000);
    (app, id, cat, shop)
}

#[test]
fn a_receipt_is_numbered_and_adds_up_its_lines() {
    let (app, id, _, _) = two_laptops();
    let r = get(&app, &manager(), "equipment_purchase", &id);
    let number = r["number"].as_str().unwrap_or_default();
    assert!(
        number.starts_with("EQP-") && number.ends_with("-0001"),
        "{r}"
    );
    assert_eq!(r["state"], "draft");
    assert_eq!(r["total_before_vat"], 3_500_000);
}

#[test]
fn recording_adds_one_item_per_line() {
    let (app, id, cat, _) = two_laptops();
    assert!(rows(&app, &manager(), "equipment_item").is_empty());
    record(&app, &id);
    assert_eq!(
        get(&app, &manager(), "equipment_purchase", &id)["state"],
        "recorded"
    );
    let items = rows(&app, &manager(), "equipment_item");
    assert_eq!(items.len(), 2, "{items:?}");
    let mac = items
        .iter()
        .find(|i| i["name"] == "MacBook Pro 14")
        .unwrap_or_else(|| panic!("{items:?}"));
    let mac = get(&app, &manager(), "equipment_item", &mac["id"]);
    assert_eq!(mac["price"], 2_000_000);
    assert_eq!(mac["currency"], "SEK");
    assert_eq!(mac["bought_on"], "2026-12-01");
    assert_eq!(mac["category_id"], cat);
    assert_eq!(mac["state"], "in_stock");
    assert_eq!(mac["yearly_loss_percent"], 10);
    let from = get(
        &app,
        &manager(),
        "equipment_purchase_line",
        &mac["purchase_line_id"],
    );
    assert_eq!(from["purchase_id"], id);
}

#[test]
fn a_receipt_is_recorded_once() {
    let (app, id, _, _) = two_laptops();
    record(&app, &id);
    refused(
        &app,
        &manager(),
        "equipment_purchase.record",
        json!({"id": id}),
    );
    assert_eq!(rows(&app, &manager(), "equipment_item").len(), 2);
}

#[test]
fn a_receipt_without_lines_is_not_recorded() {
    let app = app();
    let id = receipt(&app, &vendor(&app, "Example Computers AB"));
    let e = refused(
        &app,
        &manager(),
        "equipment_purchase.record",
        json!({"id": id}),
    );
    assert!(e.contains("at least one line"), "{e}");
}

#[test]
fn a_receipt_with_too_many_lines_adds_nothing() {
    let (app, id, cat, _) = two_laptops();
    // An action writes at most 500 records.
    for n in 3..=501 {
        line(&app, &id, &cat, &format!("Phone {n}"), 1);
    }
    refused(
        &app,
        &manager(),
        "equipment_purchase.record",
        json!({"id": id}),
    );
    assert!(rows(&app, &manager(), "equipment_item").is_empty());
    assert_eq!(
        get(&app, &manager(), "equipment_purchase", &id)["state"],
        "draft"
    );
}

#[test]
fn a_category_retired_after_the_line_was_entered_still_gets_its_item() {
    let (app, id, cat, _) = two_laptops();
    ok(
        &app,
        &manager(),
        "equipment_category.update",
        json!({"id": cat, "active": false}),
    );
    record(&app, &id);
    assert_eq!(rows(&app, &manager(), "equipment_item").len(), 2);
}

#[test]
fn a_line_needs_a_name_a_price_and_an_active_device_category() {
    let (app, id, cat, _) = two_laptops();
    let design = category(
        &app,
        json!({"name": "Design tools", "kind": "subscription"}),
    );
    let old = category(
        &app,
        json!({"name": "Old phones", "kind": "device", "asset_threshold": 1, "active": false}),
    );
    for bad in [
        json!({"purchase_id": id, "category_id": cat, "unit_price": 1}),
        json!({"purchase_id": id, "description": "", "category_id": cat, "unit_price": 1}),
        json!({"purchase_id": id, "description": "Mac", "category_id": cat}),
        json!({"purchase_id": id, "description": "Mac", "category_id": cat, "unit_price": -1}),
        json!({"purchase_id": id, "description": "Mac", "unit_price": 1}),
        json!({"description": "Mac", "category_id": cat, "unit_price": 1}),
        json!({"purchase_id": id, "description": "Mac", "category_id": design, "unit_price": 1}),
        json!({"purchase_id": id, "description": "Mac", "category_id": old, "unit_price": 1}),
    ] {
        refused(&app, &manager(), "equipment_purchase_line.create", bad);
    }
}

#[test]
fn a_receipt_needs_a_vendor() {
    let app = app();
    let e = refused(&app, &manager(), "equipment_purchase.create", json!({}));
    assert!(e.contains("vendor_id"), "{e}");
}

#[test]
fn a_transaction_id_is_used_once_per_vendor() {
    let app = app();
    let (a, b) = (vendor(&app, "Shop A"), vendor(&app, "Shop B"));
    let new = |v: &J, t: J| json!({"vendor_id": v, "transaction_id": t});
    let cmd = "equipment_purchase.create";
    ok(&app, &manager(), cmd, new(&a, json!("TX-1")));
    refused(&app, &manager(), cmd, new(&a, json!("TX-1")));
    ok(&app, &manager(), cmd, new(&b, json!("TX-1")));
    // Without one, receipts do not collide.
    ok(&app, &manager(), cmd, new(&a, J::Null));
    ok(&app, &manager(), cmd, new(&a, J::Null));
}

#[test]
fn only_record_links_an_item_to_a_receipt_line() {
    let (app, id, cat, _) = two_laptops();
    let l = line(&app, &id, &cat, "iMac", 100);
    refused(
        &app,
        &manager(),
        "equipment_item.create",
        json!({"name": "iMac", "category_id": cat, "purchase_line_id": l}),
    );
}

#[test]
fn a_user_sees_no_receipts_and_no_prices() {
    let (app, id, cat, _) = two_laptops();
    record(&app, &id);
    for model in ["equipment_purchase", "equipment_purchase_line"] {
        refused(&app, &user(), &format!("{model}.list"), json!({}));
    }
    refused(&app, &user(), "equipment_purchase.get", json!({"id": id}));
    let items = rows(&app, &user(), "equipment_item");
    assert_eq!(items.len(), 2);
    let seen = get(&app, &user(), "equipment_item", &items[0]["id"]);
    for field in [
        "price",
        "currency",
        "bought_on",
        "purchase_line_id",
        "yearly_loss_percent",
    ] {
        assert_eq!(seen[field], J::Null, "a user sees {field}: {seen}");
    }
    let seen = get(&app, &user(), "equipment_category", &cat);
    assert_eq!(seen["yearly_loss_percent"], J::Null, "{seen}");
}

#[test]
fn a_user_still_hands_out_an_item_that_was_bought() {
    let (app, id, _, _) = two_laptops();
    record(&app, &id);
    let mac = rows(&app, &user(), "equipment_item")[0]["id"].clone();
    let ann = ok(
        &app,
        &admin(),
        "hr_employee.create",
        json!({"name": "Ann Example"}),
    )["id"]
        .clone();
    ok(&app, &admin(), "hr_employee.activate", json!({"id": ann}));
    ok(
        &app,
        &user(),
        "equipment_item.assign",
        json!({"id": mac, "holder_id": ann}),
    );
    let held = get(&app, &manager(), "equipment_item", &mac);
    assert_eq!(held["state"], "assigned");
    assert!(held["price"].as_i64().is_some_and(|p| p > 0), "{held}");
}

#[test]
fn an_item_copies_the_yearly_loss_and_keeps_its_own() {
    let app = app();
    let cat = laptops(&app);
    let new = |extra: J| {
        let mut input = json!({"name": "Mac", "category_id": cat});
        for (k, v) in extra.as_object().unwrap() {
            input[k] = v.clone();
        }
        ok(&app, &manager(), "equipment_item.create", input)
    };
    let copied = new(json!({}));
    assert_eq!(copied["yearly_loss_percent"], 10);
    assert_eq!(
        new(json!({"yearly_loss_percent": 25}))["yearly_loss_percent"],
        25
    );
    ok(
        &app,
        &manager(),
        "equipment_category.update",
        json!({"id": cat, "yearly_loss_percent": 30}),
    );
    let before = get(&app, &manager(), "equipment_item", &copied["id"]);
    assert_eq!(before["yearly_loss_percent"], 10);
    assert_eq!(new(json!({}))["yearly_loss_percent"], 30);
}

#[test]
fn a_yearly_loss_is_a_percentage_of_a_device() {
    let app = app();
    let device = |percent: i64| {
        json!({"name": format!("Loss {percent}"), "kind": "device", "asset_threshold": 1,
               "yearly_loss_percent": percent})
    };
    for bad in [-1, 101] {
        refused(&app, &manager(), "equipment_category.create", device(bad));
    }
    for good in [0, 100] {
        category(&app, device(good));
    }
    // Optional for a device, and refused for a subscription.
    category(
        &app,
        json!({"name": "Phone", "kind": "device", "asset_threshold": 1}),
    );
    refused(
        &app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Design tools", "kind": "subscription", "yearly_loss_percent": 10}),
    );
}

// Edge cases.

#[test]
fn a_recorded_receipt_its_lines_and_its_vendor_are_not_deleted() {
    let (app, id, _, shop) = two_laptops();
    record(&app, &id);
    let l = rows(&app, &manager(), "equipment_purchase_line")[0]["id"].clone();
    for (p, cmd, id) in [
        (manager(), "equipment_purchase.delete", &id),
        (manager(), "equipment_purchase_line.delete", &l),
        (admin(), "party.delete", &shop),
    ] {
        let e = refused(&app, &p, cmd, json!({"id": id}));
        assert!(
            e.contains("still referenced") || e.contains("immutable_record"),
            "{cmd}: {e}"
        );
    }
}

#[test]
fn a_receipt_is_never_recorded_without_its_items() {
    let (app, id, _, shop) = two_laptops();
    refused(
        &app,
        &manager(),
        "equipment_purchase.create",
        json!({"vendor_id": shop, "state": "recorded"}),
    );
    refused(
        &app,
        &user(),
        "equipment_purchase.record",
        json!({"id": id}),
    );
    // Setting the state by hand runs Record, items included.
    ok(
        &app,
        &manager(),
        "equipment_purchase.update",
        json!({"id": id, "state": "recorded"}),
    );
    assert_eq!(rows(&app, &manager(), "equipment_item").len(), 2);
}

#[test]
fn an_agent_records_the_real_prices() {
    let (app, id, _, _) = two_laptops();
    let groups = [USER_GROUP, MANAGER_GROUP];
    let agent = Principal::agent("bot", &groups, &groups);
    // The agent reads prices masked; the items must still get the real ones.
    ok(&app, &agent, "equipment_purchase.record", json!({"id": id}));
    let mut prices: Vec<i64> = rows(&app, &manager(), "equipment_item")
        .iter()
        .map(|i| {
            get(&app, &manager(), "equipment_item", &i["id"])["price"]
                .as_i64()
                .unwrap()
        })
        .collect();
    prices.sort_unstable();
    assert_eq!(prices, [1_500_000, 2_000_000]);
}

#[test]
fn a_free_device_and_an_unknown_currency() {
    let (app, id, cat, shop) = two_laptops();
    line(&app, &id, &cat, "Free phone", 0);
    record(&app, &id);
    assert_eq!(rows(&app, &manager(), "equipment_item").len(), 3);
    refused(
        &app,
        &manager(),
        "equipment_purchase.create",
        json!({"vendor_id": shop, "currency": "XQZ"}),
    );
}

#[test]
fn a_receipt_always_has_a_currency() {
    let (app, id, _, _) = two_laptops();
    for currency in [json!(""), J::Null] {
        refused(
            &app,
            &manager(),
            "equipment_purchase.update",
            json!({"id": id, "currency": currency}),
        );
    }
    record(&app, &id);
    for item in rows(&app, &manager(), "equipment_item") {
        let item = get(&app, &manager(), "equipment_item", &item["id"]);
        assert_eq!(item["currency"], "SEK");
    }
}

#[test]
fn a_new_receipt_has_todays_date_and_no_payment_method() {
    let app = app();
    let shop = vendor(&app, "Example Computers AB");
    let new = |input: J| ok(&app, &manager(), "equipment_purchase.create", input);
    let made = new(json!({"vendor_id": shop}));
    let made = get(&app, &manager(), "equipment_purchase", &made["id"]);
    assert!(made["bought_on"].is_string(), "{made}");
    assert_eq!(made["payment_method"], J::Null);
    assert!(made["currency"].is_string(), "{made}");
    refused(
        &app,
        &manager(),
        "equipment_purchase.create",
        json!({"vendor_id": shop, "payment_method": "cash"}),
    );
}

/// The two laptops recorded, and the id of the MacBook.
fn recorded_mac() -> (App, J, J) {
    let (app, id, _, _) = two_laptops();
    record(&app, &id);
    let mac = rows(&app, &manager(), "equipment_item")
        .iter()
        .find(|i| i["name"] == "MacBook Pro 14")
        .unwrap()["id"]
        .clone();
    (app, id, mac)
}

#[test]
fn a_recorded_price_is_not_changed_by_hand() {
    let (app, id, mac) = recorded_mac();
    let item = get(&app, &manager(), "equipment_item", &mac);
    let l = item["purchase_line_id"].clone();
    let cat = item["category_id"].clone();
    for (cmd, input) in [
        ("equipment_item.update", json!({"id": mac, "set_price": 5})),
        (
            "equipment_item.update",
            json!({"id": mac, "currency": "EUR"}),
        ),
        (
            "equipment_item.create",
            json!({"name": "Mac", "category_id": cat, "set_price": 5}),
        ),
        (
            "equipment_purchase_line.update",
            json!({"id": l, "unit_price": 5}),
        ),
        (
            "equipment_purchase_line.create",
            json!({"purchase_id": id, "description": "Late", "category_id": cat,
                   "unit_price": 5}),
        ),
        (
            "equipment_purchase.update",
            json!({"id": id, "currency": "EUR"}),
        ),
    ] {
        refused(&app, &manager(), cmd, input);
    }
    assert_eq!(
        get(&app, &manager(), "equipment_item", &mac)["price"],
        2_000_000
    );
}

#[test]
fn a_recorded_receipt_keeps_its_other_details_editable() {
    let (app, id, _) = recorded_mac();
    let other = vendor(&app, "Another Shop AB");
    ok(
        &app,
        &manager(),
        "equipment_purchase.update",
        json!({"id": id, "vendor_id": other, "bought_on": "2026-12-02",
               "transaction_id": "TX-9", "payment_method": "company_card"}),
    );
    assert_eq!(
        get(&app, &manager(), "equipment_purchase", &id)["transaction_id"],
        "TX-9"
    );
}

#[test]
fn an_item_shows_its_first_years_loss() {
    let (app, _, mac) = recorded_mac();
    let loss = || get(&app, &manager(), "equipment_item", &mac)["first_year_loss"].clone();
    // 10% of 20,000.00 is 2,000.00.
    assert_eq!(loss(), 200_000);
    for (percent, expected) in [(25, 500_000), (0, 0), (100, 2_000_000)] {
        ok(
            &app,
            &manager(),
            "equipment_item.update",
            json!({"id": mac, "yearly_loss_percent": percent}),
        );
        assert_eq!(loss(), expected, "{percent}%");
    }
    let seen = get(&app, &user(), "equipment_item", &mac);
    assert_eq!(seen["first_year_loss"], J::Null, "a user sees it: {seen}");
}

#[test]
fn an_item_without_a_price_or_a_percentage_shows_no_loss() {
    let (app, id, cat, _) = two_laptops();
    let phones = category(
        &app,
        json!({"name": "Phone", "kind": "device", "asset_threshold": 1}),
    );
    line(&app, &id, &phones, "Phone", 100);
    record(&app, &id);
    ok(
        &app,
        &manager(),
        "equipment_item.create",
        json!({"name": "No price", "category_id": cat}),
    );
    let items = rows(&app, &manager(), "equipment_item");
    for name in ["Phone", "No price"] {
        let id = &items.iter().find(|i| i["name"] == name).unwrap()["id"];
        let item = get(&app, &manager(), "equipment_item", id);
        assert!(
            item["first_year_loss"].is_null() || item["first_year_loss"] == 0,
            "{item}"
        );
    }
}

#[test]
fn a_loss_that_is_not_whole_is_rounded() {
    let (app, id, cat, _) = two_laptops();
    line(&app, &id, &cat, "Cable", 333);
    record(&app, &id);
    let items = rows(&app, &manager(), "equipment_item");
    let cable = &items.iter().find(|i| i["name"] == "Cable").unwrap()["id"];
    // 10% of 3.33 is 0.333.
    assert_eq!(
        get(&app, &manager(), "equipment_item", cable)["first_year_loss"],
        33
    );
}

// Correct price and its log.

fn correct(app: &App, p: &Principal, item: &J, price: i64, why: &str) -> Result<J, String> {
    run(
        app,
        p,
        "equipment_item.correct_price",
        json!({"id": item, "new_price": price, "reason": why}),
    )
}

#[test]
fn a_corrected_price_changes_the_item_and_its_receipt_and_is_logged() {
    let (app, id, mac) = recorded_mac();
    correct(&app, &manager(), &mac, 2_100_000, "Typed wrong").unwrap();
    correct(&app, &manager(), &mac, 2_200_000, "Wrong again").unwrap();
    let now = get(&app, &manager(), "equipment_item", &mac);
    assert_eq!(now["price"], 2_200_000);
    assert_eq!(now["first_year_loss"], 220_000);
    assert_eq!(
        now["new_price"],
        J::Null,
        "the question is not reset: {now}"
    );
    assert_eq!(now["reason"], J::Null, "the question is not reset: {now}");
    assert_eq!(
        get(&app, &manager(), "equipment_purchase", &id)["total_before_vat"],
        3_700_000
    );
    // The line keeps what was typed first beside the price that counts now.
    let l = get(
        &app,
        &manager(),
        "equipment_purchase_line",
        &now["purchase_line_id"],
    );
    assert_eq!(
        (&l["unit_price"], &l["price"]),
        (&json!(2_000_000), &json!(2_200_000))
    );

    let mut log = rows(&app, &manager(), "equipment_price_change");
    log.sort_by_key(|c| c["old_price"].as_i64());
    assert_eq!(log.len(), 2);
    for (c, old, new, why) in [
        (&log[0], 2_000_000, 2_100_000, "Typed wrong"),
        (&log[1], 2_100_000, 2_200_000, "Wrong again"),
    ] {
        assert_eq!(c["item_id"], mac);
        assert_eq!(
            (&c["old_price"], &c["new_price"]),
            (&json!(old), &json!(new))
        );
        assert_eq!(c["reason"], why);
        assert_eq!(
            (&c["old_currency"], &c["currency"]),
            (&json!("SEK"), &json!("SEK"))
        );
        assert_eq!(c["changed_by"], "mia");
        assert!(
            c["changed_at"].as_str().is_some_and(|t| t.ends_with('Z')),
            "{c}"
        );
    }
}

#[test]
fn a_correction_needs_a_reason_a_new_price_and_a_manager() {
    let (app, _, mac) = recorded_mac();
    for input in [
        json!({"id": mac, "new_price": 5}),
        json!({"id": mac, "new_price": 5, "reason": ""}),
        json!({"id": mac, "reason": "Typo"}),
        json!({"id": mac, "new_price": -5, "reason": "Typo"}),
        // The receipt is in SEK.
        json!({"id": mac, "new_price": 5, "currency": "EUR", "reason": "Typo"}),
    ] {
        refused(&app, &manager(), "equipment_item.correct_price", input);
    }
    correct(&app, &user(), &mac, 5, "Typo").expect_err("a user corrected a price");
    assert_eq!(
        get(&app, &manager(), "equipment_item", &mac)["price"],
        2_000_000
    );
    assert!(rows(&app, &manager(), "equipment_price_change").is_empty());
}

#[test]
fn the_price_log_is_written_by_the_action_and_kept() {
    let (app, _, mac) = recorded_mac();
    correct(&app, &manager(), &mac, 5, "Typo").unwrap();
    let c = rows(&app, &manager(), "equipment_price_change")[0]["id"].clone();
    for (cmd, input) in [
        ("equipment_price_change.create", json!({})),
        (
            "equipment_price_change.create",
            json!({"item_id": mac, "new_price": 9, "reason": "By hand"}),
        ),
        (
            "equipment_price_change.update",
            json!({"id": c, "reason": "Nicer"}),
        ),
        ("equipment_price_change.delete", json!({"id": c})),
    ] {
        refused(&app, &manager(), cmd, input.clone());
        refused(&app, &admin(), cmd, input);
    }
    refused(&app, &user(), "equipment_price_change.list", json!({}));
}

#[test]
fn an_agent_logs_the_real_old_price() {
    let (app, _, mac) = recorded_mac();
    let groups = [USER_GROUP, MANAGER_GROUP];
    let agent = Principal::agent("bot", &groups, &groups);
    correct(&app, &agent, &mac, 5, "Typo").unwrap();
    let c = &rows(&app, &manager(), "equipment_price_change")[0];
    assert_eq!(c["old_price"], 2_000_000);
    assert!(
        c["changed_by"]
            .as_str()
            .is_some_and(|w| w.starts_with("bot")),
        "{c}"
    );
}

#[test]
fn a_price_is_corrected_wherever_the_item_is() {
    let (app, _, mac) = recorded_mac();
    ok(
        &app,
        &user(),
        "equipment_item.send_to_repair",
        json!({"id": mac}),
    );
    correct(&app, &manager(), &mac, 5, "Typo").unwrap();
    let now = get(&app, &manager(), "equipment_item", &mac);
    assert_eq!(
        (&now["state"], &now["price"]),
        (&json!("in_repair"), &json!(5))
    );
}

#[test]
fn a_wrong_currency_without_a_receipt_is_corrected_at_the_same_price() {
    let app = app();
    let cat = laptops(&app);
    let id = ok(
        &app,
        &manager(),
        "equipment_item.create",
        json!({"name": "Old Mac", "category_id": cat}),
    )["id"]
        .clone();
    for currency in ["EUR", "SEK"] {
        ok(
            &app,
            &manager(),
            "equipment_item.correct_price",
            json!({"id": id, "new_price": 100, "currency": currency, "reason": "Set"}),
        );
    }
    refused(
        &app,
        &manager(),
        "equipment_item.correct_price",
        json!({"id": id, "new_price": 100, "currency": "XQZ", "reason": "Set"}),
    );
    assert_eq!(
        get(&app, &manager(), "equipment_item", &id)["currency"],
        "SEK"
    );
    // The old price keeps the currency it was in.
    let log = rows(&app, &manager(), "equipment_price_change");
    assert_eq!(log.len(), 2);
    let second = log.iter().find(|c| c["currency"] == "SEK").unwrap();
    assert_eq!(
        (&second["old_price"], &second["old_currency"]),
        (&json!(100), &json!("EUR"))
    );
}

#[test]
fn a_corrected_price_is_not_typed_on_the_line() {
    let (app, _, mac) = recorded_mac();
    let l = get(&app, &manager(), "equipment_item", &mac)["purchase_line_id"].clone();
    refused(
        &app,
        &manager(),
        "equipment_purchase_line.update",
        json!({"id": l, "corrected_price": 5}),
    );
    assert!(rows(&app, &manager(), "equipment_price_change").is_empty());
}

#[test]
fn a_manager_types_a_price_on_an_item_without_a_receipt() {
    let app = app();
    let cat = laptops(&app);
    let id = ok(
        &app,
        &manager(),
        "equipment_item.create",
        json!({"name": "Old Mac", "category_id": cat, "bought_on": "2024-05-02"}),
    )["id"]
        .clone();
    ok(
        &app,
        &manager(),
        "equipment_item.correct_price",
        json!({"id": id, "new_price": 1_000_000, "currency": "SEK",
               "reason": "Bought before obop"}),
    );
    let now = get(&app, &manager(), "equipment_item", &id);
    assert_eq!(now["price"], 1_000_000);
    assert_eq!(now["currency"], "SEK");
    assert_eq!(now["purchase_line_id"], J::Null);
    let log = rows(&app, &manager(), "equipment_price_change");
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["old_price"], J::Null);
    assert_eq!(log[0]["new_price"], 1_000_000);
    assert_eq!(log[0]["old_currency"], J::Null);
}
