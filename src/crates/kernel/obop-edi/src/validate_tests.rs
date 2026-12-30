use super::*;
use crate::model::{Date, EInvoice, ThirdPartyPayment, VatGroup};
use crate::read;

const S01: &str = include_str!("../../../../testdata/e-invoices/own/01-valid-cii-one-line.xml");
const S05: &str = include_str!("../../../../testdata/e-invoices/own/05-error-wrong-total.xml");
const S06: &str =
    include_str!("../../../../testdata/e-invoices/own/06-error-no-due-date-no-terms.xml");
const S10: &str = include_str!("../../../../testdata/e-invoices/own/10-valid-ubl-se-invoice.xml");

fn dec(s: &str) -> Decimal {
    Decimal::parse(s).unwrap()
}

#[test]
fn a_valid_invoice_has_no_findings() {
    assert_eq!(validate(&read(S01.as_bytes()).unwrap()), vec![]);
    assert_eq!(validate(&read(S10.as_bytes()).unwrap()), vec![]);
}

#[test]
fn br_co_15_total_with_vat_must_be_net_plus_vat() {
    let findings = validate(&read(S05.as_bytes()).unwrap());
    assert_eq!(
        findings,
        vec![Finding {
            rule: "BR-CO-15",
            severity: Severity::Fatal,
            message: "total with VAT is 1200.00 but net 1000.00 + VAT 190.00 = 1190.00".to_owned(),
            amounts: Some(Amounts {
                term: "BT-112",
                given: dec("1200.00"),
                computed: dec("1190.00"),
            }),
            terms: vec!["BT-112", "BT-109", "BT-110"],
        }]
    );
    assert!(findings[0].is_fatal());
}

#[test]
fn br_co_15_counts_a_missing_vat_total_as_zero() {
    let mut inv = read(S01.as_bytes()).unwrap();
    inv.totals.vat_total = None;
    inv.totals.with_vat = inv.totals.without_vat;
    assert_eq!(rule(&inv, "BR-CO-15"), vec![]);
    inv.totals.with_vat = dec("1.00");
    let f = rule(&inv, "BR-CO-15");
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].rule, "BR-CO-15");
    assert!(
        f[0].message.ends_with("+ VAT 0.00 = 1000.00"),
        "{}",
        f[0].message
    );
    let a = f[0].amounts.unwrap();
    assert_eq!(
        (a.term, a.given, a.computed),
        ("BT-112", dec("1.00"), dec("1000.00"))
    );
}

#[test]
fn values_are_compared_not_their_written_scale() {
    // 1190.0 and 1190.00 are the same amount: no finding.
    let mut inv = read(S05.as_bytes()).unwrap();
    inv.totals.with_vat = dec("1190.0");
    assert_eq!(rule(&inv, "BR-CO-15"), vec![]);
}

#[test]
fn a_finding_shows_its_rule_then_its_message() {
    let f = Finding {
        rule: "BR-CO-15",
        severity: Severity::Fatal,
        message: "m".to_owned(),
        amounts: None,
        terms: vec![],
    };
    assert_eq!(f.to_string(), "BR-CO-15: m");
    let w = Finding {
        severity: Severity::Warning,
        ..f
    };
    assert!(!w.is_fatal());
}

// ---- BR-CO-25 -----------------------------------------------------------------------------------

fn br_co_25(inv: &EInvoice) -> Vec<Finding> {
    validate(inv)
        .into_iter()
        .filter(|f| f.rule == "BR-CO-25")
        .collect()
}

#[test]
fn br_co_25_an_amount_due_needs_a_due_date_or_payment_terms() {
    let findings = validate(&read(S06.as_bytes()).unwrap());
    assert_eq!(
        findings,
        vec![Finding {
            rule: "BR-CO-25",
            severity: Severity::Warning,
            message: "an amount is due but there is neither a due date nor payment terms"
                .to_owned(),
            amounts: None,
            terms: vec!["BT-115", "BT-9", "BT-20"],
        }]
    );
    // A warning, not a refusal: CEN removed BR-CO-25 from its validator (artefacts 1.3.17).
    assert!(!findings[0].is_fatal());
}

#[test]
fn br_co_25_either_one_is_enough() {
    let base = read(S06.as_bytes()).unwrap();
    assert_eq!(base.due_date, None);
    assert_eq!(base.payment_terms, None);

    let mut with_date = base.clone();
    with_date.due_date = Date::new(2026, 12, 31);
    assert_eq!(br_co_25(&with_date), vec![]);

    let mut with_terms = base.clone();
    with_terms.payment_terms = Some("30 days net".to_owned());
    assert_eq!(br_co_25(&with_terms), vec![]);
}

#[test]
fn br_co_25_applies_only_to_a_positive_amount_due() {
    let mut inv = read(S06.as_bytes()).unwrap();
    for (due, findings) in [("0.00", 0), ("0", 0), ("-5.00", 0), ("0.01", 1)] {
        inv.totals.due_payable = dec(due);
        assert_eq!(br_co_25(&inv).len(), findings, "amount due {due}");
    }
}

/// BR-CO-25 relies on the reader keeping blank text as absent: a payment-terms element with only
/// spaces must still get the warning. If the reader ever kept blank text, this test fails
/// instead of the rule passing quietly.
#[test]
fn br_co_25_blank_payment_terms_count_as_absent() {
    let with_terms = |text: &str| {
        S06.replacen(
            "      <ram:SpecifiedTradeSettlementHeaderMonetarySummation>",
            &format!(
                "      <ram:SpecifiedTradePaymentTerms><ram:Description>{text}</ram:Description></ram:SpecifiedTradePaymentTerms>\n      <ram:SpecifiedTradeSettlementHeaderMonetarySummation>"
            ),
            1,
        )
    };
    let blank = read(with_terms("   ").as_bytes()).unwrap();
    assert_eq!(blank.payment_terms, None);
    assert_eq!(br_co_25(&blank).len(), 1);
    // The same element with words in it is read, and satisfies the rule.
    let real = read(with_terms("30 days net").as_bytes()).unwrap();
    assert_eq!(real.payment_terms.as_deref(), Some("30 days net"));
    assert_eq!(br_co_25(&real), vec![]);
}

// ---- BR-CO-10 and rounding like CEN -------------------------------------------------------------

fn rule(inv: &EInvoice, id: &str) -> Vec<Finding> {
    validate(inv).into_iter().filter(|f| f.rule == id).collect()
}

