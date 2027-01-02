//! `time_billing.create_invoice` over invented projects, tasks and entries: the rate is passed in,
//! nothing is built in.

use crate::app::App;
use obop_commands::{ADMIN_GROUP, CallError, Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Marketplace};
use serde_json::{Value as J, json};

fn admin() -> Principal {
    Principal::user("root", &[ADMIN_GROUP])
}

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

fn create(a: &App, model: &str, input: J) -> String {
    let r = call(a, &admin(), &format!("{model}.create"), input)
        .unwrap_or_else(|e| panic!("{model}.create: {e:?}"));
    r["id"].as_str().unwrap().to_string()
}

fn rows(a: &App, model: &str) -> Vec<(String, serde_json::Map<String, J>)> {
    a.store
        .backend()
        .list(model)
        .unwrap_or_default()
        .into_iter()
        .map(|(id, f)| (id, f.into_iter().collect()))
        .collect()
}

fn refusal(r: Result<J, CallError>) -> String {
    match r {
        Err(CallError::Handler(m)) => m,
        other => panic!("expected a refusal in words, got {other:?}"),
    }
}

struct Fx {
    app: App,
    task: String,
}

fn fixture() -> Fx {
    let app = App::new();
    for p in ["projects", "timesheets"] {
        app.installer
            .install(&Bundled.fetch(p).unwrap(), "marketplace", "test")
            .unwrap();
    }
    create(&app, "party", json!({"name": "Acme AB"}));
    let project = create(
        &app,
        "projects_project",
        json!({"name": "Website", "code": "WEB"}),
    );
    let task = create(
        &app,
        "projects_task",
        json!({"title": "Design", "project_id": project}),
    );
    Fx { app, task }
}

impl Fx {
    /// An entry of `minutes` on `day`, taken to `approved` unless `approve` is false.
    fn entry(&self, day: &str, minutes: i64, billable: bool, approve: bool) -> String {
        let id = create(
            &self.app,
            "timesheets_entry",
            json!({"task_id": self.task, "worker": "ann", "worked_on": day, "minutes": minutes,
                   "billable": billable, "state": "draft"}),
        );
        if approve {
            // Approving needs a person's approval for an agent only; an administrator runs it.
            call(
                &self.app,
                &admin(),
                "timesheets_entry.submit",
                json!({"id": id}),
            )
            .unwrap();
            call(
                &self.app,
                &admin(),
                "timesheets_entry.approve",
                json!({"id": id}),
            )
            .unwrap();
        }
        id
    }

    fn input(&self, dry: bool) -> J {
        json!({"project": "WEB", "customer": "Acme AB", "from": "2026-09-01", "to": "2026-09-30",
               "hourly_rate_minor": 90_000, "dry_run": dry})
    }

    fn run(&self, input: J) -> Result<J, CallError> {
        call(&self.app, &admin(), "time_billing.create_invoice", input)
    }
}

#[test]
fn it_bills_approved_time_as_a_draft_invoice_once() {
    let f = fixture();
    f.entry("2026-09-02", 90, true, true);
    f.entry("2026-09-03", 7, true, true);
    f.entry("2026-09-04", 60, false, false); // not billable: ignored
    f.entry("2026-10-01", 60, true, true); // outside the period
    let r = f.run(f.input(false)).unwrap();
    assert_eq!(r["written"], json!(true));
    assert_eq!(r["entries"], json!(2));
    assert_eq!(r["minutes"], json!(97));
    assert_eq!(r["hours"], json!("1.62"), "97/60 = 1.6166.. half up");
    // 90 min at 900.00 = 1350.00; 7 min = 105.00 exactly.
    assert_eq!(r["net"], json!(135_000 + 10_500));
    let inv = rows(&f.app, "invoice");
    assert_eq!(inv.len(), 1);
    assert_eq!(inv[0].1["state"], json!("draft"));
    let lines = rows(&f.app, "invoice_line");
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().any(|(_, l)| {
        l["description"]
            .as_str()
            .unwrap()
            .contains("Design 2026-09-02: 1.50 h")
    }));
    assert_eq!(rows(&f.app, "time_billing").len(), 2);
    // A second run finds nothing left and writes nothing.
    let m = refusal(f.run(f.input(false)));
    assert!(m.contains("no approved, billable, unbilled"), "{m}");
    assert_eq!(rows(&f.app, "invoice").len(), 1);
    // A new approved entry is billed alone, on a second invoice.
    f.entry("2026-09-10", 30, true, true);
    let r2 = f.run(f.input(false)).unwrap();
    assert_eq!(r2["entries"], json!(1));
    assert_eq!(rows(&f.app, "invoice").len(), 2);
    assert_eq!(rows(&f.app, "time_billing").len(), 3);
}

