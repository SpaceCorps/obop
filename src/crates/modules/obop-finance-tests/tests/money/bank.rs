//! A bank transaction, its booking and its match say the same: the matched line is the bank's side
//! of the same amount, once; an entry line belongs to one transaction, whether that one matches it,
//! pays it or booked it as its bank side; a reconciled one keeps its posted entry; a booked one is
//! changed only by taking the booking back; and nothing new goes on a closed account.

use super::support::{Shop, admin};
use obop_commands::{CallError, Principal, Value, Vault};
use serde_json::{Value as J, json};

const LINE: &str = "accounting_bank_statement_line";

fn account(shop: &Shop, code: &str) -> String {
    shop.id_by("accounting_account", "code", code)
}

/// A draft entry of the bank journal: `amount` on 1940 against `other`.
fn bank_entry(shop: &Shop, amount: i64, other: &str) -> String {
    draft_entry(shop, ("BNK", "1940"), amount, other)
}

/// A draft entry of a bank `journal`: `amount` on its account `bank` against `other`.
fn draft_entry(shop: &Shop, (journal, bank): (&str, &str), amount: i64, other: &str) -> String {
    let journal = shop.id_by("accounting_journal", "code", journal);
    let mv = shop.create(
        "accounting_move",
        json!({"journal_id": journal, "date": "2026-09-14"}),
    );
    let (debit, credit) = (amount.max(0), (-amount).max(0));
    for (code, debit, credit) in [(bank, debit, credit), (other, credit, debit)] {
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

/// A ledger with a second bank account, 1930 of the journal `SAV`, and 1940 reconciled: a line on
/// 1940 is then the bank side of a transaction of `BNK` and also an open item that one of `SAV`
/// pays.
fn two_banks() -> Shop {
    let shop = Shop::ledger();
    let savings = shop.create(
        "accounting_account",
        json!({"code": "1930", "name": "Test 1930", "account_type": "asset_cash"}),
    );
    shop.create(
        "accounting_journal",
        json!({"name": "Savings", "code": "SAV", "kind": "bank", "default_account_id": savings}),
    );
    shop.ok(
        "accounting_account.update",
        json!({"id": account(&shop, "1940"), "reconcile": true}),
    );
    shop
}

/// A transaction that is created saying it pays `item`; a create is not held to the rule, its
/// booking and its match are.
fn created_paying(shop: &Shop, journal: &str, amount: i64, item: &str) -> String {
    let journal = shop.id_by("accounting_journal", "code", journal);
    shop.create(
        LINE,
        json!({"journal_id": journal, "date": "2026-09-14", "label": "Invented payment",
               "amount": amount, "state": "unmatched", "settles_line_id": item}),
    )
}

/// `bank_matching.book` and its dry run refuse, in words that hold `why`.
fn not_booked(shop: &Shop, input: J, why: &str) {
    for dry_run in [true, false] {
        let mut input = input.clone();
        input["dry_run"] = json!(dry_run);
        let m = shop.refusal("bank_matching.book", input);
        assert!(m.contains(why), "{m}");
    }
}

#[test]
fn an_item_a_transaction_is_matched_to_is_not_paid_by_another() {
    let shop = two_banks();
    let entry = bank_entry(&shop, 500_000, "3001");
    let item = shop.item(&entry, "1940");
    let first = shop.bank_line("BNK", 500_000);
    match_to(&shop, &first, &item).unwrap();

    // Not by an edit that names it,
    let second = shop.bank_line("SAV", 500_000);
    let m = shop.refusal(
        &format!("{LINE}.update"),
        json!({"id": second, "settles_line_id": item}),
    );
    assert!(m.contains("already matched"), "{m}");
    assert_eq!(field(&shop, &second, "settles_line_id"), J::Null);
    // and not by booking one that was created naming it.
    let third = created_paying(&shop, "SAV", 500_000, &item);
    not_booked(&shop, json!({"bank_line": third}), "already matched");
    assert!(shop.rows("bank_matching").is_empty());
    assert_eq!(shop.rows("accounting_move").len(), 1);

    // Nor is the match reconciled while another transaction says it pays the item.
    shop.post(&entry);
    let m = shop.refusal(&format!("{LINE}.reconcile"), json!({"id": first}));
    assert!(m.contains("already pays"), "{m}");
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": third, "settles_line_id": null}),
    );
    shop.ok(&format!("{LINE}.reconcile"), json!({"id": first}));
}

#[test]
fn an_item_a_transaction_pays_is_not_matched_by_another() {
    let shop = two_banks();
    let item = shop.item(&bank_entry(&shop, 500_000, "3001"), "1940");
    let payer = shop.bank_line("SAV", 500_000);
    let pays = json!({"id": payer, "settles_line_id": item});
    shop.ok(&format!("{LINE}.update"), pays.clone());
    // Saying so again is no new claim.
    shop.ok(&format!("{LINE}.update"), pays);

    let other = shop.bank_line("BNK", 500_000);
    let m = words(match_to(&shop, &other, &item));
    assert!(m.contains("already pays"), "{m}");
    let m = shop.refusal(
        &format!("{LINE}.update"),
        json!({"id": other, "state": "matched"}),
    );
    assert!(m.contains("already pays"), "{m}");
    // Nor once the payment is booked.
    shop.ok("bank_matching.book", json!({"bank_line": payer}));
    let m = shop.refusal(&format!("{LINE}.match"), json!({"id": other}));
    assert!(m.contains("already pays"), "{m}");
    assert_eq!(field(&shop, &other, "state"), json!("unmatched"));
}

#[test]
fn the_bank_side_of_a_booking_waits_for_its_own_transaction() {
    let shop = two_banks();
    let own = shop.bank_line("BNK", -500_000);
    let booked = shop.ok(
        "bank_matching.book",
        json!({"bank_line": own, "counter_account": "3001"}),
    );
    let side = shop.item(booked["move_id"].as_str().unwrap(), "1940");

    // Booked and not matched yet: no other transaction matches it,
    let other = shop.bank_line("BNK", -500_000);
    let m = words(match_to(&shop, &other, &side));
    assert!(m.contains("bank line of another"), "{m}");
    let m = shop.refusal(
        &format!("{LINE}.update"),
        json!({"id": other, "state": "matched"}),
    );
    assert!(m.contains("bank line of another"), "{m}");
    // or pays it.
    let saver = shop.bank_line("SAV", -500_000);
    let m = shop.refusal(
        &format!("{LINE}.update"),
        json!({"id": saver, "settles_line_id": side}),
    );
    assert!(m.contains("bank line of another"), "{m}");
    let created = created_paying(&shop, "SAV", -500_000, &side);
    not_booked(&shop, json!({"bank_line": created}), "bank line of another");
    assert_eq!(shop.rows("bank_matching").len(), 1);
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": created, "settles_line_id": null}),
    );

    // Its own transaction takes it, although the refused one still names it.
    assert_eq!(field(&shop, &other, "move_line_id"), json!(side));
    match_to(&shop, &own, &side).unwrap();
    assert_eq!(field(&shop, &own, "state"), json!("matched"));
}

