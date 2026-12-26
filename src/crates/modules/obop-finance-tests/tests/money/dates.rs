//! The dates on documents: a yearly number takes the year of the day in the platform zone, an
//! invoice posted without an issue date gets the day it is posted, and a due date is not before
//! that day.

use super::support::Shop;
use obop_values::{ZoneDb, Zones};
use serde_json::json;
use std::sync::Arc;

/// 2027-01-01T00:00:00Z.
const NEW_YEAR_2027: i64 = 1_798_761_600;

/// The instant `now` in an instance whose platform zone is `zone`.
fn at(shop: &Shop, zone: &str, now: i64) {
    let zones = Zones::new(Arc::new(ZoneDb::bundled()), zone).unwrap();
    shop.app.dispatcher.set_zones(zones);
    shop.app.dispatcher.set_clock(Arc::new(move || now));
}

#[test]
fn a_yearly_number_takes_the_year_of_the_day_on_the_record() {
    for (zone, now, day, year) in [
        // 00:30 on 1 January in Stockholm is still 31 December in UTC.
        (
            "Europe/Stockholm",
            NEW_YEAR_2027 - 1800,
            "2027-01-01",
            "2027",
        ),
        // 20:00 on 31 December in New York is already 1 January in UTC.
        (
            "America/New_York",
            NEW_YEAR_2027 + 3600,
            "2026-12-31",
            "2026",
        ),
    ] {
        let shop = Shop::ledger();
        shop.install("expenses");
        at(&shop, zone, now);
        // Numbered by an action: the invoice and its journal entry.
        let invoice = shop.invoice(None, &[10_000]);
        shop.ok("invoice.post", json!({"id": invoice}));
        let row = shop.row("invoice", &invoice);
        assert_eq!(row["number"], json!(format!("INV-{year}-00001")), "{zone}");
        assert_eq!(row["issue_date"], json!(day), "{zone}");
        shop.book(&invoice);
        let entry = shop.entry_of(&invoice);
        shop.post(&entry);
        let row = shop.row("accounting_move", &entry);
        assert_eq!(row["number"], json!(format!("JE/{year}/00001")), "{zone}");
        assert_eq!(row["date"], json!(day), "{zone}");
        // Numbered when it is made: a claim.
        let claim = shop.create(
            "expenses_expense",
            json!({"description": "Taxi", "amount": 100, "category": "travel"}),
        );
        let row = shop.row("expenses_expense", &claim);
        assert_eq!(row["number"], json!(format!("EXP-{year}-0001")), "{zone}");
        assert_eq!(row["spent_on"], json!(day), "{zone}");
    }
}

#[test]
fn posting_gives_an_invoice_its_date_and_holds_the_due_date_to_it() {
    let shop = Shop::ledger();
    let undated = shop.invoice(None, &[10_000]);
    shop.ok("invoice.post", json!({"id": undated}));
    assert_eq!(
        shop.row("invoice", &undated)["issue_date"],
        json!("2026-09-14")
    );

    // A due date before the day of posting is refused, with no issue date to compare it to.
    let late = shop.invoice(None, &[10_000]);
    shop.ok(
        "invoice.update",
        json!({"id": late, "due_date": "2026-09-13"}),
    );
    let m = shop.refusal("invoice.post", json!({"id": late}));
    assert!(
        m.contains("Set a due date on or after the issue date"),
        "{m}"
    );
    assert_eq!(shop.state("invoice", &late), "draft");
    shop.ok(
        "invoice.update",
        json!({"id": late, "due_date": "2026-09-14"}),
    );
    shop.ok("invoice.post", json!({"id": late}));
    let row = shop.row("invoice", &late);
    assert_eq!(row["issue_date"], json!("2026-09-14"));
    assert_eq!(row["due_date"], json!("2026-09-14"));

    // Given dates are kept.
    let dated = shop.invoice(None, &[10_000]);
    shop.ok(
        "invoice.update",
        json!({"id": dated, "issue_date": "2026-09-01", "due_date": "2026-09-02"}),
    );
    shop.ok("invoice.post", json!({"id": dated}));
    assert_eq!(
        shop.row("invoice", &dated)["issue_date"],
        json!("2026-09-01")
    );

    // So does an update that posts.
    let moved = shop.invoice(None, &[10_000]);
    shop.ok("invoice.update", json!({"id": moved, "state": "posted"}));
    assert_eq!(
        shop.row("invoice", &moved)["issue_date"],
        json!("2026-09-14")
    );
}

#[test]
fn an_invoice_booked_in_a_later_month_stays_on_the_day_it_was_issued() {
    let shop = Shop::ledger();
    let invoice = shop.invoice(None, &[10_000]);
    shop.ok("invoice.post", json!({"id": invoice}));
    let later = super::support::SEPTEMBER_2026 + 40 * 86_400;
    shop.app.dispatcher.set_clock(Arc::new(move || later));
    shop.book(&invoice);
    let entry = shop.entry_of(&invoice);
    assert_eq!(
        shop.row("accounting_move", &entry)["date"],
        json!("2026-09-14")
    );
}
