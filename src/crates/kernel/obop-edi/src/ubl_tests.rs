//! Unit tests of [`read`] on UBL: edited copies of sample 02.

use obop_values::Decimal;

use super::*;

const S02: &str = include_str!("../../../../testdata/e-invoices/own/02-valid-ubl-consulting.xml");
const S12: &str =
    include_str!("../../../../testdata/e-invoices/own/12-valid-ubl-se-reverse-charge.xml");

/// `src` with `from` replaced by `to`; `from` must occur exactly once.
fn edit(src: &str, from: &str, to: &str) -> String {
    assert_eq!(src.matches(from).count(), 1, "{from:?} must occur once");
    src.replacen(from, to, 1)
}

fn read_str(s: &str) -> Result<EInvoice, ReadError> {
    read(s.as_bytes())
}

fn err(s: &str) -> String {
    read_str(s).expect_err("must not read").to_string()
}

fn dec(s: &str) -> Decimal {
    Decimal::parse(s).unwrap()
}

/// Sample 02 as a UBL `CreditNote` of type 381, its due date in `cac:PaymentMeans`.
fn credit_note() -> String {
    let s = edit(
        S02,
        "<ubl:Invoice xmlns:ubl=\"urn:oasis:names:specification:ubl:schema:xsd:Invoice-2\"",
        "<ubl:CreditNote xmlns:ubl=\"urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2\"",
    );
    let s = edit(&s, "</ubl:Invoice>", "</ubl:CreditNote>");
    let s = edit(
        &s,
        "<cbc:InvoiceTypeCode>380</cbc:InvoiceTypeCode>",
        "<cbc:CreditNoteTypeCode>381</cbc:CreditNoteTypeCode>",
    );
    let s = edit(&s, "  <cbc:DueDate>2026-11-28</cbc:DueDate>\n", "");
    let s = edit(
        &s,
        "<cac:PaymentMeans><cbc:PaymentMeansCode>58</cbc:PaymentMeansCode>",
        "<cac:PaymentMeans><cbc:PaymentMeansCode>58</cbc:PaymentMeansCode><cbc:PaymentDueDate>2026-11-28</cbc:PaymentDueDate>",
    );
    let s = s.replace("InvoiceLine>", "CreditNoteLine>");
    let s = s.replace("InvoicedQuantity", "CreditedQuantity");
    edit(
        &s,
        "  <cac:AccountingSupplierParty>",
        "  <cac:BillingReference><cac:InvoiceDocumentReference><cbc:ID>BB-2026-0800</cbc:ID></cac:InvoiceDocumentReference></cac:BillingReference>\n  <cac:AccountingSupplierParty>",
    )
}

#[test]
fn sample_02_reads_every_term() {
    let inv = read_str(S02).unwrap();
    assert_eq!(inv.format, Format::XrechnungUbl);
    assert_eq!(inv.type_code, "380");
    assert_eq!(inv.number, "BB-2026-0815");
    assert_eq!(inv.issue_date, Date::new(2026, 11, 14).unwrap());
    assert_eq!(inv.due_date, Date::new(2026, 11, 28));
    assert_eq!(inv.currency, "EUR");
    assert_eq!(inv.buyer_reference.as_deref(), Some("PO-0815"));
    assert_eq!(
        inv.payment_terms.as_deref(),
        Some("Zahlbar innerhalb 14 Tagen")
    );
    assert_eq!(inv.preceding_invoice, None);
    assert_eq!(
        inv.seller,
        Party {
            name: "Beispiel Beratung AG (TEST)".into(),
            vat_id: Some("DE000000002".into()),
        }
    );
    assert_eq!(inv.buyer.vat_id.as_deref(), Some("DE000000099"));
    assert_eq!(
        inv.lines,
        vec![Line {
            id: "1".into(),
            name: "Beratung Buchhaltung, Stunden".into(),
            quantity: dec("8"),
            unit_code: "HUR".into(),
            net_price: dec("120.00"),
            price_base_quantity: None,
            net_amount: dec("960.00"),
            vat_category: "S".into(),
            vat_rate: Some(dec("19")),
        }]
    );
    assert_eq!(
        inv.vat_breakdown,
        vec![VatGroup {
            category: "S".into(),
            rate: Some(dec("19")),
            taxable_amount: dec("960.00"),
            tax_amount: dec("182.40"),
            exemption_reason: None,
            exemption_reason_code: None,
        }]
    );
    assert_eq!(
        inv.totals,
        Totals {
            line_net_total: dec("960.00"),
            allowance_total: None,
            charge_total: None,
            without_vat: dec("960.00"),
            vat_total: Some(dec("182.40")),
            vat_total_accounting: None,
            with_vat: dec("1142.40"),
            prepaid: None,
            rounding: None,
            third_party_payments: vec![],
            due_payable: dec("1142.40"),
        }
    );
}