#[test]
fn an_unapproved_billable_entry_blocks_the_run() {
    let f = fixture();
    f.entry("2026-09-02", 60, true, true);
    f.entry("2026-09-03", 60, true, false);
    let m = refusal(f.run(f.input(false)));
    assert!(m.contains("is not submitted yet (ann)"), "{m}");
    assert!(rows(&f.app, "invoice").is_empty());
    assert!(rows(&f.app, "time_billing").is_empty());
}

#[test]
fn missing_inputs_are_refused_in_words() {
    let f = fixture();
    f.entry("2026-09-02", 60, true, true);
    for key in ["project", "customer", "from", "to", "hourly_rate_minor"] {
        let mut i = f.input(true);
        i.as_object_mut().unwrap().remove(key);
        let m = refusal(f.run(i));
        assert!(m.contains(key), "{key}: {m}");
    }
    let mut zero = f.input(true);
    zero["hourly_rate_minor"] = json!(0);
    assert!(refusal(f.run(zero)).contains("greater than zero"));
    let mut who = f.input(true);
    who["customer"] = json!("Nobody");
    assert!(refusal(f.run(who)).contains("Nobody"));
    let mut late = f.input(true);
    late["from"] = json!("2026-10-01");
    assert!(refusal(f.run(late)).contains("after"));
    assert!(rows(&f.app, "invoice").is_empty());
}

#[test]
fn a_dry_run_writes_nothing_and_an_agent_may_only_dry_run() {
    let f = fixture();
    f.entry("2026-09-02", 60, true, true);
    let dry = f.run(f.input(true)).unwrap();
    assert_eq!(dry["written"], json!(false));
    assert_eq!(dry["net"], json!(90_000));
    assert!(rows(&f.app, "invoice").is_empty());
    assert!(rows(&f.app, "time_billing").is_empty());
    let groups = [
        "invoicing.user",
        "timesheets.manager",
        "timesheets.user",
        "projects.user",
        "projects.manager",
    ];
    let agent = Principal::agent("bot", &groups, &groups);
    let m = refusal(call(
        &f.app,
        &agent,
        "time_billing.create_invoice",
        f.input(false),
    ));
    assert!(m.contains("dry-run"), "{m}");
    call(&f.app, &agent, "time_billing.create_invoice", f.input(true)).unwrap();
    assert!(rows(&f.app, "invoice").is_empty());
    let clerk = Principal::user("clerk", &["invoicing.user"]);
    let m = refusal(call(
        &f.app,
        &clerk,
        "time_billing.create_invoice",
        f.input(true),
    ));
    assert!(m.contains("timesheets.manager"), "{m}");
    let nobody = Principal::user("nobody", &["base.user"]);
    assert!(matches!(
        call(
            &f.app,
            &nobody,
            "time_billing.create_invoice",
            f.input(true)
        ),
        Err(CallError::Forbidden(_))
    ));
}

/// K62: one link per entry, keyed by the entry (a second link for an entry is refused by the
/// store, so two runs cannot bill it twice), and `get` says whether an entry is billed.
#[test]
fn an_entry_is_linked_once_under_its_own_id_and_get_reads_it() {
    let f = fixture();
    let billed = f.entry("2026-09-02", 90, true, true);
    let open = f.entry("2026-10-02", 30, true, true);
    let r = f.run(f.input(false)).unwrap();
    let links = rows(&f.app, "time_billing");
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].0, billed, "the link's id is the entry's id");
    let got = call(
        &f.app,
        &admin(),
        "time_billing.get",
        json!({"entry": billed}),
    )
    .unwrap();
    assert_eq!(got["billed"], json!(true));
    assert_eq!(got["invoice_id"], r["invoice_id"]);
    let got = call(&f.app, &admin(), "time_billing.get", json!({"entry": open})).unwrap();
    assert_eq!(got["billed"], json!(false));
    // The store refuses a second link of the entry.
    let mut f2 = obop_storage::Fields::new();
    f2.insert("entry_id".into(), json!(billed));
    assert!(
        f.app
            .store
            .backend()
            .insert("time_billing", &billed, &f2)
            .is_err()
    );
}

