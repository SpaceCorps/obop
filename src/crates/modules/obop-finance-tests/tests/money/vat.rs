//! The Swedish VAT return computed from the ledger: every taxed amount of the period lands in the
//! box of its tax, or the computation says why it cannot; the boxes are in whole kronor; and a
//! report is proposed and approved only with the figures the ledger still has. The chart, taxes,
//! boxes and codes are invented and none of it is checked against Skatteverket.

use super::support::Shop;
use obop_commands::CallError;
use serde_json::{Value as J, json};
use std::collections::BTreeMap;

/// The ledger of [`Shop::ledger`] with the accounts, taxes, boxes and codes of a VAT chart. The
/// code `S25` stands for "Test tax", `S12` for "Moms 12", `I25` for "Input 25" and `RC` for the
/// reverse charge "RC 25", whose input side `RCI` takes through the account 2645.
fn books() -> Shop {
    let shop = Shop::ledger();
    shop.install("accounting_se");
    for (code, t) in [
        ("1460", "asset_current"),
        ("2440", "liability_payable"),
        ("2614", "liability_current"),
        ("2621", "liability_current"),
        ("2641", "asset_current"),
        ("2645", "asset_current"),
        ("4000", "expense"),
        ("4535", "expense"),
    ] {
        shop.create(
            "accounting_account",
            json!({"code": code, "name": format!("Test {code}"), "account_type": t}),
        );
    }
    shop.create(
        "accounting_journal",
        json!({"name": "General", "code": "GEN", "kind": "general"}),
    );
    for (name, rate, scope, account) in [
        ("Moms 12", 1200, "sales", "2621"),
        ("Input 25", 2500, "purchases", "2641"),
        ("RC 25", 2500, "purchases", "2614"),
    ] {
        let account = shop.id_by("accounting_account", "code", account);
        shop.create(
            "accounting_tax",
            json!({"name": name, "rate_bp": rate, "scope": scope, "tax_account_id": account}),
        );
    }
    for (no, kind) in [
        ("05", "base"),
        ("10", "output"),
        ("11", "output"),
        ("21", "base"),
        ("30", "output"),
        ("48", "input"),
    ] {
        shop.create(
            "accounting_se_vat_box",
            json!({"box": no, "label": format!("Box {no}"), "kind": kind}),
        );
    }
    code(
        &shop,
        "S25",
        "Test tax",
        "sale_domestic",
        Some("05"),
        Some(("10", "2611", "credit")),
    );
    code(
        &shop,
        "S12",
        "Moms 12",
        "sale_domestic",
        Some("05"),
        Some(("11", "2621", "credit")),
    );
    code(
        &shop,
        "I25",
        "Input 25",
        "purchase_domestic",
        None,
        Some(("48", "2641", "debit")),
    );
    code(
        &shop,
        "RC",
        "RC 25",
        "reverse_charge_eu",
        Some("21"),
        Some(("30", "2614", "credit")),
    );
    shop
}

fn code(
    shop: &Shop,
    code: &str,
    tax: &str,
    treatment: &str,
    base: Option<&str>,
    vat: Option<(&str, &str, &str)>,
) {
    let tax = shop.id_by("accounting_tax", "name", tax);
    let rate = shop.row("accounting_tax", &tax)["rate_bp"].clone();
    let mut input = json!({"code": code, "label": code, "treatment": treatment, "rate_bp": rate,
                           "tax_id": tax});
    if let Some(b) = base {
        input["base_box_id"] = json!(shop.id_by("accounting_se_vat_box", "box", b));
        input["base_side"] = json!(if treatment.starts_with("reverse")
            || treatment.starts_with("purchase")
        {
            "debit"
        } else {
            "credit"
        });
    }
    if let Some((b, account, side)) = vat {
        input["vat_box_id"] = json!(shop.id_by("accounting_se_vat_box", "box", b));
        input["vat_account_id"] = json!(shop.id_by("accounting_account", "code", account));
        input["vat_side"] = json!(side);
    }
    shop.create("accounting_se_vat_code", input);
}

