//! Validation of an e-invoice that was read: the business rules of EN 16931, one finding per
//! broken rule.
//!
//! [`read`](crate::read) only reads, so that a wrong invoice can still be shown to the person
//! who has to reject it. [`validate`] then lists every rule the record breaks, all at once, not
//! only the first. Rules that need only the record are checked here; the rules that need the
//! XML itself (schema, code lists) and the duplicate check are separate steps
//! (singhabhiav-21/obop#7).
//!
//! [`rules`] lists the rules checked so far. BR-DEX-10 and BR-DEX-12 (XRechnung extension) need
//! the identifier and description of a third-party payment, which are not read yet.
//!
//! A rule that compares an amount of the invoice with a sum rounds the sum to two decimals
//! first and leaves the amount given as it is, like CEN's validation artefacts
//! (`round(sum * 100) div 100`). CEN's UBL and CII files differ in a few cases; each rule
//! follows the file of the invoice's syntax and says where they differ.
//!
//! A rule is never skipped. When its amounts are too large or too precise to compute with (a
//! `Decimal` holds 38 digits, and the reader accepts amounts that long), the rule is reported as
//! a fatal finding that says so.

use crate::model::{EInvoice, Syntax};
use obop_values::{Decimal, Round};
use std::fmt;

/// How serious a finding is. An EN 16931 business rule is fatal: an invoice that breaks one is
/// refused. Warnings (BR-CO-25, BR-CO-17 within CEN's limit, BR-CO-15 when a CII file did not add its VAT, BR-CO-16 in a CII
/// file of the XRechnung extension, some Peppol rules, a very large file) are shown but do not
/// refuse it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Fatal,
    Warning,
}

/// The two amounts of a rule that compares an amount of the invoice with one it computes, so
/// a screen can point at the wrong field and show both numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Amounts {
    /// The business term that holds the given amount, for example `BT-112`.
    pub term: &'static str,
    /// The amount the invoice gives.
    pub given: Decimal,
    /// The amount the rule computes from the other terms.
    pub computed: Decimal,
}

/// One broken rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The rule's identifier in its standard, for example `BR-CO-15`.
    pub rule: &'static str,
    pub severity: Severity,
    /// What is wrong, in English, with the numbers involved.
    pub message: String,
    /// The amounts compared, for a rule that compares two amounts.
    pub amounts: Option<Amounts>,
    /// The business terms the rule is about, the one at fault first, so a screen can highlight
    /// them: `BT-112`, `BT-109`, `BT-110` for BR-CO-15.
    pub terms: Vec<&'static str>,
}

impl Finding {
    /// Whether this finding refuses the invoice.
    pub fn is_fatal(&self) -> bool {
        self.severity == Severity::Fatal
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.rule, self.message)
    }
}

/// One check: it adds a finding for each rule of its own that the invoice breaks.
type Check = fn(&EInvoice, &mut Vec<Finding>);

/// Every check with the rules it can report, in the order they run. A new rule is added here and
/// nowhere else: [`validate`] runs this table and [`rules`] lists it.
const CHECKS: &[(&[&str], Check)] = &[
    (&["BR-CO-10"], br_co_10),
    (&["BR-CO-13"], br_co_13),
    (&["BR-CO-14"], br_co_14),
    (&["BR-CO-15"], br_co_15),
    (&["BR-CO-16", "BR-DEX-09"], amount_due),
    (
        &["BR-DEX-11", "BR-DEX-13", "BR-DEX-14"],
        third_party_payments,
    ),
    (&["BR-CO-17"], br_co_17),
    (
        &[
            "BR-S-10", "BR-Z-10", "BR-E-10", "BR-AE-10", "BR-IC-10", "BR-G-10", "BR-O-10",
            "BR-IG-10", "BR-IP-10",
        ],
        exemption_reason,
    ),
    (&["BR-CO-25"], br_co_25),
];

/// The rules that [`validate`] checks, in the order they run. BR-DEX rules apply only to a UBL
/// file of the XRechnung extension. The list grows with each rule added; a rule that is not in it
/// is not checked.
pub fn rules() -> impl Iterator<Item = &'static str> {
    CHECKS.iter().flat_map(|(rules, _)| rules.iter().copied())
}