/// `inv` with its lines replaced by one line per net amount, and BT-106 set to `total`.
fn with_lines(inv: &EInvoice, nets: &[&str], total: &str) -> EInvoice {
    let mut out = inv.clone();
    out.lines = nets
        .iter()
        .map(|n| {
            let mut l = inv.lines[0].clone();
            l.net_amount = dec(n);
            l
        })
        .collect();
    out.totals.line_net_total = dec(total);
    out
}

#[test]
fn br_co_10_the_lines_must_add_up_to_the_line_total() {
    let base = read(S10.as_bytes()).unwrap();
    assert_eq!(base.lines.len(), 3);
    assert_eq!(rule(&base, "BR-CO-10"), vec![]);

    let mut wrong = base.clone();
    wrong.totals.line_net_total = dec("13000.00");
    assert_eq!(
        rule(&wrong, "BR-CO-10"),
        vec![Finding {
            rule: "BR-CO-10",
            severity: Severity::Fatal,
            message: "sum of line net amounts is 13000.00 but the lines add up to 13800.00"
                .to_owned(),
            amounts: Some(Amounts {
                term: "BT-106",
                given: dec("13000.00"),
                computed: dec("13800.00"),
            }),
            terms: vec!["BT-106", "BT-131"],
        }]
    );
}

#[test]
fn findings_come_in_the_order_of_the_rules() {
    // 05 breaks BR-CO-15; a wrong BT-106 also breaks BR-CO-10 and BR-CO-13.
    let mut inv = read(S05.as_bytes()).unwrap();
    inv.totals.line_net_total = dec("1.00");
    let rules: Vec<&str> = validate(&inv).iter().map(|f| f.rule).collect();
    assert_eq!(rules, ["BR-CO-10", "BR-CO-13", "BR-CO-15"]);
}

/// CEN's validator compares the amount given with the computed sum rounded to two decimals
/// (`round(sum * 100) div 100`), so obop does too and never refuses what CEN accepts.
#[test]
fn br_co_10_rounds_the_sum_to_two_decimals_like_cen() {
    let base = read(S01.as_bytes()).unwrap();
    // 0.333 x 3 = 0.999, which rounds to 1.00.
    let thirds = ["0.333", "0.333", "0.333"];
    assert_eq!(
        rule(&with_lines(&base, &thirds, "1.00"), "BR-CO-10"),
        vec![]
    );
    // The amount given is not rounded: 0.999 is not 1.00, as in CEN.
    let f = rule(&with_lines(&base, &thirds, "0.999"), "BR-CO-10");
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].amounts.unwrap().computed, dec("1.00"));
    // Just under half a cent rounds down: 0.994 is 0.99, not 1.00.
    assert_eq!(
        rule(&with_lines(&base, &["0.994"], "0.99"), "BR-CO-10"),
        vec![]
    );
    assert_eq!(
        rule(&with_lines(&base, &["0.994"], "1.00"), "BR-CO-10").len(),
        1
    );
    // Whole numbers and one decimal are the same amounts: 100 + 200.5 = 300.50.
    assert_eq!(
        rule(&with_lines(&base, &["100", "200.5"], "300.5"), "BR-CO-10"),
        vec![]
    );
}

/// XPath `round()` sends a tie toward positive infinity: 0.005 is 0.01 and -0.005 is 0.00
/// (not -0.01, which rounding away from zero would give).
#[test]
fn a_tie_rounds_toward_positive_infinity_like_xpath() {
    let base = read(S01.as_bytes()).unwrap();
    for (net, rounded, not) in [
        ("0.005", "0.01", "0.00"),
        ("-0.005", "0.00", "-0.01"),
        ("-0.015", "-0.01", "-0.02"),
        ("-0.016", "-0.02", "-0.01"),
        ("2.675", "2.68", "2.67"),
    ] {
        assert_eq!(
            rule(&with_lines(&base, &[net], rounded), "BR-CO-10"),
            vec![],
            "{net}"
        );
        assert_eq!(
            rule(&with_lines(&base, &[net], not), "BR-CO-10").len(),
            1,
            "{net}"
        );
    }
}

#[test]
fn br_co_15_rounds_the_sum_to_two_decimals_like_cen() {
    let mut inv = read(S01.as_bytes()).unwrap();
    inv.totals.without_vat = dec("100.004");
    inv.totals.vat_total = Some(dec("19.00"));
    inv.totals.with_vat = dec("119.00");
    assert_eq!(rule(&inv, "BR-CO-15"), vec![]);
    inv.totals.with_vat = dec("119.004");
    let f = rule(&inv, "BR-CO-15");
    assert_eq!(f.len(), 1);
    assert_eq!(
        f[0].message,
        "total with VAT is 119.004 but net 100.004 + VAT 19.00 = 119.00"
    );
}

// ---- BR-CO-13 -----------------------------------------------------------------------------------

/// Sample 01 (line total 1000.00) with document allowances, charges and a total without VAT.
fn with_totals(allowance: Option<&str>, charge: Option<&str>, without_vat: &str) -> EInvoice {
    let mut inv = read(S01.as_bytes()).unwrap();
    assert_eq!(inv.totals.line_net_total, dec("1000.00"));
    inv.totals.allowance_total = allowance.map(dec);
    inv.totals.charge_total = charge.map(dec);
    inv.totals.without_vat = dec(without_vat);
    inv
}

#[test]
fn br_co_13_total_without_vat_is_lines_minus_allowances_plus_charges() {
    assert_eq!(
        rule(
            &with_totals(Some("100.00"), Some("20.00"), "920.00"),
            "BR-CO-13"
        ),
        vec![]
    );
    assert_eq!(
        rule(&with_totals(Some("100.00"), Some("20.00"), "1000.00"), "BR-CO-13"),
        vec![Finding {
            rule: "BR-CO-13",
            severity: Severity::Fatal,
            message: "total without VAT is 1000.00 but line total 1000.00 - allowances 100.00 + charges 20.00 = 920.00"
                .to_owned(),
            amounts: Some(Amounts {
                term: "BT-109",
                given: dec("1000.00"),
                computed: dec("920.00"),
            }),
            terms: vec!["BT-109", "BT-106", "BT-107", "BT-108"],
        }]
    );
}

