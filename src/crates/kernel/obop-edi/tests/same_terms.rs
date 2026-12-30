//! A CII and a UBL file with the same content fill the same record: only `format` differs.

use std::path::PathBuf;

use obop_edi::{EInvoice, Format, read};

fn own(file: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/e-invoices/own")
        .join(file);
    std::fs::read_to_string(path).unwrap()
}

/// `src` with `from` replaced by `to`; `from` must occur exactly once.
fn edit(src: &str, from: &str, to: &str) -> String {
    assert_eq!(src.matches(from).count(), 1, "{from:?} must occur once");
    src.replacen(from, to, 1)
}

/// Both records are equal apart from the syntax in `format`.
fn assert_same_terms(cii: &EInvoice, ubl: &EInvoice) {
    assert_eq!(cii.format, Format::XrechnungCii);
    assert_eq!(ubl.format, Format::XrechnungUbl);
    let mut ubl = ubl.clone();
    ubl.format = cii.format;
    assert_eq!(cii, &ubl);
}

/// Sample 01 in CII with every optional term of the record added.
/// Each optional amount has its own value, so a term read into the wrong field shows; they
/// need not add up, because the reader does not add up.
fn cii_01_with_every_term() -> String {
    let s = own("01-valid-cii-one-line.xml");
    let s = edit(
        &s,
        "<ram:ChargeAmount>25.00</ram:ChargeAmount>",
        "<ram:ChargeAmount>25.00</ram:ChargeAmount><ram:BasisQuantity unitCode=\"H87\">1</ram:BasisQuantity>",
    );
    let s = edit(
        &s,
        "<ram:LineTotalAmount>1000.00</ram:LineTotalAmount>\n        <ram:TaxBasisTotalAmount>",
        "<ram:LineTotalAmount>1000.00</ram:LineTotalAmount>\n        <ram:ChargeTotalAmount>2.00</ram:ChargeTotalAmount>\n        <ram:AllowanceTotalAmount>1.00</ram:AllowanceTotalAmount>\n        <ram:TaxBasisTotalAmount>",
    );
    let s = edit(
        &s,
        "<ram:InvoiceCurrencyCode>EUR</ram:InvoiceCurrencyCode>",
        "<ram:TaxCurrencyCode>SEK</ram:TaxCurrencyCode>\n      <ram:InvoiceCurrencyCode>EUR</ram:InvoiceCurrencyCode>",
    );
    let s = edit(
        &s,
        "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount>",
        "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount>\n        <ram:TaxTotalAmount currencyID=\"SEK\">2090.00</ram:TaxTotalAmount>\n        <ram:RoundingAmount>0.04</ram:RoundingAmount>",
    );
    let group = "<ram:BasisAmount>1000.00</ram:BasisAmount><ram:CategoryCode>S</ram:CategoryCode>";
    let s = edit(
        &s,
        group,
        &format!(
            "<ram:ExemptionReason>Grund</ram:ExemptionReason>{group}<ram:ExemptionReasonCode>VATEX-EU-O</ram:ExemptionReasonCode>"
        ),
    );
    let s = edit(
        &s,
        "<ram:GrandTotalAmount>1190.00</ram:GrandTotalAmount>",
        "<ram:GrandTotalAmount>1190.00</ram:GrandTotalAmount>\n        <ram:TotalPrepaidAmount>3.00</ram:TotalPrepaidAmount>",
    );
    edit(
        &s,
        "</ram:SpecifiedTradeSettlementHeaderMonetarySummation>",
        "</ram:SpecifiedTradeSettlementHeaderMonetarySummation>\n      <ram:InvoiceReferencedDocument><ram:IssuerAssignedID>RE-2026-4700</ram:IssuerAssignedID></ram:InvoiceReferencedDocument>",
    )
}

