//! The e-invoice sample sets are what `provenance.json` says they are (docs/LOCALIZATION.md
//! 1.6): every XML file is listed with its SHA-256, own files are marked as fake, and the
//! amounts in `own/expected.json` add up. These check the test data, not the reader.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use obop_values::{Decimal, Round};
use serde_json::Value;
use sha2::{Digest, Sha256};

fn samples_dir() -> PathBuf {
    common::samples_dir()
}

fn json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Every `.xml` below `dir`, as paths relative to it with `/` separators.
fn xml_files(dir: &Path, prefix: &str, out: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        let rel = format!("{prefix}{name}");
        if entry.file_type().unwrap().is_dir() {
            xml_files(&entry.path(), &format!("{rel}/"), out);
        } else if name.ends_with(".xml") {
            out.insert(rel);
        }
    }
}

/// The committed sets of `provenance.json` (`own` and `vendored`): set id to
/// (dir, {file: sha256}). The fetched sets have no files here; see [`fetch_list`].
fn manifest() -> BTreeMap<String, (String, BTreeMap<String, String>)> {
    let p = json(&samples_dir().join("provenance.json"));
    let mut sets = BTreeMap::new();
    for set in p["sets"].as_array().expect("sets") {
        let id = set["id"].as_str().expect("id").to_owned();
        if set["mode"] == "fetched" {
            continue;
        }
        let dir = set["dir"].as_str().expect("dir").to_owned();
        let mut files = BTreeMap::new();
        for f in set["files"].as_array().expect("files") {
            let path = f["path"].as_str().expect("path").to_owned();
            let sha = f["sha256"].as_str().expect("sha256").to_owned();
            assert!(
                files.insert(path.clone(), sha).is_none(),
                "{id}: {path} listed twice"
            );
        }
        assert!(
            sets.insert(id.clone(), (dir, files)).is_none(),
            "set {id} listed twice"
        );
    }
    sets
}

#[test]
fn every_sample_is_listed_with_its_hash() {
    let mut on_disk = BTreeSet::new();
    xml_files(&samples_dir(), "", &mut on_disk);
    assert!(!on_disk.is_empty());

    let mut listed = BTreeSet::new();
    for (id, (dir, files)) in manifest() {
        for (path, sha) in files {
            let rel = format!("{dir}/{path}");
            let bytes = std::fs::read(samples_dir().join(&rel))
                .unwrap_or_else(|e| panic!("{id}: {rel} is listed but cannot be read: {e}"));
            assert_eq!(
                sha256_hex(&bytes),
                sha,
                "{rel}: SHA-256 differs from provenance.json"
            );
            listed.insert(rel);
        }
    }
    let unlisted: Vec<_> = on_disk.difference(&listed).collect();
    assert!(unlisted.is_empty(), "not in provenance.json: {unlisted:?}");
}

#[test]
fn own_samples_are_marked_fake_and_match_expected_json() {
    let sets = manifest();
    let (dir, files) = sets.get("own").expect("the own set");
    for file in files.keys() {
        let text = std::fs::read_to_string(samples_dir().join(dir).join(file)).unwrap();
        let marked = text
            .split("<!--")
            .skip(1)
            .filter_map(|c| c.split_once("-->"))
            .any(|(comment, _)| comment.contains("FAKE TEST DATA"));
        assert!(marked, "{file}: no XML comment says FAKE TEST DATA");
    }

    let expected = json(&samples_dir().join(dir).join("expected.json"));
    let in_expected: Vec<&str> = expected
        .as_array()
        .expect("expected.json is an array")
        .iter()
        .map(|e| e["file"].as_str().expect("file"))
        .collect();
    let unique: BTreeSet<&str> = in_expected.iter().copied().collect();
    assert_eq!(
        unique.len(),
        in_expected.len(),
        "a file is in expected.json twice"
    );
    let listed: BTreeSet<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(
        unique, listed,
        "expected.json and provenance.json list different files"
    );
}

fn cents(v: &Value) -> Decimal {
    Decimal::new(i128::from(v.as_i64().expect("minor units")), 2).unwrap()
}

