//! A caller's role and ownership are enforced below all three surfaces.
use obop::app::App;
use obop_commands::{Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Marketplace};
use serde_json::{Value as J, json};

fn call(app: &App, p: &Principal, surface: Surface, cmd: &str, data: J) -> Result<J, String> {
    app.dispatcher
        .call(surface, p, &mut Vault::new(), cmd, &Value::from_json(&data))
        .map(|r| r.value.to_json())
        .map_err(|e| format!("{e:?}"))
}

#[test]
fn an_order_its_lines_and_its_invoice_are_private_even_by_id() {
    let a = App::new();
    let groups = ["base.user", "crm.user", "sales.user", "invoicing.user"];
    let ann = Principal::user("ann", &groups);
    let bob = Principal::user("bob", &groups);
    let mut manage = groups.to_vec();
    manage.extend(["crm.manager", "sales.manager", "invoicing.manager"]);
    let boss = Principal::user("boss", &manage);
    let narrow = Principal::agent("boss/agent", &manage, &groups);
    let run = |p: &Principal, c: &str, v: J| call(&a, p, Surface::Rest, c, v).unwrap();
    let party = run(&ann, "party.create", json!({"name":"Customer"}))["id"].clone();
    let lead = run(
        &ann,
        "lead.create",
        json!({"party_id":party,"title":"Renewal"}),
    )["id"]
        .clone();
    let order = run(
        &ann,
        "sale_order.create",
        json!({"lead_id":lead,"currency":"EUR"}),
    )["id"]
        .clone();
    let line = run(
        &ann,
        "sale_order_line.create",
        json!({"order_id":order,"quantity":1,"unit_price_minor":100}),
    )["id"]
        .clone();
    run(&ann, "sale_order.confirm", json!({"id":order}));
    let invoice = run(&ann, "invoice.list", json!({}))[0]["id"].clone();
    let iline = run(&ann, "invoice_line.list", json!({}))[0]["id"].clone();
    for (model, id) in [
        ("lead", lead),
        ("sale_order", order.clone()),
        ("sale_order_line", line),
        ("invoice", invoice.clone()),
        ("invoice_line", iline),
    ] {
        assert!(id.is_string(), "{model}: {id}");
        let get = format!("{model}.get");
        assert_eq!(run(&boss, &get, json!({"id":id}))["id"], id);
        let history = run(&boss, &format!("{model}.history"), json!({"id":id}));
        assert_eq!(history[0]["actor"], "ann", "{model}: {history}");
        for who in [&bob, &narrow] {
            for surface in [Surface::Rest, Surface::Mcp, Surface::Cli] {
                let read = |cmd: &str, v: J| call(&a, who, surface, &format!("{model}.{cmd}"), v);
                assert_eq!(read("list", json!({})).unwrap(), json!([]));
                assert_eq!(read("search", json!({})).unwrap()["total"], 0);
                for cmd in ["get", "history", "update", "delete"] {
                    let denied = read(cmd, json!({"id":id})).unwrap_err();
                    let missing = read(cmd, json!({"id":"absent"})).unwrap_err();
                    assert_eq!(
                        denied.replace(id.as_str().unwrap(), "absent"),
                        missing,
                        "{model}.{cmd}"
                    );
                }
            }
        }
    }
    for (cmd, input) in [
        (
            "invoice_line.create",
            json!({"invoice_id":invoice,"quantity":1,"unit_price_minor":123}),
        ),
        ("sale_order.cancel", json!({"id":order})),
        ("invoice.cancel", json!({"id":invoice})),
        ("invoice.update", json!({"id":invoice,"currency":"USD"})),
    ] {
        let refusal = call(&a, &bob, Surface::Rest, cmd, input).unwrap_err();
        assert!(refusal.contains("no "), "{cmd}: {refusal}");
    }
    // A sales manager with ordinary invoicing access cannot cancel a hidden draft.
    let seller = Principal::user("bob", &["sales.user", "sales.manager", "invoicing.user"]);
    assert!(
        call(
            &a,
            &seller,
            Surface::Rest,
            "sale_order.cancel",
            json!({"id":order})
        )
        .is_err()
    );
    assert_eq!(
        run(&ann, "invoice.get", json!({"id":invoice}))["state"],
        "draft"
    );
    assert_eq!(
        run(&ann, "sale_order.get", json!({"id":order}))["state"],
        "confirmed"
    );
    run(&boss, "sale_order.cancel", json!({"id":order}));
    assert_eq!(
        run(&ann, "invoice.get", json!({"id":invoice}))["state"],
        "cancelled"
    );
}

