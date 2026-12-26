//! Equipment: categories.
//!
//! - The package passes the install gate.
//! - A manager can add a category, a device or a subscription kind, and reads it back.
//! - A user can read the categories but cannot add one.
//! - A category needs a name and one of the two kinds.
//! - Two categories cannot share a name.
//! - A category starts active; a retired one stays readable and can come back.
//! - A device category needs an asset threshold, typed by a manager; a subscription category has none,
//!   because a subscription is never a fixed asset.
//! - The currency starts as the instance currency (EUR unless set). A manager can change the
//!   amount and the currency.
//! - A user does not see the threshold or its currency.
//!
//! The package is not in the bundled catalogue yet, so the tests read its file.

use crate::app::App;
use obop_commands::{Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Marketplace};
use serde_json::{Value as J, json};

const USER_GROUP: &str = "equipment.user";
const MANAGER_GROUP: &str = "equipment.manager";
/// The keys of the two model rules.
const NEEDS: &str = "device_needs_threshold";
const HAS_NONE: &str = "subscription_has_no_threshold";

fn app() -> App {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/equipment.toml");
    let package = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let app = App::new();
    app.installer
        .install(&Bundled.fetch("hr").unwrap(), "marketplace", "test")
        .unwrap_or_else(|e| panic!("hr: {e}"));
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
    for (name, kind, threshold) in [
        ("Laptop", "device", json!(80_000)),
        ("Design tools", "subscription", J::Null),
    ] {
        let made = ok(
            &app,
            &manager(),
            "equipment_category.create",
            json!({"name": name, "kind": kind, "useful_life_months": 36, "asset_threshold": threshold}),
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
        json!({"name": "Laptop", "kind": "device", "asset_threshold": 80_000}),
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
        json!({"name": "Phone", "kind": "device", "asset_threshold": 80_000}),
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
    let laptop = json!({"name": "Laptop", "kind": "device", "asset_threshold": 80_000});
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
        json!({"name": "Fax machine", "kind": "device", "asset_threshold": 80_000}),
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
fn the_currency_starts_as_eur_and_a_manager_can_change_it_and_the_threshold() {
    let app = app();
    let made = ok(
        &app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Laptop", "kind": "device", "asset_threshold": 80_000}),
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
        let mut input = json!({"name": "Laptop", "kind": "device", "asset_threshold": 80_000});
        input[field] = value;
        let refused = run(&app, &manager(), "equipment_category.create", input).expect_err(field);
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
        json!({"name": "Laptop", "kind": "device", "asset_threshold": 80_000}),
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
fn the_currency_cannot_be_emptied() {
    let app = app();
    let made = laptop(&app);
    for value in [J::Null, json!("")] {
        let refused = run(
            &app,
            &manager(),
            "equipment_category.update",
            json!({"id": made["id"], "currency": value}),
        )
        .expect_err("currency");
        assert!(refused.contains("currency"), "{refused}");
    }
}

fn laptop(app: &App) -> J {
    ok(
        app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Laptop", "kind": "device", "asset_threshold": 80_000}),
    )
}

fn design_tools(app: &App) -> J {
    ok(
        app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Design tools", "kind": "subscription"}),
    )
}

fn threshold(app: &App, id: &J) -> J {
    ok(app, &manager(), "equipment_category.get", json!({"id": id}))["asset_threshold"].clone()
}

#[test]
fn a_device_category_needs_an_asset_threshold() {
    let app = app();
    for input in [
        json!({"name": "Phone", "kind": "device"}),
        json!({"name": "Phone", "kind": "device", "asset_threshold": null}),
    ] {
        let refused = run(&app, &manager(), "equipment_category.create", input.clone())
            .expect_err(&format!("{input} was accepted"));
        assert!(refused.contains(NEEDS), "{refused}");
    }
    let made = laptop(&app);
    let refused = run(
        &app,
        &manager(),
        "equipment_category.update",
        json!({"id": made["id"], "asset_threshold": null}),
    )
    .unwrap_err();
    assert!(refused.contains(NEEDS), "{refused}");
    assert_eq!(threshold(&app, &made["id"]), 80_000);

    // Zero is a threshold: everything with a price is a fixed asset.
    ok(
        &app,
        &manager(),
        "equipment_category.update",
        json!({"id": made["id"], "asset_threshold": 0}),
    );
    assert_eq!(threshold(&app, &made["id"]), 0);
}

#[test]
fn a_subscription_category_has_no_asset_threshold() {
    let app = app();
    let made = design_tools(&app);
    assert_eq!(threshold(&app, &made["id"]), J::Null);
    for (cmd, input) in [
        (
            "equipment_category.create",
            json!({"name": "Mail", "kind": "subscription", "asset_threshold": 80_000}),
        ),
        (
            "equipment_category.update",
            json!({"id": made["id"], "asset_threshold": 0}),
        ),
    ] {
        let refused = run(&app, &manager(), cmd, input).expect_err(cmd);
        assert!(refused.contains(HAS_NONE), "{refused}");
    }
    // Its other fields still change.
    ok(
        &app,
        &manager(),
        "equipment_category.update",
        json!({"id": made["id"], "name": "Design software", "active": false}),
    );
    assert_eq!(threshold(&app, &made["id"]), J::Null);
}

#[test]
fn a_category_that_changes_kind_gains_or_loses_its_threshold_in_the_same_step() {
    let app = app();
    let device = laptop(&app)["id"].clone();
    let subscription = design_tools(&app)["id"].clone();
    for (id, kind, rule, value) in [
        (&device, "subscription", HAS_NONE, J::Null),
        (&subscription, "device", NEEDS, json!(50_000)),
    ] {
        let refused = run(
            &app,
            &manager(),
            "equipment_category.update",
            json!({"id": id, "kind": kind}),
        )
        .expect_err(kind);
        assert!(refused.contains(rule), "{refused}");
        ok(
            &app,
            &manager(),
            "equipment_category.update",
            json!({"id": id, "kind": kind, "asset_threshold": value}),
        );
        assert_eq!(threshold(&app, id), value);
    }
}

#[test]
fn an_import_is_held_to_the_same_rules() {
    let app = app();
    let import = |rows: J| {
        run(
            &app,
            &manager(),
            "equipment_category.bulk_create",
            json!({"rows": rows, "mode": "all_or_nothing"}),
        )
    };
    let bad = import(json!([
        {"name": "Laptop", "kind": "device", "asset_threshold": 80_000},
        {"name": "Phone", "kind": "device"},
    ]));
    let said = format!("{bad:?}");
    assert!(said.contains(NEEDS), "{said}");
    let all = ok(&app, &manager(), "equipment_category.list", json!({})).to_string();
    assert!(!all.contains("Laptop"), "half an import was kept: {all}");
    import(json!([
        {"name": "Laptop", "kind": "device", "asset_threshold": 80_000},
        {"name": "Mail", "kind": "subscription"},
    ]))
    .unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn a_new_category_takes_the_instance_currency() {
    let app = app();
    app.dispatcher.set_currency("SEK").unwrap();
    let made = ok(
        &app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Laptop", "kind": "device", "asset_threshold": 2_500_000}),
    );
    let got = ok(
        &app,
        &manager(),
        "equipment_category.get",
        json!({"id": made["id"]}),
    );
    assert_eq!(got["currency"], "SEK");
}
