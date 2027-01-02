//! D98: the `obop` crate is a library and the binary is one call into it. An integration test
//! is a separate crate that links the library the way any other crate would, which is what these
//! tests rely on; the command line itself is held by the other files of this directory, which
//! start the binary and check what it prints and returns. `native_build.rs` holds the tests of
//! the native module API (C2).

use std::path::Path;

fn source(file: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(file)).unwrap()
}

/// The code of a Rust file with its comments and blank lines left out, one line per line of code.
fn code(src: &str) -> Vec<String> {
    src.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("//"))
        .map(String::from)
        .collect()
}

/// The binary target holds nothing but the call: no module, no function besides `main`, no
/// logic. Everything the command line does is in the library, so that another crate can build the
/// same server. The call is the stock build: no customer module is compiled into the stock binary.
#[test]
fn the_binary_is_one_call_into_the_library() {
    assert_eq!(
        code(&source("main.rs")),
        [
            "fn main() -> std::process::ExitCode {",
            "obop::run(obop::Build::stock())",
            "}"
        ]
    );
}

/// A crate outside this one can name the entry point and build the stock app, whose modules are
/// the linked ones in the order `app.rs` registers them; every permission group any of them
/// declares is in `all_groups`, sorted and without duplicates.
#[test]
fn another_crate_can_link_the_library_and_build_the_stock_app() {
    let _entry: fn(obop::Build) -> std::process::ExitCode = obop::run;
    let app = obop::app::App::new();
    let ids: Vec<&str> = app.modules.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "base",
            "product",
            "crm",
            "sales",
            "invoicing",
            "mileage",
            "observability",
            "connectors",
            "calendar",
            "mail",
            "jobs",
            "files",
            "ai",
            "platform"
        ]
    );
    let groups = app.all_groups();
    assert!(groups.contains(&"base.user".to_string()), "{groups:?}");
    assert!(
        groups.windows(2).all(|w| w[0] < w[1]),
        "sorted and without duplicates: {groups:?}"
    );
    for m in &app.modules {
        for g in m.permission_groups() {
            assert!(groups.iter().any(|x| x == g), "{g} of {} is missing", m.id);
        }
    }
}

/// The library's public surface is the entry point, the build, the build's error, the settings of
/// the module SQL pool that `Build::module_sql` takes (D99; a customer's crate needs them to give
/// them in code) and the composition root, and nothing else: every other module stays private
/// until a customer's crate needs it (D98 Decision 3). A crate-root item is public only by a line that starts in column 0,
/// so that is what is read; in `app.rs` the only item public outside the crate is `App` (the fixed
/// development principals `DevAuth` and `dev_principal` are `pub(crate)`), and in `build.rs` they
/// are `Build` and `BuildError`. The native module API (the trait, `Ctx`, `NATIVE_API_VERSION`)
/// is the crate `obop-native`, whose own surface test holds it.
#[test]
fn the_library_exports_only_run_build_and_app() {
    let lib = source("lib.rs");
    let exported: Vec<&str> = lib
        .lines()
        .filter(|l| {
            l.starts_with("pub ") || (l.starts_with("pub(") && !l.starts_with("pub(crate)"))
        })
        .collect();
    assert_eq!(
        exported,
        [
            "pub mod app;",
            "pub mod testkit;",
            "pub use build::{Build, BuildError};",
            "pub use obop_storage::modsql::ModuleSqlConfig;",
            "pub fn run(build: Build) -> ExitCode {"
        ]
    );
    // The test kit is behind its feature (D98 C4): the line before the module is the attribute, so
    // a release build and the stock image do not carry it.
    let lines: Vec<&str> = lib.lines().collect();
    let at = lines.iter().position(|l| *l == "pub mod testkit;").unwrap();
    assert_eq!(
        lines[at - 1],
        "#[cfg(feature = \"testkit\")]",
        "`pub mod testkit;` is not behind its feature"
    );
    // No other re-export hides an item behind a private module, and no macro leaves the crate.
    assert_eq!(
        lib.lines().filter(|l| l.starts_with("pub use ")).count(),
        2,
        "a re-export besides Build, BuildError and ModuleSqlConfig"
    );
    assert!(!lib.contains("#[macro_export]"), "an exported macro");
    let public_items = |file: &str| -> Vec<String> {
        source(file)
            .lines()
            .take_while(|l| !l.starts_with("#[cfg(test)]"))
            .filter(|l| l.starts_with("pub "))
            .map(String::from)
            .collect()
    };
    assert_eq!(public_items("app.rs"), ["pub struct App {"]);
    assert_eq!(
        public_items("build.rs"),
        ["pub struct Build {", "pub struct BuildError(String);"]
    );
}

/// The test kit does not reach a release build or the stock image (D98 Decision 7): it is not a
/// default feature, and neither the Dockerfile nor the release workflow asks for it or for all
/// features. The CI job `rust` adds the check on the resolved graph (`cargo tree -e normal,build`),
/// which a test of text cannot do.
#[test]
fn the_test_kit_is_not_a_default_feature_and_no_release_build_asks_for_it() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
    let manifest = read("src/crates/obop/Cargo.toml");
    let features = manifest
        .split("[features]")
        .nth(1)
        .and_then(|rest| rest.split("\n[").next())
        .unwrap();
    assert!(features.contains("testkit = []"), "{features}");
    assert!(
        !features.lines().any(|l| {
            let l = l.trim_start();
            !l.starts_with('#') && l.starts_with("default") && l.contains("testkit")
        }),
        "testkit is a default feature"
    );
    for file in ["Dockerfile", ".github/workflows/release.yml"] {
        let text = read(file);
        for word in ["testkit", "--all-features"] {
            assert!(!text.contains(word), "{file} names {word}");
        }
    }
}
