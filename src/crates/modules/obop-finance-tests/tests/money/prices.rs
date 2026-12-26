//! A price is not carried into another currency as the same number.

use super::support::Shop;
use serde_json::json;

/// A desk at 1,200.00 (cost 800.00) in the instance currency, EUR.
fn desk(shop: &Shop) -> String {
    shop.create(
        "product",
        json!({"name": "Desk", "list_price_minor": 120_000, "cost_minor": 80_000}),
    )
}

#[test]
fn a_list_price_is_filled_only_into_a_record_of_its_currency() {
    let shop = Shop::bare();
    let desk = desk(&shop);
    let party = shop.create("party", json!({"name": "Acme AB"}));
    for (document, line, link) in [
        ("sale_order", "sale_order_line", "order_id"),
        ("invoice", "invoice_line", "invoice_id"),
    ] {
        for currency in ["SEK", "JPY"] {
            let id = shop.create(document, json!({"party_id": party, "currency": currency}));
            let mut input = json!({"product_id": desk, "quantity": 1});
            input[link] = json!(id);
            let m = shop.refusal(&format!("{line}.create"), input.clone());
            assert!(
                m.contains(&format!(
                    "the price to copy is in EUR and this record is in {currency}"
                )),
                "{m}"
            );
            input["unit_price_minor"] = json!(5);
            let made = shop.create(line, input);
            assert_eq!(shop.row(line, &made)["unit_price_minor"], 5);
            assert_eq!(shop.row(line, &made)["description"], "Desk");
        }
        let id = shop.create(document, json!({"party_id": party, "currency": "EUR"}));
        let mut input = json!({"product_id": desk, "quantity": 1});
        input[link] = json!(id);
        let made = shop.create(line, input);
        assert_eq!(shop.row(line, &made)["unit_price_minor"], 120_000);
    }
}

#[test]
fn the_currency_of_an_order_or_invoice_with_lines_is_not_changed() {
    let shop = Shop::bare();
    for (document, line, link) in [
        ("sale_order", "sale_order_line", "order_id"),
        ("invoice", "invoice_line", "invoice_id"),
    ] {
        let id = shop.create(document, json!({"currency": "EUR"}));
        let mut input = json!({"description": "Work", "quantity": 1, "unit_price_minor": 9_999});
        input[link] = json!(id);
        let made = shop.create(line, input);
        let update = format!("{document}.update");
        let m = shop.refusal(&update, json!({"id": id, "currency": "JPY"}));
        assert!(m.contains("cannot be changed"), "{m}");
        // The same currency again, and another field, are fine.
        shop.ok(&update, json!({"id": id, "currency": "EUR"}));
        shop.ok(&format!("{line}.delete"), json!({"id": made}));
        shop.ok(&update, json!({"id": id, "currency": "JPY"}));
        assert_eq!(shop.row(document, &id)["currency"], "JPY");
    }
}

/// The line money fields are shown in the currency of their order or invoice.
#[test]
fn line_amounts_name_the_currency_of_their_document() {
    let shop = Shop::bare();
    for (line, from) in [
        ("sale_order_line", "order_id.currency"),
        ("invoice_line", "invoice_id.currency"),
    ] {
        let fields = shop.app.dispatcher.model_fields(line).unwrap();
        for name in ["unit_price_minor", "amount_minor"] {
            let f = fields.iter().find(|f| f.name == name).unwrap();
            let hint = f.hints.as_ref().and_then(|h| h.ui.currency_from.as_deref());
            assert_eq!(hint, Some(from), "{line}.{name}");
        }
    }
}

/// The purchase package declares the currency of its lines, so the same rule covers it.
#[test]
fn a_cost_price_is_not_filled_into_an_order_of_another_currency() {
    let shop = Shop::bare();
    shop.install("inventory");
    shop.install("purchase");
    let desk = desk(&shop);
    let party = shop.create("party", json!({"name": "Vendor AB"}));
    let vendor = shop.create("purchase_vendor", json!({"party_id": party}));
    let sek = shop.create(
        "purchase_order",
        json!({"vendor_id": vendor, "currency": "SEK"}),
    );
    let mut input = json!({"order_id": sek, "product_id": desk, "quantity": 1});
    let m = shop.refusal("purchase_order_line.create", input.clone());
    assert!(
        m.contains("the price to copy is in EUR and this record is in SEK"),
        "{m}"
    );
    input["unit_price"] = json!(9_000);
    let made = shop.create("purchase_order_line", input);
    assert_eq!(shop.row("purchase_order_line", &made)["unit_price"], 9_000);
    let eur = shop.create(
        "purchase_order",
        json!({"vendor_id": vendor, "currency": "EUR"}),
    );
    let made = shop.create(
        "purchase_order_line",
        json!({"order_id": eur, "product_id": desk, "quantity": 1}),
    );
    assert_eq!(shop.row("purchase_order_line", &made)["unit_price"], 80_000);
}

/// A till set up today sells in the instance currency; one set up earlier may hold another. Its
/// session takes the till's currency, so the opening cash is still copied.
#[test]
fn the_opening_cash_of_an_older_till_in_another_currency_is_copied() {
    let shop = Shop::bare();
    shop.install("inventory");
    shop.install("pos");
    let till = shop.create(
        "pos_config",
        json!({"name": "Malmo", "default_opening_cash": 50_000}),
    );
    // The currency of a till is written by the server; this is a till from before that.
    let older = [("currency".to_string(), json!("SEK"))]
        .into_iter()
        .collect();
    assert!(
        shop.app
            .store
            .backend()
            .update("pos_config", &till, &older)
            .unwrap()
    );
    let made = shop.create("pos_session", json!({"config_id": till}));
    assert_eq!(shop.row("pos_session", &made)["currency"], "SEK");
    assert_eq!(shop.row("pos_session", &made)["opening_cash"], 50_000);
}
