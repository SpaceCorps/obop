use super::*;
use crate::read;

const S01: &str = include_str!("../../../../testdata/e-invoices/own/01-valid-cii-one-line.xml");
const S05: &str = include_str!("../../../../testdata/e-invoices/own/05-error-wrong-total.xml");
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
    };
    assert_eq!(f.to_string(), "BR-CO-15: m");
    let w = Finding {
        severity: Severity::Warning,
        ..f
    };
    assert!(!w.is_fatal());
}
