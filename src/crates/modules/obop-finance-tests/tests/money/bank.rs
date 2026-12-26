//! A bank transaction, its booking and its match say the same: the matched line is the bank's side
//! of the same amount, once; a reconciled one keeps its posted entry; a booked one is changed only
//! by taking the booking back; and nothing new goes on a closed account.

use super::support::Shop;
use obop_commands::CallError;
use serde_json::{Value as J, json};

const LINE: &str = "accounting_bank_statement_line";

fn account(shop: &Shop, code: &str) -> String {
    shop.id_by("accounting_account", "code", code)
}

/// A draft entry of the bank journal: `amount` on 1940 against `other`.
fn bank_entry(shop: &Shop, amount: i64, other: &str) -> String {
    let journal = shop.id_by("accounting_journal", "code", "BNK");
    let mv = shop.create(
        "accounting_move",
        json!({"journal_id": journal, "date": "2026-09-14"}),
    );
    let (debit, credit) = (amount.max(0), (-amount).max(0));
    for (code, debit, credit) in [("1940", debit, credit), (other, credit, debit)] {
        shop.create(
            "accounting_move_line",
            json!({"move_id": mv, "account_id": account(shop, code), "debit": debit,
                   "credit": credit}),
        );
    }
    mv
}

/// As the page does: name the entry line, then match.
fn match_to(shop: &Shop, line: &str, item: &str) -> Result<J, CallError> {
    shop.call(
        &format!("{LINE}.update"),
        json!({"id": line, "move_line_id": item}),
    )?;
    shop.call(&format!("{LINE}.match"), json!({"id": line}))
}

fn words(result: Result<J, CallError>) -> String {
    match result {
        Err(CallError::Handler(m)) => m,
        other => panic!("expected a refusal in words, got {other:?}"),
    }
}

fn field(shop: &Shop, line: &str, name: &str) -> J {
    shop.row(LINE, line).get(name).cloned().unwrap_or(J::Null)
}

#[test]
fn a_match_is_the_bank_side_of_the_same_amount_once() {
    let shop = Shop::ledger();
    let rent = bank_entry(&shop, -500_000, "3001");
    let item = shop.item(&rent, "1940");
    let small = shop.bank_line("BNK", -100);
    let m = words(match_to(&shop, &small, &item));
    assert!(m.contains("-5000.00") && m.contains("-1.00"), "{m}");
    // Money in is not matched to a cost line, only to the line on the bank account.
    let incoming = shop.bank_line("BNK", 500_000);
    let m = words(match_to(&shop, &incoming, &shop.item(&rent, "3001")));
    assert!(m.contains("bank account"), "{m}");
    let first = shop.bank_line("BNK", -500_000);
    match_to(&shop, &first, &item).unwrap();
    let second = shop.bank_line("BNK", -500_000);
    let m = words(match_to(&shop, &second, &item));
    assert!(m.contains("already matched"), "{m}");
    // The same through an edit of the state.
    let m = format!(
        "{:?}",
        shop.call(
            &format!("{LINE}.update"),
            json!({"id": second, "state": "matched"})
        )
    );
    assert!(m.contains("already matched"), "{m}");
    // A matched transaction keeps its amount.
    let m = shop.refusal(
        &format!("{LINE}.update"),
        json!({"id": first, "amount": -900_000}),
    );
    assert!(m.contains("undo the match"), "{m}");
    assert_eq!(field(&shop, &first, "amount"), json!(-500_000));
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": first, "label": "Rent"}),
    );
}

#[test]
fn a_reconciled_transaction_keeps_its_posted_entry() {
    let shop = Shop::ledger();
    let mv = bank_entry(&shop, -900_000, "3001");
    let line = shop.bank_line("BNK", -900_000);
    match_to(&shop, &line, &shop.item(&mv, "1940")).unwrap();
    let m = shop.refusal(&format!("{LINE}.reconcile"), json!({"id": line}));
    assert!(m.contains("not posted"), "{m}");
    // A matched entry is not cancelled under the transaction.
    let m = format!(
        "{:?}",
        shop.call("accounting_move.cancel", json!({"id": mv}))
    );
    assert!(m.contains("matched to a line"), "{m}");
    let m = format!(
        "{:?}",
        shop.call(
            "accounting_move.update",
            json!({"id": mv, "state": "cancelled"})
        )
    );
    assert!(m.contains("matched to a line"), "{m}");
    shop.post(&mv);
    shop.ok(&format!("{LINE}.reconcile"), json!({"id": line}));
    let m = format!(
        "{:?}",
        shop.call("accounting_move.reverse", json!({"id": mv}))
    );
    assert!(m.contains("reconciled bank transaction"), "{m}");
    let m = format!(
        "{:?}",
        shop.call(
            "accounting_move.update",
            json!({"id": mv, "state": "reversed"})
        )
    );
    assert!(m.contains("reconciled bank transaction"), "{m}");
    shop.ok(&format!("{LINE}.unreconcile"), json!({"id": line}));
    let opposite = shop.reverse(&mv);
    shop.post(&opposite);
    // Reversed, it is not reconciled again.
    let m = shop.refusal(&format!("{LINE}.reconcile"), json!({"id": line}));
    assert!(m.contains("cancelled or reversed"), "{m}");
}

