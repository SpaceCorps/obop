//! A credit takes a sale out of the books once: its entry follows the credit note and the entry it
//! takes back, and the note keeps what it credits.

use super::support::{Shop, admin};
use obop_commands::Principal;
use serde_json::{Value as J, json};

/// A posted invoice booked to a draft entry.
fn booked(shop: &Shop, prices: &[i64]) -> (String, String) {
    let invoice = shop.invoice(None, prices);
    shop.ok("invoice.post", json!({"id": invoice}));
    shop.book(&invoice);
    let entry = shop.entry_of(&invoice);
    (invoice, entry)
}

/// The draft credit note and draft entry of a credit.
fn credit(shop: &Shop, invoice: &str) -> (String, String) {
    let r = shop.ok("invoice_credit.create", json!({"invoice": invoice}));
    let s = |k: &str| r[k].as_str().unwrap().to_string();
    (s("credit_invoice_id"), s("move_id"))
}

#[test]
fn the_ledger_sees_posted_invoices_without_gaining_access_to_drafts_or_their_cancellation() {
    let shop = Shop::ledger();
    let invoice = shop.invoice(None, &[100_000]);
    let clerk = Principal::user("clerk", &["accounting.user", "invoicing.user"]);
    let status = |key: &str| shop.call_as(&clerk, "invoice_posting.get", json!({"invoice":key}));
    let hide = |key: &str| format!("{:?}", status(key).unwrap_err()).replace(key, "missing");
    assert_eq!(hide(&invoice), hide("missing"));
    shop.ok("invoice.post", json!({"id":invoice}));
    assert_eq!(status(&invoice).unwrap()["booked"], false);
    shop.book(&invoice);
    assert_eq!(status(&invoice).unwrap()["booked"], true);
    assert!(
        shop.call_as(&clerk, "invoice.get", json!({"id":invoice}))
            .is_err()
    );
    assert!(
        shop.call_as(&clerk, "invoice_credit.create", json!({"invoice":invoice}))
            .is_err()
    );
    let (note, entry) = credit(&shop, &invoice);
    assert!(
        shop.call_as(&clerk, "invoice.cancel", json!({"id":note}))
            .is_err()
    );
    assert_eq!(shop.state("invoice", &note), "draft");
    assert_eq!(shop.state("accounting_move", &entry), "draft");
    let sale = shop.entry_of(&invoice);
    let refusal = shop
        .call_as(&clerk, "accounting_move.cancel", json!({"id":sale}))
        .unwrap_err();
    assert!(!format!("{refusal:?}").contains(&note));
}

/// The balance of each account over the posted entries.
fn ledger(shop: &Shop) -> Vec<(String, i64)> {
    let posted: Vec<String> = shop
        .rows("accounting_move")
        .into_iter()
        .filter(|(_, m)| m["state"] == json!("posted") || m["state"] == json!("reversed"))
        .map(|(id, _)| id)
        .collect();
    let mut sums = std::collections::BTreeMap::new();
    for mid in posted {
        for (code, debit, credit) in shop.sides(&mid) {
            *sums.entry(code).or_insert(0) += debit - credit;
        }
    }
    sums.into_iter().filter(|(_, v)| *v != 0).collect()
}

#[test]
fn a_credit_entry_is_posted_after_the_note_and_the_entry_it_takes_back() {
    let shop = Shop::ledger();
    let (invoice, sale) = booked(&shop, &[100_000]);
    let (note, back) = credit(&shop, &invoice);
    let m = shop.refusal("accounting_move.post", json!({"id": back}));
    assert!(m.contains("post the credit note first"), "{m}");
    shop.ok("invoice.post", json!({"id": note}));
    let m = shop.refusal("accounting_move.post", json!({"id": back}));
    assert!(m.contains("post the entry of invoice INV-"), "{m}");
    // An update that posts the entry goes through the same check.
    let m = shop.refusal(
        "accounting_move.update",
        json!({"id": back, "state": "posted"}),
    );
    assert!(m.contains("post the entry of invoice"), "{m}");
    shop.post(&sale);
    shop.post(&back);
    assert_eq!(ledger(&shop), Vec::<(String, i64)>::new());
}

#[test]
fn a_sale_that_a_credit_takes_back_is_not_taken_out_twice() {
    let shop = Shop::ledger();
    // While the note and the entries are drafts.
    let (invoice, sale) = booked(&shop, &[100_000]);
    let (note, back) = credit(&shop, &invoice);
    let m = shop.refusal("accounting_move.cancel", json!({"id": sale}));
    assert!(
        m.contains("a draft credit note takes this entry back"),
        "{m}"
    );
    shop.ok("invoice.post", json!({"id": note}));
    let m = shop.refusal("accounting_move.cancel", json!({"id": back}));
    assert!(
        m.contains("it cannot be cancelled while the note stands"),
        "{m}"
    );
    shop.post(&sale);
    let m = shop.refusal("accounting_move.reverse", json!({"id": sale}));
    assert!(m.contains("takes this entry back already"), "{m}");
    shop.post(&back);
    let m = shop.refusal("accounting_move.reverse", json!({"id": sale}));
    assert!(m.contains("takes this entry back already"), "{m}");
    assert_eq!(ledger(&shop), Vec::<(String, i64)>::new());

    // A sale whose entry was reversed cannot be credited.
    let (other, sale) = booked(&shop, &[40_000]);
    shop.post(&sale);
    let opposite = shop.reverse(&sale);
    shop.post(&opposite);
    let m = shop.refusal("invoice_credit.create", json!({"invoice": other}));
    assert!(m.contains("reversed"), "{m}");
    assert_eq!(ledger(&shop), Vec::<(String, i64)>::new());
}

