//! Equipment: who had which item, and when.
//!
//! - Assign writes a handover: the item, the employee, the day and the hour (12:00 unless given).
//! - Take back, Back to stock and Found write the day and hour it came back on that same handover.
//! - Take back records the item as good. Take back damaged asks whether it is worn or damaged and for
//!   a description. The other two leave the condition to be filled in on the handover.
//! - Worn or damaged always has a description, good never has one.
//! - An item does not come back before it was handed over.
//! - Repair and Return to holder are the same handover: the employee never stopped holding it. When the
//!   repaired item goes to somebody else, that handover is closed and a new one starts at the same hour.
//! - A lost item's handover stays open: that employee had it last.
//! - Nobody writes, changes or deletes a handover by hand, except its condition, the damage and its note.

use crate::app::App;
use obop_commands::{ADMIN_GROUP, CallError, Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Marketplace};
use serde_json::{Value as J, json};

const USER_GROUP: &str = "equipment.user";
const MANAGER_GROUP: &str = "equipment.manager";
const APPROVER_GROUP: &str = "equipment.approver";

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

fn approver() -> Principal {
    Principal::user("abe", &[USER_GROUP, APPROVER_GROUP])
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

fn employee(app: &App, name: &str) -> J {
    let id = ok(app, &admin(), "hr_employee.create", json!({"name": name}))["id"].clone();
    ok(app, &admin(), "hr_employee.activate", json!({"id": id}));
    id
}

/// A laptop in stock and the employee Ann.
fn laptop_and_ann() -> (App, J, J) {
    let app = app();
    let laptops = ok(
        &app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Laptop", "kind": "device", "asset_threshold": 80_000}),
    )["id"]
        .clone();
    let id = ok(
        &app,
        &manager(),
        "equipment_item.create",
        json!({"name": "MacBook Pro 14", "category_id": laptops}),
    )["id"]
        .clone();
    let ann = employee(&app, "Ann Example");
    (app, id, ann)
}

fn act(app: &App, action: &str, id: &J) {
    let cmd = format!("equipment_item.{action}");
    ok(app, &user(), &cmd, json!({"id": id}));
}

fn assign(app: &App, id: &J, to: &J) {
    ok(
        app,
        &user(),
        "equipment_item.assign",
        json!({"id": id, "holder_id": to}),
    );
}

fn assigned_to_ann() -> (App, J, J) {
    let (app, id, ann) = laptop_and_ann();
    assign(&app, &id, &ann);
    (app, id, ann)
}

/// Every handover, as a user reads them.
fn history(app: &App) -> Vec<J> {
    let r = ok(app, &user(), "equipment_assignment.list", json!({}));
    let rows = r.as_array().or_else(|| r["items"].as_array());
    rows.unwrap_or_else(|| panic!("not a list: {r}")).clone()
}

fn only(app: &App) -> J {
    let rows = history(app);
    assert_eq!(rows.len(), 1, "{rows:?}");
    rows[0].clone()
}

fn is_day(v: &J) -> bool {
    v.as_str().is_some_and(|s| s.len() == 10)
}

#[test]
fn handing_out_an_item_records_who_got_it_and_when() {
    let (app, id, ann) = assigned_to_ann();
    let h = only(&app);
    assert_eq!((&h["item_id"], &h["employee_id"]), (&id, &ann));
    assert!(is_day(&h["handed_over_on"]), "{h}");
    for empty in ["returned_on", "returned_hour", "return_condition", "damage"] {
        assert_eq!(h[empty], J::Null, "{empty}");
    }
}

#[test]
fn the_hour_is_noon_unless_one_is_given() {
    let (app, id, ann) = assigned_to_ann();
    assert_eq!(only(&app)["handed_over_hour"], "12:00");
    act(&app, "take_back", &id);
    assert_eq!(only(&app)["returned_hour"], "12:00");

    ok(
        &app,
        &user(),
        "equipment_item.assign",
        json!({"id": id, "holder_id": ann, "hour": "09:00"}),
    );
    // The hour of one step is not the default of the next.
    act(&app, "take_back", &id);
    let rows = history(&app);
    let second = rows.iter().find(|r| r["handed_over_hour"] == "09:00");
    assert_eq!(second.expect("no 09:00 handover")["returned_hour"], "12:00");
}

#[test]
fn every_way_back_takes_an_hour() {
    for (before, back) in [
        (None, "take_back"),
        (Some("pick_up_for_repair"), "back_to_stock"),
        (Some("report_lost"), "found"),
    ] {
        let (app, id, _) = assigned_to_ann();
        if let Some(step) = before {
            ok(
                &app,
                &approver(),
                &format!("equipment_item.{step}"),
                json!({"id": id}),
            );
        }
        ok(
            &app,
            &user(),
            &format!("equipment_item.{back}"),
            json!({"id": id, "hour": "16:00"}),
        );
        assert_eq!(only(&app)["returned_hour"], "16:00", "{back}");
    }
}

#[test]
fn only_whole_hours_are_taken() {
    let (app, id, ann) = laptop_and_ann();
    for hour in ["12:30", "24:00", "9:00", "noon", ""] {
        refused(
            &app,
            &user(),
            "equipment_item.assign",
            json!({"id": id, "holder_id": ann, "hour": hour}),
        );
    }
    assert!(history(&app).is_empty());
}

#[test]
fn a_plain_return_is_good_and_a_damaged_one_is_described() {
    let (app, id, ann) = assigned_to_ann();
    act(&app, "take_back", &id);
    let h = only(&app);
    assert_eq!(
        (&h["return_condition"], &h["damage"]),
        (&json!("good"), &J::Null)
    );

    assign(&app, &id, &ann);
    for (condition, damage) in [
        (J::Null, json!("Cracked screen")),
        (json!("good"), json!("Cracked screen")),
        (json!("damaged"), J::Null),
        (json!("worn"), json!("")),
    ] {
        refused(
            &app,
            &user(),
            "equipment_item.take_back_damaged",
            json!({"id": id, "return_condition": condition, "damage": damage}),
        );
    }
    ok(
        &app,
        &user(),
        "equipment_item.take_back_damaged",
        json!({"id": id, "return_condition": "damaged", "damage": "Cracked screen"}),
    );
    let item = ok(&app, &user(), "equipment_item.get", json!({"id": id}));
    assert_eq!(
        (&item["state"], &item["holder_id"]),
        (&json!("in_stock"), &J::Null)
    );
    let rows = history(&app);
    let second = rows.iter().find(|r| r["return_condition"] == "damaged");
    assert_eq!(
        second.expect("no damaged return")["damage"],
        "Cracked screen"
    );

    // The answers are not kept for the next return.
    assign(&app, &id, &ann);
    let e = refused(
        &app,
        &user(),
        "equipment_item.take_back_damaged",
        json!({"id": id}),
    );
    assert!(e.contains("return_condition"), "{e}");
}

#[test]
fn an_item_does_not_come_back_before_it_was_handed_over() {
    let (app, id, ann) = laptop_and_ann();
    ok(
        &app,
        &user(),
        "equipment_item.assign",
        json!({"id": id, "holder_id": ann, "hour": "15:00"}),
    );
    let e = refused(
        &app,
        &user(),
        "equipment_item.take_back",
        json!({"id": id, "hour": "14:00"}),
    );
    assert!(e.contains("before"), "{e}");
    assert_eq!(only(&app)["returned_on"], J::Null);
    ok(
        &app,
        &user(),
        "equipment_item.take_back",
        json!({"id": id, "hour": "15:00"}),
    );
}

#[test]
fn the_condition_can_be_filled_in_later() {
    let (app, id, _) = assigned_to_ann();
    act(&app, "pick_up_for_repair", &id);
    act(&app, "back_to_stock", &id);
    let h = only(&app);
    assert_eq!(h["return_condition"], J::Null);
    for input in [
        json!({"return_condition": "worn"}),
        json!({"return_condition": "good", "damage": "Scratches"}),
        json!({"damage": "Scratches"}),
    ] {
        let mut input = input;
        input["id"] = h["id"].clone();
        refused(&app, &user(), "equipment_assignment.update", input);
    }
    ok(
        &app,
        &user(),
        "equipment_assignment.update",
        json!({"id": h["id"], "return_condition": "worn", "damage": "Scratches"}),
    );
    assert_eq!(only(&app)["return_condition"], "worn");
    refused(
        &app,
        &user(),
        "equipment_assignment.update",
        json!({"id": h["id"], "damage": J::Null}),
    );
}

#[test]
fn taking_it_back_closes_that_handover_and_the_next_one_is_new() {
    let (app, id, ann) = assigned_to_ann();
    act(&app, "take_back", &id);
    let first = only(&app);
    assert!(is_day(&first["returned_on"]), "{first}");

    let bea = employee(&app, "Bea Example");
    assign(&app, &id, &bea);
    let rows = history(&app);
    assert_eq!(rows.len(), 2);
    let of = |who: &J| rows.iter().find(|r| &r["employee_id"] == who).unwrap();
    assert_eq!(of(&ann), &first, "the earlier handover changed");
    assert_eq!(of(&bea)["returned_on"], J::Null);
}

#[test]
fn the_same_employee_getting_it_twice_has_two_handovers() {
    let (app, id, ann) = assigned_to_ann();
    act(&app, "take_back", &id);
    assign(&app, &id, &ann);
    let rows = history(&app);
    assert_eq!(rows.len(), 2);
    let open = rows.iter().filter(|r| r["returned_on"].is_null()).count();
    assert_eq!(open, 1);
}

#[test]
fn two_items_out_at_once_do_not_touch_each_other() {
    let (app, id, ann) = assigned_to_ann();
    let category =
        ok(&app, &user(), "equipment_item.get", json!({"id": id}))["category_id"].clone();
    let other = ok(
        &app,
        &manager(),
        "equipment_item.create",
        json!({"name": "ThinkPad X1", "category_id": category}),
    )["id"]
        .clone();
    assign(&app, &other, &ann);
    act(&app, "take_back", &id);
    for r in history(&app) {
        assert_eq!(r["returned_on"].is_null(), r["item_id"] == other, "{r}");
    }
}

#[test]
fn a_repair_and_the_return_are_still_the_same_handover() {
    let (app, id, _) = assigned_to_ann();
    act(&app, "pick_up_for_repair", &id);
    assert_eq!(only(&app)["returned_on"], J::Null);
    act(&app, "return_to_holder", &id);
    assert_eq!(only(&app)["returned_on"], J::Null);
    act(&app, "take_back", &id);
    assert!(is_day(&only(&app)["returned_on"]));
}

#[test]
fn a_repaired_item_that_goes_to_somebody_else_is_a_new_handover() {
    for ann_left in [true, false] {
        let (app, id, ann) = assigned_to_ann();
        let bob = employee(&app, "Bob");
        act(&app, "pick_up_for_repair", &id);
        if ann_left {
            ok(&app, &admin(), "hr_employee.offboard", json!({"id": ann}));
        }
        let input = json!({"id": id, "holder_id": bob, "hour": "15:00"});
        ok(&app, &user(), "equipment_item.return_to_holder", input);

        let of = |who: &J| -> J {
            let all = history(&app);
            assert_eq!(all.len(), 2, "{all:?}");
            all.into_iter().find(|h| h["employee_id"] == *who).unwrap()
        };
        assert!(is_day(&of(&ann)["returned_on"]), "Ann's is still open");
        assert_eq!(of(&ann)["returned_hour"], "15:00");
        assert_eq!(of(&bob)["handed_over_hour"], "15:00");
        assert!(is_day(&of(&bob)["handed_over_on"]));
        assert_eq!(of(&bob)["returned_on"], J::Null);
        let item = ok(&app, &user(), "equipment_item.get", json!({"id": id}));
        assert_eq!(item["current_assignment_id"], of(&bob)["id"]);
        assert_eq!(item["hour"], "12:00");

        // Bob's own repair stays one handover, and his return closes his, not Ann's.
        let anns = of(&ann);
        act(&app, "pick_up_for_repair", &id);
        let input = json!({"id": id, "holder_id": bob});
        ok(&app, &user(), "equipment_item.return_to_holder", input);
        let input = json!({"id": id, "hour": "16:00"});
        ok(&app, &user(), "equipment_item.take_back", input);
        assert_eq!(of(&bob)["returned_hour"], "16:00");
        assert_eq!(of(&ann), anns);
    }
}

#[test]
fn an_item_repaired_from_stock_can_go_straight_to_an_employee() {
    let (app, id, ann) = laptop_and_ann();
    act(&app, "send_to_repair", &id);
    let input = json!({"id": id, "holder_id": ann});
    ok(&app, &user(), "equipment_item.return_to_holder", input);
    assert_eq!(only(&app)["employee_id"], ann);
    act(&app, "take_back", &id);
    assert!(is_day(&only(&app)["returned_on"]));
}

/// Whether the holder changes says who the holder is, which agents see masked: obop lets an agent only
/// propose the action. Back to stock and Assign stay open to it.
#[test]
fn an_agent_only_proposes_to_give_a_repaired_item_back() {
    for to_bob in [true, false] {
        let (app, id, ann) = assigned_to_ann();
        let bob = employee(&app, "Bob");
        let to = if to_bob { &bob } else { &ann };
        act(&app, "pick_up_for_repair", &id);
        let agent = Principal::agent("bot", &[USER_GROUP], &[USER_GROUP]);
        let input = json!({"id": id, "holder_id": to});
        let r = app.dispatcher.call(
            Surface::Mcp,
            &agent,
            &mut Vault::new(),
            "equipment_item.return_to_holder",
            &Value::from_json(&input),
        );
        let Err(CallError::ApprovalRequired { plan_id }) = r else {
            panic!("{r:?}");
        };
        assert_eq!(only(&app)["returned_on"], J::Null);
        app.dispatcher
            .approve(&manager(), &mut Vault::new(), &plan_id)
            .unwrap_or_else(|e| panic!("{e:?}"));
        let open: Vec<J> = history(&app)
            .into_iter()
            .filter(|h| h["returned_on"] == J::Null)
            .collect();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0]["employee_id"], *to);
        assert_eq!(history(&app).len(), if to_bob { 2 } else { 1 });
    }
}