/// The same invoice written in UBL by hand (EN 16931-3-2), root in the default namespace.
const UBL_01_WITH_EVERY_TERM: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- FAKE TEST DATA: sample 01 in UBL, for the same-terms test. -->
<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">
  <cbc:CustomizationID>urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0</cbc:CustomizationID>
  <cbc:ProfileID>urn:fdc:peppol.eu:2017:poacc:billing:01:1.0</cbc:ProfileID>
  <cbc:ID>RE-2026-4711</cbc:ID>
  <cbc:IssueDate>2026-11-12</cbc:IssueDate>
  <cbc:DueDate>2026-12-12</cbc:DueDate>
  <cbc:InvoiceTypeCode>380</cbc:InvoiceTypeCode>
  <cbc:DocumentCurrencyCode>EUR</cbc:DocumentCurrencyCode>
  <cbc:TaxCurrencyCode>SEK</cbc:TaxCurrencyCode>
  <cbc:BuyerReference>PO-4711</cbc:BuyerReference>
  <cac:BillingReference><cac:InvoiceDocumentReference><cbc:ID>RE-2026-4700</cbc:ID></cac:InvoiceDocumentReference></cac:BillingReference>
  <cac:AccountingSupplierParty>
    <cac:Party>
      <cac:PartyTaxScheme><cbc:CompanyID>DE000000001</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme>
      <cac:PartyLegalEntity><cbc:RegistrationName>Musterbüro Papier &amp; Co. GmbH (TEST)</cbc:RegistrationName></cac:PartyLegalEntity>
    </cac:Party>
  </cac:AccountingSupplierParty>
  <cac:AccountingCustomerParty>
    <cac:Party>
      <cac:PartyTaxScheme><cbc:CompanyID>DE000000099</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme>
      <cac:PartyLegalEntity><cbc:RegistrationName>obop Demo Kunde GmbH (TEST)</cbc:RegistrationName></cac:PartyLegalEntity>
    </cac:Party>
  </cac:AccountingCustomerParty>
  <cac:PaymentMeans><cbc:PaymentMeansCode>58</cbc:PaymentMeansCode><cac:PayeeFinancialAccount><cbc:ID>DE02120300000000202051</cbc:ID></cac:PayeeFinancialAccount></cac:PaymentMeans>
  <cac:PaymentTerms><cbc:Note>Zahlbar innerhalb 30 Tagen ohne Abzug</cbc:Note></cac:PaymentTerms>
  <cac:TaxTotal>
    <cbc:TaxAmount currencyID="EUR">190.00</cbc:TaxAmount>
    <cac:TaxSubtotal><cbc:TaxableAmount currencyID="EUR">1000.00</cbc:TaxableAmount><cbc:TaxAmount currencyID="EUR">190.00</cbc:TaxAmount><cac:TaxCategory><cbc:ID>S</cbc:ID><cbc:Percent>19</cbc:Percent><cbc:TaxExemptionReasonCode>VATEX-EU-O</cbc:TaxExemptionReasonCode><cbc:TaxExemptionReason>Grund</cbc:TaxExemptionReason><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal>
  </cac:TaxTotal>
  <cac:TaxTotal><cbc:TaxAmount currencyID="SEK">2090.00</cbc:TaxAmount></cac:TaxTotal>
  <cac:LegalMonetaryTotal>
    <cbc:LineExtensionAmount currencyID="EUR">1000.00</cbc:LineExtensionAmount>
    <cbc:TaxExclusiveAmount currencyID="EUR">1000.00</cbc:TaxExclusiveAmount>
    <cbc:TaxInclusiveAmount currencyID="EUR">1190.00</cbc:TaxInclusiveAmount>
    <cbc:AllowanceTotalAmount currencyID="EUR">1.00</cbc:AllowanceTotalAmount>
    <cbc:ChargeTotalAmount currencyID="EUR">2.00</cbc:ChargeTotalAmount>
    <cbc:PrepaidAmount currencyID="EUR">3.00</cbc:PrepaidAmount>
    <cbc:PayableRoundingAmount currencyID="EUR">0.04</cbc:PayableRoundingAmount>
    <cbc:PayableAmount currencyID="EUR">1190.00</cbc:PayableAmount>
  </cac:LegalMonetaryTotal>
  <cac:InvoiceLine>
    <cbc:ID>1</cbc:ID>
    <cbc:InvoicedQuantity unitCode="H87">40</cbc:InvoicedQuantity>
    <cbc:LineExtensionAmount currencyID="EUR">1000.00</cbc:LineExtensionAmount>
    <cac:Item><cbc:Name>Druckerpapier A4, 500 Blatt</cbc:Name><cac:ClassifiedTaxCategory><cbc:ID>S</cbc:ID><cbc:Percent>19</cbc:Percent><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:ClassifiedTaxCategory></cac:Item>
    <cac:Price><cbc:PriceAmount currencyID="EUR">25.00</cbc:PriceAmount><cbc:BaseQuantity unitCode="H87">1</cbc:BaseQuantity></cac:Price>
  </cac:InvoiceLine>
</Invoice>
"#;

