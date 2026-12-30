//! The UN/CEFACT Cross Industry Invoice D16B syntax (CII), as EN 16931-3-3 maps the business
//! terms onto it. Paths below are written with the usual prefixes for readability; the code
//! matches namespace URIs.

use roxmltree::Node;

use crate::error::ReadError;
use crate::model::{Date, EInvoice, Format, Line, Party, Syntax, Totals, VatGroup};
use crate::vat_totals::vat_totals;
use crate::xml::{
    Ns, child, child_in, children, opt_decimal, opt_text, opt_text_or_empty, path, req_decimal,
    req_text, text,
};

/// `rsm`: the root and its first-level parts.
pub(crate) const RSM: Ns = "urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100";
/// `ram`: everything below them.
const RAM: Ns =
    "urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100";
/// `udt`: the date string.
const UDT: Ns = "urn:un:unece:uncefact:data:standard:UnqualifiedDataType:100";

/// The local name of the root element.
pub(crate) const ROOT: &str = "CrossIndustryInvoice";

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

/// Read a document whose root is `rsm:CrossIndustryInvoice`.
pub(crate) fn read(root: Node<'_, '_>) -> Result<EInvoice, ReadError> {
    // rsm:ExchangedDocumentContext/ram:GuidelineSpecifiedDocumentContextParameter/ram:ID
    let context = child(root, RSM, "ExchangedDocumentContext", BT24)?;
    let guideline = child_in(
        context,
        RAM,
        "GuidelineSpecifiedDocumentContextParameter",
        BT24,
    )?;
    let specification = req_text(child_in(guideline, RAM, "ID", BT24)?, BT24)?;
    let format = Format::detect(Syntax::Cii, &specification).ok_or_else(|| {
        ReadError::invalid(
            BT24,
            &specification,
            "not an EN 16931 specification identifier",
        )
    })?;

    // rsm:ExchangedDocument: BT-1, BT-3, BT-2.
    let doc = child(root, RSM, "ExchangedDocument", BT1)?;
    let number = req_text(child_in(doc, RAM, "ID", BT1)?, BT1)?;
    let type_code = req_text(child_in(doc, RAM, "TypeCode", BT3)?, BT3)?;
    let issue_date = date(child_in(doc, RAM, "IssueDateTime", BT2)?, BT2)?
        .ok_or_else(|| ReadError::missing(BT2))?;

    // rsm:SupplyChainTradeTransaction: the lines, the agreement (parties) and the settlement
    // (money).
    let tx = child(
        root,
        RSM,
        "SupplyChainTradeTransaction",
        "BG-25 invoice line",
    )?;

    let agreement = child_in(tx, RAM, "ApplicableHeaderTradeAgreement", "BG-4 seller")?;
    let buyer_reference = opt_text(child_in(agreement, RAM, "BuyerReference", BT10)?, BT10)?;
    let seller = party(
        child_in(agreement, RAM, "SellerTradeParty", "BG-4 seller")?,
        "BT-27 seller name",
        "BT-31 seller VAT identifier",
    )?;
    let buyer = party(
        child_in(agreement, RAM, "BuyerTradeParty", "BG-7 buyer")?,
        "BT-44 buyer name",
        "BT-48 buyer VAT identifier",
    )?;

    let settlement = child_in(tx, RAM, "ApplicableHeaderTradeSettlement", BT5)?;
    let currency = req_text(child_in(settlement, RAM, "InvoiceCurrencyCode", BT5)?, BT5)?;
    let vat_accounting_currency =
        opt_text(child_in(settlement, RAM, "TaxCurrencyCode", BT6)?, BT6)?;

    let terms = child_in(settlement, RAM, "SpecifiedTradePaymentTerms", BT20)?;
    let payment_terms = opt_text(child_in(terms, RAM, "Description", BT20)?, BT20)?;
    let due_date = date(child_in(terms, RAM, "DueDateDateTime", BT9)?, BT9)?;

    // BG-3 may repeat; the first reference is kept (see `EInvoice::preceding_invoice`).
    let first_reference =
        settlement.and_then(|s| children(s, RAM, "InvoiceReferencedDocument").next());
    let preceding_invoice = match first_reference {
        Some(r) => Some(req_text(child(r, RAM, "IssuerAssignedID", BT25)?, BT25)?),
        None => None,
    };

    let vat_breakdown = settlement
        .into_iter()
        .flat_map(|s| children(s, RAM, "ApplicableTradeTax"))
        .enumerate()
        .map(|(i, t)| vat_group(t, i + 1))
        .collect::<Result<Vec<_>, _>>()?;
    if vat_breakdown.is_empty() {
        return Err(ReadError::missing("BG-23 VAT breakdown"));
    }

    let summation = child_in(
        settlement,
        RAM,
        "SpecifiedTradeSettlementHeaderMonetarySummation",
        "BG-22 document totals",
    )?;
    let totals = totals(summation, &currency, vat_accounting_currency.as_deref())?;

    let lines = tx
        .into_iter()
        .flat_map(|t| children(t, RAM, "IncludedSupplyChainTradeLineItem"))
        .enumerate()
        .map(|(i, l)| line(l, i + 1))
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

/// `<x><udt:DateTimeString format="102">YYYYMMDD</udt:DateTimeString></x>`; only format 102 is
/// read. `None` when `x` is absent.
fn date(node: Option<Node<'_, '_>>, term: &str) -> Result<Option<Date>, ReadError> {
    let Some(node) = node else { return Ok(None) };
    let s = child(node, UDT, "DateTimeString", term)?.ok_or_else(|| ReadError::missing(term))?;
    let format = s.attribute("format").unwrap_or("");
    if format != "102" {
        return Err(ReadError::invalid(
            term,
            format,
            "the date format must be 102 (YYYYMMDD)",
        ));
    }
    let value = text(s, term)?.ok_or_else(|| ReadError::missing(term))?;
    Date::parse_102(&value)
        .map(Some)
        .map_err(|why| ReadError::invalid(term, value, why))
}

/// BG-4 or BG-7: `ram:Name` and the VAT id, the `ram:SpecifiedTaxRegistration/ram:ID` with
/// `schemeID="VA"` (`FC` is the German tax number, BT-32, which is not a VAT id).
fn party(node: Option<Node<'_, '_>>, name_term: &str, vat_term: &str) -> Result<Party, ReadError> {
    let Some(node) = node else {
        return Err(ReadError::missing(name_term));
    };
    let name = req_text(child(node, RAM, "Name", name_term)?, name_term)?;
    let mut vat_id = None;
    for registration in children(node, RAM, "SpecifiedTaxRegistration") {
        let Some(id) = child(registration, RAM, "ID", vat_term)? else {
            continue;
        };
        if id.attribute("schemeID") != Some("VA") {
            continue;
        }
        let value = text(id, vat_term)?.ok_or_else(|| ReadError::missing(vat_term))?;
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

/// BG-23 from `ram:ApplicableTradeTax` of the header settlement; `n` counts from 1.
fn vat_group(node: Node<'_, '_>, n: usize) -> Result<VatGroup, ReadError> {
    let bt118 = format!("BT-118 VAT category code (VAT breakdown {n})");
    let bt119 = format!("BT-119 VAT rate (VAT breakdown {n})");
    let bt116 = format!("BT-116 taxable amount (VAT breakdown {n})");
    let bt117 = format!("BT-117 VAT amount (VAT breakdown {n})");
    let bt120 = format!("BT-120 VAT exemption reason text (VAT breakdown {n})");
    let bt121 = format!("BT-121 VAT exemption reason code (VAT breakdown {n})");
    Ok(VatGroup {
        category: req_text(child(node, RAM, "CategoryCode", &bt118)?, &bt118)?,
        rate: opt_decimal(child(node, RAM, "RateApplicablePercent", &bt119)?, &bt119)?,
        taxable_amount: req_decimal(child(node, RAM, "BasisAmount", &bt116)?, &bt116)?,
        tax_amount: req_decimal(child(node, RAM, "CalculatedAmount", &bt117)?, &bt117)?,
        exemption_reason: opt_text_or_empty(child(node, RAM, "ExemptionReason", &bt120)?, &bt120)?,
        exemption_reason_code: opt_text_or_empty(
            child(node, RAM, "ExemptionReasonCode", &bt121)?,
            &bt121,
        )?,
    })
}

/// BG-22 from `ram:SpecifiedTradeSettlementHeaderMonetarySummation`.
fn totals(
    node: Option<Node<'_, '_>>,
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
    let Some(node) = node else {
        return Err(ReadError::missing(BT106));
    };

    // ram:TaxTotalAmount repeats, once for BT-110 and once for BT-111; see `vat_totals`.
    let amounts = children(node, RAM, "TaxTotalAmount");
    let (vat_total, vat_total_accounting) = vat_totals(amounts, currency, vat_currency)?;

    let get = |name, term| child(node, RAM, name, term);
    Ok(Totals {
        line_net_total: req_decimal(get("LineTotalAmount", BT106)?, BT106)?,
        allowance_total: opt_decimal(get("AllowanceTotalAmount", BT107)?, BT107)?,
        charge_total: opt_decimal(get("ChargeTotalAmount", BT108)?, BT108)?,
        without_vat: req_decimal(get("TaxBasisTotalAmount", BT109)?, BT109)?,
        vat_total,
        vat_total_accounting,
        with_vat: req_decimal(get("GrandTotalAmount", BT112)?, BT112)?,
        prepaid: opt_decimal(get("TotalPrepaidAmount", BT113)?, BT113)?,
        rounding: opt_decimal(get("RoundingAmount", BT114)?, BT114)?,
        third_party_payments: Vec::new(),
        due_payable: req_decimal(get("DuePayableAmount", BT115)?, BT115)?,
    })
}

/// BG-25 from `ram:IncludedSupplyChainTradeLineItem`; `n` counts from 1 in file order.
fn line(node: Node<'_, '_>, n: usize) -> Result<Line, ReadError> {
    let bt126 = format!("BT-126 line identifier (line {n})");
    let bt129 = format!("BT-129 invoiced quantity (line {n})");
    let bt130 = format!("BT-130 unit of measure code (line {n})");
    let bt131 = format!("BT-131 line net amount (line {n})");
    let bt146 = format!("BT-146 item net price (line {n})");
    let bt149 = format!("BT-149 item price base quantity (line {n})");
    let bt151 = format!("BT-151 VAT category code (line {n})");
    let bt152 = format!("BT-152 VAT rate (line {n})");
    let bt153 = format!("BT-153 item name (line {n})");

    let line_id = path(
        node,
        RAM,
        &["AssociatedDocumentLineDocument", "LineID"],
        &bt126,
    )?;
    let item_name = path(node, RAM, &["SpecifiedTradeProduct", "Name"], &bt153)?;

    let price = path(
        node,
        RAM,
        &["SpecifiedLineTradeAgreement", "NetPriceProductTradePrice"],
        &bt146,
    )?;

    let billed = path(
        node,
        RAM,
        &["SpecifiedLineTradeDelivery", "BilledQuantity"],
        &bt129,
    )?;
    let quantity = req_decimal(billed, &bt129)?;
    let unit_code = billed
        .and_then(|q| q.attribute("unitCode"))
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| ReadError::missing(&bt130))?
        .to_owned();

    let settlement = child(node, RAM, "SpecifiedLineTradeSettlement", &bt131)?;
    let tax = child_in(settlement, RAM, "ApplicableTradeTax", &bt151)?;
    let line_total = path(
        node,
        RAM,
        &[
            "SpecifiedLineTradeSettlement",
            "SpecifiedTradeSettlementLineMonetarySummation",
            "LineTotalAmount",
        ],
        &bt131,
    )?;

    Ok(Line {
        id: req_text(line_id, &bt126)?,
        name: req_text(item_name, &bt153)?,
        quantity,
        unit_code,
        net_price: req_decimal(child_in(price, RAM, "ChargeAmount", &bt146)?, &bt146)?,
        price_base_quantity: opt_decimal(child_in(price, RAM, "BasisQuantity", &bt149)?, &bt149)?,
        net_amount: req_decimal(line_total, &bt131)?,
        vat_category: req_text(child_in(tax, RAM, "CategoryCode", &bt151)?, &bt151)?,
        vat_rate: opt_decimal(child_in(tax, RAM, "RateApplicablePercent", &bt152)?, &bt152)?,
    })
}
