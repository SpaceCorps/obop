//! What the finance commands read and write: a dry run sent as text writes nothing, the lines a
//! command makes itself are not a bulk import of the person's, the rounding of a price-included
//! tax is spread over the lines, and a payment of an open item names its contact.

use super::support::Shop;
use serde_json::{Value as J, json};

/// A posted invoice to Acme AB of one line at `price`.
fn posted(shop: &Shop, price: i64) -> String {
    let inv = shop.invoice(None, &[price]);
    shop.ok("invoice.post", json!({"id": inv}));
    inv
}

fn number(shop: &Shop, invoice: &str) -> String {
    shop.row("invoice", invoice)["number"]
        .as_str()
        .unwrap()
        .to_string()
}

fn count(shop: &Shop, model: &str) -> usize {
    shop.rows(model).len()
}

#[test]
fn a_dry_run_sent_as_text_writes_nothing_and_an_unknown_word_is_refused() {
    let shop = Shop::ledger();
    let inv = posted(&shop, 10_000);
    let posting = |dry: J| {
        json!({"invoice": inv, "journal": "S", "receivable_account": "1510",
               "revenue_account": "3001", "tax": "Test tax", "dry_run": dry})
    };
    for dry in [json!("true"), json!("TRUE"), json!("yes"), json!(1)] {
        let r = shop.ok("invoice_posting.create_move", posting(dry.clone()));
        assert_eq!(r["written"], json!(false), "{dry}");
        assert_eq!(count(&shop, "accounting_move"), 0, "{dry}");
    }
    let m = shop.refusal("invoice_posting.create_move", posting(json!("ja")));
    assert!(m.contains("true or false"), "{m}");
    assert_eq!(count(&shop, "accounting_move"), 0);
    shop.book(&inv);

    let line = shop.bank_line("BNK", 12_500);
    let book = |dry: J| json!({"bank_line": line, "invoice": number(&shop, &inv), "counter_account": "1510", "dry_run": dry});
    let moves = count(&shop, "accounting_move");
    let r = shop.ok("bank_matching.book", book(json!("True")));
    assert_eq!(r["written"], json!(false));
    assert_eq!(count(&shop, "accounting_move"), moves);
    shop.ok("bank_matching.book", book(json!(false)));
    let r = shop.ok(
        "bank_matching.unbook",
        json!({"bank_line": line, "dry_run": "yes"}),
    );
    assert_eq!(r["written"], json!(false));
    assert_eq!(count(&shop, "bank_matching"), 1);
    shop.ok("bank_matching.unbook", json!({"bank_line": line}));

    let invoices = count(&shop, "invoice");
    let r = shop.ok(
        "invoice_credit.create",
        json!({"invoice": inv, "dry_run": "true"}),
    );
    assert_eq!(r["written"], json!(false));
    assert_eq!(count(&shop, "invoice"), invoices);
}

#[test]
fn bank_bookings_are_not_counted_as_bulk_imports() {
    let shop = Shop::ledger();
    // The default is twelve bulk imports a minute, and the clock of the tests stands still.
    for n in 0..14i64 {
        let line = shop.bank_line("BNK", 100 + n);
        shop.ok(
            "bank_matching.book",
            json!({"bank_line": line, "counter_account": "3001"}),
        );
    }
    assert_eq!(count(&shop, "bank_matching"), 14);
    let moves = shop.rows("accounting_move");
    assert_eq!(moves.len(), 14);
    assert!(moves.iter().all(|(_, m)| m["state"] == "draft"));
    assert_eq!(count(&shop, "accounting_move_line"), 28);
}

#[test]
fn a_price_included_tax_spreads_its_rounding_over_the_lines() {
    let shop = Shop::ledger();
    let vat = shop.id_by("accounting_account", "code", "2611");
    shop.create(
        "accounting_tax",
        json!({"name": "Inside", "rate_bp": 1900, "scope": "sales", "tax_account_id": vat,
               "price_included": true}),
    );
    // 60 lines of 0.99 and one of 0.01: 59.41 gross is 49.92 net and 9.49 tax.
    let mut prices = vec![99; 60];
    prices.push(1);
    let inv = shop.invoice(None, &prices);
    shop.ok("invoice.post", json!({"id": inv}));
    shop.ok(
        "invoice_posting.create_move",
        json!({"invoice": inv, "journal": "S", "receivable_account": "1510",
               "revenue_account": "3001", "tax": "Inside"}),
    );
    let revenue = shop.id_by("accounting_account", "code", "3001");
    let credits: Vec<i64> = shop
        .rows("accounting_move_line")
        .into_iter()
        .filter(|(_, l)| l["account_id"] == json!(revenue))
        .map(|(_, l)| l["credit"].as_i64().unwrap())
        .collect();
    assert_eq!(credits.iter().sum::<i64>(), 4_992);
    // Each 0.99 line is 0.8319 of net, and the 0.01 line 0.0084: none is off by a whole cent.
    assert!(
        credits.iter().all(|c| [1, 83, 84].contains(c)),
        "{credits:?}"
    );
}

#[test]
fn a_payment_of_an_open_item_names_the_contact_of_the_item() {
    let shop = Shop::ledger();
    let inv = posted(&shop, 10_000);
    shop.book(&inv);
    let item = shop.item(&shop.entry_of(&inv), "1510");
    let line = shop.bank_line("BNK", 12_500);
    shop.ok(
        "accounting_bank_statement_line.update",
        json!({"id": line, "settles_line_id": item}),
    );
    let r = shop.ok("bank_matching.book", json!({"bank_line": line}));
    let entry = r["move_id"].as_str().unwrap();
    let customer = json!(shop.party());
    assert_eq!(shop.row("accounting_move", entry)["partner_id"], customer);
    let lines: Vec<_> = shop
        .rows("accounting_move_line")
        .into_iter()
        .filter(|(_, l)| l["move_id"] == json!(entry))
        .collect();
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().all(|(_, l)| l["partner_id"] == customer));
}
