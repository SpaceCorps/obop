//! What is still open: Open items and Overdue list only what is yet to be paid, a journal item
//! carries the status of its entry, and the figures of the ledger count posted and reversed entries.

use super::support::Shop;
use serde_json::{Value as J, json};

/// An invoice of 1,000.00 and tax, due on 2 September, posted and booked to a draft entry.
fn due(shop: &Shop) -> (String, String) {
    let invoice = shop.invoice(None, &[100_000]);
    shop.ok(
        "invoice.update",
        json!({"id": invoice, "issue_date": "2026-09-01", "due_date": "2026-09-02"}),
    );
    shop.ok("invoice.post", json!({"id": invoice}));
    shop.book(&invoice);
    let entry = shop.entry_of(&invoice);
    (invoice, entry)
}

/// The journal items the filter `settled = false` lists, with `extra` conditions.
fn open(shop: &Shop, extra: J) -> Vec<String> {
    let mut filter = vec![json!({"field": "settled", "op": "eq", "value": false})];
    filter.extend(extra.as_array().cloned().unwrap_or_default());
    let found = shop.ok(
        "accounting_move_line.search",
        json!({"filter": filter, "limit": 200}),
    );
    let mut ids: Vec<String> = found["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    ids
}

fn overdue(shop: &Shop) -> Vec<String> {
    open(
        shop,
        json!([{"field": "due_on", "op": "lt", "value": "2026-09-14"}]),
    )
}

/// The status each line of the entry carries.
fn states(shop: &Shop, entry: &str) -> Vec<J> {
    shop.rows("accounting_move_line")
        .into_iter()
        .filter(|(_, l)| l["move_id"] == json!(entry))
        .map(|(_, l)| l.get("entry_state").cloned().unwrap_or(J::Null))
        .collect()
}

#[test]
fn nothing_is_open_on_what_is_credited_reversed_cancelled_or_paid() {
    let shop = Shop::ledger();
    // Credited: the credit note and both entries posted.
    let (credited, sale) = due(&shop);
    shop.post(&sale);
    let receivable = shop.item(&sale, "1510");
    assert_eq!(overdue(&shop), std::slice::from_ref(&receivable));
    let made = shop.ok("invoice_credit.create", json!({"invoice": credited}));
    let (note, back) = (
        made["credit_invoice_id"].as_str().unwrap().to_string(),
        made["move_id"].as_str().unwrap().to_string(),
    );
    // The draft credit takes the item back; its own lines are no open items.
    assert_eq!(overdue(&shop), Vec::<String>::new());
    assert_eq!(open(&shop, json!([])), Vec::<String>::new());
    shop.ok("invoice.post", json!({"id": note}));
    shop.post(&back);
    assert_eq!(open(&shop, json!([])), Vec::<String>::new());
    assert_eq!(states(&shop, &back), vec![json!("posted"); 3]);

    // Reversed: the opposite entry posted.
    let (_, sale) = due(&shop);
    shop.post(&sale);
    let opposite = shop.reverse(&sale);
    assert_eq!(states(&shop, &sale), vec![json!("reversed"); 3]);
    assert_eq!(states(&shop, &opposite), vec![json!("draft"); 3]);
    shop.post(&opposite);
    assert_eq!(open(&shop, json!([])), Vec::<String>::new());

    // The draft entry cancelled.
    let (_, sale) = due(&shop);
    shop.ok("accounting_move.cancel", json!({"id": sale}));
    assert_eq!(states(&shop, &sale), vec![json!("cancelled"); 3]);
    assert_eq!(overdue(&shop), Vec::<String>::new());

    // Paid from the bank: neither side of the payment is open.
    let (paid, sale) = due(&shop);
    shop.post(&sale);
    let line = shop.bank_line("BNK", 125_000);
    let booked = shop.ok(
        "bank_matching.book",
        json!({"bank_line": line, "invoice": paid}),
    );
    shop.post(booked["move_id"].as_str().unwrap());
    assert_eq!(open(&shop, json!([])), Vec::<String>::new());

    // The one invoice that is owed.
    let (_, sale) = due(&shop);
    shop.post(&sale);
    let owed = shop.item(&sale, "1510");
    assert_eq!(overdue(&shop), std::slice::from_ref(&owed));
    assert_eq!(open(&shop, json!([])), [owed]);
}

#[test]
fn a_credit_or_a_payment_taken_back_opens_the_item_again() {
    let shop = Shop::ledger();
    let (invoice, sale) = due(&shop);
    shop.post(&sale);
    let receivable = shop.item(&sale, "1510");
    let made = shop.ok("invoice_credit.create", json!({"invoice": invoice}));
    let note = made["credit_invoice_id"].as_str().unwrap();
    assert_eq!(overdue(&shop), Vec::<String>::new());
    shop.ok("invoice.cancel", json!({"id": note}));
    assert_eq!(overdue(&shop), std::slice::from_ref(&receivable));

    let line = shop.bank_line("BNK", 125_000);
    shop.ok(
        "bank_matching.book",
        json!({"bank_line": line, "invoice": invoice}),
    );
    assert_eq!(open(&shop, json!([])), Vec::<String>::new());
    shop.ok("bank_matching.unbook", json!({"bank_line": line}));
    assert_eq!(open(&shop, json!([])), [receivable]);
}

#[test]
fn a_credited_or_reversed_invoice_is_offered_no_payment() {
    let shop = Shop::ledger();
    let (credited, sale) = due(&shop);
    shop.post(&sale);
    shop.ok("invoice_credit.create", json!({"invoice": credited}));
    let (reversed, sale) = due(&shop);
    shop.post(&sale);
    let opposite = shop.reverse(&sale);
    shop.post(&opposite);
    let (owed, sale) = due(&shop);
    shop.post(&sale);
    let line = shop.bank_line("BNK", 125_000);
    let offered = shop.ok("bank_matching.suggest", json!({"bank_line": line}));
    let ids: Vec<&J> = offered["suggestions"][0]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["invoice_id"])
        .collect();
    assert_eq!(ids, [&json!(owed)]);
    let why = shop.refusal(
        "bank_matching.book",
        json!({"bank_line": line, "invoice": credited}),
    );
    assert!(why.contains("was credited"), "{why}");
    let why = shop.refusal(
        "bank_matching.book",
        json!({"bank_line": line, "invoice": reversed}),
    );
    assert!(why.contains("was reversed"), "{why}");
}

