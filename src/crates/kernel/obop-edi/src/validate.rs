//! Validation of an e-invoice that was read: the business rules of EN 16931, one finding per
//! broken rule.
//!
//! [`read`](crate::read) only reads, so that a wrong invoice can still be shown to the person
//! who has to reject it. [`validate`] then lists every rule the record breaks, all at once, not
//! only the first. Rules that need only the record are checked here; the rules that need the
//! XML itself (schema, code lists) and the duplicate check are separate steps
//! (singhabhiav-21/obop#7).
//!
//! Rules checked so far: BR-CO-15.

use crate::model::EInvoice;
use obop_values::Decimal;
use std::fmt;

/// How serious a finding is. Every EN 16931 business rule is fatal: an invoice that breaks one
/// is refused. Warnings (some Peppol rules, a very large file) are shown but do not refuse it.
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

/// Every rule `invoice` breaks, in the order of the rules; empty when it breaks none.
pub fn validate(invoice: &EInvoice) -> Vec<Finding> {
    let mut out = Vec::new();
    br_co_15(invoice, &mut out);
    out
}

fn or_zero(v: Option<Decimal>) -> Decimal {
    v.unwrap_or(Decimal::zero(2))
}

/// BR-CO-15: total with VAT (BT-112) = total without VAT (BT-109) + total VAT (BT-110). A
/// missing BT-110 counts as zero. Values are compared, not their written scale.
fn br_co_15(inv: &EInvoice, out: &mut Vec<Finding>) {
    let t = &inv.totals;
    let vat = or_zero(t.vat_total);
    // An amount too large to add cannot be compared; the reader keeps amounts far below that.
    let Ok(computed) = t.without_vat.checked_add(vat) else {
        return;
    };
    if computed.compare(t.with_vat).is_eq() {
        return;
    }
    out.push(Finding {
        rule: "BR-CO-15",
        severity: Severity::Fatal,
        message: format!(
            "total with VAT is {} but net {} + VAT {} = {}",
            t.with_vat, t.without_vat, vat, computed
        ),
        amounts: Some(Amounts {
            term: "BT-112",
            given: t.with_vat,
            computed,
        }),
    });
}

#[cfg(test)]
#[path = "validate_tests.rs"]
mod tests;
