//! The guards that belong to a customer's repository (D98 Decision 1), in the form a customer can
//! copy. Cargo reads neither the lock file nor the profiles of a dependency, so a customer's
//! workspace has to carry what obop's root carries, or its release binary differs from the stock
//! one. This test fails when this workspace has drifted from obop's root:
//!
//! - the toolchain file is byte for byte obop's;
//! - the release profile keeps integer overflow checks, and the dev profile optimises dependencies;
//! - every registry package that this workspace's lock file and obop's lock file both hold is at
//!   the same version with the same checksum (lock parity);
//! - no obop crate is patched or taken from a branch, and every one of them is a path into this
//!   checkout. (A real customer takes them by `git` at one full commit hash, and checks that.)
//!
//! The obop workspace in `src/` is two directories above this example. A customer's repository finds the
//! checkout of its git dependency instead (`cargo metadata` names its manifest path).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the workspace is above the bin crate")
        .to_path_buf()
}

fn obop_root() -> PathBuf {
    workspace().join("../..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// `name -> (version, checksum)` of the registry packages of a lock file.
fn registry_packages(lock: &str) -> BTreeMap<String, Vec<(String, String)>> {
    let mut out: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for block in lock.split("[[package]]").skip(1) {
        let field = |key: &str| {
            block
                .lines()
                .find_map(|l| l.strip_prefix(&format!("{key} = \"")))
                .and_then(|v| v.strip_suffix('"'))
                .map(String::from)
        };
        let (Some(name), Some(version), Some(source)) =
            (field("name"), field("version"), field("source"))
        else {
            continue;
        };
        if source.starts_with("registry+") {
            out.entry(name)
                .or_default()
                .push((version, field("checksum").unwrap_or_default()));
        }
    }
    out
}

#[test]
fn the_toolchain_is_the_one_of_obop() {
    assert_eq!(
        read(&workspace().join("rust-toolchain.toml")),
        read(&obop_root().join("rust-toolchain.toml")),
        "rust-toolchain.toml differs from obop's: copy it again when the pin moves"
    );
}

#[test]
fn the_profiles_that_change_behaviour_are_kept() {
    let manifest = read(&workspace().join("Cargo.toml"));
    let section = |header: &str| -> String {
        manifest
            .split(&format!("\n[{header}]"))
            .nth(1)
            .map(|rest| rest.split("\n[").next().unwrap_or("").to_string())
            .unwrap_or_default()
    };
    assert!(
        section("profile.release").contains("overflow-checks = true"),
        "the release profile must keep overflow-checks = true"
    );
    assert!(
        section("profile.dev.package.\"*\"").contains("opt-level = 2"),
        "the dev profile must optimise dependencies as obop's root does"
    );
}

#[test]
fn the_lock_file_agrees_with_the_one_of_obop() {
    let ours = registry_packages(&read(&workspace().join("Cargo.lock")));
    let theirs = registry_packages(&read(&obop_root().join("Cargo.lock")));
    assert!(!ours.is_empty(), "no registry package in the lock file");
    let mut drift = Vec::new();
    for (name, versions) in &ours {
        match theirs.get(name) {
            None => drift.push(format!("{name}: not in obop's lock file")),
            Some(other) => {
                for v in versions {
                    if !other.contains(v) {
                        drift.push(format!("{name} {}: obop's lock file has {other:?}", v.0));
                    }
                }
            }
        }
    }
    assert!(
        drift.is_empty(),
        "lock parity failed (copy obop's Cargo.lock over this one and build again):\n  {}",
        drift.join("\n  ")
    );
}

#[test]
fn obop_is_not_patched_and_comes_from_the_checkout() {
    let manifest = read(&workspace().join("Cargo.toml"));
    assert!(
        !manifest
            .lines()
            .any(|l| l.trim_start().starts_with("[patch")),
        "a [patch] section"
    );
    for line in manifest
        .lines()
        .filter(|l| l.trim_start().starts_with("obop"))
    {
        assert!(
            line.contains("path = \"../../"),
            "an obop crate that is not a path into the checkout: {line}"
        );
        assert!(
            !line.contains("branch") && !line.contains("tag"),
            "a branch or a tag: {line}"
        );
    }
}
