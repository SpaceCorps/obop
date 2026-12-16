//! Equipment: categories.
//!
//! - The package passes the install gate.
//! - A manager can add a category, a device or a subscription kind, and reads it back.
//! - A user can read the categories but cannot add one.
//! - A category needs a name and one of the two kinds.
//! - Two categories cannot share a name.
//! - A category starts active; a retired one stays readable and can come back.
//! - The asset threshold starts at 800.00 EUR. A manager can change the amount and the currency.
//! - A user does not see the threshold or its currency.
//!
//! The package is not in the bundled catalogue yet, so the tests read its file.

use crate::app::App;
use obop_commands::{Principal, Surface, Value, Vault};
use serde_json::{Value as J, json};

const USER_GROUP: &str = "equipment.user";
const MANAGER_GROUP: &str = "equipment.manager";

fn app() -> App {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/equipment.toml");
    let package = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let app = App::new();
    app.installer
        .install(&package, "upload", "test")
        .unwrap_or_else(|e| panic!("equipment does not install: {e}"));
    app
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

#[test]
fn the_package_installs() {
    let app = app();
    assert!(app.installer.list().iter().any(|p| p.id == "equipment"));
}

#[test]
fn a_manager_adds_a_device_and_a_subscription_category() {
    let app = app();
    for (name, kind) in [("Laptop", "device"), ("Design tools", "subscription")] {
        let made = ok(
            &app,
            &manager(),
            "equipment_category.create",
            json!({"name": name, "kind": kind, "useful_life_months": 36}),
        );
        let read = ok(
            &app,
            &manager(),
            "equipment_category.get",
            json!({"id": made["id"]}),
        );
        assert_eq!(read["name"], name);
        assert_eq!(read["kind"], kind);
        assert_eq!(read["useful_life_months"], 36);
    }
}

#[test]
fn a_user_reads_categories_but_cannot_add_one() {
    let app = app();
    let made = ok(
        &app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Laptop", "kind": "device"}),
    );
    let read = ok(
        &app,
        &user(),
        "equipment_category.get",
        json!({"id": made["id"]}),
    );
    assert_eq!(read["name"], "Laptop");

    let refused = run(
        &app,
        &user(),
        "equipment_category.create",
        json!({"name": "Phone", "kind": "device"}),
    )
    .unwrap_err();
    assert!(refused.contains("Forbidden"), "{refused}");
}

#[test]
fn a_category_needs_a_name_and_a_known_kind() {
    let app = app();
    for (input, field) in [
        (json!({"kind": "device"}), "name"),
        (json!({"name": "", "kind": "device"}), "name"),
        (json!({"name": "Laptop"}), "kind"),
        (json!({"name": "Laptop", "kind": "vehicle"}), "kind"),
    ] {
        let refused = run(&app, &manager(), "equipment_category.create", input.clone())
            .expect_err(&format!("{input} was accepted"));
        assert!(refused.contains(field), "{input}: {refused}");
    }
}

#[test]
fn two_categories_cannot_share_a_name() {
    let app = app();
    let laptop = json!({"name": "Laptop", "kind": "device"});
    ok(
        &app,
        &manager(),
        "equipment_category.create",
        laptop.clone(),
    );
    let refused = run(&app, &manager(), "equipment_category.create", laptop).unwrap_err();
    assert!(refused.contains("name"), "{refused}");
}

#[test]
fn a_category_starts_active_and_a_retired_one_stays_readable() {
    let app = app();
    let made = ok(
        &app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Fax machine", "kind": "device"}),
    );
    let id = json!({"id": made["id"]});
    let read = |p: &Principal| ok(&app, p, "equipment_category.get", id.clone());
    assert_eq!(read(&user())["active"], true);

    for active in [false, true] {
        ok(
            &app,
            &manager(),
            "equipment_category.update",
            json!({"id": made["id"], "active": active}),
        );
        assert_eq!(read(&user())["active"], active);
        assert_eq!(read(&user())["name"], "Fax machine");
    }
}

#[test]
fn the_asset_threshold_starts_at_800_eur_and_a_manager_can_change_it() {
    let app = app();
    let made = ok(
        &app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Laptop", "kind": "device"}),
    );
    let read = || {
        ok(
            &app,
            &manager(),
            "equipment_category.get",
            json!({"id": made["id"]}),
        )
    };
    assert_eq!(read()["asset_threshold"], 80_000, "minor units");
    assert_eq!(read()["currency"], "EUR");

    ok(
        &app,
        &manager(),
        "equipment_category.update",
        json!({"id": made["id"], "asset_threshold": 1_000_000, "currency": "SEK"}),
    );
    assert_eq!(read()["asset_threshold"], 1_000_000);
    assert_eq!(read()["currency"], "SEK");
}

#[test]
fn the_asset_threshold_is_never_negative_and_its_currency_is_a_real_one() {
    let app = app();
    for (field, value) in [("asset_threshold", json!(-1)), ("currency", json!("EURO"))] {
        let refused = run(
            &app,
            &manager(),
            "equipment_category.create",
            json!({"name": "Laptop", "kind": "device", field: value}),
        )
        .expect_err(field);
        assert!(refused.contains(field), "{refused}");
        assert!(!refused.contains("unknown field"), "{refused}");
    }
}

#[test]
fn a_user_does_not_see_the_asset_threshold() {
    let app = app();
    let made = ok(
        &app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Laptop", "kind": "device"}),
    );
    // The manager sees both, so a field that is missing for everyone does not pass this test.
    let id = json!({"id": made["id"]});
    let seen = ok(&app, &manager(), "equipment_category.get", id.clone());
    assert_eq!(seen["asset_threshold"], 80_000);

    let one = ok(&app, &user(), "equipment_category.get", id);
    let all = ok(&app, &user(), "equipment_category.list", json!({}));
    for text in [one.to_string(), all.to_string()] {
        assert!(text.contains("Laptop"), "{text}");
        assert!(!text.contains("80000"), "{text}");
        assert!(!text.contains("EUR"), "{text}");
    }
}

#[test]
fn the_asset_threshold_and_its_currency_cannot_be_emptied() {
    let app = app();
    let made = ok(
        &app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Laptop", "kind": "device"}),
    );
    for (field, value) in [
        ("asset_threshold", J::Null),
        ("currency", J::Null),
        ("currency", json!("")),
    ] {
        let refused = run(
            &app,
            &manager(),
            "equipment_category.update",
            json!({"id": made["id"], field: value}),
        )
        .expect_err(field);
        assert!(refused.contains(field), "{refused}");
    }
}
