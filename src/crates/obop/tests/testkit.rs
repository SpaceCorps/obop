//! D98 C4: the test kit of a customer build (`obop::testkit`, behind the `testkit` feature). This
//! file is a customer's crate in miniature: an integration test links the library the way a
//! customer's tests do, with one small native module that can be made wrong in the three ways the
//! kit must find (a command left out of MCP, a command that `register` never binds, a route that
//! binds either). The out-of-tree fixture `examples/native-build` runs the same kit from its own
//! workspace.

use obop::app::App;
use obop::testkit::{
    self, RouteBinding, assert_route_parity, assert_surface_parity, assert_surface_parity_of,
    check_all_modules, route_parity, surface_parity, surface_parity_of,
};
use obop::{Build, BuildError};
use obop_commands::Value;
use obop_native::{Ctx, NATIVE_API_VERSION, NativeModule};
use obop_registry::{CommandDef, FieldDef, ModelDef, Module, ModuleMeta, Surfaces};
use obop_types::DataClass;

/// One module, `kit`, with one model `kit_note` and one custom command `shout`.
struct Kit {
    id: &'static str,
    noun: &'static str,
    reader: &'static str,
    writer: &'static str,
    licence: &'static str,
    /// The surfaces the command `shout` is declared on.
    shout_surfaces: Surfaces,
    /// Leave `shout` unbound in `register`.
    forget_shout: bool,
    /// Refuse the generated `delete` for everyone, as the mileage module does for a trip.
    refuse_delete: bool,
}

impl Kit {
    fn new() -> Self {
        Self {
            id: "kit",
            noun: "kit_note",
            reader: "kit.reader",
            writer: "kit.writer",
            licence: "LicenseRef-Example-Customer",
            shout_surfaces: Surfaces::ALL,
            forget_shout: false,
            refuse_delete: false,
        }
    }

    fn without_mcp(mut self) -> Self {
        self.shout_surfaces = Surfaces {
            rest: true,
            mcp: false,
            cli: true,
        };
        self
    }

    fn forgetting_shout(mut self) -> Self {
        self.forget_shout = true;
        self
    }

    fn def(&self) -> ModelDef {
        let field = |name, description| {
            FieldDef::new(name, description, DataClass::None, false, self.reader)
        };
        ModelDef {
            name: self.noun,
            description: "A note of the kit module",
            read_group: self.reader,
            write_group: self.writer,
            access: None,
            fields: vec![
                field("title", "The title of the note").required(),
                field("text", "Input of shout: the text to answer in capitals"),
                field("shouted", "Answer of shout: the text in capitals"),
            ],
            commands: vec![{
                let mut c = CommandDef::new(
                    "shout",
                    "Answer the given text in capitals",
                    // The writer group, so that the groups of the surfaces differ from the
                    // reader's and the per-group check has two groups to compare.
                    self.writer,
                );
                c.whole_model = true;
                c.surfaces = self.shout_surfaces;
                c
            }],
            ext: Default::default(),
        }
    }
}

impl NativeModule for Kit {
    fn native_api(&self) -> u32 {
        NATIVE_API_VERSION
    }

    fn module(&self) -> Module {
        Module {
            id: self.id.into(),
            name: "Kit".into(),
            description: "A module for the tests of the test kit".into(),
            models: vec![self.def()],
            meta: ModuleMeta::customer(
                "Example Customer AB",
                self.licence,
                "A module for the tests of the test kit",
            )
            .with_version("0.1.0"),
            ..Module::default()
        }
    }

    fn register(&self, ctx: &Ctx) {
        let m = self.module();
        ctx.dispatcher.register_crud(&m, &ctx.store);
        if self.refuse_delete {
            ctx.dispatcher
                .refuse_always(self.id, "kit_note.delete", "a note is never deleted");
        }
        if self.forget_shout {
            return;
        }
        ctx.dispatcher.register(
            &m,
            self.noun,
            "shout",
            Box::new(|input| {
                let text = match input {
                    Value::Map(map) => match map.get("text") {
                        Some(Value::Text(t)) => t.clone(),
                        _ => String::new(),
                    },
                    _ => String::new(),
                };
                Ok(Value::map([("shouted", Value::text(&text.to_uppercase()))]))
            }),
        );
    }
}

fn app_of(kit: Kit) -> App {
    App::in_memory(&Build::stock().module(kit)).expect("the build is accepted")
}

fn one(findings: &[String], needle: &str) -> bool {
    findings.iter().filter(|f| f.contains(needle)).count() >= 1
}

// ---- starting an app ------------------------------------------------------------------------

