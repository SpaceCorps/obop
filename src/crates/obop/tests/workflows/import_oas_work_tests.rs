//! Projects, time, invoices and credit notes of an OAS file: invented data, on top of the sample
//! file of `import_oas_tests`.

use crate::import_oas_tests::{Fix, admin, fix, ok, opts, problems, recs};
use obop_commands::{ADMIN_GROUP, Principal, Surface, Value, Vault};
use obop_import_oas::{ORIGINAL_MODEL, Options, import};
use obop_pkg::{Bundled, Marketplace};
use obop_storage::Op;
use rusqlite::Connection;
use serde_json::{Value as J, json};

type Rec = (String, serde_json::Map<String, J>);

/// The sample file with a credit note K1 for F1, an invoice F2 with a fraction of an hour, a
/// draft invoice, an archived project, and time that is billed, open, running, deleted and on the
/// draft; and an instance with projects and timesheets.
fn work_fix() -> Fix {
    let f = fix();
    let c = Connection::open(&f.oas).unwrap();
    c.execute_batch(
        "INSERT INTO invoice(id, series, number, customer_id, status, issue_date, due_date, vat_rate) VALUES
           (3, 'K', 1, 1, 'issued', '2025-02-04', '2025-02-04', 25);
         INSERT INTO invoice_line VALUES (2, 3, 'Consulting', 1000, 'h', 100000);
         INSERT INTO invoice_credit VALUES (3, 1);
         INSERT INTO invoice(id, series, number, customer_id, status, issue_date, due_date, vat_rate, service_date, notes,
             our_reference, your_reference, issued_by) VALUES
           (4, 'F', 2, 2, 'issued', '2025-07-31', '2025-08-30', 25, '2025-07-02', 'Thanks', 'Our Person', 'Their Person', 'admin');
         INSERT INTO invoice_line VALUES (3, 4, 'Development', 150, 'h', 90000), (4, 4, 'Licences', 200, 'st', 10000);
         INSERT INTO invoice_customer VALUES (4, '{\"name\":\"Kund Tva AB (as printed)\",\"vat_number\":\"SE000000000001\",\"address\":\"Gamla gatan 1\"}');
         INSERT INTO project(id, name, archived, rate_type, rate) VALUES (2, 'Old job', 1, 'fixed', 500000);
         INSERT INTO time_entry(id, start_utc, end_utc, tz, activity, project_id, message, created_by, deleted_at) VALUES
           (3, '2025-07-04T08:00:00Z', NULL, 'Europe/Stockholm', 'building', 1, 'running', NULL, NULL),
           (4, '2025-07-05T08:00:00Z', '2025-07-05T09:00:00Z', 'Europe/Stockholm', 'building', 1, 'gone', NULL, '2025-07-06'),
           (5, '2025-01-07T08:00:00Z', '2025-01-07T10:00:00Z', 'Europe/Stockholm', 'building', 2, 'fixed work', 'agent', NULL),
           (6, '2025-07-08T08:00:00Z', '2025-07-08T09:00:00Z', 'Europe/Stockholm', 'building', 1, 'on the draft', NULL, NULL),
           (7, '2025-01-08T08:00:00Z', '2025-01-08T09:00:00Z', 'Europe/Stockholm', 'meeting', 2, 'old meeting', NULL, NULL);
         INSERT INTO invoiced_entry VALUES (1, 4), (6, 2), (7, 4);",
    )
    .unwrap();
    f.app.dispatcher.set_currency("SEK").unwrap();
    for id in ["projects", "timesheets"] {
        f.app
            .installer
            .install(&Bundled.fetch(id).unwrap(), "marketplace", "test")
            .unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    f
}

/// Another administrator, for a later run: the limit of bulk calls a minute is per person, and a
/// test that runs the importer twice as the same one would wait it out.
fn later() -> Principal {
    Principal::user("root-later", &[ADMIN_GROUP])
}

fn post(f: &Fix) -> Options {
    Options {
        post: true,
        ..opts(&f.docs)
    }
}

fn by<'a>(rows: &'a [Rec], field: &str, value: &str) -> &'a Rec {
    rows.iter()
        .find(|(_, r)| r.get(field).and_then(J::as_str) == Some(value))
        .unwrap_or_else(|| panic!("no {field} {value} in {rows:?}"))
}