#[test]
fn the_other_side_of_a_transfer_is_the_other_banks_to_match() {
    let shop = two_banks();
    let out = shop.bank_line("BNK", -500_000);
    let booked = shop.ok(
        "bank_matching.book",
        json!({"bank_line": out, "counter_account": "1930"}),
    );
    let entry = booked["move_id"].as_str().unwrap();
    let incoming = shop.bank_line("SAV", 500_000);
    match_to(&shop, &incoming, &shop.item(entry, "1930")).unwrap();
    match_to(&shop, &out, &shop.item(entry, "1940")).unwrap();
    shop.post(entry);
    shop.ok(&format!("{LINE}.reconcile"), json!({"id": incoming}));
    shop.ok(&format!("{LINE}.reconcile"), json!({"id": out}));
}

/// A payment of 100.00 is booked and its draft split by hand: a cost of 200.00, of which 100.00
/// came from the cash box `CSH` on 1910. Returns the booked transaction, the line of the entry on
/// its bank account and the cash line.
fn split_booking(shop: &Shop) -> (String, String, String) {
    let cash = shop.create(
        "accounting_account",
        json!({"code": "1910", "name": "Test 1910", "account_type": "asset_cash"}),
    );
    shop.create(
        "accounting_account",
        json!({"code": "6000", "name": "Test 6000", "account_type": "expense"}),
    );
    shop.create(
        "accounting_journal",
        json!({"name": "Cash", "code": "CSH", "kind": "cash", "default_account_id": cash}),
    );
    let own = shop.bank_line("BNK", -10_000);
    let booked = shop.ok(
        "bank_matching.book",
        json!({"bank_line": own, "counter_account": "6000"}),
    );
    let entry = booked["move_id"].as_str().unwrap();
    shop.ok(
        "accounting_move_line.update",
        json!({"id": shop.item(entry, "6000"), "debit": 20_000}),
    );
    shop.create(
        "accounting_move_line",
        json!({"move_id": entry, "account_id": cash, "debit": 0, "credit": 10_000}),
    );
    (own, shop.item(entry, "1940"), shop.item(entry, "1910"))
}

