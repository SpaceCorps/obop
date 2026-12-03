//! D98 C2: the native module API is small and every item of it is named here. A new public item is
//! a decision about the API of every customer build, and the version number
//! (`NATIVE_API_VERSION`) says when one is removed or changed, so adding one means editing this
//! list on purpose.

use std::path::Path;

fn source() -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs")).unwrap()
}

#[test]
fn the_crate_root_exports_the_trait_the_context_the_version_number_and_the_sql_handle() {
    let src = source();
    let items: Vec<&str> = src
        .lines()
        .take_while(|l| !l.starts_with("#[cfg(test)]"))
        .filter(|l| l.starts_with("pub "))
        .collect();
    assert_eq!(
        items,
        [
            // D99, S3a: what a module says about each table of its schema, for backup and restore.
            "pub use obop_storage::TableClass;",
            // D99, S1: a module's own SQL.
            "pub use obop_storage::modsql::{ModuleSql, Row, ToSql};",
            // D99 Decision 5: what a module's SQL runs under.
            "pub use obop_storage::modsql::{DatabaseLocale, SqlSession};",
            // D99, S2: a module's SQL migration steps.
            "pub use obop_migrate::{Class as StepClass, ModuleMigration, SqlKind};",
            "pub use obop_types::NATIVE_API_VERSION;",
            "pub trait NativeModule: Send + Sync + 'static {",
            "pub struct Ctx {",
        ]
    );
    assert!(!src.contains("#[macro_export]"), "an exported macro");
}

#[test]
fn the_trait_has_seven_methods_and_only_the_last_four_have_a_default() {
    let src = source();
    let methods: Vec<&str> = src
        .lines()
        .filter(|l| l.starts_with("    fn "))
        .map(str::trim)
        .collect();
    assert_eq!(
        methods,
        [
            "fn native_api(&self) -> u32;",
            "fn module(&self) -> Module;",
            "fn register(&self, ctx: &Ctx);",
            // Added with D99, S1: a default, so a module written before it compiles unchanged and
            // the native API number does not move.
            "fn declares_sql(&self) -> bool {",
            // Added with the session settings of D99 Decision 5: a default too.
            "fn sql_session(&self) -> SqlSession {",
            // Added with D99, S2: a default too.
            "fn migrations(&self) -> Vec<ModuleMigration> {",
            // Added with D99, S3a: a default too (every table is Authoritative unless it says
            // otherwise).
            "fn sql_table_classes(&self) -> Vec<(&'static str, TableClass)> {",
            "fn seed_demo(&self, _ctx: &Ctx) {}",
        ]
    );
}

#[test]
fn the_number_starts_at_one() {
    // The first version of the API. A change of this value is a bump: see the doc comment of the
    // constant, and the record D98, Decision 6.
    assert_eq!(obop_native::NATIVE_API_VERSION, 1);
}
