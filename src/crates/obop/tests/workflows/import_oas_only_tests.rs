//! `--only invoices,drafts` of the OAS importer, into an instance that got its books by another
//! route: the accounts and approved vouchers by an SIE import (posted, with the OAS series and
//! number as reference), the company and the customers by `bulk_create`, projects and time by
//! their commands. Only the issued invoices and the unapproved drafts are missing. Invented data:
//! the sample file of the draft tests, with two billed time entries.

use crate::app::App;
use crate::import_oas_draft_tests::{approve, credit_f2, draft_fix};
use crate::import_oas_tests::{Fix, admin, ok, problems, recs};
use obop_commands::{ADMIN_GROUP, Principal, Surface, Value, Vault};
use obop_finance::sie;
use obop_import_oas::{Only, Options, import};
use obop_pkg::{Bundled, Marketplace};
use obop_sie::{Account, AccountKind, Date, Line, SieFile, Voucher};
use rusqlite::Connection;
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

type Rec = serde_json::Map<String, J>;
type Snapshot = BTreeMap<&'static str, BTreeMap<String, Rec>>;

const MODELS: &[&str] = &[
    "accounting_account",
    "accounting_journal",
    "accounting_move",
    "accounting_move_line",
    "accounting_se_company",
    "party",
    "projects_project",
    "projects_task",
    "timesheets_entry",
    "time_billing",
    "documents_document",
    "invoice",
    "invoice_line",
    "invoice_posting",
    "invoice_credit",
    "oas_invoice_original",
    "import_map",
    "oas_import_run",
    "sequence_counter",
];

fn snapshot(app: &App) -> Snapshot {
    MODELS
        .iter()
        .map(|m| (*m, recs(app, m).into_iter().collect()))
        .collect()
}

/// How many records each model has more than before, and that none of the old ones changed.
fn added(before: &Snapshot, after: &Snapshot) -> BTreeMap<&'static str, usize> {
    for (model, rows) in before {
        for (id, rec) in rows {
            assert_eq!(after[model].get(id), Some(rec), "{model} {id} changed");
        }
    }
    after
        .iter()
        .map(|(m, rows)| (*m, rows.len() - before[m].len()))
        .filter(|(_, n)| *n > 0)
        .collect()
}

/// Debit and credit per account code over the lines of the posted and reversed entries.
fn balance(app: &App) -> BTreeMap<String, (i64, i64)> {
    let code: BTreeMap<String, String> = recs(app, "accounting_account")
        .into_iter()
        .map(|(id, f)| (id, f["code"].as_str().unwrap().to_string()))
        .collect();
    let posted: Vec<String> = recs(app, "accounting_move")
        .into_iter()
        .filter(|(_, m)| matches!(m["state"].as_str(), Some("posted" | "reversed")))
        .map(|(id, _)| id)
        .collect();
    let mut out: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for (_, l) in recs(app, "accounting_move_line") {
        if !posted.iter().any(|m| l["move_id"] == m.as_str()) {
            continue;
        }
        let sums = out
            .entry(code[l["account_id"].as_str().unwrap()].clone())
            .or_default();
        sums.0 += l["debit"].as_i64().unwrap();
        sums.1 += l["credit"].as_i64().unwrap();
    }
    out
}

/// The one record of `model` whose `field` is `value`, as (id, record).
fn by(app: &App, model: &str, field: &str, value: &str) -> (String, Rec) {
    recs(app, model)
        .into_iter()
        .find(|(_, r)| r.get(field).and_then(J::as_str) == Some(value))
        .unwrap_or_else(|| panic!("no {model} with {field} {value}"))
}

/// The entry an imported invoice is linked to.
fn link_of(app: &App, number: &str) -> Option<String> {
    let invoice = by(app, "invoice", "number", number).0;
    recs(app, "invoice_posting")
        .into_iter()
        .find(|(_, l)| l["invoice_id"] == invoice.as_str())
        .map(|(_, l)| l["move_id"].as_str().unwrap().to_string())
}

fn call(app: &App, p: &Principal, command: &str, input: J) -> J {
    app.dispatcher
        .call(
            Surface::Cli,
            p,
            &mut Vault::new(),
            command,
            &Value::from_json(&input),
        )
        .unwrap_or_else(|e| panic!("{command}: {e:?}"))
        .value
        .to_json()
}

fn id_of(made: &J) -> String {
    made["id"].as_str().unwrap().to_string()
}

/// Whoever loads the books, so that the bulk calls of a run are counted apart from the setup.
fn loader() -> Principal {
    Principal::user("root-books", &[ADMIN_GROUP])
}

/// Further runs of the importer: the limit of bulk calls a minute is per person.
fn another(name: &str) -> Principal {
    Principal::user(name, &[ADMIN_GROUP])
}

fn only(parts: Only, post: bool) -> Options {
    Options {
        only: Some(parts),
        post,
        ..Options::default()
    }
}

type Booked = (
    &'static str,
    &'static str,
    (u8, u8),
    &'static str,
    &'static [(u32, i64)],
);

/// The approved vouchers of the sample file.
const BOOKED: [Booked; 4] = [
    (
        "A",
        "1",
        (1, 10),
        "Start capital",
        &[(1001, 10_000_000), (2001, -10_000_000)],
    ),
    (
        "A",
        "2",
        (2, 3),
        "Faktura F1 Kund Ett",
        &[(1002, 1_250_000), (3001, -1_000_000), (2002, -250_000)],
    ),
    (
        "A",
        "3",
        (2, 4),
        "Kreditfaktura K1 Kund Ett",
        &[(1002, -1_250_000), (3001, 1_000_000), (2002, 250_000)],
    ),
    (
        "B",
        "1",
        (3, 1),
        "Office costs",
        &[(4001, 80_000), (1001, -80_000)],
    ),
];

/// Load vouchers the way the books are loaded: a SIE file of the accounts that the vouchers of the
/// sample use (not the interest account 8001, which none does), imported and posted.
fn load_books(app: &App, vouchers: &[Booked]) {
    load_vouchers(app, vouchers, true);
}

/// `load_books`, with the entries left as drafts when `post` is false.
fn load_vouchers(app: &App, vouchers: &[Booked], post: bool) {
    let day = |month, day| Date::new(2025, month, day).unwrap();
    let mut file = SieFile::new("Testbolaget AB", day(1, 1), day(12, 31));
    file.company.org_number = Some("556000-0000".into());
    for (number, name, kind) in [
        (1001, "Test bank", AccountKind::Asset),
        (1002, "Test receivable", AccountKind::Asset),
        (2001, "Test equity", AccountKind::Liability),
        (2002, "Test payable", AccountKind::Liability),
        (3001, "Test sales", AccountKind::Income),
        (4001, "Test costs", AccountKind::Cost),
    ] {
        file.accounts.push(Account {
            number,
            name: name.into(),
            kind: Some(kind),
        });
    }
    file.vouchers = vouchers
        .iter()
        .map(|(series, number, (month, d), text, lines)| Voucher {
            series: (*series).into(),
            number: (*number).into(),
            date: day(*month, *d),
            text: (*text).into(),
            registered: None,
            signed: None,
            lines: lines
                .iter()
                .map(|(account, amount)| Line::new(*account, *amount, None))
                .collect(),
        })
        .collect();
    let env = sie::Env {
        d: &app.dispatcher,
        store: &app.store,
    };
    let options = sie::import::Options {
        post,
        default_account_types: true,
        ..sie::import::Options::default()
    };
    sie::import::import(env, &loader(), &obop_sie::export(&file), &options)
        .unwrap_or_else(|r| panic!("SIE import failed:\n{r}"));
}

