//! NEW-EXP (owner ruling 2026-11-17): the person who made an expense claim may not approve it
//! unless the company setting `expenses.allow_self_approval` is on.

use crate::app::App;
use obop_commands::{ADMIN_GROUP, CallError, Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Marketplace};
use serde_json::{Value as J, json};

fn call(a: &App, p: &Principal, id: &str, input: J) -> Result<J, CallError> {
    a.dispatcher
        .call(
            Surface::Rest,
            p,
            &mut Vault::new(),
            id,
            &Value::from_json(&input),
        )
        .map(|r| r.value.to_json())
}

fn manager(name: &str) -> Principal {
    Principal::user(name, &["expenses.user", "expenses.manager"])
}

fn app() -> App {
    let app = App::new();
    app.installer
        .install(&Bundled.fetch("expenses").unwrap(), "marketplace", "test")
        .unwrap();
    app
}

/// A submitted claim made by `who`.
fn claim(a: &App, who: &str) -> String {
    let p = manager(who);
    let r = call(
        a,
        &p,
        "expenses_expense.create",
        json!({"description": "Train", "amount": 4200, "category": "travel"}),
    )
    .unwrap();
    let id = r["id"].as_str().unwrap().to_string();
    call(a, &p, "expenses_expense.submit", json!({"id": id})).unwrap();
    id
}

fn state(a: &App, id: &str) -> String {
    a.store
        .backend()
        .get("expenses_expense", id)
        .unwrap()
        .unwrap()["state"]
        .as_str()
        .unwrap()
        .to_string()
}