#[test]
fn in_memory_starts_an_app_of_the_build_and_two_apps_share_nothing() {
    let first = app_of(Kit::new());
    let second = App::in_memory(&Build::stock()).unwrap();
    assert!(first.modules.iter().any(|m| m.id == "kit"));
    assert!(!second.modules.iter().any(|m| m.id == "kit"));
    // A record written through one app is not in the other, even when both have the model.
    let third = app_of(Kit::new());
    testkit::call(
        &first,
        "kit_note.create",
        Value::map([("title", Value::text("one"))]),
    )
    .unwrap();
    assert_eq!(first.store.count("kit_note"), 1);
    assert_eq!(third.store.count("kit_note"), 0);
}

#[test]
fn a_refused_build_is_an_error_that_names_the_module() {
    let build = Build::stock().module(Kit::new()).module(Kit::new());
    let err: BuildError = match App::in_memory(&build) {
        Ok(_) => panic!("a clashing id was accepted"),
        Err(e) => e,
    };
    assert!(err.to_string().contains("kit"), "{err}");
}

#[test]
fn in_each_store_runs_the_test_over_memory_sqlite_and_postgres_when_asked_for() {
    let seen = std::sync::Mutex::new(Vec::new());
    let build = Build::stock().module(Kit::new());
    testkit::in_each_store(&build, |store, app| {
        seen.lock().unwrap().push(store.to_string());
        // A PostgreSQL database is shared with the other tests: read the record back by its id
        // and do not count on the size of the table.
        let title = format!("note {}", uuid_like());
        let created = testkit::call(
            app,
            "kit_note.create",
            Value::map([("title", Value::text(&title))]),
        )
        .unwrap();
        let Value::Map(created) = created else {
            panic!("{store}: create answered {created:?}")
        };
        let id = created["id"].clone();
        let read = testkit::call(app, "kit_note.get", Value::map([("id", id)])).unwrap();
        let Value::Map(read) = read else {
            panic!("{store}: get answered {read:?}")
        };
        assert_eq!(read.get("title"), Some(&Value::text(&title)), "{store}");
        let shouted = testkit::call(
            app,
            "kit_note.shout",
            Value::map([("text", Value::text("hi"))]),
        )
        .unwrap();
        assert_eq!(
            shouted,
            Value::map([("shouted", Value::text("HI"))]),
            "{store}"
        );
    });
    let mut want = vec!["memory:".to_string(), "sqlite::memory:".to_string()];
    if let Some(url) = testkit::postgres_url() {
        want.push(url.split("://").next().unwrap().to_string());
    }
    // The in-memory URLs are shown whole (they have no scheme separator); PostgreSQL by scheme.
    let shown: Vec<String> = seen.into_inner().unwrap();
    assert_eq!(shown, want);
}

fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{n:x}")
}

/// Over PostgreSQL, when the environment names a database: `App::in_postgres` opens it, the
/// module's model works there, and the kit's checks hold for the same app.
#[test]
fn in_postgres_starts_an_app_when_a_database_is_named() {
    let Some(url) = testkit::postgres_url() else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the PostgreSQL half of this test is skipped");
        return;
    };
    let app = App::in_postgres(&Build::stock().module(Kit::new()), &url).unwrap();
    assert_surface_parity(&app);
    let title = format!("pg {}", uuid_like());
    testkit::call(
        &app,
        "kit_note.create",
        Value::map([("title", Value::text(&title))]),
    )
    .unwrap();
    let rows = testkit::call(&app, "kit_note.list", Value::Map(Default::default())).unwrap();
    let Value::List(rows) = rows else {
        panic!("list answered {rows:?}")
    };
    assert!(
        rows.iter()
            .any(|r| matches!(r, Value::Map(m) if m.get("title") == Some(&Value::text(&title))))
    );
    // A database that is not there is an error and not a panic.
    assert!(App::in_postgres(&Build::stock(), "postgres://nobody@127.0.0.1:1/none").is_err());
}

// ---- surface parity -------------------------------------------------------------------------

#[test]
fn surface_parity_holds_for_a_module_that_is_on_every_surface() {
    let app = app_of(Kit::new());
    assert_eq!(surface_parity(&app), Vec::<String>::new());
    assert_surface_parity(&app);
}

#[test]
fn surface_parity_of_a_stock_build_has_nothing_to_check_but_names_the_built_in_ones_on_request() {
    // No customer module: nothing is checked, and nothing is found.
    let stock = App::in_memory(&Build::stock()).unwrap();
    assert!(surface_parity(&stock).is_empty());
    // Built-in modules satisfy the same rule, so the kit's reading of the four surfaces is not
    // vacuous: if it were wrong about a surface it would find something here.
    assert_surface_parity_of(
        &stock,
        &[
            "base",
            "crm",
            "sales",
            "invoicing",
            "mileage",
            "observability",
        ],
    );
    // An id that is no module is a finding, not a pass.
    let findings = surface_parity_of(&stock, &["nothing"]);
    assert!(
        one(&findings, "module nothing is not a module"),
        "{findings:?}"
    );
}