/// Every rule `invoice` breaks, in the order of the rules; empty when it breaks none.
pub fn validate(invoice: &EInvoice) -> Vec<Finding> {
    let mut out = Vec::new();
    for (rules, check) in CHECKS {
        let before = out.len();
        check(invoice, &mut out);
        debug_assert!(
            out[before..].iter().all(|f| rules.contains(&f.rule)),
            "a check reported a rule that CHECKS does not list for it"
        );
    }
    out
}

fn or_zero(v: Option<Decimal>) -> Decimal {
    v.unwrap_or(Decimal::zero(2))
}

/// The message of a rule whose amounts cannot be computed with.
const UNCHECKED: &str = "amounts too large or too precise to check";

/// `x` rounded to two decimals as XPath `round(x * 100) div 100` does it: a tie goes toward
/// positive infinity (0.005 is 0.01, -0.005 is 0.00). `None` when that does not fit in a
/// `Decimal` (38 digits): the reader accepts amounts of up to 38 digits, and the fields of
/// `EInvoice` are public, so a caller must treat `None` as "cannot be checked", never as "holds".
fn round2(x: Decimal) -> Option<Decimal> {
    // floor(x + 0.005) at two decimals. `Round::Down` drops digits toward zero, which is the
    // floor for a positive number; a negative number that lost digits goes one cent lower.
    let shifted = x.checked_add(Decimal::new(5, 3)?).ok()?;
    let cut = shifted.rescale(2, Round::Down).ok()?;
    if cut.compare(shifted).is_gt() {
        cut.checked_sub(Decimal::new(1, 2)?).ok()
    } else {
        Some(cut)
    }
}