#[test]
fn what_a_split_entry_takes_from_cash_is_the_cash_transactions_to_match() {
    let shop = two_banks();
    let (own, side, from_cash) = split_booking(&shop);
    match_to(&shop, &shop.bank_line("CSH", -10_000), &from_cash).unwrap();
    // The line on the bank account still waits for its own transaction alone.
    let m = words(match_to(&shop, &shop.bank_line("BNK", -10_000), &side));
    assert!(m.contains("bank line of another"), "{m}");
    match_to(&shop, &own, &side).unwrap();
}

#[test]
fn a_cash_line_another_transaction_pays_is_not_the_booked_ones_to_match() {
    let shop = two_banks();
    let (own, side, from_cash) = split_booking(&shop);
    let claimant = shop.bank_line("SAV", -10_000);
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": claimant, "settles_line_id": from_cash}),
    );
    let m = words(match_to(&shop, &own, &from_cash));
    assert!(m.contains("already pays"), "{m}");
    match_to(&shop, &own, &side).unwrap();
}

#[test]
fn a_booking_off_the_account_of_its_journal_keeps_its_bank_line() {
    let shop = two_banks();
    shop.create(
        "accounting_journal",
        json!({"name": "Loose", "code": "NOD", "kind": "bank"}),
    );
    // Booked on another bank account than the journal's, and from a journal that has none.
    for (journal, amount) in [("BNK", -10_000), ("NOD", -20_000)] {
        let own = shop.bank_line(journal, amount);
        let booked = shop.ok(
            "bank_matching.book",
            json!({"bank_line": own, "counter_account": "3001", "bank_account": "1930"}),
        );
        let side = shop.item(booked["move_id"].as_str().unwrap(), "1930");
        let other = shop.bank_line("SAV", amount);
        let m = words(match_to(&shop, &other, &side));
        assert!(m.contains("bank line of another"), "{m}");
        match_to(&shop, &own, &side).unwrap();
    }
}

#[test]
fn money_in_transit_is_paid_in_by_the_other_banks_transaction() {
    let shop = two_banks();
    shop.create(
        "accounting_account",
        json!({"code": "1920", "name": "Test 1920", "account_type": "asset_current",
               "reconcile": true}),
    );
    let out = shop.bank_line("BNK", -700_000);
    let sent = shop.ok(
        "bank_matching.book",
        json!({"bank_line": out, "counter_account": "1920"}),
    );
    let sent = sent["move_id"].as_str().unwrap();
    // The counter line of a booking is an item like any other.
    let incoming = shop.bank_line("SAV", 700_000);
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": incoming, "settles_line_id": shop.item(sent, "1920")}),
    );
    let received = shop.ok("bank_matching.book", json!({"bank_line": incoming}));
    let received = received["move_id"].as_str().unwrap();
    match_to(&shop, &incoming, &shop.item(received, "1930")).unwrap();
    match_to(&shop, &out, &shop.item(sent, "1940")).unwrap();
}

