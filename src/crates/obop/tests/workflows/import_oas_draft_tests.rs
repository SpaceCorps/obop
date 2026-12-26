//! Unapproved drafts (`--drafts`), matched customers, fixed prices and the currency note of the OAS
//! importer: invented data, on top of the sample file of `import_oas_tests`.

use crate::import_oas_tests::{Fix, admin, fix, ok, opts, problems, recs};
use obop_commands::{ADMIN_GROUP, Principal, Surface, Value, Vault};
use obop_import_oas::test_support::{Voucher, canonical};
use obop_import_oas::{Options, import};
use obop_pkg::{Bundled, Marketplace};
use rusqlite::{Connection, params};
use serde_json::{Value as J, json};

type Rec = (String, serde_json::Map<String, J>);

/// The sample file with the full OAS draft tables and three unapproved drafts: of invoice F2, of
/// a bank fee, and of credit note K2 for invoice F3, whose own draft OAS had rejected.
pub(crate) fn draft_fix() -> Fix {
    let f = fix();
    let c = Connection::open(&f.oas).unwrap();
    c.execute_batch(
        "DROP TABLE draft;
         CREATE TABLE draft(id INTEGER PRIMARY KEY AUTOINCREMENT, event_date TEXT NOT NULL, description TEXT NOT NULL,
           counterparty TEXT NOT NULL DEFAULT '', created_by TEXT NOT NULL, created_at TEXT NOT NULL);
         CREATE TABLE draft_line(id INTEGER PRIMARY KEY, draft_id INTEGER NOT NULL, account INTEGER NOT NULL,
           debit INTEGER NOT NULL DEFAULT 0, credit INTEGER NOT NULL DEFAULT 0, vat_code TEXT);
         ALTER TABLE invoice ADD COLUMN ledger_draft_id INTEGER;
         INSERT INTO draft VALUES
           (1, '2025-06-01', 'Faktura F2 Kund Tva', 'Kund Tva', 'agent', '2025-06-01T08:00:00Z'),
           (2, '2025-06-02', 'Bank fee', 'Testbank', 'agent', '2025-06-02T08:00:00Z'),
           (3, '2025-06-04', 'Kreditfaktura K2 Kund Tva', 'Kund Tva', 'agent', '2025-06-04T08:00:00Z');
         INSERT INTO draft_line(draft_id, account, debit, credit, vat_code) VALUES
           (1, 1002, 125000, 0, NULL), (1, 3001, 0, 100000, 'S25'), (1, 2002, 0, 25000, NULL),
           (2, 4001, 500, 0, NULL), (2, 1001, 0, 500, NULL),
           (3, 1002, 0, 62500, NULL), (3, 3001, 50000, 0, 'S25'), (3, 2002, 12500, 0, NULL);
         INSERT INTO invoice(id, series, number, customer_id, status, issue_date, due_date, vat_rate, ledger_draft_id) VALUES
           (10, 'F', 2, 2, 'issued', '2025-06-01', '2025-07-01', 25, 1),
           (11, 'F', 3, 2, 'issued', '2025-06-03', '2025-07-03', 25, 90),
           (12, 'K', 2, 2, 'issued', '2025-06-04', '2025-06-04', 25, 3);
         INSERT INTO invoice_line VALUES
           (10, 10, 'Work', 100, 'h', 100000), (11, 11, 'Other work', 100, 'h', 50000),
           (12, 12, 'Other work', 100, 'h', 50000);
         INSERT INTO invoice_credit VALUES (12, 11);",
    )
    .unwrap();
    f
}

