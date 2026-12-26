//! Equipment: software tools and who has a seat.
//!
//! - A manager enters a tool once, with the number of seats that are paid for, and gives them to people.
//! - No more seats are given out than are paid for, and one person has one open seat in a tool.
//! - A seat starts and ends today. It keeps its person, tool and days, and an ended one frees its place.
//! - Everybody with the app sees who has a seat; how many are paid for is for managers.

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

fn software(app: &App) -> J {
    if let Some(c) = rows(app, &manager(), "equipment_category").first() {
        return c["id"].clone();
    }
    ok(
        app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Software", "kind": "subscription"}),
    )["id"]
        .clone()
}

fn person(app: &App, name: &str) -> J {
    let id = ok(app, &admin(), "hr_employee.create", json!({"name": name}))["id"].clone();
    ok(app, &admin(), "hr_employee.activate", json!({"id": id}));
    id
}

fn tool(app: &App, seats: i64) -> J {
    let vendor = ok(
        app,
        &admin(),
        "party.create",
        json!({"name": "Example Chat AB"}),
    )["id"]
        .clone();
    let cat = software(app);
    ok(
        app,
        &manager(),
        "equipment_software_tool.create",
        json!({"name": "Team chat", "category_id": cat, "vendor_id": vendor, "seats": seats}),
    )["id"]
        .clone()
}

/// Give the person a seat; the seat that was made.
fn give(app: &App, tool: &J, who: &J) -> Result<J, String> {
    run(
        app,
        &manager(),
        "equipment_software_tool.give_seat",
        json!({"id": tool, "employee_id": who}),
    )?;
    let seat = rows(app, &manager(), "equipment_software_seat")
        .into_iter()
        .find(|s| s["employee_id"] == *who && s["tool_id"] == *tool && s["state"] == "active")
        .expect("no seat was made");
    Ok(get(app, &manager(), "equipment_software_seat", &seat["id"]))
}

fn see(app: &App, tool: &J) -> J {
    get(app, &manager(), "equipment_software_tool", tool)
}

#[test]
fn no_more_seats_are_given_out_than_paid_for() {
    let app = app();
    let chat = tool(&app, 2);
    let (ann, bo, cy) = (person(&app, "Ann"), person(&app, "Bo"), person(&app, "Cy"));
    let first = give(&app, &chat, &ann).unwrap();
    give(&app, &chat, &bo).unwrap();
    give(&app, &chat, &cy).expect_err("a third seat of two");
    // An ended seat frees its place.
    ok(
        &app,
        &manager(),
        "equipment_software_seat.end",
        json!({"id": first["id"]}),
    );
    give(&app, &chat, &cy).unwrap();
    give(&app, &chat, &ann).expect_err("a third seat of two");
    assert_eq!(see(&app, &chat)["free_seats"], 0);
}

#[test]
fn many_at_once_do_not_pass_the_limit() {
    let app = app();
    let chat = tool(&app, 2);
    let people: Vec<J> = (0..6).map(|n| person(&app, &format!("P{n}"))).collect();
    let given = std::thread::scope(|s| {
        let calls: Vec<_> = people
            .iter()
            .map(|p| s.spawn(|| give(&app, &chat, p).is_ok()))
            .collect();
        calls
            .into_iter()
            .map(|c| c.join().unwrap())
            .filter(|ok| *ok)
            .count()
    });
    assert_eq!(given, 2);
    assert_eq!(see(&app, &chat)["used_seats"], 2);
}

#[test]
fn a_person_has_one_open_seat_in_a_tool() {
    let app = app();
    let chat = tool(&app, 10);
    let ann = person(&app, "Ann");
    let seat = give(&app, &chat, &ann).unwrap();
    give(&app, &chat, &ann).expect_err("a second open seat");
    ok(
        &app,
        &manager(),
        "equipment_software_seat.end",
        json!({"id": seat["id"]}),
    );
    // Again later, and as often as needed.
    let again = give(&app, &chat, &ann).unwrap();
    ok(
        &app,
        &manager(),
        "equipment_software_seat.end",
        json!({"id": again["id"]}),
    );
    give(&app, &chat, &ann).unwrap();
    assert_eq!(rows(&app, &manager(), "equipment_software_seat").len(), 3);
}

#[test]
fn a_seat_starts_and_ends_today_and_is_then_kept() {
    let app = app();
    let chat = tool(&app, 10);
    let ann = person(&app, "Ann");
    let seat = give(&app, &chat, &ann).unwrap();
    assert!(seat["started_on"].is_string(), "{seat}");
    assert_eq!(seat["ended_on"], J::Null);
    let id = json!({"id": seat["id"]});
    ok(&app, &manager(), "equipment_software_seat.end", id.clone());
    let ended = get(&app, &manager(), "equipment_software_seat", &seat["id"]);
    assert_eq!(ended["ended_on"], seat["started_on"]);
    refused(&app, &manager(), "equipment_software_seat.end", id.clone());
    refused(&app, &manager(), "equipment_software_seat.delete", id);
    for change in [
        json!({"id": seat["id"], "state": "active"}),
        json!({"id": seat["id"], "employee_id": person(&app, "Bo")}),
    ] {
        refused(&app, &manager(), "equipment_software_seat.update", change);
    }
}