#[test]
fn the_project_gives_the_customer_and_the_rate_and_lines_can_be_per_task() {
    // K62: a project names its customer and hourly rate; the call may leave both out, the
    // invoice is in the instance currency, and per=task gives one line per task.
    let f = fixture();
    let acme = rows(&f.app, "party")
        .into_iter()
        .find(|(_, p)| p["name"] == "Acme AB")
        .unwrap()
        .0;
    let project = rows(&f.app, "projects_project")[0].0.clone();
    call(
        &f.app,
        &admin(),
        "projects_project.update",
        json!({"id": project, "customer_id": acme, "hourly_rate": 60_000}),
    )
    .unwrap();
    let other = create(
        &f.app,
        "projects_task",
        json!({"title": "Build", "project_id": project}),
    );
    f.entry("2026-09-02", 90, true, true);
    f.entry("2026-09-03", 45, true, true);
    let e = create(
        &f.app,
        "timesheets_entry",
        json!({"task_id": other, "worker": "ann", "worked_on": "2026-09-04", "minutes": 30,
               "billable": true, "state": "draft"}),
    );
    for a in ["submit", "approve"] {
        call(
            &f.app,
            &admin(),
            &format!("timesheets_entry.{a}"),
            json!({"id": e}),
        )
        .unwrap();
    }
    let input = json!({"project": "WEB", "from": "2026-09-01", "to": "2026-09-30", "per": "task"});
    let r = f.run(input).unwrap();
    assert_eq!(r["entries"], json!(3));
    assert_eq!(r["lines"].as_array().unwrap().len(), 2, "{r}");
    // 135 minutes of Design and 30 of Build at 600.00 an hour.
    assert_eq!(r["lines"][0]["amount"], json!(135_000));
    assert_eq!(r["lines"][1]["amount"], json!(30_000));
    assert_eq!(r["lines"][0]["description"], json!("Design: 2.25 h"));
    let inv = rows(&f.app, "invoice");
    assert_eq!(inv[0].1["party_id"], json!(acme));
    assert_eq!(inv[0].1["currency"], json!("EUR"), "the instance currency");
    assert_eq!(rows(&f.app, "time_billing").len(), 3);
    // Without a rate anywhere it says where to set one.
    call(
        &f.app,
        &admin(),
        "projects_project.update",
        json!({"id": project, "hourly_rate": null}),
    )
    .unwrap();
    let m = refusal(f.run(json!({"project": "WEB", "from": "2026-09-01", "to": "2026-09-30"})));
    assert!(m.contains("set the project's hourly rate"), "{m}");
    let m = refusal(f.run(
        json!({"project": "WEB", "from": "2026-09-01", "to": "2026-09-30",
        "hourly_rate_minor": 100, "per": "week"}),
    ));
    assert!(m.contains("per must be entry, task or hours"), "{m}");
}

#[test]
fn the_project_rate_is_not_billed_in_another_currency() {
    // The project's hourly rate is a money field of the instance currency (EUR here): a call that
    // takes it and asks for SEK would bill the same number as crowns.
    let f = fixture();
    let project = rows(&f.app, "projects_project")[0].0.clone();
    call(
        &f.app,
        &admin(),
        "projects_project.update",
        json!({"id": project, "hourly_rate": 60_000}),
    )
    .unwrap();
    f.entry("2026-09-02", 60, true, true);
    let base = json!({"project": "WEB", "customer": "Acme AB", "from": "2026-09-01",
                      "to": "2026-09-30", "dry_run": true});
    let mut sek = base.clone();
    sek["currency"] = json!("SEK");
    let m = refusal(f.run(sek.clone()));
    assert!(m.contains("instance currency EUR"), "{m}");
    assert!(m.contains("hourly_rate_minor"), "{m}");
    // The instance currency named, or a rate in the call, is fine.
    let mut eur = base.clone();
    eur["currency"] = json!("EUR");
    assert_eq!(f.run(eur).unwrap()["net"], json!(60_000));
    sek["hourly_rate_minor"] = json!(70_000);
    assert_eq!(f.run(sek).unwrap()["net"], json!(70_000));
}

