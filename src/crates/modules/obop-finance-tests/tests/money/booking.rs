//! What counts as booked: an entry that no longer stands books nothing, a payment booked past the
//! ledger blocks a second booking of the sale, and a payment settles an open item of its own
//! currency on the item's account.

use super::support::Shop;
use serde_json::json;

fn posted_invoice(shop: &Shop, currency: Option<&str>, prices: &[i64]) -> String {
    let invoice = shop.invoice(currency, prices);
    shop.ok("invoice.post", json!({"id": invoice}));
    invoice
}

fn status(shop: &Shop, invoice: &str) -> (bool, String) {
    let v = shop.ok("invoice_posting.get", json!({"invoice": invoice}));
    (
        v["booked"] == json!(true),
        v["move_state"].as_str().unwrap_or_default().to_string(),
    )
}

#[test]
fn an_invoice_whose_entry_no_longer_stands_is_booked_again() {
    let shop = Shop::ledger();
    let invoice = posted_invoice(&shop, None, &[100_000]);
    shop.book(&invoice);
    let first = shop.entry_of(&invoice);

    // A cancelled draft books nothing.
    shop.ok("accounting_move.cancel", json!({"id": first}));
    assert_eq!(status(&shop, &invoice), (false, "cancelled".into()));
    shop.book(&invoice);
    let second = shop.entry_of(&invoice);
    assert_ne!(first, second);
    assert_eq!(status(&shop, &invoice), (true, "draft".into()));
    assert_eq!(shop.rows("invoice_posting").len(), 1);

    // A reversed entry stands until its opposite is posted: the ledger still holds it.
    shop.post(&second);
    let opposite = shop.reverse(&second);
    assert_eq!(status(&shop, &invoice), (true, "reversed".into()));
    let m = shop.refusal(
        "invoice_posting.create_move",
        json!({"invoice": invoice, "journal": "S", "receivable_account": "1510",
               "revenue_account": "3001", "tax": "Test tax"}),
    );
    assert!(m.contains("opposite entry is not posted"), "{m}");
    let m = shop.refusal("invoice_credit.create", json!({"invoice": invoice}));
    assert!(m.contains("reversed"), "{m}");
    shop.post(&opposite);
    assert_eq!(status(&shop, &invoice), (false, "reversed".into()));
    shop.book(&invoice);
    let third = shop.entry_of(&invoice);
    assert_eq!(status(&shop, &invoice), (true, "draft".into()));

    // So does a deleted draft.
    for (id, l) in shop.rows("accounting_move_line") {
        if l["move_id"] == json!(third) {
            shop.ok("accounting_move_line.delete", json!({"id": id}));
        }
    }
    shop.ok("accounting_move.delete", json!({"id": third}));
    assert_eq!(status(&shop, &invoice), (false, "missing".into()));
    shop.book(&invoice);
    assert_eq!(status(&shop, &invoice), (true, "draft".into()));
}

#[test]
fn an_invoice_paid_past_the_ledger_is_not_booked_as_well() {
    let shop = Shop::ledger();
    let invoice = posted_invoice(&shop, None, &[100_000]);
    let line = shop.bank_line("BNK", 100_000);
    shop.ok(
        "bank_matching.book",
        json!({"bank_line": line, "counter_account": "3001", "invoice": invoice}),
    );
    let m = shop.refusal(
        "invoice_posting.create_move",
        json!({"invoice": invoice, "journal": "S", "receivable_account": "1510",
               "revenue_account": "3001", "tax": "Test tax"}),
    );
    assert!(m.contains("counts twice"), "{m}");
    let v = shop.ok("invoice_posting.get", json!({"invoice": invoice}));
    assert_eq!(v["booked"], json!(false));
    assert_eq!(v["paid_by"], json!(line));
    // Once the payment is taken back the sale is booked, and only once.
    shop.ok("bank_matching.unbook", json!({"bank_line": line}));
    shop.book(&invoice);
    assert!(
        shop.ok("invoice_posting.get", json!({"invoice": invoice}))
            .get("paid_by")
            .is_none()
    );
}

#[test]
fn a_reversed_payment_can_be_taken_back_and_the_invoice_paid_again() {
    let shop = Shop::ledger();
    let invoice = posted_invoice(&shop, None, &[100_000]);
    shop.book(&invoice);
    let entry = shop.entry_of(&invoice);
    let line = shop.bank_line("BNK", 125_000);
    // The account is the item's own when none is named.
    let booked = shop.ok(
        "bank_matching.book",
        json!({"bank_line": line, "invoice": invoice}),
    );
    let payment = booked["move_id"].as_str().unwrap().to_string();
    assert_eq!(
        shop.sides(&payment),
        [("1510".into(), 0, 125_000), ("1940".into(), 125_000, 0)]
    );
    assert_eq!(
        shop.row("accounting_bank_statement_line", &line)["settles_line_id"],
        json!(shop.item(&entry, "1510"))
    );

    shop.post(&payment);
    let opposite = shop.reverse(&payment);
    let m = shop.refusal("bank_matching.unbook", json!({"bank_line": line}));
    assert!(m.contains("opposite entry is not posted"), "{m}");
    shop.post(&opposite);
    let got = shop.ok("bank_matching.get", json!({"bank_line": line}));
    assert_eq!(got["undoable"], json!(true));
    shop.ok("bank_matching.unbook", json!({"bank_line": line}));
    let row = shop.row("accounting_bank_statement_line", &line);
    assert_eq!(row["state"], json!("unmatched"));
    assert!(
        row.get("settles_line_id").is_none_or(|v| v.is_null()),
        "{row:?}"
    );
    assert!(shop.rows("bank_matching").is_empty());
    // The entries stay in the ledger, and the invoice is paid again with the same transaction.
    assert_eq!(shop.state("accounting_move", &payment), "reversed");
    shop.ok(
        "bank_matching.book",
        json!({"bank_line": line, "invoice": invoice}),
    );
}