/// What OAS `approve` does: the draft becomes the next voucher of series A, and is deleted.
pub(crate) fn approve(f: &Fix, draft: i64) {
    let c = Connection::open(&f.oas).unwrap();
    let (date, description, counterparty): (String, String, String) = c
        .query_row(
            "SELECT event_date, description, counterparty FROM draft WHERE id = ?1",
            [draft],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let lines: Vec<(i64, i64, i64, Option<String>)> = c
        .prepare(
            "SELECT account, debit, credit, vat_code FROM draft_line WHERE draft_id = ?1 ORDER BY id",
        )
        .unwrap()
        .query_map([draft], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let (id, number, prev): (i64, i64, String) = c
        .query_row(
            "SELECT (SELECT MAX(id) + 1 FROM voucher), number + 1, hash FROM voucher WHERE series = 'A' ORDER BY number DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let mut v = Voucher {
        id,
        series: "A".into(),
        number,
        compile_date: "2025-06-10".into(),
        event_date: date,
        description,
        counterparty,
        created_by: "agent".into(),
        approved_by: "admin".into(),
        corrects: None,
        prev_hash: prev,
        hash: String::new(),
        lines,
        documents: vec![],
    };
    v.hash = canonical(&v);
    c.execute(
        "INSERT INTO voucher(id, series, number, compile_date, event_date, description, counterparty, created_by,
            approved_by, created_at, prev_hash, hash)
         VALUES (?1, 'A', ?2, ?3, ?4, ?5, ?6, 'agent', 'admin', '2025-06-10T00:00:00Z', ?7, ?8)",
        params![v.id, v.number, v.compile_date, v.event_date, v.description, v.counterparty, v.prev_hash, v.hash],
    )
    .unwrap();
    for (n, (a, d, cr, vat)) in v.lines.iter().enumerate() {
        c.execute(
            "INSERT INTO entry(voucher_id, line_no, account, debit, credit, vat_code) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![v.id, n as i64 + 1, a, d, cr, vat],
        )
        .unwrap();
    }
    c.execute("DELETE FROM draft_line WHERE draft_id = ?1", [draft])
        .unwrap();
    c.execute("DELETE FROM draft WHERE id = ?1", [draft])
        .unwrap();
}

/// Another administrator, for a later run: the limit of bulk calls a minute is per person.
fn later() -> Principal {
    Principal::user("root-later", &[ADMIN_GROUP])
}

fn carry(f: &Fix) -> Options {
    Options {
        drafts: true,
        ..opts(&f.docs)
    }
}

fn carry_and_post(f: &Fix) -> Options {
    Options {
        post: true,
        ..carry(f)
    }
}

fn by<'a>(rows: &'a [Rec], field: &str, value: &str) -> &'a Rec {
    rows.iter()
        .find(|(_, r)| r.get(field).and_then(J::as_str) == Some(value))
        .unwrap_or_else(|| panic!("no {field} {value} in {rows:?}"))
}

fn move_of_invoice(f: &Fix, number: &str) -> Option<String> {
    let invoice = by(&recs(&f.app, "invoice"), "number", number).0.clone();
    recs(&f.app, "invoice_posting")
        .iter()
        .find(|(_, l)| l["invoice_id"] == invoice.as_str())
        .map(|(_, l)| l["move_id"].as_str().unwrap().to_string())
}

fn call(f: &Fix, command: &str, input: J) {
    f.app
        .dispatcher
        .call(
            Surface::Cli,
            &admin(),
            &mut Vault::new(),
            command,
            &Value::from_json(&input),
        )
        .unwrap_or_else(|e| panic!("{command}: {e:?}"));
}

fn snapshot(f: &Fix) -> Vec<Vec<Rec>> {
    [
        "accounting_journal",
        "accounting_move",
        "accounting_move_line",
        "invoice",
        "invoice_posting",
        "invoice_credit",
        "party",
        "import_map",
        "oas_import_run",
    ]
    .iter()
    .map(|m| {
        let mut rows = recs(&f.app, m);
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows
    })
    .collect()
}

#[test]
fn without_the_flag_drafts_stay_behind_and_a_dry_run_with_it_writes_nothing() {
    let f = draft_fix();
    let before = snapshot(&f);
    let dry = Options {
        dry_run: true,
        ..carry(&f)
    };
    let text = ok(import(f.destination(), &admin(), &f.oas, &dry)).to_string();
    assert_eq!(snapshot(&f), before);
    let row = text
        .lines()
        .find(|l| l.split_whitespace().next() == Some("draft+draft_line"))
        .unwrap_or_else(|| panic!("no draft row in:\n{text}"));
    assert!(row.contains(" 3 new"), "{row}");
    assert!(!text.contains("  draft_line "), "{text}");

    let text = ok(import(f.destination(), &admin(), &f.oas, &opts(&f.docs))).to_string();
    assert!(text.contains("--drafts carries them"), "{text}");
    assert!(!text.contains("draft+draft_line"), "{text}");
    assert_eq!(recs(&f.app, "accounting_move").len(), 4);
    assert_eq!(recs(&f.app, "accounting_journal").len(), 2);
}