/// A posted entry of `(account code, debit, credit, tax name)` in the journal `journal`.
fn entry(shop: &Shop, journal: &str, date: &str, lines: &[(&str, i64, i64, &str)]) -> String {
    let journal = shop.id_by("accounting_journal", "code", journal);
    let mv = shop.create(
        "accounting_move",
        json!({"journal_id": journal, "date": date}),
    );
    for (account, debit, credit, tax) in lines {
        let mut line = json!({"move_id": mv, "debit": debit, "credit": credit,
                              "account_id": shop.id_by("accounting_account", "code", account)});
        if !tax.is_empty() {
            line["tax_id"] = json!(shop.id_by("accounting_tax", "name", tax));
        }
        shop.create("accounting_move_line", line);
    }
    shop.post(&mv);
    mv
}

/// A posted sale: receivable, sales with the tax and VAT with the tax on `vat_account`.
fn sale(shop: &Shop, date: &str, net: i64, vat: i64, tax: &str, vat_account: &str) -> String {
    entry(
        shop,
        "S",
        date,
        &[
            ("1510", net + vat, 0, ""),
            ("3001", 0, net, tax),
            (vat_account, 0, vat, tax),
        ],
    )
}

fn report(shop: &Shop, name: &str, kind: &str, from: &str, to: &str) -> String {
    shop.create(
        "accounting_se_vat_report",
        json!({"name": name, "period_kind": kind, "start_on": from, "end_on": to}),
    )
}

fn month(shop: &Shop, name: &str, from: &str, to: &str) -> String {
    report(shop, name, "month", from, to)
}

fn compute(shop: &Shop, report: &str, dry_run: bool) -> Result<J, CallError> {
    shop.call(
        "vat_computation.compute",
        json!({"report": report, "dry_run": dry_run}),
    )
}

