//! Every official sample is read: the KoSIT XRechnung testsuite (committed), the CEN EN 16931
//! examples and the OpenPeppol BIS Billing 3.0 examples (fetched; `testdata/e-invoices/README.md`).
//!
//! These files are valid at their source, so each one must be read, except the few listed in
//! [`REFUSED`] with the reason. What is read is held to the totals rules of EN 16931 that need
//! nothing but the record (BR-CO-10, BR-CO-13, BR-CO-15, BR-CO-16): a reader that misplaces an
//! amount breaks one of them. The fetched sets skip locally when missing and fail in CI.

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use obop_edi::{EInvoice, Format, read, validate};
use obop_values::Decimal;

/// Official files the reader refuses, with the start of the error and why that is right.
const REFUSED: &[(&str, &str, &str)] = &[
    (
        "cen/cii/examples/CII-BR-CO-10-RoundingIssue.xml",
        "BT-24 specification identifier \"urn:ferd:CrossIndustryDocument:invoice:1p0:comfort\" is not valid",
        "ZUGFeRD 1.0 COMFORT, not EN 16931",
    ),
    (
        "cen/cii/examples/CII_business_example_02.xml",
        "BT-24 specification identifier \"urn:ferd:CrossIndustryDocument:invoice:1p0:comfort\" is not valid",
        "ZUGFeRD 1.0 COMFORT, not EN 16931",
    ),
    (
        "cen/cii/examples/CII_business_example_Z.xml",
        "BT-24 specification identifier \"urn:ferd:CrossIndustryDocument:invoice:1p0:comfort\" is not valid",
        "ZUGFeRD 1.0 COMFORT, not EN 16931",
    ),
];

/// BT-24 of the XRechnung extension: `...#conformant#urn:xeinkauf.de:kosit:extension:xrechnung_3.0`.
const XRECHNUNG_EXTENSION: &str = "#conformant#urn:xeinkauf.de:kosit:extension:";

/// The format a file must be read as, from its set and name.
fn expected_format(set: &str, path: &str) -> &'static [Format] {
    match set {
        "kosit" if path.ends_with("_ubl.xml") => &[Format::XrechnungUbl],
        "kosit" if path.ends_with("_uncefact.xml") => &[Format::XrechnungCii],
        "peppol" => &[Format::PeppolBis3],
        "cen" if path.starts_with("ubl/") => {
            &[Format::En16931Ubl, Format::XrechnungUbl, Format::PeppolBis3]
        }
        "cen" if path.starts_with("cii/") => &[Format::En16931Cii, Format::XrechnungCii],
        _ => panic!("{set}/{path}: no expected format"),
    }
}

fn sum(values: impl Iterator<Item = Decimal>) -> Decimal {
    values.fold(Decimal::zero(2), |a, b| a.checked_add(b).unwrap())
}

fn or_zero(v: Option<Decimal>) -> Decimal {
    v.unwrap_or(Decimal::zero(2))
}

/// The totals rules of EN 16931 that need only the record. Decimal equality compares values,
/// so `100.0` equals `100.00`.
fn totals_hold(name: &str, inv: &EInvoice) {
    let t = &inv.totals;
    assert!(!inv.lines.is_empty(), "{name}: no lines");
    assert!(!inv.vat_breakdown.is_empty(), "{name}: no VAT breakdown");
    assert_eq!(
        sum(inv.lines.iter().map(|l| l.net_amount)),
        t.line_net_total,
        "{name}: BR-CO-10 sum of line net amounts"
    );
    assert_eq!(
        t.line_net_total
            .checked_sub(or_zero(t.allowance_total))
            .unwrap()
            .checked_add(or_zero(t.charge_total))
            .unwrap(),
        t.without_vat,
        "{name}: BR-CO-13 total without VAT"
    );
    assert_eq!(
        t.without_vat.checked_add(or_zero(t.vat_total)).unwrap(),
        t.with_vat,
        "{name}: BR-CO-15 total with VAT"
    );
    // The XRechnung extension adds third-party payments (BT-DEX-002) to the amount due and
    // replaces BR-CO-16 with BR-DEX-09. Other files have none.
    assert!(
        t.third_party_payments.is_empty() || inv.specification.contains(XRECHNUNG_EXTENSION),
        "{name}: third-party payments outside the extension"
    );
    assert_eq!(
        t.with_vat
            .checked_sub(or_zero(t.prepaid))
            .unwrap()
            .checked_add(or_zero(t.rounding))
            .unwrap()
            .checked_add(sum(t
                .third_party_payments
                .iter()
                .map(|p| p.amount.expect("BR-DEX-11"))))
            .unwrap(),
        t.due_payable,
        "{name}: BR-CO-16 or BR-DEX-09 amount due"
    );
}