#[test]
fn drafts_go_into_their_own_journal_are_linked_and_never_posted() {
    let f = draft_fix();
    let rep = ok(import(
        f.destination(),
        &admin(),
        &f.oas,
        &carry_and_post(&f),
    ));
    let journals = recs(&f.app, "accounting_journal");
    let journal = &by(&journals, "code", "OASDRAFT").0;
    for (_, j) in &journals {
        assert_eq!(j["currency"], "SEK", "{j:?}");
    }
    let moves = recs(&f.app, "accounting_move");
    assert_eq!(moves.len(), 7);
    for n in 1..=3 {
        let m = &by(&moves, "reference", &format!("OAS-DRAFT-{n}")).1;
        assert_eq!(m["state"], "draft");
        assert_eq!(m["journal_id"], journal.as_str());
        assert!(m.get("number").is_none_or(J::is_null));
        let narration = m["narration"].as_str().unwrap();
        assert!(narration.starts_with("UNAPPROVED OAS DRAFT, not in the OAS ledger"));
        assert_eq!(narration.contains("never booked"), n == 3, "{narration}");
    }
    assert_eq!(moves.iter().filter(|m| m.1["state"] == "posted").count(), 4);
    // The books are what they are without the drafts.
    let verified = rep.verified.clone().unwrap();
    assert!(
        verified.contains("trial balance equals OAS: 6 account(s), 4 move(s), 10 line(s)"),
        "{verified}"
    );
    assert!(
        verified.contains("3 unapproved draft(s) kept as draft entries, NOT books"),
        "{verified}"
    );
    // Invoices without a voucher point at their draft entry, so they are not booked again.
    let entry = |n: i64| by(&moves, "reference", &format!("OAS-DRAFT-{n}")).0.clone();
    assert_eq!(move_of_invoice(&f, "F2"), Some(entry(1)));
    assert_eq!(move_of_invoice(&f, "K2"), Some(entry(3)));
    assert_eq!(move_of_invoice(&f, "F3"), None);
    let text = rep.to_string();
    assert!(text.contains("WARNING: OAS draft 3"), "{text}");
    assert!(
        text.contains("it credits F3, which was never booked"),
        "{text}"
    );
    assert!(!text.contains("WARNING: OAS draft 1"), "{text}");
    assert!(!text.contains("  draft_line "), "{text}");
    // Again: nothing new.
    let before = snapshot(&f);
    ok(import(
        f.destination(),
        &later(),
        &f.oas,
        &carry_and_post(&f),
    ));
    assert_eq!(snapshot(&f), before);
}

#[test]
fn a_draft_approved_in_oas_later_takes_over_its_entry() {
    let f = draft_fix();
    ok(import(
        f.destination(),
        &admin(),
        &f.oas,
        &carry_and_post(&f),
    ));
    let moves = recs(&f.app, "accounting_move");
    let invoice_entry = by(&moves, "reference", "OAS-DRAFT-1").0.clone();
    let fee_entry = by(&moves, "reference", "OAS-DRAFT-2").0.clone();
    approve(&f, 1);
    approve(&f, 2);
    // Without --drafts: what was carried is still recognised.
    let post = Options {
        post: true,
        ..opts(&f.docs)
    };
    let rep = ok(import(f.destination(), &later(), &f.oas, &post));
    let moves = recs(&f.app, "accounting_move");
    assert_eq!(moves.len(), 7, "nothing is booked twice: {moves:?}");
    let journals = recs(&f.app, "accounting_journal");
    let series = &by(&journals, "code", "A").0;
    for (entry, reference) in [(&invoice_entry, "A4"), (&fee_entry, "A5")] {
        let m = &moves.iter().find(|m| m.0 == *entry).unwrap().1;
        assert_eq!(m["reference"], reference);
        assert_eq!(m["journal_id"], series.as_str());
        assert_eq!(m["state"], "posted");
        assert!(
            m["narration"]
                .as_str()
                .unwrap()
                .contains(&format!("Imported from OAS voucher {reference}"))
        );
    }
    assert_eq!(move_of_invoice(&f, "F2"), Some(invoice_entry));
    let text = rep.to_string();
    assert!(text.contains("2 carried draft(s) were approved"), "{text}");
    let verified = rep.verified.unwrap();
    assert!(verified.contains("6 move(s), 15 line(s)"), "{verified}");
    assert!(verified.contains("1 unapproved draft(s)"), "{verified}");
    let before = snapshot(&f);
    ok(import(f.destination(), &admin(), &f.oas, &post));
    assert_eq!(snapshot(&f), before);
}