#[test]
fn a_repaired_item_does_not_change_hands_before_it_was_handed_over() {
    let (app, id, ann) = laptop_and_ann();
    let bob = employee(&app, "Bob");
    let input = json!({"id": id, "holder_id": ann, "hour": "15:00"});
    ok(&app, &user(), "equipment_item.assign", input);
    act(&app, "pick_up_for_repair", &id);
    let input = json!({"id": id, "holder_id": bob, "hour": "14:00"});
    refused(&app, &user(), "equipment_item.return_to_holder", input);
    let item = ok(&app, &user(), "equipment_item.get", json!({"id": id}));
    assert_eq!(item["state"], "in_repair");
    assert_eq!(item["holder_id"], ann);
    assert_eq!(only(&app)["returned_on"], J::Null);
}

#[test]
fn a_repaired_item_put_in_stock_closes_the_handover() {
    let (app, id, _) = assigned_to_ann();
    act(&app, "pick_up_for_repair", &id);
    act(&app, "back_to_stock", &id);
    assert!(is_day(&only(&app)["returned_on"]));
}

#[test]
fn a_repair_from_stock_records_no_handover() {
    let (app, id, _) = laptop_and_ann();
    act(&app, "send_to_repair", &id);
    act(&app, "back_to_stock", &id);
    assert!(history(&app).is_empty());
}

