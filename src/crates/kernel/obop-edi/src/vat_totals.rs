//! Which VAT total is BT-110 and which is BT-111, the same rule for CII and UBL.
//!
//! A file gives its VAT total once in the invoice currency (BT-5) and, when it names a VAT
//! accounting currency (BT-6), once more in that currency. The totals carry a `currencyID`, but
//! EN 16931 lets BT-6 equal BT-5, and then the currency cannot tell them apart: the first is
//! BT-110 and the second BT-111, in file order. Whether BT-6 may equal BT-5 is a business rule
//! (PEPPOL-EN16931-R005 forbids it), so it is left to validation.

use obop_values::Decimal;
use roxmltree::Node;

use crate::error::ReadError;
use crate::xml::opt_decimal;

pub(crate) const BT110: &str = "BT-110 total VAT amount";
pub(crate) const BT111: &str = "BT-111 total VAT amount in accounting currency";

/// BT-110 and BT-111 from the VAT total elements in file order (`cbc:TaxAmount` of each
/// `cac:TaxTotal`, or each `ram:TaxTotalAmount`), given BT-5 `currency` and BT-6
/// `vat_currency`.
///
/// - No BT-6: a total in BT-5, or without `currencyID`, is BT-110; one in any other currency is
///   BT-111.
/// - BT-6 equal to BT-5: the first total is BT-110 and the second BT-111.
/// - BT-6 different from BT-5: a total in BT-5, or without `currencyID`, is BT-110; one in BT-6
///   is BT-111.
///
/// With BT-6 given, a total in a third currency is refused: read as BT-111 it would be an
/// amount whose currency contradicts BT-6. A term met twice is refused, as everywhere.
pub(crate) fn vat_totals<'a, 'i: 'a>(
    amounts: impl IntoIterator<Item = Node<'a, 'i>>,
    currency: &str,
    vat_currency: Option<&str>,
) -> Result<(Option<Decimal>, Option<Decimal>), ReadError> {
    let (mut vat_total, mut vat_total_accounting) = (None, None);
    for amount in amounts {
        let id = amount.attribute("currencyID");
        let in_invoice_currency = id.is_none_or(|c| c == currency);
        let in_accounting_currency = id.is_some_and(|c| Some(c) == vat_currency);
        let accounting = match vat_currency {
            None => !in_invoice_currency,
            // BT-6 equals BT-5: the order decides.
            Some(v) if v == currency && in_invoice_currency => vat_total.is_some(),
            Some(_) if in_invoice_currency => false,
            Some(_) if in_accounting_currency => true,
            Some(v) => {
                let shown = amount.text().unwrap_or_default().trim();
                let reason = format!(
                    "its currency {} is neither the invoice currency {currency} nor the VAT \
                     accounting currency {v}",
                    id.unwrap_or_default()
                );
                return Err(ReadError::invalid(BT111, shown, reason));
            }
        };
        let (slot, term) = if accounting {
            (&mut vat_total_accounting, BT111)
        } else {
            (&mut vat_total, BT110)
        };
        let value = opt_decimal(Some(amount), term)?;
        if slot.is_some() {
            let shown = value.map(|v| v.to_string()).unwrap_or_default();
            return Err(ReadError::invalid(term, shown, "appears more than once"));
        }
        *slot = value;
    }
    Ok((vat_total, vat_total_accounting))
}