#[test]
fn a_rejected_draft_is_reported_and_left_to_a_person() {
    let f = draft_fix();
    ok(import(f.destination(), &admin(), &f.oas, &carry(&f)));
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch("DELETE FROM draft_line WHERE draft_id = 2; DELETE FROM draft WHERE id = 2;")
        .unwrap();
    let rep = ok(import(f.destination(), &later(), &f.oas, &carry(&f)));
    let text = rep.to_string();
    assert!(
        text.contains("OAS draft 2 is no longer in the file"),
        "{text}"
    );
    let moves = recs(&f.app, "accounting_move");
    assert_eq!(by(&moves, "reference", "OAS-DRAFT-2").1["state"], "draft");
}

#[test]
fn an_edited_draft_entry_stops_its_approval_and_a_cancelled_one_is_replaced() {
    let f = draft_fix();
    ok(import(f.destination(), &admin(), &f.oas, &carry(&f)));
    let moves = recs(&f.app, "accounting_move");
    let entry = by(&moves, "reference", "OAS-DRAFT-2").0.clone();
    let (line, _) = recs(&f.app, "accounting_move_line")
        .into_iter()
        .find(|(_, l)| l["move_id"] == entry.as_str() && l["debit"] == 500)
        .unwrap();
    call(
        &f,
        "accounting_move_line.update",
        json!({"id": line, "debit": 700}),
    );
    // Still pending: the edit is reported and the run goes on.
    let text = ok(import(f.destination(), &later(), &f.oas, &carry(&f))).to_string();
    assert!(
        text.contains("the entry OAS-DRAFT-2 has other lines than OAS draft 2"),
        "{text}"
    );
    approve(&f, 2);
    let p = problems(import(f.destination(), &later(), &f.oas, &opts(&f.docs)));
    assert!(p.contains("lines of that entry were changed"), "{p}");
    assert_eq!(recs(&f.app, "accounting_move").len(), 7, "nothing written");

    call(&f, "accounting_move.cancel", json!({"id": entry}));
    ok(import(f.destination(), &later(), &f.oas, &opts(&f.docs)));
    let moves = recs(&f.app, "accounting_move");
    assert_eq!(moves.len(), 8);
    assert_ne!(by(&moves, "reference", "A4").0, entry);
}

#[test]
fn the_invoice_link_leaves_a_cancelled_or_reversed_draft_entry_for_the_voucher() {
    for reverse in [false, true] {
        let f = draft_fix();
        ok(import(
            f.destination(),
            &admin(),
            &f.oas,
            &carry_and_post(&f),
        ));
        let entry = move_of_invoice(&f, "F2").unwrap();
        if reverse {
            call(&f, "accounting_move.post", json!({"id": entry}));
            call(&f, "accounting_move.reverse", json!({"id": entry}));
        } else {
            call(&f, "accounting_move.cancel", json!({"id": entry}));
        }
        approve(&f, 1);
        let text = ok(import(
            f.destination(),
            &later(),
            &f.oas,
            &carry_and_post(&f),
        ))
        .to_string();
        let moves = recs(&f.app, "accounting_move");
        let voucher = by(&moves, "reference", "A4").0.clone();
        assert_ne!(voucher, entry);
        let still = "OAS-DRAFT-1 was reversed, but its opposite entry is not posted";
        if reverse {
            // Until the opposite entry is posted the reversed one stands: said, and still linked.
            assert!(text.contains(still), "{text}");
            assert_eq!(move_of_invoice(&f, "F2"), Some(entry.clone()));
            post_opposite(&f, &entry);
            let text = ok(import(
                f.destination(),
                &admin(),
                &f.oas,
                &carry_and_post(&f),
            ))
            .to_string();
            assert!(!text.contains(still), "{text}");
        } else {
            assert!(!text.contains(still), "{text}");
        }
        assert_eq!(move_of_invoice(&f, "F2"), Some(voucher), "{reverse}");
    }
}