#[test]
fn a_booked_transaction_is_changed_only_by_taking_the_booking_back() {
    let shop = Shop::ledger();
    let invoice = shop.invoice(None, &[100_000]);
    shop.ok("invoice.post", json!({"id": invoice}));
    shop.book(&invoice);
    let line = shop.bank_line("BNK", 125_000);
    let booked = shop.ok(
        "bank_matching.book",
        json!({"bank_line": line, "invoice": invoice}),
    );
    let payment = booked["move_id"].as_str().unwrap().to_string();
    let item = shop.item(&payment, "1940");
    match_to(&shop, &line, &item).unwrap();
    let receivable = field(&shop, &line, "settles_line_id");
    assert!(receivable.is_string());
    for change in [
        json!({"id": line, "amount": 500}),
        json!({"id": line, "date": "2026-09-01"}),
        json!({"id": line, "settles_line_id": null}),
    ] {
        let m = shop.refusal(&format!("{LINE}.update"), change);
        assert!(m.contains("Undo booking"), "{m}");
    }
    let m = shop.refusal(&format!("{LINE}.delete"), json!({"id": line}));
    assert!(m.contains("Undo booking"), "{m}");
    assert!(
        shop.call(&format!("{LINE}.bulk_delete"), json!({"ids": [line]}))
            .is_err()
    );
    // Unmatching would open the paid invoice again while the payment stays booked.
    let m = shop.refusal(&format!("{LINE}.unmatch"), json!({"id": line}));
    assert!(m.contains("Undo booking"), "{m}");
    assert_eq!(field(&shop, &line, "settles_line_id"), receivable);
    shop.ok("bank_matching.unbook", json!({"bank_line": line}));
    assert_eq!(field(&shop, &line, "state"), json!("unmatched"));
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": line, "amount": 500}),
    );
    shop.ok(&format!("{LINE}.delete"), json!({"id": line}));
}

#[test]
fn an_account_closed_to_new_postings_takes_no_new_line() {
    let shop = Shop::ledger();
    let old = shop.create(
        "accounting_account",
        json!({"code": "6000", "name": "Old costs", "account_type": "expense",
               "deprecated": true}),
    );
    let journal = shop.id_by("accounting_journal", "code", "S");
    let mv = shop.create(
        "accounting_move",
        json!({"journal_id": journal, "date": "2026-09-14"}),
    );
    let m = format!(
        "{:?}",
        shop.call(
            "accounting_move_line.create",
            json!({"move_id": mv, "account_id": old, "debit": 500, "credit": 0})
        )
    );
    assert!(m.contains("ref_not_allowed"), "{m}");
    let spent = shop.bank_line("BNK", -500);
    let m = shop.refusal(
        "bank_matching.book",
        json!({"bank_line": spent, "counter_account": "6000", "dry_run": true}),
    );
    assert!(m.contains("6000") && m.contains("closed"), "{m}");
    // An open item already on an account closed since is still paid there.
    let invoice = shop.invoice(None, &[100_000]);
    shop.ok("invoice.post", json!({"id": invoice}));
    shop.book(&invoice);
    let receivable = account(&shop, "1510");
    shop.ok(
        "accounting_account.update",
        json!({"id": receivable, "deprecated": true}),
    );
    let paid = shop.bank_line("BNK", 125_000);
    let booked = shop.ok(
        "bank_matching.book",
        json!({"bank_line": paid, "invoice": invoice}),
    );
    let payment = booked["move_id"].as_str().unwrap().to_string();
    assert_eq!(
        shop.sides(&payment),
        [("1510".into(), 0, 125_000), ("1940".into(), 125_000, 0)]
    );
}