#[test]
fn br_co_13_missing_allowances_or_charges_count_as_zero() {
    for (allowance, charge, right, wrong) in [
        (None, None, "1000.00", "999.00"),
        (Some("100.00"), None, "900.00", "1000.00"),
        (None, Some("20.00"), "1020.00", "1000.00"),
    ] {
        assert_eq!(
            rule(&with_totals(allowance, charge, right), "BR-CO-13"),
            vec![]
        );
        assert_eq!(
            rule(&with_totals(allowance, charge, wrong), "BR-CO-13").len(),
            1
        );
    }
    let f = rule(&with_totals(None, None, "999.00"), "BR-CO-13");
    assert!(
        f[0].message
            .ends_with("line total 1000.00 - allowances 0.00 + charges 0.00 = 1000.00"),
        "{}",
        f[0].message
    );
}

#[test]
fn br_co_13_rounds_the_sum_to_two_decimals_like_cen() {
    // 1000.00 - 0.004 = 999.996, which rounds to 1000.00.
    assert_eq!(
        rule(&with_totals(Some("0.004"), None, "1000.00"), "BR-CO-13"),
        vec![]
    );
    assert_eq!(
        rule(&with_totals(Some("0.004"), None, "999.996"), "BR-CO-13").len(),
        1
    );
}

/// With neither BT-107 nor BT-108, CEN's UBL rule compares BT-109 with BT-106 as written, and its
/// CII rule rounds BT-106 first.
#[test]
fn br_co_13_without_allowances_or_charges_follows_cen_in_each_syntax() {
    // (BT-106, BT-109, holds in UBL, holds in CII)
    let cases = [
        ("1000.00", "1000.00", true, true),
        ("1000.00", "1000.000", true, true),
        ("1000.004", "1000.004", true, false),
        ("1000.004", "1000.00", false, true),
        ("1000.005", "1000.01", false, true),
        ("-1000.005", "-1000.00", false, true),
        ("1000.00", "1000.01", false, false),
    ];
    for (lines, total, ubl, cii) in cases {
        for (syntax, xml, holds) in [("UBL", S10, ubl), ("CII", S01, cii)] {
            let mut inv = read(xml.as_bytes()).unwrap();
            inv.totals.allowance_total = None;
            inv.totals.charge_total = None;
            inv.totals.line_net_total = dec(lines);
            inv.totals.without_vat = dec(total);
            let found = rule(&inv, "BR-CO-13");
            assert_eq!(
                found.is_empty(),
                holds,
                "{syntax} {lines} {total}: {found:?}"
            );
        }
    }
}

// ---- A rule that cannot be computed is a fatal finding, never silence ---------------------------

/// The finding of a rule whose arithmetic does not fit in a `Decimal` (38 digits).
fn unchecked(rule: &'static str, terms: &[&'static str]) -> Finding {
    Finding {
        rule,
        severity: Severity::Fatal,
        message: "amounts too large or too precise to check".to_owned(),
        amounts: None,
        terms: terms.to_vec(),
    }
}

/// From the review of #295: the reader accepts 38 significant digits, so a sum can overflow, and
/// a rule that returned without a finding let own sample 05 (which must be refused) pass.
#[test]
fn br_co_15_that_cannot_be_computed_is_fatal_not_silent() {
    let vat_total = "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount>";
    assert!(S05.contains(vat_total));
    let with_vat_total = |v: &str| {
        let xml = S05.replacen(vat_total, &vat_total.replace("190.00", v), 1);
        rule(&read(xml.as_bytes()).unwrap(), "BR-CO-15")
    };
    // As written, 05 breaks BR-CO-15 with its amounts.
    assert!(with_vat_total("190.00")[0].amounts.is_some());
    // 190.00 written with 35 decimals: aligning 1000.00 to that scale needs 39 digits.
    let precise = format!("190.{}", "0".repeat(35));
    // A VAT total of 37 digits: adding it at two decimals needs 39 digits.
    let large = "9".repeat(37);
    for v in [precise.as_str(), large.as_str()] {
        assert_eq!(
            with_vat_total(v),
            vec![unchecked("BR-CO-15", &["BT-112", "BT-109", "BT-110"])],
            "BT-110 {v}"
        );
    }
}

#[test]
fn br_co_10_that_cannot_be_computed_is_fatal_not_silent() {
    let base = read(S01.as_bytes()).unwrap();
    let want = vec![unchecked("BR-CO-10", &["BT-106", "BT-131"])];
    // Adding the lines does not fit: two lines of 38 digits.
    let nines = "9".repeat(38);
    assert_eq!(
        rule(&with_lines(&base, &[&nines, &nines], "1.00"), "BR-CO-10"),
        want
    );
    // The sum fits, but rounding it does not: 38 digits leave no room for two decimals.
    assert_eq!(
        rule(&with_lines(&base, &[&nines], &nines), "BR-CO-10"),
        want
    );
    // 36 decimals: the sum fits, but adding the half cent to round it needs 39 digits.
    let precise = format!("99.{}", "9".repeat(36));
    assert_eq!(
        rule(&with_lines(&base, &[&precise], "100.00"), "BR-CO-10"),
        want
    );
}

#[test]
fn br_co_13_that_cannot_be_computed_is_fatal_not_silent() {
    let want = vec![unchecked(
        "BR-CO-13",
        &["BT-109", "BT-106", "BT-107", "BT-108"],
    )];
    let large = "9".repeat(37);
    assert_eq!(
        rule(&with_totals(Some(&large), None, "1000.00"), "BR-CO-13"),
        want
    );
    assert_eq!(
        rule(&with_totals(None, Some(&large), "1000.00"), "BR-CO-13"),
        want
    );
    let precise = format!("0.{}", "0".repeat(36));
    assert_eq!(
        rule(&with_totals(Some(&precise), None, "1000.00"), "BR-CO-13"),
        want
    );
}

/// Every amount rule on one record whose totals are all too large: one finding each, none silent.
#[test]
fn no_amount_rule_is_skipped_when_nothing_can_be_computed() {
    let mut inv = read(S01.as_bytes()).unwrap();
    let huge = dec(&"9".repeat(38));
    inv.lines[0].net_amount = huge;
    inv.totals.line_net_total = huge;
    // With an allowance BR-CO-13 has a sum to compute (without one, BT-109 = BT-106 as written
    // holds and needs no arithmetic).
    inv.totals.allowance_total = Some(dec("1"));
    inv.totals.without_vat = huge;
    inv.totals.vat_total = Some(huge);
    inv.vat_breakdown[0].taxable_amount = huge;
    inv.vat_breakdown[0].tax_amount = huge;
    // Not equal to the total without VAT, which CEN's CII rule accepts without arithmetic.
    inv.totals.with_vat = dec(&"8".repeat(38));
    // At two decimals, subtracting the paid amount needs 40 digits.
    inv.totals.prepaid = Some(dec("1.00"));
    let findings = validate(&inv);
    let found: Vec<(&str, bool, &str)> = findings
        .iter()
        .map(|f| (f.rule, f.is_fatal(), f.message.as_str()))
        .collect();
    let m = "amounts too large or too precise to check";
    assert_eq!(
        found,
        [
            ("BR-CO-10", true, m),
            ("BR-CO-13", true, m),
            ("BR-CO-14", true, m),
            ("BR-CO-15", true, m),
            ("BR-CO-16", true, m),
            ("BR-CO-17", true, m)
        ]
    );
}