#[test]
fn assert_surface_parity_catches_a_command_missing_on_one_surface() {
    let app = app_of(Kit::new().without_mcp());
    let findings = surface_parity(&app);
    assert!(
        one(
            &findings,
            "kit_note.shout is on the command line, REST, OpenAPI but not on MCP"
        ),
        "{findings:?}"
    );
    // The same command is seen again for the caller that holds only its group, so the findings
    // say who the disagreement is for.
    assert!(
        one(&findings, "for a caller that holds only kit.writer"),
        "{findings:?}"
    );
    // The assertion fails with the finding in its message.
    let result =
        std::panic::catch_unwind(|| assert_surface_parity(&app_of(Kit::new().without_mcp())));
    let message = *result
        .expect_err("the assertion did not fail")
        .downcast::<String>()
        .unwrap();
    assert!(message.contains("kit_note.shout"), "{message}");
}

#[test]
fn a_command_that_is_declared_and_never_registered_is_on_no_surface() {
    let app = app_of(Kit::new().forgetting_shout());
    let findings = surface_parity(&app);
    assert!(
        one(&findings, "kit_note.shout is declared but is on no surface"),
        "{findings:?}"
    );
    // The generated commands, which `register_crud` bound, are not named.
    assert!(!one(&findings, "kit_note.create"), "{findings:?}");
}

/// `refuse_always` leaves a command out of the OpenAPI document on purpose and keeps it on the other
/// three, where the refusal is the answer. That is not a missing command.
#[test]
fn a_command_that_the_module_refuses_for_everyone_is_not_a_missing_command() {
    let mut kit = Kit::new();
    kit.refuse_delete = true;
    let app = app_of(kit);
    assert_surface_parity(&app);
    // The command is refused, and is still there.
    let refused = testkit::call(
        &app,
        "kit_note.delete",
        Value::map([("id", Value::text("x"))]),
    );
    assert!(refused.is_err());
    let refused_ids = app.dispatcher.refused_for_everyone();
    assert!(refused_ids.contains("kit_note.delete"));
    // D103: `bulk_delete` runs the guards of `delete` per row, so a model whose `delete` is refused
    // offers it to nobody, and the metadata and the OpenAPI document leave it out with `delete`.
    // It is on the other three surfaces, and it is refused for everyone, not missing.
    assert!(
        refused_ids.contains("kit_note.bulk_delete"),
        "{refused_ids:?}"
    );
    assert!(
        !refused_ids.contains("kit_note.bulk_create"),
        "{refused_ids:?}"
    );
}

#[test]
fn a_command_that_is_declared_on_no_surface_on_purpose_is_not_a_finding() {
    let mut kit = Kit::new();
    kit.shout_surfaces = Surfaces {
        rest: false,
        mcp: false,
        cli: false,
    };
    let app = app_of(kit);
    assert_surface_parity(&app);
}

// ---- route parity ---------------------------------------------------------------------------

/// obop declares no module routes yet, so a build with none passes trivially; a module that has
/// routes lists what they bind and every one of them is on every surface.
#[test]
fn assert_route_parity_holds_for_the_routes_a_build_declares() {
    let app = app_of(Kit::new());
    assert_route_parity(&app, &[]);
    assert_route_parity(
        &app,
        &[
            RouteBinding::new("GET /kit/notes", "kit_note.list"),
            RouteBinding::new("POST /kit/notes", "kit_note.create"),
            RouteBinding::new("POST /kit/shout", "kit_note.shout"),
        ],
    );
}

#[test]
fn a_route_bound_to_a_command_with_no_mcp_exposure_fails() {
    let app = app_of(Kit::new().without_mcp());
    let findings = route_parity(
        &app,
        &[
            RouteBinding::new("POST /kit/shout", "kit_note.shout"),
            RouteBinding::new("GET /kit/notes", "kit_note.list"),
        ],
    );
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(
        findings[0].contains(
            "route POST /kit/shout binds kit_note.shout, which is on the command line, REST, OpenAPI but not on MCP"
        ),
        "{findings:?}"
    );
    let result = std::panic::catch_unwind(|| {
        assert_route_parity(
            &app_of(Kit::new().without_mcp()),
            &[RouteBinding::new("POST /kit/shout", "kit_note.shout")],
        )
    });
    assert!(result.is_err(), "the assertion did not fail");
}

