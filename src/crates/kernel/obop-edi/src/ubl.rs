//! The OASIS UBL 2.1 syntax, `Invoice` and `CreditNote`, as EN 16931-3-2 maps the business
//! terms onto it. Paths below are written with the usual prefixes for readability; the code
//! matches namespace URIs.

use roxmltree::Node;

use crate::error::ReadError;
use crate::model::{
    Date, EInvoice, Format, Line, Party, Syntax, ThirdPartyPayment, Totals, VatGroup,
    is_xrechnung_extension,
};
use crate::vat_totals::{BT110, vat_totals};
use crate::xml::{
    Ns, child, child_in, children, opt_decimal, opt_text, opt_text_or_empty, path, req_decimal,
    req_text,
};

/// The root namespace of a UBL invoice.
pub(crate) const INVOICE_NS: Ns = "urn:oasis:names:specification:ubl:schema:xsd:Invoice-2";
/// The root namespace of a UBL credit note.
pub(crate) const CREDIT_NOTE_NS: Ns = "urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2";
/// `cbc`: values.
const CBC: Ns = "urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2";
/// `cac`: groups of values.
const CAC: Ns = "urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2";

const BT1: &str = "BT-1 invoice number";
const BT2: &str = "BT-2 issue date";
const BT3: &str = "BT-3 invoice type code";
const BT5: &str = "BT-5 invoice currency code";
const BT6: &str = "BT-6 VAT accounting currency code";
const BT9: &str = "BT-9 payment due date";
const BT10: &str = "BT-10 buyer reference";
const BT20: &str = "BT-20 payment terms";
const BT24: &str = "BT-24 specification identifier";
const BT25: &str = "BT-25 preceding invoice reference";

/// What differs between the two UBL documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Invoice,
    CreditNote,
}

impl Kind {
    /// The kind of a root element `{ns}name`, if it is a UBL invoice or credit note.
    pub(crate) fn of_root(ns: &str, name: &str) -> Option<Self> {
        match (ns, name) {
            (INVOICE_NS, "Invoice") => Some(Self::Invoice),
            (CREDIT_NOTE_NS, "CreditNote") => Some(Self::CreditNote),
            _ => None,
        }
    }

    fn type_code(self) -> &'static str {
        match self {
            Self::Invoice => "InvoiceTypeCode",
            Self::CreditNote => "CreditNoteTypeCode",
        }
    }

    fn line(self) -> &'static str {
        match self {
            Self::Invoice => "InvoiceLine",
            Self::CreditNote => "CreditNoteLine",
        }
    }

    fn quantity(self) -> &'static str {
        match self {
            Self::Invoice => "InvoicedQuantity",
            Self::CreditNote => "CreditedQuantity",
        }
    }
}

/// Read a document whose root is `Invoice` or `CreditNote` of UBL 2.1.
pub(crate) fn read(root: Node<'_, '_>, kind: Kind) -> Result<EInvoice, ReadError> {
    let get = |name, term| child(root, CBC, name, term);

    let specification = req_text(get("CustomizationID", BT24)?, BT24)?;
    let format = Format::detect(Syntax::Ubl, &specification).ok_or_else(|| {
        ReadError::invalid(
            BT24,
            &specification,
            "not an EN 16931 specification identifier",
        )
    })?;

    let number = req_text(get("ID", BT1)?, BT1)?;
    let type_code = req_text(get(kind.type_code(), BT3)?, BT3)?;
    let issue_date = date(get("IssueDate", BT2)?, BT2)?.ok_or_else(|| ReadError::missing(BT2))?;
    let currency = req_text(get("DocumentCurrencyCode", BT5)?, BT5)?;
    let vat_accounting_currency = opt_text(get("TaxCurrencyCode", BT6)?, BT6)?;
    let buyer_reference = opt_text(get("BuyerReference", BT10)?, BT10)?;
    let due_date = match kind {
        Kind::Invoice => date(get("DueDate", BT9)?, BT9)?,
        Kind::CreditNote => credit_note_due_date(root)?,
    };

    let terms = child(root, CAC, "PaymentTerms", BT20)?;
    let payment_terms = opt_text(child_in(terms, CBC, "Note", BT20)?, BT20)?;

    // BG-3 may repeat; the first reference is kept (see `EInvoice::preceding_invoice`). When it
    // names no invoice (only a credit note, for example) the file is refused on purpose: BR-55 and
    // UBL-SR-07 of CEN's artefacts (1.3.17, both fatal) ask for an InvoiceDocumentReference with an
    // ID in every BillingReference. Later references are not looked at.
    let first_reference = children(root, CAC, "BillingReference").next();
    let preceding_invoice = match first_reference {
        Some(r) => {
            let doc = child(r, CAC, "InvoiceDocumentReference", BT25)?;
            Some(req_text(child_in(doc, CBC, "ID", BT25)?, BT25)?)
        }
        None => None,
    };

    let seller = party(
        path(
            root,
            CAC,
            &["AccountingSupplierParty", "Party"],
            "BG-4 seller",
        )?,
        "BT-27 seller name",
        "BT-31 seller VAT identifier",
    )?;
    let buyer = party(
        path(
            root,
            CAC,
            &["AccountingCustomerParty", "Party"],
            "BG-7 buyer",
        )?,
        "BT-44 buyer name",
        "BT-48 buyer VAT identifier",
    )?;

    let vat_breakdown = vat_breakdown(root, &currency)?;

    let mut totals = totals(root, &currency, vat_accounting_currency.as_deref())?;
    if is_xrechnung_extension(&specification) {
        totals.third_party_payments = third_party_payments(root)?;
    }

    let lines = children(root, CAC, kind.line())
        .enumerate()
        .map(|(i, l)| line(l, kind, i + 1))
        .collect::<Result<Vec<_>, _>>()?;
    if lines.is_empty() {
        return Err(ReadError::missing("BG-25 invoice line"));
    }

    Ok(EInvoice {
        format,
        specification,
        type_code,
        number,
        issue_date,
        due_date,
        currency,
        vat_accounting_currency,
        buyer_reference,
        payment_terms,
        preceding_invoice,
        seller,
        buyer,
        lines,
        vat_breakdown,
        totals,
    })
}

