//! Approved time is billed once, and only while its invoice stands.

use super::support::{Shop, admin};
use obop_commands::Principal;
use serde_json::{Value as J, json};

struct Time {
    shop: Shop,
    project: String,
    task: String,
}

/// The projects and timesheets packages, a project `WEB` of Acme AB at 900.00 an hour and a task.
fn time() -> Time {
    let shop = Shop::bare();
    shop.install("projects");
    shop.install("timesheets");
    shop.create("party", json!({"name": "Acme AB"}));
    let customer = shop.party();
    let project = shop.create(
        "projects_project",
        json!({"name": "Website", "code": "WEB", "customer_id": customer, "hourly_rate": 90_000}),
    );
    let task = shop.create(
        "projects_task",
        json!({"title": "Design", "project_id": project}),
    );
    Time {
        shop,
        project,
        task,
    }
}

impl Time {
    /// An approved, billable entry of `minutes`.
    fn entry(&self, minutes: i64) -> String {
        let id = self.shop.create(
            "timesheets_entry",
            json!({"task_id": self.task, "worker": "ann", "worked_on": "2026-09-07",
                   "minutes": minutes, "billable": true, "state": "draft"}),
        );
        self.shop.ok("timesheets_entry.submit", json!({"id": id}));
        self.shop.ok("timesheets_entry.approve", json!({"id": id}));
        id
    }

    fn input(&self) -> J {
        json!({"project": "WEB", "from": "2026-09-01", "to": "2026-09-30"})
    }

    fn bill(&self) -> J {
        self.shop.ok("time_billing.create_invoice", self.input())
    }

    fn billed_on(&self, entry: &str) -> String {
        let r = self.shop.ok("time_billing.get", json!({"entry": entry}));
        match r["billed"].as_bool().unwrap() {
            true => r["invoice_id"].as_str().unwrap().to_string(),
            false => String::new(),
        }
    }
}

#[test]
fn billing_checks_the_project_the_time_entry_and_the_invoice_independently() {
    let t = time();
    let entry = t.entry(90);
    let groups = [
        "invoicing.user",
        "timesheets.user",
        "timesheets.manager",
        "projects.user",
    ];
    let clerk = Principal::user("clerk", &groups);
    let mut preview = t.input();
    preview["dry_run"] = json!(true);
    assert!(
        t.shop
            .call_as(&clerk, "time_billing.create_invoice", preview.clone())
            .is_err()
    );
    t.shop.ok(
        "projects_project.update",
        json!({"id":t.project,"members":"clerk"}),
    );
    assert_eq!(
        t.shop
            .call_as(&clerk, "time_billing.create_invoice", preview.clone())
            .unwrap()["minutes"],
        90
    );
    let scoped = Principal::agent(
        "clerk",
        &groups,
        &["invoicing.user", "timesheets.manager", "projects.user"],
    );
    assert!(
        t.shop
            .call_as(&scoped, "time_billing.create_invoice", preview)
            .is_err()
    );
    let invoice = t.bill()["invoice_id"].clone();
    let link = |p: &Principal| {
        t.shop
            .call_as(p, "time_billing.get", json!({"entry":entry}))
    };
    let bob = Principal::user(
        "bob",
        &["timesheets.user", "invoicing.user", "invoicing.manager"],
    );
    assert!(link(&bob).is_err());
    let ann = Principal::user("ann", &["timesheets.user", "invoicing.user"]);
    let answer = link(&ann).unwrap();
    assert_eq!(answer["billed"], true);
    assert_eq!(answer["invoice_id"], "");
    t.shop
        .ok("invoice.update", json!({"id":invoice, "owner":"ann"}));
    assert_eq!(link(&ann).unwrap()["invoice_id"], invoice);
}

#[test]
fn time_on_a_cancelled_or_deleted_draft_invoice_is_billed_again() {
    let t = time();
    let entry = t.entry(90);
    let first = t.bill()["invoice_id"].as_str().unwrap().to_string();
    assert_eq!(t.billed_on(&entry), first);
    t.shop.ok("invoice.cancel", json!({"id": first}));
    assert_eq!(t.billed_on(&entry), "");
    let again = t.bill();
    assert_eq!(again["net"], 135_000);
    let second = again["invoice_id"].as_str().unwrap().to_string();
    assert_eq!(t.billed_on(&entry), second);
    // The same once the draft is deleted.
    for (line, f) in t.shop.rows("invoice_line") {
        if f.get("invoice_id") == Some(&json!(second)) {
            t.shop.ok("invoice_line.delete", json!({"id": line}));
        }
    }
    t.shop.ok("invoice.delete", json!({"id": second}));
    assert_eq!(t.billed_on(&entry), "");
    assert_eq!(t.bill()["net"], 135_000);
}

/// Approved time that is not marked billable is left out, and the bill says so (M141).
#[test]
fn approved_time_that_is_not_billable_is_named() {
    let t = time();
    let unmarked = t.shop.create(
        "timesheets_entry",
        json!({"task_id": t.task, "worker": "ann", "worked_on": "2026-09-08",
               "minutes": 90, "billable": false, "state": "draft"}),
    );
    t.shop
        .ok("timesheets_entry.submit", json!({"id": unmarked}));
    t.shop
        .ok("timesheets_entry.approve", json!({"id": unmarked}));
    let note = "approved time entries not marked billable, left out: 1 (1.50 h)";
    // With nothing to bill, the refusal says why.
    let m = t.shop.refusal("time_billing.create_invoice", t.input());
    assert!(m.starts_with("no approved, billable, unbilled"), "{m}");
    assert!(m.contains(note), "{m}");
    t.entry(480);
    let mut input = t.input();
    input["dry_run"] = json!(true);
    let r = t.shop.ok("time_billing.create_invoice", input);
    assert_eq!(r["net"], 720_000, "{r}");
    let notes = r["notes"].to_string();
    assert!(notes.contains(note), "{notes}");
    // The notes are shown in the Bill time dialog, so they name no command.
    assert!(!notes.contains("invoice.post"), "{notes}");
}