/// Read one file; returns its format, or `None` when it is a listed refusal.
fn check(set: &str, path: &str, file: &Path) -> Option<Format> {
    let name = format!("{set}/{path}");
    let bytes = std::fs::read(file).unwrap_or_else(|e| panic!("{name}: {e}"));
    let refused = REFUSED.iter().find(|(f, _, _)| *f == name);
    match (read(&bytes), refused) {
        (Ok(inv), None) => {
            assert!(
                expected_format(set, path).contains(&inv.format),
                "{name}: read as {}",
                inv.format
            );
            totals_hold(&name, &inv);
            // The same rules through validate(): no official sample is refused. One CEN credit
            // note has a BR-CO-25 warning (CEN dropped that rule from its validator).
            let found: Vec<String> = validate(&inv)
                .iter()
                .filter(|f| f.is_fatal())
                .map(|f| f.to_string())
                .collect();
            assert!(found.is_empty(), "{name}: {found:?}");
            Some(inv.format)
        }
        (Err(e), Some((_, start, _))) => {
            let e = e.to_string();
            assert!(e.starts_with(start), "{name}: refused with {e}");
            None
        }
        (Err(e), None) => panic!("{name}: an official sample is refused: {e}"),
        (Ok(inv), Some((_, _, why))) => {
            panic!(
                "{name} is listed as refused ({why}) but reads as {}",
                inv.format
            )
        }
    }
}

/// Every `.xml` under `dir`, relative, with `/` separators.
fn xml_under(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        let rel = format!("{prefix}{name}");
        if entry.file_type().unwrap().is_dir() {
            xml_under(&entry.path(), &format!("{rel}/"), out);
        } else if name.ends_with(".xml") {
            out.push(rel);
        }
    }
}

#[test]
fn every_kosit_business_case_is_read() {
    let dir = common::samples_dir().join("kosit");
    let mut files = Vec::new();
    xml_under(&dir, "", &mut files);
    let mut formats: BTreeMap<&str, usize> = BTreeMap::new();
    for path in &files {
        let format = check("kosit", path, &dir.join(path)).expect("no KoSIT file is refused");
        *formats.entry(format.as_str()).or_default() += 1;
    }
    assert_eq!(
        formats,
        BTreeMap::from([("xrechnung-cii", 22), ("xrechnung-ubl", 26)])
    );
}

#[test]
fn every_fetched_cen_and_peppol_example_is_read() {
    let mut missing = Vec::new();
    let mut read_by_set: BTreeMap<String, usize> = BTreeMap::new();
    let mut refused = 0;
    for f in common::fetch_list() {
        let file = f.local();
        if !file.is_file() {
            missing.push(format!("{}/{}", f.set, f.path));
            continue;
        }
        match check(&f.set, &f.path, &file) {
            Some(_) => *read_by_set.entry(f.set.clone()).or_default() += 1,
            None => refused += 1,
        }
    }
    common::report_missing(&missing);
    if missing.is_empty() {
        assert_eq!(
            refused,
            REFUSED.len(),
            "every listed refusal is an existing file"
        );
        assert_eq!(
            read_by_set,
            BTreeMap::from([("cen".to_owned(), 29), ("peppol".to_owned(), 26)])
        );
    }
}