#[test]
fn a_seat_is_given_by_the_tool_and_keeps_its_person_and_day() {
    let app = app();
    let chat = tool(&app, 10);
    let (ann, bo) = (person(&app, "Ann"), person(&app, "Bo"));
    let seat = give(&app, &chat, &ann).unwrap();
    for change in [
        json!({"employee_id": bo}),
        json!({"tool_id": J::Null}),
        json!({"started_on": "2020-01-01"}),
        json!({"ended_on": "2020-01-01"}),
    ] {
        let mut input = change;
        input["id"] = seat["id"].clone();
        refused(&app, &manager(), "equipment_software_seat.update", input);
    }
    for input in [json!({}), json!({"tool_id": chat, "employee_id": bo})] {
        refused(
            &app,
            &admin(),
            "equipment_software_seat.create",
            input.clone(),
        );
        refused(
            &app,
            &manager(),
            "equipment_software_seat.bulk_create",
            json!({"rows": [input]}),
        );
    }
    refused(
        &app,
        &manager(),
        "equipment_software_tool.give_seat",
        json!({"id": chat}),
    );
    assert_eq!(see(&app, &chat)["employee_id"], J::Null);
    assert_eq!(see(&app, &chat)["used_seats"], 1);
}

#[test]
fn an_agent_gives_a_seat() {
    let app = app();
    let chat = tool(&app, 10);
    let groups = [USER_GROUP, MANAGER_GROUP];
    ok(
        &app,
        &Principal::agent("bot", &groups, &groups),
        "equipment_software_tool.give_seat",
        json!({"id": chat, "employee_id": person(&app, "Ann")}),
    );
    assert_eq!(see(&app, &chat)["used_seats"], 1);
}

#[test]
fn a_person_who_left_gets_no_seat_and_the_open_one_can_be_ended() {
    let app = app();
    let chat = tool(&app, 10);
    let ann = person(&app, "Ann");
    let seat = give(&app, &chat, &ann).unwrap();
    ok(&app, &admin(), "hr_employee.offboard", json!({"id": ann}));
    ok(
        &app,
        &manager(),
        "equipment_software_seat.end",
        json!({"id": seat["id"]}),
    );
    give(&app, &chat, &ann).expect_err("a seat for a person who left");
}

#[test]
fn a_tool_is_cancelled_once_its_seats_are_ended() {
    let app = app();
    let chat = tool(&app, 10);
    let seat = give(&app, &chat, &person(&app, "Ann")).unwrap();
    let id = json!({"id": chat});
    refused(
        &app,
        &manager(),
        "equipment_software_tool.cancel",
        id.clone(),
    );
    ok(
        &app,
        &manager(),
        "equipment_software_seat.end",
        json!({"id": seat["id"]}),
    );
    ok(
        &app,
        &manager(),
        "equipment_software_tool.cancel",
        id.clone(),
    );
    give(&app, &chat, &person(&app, "Bo")).expect_err("a seat in a cancelled tool");
    refused(
        &app,
        &manager(),
        "equipment_software_tool.delete",
        id.clone(),
    );
    ok(&app, &manager(), "equipment_software_tool.reopen", id);
    give(&app, &chat, &person(&app, "Cy")).unwrap();
}

#[test]
fn a_tool_needs_a_subscription_category_and_a_seat() {
    let app = app();
    let cat = software(&app);
    let laptops = ok(
        &app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Laptop", "kind": "device", "asset_threshold": 1}),
    )["id"]
        .clone();
    let good = json!({"name": "Chat", "category_id": cat, "seats": 1});
    for (field, bad) in [
        ("name", J::Null),
        ("category_id", laptops),
        ("seats", json!(0)),
        ("seats", J::Null),
    ] {
        let mut input = good.clone();
        input[field] = bad;
        refused(&app, &manager(), "equipment_software_tool.create", input);
    }
    ok(&app, &manager(), "equipment_software_tool.create", good);
}

#[test]
fn a_user_sees_who_has_a_seat_but_not_how_many_are_paid_for() {
    let app = app();
    let chat = tool(&app, 10);
    let seat = give(&app, &chat, &person(&app, "Ann")).unwrap();
    let t = get(&app, &user(), "equipment_software_tool", &chat);
    assert_eq!(t["used_seats"], 1);
    for f in ["seats", "free_seats"] {
        assert_eq!(t[f], J::Null, "a user sees {f}: {t}");
    }
    let s = get(&app, &user(), "equipment_software_seat", &seat["id"]);
    assert_eq!(s["employee_id"], seat["employee_id"]);
    for (cmd, input) in [
        (
            "equipment_software_tool.give_seat",
            json!({"id": chat, "employee_id": person(&app, "Bo")}),
        ),
        ("equipment_software_seat.end", json!({"id": seat["id"]})),
        ("equipment_software_tool.cancel", json!({"id": chat})),
    ] {
        refused(&app, &user(), cmd, input);
    }
}

#[test]
fn fewer_paid_seats_than_used_show_as_too_many() {
    let app = app();
    let chat = tool(&app, 10);
    for n in 0..3 {
        give(&app, &chat, &person(&app, &format!("P{n}"))).unwrap();
    }
    ok(
        &app,
        &manager(),
        "equipment_software_tool.update",
        json!({"id": chat, "seats": 2}),
    );
    assert_eq!(see(&app, &chat)["free_seats"], -1);
    give(&app, &chat, &person(&app, "Late")).expect_err("a seat beyond the paid ones");
}
