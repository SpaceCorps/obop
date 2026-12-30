//! The one record every syntax is read into: the EN 16931 business terms obop uses, named by
//! their numbers (BT-n, BG-n) so that each field can be traced to the standard.

use std::fmt;

use obop_values::Decimal;

/// An invoice or credit note, whatever syntax it came in.
///
/// Amounts, quantities and rates are exact [`Decimal`]s as written in the file (`25.00` keeps
/// its two places). Nothing is checked beyond what is needed to read a term: the totals are
/// not added up and the business rules (BR-*) are not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EInvoice {
    /// Which standard and syntax, from BT-24 and the root element.
    pub format: Format,
    /// BT-24 specification identifier, as written.
    pub specification: String,
    /// BT-3 invoice type code (UNTDID 1001): 380 invoice, 381 credit note, ...
    pub type_code: String,
    /// BT-1 invoice number.
    pub number: String,
    /// BT-2 issue date.
    pub issue_date: Date,
    /// BT-9 payment due date.
    pub due_date: Option<Date>,
    /// BT-5 invoice currency code (ISO 4217), for example `EUR`.
    pub currency: String,
    /// BT-6 VAT accounting currency code (ISO 4217), when VAT is accounted in another currency
    /// than BT-5. EN 16931 lets it equal BT-5; Peppol does not (PEPPOL-EN16931-R005), which is
    /// validation's to say.
    pub vat_accounting_currency: Option<String>,
    /// BT-10 buyer reference (in Germany: the Leitweg-ID or an order reference).
    pub buyer_reference: Option<String>,
    /// BT-20 payment terms, as written.
    pub payment_terms: Option<String>,
    /// BT-25 preceding invoice reference: the invoice a credit note corrects. EN 16931 allows
    /// several (BG-3); only the first is kept.
    pub preceding_invoice: Option<String>,
    /// BG-4 seller.
    pub seller: Party,
    /// BG-7 buyer.
    pub buyer: Party,
    /// BG-25 invoice lines, in file order; at least one.
    pub lines: Vec<Line>,
    /// BG-23 VAT breakdown, one group per category and rate, in file order; at least one.
    pub vat_breakdown: Vec<VatGroup>,
    /// BG-22 document totals.
    pub totals: Totals,
}

/// The standard and syntax of an e-invoice. Only the EN 16931 family is read: XRechnung and
/// Peppol BIS Billing 3.0 are national and network rule sets (CIUS) on top of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    /// XRechnung (Germany) in the UN/CEFACT CII syntax.
    XrechnungCii,
    /// XRechnung (Germany) in the UBL syntax.
    XrechnungUbl,
    /// Peppol BIS Billing 3.0 (UBL only).
    PeppolBis3,
    /// Plain EN 16931 (or another CIUS of it) in CII, for example ZUGFeRD / Factur-X EN 16931.
    En16931Cii,
    /// Plain EN 16931 (or another CIUS of it) in UBL.
    En16931Ubl,
}

