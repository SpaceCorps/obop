//! A customer's build in miniature for the life of module SQL across images (D99 with D73 and
//! D98 C3). The test `tests/module_sql_lifecycle.rs` starts this program as an operator would:
//! `obop modules sql provision`, `obop backup`, `obop migrate rehearse`, `obop migrate run` and a
//! command that opens the app as `obop serve` does. It is not part of the release build and not
//! an example for a customer to copy (the fixture in `examples/native-build` is that).
//!
//! `LIFECYCLE_STAGE` says which image this binary is:
//!
//! - `1` (the default): the module `source` with one step, a table and a row.
//! - `2`: `source` with a second step that makes the view `_v1_items` and declares it as an
//!   export (D99 Decision 17). An image that adds an export onto a database that holds data.
//! - `3`: as `2`, and the module `reader` after it, which imports `source`'s view and reads it in
//!   a view of its own when its step runs (a read at create time, so its step needs the view).
//!
//! In every stage the module `extra` is optional (D98 C3): on only where `OBOP_OPTIONAL_MODULES`
//! names it. It owns SQL and has one step.

use obop_native::{Ctx, ModuleMigration, NATIVE_API_VERSION, NativeModule, SqlExport, SqlImport};
use obop_registry::{Module, ModuleMeta};

struct Lifecycle {
    id: &'static str,
    steps: Vec<ModuleMigration>,
    exports: Vec<SqlExport>,
    imports: Vec<SqlImport>,
}

impl NativeModule for Lifecycle {
    fn native_api(&self) -> u32 {
        NATIVE_API_VERSION
    }

    fn module(&self) -> Module {
        Module {
            id: self.id.into(),
            name: self.id.into(),
            description: "A module of an example build that owns SQL".into(),
            meta: ModuleMeta::customer(
                "Example Customer AB",
                "LicenseRef-Example-Customer",
                "A module of an example build that owns SQL",
            )
            .with_version("0.1.0"),
            ..Module::default()
        }
    }

    fn register(&self, _ctx: &Ctx) {}

    fn declares_sql(&self) -> bool {
        true
    }

    fn migrations(&self) -> Vec<ModuleMigration> {
        self.steps.clone()
    }

    fn sql_exports(&self) -> Vec<SqlExport> {
        self.exports.clone()
    }

    fn sql_imports(&self) -> Vec<SqlImport> {
        self.imports.clone()
    }
}

fn main() -> std::process::ExitCode {
    let stage: u32 = std::env::var("LIFECYCLE_STAGE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let mut source = Lifecycle {
        id: "source",
        steps: vec![
            ModuleMigration::sql(
                "create the item table",
                "CREATE TABLE {schema}.item (id bigserial PRIMARY KEY, title text NOT NULL);\nINSERT INTO {schema}.item (title) VALUES ('first');",
            )
            .tables(&["item"]),
        ],
        exports: Vec::new(),
        imports: Vec::new(),
    };
    if stage >= 2 {
        source.steps.push(ModuleMigration::sql(
            "export the items",
            "CREATE VIEW {schema}._v1_items AS SELECT id, title FROM {schema}.item;",
        ));
        source.exports.push(SqlExport::new("items", 1));
    }
    let mut build = obop::Build::stock()
        .identity("Example Lifecycle", "build-1")
        .module(source);
    if stage >= 3 {
        build = build.module(Lifecycle {
            id: "reader",
            steps: vec![ModuleMigration::sql(
                "read the items of source",
                "CREATE TABLE {schema}.seen (id bigint PRIMARY KEY);\nCREATE VIEW {schema}.titles AS SELECT i.id, i.title FROM mod_source._v1_items i;",
            )
            .tables(&["seen"])],
            exports: Vec::new(),
            imports: vec![SqlImport::new("source", "items", 1)],
        });
    }
    let build = build.optional(Lifecycle {
        id: "extra",
        steps: vec![
            ModuleMigration::sql(
                "create the thing table",
                "CREATE TABLE {schema}.thing (id bigserial PRIMARY KEY, label text NOT NULL);",
            )
            .tables(&["thing"]),
        ],
        exports: Vec::new(),
        imports: Vec::new(),
    });
    obop::run(build)
}