fn entry(rows: &[Rec], oas_id: i64) -> &Rec {
    let want = format!("OAS entry {oas_id}");
    rows.iter()
        .find(|(_, r)| {
            let d = r["description"].as_str().unwrap();
            d.contains(&format!("{want},")) || d.contains(&format!("{want})"))
        })
        .unwrap_or_else(|| panic!("no {want} in {rows:?}"))
}

const WORK_MODELS: &[&str] = &[
    "invoice",
    "invoice_line",
    "invoice_posting",
    "invoice_credit",
    "time_billing",
    "projects_project",
    "projects_task",
    "timesheets_entry",
    "accounting_move",
    "sequence_counter",
    "import_map",
    ORIGINAL_MODEL,
];

/// Every item of the credit note's entry takes back one of the invoice's, so that neither side is
/// listed as an open item.
fn offset(f: &Fix, sale: &str, credit: &str) {
    let moves = recs(&f.app, "accounting_move");
    let items = recs(&f.app, "accounting_move_line");
    let of = |reference: &str| -> Vec<&Rec> {
        let id = &by(&moves, "reference", reference).0;
        items
            .iter()
            .filter(|(_, l)| l["move_id"] == id.as_str())
            .collect()
    };
    let (sold, back) = (of(sale), of(credit));
    assert_eq!((sold.len(), back.len()), (3, 3));
    for (id, line) in sold {
        let taken = line["credited_by_line_id"].as_str().unwrap();
        assert_eq!(line["credited_state"], "posted");
        let (_, other) = back.iter().find(|(i, _)| i == taken).unwrap();
        assert_eq!(other["settles_line_id"], J::from(id.as_str()));
        assert_eq!(other["account_id"], line["account_id"]);
    }
    let open = f
        .app
        .dispatcher
        .call(
            Surface::Cli,
            &admin(),
            &mut Vault::new(),
            "accounting_move_line.search",
            &Value::from_json(
                &json!({"filter": [{"field": "settled", "op": "eq", "value": false}],
                                      "limit": 1000}),
            ),
        )
        .unwrap()
        .value
        .to_json();
    for row in open["rows"].as_array().unwrap() {
        assert!(
            row["move_id"] != by(&moves, "reference", sale).0.as_str()
                && row["move_id"] != by(&moves, "reference", credit).0.as_str(),
            "{row}"
        );
    }
}

fn work_counts(f: &Fix) -> Vec<usize> {
    WORK_MODELS.iter().map(|m| recs(&f.app, m).len()).collect()
}