/// The finding, if any, of a rule that compares an amount the invoice gives with one computed
/// from other terms. `terms` are the rule's business terms, the one that holds `given` first.
///
/// `computed` is `None` when the arithmetic does not fit in a `Decimal`. The rule is then
/// reported as broken, with [`UNCHECKED`] as its message: a rule that cannot be computed is never
/// skipped, or a wrong invoice with very large or very precise amounts would pass as valid.
fn compare(
    out: &mut Vec<Finding>,
    rule: &'static str,
    terms: &[&'static str],
    given: Decimal,
    computed: Option<Decimal>,
    message: impl FnOnce(Decimal) -> String,
) {
    let (message, amounts) = match computed {
        Some(computed) if computed.compare(given).is_eq() => return,
        Some(computed) => (
            message(computed),
            Some(Amounts {
                term: terms[0],
                given,
                computed,
            }),
        ),
        None => (UNCHECKED.to_owned(), None),
    };
    out.push(Finding {
        rule,
        severity: Severity::Fatal,
        message,
        amounts,
        terms: terms.to_vec(),
    });
}

/// BR-CO-10: sum of line net amounts (BT-106) = the line net amounts (BT-131) added up, the sum
/// rounded to two decimals.
fn br_co_10(inv: &EInvoice, out: &mut Vec<Finding>) {
    let given = inv.totals.line_net_total;
    let computed = inv
        .lines
        .iter()
        .try_fold(Decimal::zero(0), |sum, line| {
            sum.checked_add(line.net_amount).ok()
        })
        .and_then(round2);
    compare(
        out,
        "BR-CO-10",
        &["BT-106", "BT-131"],
        given,
        computed,
        |computed| format!("sum of line net amounts is {given} but the lines add up to {computed}"),
    );
}

/// BR-CO-13: total without VAT (BT-109) = sum of line net amounts (BT-106) - document
/// allowances (BT-107) + document charges (BT-108), the sum rounded to two decimals. A missing
/// BT-107 or BT-108 counts as zero.
///
/// With neither BT-107 nor BT-108, CEN's UBL rule compares BT-109 with BT-106 as written, and its
/// CII rule rounds BT-106 first.
fn br_co_13(inv: &EInvoice, out: &mut Vec<Finding>) {
    let t = &inv.totals;
    let given = t.without_vat;
    let bare = t.allowance_total.is_none() && t.charge_total.is_none();
    let as_written = inv.format.syntax() == Syntax::Ubl || t.line_net_total.scale() <= 2;
    let computed = if bare && as_written {
        Some(t.line_net_total) // nothing to add or round, so nothing can overflow
    } else {
        sub(t.line_net_total, t.allowance_total)
            .and_then(|d| add(d, t.charge_total))
            .and_then(round2)
    };
    let (allowances, charges) = (or_zero(t.allowance_total), or_zero(t.charge_total));
    let terms = ["BT-109", "BT-106", "BT-107", "BT-108"];
    compare(out, "BR-CO-13", &terms, given, computed, |computed| {
        format!(
            "total without VAT is {given} but line total {} - allowances {allowances} + charges {charges} = {computed}",
            t.line_net_total
        )
    });
}

/// BR-CO-14: total VAT (BT-110) = sum of the VAT amounts of the VAT groups (BT-117), the sum
/// rounded to two decimals. A missing BT-110 is for BR-CO-15.
///
/// CEN's CII rule checks every VAT total in the invoice currency, so also a second one, when BT-6
/// equals BT-5. In UBL a second one is an error of BR-CO-15 already.
fn br_co_14(inv: &EInvoice, out: &mut Vec<Finding>) {
    let computed = inv
        .vat_breakdown
        .iter()
        .try_fold(Decimal::zero(2), |sum, group| {
            sum.checked_add(group.tax_amount).ok()
        })
        .and_then(round2);
    let second = inv.totals.vat_total_accounting.filter(|_| {
        inv.format.syntax() == Syntax::Cii
            && inv.vat_accounting_currency.as_ref() == Some(&inv.currency)
    });
    for given in [inv.totals.vat_total, second].into_iter().flatten() {
        compare(
            out,
            "BR-CO-14",
            &["BT-110", "BT-117"],
            given,
            computed,
            |computed| match inv.vat_breakdown.len() {
                1 => format!(
                    "VAT total is {given} but the VAT amount of the only rate is {computed}"
                ),
                n => format!(
                    "VAT total is {given} but the VAT amounts of {n} rates add up to {computed}"
                ),
            },
        );
    }
}

/// BR-CO-15: total with VAT (BT-112) = total without VAT (BT-109) + total VAT (BT-110), the sum
/// rounded to two decimals. Values are compared, not their written scale. The invoice has exactly
/// one VAT total in its currency (BT-5): BT-110, and a second one when BT-6 equals BT-5.
///
/// CEN's CII rule also holds when BT-112 equals BT-109 as written, whatever the VAT totals are.
/// When there is VAT to add, obop then gives a warning that CEN does not give.
fn br_co_15(inv: &EInvoice, out: &mut Vec<Finding>) {
    let t = &inv.totals;
    let given = t.with_vat;
    let vat = or_zero(t.vat_total);
    let cii = inv.format.syntax() == Syntax::Cii;
    let same_totals = cii && given.compare(t.without_vat).is_eq();
    if same_totals && vat.compare(Decimal::zero(2)).is_eq() {
        return;
    }

    let two = t.vat_total_accounting.is_some()
        && inv.vat_accounting_currency.as_ref() == Some(&inv.currency);
    let wrong_count = if two {
        Some("are two VAT totals")
    } else if t.vat_total.is_none() && !cii {
        Some("is no VAT total")
    } else {
        None
    };
    if let Some(count) = wrong_count.filter(|_| !same_totals) {
        out.push(Finding {
            rule: "BR-CO-15",
            severity: Severity::Fatal,
            message: format!("there {count} in the invoice currency {}", inv.currency),
            amounts: None,
            terms: vec!["BT-110", "BT-5"],
        });
        return;
    }

    let computed = match t.vat_total {
        Some(vat) => add(t.without_vat, Some(vat)).and_then(round2),
        None => Some(t.without_vat), // CII only, compared as written
    };
    let terms = ["BT-112", "BT-109", "BT-110"];
    let before = out.len();
    compare(out, "BR-CO-15", &terms, given, computed, |computed| {
        format!(
            "total with VAT is {given} but net {} + VAT {vat} = {computed}",
            t.without_vat
        )
    });
    if same_totals {
        for finding in &mut out[before..] {
            finding.severity = Severity::Warning;
        }
    }
}

/// `a - b` or `a + b`, where a missing `b` leaves `a` as it is, without arithmetic that could
/// overflow. `None` when the result does not fit.
fn sub(a: Decimal, b: Option<Decimal>) -> Option<Decimal> {
    b.map_or(Some(a), |b| a.checked_sub(b).ok())
}

fn add(a: Decimal, b: Option<Decimal>) -> Option<Decimal> {
    b.map_or(Some(a), |b| a.checked_add(b).ok())
}

/// The amount due (BT-115), by one of two rules.
///
/// BR-CO-16: BT-115 = total with VAT (BT-112) - paid amount (BT-113) + rounding amount (BT-114).
/// CEN's CII rule compares the amounts exactly. Its UBL rule rounds to two decimals, but only
/// where BT-113 or BT-114 is given, and with BT-114 it compares BT-115 - BT-114 with the rest.
///
/// BR-DEX-09 (KoSIT) takes its place in a UBL file of the XRechnung extension: third-party
/// payments (BT-DEX-002) are added, and both sides are always rounded.
///
/// In a CII file of that extension a mismatch is a warning. KoSIT defines no third-party payments
/// for CII, so the reader cannot see whether the difference is one; the user has to say. This is
/// more lenient than the official rules on purpose: BR-CO-16 is fatal in CEN's CII file, and
/// KoSIT replaces it only for UBL.
fn amount_due(inv: &EInvoice, out: &mut Vec<Finding>) {
    let t = &inv.totals;
    let given = t.due_payable;
    let ubl = inv.format.syntax() == Syntax::Ubl;
    let extension = inv.is_xrechnung_extension();
    let dex_09 = ubl && extension;
    let third_party = if dex_09 {
        t.third_party_payments
            .iter()
            .filter_map(|p| p.amount)
            .try_fold(Decimal::zero(2), |sum, amount| sum.checked_add(amount).ok())
    } else {
        None
    };

    // Both rules say BT-115 - BT-114 = BT-112 - BT-113 (+ payments). They differ in which side is
    // rounded.
    let round_if = |on: bool, x: Option<Decimal>| if on { x.and_then(round2) } else { x };
    let mut net = sub(t.with_vat, t.prepaid);
    if dex_09 {
        net = net.zip(third_party).and_then(|(n, s)| add(n, Some(s)));
    }
    let net = round_if(dex_09 || (ubl && t.prepaid.is_some()), net);
    let due = round_if(
        dex_09 || (ubl && t.rounding.is_some()),
        sub(given, t.rounding),
    );
    let holds = net.zip(due).map(|(n, d)| n.compare(d).is_eq());
    let computed = net.and_then(|n| add(n, t.rounding));
    if holds == Some(true) {
        return;
    }

    let mut rule = "BR-CO-16";
    let mut terms = vec!["BT-115", "BT-112", "BT-113", "BT-114"];
    if dex_09 {
        rule = "BR-DEX-09";
        terms.push("BT-DEX-002");
    }
    let mut finding = Finding {
        rule,
        severity: Severity::Fatal,
        message: UNCHECKED.to_owned(),
        amounts: None,
        terms,
    };
    if let (Some(_), Some(computed)) = (holds, computed) {
        let (paid, rounding) = (or_zero(t.prepaid), or_zero(t.rounding));
        let third_party =
            third_party.map_or(String::new(), |s| format!(" + third-party payments {s}"));
        finding.message = format!(
            "amount due is {given} but total with VAT {} - paid {paid} + rounding {rounding}{third_party} = {computed}",
            t.with_vat
        );
        finding.amounts = Some(Amounts {
            term: "BT-115",
            given,
            computed,
        });
        if computed.compare(given).is_eq() {
            // CEN's UBL rule with a rounding amount only: the side it rounds can never equal a
            // total with VAT of more than two decimals.
            finding.message = format!(
                "amount due {given} cannot be matched: total with VAT {} has more than two decimals",
                t.with_vat
            );
            finding.amounts = None;
        }
        if extension && !ubl {
            finding.severity = Severity::Warning;
            finding.message.push_str(
                "; this invoice uses the XRechnung extension, so check whether it collects a \
                 payment for another company",
            );
        }
    }
    out.push(finding);
}

/// BR-DEX-11, BR-DEX-13 and BR-DEX-14 (KoSIT, XRechnung extension): each third-party payment has an
/// amount (BT-DEX-002), of at most two decimals as written, in the invoice currency (BT-5). The
/// amount due adds up the amounts that are there, so without these rules a payment that cannot
/// count would go unnoticed. KoSIT checks these three for an invoice only; here a credit note with
/// such a payment is checked too.
fn third_party_payments(inv: &EInvoice, out: &mut Vec<Finding>) {
    for (i, payment) in inv.totals.third_party_payments.iter().enumerate() {
        let n = i + 1;
        let mut fatal = |rule, message, terms| {
            out.push(Finding {
                rule,
                severity: Severity::Fatal,
                message,
                amounts: None,
                terms,
            });
        };
        match payment.amount {
            None => fatal(
                "BR-DEX-11",
                format!("third-party payment {n} has no amount"),
                vec!["BT-DEX-002"],
            ),
            Some(amount) if amount.scale() > 2 => fatal(
                "BR-DEX-13",
                format!("third-party payment {n} is {amount}, with more than two decimals"),
                vec!["BT-DEX-002"],
            ),
            Some(_) => {}
        }
        let currency = match payment.currency.as_deref() {
            Some(currency) if currency == inv.currency => continue,
            Some(currency) => format!(
                "is in {currency} but the invoice currency is {}",
                inv.currency
            ),
            None => "has no currency".to_owned(),
        };
        fatal(
            "BR-DEX-14",
            format!("third-party payment {n} {currency}"),
            vec!["BT-DEX-002", "BT-5"],
        );
    }
}

/// Whether XPath's `round(x)` is 0: x is at least -0.5 and less than 0.5.
fn rounds_to_zero(x: Decimal) -> bool {
    let half = Decimal::new(5, 1).expect("0.5 is a decimal");
    x.compare(half).is_lt() && x.compare(half.negated()).is_ge()
}

/// Whether amounts in this currency are written without cents: the currencies without a minor unit
/// in ISO 4217, and the forint, whose fillér is no longer in use.
fn without_cents(currency: &str) -> bool {
    matches!(
        currency,
        "BIF"
            | "CLP"
            | "DJF"
            | "GNF"
            | "HUF"
            | "ISK"
            | "JPY"
            | "KMF"
            | "KRW"
            | "PYG"
            | "RWF"
            | "UGX"
            | "UYI"
            | "VND"
            | "VUV"
            | "XAF"
            | "XOF"
            | "XPF"
    )
}

/// Whether x is a whole number, whatever its written scale.
fn is_whole(x: Decimal) -> bool {
    x.to_string()
        .split_once('.')
        .is_none_or(|(_, decimals)| decimals.bytes().all(|b| b == b'0'))
}

/// BR-CO-17: the VAT amount of each VAT group (BT-117) = its taxable amount (BT-116) x its rate
/// (BT-119) / 100, rounded to two decimals.
///
/// CEN compares the amounts without their sign and allows a difference of less than 1.00 in UBL,
/// and of up to 1.00 in CII. At a rate that rounds to 0, or without a rate, the VAT amount must
/// round to 0. Within these limits obop gives a warning from a difference of more than 0.01, with
/// the sign, which CEN does not. A whole amount in a currency without cents may differ by 0.50.
fn br_co_17(inv: &EInvoice, out: &mut Vec<Finding>) {
    let zero = Decimal::zero(2);
    let is_negative = |x: Decimal| x.compare(zero).is_lt();
    let abs = |x: Decimal| if is_negative(x) { x.negated() } else { x };
    for (i, group) in inv.vat_breakdown.iter().enumerate() {
        let (taxable, vat) = (group.taxable_amount, group.tax_amount);
        let rate = or_zero(group.rate);
        // Of the amount without its sign, as in CEN's rule.
        let product = if rate.compare(zero).is_eq() {
            Some(zero)
        } else {
            Decimal::new(1, 2)
                .and_then(|percent| rate.checked_mul(percent).ok())
                .and_then(|rate| abs(taxable).checked_mul(rate).ok())
                .and_then(round2)
        };
        let difference = product.and_then(|p| abs(vat).checked_sub(p).ok()).map(abs);
        let mut finding = Finding {
            rule: "BR-CO-17",
            severity: Severity::Fatal,
            message: UNCHECKED.to_owned(),
            amounts: None,
            terms: vec!["BT-117", "BT-116", "BT-119"],
        };
        if let (Some(product), Some(difference)) = (product, difference) {
            let computed = if is_negative(taxable) {
                product.negated()
            } else {
                product
            };
            // 0.01, or half a unit for a whole amount in a currency without cents.
            let slack = if without_cents(&inv.currency) && is_whole(vat) {
                Decimal::new(5, 1)
            } else {
                Decimal::new(1, 2)
            }
            .expect("0.5 and 0.01 are decimals");
            // The difference with the sign. Too large to compute is more than that.
            let close = vat
                .checked_sub(computed)
                .is_ok_and(|d| abs(d).compare(slack).is_le());
            let to_limit = difference.compare(Decimal::new(1, 0).expect("1 is a decimal"));
            let low_rate = rounds_to_zero(rate);
            let accepted = if low_rate {
                rounds_to_zero(vat)
            } else if inv.format.syntax() == Syntax::Ubl {
                to_limit.is_lt()
            } else {
                to_limit.is_le()
            };
            if accepted && close {
                continue;
            }
            if accepted {
                finding.severity = Severity::Warning;
            }
            finding.amounts = Some(Amounts {
                term: "BT-117",
                given: vat,
                computed,
            });
            let why = match group.rate {
                None => "there is no VAT rate".to_owned(),
                Some(rate) if close => {
                    finding.amounts = None; // right by the sum, and still refused by CEN
                    format!("the rate {rate}% rounds to 0, which allows no VAT")
                }
                Some(rate) => format!("{taxable} x {rate}% = {computed}"),
            };
            finding.message = format!("VAT breakdown {}: VAT is {vat} but {why}", i + 1);
        }
        out.push(finding);
    }
}

/// BR-S-10 and the same rule of the other VAT categories: a VAT group without VAT says why, as text
/// (BT-120) or as a code (BT-121). The standard rate, the zero rate, IGIC and IPSI must not have a
/// reason.
///
/// As in CEN's rule an empty element counts as a reason, and what the text says is not checked. A
/// category that EN 16931 does not have is for the check of the code list. CEN's CII file has the
/// names of the rules for IGIC and IPSI the other way round; obop uses those of its UBL file.
fn exemption_reason(inv: &EInvoice, out: &mut Vec<Finding>) {
    for (i, group) in inv.vat_breakdown.iter().enumerate() {
        let (rule, name, needed) = match group.category.as_str() {
            "S" => ("BR-S-10", "standard rate", false),
            "Z" => ("BR-Z-10", "zero rate", false),
            "E" => ("BR-E-10", "exempt from VAT", true),
            "AE" => ("BR-AE-10", "reverse charge", true),
            "K" => ("BR-IC-10", "intra-community supply", true),
            "G" => ("BR-G-10", "export outside the EU", true),
            "O" => ("BR-O-10", "not subject to VAT", true),
            "L" => ("BR-IG-10", "IGIC", false),
            "M" => ("BR-IP-10", "IPSI", false),
            _ => continue,
        };
        let reasons = [&group.exemption_reason, &group.exemption_reason_code];
        let given = reasons.iter().any(|reason| reason.is_some());
        if given == needed {
            continue;
        }
        let problem = if needed {
            "needs a VAT exemption reason, as text or as a code"
        } else if reasons.into_iter().flatten().all(String::is_empty) {
            "must not have a VAT exemption reason, not even an empty one"
        } else {
            "must not have a VAT exemption reason"
        };
        out.push(Finding {
            rule,
            severity: Severity::Fatal,
            message: format!(
                "VAT breakdown {}: category {} ({name}) {problem}",
                i + 1,
                group.category
            ),
            amounts: None,
            terms: vec!["BT-120", "BT-121", "BT-118"],
        });
    }
}

/// BR-CO-25: when the amount due (BT-115) is positive, a payment due date (BT-9) or payment
/// terms (BT-20) is present. The reader keeps blank terms as absent, so blank terms do not count.
///
/// A warning, not fatal: the rule is in the EN 16931 text, but CEN removed it from its own
/// validation artefacts in April 2026 (ConnectingEurope/eInvoicing-EN16931 #232, #477; not in
/// 1.3.17), and one CEN example credit note breaks it. obop shows it and does not refuse.
fn br_co_25(inv: &EInvoice, out: &mut Vec<Finding>) {
    let positive = inv.totals.due_payable.compare(Decimal::zero(0)).is_gt();
    if !positive || inv.due_date.is_some() || inv.payment_terms.is_some() {
        return;
    }
    out.push(Finding {
        rule: "BR-CO-25",
        severity: Severity::Warning,
        message: "an amount is due but there is neither a due date nor payment terms".to_owned(),
        amounts: None,
        terms: vec!["BT-115", "BT-9", "BT-20"],
    });
}

#[cfg(test)]
#[path = "validate_tests.rs"]
mod tests;