#[test]
fn a_journal_item_left_on_an_unmatched_transaction_holds_nothing() {
    let shop = two_banks();
    let paid = shop.item(&bank_entry(&shop, 500_000, "3001"), "1940");
    let matched = shop.item(&bank_entry(&shop, 500_000, "3001"), "1940");
    // Named on a transaction, never matched.
    for item in [&paid, &matched] {
        let line = shop.bank_line("BNK", 500_000);
        shop.ok(
            &format!("{LINE}.update"),
            json!({"id": line, "move_line_id": item}),
        );
    }
    let payer = shop.bank_line("SAV", 500_000);
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": payer, "settles_line_id": paid}),
    );
    shop.ok("bank_matching.book", json!({"bank_line": payer}));
    let other = shop.bank_line("BNK", 500_000);
    match_to(&shop, &other, &matched).unwrap();
}

#[test]
fn an_item_is_free_again_after_unmatch_or_unbook() {
    let shop = two_banks();
    let item = shop.item(&bank_entry(&shop, 500_000, "3001"), "1940");
    let first = shop.bank_line("BNK", 500_000);
    match_to(&shop, &first, &item).unwrap();
    let payer = shop.bank_line("SAV", 500_000);
    let pays = json!({"id": payer, "settles_line_id": item});
    let m = shop.refusal(&format!("{LINE}.update"), pays.clone());
    assert!(m.contains("already matched"), "{m}");
    shop.ok(&format!("{LINE}.unmatch"), json!({"id": first}));
    shop.ok(&format!("{LINE}.update"), pays);
    shop.ok("bank_matching.book", json!({"bank_line": payer}));

    let other = shop.bank_line("BNK", 500_000);
    let m = words(match_to(&shop, &other, &item));
    assert!(m.contains("already pays"), "{m}");
    shop.ok("bank_matching.unbook", json!({"bank_line": payer}));
    match_to(&shop, &other, &item).unwrap();
}

#[test]
fn an_invoice_whose_item_is_matched_is_neither_offered_nor_paid() {
    let shop = Shop::ledger();
    // A bank journal on the receivable account: there a transaction is matched to a receivable.
    shop.create(
        "accounting_journal",
        json!({"name": "Clearing", "code": "CLR", "kind": "bank",
               "default_account_id": account(&shop, "1510")}),
    );
    let invoice = shop.invoice(None, &[100_000]);
    shop.ok("invoice.post", json!({"id": invoice}));
    shop.book(&invoice);
    let holder = shop.bank_line("CLR", 125_000);
    match_to(&shop, &holder, &shop.item(&shop.entry_of(&invoice), "1510")).unwrap();

    let line = shop.bank_line("BNK", 125_000);
    let offered = || -> Vec<J> {
        let found = shop.ok("bank_matching.suggest", json!({"bank_line": line}));
        let candidates = found["suggestions"][0]["candidates"].as_array().unwrap();
        candidates.iter().map(|c| c["invoice_id"].clone()).collect()
    };
    assert_eq!(offered(), Vec::<J>::new());
    let input = json!({"bank_line": line, "invoice": invoice});
    not_booked(&shop, input.clone(), "already matched");
    assert!(shop.rows("bank_matching").is_empty());
    // Unmatched, the transaction still names the item and holds it no more.
    shop.ok(&format!("{LINE}.unmatch"), json!({"id": holder}));
    assert_eq!(offered(), [json!(invoice)]);
    shop.ok("bank_matching.book", input);
}

