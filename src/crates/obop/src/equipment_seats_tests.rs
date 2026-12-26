//! Equipment: software tools and who has a seat.
//!
//! - A manager enters a tool once: its price for all seats, how it is billed and how many seats are paid
//!   for. The cost of a seat is the price over all seats, used or not, per month.
//! - A seat is given to one employee and follows that cost, also when it changes, unless a manager sets a
//!   price for this person. Prices that do not add up to the total are allowed and shown as a warning.
//! - No more seats are given out than are paid for, and one person has one open seat in a tool.
//! - A seat starts and ends today. It keeps its person, tool and days, and an ended one frees its place.
//! - Seats nobody has are shown as a cost of their own.
//! - Everybody with the app sees who has a seat; prices are for managers.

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

fn tool(app: &App, price: i64, seats: i64, billing: &str) -> J {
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
        json!({"name": "Team chat", "category_id": cat, "vendor_id": vendor, "total_price": price,
               "currency": "SEK", "billing": billing, "seats": seats}),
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
fn a_seat_costs_the_price_over_all_seats_and_empty_ones_show() {
    let app = app();
    // 1,000.00 for 10 seats, 8 of them used.
    let chat = tool(&app, 100_000, 10, "monthly");
    for n in 0..8 {
        let seat = give(&app, &chat, &person(&app, &format!("Person {n}"))).unwrap();
        assert_eq!(seat["own_price"], J::Null);
        assert_eq!(seat["price_source"], "Follows the tool");
    }
    let t = see(&app, &chat);
    assert_eq!(t["seat_price"], 10_000);
    assert_eq!((&t["used_seats"], &t["free_seats"]), (&json!(8), &json!(2)));
    assert_eq!(t["used_cost"], 80_000);
    assert_eq!(t["unused_cost"], 20_000);
    assert_eq!(t["monthly_cost"], 100_000);
}

#[test]
fn a_yearly_price_is_shown_per_month() {
    let app = app();
    let chat = tool(&app, 1_200_000, 10, "yearly");
    let t = see(&app, &chat);
    assert_eq!(t["monthly_cost"], 100_000);
    assert_eq!(t["seat_price"], 10_000);
    assert_eq!(t["unused_cost"], 100_000);
}

#[test]
fn a_manager_changes_the_price_of_one_person() {
    let app = app();
    let chat = tool(&app, 100_000, 10, "monthly");
    let ann = give(&app, &chat, &person(&app, "Ann")).unwrap();
    give(&app, &chat, &person(&app, "Bo")).unwrap();
    ok(
        &app,
        &manager(),
        "equipment_software_seat.update",
        json!({"id": ann["id"], "own_price": 15_000}),
    );
    let t = see(&app, &chat);
    assert_eq!(t["used_cost"], 25_000);
    assert_eq!(t["seat_price"], 10_000);
    refused(
        &app,
        &manager(),
        "equipment_software_seat.update",
        json!({"id": ann["id"], "own_price": -1}),
    );
}

#[test]
fn seats_follow_the_tool_unless_a_manager_set_a_price() {
    let app = app();
    let chat = tool(&app, 100_000, 10, "monthly");
    let ann = give(&app, &chat, &person(&app, "Ann")).unwrap();
    give(&app, &chat, &person(&app, "Bo")).unwrap();
    let price = |p: J| {
        let input = json!({"id": ann["id"], "own_price": p});
        ok(&app, &manager(), "equipment_software_seat.update", input)
    };
    assert_eq!(price(json!(15_000))["price_source"], "Own price");
    // The total doubles: Bo follows, Ann keeps the price set for her.
    let input = json!({"id": chat, "total_price": 200_000});
    ok(&app, &manager(), "equipment_software_tool.update", input);
    assert_eq!(see(&app, &chat)["used_cost"], 15_000 + 20_000);
    // More seats for the same total.
    let input = json!({"id": chat, "seats": 20});
    ok(&app, &manager(), "equipment_software_tool.update", input);
    assert_eq!(see(&app, &chat)["used_cost"], 15_000 + 10_000);
    // Emptied, her seat follows again; a free seat is a price too.
    assert_eq!(price(J::Null)["price_source"], "Follows the tool");
    assert_eq!(see(&app, &chat)["used_cost"], 20_000);
    assert_eq!(price(json!(0))["price_source"], "Own price");
    assert_eq!(see(&app, &chat)["used_cost"], 10_000);
}

#[test]
fn prices_that_do_not_add_up_to_the_total_show_a_warning() {
    let app = app();
    let chat = tool(&app, 100_000, 10, "monthly");
    let ann = give(&app, &chat, &person(&app, "Ann")).unwrap();
    let bo = give(&app, &chat, &person(&app, "Bo")).unwrap();
    let check = |difference: i64, words: &str| {
        let t = see(&app, &chat);
        assert_eq!(t["price_difference"], difference, "{t}");
        let warning = t["price_warning"].as_str().unwrap_or("");
        assert_eq!(warning.is_empty(), words.is_empty(), "{t}");
        assert!(warning.contains(words), "{t}");
    };
    let price = |seat: &J, p: i64| {
        let input = json!({"id": seat["id"], "own_price": p});
        ok(&app, &manager(), "equipment_software_seat.update", input);
    };
    check(0, "");
    price(&ann, 15_000);
    check(5_000, "exceed the total");
    price(&bo, 5_000);
    check(0, "");
    price(&bo, 2_000);
    check(-3_000, "below the total");
    // An ended seat no longer counts.
    for seat in [&ann, &bo] {
        let input = json!({"id": seat["id"]});
        ok(&app, &manager(), "equipment_software_seat.end", input);
    }
    check(0, "");
}

#[test]
fn rounding_and_a_cancelled_tool_give_no_warning() {
    let app = app();
    for (price, seats, billing) in [
        (100_000, 3, "monthly"),
        (100_000, 7, "yearly"),
        (1, 999, "monthly"),
        (0, 5, "monthly"),
    ] {
        let t = tool(&app, price, seats, billing);
        give(&app, &t, &person(&app, "Ann")).unwrap();
        assert_eq!(see(&app, &t)["price_difference"], 0, "{price} {seats}");
    }
    // 333.34 + 333.33 + 333.33: exact, although a third is rounded.
    let t = tool(&app, 100_000, 3, "monthly");
    for own in [33_334, 33_333, 33_333] {
        let seat = give(&app, &t, &person(&app, &format!("P{own}"))).unwrap();
        let input = json!({"id": seat["id"], "own_price": own});
        ok(&app, &manager(), "equipment_software_seat.update", input);
    }
    assert_eq!(see(&app, &t)["price_difference"], 0);
    let empty = tool(&app, 100_000, 3, "monthly");
    ok(
        &app,
        &manager(),
        "equipment_software_tool.cancel",
        json!({"id": empty}),
    );
    assert_eq!(see(&app, &empty)["price_difference"], 0);
}

#[test]
fn no_more_seats_are_given_out_than_paid_for() {
    let app = app();
    let chat = tool(&app, 100_000, 2, "monthly");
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
    let chat = tool(&app, 100_000, 2, "monthly");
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
    let chat = tool(&app, 100_000, 10, "monthly");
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
    let chat = tool(&app, 100_000, 10, "monthly");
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
        json!({"id": seat["id"], "own_price": 5}),
        json!({"id": seat["id"], "state": "active"}),
        json!({"id": seat["id"], "employee_id": person(&app, "Bo")}),
    ] {
        refused(&app, &manager(), "equipment_software_seat.update", change);
    }
}