fn refused(r: Result<J, CallError>) -> String {
    match r {
        Err(CallError::Handler(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn the_maker_of_a_claim_cannot_approve_it_by_default() {
    let a = app();
    let id = claim(&a, "alice");
    let e = refused(call(
        &a,
        &manager("alice"),
        "expenses_expense.approve",
        json!({"id": id}),
    ));
    assert!(e.contains("someone else has to approve it"), "{e}");
    assert_eq!(state(&a, &id), "submitted");
    // Through an update of the state (it runs the action) the same.
    let e = refused(call(
        &a,
        &manager("alice"),
        "expenses_expense.update",
        json!({"id": id, "state": "approved"}),
    ));
    assert!(e.contains("someone else has to approve it"), "{e}");
    assert_eq!(state(&a, &id), "submitted");
    // Another manager approves it.
    call(
        &a,
        &manager("bob"),
        "expenses_expense.approve",
        json!({"id": id}),
    )
    .unwrap();
    assert_eq!(state(&a, &id), "approved");
}

#[test]
fn another_spelling_of_the_maker_or_a_changed_employee_does_not_get_round_the_rule() {
    let a = app();
    // The same account written another way, as the sign-in reads it (trimmed, lower case).
    for spelled in ["ROOT", " root", "Root "] {
        let p = manager("root");
        let id = call(
            &a,
            &p,
            "expenses_expense.create",
            json!({"description": "Taxi", "amount": 900, "category": "travel", "employee": spelled}),
        )
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        call(&a, &p, "expenses_expense.submit", json!({"id": id})).unwrap();
        let e = refused(call(&a, &p, "expenses_expense.approve", json!({"id": id})));
        assert!(
            e.contains("someone else has to approve it"),
            "{spelled:?}: {e}"
        );
        assert_eq!(state(&a, &id), "submitted");
    }
    // Once submitted, the claim stays as it was written: another name is refused, and so is the
    // same one in another spelling.
    let id = claim(&a, "root");
    let e = refused(call(
        &a,
        &manager("root"),
        "expenses_expense.update",
        json!({"id": id, "employee": "bob"}),
    ));
    assert!(e.contains("can no longer be changed"), "{e}");
    let e = refused(call(
        &a,
        &manager("root"),
        "expenses_expense.update",
        json!({"id": id, "employee": "Root"}),
    ));
    assert!(e.contains("can no longer be changed"), "{e}");
    let e = refused(call(
        &a,
        &manager("root"),
        "expenses_expense.approve",
        json!({"id": id}),
    ));
    assert!(e.contains("someone else has to approve it"), "{e}");
    assert_eq!(state(&a, &id), "submitted");
    // A draft may still name someone else.
    let p = manager("root");
    let draft = call(
        &a,
        &p,
        "expenses_expense.create",
        json!({"description": "Lunch", "amount": 1200, "category": "meals"}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    call(
        &a,
        &p,
        "expenses_expense.update",
        json!({"id": draft, "employee": "bob"}),
    )
    .unwrap();
}

#[test]
fn an_approved_plan_is_refused_when_the_maker_approves_it() {
    let a = app();
    let id = claim(&a, "alice");
    let agent = Principal::agent(
        "carol/agent",
        &["expenses.user", "expenses.manager"],
        &["expenses.user", "expenses.manager"],
    );
    let Err(CallError::ApprovalRequired { plan_id }) =
        call(&a, &agent, "expenses_expense.approve", json!({"id": id}))
    else {
        panic!("an agent proposes")
    };
    let e = match a
        .dispatcher
        .approve(&manager("alice"), &mut Vault::new(), &plan_id)
    {
        Err(CallError::Handler(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert!(e.contains("someone else has to approve it"), "{e}");
    assert_eq!(state(&a, &id), "submitted");
    // U7: the refusal leaves the plan, and someone else approves it.
    a.dispatcher
        .approve(&manager("bob"), &mut Vault::new(), &plan_id)
        .unwrap();
    assert_eq!(state(&a, &id), "approved");
}

/// U7 meets the approvals inbox (D97): the claimant who presses Approve on an agent's plan of their
/// own claim is refused with the rule's sentence before the plan is spent (`before_approve`), the
/// plan still waits for them and for a colleague, nothing is logged as failed, and the colleague
/// approves it from the inbox.
#[test]
fn u7_the_inbox_refuses_the_claimant_and_keeps_the_plan_for_someone_else() {
    let a = app();
    let id = claim(&a, "alice");
    let agent = Principal::agent(
        "carol/agent",
        &["expenses.user", "expenses.manager"],
        &["expenses.user", "expenses.manager"],
    );
    let Err(CallError::ApprovalRequired { plan_id }) =
        call(&a, &agent, "expenses_expense.approve", json!({"id": id}))
    else {
        panic!("an agent proposes")
    };
    let waiting = |who: &str| -> Vec<J> {
        call(&a, &manager(who), "plan.list", json!({})).unwrap()["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["id"] == plan_id.as_str())
            .cloned()
            .collect()
    };
    // alice may decide it (she holds the group and reads the claim), so it is in her inbox.
    assert_eq!(waiting("alice").len(), 1);
    let e = refused(call(
        &a,
        &manager("alice"),
        "plan.approve",
        json!({"id": plan_id}),
    ));
    assert!(
        e.contains("You made this expense claim, so someone else has to approve it"),
        "{e}"
    );
    assert_eq!(state(&a, &id), "submitted");
    for who in ["alice", "bob"] {
        let rows = waiting(who);
        assert_eq!(rows.len(), 1, "{who}");
        assert_eq!(rows[0]["status"], "waiting", "{who}");
    }
    let kinds: Vec<String> = a
        .store
        .backend()
        .list("security_event")
        .unwrap()
        .into_iter()
        .filter_map(|(_, f)| f["kind"].as_str().map(String::from))
        .collect();
    assert!(!kinds.iter().any(|k| k == "plan_failed"), "{kinds:?}");
    call(&a, &manager("bob"), "plan.approve", json!({"id": plan_id})).unwrap();
    assert_eq!(state(&a, &id), "approved");
    let got = call(&a, &manager("bob"), "plan.get", json!({"id": plan_id})).unwrap();
    assert_eq!(got["status"], "approved", "{got}");
    assert_eq!(got["decided_by"], "bob", "{got}");
}

#[test]
fn the_person_who_submitted_a_claim_for_a_colleague_cannot_approve_it() {
    let a = app();
    // root writes a claim in bob's name and submits it.
    let root = manager("root");
    let id = call(
        &a,
        &root,
        "expenses_expense.create",
        json!({"description": "Hotel", "amount": 9900, "category": "lodging", "employee": "bob"}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    call(&a, &root, "expenses_expense.submit", json!({"id": id})).unwrap();
    let stored = a
        .store
        .backend()
        .get("expenses_expense", &id)
        .unwrap()
        .unwrap();
    assert_eq!(stored["submitted_by"], "root", "{stored:?}");
    let got = call(&a, &root, "expenses_expense.get", json!({"id": id})).unwrap();
    assert_eq!(got["submitted_by"], "root", "{got}");
    // Nobody writes it by hand.
    let e = refused(call(
        &a,
        &root,
        "expenses_expense.update",
        json!({"id": id, "submitted_by": "carol"}),
    ));
    assert!(e.contains("is set by the server"), "{e}");
    for who in ["root", "bob"] {
        let e = refused(call(
            &a,
            &manager(who),
            "expenses_expense.approve",
            json!({"id": id}),
        ));
        assert!(e.contains("someone else has to approve it"), "{who}: {e}");
    }
    assert_eq!(state(&a, &id), "submitted");
    call(
        &a,
        &manager("carol"),
        "expenses_expense.approve",
        json!({"id": id}),
    )
    .unwrap();
    assert_eq!(state(&a, &id), "approved");
}

#[test]
fn a_claim_submitted_through_the_person_s_own_agent_cannot_be_approved_by_that_person() {
    // An agent token of theirs, and the assistant inside obop (D118).
    for name in ["root/agent", "root/assistant"] {
        a_claim_submitted_by_an_agent_of_root(name);
    }
}

/// A change of an agent as it reaches the record: at once, or, for the assistant inside obop at its
/// level (D124), as a plan that the person approves.
fn by_the_agent(a: &App, agent: &Principal, command: &str, input: J) {
    match call(a, agent, command, input) {
        Ok(_) => {}
        Err(CallError::ApprovalRequired { plan_id }) => {
            call(a, &manager("root"), "plan.approve", json!({"id": plan_id})).unwrap();
        }
        Err(e) => panic!("{command}: {e:?}"),
    }
}

fn a_claim_submitted_by_an_agent_of_root(name: &str) {
    let a = app();
    let groups = ["expenses.user", "expenses.manager"];
    let agent = Principal::agent(name, &groups, &groups);
    by_the_agent(
        &a,
        &agent,
        "expenses_expense.create",
        json!({"description": "Hotel", "amount": 9900, "category": "lodging", "employee": "bob"}),
    );
    let id = a.store.backend().list("expenses_expense").unwrap()[0]
        .0
        .clone();
    by_the_agent(&a, &agent, "expenses_expense.submit", json!({"id": id}));
    let stored = a
        .store
        .backend()
        .get("expenses_expense", &id)
        .unwrap()
        .unwrap();
    assert_eq!(stored["submitted_by"], name, "{stored:?}");
    let e = refused(call(
        &a,
        &manager("root"),
        "expenses_expense.approve",
        json!({"id": id}),
    ));
    assert!(e.contains("someone else has to approve it"), "{e}");
    assert_eq!(state(&a, &id), "submitted");
    call(
        &a,
        &manager("carol"),
        "expenses_expense.approve",
        json!({"id": id}),
    )
    .unwrap();
    assert_eq!(state(&a, &id), "approved");
}

#[test]
fn the_company_setting_allows_self_approval_and_only_an_administrator_changes_it() {
    let a = app();
    let id = claim(&a, "alice");
    let get = call(&a, &manager("alice"), "expenses_setting.get", json!({})).unwrap();
    assert_eq!(get["allow_self_approval"], false);
    // A manager may not switch it on for themselves.
    assert!(matches!(
        call(
            &a,
            &manager("alice"),
            "expenses_setting.update",
            json!({"allow_self_approval": true}),
        ),
        Err(CallError::Forbidden(_))
    ));
    let root = Principal::user("root", &[ADMIN_GROUP]);
    let set = call(
        &a,
        &root,
        "expenses_setting.update",
        json!({"allow_self_approval": true}),
    )
    .unwrap();
    assert_eq!(set["allow_self_approval"], true);
    // Stored in the company row, so saving the instance settings whole from an older copy (as
    // the back office does on Customize) does not turn it off again.
    a.installer
        .set_settings(r##"{"theme":{"accent":"#123456"}}"##)
        .unwrap();
    let get = call(&a, &manager("alice"), "expenses_setting.get", json!({})).unwrap();
    assert_eq!(get["allow_self_approval"], true);
    let row = a
        .store
        .backend()
        .get("obop_setting", "company")
        .unwrap()
        .unwrap();
    let stored: J = serde_json::from_str(row["value"].as_str().unwrap()).unwrap();
    assert_eq!(stored["expenses"]["allow_self_approval"], true);
    call(
        &a,
        &manager("alice"),
        "expenses_expense.approve",
        json!({"id": id}),
    )
    .unwrap();
    assert_eq!(state(&a, &id), "approved");
}

#[test]
fn the_refusal_is_worded_in_the_language_of_the_request() {
    let a = app();
    let id = claim(&a, "alice");
    let _s = obop_commands::locale::scope(Some("de"));
    let e = refused(call(
        &a,
        &manager("alice"),
        "expenses_expense.approve",
        json!({"id": id}),
    ));
    assert!(e.contains("jemand anderes"), "{e}");
}

/// Four eyes: what the approver saw is what is approved. A submitted claim is not changed, but for
/// its receipt; to correct it, it is withdrawn to a draft and submitted again.
#[test]
fn a_submitted_claim_is_changed_only_after_it_is_withdrawn() {
    let a = app();
    let id = claim(&a, "ann");
    let ann = Principal::user("ann", &["expenses.user"]);
    let e = refused(call(
        &a,
        &ann,
        "expenses_expense.update",
        json!({"id": id, "amount": 500000}),
    ));
    assert!(
        e.contains("can no longer be changed") && e.contains("amount is fixed"),
        "{e}"
    );
    call(
        &a,
        &ann,
        "expenses_expense.update",
        json!({"id": id, "receipt_note": "In the travel folder"}),
    )
    .unwrap();
    call(&a, &ann, "expenses_expense.withdraw", json!({"id": id})).unwrap();
    assert_eq!(state(&a, &id), "draft");
    call(
        &a,
        &ann,
        "expenses_expense.update",
        json!({"id": id, "amount": 4500}),
    )
    .unwrap();
    call(&a, &ann, "expenses_expense.submit", json!({"id": id})).unwrap();
    call(
        &a,
        &manager("mia"),
        "expenses_expense.approve",
        json!({"id": id}),
    )
    .unwrap();
    assert_eq!(state(&a, &id), "approved");
    let got = call(&a, &ann, "expenses_expense.get", json!({"id": id})).unwrap();
    assert_eq!(got["amount"], 4500, "{got}");
    // An approved claim cannot be withdrawn.
    assert!(call(&a, &ann, "expenses_expense.withdraw", json!({"id": id})).is_err());
    assert_eq!(state(&a, &id), "approved");
}

/// The totals of a list or a report hold only what is owed or invoiced: the claims open without the
/// refused ones and the services without the cancelled ones, through a filter the person can take off.
#[test]
fn claims_and_services_open_without_refused_and_cancelled_ones() {
    let app = app();
    app.installer
        .install(&Bundled.fetch("fleet").unwrap(), "marketplace", "test")
        .unwrap();
    let root = Principal::user("root", &[ADMIN_GROUP]);
    let meta = app.dispatcher.meta(Surface::Rest, &root);
    for (model, label, rows) in [
        ("expenses_expense", "Not refused", "state != refused"),
        (
            "fleet_vehicle_service",
            "Not cancelled",
            "state != cancelled",
        ),
    ] {
        let ui = meta
            .iter()
            .flat_map(|m| &m.models)
            .find(|m| m.name == model)
            .and_then(|m| m.ui.clone())
            .unwrap_or_else(|| panic!("{model} has no ui"));
        assert_eq!(ui.default_filter.as_deref(), Some(label), "{model}");
        let filter = ui.filters.iter().find(|f| f.label == label);
        assert_eq!(
            filter.map(|f| f.filter.source.as_str()),
            Some(rows),
            "{model}: {label}"
        );
    }
}