#[test]
fn an_agents_proposal_is_held_to_it_when_a_person_approves_it() {
    let shop = two_banks();
    // Agents outside the app propose their changes (D124).
    shop.ok("ai.configure", json!({"external_level": 2}));
    let item = shop.item(&bank_entry(&shop, 500_000, "3001"), "1940");
    let agent = Principal::agent("bot", &["accounting.user"], &["accounting.user"]);
    let proposed = |command: &str, input: J| match shop.call_as(&agent, command, input) {
        Err(CallError::ApprovalRequired { plan_id }) => plan_id,
        other => panic!("{command}: expected a proposal, got {other:?}"),
    };
    // Proposed while the item is free: a payment of it, and a match by either way of asking.
    let payer = shop.bank_line("SAV", 500_000);
    let other = shop.bank_line("BNK", 500_000);
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": other, "move_line_id": item}),
    );
    let plans = [
        proposed(
            &format!("{LINE}.update"),
            json!({"id": payer, "settles_line_id": item}),
        ),
        proposed(
            &format!("{LINE}.update"),
            json!({"id": other, "state": "matched"}),
        ),
        proposed(&format!("{LINE}.match"), json!({"id": other})),
    ];
    // Before anyone decides, a person matches another transaction to the item.
    let first = shop.bank_line("BNK", 500_000);
    match_to(&shop, &first, &item).unwrap();
    for plan in plans {
        let r = shop
            .app
            .dispatcher
            .approve(&admin(), &mut Vault::new(), &plan);
        assert!(format!("{r:?}").contains("already matched"), "{r:?}");
    }
    assert_eq!(field(&shop, &payer, "settles_line_id"), J::Null);
    assert_eq!(field(&shop, &other, "state"), json!("unmatched"));
}

/// What the refusal of a transaction for the item it says it pays holds.
const PAYS_ANOTHERS: &str = "this transaction pays belongs";

#[test]
fn a_transaction_that_says_it_pays_a_held_item_is_not_matched_to_another_line() {
    let shop = two_banks();
    let entry = bank_entry(&shop, 500_000, "3001");
    let item = shop.item(&entry, "1940");
    let first = shop.bank_line("BNK", 500_000);
    match_to(&shop, &first, &item).unwrap();

    // Created saying it pays the item, and matched instead of booked: to a line of its own.
    let second = created_paying(&shop, "SAV", 500_000, &item);
    let own = shop.item(
        &draft_entry(&shop, ("SAV", "1930"), 500_000, "3001"),
        "1930",
    );
    let m = words(match_to(&shop, &second, &own));
    assert!(m.contains(PAYS_ANOTHERS), "{m}");
    assert!(m.contains("remove it from the paying transaction"), "{m}");
    let m = shop.refusal(
        &format!("{LINE}.update"),
        json!({"id": second, "state": "matched"}),
    );
    assert!(m.contains(PAYS_ANOTHERS), "{m}");
    assert_eq!(field(&shop, &second, "state"), json!("unmatched"));

    // An edit that says the same item again names nothing new.
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": second, "label": "Invented twice", "settles_line_id": item}),
    );
    // Without the item it is matched, and the first is reconciled.
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": second, "settles_line_id": null}),
    );
    shop.ok(&format!("{LINE}.match"), json!({"id": second}));
    shop.post(&entry);
    shop.ok(&format!("{LINE}.reconcile"), json!({"id": first}));
}

#[test]
fn a_booked_bank_line_named_as_paid_stays_its_own_transactions() {
    let shop = two_banks();
    let own = shop.bank_line("BNK", -500_000);
    let booked = shop.ok(
        "bank_matching.book",
        json!({"bank_line": own, "counter_account": "3001"}),
    );
    let entry = booked["move_id"].as_str().unwrap();
    let side = shop.item(entry, "1940");

    // Created saying it pays that line: it is neither booked nor matched while it says so,
    let claimant = created_paying(&shop, "SAV", -500_000, &side);
    not_booked(
        &shop,
        json!({"bank_line": claimant}),
        "bank line of another",
    );
    let elsewhere = draft_entry(&shop, ("SAV", "1930"), -500_000, "3001");
    let m = words(match_to(&shop, &claimant, &shop.item(&elsewhere, "1930")));
    assert!(m.contains(PAYS_ANOTHERS), "{m}");
    // and it does not keep the line from its own transaction, to match or to reconcile.
    match_to(&shop, &own, &side).unwrap();
    shop.post(entry);
    shop.ok(&format!("{LINE}.reconcile"), json!({"id": own}));
}