#[test]
fn a_repair_from_stock_leaves_the_earlier_handover_alone() {
    let (app, id, _) = assigned_to_ann();
    act(&app, "take_back", &id);
    let before = only(&app);
    act(&app, "send_to_repair", &id);
    act(&app, "back_to_stock", &id);
    assert_eq!(only(&app), before);
    let item = ok(&app, &user(), "equipment_item.get", json!({"id": id}));
    assert_eq!(item["current_assignment_id"], J::Null);
}

#[test]
fn a_lost_item_stays_with_its_last_holder_until_it_is_found() {
    let (app, id, ann) = assigned_to_ann();
    ok(
        &app,
        &approver(),
        "equipment_item.report_lost",
        json!({"id": id}),
    );
    let h = only(&app);
    assert_eq!((&h["employee_id"], &h["returned_on"]), (&ann, &J::Null));
    act(&app, "found", &id);
    assert!(is_day(&only(&app)["returned_on"]));
}

#[test]
fn a_refused_assign_leaves_no_handover() {
    let (app, id, ann) = laptop_and_ann();
    ok(&app, &admin(), "hr_employee.offboard", json!({"id": ann}));
    refused(
        &app,
        &user(),
        "equipment_item.assign",
        json!({"id": id, "holder_id": ann}),
    );
    assert!(history(&app).is_empty());
}