#[test]
fn an_entry_of_zero_minutes_does_not_hold_up_the_rest() {
    let t = time();
    t.entry(480);
    let empty = t.entry(0);
    for per in ["entry", "task", "hours"] {
        let mut input = t.input();
        input["per"] = json!(per);
        input["dry_run"] = json!(true);
        let r = t.shop.ok("time_billing.create_invoice", input);
        assert_eq!(r["net"], 720_000, "{per}: {r}");
        assert!(
            r["notes"].to_string().contains("0 minutes left out: 1"),
            "{r}"
        );
    }
    t.bill();
    assert_eq!(t.billed_on(&empty), "");
    let m = t.shop.refusal("time_billing.create_invoice", t.input());
    assert!(m.starts_with("no approved, billable, unbilled"), "{m}");
}

#[test]
fn a_rate_or_an_input_that_cannot_be_read_is_refused() {
    let t = time();
    t.entry(60);
    for rate in [
        json!("95,50"),
        json!("95.50"),
        json!(9550.5),
        json!("9 550"),
        json!(true),
        json!("abc"),
        json!([]),
        json!({}),
    ] {
        let mut input = t.input();
        input["hourly_rate_minor"] = rate.clone();
        let m = t.shop.refusal("time_billing.create_invoice", input);
        assert!(
            m.contains("hourly_rate_minor must be a whole number"),
            "{rate}: {m}"
        );
    }
    for (key, value) in [("hourly_rate", json!(12_000)), ("rate", json!(12_000))] {
        let mut input = t.input();
        input[key] = value;
        let m = t.shop.refusal("time_billing.create_invoice", input);
        assert!(m.contains("unknown input"), "{key}: {m}");
    }
    let mut input = t.input();
    input["customer"] = json!(12);
    let m = t.shop.refusal("time_billing.create_invoice", input);
    assert!(m.contains("customer must be text"), "{m}");
    for rate in [json!(null), json!(""), json!(" 9550 "), json!(9550)] {
        let mut input = t.input();
        input["hourly_rate_minor"] = rate.clone();
        input["dry_run"] = json!("true");
        let r = t.shop.ok("time_billing.create_invoice", input);
        let net = match rate.as_str() {
            Some("") => 90_000,
            _ if rate.is_null() => 90_000,
            _ => 9_550,
        };
        assert_eq!(r["net"], net, "{rate}: {r}");
        assert_eq!(r["written"], false, "{r}");
    }
}

#[test]
fn only_a_time_manager_moves_unbilled_time_to_another_project() {
    let t = time();
    t.entry(480);
    let other = t.shop.create(
        "projects_project",
        json!({"name": "Shop", "code": "SHOP", "hourly_rate": 60_000}),
    );
    for id in [&t.project, &other] {
        t.shop.ok(
            "projects_project.update",
            json!({"id": id, "members": "bob"}),
        );
    }
    let bob = Principal::user("bob", &["base.user", "projects.user"]);
    let to_other = json!({"id": t.task, "project_id": other});
    let m = format!(
        "{:?}",
        t.shop
            .call_as(&bob, "projects_task.update", to_other.clone())
            .unwrap_err()
    );
    assert!(
        m.contains("approved time that is not billed") && !m.contains("8.00"),
        "{m}"
    );
    // Other changes, and the same project again, are his as before.
    t.shop
        .call_as(
            &bob,
            "projects_task.update",
            json!({"id": t.task, "title": "Design work", "project_id": t.project}),
        )
        .unwrap();
    // Billed time does not hold the task.
    t.bill();
    t.shop
        .call_as(&bob, "projects_task.update", to_other.clone())
        .unwrap();
    // A time manager moves it with its unbilled time.
    t.entry(60);
    t.shop
        .call_as(
            &admin(),
            "projects_task.update",
            json!({"id": t.task, "project_id": t.project}),
        )
        .unwrap();
}

#[test]
fn billing_is_not_counted_as_a_bulk_import_and_says_what_helps() {
    let t = time();
    let open = t.shop.create(
        "timesheets_entry",
        json!({"task_id": t.task, "worker": "ann", "worked_on": "2026-09-30",
               "minutes": 30, "billable": true, "state": "draft"}),
    );
    // Rejecting an entry makes it a billable draft again, so the advice is what does work.
    let m = t.shop.refusal("time_billing.create_invoice", t.input());
    assert!(m.contains("take Billable off it"), "{m}");
    t.shop.ok(
        "timesheets_entry.update",
        json!({"id": open, "billable": false}),
    );
    // The default is twelve bulk imports a minute, and the clock of the tests stands still.
    for day in 1..=13 {
        let date = format!("2026-09-{day:02}");
        let id = t.shop.create(
            "timesheets_entry",
            json!({"task_id": t.task, "worker": "ann", "worked_on": date, "minutes": 60,
                   "billable": true, "state": "draft"}),
        );
        t.shop.ok("timesheets_entry.submit", json!({"id": id}));
        t.shop.ok("timesheets_entry.approve", json!({"id": id}));
        t.shop.ok(
            "time_billing.create_invoice",
            json!({"project": "WEB", "from": date, "to": date}),
        );
    }
    assert_eq!(t.shop.rows("invoice").len(), 13);
    assert_eq!(t.shop.rows("invoice_line").len(), 13);
    assert!(
        t.shop
            .rows("invoice")
            .iter()
            .all(|(_, i)| i["state"] == "draft")
    );
}
