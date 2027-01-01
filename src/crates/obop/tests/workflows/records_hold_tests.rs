//! What was read, approved or signed stays what it is, and stock and production books only what
//! can be true (the operations packages), end to end on the bundled manifests.

use crate::app::App;
use obop_commands::{ADMIN_GROUP, CallError, Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Marketplace};
use serde_json::{Value as J, json};

/// 2026-09-14 (UTC), so `today` is 2026-09-14.
const SEPTEMBER_2026: i64 = 1_789_400_000;

fn app_with(ids: &[&str]) -> App {
    let app = App::new();
    app.dispatcher
        .set_clock(std::sync::Arc::new(|| SEPTEMBER_2026));
    for id in ids {
        if app.installer.list().iter().any(|p| p.id == *id) {
            continue;
        }
        app.installer
            .install(&Bundled.fetch(id).unwrap(), "marketplace", "test")
            .unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    app
}

fn user(name: &str, groups: &[&str]) -> Principal {
    Principal::user(name, groups)
}

fn admin() -> Principal {
    user("root", &[ADMIN_GROUP])
}

fn run(app: &App, p: &Principal, cmd: &str, input: J) -> Result<J, String> {
    match app.dispatcher.call(
        Surface::Rest,
        p,
        &mut Vault::new(),
        cmd,
        &Value::from_json(&input),
    ) {
        Ok(r) => Ok(r.value.to_json()),
        Err(CallError::Handler(m)) => Err(m),
        Err(CallError::ApprovalRequired { plan_id }) => Err(format!("approval:{plan_id}")),
        Err(e) => Err(format!("{e:?}")),
    }
}

fn ok(app: &App, p: &Principal, cmd: &str, input: J) -> J {
    run(app, p, cmd, input).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

/// The refusal of `cmd`, which must hold `part`.
fn refused(app: &App, p: &Principal, cmd: &str, input: J, part: &str) -> String {
    match run(app, p, cmd, input) {
        Ok(v) => panic!("{cmd} was accepted: {v}"),
        Err(e) => {
            assert!(e.contains(part), "{cmd}: {e}");
            e
        }
    }
}

fn id(v: &J) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn create(app: &App, p: &Principal, model: &str, input: J) -> String {
    id(&ok(app, p, &format!("{model}.create"), input))
}

fn get(app: &App, p: &Principal, model: &str, rec: &str) -> J {
    ok(app, p, &format!("{model}.get"), json!({ "id": rec }))
}

/// Run an action on a record.
fn act(app: &App, p: &Principal, cmd: &str, rec: &str) -> J {
    ok(app, p, cmd, json!({ "id": rec }))
}

#[test]
fn a_submitted_time_entry_is_fixed_and_an_approved_one_is_reopened_by_a_manager() {
    let app = app_with(&["projects", "timesheets"]);
    let project = create(
        &app,
        &admin(),
        "projects_project",
        json!({"name": "Web","members":"bob,kim"}),
    );
    let task = create(
        &app,
        &admin(),
        "projects_task",
        json!({"title": "Design", "project_id": project}),
    );
    let worker = user("bob", &["timesheets.user", "projects.user"]);
    let manager = user(
        "kim",
        &["timesheets.user", "timesheets.manager", "projects.user"],
    );
    let e = create(
        &app,
        &worker,
        "timesheets_entry",
        json!({"task_id": task, "worked_on": "2026-09-14", "minutes": 120}),
    );
    act(&app, &worker, "timesheets_entry.submit", &e);

    // The manager reads 120 minutes: nothing changes under the reader.
    let longer = json!({"id": e, "minutes": 1200});
    refused(
        &app,
        &worker,
        "timesheets_entry.update",
        longer.clone(),
        "immutable_record",
    );
    refused(
        &app,
        &worker,
        "timesheets_entry.delete",
        json!({"id": e}),
        "immutable_record",
    );

    // The worker takes it back to correct it.
    act(&app, &worker, "timesheets_entry.withdraw", &e);
    assert_eq!(get(&app, &worker, "timesheets_entry", &e)["state"], "draft");
    ok(
        &app,
        &worker,
        "timesheets_entry.update",
        json!({"id": e, "minutes": 480}),
    );
    act(&app, &worker, "timesheets_entry.submit", &e);
    act(&app, &manager, "timesheets_entry.approve", &e);

    // A wrong figure that was approved is corrected after a manager reopens the entry.
    let fix = json!({"id": e, "minutes": 120});
    refused(
        &app,
        &manager,
        "timesheets_entry.update",
        fix.clone(),
        "immutable_record",
    );
    assert!(run(&app, &worker, "timesheets_entry.reopen", json!({"id": e})).is_err());
    let groups = ["timesheets.user", "timesheets.manager", "projects.user"];
    let bot = Principal::agent("kim", &groups, &groups);
    refused(
        &app,
        &bot,
        "timesheets_entry.reopen",
        json!({"id": e}),
        "approval:",
    );
    assert_eq!(
        get(&app, &manager, "timesheets_entry", &e)["state"],
        "approved"
    );
    act(&app, &manager, "timesheets_entry.reopen", &e);
    ok(&app, &manager, "timesheets_entry.update", fix);
    act(&app, &worker, "timesheets_entry.submit", &e);
    act(&app, &manager, "timesheets_entry.approve", &e);
    let r = get(&app, &manager, "timesheets_entry", &e);
    assert_eq!(
        (&r["state"], &r["minutes"]),
        (&json!("approved"), &json!(120))
    );
}

/// A stock location of a plant, for the stock tests.
fn floor(app: &App) -> String {
    let wh = create(
        app,
        &admin(),
        "inventory_warehouse",
        json!({"name": "Plant", "code": "PL1"}),
    );
    create(
        app,
        &admin(),
        "inventory_location",
        json!({"name": "Floor", "warehouse_id": wh, "kind": "internal"}),
    )
}

#[test]
fn finishing_checks_again_what_confirming_checked() {
    let app = app_with(&["inventory", "manufacturing"]);
    let root = admin();
    let floor = floor(&app);
    let chair = create(&app, &root, "product", json!({"name": "Chair"}));
    let leg = create(&app, &root, "product", json!({"name": "Leg"}));
    let bom = create(
        &app,
        &root,
        "manufacturing_bom",
        json!({"product_id": chair, "name": "Four legs", "quantity": 1}),
    );
    let mo = create(
        &app,
        &root,
        "manufacturing_order",
        json!({"bom_id": bom, "quantity": 3, "location_id": floor}),
    );
    let line = json!({"order_id": mo, "component_id": leg, "quantity": 12});
    let first = create(&app, &root, "manufacturing_order_line", line.clone());
    act(&app, &root, "manufacturing_order.confirm", &mo);
    act(&app, &root, "manufacturing_order.start", &mo);

    // What was used stays editable while the order runs; finishing looks at it again.
    let finish = json!({ "id": mo });
    ok(
        &app,
        &root,
        "manufacturing_order_line.delete",
        json!({"id": first}),
    );
    refused(
        &app,
        &root,
        "manufacturing_order.finish",
        finish.clone(),
        "Add the components first",
    );
    create(&app, &root, "manufacturing_order_line", line);
    let update = json!({"id": mo, "location_id": null});
    ok(&app, &root, "manufacturing_order.update", update);
    refused(
        &app,
        &root,
        "manufacturing_order.finish",
        finish.clone(),
        "Choose the production location first",
    );
    assert_eq!(
        get(&app, &root, "manufacturing_order", &mo)["state"],
        "in_progress"
    );
    let update = json!({"id": mo, "location_id": floor});
    ok(&app, &root, "manufacturing_order.update", update);
    act(&app, &root, "manufacturing_order.finish", &mo);
}

#[test]
fn an_order_follows_a_bill_of_materials_of_its_own_product_in_whole_positive_numbers() {
    let app = app_with(&["inventory", "manufacturing"]);
    let root = admin();
    let chair = create(&app, &root, "product", json!({"name": "Chair"}));
    let table = create(&app, &root, "product", json!({"name": "Table"}));
    let bom = |product: &str| {
        create(
            &app,
            &root,
            "manufacturing_bom",
            json!({"product_id": product, "name": "Standard", "quantity": 1}),
        )
    };
    let (of_chair, of_table) = (bom(&chair), bom(&table));
    let mo = create(
        &app,
        &root,
        "manufacturing_order",
        json!({"bom_id": of_chair, "quantity": 5,"owner":"mia"}),
    );

    // Another product's bill would leave an order that makes chairs from a table's parts.
    for change in [
        json!({"id": mo, "bom_id": of_table}),
        json!({"id": mo, "product_id": table}),
    ] {
        refused(
            &app,
            &root,
            "manufacturing_order.update",
            change,
            "ref_not_allowed",
        );
    }
    let both = json!({"id": mo, "bom_id": of_table, "product_id": table});
    ok(&app, &root, "manufacturing_order.update", both);

    for quantity in [0, -5] {
        let order = json!({"bom_id": of_chair, "quantity": quantity});
        assert!(run(&app, &root, "manufacturing_order.create", order).is_err());
        let run_of = json!({"product_id": chair, "name": "None", "quantity": quantity});
        assert!(run(&app, &root, "manufacturing_bom.create", run_of).is_err());
        let line = json!({"bom_id": of_chair, "component_id": table, "quantity": quantity});
        assert!(run(&app, &root, "manufacturing_bom_line.create", line).is_err());
    }

    // Copying the bill's lines names each bill line as the source of its row, so a second click,
    // a second tab or a colleague adds nothing.
    let maker = user("mia", &["manufacturing.user"]);
    let bom_line = create(
        &app,
        &root,
        "manufacturing_bom_line",
        json!({"bom_id": of_table, "component_id": chair, "quantity": 4}),
    );
    let copy = json!({
        "rows": [{"order_id": mo, "component_id": chair, "quantity": 20}],
        "mode": "all_or_nothing",
        "source": {"system": "manufacturing_bom", "table": mo, "ids": [bom_line]},
    });
    let call = "manufacturing_order_line.bulk_create";
    let first = ok(&app, &maker, call, copy.clone());
    let second = ok(&app, &maker, call, copy);
    assert_eq!(
        (&first["created"], &second["created"]),
        (&json!(1), &json!(0))
    );
}

#[test]
fn a_stock_move_is_validated_only_with_a_place_and_no_negative_quantity() {
    let app = app_with(&["inventory"]);
    let root = admin();
    let floor = floor(&app);
    let leg = create(&app, &root, "product", json!({"name": "Leg"}));
    let nowhere = create(
        &app,
        &root,
        "inventory_move",
        json!({"product_id": leg, "quantity": 10}),
    );
    let backwards = create(
        &app,
        &root,
        "inventory_move",
        json!({"product_id": leg, "from_location_id": floor, "quantity": -5}),
    );
    for (rec, why) in [
        (&nowhere, "Choose where the goods come from"),
        (&backwards, "cannot be below zero"),
    ] {
        let input = json!({ "id": rec });
        refused(&app, &root, "inventory_move.validate", input, why);
        assert_eq!(get(&app, &root, "inventory_move", rec)["state"], "draft");
    }
    let stock = ok(&app, &root, "inventory_item.list", json!({}));
    assert_eq!(stock.as_array().map(Vec::len), Some(0), "{stock}");

    // A purchase line of which nothing arrived still makes a move of nothing.
    let none = create(
        &app,
        &root,
        "inventory_move",
        json!({"product_id": leg, "to_location_id": floor, "quantity": 0}),
    );
    act(&app, &root, "inventory_move.validate", &none);
}

#[test]
fn the_customer_signs_a_job_and_what_was_signed_for_stays() {
    let app = app_with(&["hr", "field_service"]);
    let root = admin();
    let customer = create(&app, &root, "party", json!({"name": "Acme"}));
    let valve = create(&app, &root, "product", json!({"name": "Valve"}));
    let job = create(
        &app,
        &root,
        "field_service_job",
        json!({"name": "Replace the valve", "customer_id": customer,
               "scheduled_on": "2026-09-14", "signature_required": true}),
    );
    let part = create(
        &app,
        &root,
        "field_service_part",
        json!({"job_id": job, "product_id": valve, "quantity": 1, "unit_price": 50}),
    );
    for action in ["field_service_job.depart", "field_service_job.start"] {
        act(&app, &root, action, &job);
    }
    let input = json!({ "id": job });
    refused(
        &app,
        &root,
        "field_service_job.complete",
        input,
        "use Customer signs",
    );
    let stamp = json!({"id": job, "signed_on": "2026-09-01"});
    refused(&app, &root, "field_service_job.update", stamp, "readonly");
    ok(
        &app,
        &root,
        "field_service_job.sign",
        json!({"id": job, "signed_by": "Ada Customer"}),
    );
    let signed = get(&app, &root, "field_service_job", &job);
    assert_eq!(
        (&signed["state"], &signed["signed_on"]),
        (&json!("signed"), &json!("2026-09-14"))
    );

    // What the customer signed for: the job, its report and its parts.
    for change in [
        json!({"id": job, "work_report": "Also replaced the pump"}),
        json!({"id": job, "signed_by": "Someone Else"}),
    ] {
        refused(
            &app,
            &root,
            "field_service_job.update",
            change,
            "immutable_record",
        );
    }
    for (cmd, input) in [
        ("update", json!({"id": part, "unit_price": 500})),
        ("delete", json!({"id": part})),
        (
            "create",
            json!({"job_id": job, "product_id": valve, "quantity": 9}),
        ),
    ] {
        let cmd = format!("field_service_part.{cmd}");
        refused(&app, &root, &cmd, input, "immutable_record");
    }

    // Only a field service manager removes a signature. A technician is refused, an agent acting
    // for a technician too, and an agent acting for a manager only proposes it.
    let groups = ["field_service.user", "field_service.manager"];
    let tech = user("tom", &["field_service.user"]);
    let tech_bot = Principal::agent("tom", &["field_service.user"], &["field_service.user"]);
    let manager_bot = Principal::agent("mia", &groups, &groups);
    for (who, refusal) in [
        (&tech, "Forbidden"),
        (&tech_bot, "Forbidden"),
        (&manager_bot, "approval:"),
    ] {
        let input = json!({ "id": job });
        refused(&app, who, "field_service_job.take_back", input, refusal);
    }
    // The screens draw the buttons `meta` lists, so a technician is not shown this one.
    let offered = |who: &Principal| {
        app.dispatcher
            .meta(Surface::Rest, who)
            .iter()
            .flat_map(|module| &module.models)
            .filter(|model| model.name == "field_service_job")
            .flat_map(|model| &model.actions)
            .any(|action| action.id == "field_service_job.take_back")
    };
    assert!(!offered(&tech));
    assert!(offered(&user("mia", &groups)));
    let kept = get(&app, &root, "field_service_job", &job);
    assert_eq!(
        (&kept["state"], &kept["signed_by"]),
        (&json!("signed"), &json!("Ada Customer"))
    );

    // A change takes the signature off; the customer signs what it has become.
    let manager = user("mia", &groups);
    act(&app, &manager, "field_service_job.take_back", &job);
    let back = get(&app, &root, "field_service_job", &job);
    assert_eq!(back["state"], "in_progress");
    assert!(
        back["signed_by"].is_null() && back["signed_on"].is_null(),
        "{back}"
    );
    let dearer = json!({"id": part, "unit_price": 60});
    ok(&app, &root, "field_service_part.update", dearer);
    let again = json!({"id": job, "signed_by": "Ada Customer"});
    ok(&app, &root, "field_service_job.sign", again);
    act(&app, &root, "field_service_job.close", &job);
    assert_eq!(get(&app, &root, "field_service_job", &job)["state"], "done");
}

#[test]
fn approved_leave_stays_as_approved_until_a_manager_cancels_it() {
    let app = app_with(&["hr"]);
    let hanna = user("hanna", &["hr.user", "hr.manager"]);
    let ann = user("ann", &["hr.user"]);
    let me = json!({"name": "Ann", "user": "ann"});
    let emp = create(&app, &hanna, "hr_employee", me);
    let leave = create(
        &app,
        &ann,
        "hr_leave_request",
        json!({"employee_id": emp, "start_on": "2026-12-21", "end_on": "2026-12-24", "days": 4}),
    );
    // A sent request is taken back to correct it, and sent again.
    act(&app, &ann, "hr_leave_request.request", &leave);
    let longer = json!({"id": leave, "end_on": "2027-01-08", "days": 13});
    refused(
        &app,
        &ann,
        "hr_leave_request.update",
        longer.clone(),
        "immutable_record",
    );
    act(&app, &ann, "hr_leave_request.withdraw", &leave);
    act(&app, &ann, "hr_leave_request.request", &leave);
    act(&app, &hanna, "hr_leave_request.approve", &leave);

    // What was approved is what is taken.
    let backwards = json!({"id": leave, "end_on": "2026-12-01", "days": 0});
    for change in [longer, backwards] {
        refused(
            &app,
            &ann,
            "hr_leave_request.update",
            change,
            "immutable_record",
        );
    }
    let it = json!({ "id": leave });
    refused(
        &app,
        &ann,
        "hr_leave_request.delete",
        it.clone(),
        "immutable_record",
    );
    let late = json!({"id": leave, "reason": "Certificate received"});
    ok(&app, &hanna, "hr_leave_request.update", late);
    assert!(run(&app, &ann, "hr_leave_request.cancel", it).is_err());
    act(&app, &hanna, "hr_leave_request.cancel", &leave);
    let now = get(&app, &hanna, "hr_leave_request", &leave);
    assert_eq!(
        (&now["state"], &now["days"]),
        (&json!("cancelled"), &json!(4))
    );
}

/// One person's days are asked for and approved once (D127).
#[test]
fn days_that_are_asked_for_or_approved_are_not_asked_for_again() {
    let app = app_with(&["hr"]);
    let hanna = user("hanna", &["hr.user", "hr.manager"]);
    let ann = user("ann", &["hr.user"]);
    let me = json!({"name": "Ann", "user": "ann"});
    let emp = create(&app, &hanna, "hr_employee", me);
    let draft = |from: &str, to: &str| {
        let input = json!({"employee_id": emp, "start_on": from, "end_on": to, "days": 4});
        create(&app, &ann, "hr_leave_request", input)
    };
    let overlaps = |rec: &str| {
        let it = json!({ "id": rec });
        let m = refused(&app, &ann, "hr_leave_request.request", it, "overlap");
        // It says nothing of the other request: no dates, names or ids.
        for secret in ["2026", &emp, rec, "Ann"] {
            assert!(!m.contains(secret), "{m}");
        }
    };
    let first = draft("2026-12-21", "2026-12-24");
    let same = draft("2026-12-21", "2026-12-24");
    act(&app, &ann, "hr_leave_request.request", &first);
    overlaps(&same);
    let by_update = json!({"id": same, "state": "requested"});
    refused(&app, &ann, "hr_leave_request.update", by_update, "overlap");
    // One day in common is enough; the next day is free.
    overlaps(&draft("2026-12-24", "2026-12-31"));
    let next = draft("2026-12-25", "2026-12-31");
    act(&app, &ann, "hr_leave_request.request", &next);
    // Approved days are held; cancelled, withdrawn and refused requests hold none.
    act(&app, &hanna, "hr_leave_request.approve", &first);
    overlaps(&same);
    act(&app, &hanna, "hr_leave_request.cancel", &first);
    act(&app, &ann, "hr_leave_request.request", &same);
    act(&app, &ann, "hr_leave_request.withdraw", &same);
    let again = draft("2026-12-21", "2026-12-24");
    act(&app, &ann, "hr_leave_request.request", &again);
    let why = json!({"id": again, "refusal_reason": "Too many are away"});
    ok(&app, &hanna, "hr_leave_request.refuse", why);
    act(&app, &ann, "hr_leave_request.request", &same);
    let _s = obop_commands::locale::scope(Some("de"));
    let day = json!({ "id": draft("2026-12-21", "2026-12-21") });
    refused(
        &app,
        &ann,
        "hr_leave_request.request",
        day,
        "\u{fc}berschneiden",
    );
}

/// Asking compares only with what the caller sees, so it tells nobody of leave they may not see;
/// approving compares with every request, also for an agent's plan, which is kept.
#[test]
fn approving_leave_compares_with_every_request_of_the_employee() {
    let app = app_with(&["hr"]);
    let hanna = user("hanna", &["hr.user", "hr.manager"]);
    let (carl, dana) = (user("carl", &["hr.user"]), user("dana", &["hr.user"]));
    // An employee without an account: each filer sees only the requests they filed.
    let bo = create(&app, &hanna, "hr_employee", json!({"name": "Bo"}));
    let filed = |p: &Principal| {
        let input =
            json!({"employee_id": bo, "start_on": "2026-12-21", "end_on": "2026-12-24", "days": 4});
        create(&app, p, "hr_leave_request", input)
    };
    let (first, second, unsent) = (filed(&carl), filed(&dana), filed(&carl));
    act(&app, &carl, "hr_leave_request.request", &first);
    act(&app, &dana, "hr_leave_request.request", &second);
    // A request she cannot see is answered as one that is not there, not as overlapping hers.
    let it = json!({ "id": unsent });
    let m = run(&app, &dana, "hr_leave_request.request", it).unwrap_err();
    assert!(!m.contains("overlap"), "{m}");
    let it = json!({ "id": second });
    refused(
        &app,
        &hanna,
        "hr_leave_request.approve",
        it.clone(),
        "overlap",
    );

    let groups = ["hr.user", "hr.manager"];
    let agent = Principal::agent("hanna/agent", &groups, &groups);
    let call = app.dispatcher.call(
        Surface::Mcp,
        &agent,
        &mut Vault::new(),
        "hr_leave_request.approve",
        &Value::from_json(&it),
    );
    let Err(CallError::ApprovalRequired { plan_id }) = call else {
        panic!("{call:?}")
    };
    let no = app
        .dispatcher
        .approve(&hanna, &mut Vault::new(), &plan_id)
        .unwrap_err();
    assert!(format!("{no:?}").contains("overlap"), "{no:?}");
    let why = json!({"id": first, "refusal_reason": "Too many are away"});
    ok(&app, &hanna, "hr_leave_request.refuse", why);
    app.dispatcher
        .approve(&hanna, &mut Vault::new(), &plan_id)
        .unwrap();
    let now = get(&app, &hanna, "hr_leave_request", &second);
    assert_eq!(now["state"], "approved");
}

#[test]
fn a_confirmed_shift_is_reopened_before_it_changes_and_nothing_of_no_length_is_booked() {
    let app = app_with(&["hr", "planning", "appointments"]);
    let boss = user(
        "eva",
        &[
            "planning.user",
            "planning.manager",
            "appointments.user",
            "appointments.manager",
        ],
    );
    let times = |start: i64, end: i64| {
        json!({"name": "Opening", "work_date": "2026-11-20",
               "start_minute": start, "end_minute": end})
    };
    let shift = create(&app, &boss, "planning_shift", times(540, 700));
    act(&app, &boss, "planning_shift.publish", &shift);
    act(&app, &boss, "planning_shift.confirm", &shift);

    let moved = json!({"id": shift, "work_date": "2026-11-22", "end_minute": 1439});
    refused(
        &app,
        &boss,
        "planning_shift.update",
        moved.clone(),
        "immutable_record",
    );
    let it = json!({ "id": shift });
    refused(&app, &boss, "planning_shift.delete", it, "immutable_record");
    ok(
        &app,
        &boss,
        "planning_shift.update",
        json!({"id": shift, "note": "Bring keys"}),
    );
    act(&app, &boss, "planning_shift.reopen", &shift);
    ok(&app, &boss, "planning_shift.update", moved);
    act(&app, &boss, "planning_shift.confirm", &shift);

    // A stretch of no length overlaps nothing, so it could be booked inside a booked time.
    let empty = times(600, 600);
    refused(
        &app,
        &boss,
        "planning_shift.create",
        empty,
        "ends_after_start",
    );
    let room = create(
        &app,
        &boss,
        "appointments_resource",
        json!({"name": "Room", "kind": "room"}),
    );
    let visit = json!({"title": "Check", "resource_id": room, "day": "2026-11-20",
                       "attendee_name": "Ana", "start_minute": 600, "end_minute": 600});
    refused(
        &app,
        &boss,
        "appointments_appointment.create",
        visit,
        "ends_after_start",
    );
}
