//! Equipment: the report of what the software seats of each person cost per month.
//!
//! - The report of the seats opens on one row per person, one column per tool and the price of the
//!   seat per month. It opens on the seats people have now; ended ones are a click away.
//! - A seat carries its price: the one a manager set for the person, else what the tool asks for a seat.
//! - The price, the seats and the billing of an active tool change with Change price only, which
//!   moves the open seats along. An ended seat keeps what it cost.
//! - A seat given before this version takes the price of its tool when the package is updated.
//! - Prices are for managers: somebody without that group cannot add them up.

use crate::app::App;
use obop_commands::{ADMIN_GROUP, Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Manifest, Marketplace};
use serde_json::{Value as J, json};

const USER_GROUP: &str = "equipment.user";
const MANAGER_GROUP: &str = "equipment.manager";

fn package() -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/equipment.toml");
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn app_with(package: &str) -> App {
    let app = App::new();
    app.installer
        .install(&Bundled.fetch("hr").unwrap(), "marketplace", "test")
        .unwrap_or_else(|e| panic!("hr: {e}"));
    app.installer
        .install(package, "upload", "test")
        .unwrap_or_else(|e| panic!("equipment does not install: {e}"));
    app
}

fn app() -> App {
    app_with(&package())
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

fn person(app: &App, name: &str) -> J {
    let id = ok(app, &admin(), "hr_employee.create", json!({"name": name}))["id"].clone();
    ok(app, &admin(), "hr_employee.activate", json!({"id": id}));
    id
}

/// A tool at `price` for all its `seats`, each time it is billed.
fn tool(app: &App, name: &str, price: i64, seats: i64, billing: &str) -> J {
    let m = manager();
    let found = ok(app, &m, "equipment_category.list", json!({}));
    let known = found["records"].as_array().or(found.as_array()).unwrap();
    let category = match known.first() {
        Some(c) => c["id"].clone(),
        None => {
            let new = json!({"name": "Software", "kind": "subscription"});
            ok(app, &m, "equipment_category.create", new)["id"].clone()
        }
    };
    let new = json!({"name": name, "category_id": category, "total_price": price,
                     "currency": "EUR", "billing": billing, "seats": seats});
    ok(app, &m, "equipment_software_tool.create", new)["id"].clone()
}

/// Give the person a seat; the id of the seat that was made.
fn give(app: &App, tool: &J, who: &J) -> J {
    let input = json!({"id": tool, "employee_id": who});
    ok(app, &manager(), "equipment_software_tool.give_seat", input);
    let open = json!({"filter": [
        {"field": "tool_id", "op": "eq", "value": tool},
        {"field": "employee_id", "op": "eq", "value": who},
        {"field": "state", "op": "eq", "value": "active"},
    ]});
    let out = ok(app, &manager(), "equipment_software_seat.search", open);
    assert_eq!(out["total"], 1, "{out}");
    out["rows"][0]["id"].clone()
}

fn price_of(app: &App, seat: &J) -> J {
    let input = json!({"id": seat});
    ok(app, &manager(), "equipment_software_seat.get", input)["price"].clone()
}

fn change_price(app: &App, tool: &J, price: i64, seats: i64, billing: &str) -> Result<J, String> {
    let input = json!({"id": tool, "total_price": price, "seats": seats, "billing": billing});
    run(
        app,
        &manager(),
        "equipment_software_tool.change_price",
        input,
    )
}

/// The report as the back office asks for it, with the filter it opens on.
fn report(app: &App, p: &Principal, active_only: bool) -> Result<J, String> {
    let active = json!({"field": "state", "op": "eq", "value": "active"});
    let filter = if active_only { vec![active] } else { vec![] };
    let ask = json!({"filter": filter, "aggregate": {
        "group_by": ["employee_id", "tool_id"],
        "measures": [{"op": "sum", "field": "price"}],
    }});
    run(app, p, "equipment_software_seat.search", ask)
}

/// `person`, `tool` and the sum of every cell a manager sees.
fn cells(app: &App, active_only: bool) -> Vec<(J, J, J)> {
    let out = report(app, &manager(), active_only).unwrap_or_else(|e| panic!("{e}"));
    let groups = out["groups"].as_array().unwrap_or_else(|| panic!("{out}"));
    let cell = |g: &J| {
        let key = &g["key"];
        let sum = g["measures"]["sum:price"].clone();
        (key["employee_id"].clone(), key["tool_id"].clone(), sum)
    };
    groups.iter().map(cell).collect()
}

fn same(mut got: Vec<(J, J, J)>, mut want: Vec<(J, J, J)>) {
    got.sort_by_key(|c| format!("{c:?}"));
    want.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(got, want);
}

#[test]
fn the_report_opens_on_people_by_tool_with_the_price_of_the_seats_they_have() {
    let m = Manifest::parse(&package()).unwrap().to_module().unwrap();
    let seat = m
        .models
        .into_iter()
        .find(|m| m.name == "equipment_software_seat");
    let seat = seat.unwrap();
    let ui = seat.ui().expect("display hints");
    let r = ui.report.as_ref().expect("a report");
    assert_eq!(r.rows.as_deref(), Some("employee_id"));
    assert_eq!(r.cols.as_deref(), Some("tool_id"));
    assert_eq!(r.measure.as_deref(), Some("price"));
    // Ended seats would make the total more than is paid for people now.
    assert_eq!(ui.default_filter.as_deref(), Some("Active"));
    // Left alone, the back office shows the average of a price, which is no cost per person.
    let price = seat.fields.iter().find(|f| f.name == "price").unwrap();
    let hints = price.hints.as_ref().expect("display hints of the price");
    assert_eq!(hints.ui.aggregate.as_deref(), Some("sum"));
}

#[test]
fn it_adds_up_what_each_persons_seats_cost_per_month() {
    let app = app();
    // 150.00 a month for 10 seats; 480.00 a year for 10 seats; 80.00 a month for 10 seats.
    let design = tool(&app, "Design", 15_000, 10, "monthly");
    let code = tool(&app, "Code", 48_000, 10, "yearly");
    let chat = tool(&app, "Chat", 8_000, 10, "monthly");
    let (ann, bo) = (person(&app, "Ann"), person(&app, "Bo"));
    let seat = give(&app, &design, &ann);
    give(&app, &code, &ann);
    give(&app, &chat, &ann);
    give(&app, &chat, &bo);
    same(
        cells(&app, true),
        vec![
            (ann.clone(), design.clone(), json!(1_500)),
            (ann.clone(), code.clone(), json!(400)),
            (ann.clone(), chat.clone(), json!(800)),
            (bo.clone(), chat.clone(), json!(800)),
        ],
    );
    // A price set for one person counts in place of the price of the tool.
    let own = json!({"id": seat, "own_price": 2_500});
    ok(&app, &manager(), "equipment_software_seat.update", own);
    assert_eq!(price_of(&app, &seat), 2_500);
    // What the seats cost on the tool and in the report is the same money.
    let t = ok(
        &app,
        &manager(),
        "equipment_software_tool.get",
        json!({"id": chat}),
    );
    assert_eq!(t["used_cost"], 1_600);
}

#[test]
fn change_price_moves_the_open_seats_and_an_ended_one_keeps_what_it_cost() {
    let app = app();
    let chat = tool(&app, "Chat", 8_000, 10, "monthly");
    let (ann, bo, cy) = (person(&app, "Ann"), person(&app, "Bo"), person(&app, "Cy"));
    let (a, b, c) = (
        give(&app, &chat, &ann),
        give(&app, &chat, &bo),
        give(&app, &chat, &cy),
    );
    let own = json!({"id": b, "own_price": 500});
    ok(&app, &manager(), "equipment_software_seat.update", own);
    let end = json!({"id": c});
    ok(&app, &manager(), "equipment_software_seat.end", end);

    change_price(&app, &chat, 12_000, 10, "monthly").unwrap();
    assert_eq!(price_of(&app, &a), 1_200);
    assert_eq!(price_of(&app, &b), 500);
    assert_eq!(price_of(&app, &c), 800);
    // Fewer seats for the same money, then billed by the year.
    change_price(&app, &chat, 12_000, 5, "monthly").unwrap();
    assert_eq!(price_of(&app, &a), 2_400);
    change_price(&app, &chat, 12_000, 5, "yearly").unwrap();
    assert_eq!(price_of(&app, &a), 200);
    // Emptied, the own price gives way to the price of the tool as it is now.
    let follow = json!({"id": b, "own_price": null});
    ok(&app, &manager(), "equipment_software_seat.update", follow);
    assert_eq!(price_of(&app, &b), 200);
    // A seat given afterwards starts at the new price.
    let d = give(&app, &chat, &cy);
    assert_eq!(price_of(&app, &d), 200);

    // The report opens on the open seats; without the filter the ended one is there too.
    same(
        cells(&app, true),
        vec![
            (ann.clone(), chat.clone(), json!(200)),
            (bo.clone(), chat.clone(), json!(200)),
            (cy.clone(), chat.clone(), json!(200)),
        ],
    );
    same(
        cells(&app, false),
        vec![
            (ann, chat.clone(), json!(200)),
            (bo, chat.clone(), json!(200)),
            (cy, chat, json!(1_000)),
        ],
    );
}

#[test]
fn while_people_have_a_seat_the_form_changes_the_price_with_change_price_only() {
    let m = Manifest::parse(&package()).unwrap().to_module().unwrap();
    let tool = m
        .models
        .into_iter()
        .find(|m| m.name == "equipment_software_tool");
    let tool = tool.unwrap();
    for name in ["total_price", "billing", "seats"] {
        let f = tool.fields.iter().find(|f| f.name == name).unwrap();
        let ui = &f.hints.as_ref().expect("display hints").ui;
        assert_eq!(
            ui.readonly_when.as_deref(),
            Some("used_seats > 0"),
            "{name}"
        );
    }
}

#[test]
fn a_price_changed_past_change_price_shows_until_the_seats_follow() {
    let app = app();
    let chat = tool(&app, "Chat", 8_000, 10, "monthly");
    let seat = give(&app, &chat, &person(&app, "Ann"));
    let warning = || {
        let input = json!({"id": chat});
        let t = ok(&app, &manager(), "equipment_software_tool.get", input);
        t["seat_warning"].as_str().unwrap_or("").to_string()
    };
    assert_eq!(warning(), "");
    // An import or an agent writes the tool itself: the seats stay where they were, and the tool says so.
    for change in [
        json!({"total_price": 9_000}),
        json!({"seats": 20}),
        json!({"billing": "yearly"}),
    ] {
        let mut input = change.clone();
        input["id"] = chat.clone();
        ok(&app, &manager(), "equipment_software_tool.update", input);
        assert!(warning().contains("Change price"), "{change}");
        assert_eq!(price_of(&app, &seat), 800, "{change}");
        change_price(&app, &chat, 8_000, 10, "monthly").unwrap();
        assert_eq!(warning(), "", "{change}");
    }
    // Change price with what the tool says now moves the seats to it.
    let input = json!({"id": chat, "total_price": 9_000});
    ok(&app, &manager(), "equipment_software_tool.update", input);
    change_price(&app, &chat, 9_000, 10, "monthly").unwrap();
    assert_eq!(
        (price_of(&app, &seat), warning()),
        (json!(900), String::new())
    );
    // An ended seat is not behind: it keeps what it cost.
    let end = json!({"id": seat});
    ok(&app, &manager(), "equipment_software_seat.end", end);
    let input = json!({"id": chat, "total_price": 5_000});
    ok(&app, &manager(), "equipment_software_tool.update", input);
    assert_eq!(
        (price_of(&app, &seat), warning()),
        (json!(900), String::new())
    );

    // A price is a price: not below zero, and at least one seat.
    change_price(&app, &chat, -1, 10, "monthly").expect_err("a price below zero");
    change_price(&app, &chat, 8_000, 0, "monthly").expect_err("no seats");
    // Somebody without the manager group changes no price.
    let input = json!({"id": chat, "total_price": 1, "seats": 10, "billing": "monthly"});
    refused(&app, &user(), "equipment_software_tool.change_price", input);
    // Fewer seats than are used is allowed, as before: the tool then shows too many.
    give(&app, &chat, &person(&app, "Bo"));
    give(&app, &chat, &person(&app, "Cy"));
    change_price(&app, &chat, 8_000, 1, "monthly").unwrap();
}

#[test]
fn a_cancelled_tool_is_not_given_a_new_price() {
    let app = app();
    let chat = tool(&app, "Chat", 8_000, 10, "monthly");
    let id = json!({"id": chat});
    ok(
        &app,
        &manager(),
        "equipment_software_tool.cancel",
        id.clone(),
    );
    let e = change_price(&app, &chat, 9_000, 10, "monthly").expect_err("a cancelled tool");
    assert!(e.contains("reopen"), "{e}");
    ok(&app, &manager(), "equipment_software_tool.reopen", id);
    change_price(&app, &chat, 9_000, 10, "monthly").unwrap();
    let seat = give(&app, &chat, &person(&app, "Ann"));
    assert_eq!(price_of(&app, &seat), 900);
}

#[test]
fn an_agent_changes_a_price_or_leaves_it_to_a_person() {
    let app = app();
    let chat = tool(&app, "Chat", 8_000, 10, "monthly");
    let seat = give(&app, &chat, &person(&app, "Ann"));
    let groups = [USER_GROUP, MANAGER_GROUP];
    let bot = Principal::agent("bot", &groups, &groups);
    let input = json!({"id": chat, "total_price": 12_000, "seats": 10, "billing": "monthly"});
    let out = run(&app, &bot, "equipment_software_tool.change_price", input);
    // Either it went through with the seats, or nothing changed: never a tool ahead of its seats.
    let t = ok(
        &app,
        &manager(),
        "equipment_software_tool.get",
        json!({"id": chat}),
    );
    assert_eq!(t["seat_warning"], "", "{out:?}");
    assert_eq!(price_of(&app, &seat), t["seat_price"], "{out:?}");
}

#[test]
fn somebody_without_prices_cannot_add_them_up() {
    let app = app();
    let chat = tool(&app, "Chat", 8_000, 10, "monthly");
    give(&app, &chat, &person(&app, "Ann"));
    let e = report(&app, &user(), true).expect_err("a user without the manager group added up");
    assert!(!e.contains("800") && !e.contains("Unknown"), "{e}");
    // They still see how many seats each person has.
    let count = json!({"aggregate": {"group_by": ["employee_id"], "measures": [{"op": "count"}]}});
    let out = ok(&app, &user(), "equipment_software_seat.search", count);
    assert_eq!(out["groups"][0]["count"], 1, "{out}");
    let seen = ok(&app, &user(), "equipment_software_seat.list", json!({}));
    assert!(!seen.to_string().contains("\"price\":800"), "{seen}");
}

/// The package as it was before seats carried a price: Give a seat wrote the tool and the person only.
fn before() -> String {
    let now = package();
    let line = now
        .lines()
        .find(|l| l.contains("map = {") && l.contains("tool_total"))
        .expect("the line of Give a seat that writes the price");
    let old = r#"    map = { tool_id = "$self.id", employee_id = "$self.employee_id" }"#;
    let version = now.lines().find(|l| l.starts_with("version = ")).unwrap();
    now.replacen(line, old, 1)
        .replacen(version, r#"version = "0.2.2""#, 1)
}

#[test]
fn a_seat_given_before_takes_the_price_of_its_tool_at_the_update() {
    let app = app_with(&before());
    let chat = tool(&app, "Chat", 8_000, 10, "monthly");
    let code = tool(&app, "Code", 48_000, 10, "yearly");
    let (ann, bo) = (person(&app, "Ann"), person(&app, "Bo"));
    let (a, b, c) = (
        give(&app, &chat, &ann),
        give(&app, &chat, &bo),
        give(&app, &code, &ann),
    );
    let own = json!({"id": b, "own_price": 500});
    ok(&app, &manager(), "equipment_software_seat.update", own);
    assert_eq!(price_of(&app, &a), 0);

    app.installer
        .install(&package(), "upload", "test")
        .unwrap_or_else(|e| panic!("the update: {e}"));
    assert_eq!(price_of(&app, &a), 800);
    assert_eq!(price_of(&app, &b), 500);
    assert_eq!(price_of(&app, &c), 400);
    // They follow a new price like a seat given today.
    change_price(&app, &chat, 12_000, 10, "monthly").unwrap();
    assert_eq!(price_of(&app, &a), 1_200);
    assert_eq!(price_of(&app, &b), 500);
}
