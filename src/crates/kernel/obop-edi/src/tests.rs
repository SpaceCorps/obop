//! Unit tests of [`read`] on edited copies of sample 01.

use obop_values::Decimal;

use super::*;
use crate::prescan::DTD_REFUSED;

const S01: &str = include_str!("../../../../testdata/e-invoices/own/01-valid-cii-one-line.xml");

/// Sample 01 with `from` replaced by `to`; `from` must occur exactly once.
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

#[test]
fn sample_01_reads_every_term() {
    let inv = read_str(S01).unwrap();
    assert_eq!(inv.format, Format::XrechnungCii);
    assert_eq!(
        inv.specification,
        "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0"
    );
    assert_eq!(inv.type_code, "380");
    assert_eq!(inv.number, "RE-2026-4711");
    assert_eq!(inv.issue_date, Date::new(2026, 11, 12).unwrap());
    assert_eq!(inv.due_date, Date::new(2026, 12, 12));
    assert_eq!(inv.currency, "EUR");
    assert_eq!(inv.buyer_reference.as_deref(), Some("PO-4711"));
    assert_eq!(
        inv.payment_terms.as_deref(),
        Some("Zahlbar innerhalb 30 Tagen ohne Abzug")
    );
    assert_eq!(inv.preceding_invoice, None);
    assert_eq!(inv.seller.name, "Musterbüro Papier & Co. GmbH (TEST)");
    assert_eq!(inv.seller.vat_id.as_deref(), Some("DE000000001"));
    assert_eq!(inv.buyer.vat_id.as_deref(), Some("DE000000099"));
    assert_eq!(
        inv.lines,
        vec![Line {
            id: "1".into(),
            name: "Druckerpapier A4, 500 Blatt".into(),
            quantity: dec("40"),
            unit_code: "H87".into(),
            net_price: dec("25.00"),
            price_base_quantity: None,
            net_amount: dec("1000.00"),
            vat_category: "S".into(),
            vat_rate: Some(dec("19")),
        }]
    );
    assert_eq!(
        inv.vat_breakdown,
        vec![VatGroup {
            category: "S".into(),
            rate: Some(dec("19")),
            taxable_amount: dec("1000.00"),
            tax_amount: dec("190.00"),
            exemption_reason: None,
            exemption_reason_code: None,
        }]
    );
    assert_eq!(
        inv.totals,
        Totals {
            line_net_total: dec("1000.00"),
            allowance_total: None,
            charge_total: None,
            without_vat: dec("1000.00"),
            vat_total: Some(dec("190.00")),
            vat_total_accounting: None,
            with_vat: dec("1190.00"),
            prepaid: None,
            rounding: None,
            third_party_payments: vec![],
            due_payable: dec("1190.00"),
        }
    );
    // The decimals keep the places written in the file.
    assert_eq!(inv.totals.due_payable.to_string(), "1190.00");
}

// ---- XML level -------------------------------------------------------------------------------

#[test]
fn a_dtd_is_refused_even_an_empty_one() {
    let with_subset = S01.replacen(
        "<rsm:CrossIndustryInvoice",
        "<!DOCTYPE rsm:CrossIndustryInvoice [<!ENTITY x \"y\">]>\n<rsm:CrossIndustryInvoice",
        1,
    );
    let empty = S01.replacen(
        "<rsm:CrossIndustryInvoice",
        "<!DOCTYPE rsm:CrossIndustryInvoice>\n<rsm:CrossIndustryInvoice",
        1,
    );
    let external = S01.replacen(
        "<rsm:CrossIndustryInvoice",
        "<!DOCTYPE r SYSTEM \"http://example.invalid/x.dtd\">\n<rsm:CrossIndustryInvoice",
        1,
    );
    for doc in [with_subset, empty, external] {
        assert_eq!(
            read_str(&doc),
            Err(ReadError::NotXml(DTD_REFUSED.into())),
            "{}",
            &doc[..200]
        );
    }
}

/// `<!DOCTYPE` in a comment or a processing instruction is text, not a DTD (XML 1.0, 2.5 and
/// 2.6): the file is read. A real DTD after it is still refused.
#[test]
fn a_doctype_named_in_a_comment_or_processing_instruction_is_not_a_dtd() {
    let root = "<rsm:CrossIndustryInvoice";
    for markup in [
        "<!-- exported without a <!DOCTYPE> -->",
        "<!-- > <!DOCTYPE x [<!ENTITY y \"z\">]> -->",
        "<?exporter <!DOCTYPE x> ?>",
    ] {
        let harmless = S01.replacen(root, &format!("{markup}\n{root}"), 1);
        assert_eq!(
            read_str(&harmless).map(|i| i.number),
            Ok("RE-2026-4711".into()),
            "{markup}"
        );
        let real = S01.replacen(root, &format!("{markup}\n<!DOCTYPE x>\n{root}"), 1);
        assert_eq!(
            read_str(&real),
            Err(ReadError::NotXml(DTD_REFUSED.into())),
            "{markup}"
        );
    }
}