/// The instance of the task: books, company, customers, projects and time are there; the issued
/// invoices and the unapproved drafts are not. `customers` are the parties that were loaded.
fn loaded(customers: &[&str]) -> Fix {
    loaded_with(customers, &BOOKED)
}

/// `loaded`, with `vouchers` as the books.
fn loaded_with(customers: &[&str], vouchers: &[Booked]) -> Fix {
    let f = draft_fix();
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch("INSERT INTO invoiced_entry VALUES (1, 1), (2, 1);")
        .unwrap();
    let app = &f.app;
    app.dispatcher.set_currency("SEK").unwrap();
    for id in ["projects", "timesheets"] {
        app.installer
            .install(&Bundled.fetch(id).unwrap(), "marketplace", "test")
            .unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    load_books(app, vouchers);
    let p = loader();
    call(
        app,
        &p,
        "accounting_se_company.bulk_create",
        json!({"rows": [{"name": "Testbolaget AB", "org_number": "556000-0000",
                         "fiscal_year_start_month": 1, "vat_period": "quarterly", "currency": "SEK"}],
               "source": {"system": "another-route", "table": "company", "ids": ["1"]}}),
    );
    let ids: Vec<String> = (1..=customers.len()).map(|n| format!("c{n}")).collect();
    call(
        app,
        &p,
        "party.bulk_create",
        json!({"rows": customers.iter().map(|n| json!({"name": n})).collect::<Vec<_>>(),
               "source": {"system": "another-route", "table": "customer", "ids": ids}}),
    );
    let project = id_of(&call(
        app,
        &p,
        "projects_project.create",
        json!({"name": "Platform"}),
    ));
    call(app, &p, "projects_project.start", json!({"id": project}));
    let task = id_of(&call(
        app,
        &p,
        "projects_task.create",
        json!({"title": "building", "project_id": project}),
    ));
    for (day, minutes) in [("2025-07-02", 90), ("2025-07-03", 61)] {
        call(
            app,
            &p,
            "timesheets_entry.create",
            json!({"task_id": task, "worker": "root-books", "worked_on": day,
                   "minutes": minutes, "billable": true, "description": "work"}),
        );
    }
    f
}

/// New, matched and already imported of the row `from` of a report.
fn row(report: &str, from: &str) -> Option<(usize, usize, usize)> {
    let line = report
        .lines()
        .find(|l| l.contains("->") && l.trim_start().starts_with(&format!("{from} ")))?;
    let mut numbers = line
        .split("->")
        .nth(1)?
        .split_whitespace()
        .filter_map(|w| w.parse().ok());
    Some((numbers.next()?, numbers.next()?, numbers.next()?))
}

fn count(app: &App, model: &str) -> usize {
    recs(app, model).len()
}

#[test]
fn a_dry_run_says_what_it_would_add_and_leaves_out_and_writes_nothing() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let before = snapshot(&f.app);
    let dry = Options {
        dry_run: true,
        ..only(Only::InvoicesAndDrafts, true)
    };
    let text = ok(import(f.destination(), &admin(), &f.oas, &dry)).to_string();
    assert_eq!(snapshot(&f.app), before, "a dry run must write nothing");
    for want in [
        "OAS import --only invoices,drafts (dry run, nothing written): ",
        "imported (would create):",
        "left out by --only: no voucher is written, the books must be in obop already",
        "left out by --only: accounts are matched by code, none is created",
        "left out by --only: no projects or time",
        "left out by --only: billed time is not linked to its invoice",
        "left out by --only: no receipts",
        "the sale of 1 invoice(s) is in obop already, as the entry of its voucher",
        "and a run with --post links the invoice to it: F1 (voucher A2)",
        "tracked time is not linked to the invoices",
        "OAS billed 2 time entries on them",
        "the posted entries in obop add up to the trial balance of OAS",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    assert!(!text.contains("whose entry obop does not hold"), "{text}");
    assert!(!text.contains("account type mapping"), "{text}");
    assert_eq!(row(&text, "customer"), Some((0, 2, 0)), "{text}");
    assert_eq!(row(&text, "draft journal"), Some((1, 0, 0)), "{text}");
    assert_eq!(row(&text, "draft+draft_line"), Some((3, 0, 0)), "{text}");
    assert_eq!(row(&text, "invoice+line"), Some((4, 0, 0)), "{text}");
    for none in [
        "company",
        "account",
        "voucher series",
        "voucher+entry",
        "document",
        "project",
        "activity",
        "time_entry",
    ] {
        assert_eq!(row(&text, none), None, "{none}: {text}");
    }
}

#[test]
fn it_adds_the_invoices_and_drafts_alone_and_a_second_run_adds_nothing() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    let before = snapshot(app);
    let books = balance(app);
    let report = ok(import(
        f.destination(),
        &admin(),
        &f.oas,
        &only(Only::InvoicesAndDrafts, true),
    ));
    let after = snapshot(app);
    assert_eq!(
        added(&before, &after),
        BTreeMap::from([
            ("accounting_journal", 1),
            ("accounting_move", 3),
            ("accounting_move_line", 8),
            ("invoice", 4),
            ("invoice_line", 4),
            ("invoice_posting", 3),
            ("invoice_credit", 1),
            ("oas_invoice_original", 4),
            // Four invoices, three drafts, their journal and the two matched customers.
            ("import_map", 10),
        ]),
        "{report}"
    );
    assert_eq!(balance(app), books, "nothing is booked");
    for (number, customer) in [
        ("F1", "Kund Ett"),
        ("F2", "Kund Tva"),
        ("F3", "Kund Tva"),
        ("K2", "Kund Tva"),
    ] {
        let (_, invoice) = by(app, "invoice", "number", number);
        assert_eq!(invoice["state"], "posted");
        assert_eq!(
            invoice["party_id"],
            by(app, "party", "name", customer).0.as_str()
        );
    }
    // The drafts are draft entries of their own journal; the invoices with a draft are linked to
    // it, F1 to the entry of its voucher that obop holds, and F3 (a rejected draft) to nothing.
    let journal = by(app, "accounting_journal", "code", "OASDRAFT").0;
    let entry = |reference: &str| {
        let (id, m) = by(app, "accounting_move", "reference", reference);
        assert_eq!(m["state"], "draft");
        assert_eq!(m["journal_id"], journal.as_str());
        id
    };
    let a2 = by(app, "accounting_move", "reference", "A2").0;
    assert_eq!(link_of(app, "F1"), Some(a2));
    assert_eq!(link_of(app, "F2"), Some(entry("OAS-DRAFT-1")));
    assert_eq!(link_of(app, "F3"), None);
    assert_eq!(link_of(app, "K2"), Some(entry("OAS-DRAFT-3")));
    let credit = &recs(app, "invoice_credit")[0].1;
    assert_eq!(credit["move_id"], entry("OAS-DRAFT-3").as_str());
    assert_eq!(
        credit["original_id"],
        by(app, "invoice", "number", "F3").0.as_str()
    );
    let verified = report.verified.clone().unwrap();
    assert!(
        verified.contains("4 invoice(s) equal OAS")
            && verified.contains("3 unapproved draft(s)")
            && !verified.contains("time entr"),
        "{verified}"
    );
    assert!(
        report
            .to_string()
            .contains("the posted entries in obop add up to the trial balance of OAS"),
        "{report}"
    );

    let second = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &only(Only::InvoicesAndDrafts, true),
    ))
    .to_string();
    assert_eq!(snapshot(app), after, "a second run adds nothing: {second}");
    assert_eq!(row(&second, "customer"), Some((0, 0, 2)), "{second}");
    assert_eq!(row(&second, "draft journal"), Some((0, 0, 1)), "{second}");
    assert_eq!(
        row(&second, "draft+draft_line"),
        Some((0, 0, 3)),
        "{second}"
    );
    assert_eq!(row(&second, "invoice+line"), Some((0, 0, 4)), "{second}");
}