#[test]
fn issued_invoices_keep_their_number_and_are_neither_renumbered_nor_booked_twice() {
    let f = work_fix();
    let rep = ok(import(f.destination(), &admin(), &f.oas, &post(&f)));
    let inv = recs(&f.app, "invoice");
    assert_eq!(inv.len(), 3, "the draft stays behind: {inv:?}");
    assert!(inv.iter().all(|(_, r)| r["state"] == "posted"));
    let (f1, k1, f2) = (
        by(&inv, "number", "F1"),
        by(&inv, "number", "K1"),
        by(&inv, "number", "F2"),
    );
    assert_eq!(f2.1["issue_date"], "2025-07-31");
    assert_eq!(f2.1["due_date"], "2025-08-30");
    assert_eq!(f2.1["our_reference"], "Our Person");
    assert_eq!(f2.1["their_reference"], "Their Person");
    // No number of obop's own series was taken for an invoice.
    assert!(
        recs(&f.app, "sequence_counter")
            .iter()
            .all(|(_, c)| c["model"] != "invoice")
    );
    // The four vouchers are the only entries; F1 and K1 point at theirs, F2 has none.
    assert_eq!(recs(&f.app, "accounting_move").len(), 4);
    let moves = recs(&f.app, "accounting_move");
    let links = recs(&f.app, "invoice_posting");
    assert_eq!(links.len(), 2);
    assert_eq!(
        by(&links, "invoice_id", &f1.0).1["move_id"],
        J::from(by(&moves, "reference", "A2").0.as_str())
    );
    assert_eq!(
        by(&links, "invoice_id", &k1.0).1["move_id"],
        J::from(by(&moves, "reference", "A3").0.as_str())
    );
    assert!(
        rep.to_string().contains("without a journal entry: F2"),
        "{rep}"
    );
    let credit = recs(&f.app, "invoice_credit");
    assert_eq!(credit.len(), 1);
    assert_eq!(credit[0].1["original_id"], J::from(f1.0.as_str()));
    assert_eq!(credit[0].1["credit_invoice_id"], J::from(k1.0.as_str()));
    // What `invoice.post` and the credit would have kept on the invoices: the customer as OAS
    // printed it (F1 has no saved customer) and the invoice a credit note credits.
    assert_eq!(f2.1["customer_name"], "Kund Tva AB (as printed)");
    assert_eq!(f2.1["customer_tax_id"], "SE000000000001");
    assert!(f1.1.get("customer_name").and_then(J::as_str).is_none());
    assert_eq!(k1.1["credit_of"], J::from(f1.0.as_str()));
    offset(&f, "A2", "A3");
    // Lines: whole quantities as they are, a fraction as one unit, a credit negative.
    let lines = recs(&f.app, "invoice_line");
    let of = |id: &str| -> Vec<(String, i64, i64)> {
        let mut v: Vec<_> = lines
            .iter()
            .filter(|(_, l)| l["invoice_id"] == id)
            .map(|(_, l)| {
                (
                    l["description"].as_str().unwrap().to_string(),
                    l["quantity"].as_i64().unwrap(),
                    l["unit_price_minor"].as_i64().unwrap(),
                )
            })
            .collect();
        v.sort();
        v
    };
    assert_eq!(of(&k1.0), [("Consulting".to_string(), 10, -100_000)]);
    assert_eq!(
        of(&f2.0),
        [
            ("Development (1.50 h x 900.00)".to_string(), 1, 135_000),
            ("Licences".to_string(), 2, 10_000)
        ]
    );
    // What has no field is kept.
    let kept = recs(&f.app, ORIGINAL_MODEL);
    let o = &by(&kept, "invoice_id", &f2.0).1;
    assert_eq!(
        (&o["vat_rate"], &o["vat"], &o["gross"]),
        (&json!(25), &json!(38_750), &json!(193_750))
    );
    assert_eq!(o["customer"]["address"], "Gamla gatan 1");
    assert_eq!(o["service_date"], "2025-07-02");
    assert!(
        rep.verified
            .unwrap()
            .contains("3 invoice(s) equal OAS (net 155000 SEK")
    );
}

