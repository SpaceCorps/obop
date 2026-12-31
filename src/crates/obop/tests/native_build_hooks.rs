//! The hooks of the `Build` for what a customer's binary serves and reaches besides its modules:
//! module route trees (D102 R1, R3; `Build::route_tree`) and native providers (D101 N1;
//! `Build::provider`). The in-process tests make apps from a `Build`; the process tests start the
//! example binary `customer_probe` with `PROBE_REACH` set and talk to its `obop serve` over HTTP.
//! The tree and the provider are `examples/customer_probe/reach.rs`, which the binary includes too.

#[path = "../examples/customer_probe/probe.rs"]
mod probe;
#[path = "../examples/customer_probe/reach.rs"]
mod reach;

use obop::app::App;
use obop::{Build, BuildError};
use obop_commands::{ADMIN_GROUP, Principal, Store, Surface, Value, Vault};
use obop_http::routes::RouteTree;
use probe::Probe;
use serde_json::{Value as J, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn make(build: &Build) -> Result<App, BuildError> {
    App::with_build(Store::new(), build)
}

fn refused(build: &Build) -> String {
    match make(build) {
        Ok(_) => panic!("the build was not refused"),
        Err(e) => e.to_string(),
    }
}

fn probe_build() -> Build {
    Build::stock().module(Probe::new())
}

// ---- route trees, in process ----------------------------------------------------------------

#[test]
fn a_route_tree_of_the_build_is_declared_when_the_app_is_made() {
    let app = make(&probe_build().route_tree(reach::tree())).unwrap();
    let trees = app.route_trees();
    assert_eq!(trees.len(), 1);
    assert_eq!(trees[0].prefix, "probe-api");
    // The key reader and the upstream service travel with the tree as the build wrote them.
    assert_eq!(trees[0].reader.label(), "header x-probe-key");
    assert_eq!(
        trees[0].upstream.as_ref().map(|u| u.origin.as_str()),
        Some("https://upstream.example.test")
    );
    // The prefix is kept from every model, and the route the upstream service can answer is
    // known to `route_owner` with no server running.
    assert!(app.dispatcher.model_name_reserved("probe-api"));
    let targets: Vec<String> = app
        .dispatcher
        .route_targets()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(targets, ["probe.notes"]);
    // The stock build declares none.
    let stock = make(&Build::stock()).unwrap();
    assert!(stock.route_trees().is_empty());
    assert!(stock.dispatcher.route_targets().is_empty());
}

#[test]
fn a_route_tree_of_the_build_passes_the_check_of_the_server() {
    let app = make(&probe_build().route_tree(reach::tree())).unwrap();
    obop_http::routes::validate(&app.route_trees(), &app.dispatcher).unwrap();
    let app = make(&probe_build().route_tree(reach::broken_tree())).unwrap();
    let e = obop_http::routes::validate(&app.route_trees(), &app.dispatcher)
        .unwrap_err()
        .0;
    assert!(e.contains("probe_note.no_such_command"), "{e}");
}

#[test]
fn a_route_tree_in_the_name_of_a_module_that_is_not_the_builds_is_refused() {
    // A module of obop's own.
    let e = refused(&probe_build().route_tree(reach::tree().module("base")));
    assert_eq!(
        e,
        "route tree \"probe-api\": the module \"base\" is not a module of this build; a tree belongs to one of the build's own modules"
    );
    // A module the build does not have.
    let e = refused(&Build::stock().route_tree(reach::tree()));
    assert!(
        e.contains("the module \"probe\" is not a module of this build"),
        "{e}"
    );
}

#[test]
fn a_route_tree_whose_prefix_is_a_model_is_refused() {
    let e = refused(&probe_build().route_tree(reach::tree().prefix("probe_note")));
    assert!(e.contains("a model has this name"), "{e}");
    // The prefix of a customer that obop has a model for since 0.2.4: it is told the way out.
    let e = refused(&probe_build().route_tree(reach::tree().prefix("ai")));
    assert!(
        e.contains("route tree \"ai\": a model has this name")
            && e.contains("Give the tree another prefix")
            && e.contains("\"When obop takes a name of yours\""),
        "{e}"
    );
}

// ---- providers, in process ------------------------------------------------------------------

#[test]
fn a_provider_of_the_build_joins_the_connectors_runtime() {
    let app = make(&probe_build().provider(reach::provider())).unwrap();
    let p = app.connectors.provider("probe_docs").expect("listed");
    assert_eq!(p.engine, obop_connectors::Engine::Native);
    // After the core providers, which are all still there.
    let ids: Vec<&str> = app.connectors.providers().iter().map(|p| p.id).collect();
    assert_eq!(ids.last(), Some(&"probe_docs"));
    assert_eq!(
        ids.len(),
        obop_connectors::catalog::providers().len() + 1,
        "{ids:?}"
    );
    // The connectors module lists it in its catalogue model, to an administrator.
    let rows = match app
        .dispatcher
        .call(
            Surface::Rest,
            &Principal::user("root", &[ADMIN_GROUP]),
            &mut Vault::new(),
            "connector_provider.list",
            &Value::map([("limit", Value::Int(500))]),
        )
        .unwrap()
        .value
    {
        Value::List(rows) => rows,
        other => panic!("{other:?}"),
    };
    assert!(
        rows.iter()
            .any(|r| matches!(r, Value::Map(m) if m.get("id") == Some(&Value::text("probe_docs")))),
        "{rows:?}"
    );
    // The module record offers it as the provider of a connection, as the commands do.
    let connectors = app.modules.iter().find(|m| m.id == "connectors").unwrap();
    let connection = connectors
        .models
        .iter()
        .find(|m| m.name == "connection")
        .unwrap();
    let field = connection
        .fields
        .iter()
        .find(|f| f.name == "provider")
        .unwrap();
    assert!(
        format!("{field:?}").contains("probe_docs"),
        "the provider field does not offer it: {field:?}"
    );
    // The stock build has no such provider.
    let stock = make(&Build::stock()).unwrap();
    assert!(stock.connectors.provider("probe_docs").is_none());
}

#[test]
fn a_provider_that_breaks_a_rule_refuses_the_build_by_name() {
    let mut p = reach::provider();
    p.id = "webhook_out";
    let e = refused(&probe_build().provider(p));
    assert!(
        e.starts_with("a provider of the build: ") && e.contains("webhook_out"),
        "{e}"
    );
    let mut p = reach::provider();
    p.allowed_hosts = vec!["*.example.test"];
    let e = refused(&probe_build().provider(p));
    assert!(e.contains("probe_docs"), "{e}");
}

#[test]
fn a_build_with_a_tree_or_a_provider_is_not_the_stock_build() {
    assert!(Build::stock().is_stock());
    assert!(!Build::stock().route_tree(reach::tree()).is_stock());
    assert!(!Build::stock().provider(reach::provider()).is_stock());
}

// ---- a customer's binary, as a process ------------------------------------------------------

const SECRET: &str = "5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e";
const PASSWORD: &str = "correct horse battery staple";

/// The example binary; see `probe_bin` in `tests/native_build.rs` for when it is built.
fn probe_bin() -> PathBuf {
    // Cargo places examples beside the main binary, even with per-crate test directories.
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_obop"))
        .with_file_name("examples")
        .join(format!("customer_probe{}", std::env::consts::EXE_SUFFIX));
    assert!(
        bin.exists(),
        "{} is missing: run `cargo test -p obop`, or `cargo build -p obop --example customer_probe` before `cargo test -p obop --test native_build_hooks`",
        bin.display()
    );
    bin
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("obop-build-hooks-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn probe(dir: &std::path::Path, reach: &str) -> Command {
    let mut c = Command::new(probe_bin());
    c.current_dir(dir)
        .env("PROBE_REACH", reach)
        .env("OBOP_SECRET_KEY", SECRET)
        .env("OBOP_REQUIRE_MFA_FOR_ADMINS", "0")
        .env_remove("OBOP_DATABASE_URL")
        .env_remove("OBOP_TOKEN")
        .env_remove("OBOP_DEV_INSECURE_KEY")
        .env_remove("OBOP_SECRET_KEY_PREVIOUS");
    c
}

fn create_admin(dir: &std::path::Path, db: &str) {
    let mut c = probe(dir, "on")
        .args(["admin", "create", "ada", "--all-groups", "--db", db])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(format!("{PASSWORD}\n").as_bytes())
        .unwrap();
    assert!(c.wait().unwrap().success(), "admin create");
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Server {
    child: Child,
    port: u16,
    log: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "the server wrote:\n{}",
                std::fs::read_to_string(&self.log).unwrap_or_default()
            );
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `serve` of the customer's binary, and whether it came up (`Err` holds its status and log).
fn serve(dir: &std::path::Path, reach: &str, db: &str) -> Result<Server, (i32, String)> {
    let port = free_port();
    let log = dir.join(format!("serve-{port}.log"));
    let child = probe(dir, reach)
        .args(["serve", "--addr", &format!("127.0.0.1:{port}"), "--db", db])
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let mut s = Server { child, port, log };
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = s.child.try_wait().unwrap() {
            let text = std::fs::read_to_string(&s.log).unwrap_or_default();
            return Err((status.code().unwrap_or(-1), text));
        }
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return Ok(s);
        }
        assert!(
            Instant::now() < deadline,
            "serve did not come up: {}",
            std::fs::read_to_string(&s.log).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn json(&self) -> J {
        serde_json::from_str(&self.body).unwrap_or(J::Null)
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// One HTTP/1.1 request on a fresh connection, closed after the answer.
fn http(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&J>) -> Reply {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let payload = body.map(J::to_string).unwrap_or_default();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nAccept: application/json\r\n"
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if body.is_some() {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            payload.len()
        ));
    } else if method == "POST" {
        req.push_str("Content-Length: 0\r\n");
    }
    req.push_str("\r\n");
    req.push_str(&payload);
    s.write_all(req.as_bytes()).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let chunked = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("transfer-encoding") && v.contains("chunked"));
    let body = if chunked {
        let mut out = String::new();
        let mut rest = body;
        while let Some((size, tail)) = rest.split_once("\r\n") {
            let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
            if n == 0 || tail.len() < n {
                break;
            }
            out.push_str(&tail[..n]);
            rest = tail[n..].trim_start_matches("\r\n");
        }
        out
    } else {
        body.to_string()
    };
    Reply {
        status,
        headers,
        body,
    }
}

fn post(port: u16, token: &str, path: &str, body: J) -> Reply {
    let auth = format!("Bearer {token}");
    http(port, "POST", path, &[("Authorization", &auth)], Some(&body))
}

/// `obop routes status` (D102 R5) of the customer's own binary: the routes of its tree, listed from
/// the command line with no server running, with who answers each, and the same as JSON; a build
/// with no tree says so.
#[test]
fn obop_routes_status_lists_the_routes_of_a_customers_build_from_the_command_line() {
    let dir = scratch("routes-status");
    let db = "sqlite://status.db";
    // An operator: a person who holds `routes.operator`, and a token that carries only that group.
    create_admin(&dir, db);
    let issued = probe(&dir, "on")
        .args([
            "agent-token",
            "ada",
            "--scopes",
            "routes.operator",
            "--db",
            db,
        ])
        .output()
        .unwrap();
    assert!(issued.status.success(), "agent-token");
    let token = String::from_utf8(issued.stdout).unwrap().trim().to_string();
    let run = |reach: &str, extra: &[&str]| {
        let out = probe(&dir, reach)
            .args(["routes", "status", "--token", &token, "--db", db])
            .args(extra)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let text = run("on", &[]);
    let line = text
        .lines()
        .find(|l| l.starts_with("probe.notes"))
        .unwrap_or_else(|| {
            panic!(
                "no line for probe.notes in:
{text}"
            )
        });
    // The build starts the route with the instance answering it, and nobody has called it.
    assert!(line.contains("local") && line.contains("key"), "{line}");
    assert!(line.contains("no call in 28 days"), "{line}");
    assert!(text.starts_with("ROUTE"), "{text}");
    let rows: J = serde_json::from_str(&run("on", &["--json"])).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1, "{rows}");
    assert_eq!(rows[0]["id"], "probe.notes");
    assert_eq!(rows[0]["contract"], "probe-notes@1");
    assert_eq!(rows[0]["owner"], "local");
    assert_eq!(rows[0]["idle"], true);
    assert_eq!(rows[0]["calls"], 0);
    // One route, by its id, and a route that is not there is an error.
    let one = run("on", &["probe.notes"]);
    assert!(one.contains("probe.notes"), "{one}");
    let bad = probe(&dir, "on")
        .args([
            "routes",
            "status",
            "no.such.route",
            "--token",
            &token,
            "--db",
            db,
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    // A build with no tree.
    assert!(run("off", &[]).contains("no module route tree"));
}

/// `obop routes openapi CONTRACT` of the customer's own binary: the document of the contract with no
/// server and no database, the same bytes on every run, and a contract the build has not is an error
/// that names the ones it has.
#[test]
fn obop_routes_openapi_writes_the_document_of_a_contract_of_a_customers_build() {
    let dir = scratch("routes-openapi");
    let doc = |reach: &str, contract: &str| {
        probe(&dir, reach)
            .args(["routes", "openapi", contract])
            .output()
            .unwrap()
    };
    let out = doc("on", "probe-notes@1");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout.clone()).unwrap();
    let j: J = serde_json::from_str(&text).unwrap();
    assert_eq!(j["openapi"], "3.1.0");
    assert_eq!(j["info"]["x-obop-contract"], "probe-notes@1");
    assert_eq!(
        j["paths"]["/api/probe-api/notes"]["get"]["operationId"],
        "probe.notes"
    );
    // The tree reads the key from `X-Probe-Key`, and the document says where to put it.
    assert_eq!(
        j["components"]["securitySchemes"]["header-x-probe-key"]["name"],
        "x-probe-key"
    );
    // No command, group or upstream service is named, and the bytes do not change between runs.
    for banned in ["probe_note", "probe.reader", "upstream.example.test"] {
        assert!(!text.contains(banned), "the document says {banned}");
    }
    assert_eq!(doc("on", "probe-notes@1").stdout, out.stdout);
    let wrong = doc("on", "nothing@1");
    assert!(!wrong.status.success());
    assert!(
        String::from_utf8_lossy(&wrong.stderr).contains("probe-notes@1"),
        "{}",
        String::from_utf8_lossy(&wrong.stderr)
    );
    assert!(!doc("off", "probe-notes@1").status.success());
}

/// A customer's binary declares one tree with one route and one provider: its `obop serve` answers
/// the route to a service key of the route's contract, and its connectors runtime lists the
/// provider.
#[test]
fn a_customer_binary_serves_its_route_tree_and_lists_its_provider() {
    let dir = scratch("serve");
    let db = "sqlite://hooks.db";
    create_admin(&dir, db);
    let s = serve(&dir, "on", db).unwrap_or_else(|(code, log)| panic!("exited {code}: {log}"));
    let log = std::fs::read_to_string(&s.log).unwrap_or_default();
    assert!(
        log.contains("module route trees: 1 (under /api/probe-api/)"),
        "{log}"
    );

    let login = http(
        s.port,
        "POST",
        "/api/auth/login",
        &[],
        Some(&json!({"username": "ada", "password": PASSWORD})),
    );
    let root = login.json()["token"]
        .as_str()
        .unwrap_or_else(|| panic!("no token: {} {}", login.status, login.body))
        .to_string();

    // A service account that may read the probe's notes, and a key of the route's contract.
    let r = post(
        s.port,
        &root,
        "/api/service_account/add",
        json!({"id": "probe-reader", "description": "reads the notes", "groups": "probe.reader"}),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let r = post(
        s.port,
        &root,
        "/api/service_key/issue",
        json!({"account": "probe-reader", "days": 30, "label": "test", "contracts": "probe-notes@1"}),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let key = r.json()["value"]["key"].as_str().unwrap().to_string();

    // The route answers with the module's command; the demo seed wrote one note.
    let r = http(
        s.port,
        "GET",
        "/api/probe-api/notes",
        &[(reach::KEY_HEADER, &key)],
        None,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("x-obop-contract"), Some("probe-notes@1"));
    assert!(r.body.contains("A note from the probe"), "{}", r.body);
    // Without the key the tree's reader finds nothing, and the route refuses.
    let r = http(s.port, "GET", "/api/probe-api/notes", &[], None);
    assert_eq!(r.status, 401, "{}", r.body);
    // The key in the bearer header is not where this tree reads it.
    let bearer = format!("Bearer {key}");
    let r = http(
        s.port,
        "GET",
        "/api/probe-api/notes",
        &[("Authorization", &bearer)],
        None,
    );
    assert_eq!(r.status, 401, "{}", r.body);

    // The route the upstream service can answer is a target of the owner switch.
    let r = post(s.port, &root, "/api/route_owner/list", json!({}));
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("probe.notes"), "{}", r.body);

    // The connectors runtime of the server lists the build's provider.
    let r = post(
        s.port,
        &root,
        "/api/connector_provider/list",
        json!({"limit": 500}),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let rows = r.json()["value"].as_array().cloned().unwrap_or_default();
    let docs = rows
        .iter()
        .find(|p| p["id"] == "probe_docs")
        .unwrap_or_else(|| panic!("probe_docs is not listed: {}", r.body));
    assert_eq!(docs["engine"], "native", "{docs}");
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

/// A tree that fails the full check stops the start of `obop serve`, with a line that names it,
/// before the server listens.
#[test]
fn a_route_tree_that_fails_the_check_stops_the_start() {
    let dir = scratch("broken");
    let db = "sqlite://broken.db";
    match serve(&dir, "broken", db) {
        Ok(_) => panic!("serve started with a tree that fails the check"),
        Err((code, log)) => {
            assert_eq!(code, 1, "{log}");
            assert!(
                log.lines()
                    .any(|l| l.starts_with("error: route ")
                        && l.contains("probe_note.no_such_command")),
                "{log}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

// ---- a route tree of an optional module (D98 C3) ---------------------------------------------

#[test]
fn a_route_tree_of_an_optional_module_that_is_off_is_not_served_and_keeps_its_prefix() {
    let build = |list: &str| {
        Build::stock()
            .optional(Probe::new())
            .route_tree(reach::tree())
            .with_optional_modules(list)
    };
    // Off: the module registers nothing, so the tree is not served and no route is known to
    // `route_owner`, but the prefix stays kept from every model, so that a package cannot take
    // it while the module is off.
    let app = make(&build("")).unwrap();
    assert!(app.route_trees().is_empty());
    assert!(app.dispatcher.route_targets().is_empty());
    assert!(app.dispatcher.model_name_reserved("probe-api"));
    // On: the tree is declared as it is for a module that is always on.
    let app = make(&build("probe")).unwrap();
    assert_eq!(app.route_trees().len(), 1);
    assert_eq!(app.dispatcher.route_targets().len(), 1);
    // A tree that names a module that is not a module of the build is refused, off or on.
    let stranger = Build::stock()
        .optional(Probe::new())
        .route_tree(RouteTree::new("nobody", "nobody-api"))
        .with_optional_modules("");
    assert!(refused(&stranger).contains("is not a module of this build"));
}