/// F1 and its credit note K1 are both booked in the books, so both are linked to their entries and
/// the credit's lines take back the invoice's, as after a full run.
#[test]
fn a_credited_invoice_is_linked_to_its_entries_and_neither_stays_open() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch(
            "INSERT INTO invoice(id, series, number, customer_id, status, issue_date, due_date, vat_rate)
               VALUES (3, 'K', 1, 1, 'issued', '2025-02-04', '2025-02-04', 25);
             INSERT INTO invoice_line VALUES (3, 3, 'Consulting', 1000, 'h', 100000);
             INSERT INTO invoice_credit VALUES (3, 1);",
        )
        .unwrap();
    let books = balance(app);
    let text = ok(import(
        f.destination(),
        &admin(),
        &f.oas,
        &only(Only::Invoices, true),
    ))
    .to_string();
    assert!(
        text.contains("the sale of 2 invoice(s) is in obop already")
            && text.contains("F1 (voucher A2)")
            && text.contains("K1 (voucher A3)"),
        "{text}"
    );
    assert_eq!(balance(app), books, "nothing is booked");
    let entry = |reference| by(app, "accounting_move", "reference", reference).0;
    assert_eq!(link_of(app, "F1"), Some(entry("A2")));
    assert_eq!(link_of(app, "K1"), Some(entry("A3")));
    let receivable = by(app, "accounting_account", "code", "1002").0;
    let item = |reference| {
        let mv = entry(reference);
        recs(app, "accounting_move_line")
            .into_iter()
            .find(|(_, l)| l["move_id"] == mv.as_str() && l["account_id"] == receivable.as_str())
            .unwrap()
    };
    let (sold, sale) = item("A2");
    let (taken, credit) = item("A3");
    assert_eq!(sale["credited_by_line_id"], taken.as_str());
    assert_eq!(credit["settles_line_id"], sold.as_str());
    let after = snapshot(app);
    let text = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &only(Only::Invoices, true),
    ))
    .to_string();
    assert_eq!(snapshot(app), after, "a second run adds nothing: {text}");
}

/// Books that hold A2 with other lines, or not at all: F1 gets no link, and the report warns that
/// obop will offer to book it.
#[test]
fn an_invoice_whose_voucher_entry_differs_is_not_linked_and_the_report_warns() {
    let other: [Booked; 3] = [
        BOOKED[0],
        (
            "A",
            "2",
            (2, 3),
            "Faktura F1 Kund Ett",
            &[(1002, 1_000_000), (3001, -1_000_000)],
        ),
        BOOKED[3],
    ];
    for (vouchers, warning, also) in [
        (
            &other[..],
            "WARNING: 1 invoice(s) are booked in OAS by a voucher that obop holds another way",
            "check the books before anything else",
        ),
        (
            &[BOOKED[0], BOOKED[3]][..],
            "WARNING: 1 invoice(s) are booked in OAS by a voucher whose entry obop does not hold",
            "Book to ledger",
        ),
    ] {
        let f = loaded_with(&["Kund Ett", "Kund Tva"], vouchers);
        let app = &f.app;
        let text = ok(import(
            f.destination(),
            &admin(),
            &f.oas,
            &only(Only::Invoices, true),
        ))
        .to_string();
        assert!(
            text.contains(warning)
                && text.contains(also)
                && !text.contains("is in obop already, as the entry of its voucher"),
            "{text}"
        );
        assert_eq!(link_of(app, "F1"), None);
    }
}

#[test]
fn a_draft_on_an_account_obop_lacks_stops_the_run_and_writes_nothing() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    // A draft on the interest account, which no voucher uses, so the books never made it.
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch(
            "INSERT INTO draft VALUES (4, '2025-06-05', 'Interest', 'Testbank', 'agent', '2025-06-05T08:00:00Z');
             INSERT INTO draft_line(draft_id, account, debit, credit) VALUES (4, 1001, 700, 0), (4, 8001, 0, 700);",
        )
        .unwrap();
    let before = snapshot(app);
    for dry_run in [true, false] {
        let options = Options {
            dry_run,
            ..only(Only::InvoicesAndDrafts, true)
        };
        let text = problems(import(f.destination(), &admin(), &f.oas, &options));
        assert!(
            text.contains(
                "obop has no account with code 8001 (needed by the lines of OAS draft(s) 4)"
            ) && text.contains("Import the books first"),
            "{text}"
        );
        assert_eq!(snapshot(app), before);
    }
    // The books get the account, and the same run goes through.
    call(
        app,
        &loader(),
        "accounting_account.create",
        json!({"code": "8001", "name": "Test interest", "account_type": "income_other"}),
    );
    let report = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &only(Only::InvoicesAndDrafts, true),
    ))
    .to_string();
    assert_eq!(
        row(&report, "draft+draft_line"),
        Some((4, 0, 0)),
        "{report}"
    );
}