// ---- BR-CO-16 and BR-DEX-09: the amount due ------------------------------------------------------

const EXTENSION: &str = "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0#conformant#urn:xeinkauf.de:kosit:extension:xrechnung_3.0";

/// The record of `xml` with a total with VAT, a paid amount, a rounding amount and an amount due.
/// Only the rule under test is looked at, so the other totals stay as they are.
fn with_due(
    xml: &str,
    with_vat: &str,
    prepaid: Option<&str>,
    rounding: Option<&str>,
    due: &str,
) -> EInvoice {
    let mut inv = read(xml.as_bytes()).unwrap();
    inv.totals.with_vat = dec(with_vat);
    inv.totals.prepaid = prepaid.map(dec);
    inv.totals.rounding = rounding.map(dec);
    inv.totals.due_payable = dec(due);
    inv
}

/// Sample 10 (UBL) or 01 (CII) as an invoice of the XRechnung extension.
fn extension(mut inv: EInvoice, third_party: &[&str]) -> EInvoice {
    inv.specification = EXTENSION.to_owned();
    let currency = inv.currency.clone();
    inv.totals.third_party_payments = third_party
        .iter()
        .map(|p| ThirdPartyPayment {
            amount: Some(dec(p)),
            currency: Some(currency.clone()),
        })
        .collect();
    inv
}

#[test]
fn br_co_16_amount_due_is_total_minus_paid_plus_rounding() {
    for xml in [S01, S10] {
        for (prepaid, rounding, due) in [
            (None, None, "1190.00"),
            (Some("190.00"), None, "1000.00"),
            (None, Some("0.40"), "1190.40"),
            (None, Some("-0.40"), "1189.60"),
            (Some("190.00"), Some("0.40"), "1000.40"),
        ] {
            let inv = with_due(xml, "1190.00", prepaid, rounding, due);
            assert_eq!(rule(&inv, "BR-CO-16"), vec![], "{prepaid:?} {rounding:?}");
        }
        let inv = with_due(xml, "1190.00", Some("190.00"), Some("0.40"), "1190.00");
        assert_eq!(
            rule(&inv, "BR-CO-16"),
            vec![Finding {
                rule: "BR-CO-16",
                severity: Severity::Fatal,
                message: "amount due is 1190.00 but total with VAT 1190.00 - paid 190.00 + rounding 0.40 = 1000.40"
                    .to_owned(),
                amounts: Some(Amounts {
                    term: "BT-115",
                    given: dec("1190.00"),
                    computed: dec("1000.40"),
                }),
                terms: vec!["BT-115", "BT-112", "BT-113", "BT-114"],
            }]
        );
    }
}

/// Every case CEN's UBL and CII rules tell apart, with more than two decimals. The UBL column
/// rounds only the sides CEN rounds; the CII column never rounds.
#[test]
fn br_co_16_rounds_where_cen_does_in_each_syntax() {
    // (with VAT, paid, rounding, due, holds in UBL, holds in CII)
    let cases = [
        // Neither: compared as written in both.
        ("10.004", None, None, "10.00", false, false),
        ("10.004", None, None, "10.004", true, true),
        // Paid only: UBL rounds the computed side, not the amount given.
        ("10.004", Some("1.00"), None, "9.00", true, false),
        ("10.004", Some("1.00"), None, "9.004", false, true),
        // Rounding only: UBL rounds due - rounding, not the total with VAT.
        ("10.00", None, Some("0.004"), "10.00", true, false),
        ("10.00", None, Some("0.004"), "10.004", true, true),
        ("10.004", None, Some("0.01"), "10.014", false, true),
        // Both: UBL rounds both sides.
        ("10.004", Some("1.00"), Some("0.01"), "9.01", true, false),
        ("10.004", Some("1.00"), Some("0.01"), "9.014", true, true),
        ("10.00", Some("1.00"), Some("0.01"), "9.02", false, false),
        // Negative amounts; a tie rounds toward positive infinity.
        ("-10.00", Some("-1.00"), None, "-9.00", true, true),
        ("-10.005", Some("0.00"), None, "-10.00", true, false),
        ("-10.005", Some("0.00"), None, "-10.01", false, false),
    ];
    for (total, paid, rounding, due, ubl, cii) in cases {
        for (syntax, xml, holds) in [("UBL", S10, ubl), ("CII", S01, cii)] {
            let found = rule(&with_due(xml, total, paid, rounding, due), "BR-CO-16");
            assert_eq!(
                found.is_empty(),
                holds,
                "{syntax}: {total} - {paid:?} + {rounding:?} = {due}: {found:?}"
            );
        }
    }
}

/// CEN's UBL rule with only a rounding amount rounds the amount due and not the total with VAT, so
/// nothing matches a total of more than two decimals. The message must not say 10.014 = 10.014.
#[test]
fn br_co_16_says_so_when_no_amount_due_can_match() {
    let inv = with_due(S10, "10.004", None, Some("0.01"), "10.014");
    let found = rule(&inv, "BR-CO-16");
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].message,
        "amount due 10.014 cannot be matched: total with VAT 10.004 has more than two decimals"
    );
    assert_eq!(
        (found[0].severity, found[0].amounts),
        (Severity::Fatal, None)
    );
}

