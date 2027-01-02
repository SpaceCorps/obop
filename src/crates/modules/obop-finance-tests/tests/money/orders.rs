//! A sale order is billed once: confirming it again, cancelling it and posting its invoices
//! follow what is billed already.

use super::support::{Shop, admin};
use obop_commands::Principal;
use serde_json::{Value as J, json};

/// An order to Acme AB with one line of 1,200.00.
fn order(shop: &Shop) -> String {
    let id = shop.create("sale_order", json!({"party_id": shop.party()}));
    shop.create(
        "sale_order_line",
        json!({"order_id": id, "description": "Work", "quantity": 1,
               "unit_price_minor": 120_000}),
    );
    id
}

/// The invoices of `order` that are not cancelled, as (id, state).
fn invoices(shop: &Shop, order: &str) -> Vec<(String, String)> {
    shop.rows("invoice")
        .into_iter()
        .filter(|(_, f)| f.get("sale_order_id") == Some(&json!(order)))
        .map(|(id, f)| (id, f["state"].as_str().unwrap().to_string()))
        .filter(|(_, state)| state != "cancelled")
        .collect()
}

/// Confirm `order` and post its invoice.
fn billed(shop: &Shop, order: &str) -> String {
    shop.ok("sale_order.confirm", json!({"id": order}));
    let (invoice, _) = invoices(shop, order).pop().expect("a draft invoice");
    shop.ok("invoice.post", json!({"id": invoice}));
    invoice
}

#[test]
fn cancelling_an_order_cancels_its_draft_invoice_so_confirming_again_bills_once() {
    let shop = Shop::ledger();
    let id = order(&shop);
    shop.ok("sale_order.confirm", json!({"id": id}));
    let (first, _) = invoices(&shop, &id).pop().unwrap();
    shop.ok("sale_order.cancel", json!({"id": id}));
    assert_eq!(shop.state("invoice", &first), "cancelled");
    shop.ok("sale_order.reset_to_draft", json!({"id": id}));
    shop.ok("sale_order.confirm", json!({"id": id}));
    let now = invoices(&shop, &id);
    assert_eq!(now.len(), 1, "{now:?}");
    assert_ne!(now[0].0, first);
    // An update that cancels does the same.
    shop.ok("sale_order.update", json!({"id": id, "state": "cancelled"}));
    assert_eq!(invoices(&shop, &id), vec![]);
}

#[test]
fn a_billed_order_is_cancelled_only_after_its_invoice_is_credited() {
    let shop = Shop::ledger();
    let id = order(&shop);
    let invoice = billed(&shop, &id);
    let number = shop.row("invoice", &invoice)["number"]
        .as_str()
        .unwrap()
        .to_string();
    for (command, input) in [
        ("sale_order.cancel", json!({"id": id})),
        ("sale_order.update", json!({"id": id, "state": "cancelled"})),
    ] {
        let m = shop.refusal(command, input);
        assert!(
            m.contains(&format!("still billed by invoice {number}")),
            "{m}"
        );
    }
    assert_eq!(shop.state("sale_order", &id), "confirmed");
    shop.book(&invoice);
    let credit = shop.ok("invoice_credit.create", json!({"invoice": invoice}));
    let note = credit["credit_invoice_id"].as_str().unwrap();
    // A draft credit note does not take the sale back yet.
    let m = shop.refusal("sale_order.cancel", json!({"id": id}));
    assert!(m.contains("still billed"), "{m}");
    shop.ok("invoice.post", json!({"id": note}));
    shop.ok("sale_order.cancel", json!({"id": id}));
    shop.ok("sale_order.reset_to_draft", json!({"id": id}));
    shop.ok("sale_order.confirm", json!({"id": id}));
    let drafts: Vec<_> = invoices(&shop, &id)
        .into_iter()
        .filter(|(_, state)| state == "draft")
        .collect();
    assert_eq!(drafts.len(), 1, "{drafts:?}");
}

#[test]
fn an_order_left_with_a_draft_or_posted_invoice_is_not_billed_again() {
    let shop = Shop::ledger();
    // As stored before cancelling an order took its draft invoice with it.
    let id = order(&shop);
    shop.ok("sale_order.confirm", json!({"id": id}));
    let (draft, _) = invoices(&shop, &id).pop().unwrap();
    let store = &shop.app.store;
    store
        .update(
            "sale_order",
            &id,
            [("state".to_string(), obop_commands::Value::text("draft"))].into(),
        )
        .unwrap();
    let m = shop.refusal("sale_order.confirm", json!({"id": id}));
    assert!(m.contains("still has a draft invoice"), "{m}");
    shop.ok("invoice.post", json!({"id": draft}));
    let m = shop.refusal("sale_order.confirm", json!({"id": id}));
    assert!(m.contains("still billed"), "{m}");
    assert_eq!(invoices(&shop, &id).len(), 1);
}

