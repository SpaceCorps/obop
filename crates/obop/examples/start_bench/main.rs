//! The bench build: a customer build shaped like a real one, for measuring what a process costs to
//! start against a PostgreSQL database that is a few milliseconds away (`docs/DEPLOY.md`, "What a
//! start costs"). It is a measuring tool and not part of the release build.
//!
//! `BENCH_MODULES` modules (default 8) own SQL. Module `i` exports `BENCH_EXPORTS` views (default
//! 4) and imports the views of the modules before it, at most `BENCH_IMPORTS` of them (default
//! 15), which is the shape of a customer build this was measured on (8 modules that own SQL, 32
//! exported views) with more imports than that build has (84 against the 54 that its modules
//! take from each other).
//! Each module has `BENCH_TABLES` tables (default 6). With `BENCH_OFF` set to a number, that many
//! further modules that own SQL are optional and stay off (their groups are checked at every
//! start).
//!
//! Set up: make the login role, then `obop modules sql provision --db OWNER_URL` and `obop migrate
//! run --gates relaxed --disk-ok` with the same variables, then time `obop modules list`.
//!
//! To count how often the process waits for the server, and to put a distance between the two,
//! run `count-proxy.js` beside this file in front of the database (its header gives the rule that
//! counts a wait and the command to run it), give the build the address of the proxy in
//! `OBOP_DATABASE_URL` and `OBOP_MODULE_DATABASE_URL`, and add up the lines it writes for one run.

use obop_native::{Ctx, ModuleMigration, NATIVE_API_VERSION, NativeModule, SqlExport, SqlImport};
use obop_registry::{Module, ModuleMeta};

struct Bench {
    id: &'static str,
    steps: Vec<ModuleMigration>,
    exports: Vec<SqlExport>,
    imports: Vec<SqlImport>,
}

impl NativeModule for Bench {
    fn native_api(&self) -> u32 {
        NATIVE_API_VERSION
    }

    fn module(&self) -> Module {
        Module {
            id: self.id.into(),
            name: self.id.into(),
            description: "A module of the start-cost bench build that owns SQL".into(),
            meta: ModuleMeta::customer(
                "Example Customer AB",
                "LicenseRef-Example-Customer",
                "A module of the start-cost bench build that owns SQL",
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

fn number(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// A name that lives as long as the process (the declarations want `&'static str`).
fn keep(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn module(i: usize, exports: usize, imports_max: usize, tables: usize, prefix: &str) -> Bench {
    let id = keep(format!("{prefix}{i}"));
    let mut create = String::new();
    for t in 0..tables {
        create.push_str(&format!(
            "CREATE TABLE {{schema}}.t{t} (id bigserial PRIMARY KEY, v text NOT NULL DEFAULT '', n bigint NOT NULL DEFAULT 0);\n"
        ));
    }
    let mut views = String::new();
    let mut out = Vec::new();
    for e in 0..exports {
        let name = keep(format!("e{e}"));
        views.push_str(&format!(
            "CREATE VIEW {{schema}}._v1_{name} AS SELECT id, v FROM {{schema}}.t{};\n",
            e % tables.max(1)
        ));
        out.push(SqlExport::new(name, 1));
    }
    let mut imports = Vec::new();
    'all: for j in 0..i {
        for e in 0..exports {
            if imports.len() >= imports_max {
                break 'all;
            }
            imports.push(SqlImport::new(
                keep(format!("{prefix}{j}")),
                keep(format!("e{e}")),
                1,
            ));
        }
    }
    let mut steps = vec![ModuleMigration::sql("create the tables", keep(create))];
    if exports > 0 {
        steps.push(ModuleMigration::sql("export the views", keep(views)));
    }
    Bench {
        id,
        steps,
        exports: out,
        imports,
    }
}

fn main() -> std::process::ExitCode {
    let modules = number("BENCH_MODULES", 8);
    let exports = number("BENCH_EXPORTS", 4);
    let imports = number("BENCH_IMPORTS", 15);
    let tables = number("BENCH_TABLES", 6);
    let off = number("BENCH_OFF", 0);
    let mut build = obop::Build::stock().identity("Start-cost bench", "bench-1");
    for i in 0..modules {
        build = build.module(module(i, exports, imports, tables, "bench_m"));
    }
    for i in 0..off {
        build = build.optional(module(i, 0, 0, tables, "bench_o"));
    }
    obop::run(build)
}