/// KoSIT's official example 05.01a: 336.90 + 19.96 + 10.00 = 366.86.
#[test]
fn br_dex_09_takes_the_place_of_br_co_16_in_a_ubl_extension_file() {
    let due = |amount| {
        let inv = with_due(S10, "336.90", None, None, amount);
        extension(inv, &["19.96", "10.00"])
    };
    assert_eq!(rule(&due("366.86"), "BR-DEX-09"), vec![]);
    assert_eq!(rule(&due("366.86"), "BR-CO-16"), vec![]);
    // Without the payments the amount is wrong here, although BR-CO-16 would accept it.
    let inv = due("336.90");
    assert_eq!(rule(&inv, "BR-CO-16"), vec![]);
    assert_eq!(
        rule(&inv, "BR-DEX-09"),
        vec![Finding {
            rule: "BR-DEX-09",
            severity: Severity::Fatal,
            message: "amount due is 336.90 but total with VAT 336.90 - paid 0.00 + rounding 0.00 + third-party payments 29.96 = 366.86"
                .to_owned(),
            amounts: Some(Amounts {
                term: "BT-115",
                given: dec("336.90"),
                computed: dec("366.86"),
            }),
            terms: vec!["BT-115", "BT-112", "BT-113", "BT-114", "BT-DEX-002"],
        }]
    );
    // KoSIT rounds both sides, whatever is present; a tie goes toward positive infinity.
    for (total, payment, due, holds) in [
        ("10.004", "1.00", "11.00", true),
        ("10.00", "1.00", "11.004", true),
        ("10.00", "1.00", "11.005", false),
        ("-10.005", "0.00", "-10.00", true),
        ("-10.005", "0.00", "-10.01", false),
    ] {
        let inv = extension(with_due(S10, total, None, None, due), &[payment]);
        let found = rule(&inv, "BR-DEX-09");
        assert_eq!(found.is_empty(), holds, "{total} + {payment} = {due}");
    }
}

/// KoSIT defines third-party payments for UBL only, so a CII extension file may hold some that
/// the reader cannot see. A mismatch there is a question for the user, not a refusal.
#[test]
fn br_co_16_in_a_cii_extension_file_is_a_warning() {
    let right = extension(with_due(S01, "119.00", None, None, "119.00"), &[]);
    assert_eq!(rule(&right, "BR-CO-16"), vec![]);
    let wrong = extension(with_due(S01, "119.00", None, None, "129.00"), &[]);
    let found = rule(&wrong, "BR-CO-16");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].severity, Severity::Warning);
    assert_eq!(
        found[0].message,
        "amount due is 129.00 but total with VAT 119.00 - paid 0.00 + rounding 0.00 = 119.00; \
         this invoice uses the XRechnung extension, so check whether it collects a payment for \
         another company"
    );
    assert_eq!(found[0].amounts.unwrap().computed, dec("119.00"));
    assert_eq!(rule(&wrong, "BR-DEX-09"), vec![]);
}

#[test]
fn the_amount_due_that_cannot_be_computed_is_fatal_not_silent() {
    let terms = ["BT-115", "BT-112", "BT-113", "BT-114"];
    let want = vec![unchecked("BR-CO-16", &terms)];
    let large = "9".repeat(38);
    let minus = format!("-{large}");
    for xml in [S01, S10] {
        for (paid, rounding) in [
            (Some(minus.as_str()), None),
            (None, Some(large.as_str())),
            (Some(minus.as_str()), Some("1.00")),
        ] {
            let inv = with_due(xml, &large, paid, rounding, "-1.00");
            assert_eq!(rule(&inv, "BR-CO-16"), want, "{paid:?} {rounding:?}");
        }
    }
    // Not a warning in a CII extension file either: nothing was compared.
    let inv = with_due(S01, &large, Some(&minus), None, "1.00");
    assert_eq!(rule(&extension(inv, &[]), "BR-CO-16"), want);
    let inv = extension(with_due(S10, "1.00", None, None, "1.00"), &[&large, &large]);
    let terms = ["BT-115", "BT-112", "BT-113", "BT-114", "BT-DEX-002"];
    assert_eq!(
        rule(&inv, "BR-DEX-09"),
        vec![unchecked("BR-DEX-09", &terms)]
    );
}

/// A payment KoSIT refuses is a fatal finding that names it, and the invoice can still be shown.
#[test]
fn a_third_party_payment_needs_an_amount_and_the_invoice_currency() {
    let mut inv = with_due(S10, "100.00", None, None, "130.00");
    inv = extension(inv, &["10.00", "20.00", "5.00", "7.00"]);
    assert_eq!(inv.currency, "SEK");
    inv.totals.due_payable = dec("137.00");
    let payments = &mut inv.totals.third_party_payments;
    payments[1].currency = Some("USD".to_owned());
    payments[2].amount = None;
    payments[3].currency = None;
    let fatal = |rule, message: &str, terms: &[&'static str]| Finding {
        rule,
        severity: Severity::Fatal,
        message: message.to_owned(),
        amounts: None,
        terms: terms.to_vec(),
    };
    assert_eq!(
        rule(&inv, "BR-DEX-11"),
        vec![fatal(
            "BR-DEX-11",
            "third-party payment 3 has no amount",
            &["BT-DEX-002"]
        )]
    );
    assert_eq!(
        rule(&inv, "BR-DEX-14"),
        vec![
            fatal(
                "BR-DEX-14",
                "third-party payment 2 is in USD but the invoice currency is SEK",
                &["BT-DEX-002", "BT-5"]
            ),
            fatal(
                "BR-DEX-14",
                "third-party payment 4 has no currency",
                &["BT-DEX-002", "BT-5"]
            ),
        ]
    );
    // Like KoSIT, the amount due counts every amount that is there: 100 + 10 + 20 + 7 = 137.
    assert_eq!(rule(&inv, "BR-DEX-09"), vec![]);
    // A payment that breaks both rules has both findings.
    inv.totals.third_party_payments.truncate(1);
    inv.totals.third_party_payments[0] = ThirdPartyPayment {
        amount: None,
        currency: Some("USD".to_owned()),
    };
    assert_eq!(rule(&inv, "BR-DEX-11").len(), 1);
    assert_eq!(rule(&inv, "BR-DEX-14").len(), 1);
    // Sound payments have no finding.
    let sound = extension(with_due(S10, "100.00", None, None, "130.00"), &["30.00"]);
    assert_eq!(rule(&sound, "BR-DEX-11"), vec![]);
    assert_eq!(rule(&sound, "BR-DEX-14"), vec![]);
}

#[test]
fn a_third_party_payment_has_at_most_two_decimals() {
    let base = with_due(S10, "100.00", None, None, "119.96");
    // KoSIT counts the digits as written, so 19.960 breaks the rule too.
    for (amount, ok) in [
        ("19.96", true),
        ("20", true),
        ("19.960", false),
        ("19.961", false),
    ] {
        let found = rule(&extension(base.clone(), &["1.00", amount]), "BR-DEX-13");
        if ok {
            assert_eq!(found, vec![], "{amount}");
        } else {
            assert_eq!(found.len(), 1, "{amount}");
            assert!(found[0].is_fatal());
            assert_eq!(found[0].terms, ["BT-DEX-002"]);
            assert_eq!(
                found[0].message,
                format!("third-party payment 2 is {amount}, with more than two decimals")
            );
        }
    }
}