/// Write `fields` of a bank transaction past the engine, as a database from before a rule may hold
/// them.
fn written(shop: &Shop, line: &str, fields: &[(&str, &str)]) {
    let fields = fields
        .iter()
        .map(|(k, v)| (k.to_string(), Value::text(v)))
        .collect();
    shop.app.store.update(LINE, line, fields).unwrap();
}

#[test]
fn what_two_transactions_held_before_the_rule_waits_until_one_lets_go() {
    let shop = two_banks();
    let entry = bank_entry(&shop, 500_000, "3001");
    let item = shop.item(&entry, "1940");
    let payer = shop.bank_line("SAV", 500_000);
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": payer, "settles_line_id": item}),
    );
    let booked = shop.ok("bank_matching.book", json!({"bank_line": payer}));
    let payment = booked["move_id"].as_str().unwrap();
    // The item was paid by one and matched by another.
    let other = shop.bank_line("BNK", 500_000);
    written(
        &shop,
        &other,
        &[("move_line_id", &item), ("state", "matched")],
    );

    // The payer is not matched to the bank line of its own booking,
    let m = words(match_to(&shop, &payer, &shop.item(payment, "1930")));
    assert!(m.contains(PAYS_ANOTHERS), "{m}");
    // and is told what a booked transaction can do about it,
    assert!(
        m.contains("use Undo booking on the paying transaction"),
        "{m}"
    );
    // and the other is not reconciled.
    shop.post(&entry);
    let m = shop.refusal(&format!("{LINE}.reconcile"), json!({"id": other}));
    assert!(m.contains("already pays"), "{m}");
    // Taking the booking back frees the item.
    shop.ok("bank_matching.unbook", json!({"bank_line": payer}));
    shop.ok(&format!("{LINE}.reconcile"), json!({"id": other}));
}

#[test]
fn a_booked_payment_of_a_booked_bank_line_keeps_it_too() {
    let shop = two_banks();
    let own = shop.bank_line("BNK", -700_000);
    let booked = shop.ok(
        "bank_matching.book",
        json!({"bank_line": own, "counter_account": "3001"}),
    );
    let side = shop.item(booked["move_id"].as_str().unwrap(), "1940");
    // A payment that was booked, and names the bank line of `own`'s booking as what it paid.
    let item = shop.item(&bank_entry(&shop, -700_000, "3001"), "1940");
    let payer = shop.bank_line("SAV", -700_000);
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": payer, "settles_line_id": item}),
    );
    shop.ok("bank_matching.book", json!({"bank_line": payer}));
    written(&shop, &payer, &[("settles_line_id", &side)]);

    let m = words(match_to(&shop, &own, &side));
    assert!(m.contains("already pays"), "{m}");
    shop.ok("bank_matching.unbook", json!({"bank_line": payer}));
    match_to(&shop, &own, &side).unwrap();
}

/// `bank_matching.unbook` and its dry run refuse, in words that hold `why`, and keep the booking.
fn not_unbooked(shop: &Shop, line: &str, why: &str) {
    let before = (shop.rows("bank_matching"), shop.rows("accounting_move"));
    for dry_run in [true, false] {
        let input = json!({"bank_line": line, "dry_run": dry_run});
        let m = shop.refusal("bank_matching.unbook", input);
        assert!(m.contains(why), "{m}");
    }
    let after = (shop.rows("bank_matching"), shop.rows("accounting_move"));
    assert_eq!(after, before);
}

/// What `unbook` says of an entry another transaction is matched to, and of one it pays.
const MATCHED_THERE: &str = "is matched to a line of this entry";
const PAID_THERE: &str = "Another bank transaction pays a line of this entry";