#[test]
fn per_hours_bills_one_line_of_whole_hours_and_links_every_entry_once() {
    let f = fixture();
    // 95 h 59 min over four days (an entry is capped at 24 h).
    for (d, m) in [
        ("2026-09-02", 1_440),
        ("2026-09-03", 1_440),
        ("2026-09-04", 1_440),
        ("2026-09-05", 1_439),
    ] {
        f.entry(d, m, true, true);
    }
    let mut input = f.input(false);
    input["per"] = json!("hours");
    let r = f.run(input.clone()).unwrap();
    assert_eq!(r["lines"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["entries"], json!(4));
    // 96 whole hours at 900.00.
    assert_eq!(r["net"], json!(96 * 90_000));
    assert_eq!(
        r["lines"][0]["description"],
        json!("Datakonsult - Website, 2026-09-01 till 2026-09-30")
    );
    let inv = rows(&f.app, "invoice");
    assert_eq!(inv.len(), 1);
    let lines = rows(&f.app, "invoice_line");
    assert_eq!(lines[0].1["quantity"], json!(96));
    assert_eq!(lines[0].1["unit_price_minor"], json!(90_000));
    assert_eq!(rows(&f.app, "time_billing").len(), 4);
    // Nothing is left to bill a second time.
    assert!(refusal(f.run(input)).contains("no approved, billable, unbilled"));
}

#[test]
fn per_hours_keeps_exact_hours_and_uses_a_given_description() {
    let f = fixture();
    f.entry("2026-09-02", 480, true, true);
    let mut input = f.input(true);
    input["per"] = json!("hours");
    input["description"] = json!("Datakonsult - Utveckla plattformen");
    let r = f.run(input).unwrap();
    assert_eq!(r["net"], json!(8 * 90_000));
    assert_eq!(
        r["lines"][0]["description"],
        json!("Datakonsult - Utveckla plattformen")
    );
    // A dry run writes nothing.
    assert!(rows(&f.app, "invoice").is_empty());
}

/// The week grid and the quick form send the task, the day and the minutes: such an entry is
/// billable, and one that says it is not stays so.
#[test]
fn a_new_entry_is_billable_unless_it_says_otherwise() {
    let f = fixture();
    let entry = |input: J| {
        let id = create(&f.app, "timesheets_entry", input);
        let r = call(&f.app, &admin(), "timesheets_entry.get", json!({"id": id})).unwrap();
        r["billable"].clone()
    };
    assert_eq!(
        entry(
            json!({"task_id": f.task, "worker": "ann", "worked_on": "2026-09-02", "minutes": 480})
        ),
        json!(true)
    );
    assert_eq!(
        entry(
            json!({"task_id": f.task, "worker": "ann", "worked_on": "2026-09-03", "minutes": 60,
                     "billable": false})
        ),
        json!(false)
    );
}

/// U225: a draft can be neither approved nor rejected, so drafts and entries that wait for approval
/// are counted apart and the workers who have not submitted are named. An agent is not told the
/// names: the worker is personal data, which is masked from agents (D40).
#[test]
fn time_that_is_not_approved_is_counted_by_state_and_names_who_has_drafts() {
    let f = fixture();
    let entry = |worker: &str, day: &str, submitted: bool| {
        let id = create(
            &f.app,
            "timesheets_entry",
            json!({"task_id": f.task, "worker": worker, "worked_on": day, "minutes": 60,
                   "billable": true, "state": "draft"}),
        );
        if submitted {
            call(
                &f.app,
                &admin(),
                "timesheets_entry.submit",
                json!({"id": id}),
            )
            .unwrap();
        }
        id
    };
    let period = "of this project in the period";
    let drafts_advice =
        "; have them submitted and approved, or take Billable off them (nothing was written)";
    let first = entry("bob", "2026-09-02", false);
    assert_eq!(
        refusal(f.run(f.input(false))),
        format!(
            "1 billable time entry {period} is not submitted yet (bob); have it submitted and approved, or take Billable off it (nothing was written)"
        )
    );
    let second = entry("ann", "2026-09-03", false);
    let third = entry("ann", "2026-09-04", false);
    entry("carl", "2026-09-05", true);
    let m = format!(
        "3 billable time entries {period} are not submitted yet (ann, bob) and 1 waits for approval{drafts_advice}"
    );
    assert_eq!(refusal(f.run(f.input(false))), m);
    assert_eq!(refusal(f.run(f.input(true))), m);
    let groups = [
        "invoicing.user",
        "timesheets.manager",
        "timesheets.user",
        "projects.user",
        "projects.manager",
    ];
    let agent = Principal::agent("bot", &groups, &groups);
    let told = refusal(call(
        &f.app,
        &agent,
        "time_billing.create_invoice",
        f.input(true),
    ));
    assert_eq!(
        told,
        format!(
            "3 billable time entries {period} are not submitted yet and 1 waits for approval{drafts_advice}"
        )
    );
    for id in [&first, &second, &third] {
        call(
            &f.app,
            &admin(),
            "timesheets_entry.submit",
            json!({"id": id}),
        )
        .unwrap();
    }
    assert_eq!(
        refusal(f.run(f.input(false))),
        format!(
            "4 billable time entries {period} wait for approval; approve them or take Billable off them (nothing was written)"
        )
    );
    // Many workers: five are named.
    for (n, w) in ["f", "e", "d", "c", "b", "a"].iter().enumerate() {
        entry(w, &format!("2026-09-{:02}", 10 + n), false);
    }
    assert_eq!(
        refusal(f.run(f.input(false))),
        format!(
            "6 billable time entries {period} are not submitted yet (a, b, c, d, e, …) and 4 wait for approval{drafts_advice}"
        )
    );
    assert!(rows(&f.app, "invoice").is_empty());
}

/// U226: a period with nothing to bill says in which days the unbilled, approved time of the project
/// lies, or that all approved, billable time is billed already.
#[test]
fn an_empty_period_says_where_the_unbilled_time_is() {
    let f = fixture();
    let plain = "no approved, billable, unbilled time entries of this project in the period";
    // Nothing approved at all, anywhere.
    assert_eq!(refusal(f.run(f.input(true))), plain);
    f.entry("2026-12-14", 60, true, true);
    f.entry("2026-12-23", 30, true, true);
    // Not part of the span: a draft, time that is not billable and an entry of 0 minutes.
    f.entry("2026-12-28", 30, true, false);
    f.entry("2026-08-03", 45, false, true);
    f.entry("2026-08-04", 0, true, true);
    let span = "there is unbilled time from 2026-12-14 to 2026-12-23";
    assert_eq!(refusal(f.run(f.input(true))), format!("{plain}; {span}"));
    // The note about time that is not marked billable stays with its sentence.
    let mut august = f.input(true);
    august["from"] = json!("2026-08-01");
    august["to"] = json!("2026-08-31");
    assert_eq!(
        refusal(f.run(august)),
        format!(
            "{plain} (approved time entries not marked billable, left out: 1 (0.75 h)); {span}"
        )
    );
    // Once the December time is billed, there is nothing left anywhere.
    let mut december = f.input(false);
    december["from"] = json!("2026-12-14");
    december["to"] = json!("2026-12-23");
    f.run(december).unwrap();
    let billed = "all approved, billable time is billed already";
    assert_eq!(refusal(f.run(f.input(true))), format!("{plain}; {billed}"));
    // August still has approved time that is not marked billable, and the two parts of the
    // sentence agree with each other.
    let mut again = f.input(true);
    again["from"] = json!("2026-08-01");
    again["to"] = json!("2026-08-31");
    assert_eq!(
        refusal(f.run(again)),
        format!(
            "{plain} (approved time entries not marked billable, left out: 1 (0.75 h)); {billed}"
        )
    );
}