/// From the file to the findings: sample 10 as an extension file with a payment that lacks its
/// amount.
#[test]
fn a_file_with_a_bad_third_party_payment_reads_and_is_not_valid() {
    let start = S10.find("<cbc:CustomizationID>").unwrap() + "<cbc:CustomizationID>".len();
    let end = S10.find("</cbc:CustomizationID>").unwrap();
    let payment = "<cac:PrepaidPayment><cbc:ID>x</cbc:ID><cbc:PaidAmount currencyID=\"SEK\"/></cac:PrepaidPayment>";
    let xml = format!("{}{EXTENSION}{}", &S10[..start], &S10[end..]).replacen(
        "<cac:TaxTotal>",
        &format!("{payment}<cac:TaxTotal>"),
        1,
    );
    let found: Vec<String> = validate(&read(xml.as_bytes()).unwrap())
        .iter()
        .map(|f| f.to_string())
        .collect();
    assert_eq!(found, ["BR-DEX-11: third-party payment 1 has no amount"]);
}

// ---- BR-CO-15 in each syntax --------------------------------------------------------------------

/// The record of `xml` with a total without VAT, a VAT total and a total with VAT.
fn with_vat_totals(xml: &str, without: &str, vat: Option<&str>, with: &str) -> EInvoice {
    let mut inv = read(xml.as_bytes()).unwrap();
    inv.totals.without_vat = dec(without);
    inv.totals.vat_total = vat.map(dec);
    inv.totals.with_vat = dec(with);
    inv
}

/// CEN's UBL rule needs exactly one VAT total in the invoice currency; its CII rule does not when
/// the two totals are equal.
#[test]
fn br_co_15_without_a_vat_total_follows_cen_in_each_syntax() {
    let ubl = with_vat_totals(S10, "1000.00", None, "1000.00");
    let terms = vec!["BT-110", "BT-5"];
    assert_eq!(
        rule(&ubl, "BR-CO-15"),
        vec![Finding {
            rule: "BR-CO-15",
            severity: Severity::Fatal,
            message: "there is no VAT total in the invoice currency SEK".to_owned(),
            amounts: None,
            terms: terms.clone(),
        }]
    );
    let cii = with_vat_totals(S01, "1000.00", None, "1000.00");
    assert_eq!(rule(&cii, "BR-CO-15"), vec![]);
    let cii = with_vat_totals(S01, "1000.00", None, "1190.00");
    assert!(rule(&cii, "BR-CO-15")[0].is_fatal());
    // Compared as written, not rounded.
    let cii = with_vat_totals(S01, "1000.004", None, "1000.004");
    assert_eq!(rule(&cii, "BR-CO-15"), vec![]);
    let cii = with_vat_totals(S01, "1000.004", None, "1000.00");
    assert!(rule(&cii, "BR-CO-15")[0].is_fatal());
}

/// BT-6 equal to BT-5 gives two VAT totals in the invoice currency, and CEN allows one.
#[test]
fn br_co_15_refuses_two_vat_totals_in_the_invoice_currency() {
    for xml in [S10, S01] {
        let mut inv = with_vat_totals(xml, "1000.00", Some("190.00"), "1190.00");
        inv.totals.vat_total_accounting = Some(dec("190.00"));
        inv.vat_accounting_currency = Some("DKK".to_owned());
        assert_eq!(rule(&inv, "BR-CO-15"), vec![]);
        inv.vat_accounting_currency = Some(inv.currency.clone());
        let found = rule(&inv, "BR-CO-15");
        assert_eq!(found.len(), 1);
        assert!(found[0].is_fatal());
        assert_eq!(
            found[0].message,
            format!(
                "there are two VAT totals in the invoice currency {}",
                inv.currency
            )
        );
    }
}

/// CEN's CII rule accepts a total with VAT that equals the one without, whatever the VAT is. obop
/// accepts it too, and warns.
#[test]
fn br_co_15_in_cii_warns_when_the_vat_was_not_added() {
    let cii = with_vat_totals(S01, "1000.00", Some("190.00"), "1000.00");
    assert_eq!(
        rule(&cii, "BR-CO-15"),
        vec![Finding {
            rule: "BR-CO-15",
            severity: Severity::Warning,
            message: "total with VAT is 1000.00 but net 1000.00 + VAT 190.00 = 1190.00".to_owned(),
            amounts: Some(Amounts {
                term: "BT-112",
                given: dec("1000.00"),
                computed: dec("1190.00"),
            }),
            terms: vec!["BT-112", "BT-109", "BT-110"],
        }]
    );
    let ubl = with_vat_totals(S10, "1000.00", Some("190.00"), "1000.00");
    assert!(rule(&ubl, "BR-CO-15")[0].is_fatal());
    // The totals are equal, so CEN accepts them even when the sum cannot be computed.
    let huge = "9".repeat(38);
    let found = rule(
        &with_vat_totals(S01, &huge, Some("1.00"), &huge),
        "BR-CO-15",
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].severity, Severity::Warning);
    // No VAT to add: nothing to warn about, also with more than two decimals.
    let cii = with_vat_totals(S01, "1000.004", Some("0.00"), "1000.004");
    assert_eq!(rule(&cii, "BR-CO-15"), vec![]);
}

// ---- BR-S-10 and the same rule of the other categories: why there is no VAT ----------------------

/// The -10 rules that `xml` breaks when its VAT group has this category and these reasons.
fn reason_rules(xml: &str, category: &str, text: Option<&str>, code: Option<&str>) -> Vec<String> {
    let mut inv = read(xml.as_bytes()).unwrap();
    let group = &mut inv.vat_breakdown[0];
    group.category = category.to_owned();
    group.exemption_reason = text.map(str::to_owned);
    group.exemption_reason_code = code.map(str::to_owned);
    let rules = validate(&inv).into_iter().filter(Finding::is_fatal);
    rules
        .map(|f| f.rule.to_owned())
        .filter(|r| r.ends_with("-10") && r != "BR-CO-10")
        .collect()
}