#[test]
fn an_agent_that_hands_out_an_item_records_it_too() {
    let (app, id, ann) = laptop_and_ann();
    let agent = Principal::agent("bot", &[USER_GROUP], &[USER_GROUP]);
    ok(
        &app,
        &agent,
        "equipment_item.assign",
        json!({"id": id, "holder_id": ann}),
    );
    assert_eq!(only(&app)["employee_id"], ann);
}

#[test]
fn nobody_writes_a_handover_by_hand() {
    let (app, id, ann) = assigned_to_ann();
    let before = only(&app);
    let h = &before["id"];
    let bea = employee(&app, "Bea Example");
    for p in [user(), manager(), admin()] {
        for input in [
            json!({"item_id": id, "employee_id": ann, "handed_over_on": "2026-01-01"}),
            json!({"note": "made up"}),
            json!({}),
        ] {
            refused(&app, &p, "equipment_assignment.create", input);
        }
        refused(
            &app,
            &p,
            "equipment_assignment.bulk_create",
            json!({"rows": [{"item_id": id, "employee_id": ann, "handed_over_on": "2026-01-01"}]}),
        );
        for change in [
            json!({"employee_id": bea}),
            json!({"handed_over_on": "2026-01-01"}),
            json!({"returned_on": "2026-01-01"}),
            json!({"handed_over_hour": "08:00"}),
            json!({"returned_hour": "08:00"}),
            json!({"item_id": J::Null}),
        ] {
            let mut input = change;
            input["id"] = h.clone();
            refused(&app, &p, "equipment_assignment.update", input);
        }
        refused(&app, &p, "equipment_assignment.delete", json!({"id": h}));
        refused(
            &app,
            &p,
            "equipment_assignment.bulk_delete",
            json!({"ids": [h]}),
        );
    }
    assert_eq!(only(&app), before);
}