#[test]
fn input_that_is_not_utf8_is_refused() {
    // "ü" in "Musterbüro" written in Latin-1 (0xFC) instead of UTF-8.
    let mut bytes = S01.as_bytes().to_vec();
    let at = S01.find("Musterbüro").unwrap() + "Musterb".len();
    assert_eq!(&S01[at..at + 2], "ü");
    bytes.splice(at..at + "ü".len(), [0xFC]);
    let e = read(&bytes).unwrap_err();
    assert_eq!(
        e,
        ReadError::NotXml(format!("not UTF-8 (invalid byte at offset {at})"))
    );
    assert!(e.to_string().starts_with("not well-formed XML: "));

    // Cut inside the two bytes of "ü".
    let e = read(&S01.as_bytes()[..at + 1]).unwrap_err();
    assert_eq!(
        e,
        ReadError::NotXml("not UTF-8 (the file ends inside a character)".into())
    );
}

#[test]
fn a_byte_order_mark_is_allowed() {
    let with_bom = format!("\u{feff}{S01}");
    assert_eq!(read_str(&with_bom), read_str(S01));
    assert!(read_str(&with_bom).is_ok());
}

#[test]
fn the_node_limit_holds() {
    let many = format!("<a>{}</a>", "<b/>".repeat(NODES_LIMIT as usize));
    let e = err(&many);
    assert!(e.starts_with("not well-formed XML: "), "{e}");
    assert!(e.contains("nodes limit"), "{e}");
}

// ---- Attribute limit (prescan) ------------------------------------------------------------------

const TOO_MANY_ATTRIBUTES: &str = "not well-formed XML: an element has more than 64 attributes";

/// ` a0="" a1="" ...`, `n` attributes.
fn attributes(n: usize) -> String {
    (0..n).map(|i| format!(" a{i}=\"\"")).collect()
}

/// Sample 01 with `extra` put in the start tag of `rsm:ExchangedDocument`.
fn with_document_attributes(extra: &str) -> String {
    edit(
        S01,
        "<rsm:ExchangedDocument>",
        &format!("<rsm:ExchangedDocument{extra}>"),
    )
}

/// Sample 01 with `markup` put just before `rsm:ExchangedDocument`.
fn with_markup_before_document(markup: &str) -> String {
    edit(
        S01,
        "<rsm:ExchangedDocument>",
        &format!("{markup}<rsm:ExchangedDocument>"),
    )
}

#[test]
fn the_attribute_limit_is_64_per_element() {
    assert_eq!(ATTRIBUTES_LIMIT, 64);
    let inv = read_str(&with_document_attributes(&attributes(64))).unwrap();
    assert_eq!(inv.number, "RE-2026-4711");
    assert_eq!(
        err(&with_document_attributes(&attributes(65))),
        TOO_MANY_ATTRIBUTES
    );
}

#[test]
fn namespace_declarations_count_as_attributes() {
    // The root of sample 01 declares 4 namespaces.
    let root = "xmlns:udt=\"urn:un:unece:uncefact:data:standard:UnqualifiedDataType:100\"";
    assert!(read_str(&edit(S01, root, &format!("{root}{}", attributes(60)))).is_ok());
    assert_eq!(
        err(&edit(S01, root, &format!("{root}{}", attributes(61)))),
        TOO_MANY_ATTRIBUTES
    );
}

#[test]
fn a_megabyte_element_with_100_000_attributes_is_refused() {
    let xml = format!("<a{}/>", attributes(100_000));
    assert!(xml.len() > 900_000, "{}", xml.len());
    assert_eq!(err(&xml), TOO_MANY_ATTRIBUTES);
}

#[test]
fn equals_signs_inside_quoted_values_are_not_attributes() {
    let many = "=".repeat(100);
    let tag =
        format!(" double=\"{many}\" single='{many}' mixed=\"it's {many}\" other='say \"{many}\"'");
    assert!(read_str(&with_document_attributes(&tag)).is_ok());
}

#[test]
fn attributes_inside_a_comment_cdata_or_processing_instruction_are_not_counted() {
    // Each holds a `>` before a tag with too many attributes: only skipping the whole construct
    // (to `-->`, `]]>` or `?>`) passes.
    let fake = format!("<x{}>", attributes(100));
    for markup in [
        format!("<!-- > {fake} -->"),
        format!("<![CDATA[ > {fake} ]]>"),
        format!("<?obop > {fake} ?>"),
    ] {
        let xml = with_markup_before_document(&markup);
        assert_eq!(
            read_str(&xml).map(|i| i.number),
            Ok("RE-2026-4711".into()),
            "{markup}"
        );
    }
}