/// A text or a code is enough, and as in CEN's rule an empty element counts as one.
#[test]
fn only_a_vat_group_without_vat_gives_a_reason() {
    let categories = [
        ("E", "BR-E-10", true),
        ("AE", "BR-AE-10", true),
        ("K", "BR-IC-10", true),
        ("G", "BR-G-10", true),
        ("O", "BR-O-10", true),
        ("S", "BR-S-10", false),
        ("Z", "BR-Z-10", false),
        ("L", "BR-IG-10", false),
        ("M", "BR-IP-10", false),
    ];
    let reasons = [
        (None, None),
        (Some("Reverse charge"), None),
        (None, Some("VATEX-EU-AE")),
        (Some("Reverse charge"), Some("VATEX-EU-AE")),
        (Some(""), None),
        (None, Some("")),
    ];
    for xml in [S01, S10] {
        for (text, code) in reasons {
            for (category, id, needs) in categories {
                let given = text.is_some() || code.is_some();
                let broken = if given == needs { vec![] } else { vec![id] };
                let found = reason_rules(xml, category, text, code);
                assert_eq!(found, broken, "{category} {text:?} {code:?}");
            }
            // Not a category of EN 16931: for the check of the code list, not for these rules.
            assert_eq!(reason_rules(xml, "B", text, code), Vec::<String>::new());
        }
    }
}

#[test]
fn a_wrong_reason_names_the_group_and_its_category() {
    let mut inv = read(S01.as_bytes()).unwrap();
    inv.vat_breakdown[0].exemption_reason = Some("Reverse charge".to_owned());
    let mut second = inv.vat_breakdown[0].clone();
    second.category = "AE".to_owned();
    second.exemption_reason = None;
    inv.vat_breakdown.push(second);
    let finding = |rule, message: &str| Finding {
        rule,
        severity: Severity::Fatal,
        message: message.to_owned(),
        amounts: None,
        terms: vec!["BT-120", "BT-121", "BT-118"],
    };
    assert_eq!(
        rule(&inv, "BR-S-10"),
        [finding(
            "BR-S-10",
            "VAT breakdown 1: category S (standard rate) must not have a VAT exemption reason"
        )]
    );
    assert_eq!(
        rule(&inv, "BR-AE-10"),
        [finding(
            "BR-AE-10",
            "VAT breakdown 2: category AE (reverse charge) needs a VAT exemption reason, as text \
             or as a code"
        )]
    );
    // Software that writes every field: the user sees no reason, so the message says it is empty.
    inv.vat_breakdown[0].exemption_reason = Some(String::new());
    assert_eq!(
        rule(&inv, "BR-S-10")[0].message,
        "VAT breakdown 1: category S (standard rate) must not have a VAT exemption reason, not \
         even an empty one"
    );
}

// ---- the list of rules --------------------------------------------------------------------------

/// The list a user sees comes from the table that validate() runs, so a new rule is in it. That a
/// check reports only rules it lists is asserted in validate() itself, in every test here.
#[test]
fn rules_lists_every_rule_once_in_the_order_they_run() {
    let rules: Vec<_> = rules().collect();
    assert_eq!(rules.first(), Some(&"BR-CO-10"));
    assert!(rules.contains(&"BR-CO-25"), "{rules:?}");
    let mut once = rules.clone();
    once.sort_unstable();
    once.dedup();
    assert_eq!(once.len(), rules.len(), "{rules:?}");
}

// ---- BR-CO-17: the VAT amount of a rate ----------------------------------------------------------

/// The record of `xml` with one VAT group: its rate, taxable amount and VAT amount.
fn with_vat_group(xml: &str, rate: Option<&str>, taxable: &str, vat: &str) -> EInvoice {
    let mut inv = read(xml.as_bytes()).unwrap();
    inv.vat_breakdown.truncate(1);
    let group = &mut inv.vat_breakdown[0];
    group.rate = rate.map(dec);
    group.taxable_amount = dec(taxable);
    group.tax_amount = dec(vat);
    inv
}

/// CEN allows a difference of up to 1.00, the limit itself only in CII. obop warns from more than
/// 0.01, which CEN does not.
#[test]
fn br_co_17_vat_amount_is_taxable_amount_times_rate() {
    const OK: Option<Severity> = None;
    const WARN: Option<Severity> = Some(Severity::Warning);
    const FATAL: Option<Severity> = Some(Severity::Fatal);
    // (rate, taxable amount, VAT, UBL, CII)
    let cases = [
        (Some("19.00"), "1000.00", "190.00", OK, OK),
        (Some("19.00"), "1000.00", "190.01", OK, OK),
        (Some("19.00"), "1000.00", "189.99", OK, OK),
        (Some("19.00"), "1000.00", "190.02", WARN, WARN),
        (Some("19.00"), "1000.00", "190.99", WARN, WARN),
        (Some("19.00"), "1000.00", "191.00", FATAL, WARN),
        (Some("19.00"), "1000.00", "189.00", FATAL, WARN),
        (Some("19.00"), "1000.00", "191.01", FATAL, FATAL),
        // The product is rounded: 33.33 x 19% = 6.3327.
        (Some("19"), "33.33", "6.33", OK, OK),
        // CEN compares without the sign; obop expects the sign of the taxable amount.
        (Some("19.00"), "-1000.00", "-190.00", OK, OK),
        (Some("19.00"), "-1000.00", "190.00", WARN, WARN),
        // A rate that rounds to 0, or none: the VAT must round to 0.
        (Some("0.00"), "1000.00", "0.00", OK, OK),
        (Some("0.00"), "1000.00", "0.49", WARN, WARN),
        (Some("0.00"), "1000.00", "0.50", FATAL, FATAL),
        (Some("0.00"), "1000.00", "-0.50", WARN, WARN),
        (Some("0.00"), "1000.00", "-0.51", FATAL, FATAL),
        (Some("0.4"), "1000.00", "4.00", FATAL, FATAL),
        (Some("0.5"), "1000.00", "5.00", OK, OK),
        (None, "1000.00", "0.00", OK, OK),
        (None, "1000.00", "190.00", FATAL, FATAL),
    ];
    for (rate, taxable, vat, ubl, cii) in cases {
        for (syntax, xml, want) in [("UBL", S10, ubl), ("CII", S01, cii)] {
            let found = rule(&with_vat_group(xml, rate, taxable, vat), "BR-CO-17");
            let got: Vec<_> = found.iter().map(|f| f.severity).collect();
            let want: Vec<_> = want.into_iter().collect();
            assert_eq!(
                got, want,
                "{syntax}: {taxable} x {rate:?} = {vat}: {found:?}"
            );
        }
    }
}

