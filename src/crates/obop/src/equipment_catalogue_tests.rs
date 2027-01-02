//! Equipment as the catalogue ships it: installed by its id, with its labels.
//!
//! - Installing it brings Human Resources along.
//! - Every action it declares runs, in an order a company could take them. The shared walk over the
//!   bundled packages leaves Equipment out, so this test also fails when an action is not run here.

use crate::app::App;
use obop_commands::{ADMIN_GROUP, Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Manifest, Marketplace};
use serde_json::{Value as J, json};
use std::collections::BTreeSet;

/// One person with every right, and the actions run so far.
struct Company {
    app: App,
    ran: BTreeSet<String>,
}

impl Company {
    fn call(&self, cmd: &str, input: J) -> J {
        let admin = Principal::user("ada", &[ADMIN_GROUP]);
        let input = Value::from_json(&input);
        self.app
            .dispatcher
            .call(Surface::Rest, &admin, &mut Vault::new(), cmd, &input)
            .map(|r| r.value.to_json())
            .unwrap_or_else(|e| panic!("{cmd}: {e:?}"))
    }

    fn create(&self, model: &str, input: J) -> J {
        self.call(&format!("{model}.create"), input)["id"].clone()
    }

    fn act(&mut self, cmd: &str, input: J) {
        self.call(cmd, input);
        self.ran.insert(cmd.to_string());
    }

    /// Runs an action on an item and checks where the item is afterwards.
    fn item(&mut self, action: &str, mut input: J, id: &J, state: &str) {
        input["id"] = id.clone();
        self.act(&format!("equipment_item.{action}"), input);
        let now = self.call("equipment_item.get", json!({"id": id}));
        assert_eq!(now["state"], state, "after {action}");
    }
}

#[test]
fn every_action_runs_in_the_package_the_catalogue_installs() {
    let app = App::new();
    let mut c = Company {
        app,
        ran: BTreeSet::new(),
    };
    c.call("marketplace_listing.install", json!({"id": "equipment"}));
    assert!(c.app.dispatcher.has_model("hr_employee"), "hr came along");

    let ann = c.create("hr_employee", json!({"name": "Ann Example"}));
    c.call("hr_employee.activate", json!({"id": ann}));
    let shop = c.create("party", json!({"name": "Example Computers AB"}));
    let laptops = c.create(
        "equipment_category",
        json!({"name": "Laptop", "kind": "device", "asset_threshold": 80_000}),
    );

    // A receipt puts the laptop in stock.
    let receipt = c.create(
        "equipment_purchase",
        json!({"vendor_id": shop, "bought_on": "2026-01-15", "currency": "EUR"}),
    );
    c.create(
        "equipment_purchase_line",
        json!({"purchase_id": receipt, "description": "MacBook Pro 14",
               "category_id": laptops, "unit_price": 219_900}),
    );
    c.act("equipment_purchase.record", json!({"id": receipt}));
    let items = c.call("equipment_item.list", json!({}));
    let mac = items[0]["id"].clone();
    c.item(
        "correct_price",
        json!({"new_price": 199_900, "currency": "EUR", "reason": "Discount on the receipt"}),
        &mac,
        "in_stock",
    );

    // Out to Ann and back, through repair, a loss and the end of its life.
    let to_ann = json!({"holder_id": ann});
    let none = || json!({});
    c.item("assign", to_ann.clone(), &mac, "assigned");
    c.item("take_back", none(), &mac, "in_stock");
    c.item("assign", to_ann.clone(), &mac, "assigned");
    c.item("pick_up_for_repair", none(), &mac, "in_repair");
    c.item("return_to_holder", to_ann.clone(), &mac, "assigned");
    let scratched = json!({"return_condition": "worn", "damage": "Scratches on the lid"});
    c.item("take_back_damaged", scratched, &mac, "in_stock");
    c.item("send_to_repair", none(), &mac, "in_repair");
    c.item("back_to_stock", none(), &mac, "in_stock");
    c.item("assign", to_ann, &mac, "assigned");
    c.item("report_lost", none(), &mac, "lost");
    c.item("found", none(), &mac, "in_stock");
    c.item("retire", none(), &mac, "retired");

    // A software tool, a seat in it, and both ended.
    let software = c.create(
        "equipment_category",
        json!({"name": "Software", "kind": "subscription"}),
    );
    let chat = c.create(
        "equipment_software_tool",
        json!({"name": "Example Chat", "category_id": software, "total_price": 10_000,
               "currency": "EUR", "seats": 5}),
    );
    c.act(
        "equipment_software_tool.give_seat",
        json!({"id": chat, "employee_id": ann}),
    );
    c.act(
        "equipment_software_tool.change_price",
        json!({"id": chat, "total_price": 12_000, "billing": "monthly", "seats": 5}),
    );
    let seats = c.call("equipment_software_seat.list", json!({}));
    c.act("equipment_software_seat.end", json!({"id": seats[0]["id"]}));
    c.act("equipment_software_tool.cancel", json!({"id": chat}));
    c.act("equipment_software_tool.reopen", json!({"id": chat}));

    let package = Manifest::parse(&Bundled.fetch("equipment").unwrap()).unwrap();
    let declared: BTreeSet<String> = package
        .model
        .iter()
        .flat_map(|m| m.action.iter().map(|a| format!("{}.{}", m.name, a.name)))
        .collect();
    assert_eq!(
        c.ran, declared,
        "an action was added or renamed: run it here too"
    );
}