#[test]
fn a_construct_cut_off_is_left_to_the_parser() {
    for cut in ["<!-- ", "<![CDATA[ ", "<?obop ", "<!DOCTYPE x [", "<x a=\""] {
        let xml = format!("<a>{cut}{}", attributes(100));
        let e = err(&xml);
        assert!(e.starts_with("not well-formed XML: "), "{cut}: {e}");
        assert_ne!(e, TOO_MANY_ATTRIBUTES, "{cut}");
    }
}

/// The scan stops at a `<!` that is no comment, CDATA section or DTD. That is safe only while the
/// parser refuses it there too, before it reaches what the limits did not count.
#[test]
fn another_declaration_does_not_hide_what_follows_from_the_limits() {
    let flood = format!("<b{}/>", attributes(1_000));
    for bad in [
        "<!ELEMENT a ANY>",
        "<!x>",
        "<!>",
        "<!doctype x>",
        "<!-x-->",
        "<![x[]]>",
    ] {
        for xml in [
            format!("{bad}<a>{flood}</a>"),
            format!("<a>{bad}{flood}</a>"),
        ] {
            let e = err(&xml);
            assert!(e.starts_with("not well-formed XML: "), "{bad}: {e}");
            assert_ne!(e, TOO_MANY_ATTRIBUTES, "{bad}");
        }
    }
}

#[test]
fn utf16_is_refused_whatever_the_declaration_says() {
    let s = edit(S01, "encoding=\"UTF-8\"", "encoding=\"UTF-16\"");
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
    assert_eq!(
        read(&bytes),
        Err(ReadError::NotXml(
            "not UTF-8 (invalid byte at offset 0)".into()
        ))
    );
}

#[test]
fn broken_xml_says_where() {
    let e = err(&S01.replacen("</rsm:ExchangedDocument>", "", 1));
    assert!(e.starts_with("not well-formed XML: "), "{e}");
}

// ---- Syntax detection: namespace and local name, never the prefix ------------------------------

#[test]
fn prefixes_do_not_matter() {
    let renamed = S01
        .replace("rsm:", "x:")
        .replace("xmlns:rsm=", "xmlns:x=")
        .replace("ram:", "r:")
        .replace("xmlns:ram=", "xmlns:r=")
        .replace("udt:", "u:")
        .replace("xmlns:udt=", "xmlns:u=");
    assert!(!renamed.contains("rsm:") && !renamed.contains("ram:"));
    assert_eq!(read_str(&renamed), read_str(S01));

    // The default namespace for the ram elements: no prefix at all.
    let default_ns = S01.replace("ram:", "").replace("xmlns:ram=", "xmlns=");
    assert_eq!(read_str(&default_ns), read_str(S01));
}

#[test]
fn the_right_prefix_in_the_wrong_namespace_is_not_cii() {
    let wrong_root = edit(
        S01,
        "xmlns:rsm=\"urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100\"",
        "xmlns:rsm=\"urn:example:not-cii\"",
    );
    assert_eq!(read_str(&wrong_root), Err(ReadError::UnknownFormat));

    // The root is right but `ram:` points elsewhere: none of the terms is found.
    let wrong_ram = edit(
        S01,
        "xmlns:ram=\"urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100\"",
        "xmlns:ram=\"urn:example:not-ram\"",
    );
    assert_eq!(err(&wrong_ram), "BT-24 specification identifier is missing");
}

#[test]
fn other_xml_is_an_unknown_format() {
    assert_eq!(
        err("<order><id>1</id></order>"),
        "unknown format (neither CII nor UBL invoice)"
    );
    // The right local name without a namespace is not CII either.
    assert_eq!(
        read_str("<CrossIndustryInvoice/>"),
        Err(ReadError::UnknownFormat)
    );
}

#[test]
fn a_specification_outside_en16931_is_refused() {
    let e = err(&edit(
        S01,
        "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0",
        "urn:factur-x.eu:1p0:minimum",
    ));
    assert_eq!(
        e,
        "BT-24 specification identifier \"urn:factur-x.eu:1p0:minimum\" is not valid: not an EN 16931 specification identifier"
    );
}

// ---- Missing terms are named ------------------------------------------------------------------