#[test]
fn without_post_the_invoices_and_their_parties_wait() {
    let f = loaded(&["Kund Ett"]);
    let app = &f.app;
    let before = snapshot(app);
    let text = ok(import(
        f.destination(),
        &admin(),
        &f.oas,
        &only(Only::Invoices, false),
    ))
    .to_string();
    assert_eq!(snapshot(app), before, "{text}");
    assert!(
        text.contains("4 issued invoice(s) wait for --post")
            && text.contains("2 customer(s) of invoices that wait for --post")
            && text.contains("left out by --only (add drafts to the list)"),
        "{text}"
    );
    assert_eq!(row(&text, "draft+draft_line"), None, "{text}");
}

#[test]
fn a_customer_without_a_party_is_made_and_one_without_invoices_is_not() {
    let f = loaded(&["Kund Ett"]);
    let app = &f.app;
    Connection::open(&f.oas)
        .unwrap()
        .execute(
            "INSERT INTO customer(id, name, created_at) VALUES (3, 'Kund Tre', '2025-01-03')",
            [],
        )
        .unwrap();
    let text = ok(import(
        f.destination(),
        &admin(),
        &f.oas,
        &only(Only::Invoices, true),
    ))
    .to_string();
    assert_eq!(row(&text, "customer"), Some((1, 1, 0)), "{text}");
    assert!(
        text.contains("--only takes only the customers of the issued invoices"),
        "{text}"
    );
    let mut names: Vec<String> = recs(app, "party")
        .iter()
        .map(|(_, p)| p["name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    assert_eq!(names, ["Kund Ett", "Kund Tva"]);
    let (_, made) = by(app, "party", "name", "Kund Tva");
    assert!(
        made["notes"]
            .as_str()
            .unwrap()
            .contains("Imported from OAS customer 2")
    );
    assert_eq!(count(app, "invoice"), 4);
}

#[test]
fn a_name_that_two_parties_have_stops_the_invoices_but_not_the_drafts() {
    let f = loaded(&["Kund Ett", "Kund Tva", "Kund Tva"]);
    let app = &f.app;
    // Without --post the invoices wait, so the name is only mentioned and the drafts go in.
    let text = ok(import(
        f.destination(),
        &admin(),
        &f.oas,
        &only(Only::InvoicesAndDrafts, false),
    ))
    .to_string();
    assert!(
        text.contains("more than one party or OAS customer is named Kund Tva"),
        "{text}"
    );
    assert_eq!(count(app, "invoice"), 0);
    assert_eq!(count(app, "party"), 3);
    assert_eq!(
        by(app, "accounting_move", "reference", "OAS-DRAFT-1").1["state"],
        "draft"
    );

    let before = snapshot(app);
    let refused = problems(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &only(Only::InvoicesAndDrafts, true),
    ));
    assert!(refused.contains("is named Kund Tva"), "{refused}");
    assert_eq!(snapshot(app), before);

    let extra = by(app, "party", "name", "Kund Tva").0;
    call(
        app,
        &loader(),
        "party.update",
        json!({"id": extra, "name": "Kund Tva gammal"}),
    );
    ok(import(
        f.destination(),
        &another("root-third"),
        &f.oas,
        &only(Only::InvoicesAndDrafts, true),
    ));
    let (_, f2) = by(app, "invoice", "number", "F2");
    assert_eq!(
        f2["party_id"],
        by(app, "party", "name", "Kund Tva").0.as_str()
    );
    assert_eq!(
        link_of(app, "F2"),
        Some(by(app, "accounting_move", "reference", "OAS-DRAFT-1").0)
    );
}

#[test]
fn the_parts_can_come_one_at_a_time_and_a_later_run_links_them() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    ok(import(
        f.destination(),
        &admin(),
        &f.oas,
        &only(Only::Invoices, true),
    ));
    assert_eq!(link_of(app, "F2"), None);
    assert_eq!(count(app, "accounting_move"), BOOKED.len(), "no drafts yet");
    let parties = count(app, "party");

    let text = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &only(Only::Drafts, true),
    ))
    .to_string();
    assert!(
        text.contains("--post has no effect with --only drafts")
            && text.contains("not linked to the draft entry of their sale")
            && text.contains("do not book them in obop: F2, K2"),
        "{text}"
    );
    assert_eq!(row(&text, "draft+draft_line"), Some((3, 0, 0)), "{text}");
    assert_eq!(row(&text, "customer"), None, "{text}");
    assert_eq!(row(&text, "invoice+line"), None, "{text}");
    assert_eq!(link_of(app, "F2"), None, "invoices are not in the list");
    assert_eq!(count(app, "party"), parties);

    ok(import(
        f.destination(),
        &another("root-third"),
        &f.oas,
        &only(Only::InvoicesAndDrafts, true),
    ));
    let entry = |reference| by(app, "accounting_move", "reference", reference).0;
    assert_eq!(link_of(app, "F2"), Some(entry("OAS-DRAFT-1")));
    assert_eq!(link_of(app, "K2"), Some(entry("OAS-DRAFT-3")));
    assert_eq!(count(app, "invoice"), 4);
}

#[test]
fn a_carried_draft_that_oas_approved_is_not_taken_over() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    ok(import(
        f.destination(),
        &admin(),
        &f.oas,
        &only(Only::Drafts, false),
    ));
    // OAS approves the bank fee as A4; the books do not have it yet.
    approve(&f, 2);
    let text = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &only(Only::Drafts, false),
    ))
    .to_string();
    assert!(
        text.contains("OAS draft 2 was approved in OAS as voucher A4; obop has no voucher A4")
            && text.contains("do NOT add up to the trial balance of OAS: 2 account(s) differ"),
        "{text}"
    );
    // The books get A4: the entry of the draft is to be cancelled, and nothing is changed here.
    load_books(
        app,
        &[("A", "4", (6, 2), "Bank fee", &[(4001, 500), (1001, -500)])],
    );
    let before = snapshot(app);
    let text = ok(import(
        f.destination(),
        &another("root-third"),
        &f.oas,
        &only(Only::Drafts, false),
    ))
    .to_string();
    assert_eq!(snapshot(app), before);
    assert!(
        text.contains("obop has voucher A4 already: cancel the entry OAS-DRAFT-2")
            && text.contains("the posted entries in obop add up to the trial balance of OAS"),
        "{text}"
    );
    let entry = by(app, "accounting_move", "reference", "OAS-DRAFT-2");
    assert_eq!(entry.1["state"], "draft");
    call(
        app,
        &loader(),
        "accounting_move.cancel",
        json!({"id": entry.0}),
    );
    let text = ok(import(
        f.destination(),
        &another("root-fourth"),
        &f.oas,
        &only(Only::Drafts, false),
    ))
    .to_string();
    assert!(!text.contains("was approved in OAS"), "{text}");
}