#[test]
fn a_payment_settles_only_open_items_and_on_their_own_account() {
    let shop = Shop::ledger();
    let invoice = posted_invoice(&shop, None, &[100_000]);
    shop.book(&invoice);
    let entry = shop.entry_of(&invoice);
    let settle = |amount: i64, item: &str| {
        let line = shop.bank_line("BNK", amount);
        shop.ok(
            "accounting_bank_statement_line.update",
            json!({"id": line, "settles_line_id": item}),
        );
        line
    };

    // The VAT line is no open item: nothing to pay there.
    let vat = settle(-25_000, &shop.item(&entry, "2611"));
    let m = shop.refusal(
        "bank_matching.book",
        json!({"bank_line": vat, "counter_account": "2611"}),
    );
    assert!(m.contains("keeps no open items"), "{m}");

    // The receivable is paid on its own account, not booked as more revenue.
    let receivable = shop.item(&entry, "1510");
    let line = settle(125_000, &receivable);
    let m = shop.refusal(
        "bank_matching.book",
        json!({"bank_line": line, "counter_account": "3001"}),
    );
    assert!(m.contains("item on account 1510"), "{m}");
    shop.ok("bank_matching.book", json!({"bank_line": line}));
    assert_eq!(shop.rows("accounting_move").len(), 2);
}

#[test]
fn a_matched_invoice_is_not_paid_again_through_its_item() {
    let shop = Shop::ledger();
    let invoice = posted_invoice(&shop, None, &[100_000]);
    shop.book(&invoice);
    let first = shop.entry_of(&invoice);
    let line = shop.bank_line("BNK", 125_000);
    shop.ok(
        "bank_matching.book",
        json!({"bank_line": line, "invoice": invoice}),
    );
    // The invoice's draft entry is cancelled and booked again: its new item looks open, but the
    // invoice is paid.
    shop.ok("accounting_move.cancel", json!({"id": first}));
    shop.book(&invoice);
    let again = shop.item(&shop.entry_of(&invoice), "1510");
    let other = shop.bank_line("BNK", 125_000);
    shop.ok(
        "accounting_bank_statement_line.update",
        json!({"id": other, "settles_line_id": again}),
    );
    let m = shop.refusal("bank_matching.book", json!({"bank_line": other}));
    assert!(m.contains("already matched"), "{m}");
}

#[test]
fn nothing_is_paid_across_currencies() {
    let shop = Shop::ledger();
    let bank = shop.id_by("accounting_account", "code", "1940");
    shop.create(
        "accounting_journal",
        json!({"name": "Dollar bank", "code": "USD", "kind": "bank", "currency": "USD",
               "default_account_id": bank}),
    );
    let euros = posted_invoice(&shop, None, &[100_000]);
    let kronor = posted_invoice(&shop, Some("SEK"), &[100_000]);
    let dollars = shop.bank_line("USD", 100_000);
    let in_euros = shop.bank_line("BNK", 100_000);

    let suggestions = shop.ok("bank_matching.suggest", json!({}));
    let offered: Vec<(String, String)> = suggestions["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|s| {
            let line = s["bank_line_id"].as_str().unwrap().to_string();
            s["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .map(move |c| (line.clone(), c["invoice_id"].as_str().unwrap().to_string()))
        })
        .collect();
    assert_eq!(offered, [(in_euros.clone(), euros.clone())]);

    let m = shop.refusal(
        "bank_matching.book",
        json!({"bank_line": dollars, "counter_account": "3001", "invoice": euros}),
    );
    assert!(m.contains("bank journal USD"), "{m}");
    let m = shop.refusal(
        "bank_matching.book",
        json!({"bank_line": in_euros, "counter_account": "3001", "invoice": kronor}),
    );
    assert!(m.contains("SEK"), "{m}");
    assert!(shop.rows("accounting_move").is_empty());

    // An item of an entry in a foreign journal is not paid with the books' money either.
    let journal = shop.create(
        "accounting_journal",
        json!({"name": "Dollar sales", "code": "SU", "kind": "sale", "currency": "USD"}),
    );
    let entry = shop.create(
        "accounting_move",
        json!({"journal_id": journal, "date": "2026-09-14"}),
    );
    let item = shop.create(
        "accounting_move_line",
        json!({"move_id": entry, "label": "Invented", "debit": 100_000,
               "account_id": shop.id_by("accounting_account", "code", "1510")}),
    );
    shop.ok(
        "accounting_bank_statement_line.update",
        json!({"id": in_euros, "settles_line_id": item}),
    );
    let m = shop.refusal("bank_matching.book", json!({"bank_line": in_euros}));
    assert!(m.contains("in USD"), "{m}");
}