#[test]
fn a_missing_term_is_named() {
    let cases = [
        (
            "<ram:ID>RE-2026-4711</ram:ID>",
            "BT-1 invoice number is missing",
        ),
        (
            "<ram:TypeCode>380</ram:TypeCode>",
            "BT-3 invoice type code is missing",
        ),
        (
            "<ram:IssueDateTime><udt:DateTimeString format=\"102\">20261112</udt:DateTimeString></ram:IssueDateTime>",
            "BT-2 issue date is missing",
        ),
        (
            "<ram:InvoiceCurrencyCode>EUR</ram:InvoiceCurrencyCode>",
            "BT-5 invoice currency code is missing",
        ),
        (
            "<ram:Name>Musterbüro Papier &amp; Co. GmbH (TEST)</ram:Name>",
            "BT-27 seller name is missing",
        ),
        (
            "<ram:Name>obop Demo Kunde GmbH (TEST)</ram:Name>",
            "BT-44 buyer name is missing",
        ),
        (
            "<ram:BilledQuantity unitCode=\"H87\">40</ram:BilledQuantity>",
            "BT-129 invoiced quantity (line 1) is missing",
        ),
        (
            "<ram:Name>Druckerpapier A4, 500 Blatt</ram:Name>",
            "BT-153 item name (line 1) is missing",
        ),
        (
            "<ram:GrandTotalAmount>1190.00</ram:GrandTotalAmount>",
            "BT-112 total with VAT is missing",
        ),
        (
            "<ram:DuePayableAmount>1190.00</ram:DuePayableAmount>",
            "BT-115 amount due for payment is missing",
        ),
    ];
    for (remove, message) in cases {
        assert_eq!(err(&edit(S01, remove, "")), message, "removed {remove}");
    }
    // Present but empty counts as missing.
    assert_eq!(
        err(&edit(
            S01,
            "<ram:ID>RE-2026-4711</ram:ID>",
            "<ram:ID>  </ram:ID>"
        )),
        "BT-1 invoice number is missing"
    );
    assert_eq!(
        err(&edit(S01, "unitCode=\"H87\"", "")),
        "BT-130 unit of measure code (line 1) is missing"
    );
}

#[test]
fn no_lines_and_no_vat_breakdown_are_missing() {
    let start = S01.find("<ram:IncludedSupplyChainTradeLineItem>").unwrap();
    let end = S01.find("</ram:IncludedSupplyChainTradeLineItem>").unwrap()
        + "</ram:IncludedSupplyChainTradeLineItem>".len();
    let no_lines = format!("{}{}", &S01[..start], &S01[end..]);
    assert_eq!(err(&no_lines), "BG-25 invoice line is missing");

    let group = "<ram:ApplicableTradeTax><ram:CalculatedAmount>190.00</ram:CalculatedAmount><ram:TypeCode>VAT</ram:TypeCode><ram:BasisAmount>1000.00</ram:BasisAmount><ram:CategoryCode>S</ram:CategoryCode><ram:RateApplicablePercent>19</ram:RateApplicablePercent></ram:ApplicableTradeTax>";
    assert_eq!(err(&edit(S01, group, "")), "BG-23 VAT breakdown is missing");
}

#[test]
fn optional_terms_may_be_absent() {
    let terms = "<ram:SpecifiedTradePaymentTerms><ram:Description>Zahlbar innerhalb 30 Tagen ohne Abzug</ram:Description><ram:DueDateDateTime><udt:DateTimeString format=\"102\">20261212</udt:DateTimeString></ram:DueDateDateTime></ram:SpecifiedTradePaymentTerms>";
    let inv = read_str(&edit(S01, terms, "")).unwrap();
    assert_eq!((inv.due_date, inv.payment_terms), (None, None));

    let inv = read_str(&edit(
        S01,
        "<ram:BuyerReference>PO-4711</ram:BuyerReference>",
        "",
    ))
    .unwrap();
    assert_eq!(inv.buyer_reference, None);

    // Category O (not subject to VAT) has no rate.
    let line_tax = "<ram:TypeCode>VAT</ram:TypeCode><ram:CategoryCode>S</ram:CategoryCode><ram:RateApplicablePercent>19</ram:RateApplicablePercent>";
    let inv = read_str(&edit(
        S01,
        line_tax,
        "<ram:TypeCode>VAT</ram:TypeCode><ram:CategoryCode>O</ram:CategoryCode>",
    ))
    .unwrap();
    assert_eq!(inv.lines[0].vat_category, "O");
    assert_eq!(inv.lines[0].vat_rate, None);
}

/// BT-120 and BT-121 say why a VAT group has no VAT. An empty element is not an absent one: CEN's
/// rules only ask whether it is there.
#[test]
fn the_exemption_reason_of_a_vat_group_is_read() {
    let group = "<ram:BasisAmount>1000.00</ram:BasisAmount><ram:CategoryCode>S</ram:CategoryCode>";
    let with = |text: &str, code: &str| edit(S01, group, &format!("{text}{group}{code}"));
    let reason = |text: &str, code: &str| {
        let group = read_str(&with(text, code)).unwrap().vat_breakdown.remove(0);
        (group.exemption_reason, group.exemption_reason_code)
    };
    let text = "<ram:ExemptionReason> Reverse charge </ram:ExemptionReason>";
    let code = "<ram:ExemptionReasonCode>VATEX-EU-AE</ram:ExemptionReasonCode>";
    let some = |s: &str| Some(s.to_owned());
    assert_eq!(reason(text, ""), (some("Reverse charge"), None));
    assert_eq!(reason("", code), (None, some("VATEX-EU-AE")));
    assert_eq!(reason("<ram:ExemptionReason/>", ""), (some(""), None));
    assert_eq!(
        reason("", "<ram:ExemptionReasonCode> </ram:ExemptionReasonCode>"),
        (None, some(""))
    );
    assert_eq!(
        err(&with(&text.repeat(2), "")),
        "BT-120 VAT exemption reason text (VAT breakdown 1) \"ExemptionReason\" is not valid: \
         appears more than once"
    );
}