#[test]
fn a_seat_is_given_by_the_tool_and_keeps_its_person_and_day() {
    let app = app();
    let chat = tool(&app, 100_000, 10, "monthly");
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
fn an_agent_gives_a_seat_at_the_real_price() {
    let app = app();
    let chat = tool(&app, 100_000, 10, "monthly");
    let groups = [USER_GROUP, MANAGER_GROUP];
    ok(
        &app,
        &Principal::agent("bot", &groups, &groups),
        "equipment_software_tool.give_seat",
        json!({"id": chat, "employee_id": person(&app, "Ann")}),
    );
    let t = see(&app, &chat);
    assert_eq!(
        (&t["used_seats"], &t["used_cost"]),
        (&json!(1), &json!(10_000))
    );
}

#[test]
fn a_person_who_left_gets_no_seat_and_the_open_one_can_be_ended() {
    let app = app();
    let chat = tool(&app, 100_000, 10, "monthly");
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
    let chat = tool(&app, 100_000, 10, "monthly");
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
    let t = see(&app, &chat);
    assert_eq!(
        (&t["monthly_cost"], &t["unused_cost"]),
        (&json!(0), &json!(0))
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
fn a_tool_needs_a_subscription_category_a_price_and_a_seat() {
    let app = app();
    let cat = software(&app);
    let laptops = ok(
        &app,
        &manager(),
        "equipment_category.create",
        json!({"name": "Laptop", "kind": "device", "asset_threshold": 1}),
    )["id"]
        .clone();
    let good = json!({"name": "Chat", "category_id": cat, "total_price": 100, "seats": 1});
    for (field, bad) in [
        ("name", J::Null),
        ("category_id", laptops),
        ("total_price", J::Null),
        ("total_price", json!(-1)),
        ("seats", json!(0)),
        ("seats", J::Null),
        ("billing", json!("weekly")),
        ("currency", json!("XQZ")),
        ("currency", json!("")),
    ] {
        let mut input = good.clone();
        input[field] = bad;
        refused(&app, &manager(), "equipment_software_tool.create", input);
    }
    ok(&app, &manager(), "equipment_software_tool.create", good);
}

#[test]
fn a_user_sees_who_has_a_seat_but_no_price() {
    let app = app();
    let chat = tool(&app, 100_000, 10, "monthly");
    let seat = give(&app, &chat, &person(&app, "Ann")).unwrap();
    let t = get(&app, &user(), "equipment_software_tool", &chat);
    assert_eq!(t["used_seats"], 1);
    for f in [
        "total_price",
        "currency",
        "seats",
        "free_seats",
        "seat_price",
        "used_cost",
        "unused_cost",
        "monthly_cost",
        "price_difference",
        "price_warning",
    ] {
        assert_eq!(t[f], J::Null, "a user sees {f}: {t}");
    }
    let s = get(&app, &user(), "equipment_software_seat", &seat["id"]);
    assert_eq!(s["employee_id"], seat["employee_id"]);
    assert_eq!(s["price_source"], J::Null, "{s}");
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
    let chat = tool(&app, 100_000, 10, "monthly");
    for n in 0..3 {
        give(&app, &chat, &person(&app, &format!("P{n}"))).unwrap();
    }
    ok(
        &app,
        &manager(),
        "equipment_software_tool.update",
        json!({"id": chat, "seats": 2}),
    );
    let t = see(&app, &chat);
    assert_eq!(
        (&t["free_seats"], &t["unused_cost"]),
        (&json!(-1), &json!(0))
    );
    // Three seats at 500.00 for a total of 1,000.00.
    assert_eq!(t["price_difference"], 50_000);
    give(&app, &chat, &person(&app, "Late")).expect_err("a seat beyond the paid ones");
}