impl Format {
    /// The stable name, as in `expected.json`: `xrechnung-cii`, `xrechnung-ubl`,
    /// `peppol-bis-3`, `en16931-cii`, `en16931-ubl`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::XrechnungCii => "xrechnung-cii",
            Self::XrechnungUbl => "xrechnung-ubl",
            Self::PeppolBis3 => "peppol-bis-3",
            Self::En16931Cii => "en16931-cii",
            Self::En16931Ubl => "en16931-ubl",
        }
    }

    /// The XML syntax of the format.
    pub(crate) fn syntax(self) -> Syntax {
        match self {
            Self::XrechnungCii | Self::En16931Cii => Syntax::Cii,
            Self::XrechnungUbl | Self::PeppolBis3 | Self::En16931Ubl => Syntax::Ubl,
        }
    }

    /// The format named by a BT-24 specification identifier in a document of `syntax`, or
    /// `None` when the identifier does not claim EN 16931 (for example Factur-X MINIMUM).
    pub(crate) fn detect(syntax: Syntax, specification: &str) -> Option<Self> {
        // XRechnung 2.x and 3.x: "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0".
        const XRECHNUNG: &str = "#urn:xeinkauf.de:kosit:xrechnung_";
        // Peppol BIS Billing 3.0: "urn:cen.eu:en16931:2017#compliant#urn:fdc:peppol.eu:2017:poacc:billing:3.0".
        const PEPPOL: &str = "#urn:fdc:peppol.eu:2017:poacc:billing:3.0";
        const EN16931: &str = "urn:cen.eu:en16931:2017";
        if !specification.starts_with(EN16931) {
            return None;
        }
        let xrechnung = specification.contains(XRECHNUNG);
        let peppol = specification.contains(PEPPOL);
        Some(match syntax {
            Syntax::Cii if xrechnung => Self::XrechnungCii,
            // Peppol BIS is UBL only; a CII file claiming it is plain EN 16931 CII.
            Syntax::Cii => Self::En16931Cii,
            Syntax::Ubl if xrechnung => Self::XrechnungUbl,
            Syntax::Ubl if peppol => Self::PeppolBis3,
            Syntax::Ubl => Self::En16931Ubl,
        })
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What BT-24 holds for a file of the XRechnung extension, before its version.
const XRECHNUNG_EXTENSION: &str = "#conformant#urn:xeinkauf.de:kosit:extension:xrechnung_";

/// Whether a BT-24 specification identifier names the XRechnung extension.
pub(crate) fn is_xrechnung_extension(specification: &str) -> bool {
    specification.contains(XRECHNUNG_EXTENSION)
}

impl EInvoice {
    /// Whether the invoice uses the XRechnung extension of KoSIT.
    pub(crate) fn is_xrechnung_extension(&self) -> bool {
        is_xrechnung_extension(&self.specification)
    }
}

/// The XML syntax of a document, decided by the namespace and local name of its root element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Syntax {
    /// UN/CEFACT Cross Industry Invoice D16B.
    Cii,
    /// OASIS UBL 2.1, an `Invoice` or a `CreditNote`.
    Ubl,
}

/// A party: BG-4 seller or BG-7 buyer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Party {
    /// BT-27 seller name or BT-44 buyer name.
    pub name: String,
    /// BT-31 seller or BT-48 buyer VAT identifier, with its country prefix (`DE...`).
    pub vat_id: Option<String>,
}

/// BG-25 an invoice line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// BT-126 line identifier.
    pub id: String,
    /// BT-153 item name.
    pub name: String,
    /// BT-129 invoiced quantity.
    pub quantity: Decimal,
    /// BT-130 unit of measure code (UN/ECE Rec 20), for example `H87` piece or `HUR` hour.
    pub unit_code: String,
    /// BT-146 item net price, per [`price_base_quantity`](Self::price_base_quantity) units.
    pub net_price: Decimal,
    /// BT-149 item price base quantity; absent means 1.
    pub price_base_quantity: Option<Decimal>,
    /// BT-131 line net amount.
    pub net_amount: Decimal,
    /// BT-151 VAT category code (UNTDID 5305): S, Z, E, AE, K, G, O, L, M.
    pub vat_category: String,
    /// BT-152 VAT rate in percent; absent for category O (not subject to VAT).
    pub vat_rate: Option<Decimal>,
}

/// BG-23 one VAT breakdown group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VatGroup {
    /// BT-118 VAT category code.
    pub category: String,
    /// BT-119 VAT rate in percent; absent for category O.
    pub rate: Option<Decimal>,
    /// BT-116 taxable amount of the group.
    pub taxable_amount: Decimal,
    /// BT-117 VAT amount of the group.
    pub tax_amount: Decimal,
    /// BT-120 why the group has no VAT, as text. An empty element is `Some("")`, not `None`: the
    /// rules that ask for a reason (BR-E-10 and the same rule of the other categories) only ask
    /// whether the element is there.
    pub exemption_reason: Option<String>,
    /// BT-121 the same as a code of the VATEX list, for example `VATEX-EU-AE`; `Some("")` as for
    /// BT-120.
    pub exemption_reason_code: Option<String>,
}