#[test]
fn a_credit_note_reads_its_own_elements() {
    let inv = read_str(&credit_note()).unwrap();
    assert_eq!(inv.format, Format::XrechnungUbl);
    assert_eq!(inv.type_code, "381");
    assert_eq!(inv.due_date, Date::new(2026, 11, 28));
    assert_eq!(inv.preceding_invoice.as_deref(), Some("BB-2026-0800"));
    assert_eq!(inv.lines.len(), 1);
    assert_eq!(inv.lines[0].quantity, dec("8"));
    assert_eq!(inv.lines[0].unit_code, "HUR");

    // The invoice's elements are not read in a credit note, and the other way round.
    let invoice_lines = credit_note()
        .replace("CreditNoteLine>", "InvoiceLine>")
        .replace("CreditedQuantity", "InvoicedQuantity");
    assert_eq!(err(&invoice_lines), "BG-25 invoice line is missing");
    let type_code = edit(
        &credit_note(),
        "<cbc:CreditNoteTypeCode>381</cbc:CreditNoteTypeCode>",
        "<cbc:InvoiceTypeCode>381</cbc:InvoiceTypeCode>",
    );
    assert_eq!(err(&type_code), "BT-3 invoice type code is missing");
    let in_invoice = edit(
        S02,
        "<cbc:InvoicedQuantity unitCode=\"HUR\">8</cbc:InvoicedQuantity>",
        "<cbc:CreditedQuantity unitCode=\"HUR\">8</cbc:CreditedQuantity>",
    );
    assert_eq!(
        err(&in_invoice),
        "BT-129 invoiced quantity (line 1) is missing"
    );
}

#[test]
fn a_credit_note_due_date_comes_from_payment_means() {
    // No payment due date anywhere: none.
    let none = edit(
        &credit_note(),
        "<cbc:PaymentDueDate>2026-11-28</cbc:PaymentDueDate>",
        "",
    );
    assert_eq!(read_str(&none).unwrap().due_date, None);

    // Two payment means with the same date are fine; different dates are refused.
    let means = "<cac:PaymentMeans><cbc:PaymentMeansCode>58</cbc:PaymentMeansCode><cbc:PaymentDueDate>2026-11-28</cbc:PaymentDueDate>";
    let same = edit(
        &credit_note(),
        means,
        &format!(
            "<cac:PaymentMeans><cbc:PaymentMeansCode>30</cbc:PaymentMeansCode><cbc:PaymentDueDate>2026-11-28</cbc:PaymentDueDate></cac:PaymentMeans>{means}"
        ),
    );
    assert_eq!(read_str(&same).unwrap().due_date, Date::new(2026, 11, 28));
    let different = edit(
        &credit_note(),
        means,
        &format!(
            "<cac:PaymentMeans><cbc:PaymentMeansCode>30</cbc:PaymentMeansCode><cbc:PaymentDueDate>2026-12-01</cbc:PaymentDueDate></cac:PaymentMeans>{means}"
        ),
    );
    assert_eq!(
        err(&different),
        "BT-9 payment due date \"2026-11-28\" is not valid: the payment means name different due dates"
    );

    let bad = edit(
        &credit_note(),
        "<cbc:PaymentDueDate>2026-11-28</cbc:PaymentDueDate>",
        "<cbc:PaymentDueDate>2026-11-31</cbc:PaymentDueDate>",
    );
    assert_eq!(
        err(&bad),
        "BT-9 payment due date \"2026-11-31\" is not valid: no such day"
    );
}