/// Gives F3 a pending ledger draft, as F2 and K2 have.
fn draft_for_f3(f: &Fix) {
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch(
            "INSERT INTO draft VALUES (4, '2025-06-03', 'Faktura F3 Kund Tva', 'Kund Tva', 'agent', '2025-06-03T08:00:00Z');
             INSERT INTO draft_line(draft_id, account, debit, credit, vat_code) VALUES
               (4, 1002, 62500, 0, NULL), (4, 3001, 0, 50000, 'S25'), (4, 2002, 0, 12500, NULL);
             UPDATE invoice SET ledger_draft_id = 4 WHERE id = 11;",
        )
        .unwrap();
}

/// What `command` refuses with.
fn refusal_of(app: &App, command: &str, input: J) -> String {
    let e = app
        .dispatcher
        .call(
            Surface::Cli,
            &loader(),
            &mut Vault::new(),
            command,
            &Value::from_json(&input),
        )
        .expect_err("the call must be refused");
    format!("{e:?}")
}

/// What `invoice_posting.create_move` of the invoice refuses with.
fn booking_refusal(app: &App, number: &str) -> String {
    refusal_of(
        app,
        "invoice_posting.create_move",
        json!({"invoice": number}),
    )
}

/// The line of the entry `mv` on the receivable account, as (id, record).
fn receivable_item(app: &App, mv: &str) -> (String, Rec) {
    let receivable = by(app, "accounting_account", "code", "1002").0;
    recs(app, "accounting_move_line")
        .into_iter()
        .find(|(_, l)| l["move_id"] == mv && l["account_id"] == receivable.as_str())
        .unwrap_or_else(|| panic!("no receivable line of {mv}"))
}