/// Post the opposite entry that reversing `entry` left as a draft.
fn post_opposite(f: &Fix, entry: &str) {
    let moves = recs(&f.app, "accounting_move");
    let number = moves.iter().find(|m| m.0 == entry).unwrap().1["number"].clone();
    let opposite = &by(&moves, "reference", number.as_str().unwrap()).0;
    call(f, "accounting_move.post", json!({"id": opposite}));
}

#[test]
fn following_the_warning_about_a_sale_booked_twice_moves_the_link_to_the_voucher() {
    for reverse in [false, true] {
        let f = draft_fix();
        f.app.dispatcher.set_currency("SEK").unwrap();
        let post = Options {
            post: true,
            ..opts(&f.docs)
        };
        ok(import(f.destination(), &admin(), &f.oas, &post));
        // F2 has no voucher yet, so the accountant books it in obop. OAS approves the draft later.
        book_f2(&f);
        let own = move_of_invoice(&f, "F2").unwrap();
        if reverse {
            call(&f, "accounting_move.post", json!({"id": own}));
        }
        approve(&f, 1);
        let text = ok(import(f.destination(), &later(), &f.oas, &post)).to_string();
        assert!(text.contains("take back the entry made in obop"), "{text}");
        assert_eq!(move_of_invoice(&f, "F2"), Some(own.clone()));
        let moves = recs(&f.app, "accounting_move");
        let voucher = by(&moves, "reference", "A4").0.clone();
        if reverse {
            call(&f, "accounting_move.reverse", json!({"id": own}));
            let text = ok(import(f.destination(), &admin(), &f.oas, &post)).to_string();
            assert!(
                text.contains("reversed, but its opposite entry is not posted"),
                "{text}"
            );
            assert_eq!(move_of_invoice(&f, "F2"), Some(own.clone()));
            post_opposite(&f, &own);
        } else {
            call(&f, "accounting_move.cancel", json!({"id": own}));
        }
        let text = ok(import(
            f.destination(),
            &Principal::user("root-third", &[ADMIN_GROUP]),
            &f.oas,
            &post,
        ))
        .to_string();
        assert!(!text.contains("already booked in obop"), "{text}");
        assert_eq!(move_of_invoice(&f, "F2"), Some(voucher), "{reverse}");
    }
}

/// OAS credits F2 by K3, whose draft 4 it approves as it does F2's.
pub(crate) fn credit_f2(f: &Fix) {
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch(
            "INSERT INTO draft VALUES (4, '2025-06-05', 'Kreditfaktura K3 Kund Tva', 'Kund Tva', 'agent', '2025-06-05T08:00:00Z');
             INSERT INTO draft_line(draft_id, account, debit, credit, vat_code) VALUES
               (4, 1002, 0, 125000, NULL), (4, 3001, 100000, 0, 'S25'), (4, 2002, 25000, 0, NULL);
             INSERT INTO invoice(id, series, number, customer_id, status, issue_date, due_date, vat_rate, ledger_draft_id)
               VALUES (13, 'K', 3, 2, 'issued', '2025-06-05', '2025-06-05', 25, 4);
             INSERT INTO invoice_line VALUES (13, 13, 'Work', 100, 'h', 100000);
             INSERT INTO invoice_credit VALUES (13, 10);",
        )
        .unwrap();
}

/// OAS credits a sale that obop booked itself, and approves both: the file's credit note takes back
/// the voucher's entry, so the entry made in obop can be taken back as the report says.
#[test]
fn a_credited_sale_that_obop_booked_too_can_be_taken_back() {
    for reverse in [false, true] {
        let f = draft_fix();
        f.app.dispatcher.set_currency("SEK").unwrap();
        let post = Options {
            post: true,
            ..opts(&f.docs)
        };
        ok(import(f.destination(), &admin(), &f.oas, &post));
        book_f2(&f);
        let own = move_of_invoice(&f, "F2").unwrap();
        if reverse {
            call(&f, "accounting_move.post", json!({"id": own}));
        }
        credit_f2(&f);
        approve(&f, 1);
        approve(&f, 4);
        let text = ok(import(f.destination(), &later(), &f.oas, &post)).to_string();
        assert!(text.contains("take back the entry made in obop"), "{text}");
        assert_eq!(move_of_invoice(&f, "F2"), Some(own.clone()));
        if reverse {
            call(&f, "accounting_move.reverse", json!({"id": own}));
            post_opposite(&f, &own);
        } else {
            call(&f, "accounting_move.cancel", json!({"id": own}));
        }
        let text = ok(import(
            f.destination(),
            &Principal::user("root-third", &[ADMIN_GROUP]),
            &f.oas,
            &post,
        ))
        .to_string();
        let voucher = by(&recs(&f.app, "accounting_move"), "reference", "A4")
            .0
            .clone();
        assert_eq!(
            move_of_invoice(&f, "F2"),
            Some(voucher),
            "{reverse}: {text}"
        );
    }
}