#[test]
fn prefixes_do_not_matter() {
    // Only tags and declarations: the namespace URI itself contains "ubl:".
    let renamed = S02
        .replace("<ubl:", "<i:")
        .replace("</ubl:", "</i:")
        .replace("xmlns:ubl=", "xmlns:i=")
        .replace("cac:", "a:")
        .replace("xmlns:cac=", "xmlns:a=")
        .replace("cbc:", "b:")
        .replace("xmlns:cbc=", "xmlns:b=");
    assert!(!renamed.contains("<cbc:") && !renamed.contains("<ubl:"));
    assert_eq!(read_str(&renamed), read_str(S02));

    // The usual form: the root in the default namespace, no prefix.
    let default_ns = S02
        .replace("<ubl:", "<")
        .replace("</ubl:", "</")
        .replace("xmlns:ubl=", "xmlns=");
    assert_eq!(read_str(&default_ns), read_str(S02));
}

#[test]
fn the_root_decides_by_namespace_and_name() {
    // An Invoice element in the credit note namespace, and the other way round.
    let swapped = edit(
        S02,
        "urn:oasis:names:specification:ubl:schema:xsd:Invoice-2",
        "urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2",
    );
    assert_eq!(read_str(&swapped), Err(ReadError::UnknownFormat));
    let swapped = edit(
        &credit_note(),
        "urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2",
        "urn:oasis:names:specification:ubl:schema:xsd:Invoice-2",
    );
    assert_eq!(read_str(&swapped), Err(ReadError::UnknownFormat));
    // Other UBL documents are not invoices.
    assert_eq!(
        read_str("<Order xmlns=\"urn:oasis:names:specification:ubl:schema:xsd:Order-2\"/>"),
        Err(ReadError::UnknownFormat)
    );
}

#[test]
fn the_format_follows_the_customization_id() {
    let spec = "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0";
    let peppol = edit(
        S02,
        spec,
        "urn:cen.eu:en16931:2017#compliant#urn:fdc:peppol.eu:2017:poacc:billing:3.0",
    );
    assert_eq!(read_str(&peppol).unwrap().format, Format::PeppolBis3);
    let plain = edit(S02, spec, "urn:cen.eu:en16931:2017");
    assert_eq!(read_str(&plain).unwrap().format, Format::En16931Ubl);
    // BT-23 (ProfileID) names the Peppol process but does not decide the format.
    assert!(
        S02.contains("<cbc:ProfileID>urn:fdc:peppol.eu:2017:poacc:billing:01:1.0</cbc:ProfileID>")
    );
    assert_eq!(read_str(S02).unwrap().format, Format::XrechnungUbl);
}

#[test]
fn a_missing_term_is_named() {
    let cases = [
        (
            "<cbc:CustomizationID>urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0</cbc:CustomizationID>",
            "BT-24 specification identifier is missing",
        ),
        (
            "<cbc:ID>BB-2026-0815</cbc:ID>",
            "BT-1 invoice number is missing",
        ),
        (
            "<cbc:IssueDate>2026-11-14</cbc:IssueDate>",
            "BT-2 issue date is missing",
        ),
        (
            "<cbc:DocumentCurrencyCode>EUR</cbc:DocumentCurrencyCode>",
            "BT-5 invoice currency code is missing",
        ),
        (
            "<cbc:RegistrationName>Beispiel Beratung AG (TEST)</cbc:RegistrationName>",
            "BT-27 seller name is missing",
        ),
        (
            "<cbc:RegistrationName>obop Demo Kunde GmbH (TEST)</cbc:RegistrationName>",
            "BT-44 buyer name is missing",
        ),
        (
            "<cbc:Name>Beratung Buchhaltung, Stunden</cbc:Name>",
            "BT-153 item name (line 1) is missing",
        ),
        (
            "<cbc:PriceAmount currencyID=\"EUR\">120.00</cbc:PriceAmount>",
            "BT-146 item net price (line 1) is missing",
        ),
        (
            "<cbc:PayableAmount currencyID=\"EUR\">1142.40</cbc:PayableAmount>",
            "BT-115 amount due for payment is missing",
        ),
    ];
    for (remove, message) in cases {
        assert_eq!(err(&edit(S02, remove, "")), message, "removed {remove}");
    }
    assert_eq!(
        err(&edit(S02, " unitCode=\"HUR\"", "")),
        "BT-130 unit of measure code (line 1) is missing"
    );
}