#[test]
fn a_route_bound_to_a_command_that_is_not_registered_fails() {
    let app = app_of(Kit::new().forgetting_shout());
    let findings = route_parity(
        &app,
        &[
            RouteBinding::new("POST /kit/shout", "kit_note.shout"),
            RouteBinding::new("GET /kit/nothing", "kit_nothing.list"),
        ],
    );
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert!(
        one(
            &findings,
            "kit_note.shout, which is not a command of this build"
        ),
        "{findings:?}"
    );
    assert!(one(&findings, "kit_nothing.list"), "{findings:?}");
}

// ---- the install gate -----------------------------------------------------------------------

#[test]
fn check_all_modules_runs_the_install_gate_over_a_build() {
    let gate = check_all_modules(&app_of(Kit::new()));
    gate.assert_passes();
    assert!(gate.failures.is_empty(), "{:?}", gate.failures);
    assert!(gate.warnings.is_empty(), "{:?}", gate.warnings);

    // A proprietary licence is a warning and does not fail.
    let mut proprietary = Kit::new();
    proprietary.licence = "Proprietary";
    let gate = check_all_modules(&app_of(proprietary));
    gate.assert_passes();
    assert!(one(&gate.warnings, "kit:"), "{:?}", gate.warnings);

    // A command on some surfaces and not on others fails the gate (D41), by the same rule as the
    // surface check, and the failure names the module.
    let gate = check_all_modules(&app_of(Kit::new().without_mcp()));
    assert!(
        gate.failures
            .iter()
            .any(|f| f.starts_with("kit:") && f.contains("on REST, MCP and CLI or on none")),
        "{:?}",
        gate.failures
    );
    let result = std::panic::catch_unwind(|| {
        check_all_modules(&app_of(Kit::new().without_mcp())).assert_passes()
    });
    assert!(result.is_err(), "the gate did not fail");

    // The built-in modules are in the gate too: the stock build passes.
    check_all_modules(&App::in_memory(&Build::stock()).unwrap()).assert_passes();
}

// ---- the source scan ------------------------------------------------------------------------

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "obop-testkit-{tag}-{}-{}",
        std::process::id(),
        uuid_like()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn scan_sources_finds_the_name_of_a_table_of_obop_and_nothing_else() {
    let dir = temp_dir("scan");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(
        dir.join("clean.rs"),
        "// the table \"auth_user\" is not read here\nfn a() -> &'static str { \"kit_note\" }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("sub/bad.rs"),
        "fn b(s: &Store) {\n    let _ = s.get(\"auth_user\", \"1\");\n}\n",
    )
    .unwrap();
    let findings = testkit::scan_sources(&dir);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(
        findings[0].ends_with("bad.rs:2: \"auth_user\""),
        "{findings:?}"
    );
    assert!(std::panic::catch_unwind(|| testkit::assert_sources_clean(&dir)).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_kit_source_scan_finds_nothing_in_the_sources_of_the_example_module() {
    let probe = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/customer_probe");
    testkit::assert_sources_clean(&probe);
}

#[test]
fn scan_sources_fails_on_a_directory_that_it_cannot_scan() {
    // A path that is not there is a finding, so a typo never passes having scanned nothing.
    let missing = std::env::temp_dir().join(format!("obop-testkit-missing-{}", uuid_like()));
    let findings = testkit::scan_sources(&missing);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(findings[0].contains("cannot be read"), "{findings:?}");
    assert!(std::panic::catch_unwind(|| testkit::assert_sources_clean(&missing)).is_err());
    // A directory with no Rust file in it is one too.
    let empty = temp_dir("scan-empty");
    std::fs::write(empty.join("notes.txt"), "auth_user").unwrap();
    let findings = testkit::scan_sources(&empty);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(findings[0].contains("no .rs file"), "{findings:?}");
    // So is a file that is not text.
    std::fs::write(empty.join("bad.rs"), [0xff, 0xfe, 0x00]).unwrap();
    let findings = testkit::scan_sources(&empty);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(
        findings[0].contains("bad.rs: cannot be read"),
        "{findings:?}"
    );
    std::fs::remove_dir_all(&empty).unwrap();
}

#[test]
fn scan_sources_sees_a_name_after_a_quote_character_and_ignores_an_everyday_word() {
    let dir = temp_dir("scan-lexer");
    std::fs::write(
        dir.join("a.rs"),
        concat!(
            "fn a(s: &Store) { let q = '\"'; s.get(\"auth_user\", q); }\n",
            "fn b() -> &'static str { r#\"auth_token\"# }\n",
            "fn c() -> &'static str { \"device\" }\n",
        ),
    )
    .unwrap();
    let findings = testkit::scan_sources(&dir);
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert!(
        findings[0].ends_with("a.rs:1: \"auth_user\""),
        "{findings:?}"
    );
    assert!(
        findings[1].ends_with("a.rs:2: \"auth_token\""),
        "{findings:?}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