#[test]
fn a_manager_can_assign_an_unowned_legacy_record_without_granting_a_role() {
    let a = App::new();
    let id = a
        .store
        .insert(
            "lead",
            [("title".to_owned(), Value::text("From older version"))].into(),
        )
        .unwrap();
    let ann = Principal::user("ann", &["crm.user"]);
    let boss = Principal::user("boss", &["crm.user", "crm.manager"]);
    let run = |p: &Principal, c: &str, v: J| call(&a, p, Surface::Cli, c, v).unwrap();
    assert_eq!(run(&ann, "lead.list", json!({})), json!([]));
    run(&boss, "lead.update", json!({"id":id,"salesperson":"ann"}));
    assert_eq!(run(&ann, "lead.list", json!({}))[0]["id"], id);
    let groups = a.dispatcher.known_groups();
    for g in ["crm.manager", "sales.manager", "invoicing.manager"] {
        assert!(groups.iter().any(|name| name == g));
    }
}

#[test]
fn private_knowledge_and_project_membership_apply_to_search_and_children() {
    let a = App::new();
    for name in ["knowledge", "projects"] {
        a.installer
            .install(&Bundled.fetch(name).unwrap(), "marketplace", "test")
            .unwrap();
    }
    let staff = ["projects.user", "knowledge.user"];
    let bob = Principal::user("bob", &staff);
    let mgr = Principal::user(
        "mary",
        &["projects.user", "projects.manager", "knowledge.user"],
    );
    let run = |p: &Principal, c: &str, v: J| call(&a, p, Surface::Rest, c, v).unwrap();
    for visibility in ["private", "workspace"] {
        run(
            &mgr,
            "knowledge_article.create",
            json!({"title":visibility,"body":"Article","visibility":visibility}),
        );
    }
    let articles = run(&bob, "knowledge_article.search", json!({}));
    assert_eq!(articles["total"], 1);
    assert_eq!(articles["rows"][0]["title"], "workspace");
    let id = run(
        &mgr,
        "projects_project.create",
        json!({"name":"New","code":"ABC"}),
    )["id"]
        .clone();
    run(
        &mgr,
        "projects_task.create",
        json!({"project_id":id,"title":"Test"}),
    );
    for (members, n) in [("bobby", 0), ("ann,bob", 1), ("", 0)] {
        run(
            &mgr,
            "projects_project.update",
            json!({"id":id,"members":members}),
        );
        assert_eq!(run(&bob, "projects_task.search", json!({}))["total"], n);
    }
}

#[test]
fn assigned_shifts_and_jobs_follow_the_employee_login() {
    let a = App::new();
    for name in ["hr", "planning", "field_service"] {
        a.installer
            .install(&Bundled.fetch(name).unwrap(), "marketplace", "test")
            .unwrap();
    }
    let admin = Principal::user("boss", &["platform.admin"]);
    let run = |cmd: &str, v: J| call(&a, &admin, Surface::Rest, cmd, v).unwrap();
    let bob = run("hr_employee.create", json!({"name":"Bob","user":"bob"}))["id"].clone();
    let ann = run("hr_employee.create", json!({"name":"Ann","user":"ann"}))["id"].clone();
    let customer = run("party.create", json!({"name":"Customer"}))["id"].clone();
    let shift = run(
        "planning_shift.create",
        json!({"name":"Morning","employee_id":bob,"start_minute":660,"end_minute":700}),
    )["id"]
        .clone();
    let job = run(
        "field_service_job.create",
        json!({"name":"Service","technician_id":bob,"customer_id":customer}),
    )["id"]
        .clone();
    let visible = |login: &str| {
        let p = Principal::user(login, &["planning.user", "field_service.user"]);
        [
            ("planning_shift.get", &shift),
            ("field_service_job.get", &job),
        ]
        .map(|(cmd, id)| call(&a, &p, Surface::Rest, cmd, json!({"id":id})).is_ok())
    };
    assert_eq!(visible("bob"), [true, true]);
    assert_eq!(visible("ann"), [false, false]);
    run(
        "planning_shift.update",
        json!({"id":shift,"employee_id":ann}),
    );
    run(
        "field_service_job.update",
        json!({"id":job,"technician_id":ann}),
    );
    assert_eq!(visible("bob"), [false, false]);
    assert_eq!(visible("ann"), [true, true]);
}