#[test]
fn bad_values_are_refused() {
    assert_eq!(
        err(&edit(
            S02,
            "<cbc:IssueDate>2026-11-14</cbc:IssueDate>",
            "<cbc:IssueDate>20261114</cbc:IssueDate>"
        )),
        "BT-2 issue date \"20261114\" is not valid: not YYYY-MM-DD"
    );
    assert_eq!(
        err(&edit(
            S02,
            "<cbc:DueDate>2026-11-28</cbc:DueDate>",
            "<cbc:DueDate>2026-11-31</cbc:DueDate>"
        )),
        "BT-9 payment due date \"2026-11-31\" is not valid: no such day"
    );
    let e = err(&edit(
        S02,
        "<cbc:PriceAmount currencyID=\"EUR\">120.00</cbc:PriceAmount>",
        "<cbc:PriceAmount currencyID=\"EUR\">120,00</cbc:PriceAmount>",
    ));
    assert!(
        e.starts_with("BT-146 item net price (line 1) \"120,00\" is not valid: "),
        "{e}"
    );
}

#[test]
fn the_vat_id_is_the_vat_tax_scheme_only() {
    let seller = "<cac:PartyTaxScheme><cbc:CompanyID>DE000000002</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme>";
    let other = "<cac:PartyTaxScheme><cbc:CompanyID>143/815/08156</cbc:CompanyID><cac:TaxScheme><cbc:ID>FC</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme>";
    assert_eq!(
        read_str(&edit(S02, seller, other)).unwrap().seller.vat_id,
        None
    );
    assert_eq!(
        read_str(&edit(S02, seller, &format!("{other}{seller}")))
            .unwrap()
            .seller
            .vat_id
            .as_deref(),
        Some("DE000000002")
    );
    assert_eq!(
        err(&edit(S02, seller, &format!("{seller}{seller}"))),
        "BT-31 seller VAT identifier \"DE000000002\" is not valid: appears more than once"
    );
}

#[test]
fn a_tax_total_in_another_currency_is_bt_111() {
    let inv = read_str(&edit(
        S02,
        "  <cac:LegalMonetaryTotal>",
        "  <cac:TaxTotal><cbc:TaxAmount currencyID=\"SEK\">2006.40</cbc:TaxAmount></cac:TaxTotal>\n  <cac:LegalMonetaryTotal>",
    ))
    .unwrap();
    assert_eq!(inv.totals.vat_total, Some(dec("182.40")));
    assert_eq!(inv.totals.vat_total_accounting, Some(dec("2006.40")));
    // The breakdown is unchanged: the second total has no subtotals.
    assert_eq!(inv.vat_breakdown.len(), 1);
}

/// Sample 02 with BT-6 `vat_currency` and a second `cac:TaxTotal` holding `amount`.
fn with_vat_currency(vat_currency: &str, amount: &str) -> String {
    let s = edit(
        S02,
        "<cbc:DocumentCurrencyCode>EUR</cbc:DocumentCurrencyCode>",
        &format!(
            "<cbc:DocumentCurrencyCode>EUR</cbc:DocumentCurrencyCode>\n  <cbc:TaxCurrencyCode>{vat_currency}</cbc:TaxCurrencyCode>"
        ),
    );
    edit(
        &s,
        "  <cac:LegalMonetaryTotal>",
        &format!("  <cac:TaxTotal>{amount}</cac:TaxTotal>\n  <cac:LegalMonetaryTotal>"),
    )
}