// ---- Values that cannot be read ----------------------------------------------------------------

#[test]
fn bad_dates_are_refused() {
    let issue = "<udt:DateTimeString format=\"102\">20261112</udt:DateTimeString>";
    assert_eq!(
        err(&edit(
            S01,
            issue,
            "<udt:DateTimeString format=\"102\">20261131</udt:DateTimeString>"
        )),
        "BT-2 issue date \"20261131\" is not valid: no such day"
    );
    assert_eq!(
        err(&edit(
            S01,
            issue,
            "<udt:DateTimeString format=\"102\">2026-11-12</udt:DateTimeString>"
        )),
        "BT-2 issue date \"2026-11-12\" is not valid: not 8 digits YYYYMMDD (format 102)"
    );
    assert_eq!(
        err(&edit(
            S01,
            issue,
            "<udt:DateTimeString format=\"610\">202611</udt:DateTimeString>"
        )),
        "BT-2 issue date \"610\" is not valid: the date format must be 102 (YYYYMMDD)"
    );
    assert_eq!(
        err(&edit(
            S01,
            issue,
            "<udt:DateTimeString>20261112</udt:DateTimeString>"
        )),
        "BT-2 issue date \"\" is not valid: the date format must be 102 (YYYYMMDD)"
    );
    assert_eq!(
        err(&edit(
            S01,
            "<udt:DateTimeString format=\"102\">20261212</udt:DateTimeString>",
            "<udt:DateTimeString format=\"102\">20260229</udt:DateTimeString>",
        )),
        "BT-9 payment due date \"20260229\" is not valid: no such day"
    );
}

/// A `Decimal` holds 38 digits. A longer value is refused, even when only zeros would be cut off:
/// the record keeps the decimals the file writes.
#[test]
fn a_value_of_more_than_38_digits_is_refused_not_shortened() {
    let net = "<ram:TaxBasisTotalAmount>1000.00<";
    let with_net = |v: &str| read_str(&edit(S01, net, &net.replace("1000.00", v)));
    let longest = format!("1000.{}", "0".repeat(34));
    assert_eq!(
        with_net(&longest).unwrap().totals.without_vat.to_string(),
        longest
    );
    let too_long = format!("{longest}0");
    assert_eq!(
        with_net(&too_long).unwrap_err().to_string(),
        format!("BT-109 total without VAT \"{too_long}\" is not valid: it has more than 38 digits")
    );
}

#[test]
fn amounts_must_be_plain_decimals() {
    let e = err(&edit(
        S01,
        "<ram:ChargeAmount>25.00</ram:ChargeAmount>",
        "<ram:ChargeAmount>25,00</ram:ChargeAmount>",
    ));
    assert!(
        e.starts_with("BT-146 item net price (line 1) \"25,00\" is not valid: "),
        "{e}"
    );
    for bad in [
        "1.190,00", "1e3", "1 190.00", "NaN", ".", "+", "-", "+-1190", "1190..", "--1", "",
        "1190.0.", "1.190.00", ".5.", "+11.90.",
    ] {
        let e = err(&edit(
            S01,
            "<ram:GrandTotalAmount>1190.00</ram:GrandTotalAmount>",
            &format!("<ram:GrandTotalAmount>{bad}</ram:GrandTotalAmount>"),
        ));
        assert!(e.starts_with("BT-112 total with VAT "), "{bad}: {e}");
    }
    // The other lexical forms of xs:decimal are read (the CEN example huf_example_cii.xml
    // writes the quantity "64.").
    for (good, value) in [
        ("+1190.00", "1190.00"),
        ("1190.", "1190"),
        ("+1190.", "1190"),
        (".5", "0.5"),
        ("-.5", "-0.5"),
        ("+.50", "0.50"),
    ] {
        let inv = read_str(&edit(
            S01,
            "<ram:GrandTotalAmount>1190.00</ram:GrandTotalAmount>",
            &format!("<ram:GrandTotalAmount>{good}</ram:GrandTotalAmount>"),
        ))
        .unwrap_or_else(|e| panic!("{good}: {e}"));
        assert_eq!(inv.totals.with_vat, dec(value), "{good}");
        assert_eq!(inv.totals.with_vat.to_string(), value, "{good}");
    }
    // Surrounding white space is not part of the value.
    let inv = read_str(&edit(
        S01,
        "<ram:GrandTotalAmount>1190.00</ram:GrandTotalAmount>",
        "<ram:GrandTotalAmount>\n  1190.00\n</ram:GrandTotalAmount>",
    ))
    .unwrap();
    assert_eq!(inv.totals.with_vat, dec("1190.00"));
}

