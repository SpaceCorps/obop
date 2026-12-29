//! Equipment: the report of what the devices of each person cost.
//!
//! - The report of the items opens on one row per person, one column per category and the price.
//! - A device nobody has is counted in a row of its own; the filter "With a person" leaves it out. A
//!   lost device stays with the person who lost it.
//! - A device without a price adds nothing, so the filter "No price" lists the ones to complete.
//! - Items in different currencies are never added together: the report keeps one sum per currency.
//! - Prices are for managers: somebody without that group cannot add them up.

use crate::app::App;
use obop_commands::{ADMIN_GROUP, Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Manifest, Marketplace};
use obop_registry::Filter;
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

fn package() -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/equipment.toml");
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn category(app: &App, name: &str) -> J {
    ok(
        app,
        &manager(),
        "equipment_category.create",
        json!({"name": name, "kind": "device", "asset_threshold": 100_000}),
    )["id"]
        .clone()
}

fn person(app: &App, name: &str) -> J {
    let id = ok(app, &admin(), "hr_employee.create", json!({"name": name}))["id"].clone();
    ok(app, &admin(), "hr_employee.activate", json!({"id": id}));
    id
}

/// An item with a price, handed to `holder` when there is one.
fn item(app: &App, category: &J, price: i64, currency: &str, holder: Option<&J>) -> J {
    let m = manager();
    let new = json!({"name": "Device", "category_id": category});
    let id = ok(app, &m, "equipment_item.create", new)["id"].clone();
    ok(
        app,
        &m,
        "equipment_item.correct_price",
        json!({"id": id, "new_price": price, "currency": currency, "reason": "Test"}),
    );
    if let Some(h) = holder {
        ok(
            app,
            &m,
            "equipment_item.assign",
            json!({"id": id, "holder_id": h, "hour": "12:00"}),
        );
    }
    id
}

/// The report as the back office asks for it: one question per currency, and more conditions on top.
fn report(app: &App, p: &Principal, currency: &str, conditions: &[J]) -> Result<J, String> {
    let mut filter = vec![json!({"field": "currency", "op": "eq", "value": currency})];
    filter.extend_from_slice(conditions);
    let ask = json!({"filter": filter, "aggregate": {
        "group_by": ["holder_id", "category_id"],
        "measures": [{"op": "sum", "field": "price"}],
    }});
    run(app, p, "equipment_item.search", ask)
}

/// `holder`, `category` and the sum of every cell a manager sees.
fn cells(app: &App, currency: &str, conditions: &[J]) -> Vec<(J, J, J)> {
    let out = report(app, &manager(), currency, conditions).unwrap_or_else(|e| panic!("{e}"));
    let groups = out["groups"].as_array().unwrap_or_else(|| panic!("{out}"));
    let cell = |g: &J| {
        let key = &g["key"];
        let sum = g["measures"]["sum:price"].clone();
        (key["holder_id"].clone(), key["category_id"].clone(), sum)
    };
    groups.iter().map(cell).collect()
}

fn same(mut got: Vec<(J, J, J)>, mut want: Vec<(J, J, J)>) {
    got.sort_by_key(|c| format!("{c:?}"));
    want.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(got, want);
}

fn items() -> obop_registry::ModelDef {
    let m = Manifest::parse(&package()).unwrap().to_module().unwrap();
    let item = m.models.into_iter().find(|m| m.name == "equipment_item");
    item.unwrap()
}

#[test]
fn the_report_opens_on_people_by_category_with_the_price() {
    let item = items();
    let r = item.ui().and_then(|u| u.report.as_ref()).expect("a report");
    assert_eq!(r.rows.as_deref(), Some("holder_id"));
    assert_eq!(r.cols.as_deref(), Some("category_id"));
    assert_eq!(r.measure.as_deref(), Some("price"));
    // Left alone, the back office shows the average of a price, which is no cost per person.
    let price = item.fields.iter().find(|f| f.name == "price").unwrap();
    let hints = price.hints.as_ref().expect("display hints of the price");
    assert_eq!(hints.ui.aggregate.as_deref(), Some("sum"));
}

