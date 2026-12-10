//! Every own sample read and compared with `testdata/e-invoices/own/expected.json`.
//!
//! Every key of `expected.json` is checked; a key this test does not know fails it, so the file
//! cannot promise something the reader is never held to.

use std::path::PathBuf;

use obop_edi::{EInvoice, Line, Party, read};
use obop_values::Decimal;
use serde_json::{Map, Value};

fn own_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/e-invoices/own")
}

fn sample(file: &str) -> Vec<u8> {
    std::fs::read(own_dir().join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

fn expected() -> Vec<Value> {
    let text = std::fs::read_to_string(own_dir().join("expected.json")).unwrap();
    match serde_json::from_str(&text).unwrap() {
        Value::Array(entries) => entries,
        other => panic!("expected.json is not an array: {other}"),
    }
}

/// Minor units as a decimal with two places: every own sample is in EUR (cents) or SEK (öre).
fn minor(v: &Value, what: &str) -> Decimal {
    let n = v
        .as_i64()
        .unwrap_or_else(|| panic!("{what}: {v} is not an integer"));
    Decimal::new(i128::from(n), 2).unwrap()
}

fn dec(v: &Value, what: &str) -> Decimal {
    let s = v
        .as_str()
        .unwrap_or_else(|| panic!("{what}: {v} is not a string"));
    Decimal::parse(s).unwrap_or_else(|e| panic!("{what}: {s:?}: {e}"))
}

fn str_of<'a>(v: &'a Value, what: &str) -> &'a str {
    v.as_str()
        .unwrap_or_else(|| panic!("{what}: {v} is not a string"))
}

fn obj<'a>(v: &'a Value, what: &str) -> &'a Map<String, Value> {
    v.as_object()
        .unwrap_or_else(|| panic!("{what}: {v} is not an object"))
}

#[test]
fn every_own_sample_reads_as_expected_json_says() {
    let entries = expected();
    assert!(!entries.is_empty());
    for entry in &entries {
        let entry = obj(entry, "entry");
        for key in entry.keys() {
            assert!(
                ["file", "expect", "note", "fields"].contains(&key.as_str()),
                "unknown entry key {key:?}"
            );
        }
        let file = str_of(&entry["file"], "file");
        let expect = str_of(&entry["expect"], file);
        let got = read(&sample(file));
        match &entry["fields"] {
            // A file that must not be read: the message starts as `expect` says.
            Value::Null => {
                let want = expect
                    .strip_prefix("error: ")
                    .unwrap_or_else(|| panic!("{file}: no fields, but expect is {expect:?}"));
                let message = got.expect_err(file).to_string();
                assert!(
                    message == want || message.starts_with(&format!("{want}: ")),
                    "{file}: got {message:?}, expected {want:?}"
                );
            }
            // A file that reads, whatever a later check says about it: 05 and 06 break rules
            // and 07 is a duplicate, which are not the reader's business.
            fields => {
                let invoice = got.unwrap_or_else(|e| panic!("{file}: {e}"));
                check_fields(file, &invoice, obj(fields, file));
            }
        }
    }
}

fn check_fields(file: &str, inv: &EInvoice, fields: &Map<String, Value>) {
    for (key, want) in fields {
        let what = format!("{file} {key}");
        match key.as_str() {
            "format" => assert_eq!(inv.format.as_str(), str_of(want, &what), "{what}"),
            "type_code" => assert_eq!(inv.type_code, str_of(want, &what), "{what}"),
            "number" => assert_eq!(inv.number, str_of(want, &what), "{what}"),
            "currency" => assert_eq!(inv.currency, str_of(want, &what), "{what}"),
            "issue_date" => assert_eq!(inv.issue_date.to_string(), str_of(want, &what), "{what}"),
            "due_date" => assert_eq!(
                inv.due_date.map(|d| d.to_string()).as_deref(),
                want.as_str(),
                "{what}"
            ),
            "preceding_invoice" => assert_eq!(
                inv.preceding_invoice.as_deref(),
                Some(str_of(want, &what)),
                "{what}"
            ),
            "seller" => check_party(&what, &inv.seller, obj(want, &what)),
            "buyer" => check_party(&what, &inv.buyer, obj(want, &what)),
            "lines" => {
                let want = want
                    .as_array()
                    .unwrap_or_else(|| panic!("{what} is not an array"));
                assert_eq!(inv.lines.len(), want.len(), "{what}: number of lines");
                for (i, (line, w)) in inv.lines.iter().zip(want).enumerate() {
                    let what = format!("{what}[{i}]");
                    check_line(&what, line, obj(w, &what));
                }
            }
            // Net is BT-109 (total without VAT), VAT is BT-110, gross is BT-112, due BT-115.
            "net_minor" => assert_eq!(inv.totals.without_vat, minor(want, &what), "{what}"),
            "vat_minor" => assert_eq!(inv.totals.vat_total, Some(minor(want, &what)), "{what}"),
            "gross_minor" => assert_eq!(inv.totals.with_vat, minor(want, &what), "{what}"),
            "due_payable_minor" => {
                assert_eq!(inv.totals.due_payable, minor(want, &what), "{what}")
            }
            other => panic!(
                "{file}: expected.json has the key {other:?}, which this test does not check"
            ),
        }
    }
    // When there is no preceding invoice in expected.json, the reader must not invent one.
    if !fields.contains_key("preceding_invoice") {
        assert_eq!(inv.preceding_invoice, None, "{file} preceding_invoice");
    }
}

fn check_party(what: &str, party: &Party, want: &Map<String, Value>) {
    for (key, w) in want {
        match key.as_str() {
            "name" => assert_eq!(party.name, str_of(w, what), "{what}.name"),
            "vat_id" => assert_eq!(party.vat_id.as_deref(), w.as_str(), "{what}.vat_id"),
            other => panic!("{what}: unchecked key {other:?}"),
        }
    }
}

fn check_line(what: &str, line: &Line, want: &Map<String, Value>) {
    for (key, w) in want {
        match key.as_str() {
            "name" => assert_eq!(line.name, str_of(w, what), "{what}.name"),
            "quantity" => assert_eq!(line.quantity, dec(w, what), "{what}.quantity"),
            "unit_price_minor" => {
                // expected.json gives the price of one unit: no base quantity (BT-149).
                assert_eq!(line.price_base_quantity, None, "{what}.price_base_quantity");
                assert_eq!(line.net_price, minor(w, what), "{what}.unit_price_minor");
            }
            "net_minor" => assert_eq!(line.net_amount, minor(w, what), "{what}.net_minor"),
            "vat_rate" => assert_eq!(line.vat_rate, Some(dec(w, what)), "{what}.vat_rate"),
            other => panic!("{what}: unchecked key {other:?}"),
        }
    }
}

/// Every prefix of a valid file is refused with an error, never a panic. The only prefixes that
/// may read are the whole file without its trailing white space, and they read the same.
#[test]
fn every_prefix_of_a_cii_and_a_ubl_sample_fails_cleanly() {
    for file in [
        "01-valid-cii-one-line.xml",
        "02-valid-ubl-consulting.xml",
        "04-valid-cii-credit-note.xml",
    ] {
        let bytes = sample(file);
        let whole = read(&bytes).unwrap_or_else(|e| panic!("{file}: {e}"));
        for n in 0..bytes.len() {
            let got = read(&bytes[..n]);
            if bytes[n..].iter().all(u8::is_ascii_whitespace) {
                assert_eq!(got.as_ref(), Ok(&whole), "{file}: prefix of {n} bytes");
            } else {
                assert!(got.is_err(), "{file}: prefix of {n} bytes read as {got:?}");
            }
        }
    }
}