#[test]
fn a_term_given_twice_is_refused() {
    let e = err(&edit(
        S01,
        "<ram:ID>RE-2026-4711</ram:ID>",
        "<ram:ID>RE-2026-4711</ram:ID><ram:ID>RE-2026-9999</ram:ID>",
    ));
    assert_eq!(
        e,
        "BT-1 invoice number \"ID\" is not valid: appears more than once"
    );

    let e = err(&edit(
        S01,
        "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount>",
        "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount><ram:TaxTotalAmount>1.00</ram:TaxTotalAmount>",
    ));
    assert_eq!(
        e,
        "BT-110 total VAT amount \"1.00\" is not valid: appears more than once"
    );
}

#[test]
fn a_value_with_markup_inside_is_refused_and_comments_are_skipped() {
    let e = err(&edit(
        S01,
        "<ram:ID>RE-2026-4711</ram:ID>",
        "<ram:ID>RE-<b>2026</b>-4711</ram:ID>",
    ));
    assert_eq!(
        e,
        "BT-1 invoice number \"b\" is not valid: holds an element where a value is expected"
    );
    let inv = read_str(&edit(
        S01,
        "<ram:ID>RE-2026-4711</ram:ID>",
        "<ram:ID>RE-2026<!-- x -->-4711</ram:ID>",
    ))
    .unwrap();
    assert_eq!(inv.number, "RE-2026-4711");
}

// ---- Choices of the mapping --------------------------------------------------------------------

#[test]
fn the_vat_id_is_scheme_va_never_the_tax_number() {
    let seller_va = "<ram:SpecifiedTaxRegistration><ram:ID schemeID=\"VA\">DE000000001</ram:ID></ram:SpecifiedTaxRegistration>";
    let fc_only = edit(
        S01,
        seller_va,
        "<ram:SpecifiedTaxRegistration><ram:ID schemeID=\"FC\">201/113/40209</ram:ID></ram:SpecifiedTaxRegistration>",
    );
    assert_eq!(read_str(&fc_only).unwrap().seller.vat_id, None);

    let fc_then_va = edit(
        S01,
        seller_va,
        &format!(
            "<ram:SpecifiedTaxRegistration><ram:ID schemeID=\"FC\">201/113/40209</ram:ID></ram:SpecifiedTaxRegistration>{seller_va}"
        ),
    );
    assert_eq!(
        read_str(&fc_then_va).unwrap().seller.vat_id.as_deref(),
        Some("DE000000001")
    );

    let two_va = edit(S01, seller_va, &format!("{seller_va}{seller_va}"));
    assert_eq!(
        err(&two_va),
        "BT-31 seller VAT identifier \"DE000000001\" is not valid: appears more than once"
    );
}

#[test]
fn vat_total_in_another_currency_is_bt_111() {
    let inv = read_str(&edit(
        S01,
        "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount>",
        "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount><ram:TaxTotalAmount currencyID=\"SEK\">2090.00</ram:TaxTotalAmount>",
    ))
    .unwrap();
    assert_eq!(inv.totals.vat_total, Some(dec("190.00")));
    assert_eq!(inv.totals.vat_total_accounting, Some(dec("2090.00")));
}

/// Sample 01 with BT-6 `vat_currency` and the VAT totals `totals` in place of its one total.
fn with_vat_currency(vat_currency: &str, totals: &str) -> String {
    let s = edit(
        S01,
        "<ram:InvoiceCurrencyCode>EUR</ram:InvoiceCurrencyCode>",
        &format!(
            "<ram:TaxCurrencyCode>{vat_currency}</ram:TaxCurrencyCode><ram:InvoiceCurrencyCode>EUR</ram:InvoiceCurrencyCode>"
        ),
    );
    edit(
        &s,
        "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount>",
        totals,
    )
}

#[test]
fn bt_6_is_read_and_absent_by_default() {
    assert_eq!(read_str(S01).unwrap().vat_accounting_currency, None);
    let inv = read_str(&with_vat_currency(
        "SEK",
        "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount><ram:TaxTotalAmount currencyID=\"SEK\">2090.00</ram:TaxTotalAmount>",
    ))
    .unwrap();
    assert_eq!(inv.vat_accounting_currency.as_deref(), Some("SEK"));
    assert_eq!(inv.totals.vat_total, Some(dec("190.00")));
    assert_eq!(inv.totals.vat_total_accounting, Some(dec("2090.00")));
}

#[test]
fn with_bt_6_the_currency_decides_not_the_order() {
    let inv = read_str(&with_vat_currency(
        "SEK",
        "<ram:TaxTotalAmount currencyID=\"SEK\">2090.00</ram:TaxTotalAmount><ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount>",
    ))
    .unwrap();
    assert_eq!(inv.totals.vat_total, Some(dec("190.00")));
    assert_eq!(inv.totals.vat_total_accounting, Some(dec("2090.00")));
}

