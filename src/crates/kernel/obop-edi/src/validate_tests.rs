use super::*;
use crate::model::{Date, EInvoice};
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
    assert_eq!(validate(&inv), vec![]);
    inv.totals.with_vat = dec("1.00");
    let f = validate(&inv);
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
    assert_eq!(validate(&inv), vec![]);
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
    // 05 breaks BR-CO-15; a wrong BT-106 also breaks BR-CO-10.
    let mut inv = read(S05.as_bytes()).unwrap();
    inv.totals.line_net_total = dec("1.00");
    let rules: Vec<&str> = validate(&inv).iter().map(|f| f.rule).collect();
    assert_eq!(rules, ["BR-CO-10", "BR-CO-15"]);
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
        validate(&read(xml.as_bytes()).unwrap())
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