/// `amount` of `BNK` booked against 1920, money on its way between the banks, which is reconciled.
/// Returns the booked transaction and its draft entry.
fn in_transit(shop: &Shop, amount: i64) -> (String, String) {
    if shop
        .rows("accounting_account")
        .iter()
        .all(|(_, a)| a["code"] != "1920")
    {
        shop.create(
            "accounting_account",
            json!({"code": "1920", "name": "Test 1920", "account_type": "asset_current",
                   "reconcile": true}),
        );
    }
    let out = shop.bank_line("BNK", amount);
    let sent = shop.ok(
        "bank_matching.book",
        json!({"bank_line": out, "counter_account": "1920"}),
    );
    (out, sent["move_id"].as_str().unwrap().to_string())
}

#[test]
fn a_booked_transfer_is_not_taken_back_under_the_other_banks_match() {
    let shop = two_banks();
    let out = shop.bank_line("BNK", -500_000);
    let booked = shop.ok(
        "bank_matching.book",
        json!({"bank_line": out, "counter_account": "1930"}),
    );
    let entry = booked["move_id"].as_str().unwrap();
    // Its own transaction is matched to the entry too: that one does not stop itself.
    match_to(&shop, &out, &shop.item(entry, "1940")).unwrap();
    let incoming = shop.bank_line("SAV", 500_000);
    let other_side = shop.item(entry, "1930");
    match_to(&shop, &incoming, &other_side).unwrap();
    not_unbooked(&shop, &out, MATCHED_THERE);
    assert_eq!(field(&shop, &out, "state"), json!("matched"));

    // As the words say: the other match is undone, and then the booking is taken back. The item
    // left on the unmatched transaction holds nothing.
    shop.ok(&format!("{LINE}.unmatch"), json!({"id": incoming}));
    assert_eq!(field(&shop, &incoming, "move_line_id"), json!(other_side));
    shop.ok("bank_matching.unbook", json!({"bank_line": out}));
    assert_eq!(shop.state("accounting_move", entry), "cancelled");
    assert_eq!(field(&shop, &out, "state"), json!("unmatched"));
}

#[test]
fn a_booked_entry_is_not_cancelled_under_the_cash_match_of_its_split_line() {
    let shop = two_banks();
    let (own, _, from_cash) = split_booking(&shop);
    let cash = shop.bank_line("CSH", -10_000);
    match_to(&shop, &cash, &from_cash).unwrap();
    not_unbooked(&shop, &own, MATCHED_THERE);
    shop.ok(&format!("{LINE}.unmatch"), json!({"id": cash}));
    shop.ok("bank_matching.unbook", json!({"bank_line": own}));
}

#[test]
fn a_booked_entry_is_not_cancelled_under_the_booking_that_pays_its_line() {
    let shop = two_banks();
    let (out, sent) = in_transit(&shop, -700_000);
    let incoming = shop.bank_line("SAV", 700_000);
    let item = shop.item(&sent, "1920");
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": incoming, "settles_line_id": item}),
    );
    let received = shop.ok("bank_matching.book", json!({"bank_line": incoming}));
    let received = received["move_id"].as_str().unwrap();
    // Booked, and not matched: the payment uses the line.
    not_unbooked(&shop, &out, PAID_THERE);
    // Nor once each is matched to the bank line of its own entry: the payment still uses the line.
    match_to(&shop, &incoming, &shop.item(received, "1930")).unwrap();
    match_to(&shop, &out, &shop.item(&sent, "1940")).unwrap();
    not_unbooked(&shop, &out, PAID_THERE);

    // Its own Undo booking is not held back by the other, and frees it.
    shop.ok("bank_matching.unbook", json!({"bank_line": incoming}));
    shop.ok("bank_matching.unbook", json!({"bank_line": out}));
    assert_eq!(shop.state("accounting_move", &sent), "cancelled");
}