/// `YYYY-MM-DD` in an optional element.
fn date(node: Option<Node<'_, '_>>, term: &str) -> Result<Option<Date>, ReadError> {
    let Some(value) = opt_text(node, term)? else {
        return Ok(None);
    };
    Date::parse_iso(&value)
        .map(Some)
        .map_err(|why| ReadError::invalid(term, value, why))
}

/// A credit note has no `cbc:DueDate`; BT-9 is `cac:PaymentMeans/cbc:PaymentDueDate`.
/// `cac:PaymentMeans` may repeat (BG-16); they must not name different dates.
fn credit_note_due_date(root: Node<'_, '_>) -> Result<Option<Date>, ReadError> {
    let mut found: Option<Date> = None;
    for means in children(root, CAC, "PaymentMeans") {
        let Some(d) = date(child(means, CBC, "PaymentDueDate", BT9)?, BT9)? else {
            continue;
        };
        if found.is_some_and(|f| f != d) {
            return Err(ReadError::invalid(
                BT9,
                d.to_string(),
                "the payment means name different due dates",
            ));
        }
        found = Some(d);
    }
    Ok(found)
}

/// BG-4 or BG-7 from `cac:Party`: `cac:PartyLegalEntity/cbc:RegistrationName` and the VAT id,
/// the `cac:PartyTaxScheme/cbc:CompanyID` whose `cac:TaxScheme/cbc:ID` is `VAT` (another
/// scheme is a tax registration that is not a VAT id).
fn party(node: Option<Node<'_, '_>>, name_term: &str, vat_term: &str) -> Result<Party, ReadError> {
    let Some(node) = node else {
        return Err(ReadError::missing(name_term));
    };
    let legal = child(node, CAC, "PartyLegalEntity", name_term)?;
    let name = req_text(
        child_in(legal, CBC, "RegistrationName", name_term)?,
        name_term,
    )?;
    let mut vat_id = None;
    for scheme in children(node, CAC, "PartyTaxScheme") {
        let tax_scheme = child(scheme, CAC, "TaxScheme", vat_term)?;
        let scheme_id = opt_text(child_in(tax_scheme, CBC, "ID", vat_term)?, vat_term)?;
        if scheme_id.as_deref() != Some("VAT") {
            continue;
        }
        let value = req_text(child(scheme, CBC, "CompanyID", vat_term)?, vat_term)?;
        if vat_id.is_some() {
            return Err(ReadError::invalid(
                vat_term,
                value,
                "appears more than once",
            ));
        }
        vat_id = Some(value);
    }
    Ok(Party { name, vat_id })
}

