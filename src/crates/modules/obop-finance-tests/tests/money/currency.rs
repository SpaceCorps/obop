//! One instance currency (D95) and nothing booked or paid across currencies.

use super::support::Shop;
use serde_json::json;

fn set_currency(shop: &Shop, settings: &str) {
    shop.ok(
        "setting.update",
        json!({"id": "instance", "value": settings}),
    );
}

#[test]
fn the_server_takes_the_currency_of_the_instance_settings_unless_the_operator_fixed_one() {
    let shop = Shop::ledger();
    assert_eq!(shop.app.dispatcher.currency(), "EUR");
    set_currency(&shop, r#"{"currency": "SEK", "language": "sv"}"#);
    assert_eq!(shop.app.dispatcher.currency(), "SEK");
    let invoice = shop.invoice(None, &[1_000]);
    assert_eq!(shop.row("invoice", &invoice)["currency"], "SEK");
    let order = shop.create("sale_order", json!({"party_id": shop.party()}));
    assert_eq!(shop.row("sale_order", &order)["currency"], "SEK");
    // A code the server does not know leaves the default.
    set_currency(&shop, r#"{"currency": "kronor"}"#);
    assert_eq!(shop.app.dispatcher.currency(), "EUR");
    // The operator's currency (`OBOP_CURRENCY`) wins over the settings.
    set_currency(&shop, r#"{"currency": "SEK"}"#);
    shop.app.dispatcher.set_currency("NOK").unwrap();
    assert_eq!(shop.app.dispatcher.currency(), "NOK");
    let invoice = shop.invoice(None, &[1_000]);
    assert_eq!(shop.row("invoice", &invoice)["currency"], "NOK");
}

#[test]
fn an_invoice_in_another_currency_than_the_books_is_not_booked() {
    let shop = Shop::ledger();
    shop.book_on_post();
    // The books are in euros. A krona invoice would be booked as euros: the post is refused.
    let sek = shop.invoice(Some("SEK"), &[100_000]);
    let m = shop.refusal("invoice.post", json!({"id": sek}));
    assert!(m.contains("SEK") && m.contains("EUR"), "{m}");
    assert_eq!(shop.state("invoice", &sek), "draft");
    assert!(shop.rows("accounting_move").is_empty());
    // A euro invoice and one without a currency of its own are booked as before.
    let eur = shop.invoice(Some("EUR"), &[100_000]);
    shop.ok("invoice.post", json!({"id": eur}));
    let own = shop.invoice(None, &[100_000]);
    shop.ok("invoice.post", json!({"id": own}));
    assert_eq!(shop.rows("accounting_move").len(), 2);
}

#[test]
fn create_move_refuses_another_currency_and_a_journal_in_one() {
    let shop = Shop::ledger();
    let sek = shop.invoice(Some("SEK"), &[100_000]);
    let eur = shop.invoice(Some("EUR"), &[100_000]);
    for i in [&sek, &eur] {
        shop.ok("invoice.post", json!({"id": i}));
    }
    let book = |invoice: &str| {
        json!({"invoice": invoice, "journal": "S", "receivable_account": "1510",
               "revenue_account": "3001", "tax": "Test tax", "date": "2026-09-14"})
    };
    let m = shop.refusal("invoice_posting.create_move", book(&sek));
    assert!(m.contains("the invoice is in SEK"), "{m}");
    let journal = shop.id_by("accounting_journal", "code", "S");
    shop.ok(
        "accounting_journal.update",
        json!({"id": journal, "currency": "SEK"}),
    );
    let m = shop.refusal("invoice_posting.create_move", book(&eur));
    assert!(m.contains("the journal S is in SEK"), "{m}");
    assert!(shop.rows("accounting_move").is_empty());
    assert!(shop.rows("invoice_posting").is_empty());
}
