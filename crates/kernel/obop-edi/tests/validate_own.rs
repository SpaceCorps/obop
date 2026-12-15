//! Every own sample that reads, validated: the ones `expected.json` calls ok have no fatal
//! finding, and 05 is refused with the message its `expect` gives (BR-CO-15). 06 (BR-CO-25) and
//! 07 (a duplicate) wait for their own checks: singhabhiav-21/obop#7.

use obop_edi::{read, validate};
use serde_json::Value;
use std::path::PathBuf;

fn own(file: &str) -> Vec<u8> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/e-invoices/own");
    std::fs::read(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

#[test]
fn own_samples_validate_as_expected_json_says() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/e-invoices/own");
    let text = std::fs::read_to_string(dir.join("expected.json")).unwrap();
    let entries: Vec<Value> = serde_json::from_str(&text).unwrap();
    let mut checked = 0;
    for e in &entries {
        let file = e["file"].as_str().unwrap();
        let expect = e["expect"].as_str().unwrap();
        if e["fields"].is_null() {
            continue; // not read at all (08, 09)
        }
        let findings = validate(&read(&own(file)).unwrap());
        let fatal: Vec<String> = findings
            .iter()
            .filter(|f| f.is_fatal())
            .map(|f| f.to_string())
            .collect();
        match file {
            "05-error-wrong-total.xml" => {
                let want = expect.strip_prefix("error: ").unwrap();
                assert_eq!(fatal, [format!("BR-CO-15: {want}")], "{file}");
            }
            // Rules not checked yet: BR-CO-25 (06) and the duplicate check (07).
            "06-error-no-due-date-no-terms.xml" | "07-duplicate-of-01.xml" => {
                assert!(fatal.is_empty(), "{file}: {fatal:?}");
            }
            _ => {
                assert_eq!(expect, "ok", "{file}: a file this test does not know");
                assert!(fatal.is_empty(), "{file}: {fatal:?}");
            }
        }
        checked += 1;
    }
    assert_eq!(checked, 10);
}
