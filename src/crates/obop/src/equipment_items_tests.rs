//! Equipment: items.
//!
//! - Equipment needs Human Resources, since a holder is an `hr_employee`: installing it brings
//!   `hr` along, and `hr` stays while equipment is installed.
//! - A manager adds an item. obop numbers it (EQ-00001) and it starts in stock.
//! - An item belongs to an active device category, never to a subscription category.
//! - A serial number is unique; an old label from a sticker can be kept beside the number.
//! - A user hands an item to an employee and takes it back. An offboarded employee cannot get one.
//! - Repair: from stock, or straight from the employee, who stays the holder and gets it back.
//! - Retire and lost need the approver; an agent with that group can only propose them.
//! - A lost item that turns up goes back to stock with no holder.
//!
//! The package is not in the bundled catalogue yet, so the tests read its file; `hr` comes from
//! the catalogue.

use crate::app::App;
use obop_commands::{ADMIN_GROUP, CallError, Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Marketplace};
use serde_json::{Value as J, json};

const USER_GROUP: &str = "equipment.user";
const MANAGER_GROUP: &str = "equipment.manager";
const APPROVER_GROUP: &str = "equipment.approver";

fn package() -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/equipment.toml");
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn app() -> App {
    let app = App::new();
    app.installer
        .install(&Bundled.fetch("hr").unwrap(), "marketplace", "test")
        .unwrap_or_else(|e| panic!("hr: {e}"));
    app.installer
        .install(&package(), "upload", "test")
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

fn approver() -> Principal {
    Principal::user("abe", &[USER_GROUP, APPROVER_GROUP])
}

fn call(app: &App, p: &Principal, cmd: &str, input: J) -> Result<J, CallError> {
    app.dispatcher
        .call(
            Surface::Rest,
            p,
            &mut Vault::new(),
            cmd,
            &Value::from_json(&input),
        )
        .map(|r| r.value.to_json())
}

fn run(app: &App, p: &Principal, cmd: &str, input: J) -> Result<J, String> {
    call(app, p, cmd, input).map_err(|e| format!("{e:?}"))
}

fn ok(app: &App, p: &Principal, cmd: &str, input: J) -> J {
    run(app, p, cmd, input).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

fn category(app: &App, name: &str, kind: &str) -> J {
    // Only a device category has an asset threshold.
    let threshold = if kind == "device" {
        json!(80_000)
    } else {
        J::Null
    };
    ok(
        app,
        &manager(),
        "equipment_category.create",
        json!({"name": name, "kind": kind, "asset_threshold": threshold}),
    )["id"]
        .clone()
}

fn employee(app: &App, name: &str) -> J {
    let id = ok(app, &admin(), "hr_employee.create", json!({"name": name}))["id"].clone();
    ok(app, &admin(), "hr_employee.activate", json!({"id": id}));
    id
}

fn item(app: &App, laptops: &J, name: &str) -> J {
    ok(
        app,
        &manager(),
        "equipment_item.create",
        json!({"name": name, "category_id": laptops}),
    )
}

fn get(app: &App, id: &J) -> J {
    ok(app, &manager(), "equipment_item.get", json!({"id": id}))
}

/// A laptop in stock, the employee Ann, and the item's id.
fn laptop_and_ann() -> (App, J, J) {
    let app = app();
    let laptops = category(&app, "Laptop", "device");
    let id = item(&app, &laptops, "MacBook Pro 14")["id"].clone();
    let ann = employee(&app, "Ann Example");
    (app, id, ann)
}

fn assigned_to_ann() -> (App, J, J) {
    let (app, id, ann) = laptop_and_ann();
    ok(
        &app,
        &user(),
        "equipment_item.assign",
        json!({"id": id, "holder_id": ann}),
    );
    (app, id, ann)
}

#[test]
fn equipment_brings_hr_along_and_keeps_it() {
    let app = App::new();
    app.installer
        .install(&package(), "upload", "test")
        .unwrap_or_else(|e| panic!("equipment does not install: {e}"));
    assert!(
        app.installer.list().iter().any(|p| p.id == "hr"),
        "hr was not installed"
    );
    let refused = app.installer.uninstall("hr");
    assert!(refused.is_err(), "hr was uninstalled under equipment");
}

#[test]
fn a_new_item_is_numbered_by_obop_and_starts_in_stock() {
    let app = app();
    let laptops = category(&app, "Laptop", "device");
    let first = item(&app, &laptops, "MacBook Pro 14");
    let second = item(&app, &laptops, "ThinkPad X1");
    assert_eq!(first["number"], "EQ-00001");
    assert_eq!(second["number"], "EQ-00002");
    assert_eq!(first["state"], "in_stock");
    assert_eq!(first["holder_id"], J::Null);
}

#[test]
fn an_item_needs_a_name_and_a_category() {
    let app = app();
    let laptops = category(&app, "Laptop", "device");
    for input in [
        json!({"category_id": laptops}),
        json!({"name": "", "category_id": laptops}),
        json!({"name": "MacBook Pro 14"}),
    ] {
        let r = run(&app, &manager(), "equipment_item.create", input.clone());
        assert!(r.is_err(), "accepted {input}");
        let e = r.unwrap_err();
        assert!(!e.contains("Unknown"), "{input}: {e}");
    }
}

#[test]
fn an_item_belongs_to_an_active_device_category() {
    let app = app();
    let design = category(&app, "Design tools", "subscription");
    let old = category(&app, "Old phones", "device");
    ok(
        &app,
        &manager(),
        "equipment_category.update",
        json!({"id": old, "active": false}),
    );
    for cat in [design, old] {
        let r = run(
            &app,
            &manager(),
            "equipment_item.create",
            json!({"name": "Thing", "category_id": cat}),
        );
        let e = r.expect_err("accepted a category that is not an active device one");
        assert!(e.contains("ref_not_allowed"), "{e}");
    }
}

#[test]
fn a_serial_number_is_unique_and_an_old_label_is_kept() {
    let app = app();
    let laptops = category(&app, "Laptop", "device");
    let made = ok(
        &app,
        &manager(),
        "equipment_item.create",
        json!({"name": "MacBook Pro 14", "category_id": laptops,
               "serial_number": "C02XYZ", "old_label": "IT-042"}),
    );
    assert_eq!(get(&app, &made["id"])["old_label"], "IT-042");
    let twin = run(
        &app,
        &manager(),
        "equipment_item.create",
        json!({"name": "MacBook Air", "category_id": laptops, "serial_number": "C02XYZ"}),
    );
    assert!(twin.is_err(), "two items share a serial number");
    // Items without a serial number do not collide.
    item(&app, &laptops, "Cable");
    item(&app, &laptops, "Cable");
}

#[test]
fn a_user_reads_items_but_only_a_manager_adds_one() {
    let app = app();
    let laptops = category(&app, "Laptop", "device");
    let id = item(&app, &laptops, "MacBook Pro 14")["id"].clone();
    ok(&app, &user(), "equipment_item.get", json!({"id": id}));
    let r = run(
        &app,
        &user(),
        "equipment_item.create",
        json!({"name": "ThinkPad", "category_id": laptops}),
    );
    assert!(r.is_err(), "a user added an item");
}

#[test]
fn restricting_an_item_restricts_its_handovers_and_actions() {
    let (app, id, ann) = laptop_and_ann();
    let share = |members: &str| {
        ok(
            &app,
            &manager(),
            "equipment_item.update",
            json!({"id": id, "members":members}),
        );
    };
    let handovers = || ok(&app, &user(), "equipment_assignment.list", json!({}));
    share("uma2");
    let assign = || {
        run(
            &app,
            &user(),
            "equipment_item.assign",
            json!({"id": id, "holder_id":ann}),
        )
    };
    assert!(assign().unwrap_err().contains("record_not_found"));
    share("uma,uma2");
    assign().unwrap();
    assert_eq!(handovers().as_array().unwrap().len(), 1);
    share("uma2");
    assert_eq!(handovers(), json!([]));
    assert!(run(&app, &user(), "equipment_item.take_back", json!({"id":id})).is_err());
    ok(&app, &approver(), "equipment_item.get", json!({"id":id}));
    share("");
    ok(&app, &user(), "equipment_item.take_back", json!({"id":id}));
    assert_eq!(handovers().as_array().unwrap().len(), 1);
}

#[test]
fn a_user_assigns_an_item_and_takes_it_back() {
    let (app, id, ann) = laptop_and_ann();
    let refused = run(&app, &user(), "equipment_item.assign", json!({"id": id}));
    assert!(
        refused.unwrap_err().contains("holder_id"),
        "assigned to nobody"
    );

    ok(
        &app,
        &user(),
        "equipment_item.assign",
        json!({"id": id, "holder_id": ann}),
    );
    let now = get(&app, &id);
    assert_eq!(
        (&now["state"], &now["holder_id"]),
        (&json!("assigned"), &ann)
    );

    ok(&app, &user(), "equipment_item.take_back", json!({"id": id}));
    let back = get(&app, &id);
    assert_eq!(
        (&back["state"], &back["holder_id"]),
        (&json!("in_stock"), &J::Null)
    );
}

#[test]
fn an_offboarded_employee_cannot_get_an_item() {
    let (app, id, ann) = laptop_and_ann();
    ok(&app, &admin(), "hr_employee.offboard", json!({"id": ann}));
    let e = run(
        &app,
        &user(),
        "equipment_item.assign",
        json!({"id": id, "holder_id": ann}),
    )
    .expect_err("assigned to an offboarded employee");
    assert!(e.contains("ref_not_allowed"), "{e}");
}

#[test]
fn an_item_in_stock_goes_to_repair_and_back_to_stock() {
    let (app, id, _) = laptop_and_ann();
    ok(
        &app,
        &user(),
        "equipment_item.send_to_repair",
        json!({"id": id}),
    );
    assert_eq!(get(&app, &id)["state"], "in_repair");
    ok(
        &app,
        &user(),
        "equipment_item.back_to_stock",
        json!({"id": id}),
    );
    let back = get(&app, &id);
    assert_eq!(
        (&back["state"], &back["holder_id"]),
        (&json!("in_stock"), &J::Null)
    );
}

#[test]
fn a_held_item_goes_to_repair_and_back_to_its_holder() {
    let (app, id, ann) = assigned_to_ann();
    ok(
        &app,
        &user(),
        "equipment_item.pick_up_for_repair",
        json!({"id": id}),
    );
    let away = get(&app, &id);
    assert_eq!(
        (&away["state"], &away["holder_id"]),
        (&json!("in_repair"), &ann)
    );
    ok(
        &app,
        &user(),
        "equipment_item.return_to_holder",
        json!({"id": id}),
    );
    let back = get(&app, &id);
    assert_eq!(
        (&back["state"], &back["holder_id"]),
        (&json!("assigned"), &ann)
    );
}

#[test]
fn an_item_from_stock_cannot_be_returned_to_a_holder() {
    let (app, id, _) = laptop_and_ann();
    ok(
        &app,
        &user(),
        "equipment_item.send_to_repair",
        json!({"id": id}),
    );
    let r = run(
        &app,
        &user(),
        "equipment_item.return_to_holder",
        json!({"id": id}),
    );
    assert!(r.is_err(), "returned to nobody");
    assert_eq!(get(&app, &id)["state"], "in_repair");
}

#[test]
fn only_the_approver_retires_an_item() {
    let (app, id, _) = laptop_and_ann();
    let r = run(&app, &manager(), "equipment_item.retire", json!({"id": id}));
    assert!(r.is_err(), "a manager without the approver group retired");
    ok(
        &app,
        &approver(),
        "equipment_item.retire",
        json!({"id": id}),
    );
    assert_eq!(get(&app, &id)["state"], "retired");
}

#[test]
fn an_agent_can_only_propose_retire_and_lost() {
    let (app, id, _) = assigned_to_ann();
    let agent = Principal::agent(
        "bot",
        &[USER_GROUP, APPROVER_GROUP],
        &[USER_GROUP, APPROVER_GROUP],
    );
    let r = call(
        &app,
        &agent,
        "equipment_item.report_lost",
        json!({"id": id}),
    );
    assert!(
        matches!(r, Err(CallError::ApprovalRequired { .. })),
        "{r:?}"
    );
    ok(&app, &user(), "equipment_item.take_back", json!({"id": id}));
    let r = call(&app, &agent, "equipment_item.retire", json!({"id": id}));
    assert!(
        matches!(r, Err(CallError::ApprovalRequired { .. })),
        "{r:?}"
    );
    assert_eq!(get(&app, &id)["state"], "in_stock");
}

#[test]
fn a_lost_item_that_turns_up_goes_back_to_stock() {
    let (app, id, ann) = assigned_to_ann();
    let r = run(
        &app,
        &user(),
        "equipment_item.report_lost",
        json!({"id": id}),
    );
    assert!(
        r.is_err(),
        "a user without the approver group reported a loss"
    );
    ok(
        &app,
        &approver(),
        "equipment_item.report_lost",
        json!({"id": id}),
    );
    let lost = get(&app, &id);
    assert_eq!((&lost["state"], &lost["holder_id"]), (&json!("lost"), &ann));
    ok(&app, &user(), "equipment_item.found", json!({"id": id}));
    let found = get(&app, &id);
    assert_eq!(
        (&found["state"], &found["holder_id"]),
        (&json!("in_stock"), &J::Null)
    );
}

#[test]
fn the_item_list_has_a_shortcut_to_lost_items() {
    let module = obop_pkg::Manifest::parse(&package())
        .unwrap()
        .to_module()
        .unwrap();
    let items = module
        .models
        .iter()
        .find(|m| m.name == "equipment_item")
        .expect("the item model");
    let lost = items
        .ui()
        .and_then(|ui| ui.filters.iter().find(|f| f.label == "Lost"))
        .expect("a Lost filter");
    assert_eq!(lost.filter.source, "state = lost");
}

#[test]
fn a_retired_item_cannot_be_assigned() {
    let (app, id, ann) = laptop_and_ann();
    ok(
        &app,
        &approver(),
        "equipment_item.retire",
        json!({"id": id}),
    );
    let r = run(
        &app,
        &user(),
        "equipment_item.assign",
        json!({"id": id, "holder_id": ann}),
    );
    assert!(r.is_err(), "a retired item was handed out");
}

// Edge cases: ways around the actions, and records that change under an item.

#[test]
fn the_holder_changes_only_through_the_actions() {
    let (app, id, ann) = laptop_and_ann();
    let laptops = get(&app, &id)["category_id"].clone();
    let r = run(
        &app,
        &manager(),
        "equipment_item.update",
        json!({"id": id, "holder_id": ann}),
    );
    assert!(r.is_err(), "an item in stock got a holder by update");
    let r = run(
        &app,
        &manager(),
        "equipment_item.create",
        json!({"name": "iPhone", "category_id": laptops, "holder_id": ann}),
    );
    assert!(r.is_err(), "an item was created with a holder");
    assert_eq!(get(&app, &id)["holder_id"], J::Null);
}

#[test]
fn the_state_changes_only_through_the_actions() {
    let (app, id, _) = laptop_and_ann();
    let r = run(
        &app,
        &manager(),
        "equipment_item.update",
        json!({"id": id, "state": "retired"}),
    );
    assert!(r.is_err(), "retired by update, around the approver");
    assert_eq!(get(&app, &id)["state"], "in_stock");
}

#[test]
fn the_number_cannot_be_typed_or_changed() {
    let (app, id, _) = laptop_and_ann();
    let r = run(
        &app,
        &manager(),
        "equipment_item.update",
        json!({"id": id, "number": "EQ-99999"}),
    );
    assert!(r.is_err(), "the number was changed");
    assert_eq!(get(&app, &id)["number"], "EQ-00001");
}

#[test]
fn a_user_cannot_edit_or_delete_an_item() {
    let (app, id, _) = laptop_and_ann();
    for (cmd, input) in [
        (
            "equipment_item.update",
            json!({"id": id, "name": "Mine now"}),
        ),
        ("equipment_item.delete", json!({"id": id})),
    ] {
        assert!(run(&app, &user(), cmd, input).is_err(), "{cmd} by a user");
    }
}

#[test]
fn an_item_moves_only_from_the_right_state() {
    let (app, id, ann) = assigned_to_ann();
    for cmd in [
        "assign",
        "retire",
        "found",
        "back_to_stock",
        "send_to_repair",
    ] {
        let r = run(
            &app,
            &approver(),
            &format!("equipment_item.{cmd}"),
            json!({"id": id, "holder_id": ann}),
        );
        assert!(r.is_err(), "{cmd} ran on a handed-out item");
    }
    assert_eq!(get(&app, &id)["state"], "assigned");
}

#[test]
fn a_held_item_must_be_taken_back_before_it_is_retired() {
    let (app, id, _) = assigned_to_ann();
    let r = run(
        &app,
        &approver(),
        "equipment_item.retire",
        json!({"id": id}),
    );
    assert!(r.is_err(), "a held item was retired");
}

#[test]
fn a_category_with_items_is_not_deleted_and_can_still_be_retired() {
    let (app, id, _) = laptop_and_ann();
    let laptops = get(&app, &id)["category_id"].clone();
    let r = run(
        &app,
        &manager(),
        "equipment_category.delete",
        json!({"id": laptops}),
    );
    assert!(r.is_err(), "a category with items was deleted");
    ok(
        &app,
        &manager(),
        "equipment_category.update",
        json!({"id": laptops, "active": false}),
    );
    // The item that names it can still be edited and handed out.
    ok(
        &app,
        &manager(),
        "equipment_item.update",
        json!({"id": id, "notes": "Scratch on the lid"}),
    );
}

#[test]
fn an_employee_who_holds_an_item_is_not_deleted() {
    let (app, _, ann) = assigned_to_ann();
    let r = run(&app, &admin(), "hr_employee.delete", json!({"id": ann}));
    assert!(r.is_err(), "an employee holding an item was deleted");
}

#[test]
fn offboarding_keeps_the_holder_so_the_item_can_be_collected() {
    let (app, id, ann) = assigned_to_ann();
    ok(&app, &admin(), "hr_employee.offboard", json!({"id": ann}));
    let held = get(&app, &id);
    assert_eq!(
        (&held["state"], &held["holder_id"]),
        (&json!("assigned"), &ann)
    );
    ok(&app, &user(), "equipment_item.take_back", json!({"id": id}));
    assert_eq!(get(&app, &id)["holder_id"], J::Null);
}

#[test]
fn an_item_is_found_by_its_old_label() {
    let app = app();
    let laptops = category(&app, "Laptop", "device");
    ok(
        &app,
        &manager(),
        "equipment_item.create",
        json!({"name": "MacBook Pro 14", "category_id": laptops, "old_label": "IT-042"}),
    );
    item(&app, &laptops, "ThinkPad X1");
    let found = ok(
        &app,
        &user(),
        "equipment_item.list",
        json!({"filter": [{"field": "old_label", "op": "eq", "value": "IT-042"}]}),
    );
    let rows = found["records"]
        .as_array()
        .or(found.as_array())
        .cloned()
        .unwrap_or_default();
    assert_eq!(rows.len(), 1, "{found}");
}

#[test]
fn an_agent_hands_out_an_item_without_approval() {
    let (app, id, ann) = laptop_and_ann();
    let agent = Principal::agent("bot", &[USER_GROUP], &[USER_GROUP]);
    call(
        &app,
        &agent,
        "equipment_item.assign",
        json!({"id": id, "holder_id": ann}),
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(get(&app, &id)["state"], "assigned");
}

/// The holder of an item in repair who has left does not get it back: another one is named.
#[test]
fn a_repaired_item_is_not_given_back_to_an_employee_who_has_left() {
    let (app, id, ann) = assigned_to_ann();
    ok(
        &app,
        &user(),
        "equipment_item.pick_up_for_repair",
        json!({"id": id}),
    );
    ok(&app, &admin(), "hr_employee.offboard", json!({"id": ann}));
    let e = run(
        &app,
        &user(),
        "equipment_item.return_to_holder",
        json!({"id": id}),
    )
    .expect_err("given back to an offboarded employee");
    assert!(e.contains("ref_not_allowed"), "{e}");
    assert_eq!(get(&app, &id)["state"], "in_repair");
    ok(
        &app,
        &user(),
        "equipment_item.back_to_stock",
        json!({"id": id}),
    );
    assert_eq!(get(&app, &id)["state"], "in_stock");
}
