//! D98 C2: a customer's crate puts a native module into its own build of obop. These tests are
//! such a crate: an integration test is a separate crate that links the library, and
//! `examples/customer_probe` is such a binary (the stock obop plus one module). The module itself
//! is `examples/customer_probe/probe.rs`, which the tests include and the example includes too.
//!
//! In-process tests make apps from a `Build` and read what they hold (modules, groups, the
//! metadata that `/api/meta` serves). The process tests start the example binary and read what
//! its command line, MCP and OpenAPI say, and that its `--version` and its exit statuses are what
//! D98 says. The 35-command comparison of the stock binary against its parent is in Evidence of
//! D98, not here.

#[path = "../examples/customer_probe/probe.rs"]
mod probe;

use obop::app::App;
use obop::{Build, BuildError};
use obop_commands::{ADMIN_GROUP, Principal, Store, Surface, Value, Vault};
use obop_native::NATIVE_API_VERSION;
use obop_registry::{ModuleMeta, Origin};
use probe::Probe;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

fn make(build: &Build) -> Result<App, BuildError> {
    App::with_build(Store::new(), build)
}

fn refused(build: &Build) -> String {
    match make(build) {
        Ok(_) => panic!("the build was not refused"),
        Err(e) => e.to_string(),
    }
}

const STOCK_IDS: [&str; 14] = [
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
    "platform",
];

fn ids(app: &App) -> Vec<String> {
    app.modules.iter().map(|m| m.id.clone()).collect()
}

fn call(app: &App, command: &str, input: Value) -> Result<Value, String> {
    app.dispatcher
        .call(
            Surface::Rest,
            &Principal::user("root", &[ADMIN_GROUP]),
            &mut Vault::new(),
            command,
            &input,
        )
        .map(|r| r.value)
        .map_err(|e| format!("{e:?}"))
}

// ---- the stock build ------------------------------------------------------------------------

#[test]
fn the_stock_build_equals_todays_list() {
    assert!(Build::stock().is_stock());
    let stock = make(&Build::stock()).unwrap();
    assert_eq!(ids(&stock), STOCK_IDS);
    // `App::new` and `App::with_store` are the stock build: the same modules and the same models.
    let plain = App::new();
    assert_eq!(ids(&plain), ids(&stock));
    assert_eq!(
        plain.dispatcher.model_names(),
        stock.dispatcher.model_names()
    );
    assert_eq!(plain.all_groups(), stock.all_groups());
    // No module of the stock build says it is a customer's, and the first-party ones say so.
    for m in &stock.modules {
        assert_ne!(m.meta.origin, Origin::Customer, "{}", m.id);
    }
    assert_eq!(stock.modules[0].meta.origin, Origin::FirstParty);
    // A build with an identity but no module is not the stock build: it says who it is.
    assert!(!Build::stock().identity("X", "1").is_stock());
}

// ---- what a customer module is ---------------------------------------------------------------

#[test]
fn a_module_added_through_the_build_registers_after_the_built_in_ones() {
    let app = make(&Build::stock().module(Probe::new())).unwrap();
    let mut want: Vec<String> = STOCK_IDS.iter().map(|s| s.to_string()).collect();
    want.push("probe".into());
    assert_eq!(ids(&app), want);
    assert_eq!(
        app.dispatcher.model_owner("probe_note").as_deref(),
        Some("probe")
    );
    let probe = app.modules.last().unwrap();
    assert_eq!(probe.meta.origin, Origin::Customer);
    assert_eq!(probe.meta.author, "Example Customer AB");
    assert_eq!(probe.meta.version, "0.3.1");
    // The installer lists it with the built-in ones, and a package cannot take its id.
    let listed = app.installer.list();
    assert!(listed.iter().any(|p| p.id == "probe"));
    // The generated commands and the custom command work like those of any module.
    let id = call(
        &app,
        "probe_note.create",
        Value::map([("title", Value::text("hello"))]),
    )
    .unwrap();
    assert!(matches!(id, Value::Map(_)), "{id:?}");
    let shouted = call(
        &app,
        "probe_note.shout",
        Value::map([("text", Value::text("hello"))]),
    )
    .unwrap();
    assert_eq!(shouted, Value::map([("shouted", Value::text("HELLO"))]));
}

#[test]
fn customer_groups_appear_in_all_groups() {
    let app = make(&Build::stock().module(Probe::new())).unwrap();
    let groups = app.all_groups();
    for g in ["probe.reader", "probe.writer", "base.user"] {
        assert!(groups.iter().any(|x| x == g), "{g} is missing: {groups:?}");
    }
    assert!(groups.windows(2).all(|w| w[0] < w[1]), "{groups:?}");
    // The dispatcher offers them to the account administration as well (D69).
    let known = app.dispatcher.known_groups();
    assert!(known.iter().any(|g| g == "probe.reader"), "{known:?}");
}

#[test]
fn the_demo_data_of_a_native_module_is_seeded_with_the_rest() {
    let app = make(&Build::stock().module(Probe::new())).unwrap();
    assert_eq!(app.store.count("probe_note"), 0);
    app.seed_demo();
    assert_eq!(app.store.count("probe_note"), 1);
    // Under the rule of the built-in seeds: a second call writes nothing.
    app.seed_demo();
    assert_eq!(app.store.count("probe_note"), 1);
    // The stock build has no such record.
    let stock = App::new();
    stock.seed_demo();
    assert_eq!(stock.store.count("probe_note"), 0);
}

// ---- refusals --------------------------------------------------------------------------------

#[test]
fn a_clashing_id_is_refused() {
    // The id of a built-in module.
    let why = refused(&Build::stock().module(Probe {
        id: "crm",
        ..Probe::new()
    }));
    assert!(
        why.contains("module crm") && why.contains("already has this id"),
        "{why}"
    );
    // The id of the module added before it.
    let why = refused(&Build::stock().module(Probe::new()).module(Probe {
        noun: "probe_other",
        ..Probe::new()
    }));
    assert!(
        why.contains("module probe") && why.contains("already has this id"),
        "{why}"
    );
    // An id that is not a namespace.
    for bad in ["Probe", "9probe", "pro-be", "", "probe note"] {
        let why = refused(&Build::stock().module(Probe {
            id: bad,
            ..Probe::new()
        }));
        assert!(why.contains("lowercase letters"), "{bad:?}: {why}");
    }
}

#[test]
fn a_model_of_another_module_or_of_the_program_is_refused() {
    for taken in ["party", "lead", "user_account", "security_event"] {
        let why = refused(&Build::stock().module(Probe {
            noun: taken,
            ..Probe::new()
        }));
        assert!(
            why.contains(taken) && why.contains("already taken"),
            "{taken}: {why}"
        );
    }
}

#[test]
fn a_model_that_register_leaves_out_is_refused() {
    let why = refused(&Build::stock().module(Probe {
        forget_register: true,
        ..Probe::new()
    }));
    assert!(why.contains("does not register it"), "{why}");
}

#[test]
fn a_group_in_the_namespace_of_another_module_is_refused_unless_that_module_uses_it() {
    // An invented group of the namespace of crm.
    let why = refused(&Build::stock().module(Probe {
        writer: "crm.superuser",
        ..Probe::new()
    }));
    assert!(
        why.contains("crm.superuser") && why.contains("namespace of the module crm"),
        "{why}"
    );
    // Using a group that exists, `platform.admin` or `base.user`, is how a module says who may.
    let app = make(&Build::stock().module(Probe {
        writer: "platform.admin",
        reader: "base.user",
        ..Probe::new()
    }))
    .unwrap();
    assert!(app.all_groups().iter().any(|g| g == "platform.admin"));
    // A group of a namespace that no module has is the module's to name.
    make(&Build::stock().module(Probe {
        reader: "reporting.reader",
        ..Probe::new()
    }))
    .unwrap();
}

#[test]
fn a_customer_module_never_claims_spacecorps() {
    for (author, licence, said) in [
        ("SpaceCorps", "LicenseRef-X", "SpaceCorps as its author"),
        ("  spacecorps ", "LicenseRef-X", "SpaceCorps as its author"),
        ("", "LicenseRef-X", "names its author"),
        ("Example AB", "", "names its licence"),
    ] {
        let why = refused(&Build::stock().module(Probe {
            meta: ModuleMeta::customer(author, licence, "A probe"),
            ..Probe::new()
        }));
        assert!(why.contains(said), "{author:?} {licence:?}: {why}");
    }
    // `modules check` reports the same as an install-gate violation.
    let mut m = Probe::new();
    m.meta = ModuleMeta::customer("SpaceCorps", "LicenseRef-X", "A probe");
    let violations = obop_registry::check_module(&obop_native::NativeModule::module(&m));
    assert!(
        violations.iter().any(|v| v.problem.contains("SpaceCorps")),
        "{violations:?}"
    );
}

#[test]
fn a_module_added_through_the_build_cannot_claim_first_party_origin() {
    let first_party = ModuleMeta::first_party("A probe", &["other"], &["probe"], "box", &[]);
    let why = refused(&Build::stock().module(Probe {
        meta: first_party,
        ..Probe::new()
    }));
    assert!(why.contains("claims first-party origin"), "{why}");
    // A `ModuleMeta` built by hand, with no origin said, is a customer's the moment it is added.
    let by_hand = ModuleMeta {
        version: "1.0.0".into(),
        author: "Example AB".into(),
        license: "LicenseRef-X".into(),
        requires_core: "^0.2".into(),
        ..ModuleMeta::default()
    };
    assert_eq!(by_hand.origin, Origin::Undeclared);
    let app = make(&Build::stock().module(Probe {
        meta: by_hand,
        ..Probe::new()
    }))
    .unwrap();
    assert_eq!(app.modules.last().unwrap().meta.origin, Origin::Customer);
    // The built-in modules keep theirs.
    assert_eq!(app.modules[0].meta.origin, Origin::FirstParty);
}

#[test]
fn a_proprietary_licence_is_flagged() {
    let flagged = |licence: &str| {
        let m = Probe {
            meta: ModuleMeta::customer("Example AB", licence, "A probe"),
            ..Probe::new()
        };
        obop_registry::customer::warnings(&obop_native::NativeModule::module(&m))
    };
    for licence in ["proprietary", "UNLICENSED", "Proprietary"] {
        let w = flagged(licence);
        assert_eq!(w.len(), 1, "{licence}: {w:?}");
        assert!(w[0].contains("LICENSE and NOTICE"), "{w:?}");
    }
    assert!(flagged("LicenseRef-Example-Customer").is_empty());
    assert!(flagged("MIT").is_empty());
    // Validation warns about proprietary terms without deciding legal compatibility.
    make(&Build::stock().module(Probe {
        meta: ModuleMeta::customer("Example AB", "proprietary", "A probe"),
        ..Probe::new()
    }))
    .unwrap();
    // The modules of obop itself never earn it.
    for m in &App::new().modules {
        assert!(obop_registry::customer::warnings(m).is_empty(), "{}", m.id);
    }
}

#[test]
fn a_native_api_mismatch_is_refused() {
    for api in [0, NATIVE_API_VERSION + 1, u32::MAX] {
        let why = refused(&Build::stock().module(Probe {
            api,
            ..Probe::new()
        }));
        assert!(
            why.contains("module probe")
                && why.contains(&format!("written for native API {api}"))
                && why.contains(&format!("native API {NATIVE_API_VERSION}")),
            "{why}"
        );
    }
    // The number that the library states is the number of the crate that holds the trait.
    assert_eq!(NATIVE_API_VERSION, obop_types::NATIVE_API_VERSION);
}

#[test]
fn a_dependency_must_be_registered_before_the_module_and_must_fit() {
    let needs = |id: &str, req: &str| {
        ModuleMeta::customer("Example AB", "LicenseRef-X", "A probe").with_dependency(id, req)
    };
    make(&Build::stock().module(Probe {
        meta: needs("crm", "^0.2"),
        ..Probe::new()
    }))
    .unwrap();
    let why = refused(&Build::stock().module(Probe {
        meta: needs("crm", "^9"),
        ..Probe::new()
    }));
    assert!(why.contains("needs crm ^9"), "{why}");
    let why = refused(&Build::stock().module(Probe {
        meta: needs("nosuch", "^0.1"),
        ..Probe::new()
    }));
    assert!(why.contains("needs the module nosuch"), "{why}");
    // The core it needs.
    let mut meta = ModuleMeta::customer("Example AB", "LicenseRef-X", "A probe");
    meta.requires_core = "^9".into();
    let why = refused(&Build::stock().module(Probe {
        meta,
        ..Probe::new()
    }));
    assert!(why.contains("needs core ^9"), "{why}");
    // A version that is not semantic.
    let why = refused(&Build::stock().module(Probe {
        meta: ModuleMeta::customer("Example AB", "LicenseRef-X", "A probe").with_version("one"),
        ..Probe::new()
    }));
    assert!(why.contains("not a semantic version"), "{why}");
}