/// BT-120 and BT-121 say why a VAT group has no VAT. An empty element is not an absent one: CEN's
/// rules only ask whether it is there.
#[test]
fn the_exemption_reason_of_a_vat_group_is_read() {
    let text = "<cbc:TaxExemptionReason>Omvänd betalningsskyldighet</cbc:TaxExemptionReason>";
    let code = "<cbc:TaxExemptionReasonCode>VATEX-EU-AE</cbc:TaxExemptionReasonCode>";
    let reason = |xml: &str| {
        let group = read_str(xml).unwrap().vat_breakdown.remove(0);
        (group.exemption_reason, group.exemption_reason_code)
    };
    let some = |s: &str| Some(s.to_owned());
    let both = (some("Omvänd betalningsskyldighet"), some("VATEX-EU-AE"));
    assert_eq!(reason(S12), both);
    let text_only = edit(S12, code, "");
    assert_eq!(reason(&text_only), (both.0, None));
    assert_eq!(reason(&edit(&text_only, text, "")), (None, None));
    let empty = edit(&text_only, text, "<cbc:TaxExemptionReason/>");
    assert_eq!(reason(&empty), (some(""), None));
    let empty = "<cbc:TaxExemptionReasonCode> </cbc:TaxExemptionReasonCode>";
    let empty = edit(&edit(S12, text, ""), code, empty);
    assert_eq!(reason(&empty), (None, some("")));
    // CEN: UBL-SR-32, the text at most once.
    assert_eq!(
        err(&edit(S12, text, &text.repeat(2))),
        "BT-120 VAT exemption reason text (VAT breakdown 1) \"TaxExemptionReason\" is not valid: \
         appears more than once"
    );
}

// ---- the VAT breakdown belongs to the VAT total in the invoice currency ---------------------------

/// Sample 02 (EUR, 960.00 at 19%) with SEK as VAT accounting currency (BT-6). `second` is the
/// taxable amount that the SEK total lists; without it that total has no list.
fn two_vat_totals(first: bool, second: Option<&str>) -> String {
    let open = "<cac:TaxTotal>";
    let close = "</cac:TaxTotal>";
    let start = S02.find(open).unwrap();
    let end = S02.find(close).unwrap() + close.len();
    let eur = &S02[start..end];
    let subtotals = eur.find("<cac:TaxSubtotal>").unwrap();
    let bare = format!("{}{close}", &eur[..subtotals]);
    let sek = second.map_or(bare.clone(), |taxable| eur.replace("960.00", taxable));
    format!(
        "{}{}{}{}",
        &S02[..start],
        if first { eur } else { &bare },
        sek.replace("\"EUR\"", "\"SEK\""),
        &S02[end..]
    )
    .replace(
        "</cbc:DocumentCurrencyCode>",
        "</cbc:DocumentCurrencyCode><cbc:TaxCurrencyCode>SEK</cbc:TaxCurrencyCode>",
    )
}

/// CEN compares each VAT group with the invoice lines, so it refuses a list with converted amounts
/// (BR-S-08 and the same rule of the other categories).
#[test]
fn a_second_vat_breakdown_with_converted_amounts_is_refused() {
    assert!(read_str(&two_vat_totals(true, None)).is_ok());
    let e = read_str(&two_vat_totals(true, Some("10560.00"))).unwrap_err();
    assert_eq!(
        e.to_string(),
        "BG-23 VAT breakdown \"10560.00\" is not valid: it belongs to the VAT total in SEK; \
         VAT per rate must be in the invoice currency EUR"
    );
}

/// CEN accepts a second list with the same amounts, and allows a difference of less than 1.00 to
/// the lines on each side. Only the first list is read.
#[test]
fn a_second_vat_breakdown_with_the_same_amounts_is_left_out() {
    let own = read_str(S02).unwrap().vat_breakdown;
    for taxable in ["960.00", "961.99", "958.01"] {
        let inv = read_str(&two_vat_totals(true, Some(taxable))).unwrap();
        assert_eq!(inv.vat_breakdown, own, "{taxable}");
    }
    for taxable in ["962.00", "958.00"] {
        assert!(
            read_str(&two_vat_totals(true, Some(taxable))).is_err(),
            "{taxable}"
        );
    }
    // With BT-6 equal to BT-5 the first total is BT-110, and the breakdown is its own.
    let xml = two_vat_totals(true, Some("10560.00")).replace("SEK", "EUR");
    assert_eq!(read_str(&xml).unwrap().vat_breakdown, own);
}