/// The amounts per box number of a computation, the empty ones left out.
fn boxes(shop: &Shop, report: &str) -> BTreeMap<String, i64> {
    let v = compute(shop, report, true).unwrap_or_else(|e| panic!("compute {report}: {e:?}"));
    v["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["amount"] != json!(0))
        .map(|l| {
            (
                l["box"].as_str().unwrap().to_string(),
                l["amount"].as_i64().unwrap(),
            )
        })
        .collect()
}

fn refusal(shop: &Shop, report: &str) -> String {
    match compute(shop, report, false) {
        Err(CallError::Handler(m)) => m,
        other => panic!("expected the computation to be refused, got {other:?}"),
    }
}

fn map(amounts: &[(&str, i64)]) -> BTreeMap<String, i64> {
    amounts.iter().map(|(b, v)| (b.to_string(), *v)).collect()
}

fn lines_of(shop: &Shop, report: &str) -> Vec<super::support::Row> {
    shop.rows("accounting_se_vat_report_line")
        .into_iter()
        .map(|(_, r)| r)
        .filter(|r| r["report_id"] == json!(report))
        .collect()
}

#[test]
fn the_vat_of_a_tax_counts_in_its_box_whatever_account_it_is_booked_on() {
    let shop = books();
    // 12 % booked on the 25 % account, as a booking with the settings' VAT account did.
    sale(&shop, "2026-09-05", 100_000, 12_000, "Moms 12", "2611");
    let r = month(&shop, "09", "2026-09-01", "2026-09-30");
    assert_eq!(boxes(&shop, &r), map(&[("05", 100_000), ("11", 12_000)]));
    // And 25 % booked on the 12 % account.
    sale(&shop, "2026-08-05", 100_000, 25_000, "Test tax", "2621");
    let r = month(&shop, "08", "2026-08-01", "2026-08-31");
    assert_eq!(boxes(&shop, &r), map(&[("05", 100_000), ("10", 25_000)]));
}

#[test]
fn booking_with_another_tax_than_the_settings_uses_that_taxs_vat_account() {
    let shop = books();
    let vat = shop.id_by("accounting_account", "code", "2611");
    shop.ok(
        "invoice_posting_setting.update",
        json!({"tax": shop.id_by("accounting_tax", "name", "Test tax"), "vat_account": vat}),
    );
    let invoice = shop.invoice(None, &[100_000]);
    shop.ok("invoice.post", json!({"id": invoice}));
    let made = shop.ok(
        "invoice_posting.create_move",
        json!({"invoice": invoice, "journal": "S", "receivable_account": "1510",
               "revenue_account": "3001", "tax": "Moms 12"}),
    );
    let mid = made["move_id"].as_str().unwrap().to_string();
    assert_eq!(
        shop.sides(&mid),
        vec![
            ("1510".into(), 112_000, 0),
            ("2621".into(), 0, 12_000),
            ("3001".into(), 0, 100_000),
        ]
    );
}

#[test]
fn the_input_vat_of_a_reverse_charge_is_deducted_and_not_added_to_the_base() {
    let shop = books();
    let buy = |date: &str| {
        entry(
            &shop,
            "GEN",
            date,
            &[
                ("4535", 1_000_000, 0, "RC 25"),
                ("2614", 0, 250_000, "RC 25"),
                ("2645", 250_000, 0, "RC 25"),
                ("2440", 0, 1_000_000, ""),
            ],
        );
    };
    buy("2026-07-10");
    let r = month(&shop, "07", "2026-07-01", "2026-07-31");
    // No code says where the input VAT on 2645 goes: that is said, not guessed.
    let m = refusal(&shop, &r);
    assert!(m.contains("2645"), "{m}");
    code(
        &shop,
        "RCI",
        "Test tax",
        "reverse_charge_eu",
        None,
        Some(("48", "2645", "debit")),
    );
    let m = refusal(&shop, &r);
    // Two codes on one tax are refused as before: give the input side its own tax.
    assert!(m.contains("same tax_id"), "{m}");
    shop.ok(
        "accounting_se_vat_code.delete",
        json!({"id": shop.id_by("accounting_se_vat_code", "code", "RCI")}),
    );
    let account = shop.id_by("accounting_account", "code", "2645");
    shop.create(
        "accounting_tax",
        json!({"name": "RC 25 input", "rate_bp": 2500, "scope": "purchases", "tax_account_id": account}),
    );
    code(
        &shop,
        "RCI",
        "RC 25 input",
        "reverse_charge_eu",
        None,
        Some(("48", "2645", "debit")),
    );
    assert_eq!(
        boxes(&shop, &r),
        map(&[("21", 1_000_000), ("30", 250_000), ("48", 250_000)])
    );
    // A credit of the purchase takes the three boxes back.
    entry(
        &shop,
        "GEN",
        "2026-06-10",
        &[
            ("4535", 0, 400_000, "RC 25"),
            ("2614", 100_000, 0, "RC 25"),
            ("2645", 0, 100_000, "RC 25"),
            ("2440", 400_000, 0, ""),
        ],
    );
    let r = month(&shop, "06", "2026-06-01", "2026-06-30");
    assert_eq!(
        boxes(&shop, &r),
        map(&[("21", -400_000), ("30", -100_000), ("48", -100_000)])
    );
}

#[test]
fn a_tax_without_a_vat_code_stops_the_computation() {
    let shop = books();
    let account = shop.id_by("accounting_account", "code", "2611");
    shop.create(
        "accounting_tax",
        json!({"name": "Moms 6", "rate_bp": 600, "scope": "sales", "tax_account_id": account}),
    );
    shop.create(
        "accounting_tax",
        json!({"name": "Momsfri", "rate_bp": 0, "scope": "sales"}),
    );
    sale(&shop, "2026-05-10", 100_000, 6_000, "Moms 6", "2611");
    let r = month(&shop, "05", "2026-05-01", "2026-05-31");
    let m = refusal(&shop, &r);
    assert!(m.contains("Moms 6") && m.contains("no VAT code"), "{m}");
    assert!(lines_of(&shop, &r).is_empty());
    // A code that names no box does not hide VAT that stands on a VAT account.
    let not_reported = |name: &str, tax: &str, rate: i64| {
        let tax = shop.id_by("accounting_tax", "name", tax);
        shop.create(
            "accounting_se_vat_code",
            json!({"code": name, "label": "Not reported", "treatment": "exempt", "rate_bp": rate, "tax_id": tax}),
        );
    };
    not_reported("X6", "Moms 6", 600);
    let m = refusal(&shop, &r);
    assert!(m.contains("Moms 6") && m.contains("names no box"), "{m}");
    // It does say that a sale without VAT is not reported.
    entry(
        &shop,
        "S",
        "2026-04-10",
        &[("1510", 50_000, 0, ""), ("3001", 0, 50_000, "Momsfri")],
    );
    let april = month(&shop, "04", "2026-04-01", "2026-04-30");
    let m = refusal(&shop, &april);
    assert!(m.contains("Momsfri") && m.contains("no VAT code"), "{m}");
    not_reported("X0", "Momsfri", 0);
    assert_eq!(boxes(&shop, &april), map(&[]));
}

#[test]
fn an_entry_in_another_currency_is_not_added_as_kronor() {
    let shop = books();
    shop.create(
        "accounting_journal",
        json!({"name": "Euro sales", "code": "EURJ", "kind": "sale", "currency": "USD"}),
    );
    sale(&shop, "2026-04-10", 100_000, 25_000, "Test tax", "2611");
    let foreign = entry(
        &shop,
        "EURJ",
        "2026-04-11",
        &[
            ("1510", 12_500, 0, ""),
            ("3001", 0, 10_000, "Test tax"),
            ("2611", 0, 2_500, "Test tax"),
        ],
    );
    let r = month(&shop, "04", "2026-04-01", "2026-04-30");
    let number = shop.row("accounting_move", &foreign)["number"]
        .as_str()
        .unwrap()
        .to_string();
    let m = refusal(&shop, &r);
    assert!(m.contains(&number) && m.contains("USD"), "{m}");
    // Reversed in the same period, it adds up to nothing.
    let opposite = shop.reverse(&foreign);
    shop.ok(
        "accounting_move.update",
        json!({"id": opposite, "date": "2026-04-12"}),
    );
    shop.post(&opposite);
    assert_eq!(boxes(&shop, &r), map(&[("05", 100_000), ("10", 25_000)]));
    // The company's books are in kronor: a journal that says so is not foreign, whatever the
    // instance currency is.
    let company = shop.create(
        "accounting_se_company",
        json!({"name": "Exempel AB", "vat_period": "monthly"}),
    );
    shop.create(
        "accounting_journal",
        json!({"name": "Kronor", "code": "SEKJ", "kind": "sale", "currency": "SEK"}),
    );
    entry(
        &shop,
        "SEKJ",
        "2026-05-10",
        &[
            ("1510", 12_500, 0, ""),
            ("3001", 0, 10_000, "Test tax"),
            ("2611", 0, 2_500, "Test tax"),
        ],
    );
    let may = shop.create(
        "accounting_se_vat_report",
        json!({"name": "May", "period_kind": "month", "start_on": "2026-05-01",
               "end_on": "2026-05-31", "company_id": company}),
    );
    assert_eq!(boxes(&shop, &may), map(&[("05", 10_000), ("10", 2_500)]));
}

#[test]
fn the_return_is_in_whole_kronor_and_box_49_is_the_sum_of_its_whole_boxes() {
    let shop = books();
    sale(&shop, "2026-03-10", 40_360, 10_090, "Test tax", "2611");
    sale(&shop, "2026-03-11", 42_417, 5_090, "Moms 12", "2621");
    entry(
        &shop,
        "GEN",
        "2026-03-12",
        &[
            ("4000", 12_040, 0, "Input 25"),
            ("2641", 3_010, 0, "Input 25"),
            ("2440", 0, 15_050, ""),
        ],
    );
    let r = month(&shop, "03", "2026-03-01", "2026-03-31");
    let v = compute(&shop, &r, false).unwrap();
    assert_eq!(
        boxes(&shop, &r),
        map(&[("05", 82_700), ("10", 10_000), ("11", 5_000), ("48", 3_000)])
    );
    // 100 + 50 - 30, not 151.80 - 30.10 = 121.70.
    assert_eq!(v["vat_to_pay"], json!(12_000));
    assert_eq!(v["output_vat"], json!(15_000));
    assert_eq!(v["input_vat"], json!(3_000));
    // The record keeps the ledger's amounts.
    let mut stored: Vec<i64> = lines_of(&shop, &r)
        .iter()
        .map(|l| l["amount"].as_i64().unwrap())
        .collect();
    stored.sort();
    assert_eq!(stored, vec![0, 0, 3_010, 5_090, 10_090, 82_777]);
}

#[test]
fn a_report_is_approved_only_with_the_figures_the_ledger_still_has() {
    let shop = books();
    sale(&shop, "2026-05-10", 1_000_000, 250_000, "Test tax", "2611");
    let r = report(&shop, "Q2", "quarter", "2026-04-01", "2026-06-30");
    compute(&shop, &r, false).unwrap();
    // Posted between the computation and the proposal.
    sale(&shop, "2026-06-30", 400_000, 100_000, "Test tax", "2611");
    let m = shop.refusal("accounting_se_vat_report.propose", json!({"id": r}));
    assert!(m.contains("Compute"), "{m}");
    compute(&shop, &r, false).unwrap();
    shop.ok("accounting_se_vat_report.propose", json!({"id": r}));
    // And between the proposal and the approval, by the field as by the action.
    sale(&shop, "2026-06-29", 100_000, 25_000, "Test tax", "2611");
    let m = shop.refusal(
        "accounting_se_vat_report.approve",
        json!({"id": r, "boxes_confirmed": true}),
    );
    assert!(m.contains("Compute"), "{m}");
    let m = shop.refusal(
        "accounting_se_vat_report.update",
        json!({"id": r, "boxes_confirmed": true, "state": "approved"}),
    );
    assert!(m.contains("Compute"), "{m}");
    assert_eq!(shop.state("accounting_se_vat_report", &r), "proposed");
    shop.ok("accounting_se_vat_report.withdraw", json!({"id": r}));
    // New dates, old figures.
    shop.ok(
        "accounting_se_vat_report.update",
        json!({"id": r, "period_kind": "month", "start_on": "2026-05-01", "end_on": "2026-05-31"}),
    );
    let m = shop.refusal("accounting_se_vat_report.propose", json!({"id": r}));
    assert!(m.contains("Compute"), "{m}");
    compute(&shop, &r, false).unwrap();
    shop.ok("accounting_se_vat_report.propose", json!({"id": r}));
    shop.ok(
        "accounting_se_vat_report.approve",
        json!({"id": r, "boxes_confirmed": true}),
    );
    shop.ok("accounting_se_vat_report.record_filed", json!({"id": r}));
}

#[test]
fn reports_keep_calendar_periods_and_approved_ones_cover_the_same_days_or_none() {
    let shop = books();
    let odd = report(&shop, "odd", "month", "2026-02-10", "2026-05-03");
    let m = refusal(&shop, &odd);
    assert!(m.contains("month"), "{m}");
    let m = shop.refusal("accounting_se_vat_report.propose", json!({"id": odd}));
    assert!(m.contains("month"), "{m}");
    assert!(
        shop.call(
            "accounting_se_vat_report.create",
            json!({"name": "back", "period_kind": "month", "start_on": "2026-05-10", "end_on": "2026-05-03"}),
        )
        .is_err()
    );
    // A year is whole months, a quarter is a calendar quarter.
    let shifted = report(&shop, "shifted", "quarter", "2026-02-01", "2026-04-30");
    let m = refusal(&shop, &shifted);
    assert!(m.contains("quarter"), "{m}");
    let broken = report(&shop, "broken year", "year", "2025-05-01", "2026-04-30");
    assert_eq!(boxes(&shop, &broken), map(&[]));

    sale(&shop, "2026-07-15", 1_000_000, 250_000, "Test tax", "2611");
    let file = |r: &str| {
        compute(&shop, r, false).unwrap();
        shop.ok("accounting_se_vat_report.propose", json!({"id": r}));
        shop.ok(
            "accounting_se_vat_report.approve",
            json!({"id": r, "boxes_confirmed": true}),
        );
    };
    let july = month(&shop, "july", "2026-07-01", "2026-07-31");
    file(&july);
    let q3 = report(&shop, "Q3", "quarter", "2026-07-01", "2026-09-30");
    compute(&shop, &q3, false).unwrap();
    let m = shop.refusal("accounting_se_vat_report.propose", json!({"id": q3}));
    assert!(m.contains("july"), "{m}");
    // The same days again is a correction, said in the notes.
    let again = month(&shop, "july again", "2026-07-01", "2026-07-31");
    let v = compute(&shop, &again, false).unwrap();
    assert!(v["notes"].to_string().contains("july"), "{v}");
    file(&again);
}

#[test]
fn an_entry_with_vat_is_not_posted_into_days_a_return_already_covers() {
    let shop = books();
    sale(&shop, "2026-06-10", 1_000_000, 250_000, "Test tax", "2611");
    let r = month(&shop, "june", "2026-06-01", "2026-06-30");
    compute(&shop, &r, false).unwrap();
    shop.ok("accounting_se_vat_report.propose", json!({"id": r}));
    shop.ok(
        "accounting_se_vat_report.approve",
        json!({"id": r, "boxes_confirmed": true}),
    );
    let journal = shop.id_by("accounting_journal", "code", "S");
    let late = shop.create(
        "accounting_move",
        json!({"journal_id": journal, "date": "2026-06-30"}),
    );
    for (account, debit, credit, tax) in [
        ("1510", 12_500, 0, ""),
        ("3001", 0, 10_000, "Test tax"),
        ("2611", 0, 2_500, "Test tax"),
    ] {
        let mut line = json!({"move_id": late, "debit": debit, "credit": credit,
                              "account_id": shop.id_by("accounting_account", "code", account)});
        if !tax.is_empty() {
            line["tax_id"] = json!(shop.id_by("accounting_tax", "name", tax));
        }
        shop.create("accounting_move_line", line);
    }
    let m = shop.refusal("accounting_move.post", json!({"id": late}));
    assert!(m.contains("june"), "{m}");
    let m = shop.refusal(
        "accounting_move.update",
        json!({"id": late, "state": "posted"}),
    );
    assert!(m.contains("june"), "{m}");
    // An entry without VAT is posted there as before, such as a payment.
    entry(
        &shop,
        "GEN",
        "2026-06-30",
        &[("1940", 250_000, 0, ""), ("1510", 0, 250_000, "")],
    );
    // A later date is taken, and so is a correction of the same days being made.
    shop.ok(
        "accounting_move.update",
        json!({"id": late, "date": "2026-07-01"}),
    );
    shop.ok(
        "accounting_move.update",
        json!({"id": late, "date": "2026-06-30"}),
    );
    let fix = month(&shop, "june corrected", "2026-06-01", "2026-06-30");
    shop.post(&late);
    assert_eq!(
        boxes(&shop, &fix),
        map(&[("05", 1_010_000), ("10", 252_500)])
    );
}

#[test]
fn a_verified_code_or_box_is_changed_only_after_it_is_unverified() {
    let shop = books();
    let code = shop.id_by("accounting_se_vat_code", "code", "S25");
    let boxed = shop.id_by("accounting_se_vat_box", "box", "10");
    let other = shop.id_by("accounting_se_vat_box", "box", "11");
    shop.ok("accounting_se_vat_code.verify", json!({"id": code}));
    shop.ok("accounting_se_vat_box.verify", json!({"id": boxed}));
    for (command, input) in [
        (
            "accounting_se_vat_code.update",
            json!({"id": code, "vat_box_id": other}),
        ),
        (
            "accounting_se_vat_code.update",
            json!({"id": code, "rate_bp": 1200}),
        ),
        ("accounting_se_vat_code.delete", json!({"id": code})),
        (
            "accounting_se_vat_box.update",
            json!({"id": boxed, "kind": "input"}),
        ),
    ] {
        let m = shop.refusal(command, input);
        assert!(m.starts_with("immutable_record"), "{command}: {m}");
    }
    // Switching a code off is not a change of what was verified.
    shop.ok(
        "accounting_se_vat_code.update",
        json!({"id": code, "active": false}),
    );
    for (model, id) in [
        ("accounting_se_vat_code", &code),
        ("accounting_se_vat_box", &boxed),
    ] {
        shop.ok(&format!("{model}.unverify"), json!({"id": id}));
        let row = shop.row(model, id);
        assert!(row.get("verified_on").is_none_or(J::is_null), "{row:?}");
        assert!(row.get("verified_by").is_none_or(J::is_null), "{row:?}");
    }
    shop.ok(
        "accounting_se_vat_code.update",
        json!({"id": code, "vat_box_id": other}),
    );
}

#[test]
fn two_computations_at_once_leave_one_set_of_lines() {
    let shop = books();
    sale(&shop, "2026-04-10", 1_000_000, 250_000, "Test tax", "2611");
    for n in 0..6 {
        let r = month(&shop, &format!("race {n}"), "2026-04-01", "2026-04-30");
        let gate = std::sync::Barrier::new(3);
        std::thread::scope(|s| {
            let calls: Vec<_> = (0..3)
                .map(|_| {
                    s.spawn(|| {
                        gate.wait();
                        compute(&shop, &r, false).unwrap();
                    })
                })
                .collect();
            for c in calls {
                c.join().unwrap();
            }
        });
        assert_eq!(
            lines_of(&shop, &r).len(),
            6,
            "run {n}: one line per mapped box"
        );
    }
}

#[test]
fn very_many_vouchers_keep_the_figures() {
    let shop = books();
    let journal = shop.id_by("accounting_journal", "code", "S");
    let reference = "x".repeat(2_000);
    for _ in 0..60 {
        let mv = shop.create(
            "accounting_move",
            json!({"journal_id": journal, "date": "2026-02-10", "reference": reference}),
        );
        for (account, debit, credit, tax) in [
            ("1510", 12_500, 0, ""),
            ("3001", 0, 10_000, "Test tax"),
            ("2611", 0, 2_500, "Test tax"),
        ] {
            let mut line = json!({"move_id": mv, "debit": debit, "credit": credit,
                                  "account_id": shop.id_by("accounting_account", "code", account)});
            if !tax.is_empty() {
                line["tax_id"] = json!(shop.id_by("accounting_tax", "name", tax));
            }
            shop.create("accounting_move_line", line);
        }
        shop.post(&mv);
    }
    let r = month(&shop, "02", "2026-02-01", "2026-02-28");
    compute(&shop, &r, false).unwrap();
    compute(&shop, &r, false).unwrap();
    let lines = lines_of(&shop, &r);
    assert_eq!(lines.len(), 6);
    assert_eq!(
        shop.row("accounting_se_vat_report", &r)["state"],
        json!("draft")
    );
    assert!(lines.iter().any(|l| l["amount"] == json!(150_000)));
    assert!(
        lines
            .iter()
            .any(|l| l["vouchers"].as_str().unwrap().contains("+"))
    );
}

#[test]
fn a_dry_run_sent_as_text_writes_no_report_lines() {
    let shop = books();
    sale(&shop, "2026-07-15", 1_000_000, 250_000, "Test tax", "2611");
    let r = month(&shop, "July", "2026-07-01", "2026-07-31");
    let v = shop.ok(
        "vat_computation.compute",
        json!({"report": r, "dry_run": "True"}),
    );
    assert_eq!(v["written"], json!(false));
    assert!(shop.rows("accounting_se_vat_report_line").is_empty());
    let m = shop.refusal(
        "vat_computation.compute",
        json!({"report": r, "dry_run": "ja"}),
    );
    assert!(m.contains("true or false"), "{m}");
    assert!(shop.rows("accounting_se_vat_report_line").is_empty());
}
