//! Closing a month or a year: nothing unposted is left in it, a closed year takes no entries, and
//! a period lies inside its year.

use super::support::Shop;
use obop_commands::CallError;
use serde_json::{Value as J, json};

fn year(shop: &Shop, name: &str, from: &str, to: &str) -> String {
    shop.create(
        "accounting_fiscal_year",
        json!({"name": name, "start_on": from, "end_on": to, "state": "open"}),
    )
}

fn period(shop: &Shop, year: &str, name: &str, from: &str, to: &str) -> String {
    shop.create(
        "accounting_period",
        json!({"fiscal_year_id": year, "name": name, "start_on": from, "end_on": to,
               "state": "open"}),
    )
}

/// A draft entry that balances, dated `date`.
fn draft(shop: &Shop, date: &str, reference: &str) -> String {
    let journal = shop.id_by("accounting_journal", "code", "S");
    let mv = shop.create(
        "accounting_move",
        json!({"journal_id": journal, "date": date, "reference": reference}),
    );
    for (account, debit, credit) in [("1510", 100, 0), ("3001", 0, 100)] {
        shop.create(
            "accounting_move_line",
            json!({"move_id": mv, "debit": debit, "credit": credit,
                   "account_id": shop.id_by("accounting_account", "code", account)}),
        );
    }
    mv
}

fn locked(result: Result<J, CallError>) {
    let m = format!("{result:?}");
    assert!(m.contains("immutable_record"), "{m}");
}

#[test]
fn a_month_and_a_year_are_not_closed_over_an_unposted_entry() {
    let shop = Shop::ledger();
    let fy = year(&shop, "FY2026", "2026-01-01", "2026-12-31");
    let june = period(&shop, &fy, "2026-06", "2026-06-01", "2026-06-30");
    let mv = draft(&shop, "2026-06-15", "Rent");
    let m = shop.refusal("accounting_period.close", json!({"id": june}));
    assert!(m.contains("2026-06-15 Rent"), "{m}");
    let m = shop.refusal("accounting_fiscal_year.close", json!({"id": fy}));
    assert!(m.contains("2026-06-15 Rent"), "{m}");
    // As an edit of the state, too.
    let m = format!(
        "{:?}",
        shop.call(
            "accounting_period.update",
            json!({"id": june, "state": "closed"})
        )
    );
    assert!(m.contains("2026-06-15 Rent"), "{m}");
    assert_eq!(shop.state("accounting_period", &june), "open");
    shop.post(&mv);
    shop.ok("accounting_period.close", json!({"id": june}));
    // A draft outside the days does not hold the month back.
    draft(&shop, "2026-08-01", "Later");
    let july = period(&shop, &fy, "2026-07", "2026-07-01", "2026-07-31");
    shop.ok("accounting_period.close", json!({"id": july}));
}

#[test]
fn a_closed_fiscal_year_takes_no_entries_even_without_periods() {
    let shop = Shop::ledger();
    let old = year(&shop, "FY2025", "2025-01-01", "2025-12-31");
    shop.ok("accounting_fiscal_year.close", json!({"id": old}));
    let journal = shop.id_by("accounting_journal", "code", "S");
    locked(shop.call(
        "accounting_move.create",
        json!({"journal_id": journal, "date": "2025-12-31"}),
    ));
    let open = draft(&shop, "2026-01-02", "Open");
    locked(shop.call(
        "accounting_move.update",
        json!({"id": open, "date": "2025-12-31"}),
    ));
    // An invoice dated in the closed year is not booked into it.
    let invoice = shop.invoice(None, &[100_000]);
    shop.ok(
        "invoice.update",
        json!({"id": invoice, "issue_date": "2025-12-31"}),
    );
    shop.ok("invoice.post", json!({"id": invoice}));
    let m = shop.refusal(
        "invoice_posting.create_move",
        json!({"invoice": invoice, "journal": "S", "receivable_account": "1510",
               "revenue_account": "3001", "tax": "Test tax"}),
    );
    assert!(m.contains("FY2025"), "{m}");
    // Reopened, it takes entries again.
    shop.ok("accounting_fiscal_year.reopen", json!({"id": old}));
    draft(&shop, "2025-12-31", "Reopened");
}

#[test]
fn a_draft_left_in_a_closed_year_is_neither_posted_nor_taken_back() {
    let shop = Shop::ledger();
    let fy = year(&shop, "FY2026", "2026-01-01", "2026-12-31");
    let line = shop.bank_line("BNK", 5_000);
    let booked = shop.ok(
        "bank_matching.book",
        json!({"bank_line": line, "counter_account": "3001"}),
    );
    let mv = booked["move_id"].as_str().unwrap().to_string();
    // A year closed before this rule can hold a draft; the close itself is refused now, so the
    // state is written as it was stored then.
    let patch = [("state".to_string(), json!("closed"))]
        .into_iter()
        .collect();
    assert!(
        shop.app
            .store
            .backend()
            .update("accounting_fiscal_year", &fy, &patch)
            .unwrap()
    );
    locked(shop.call("accounting_move.post", json!({"id": mv})));
    let m = shop.refusal("bank_matching.unbook", json!({"bank_line": line}));
    assert!(m.contains("closed period"), "{m}");
}

#[test]
fn a_period_lies_inside_its_fiscal_year() {
    let shop = Shop::ledger();
    let fy = year(&shop, "FY2013", "2013-01-01", "2013-12-31");
    let m = shop.refusal(
        "accounting_period.create",
        json!({"fiscal_year_id": fy, "name": "2012-01", "start_on": "2012-01-01",
               "end_on": "2012-01-31", "state": "open"}),
    );
    assert!(m.contains("FY2013"), "{m}");
    let jan = period(&shop, &fy, "2013-01", "2013-01-01", "2013-01-31");
    let m = shop.refusal(
        "accounting_period.update",
        json!({"id": jan, "end_on": "2014-01-31"}),
    );
    assert!(m.contains("FY2013"), "{m}");
    shop.ok(
        "accounting_period.update",
        json!({"id": jan, "name": "Jan 2013"}),
    );
}