#[test]
fn a_vat_breakdown_only_in_another_currency_is_refused() {
    let e = read_str(&two_vat_totals(false, Some("10560.00"))).unwrap_err();
    assert!(
        e.to_string()
            .contains("BG-23 VAT breakdown in the invoice currency"),
        "{e}"
    );
}

#[test]
fn bt_6_is_read_and_absent_by_default() {
    assert_eq!(read_str(S02).unwrap().vat_accounting_currency, None);
    let inv = read_str(&with_vat_currency(
        "SEK",
        "<cbc:TaxAmount currencyID=\"SEK\">2006.40</cbc:TaxAmount>",
    ))
    .unwrap();
    assert_eq!(inv.vat_accounting_currency.as_deref(), Some("SEK"));
    assert_eq!(inv.totals.vat_total, Some(dec("182.40")));
    assert_eq!(inv.totals.vat_total_accounting, Some(dec("2006.40")));
}

/// Bug B of the review, in UBL: see the CII test of the same name.
#[test]
fn when_bt_6_equals_bt_5_the_order_decides() {
    let inv = read_str(&with_vat_currency(
        "EUR",
        "<cbc:TaxAmount currencyID=\"EUR\">182.41</cbc:TaxAmount>",
    ))
    .unwrap();
    assert_eq!(inv.vat_accounting_currency.as_deref(), Some("EUR"));
    assert_eq!(inv.totals.vat_total, Some(dec("182.40")));
    assert_eq!(inv.totals.vat_total_accounting, Some(dec("182.41")));
    assert_eq!(inv.vat_breakdown.len(), 1);
}

#[test]
fn with_bt_6_a_total_in_a_third_currency_is_refused() {
    let e = err(&with_vat_currency(
        "SEK",
        "<cbc:TaxAmount currencyID=\"USD\">200.00</cbc:TaxAmount>",
    ));
    assert_eq!(
        e,
        "BT-111 total VAT amount in accounting currency \"200.00\" is not valid: its currency USD is neither the invoice currency EUR nor the VAT accounting currency SEK"
    );
}

/// A `cac:BillingReference` that names no invoice is refused, as CEN does: BR-55 and UBL-SR-07
/// (artefacts 1.3.17, both fatal) ask every one for an `InvoiceDocumentReference` with an ID.
/// UBL-CR-039, a warning, covers only the credit note reference itself.
#[test]
fn a_billing_reference_without_an_invoice_is_refused() {
    let with_references = |references: &str| {
        edit(
            S02,
            "  <cac:AccountingSupplierParty>",
            &format!("  {references}\n  <cac:AccountingSupplierParty>"),
        )
    };
    let credit_note = "<cac:BillingReference><cac:CreditNoteDocumentReference><cbc:ID>GS-1</cbc:ID></cac:CreditNoteDocumentReference></cac:BillingReference>";
    let invoice = "<cac:BillingReference><cac:InvoiceDocumentReference><cbc:ID>BB-1</cbc:ID></cac:InvoiceDocumentReference></cac:BillingReference>";
    let without_id = "<cac:BillingReference><cac:InvoiceDocumentReference/></cac:BillingReference>";
    let refused = Err(ReadError::missing("BT-25 preceding invoice reference"));
    for references in [
        credit_note.to_owned(),
        format!("{credit_note}{invoice}"),
        without_id.to_owned(),
    ] {
        assert_eq!(
            read_str(&with_references(&references)),
            refused,
            "{references}"
        );
    }
    let read = read_str(&with_references(invoice)).unwrap();
    assert_eq!(read.preceding_invoice.as_deref(), Some("BB-1"));
}