/// BG-23, the VAT breakdown. It belongs to the VAT total in the invoice currency (BT-110).
///
/// The total in the accounting currency (BT-111) may list VAT per rate too. That list is not
/// read, and one with converted amounts is refused: CEN compares every group with the invoice
/// lines (BR-S-08 and the same rule of the other categories).
fn vat_breakdown(root: Node<'_, '_>, currency: &str) -> Result<Vec<VatGroup>, ReadError> {
    let currency_of = |total: Node<'_, '_>| {
        children(total, CBC, "TaxAmount")
            .next()
            .and_then(|amount| amount.attribute("currencyID"))
            .unwrap_or(currency)
            .to_owned()
    };
    let mut own: Option<Vec<VatGroup>> = None;
    let mut others = Vec::new();
    let mut n = 0;
    for total in children(root, CAC, "TaxTotal") {
        let id = currency_of(total);
        let mut groups = Vec::new();
        for subtotal in children(total, CAC, "TaxSubtotal") {
            n += 1;
            groups.push(vat_group(subtotal, n)?);
        }
        if own.is_none() && id == currency {
            own = Some(groups);
        } else {
            others.extend(groups.into_iter().map(|group| (id.clone(), group)));
        }
    }
    let own = own.unwrap_or_default();
    if own.is_empty() {
        return Err(ReadError::missing(format!(
            "BG-23 VAT breakdown in the invoice currency {currency}"
        )));
    }
    // CEN allows less than 1.00 between a group and the lines, so two groups that it accepts
    // differ by less than 2.00.
    let near = |a: obop_values::Decimal, b: obop_values::Decimal| {
        let two = obop_values::Decimal::new(2, 0).expect("2 is a decimal");
        a.checked_sub(b)
            .is_ok_and(|d| d.compare(two).is_lt() && d.compare(two.negated()).is_gt())
    };
    // A second list in the invoice currency is one VAT total too many, which is for validate().
    for (id, group) in others.into_iter().filter(|(id, _)| id != currency) {
        let same = own
            .iter()
            .any(|g| g.category == group.category && near(g.taxable_amount, group.taxable_amount));
        if !same {
            return Err(ReadError::invalid(
                "BG-23 VAT breakdown",
                group.taxable_amount.to_string(),
                format!(
                    "it belongs to the VAT total in {id}; VAT per rate must be in the invoice \
                     currency {currency}"
                ),
            ));
        }
    }
    Ok(own)
}

/// BG-23 from `cac:TaxTotal/cac:TaxSubtotal`; `n` counts from 1.
fn vat_group(node: Node<'_, '_>, n: usize) -> Result<VatGroup, ReadError> {
    let bt116 = format!("BT-116 taxable amount (VAT breakdown {n})");
    let bt117 = format!("BT-117 VAT amount (VAT breakdown {n})");
    let bt118 = format!("BT-118 VAT category code (VAT breakdown {n})");
    let bt119 = format!("BT-119 VAT rate (VAT breakdown {n})");
    let bt120 = format!("BT-120 VAT exemption reason text (VAT breakdown {n})");
    let bt121 = format!("BT-121 VAT exemption reason code (VAT breakdown {n})");
    let category = child(node, CAC, "TaxCategory", &bt118)?;
    Ok(VatGroup {
        category: req_text(child_in(category, CBC, "ID", &bt118)?, &bt118)?,
        rate: opt_decimal(child_in(category, CBC, "Percent", &bt119)?, &bt119)?,
        taxable_amount: req_decimal(child(node, CBC, "TaxableAmount", &bt116)?, &bt116)?,
        tax_amount: req_decimal(child(node, CBC, "TaxAmount", &bt117)?, &bt117)?,
        exemption_reason: opt_text_or_empty(
            child_in(category, CBC, "TaxExemptionReason", &bt120)?,
            &bt120,
        )?,
        exemption_reason_code: opt_text_or_empty(
            child_in(category, CBC, "TaxExemptionReasonCode", &bt121)?,
            &bt121,
        )?,
    })
}