#[test]
fn the_ledger_figures_leave_drafts_and_cancelled_entries_out() {
    let shop = Shop::ledger();
    let (_, posted) = due(&shop);
    shop.post(&posted);
    let (_, reversed) = due(&shop);
    shop.post(&reversed);
    shop.reverse(&reversed);
    due(&shop);
    let (_, cancelled) = due(&shop);
    shop.ok("accounting_move.cancel", json!({"id": cancelled}));
    let sums = shop.ok(
        "accounting_move_line.search",
        json!({"aggregate": {"group_by": ["account_id"],
                             "measures": [{"op": "sum", "field": "ledger_debit"},
                                          {"op": "sum", "field": "ledger_credit"}]}}),
    );
    let account = shop.id_by("accounting_account", "code", "1510");
    let of = sums["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["key"]["account_id"] == json!(account))
        .unwrap();
    // The posted entry and the reversed one; not the draft opposite, the draft or the cancelled.
    assert_eq!(of["measures"]["sum:ledger_debit"], json!(250_000));
    assert_eq!(of["measures"]["sum:ledger_credit"], json!(0));
}

#[test]
fn the_lines_of_a_big_entry_and_of_a_changed_account_follow() {
    let shop = Shop::ledger();
    let journal = shop.id_by("accounting_journal", "code", "BNK");
    let entry = shop.create("accounting_move", json!({"journal_id": journal}));
    // More lines than an action may write: the copies are the engine's own writes.
    let (bank, income) = (
        shop.id_by("accounting_account", "code", "1940"),
        shop.id_by("accounting_account", "code", "3001"),
    );
    let mut rows: Vec<J> = (0..600)
        .map(|_| json!({"move_id": entry, "account_id": income, "credit": 1}))
        .collect();
    rows.push(json!({"move_id": entry, "account_id": bank, "debit": 600}));
    shop.ok("accounting_move_line.bulk_create", json!({"rows": rows}));
    shop.post(&entry);
    assert_eq!(states(&shop, &entry), vec![json!("posted"); 601]);
    // Neither account keeps open items.
    assert_eq!(open(&shop, json!([])), Vec::<String>::new());
    // The bank account is reconciled from now on, so its line is open.
    shop.ok(
        "accounting_account.update",
        json!({"id": bank, "reconcile": true}),
    );
    assert_eq!(open(&shop, json!([])), [shop.item(&entry, "1940")]);
}

#[test]
fn an_update_from_0_7_0_gives_the_lines_of_before_their_copies() {
    use obop_commands::Value;
    use obop_pkg::migrate::{build_ops, steps_for};
    use obop_pkg::{Bundled, Manifest, Marketplace};

    let shop = Shop::ledger();
    let (_, sale) = due(&shop);
    shop.post(&sale);
    let (_, cancelled) = due(&shop);
    shop.ok("accounting_move.cancel", json!({"id": cancelled}));
    // As 0.7.0 stored them: without the copies.
    let copies = ["entry_state", "account_type", "account_reconcile"];
    for (id, _) in shop.rows("accounting_move_line") {
        let none = copies
            .iter()
            .map(|f| (f.to_string(), Value::Null))
            .collect();
        shop.app
            .store
            .update("accounting_move_line", &id, none)
            .unwrap();
    }
    assert!(!overdue(&shop).is_empty());

    let new = Manifest::parse(&Bundled.fetch("accounting").unwrap()).unwrap();
    let from = obop_pkg::semver::Version::new(0, 7, 0);
    let steps = steps_for(&new, &from);
    let backend = shop.app.store.backend();
    let ops = build_ops(&*backend, &steps).unwrap();
    backend.apply(&ops).unwrap();

    assert_eq!(states(&shop, &sale), vec![json!("posted"); 3]);
    assert_eq!(states(&shop, &cancelled), vec![json!("cancelled"); 3]);
    assert_eq!(overdue(&shop), [shop.item(&sale, "1510")]);
}