/// BG-22 document totals, in the invoice currency (BT-5) unless said otherwise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Totals {
    /// BT-106 sum of the line net amounts.
    pub line_net_total: Decimal,
    /// BT-107 sum of the document level allowances.
    pub allowance_total: Option<Decimal>,
    /// BT-108 sum of the document level charges.
    pub charge_total: Option<Decimal>,
    /// BT-109 total without VAT.
    pub without_vat: Decimal,
    /// BT-110 total VAT, in the invoice currency.
    pub vat_total: Option<Decimal>,
    /// BT-111 total VAT in the VAT accounting currency (BT-6), also when BT-6 equals BT-5.
    pub vat_total_accounting: Option<Decimal>,
    /// BT-112 total with VAT.
    pub with_vat: Decimal,
    /// BT-113 amount already paid.
    pub prepaid: Option<Decimal>,
    /// BT-114 rounding amount.
    pub rounding: Option<Decimal>,
    /// BG-DEX-09 third-party payments, in file order: money collected for another
    /// company, which the XRechnung extension adds to the amount due (BR-DEX-09). Read only from a
    /// UBL file of that extension (BT-24); empty for every other file, CII ones included, for
    /// which KoSIT defines no such term.
    pub third_party_payments: Vec<ThirdPartyPayment>,
    /// BT-115 amount due for payment.
    pub due_payable: Decimal,
}

/// One third-party payment of the XRechnung extension (BG-DEX-09), as the file gives it. KoSIT
/// requires both fields; they are optional here so that an invoice that lacks one can be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThirdPartyPayment {
    /// BT-DEX-002 third-party payment amount.
    pub amount: Option<Decimal>,
    /// The `currencyID` of the amount, which must be the invoice currency (BT-5); blank counts as absent.
    pub currency: Option<String>,
}

/// A calendar date (proleptic Gregorian), always a real day. Written `YYYY-MM-DD`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    year: u16,
    month: u8,
    day: u8,
}

impl Date {
    /// The date, or `None` when there is no such day (`2026-11-31`, `2026-02-29`, month 13,
    /// year 0).
    pub fn new(year: u16, month: u8, day: u8) -> Option<Self> {
        if year == 0 || !(1..=12).contains(&month) || day == 0 || day > days_in(year, month) {
            return None;
        }
        Some(Self { year, month, day })
    }

    pub fn year(self) -> u16 {
        self.year
    }

    pub fn month(self) -> u8 {
        self.month
    }

    pub fn day(self) -> u8 {
        self.day
    }

    /// Parse `YYYYMMDD`, the date format 102 of UNTDID 2379 that CII uses. The reason is in
    /// English for [`ReadError::Invalid`](crate::ReadError::Invalid).
    pub fn parse_102(s: &str) -> Result<Self, &'static str> {
        let b = s.as_bytes();
        if b.len() != 8 || !b.iter().all(u8::is_ascii_digit) {
            return Err("not 8 digits YYYYMMDD (format 102)");
        }
        let n = |r: std::ops::Range<usize>| s[r].parse::<u16>().unwrap_or(0);
        Self::new(n(0..4), n(4..6) as u8, n(6..8) as u8).ok_or("no such day")
    }

    /// Parse `YYYY-MM-DD`, the form UBL uses (an `xsd:date` without a time zone, as EN 16931
    /// requires). The reason is in English for [`ReadError::Invalid`](crate::ReadError::Invalid).
    pub fn parse_iso(s: &str) -> Result<Self, &'static str> {
        let b = s.as_bytes();
        let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
        if b.len() != 10
            || b[4] != b'-'
            || b[7] != b'-'
            || !digits(0..4)
            || !digits(5..7)
            || !digits(8..10)
        {
            return Err("not YYYY-MM-DD");
        }
        let n = |r: std::ops::Range<usize>| s[r].parse::<u16>().unwrap_or(0);
        Self::new(n(0..4), n(5..7) as u8, n(8..10) as u8).ok_or("no such day")
    }
}

