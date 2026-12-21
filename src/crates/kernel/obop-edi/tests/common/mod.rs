//! What the tests share about the fetched e-invoice samples (`testdata/e-invoices/README.md`):
//! the files pinned in `fetch.txt` and where `deploy/fetch-einvoice-samples.sh` puts them.

#![allow(dead_code)]

use std::path::PathBuf;

fn workspace_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

pub fn repo_dir() -> PathBuf {
    workspace_dir().join("..")
}

pub fn samples_dir() -> PathBuf {
    workspace_dir().join("testdata/e-invoices")
}

/// Where the fetch script puts the fetched sets: `OBOP_EINVOICE_SAMPLES_DIR`, read from the
/// workspace root when relative, or `target/e-invoice-samples`.
pub fn fetched_dir() -> PathBuf {
    match std::env::var_os("OBOP_EINVOICE_SAMPLES_DIR") {
        Some(d) => workspace_dir().join(d),
        None => workspace_dir().join("target/e-invoice-samples"),
    }
}

/// `OBOP_REQUIRE_EINVOICE_SAMPLES=1` (set by CI after the fetch script): a missing fetched file
/// fails the test instead of skipping it.
pub fn fetched_required() -> bool {
    std::env::var("OBOP_REQUIRE_EINVOICE_SAMPLES").is_ok_and(|v| v == "1")
}

/// One line of `fetch.txt`.
pub struct Pinned {
    pub set: String,
    pub repo: String,
    pub commit: String,
    pub sha256: String,
    /// The path in the source repository; also the path under `fetched_dir()/<set>/`.
    pub path: String,
}

impl Pinned {
    pub fn local(&self) -> PathBuf {
        fetched_dir().join(&self.set).join(&self.path)
    }
}

pub fn fetch_list() -> Vec<Pinned> {
    let text = std::fs::read_to_string(samples_dir().join("fetch.txt")).unwrap();
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            // The path is the last field and may contain spaces.
            let mut it = l.splitn(5, ' ');
            let mut next = || {
                it.next()
                    .unwrap_or_else(|| panic!("fetch.txt: {l}"))
                    .to_owned()
            };
            Pinned {
                set: next(),
                repo: next(),
                commit: next(),
                sha256: next(),
                path: next(),
            }
        })
        .collect()
}

/// Skip with a message, or fail under `OBOP_REQUIRE_EINVOICE_SAMPLES=1`, when fetched files
/// are missing.
pub fn report_missing(missing: &[String]) {
    if missing.is_empty() {
        return;
    }
    let msg = format!(
        "{} fetched e-invoice sample file(s) missing from {} (first: {}); run deploy/fetch-einvoice-samples.sh",
        missing.len(),
        fetched_dir().display(),
        missing[0]
    );
    assert!(
        !fetched_required(),
        "{msg} (OBOP_REQUIRE_EINVOICE_SAMPLES=1)"
    );
    eprintln!("skipped: {msg}");
}