/// BG-22 from `cac:LegalMonetaryTotal`, and BT-110 and BT-111 from `cac:TaxTotal/cbc:TaxAmount`.
fn totals(
    root: Node<'_, '_>,
    currency: &str,
    vat_currency: Option<&str>,
) -> Result<Totals, ReadError> {
    const BT106: &str = "BT-106 sum of line net amounts";
    const BT107: &str = "BT-107 sum of allowances";
    const BT108: &str = "BT-108 sum of charges";
    const BT109: &str = "BT-109 total without VAT";
    const BT112: &str = "BT-112 total with VAT";
    const BT113: &str = "BT-113 paid amount";
    const BT114: &str = "BT-114 rounding amount";
    const BT115: &str = "BT-115 amount due for payment";

    // cac:TaxTotal repeats, once for BT-110 and once for BT-111; see `vat_totals`.
    let mut amounts = Vec::new();
    for total in children(root, CAC, "TaxTotal") {
        amounts.extend(child(total, CBC, "TaxAmount", BT110)?);
    }
    let (vat_total, vat_total_accounting) = vat_totals(amounts, currency, vat_currency)?;

    let Some(node) = child(root, CAC, "LegalMonetaryTotal", BT106)? else {
        return Err(ReadError::missing(BT106));
    };
    let get = |name, term| child(node, CBC, name, term);
    Ok(Totals {
        line_net_total: req_decimal(get("LineExtensionAmount", BT106)?, BT106)?,
        allowance_total: opt_decimal(get("AllowanceTotalAmount", BT107)?, BT107)?,
        charge_total: opt_decimal(get("ChargeTotalAmount", BT108)?, BT108)?,
        without_vat: req_decimal(get("TaxExclusiveAmount", BT109)?, BT109)?,
        vat_total,
        vat_total_accounting,
        with_vat: req_decimal(get("TaxInclusiveAmount", BT112)?, BT112)?,
        prepaid: opt_decimal(get("PrepaidAmount", BT113)?, BT113)?,
        rounding: opt_decimal(get("PayableRoundingAmount", BT114)?, BT114)?,
        third_party_payments: Vec::new(),
        due_payable: req_decimal(get("PayableAmount", BT115)?, BT115)?,
    })
}

/// BG-DEX-09 from each `cac:PrepaidPayment` of an XRechnung extension file. A missing amount or
/// another currency than the invoice's breaks a rule (BR-DEX-11, BR-DEX-14) and is read as it is.
fn third_party_payments(root: Node<'_, '_>) -> Result<Vec<ThirdPartyPayment>, ReadError> {
    children(root, CAC, "PrepaidPayment")
        .enumerate()
        .map(|(i, payment)| {
            let term = format!("BT-DEX-002 third party payment amount (payment {})", i + 1);
            let node = child(payment, CBC, "PaidAmount", &term)?;
            Ok(ThirdPartyPayment {
                amount: opt_decimal(node, &term)?,
                currency: node
                    .and_then(|n| n.attribute("currencyID"))
                    .filter(|id| !id.trim().is_empty())
                    .map(str::to_owned),
            })
        })
        .collect()
}

/// BG-25 from `cac:InvoiceLine` or `cac:CreditNoteLine`; `n` counts from 1 in file order.
fn line(node: Node<'_, '_>, kind: Kind, n: usize) -> Result<Line, ReadError> {
    let bt126 = format!("BT-126 line identifier (line {n})");
    let bt129 = format!("BT-129 invoiced quantity (line {n})");
    let bt130 = format!("BT-130 unit of measure code (line {n})");
    let bt131 = format!("BT-131 line net amount (line {n})");
    let bt146 = format!("BT-146 item net price (line {n})");
    let bt149 = format!("BT-149 item price base quantity (line {n})");
    let bt151 = format!("BT-151 VAT category code (line {n})");
    let bt152 = format!("BT-152 VAT rate (line {n})");
    let bt153 = format!("BT-153 item name (line {n})");

    let quantity_node = child(node, CBC, kind.quantity(), &bt129)?;
    let quantity = req_decimal(quantity_node, &bt129)?;
    let unit_code = quantity_node
        .and_then(|q| q.attribute("unitCode"))
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| ReadError::missing(&bt130))?
        .to_owned();

    let item = child(node, CAC, "Item", &bt153)?;
    let tax = child_in(item, CAC, "ClassifiedTaxCategory", &bt151)?;
    let price = child(node, CAC, "Price", &bt146)?;

    Ok(Line {
        id: req_text(child(node, CBC, "ID", &bt126)?, &bt126)?,
        name: req_text(child_in(item, CBC, "Name", &bt153)?, &bt153)?,
        quantity,
        unit_code,
        net_price: req_decimal(child_in(price, CBC, "PriceAmount", &bt146)?, &bt146)?,
        price_base_quantity: opt_decimal(child_in(price, CBC, "BaseQuantity", &bt149)?, &bt149)?,
        net_amount: req_decimal(child(node, CBC, "LineExtensionAmount", &bt131)?, &bt131)?,
        vat_category: req_text(child_in(tax, CBC, "ID", &bt151)?, &bt151)?,
        vat_rate: opt_decimal(child_in(tax, CBC, "Percent", &bt152)?, &bt152)?,
    })
}