fn days_in(year: u16, month: u8) -> u8 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_dates_are_real_days_without_a_zone() {
        assert_eq!(
            Date::parse_iso("2026-11-14").unwrap(),
            Date::new(2026, 11, 14).unwrap()
        );
        assert_eq!(Date::parse_iso("2026-11-31"), Err("no such day"));
        assert_eq!(Date::parse_iso("2026-02-29"), Err("no such day"));
        for bad in [
            "20261114",
            "2026-11-14Z",
            "2026-11-14+01:00",
            "2026-1-14",
            "2026/11/14",
            "26-11-14",
            "",
            "2026-11-1a",
        ] {
            assert_eq!(Date::parse_iso(bad), Err("not YYYY-MM-DD"), "{bad}");
        }
    }

    #[test]
    fn dates_are_real_days() {
        assert_eq!(
            Date::parse_102("20261112").unwrap().to_string(),
            "2026-11-12"
        );
        assert_eq!(
            Date::parse_102("20240229").unwrap().to_string(),
            "2024-02-29"
        );
        assert_eq!(Date::parse_102("20261131"), Err("no such day"));
        assert_eq!(Date::parse_102("20260229"), Err("no such day"));
        assert_eq!(Date::parse_102("21000229"), Err("no such day"));
        assert!(Date::parse_102("20000229").is_ok());
        assert_eq!(Date::parse_102("20261301"), Err("no such day"));
        assert_eq!(Date::parse_102("20261100"), Err("no such day"));
        assert_eq!(Date::parse_102("00001112"), Err("no such day"));
        for bad in [
            "2026-11-12",
            "2026111",
            "202611120",
            "2026111a",
            "",
            "２０２６１１１２",
        ] {
            assert_eq!(
                Date::parse_102(bad),
                Err("not 8 digits YYYYMMDD (format 102)"),
                "{bad}"
            );
        }
    }

    #[test]
    fn format_names_match_expected_json() {
        let spec = "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0";
        assert_eq!(
            Format::detect(Syntax::Cii, spec),
            Some(Format::XrechnungCii)
        );
        assert_eq!(Format::XrechnungCii.to_string(), "xrechnung-cii");
        let factur_x = "urn:cen.eu:en16931:2017#conformant#urn:factur-x.eu:1p0:extended";
        assert_eq!(
            Format::detect(Syntax::Cii, factur_x),
            Some(Format::En16931Cii)
        );
        assert_eq!(
            Format::detect(Syntax::Cii, "urn:factur-x.eu:1p0:minimum"),
            None
        );

        assert_eq!(
            Format::detect(Syntax::Ubl, spec),
            Some(Format::XrechnungUbl)
        );
        let peppol = "urn:cen.eu:en16931:2017#compliant#urn:fdc:peppol.eu:2017:poacc:billing:3.0";
        assert_eq!(
            Format::detect(Syntax::Ubl, peppol),
            Some(Format::PeppolBis3)
        );
        assert_eq!(
            Format::detect(Syntax::Cii, peppol),
            Some(Format::En16931Cii)
        );
        assert_eq!(
            Format::detect(Syntax::Ubl, "urn:cen.eu:en16931:2017"),
            Some(Format::En16931Ubl)
        );
        let names: Vec<&str> = [
            Format::XrechnungCii,
            Format::XrechnungUbl,
            Format::PeppolBis3,
            Format::En16931Cii,
            Format::En16931Ubl,
        ]
        .map(Format::as_str)
        .to_vec();
        assert_eq!(
            names,
            [
                "xrechnung-cii",
                "xrechnung-ubl",
                "peppol-bis-3",
                "en16931-cii",
                "en16931-ubl"
            ]
        );
    }
}