/// Book F2 in obop, with a tax of its own.
fn book_f2(f: &Fix) {
    let accounts = recs(&f.app, "accounting_account");
    let vat = by(&accounts, "code", "2002").0.clone();
    call(
        f,
        "accounting_tax.create",
        json!({"name": "Test tax", "rate_bp": 2500, "scope": "sales", "tax_account_id": vat}),
    );
    call(
        f,
        "invoice_posting.create_move",
        json!({"invoice": "F2", "journal": "A", "receivable_account": "1002",
               "revenue_account": "3001", "tax": "Test tax", "date": "2025-06-01"}),
    );
}

#[test]
fn a_draft_of_a_sale_that_obop_booked_already_gets_a_warning() {
    let f = draft_fix();
    // The invoices are in kronor, and obop books only the currency of its books (D122).
    f.app.dispatcher.set_currency("SEK").unwrap();
    let post = Options {
        post: true,
        ..opts(&f.docs)
    };
    ok(import(f.destination(), &admin(), &f.oas, &post));
    // The accountant books F2 in obop, then the drafts are carried.
    book_f2(&f);
    let booked = move_of_invoice(&f, "F2").unwrap();
    let text = ok(import(
        f.destination(),
        &later(),
        &f.oas,
        &carry_and_post(&f),
    ))
    .to_string();
    assert!(
        text.contains("WARNING: OAS draft 1 (Faktura F2 Kund Tva): the sale of invoice F2 is already booked in obop"),
        "{text}"
    );
    assert!(
        !text.contains("linked to its draft entry, which is not books until approved: F2"),
        "{text}"
    );
    let moves = recs(&f.app, "accounting_move");
    let narration = by(&moves, "reference", "OAS-DRAFT-1").1["narration"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(narration.contains("do not post both"), "{narration}");
    assert_eq!(move_of_invoice(&f, "F2"), Some(booked));
    // A cancelled draft entry is no second booking any more.
    let entry = by(&moves, "reference", "OAS-DRAFT-1").0.clone();
    call(&f, "accounting_move.cancel", json!({"id": entry}));
    let text = ok(import(f.destination(), &admin(), &f.oas, &carry(&f))).to_string();
    assert!(!text.contains("do not post both"), "{text}");
}

#[test]
fn a_customer_is_matched_to_the_party_of_exactly_its_name_when_there_is_one() {
    let f = fix();
    for name in ["Kund Ett", "Kund Tva", "Kund Tva"] {
        call(&f, "party.create", json!({"name": name}));
    }
    let existing = by(&recs(&f.app, "party"), "name", "Kund Ett").0.clone();
    let dry = Options {
        dry_run: true,
        ..opts(&f.docs)
    };
    for o in [dry, opts(&f.docs)] {
        let text = ok(import(f.destination(), &admin(), &f.oas, &o)).to_string();
        let row = text
            .lines()
            .find(|l| l.split_whitespace().next() == Some("customer"))
            .unwrap();
        assert!(row.contains("1 new, 1 matched existing"), "{row}");
        assert!(text.contains("which is not changed"), "{text}");
        assert!(text.contains("none is matched"), "{text}");
    }
    assert_eq!(recs(&f.app, "party").len(), 4);
    let mapped = recs(&f.app, "import_map");
    assert!(
        mapped
            .iter()
            .any(|(_, e)| e["source_table"] == "customer" && e["record"] == existing.as_str())
    );
    let text = ok(import(f.destination(), &later(), &f.oas, &opts(&f.docs))).to_string();
    assert!(
        text.contains("0 new, 0 matched existing, 2 already"),
        "{text}"
    );
}

#[test]
fn the_report_says_when_invoices_are_in_another_currency_than_the_instance() {
    let f = fix();
    let dry = Options {
        dry_run: true,
        ..opts(&f.docs)
    };
    let note = |f: &Fix| ok(import(f.destination(), &admin(), &f.oas, &dry)).to_string();
    let text = note(&f);
    assert!(
        text.contains("amounts in SEK, and the books of this instance are kept in EUR"),
        "{text}"
    );
    assert!(text.contains("set the currency to SEK before"), "{text}");
    // Either way of setting the currency of the books will do (D95).
    f.app.dispatcher.set_currency("SEK").unwrap();
    assert!(!note(&f).contains("amounts in"), "{}", note(&f));
    let chosen = fix();
    call(
        &chosen,
        "setting.update",
        json!({"id": "instance", "value": "{\"currency\":\"SEK\"}"}),
    );
    assert!(!note(&chosen).contains("amounts in"), "{}", note(&chosen));
}

/// The sample file with a fixed-price project, and projects and timesheets installed from
/// `projects`.
fn fixed_fix(projects: &str) -> Fix {
    let f = fix();
    Connection::open(&f.oas)
        .unwrap()
        .execute(
            "INSERT INTO project(id, name, rate_type, rate) VALUES (2, 'Fixed job', 'fixed', 500050)",
            [],
        )
        .unwrap();
    f.app.installer.install(projects, "file", "test").unwrap();
    f.app
        .installer
        .install(&Bundled.fetch("timesheets").unwrap(), "marketplace", "test")
        .unwrap();
    f
}

#[test]
fn a_fixed_price_goes_into_the_description_or_is_listed_as_not_carried() {
    let bundled = Bundled.fetch("projects").unwrap();
    const LINE: &str = "Fixed price: 5000.50 SEK";

    let f = fixed_fix(&bundled);
    let text = ok(import(f.destination(), &admin(), &f.oas, &opts(&f.docs))).to_string();
    let projects = recs(&f.app, "projects_project");
    let description = by(&projects, "name", "Fixed job").1["description"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(description.contains(LINE), "{description}");
    assert!(!text.contains("not carried: project"), "{text}");

    // A projects package without a description keeps the price nowhere.
    let block = bundled
        .find("[[model.field]]\n  name = \"description\"")
        .unwrap();
    let after = block + "[[model.field]]".len();
    let next = after + bundled[after..].find("[[model.field]]").unwrap();
    // Without the translations too: they would name the field that is gone.
    let english = bundled.find("\n[labels.").unwrap_or(bundled.len());
    let without = format!("{}{}", &bundled[..block], &bundled[next..english]);
    let f = fixed_fix(&without);
    let text = ok(import(f.destination(), &admin(), &f.oas, &opts(&f.docs))).to_string();
    assert!(
        text.contains(&format!(
            "not carried: project Fixed job, {LINE} (projects here have no description)"
        )),
        "{text}"
    );
    assert_eq!(recs(&f.app, "projects_project").len(), 2);

    // A project obop has already is not changed.
    let f = fixed_fix(&bundled);
    call(&f, "projects_project.create", json!({"name": "Fixed job"}));
    let text = ok(import(f.destination(), &admin(), &f.oas, &opts(&f.docs))).to_string();
    assert!(
        text.contains(&format!(
            "not carried: project Fixed job, {LINE} (the project is in obop already"
        )),
        "{text}"
    );
}

/// A full run with two drafts of the same content of which OAS approved one: which entry became the
/// voucher cannot be told, so neither is taken over, and nothing asks to reverse the voucher.
#[test]
fn a_full_run_takes_over_neither_of_two_drafts_of_the_same_content() {
    let f = draft_fix();
    f.app.dispatcher.set_currency("SEK").unwrap();
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch(
            "INSERT INTO draft VALUES (5, '2025-06-02', 'Bank fee', 'Testbank', 'agent', '2025-06-02T09:00:00Z');
             INSERT INTO draft_line(draft_id, account, debit, credit, vat_code) VALUES
               (5, 4001, 500, 0, NULL), (5, 1001, 0, 500, NULL);",
        )
        .unwrap();
    ok(import(
        f.destination(),
        &admin(),
        &f.oas,
        &carry_and_post(&f),
    ));
    approve(&f, 2);
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch("DELETE FROM draft_line WHERE draft_id = 5; DELETE FROM draft WHERE id = 5;")
        .unwrap();
    let text = ok(import(
        f.destination(),
        &later(),
        &f.oas,
        &carry_and_post(&f),
    ))
    .to_string();
    assert!(
        text.contains(
            "OAS drafts 2 and 5 are no longer in the file and have the content of the voucher(s) A4"
        ),
        "{text}"
    );
    let moves = recs(&f.app, "accounting_move");
    for reference in ["A4", "OAS-DRAFT-2", "OAS-DRAFT-5"] {
        by(&moves, "reference", reference);
    }
    let rejected = by(&moves, "reference", "OAS-DRAFT-5").0.clone();
    call(&f, "accounting_move.cancel", json!({"id": rejected}));
    let text = ok(import(
        f.destination(),
        &Principal::user("root-third", &[ADMIN_GROUP]),
        &f.oas,
        &carry_and_post(&f),
    ))
    .to_string();
    assert!(
        text.contains("OAS draft 2 has the content of voucher A4")
            && !text.contains("cannot tell which of them was approved"),
        "{text}"
    );
}

/// OAS credits a sale that obop booked itself, and approves the credit before the sale. The file's
/// credit note then stands on obop's entry, so the report asks for a run with `--post` first, which
/// moves it to the voucher.
#[test]
fn a_credit_approved_before_the_sale_is_moved_off_the_obop_entry_first() {
    let f = draft_fix();
    f.app.dispatcher.set_currency("SEK").unwrap();
    let post = Options {
        post: true,
        ..opts(&f.docs)
    };
    ok(import(f.destination(), &admin(), &f.oas, &post));
    book_f2(&f);
    let own = move_of_invoice(&f, "F2").unwrap();
    credit_f2(&f);
    approve(&f, 4);
    ok(import(f.destination(), &later(), &f.oas, &post));
    approve(&f, 1);
    let dry = Options {
        dry_run: true,
        ..post.clone()
    };
    let text = ok(import(
        f.destination(),
        &Principal::user("root-third", &[ADMIN_GROUP]),
        &f.oas,
        &dry,
    ))
    .to_string();
    assert!(
        text.contains("run this import with --post first, then take back the entry made in obop"),
        "{text}"
    );
    ok(import(
        f.destination(),
        &Principal::user("root-fourth", &[ADMIN_GROUP]),
        &f.oas,
        &post,
    ));
    call(&f, "accounting_move.cancel", json!({"id": own}));
    let text = ok(import(
        f.destination(),
        &Principal::user("root-fifth", &[ADMIN_GROUP]),
        &f.oas,
        &post,
    ))
    .to_string();
    let moves = recs(&f.app, "accounting_move");
    let voucher = by(&moves, "reference", "A5").0.clone();
    assert_eq!(move_of_invoice(&f, "F2"), Some(voucher), "{text}");
}

/// A credit of part of the sale marks no item, so it keeps no entry: the second booking of the sale
/// that obop made can be taken back as the report says.
#[test]
fn a_partial_credit_of_the_file_keeps_no_second_booking_of_the_sale() {
    let f = draft_fix();
    f.app.dispatcher.set_currency("SEK").unwrap();
    let post = Options {
        post: true,
        ..opts(&f.docs)
    };
    ok(import(f.destination(), &admin(), &f.oas, &post));
    book_f2(&f);
    let own = move_of_invoice(&f, "F2").unwrap();
    credit_f2(&f);
    Connection::open(&f.oas)
        .unwrap()
        .execute_batch(
            "UPDATE invoice_line SET unit_price = 50000 WHERE invoice_id = 13;
             UPDATE draft_line SET debit = debit / 2, credit = credit / 2 WHERE draft_id = 4;",
        )
        .unwrap();
    approve(&f, 1);
    approve(&f, 4);
    let text = ok(import(f.destination(), &later(), &f.oas, &post)).to_string();
    assert!(text.contains("take back the entry made in obop"), "{text}");
    call(&f, "accounting_move.cancel", json!({"id": own}));
    let text = ok(import(
        f.destination(),
        &Principal::user("root-third", &[ADMIN_GROUP]),
        &f.oas,
        &post,
    ))
    .to_string();
    let moves = recs(&f.app, "accounting_move");
    let voucher = by(&moves, "reference", "A4").0.clone();
    assert_eq!(move_of_invoice(&f, "F2"), Some(voucher), "{text}");
}