#[test]
fn a_returned_handover_is_not_deleted_either() {
    let (app, id, _) = assigned_to_ann();
    act(&app, "take_back", &id);
    let h = only(&app)["id"].clone();
    refused(
        &app,
        &admin(),
        "equipment_assignment.delete",
        json!({"id": h}),
    );
}

#[test]
fn a_user_notes_the_condition_before_and_after_the_return() {
    let (app, id, _) = assigned_to_ann();
    let h = only(&app)["id"].clone();
    for (note, then) in [
        ("New, with charger", Some("take_back")),
        ("Scratch on the lid", None),
    ] {
        ok(
            &app,
            &user(),
            "equipment_assignment.update",
            json!({"id": h, "note": note}),
        );
        assert_eq!(only(&app)["note"], note);
        if let Some(action) = then {
            act(&app, action, &id);
        }
    }
}

#[test]
fn the_link_to_the_open_handover_is_not_typed() {
    let (app, id, _) = assigned_to_ann();
    let h = only(&app)["id"].clone();
    refused(
        &app,
        &manager(),
        "equipment_item.update",
        json!({"id": id, "current_assignment_id": J::Null}),
    );
    act(&app, "take_back", &id);
    refused(
        &app,
        &manager(),
        "equipment_item.update",
        json!({"id": id, "current_assignment_id": h}),
    );
}

#[test]
fn who_the_open_handover_is_with_is_not_typed() {
    let (app, id, ann) = assigned_to_ann();
    let bob = employee(&app, "Bob");
    for p in [manager(), admin()] {
        for to in [&bob, &J::Null] {
            let input = json!({"id": id, "handed_to_id": to});
            refused(&app, &p, "equipment_item.update", input);
        }
    }
    // Sent with the action it is not read: Bob still gets a handover of his own.
    act(&app, "pick_up_for_repair", &id);
    let input = json!({"id": id, "holder_id": bob, "handed_to_id": bob});
    ok(&app, &user(), "equipment_item.return_to_holder", input);
    let all = history(&app);
    assert_eq!(all.len(), 2, "{all:?}");
    let open = all.iter().find(|h| h["returned_on"] == J::Null).unwrap();
    assert_eq!(open["employee_id"], bob);
    assert!(all.iter().any(|h| h["employee_id"] == ann));
}

#[test]
fn an_item_or_employee_with_history_is_not_deleted() {
    let (app, id, ann) = assigned_to_ann();
    act(&app, "take_back", &id);
    refused(&app, &manager(), "equipment_item.delete", json!({"id": id}));
    refused(&app, &admin(), "hr_employee.delete", json!({"id": ann}));
    assert_eq!(history(&app).len(), 1);
}

#[test]
fn a_person_without_equipment_access_does_not_read_the_history() {
    let (app, _, _) = assigned_to_ann();
    let outsider = Principal::user("oz", &["base.user"]);
    refused(&app, &outsider, "equipment_assignment.list", json!({}));
}