#[test]
fn a_draft_credit_note_keeps_the_lines_and_customer_of_its_invoice() {
    let shop = Shop::ledger();
    let (invoice, _) = booked(&shop, &[100_000, 50_000]);
    let (note, _) = credit(&shop, &invoice);
    let line = shop
        .rows("invoice_line")
        .into_iter()
        .find(|(_, l)| l["invoice_id"] == json!(note))
        .unwrap()
        .0;
    for (command, input) in [
        ("invoice_line.delete", json!({"id": line})),
        ("invoice_line.update", json!({"id": line, "quantity": 3})),
        (
            "invoice_line.create",
            json!({"invoice_id": note, "description": "More", "quantity": 1, "unit_price_minor": 1}),
        ),
    ] {
        let m = shop.refusal(command, input);
        assert!(
            m.contains("follow the invoice it credits"),
            "{command}: {m}"
        );
    }
    let other = shop.create("party", json!({"name": "Other AB"}));
    for change in [
        json!({"id": note, "party_id": other}),
        json!({"id": note, "currency": "USD"}),
    ] {
        let m = shop.refusal("invoice.update", change);
        assert!(m.contains("keeps the customer, currency and order"), "{m}");
    }
    let m = shop.refusal("invoice.delete", json!({"id": note}));
    assert!(m.contains("cancel the credit note instead"), "{m}");
    // Its words and dates can still be written.
    shop.ok(
        "invoice_line.update",
        json!({"id": line, "description": "Returned"}),
    );
    shop.ok(
        "invoice.update",
        json!({"id": note, "our_reference": "Returns desk"}),
    );
}

#[test]
fn a_cancelled_credit_note_withdraws_its_entry_and_frees_the_invoice() {
    let shop = Shop::ledger();
    let (invoice, sale) = booked(&shop, &[100_000]);
    let (note, back) = credit(&shop, &invoice);
    shop.ok("invoice.cancel", json!({"id": note}));
    assert_eq!(shop.state("accounting_move", &back), "cancelled");
    assert!(shop.rows("invoice_credit").is_empty());
    // The invoice stands again: it can be booked and credited.
    shop.post(&sale);
    let (again, back) = credit(&shop, &invoice);
    // By an update as well.
    shop.ok("invoice.update", json!({"id": again, "state": "cancelled"}));
    assert_eq!(shop.state("accounting_move", &back), "cancelled");
    let (third, back) = credit(&shop, &invoice);
    shop.ok("invoice.post", json!({"id": third}));
    shop.post(&back);
    assert_eq!(ledger(&shop), Vec::<(String, i64)>::new());
}

#[test]
fn cancelling_a_credit_note_bills_the_freed_time_to_the_invoice_again() {
    let shop = Shop::ledger();
    shop.install("projects");
    shop.install("timesheets");
    let project = shop.create(
        "projects_project",
        json!({"name": "Website", "code": "WEB"}),
    );
    let task = shop.create(
        "projects_task",
        json!({"title": "Design", "project_id": project}),
    );
    let entry = shop.create(
        "timesheets_entry",
        json!({"task_id": task, "worker": "ann", "worked_on": "2026-09-02", "minutes": 90,
               "billable": true}),
    );
    shop.ok("timesheets_entry.submit", json!({"id": entry}));
    shop.ok("timesheets_entry.approve", json!({"id": entry}));
    let bill = json!({"project": "WEB", "customer": "Acme AB", "from": "2026-09-01",
        "to": "2026-09-30", "hourly_rate_minor": 90_000});
    let invoice = shop.ok("time_billing.create_invoice", bill.clone())["invoice_id"]
        .as_str()
        .unwrap()
        .to_string();
    shop.ok("invoice.post", json!({"id": invoice}));
    shop.book(&invoice);
    let (note, _) = credit(&shop, &invoice);
    assert!(shop.rows("time_billing").is_empty());

    // Billed again meanwhile: the note stays.
    let second = shop.ok("time_billing.create_invoice", bill.clone())["invoice_id"]
        .as_str()
        .unwrap()
        .to_string();
    let m = shop.refusal("invoice.cancel", json!({"id": note}));
    assert!(m.contains("billed again"), "{m}");
    shop.ok("invoice.cancel", json!({"id": second}));
    shop.ok("invoice.cancel", json!({"id": note}));
    let rows = shop.rows("time_billing");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1["invoice_id"], json!(invoice));
    let m = shop.refusal("time_billing.create_invoice", bill);
    assert!(m.contains("no approved, billable, unbilled"), "{m}");
}