#[test]
fn a_booked_entry_is_not_cancelled_under_a_match_that_pays_its_line() {
    let shop = two_banks();
    let (out, sent) = in_transit(&shop, -700_000);
    // Never booked: it pays the line and is matched to an entry of its own.
    let incoming = shop.bank_line("SAV", 700_000);
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": incoming, "settles_line_id": shop.item(&sent, "1920")}),
    );
    let apart = draft_entry(&shop, ("SAV", "1930"), 700_000, "3001");
    match_to(&shop, &incoming, &shop.item(&apart, "1930")).unwrap();
    not_unbooked(&shop, &out, PAID_THERE);
    shop.post(&apart);
    shop.ok(&format!("{LINE}.reconcile"), json!({"id": incoming}));
    not_unbooked(&shop, &out, PAID_THERE);

    // Undoing the match frees it: the transaction no longer pays anything.
    shop.ok(&format!("{LINE}.unreconcile"), json!({"id": incoming}));
    shop.ok(&format!("{LINE}.unmatch"), json!({"id": incoming}));
    shop.ok("bank_matching.unbook", json!({"bank_line": out}));
}

#[test]
fn what_only_names_a_line_does_not_keep_a_booking() {
    let shop = two_banks();
    let unbooked = |line: &str| {
        for dry_run in [true, false] {
            let input = json!({"bank_line": line, "dry_run": dry_run});
            shop.ok("bank_matching.unbook", input);
        }
    };

    // Created saying it pays a line, and one with a line named for a match that was never made.
    let (out, sent) = in_transit(&shop, -700_000);
    created_paying(&shop, "SAV", 700_000, &shop.item(&sent, "1920"));
    let named = shop.bank_line("BNK", -700_000);
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": named, "move_line_id": shop.item(&sent, "1940")}),
    );
    unbooked(&out);

    // A booking whose entry is cancelled books nothing: its transaction only names the line.
    let (out, sent) = in_transit(&shop, -300_000);
    let payer = shop.bank_line("SAV", 300_000);
    shop.ok(
        &format!("{LINE}.update"),
        json!({"id": payer, "settles_line_id": shop.item(&sent, "1920")}),
    );
    let received = shop.ok("bank_matching.book", json!({"bank_line": payer}));
    shop.ok("accounting_move.cancel", json!({"id": received["move_id"]}));
    unbooked(&out);
}

#[test]
fn a_reversed_entry_is_left_as_it_is_whoever_uses_it() {
    let shop = two_banks();
    let out = shop.bank_line("BNK", -500_000);
    let booked = shop.ok(
        "bank_matching.book",
        json!({"bank_line": out, "counter_account": "1930"}),
    );
    let entry = booked["move_id"].as_str().unwrap();
    let incoming = shop.bank_line("SAV", 500_000);
    match_to(&shop, &incoming, &shop.item(entry, "1930")).unwrap();
    shop.post(entry);
    let opposite = shop.reverse(entry);
    shop.post(&opposite);
    // Taking the booking back cancels nothing now.
    shop.ok("bank_matching.unbook", json!({"bank_line": out}));
    assert_eq!(shop.state("accounting_move", entry), "reversed");
    assert_eq!(field(&shop, &incoming, "state"), json!("matched"));
}

#[test]
fn reconcile_judges_the_journal_item_the_transaction_has() {
    let shop = Shop::ledger();
    let draft = bank_entry(&shop, -900_000, "3001");
    let posted = bank_entry(&shop, -900_000, "3001");
    shop.post(&posted);
    let line = shop.bank_line("BNK", -900_000);
    match_to(&shop, &line, &shop.item(&draft, "1940")).unwrap();
    // Reconcile writes no journal item, so one given with it does not stand in for the stored one.
    let m = shop.refusal(
        &format!("{LINE}.reconcile"),
        json!({"id": line, "move_line_id": shop.item(&posted, "1940")}),
    );
    assert!(m.contains("not posted"), "{m}");
    assert_eq!(field(&shop, &line, "state"), json!("matched"));
}