#[test]
fn it_adds_up_each_persons_devices_per_category_and_currency() {
    let app = app();
    let (laptops, phones) = (category(&app, "Laptops"), category(&app, "Phones"));
    let (ann, bo) = (person(&app, "Ann"), person(&app, "Bo"));
    item(&app, &laptops, 150_000, "EUR", Some(&ann));
    item(&app, &laptops, 50_000, "EUR", Some(&ann));
    item(&app, &phones, 80_000, "EUR", Some(&ann));
    item(&app, &laptops, 1_200_000, "SEK", Some(&ann));
    item(&app, &phones, 60_000, "EUR", Some(&bo));
    item(&app, &laptops, 90_000, "EUR", None);
    same(
        cells(&app, "EUR", &[]),
        vec![
            (ann.clone(), laptops.clone(), json!(200_000)),
            (ann.clone(), phones.clone(), json!(80_000)),
            (bo, phones, json!(60_000)),
            // A device nobody has is a row of its own: the total is what all devices cost.
            (J::Null, laptops.clone(), json!(90_000)),
        ],
    );
    same(
        cells(&app, "SEK", &[]),
        vec![(ann, laptops, json!(1_200_000))],
    );
}

#[test]
fn with_a_person_leaves_what_people_have_and_what_they_lost() {
    let filters = &items().ui().expect("display hints").filters.clone();
    let f = filters.iter().find(|f| f.label == "With a person");
    let want = Filter::parse("holder_id != null").unwrap();
    assert_eq!(f.expect("the filter").filter, want);

    let app = app();
    let laptops = category(&app, "Laptops");
    let (ann, bo) = (person(&app, "Ann"), person(&app, "Bo"));
    item(&app, &laptops, 150_000, "EUR", Some(&ann));
    let lost = item(&app, &laptops, 70_000, "EUR", Some(&bo));
    let back = item(&app, &laptops, 40_000, "EUR", Some(&bo));
    let m = manager();
    let retired = item(&app, &laptops, 90_000, "EUR", None);
    ok(
        &app,
        &admin(),
        "equipment_item.report_lost",
        json!({"id": lost}),
    );
    ok(
        &app,
        &admin(),
        "equipment_item.retire",
        json!({"id": retired}),
    );
    ok(
        &app,
        &m,
        "equipment_item.take_back",
        json!({"id": back, "hour": "13:00"}),
    );
    // Written as the back office sends `holder_id != null`.
    let held = json!({"field": "holder_id", "op": "is_null", "value": false});
    same(
        cells(&app, "EUR", &[held]),
        vec![
            (ann, laptops.clone(), json!(150_000)),
            (bo, laptops, json!(70_000)),
        ],
    );
}

#[test]
fn no_price_lists_the_devices_that_still_need_one() {
    let filters = &items().ui().expect("display hints").filters.clone();
    let f = filters.iter().find(|f| f.label == "No price");
    let want = Filter::parse("price = null").unwrap();
    assert_eq!(f.expect("the filter").filter, want);

    let app = app();
    let laptops = category(&app, "Laptops");
    item(&app, &laptops, 150_000, "EUR", None);
    // A device that was free has a price: 0.
    item(&app, &laptops, 0, "EUR", None);
    let new = json!({"name": "Old laptop", "category_id": laptops});
    let id = ok(&app, &manager(), "equipment_item.create", new)["id"].clone();
    let ask = json!({"filter": [{"field": "price", "op": "is_null", "value": true}]});
    let out = ok(&app, &manager(), "equipment_item.search", ask.clone());
    assert_eq!(out["total"], 1, "{out}");
    assert_eq!(out["rows"][0]["id"], id, "{out}");
    // Whether a device has a price is for managers too.
    run(&app, &user(), "equipment_item.search", ask).expect_err("a user asked about prices");
}

#[test]
fn somebody_without_prices_cannot_add_them_up() {
    let app = app();
    let ann = person(&app, "Ann");
    item(&app, &category(&app, "Laptops"), 150_000, "EUR", Some(&ann));
    let e = report(&app, &user(), "EUR", &[])
        .expect_err("a user without the manager group added prices up");
    assert!(!e.contains("150000") && !e.contains("Unknown"), "{e}");
    // They still see how many devices each person has.
    let count = json!({"aggregate": {"group_by": ["holder_id"], "measures": [{"op": "count"}]}});
    let out = ok(&app, &user(), "equipment_item.search", count);
    assert_eq!(out["groups"][0]["count"], 1, "{out}");
}