#[test]
fn a_credit_is_dated_when_it_is_made() {
    let shop = Shop::ledger();
    let invoice = shop.invoice(None, &[100_000]);
    shop.ok("invoice.post", json!({"id": invoice}));
    shop.ok(
        "invoice_posting.create_move",
        json!({"invoice": invoice, "journal": "S", "receivable_account": "1510",
               "revenue_account": "3001", "tax": "Test tax", "date": "2026-06-30"}),
    );
    let (note, back) = credit(&shop, &invoice);
    assert_eq!(
        shop.row("accounting_move", &back)["date"],
        json!("2026-09-14")
    );
    assert_eq!(
        shop.row("invoice", &note)["issue_date"],
        json!("2026-09-14")
    );
}

#[test]
fn a_credit_note_is_posted_while_booking_on_post_is_on_and_a_discount_is_booked() {
    let shop = Shop::ledger();
    shop.book_on_post();
    // Goods 1000.00 less a discount of 100.00, with 25 % on the 900.00.
    let invoice = shop.invoice(None, &[100_000, -10_000]);
    shop.ok("invoice.post", json!({"id": invoice}));
    let sale = shop.entry_of(&invoice);
    assert_eq!(
        shop.sides(&sale),
        [
            ("1510".to_string(), 112_500, 0),
            ("2611".to_string(), 0, 22_500),
            ("3001".to_string(), 0, 100_000),
            ("3001".to_string(), 10_000, 0),
        ]
    );
    let (note, back) = credit(&shop, &invoice);
    let posted = shop.ok("invoice.post", json!({"id": note}));
    assert!(posted["number"].as_str().unwrap().starts_with("INV-"));
    let answer = shop.ok("invoice_posting.get", json!({"invoice": note}));
    assert_eq!(answer["booked"], json!(true));
    assert_eq!(answer["move_id"], json!(back));
    assert_eq!(answer["credit_of"], json!(invoice));
    let m = shop.refusal(
        "invoice_posting.create_move",
        json!({"invoice": note, "journal": "S", "receivable_account": "1510",
               "revenue_account": "3001", "tax": "Test tax"}),
    );
    assert!(m.contains("credit note"), "{m}");
    assert_eq!(shop.rows("invoice_posting").len(), 1);
    shop.post(&sale);
    shop.post(&back);
    assert_eq!(ledger(&shop), Vec::<(String, i64)>::new());
}

#[test]
fn a_credit_note_keeps_the_order_the_products_and_the_references() {
    let shop = Shop::ledger();
    let product = shop.create(
        "product",
        json!({"name": "Desk", "list_price_minor": 120_000}),
    );
    let order = shop.create("sale_order", json!({"party_id": shop.party()}));
    let invoice = shop.create(
        "invoice",
        json!({"party_id": shop.party(), "sale_order_id": order, "their_reference": "PO 7",
               "our_reference": "Ann"}),
    );
    shop.create(
        "invoice_line",
        json!({"invoice_id": invoice, "product_id": product, "quantity": 1,
               "unit_price_minor": 120_000}),
    );
    shop.ok("invoice.post", json!({"id": invoice}));
    shop.book(&invoice);
    let (note, _) = credit(&shop, &invoice);
    let n = shop.row("invoice", &note);
    for (k, v) in [
        ("sale_order_id", &order),
        ("their_reference", &"PO 7".to_string()),
        ("our_reference", &"Ann".to_string()),
        ("credit_of", &invoice),
    ] {
        assert_eq!(n[k], json!(v), "{k}");
    }
    let lines: Vec<J> = shop
        .rows("invoice_line")
        .into_iter()
        .filter(|(_, l)| l["invoice_id"] == json!(note))
        .map(|(_, l)| l["product_id"].clone())
        .collect();
    assert_eq!(lines, [json!(product)]);
    // The link between the two is not written by hand.
    let other = shop.invoice(None, &[1]);
    let m = shop.call_as(
        &admin(),
        "invoice.update",
        json!({"id": other, "credit_of": invoice}),
    );
    assert!(m.is_err(), "{m:?}");
}

#[test]
fn a_switched_off_tax_or_journal_does_not_stop_the_credit() {
    let shop = Shop::ledger();
    let (invoice, _) = booked(&shop, &[100_000]);
    let tax = shop.id_by("accounting_tax", "name", "Test tax");
    let journal = shop.id_by("accounting_journal", "code", "S");
    shop.ok("accounting_tax.update", json!({"id": tax, "active": false}));
    shop.ok(
        "accounting_journal.update",
        json!({"id": journal, "active": false}),
    );
    let (note, back) = credit(&shop, &invoice);
    assert_eq!(shop.sides(&back).len(), 3);
    assert_eq!(shop.state("invoice", &note), "draft");
    assert_eq!(shop.rows("invoice").len(), 2);
    assert_eq!(shop.rows("accounting_move").len(), 2);
    // A clerk of invoicing alone cannot make one.
    let clerk = Principal::user("clerk", &["invoicing.user"]);
    assert!(
        shop.call_as(&clerk, "invoice_credit.create", json!({"invoice": invoice}))
            .is_err()
    );
}