#[test]
fn a_build_identity_is_plain_text() {
    for (name, revision) in [("", "1"), ("a\nb", "1"), ("a", "1\u{1b}[31m")] {
        let why = refused(&Build::stock().identity(name, revision));
        assert!(
            why.contains("build identity"),
            "{name:?} {revision:?}: {why}"
        );
    }
    let long = "x".repeat(65);
    assert!(refused(&Build::stock().identity(&long, "1")).contains("build identity"));
    make(&Build::stock().identity("Example Customer", "")).unwrap();
}

// ---- no global ------------------------------------------------------------------------------

#[test]
fn two_in_memory_apps_with_different_builds_do_not_interfere() {
    let stock = make(&Build::stock()).unwrap();
    let custom = make(&Build::stock().module(Probe::new())).unwrap();
    let other = make(&Build::stock().module(Probe {
        id: "probe_two",
        noun: "probe_two_note",
        reader: "probe_two.reader",
        writer: "probe_two.writer",
        ..Probe::new()
    }))
    .unwrap();
    // Made in this order and read in another, each holds what its own build says.
    assert_eq!(ids(&custom).last().map(String::as_str), Some("probe"));
    assert_eq!(ids(&other).last().map(String::as_str), Some("probe_two"));
    assert_eq!(ids(&stock), STOCK_IDS);
    assert!(stock.dispatcher.model_owner("probe_note").is_none());
    assert!(other.dispatcher.model_owner("probe_note").is_none());
    assert!(custom.dispatcher.model_owner("probe_two_note").is_none());
    assert!(!stock.all_groups().iter().any(|g| g.starts_with("probe")));
    // A record of one app is not in the other, and a refused build leaves nothing behind.
    call(
        &custom,
        "probe_note.create",
        Value::map([("title", Value::text("a"))]),
    )
    .unwrap();
    assert_eq!(custom.store.count("probe_note"), 1);
    assert_eq!(other.store.count("probe_note"), 0);
    let _ = make(&Build::stock().module(Probe {
        id: "crm",
        ..Probe::new()
    }));
    assert_eq!(ids(&make(&Build::stock()).unwrap()), STOCK_IDS);
}

#[test]
fn a_dropped_app_with_a_native_module_releases_its_dispatcher() {
    let app = make(&Build::stock().module(Probe::new())).unwrap();
    let dispatcher = Arc::downgrade(&app.dispatcher);
    drop(app);
    assert!(
        dispatcher.upgrade().is_none(),
        "{} strong references to the dispatcher are left",
        dispatcher.strong_count()
    );
}

// ---- /api/meta ------------------------------------------------------------------------------