/// Bug B of the review: EN 16931 lets BT-6 equal BT-5, and then the file has two totals in one
/// currency. They were refused as a duplicate; now the first is BT-110 and the second BT-111.
#[test]
fn when_bt_6_equals_bt_5_the_order_decides() {
    let inv = read_str(&with_vat_currency(
        "EUR",
        "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount><ram:TaxTotalAmount currencyID=\"EUR\">190.01</ram:TaxTotalAmount>",
    ))
    .unwrap();
    assert_eq!(inv.vat_accounting_currency.as_deref(), Some("EUR"));
    assert_eq!(inv.totals.vat_total, Some(dec("190.00")));
    assert_eq!(inv.totals.vat_total_accounting, Some(dec("190.01")));

    // One total only (as in CEN's sample-discount-price.xml): it is BT-110; that BT-111 is
    // missing is for validation (BR-53) to say.
    let inv = read_str(&with_vat_currency(
        "EUR",
        "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount>",
    ))
    .unwrap();
    assert_eq!(inv.totals.vat_total, Some(dec("190.00")));
    assert_eq!(inv.totals.vat_total_accounting, None);

    let e = err(&with_vat_currency(
        "EUR",
        "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount><ram:TaxTotalAmount currencyID=\"EUR\">190.01</ram:TaxTotalAmount><ram:TaxTotalAmount currencyID=\"EUR\">190.02</ram:TaxTotalAmount>",
    ));
    assert_eq!(
        e,
        "BT-111 total VAT amount in accounting currency \"190.02\" is not valid: appears more than once"
    );
}

#[test]
fn with_bt_6_a_total_in_a_third_currency_is_refused() {
    let want = "BT-111 total VAT amount in accounting currency \"200.00\" is not valid: its currency USD is neither the invoice currency EUR nor the VAT accounting currency SEK";
    let e = err(&with_vat_currency(
        "SEK",
        "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount><ram:TaxTotalAmount currencyID=\"USD\">200.00</ram:TaxTotalAmount>",
    ));
    assert_eq!(e, want);

    let e = err(&with_vat_currency(
        "EUR",
        "<ram:TaxTotalAmount currencyID=\"EUR\">190.00</ram:TaxTotalAmount><ram:TaxTotalAmount currencyID=\"USD\">200.00</ram:TaxTotalAmount>",
    ));
    assert_eq!(e, want.replace("currency SEK", "currency EUR"));
}

// ---- Depth limit (prescan) ----------------------------------------------------------------------

const TOO_DEEP: &str = "not well-formed XML: elements are nested more than 100 deep";

/// `n` nested elements, each opened with `open` and closed with `</x>`.
fn nested(n: usize, open: &str) -> String {
    format!("{}{}", open.repeat(n), "</x>".repeat(n))
}

/// Sample 01 with `inner` as the first child of `rsm:ExchangedDocument`, which is at depth 2: an
/// element at the top of `inner` is at depth 3.
fn with_document_child(inner: &str) -> String {
    edit(
        S01,
        "<rsm:ExchangedDocument>",
        &format!("<rsm:ExchangedDocument>{inner}"),
    )
}

#[test]
fn the_depth_limit_is_100() {
    assert_eq!(DEPTH_LIMIT, 100);
    let inv = read_str(&with_document_child(&nested(98, "<x>"))).unwrap();
    assert_eq!(inv.number, "RE-2026-4711");
    assert_eq!(err(&with_document_child(&nested(99, "<x>"))), TOO_DEEP);
}

#[test]
fn a_self_closing_element_counts_at_its_own_depth_and_closes_itself() {
    // At depth 100 it is allowed, at depth 101 it is not.
    let at = |d: usize| with_document_child(&nested(d - 3, "<x>").replacen("</x>", "<y/></x>", 1));
    assert!(read_str(&at(100)).is_ok());
    assert_eq!(err(&at(101)), TOO_DEEP);
    // Many self-closing siblings, or `/>` inside a quoted value, do not add up.
    assert!(read_str(&with_document_child(&"<y/>".repeat(1_000))).is_ok());
    assert_eq!(
        err(&with_document_child(&nested(99, "<x a=\"/>\" b='/>'>"))),
        TOO_DEEP
    );
}

#[test]
fn end_tags_bring_the_depth_back_down() {
    let siblings = nested(98, "<x>").repeat(20);
    assert!(read_str(&with_document_child(&siblings)).is_ok());
}

#[test]
fn tags_inside_a_comment_cdata_or_processing_instruction_are_not_nested() {
    let fake = "<x>".repeat(200);
    for markup in [
        format!("<!-- {fake} -->"),
        format!("<![CDATA[ {fake} ]]>"),
        format!("<?obop {fake} ?>"),
    ] {
        assert!(
            read_str(&with_document_child(&markup)).is_ok(),
            "{markup:.20}"
        );
    }
}