/// Sample 04 (a credit note in CII) written as a UBL `CreditNote`.
const UBL_04_CREDIT_NOTE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- FAKE TEST DATA: sample 04 as a UBL credit note, for the same-terms test. -->
<CreditNote xmlns="urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">
  <cbc:CustomizationID>urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0</cbc:CustomizationID>
  <cbc:ID>GS-2026-0012</cbc:ID>
  <cbc:IssueDate>2026-11-18</cbc:IssueDate>
  <cbc:CreditNoteTypeCode>381</cbc:CreditNoteTypeCode>
  <cbc:DocumentCurrencyCode>EUR</cbc:DocumentCurrencyCode>
  <cbc:BuyerReference>PO-0012</cbc:BuyerReference>
  <cac:BillingReference><cac:InvoiceDocumentReference><cbc:ID>RE-2026-4711</cbc:ID></cac:InvoiceDocumentReference></cac:BillingReference>
  <cac:AccountingSupplierParty>
    <cac:Party>
      <cac:PartyTaxScheme><cbc:CompanyID>DE000000001</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme>
      <cac:PartyLegalEntity><cbc:RegistrationName>Musterbüro Papier &amp; Co. GmbH (TEST)</cbc:RegistrationName></cac:PartyLegalEntity>
    </cac:Party>
  </cac:AccountingSupplierParty>
  <cac:AccountingCustomerParty>
    <cac:Party>
      <cac:PartyTaxScheme><cbc:CompanyID>DE000000099</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme>
      <cac:PartyLegalEntity><cbc:RegistrationName>obop Demo Kunde GmbH (TEST)</cbc:RegistrationName></cac:PartyLegalEntity>
    </cac:Party>
  </cac:AccountingCustomerParty>
  <cac:PaymentMeans><cbc:PaymentMeansCode>58</cbc:PaymentMeansCode><cbc:PaymentDueDate>2026-12-18</cbc:PaymentDueDate><cac:PayeeFinancialAccount><cbc:ID>DE02120300000000202051</cbc:ID></cac:PayeeFinancialAccount></cac:PaymentMeans>
  <cac:PaymentTerms><cbc:Note>Zahlbar innerhalb 30 Tagen ohne Abzug</cbc:Note></cac:PaymentTerms>
  <cac:TaxTotal>
    <cbc:TaxAmount currencyID="EUR">19.00</cbc:TaxAmount>
    <cac:TaxSubtotal><cbc:TaxableAmount currencyID="EUR">100.00</cbc:TaxableAmount><cbc:TaxAmount currencyID="EUR">19.00</cbc:TaxAmount><cac:TaxCategory><cbc:ID>S</cbc:ID><cbc:Percent>19</cbc:Percent><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal>
  </cac:TaxTotal>
  <cac:LegalMonetaryTotal>
    <cbc:LineExtensionAmount currencyID="EUR">100.00</cbc:LineExtensionAmount>
    <cbc:TaxExclusiveAmount currencyID="EUR">100.00</cbc:TaxExclusiveAmount>
    <cbc:TaxInclusiveAmount currencyID="EUR">119.00</cbc:TaxInclusiveAmount>
    <cbc:PayableAmount currencyID="EUR">119.00</cbc:PayableAmount>
  </cac:LegalMonetaryTotal>
  <cac:CreditNoteLine>
    <cbc:ID>1</cbc:ID>
    <cbc:CreditedQuantity unitCode="H87">4</cbc:CreditedQuantity>
    <cbc:LineExtensionAmount currencyID="EUR">100.00</cbc:LineExtensionAmount>
    <cac:Item><cbc:Name>Gutschrift: beschädigtes Papier</cbc:Name><cac:ClassifiedTaxCategory><cbc:ID>S</cbc:ID><cbc:Percent>19</cbc:Percent><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:ClassifiedTaxCategory></cac:Item>
    <cac:Price><cbc:PriceAmount currencyID="EUR">25.00</cbc:PriceAmount></cac:Price>
  </cac:CreditNoteLine>
</CreditNote>
"#;

#[test]
fn cii_and_ubl_fill_every_term_the_same() {
    let cii = read(cii_01_with_every_term().as_bytes()).unwrap();
    let ubl = read(UBL_01_WITH_EVERY_TERM.as_bytes()).unwrap();
    assert_same_terms(&cii, &ubl);

    // Every optional term is filled, so the comparison covers all of them.
    let t = &cii.totals;
    let line = &cii.lines[0];
    let group = &cii.vat_breakdown[0];
    let filled = [
        ("BT-9 due date", cii.due_date.is_some()),
        ("BT-10 buyer reference", cii.buyer_reference.is_some()),
        ("BT-20 payment terms", cii.payment_terms.is_some()),
        ("BT-25 preceding invoice", cii.preceding_invoice.is_some()),
        ("BT-31 seller VAT id", cii.seller.vat_id.is_some()),
        ("BT-48 buyer VAT id", cii.buyer.vat_id.is_some()),
        ("BT-107 allowances", t.allowance_total.is_some()),
        ("BT-108 charges", t.charge_total.is_some()),
        ("BT-110 VAT total", t.vat_total.is_some()),
        (
            "BT-111 VAT in accounting currency",
            t.vat_total_accounting.is_some(),
        ),
        ("BT-113 prepaid", t.prepaid.is_some()),
        ("BT-114 rounding", t.rounding.is_some()),
        (
            "BT-149 price base quantity",
            line.price_base_quantity.is_some(),
        ),
        ("BT-152 line VAT rate", line.vat_rate.is_some()),
        ("BT-119 group VAT rate", group.rate.is_some()),
        ("BT-120 reason text", group.exemption_reason.is_some()),
        ("BT-121 reason code", group.exemption_reason_code.is_some()),
    ];
    let empty: Vec<&str> = filled.iter().filter(|(_, f)| !f).map(|(n, _)| *n).collect();
    assert!(empty.is_empty(), "not covered: {empty:?}");
}

#[test]
fn a_cii_credit_note_and_a_ubl_credit_note_fill_the_same_terms() {
    let cii = read(own("04-valid-cii-credit-note.xml").as_bytes()).unwrap();
    let ubl = read(UBL_04_CREDIT_NOTE.as_bytes()).unwrap();
    assert_eq!(cii.type_code, "381");
    assert_eq!(cii.preceding_invoice.as_deref(), Some("RE-2026-4711"));
    assert_same_terms(&cii, &ubl);
}
