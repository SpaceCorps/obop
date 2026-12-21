//! The reserved route prefixes and the signer catalogue cover all the code that uses them.

use obop_http::routes::OBOP_FIRST_SEGMENTS;
use std::collections::{BTreeMap, BTreeSet};

/// The list a build may not claim from is held against the routes the router mounts: every
/// string literal of the non-test code of the HTTP crates that is a path under `/api/` names a first
/// segment, and each is in [`OBOP_FIRST_SEGMENTS`] (a segment that starts a parameter is the
/// model route). A new route with a new first segment fails here until it is listed, so a
/// build can never be handed a prefix that obop serves itself.
#[test]
fn every_first_segment_the_router_mounts_is_reserved() {
    use crate::src_scan::{non_test, read_tree};
    let kernel = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(kernel).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if name == "obop-http" || name.starts_with("obop-http-") {
            read_tree(kernel, &path.join("src"), &mut files);
        }
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (path, lexed) in non_test(&files) {
        for (_, _, text) in &lexed.strings {
            let Some(rest) = text.strip_prefix("/api/") else {
                continue;
            };
            let first = rest.split(['/', '?', ' ']).next().unwrap_or("");
            if first.is_empty() || first.starts_with('{') {
                continue;
            }
            seen.insert(first.to_string());
            assert!(
                OBOP_FIRST_SEGMENTS.contains(&first),
                "{path}: the path {text:?} has the first segment {first:?}, which OBOP_FIRST_SEGMENTS does not hold: add it, so that no build can take it"
            );
        }
    }
    // The scan sees the routes it is meant to see.
    for must in [
        "auth",
        "approve",
        "blobs",
        "commands",
        "drive",
        "meta",
        "openapi.json",
    ] {
        assert!(
            seen.contains(must),
            "the scan did not find {must}: {seen:?}"
        );
    }
    // The list holds no name twice and is sorted.
    let mut sorted = OBOP_FIRST_SEGMENTS.to_vec();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted, OBOP_FIRST_SEGMENTS);
}

/// The `"key"` literals that follow `prefix` in `src`.
fn after<'a>(src: &'a str, prefix: &str) -> Vec<&'a str> {
    src.match_indices(prefix)
        .filter_map(|(i, _)| {
            let rest = src[i + prefix.len()..].strip_prefix('"')?;
            Some(&rest[..rest.find('"')?])
        })
        .collect()
}

#[test]
fn a_key_asked_for_below_a_test_module_is_seen_and_one_in_it_is_not() {
    // The file is cut at the end of the test items, not at the first `#[cfg(test)]`: here a
    // test-only `use` comes first and a key is asked for below it. (In `sign.rs` the first
    // `#[cfg(test)]` is the test module, below every handler, so the real file would not
    // show the difference; the files where it matters are those like this crate's `lib.rs`,
    // with a test-only module declared near the top.)
    let src = "#[cfg(test)]
use crate::x;
fn early() { txt::html(lang, \"early_key\"); }
#[cfg(test)]
mod tests { fn t() { txt::html(lang, \"only_in_tests\"); } }
fn late() { txt::html(lang, \"late_key\"); }
";
    let code = crate::src_scan::without_test_items(src);
    let keys = after(&code, "txt::html(lang, ");
    assert_eq!(keys, ["early_key", "late_key"], "{code}");
}

#[test]
fn every_key_the_door_and_its_pages_ask_for_is_in_the_catalogue() {
    // A key that is only in the code reads as an empty paragraph, in every language. This
    // reads the two files that ask for words and checks each literal key against the catalogue.
    let sources = [
        crate::src_scan::without_test_items(include_str!("../../src/sign.rs")),
        crate::src_scan::without_test_items(include_str!(
            "../../../obop-http-signing/src/sign_page.rs"
        )),
    ];
    let prefixes = [
        "txt::html(lang, ",
        "txt::fill(lang, ",
        "text(lang, ",
        "message(lang, ",
        "StatusCode::NOT_FOUND, ",
        "StatusCode::GONE, ",
        "StatusCode::CONFLICT, ",
        "StatusCode::TOO_MANY_REQUESTS, ",
        "StatusCode::SERVICE_UNAVAILABLE, ",
        "StatusCode::BAD_REQUEST, ",
        "=> ",
    ];
    let mut seen = std::collections::BTreeSet::new();
    for src in &sources {
        for p in prefixes {
            for key in after(src, p) {
                // `=> "x"` is any match arm; only the error keys of this catalogue are looked up.
                if p == "=> " && !key.starts_with("err_") {
                    continue;
                }
                seen.insert(key);
            }
        }
    }
    assert!(
        ["closed", "forbidden", "gone_revoked", "err_agree"]
            .iter()
            .all(|k| seen.contains(k)),
        "the scan missed a key it should find: {seen:?}"
    );
    for key in seen {
        assert!(
            obop_http::sign_text::CATALOGUE
                .iter()
                .any(|(k, _)| *k == key),
            "the code asks for the key {key}, which the catalogue does not have"
        );
    }
}