/// The amounts promised in `expected.json` are consistent: line net = quantity x unit price,
/// net = sum of lines, VAT = sum over rates of (net of the rate x rate), rounded half up to
/// cents once per rate, and gross = due = net + VAT, except where the entry is wrong on
/// purpose (BR-CO-15 in its note).
#[test]
fn expected_amounts_add_up() {
    let sets = manifest();
    let (dir, _) = sets.get("own").expect("the own set");
    let expected = json(&samples_dir().join(dir).join("expected.json"));
    let mut checked = 0;
    for entry in expected.as_array().unwrap() {
        let file = entry["file"].as_str().unwrap();
        let fields = &entry["fields"];
        if fields.is_null() {
            continue;
        }
        let mut net = Decimal::zero(2);
        let mut net_by_rate: BTreeMap<Decimal, Decimal> = BTreeMap::new();
        for line in fields["lines"].as_array().unwrap() {
            let quantity = Decimal::parse(line["quantity"].as_str().unwrap()).unwrap();
            let line_net = cents(&line["net_minor"]);
            assert_eq!(
                quantity
                    .checked_mul(cents(&line["unit_price_minor"]))
                    .unwrap(),
                line_net,
                "{file}: line net is not quantity x unit price"
            );
            net = net.checked_add(line_net).unwrap();
            let rate = Decimal::parse(line["vat_rate"].as_str().unwrap()).unwrap();
            let sum = net_by_rate.entry(rate).or_insert(Decimal::zero(2));
            *sum = sum.checked_add(line_net).unwrap();
        }
        assert_eq!(
            net,
            cents(&fields["net_minor"]),
            "{file}: net is not the sum of lines"
        );

        let mut vat = Decimal::zero(2);
        for (rate, base) in net_by_rate {
            let group = base
                .checked_mul(rate)
                .unwrap()
                .checked_div(Decimal::from_i64(100), 2, Round::HalfUp)
                .unwrap();
            vat = vat.checked_add(group).unwrap();
        }
        assert_eq!(
            vat,
            cents(&fields["vat_minor"]),
            "{file}: VAT is not net x rate"
        );

        let gross = cents(&fields["gross_minor"]);
        let due = cents(&fields["due_payable_minor"]);
        let wrong_on_purpose = entry["note"].as_str().unwrap_or("").contains("BR-CO-15");
        if wrong_on_purpose {
            assert_ne!(
                net.checked_add(vat).unwrap(),
                gross,
                "{file}: should be wrong"
            );
        } else {
            assert_eq!(
                net.checked_add(vat).unwrap(),
                gross,
                "{file}: gross is not net + VAT"
            );
            assert_eq!(
                due, gross,
                "{file}: amount due is not gross (nothing prepaid)"
            );
        }
        checked += 1;
    }
    assert!(checked > 0);
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} missing or not a string in {v}"))
}

/// Every set says who published it, under which licence and when it was taken; a committed
/// set is Apache-2.0 (OR-1), a third-party set is pinned to a tag and a commit, and the
/// vendored KoSIT set carries its licence text and is named in NOTICE.
#[test]
fn every_set_names_its_authority_licence_and_retrieval() {
    let p = json(&samples_dir().join("provenance.json"));
    let sets = p["sets"].as_array().expect("sets");
    let ids: Vec<&str> = sets.iter().map(|s| text(s, "id")).collect();
    assert_eq!(ids, ["own", "kosit", "cen", "peppol"]);
    for s in sets {
        for key in ["name", "authority", "url", "licence", "retrieved", "mode"] {
            assert!(!text(s, key).is_empty(), "{key} of {s}");
        }
        let mode = text(s, "mode");
        match mode {
            "vendored" | "own" => assert_eq!(text(s, "licence"), "Apache-2.0", "{s}"),
            "fetched" => {
                assert_eq!(text(s, "files_list"), "fetch.txt", "{s}");
                assert!(
                    s.get("dir").is_none(),
                    "a fetched set has no committed dir: {s}"
                );
            }
            _ => panic!("unknown mode {mode}"),
        }
        if mode != "own" {
            assert!(!text(s, "tag").is_empty(), "{s}");
            let commit = text(s, "commit");
            assert!(
                commit.len() == 40 && commit.chars().all(|c| c.is_ascii_hexdigit()),
                "{s}"
            );
        }
        if mode == "vendored" {
            assert!(
                samples_dir().join(text(s, "licence_file")).is_file(),
                "{s}: licence file"
            );
            let notice = std::fs::read_to_string(common::repo_dir().join("NOTICE")).unwrap();
            let dir = format!("src/testdata/e-invoices/{}", text(s, "dir"));
            assert!(notice.contains(&dir), "NOTICE does not name {dir}");
        }
    }
}

/// Every line of `fetch.txt` belongs to a fetched set of `provenance.json`, at its commit and
/// repository, and every fetched set has files there.
#[test]
fn the_fetch_list_pins_the_fetched_sets() {
    let p = json(&samples_dir().join("provenance.json"));
    let fetched: BTreeMap<&str, &Value> = p["sets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["mode"] == "fetched")
        .map(|s| (text(s, "id"), s))
        .collect();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for f in common::fetch_list() {
        let s = fetched.get(f.set.as_str()).unwrap_or_else(|| {
            panic!(
                "fetch.txt names set {} that provenance.json does not fetch",
                f.set
            )
        });
        assert_eq!(f.commit, text(s, "commit"), "{}", f.path);
        assert!(
            text(s, "url").ends_with(&format!("github.com/{}", f.repo)),
            "{}",
            f.path
        );
        assert!(
            f.sha256.len() == 64 && f.sha256.chars().all(|c| c.is_ascii_hexdigit()),
            "{}",
            f.path
        );
        assert!(
            seen.insert((f.set.clone(), f.path.clone())),
            "{} listed twice",
            f.path
        );
        *counts.entry(f.set).or_default() += 1;
    }
    assert_eq!(
        counts,
        BTreeMap::from([("cen".to_owned(), 32), ("peppol".to_owned(), 26)])
    );
}

/// The fetched files are the pinned bytes. Missing files skip locally and fail in CI.
#[test]
fn fetched_samples_match_their_pinned_hashes() {
    let mut missing = Vec::new();
    for f in common::fetch_list() {
        let path = f.local();
        match std::fs::read(&path) {
            Ok(bytes) => assert_eq!(
                sha256_hex(&bytes),
                f.sha256,
                "{} differs from the pinned file",
                path.display()
            ),
            Err(_) => missing.push(format!("{}/{}", f.set, f.path)),
        }
    }
    common::report_missing(&missing);
}