// ---- Third-party payments (XRechnung extension) -------------------------------------------------

/// Sample 02 as an XRechnung extension file with `payments` before its `cac:TaxTotal`.
fn extension_with(payments: &str) -> String {
    let s = edit(
        S02,
        "kosit:xrechnung_3.0</cbc:CustomizationID>",
        "kosit:xrechnung_3.0#conformant#urn:xeinkauf.de:kosit:extension:xrechnung_3.0</cbc:CustomizationID>",
    );
    with_payments(&s, payments)
}

fn with_payments(xml: &str, payments: &str) -> String {
    xml.replacen("<cac:TaxTotal>", &format!("{payments}<cac:TaxTotal>"), 1)
}

fn payment(currency: &str, amount: &str) -> String {
    format!(
        "<cac:PrepaidPayment><cbc:ID>x</cbc:ID><cbc:PaidAmount{currency}>{amount}</cbc:PaidAmount><cbc:InstructionID>y</cbc:InstructionID></cac:PrepaidPayment>"
    )
}

const EUR: &str = " currencyID=\"EUR\"";

fn paid(amount: Option<&str>, currency: Option<&str>) -> ThirdPartyPayment {
    ThirdPartyPayment {
        amount: amount.map(dec),
        currency: currency.map(str::to_owned),
    }
}

#[test]
fn third_party_payments_of_an_extension_file_are_read_in_file_order() {
    let two = format!("{}{}", payment(EUR, "19.96"), payment(EUR, "10.00"));
    let inv = read_str(&extension_with(&two)).unwrap();
    assert_eq!(inv.format, Format::XrechnungUbl);
    assert_eq!(
        inv.totals.third_party_payments,
        [
            paid(Some("19.96"), Some("EUR")),
            paid(Some("10.00"), Some("EUR"))
        ]
    );
    // They are not part of another total.
    assert_eq!(inv.totals.prepaid, None);
    let none = read_str(&extension_with("")).unwrap();
    assert_eq!(none.totals.third_party_payments, []);
}

/// Outside the extension `cac:PrepaidPayment` is no term of EN 16931 (CEN only warns about it,
/// UBL-CR-470), so it does not count.
#[test]
fn a_prepaid_payment_outside_the_extension_is_not_a_third_party_payment() {
    let xml = with_payments(S02, &payment(EUR, "19.96"));
    assert_eq!(read_str(&xml).unwrap().totals.third_party_payments, []);
}

/// A payment without an amount, without a currency or in another currency breaks a rule of KoSIT
/// (BR-DEX-11, BR-DEX-14). It is read as it stands, so that the invoice can still be shown.
#[test]
fn a_third_party_payment_that_breaks_a_rule_is_read_as_it_stands() {
    let read_one = |xml: &str| {
        let inv = read_str(&extension_with(xml)).unwrap();
        assert_eq!(inv.totals.third_party_payments.len(), 1);
        inv.totals.third_party_payments[0].clone()
    };
    let without = "<cac:PrepaidPayment><cbc:ID>x</cbc:ID></cac:PrepaidPayment>";
    assert_eq!(read_one(without), paid(None, None));
    assert_eq!(read_one(&payment(EUR, " ")), paid(None, Some("EUR")));
    for blank in ["", " currencyID=\"\"", " currencyID=\" \""] {
        let read = read_one(&payment(blank, "10.00"));
        assert_eq!(read, paid(Some("10.00"), None), "{blank:?}");
    }
    assert_eq!(
        read_one(&payment(" currencyID=\"USD\"", "10.00")),
        paid(Some("10.00"), Some("USD"))
    );
}

/// Like every other amount, one that is no number cannot be recorded.
#[test]
fn a_third_party_payment_that_is_no_number_is_refused() {
    let two = format!("{}{}", payment(EUR, "19.96"), payment(EUR, "10,00"));
    let e = read_str(&extension_with(&two)).unwrap_err().to_string();
    let start = "BT-DEX-002 third party payment amount (payment 2) \"10,00\" is not valid: ";
    assert!(e.starts_with(start), "{e}");
}