#[test]
fn time_lands_on_its_local_day_and_billed_time_cannot_be_billed_again() {
    let f = work_fix();
    let rep = ok(import(f.destination(), &admin(), &f.oas, &post(&f)));
    let time = recs(&f.app, "timesheets_entry");
    assert_eq!(time.len(), 4, "{time:?}");
    let (night, seconds, fixed) = (entry(&time, 1), entry(&time, 2), entry(&time, 5));
    // 22:30 UTC is the next day in Stockholm.
    assert_eq!(night.1["worked_on"], "2025-07-02");
    assert_eq!(night.1["minutes"], 90);
    assert_eq!(
        night.1["description"],
        "Night work (00:30-02:00 Europe/Stockholm, OAS entry 1)"
    );
    assert_eq!(night.1["worker"], "root");
    assert_eq!(seconds.1["minutes"], 61);
    assert_eq!(night.1["billable"], true);
    assert_ne!(fixed.1["billable"], true);
    // Billed time is linked and final, the rest is a draft.
    let inv = recs(&f.app, "invoice");
    let links = recs(&f.app, "time_billing");
    assert_eq!(links.len(), 2);
    assert_eq!(
        by(&links, "entry_id", &night.0).1["invoice_id"],
        J::from(by(&inv, "number", "F2").0.as_str())
    );
    assert_eq!(night.1["state"], "approved");
    assert_eq!(seconds.1["state"], "draft");
    let projects = recs(&f.app, "projects_project");
    let platform = by(&projects, "name", "Platform");
    assert_eq!(platform.1["hourly_rate"], 90_000);
    assert_eq!(platform.1["state"], "active");
    let party = recs(&f.app, "party");
    assert_eq!(
        platform.1["customer_id"],
        J::from(by(&party, "name", "Kund Tva").0.as_str())
    );
    assert_eq!(by(&projects, "name", "Old job").1["state"], "done");
    let description = by(&projects, "name", "Old job").1["description"].clone();
    assert!(
        description
            .as_str()
            .unwrap()
            .ends_with("Fixed price: 5000.00 SEK"),
        "{description}"
    );
    assert_eq!(recs(&f.app, "projects_task").len(), 4);
    let text = rep.to_string();
    for want in [
        "1 time entry deleted in OAS",
        "1 time entry with a running timer",
        "1 time entry logged with seconds",
        "1 time entry on an invoice that is not imported yet",
        "1 project(s) have a fixed price",
        "4 time entries equal OAS (331 minutes)",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
    // The real billing command, over the whole month: only the open entry is left to bill.
    for action in ["submit", "approve"] {
        f.app
            .dispatcher
            .call(
                Surface::Cli,
                &admin(),
                &mut Vault::new(),
                &format!("timesheets_entry.{action}"),
                &Value::from_json(&json!({"id": seconds.0})),
            )
            .unwrap();
    }
    let bill = f
        .app
        .dispatcher
        .call(
            Surface::Cli,
            &admin(),
            &mut Vault::new(),
            "time_billing.create_invoice",
            &Value::from_json(
                &json!({"project": "Platform", "from": "2025-07-01", "to": "2025-07-31"}),
            ),
        )
        .unwrap()
        .value
        .to_json();
    assert_eq!(bill["entries"], 1);
    assert_eq!(bill["minutes"], 61);
}

#[test]
fn without_post_the_invoices_and_their_time_wait_and_post_can_follow() {
    let f = work_fix();
    let rep = ok(import(f.destination(), &admin(), &f.oas, &opts(&f.docs)));
    assert!(recs(&f.app, "invoice").is_empty());
    assert!(recs(&f.app, "time_billing").is_empty());
    assert_eq!(recs(&f.app, "timesheets_entry").len(), 2);
    let text = rep.to_string();
    assert!(
        text.contains("3 issued invoice(s) wait for --post"),
        "{text}"
    );
    assert!(
        text.contains("3 time entries on an invoice that is not imported yet"),
        "{text}"
    );
    ok(import(f.destination(), &later(), &f.oas, &post(&f)));
    assert_eq!(recs(&f.app, "invoice").len(), 3);
    // One of them belongs to a project that the first run had finished already.
    assert_eq!(recs(&f.app, "timesheets_entry").len(), 4);
    let projects = recs(&f.app, "projects_project");
    assert_eq!(by(&projects, "name", "Old job").1["state"], "done");
    // And again: nothing new.
    let before = work_counts(&f);
    ok(import(f.destination(), &admin(), &f.oas, &post(&f)));
    ok(import(f.destination(), &admin(), &f.oas, &opts(&f.docs)));
    assert_eq!(work_counts(&f), before, "a re-run must create nothing");
}

#[test]
fn a_dry_run_counts_the_work_and_writes_nothing() {
    let f = work_fix();
    let before = work_counts(&f);
    let o = Options {
        dry_run: true,
        ..post(&f)
    };
    let text = ok(import(f.destination(), &admin(), &f.oas, &o)).to_string();
    assert_eq!(work_counts(&f), before);
    for (table, n) in [
        ("invoice+line", 3),
        ("project", 2),
        ("activity", 4),
        ("time_entry", 4),
    ] {
        let line = text
            .lines()
            .find(|l| l.split_whitespace().next() == Some(table))
            .unwrap_or_else(|| panic!("no {table} in:\n{text}"));
        assert!(line.contains(&format!(" {n} new")), "{line}");
    }
}

#[test]
fn an_invoice_that_changed_or_whose_number_is_taken_is_refused() {
    let f = work_fix();
    // A number that somebody else's record holds.
    let other = f
        .app
        .store
        .insert(
            "invoice",
            [
                ("number".to_string(), Value::text("F2")),
                ("state".to_string(), Value::text("posted")),
            ]
            .into(),
        )
        .unwrap();
    let p = problems(import(f.destination(), &admin(), &f.oas, &post(&f)));
    assert!(p.contains("invoice F2: obop already has an invoice"), "{p}");
    assert_eq!(recs(&f.app, "accounting_move").len(), 0, "nothing written");
    f.app.store.backend().delete("invoice", &other).unwrap();
    ok(import(f.destination(), &admin(), &f.oas, &post(&f)));
    Connection::open(&f.oas)
        .unwrap()
        .execute(
            "UPDATE invoice_line SET unit_price = 95000 WHERE id = 3",
            [],
        )
        .unwrap();
    let p = problems(import(f.destination(), &admin(), &f.oas, &post(&f)));
    assert!(
        p.contains("invoice F2: it was imported, but the file now says something else"),
        "{p}"
    );
}

#[test]
fn a_run_that_stopped_before_an_invoice_was_closed_is_finished_by_the_next() {
    let f = work_fix();
    ok(import(f.destination(), &admin(), &f.oas, &post(&f)));
    let whole = work_counts(&f);
    // Back to where a crash between the lines and the closing batch leaves F2.
    let backend = f.app.store.backend();
    let id = by(&recs(&f.app, "invoice"), "number", "F2").0.clone();
    let patch = [
        ("state".to_string(), J::from("draft")),
        ("number".to_string(), J::Null),
    ];
    backend
        .update("invoice", &id, &patch.into_iter().collect())
        .unwrap();
    backend.delete(ORIGINAL_MODEL, &id).unwrap();
    for (l, r) in recs(&f.app, "invoice_line") {
        if r["invoice_id"] == id.as_str() {
            backend.delete("invoice_line", &l).unwrap();
        }
    }
    ok(import(f.destination(), &later(), &f.oas, &post(&f)));
    assert_eq!(work_counts(&f), whole);
    assert_eq!(
        by(&recs(&f.app, "invoice"), "number", "F2").1["state"],
        "posted"
    );
}

#[test]
fn time_freed_by_a_later_credit_note_in_oas_is_freed_in_obop() {
    let f = work_fix();
    ok(import(f.destination(), &admin(), &f.oas, &post(&f)));
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch(
            "INSERT INTO invoice(id, series, number, customer_id, status, issue_date, due_date, vat_rate) VALUES
               (5, 'K', 2, 2, 'issued', '2025-08-01', '2025-08-01', 25);
             INSERT INTO invoice_line VALUES (5, 5, 'Development', 150, 'h', 90000), (6, 5, 'Licences', 200, 'st', 10000);
             INSERT INTO invoice_credit VALUES (5, 4);
             DELETE FROM invoiced_entry WHERE invoice_id = 4;",
        )
        .unwrap();
    let rep = ok(import(f.destination(), &later(), &f.oas, &post(&f)));
    assert!(recs(&f.app, "time_billing").is_empty(), "{rep}");
    assert!(
        rep.to_string().contains("2 freed from a credited one"),
        "{rep}"
    );
    assert_eq!(recs(&f.app, "invoice_credit").len(), 2);
}

#[test]
fn a_later_run_fills_in_what_an_earlier_import_left_off_its_invoices() {
    let f = work_fix();
    ok(import(f.destination(), &admin(), &f.oas, &post(&f)));
    let inv = recs(&f.app, "invoice");
    let (f2, k1) = (by(&inv, "number", "F2"), by(&inv, "number", "K1"));
    let billed = recs(&f.app, "time_billing");
    // As an earlier version left them; and one billed entry is linked to an invoice that is gone.
    f.app
        .store
        .backend()
        .apply(&[
            Op::Merge {
                model: "invoice".into(),
                id: f2.0.clone(),
                patch: patch(json!({"customer_name": null, "customer_tax_id": null})),
            },
            Op::Merge {
                model: "invoice".into(),
                id: k1.0.clone(),
                patch: patch(json!({"credit_of": null})),
            },
            Op::Merge {
                model: "time_billing".into(),
                id: billed[0].0.clone(),
                patch: patch(json!({"invoice_id": "no-such-invoice"})),
            },
        ])
        .unwrap();
    let rep = ok(import(f.destination(), &later(), &f.oas, &post(&f)));
    let inv = recs(&f.app, "invoice");
    assert_eq!(
        by(&inv, "number", "F2").1["customer_name"],
        "Kund Tva AB (as printed)",
        "{rep}"
    );
    assert_eq!(
        by(&inv, "number", "F2").1["customer_tax_id"],
        "SE000000000001"
    );
    assert_eq!(
        by(&inv, "number", "K1").1["credit_of"],
        J::from(by(&inv, "number", "F1").0.as_str())
    );
    let mut now = recs(&f.app, "time_billing");
    let mut before = billed.clone();
    now.sort_by(|a, b| a.0.cmp(&b.0));
    before.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(now, before, "{rep}");
    assert!(!rep.to_string().contains("freed from"), "{rep}");
}

fn run(f: &Fix, command: &str, input: J) -> J {
    f.app
        .dispatcher
        .call(
            Surface::Cli,
            &admin(),
            &mut Vault::new(),
            command,
            &Value::from_json(&input),
        )
        .unwrap_or_else(|e| panic!("{command}: {e:?}"))
        .value
        .to_json()
}

#[test]
fn bank_matching_never_offers_an_imported_credit_note() {
    let f = work_fix();
    ok(import(f.destination(), &admin(), &f.oas, &post(&f)));
    let inv = recs(&f.app, "invoice");
    let k1 = by(&inv, "number", "K1").0.clone();
    let moves = recs(&f.app, "accounting_move");
    let a3 = by(&moves, "reference", "A3").0.clone();
    // What K1's entry debits is what a payment of it would have to equal.
    let amount: i64 = recs(&f.app, "accounting_move_line")
        .iter()
        .filter(|(_, l)| l["move_id"] == a3.as_str())
        .map(|(_, l)| l["debit"].as_i64().unwrap())
        .sum();
    assert!(amount > 0);
    let accounts = recs(&f.app, "accounting_account");
    let bank = by(&accounts, "code", "1001").0.clone();
    let journal = run(
        &f,
        "accounting_journal.create",
        json!({"name": "Bank", "code": "BANK", "kind": "bank", "default_account_id": bank}),
    )["id"]
        .clone();
    let line = run(
        &f,
        "accounting_bank_statement_line.create",
        json!({"journal_id": journal, "date": "2025-08-01", "label": "Payment K1",
               "amount": amount, "state": "unmatched"}),
    )["id"]
        .clone();
    let suggested = run(&f, "bank_matching.suggest", json!({}));
    assert!(
        !suggested.to_string().contains(&k1),
        "the credit note is offered: {suggested}"
    );
    let answer = f.app.dispatcher.call(
        Surface::Cli,
        &admin(),
        &mut Vault::new(),
        "bank_matching.book",
        &Value::from_json(&json!({"bank_line": line, "invoice": "K1", "dry_run": true})),
    );
    let Err(refused) = answer else {
        panic!("a credit note is not paid by money in");
    };
    assert!(
        format!("{refused:?}").contains("credit note"),
        "{refused:?}"
    );
}

/// The credit link that obop made of the invoice record `original`: its id is that of the original.
fn own_credit(f: &Fix, original: &str) -> Rec {
    recs(&f.app, "invoice_credit")
        .into_iter()
        .find(|(id, l)| id == original && l["original_id"] == original)
        .unwrap_or_else(|| panic!("no credit made in obop of {original}"))
}

#[test]
fn a_credit_in_the_file_does_not_come_on_top_of_one_made_in_obop() {
    for posted in [false, true] {
        let f = work_fix();
        let c = Connection::open(&f.oas).unwrap();
        // K1 is not issued yet at the first run.
        c.execute_batch(
            "DELETE FROM invoice_credit WHERE credit_id = 3;
             CREATE TABLE later AS SELECT * FROM invoice WHERE id = 3;
             DELETE FROM invoice WHERE id = 3;",
        )
        .unwrap();
        ok(import(f.destination(), &admin(), &f.oas, &post(&f)));
        let f1 = by(&recs(&f.app, "invoice"), "number", "F1").0.clone();
        run(&f, "invoice_credit.create", json!({"invoice": "F1"}));
        let (_, own) = own_credit(&f, &f1);
        if posted {
            run(&f, "invoice.post", json!({"id": own["credit_invoice_id"]}));
            run(&f, "accounting_move.post", json!({"id": own["move_id"]}));
        }
        let moves = recs(&f.app, "accounting_move");
        let a2 = by(&moves, "reference", "A2").0.clone();
        let marks = |f: &Fix| {
            let mut v: Vec<(String, J)> = recs(&f.app, "accounting_move_line")
                .into_iter()
                .filter(|(_, l)| l["move_id"] == a2.as_str())
                .map(|(id, l)| (id, l["credited_by_line_id"].clone()))
                .collect();
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        };
        let taken = marks(&f);
        c.execute_batch(
            "INSERT INTO invoice SELECT * FROM later; INSERT INTO invoice_credit VALUES (3, 1);",
        )
        .unwrap();
        if posted {
            // A posted credit note cannot be cancelled: said, and imported.
            let text = ok(import(f.destination(), &later(), &f.oas, &post(&f))).to_string();
            assert!(text.contains("the sale is taken back twice"), "{text}");
            assert_eq!(marks(&f), taken, "obop's credit keeps its items");
            // Once its entry is taken out of the books, nothing is said of it.
            run(&f, "accounting_move.reverse", json!({"id": own["move_id"]}));
            let moves = recs(&f.app, "accounting_move");
            let number = moves
                .iter()
                .find(|m| m.0 == own["move_id"].as_str().unwrap())
                .unwrap()
                .1["number"]
                .clone();
            let opposite = by(&moves, "reference", number.as_str().unwrap()).0.clone();
            run(&f, "accounting_move.post", json!({"id": opposite}));
            let dry = Options {
                dry_run: true,
                ..post(&f)
            };
            let text = ok(import(f.destination(), &admin(), &f.oas, &dry)).to_string();
            assert!(!text.contains("the sale is taken back twice"), "{text}");
            continue;
        }
        let before = work_counts(&f);
        let p = problems(import(f.destination(), &later(), &f.oas, &post(&f)));
        assert!(p.contains("obop has credited F1 itself"), "{p}");
        assert_eq!(work_counts(&f), before, "nothing written");
        run(
            &f,
            "invoice.cancel",
            json!({"id": own["credit_invoice_id"]}),
        );
        ok(import(f.destination(), &later(), &f.oas, &post(&f)));
        assert_eq!(recs(&f.app, "invoice_credit").len(), 1);
        offset(&f, "A2", "A3");
    }
}

#[test]
fn time_freed_by_a_credit_made_in_obop_is_not_billed_again_by_a_rerun() {
    let f = work_fix();
    ok(import(f.destination(), &admin(), &f.oas, &post(&f)));
    let f2 = by(&recs(&f.app, "invoice"), "number", "F2").0.clone();
    assert_eq!(recs(&f.app, "time_billing").len(), 2);
    let accounts = recs(&f.app, "accounting_account");
    let vat = by(&accounts, "code", "2002").0.clone();
    run(
        &f,
        "accounting_tax.create",
        json!({"name": "Test tax", "rate_bp": 2500, "scope": "sales", "tax_account_id": vat}),
    );
    run(
        &f,
        "invoice_posting.create_move",
        json!({"invoice": "F2", "journal": "A", "receivable_account": "1002",
               "revenue_account": "3001", "tax": "Test tax", "date": "2025-07-31"}),
    );
    run(&f, "invoice_credit.create", json!({"invoice": "F2"}));
    assert!(recs(&f.app, "time_billing").is_empty());
    // With and without --post: the time stays free.
    for o in [post(&f), opts(&f.docs)] {
        let text = ok(import(f.destination(), &later(), &f.oas, &o)).to_string();
        assert!(recs(&f.app, "time_billing").is_empty(), "{text}");
        assert!(
            text.contains("2 time entries of an invoice that was credited in obop"),
            "{text}"
        );
    }
    // Billed anew, with the entry that was never billed, the links stay where the user put them.
    let time = recs(&f.app, "timesheets_entry");
    for action in ["submit", "approve"] {
        run(
            &f,
            &format!("timesheets_entry.{action}"),
            json!({"id": entry(&time, 2).0}),
        );
    }
    let bill = run(
        &f,
        "time_billing.create_invoice",
        json!({"project": "Platform", "from": "2025-07-01", "to": "2025-07-31"}),
    );
    assert_eq!(bill["entries"], 2);
    let billed = recs(&f.app, "time_billing");
    assert!(billed.iter().all(|(_, l)| l["invoice_id"] != f2.as_str()));
    let text = ok(import(
        f.destination(),
        &Principal::user("root-third", &[ADMIN_GROUP]),
        &f.oas,
        &post(&f),
    ))
    .to_string();
    assert_eq!(recs(&f.app, "time_billing"), billed, "{text}");
}

fn patch(v: J) -> serde_json::Map<String, J> {
    v.as_object().unwrap().clone()
}

#[test]
fn a_voucher_that_comes_after_its_invoice_is_linked_by_the_next_run() {
    let f = work_fix();
    let c = Connection::open(&f.oas).unwrap();
    // OAS approved the ledger draft of K1 only after the first run.
    c.execute_batch(
        "CREATE TABLE later AS SELECT * FROM voucher WHERE id = 3;
         CREATE TABLE later_entry AS SELECT * FROM entry WHERE voucher_id = 3;
         DELETE FROM entry WHERE voucher_id = 3;
         DELETE FROM voucher WHERE id = 3;",
    )
    .unwrap();
    let rep = ok(import(f.destination(), &admin(), &f.oas, &post(&f)));
    let text = rep.to_string();
    assert!(
        text.contains("without a journal entry: F2")
            && text.contains("enter the reversal as an entry of your own: K1"),
        "{text}"
    );
    assert_eq!(recs(&f.app, "invoice_posting").len(), 1);
    c.execute_batch(
        "INSERT INTO voucher SELECT * FROM later; INSERT INTO entry SELECT * FROM later_entry;
         DROP TABLE later; DROP TABLE later_entry;",
    )
    .unwrap();
    ok(import(f.destination(), &later(), &f.oas, &post(&f)));
    let inv = recs(&f.app, "invoice");
    let k1 = &by(&inv, "number", "K1").0;
    let moves = recs(&f.app, "accounting_move");
    let want = J::from(by(&moves, "reference", "A3").0.as_str());
    let links = recs(&f.app, "invoice_posting");
    assert_eq!(links.len(), 2);
    assert_eq!(by(&links, "invoice_id", k1).1["move_id"], want);
    let credit = recs(&f.app, "invoice_credit");
    assert_eq!(by(&credit, "credit_invoice_id", k1).1["move_id"], want);
    offset(&f, "A2", "A3");
}