/// OAS approves the drafts of a sale and of its credit. Until the books hold the vouchers the
/// links stay on the drafts; then they move to the vouchers, and the drafts can be cancelled.
#[test]
fn approved_drafts_move_their_links_to_the_vouchers_and_can_be_cancelled() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    draft_for_f3(&f);
    let carry = only(Only::InvoicesAndDrafts, true);
    ok(import(f.destination(), &admin(), &f.oas, &carry));
    let entry = |reference: &str| by(app, "accounting_move", "reference", reference).0;
    assert_eq!(link_of(app, "F3"), Some(entry("OAS-DRAFT-4")));
    assert_eq!(link_of(app, "K2"), Some(entry("OAS-DRAFT-3")));

    approve(&f, 4);
    approve(&f, 3);
    let text = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert!(
        text.contains("booked in OAS by a voucher that obop does not hold yet")
            && text.contains("F3 (voucher A4), K2 (voucher A5)")
            && !text.contains("whose entry obop does not hold"),
        "{text}"
    );
    assert_eq!(link_of(app, "F3"), Some(entry("OAS-DRAFT-4")));

    load_books(
        app,
        &[
            (
                "A",
                "4",
                (6, 3),
                "Faktura F3 Kund Tva",
                &[(1002, 62_500), (3001, -50_000), (2002, -12_500)],
            ),
            (
                "A",
                "5",
                (6, 4),
                "Kreditfaktura K2 Kund Tva",
                &[(1002, -62_500), (3001, 50_000), (2002, 12_500)],
            ),
        ],
    );
    let text = ok(import(
        f.destination(),
        &another("root-third"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert!(
        text.contains("their link moves to the voucher's entry: F3 (voucher A4), K2 (voucher A5)"),
        "{text}"
    );
    assert_eq!(link_of(app, "F3"), Some(entry("A4")));
    assert_eq!(link_of(app, "K2"), Some(entry("A5")));
    assert_eq!(
        recs(app, "invoice_credit")[0].1["move_id"],
        entry("A5").as_str()
    );
    let receivable = by(app, "accounting_account", "code", "1002").0;
    let item = |reference: &str| {
        let mv = entry(reference);
        recs(app, "accounting_move_line")
            .into_iter()
            .find(|(_, l)| l["move_id"] == mv.as_str() && l["account_id"] == receivable.as_str())
            .unwrap()
    };
    let (sold, sale) = item("A4");
    let (taken, note) = item("A5");
    assert_eq!(sale["credited_by_line_id"], taken.as_str());
    assert_eq!(note["settles_line_id"], sold.as_str());

    for draft in ["OAS-DRAFT-4", "OAS-DRAFT-3"] {
        call(
            app,
            &loader(),
            "accounting_move.cancel",
            json!({"id": entry(draft)}),
        );
    }
    let after = snapshot(app);
    let text = ok(import(
        f.destination(),
        &another("root-fourth"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert_eq!(snapshot(app), after, "a later run adds nothing: {text}");
}

/// F3 has no entry and is credited by K2, so obop refuses to book it.
#[test]
fn a_credited_invoice_without_an_entry_is_not_booked() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    let text = ok(import(
        f.destination(),
        &admin(),
        &f.oas,
        &only(Only::InvoicesAndDrafts, true),
    ))
    .to_string();
    assert!(
        text.contains("do not book them") && text.contains("F3 (credited by K2)"),
        "{text}"
    );
    let refusal = booking_refusal(app, "F3");
    assert!(refusal.contains("was credited by K2"), "{refusal}");
}

/// OAS rejects the drafts of a sale and of its credit: both draft entries can be cancelled, though
/// the credit note is posted, and the sale is still not booked.
#[test]
fn rejected_drafts_of_a_credited_sale_can_be_cancelled() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    draft_for_f3(&f);
    let carry = only(Only::InvoicesAndDrafts, true);
    ok(import(f.destination(), &admin(), &f.oas, &carry));
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch("DELETE FROM draft_line WHERE draft_id IN (3, 4); DELETE FROM draft WHERE id IN (3, 4);")
        .unwrap();
    let text = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert!(
        text.contains("cancel the entry OAS-DRAFT-3")
            && text.contains("cancel the entry OAS-DRAFT-4"),
        "{text}"
    );
    for draft in ["OAS-DRAFT-4", "OAS-DRAFT-3"] {
        let entry = by(app, "accounting_move", "reference", draft).0;
        call(
            app,
            &loader(),
            "accounting_move.cancel",
            json!({"id": entry}),
        );
    }
    let refusal = booking_refusal(app, "F3");
    assert!(refusal.contains("was credited by K2"), "{refusal}");
}

/// A voucher of the sample books: the sale of F2, the approval of draft 1.
const F2_SALE: Booked = (
    "A",
    "4",
    (6, 1),
    "Faktura F2 Kund Tva",
    &[(1002, 125_000), (3001, -100_000), (2002, -25_000)],
);

/// A second entry with the journal, date, number and lines of the entry with `reference`.
fn copy_entry(app: &App, reference: &str) {
    let (id, mv) = by(app, "accounting_move", "reference", reference);
    let copy = id_of(&call(
        app,
        &loader(),
        "accounting_move.create",
        json!({"journal_id": mv["journal_id"], "date": mv["date"], "reference": reference}),
    ));
    for (_, line) in recs(app, "accounting_move_line")
        .into_iter()
        .filter(|(_, l)| l["move_id"] == id.as_str())
    {
        call(
            app,
            &loader(),
            "accounting_move_line.create",
            json!({"move_id": copy, "account_id": line["account_id"],
                   "debit": line["debit"], "credit": line["credit"]}),
        );
    }
}

/// OAS approves a draft whose text is not the one it gives invoices (typed by hand): the voucher of
/// the sale is still known by the content of the carried draft, and the link moves to it.
#[test]
fn an_approved_draft_with_a_text_of_its_own_is_still_the_voucher_of_the_sale() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    draft_for_f3(&f);
    Connection::open(&f.oas)
        .unwrap()
        .execute(
            "UPDATE draft SET description = 'Summer consulting' WHERE id = 4",
            [],
        )
        .unwrap();
    let carry = only(Only::InvoicesAndDrafts, true);
    ok(import(f.destination(), &admin(), &f.oas, &carry));
    let entry = |reference: &str| by(app, "accounting_move", "reference", reference).0;
    assert_eq!(link_of(app, "F3"), Some(entry("OAS-DRAFT-4")));
    approve(&f, 4);
    load_books(
        app,
        &[(
            "A",
            "4",
            (6, 3),
            "Summer consulting",
            &[(1002, 62_500), (3001, -50_000), (2002, -12_500)],
        )],
    );
    let text = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert!(
        text.contains("their link moves to the voucher's entry: F3 (voucher A4)")
            && text.contains("obop has voucher A4 already: cancel the entry OAS-DRAFT-4"),
        "{text}"
    );
    assert_eq!(link_of(app, "F3"), Some(entry("A4")));
    call(
        app,
        &loader(),
        "accounting_move.cancel",
        json!({"id": entry("OAS-DRAFT-4")}),
    );
    let text = ok(import(
        f.destination(),
        &another("root-third"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert_eq!(link_of(app, "F3"), Some(entry("A4")), "{text}");
    booking_refusal(app, "F3");
}

/// A payment matched to the draft entry of a sale keeps the link there, since a moved link would
/// leave the bank transaction on an entry that is then cancelled. Once it is taken back, the next
/// run moves the link.
#[test]
fn a_bank_match_on_a_draft_keeps_the_link_until_it_is_taken_back() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    let carry = only(Only::InvoicesAndDrafts, true);
    ok(import(f.destination(), &admin(), &f.oas, &carry));
    let entry = |reference: &str| by(app, "accounting_move", "reference", reference).0;
    let account = by(app, "accounting_account", "code", "1001").0;
    let journal = id_of(&call(
        app,
        &loader(),
        "accounting_journal.create",
        json!({"name": "Bank", "code": "BNK", "kind": "bank", "default_account_id": account}),
    ));
    let line = id_of(&call(
        app,
        &loader(),
        "accounting_bank_statement_line.create",
        json!({"journal_id": journal, "date": "2025-06-05", "label": "Invented payment",
               "amount": 125_000, "state": "unmatched"}),
    ));
    call(
        app,
        &loader(),
        "bank_matching.book",
        json!({"bank_line": line, "invoice": by(app, "invoice", "number", "F2").0}),
    );
    approve(&f, 1);
    load_books(app, &[F2_SALE]);
    let text = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert!(
        text.contains(
            "stay on the entry of their unapproved draft although obop holds their voucher"
        ) && text.contains("F2 (voucher A4)")
            && !text.contains("their link moves to the voucher's entry"),
        "{text}"
    );
    assert_eq!(link_of(app, "F2"), Some(entry("OAS-DRAFT-1")), "{text}");
    assert!(
        text.contains("take the payment or the match back"),
        "{text}"
    );

    call(
        app,
        &loader(),
        "bank_matching.unbook",
        json!({"bank_line": line}),
    );
    let text = ok(import(
        f.destination(),
        &another("root-third"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert!(
        text.contains("their link moves to the voucher's entry: F2 (voucher A4)"),
        "{text}"
    );
    assert_eq!(link_of(app, "F2"), Some(entry("A4")));
}

/// Two entries that both fit a voucher cannot be told apart: no link moves, and nothing is advised
/// that would cancel or post the draft entry.
#[test]
fn two_entries_of_one_voucher_are_left_to_a_person() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    let carry = only(Only::InvoicesAndDrafts, true);
    ok(import(f.destination(), &admin(), &f.oas, &carry));
    let entry = |reference: &str| by(app, "accounting_move", "reference", reference).0;
    approve(&f, 1);
    load_books(app, &[F2_SALE]);
    copy_entry(app, "A4");
    let text = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert!(
        text.contains("obop's entry A4 is not that voucher")
            && text.contains("neither post nor cancel the entry OAS-DRAFT-1")
            && text.contains("that obop holds another way")
            && !text.contains("cancel the entry OAS-DRAFT-1,"),
        "{text}"
    );
    assert_eq!(link_of(app, "F2"), Some(entry("OAS-DRAFT-1")), "{text}");
}

/// OAS approves the draft of a credit before that of its sale: the marks the credit's entry puts on
/// the sale's draft are the import's own, so the sale's link still moves to its voucher.
#[test]
fn a_credit_approved_first_does_not_keep_the_sale_on_its_draft() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    draft_for_f3(&f);
    let carry = only(Only::InvoicesAndDrafts, true);
    ok(import(f.destination(), &admin(), &f.oas, &carry));
    let entry = |reference: &str| by(app, "accounting_move", "reference", reference).0;
    approve(&f, 3);
    load_books(
        app,
        &[(
            "A",
            "4",
            (6, 4),
            "Kreditfaktura K2 Kund Tva",
            &[(1002, -62_500), (3001, 50_000), (2002, 12_500)],
        )],
    );
    ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &carry,
    ));
    assert_eq!(link_of(app, "K2"), Some(entry("A4")));
    assert_eq!(link_of(app, "F3"), Some(entry("OAS-DRAFT-4")));
    approve(&f, 4);
    load_books(
        app,
        &[(
            "A",
            "5",
            (6, 3),
            "Faktura F3 Kund Tva",
            &[(1002, 62_500), (3001, -50_000), (2002, -12_500)],
        )],
    );
    let text = ok(import(
        f.destination(),
        &another("root-third"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert!(
        text.contains("their link moves to the voucher's entry: F3 (voucher A5)")
            && !text.contains("stay on the entry of their unapproved draft"),
        "{text}"
    );
    assert_eq!(link_of(app, "F3"), Some(entry("A5")), "{text}");
    let (sold, sale) = receivable_item(app, &entry("A5"));
    let (taken, note) = receivable_item(app, &entry("A4"));
    assert_eq!(note["settles_line_id"], sold.as_str());
    assert_eq!(sale["credited_by_line_id"], taken.as_str());
    for draft in ["OAS-DRAFT-4", "OAS-DRAFT-3"] {
        call(
            app,
            &loader(),
            "accounting_move.cancel",
            json!({"id": entry(draft)}),
        );
    }
}

/// A credit note of obop's own, posted against the carried draft of a sale: the link moves to the
/// voucher once obop holds it, the credit takes back its items, and the draft can be cancelled.
#[test]
fn a_credit_made_in_obop_moves_with_the_sale_to_the_voucher() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    let carry = only(Only::InvoicesAndDrafts, true);
    ok(import(f.destination(), &admin(), &f.oas, &carry));
    let entry = |reference: &str| by(app, "accounting_move", "reference", reference).0;
    let made = call(
        app,
        &loader(),
        "invoice_credit.create",
        json!({"invoice": "F2"}),
    );
    call(
        app,
        &loader(),
        "invoice.post",
        json!({"id": made["credit_invoice_id"]}),
    );
    approve(&f, 1);
    load_books(app, &[F2_SALE]);
    let text = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert!(
        text.contains("their link moves to the voucher's entry: F2 (voucher A4)")
            && !text.contains("stay on the entry of their unapproved draft"),
        "{text}"
    );
    assert_eq!(link_of(app, "F2"), Some(entry("A4")), "{text}");
    let credit = made["move_id"].as_str().unwrap();
    assert_eq!(
        receivable_item(app, credit).1["settles_line_id"],
        receivable_item(app, &entry("A4")).0.as_str()
    );
    call(
        app,
        &loader(),
        "accounting_move.cancel",
        json!({"id": entry("OAS-DRAFT-1")}),
    );
    call(
        app,
        &loader(),
        "accounting_move.post",
        json!({"id": credit}),
    );
}

/// Two sales whose drafts have the same content, one approved and one rejected: the content does not
/// tell whose the voucher is, so no link moves.
#[test]
fn drafts_of_the_same_content_are_left_to_a_person() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    draft_for_f3(&f);
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch(
            "DELETE FROM invoice_credit;
             DELETE FROM invoice_line WHERE invoice_id = 12;
             DELETE FROM invoice WHERE id = 12;
             DELETE FROM draft_line WHERE draft_id IN (3, 4);
             DELETE FROM draft WHERE id = 3;
             UPDATE invoice SET issue_date = '2025-06-01' WHERE id = 11;
             UPDATE invoice_line SET unit_price = 100000 WHERE invoice_id = 11;
             INSERT INTO draft_line(draft_id, account, debit, credit, vat_code)
               SELECT 4, account, debit, credit, vat_code FROM draft_line WHERE draft_id = 1 ORDER BY id;
             UPDATE draft SET event_date = '2025-06-01', description = 'Summer consulting' WHERE id IN (1, 4);",
        )
        .unwrap();
    let carry = only(Only::InvoicesAndDrafts, true);
    ok(import(f.destination(), &admin(), &f.oas, &carry));
    let entry = |reference: &str| by(app, "accounting_move", "reference", reference).0;
    approve(&f, 1);
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch("DELETE FROM draft_line WHERE draft_id = 4; DELETE FROM draft WHERE id = 4;")
        .unwrap();
    load_books(
        app,
        &[(
            "A",
            "4",
            (6, 1),
            "Summer consulting",
            &[(1002, 125_000), (3001, -100_000), (2002, -25_000)],
        )],
    );
    let text = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert!(
        text.contains("the voucher of the sale cannot be told")
            && text.contains(
                "OAS drafts 1 and 4 are no longer in the file and have the content of the voucher(s) A4"
            )
            && !text.contains("OAS draft 1 was approved")
            && !text.contains("their link moves"),
        "{text}"
    );
    assert_eq!(link_of(app, "F2"), Some(entry("OAS-DRAFT-1")), "{text}");
    assert_eq!(link_of(app, "F3"), Some(entry("OAS-DRAFT-4")), "{text}");

    // The rejected one is cancelled: the other is the sale's, and its link follows the voucher.
    call(
        app,
        &loader(),
        "accounting_move.cancel",
        json!({"id": entry("OAS-DRAFT-4")}),
    );
    let text = ok(import(
        f.destination(),
        &another("root-third"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert!(
        text.contains("their link moves to the voucher's entry: F2 (voucher A4)")
            && text.contains("cancel the entry OAS-DRAFT-1")
            && !text.contains("cannot tell which of them was approved"),
        "{text}"
    );
    assert_eq!(link_of(app, "F2"), Some(entry("A4")), "{text}");
}

/// Without the drafts, the invoices whose drafts OAS has not approved are said to wait: no booking
/// and no reversal is asked for.
#[test]
fn only_invoices_says_that_invoices_with_pending_drafts_wait_for_oas() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let text = ok(import(
        f.destination(),
        &admin(),
        &f.oas,
        &only(Only::Invoices, true),
    ))
    .to_string();
    assert!(
        text.contains("wait for OAS to approve their ledger draft")
            && text.contains("--only invoices,drafts carries the drafts")
            && text.contains("F2, K2")
            && !text.contains("enter the reversal"),
        "{text}"
    );
}

/// A credit that the import recorded lets a carried draft be cancelled, but not the draft entry of
/// a voucher: that one is the books'.
#[test]
fn the_draft_entry_of_an_imported_credit_note_voucher_stays() {
    let f = loaded_with(&["Kund Ett", "Kund Tva"], &BOOKED[..1]);
    let app = &f.app;
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch(
            "INSERT INTO invoice(id, series, number, customer_id, status, issue_date, due_date, vat_rate)
               VALUES (3, 'K', 1, 1, 'issued', '2025-02-04', '2025-02-04', 25);
             INSERT INTO invoice_line VALUES (3, 3, 'Consulting', 1000, 'h', 100000);
             INSERT INTO invoice_credit VALUES (3, 1);",
        )
        .unwrap();
    load_vouchers(app, &BOOKED[1..3], false);
    ok(import(
        f.destination(),
        &admin(),
        &f.oas,
        &only(Only::Invoices, true),
    ));
    let voucher = by(app, "accounting_move", "reference", "A3").0;
    assert_eq!(link_of(app, "K1"), Some(voucher.clone()));
    let refused = app.dispatcher.call(
        Surface::Cli,
        &loader(),
        &mut Vault::new(),
        "accounting_move.cancel",
        &Value::from_json(&json!({"id": voucher})),
    );
    let text = format!("{refused:?}");
    assert!(text.contains("credit note K1"), "{text}");
}

#[test]
fn an_agent_does_not_close_the_invoices() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let agent = Principal::agent("bot", &[ADMIN_GROUP], &["accounting.approver", ADMIN_GROUP]);
    let before = snapshot(&f.app);
    let text = problems(import(
        f.destination(),
        &agent,
        &f.oas,
        &only(Only::Invoices, true),
    ));
    assert!(
        text.contains("--post closes the imported invoices as posted"),
        "{text}"
    );
    assert_eq!(snapshot(&f.app), before);
}

#[test]
fn only_takes_a_comma_list_of_invoices_and_drafts() {
    assert_eq!(Only::parse("invoices"), Ok(Only::Invoices));
    assert_eq!(Only::parse("drafts"), Ok(Only::Drafts));
    for both in ["invoices,drafts", "drafts,invoices", "invoices, drafts"] {
        assert_eq!(Only::parse(both), Ok(Only::InvoicesAndDrafts), "{both}");
    }
    for bad in [
        "",
        "vouchers",
        "invoices,",
        "Invoices",
        "invoices drafts",
        "all",
        "invoices,vouchers",
    ] {
        assert!(Only::parse(bad).is_err(), "{bad:?}");
    }
    // The list says whether the drafts are carried: --drafts without them in it is refused.
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let before = snapshot(&f.app);
    let options = Options {
        drafts: true,
        ..only(Only::Invoices, false)
    };
    let text = problems(import(f.destination(), &admin(), &f.oas, &options));
    assert!(
        text.contains("--drafts does not go with --only invoices"),
        "{text}"
    );
    assert_eq!(snapshot(&f.app), before);
}

/// Run the binary in an empty folder and wait for it: (status, what it wrote).
fn obop(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let (out, err) = (dir.join("out.txt"), dir.join("err.txt"));
    let mut command = Command::new(env!("CARGO_BIN_EXE_obop"));
    command
        .env_clear()
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&out).unwrap())
        .stderr(std::fs::File::create(&err).unwrap());
    for keep in ["SystemRoot", "SYSTEMROOT", "PATH"] {
        if let Ok(v) = std::env::var(keep) {
            command.env(keep, v);
        }
    }
    let mut child = command.spawn().unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("obop {args:?} did not end");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut text = std::fs::read_to_string(&out).unwrap();
    text.push_str(&std::fs::read_to_string(&err).unwrap());
    (status.code(), text)
}

#[test]
fn the_command_line_refuses_a_wrong_only_before_it_opens_a_database() {
    let dir = std::env::temp_dir().join(format!("obop-only-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let oas = ["import", "oas", "--from", "oas.db"];
    let cases: [(Vec<&str>, i32, &str); 7] = [
        (
            [&oas[..], &["--only"]].concat(),
            1,
            "usage: --only takes a comma list",
        ),
        (
            [&oas[..], &["--only", "vouchers"]].concat(),
            1,
            "usage: --only takes a comma list",
        ),
        (
            // The flag after it is not its list, and the run does not become a full one.
            [&oas[..], &["--only", "--post"]].concat(),
            1,
            "usage: --only takes a comma list",
        ),
        (
            [&oas[..], &["--only", "invoices", "--drafts"]].concat(),
            1,
            "--drafts does not go with --only invoices",
        ),
        (
            [&oas[..], &["--only", "drafts", "--only", "invoices"]].concat(),
            1,
            "--only is given once",
        ),
        (
            vec!["import", "oas", "--only", "drafts"],
            1,
            "usage: obop import oas",
        ),
        (
            vec!["serve", "--only", "drafts"],
            2,
            "usage: obop <command>",
        ),
    ];
    for (args, status, want) in cases {
        let (got, text) = obop(&dir, &args);
        assert_eq!(got, Some(status), "{args:?}: {text}");
        assert!(text.contains(want), "{args:?}: {text}");
    }
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(files, ["err.txt", "out.txt"], "no database was made");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Two drafts of the same content that OAS both approved: each voucher is one of them, and each
/// entry is to be cancelled. Nothing is left to check.
#[test]
fn two_drafts_of_the_same_content_that_were_both_approved_are_both_to_be_cancelled() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch(
            "INSERT INTO draft VALUES (5, '2025-06-02', 'Bank fee', 'Testbank', 'agent', '2025-06-02T09:00:00Z');
             INSERT INTO draft_line(draft_id, account, debit, credit, vat_code) VALUES
               (5, 4001, 500, 0, NULL), (5, 1001, 0, 500, NULL);",
        )
        .unwrap();
    let carry = only(Only::InvoicesAndDrafts, true);
    ok(import(f.destination(), &admin(), &f.oas, &carry));
    let entry = |reference: &str| by(app, "accounting_move", "reference", reference).0;
    approve(&f, 2);
    approve(&f, 5);
    let fee: &'static [(u32, i64)] = &[(4001, 500), (1001, -500)];
    load_books(
        app,
        &[
            ("A", "4", (6, 2), "Bank fee", fee),
            ("A", "5", (6, 2), "Bank fee", fee),
        ],
    );
    let text = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert!(
        text.contains("cancel the entry OAS-DRAFT-2")
            && text.contains("cancel the entry OAS-DRAFT-5")
            && !text.contains("cannot tell which of them was approved"),
        "{text}"
    );
    for draft in ["OAS-DRAFT-2", "OAS-DRAFT-5"] {
        call(
            app,
            &loader(),
            "accounting_move.cancel",
            json!({"id": entry(draft)}),
        );
    }
}

/// A carried draft of a sale that was posted in obop keeps the link, so a credit of the file takes
/// back that entry, not the voucher's, which the report says to reverse.
#[test]
fn a_credit_of_the_file_stays_with_a_posted_draft_that_keeps_the_link() {
    let f = loaded(&["Kund Ett", "Kund Tva"]);
    let app = &f.app;
    credit_f2(&f);
    let carry = only(Only::InvoicesAndDrafts, true);
    ok(import(f.destination(), &admin(), &f.oas, &carry));
    let entry = |reference: &str| by(app, "accounting_move", "reference", reference).0;
    call(
        app,
        &loader(),
        "accounting_move.post",
        json!({"id": entry("OAS-DRAFT-1")}),
    );
    approve(&f, 1);
    approve(&f, 4);
    load_books(
        app,
        &[
            F2_SALE,
            (
                "A",
                "5",
                (6, 5),
                "Kreditfaktura K3 Kund Tva",
                &[(1002, -125_000), (3001, 100_000), (2002, 25_000)],
            ),
        ],
    );
    let text = ok(import(
        f.destination(),
        &another("root-second"),
        &f.oas,
        &carry,
    ))
    .to_string();
    assert!(
        text.contains("keeping the one an invoice is linked to"),
        "{text}"
    );
    assert_eq!(link_of(app, "F2"), Some(entry("OAS-DRAFT-1")), "{text}");
    let (sold, sale) = receivable_item(app, &entry("OAS-DRAFT-1"));
    let (taken, note) = receivable_item(app, &entry("A5"));
    assert_eq!(note["settles_line_id"], sold.as_str(), "{text}");
    assert_eq!(sale["credited_by_line_id"], taken.as_str(), "{text}");
    call(
        app,
        &loader(),
        "accounting_move.reverse",
        json!({"id": entry("A4")}),
    );
}