/// CEN's Hungarian example gives its VAT in whole forints: 18678.60 as 18679.00.
#[test]
fn br_co_17_allows_whole_units_in_a_currency_without_cents() {
    let warns = |currency: &str, vat| {
        let mut inv = with_vat_group(S01, Some("27.00"), "69180.00", vat);
        inv.currency = currency.to_owned();
        let found = rule(&inv, "BR-CO-17");
        assert!(found.iter().all(|f| !f.is_fatal()), "{found:?}");
        !found.is_empty()
    };
    for currency in ["HUF", "JPY"] {
        assert!(!warns(currency, "18679.00"), "{currency}");
        // Rounded the wrong way, or not whole and off by more than 0.01.
        assert!(warns(currency, "18678.00"), "{currency}");
        assert!(warns(currency, "18678.70"), "{currency}");
    }
    // Half a unit is still a rounding.
    let mut half = with_vat_group(S01, Some("5.00"), "10.00", "1.00");
    assert_eq!(rule(&half, "BR-CO-17").len(), 1);
    half.currency = "JPY".to_owned();
    assert_eq!(rule(&half, "BR-CO-17"), vec![]);
    assert!(warns("EUR", "18679.00"));
}

#[test]
fn br_co_17_names_the_group_and_what_was_expected() {
    let mut inv = with_vat_group(S01, Some("19.00"), "1000.00", "190.00");
    let mut second = inv.vat_breakdown[0].clone();
    second.rate = Some(dec("7.00"));
    second.tax_amount = dec("190.00");
    inv.vat_breakdown.push(second);
    assert_eq!(
        rule(&inv, "BR-CO-17"),
        vec![Finding {
            rule: "BR-CO-17",
            severity: Severity::Fatal,
            message: "VAT breakdown 2: VAT is 190.00 but 1000.00 x 7.00% = 70.00".to_owned(),
            amounts: Some(Amounts {
                term: "BT-117",
                given: dec("190.00"),
                computed: dec("70.00"),
            }),
            terms: vec!["BT-117", "BT-116", "BT-119"],
        }]
    );
    let none = with_vat_group(S01, None, "1000.00", "190.00");
    assert_eq!(
        rule(&none, "BR-CO-17")[0].message,
        "VAT breakdown 1: VAT is 190.00 but there is no VAT rate"
    );
    let low = with_vat_group(S01, Some("0.4"), "1000.00", "4.00");
    assert_eq!(
        rule(&low, "BR-CO-17")[0].message,
        "VAT breakdown 1: VAT is 4.00 but the rate 0.4% rounds to 0, which allows no VAT"
    );
}

#[test]
fn br_co_17_that_cannot_be_computed_is_fatal_not_silent() {
    let inv = with_vat_group(S01, Some("19.00"), &"9".repeat(38), "1.00");
    let terms = ["BT-117", "BT-116", "BT-119"];
    assert_eq!(rule(&inv, "BR-CO-17"), vec![unchecked("BR-CO-17", &terms)]);
}

// ---- BR-CO-14: the VAT total is the sum of the VAT amounts per rate -------------------------------

/// The record of `xml` with these VAT amounts per rate and this VAT total.
fn with_vat_amounts(xml: &str, amounts: &[&str], total: Option<&str>) -> EInvoice {
    let mut inv = read(xml.as_bytes()).unwrap();
    let group = inv.vat_breakdown[0].clone();
    inv.vat_breakdown = amounts
        .iter()
        .map(|amount| VatGroup {
            tax_amount: dec(amount),
            ..group.clone()
        })
        .collect();
    inv.totals.vat_total = total.map(dec);
    inv
}

/// CEN rounds the sum and not the VAT total, and allows no difference. A missing VAT total is for
/// BR-CO-15.
#[test]
fn br_co_14_vat_total_is_the_sum_of_the_vat_amounts() {
    let cases: [(&[&str], Option<&str>, bool); 9] = [
        (&["190.00"], Some("190.00"), true),
        (&["190.00", "7.00"], Some("197.00"), true),
        (&["190.00", "-7.00"], Some("183.00"), true),
        (&["190.00", "7.00"], Some("197.01"), false),
        (&["190.00", "7.00"], Some("190.00"), false),
        (&["1.004", "1.004"], Some("2.01"), true),
        (&["1.004", "1.004"], Some("2.008"), false),
        (&["-1.005"], Some("-1.00"), true),
        (&["190.00"], None, true),
    ];
    for xml in [S01, S10] {
        for (amounts, total, holds) in cases {
            let found = rule(&with_vat_amounts(xml, amounts, total), "BR-CO-14");
            assert_eq!(found.is_empty(), holds, "{amounts:?} {total:?}: {found:?}");
        }
    }
    assert_eq!(
        rule(
            &with_vat_amounts(S01, &["190.00", "7.00"], Some("190.00")),
            "BR-CO-14"
        ),
        vec![Finding {
            rule: "BR-CO-14",
            severity: Severity::Fatal,
            message: "VAT total is 190.00 but the VAT amounts of 2 rates add up to 197.00"
                .to_owned(),
            amounts: Some(Amounts {
                term: "BT-110",
                given: dec("190.00"),
                computed: dec("197.00"),
            }),
            terms: vec!["BT-110", "BT-117"],
        }]
    );
}

/// With BT-6 equal to BT-5 a CII file has two VAT totals in the invoice currency, and CEN checks
/// both.
#[test]
fn br_co_14_checks_a_second_vat_total_in_the_invoice_currency() {
    let mut inv = with_vat_amounts(S01, &["190.00"], Some("190.00"));
    inv.totals.vat_total_accounting = Some(dec("2090.00"));
    inv.vat_accounting_currency = Some("SEK".to_owned());
    assert_eq!(rule(&inv, "BR-CO-14"), vec![]);
    inv.vat_accounting_currency = Some(inv.currency.clone());
    let found = rule(&inv, "BR-CO-14");
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].message,
        "VAT total is 2090.00 but the VAT amount of the only rate is 190.00"
    );
}

#[test]
fn br_co_14_that_cannot_be_computed_is_fatal_not_silent() {
    let large = "9".repeat(38);
    let inv = with_vat_amounts(S01, &[&large, &large], Some("1.00"));
    let terms = ["BT-110", "BT-117"];
    assert_eq!(rule(&inv, "BR-CO-14"), vec![unchecked("BR-CO-14", &terms)]);
}