#[test]
fn deeply_nested_namespace_declarations_are_refused() {
    // The input of the review of #247: one prefix declared per level, 4,000 levels deep, took
    // 47 s in a release build before the depth limit. The namespace limit now refuses it first,
    // at level 65; the depth limit keeps its own tests above.
    let open: String = (0..4_000)
        .map(|i| format!("<p{i}:e xmlns:p{i}=\"u\">"))
        .collect();
    let close: String = (0..4_000).rev().map(|i| format!("</p{i}:e>")).collect();
    assert_eq!(err(&format!("{open}{close}")), TOO_MANY_NAMESPACES);
}

// ---- Namespace limit (prescan) -----------------------------------------------------------------

const TOO_MANY_NAMESPACES: &str =
    "not well-formed XML: more than 64 namespace declarations are in scope";

/// ` xmlns:p0="urn:p0" xmlns:p1="urn:p1" ...`, `n` declarations, prefixes from `from` on.
fn declarations(from: usize, n: usize) -> String {
    (from..from + n)
        .map(|i| format!(" xmlns:p{i}=\"urn:p{i}\""))
        .collect()
}

#[test]
fn the_namespace_limit_is_64_in_scope() {
    assert_eq!(NAMESPACES_LIMIT, 64);
    // The root of sample 01 declares 4, so 60 more on a child make 64 in scope.
    let inv = read_str(&with_document_attributes(&declarations(0, 60))).unwrap();
    assert_eq!(inv.number, "RE-2026-4711");
    assert_eq!(
        err(&with_document_attributes(&declarations(0, 61))),
        TOO_MANY_NAMESPACES
    );
    // Declarations of the ancestors count, even when each element declares only a few.
    let chain: String = (0..30)
        .map(|i| format!("<x{}>", declarations(2 * i, 2)))
        .collect::<String>()
        + &"</x>".repeat(30);
    assert!(read_str(&with_document_child(&chain)).is_ok());
    let chain = chain.replacen("<x", &format!("<x{}", declarations(100, 1)), 1);
    assert_eq!(err(&with_document_child(&chain)), TOO_MANY_NAMESPACES);
}

#[test]
fn a_namespace_leaves_scope_at_its_end_tag() {
    // 40 + 40 would be too many together; as siblings, each is 44 in scope.
    let open = format!(
        "<x{}></x><x{}></x>",
        declarations(0, 40),
        declarations(40, 40)
    );
    assert!(read_str(&with_document_child(&open)).is_ok());
    let closed = format!("<y{}/><y{}/>", declarations(0, 40), declarations(40, 40));
    assert!(read_str(&with_document_child(&closed)).is_ok());
}

#[test]
fn the_default_namespace_counts_and_other_attributes_do_not() {
    // 60 on the child plus the 4 of the root is the limit; one more `xmlns` (even with white
    // space around `=`) is over it, an attribute that only starts with `xmlns` is not.
    let base = declarations(0, 60);
    assert_eq!(
        err(&with_document_attributes(&format!(
            "{base} xmlns = \"urn:d\""
        ))),
        TOO_MANY_NAMESPACES
    );
    assert!(read_str(&with_document_attributes(&format!("{base} xmlnsx=\"1\""))).is_ok());
    assert!(
        read_str(&with_document_attributes(&format!(
            "{base} a=\"xmlns:q=1\""
        )))
        .is_ok()
    );
}

/// The review's case: shallow nesting with many declarations, then many small elements that
/// each declare one more. It used to cost about 800 times the input in memory.
#[test]
fn a_namespace_fan_out_is_refused_before_parsing() {
    let deep: String = (0..98)
        .map(|i| format!("<x{}>", declarations(64 * i, 64)))
        .collect();
    let xml = format!(
        "{deep}{}{}",
        "<y xmlns:z=\"u\"/>".repeat(20_000),
        "</x>".repeat(98)
    );
    assert_eq!(err(&xml), TOO_MANY_NAMESPACES);
}

// ---- Large files --------------------------------------------------------------------------------

#[test]
fn a_file_larger_than_50_mb_is_read_with_a_warning() {
    assert_eq!(LARGE_FILE_BYTES, 50_000_000);
    assert_eq!(size_warning(S01.len()), None);
    assert_eq!(size_warning(LARGE_FILE_BYTES), None);
    let mut big = S01.as_bytes().to_vec();
    big.resize(LARGE_FILE_BYTES + 1, b' ');
    assert_eq!(
        size_warning(big.len()).as_deref(),
        Some(
            "the file is larger than 50 MB (50.0 MB); it was read, but an e-invoice is rarely this large"
        )
    );
    // A large file is not refused: trailing white space after the root is allowed.
    assert_eq!(read(&big).unwrap().number, "RE-2026-4711");
}