/// `/api/meta` of `app` through the router, as a user who holds every group of the app.
async fn api_meta(app: &App) -> serde_json::Value {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let auth = Arc::new(obop_auth::Auth::with_test_params(app.store.backend()));
    auth.create_user("ada", "correct horse battery", &app.all_groups())
        .unwrap();
    let router = obop_http::router(
        obop_http::HttpState::new(app.dispatcher.clone(), auth.clone()),
        None,
    );
    let token = {
        let resp = router
            .clone()
            .oneshot(
                Request::post("/api/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"username":"ada","password":"correct horse battery"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let b: serde_json::Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        b["token"].as_str().unwrap().to_string()
    };
    let resp = router
        .clone()
        .oneshot(
            Request::get("/api/meta")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[tokio::test]
async fn a_native_module_shows_in_api_meta() {
    let app = make(&Build::stock().module(Probe::new())).unwrap();
    let meta = api_meta(&app).await;
    let modules = meta["modules"].as_array().unwrap();
    let probe = modules
        .iter()
        .find(|m| m["id"] == "probe")
        .unwrap_or_else(|| panic!("probe is not in /api/meta: {modules:?}"));
    assert_eq!(probe["name"], "Probe");
    let model = &probe["models"][0];
    assert_eq!(model["name"], "probe_note");
    let actions: Vec<&str> = model["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap())
        .collect();
    assert!(actions.contains(&"probe_note.shout"), "{actions:?}");
    // The stock modules are all still there, in front of it.
    let listed: Vec<&str> = modules.iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(listed.iter().position(|i| *i == "base"), Some(0));
    assert!(
        listed.iter().position(|i| *i == "probe") > listed.iter().position(|i| *i == "mileage")
    );
}

/// D98 Decision 5: the installer's record of a customer module names the customer as its author
/// and its own licence, never SpaceCorps and AGPL-3.0-only, and it cannot be uninstalled (it is
/// compiled in). The record keeps `source` `builtin`, which says "linked into this binary" and
/// is what the back office and the installer key on; an explicit `origin` key is not in the
/// record (D98 Built today).
#[test]
fn the_installers_record_of_a_customer_module_names_its_author_and_licence() {
    let app = make(&Build::stock().module(Probe::new())).unwrap();
    let rows = match call(&app, "module.list", Value::Map(Default::default())).unwrap() {
        Value::List(l) => l,
        other => panic!("module.list returned {other:?}"),
    };
    let text = |m: &std::collections::BTreeMap<String, Value>, k: &str| match m.get(k) {
        Some(Value::Text(t)) => t.clone(),
        other => panic!("{k}: {other:?}"),
    };
    let row_of = |id: &str| match rows
        .iter()
        .find(|r| matches!(r, Value::Map(m) if m["id"] == Value::text(id)))
    {
        Some(Value::Map(m)) => m.clone(),
        _ => panic!("no row for {id}"),
    };
    let probe = row_of("probe");
    assert_eq!(text(&probe, "author"), "Example Customer AB");
    assert_eq!(text(&probe, "license"), "LicenseRef-Example-Customer");
    assert_eq!(text(&probe, "source"), "builtin");
    assert_eq!(probe["uninstallable"], Value::Bool(false));
    // A first-party module of the same build says what it always said.
    let base = row_of("base");
    assert_eq!(text(&base, "author"), "SpaceCorps");
    assert_eq!(text(&base, "license"), "AGPL-3.0-only");
}

// ---- a customer's binary, as a process -------------------------------------------------------

struct Ran {
    out: String,
    err: String,
    code: i32,
}

/// The example binary. `cargo test -p obop` builds the examples of the package in the same run, so
/// it is current; `cargo test -p obop --test native_build` alone does not build it (and naming it
/// with `--example` builds it as a test, not as the program), so a run that way builds it first
/// with `cargo build -p obop --example customer_probe`, and the test says so when it is missing.
fn probe_bin() -> PathBuf {
    // Cargo places examples beside the main binary, even with per-crate test directories.
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_obop"))
        .with_file_name("examples")
        .join(format!("customer_probe{}", std::env::consts::EXE_SUFFIX));
    assert!(
        bin.exists(),
        "{} is missing: run `cargo test -p obop`, or `cargo build -p obop --example customer_probe` before `cargo test -p obop --test native_build`",
        bin.display()
    );
    bin
}

fn run_in(dir: &std::path::Path, args: &[&str], env: &[(&str, &str)], stdin: &str) -> Ran {
    run_bin(&probe_bin(), dir, args, env, stdin)
}

/// A standard install spans more than one tools/list page. Follow the returned
/// cursor with the same handshake, without replaying any tool calls.
fn probe_tools(dir: &std::path::Path, db: &str, env: &[(&str, &str)], input: &str) -> Ran {
    let args = ["mcp", "--dev-auth", "--db", db];
    let mut result = run_in(dir, &args, env, input);
    let mut seen = std::collections::BTreeSet::new();
    let mut page = result.out.clone();
    loop {
        let reply = page
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|v| v["id"] == 2)
            .expect("tools/list response");
        assert!(
            reply["result"]["tools"].is_array(),
            "invalid tools/list response"
        );
        let Some(cursor) = reply["result"]["nextCursor"].as_str() else {
            break;
        };
        assert!(seen.insert(cursor.to_owned()), "repeated MCP cursor");
        let request = serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"cursor":cursor}});
        let init = input.lines().take(2).collect::<Vec<_>>().join("\n");
        let next = run_in(dir, &args, env, &format!("{init}\n{request}\n"));
        assert_eq!(next.code, 0, "{}", next.err);
        page = next.out;
        result.out.push_str(&page);
    }
    result
}

/// The same for any binary: the customer's example, or the stock `obop` of this package.
fn run_bin(
    bin: &std::path::Path,
    dir: &std::path::Path,
    args: &[&str],
    env: &[(&str, &str)],
    stdin: &str,
) -> Ran {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("OBOP_DATABASE_URL")
        .env_remove("OBOP_TOKEN")
        .env_remove("OBOP_OPTIONAL_MODULES")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let o = child.wait_with_output().unwrap();
    Ran {
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
        code: o.status.code().unwrap_or(-1),
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("obop-native-build-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_customer_binary_names_itself_and_its_modules_in_version() {
    let dir = scratch("version");
    let r = run_in(&dir, &["--version"], &[], "");
    assert_eq!(r.code, 0, "{}", r.err);
    let lines: Vec<&str> = r.out.lines().collect();
    assert_eq!(lines.len(), 4, "{lines:?}");
    // The first line is the stock line: `obop VERSION (COMMIT)`.
    assert!(
        lines[0].starts_with(&format!("obop {} (", obop_types::CORE_VERSION))
            && lines[0].ends_with(')'),
        "{}",
        lines[0]
    );
    assert_eq!(lines[1], "build: Example Customer build-1");
    assert_eq!(lines[2], format!("native api: {NATIVE_API_VERSION}"));
    assert_eq!(
        lines[3],
        "module: probe 0.3.1 (customer; author Example Customer AB; licence LicenseRef-Example-Customer)"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// The surfaces of a customer's binary: `modules check`, `modules list`, `modules labels`,
/// `openapi`, the command line and MCP all see the module that the build lists.
#[test]
fn all_call_sites_see_the_build() {
    let dir = scratch("sites");
    let db = "sqlite://native.db";

    // `modules check`: the install gate over every module, the customer's included.
    let r = run_in(&dir, &["modules", "check"], &[], "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.lines().any(|l| l == "ok    probe"), "{}", r.out);
    for id in STOCK_IDS {
        assert!(
            r.out.lines().any(|l| l == format!("ok    {id}")),
            "{id}: {}",
            r.out
        );
    }
    assert!(!r.out.contains("warn"), "{}", r.out);

    // `modules check` with a proprietary licence: a warning, and still status 0.
    let r = run_in(
        &dir,
        &["modules", "check"],
        &[("PROBE_LICENCE", "proprietary")],
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out
            .lines()
            .any(|l| l.starts_with("warn  probe: the licence is proprietary")),
        "{}",
        r.out
    );
    assert!(r.out.lines().any(|l| l == "ok    probe"), "{}", r.out);

    // `modules check FILE`: a package is checked against the customer's modules too. This one
    // takes the id of the customer's module. A stock binary has no module `probe`, so it prints
    // `ok` and exits 0 for the same file (checked by hand against the stock binary of this
    // branch); the customer's binary refuses it.
    let package = dir.join("probe.toml");
    std::fs::write(
        &package,
        r#"[module]
id = "probe"
version = "0.1.0"
name = "Probe clash"
description = "A package that takes the id of a customer module"
author = "Example"
summary = "A package that takes a module id"
license = "MIT"
requires_core = "^0.2.2"

[[model]]
name = "probe_extra"
description = "A model of the package"
read_group = "probe.user"
write_group = "probe.user"

  [[model.field]]
  name = "title"
  description = "A title"
  class = "none"
"#,
    )
    .unwrap();
    let r = run_in(&dir, &["modules", "check", "probe.toml"], &[], "");
    assert_eq!(r.code, 1, "{}{}", r.out, r.err);
    assert!(
        r.out
            .lines()
            .any(|l| l == "FAIL  probe.toml: probe is a built-in module"),
        "{}",
        r.out
    );

    // `modules labels`: the label template of the customer's module can be written.
    let r = run_in(&dir, &["modules", "labels", "probe", "sv"], &[], "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("probe_note"), "{}", r.out);

    // `openapi`: the document names the module's commands.
    let r = run_in(&dir, &["openapi"], &[], "");
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.out.contains("probe_note") && r.out.contains("shout"),
        "the document has no probe_note"
    );

    // `modules list` (the open of the app): the module is listed and says it is a customer's.
    let r = run_in(&dir, &["modules", "list", "--db", db], &[], "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let row = r
        .out
        .lines()
        .find(|l| l.starts_with("probe "))
        .unwrap_or_else(|| panic!("{}", r.out));
    assert!(
        row.contains("LicenseRef-Example-Customer")
            && row.contains("customer")
            && row.contains("0.3.1"),
        "{row}"
    );
    let base_row = r.out.lines().find(|l| l.starts_with("base ")).unwrap();
    assert!(
        base_row.contains("builtin") && base_row.contains("AGPL-3.0-only"),
        "{base_row}"
    );

    // The command line: the generated and the custom command, and the demo record.
    let r = run_in(&dir, &["commands", "--dev-auth", "--db", db], &[], "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("probe_note.shout") && r.out.contains("probe_note.list"),
        "{}",
        r.out
    );
    let r = run_in(
        &dir,
        &[
            "call",
            "probe_note",
            "shout",
            "text=quiet",
            "--dev-auth",
            "--db",
            db,
        ],
        &[],
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("QUIET"), "{}", r.out);
    // The narrow development principal is not widened by the customer's groups.
    let r = run_in(
        &dir,
        &[
            "call",
            "probe_note",
            "shout",
            "text=quiet",
            "--dev-auth",
            "--token",
            "dev-sales",
            "--db",
            db,
        ],
        &[],
        "",
    );
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(!r.out.contains("QUIET"), "{}", r.out);
    let r = run_in(
        &dir,
        &["call", "probe_note", "list", "--dev-auth", "--db", db],
        &[],
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("A note from the probe"),
        "the demo record is missing: {}",
        r.out
    );

    // MCP over standard input: the tool list has the module's tools, and a tool call works.
    let mcp = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"probe_note__shout","arguments":{"text":"mcp"}}}"#,
    ]
    .join("\n")
        + "\n";
    let r = probe_tools(&dir, db, &[], &mcp);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("probe_note__shout") && r.out.contains("probe_note__list"),
        "{}",
        r.out
    );
    let answer = r
        .out
        .lines()
        .find(|l| l.contains("\"id\":3"))
        .unwrap_or_else(|| panic!("no answer to the tool call: {}", r.out));
    assert!(
        answer.contains("MCP") && !answer.contains("\"error\""),
        "the tool call did not answer: {answer}"
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_refused_build_ends_a_customer_binary_with_status_two_and_a_line_that_names_the_module() {
    let dir = scratch("refused");
    let r = run_in(&dir, &["modules", "check"], &[("PROBE_API", "7")], "");
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    assert!(r.out.is_empty(), "{}", r.out);
    assert!(
        r.err.starts_with(
            "error: module probe: written for native API 7, but this obop is native API 1"
        ),
        "{}",
        r.err
    );
    // The same through the open of a database, before anything is written.
    let r = run_in(
        &dir,
        &["modules", "list", "--db", "sqlite://refused.db"],
        &[("PROBE_API", "7")],
        "",
    );
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    assert!(
        r.err
            .contains("error: module probe: written for native API 7"),
        "{}",
        r.err
    );
    // And `--version` still answers, naming the module and saying that it would be refused.
    let r = run_in(&dir, &["--version"], &[("PROBE_API", "7")], "");
    assert_eq!(r.code, 0);
    assert!(
        r.out.contains("written for native API 7, refused at start"),
        "{}",
        r.out
    );
    let _ = std::fs::remove_dir_all(dir);
}

// ---- module SQL (D99, S1) ---------------------------------------------------------------------

#[test]
fn a_module_that_declares_sql_is_refused_on_sqlite_and_is_not_when_only_inspected() {
    let dir = scratch("sql");
    let sql = [("PROBE_SQL", "1")];
    // Inspected: `modules check`, `modules labels` and `openapi` open no database, so the module
    // is not refused there and the registry it describes is the same.
    let r = run_in(&dir, &["modules", "check"], &sql, "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let r = run_in(&dir, &["openapi"], &sql, "");
    assert_eq!(r.code, 0, "{}{}", r.err, r.code);
    assert!(
        r.out.contains("probe_note"),
        "the module is in the document"
    );
    // A SQLite database: refused, by name, before anything is written.
    let r = run_in(
        &dir,
        &["modules", "list", "--db", "sqlite://sql.db"],
        &sql,
        "",
    );
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    assert!(
        r.err
            .contains("error: module probe: declares SQL of its own")
            && r.err.contains("needs PostgreSQL")
            && r.err.contains("this instance's database is sqlite"),
        "{}",
        r.err
    );
    // The same module without the declaration opens the same database.
    let r = run_in(
        &dir,
        &["modules", "list", "--db", "sqlite://sql.db"],
        &[],
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_provision_command_prints_its_statements_and_connects_to_nothing_with_dry_run() {
    let dir = scratch("provision");
    let stock = PathBuf::from(env!("CARGO_BIN_EXE_obop"));
    // The stock build owns no SQL: nothing to do, and no variable is needed.
    let r = run_bin(&stock, &dir, &["modules", "sql", "provision"], &[], "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out
            .contains("no module of this build declares SQL of its own"),
        "{}",
        r.out
    );
    let sql = [("PROBE_SQL", "1")];
    // A build that owns SQL needs the login role's name.
    let r = run_in(
        &dir,
        &["modules", "sql", "provision", "--dry-run"],
        &sql,
        "",
    );
    assert_eq!(r.code, 1, "{}{}", r.out, r.err);
    assert!(r.err.contains("OBOP_DB_MODULE_ROLE"), "{}", r.err);
    let named = [("PROBE_SQL", "1"), ("OBOP_DB_MODULE_ROLE", "modsql_login")];
    let r = run_in(
        &dir,
        &["modules", "sql", "provision", "--dry-run"],
        &named,
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    // What the module declares, for the operator who has not made the database yet: a comment at
    // the head of the script.
    assert!(
        r.out.starts_with(
            "-- Module probe declares: time zone \"UTC\", date style \"ISO, MDY\", any database locale."
        ),
        "{}",
        r.out
    );
    assert!(
        r.out.contains("CREATE SCHEMA IF NOT EXISTS \"mod_probe\";")
            && r.out
                .contains("CREATE ROLE \"modsql_login__probe\" NOLOGIN")
            && r.out.contains(
                "GRANT \"modsql_login__probe\" TO \"modsql_login\" WITH INHERIT FALSE, SET TRUE;"
            ),
        "{}",
        r.out
    );
    assert!(
        !r.out.to_uppercase().contains("SECURITY DEFINER"),
        "{}",
        r.out
    );
    // The script can be run again: the group is made only when it does not exist, and the whole
    // script is one transaction.
    assert!(
        r.out.contains(
            "IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'modsql_login__probe')"
        ) && r.out.contains("BEGIN;\n")
            && r.out.trim_end().ends_with("COMMIT;"),
        "{}",
        r.out
    );
    // Without --dry-run it needs the owner role's address, and a PostgreSQL one.
    let r = run_in(&dir, &["modules", "sql", "provision"], &named, "");
    assert_eq!(r.code, 1, "{}{}", r.out, r.err);
    assert!(r.err.contains("--db"), "{}", r.err);
    let r = run_in(
        &dir,
        &["modules", "sql", "provision", "--db", "sqlite://x.db"],
        &named,
        "",
    );
    assert_eq!(r.code, 1, "{}{}", r.out, r.err);
    assert!(r.err.contains("needs PostgreSQL"), "{}", r.err);
    // A name that cannot be quoted safely is refused before anything runs.
    let bad = [("PROBE_SQL", "1"), ("OBOP_DB_MODULE_ROLE", "Bad;Name")];
    let r = run_in(
        &dir,
        &["modules", "sql", "provision", "--dry-run"],
        &bad,
        "",
    );
    assert_eq!(r.code, 1, "{}{}", r.out, r.err);
    assert!(r.err.contains("OBOP_DB_MODULE_ROLE"), "{}", r.err);
    // The script is for an operator who makes the database before the build is whole: a step the
    // lint refuses (the build is refused at start-up) does not hide it. Only the declarations
    // that go into the script are checked.
    let flawed = [
        ("PROBE_STEPS", "grant"),
        ("OBOP_DB_MODULE_ROLE", "modsql_login"),
    ];
    let r = run_in(
        &dir,
        &["modules", "sql", "provision", "--dry-run"],
        &flawed,
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("-- Module probe declares:") && r.out.contains("CREATE SCHEMA"),
        "{}",
        r.out
    );
    let _ = std::fs::remove_dir_all(dir);
}

// ---- module SQL migration steps (D99, S2) ------------------------------------------------------

#[test]
fn a_module_that_lists_steps_without_declaring_sql_is_refused() {
    let mut p = Probe::new();
    p.migrations = probe::probe_steps();
    let text = refused(&Build::stock().module(p));
    assert!(
        text.contains("module probe: lists SQL migration steps, but declares_sql() is false"),
        "{text}"
    );
}

#[test]
fn a_step_the_lint_refuses_stops_the_build_and_names_the_module_the_step_and_the_rule() {
    let mut p = Probe::new();
    p.sql = true;
    p.migrations = probe::probe_steps();
    p.migrations[1] = obop_native::ModuleMigration::sql(
        "let everyone read",
        "CREATE TABLE {schema}.other (id int);\nGRANT SELECT ON {schema}.note TO PUBLIC;",
    );
    let text = refused(&Build::stock().module(p));
    assert!(
        text.contains("module probe: SQL migration steps refused")
            && text.contains("migration 0002 (let everyone read): line 2 [grant]"),
        "{text}"
    );
}

#[test]
fn the_refusal_of_a_step_ends_a_customer_binary_and_modules_check_names_it() {
    let dir = scratch("steps-lint");
    let r = run_in(&dir, &["modules", "check"], &[("PROBE_STEPS", "grant")], "");
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    assert!(
        r.err
            .contains("migration 0002 (let everyone read): line 1 [grant]"),
        "{}",
        r.err
    );
    let r = run_in(
        &dir,
        &["modules", "check"],
        &[("PROBE_STEPS", "undeclared")],
        "",
    );
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    assert!(r.err.contains("declares_sql() is false"), "{}", r.err);
    // Clean steps are accepted where no database is opened.
    let r = run_in(&dir, &["modules", "check"], &[("PROBE_STEPS", "ok")], "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let _ = std::fs::remove_dir_all(dir);
}

const SECRET: &str = "abababababababababababababababababababababababababababababababab";

/// The whole road of a module's tables through a real binary and a real PostgreSQL database:
/// provision, a server that waits for the steps, the plan, the run with the gates, the status.
#[test]
fn module_steps_run_through_migrate_and_the_server_waits_for_them() {
    if std::env::var("OBOP_MODULE_DATABASE_URL").is_ok() {
        eprintln!("skipped: OBOP_MODULE_DATABASE_URL is set in this environment");
        return;
    }
    let Some(mut db) = obop_storage::testing::TestDb::new() else {
        return;
    };
    let login_url = db
        .role(
            "modsql",
            "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
        )
        .unwrap();
    let login = db.role_name("modsql");
    let group = obop_storage::modsql::group_role_of(&login, "probe").unwrap();
    let dir = scratch("steps-run");
    let owner = db.url().to_string();
    let env = [
        ("PROBE_STEPS", "ok"),
        ("OBOP_DB_MODULE_ROLE", login.as_str()),
        ("OBOP_MODULE_DATABASE_URL", login_url.as_str()),
        ("OBOP_SECRET_KEY", SECRET),
    ];
    let r = run_in(
        &dir,
        &["modules", "sql", "provision", "--db", &owner],
        &env,
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    // A server (here: any command that opens the app) does not run the steps, with the
    // --auto-migrate that a hosted instance uses too.
    for extra in [&[][..], &["--auto-migrate"][..]] {
        let mut args = vec!["modules", "list", "--db", owner.as_str()];
        args.extend_from_slice(extra);
        let r = run_in(&dir, &args, &env, "");
        assert_ne!(r.code, 0, "{}{}", r.out, r.err);
        assert!(
            r.err.contains("`obop serve` never runs them") && r.err.contains("obop migrate run"),
            "{}",
            r.err
        );
    }
    // The plan lists the steps with their cost, and run takes them with the gates relaxed (a
    // development database: no backup directory here).
    let r = run_in(
        &dir,
        &["migrate", "plan", "--db", &owner, "--dry-run"],
        &env,
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out
            .contains("module probe sql step 0001: create the note table")
            && r.out.contains("note (0 rows)")
            && r.out
                .contains("module probe sql step 0002: add a pinned flag"),
        "{}",
        r.out
    );
    let r = run_in(
        &dir,
        &["migrate", "run", "--db", &owner, "--gates", "relaxed"],
        &env,
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out
            .contains("ran module probe sql step 0001: create the note table")
            && r.out
                .contains("ran module probe sql step 0002: add a pinned flag"),
        "{}",
        r.out
    );
    let mut admin = db.connect();
    let n: i64 = admin
        .query_one("SELECT count(*) FROM mod_probe.note WHERE NOT pinned", &[])
        .unwrap()
        .get(0);
    assert_eq!(n, 1, "the tables are there and the second step ran");
    // The group role of the module can use them (the grants ran with the step).
    admin
        .batch_execute(&format!("SET ROLE \"{group}\""))
        .unwrap();
    admin
        .batch_execute("INSERT INTO mod_probe.note (title) VALUES ('second')")
        .unwrap();
    admin.batch_execute("RESET ROLE").unwrap();
    // Status and verify say so, the app opens, and a second run has nothing to do.
    let r = run_in(&dir, &["migrate", "status", "--db", &owner], &env, "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("module probe: sql step 2 of 2; up to date")
            && r.out.contains("sql/probe/0002 applied"),
        "{}",
        r.out
    );
    let r = run_in(&dir, &["migrate", "verify", "--db", &owner], &env, "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let r = run_in(&dir, &["modules", "list", "--db", &owner], &env, "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let r = run_in(
        &dir,
        &["migrate", "run", "--db", &owner, "--gates", "relaxed"],
        &env,
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        !r.out.contains("sql step"),
        "nothing left to run: {}",
        r.out
    );
    // A build without the steps leaves the module's version ahead of it: not served.
    let r = run_in(
        &dir,
        &["modules", "list", "--db", &owner],
        &[
            ("OBOP_DB_MODULE_ROLE", login.as_str()),
            ("OBOP_MODULE_DATABASE_URL", login_url.as_str()),
            ("PROBE_SQL", "1"),
            ("OBOP_SECRET_KEY", SECRET),
        ],
        "",
    );
    assert_eq!(
        r.code, 0,
        "a build that lists no steps ignores the module's version record"
    );
    drop(admin);
    drop(db);
    if let Ok(mut c) = postgres::Client::connect(
        &std::env::var("OBOP_TEST_POSTGRES_URL").unwrap(),
        postgres::NoTls,
    ) {
        let _ = c.batch_execute(&format!("DROP ROLE IF EXISTS \"{group}\""));
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// `storage prune-indexes`, which can drop indexes with `--yes`, is given the build. The stock
/// binary is the control: on the same database it sees the customer's unique index as an orphan.
#[test]
fn the_operator_commands_that_open_an_app_see_the_build() {
    let dir = scratch("operator");
    let db = "sqlite://operator.db";
    let stock = PathBuf::from(env!("CARGO_BIN_EXE_obop"));

    // `storage prune-indexes` (a dry run): the customer's build owns its model's unique index.
    let r = run_in(&dir, &["storage", "prune-indexes", "--db", db], &[], "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("no orphaned unique index"), "{}", r.out);
    let r = run_bin(
        &stock,
        &dir,
        &["storage", "prune-indexes", "--db", db],
        &[],
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out
            .lines()
            .any(|l| l.starts_with("would drop obop_uq_") && l.contains("probe_note")),
        "the stock build should see the customer's index as an orphan: {}{}",
        r.out,
        r.err
    );

    // `update check` runs in the customer's binary with the feed off (no network). Its output is
    // the same for a stock build today, so this pins only that the command runs; the build that
    // `update` opens its app with is checked by `update_opens_the_app_of_the_build` in
    // `update_cmd.rs`.
    let r = run_in(
        &dir,
        &["update", "check", "--db", db],
        &[("OBOP_UPDATE_FEED", "off")],
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("feed: off"), "{}", r.out);
    let _ = std::fs::remove_dir_all(dir);
}

/// `--dev-auth` widens `dev-admin` only by groups in the namespace of a customer's own module. A
/// customer module that uses `platform.admin` (allowed: the group exists) does not turn the
/// development principals into administrators, which the stock build never does.
#[test]
fn dev_auth_does_not_grant_a_group_of_another_namespace() {
    let dir = scratch("devgroup");
    let db = "sqlite://devgroup.db";
    let env = [("PROBE_GROUP", "platform.admin")];
    let r = run_in(
        &dir,
        &["call", "module", "list", "--dev-auth", "--db", db],
        &env,
        "",
    );
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.err.contains("Forbidden"), "{}{}", r.out, r.err);
    let r = run_in(
        &dir,
        &["call", "probe_note", "list", "--dev-auth", "--db", db],
        &env,
        "",
    );
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.err.contains("Forbidden"), "{}{}", r.out, r.err);
    // The module's own groups are what is granted, as before.
    let r = run_in(
        &dir,
        &["call", "probe_note", "list", "--dev-auth", "--db", db],
        &[],
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let _ = std::fs::remove_dir_all(dir);
}

// ---- optional modules (D98 C3) ---------------------------------------------------------------

/// The stock build and `probe` as an optional module; `list` is what `OBOP_OPTIONAL_MODULES`
/// would hold (the tests of this crate do not set the process environment).
fn optional(list: &str) -> Build {
    Build::stock()
        .optional(Probe::new())
        .with_optional_modules(list)
}

/// A second optional module that needs `probe`.
fn second() -> Probe {
    Probe {
        id: "second",
        noun: "second_note",
        reader: "second.reader",
        writer: "second.writer",
        meta: ModuleMeta::customer(
            "Example Customer AB",
            "LicenseRef-Example-Customer",
            "A second probe module that needs the first",
        )
        .with_version("0.1.0")
        .with_dependency("probe", "^0.3"),
        ..Probe::new()
    }
}

fn plain(id: &'static str, noun: &'static str) -> Probe {
    Probe {
        id,
        noun,
        reader: "plain.reader",
        writer: "plain.writer",
        ..Probe::new()
    }
}

fn create_note(app: &App, code: &str) -> Result<Value, String> {
    call(
        app,
        "probe_note.create",
        Value::map([("title", Value::text("kept")), ("code", Value::text(code))]),
    )
}

fn list_notes(app: &App) -> Result<Value, String> {
    call(app, "probe_note.list", Value::map([]))
}

#[test]
fn an_optional_module_is_off_unless_the_instance_names_it() {
    assert_eq!(ids(&make(&optional("")).unwrap()), STOCK_IDS);
    for list in [
        "probe",
        " probe ",
        "probe,",
        ",probe",
        "probe,probe",
        "probe , ",
    ] {
        let app = make(&optional(list)).unwrap();
        assert_eq!(ids(&app).len(), STOCK_IDS.len() + 1, "{list:?}");
        assert_eq!(
            ids(&app).last().map(String::as_str),
            Some("probe"),
            "{list:?}"
        );
        // Switched on, it is a customer module like any other.
        let m = app.modules.last().unwrap();
        assert_eq!(m.meta.origin, Origin::Customer);
        assert!(app.all_groups().contains(&"probe.reader".to_string()));
    }
    // A module added with `module` is on whatever the list says, and the order is the build's.
    let build = Build::stock()
        .module(plain("first_on", "first_on_note"))
        .optional(Probe::new())
        .module(plain("last_on", "last_on_note"))
        .with_optional_modules("probe");
    let got = ids(&make(&build).unwrap());
    assert_eq!(got[STOCK_IDS.len()..], ["first_on", "probe", "last_on"]);
    let got = ids(&make(&build.clone().with_optional_modules("")).unwrap());
    assert_eq!(got[STOCK_IDS.len()..], ["first_on", "last_on"]);
}

#[test]
fn an_optional_module_that_declares_sql_gets_no_pool_while_it_is_off() {
    // The test store is memory, which module SQL refuses by name. A module that is on and
    // declares SQL is refused at once; the same module while it is off gets no pool and no
    // role check (D98 C3 with D99 S1), so the app starts.
    let owns_sql = |list: &str| {
        Build::stock()
            .optional(Probe {
                sql: true,
                ..Probe::new()
            })
            .with_optional_modules(list)
    };
    assert_eq!(ids(&make(&owns_sql("")).unwrap()), STOCK_IDS);
    let why = refused(&owns_sql("probe"));
    assert!(
        why.contains("module probe: declares SQL of its own") && why.contains("needs PostgreSQL"),
        "{why}"
    );
    // A list that is wrong is refused for what it is, not for the SQL of a module it names.
    let why = refused(&owns_sql("probee"));
    assert!(why.contains("names \"probee\""), "{why}");
}

#[test]
fn the_provision_command_covers_an_optional_module_that_is_off() {
    // The operator can make the roles before switching the module on.
    let dir = scratch("provision-optional");
    let env = [
        ("PROBE_SQL", "1"),
        ("PROBE_OPTIONAL", "1"),
        ("OBOP_DB_MODULE_ROLE", "modsql_login"),
    ];
    let r = run_in(
        &dir,
        &["modules", "sql", "provision", "--dry-run"],
        &env,
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("CREATE SCHEMA IF NOT EXISTS \"mod_probe\";"),
        "{}",
        r.out
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Z42: a new version of obop can bring a module that has the id or a model name of a customer's
/// own (0.2.4 brought `ai` and `files`). The build is refused, on or off, before anything else is
/// asked of the module, and the reason says what to do and where it is written down.
#[test]
fn a_name_that_a_new_version_took_is_refused_with_the_way_out() {
    let told = |why: &str, what: &str| {
        for part in [
            what,
            "this version of obop",
            "stay on the version of obop you came from until your module has a name of its own",
            "docs/CUSTOMER-BUILDS.md, \"When obop takes a name of yours\"",
        ] {
            assert!(why.contains(part), "{part:?} is missing: {why}");
        }
    };
    for id in ["ai", "files"] {
        let probe = || Probe { id, ..Probe::new() };
        let what =
            format!("module {id}: another module already has this id: it is a built-in module");
        told(&refused(&Build::stock().module(probe())), &what);
        let off = Build::stock().optional(probe()).with_optional_modules("");
        told(&refused(&off), &what);
    }
    for noun in ["ai", "ai_session", "ai_message"] {
        let probe = Probe {
            noun,
            ..Probe::new()
        };
        told(
            &refused(&Build::stock().module(probe)),
            &format!("module probe: the model {noun} is already taken"),
        );
    }
    // A module with SQL of its own is told about its name, not about the database it would need.
    let why = refused(&Build::stock().module(Probe {
        id: "ai",
        sql: true,
        ..Probe::new()
    }));
    told(&why, "module ai: another module already has this id");
    assert!(!why.contains("PostgreSQL"), "{why}");
    // The names of obop's own modules that this check knows are those that register.
    let stock = make(&Build::stock()).unwrap();
    for m in &stock.modules {
        let id: &'static str = Box::leak(m.id.clone().into_boxed_str());
        let why = refused(&Build::stock().module(Probe { id, ..Probe::new() }));
        assert!(why.contains("already has this id"), "{id}: {why}");
    }
}

/// The same through the program: every command ends with the reason and status 2 before it opens
/// the database. A start would otherwise migrate it first and then be refused, and the version
/// before, where the reason sends the operator, may not open it any more; `migrate` and `provision`
/// make no app, so they went ahead.
#[test]
fn a_module_with_a_name_of_obops_own_is_refused_by_every_command_before_anything_runs() {
    let dir = scratch("taken-name");
    let db = format!("sqlite://{}/i.db", dir.display());
    let env = [
        ("PROBE_ID", "ai"),
        ("PROBE_STEPS", "ok"),
        ("OBOP_DB_MODULE_ROLE", "obop_modules"),
    ];
    for args in [
        &["serve", "--addr", "127.0.0.1:0", "--db", &db][..],
        &["admin", "users", "--db", &db],
        &["migrate", "status", "--db", &db],
        &["migrate", "plan", "--db", &db],
        &["migrate", "run", "--db", &db],
        &["modules", "check"],
        &["modules", "sql", "provision", "--dry-run", "--db", &db],
        &["modules", "sql", "provision", "--db", &db],
    ] {
        let r = run_in(&dir, args, &env, "");
        let said = format!("{}{}", r.out, r.err);
        assert_eq!(r.code, 2, "{args:?}: {said}");
        assert!(
            said.contains("module ai: another module already has this id")
                && said.contains("\"When obop takes a name of yours\""),
            "{args:?}: {said}"
        );
        assert!(!said.contains("CREATE "), "{args:?}: {said}");
        assert!(!dir.join("i.db").exists(), "{args:?} opened the database");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_optional_module_that_is_off_still_gets_the_checks_that_need_no_other_module() {
    // A clash is found whether or not the module is switched on, so that switching it on later
    // holds no surprise.
    let clash = |p: Probe| Build::stock().optional(p).with_optional_modules("");
    let why = refused(&clash(Probe {
        id: "crm",
        ..Probe::new()
    }));
    assert!(
        why.contains("module crm: another module already has this id"),
        "{why}"
    );
    let why = refused(&clash(Probe {
        noun: "party",
        ..Probe::new()
    }));
    assert!(why.contains("the model party is already taken"), "{why}");
    let why = refused(&clash(Probe {
        meta: ModuleMeta::customer("SpaceCorps", "LicenseRef-X", "A probe"),
        ..Probe::new()
    }));
    assert!(why.contains("module probe:"), "{why}");
    let why = refused(&clash(Probe {
        api: NATIVE_API_VERSION + 1,
        ..Probe::new()
    }));
    assert!(why.contains("native API"), "{why}");
    // Two optional modules of one build that take the same id or model name.
    let other = || Probe {
        id: "other",
        reader: "other.reader",
        writer: "other.writer",
        ..Probe::new()
    };
    let both = |a: Probe, b: Probe| {
        Build::stock()
            .optional(a)
            .optional(b)
            .with_optional_modules("")
    };
    let why = refused(&both(Probe::new(), Probe::new()));
    assert!(why.contains("another module already has this id"), "{why}");
    let why = refused(&both(Probe::new(), other()));
    assert!(
        why.contains("the model probe_note is already taken"),
        "{why}"
    );
    // A module that is on cannot take the model name of one that is off either.
    let why = refused(
        &Build::stock()
            .optional(Probe::new())
            .module(other())
            .with_optional_modules(""),
    );
    assert!(
        why.contains("the model probe_note is already taken"),
        "{why}"
    );
}

#[tokio::test]
async fn an_unlisted_module_is_absent_from_the_app_and_from_api_meta() {
    let app = make(&optional("")).unwrap();
    assert_eq!(ids(&app), STOCK_IDS);
    assert!(!app.all_groups().iter().any(|g| g.starts_with("probe")));
    assert!(app.dispatcher.model_owner("probe_note").is_none());
    assert!(!app.dispatcher.module_ids().iter().any(|m| m == "probe"));
    assert!(
        call(
            &app,
            "probe_note.shout",
            Value::map([("text", Value::text("x"))])
        )
        .is_err()
    );
    assert!(list_notes(&app).is_err());
    let admin = Principal::user("root", &[ADMIN_GROUP]);
    assert!(
        !app.dispatcher
            .catalog(Surface::Rest, &admin)
            .iter()
            .any(|c| c.id.starts_with("probe_note")),
        "the command catalogue names an unlisted module"
    );
    let meta = api_meta(&app).await;
    assert!(
        !meta.to_string().contains("probe"),
        "/api/meta names an unlisted module"
    );
    // The demo data of an unlisted module is not seeded either.
    app.seed_demo();
    assert_eq!(app.store.count("probe_note"), 0);
    // Listed, the same build shows it.
    let on = make(&optional("probe")).unwrap();
    let meta = api_meta(&on).await;
    assert!(
        meta["modules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == "probe")
    );
    assert!(
        on.dispatcher
            .catalog(Surface::Rest, &admin)
            .iter()
            .any(|c| c.id == "probe_note.shout")
    );
    on.seed_demo();
    assert_eq!(on.store.count("probe_note"), 1);
}

#[test]
fn switching_a_module_on_needs_a_restart() {
    // An app never changes what it holds: the list is read when it is made. The apps below share
    // one store, as two starts of one instance do.
    let store = Store::new();
    let before = App::with_build(store.clone(), &optional("")).unwrap();
    let after = App::with_build(store.clone(), &optional("probe")).unwrap();
    assert_eq!(ids(&before), STOCK_IDS);
    assert_eq!(ids(&after).len(), STOCK_IDS.len() + 1);
    assert_eq!(ids(&before), STOCK_IDS, "an app made earlier is unchanged");
    // No command of the app switches a module: the list has no other way in.
    let admin = Principal::user("root", &[ADMIN_GROUP]);
    for app in [&before, &after] {
        let commands = app.dispatcher.catalog(Surface::Rest, &admin);
        assert!(
            !commands
                .iter()
                .any(|c| c.id.to_lowercase().contains("optional")),
            "a command switches modules"
        );
    }
}

#[test]
fn switching_a_module_off_keeps_its_data_and_on_again_finds_it() {
    let store = Store::new();
    let on = App::with_build(store.clone(), &optional("probe")).unwrap();
    create_note(&on, "K1").unwrap();
    drop(on);

    let off = App::with_build(store.clone(), &optional("")).unwrap();
    assert_eq!(
        store.count("probe_note"),
        1,
        "the record is still in the store"
    );
    assert!(list_notes(&off).is_err());
    drop(off);

    let on = App::with_build(store.clone(), &optional("probe")).unwrap();
    let list = list_notes(&on).unwrap();
    assert!(format!("{list:?}").contains("kept"), "{list:?}");
    // The unique rule of the model still holds over the record that was kept.
    assert!(create_note(&on, "K1").is_err());
    assert!(create_note(&on, "K2").is_ok());
}

#[test]
fn the_unique_indexes_of_a_module_that_is_off_are_not_orphans() {
    let path = obop_storage::testing::TempPath::new("obop-optional-index");
    let url = path.url();
    let index = |b: &dyn obop_storage::Backend| {
        b.unique_indexes()
            .unwrap()
            .into_iter()
            .filter(|n| n.contains("probe_note"))
            .count()
    };
    let on = App::with_build(Store::open(&url).unwrap(), &optional("probe")).unwrap();
    create_note(&on, "K1").unwrap();
    let backend = on.store.backend();
    assert_eq!(index(&*backend), 1, "the model owns one unique index");
    assert!(
        on.dispatcher
            .orphaned_unique_indexes(&*backend)
            .unwrap()
            .is_empty()
    );
    drop(backend);
    drop(on);

    // Off: the index is there and is not offered for dropping. The same store under the stock
    // build, which does not know the module at all, offers it (the control).
    let off = App::with_build(Store::open(&url).unwrap(), &optional("")).unwrap();
    let backend = off.store.backend();
    assert_eq!(index(&*backend), 1);
    assert!(
        off.dispatcher
            .orphaned_unique_indexes(&*backend)
            .unwrap()
            .is_empty()
    );
    drop(backend);
    drop(off);
    let stock = App::with_build(Store::open(&url).unwrap(), &Build::stock()).unwrap();
    let orphans = stock
        .dispatcher
        .orphaned_unique_indexes(&*stock.store.backend())
        .unwrap();
    assert_eq!(orphans.len(), 1, "{orphans:?}");
}

/// The D78 indexes of a module that is off stay: `obop storage index prune --yes` does not drop
/// them and `obop storage indexes` does not call them orphans. The stock build, which does not
/// know the module at all, is the control. PostgreSQL only: nothing else builds these indexes.
#[test]
fn the_declared_indexes_of_a_module_that_is_off_are_not_orphans() {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        return;
    };
    let dir = scratch("optional-ix");
    let owner = db.url().to_string();
    let run = |list: &str, args: &[&str]| {
        let env = [
            ("PROBE_OPTIONAL", "1"),
            ("PROBE_INDEX", "1"),
            ("OBOP_SECRET_KEY", SECRET),
            ("OBOP_OPTIONAL_MODULES", list),
        ];
        let mut a = args.to_vec();
        a.extend(["--db", owner.as_str()]);
        let r = run_in(&dir, &a, &env, "");
        assert_eq!(r.code, 0, "{list:?} {args:?}: {}{}", r.out, r.err);
        r.out
    };
    run("probe", &["modules", "list"]);
    let built = run("probe", &["storage", "index", "build"]);
    assert!(built.contains("built obop_ix_probe_note_"), "{built}");
    let count = || -> i64 {
        db.connect()
            .query_one(
                "SELECT count(*) FROM pg_indexes WHERE starts_with(indexname, 'obop_ix_probe_note_')",
                &[],
            )
            .unwrap()
            .get(0)
    };
    assert_eq!(count(), 1);

    let report = run("", &["storage", "indexes", "--json"]);
    let report: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(report["orphan"], serde_json::json!([]), "{report}");
    let pruned = run("", &["storage", "index", "prune", "--yes"]);
    assert!(pruned.contains("no orphaned index"), "{pruned}");
    assert_eq!(count(), 1, "the index of the module that is off is kept");

    let stock = PathBuf::from(env!("CARGO_BIN_EXE_obop"));
    let r = run_bin(
        &stock,
        &dir,
        &["storage", "index", "prune", "--db", &owner],
        &[("OBOP_SECRET_KEY", SECRET)],
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("would drop obop_ix_probe_note_"),
        "{}",
        r.out
    );
    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}

/// A module that is off has no migration step (D98 C3, with D99 S2): `obop migrate` does not list
/// it and no start waits for it. Its steps are still read by the lint. Runs without PostgreSQL:
/// nothing here runs a step.
#[test]
fn an_optional_module_that_is_off_has_no_migration_step() {
    let dir = scratch("optional-no-step");
    let db = "sqlite://nostep.db";
    let run = |list: &str, steps: &str, args: &[&str]| {
        run_in(
            &dir,
            args,
            &[
                ("PROBE_OPTIONAL", "1"),
                ("PROBE_STEPS", steps),
                ("OBOP_OPTIONAL_MODULES", list),
            ],
            "",
        )
    };
    let r = run("", "ok", &["modules", "list", "--db", db]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let r = run("", "ok", &["migrate", "status", "--db", db]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(!r.out.contains("module probe"), "{}", r.out);
    let r = run("probe", "ok", &["migrate", "status", "--db", db]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out
            .contains("module probe: sql step 0 of 2; 2 step(s) pending"),
        "{}",
        r.out
    );
    // A step the lint refuses ends the start whether or not its module is on.
    let r = run("", "grant", &["modules", "check"]);
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    assert!(r.err.contains("line 1 [grant]"), "{}", r.err);
    // A list that names something else ends every `obop migrate` command that reads steps, as it
    // ends a start, so a typo never leaves a module's steps out without a word.
    for args in [
        &["migrate", "status"][..],
        &["migrate", "verify"],
        &["migrate", "plan"],
        &["migrate", "run"],
        &["migrate", "rehearse", "--from", "none.backup"],
    ] {
        let mut a = args.to_vec();
        a.extend(["--db", db]);
        let r = run("probe,nosuch", "ok", &a);
        assert_eq!(r.code, 2, "{args:?}: {}{}", r.out, r.err);
        assert!(
            r.err
                .contains("error: OBOP_OPTIONAL_MODULES names \"nosuch\""),
            "{args:?}: {}",
            r.err
        );
    }
    // The stock build has no optional module and its `migrate` does not read the list.
    let stock = PathBuf::from(env!("CARGO_BIN_EXE_obop"));
    let r = run_bin(
        &stock,
        &dir,
        &["migrate", "status", "--db", db],
        &[("OBOP_OPTIONAL_MODULES", "probe")],
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let _ = std::fs::remove_dir_all(dir);
}

/// The migration half of the restart test (D98 C3; D99, S2), through the real binary and a real
/// PostgreSQL database. Switched on, the module's pending steps hold the start back until `obop
/// migrate run`; switched off again, what they made stays and nothing asks for it.
#[test]
fn switching_a_module_on_needs_a_restart_and_a_migration() {
    if std::env::var("OBOP_MODULE_DATABASE_URL").is_ok() {
        eprintln!("skipped: OBOP_MODULE_DATABASE_URL is set in this environment");
        return;
    }
    let Some(mut db) = obop_storage::testing::TestDb::new() else {
        return;
    };
    let login_url = db
        .role(
            "modsql",
            "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
        )
        .unwrap();
    let login = db.role_name("modsql");
    let group = obop_storage::modsql::group_role_of(&login, "probe").unwrap();
    let dir = scratch("optional-steps");
    let owner = db.url().to_string();
    let run = |list: &str, args: &[&str]| {
        let env = [
            ("PROBE_OPTIONAL", "1"),
            ("PROBE_STEPS", "ok"),
            ("OBOP_DB_MODULE_ROLE", login.as_str()),
            ("OBOP_MODULE_DATABASE_URL", login_url.as_str()),
            ("OBOP_SECRET_KEY", SECRET),
            ("OBOP_OPTIONAL_MODULES", list),
        ];
        let mut a = args.to_vec();
        a.extend(["--db", owner.as_str()]);
        run_in(&dir, &a, &env, "")
    };
    let ok = |list: &str, args: &[&str]| {
        let r = run(list, args);
        assert_eq!(r.code, 0, "{list:?} {args:?}: {}{}", r.out, r.err);
        r.out
    };
    const RUN: &[&str] = &["migrate", "run", "--gates", "relaxed"];
    let mut admin = db.connect();

    // The roles can be made while the module is off, and then nothing of its schema changes.
    ok("", &["modules", "sql", "provision"]);
    ok("", &["modules", "list"]);
    ok("", &["modules", "list", "--auto-migrate"]);
    assert!(!ok("", &["migrate", "status"]).contains("module probe"));
    assert!(!ok("", RUN).contains("sql step"));
    let made: bool = admin
        .query_one("SELECT to_regclass('mod_probe.note') IS NOT NULL", &[])
        .unwrap()
        .get(0);
    assert!(!made, "a module that is off had a step run");
    // Nothing of the module is in the database yet, so a backup has no module tables to hold.
    let first = ok(
        "",
        &["backup", "--out", dir.join("first").to_str().unwrap()],
    );
    assert!(!first.contains("module tables"), "{first}");

    // Switched on: a restart alone is not enough.
    let r = run("probe", &["modules", "list"]);
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.err.contains("`obop serve` never runs them") && r.err.contains("obop migrate run"),
        "{}",
        r.err
    );
    assert!(
        ok("probe", &["migrate", "status"])
            .contains("module probe: sql step 0 of 2; 2 step(s) pending")
    );
    let ran = ok("probe", RUN);
    assert!(
        ran.contains("ran module probe sql step 0001: create the note table")
            && ran.contains("ran module probe sql step 0002: add a pinned flag"),
        "{ran}"
    );
    ok("probe", &["modules", "list"]);
    admin
        .batch_execute("INSERT INTO mod_probe.note (title) VALUES ('kept')")
        .unwrap();

    // Off again: the start waits for nothing, nothing is wrong with the ledger and the rows stay.
    ok("", &["modules", "list"]);
    ok("", &["migrate", "verify"]);
    assert!(!ok("", &["migrate", "status"]).contains("module probe:"));
    assert!(!ok("", RUN).contains("sql step"));

    // A backup taken while the module is off holds its rows (D98 C3 with D99 S3a): they stay in the
    // database, and a backup that left them out would look complete. It restores into a build
    // where the module is off too.
    let held: i64 = admin
        .query_one("SELECT count(*) FROM mod_probe.note", &[])
        .unwrap()
        .get(0);
    assert!(held > 0);
    let backups = dir.join("backups");
    let made = ok("", &["backup", "--out", backups.to_str().unwrap()]);
    assert!(
        made.contains(&format!("module tables: 1 table(s), {held} rows"))
            && made.contains("probe:2"),
        "{made}"
    );
    let file = std::fs::read_dir(&backups)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().is_some_and(|x| x == "obbk"))
        .expect("the backup file");
    let target = obop_storage::testing::TestDb::new().unwrap();
    let target_url = target.url().to_string();
    let target_env = [
        ("PROBE_OPTIONAL", "1"),
        ("PROBE_STEPS", "ok"),
        ("OBOP_DB_MODULE_ROLE", login.as_str()),
        ("OBOP_SECRET_KEY", SECRET),
        ("OBOP_OPTIONAL_MODULES", ""),
    ];
    let on_target = |args: &[&str]| {
        let mut a = args.to_vec();
        a.extend(["--db", target_url.as_str()]);
        let r = run_in(&dir, &a, &target_env, "");
        assert_eq!(r.code, 0, "{args:?}: {}{}", r.out, r.err);
        r.out
    };
    on_target(&["modules", "sql", "provision"]);
    let restored = on_target(&["restore", "--from", file.to_str().unwrap()]);
    assert!(restored.contains("probe"), "{restored}");
    let back: i64 = target
        .connect()
        .query_one("SELECT count(*) FROM mod_probe.note", &[])
        .unwrap()
        .get(0);
    assert_eq!(back, held, "the rows came back");
    drop(target);

    // On again: its steps have run, so the restart is enough.
    ok("probe", &["modules", "list"]);
    assert!(!ok("probe", RUN).contains("sql step"));
    let rows: i64 = admin
        .query_one("SELECT count(*) FROM mod_probe.note", &[])
        .unwrap()
        .get(0);
    assert_eq!(rows, 2);

    drop(admin);
    drop(db);
    if let Ok(mut c) = postgres::Client::connect(
        &std::env::var("OBOP_TEST_POSTGRES_URL").unwrap(),
        postgres::NoTls,
    ) {
        let _ = c.batch_execute(&format!("DROP ROLE IF EXISTS \"{group}\""));
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_name_that_is_not_an_optional_module_is_refused_at_start() {
    let why = refused(&optional("nosuch"));
    assert_eq!(
        why,
        "the list of optional modules of this build names \"nosuch\": no module of this build has that id; \
         the optional modules of this build are probe"
    );
    // One bad name among good ones refuses the lot: nothing starts half switched.
    assert!(refused(&optional("probe,nosuch")).contains("\"nosuch\""));
    // A module that is always on, built in or added with `module`, is not optional.
    let why = refused(&optional("crm"));
    assert!(
        why.contains("\"crm\": that module is not optional and is always on"),
        "{why}"
    );
    let why = refused(
        &Build::stock()
            .module(plain("always", "always_note"))
            .optional(Probe::new())
            .with_optional_modules("always"),
    );
    assert!(why.contains("not optional and is always on"), "{why}");
    // Ids are exact: no case folding, no prefix.
    assert!(refused(&optional("Probe")).contains("\"Probe\""));
    assert!(refused(&optional("prob")).contains("\"prob\""));
    // A stock build has no optional module at all.
    let why = refused(&Build::stock().with_optional_modules("probe"));
    assert!(why.contains("this build has no optional module"), "{why}");
    // The name in the line is one line of plain text, whatever the list holds.
    let why = refused(&optional(&format!("a\nb\u{7}{}", "x".repeat(200))));
    assert!(!why.contains('\n') && !why.contains('\u{7}'), "{why:?}");
    assert!(why.len() < 400, "{} bytes", why.len());
}

#[test]
fn a_dependency_on_an_unlisted_module_is_refused_at_start() {
    let build = |list: &str| {
        Build::stock()
            .optional(Probe::new())
            .optional(second())
            .with_optional_modules(list)
    };
    // Both off, both on, and the one that needs nothing on alone are all fine.
    let stock = STOCK_IDS.len();
    for (list, count) in [
        ("", stock),
        ("probe,second", stock + 2),
        ("probe", stock + 1),
    ] {
        assert_eq!(ids(&make(&build(list)).unwrap()).len(), count, "{list:?}");
    }
    // The one that needs `probe` without it is refused, and the line says what to do.
    let why = refused(&build("second"));
    assert!(
        why.contains("module second: needs the module probe, which is optional and switched off")
            && why.contains("OBOP_OPTIONAL_MODULES"),
        "{why}"
    );
    // So is a module that is always on and needs an optional one that is off.
    let why = refused(
        &Build::stock()
            .optional(Probe::new())
            .module(second())
            .with_optional_modules(""),
    );
    assert!(
        why.contains("needs the module probe, which is optional and switched off"),
        "{why}"
    );
    // A group in the namespace of a module that is off is not an invention to get past.
    let why = refused(
        &Build::stock()
            .optional(Probe::new())
            .module(Probe {
                id: "other",
                noun: "other_note",
                reader: "probe.reader",
                writer: "probe.reader",
                ..Probe::new()
            })
            .with_optional_modules(""),
    );
    assert!(
        why.contains("the optional module probe, which is switched off"),
        "{why}"
    );
}

/// A package, optionally one that needs the module `probe`. The dependency is `*` because the
/// installer matches a requirement on a built-in module, a native one too, against the core
/// version (a limit of D98 C2 that C3 does not change).
fn package(id: &str, model: &str, needs_probe: bool) -> String {
    format!(
        r#"[module]
id = "{id}"
version = "0.1.0"
name = "A package"
description = "A package of the optional module tests"
author = "Example"
summary = "A package of the optional module tests"
license = "MIT"
requires_core = "^0.2.2"
{deps}
[[model]]
name = "{model}"
description = "A model of the package"
read_group = "{id}.user"
write_group = "{id}.user"

  [[model.field]]
  name = "title"
  description = "A title"
  class = "none"
"#,
        deps = if needs_probe {
            "\n[module.dependencies]\nprobe = \"*\"\n"
        } else {
            ""
        }
    )
}

#[test]
fn a_package_cannot_take_the_id_or_a_model_of_a_module_that_is_off() {
    let off = make(&optional("")).unwrap();
    let install = |app: &App, id: &str, model: &str, needs: bool| {
        app.installer
            .install(&package(id, model, needs), "test", "tester")
    };
    let id = install(&off, "probe", "pkg_extra", false).unwrap_err();
    assert!(id.contains("probe"), "{id}");
    let model = install(&off, "pkg_one", "probe_note", false).unwrap_err();
    assert!(model.contains("probe_note"), "{model}");
    // A package that takes neither installs (so the refusals above are the reservation), and a
    // package that needs the module cannot, while it is off.
    install(&off, "pkg_two", "pkg_two_note", false).unwrap();
    let needs = install(&off, "pkg_three", "pkg_three_note", true).unwrap_err();
    assert!(needs.contains("probe"), "{needs}");
    // The module that is on is a module like any other: a package may need it.
    let on = make(&optional("probe")).unwrap();
    install(&on, "pkg_three", "pkg_three_note", true).unwrap();
}

/// Two processes of one instance, one with the module on and one with it off (a rolling restart,
/// a changed list): a package that needs the module is installed through the first. The second
/// does not load it when it syncs, and loads it once the module is on there too.
#[test]
fn a_package_that_needs_a_module_that_is_off_is_not_loaded_by_a_sync_either() {
    let store = Store::new();
    let on = App::with_build(store.clone(), &optional("probe")).unwrap();
    let off = App::with_build(store.clone(), &optional("")).unwrap();
    on.installer
        .install(
            &package("pkg_three", "pkg_three_note", true),
            "test",
            "tester",
        )
        .unwrap();
    assert_eq!(
        on.dispatcher.model_owner("pkg_three_note").as_deref(),
        Some("pkg_three")
    );
    off.installer.sync_modules();
    assert!(
        off.dispatcher.model_owner("pkg_three_note").is_none(),
        "the process with the module off registered the package"
    );
    assert!(!off.dispatcher.module_ids().iter().any(|i| i == "pkg_three"));
    // Its record is still there, so a process that has the module on loads it.
    let again = App::with_build(store, &optional("probe")).unwrap();
    assert_eq!(
        again.dispatcher.model_owner("pkg_three_note").as_deref(),
        Some("pkg_three")
    );
}

/// A package that needs a package that is not loaded (because it needs a module that is off) is
/// not loaded either, and loads again with the module.
#[test]
fn a_package_that_needs_a_package_that_is_not_loaded_is_not_loaded_either() {
    let dir = scratch("optional-package-chain");
    let db = "sqlite://chain.db";
    let on = env_with("probe");
    let off = env_with("");
    let needs = package("pkg_needs", "pkg_needs_note", true);
    let dep = package("pkg_dep", "pkg_dep_note", false).replace(
        "[[model]]",
        "[module.dependencies]
pkg_needs = \"*\"

[[model]]",
    );
    std::fs::write(dir.join("needs.toml"), needs).unwrap();
    std::fs::write(dir.join("dep.toml"), dep).unwrap();
    for f in ["needs.toml", "dep.toml"] {
        let r = run_in(&dir, &["modules", "install", f, "--db", db], &on, "");
        assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    }
    let r = run_in(&dir, &["modules", "list", "--db", db], &off, "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.err.contains("could not load installed module pkg_needs"),
        "{}",
        r.err
    );
    assert!(
        r.err.contains("could not load installed module pkg_dep")
            && r.err.contains("pkg_needs")
            && r.err.contains("probe"),
        "{}",
        r.err
    );
    let r = run_in(&dir, &["modules", "list", "--db", db], &on, "");
    assert!(!r.err.contains("could not load"), "{}", r.err);
    let _ = std::fs::remove_dir_all(dir);
}

// ---- what is installed and not loaded (D98 C3, item 2; `module.not_loaded`) -----------------

/// The rows of `module.not_loaded`, asked as an administrator.
fn not_loaded(app: &App) -> Vec<serde_json::Value> {
    call(app, "module.not_loaded", Value::map([]))
        .unwrap()
        .to_json()["not_loaded"]
        .as_array()
        .unwrap()
        .clone()
}

/// Install `pkg_needs`, which needs `probe`, and `pkg_dep`, which needs `pkg_needs`.
fn install_chain(app: &App) {
    let dep = package("pkg_dep", "pkg_dep_note", false).replace(
        "[[model]]",
        "[module.dependencies]\npkg_needs = \"*\"\n\n[[model]]",
    );
    for text in [package("pkg_needs", "pkg_needs_note", true), dep] {
        app.installer.install(&text, "test", "tester").unwrap();
    }
}

#[test]
fn a_healthy_install_lists_no_package_as_not_loaded() {
    assert!(not_loaded(&make(&Build::stock()).unwrap()).is_empty());
    let on = make(&optional("probe")).unwrap();
    install_chain(&on);
    assert!(not_loaded(&on).is_empty());
    // A module that is off is not "missing" by itself: nothing installed needs it.
    assert!(not_loaded(&make(&optional("")).unwrap()).is_empty());
}

#[test]
fn the_list_names_each_package_that_is_not_loaded_and_the_module_that_is_off() {
    let store = Store::new();
    let on = App::with_build(store.clone(), &optional("probe")).unwrap();
    install_chain(&on);
    let off = App::with_build(store.clone(), &optional("")).unwrap();
    let rows = not_loaded(&off);
    let ids: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["pkg_dep", "pkg_needs"], "{rows:?}");
    for r in &rows {
        assert_eq!(r["name"], "A package", "{r}");
        assert_eq!(r["version"], "0.1.0", "{r}");
        let why = r["reason"].as_str().unwrap();
        assert!(
            why.contains("module probe") && why.contains("switched off"),
            "{why}"
        );
    }
    let chain = rows[0]["reason"].as_str().unwrap();
    assert!(chain.contains("the package pkg_needs"), "{chain}");
    // The same words as the start log has for the same packages.
    for r in &rows {
        let logged = off
            .load_failures
            .iter()
            .find(|(id, _)| r["id"] == id.as_str())
            .unwrap_or_else(|| panic!("{r} was not a failure of the start"));
        assert_eq!(r["reason"], logged.1.as_str());
    }
    // Switched on again, nothing is missing.
    let again = App::with_build(store, &optional("probe")).unwrap();
    assert!(not_loaded(&again).is_empty());
}

/// A rolling restart or a changed list: one process has the module on, another off. What the
/// second could not load when it synced is on its list, and leaves it when the package is removed.
#[test]
fn the_list_names_what_a_sync_with_another_process_did_not_load() {
    let store = Store::new();
    let on = App::with_build(store.clone(), &optional("probe")).unwrap();
    let off = App::with_build(store, &optional("")).unwrap();
    assert!(off.load_failures.is_empty());
    assert!(not_loaded(&off).is_empty());
    on.installer
        .install(
            &package("pkg_three", "pkg_three_note", true),
            "test",
            "tester",
        )
        .unwrap();
    // The command looks at the other process's change itself.
    let rows = not_loaded(&off);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["id"], "pkg_three");
    assert!(rows[0]["reason"].as_str().unwrap().contains("module probe"));
    assert!(
        not_loaded(&on).is_empty(),
        "each process answers for itself"
    );
    on.installer.uninstall("pkg_three").unwrap();
    assert!(not_loaded(&off).is_empty());
}

/// A package at a higher version, for an upgrade through `install`.
fn at_version(text: String, version: &str) -> String {
    text.replacen(
        "version = \"0.1.0\"",
        &format!("version = \"{version}\""),
        1,
    )
}

/// A package that needs the package `needed` (and, with `needs_probe`, the module `probe`).
fn needing(id: &str, model: &str, needed: &str, needs_probe: bool) -> String {
    let probe = if needs_probe { "probe = \"*\"\n" } else { "" };
    package(id, model, false).replace(
        "[[model]]",
        &format!("[module.dependencies]\n{needed} = \"*\"\n{probe}\n[[model]]"),
    )
}

fn ids_of(rows: &[serde_json::Value]) -> Vec<&str> {
    rows.iter().map(|r| r["id"].as_str().unwrap()).collect()
}

/// The indirect rule at a sync (D98 C3): `pkg_e` needs `pkg_d`, and `pkg_d` is upgraded through
/// the process that has the module on to a version that needs it. The process that has it off
/// unloads `pkg_d` when it syncs, and must unload `pkg_e` too, as its next start would.
#[test]
fn a_sync_that_stops_a_package_from_loading_unloads_the_packages_that_need_it() {
    let store = Store::new();
    let on = App::with_build(store.clone(), &optional("probe")).unwrap();
    on.installer
        .install(&package("pkg_d", "pkg_d_note", false), "test", "tester")
        .unwrap();
    on.installer
        .install(
            &needing("pkg_e", "pkg_e_note", "pkg_d", false),
            "test",
            "tester",
        )
        .unwrap();
    let off = App::with_build(store.clone(), &optional("")).unwrap();
    assert!(not_loaded(&off).is_empty());
    assert!(off.dispatcher.model_owner("pkg_e_note").is_some());

    on.installer
        .install(
            &at_version(package("pkg_d", "pkg_d_note", true), "0.2.0"),
            "test",
            "tester",
        )
        .unwrap();
    // The call looks at the other process's change itself.
    let rows = not_loaded(&off);
    assert_eq!(ids_of(&rows), ["pkg_d", "pkg_e"], "{rows:?}");
    assert!(off.dispatcher.model_owner("pkg_d_note").is_none());
    assert!(
        off.dispatcher.model_owner("pkg_e_note").is_none(),
        "pkg_e stayed registered although the package it needs is not loaded"
    );
    let why = rows[1]["reason"].as_str().unwrap();
    assert!(
        why.contains("the package pkg_d, which is not loaded"),
        "{why}"
    );
    // What a restart makes of the same store.
    let restarted = App::with_build(store, &optional("")).unwrap();
    assert_eq!(ids_of(&not_loaded(&restarted)), ["pkg_d", "pkg_e"]);
    // The process with the module on loaded all of it all along.
    assert!(not_loaded(&on).is_empty());
}

/// The same the other way round: the package that did not load is upgraded, elsewhere, to a
/// version that no longer needs the module. The process that has the module off loads it when it
/// syncs, loads the package that needs it too, and does not go on naming a reason that is no
/// longer true.
#[test]
fn a_sync_that_lets_a_package_load_loads_the_packages_that_need_it() {
    let store = Store::new();
    let on = App::with_build(store.clone(), &optional("probe")).unwrap();
    install_chain(&on);
    let off = App::with_build(store, &optional("")).unwrap();
    assert_eq!(ids_of(&not_loaded(&off)), ["pkg_dep", "pkg_needs"]);

    on.installer
        .install(
            &at_version(package("pkg_needs", "pkg_needs_note", false), "0.2.0"),
            "test",
            "tester",
        )
        .unwrap();
    let rows = not_loaded(&off);
    assert!(rows.is_empty(), "{rows:?}");
    assert_eq!(
        off.dispatcher.model_owner("pkg_needs_note").as_deref(),
        Some("pkg_needs")
    );
    assert_eq!(
        off.dispatcher.model_owner("pkg_dep_note").as_deref(),
        Some("pkg_dep"),
        "the package that needs it stayed away although nothing holds it back now"
    );
}

/// The reason of a package that stays away follows what holds it back: `pkg_g` needs `pkg_h`,
/// which needs `pkg_i`, which needs the module. When `pkg_h` is upgraded elsewhere to a version
/// that needs the module itself, the chain is shorter and the words must say so.
#[test]
fn a_package_that_stays_away_is_given_the_reason_that_holds_after_a_sync() {
    let store = Store::new();
    let on = App::with_build(store.clone(), &optional("probe")).unwrap();
    on.installer
        .install(&package("pkg_i", "pkg_i_note", true), "test", "tester")
        .unwrap();
    on.installer
        .install(
            &needing("pkg_h", "pkg_h_note", "pkg_i", false),
            "test",
            "tester",
        )
        .unwrap();
    on.installer
        .install(
            &needing("pkg_g", "pkg_g_note", "pkg_h", false),
            "test",
            "tester",
        )
        .unwrap();
    let off = App::with_build(store, &optional("")).unwrap();
    let rows = not_loaded(&off);
    assert_eq!(ids_of(&rows), ["pkg_g", "pkg_h", "pkg_i"]);
    let long = rows[0]["reason"].as_str().unwrap().to_string();
    assert!(
        long.contains("the package pkg_h") && long.contains("the package pkg_i"),
        "{long}"
    );

    on.installer
        .install(
            &at_version(needing("pkg_h", "pkg_h_note", "pkg_i", true), "0.2.0"),
            "test",
            "tester",
        )
        .unwrap();
    let rows = not_loaded(&off);
    assert_eq!(ids_of(&rows), ["pkg_g", "pkg_h", "pkg_i"]);
    let short = rows[0]["reason"].as_str().unwrap();
    assert!(
        short.contains("the package pkg_h") && short.contains("module probe"),
        "{short}"
    );
}

/// An upgrade made through the process itself that lets a package load also loads the packages
/// that need it, as a restart would.
#[test]
fn an_upgrade_through_the_process_that_lets_a_package_load_loads_what_needs_it() {
    let store = Store::new();
    let on = App::with_build(store.clone(), &optional("probe")).unwrap();
    install_chain(&on);
    let off = App::with_build(store, &optional("")).unwrap();
    assert_eq!(ids_of(&not_loaded(&off)), ["pkg_dep", "pkg_needs"]);
    off.installer
        .install(
            &at_version(package("pkg_needs", "pkg_needs_note", false), "0.2.0"),
            "test",
            "tester",
        )
        .unwrap();
    let rows = not_loaded(&off);
    assert!(rows.is_empty(), "{rows:?}");
    assert!(off.dispatcher.model_owner("pkg_dep_note").is_some());
}

/// Over HTTP the list is for an administrator only, and the two open health routes say what they
/// say on a healthy instance, word for word: no package and no module is named there.
#[tokio::test]
async fn the_list_is_for_an_administrator_and_the_open_health_routes_say_nothing_new() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let store = Store::new();
    let on = App::with_build(store.clone(), &optional("probe")).unwrap();
    install_chain(&on);
    let off = App::with_build(store, &optional("")).unwrap();
    assert_eq!(not_loaded(&off).len(), 2);

    // What opening a database does at start: the version record, which `/readyz` reads.
    let backend = off.store.backend();
    let ring = obop_keys::KeyRing::for_backend(&backend).unwrap();
    let latest = obop_migrate::Migrator::new(backend.clone(), ring).latest();
    let mut fields = obop_storage::Fields::new();
    fields.insert("version".into(), serde_json::json!(latest));
    if !backend.update("obop_meta", "schema", &fields).unwrap() {
        backend.insert("obop_meta", "schema", &fields).unwrap();
    }

    let auth = Arc::new(obop_auth::Auth::with_test_params(backend.clone()));
    auth.create_user("ada", "correct horse battery", &off.all_groups())
        .unwrap();
    auth.create_user("sam", "correct horse battery", &["base.user".to_string()])
        .unwrap();
    let router = obop_http::router(
        obop_http::HttpState::new(off.dispatcher.clone(), auth.clone()),
        None,
    );
    let send = |method: &'static str, path: &'static str, token: Option<String>, body: String| {
        let router = router.clone();
        async move {
            let mut req = Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json");
            if let Some(t) = token {
                req = req.header("authorization", format!("Bearer {t}"));
            }
            let resp = router
                .oneshot(req.body(Body::from(body)).unwrap())
                .await
                .unwrap();
            let status = resp.status().as_u16();
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            (status, String::from_utf8_lossy(&bytes).to_string())
        }
    };
    let login = |name: &str| {
        let body = format!(r#"{{"username":"{name}","password":"correct horse battery"}}"#);
        let sent = send("POST", "/api/auth/login", None, body);
        async move {
            let (status, text) = sent.await;
            assert_eq!(status, 200, "{text}");
            let v: serde_json::Value = serde_json::from_str(&text).unwrap();
            v["token"].as_str().unwrap().to_string()
        }
    };
    let path = "/api/module/not_loaded";

    let (status, text) = send("POST", path, None, "{}".into()).await;
    assert_eq!(status, 401, "{text}");
    assert!(!text.contains("pkg_") && !text.contains("probe"), "{text}");
    // A command the caller may not run answers like one that does not exist.
    let sam = login("sam").await;
    let (status, text) = send("POST", path, Some(sam), "{}".into()).await;
    assert_eq!(status, 404, "{text}");
    assert!(!text.contains("pkg_") && !text.contains("probe"), "{text}");
    let ada = login("ada").await;
    let (status, text) = send("POST", path, Some(ada), "{}".into()).await;
    assert_eq!(status, 200, "{text}");
    assert!(
        text.contains("pkg_needs") && text.contains("module probe"),
        "{text}"
    );

    for (path, body) in [
        ("/healthz", r#"{"status":"ok"}"#),
        ("/readyz", r#"{"status":"ready"}"#),
    ] {
        let (status, text) = send("GET", path, None, String::new()).await;
        assert_eq!((status, text.as_str()), (200, body), "{path}");
    }
}

/// The command line and MCP of a customer's binary give the same list to an administrator's
/// token, and refuse a token without the administrator group.
#[test]
fn the_list_is_on_the_command_line_and_over_mcp() {
    let dir = scratch("optional-not-loaded");
    let db = "sqlite://not_loaded.db";
    let on = env_with("probe");
    let off = env_with("");
    std::fs::write(
        dir.join("needs.toml"),
        package("pkg_needs", "pkg_needs_note", true),
    )
    .unwrap();
    let ok = |args: &[&str], env: &[(&str, &str)], stdin: &str| {
        let r = run_in(&dir, args, env, stdin);
        assert_eq!(r.code, 0, "{args:?}: {}{}", r.out, r.err);
        r
    };
    ok(&["modules", "install", "needs.toml", "--db", db], &on, "");
    let token = |user: &str, group: &str| {
        ok(
            &["admin", "create", user, "--groups", group, "--db", db],
            &off,
            "correct horse battery\n",
        );
        ok(
            &["agent-token", user, "--scopes", group, "--db", db],
            &off,
            "",
        )
        .out
        .trim()
        .to_string()
    };
    let root = token("root", "platform.admin");
    let sam = token("sam", "base.user");

    let list: [&str; 7] = ["call", "--token", &root, "module", "not_loaded", "--db", db];
    let r = ok(&list, &off, "");
    assert!(
        r.out.contains("pkg_needs") && r.out.contains("module probe"),
        "{}",
        r.out
    );
    let r = ok(&list, &on, "");
    assert!(
        r.out.contains("not_loaded") && !r.out.contains("pkg_needs"),
        "{}",
        r.out
    );
    let r = run_in(
        &dir,
        &["call", "--token", &sam, "module", "not_loaded", "--db", db],
        &off,
        "",
    );
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.err.contains("Forbidden") && !r.out.contains("pkg_needs"),
        "{}{}",
        r.out,
        r.err
    );

    let mcp = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"module__not_loaded","arguments":{}}}"#,
    ]
    .join("\n")
        + "\n";
    let answer = |r: &Ran, id: u32| {
        r.out
            .lines()
            .find(|l| serde_json::from_str::<serde_json::Value>(l).is_ok_and(|v| v["id"] == id))
            .unwrap_or_else(|| panic!("no answer {id}: {}", r.out))
            .to_string()
    };
    let r = ok(&["mcp", "--token", &root, "--db", db], &off, &mcp);
    assert!(answer(&r, 2).contains("module__not_loaded"));
    let said = answer(&r, 3);
    assert!(
        said.contains("pkg_needs") && said.contains("module probe"),
        "{said}"
    );
    let r = ok(&["mcp", "--token", &sam, "--db", db], &off, &mcp);
    assert!(
        !answer(&r, 2).contains("module__not_loaded") && !r.out.contains("pkg_needs"),
        "a token without the administrator group saw the list: {}",
        r.out
    );
    let _ = std::fs::remove_dir_all(dir);
}

// ---- optional modules in a customer's binary, as a process ---------------------------------

/// The example binary with `probe` and `second` as optional modules.
const OPT: [(&str, &str); 2] = [("PROBE_OPTIONAL", "1"), ("PROBE_SECOND", "1")];

fn env_with(list: &str) -> Vec<(&str, &str)> {
    let mut e = OPT.to_vec();
    e.push(("OBOP_OPTIONAL_MODULES", list));
    e
}

/// The REST surface of `app` through the router, as a user who holds every group of the app:
/// the status and the body of a request.
async fn http_request(app: &App, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let auth = Arc::new(obop_auth::Auth::with_test_params(app.store.backend()));
    // The user is in the app's store already when this is the second request on the same app.
    let _ = auth.create_user("ada", "correct horse battery", &app.all_groups());
    let router = obop_http::router(
        obop_http::HttpState::new(app.dispatcher.clone(), auth.clone()),
        None,
    );
    let resp = router
        .clone()
        .oneshot(
            Request::post("/api/auth/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"username":"ada","password":"correct horse battery"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let b: serde_json::Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let token = b["token"].as_str().unwrap().to_string();
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.unwrap_or("").to_string()))
        .unwrap();
    let resp = router.oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let text =
        String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes()).to_string();
    (status, text)
}

/// The REST surface: a command of an unlisted module refuses with the same answer as a command
/// that does not exist, and the catalogue and the OpenAPI document do not name the module. Listed,
/// the command answers. (The surfaces of the process are in the test above.)
#[tokio::test]
async fn an_unlisted_module_is_absent_on_the_rest_surface() {
    let body = r#"{"text":"quiet"}"#;
    let off = make(&optional("")).unwrap();
    let (status, text) = http_request(&off, "POST", "/api/probe_note/shout", Some(body)).await;
    let (missing, missing_text) =
        http_request(&off, "POST", "/api/no_such_note/shout", Some(body)).await;
    assert!(status >= 400, "{status} {text}");
    assert!(!text.contains("QUIET"), "{text}");
    assert_eq!(status, missing, "{text} / {missing_text}");
    let (code, commands) = http_request(&off, "GET", "/api/commands", None).await;
    assert_eq!(code, 200);
    assert!(!commands.contains("probe_note"), "{commands}");
    let (code, openapi) = http_request(&off, "GET", "/api/openapi.json", None).await;
    assert_eq!(code, 200);
    assert!(!openapi.contains("probe_note"), "{openapi}");

    let on = make(&optional("probe")).unwrap();
    let (status, text) = http_request(&on, "POST", "/api/probe_note/shout", Some(body)).await;
    assert_eq!(status, 200, "{text}");
    assert!(text.contains("QUIET"), "{text}");
    let (_, commands) = http_request(&on, "GET", "/api/commands", None).await;
    assert!(commands.contains("probe_note"), "{commands}");
}

/// `modules check`, `modules list`, `commands`, `call`, `openapi`, `modules labels` and MCP over
/// standard input show an optional module only when the environment names it.
#[test]
fn an_unlisted_module_is_absent_on_every_surface() {
    let dir = scratch("optional-surfaces");
    let db = "sqlite://optional.db";
    let mcp = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    ]
    .join("\n")
        + "\n";

    for (list, on) in [("", false), ("probe", true)] {
        let env = env_with(list);

        let r = run_in(&dir, &["modules", "check"], &env, "");
        assert_eq!(r.code, 0, "{list:?}: {}{}", r.out, r.err);
        assert_eq!(
            r.out.lines().any(|l| l == "ok    probe"),
            on,
            "{list:?}: {}",
            r.out
        );
        assert!(!r.out.contains("second"), "{list:?}: {}", r.out);

        let r = run_in(&dir, &["modules", "list", "--db", db], &env, "");
        assert_eq!(r.code, 0, "{list:?}: {}{}", r.out, r.err);
        assert_eq!(
            r.out.lines().any(|l| l.starts_with("probe ")),
            on,
            "{}",
            r.out
        );
        assert!(r.out.lines().any(|l| l.starts_with("base ")), "{}", r.out);

        let r = run_in(&dir, &["commands", "--dev-auth", "--db", db], &env, "");
        assert_eq!(r.code, 0, "{list:?}: {}{}", r.out, r.err);
        assert_eq!(
            r.out.contains("probe_note.shout"),
            on,
            "{list:?}: {}",
            r.out
        );
        assert!(!r.out.contains("second_note"), "{}", r.out);

        let r = run_in(&dir, &["openapi"], &env, "");
        assert_eq!(r.code, 0, "{list:?}: {}", r.err);
        assert_eq!(
            r.out.contains("probe_note"),
            on,
            "{list:?}: the OpenAPI document"
        );
        assert!(!r.out.contains("second_note"));

        let r = run_in(
            &dir,
            &[
                "call",
                "probe_note",
                "shout",
                "text=quiet",
                "--dev-auth",
                "--db",
                db,
            ],
            &env,
            "",
        );
        assert_eq!(
            r.code == 0 && r.out.contains("QUIET"),
            on,
            "{list:?}: {}{}",
            r.out,
            r.err
        );

        let r = probe_tools(&dir, db, &env, &mcp);
        assert_eq!(r.code, 0, "{list:?}: {}{}", r.out, r.err);
        assert_eq!(
            r.out.contains("probe_note__shout"),
            on,
            "{list:?}: {}",
            r.out
        );
        assert!(r.out.contains("\"tools\""), "MCP lists nothing: {}", r.out);

        let r = run_in(&dir, &["modules", "labels", "probe", "sv"], &env, "");
        assert_eq!(r.code == 0, on, "{list:?}: {}{}", r.out, r.err);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_list_is_read_from_the_environment_only() {
    // The environment drives it, in the forms the in-process test checks.
    let dir = scratch("optional-env");
    for (list, on) in [("probe", true), (" probe , ", true), ("", false)] {
        let r = run_in(&dir, &["modules", "check"], &env_with(list), "");
        assert_eq!(r.code, 0, "{list:?}: {}{}", r.out, r.err);
        assert_eq!(r.out.lines().any(|l| l == "ok    probe"), on, "{list:?}");
    }
    // Unset is the same as empty.
    let r = run_in(&dir, &["modules", "check"], &OPT, "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(!r.out.lines().any(|l| l == "ok    probe"), "{}", r.out);
    let _ = std::fs::remove_dir_all(dir);

    // No other source: the variable is named in one file of the code that ships (the build), so
    // no command, setting, record or header switches a module and nothing else reads it.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut readers = Vec::new();
    let mut stack = vec![root.join("crates")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if p.is_dir() {
                if name != "tests" && name != "target" && name != "examples" {
                    stack.push(p);
                }
            } else if name.ends_with(".rs") && !name.ends_with("_tests.rs") && name != "tests.rs" {
                let text = std::fs::read_to_string(&p).unwrap();
                if text.contains("OPTIONAL_MODULES") {
                    readers.push(
                        p.strip_prefix(&root)
                            .unwrap_or(&p)
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
    }
    assert_eq!(
        readers
            .iter()
            .map(|r| r.trim_start_matches("../"))
            .collect::<Vec<_>>(),
        ["crates/obop/src/build.rs"],
        "{readers:?}"
    );
}

#[test]
fn a_bad_list_ends_a_customer_binary_with_status_two_and_says_why() {
    let dir = scratch("optional-bad");
    for args in [
        &["modules", "check"][..],
        &["openapi"],
        &["modules", "list", "--db", "sqlite://bad.db"],
    ] {
        let r = run_in(&dir, args, &env_with("probe,nosuch"), "");
        assert_eq!(r.code, 2, "{args:?}: {}{}", r.out, r.err);
        assert!(
            r.err
                .contains("error: OBOP_OPTIONAL_MODULES names \"nosuch\"")
                && r.err
                    .contains("the optional modules of this build are probe, second"),
            "{args:?}: {}",
            r.err
        );
    }
    let r = run_in(&dir, &["modules", "check"], &env_with("crm"), "");
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(r.err.contains("not optional and is always on"), "{}", r.err);
    // A dependency on a module that is off.
    let r = run_in(&dir, &["modules", "check"], &env_with("second"), "");
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(
        r.err.contains(
            "error: module second: needs the module probe, which is optional and switched off"
        ),
        "{}",
        r.err
    );
    // The stock binary has no optional module, so a name is refused there too.
    let stock = PathBuf::from(env!("CARGO_BIN_EXE_obop"));
    let r = run_bin(
        &stock,
        &dir,
        &["modules", "check"],
        &[("OBOP_OPTIONAL_MODULES", "probe")],
        "",
    );
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    assert!(
        r.err.contains("this build has no optional module"),
        "{}",
        r.err
    );
    // `--version` still answers and says the state is not known.
    let r = run_in(&dir, &["--version"], &env_with("nosuch"), "");
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("optional, state unknown"), "{}", r.out);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn version_says_which_optional_modules_are_on() {
    let dir = scratch("optional-version");
    let line = |list: &str, id: &str| {
        let r = run_in(&dir, &["--version"], &env_with(list), "");
        assert_eq!(r.code, 0, "{}", r.err);
        r.out
            .lines()
            .find(|l| l.starts_with(&format!("module: {id} ")))
            .unwrap_or_else(|| panic!("{}", r.out))
            .to_string()
    };
    assert!(line("", "probe").ends_with("; optional, off)"));
    assert!(line("probe", "probe").ends_with("; optional, on)"));
    assert!(line("probe", "second").ends_with("; optional, off)"));
    // A module added without `optional` says nothing of the kind.
    let r = run_in(&dir, &["--version"], &[], "");
    assert!(!r.out.contains("optional"), "{}", r.out);
    let _ = std::fs::remove_dir_all(dir);
}

/// The whole cycle on one database file, as an operator would: on, with data; off, with the data
/// and its unique index kept and the module's commands gone; on again, finding the data.
#[test]
fn a_module_switched_off_and_on_again_finds_its_data_through_the_command_line() {
    let dir = scratch("optional-cycle");
    let db = "sqlite://cycle.db";
    let on = env_with("probe");
    let off = env_with("");
    let call_args = |verb: &'static str, extra: &[&'static str]| -> Vec<String> {
        let mut a: Vec<String> = ["call", "probe_note", verb]
            .iter()
            .map(|s| s.to_string())
            .collect();
        a.extend(extra.iter().map(|s| s.to_string()));
        a.extend(["--dev-auth", "--db", db].iter().map(|s| s.to_string()));
        a
    };
    let run = |args: Vec<String>, env: &[(&str, &str)]| {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run_in(&dir, &refs, env, "")
    };
    let r = run(call_args("create", &["title=kept", "code=K1"]), &on);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);

    // Off: the commands are gone, and prune-indexes has nothing to drop, even with --yes.
    let r = run(call_args("list", &[]), &off);
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    let r = run_in(&dir, &["storage", "prune-indexes", "--db", db], &off, "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("no orphaned unique index"),
        "{}{}",
        r.out,
        r.err
    );
    let r = run_in(
        &dir,
        &["storage", "prune-indexes", "--yes", "--db", db],
        &off,
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(!r.out.contains("dropped"), "{}{}", r.out, r.err);

    // On again: the record is there and the unique rule still holds.
    let r = run(call_args("list", &[]), &on);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("kept"), "{}", r.out);
    let r = run(call_args("create", &["title=again", "code=K1"]), &on);
    assert_ne!(
        r.code, 0,
        "the unique code was accepted twice: {}{}",
        r.out, r.err
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// An installed package that needs a module that is now off is not loaded, and the start says so;
/// it loads again when the module is switched on.
#[test]
fn an_installed_package_that_needs_a_module_that_is_off_is_not_loaded() {
    let dir = scratch("optional-package");
    let db = "sqlite://package.db";
    let file = dir.join("needs_probe.toml");
    std::fs::write(&file, package("pkg_needs", "pkg_needs_note", true)).unwrap();
    let on = env_with("probe");
    let off = env_with("");
    let r = run_in(
        &dir,
        &["modules", "install", "needs_probe.toml", "--db", db],
        &on,
        "",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let r = run_in(&dir, &["modules", "list", "--db", db], &on, "");
    assert!(
        r.out.lines().any(|l| l.starts_with("pkg_needs ")),
        "{}",
        r.out
    );
    assert!(!r.err.contains("could not load"), "{}", r.err);

    let r = run_in(&dir, &["modules", "list", "--db", db], &off, "");
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.err.contains("could not load installed module pkg_needs") && r.err.contains("probe"),
        "{}",
        r.err
    );
    let r = run_in(&dir, &["modules", "list", "--db", db], &on, "");
    assert!(!r.err.contains("could not load"), "{}", r.err);
    let _ = std::fs::remove_dir_all(dir);
}