#[test]
fn a_draft_invoice_of_a_cancelled_order_is_not_posted() {
    let shop = Shop::ledger();
    let id = order(&shop);
    shop.ok("sale_order.cancel", json!({"id": id}));
    // A draft made by hand for the cancelled order, or left from before.
    let invoice = shop.invoice(None, &[50_000]);
    shop.ok(
        "invoice.update",
        json!({"id": invoice, "sale_order_id": id}),
    );
    for (command, input) in [
        ("invoice.post", json!({"id": invoice})),
        ("invoice.update", json!({"id": invoice, "state": "posted"})),
    ] {
        let m = shop.refusal(command, input);
        assert!(m.contains("the order of this invoice is cancelled"), "{m}");
    }
    assert_eq!(shop.state("invoice", &invoice), "draft");
}

#[test]
fn a_seller_without_invoicing_cancels_a_quotation_but_not_a_draft_invoice() {
    let shop = Shop::ledger();
    let seller = Principal::user("sam", &["base.user", "sales.user", "product.user"]);
    let cancel = |id: &str| -> Result<J, _> {
        shop.call_as(&seller, "sale_order.cancel", json!({"id": id}))
    };
    let quotation = order(&shop);
    shop.ok(
        "sale_order.update",
        json!({"id": quotation, "owner": "sam"}),
    );
    cancel(&quotation).unwrap();
    let confirmed = order(&shop);
    shop.ok(
        "sale_order.update",
        json!({"id": confirmed, "owner": "sam"}),
    );
    shop.call_as(&admin(), "sale_order.confirm", json!({"id": confirmed}))
        .unwrap();
    let e = format!("{:?}", cancel(&confirmed).unwrap_err());
    assert!(e.contains("needs the invoicing.user group"), "{e}");
    assert_eq!(shop.state("sale_order", &confirmed), "confirmed");
    assert_eq!(invoices(&shop, &confirmed).len(), 1);
}

#[test]
fn an_order_keeps_the_dates_its_documents_print() {
    let shop = Shop::ledger();
    let id = order(&shop);
    assert_eq!(shop.row("sale_order", &id)["quote_date"], "2026-09-14");
    assert!(shop.row("sale_order", &id).get("confirmed_on").is_none());
    shop.ok("sale_order.confirm", json!({"id": id}));
    assert_eq!(shop.row("sale_order", &id)["confirmed_on"], "2026-09-14");
    // A quotation dated by hand keeps its date; the confirmation date is the server's.
    let other = shop.create(
        "sale_order",
        json!({"party_id": shop.party(), "quote_date": "2026-08-01"}),
    );
    assert_eq!(shop.row("sale_order", &other)["quote_date"], "2026-08-01");
    let refused = shop.call(
        "sale_order.update",
        json!({"id": other, "confirmed_on": "2026-08-02"}),
    );
    assert!(refused.is_err(), "{refused:?}");
}

#[test]
fn a_posted_invoice_keeps_the_name_and_vat_number_of_its_customer() {
    let shop = Shop::ledger();
    let party = shop.party();
    shop.ok("party.update", json!({"id": party, "tax_id": "SE111"}));
    let first = shop.invoice(None, &[10_000]);
    let second = shop.invoice(None, &[20_000]);
    assert!(shop.row("invoice", &first).get("customer_name").is_none());
    shop.ok("invoice.post", json!({"id": first}));
    shop.ok("invoice.update", json!({"id": second, "state": "posted"}));
    shop.ok(
        "party.update",
        json!({"id": party, "name": "Acme Holding AB", "tax_id": "SE999"}),
    );
    for id in [&first, &second] {
        let invoice = shop.row("invoice", id);
        assert_eq!(invoice["customer_name"], "Acme AB");
        assert_eq!(invoice["customer_tax_id"], "SE111");
    }
    // The copy is the server's alone.
    let written = shop.call(
        "invoice.create",
        json!({"party_id": party, "customer_name": "Someone else"}),
    );
    assert!(written.is_err(), "{written:?}");
}
