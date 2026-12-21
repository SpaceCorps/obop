//! The test kit of a customer build (D98 C4). It is behind the `testkit` feature, which no release
//! build and no image turns on: a customer's crate enables it in its dev-dependencies.
//!
//! A customer's tests make an app from a [`Build`](crate::Build) and ask the kit four things:
//!
//! - [`assert_surface_parity`]: every command of a module is on the command line, in REST, in MCP
//!   and in the OpenAPI document, and the four agree on who may call it (the permission group).
//!   A module has all the surfaces or none (D41), and this is the check that it did.
//! - [`assert_route_parity`]: every route a module has binds a command that is on all of those
//!   surfaces, so a route never reaches a command that an agent or an operator cannot see.
//! - [`check_all_modules`]: the install gate (D41) over every module of the build, which is what
//!   `obop modules check` runs, with the warnings (a proprietary licence) kept apart.
//! - [`scan_sources`]: a textual scan of a customer's own source for the name of a table that
//!   obop keeps for itself, so that a crate cannot reach the accounts or the keys through the
//!   store by naming the table.
//!
//! For a module's jobs (D100 Decision 12), [`start_jobs`] gives a test a job store on a clock it
//! moves and a runner with the build's handlers and schedules, so that a scheduled run of a module
//! is proved end to end without a server; [`add_account`] makes the local account that a handler
//! made with `JobHandler::acting_as` acts as (Decision 13).
//!
//! And three helpers to start an app: [`App::in_memory`], [`App::in_postgres`] and
//! [`in_each_store`], which runs a test over an in-memory store, SQLite in memory and, when
//! `OBOP_TEST_POSTGRES_URL` is set, a PostgreSQL database.
//!
//! The kit reads the app the way each surface reads it: the same registry, the same dispatcher
//! and the same functions that build the answers of `GET /api/commands`, `tools/list` and
//! `obop openapi`. It does not start a server. Nothing here is global: every function takes the
//! app it works on, so two tests in one process do not see each other.
//!
//! Each `assert_` function has a twin that returns the findings (`surface_parity`,
//! `route_parity`), for a test that wants to say what it expects to find.

use crate::app::App;
use crate::build::{Build, BuildError};
use obop_commands::{Dispatcher, Principal, Store, Surface, Value, Vault, names};
use obop_registry::{Module, Origin};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The name of the environment variable that holds the URL of a PostgreSQL database for tests.
/// The test suites of obop read the same one.
pub const POSTGRES_URL_VAR: &str = "OBOP_TEST_POSTGRES_URL";

/// What the OpenAPI document of the kit names as its base address. Only paths are read.
const BASE: &str = "http://localhost:8080";

// ---- starting an app ------------------------------------------------------------------------

impl App {
    /// An app of `build` over a fresh in-memory store. Nothing is shared with another app in the
    /// process, so two tests may run side by side. A build that is refused (a clashing id, a
    /// module written for another native API) is an `Err` that names the module.
    pub fn in_memory(build: &Build) -> Result<App, BuildError> {
        App::with_build(Store::new(), build)
    }

    /// An app of `build` over the PostgreSQL database at `url` (or any URL `--db` takes). The
    /// database is shared with whatever else uses it: a test of a module gives its records
    /// values of its own and does not count on an empty table.
    pub fn in_postgres(build: &Build, url: &str) -> Result<App, BuildError> {
        let store = Store::open(url).map_err(BuildError::new)?;
        App::with_build(store, build)
    }
}

/// The URL of the PostgreSQL database for tests, when the environment names one.
pub fn postgres_url() -> Option<String> {
    std::env::var(POSTGRES_URL_VAR)
        .ok()
        .filter(|u| !u.trim().is_empty())
}

/// Run `test` with an app of `build` over each store a customer's code must work on: memory,
/// SQLite in memory and, when `OBOP_TEST_POSTGRES_URL` is set, PostgreSQL. `test` gets the name of
/// the store, to put in its messages. A build that is refused fails the test.
pub fn in_each_store(build: &Build, test: impl Fn(&str, &App)) {
    let mut urls = vec!["memory:".to_string(), "sqlite::memory:".to_string()];
    urls.extend(postgres_url());
    for url in urls {
        let shown = url.split("://").next().unwrap_or(&url).to_string();
        let app = match url.as_str() {
            "memory:" => App::in_memory(build),
            u => App::in_postgres(build, u),
        }
        .unwrap_or_else(|e| panic!("the build was refused over {shown}: {e}"));
        test(&shown, &app);
    }
}

/// A principal that holds every permission group of the app, for a test that calls commands.
pub fn admin(app: &App) -> Principal {
    let groups = app.all_groups();
    let groups: Vec<&str> = groups.iter().map(String::as_str).collect();
    Principal::user("testkit-admin", &groups)
}

/// Create the local account `name`, enabled and holding `groups`, as an administrator does with
/// `user_account.add` (D69), for a test of a job handler that acts as an account (D100 Decision
/// 13). Its password is a fixed one of the kit and the hashing is the cheap one of tests. The error
/// is the refusal: a name that is not a user name, or an account that exists already.
pub fn add_account(app: &App, name: &str, groups: &[&str]) -> Result<(), String> {
    let groups: Vec<String> = groups.iter().map(|g| (*g).to_string()).collect();
    obop_auth::Auth::with_test_params(app.store.backend()).create_user(
        name,
        "a password of the test kit",
        &groups,
    )
}

/// Call `command` (`model.command`) on the REST surface as a principal that holds every group.
/// The error is the text of the refusal.
pub fn call(app: &App, command: &str, input: Value) -> Result<Value, String> {
    call_as(app, &admin(app), command, input)
}

/// Call `command` on the REST surface as `who`.
pub fn call_as(app: &App, who: &Principal, command: &str, input: Value) -> Result<Value, String> {
    app.dispatcher
        .call(Surface::Rest, who, &mut Vault::new(), command, &input)
        .map(|r| r.value)
        .map_err(|e| format!("{e:?}"))
}

// ---- what each surface shows ----------------------------------------------------------------

/// The commands one principal sees on each surface, as command ids (`model.command`).
#[derive(Default)]
struct Seen {
    cli: BTreeSet<String>,
    rest: BTreeSet<String>,
    mcp: BTreeSet<String>,
    /// What the OpenAPI document describes, plus the commands refused for everyone (see `seen`).
    openapi: BTreeSet<String>,
    /// Commands its module refuses for everyone that the OpenAPI document describes anyway. The
    /// document must leave them out (D95), so each one is a finding of its own.
    refused_described: BTreeSet<String>,
}

impl Seen {
    fn all(&self) -> [(&'static str, &BTreeSet<String>); 4] {
        [
            ("the command line", &self.cli),
            ("REST", &self.rest),
            ("MCP", &self.mcp),
            ("OpenAPI", &self.openapi),
        ]
    }
}

/// What `who` sees on the four surfaces. The command line prints `catalog(Cli)`, `GET
/// /api/commands` is `catalog(Rest)`, MCP is the real `tools/list` of the server (paged), and the
/// OpenAPI document is made as `obop openapi` makes it.
fn seen(app: &App, who: &Principal) -> Result<Seen, String> {
    let d = &app.dispatcher;
    let ids = |surface| -> BTreeSet<String> {
        d.catalog(surface, who).into_iter().map(|c| c.id).collect()
    };
    let rest = ids(Surface::Rest);
    // A command that its module refuses for everyone (`refuse_always`) answers with its refusal on
    // the command line, in REST and in MCP, and the OpenAPI document leaves it out on purpose
    // (D95). So the document is not asked to show it (it counts as described there), and a
    // document that does show it is a finding of its own: it must be absent.
    let mut openapi = openapi_commands(d, who);
    let refused: BTreeSet<String> = d
        .refused_for_everyone()
        .into_iter()
        .filter(|id| rest.contains(id))
        .collect();
    let refused_described: BTreeSet<String> = refused.intersection(&openapi).cloned().collect();
    openapi.extend(refused);
    Ok(Seen {
        cli: ids(Surface::Cli),
        rest,
        mcp: mcp_tools(d, who)?,
        openapi,
        refused_described,
    })
}

/// The command ids behind the tool names of MCP `tools/list`, over every page.
fn mcp_tools(d: &Dispatcher, who: &Principal) -> Result<BTreeSet<String>, String> {
    let mut session = obop_mcp::Session::new();
    let mut out = BTreeSet::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut request = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        if let Some(c) = &cursor {
            request["params"] = json!({"cursor": c});
        }
        let reply = match obop_mcp::handle_payload(d, who, &mut session, &request) {
            obop_mcp::Reply::Json(j) => j,
            obop_mcp::Reply::Accepted => return Err("MCP tools/list got no answer".into()),
        };
        let Some(tools) = reply["result"]["tools"].as_array() else {
            return Err(format!("MCP tools/list failed: {reply}"));
        };
        for t in tools {
            let name = t["name"].as_str().unwrap_or_default();
            // The meta tool describes the instance; it is not a command.
            if let Some(id) = names::from_mcp(name) {
                out.insert(id);
            }
        }
        match reply["result"]["nextCursor"].as_str() {
            Some(c) => cursor = Some(c.to_string()),
            None => return Ok(out),
        }
    }
}

/// The command ids of the POST operations `/api/{model}/{command}` of the OpenAPI document that
/// `obop openapi` would write for `who`: the models whose `list` the caller sees, then the
/// commands of the models without one.
fn openapi_commands(d: &Dispatcher, who: &Principal) -> BTreeSet<String> {
    let modules = d.meta(Surface::Rest, who);
    let mut doc = obop_http::openapi::instance(BASE, &modules);
    let others = d.commands_outside_meta(Surface::Rest, who);
    obop_http::openapi::describe_commands(&mut doc, &others);
    let Some(paths) = doc["paths"].as_object() else {
        return BTreeSet::new();
    };
    paths
        .iter()
        .filter(|(_, item)| item.get("post").is_some())
        .filter_map(|(path, _)| names::from_rest("POST", path))
        // `/api/auth/login` and the like are paths of the platform, not commands of a model.
        .filter(|id| {
            id.split_once('.')
                .is_some_and(|(model, _)| d.has_model(model))
        })
        .collect()
}

/// The modules the kit checks: the ones of the customer's build.
fn customer_modules(app: &App) -> impl Iterator<Item = &Module> {
    app.modules
        .iter()
        .filter(|m| m.meta.origin == Origin::Customer)
}

/// The commands a module declares, with the permission group of each, for the commands that are
/// on some surface (a command that is on none is switched off on purpose, D41).
fn declared(m: &Module) -> BTreeMap<String, &'static str> {
    let mut out = BTreeMap::new();
    for model in &m.models {
        for c in model.all_commands() {
            let s = c.surfaces;
            if s.rest || s.mcp || s.cli {
                out.insert(format!("{}.{}", model.name, c.name), c.permission_group);
            }
        }
    }
    out
}

// ---- surface parity -------------------------------------------------------------------------

/// The findings of the surface parity check over the modules of the customer's build in `app`;
/// empty when every command is on every surface. Each finding is one line that names the module
/// and the command.
///
/// Two things are checked for each customer module:
///
/// 1. A principal that holds every group sees every command the module declares on the command
///    line, in REST, in MCP and in the OpenAPI document. A command that is on none of them was
///    never registered (the module declared it and `register` did not bind it); a command that
///    is on some and not on others was registered with a partial set of surfaces.
/// 2. For each permission group the module uses, a principal that holds only that group sees the
///    same commands of the module on all four surfaces, so the four agree on who may call what.
pub fn surface_parity(app: &App) -> Vec<String> {
    parity(app, customer_modules(app))
}

/// The same check over the modules named by id, whoever wrote them: a customer's test of a module
/// of its own, or of a built-in one it builds on. An id that no module of the app has is a finding.
pub fn surface_parity_of(app: &App, ids: &[&str]) -> Vec<String> {
    let mut findings: Vec<String> = ids
        .iter()
        .filter(|id| !app.modules.iter().any(|m| m.id == **id))
        .map(|id| format!("module {id} is not a module of this app"))
        .collect();
    findings.extend(parity(
        app,
        app.modules.iter().filter(|m| ids.contains(&m.id.as_str())),
    ));
    findings
}

fn parity<'a>(app: &App, modules: impl Iterator<Item = &'a Module>) -> Vec<String> {
    let mut findings = Vec::new();
    for m in modules {
        let commands = declared(m);
        let models: BTreeSet<&str> = m.models.iter().map(|x| x.name).collect();
        let of_module = |set: &BTreeSet<String>| -> BTreeSet<String> {
            set.iter()
                .filter(|id| {
                    id.split_once('.')
                        .is_some_and(|(model, _)| models.contains(model))
                })
                .cloned()
                .collect()
        };
        // 1. Every declared command, for a caller that may use every group.
        let who = admin(app);
        match seen(app, &who) {
            Err(e) => findings.push(format!("module {}: {e}", m.id)),
            Ok(s) => {
                for id in of_module(&s.refused_described) {
                    findings.push(format!(
                        "module {}: {id} is refused for everyone, so the OpenAPI document must leave it out, and it describes it",
                        m.id
                    ));
                }
                for id in commands.keys() {
                    let on: Vec<&str> = s
                        .all()
                        .iter()
                        .filter(|(_, set)| set.contains(id))
                        .map(|(name, _)| *name)
                        .collect();
                    let off: Vec<&str> = s
                        .all()
                        .iter()
                        .filter(|(_, set)| !set.contains(id))
                        .map(|(name, _)| *name)
                        .collect();
                    if on.is_empty() {
                        findings.push(format!(
                            "module {}: {id} is declared but is on no surface: bind it in `register` (a command with no handler is not registered)",
                            m.id
                        ));
                    } else if !off.is_empty() {
                        findings.push(format!(
                            "module {}: {id} is on {} but not on {}: a command is on every surface or on none",
                            m.id,
                            on.join(", "),
                            off.join(", ")
                        ));
                    }
                }
            }
        }
        // 2. The same commands for a caller that holds one group only.
        let groups: BTreeSet<&str> = commands.values().copied().collect();
        for g in groups {
            let who = Principal::user("testkit-one-group", &[g]);
            match seen(app, &who) {
                Err(e) => findings.push(format!("module {}: {e}", m.id)),
                Ok(s) => {
                    let first = of_module(&s.cli);
                    for (name, set) in s.all() {
                        let set = of_module(set);
                        for id in first.symmetric_difference(&set) {
                            let (side, other) = if first.contains(id) {
                                ("the command line", name)
                            } else {
                                (name, "the command line")
                            };
                            findings.push(format!(
                                "module {}: for a caller that holds only {g}, {id} is on {side} but not on {other}",
                                m.id
                            ));
                        }
                    }
                }
            }
        }
    }
    findings.sort();
    findings.dedup();
    findings
}

/// Fail the test when [`surface_parity`] finds anything, printing every finding.
#[track_caller]
pub fn assert_surface_parity(app: &App) {
    report_surface_parity(surface_parity(app));
}

/// Fail the test when [`surface_parity_of`] finds anything.
#[track_caller]
pub fn assert_surface_parity_of(app: &App, ids: &[&str]) {
    report_surface_parity(surface_parity_of(app, ids));
}

#[track_caller]
fn report_surface_parity(findings: Vec<String>) {
    assert!(
        findings.is_empty(),
        "surface parity failed:\n  {}",
        findings.join("\n  ")
    );
}

// ---- route parity ---------------------------------------------------------------------------

/// A route of a module and the command it binds. The kit takes the pairs from the caller: a module
/// that has routes lists them next to its routes, so that the list and the routes are one place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteBinding {
    /// What names the route in a message (its id, or its verb and path).
    pub route: String,
    /// The command it calls, `model.command`.
    pub command: String,
}

impl RouteBinding {
    pub fn new(route: &str, command: &str) -> Self {
        Self {
            route: route.to_string(),
            command: command.to_string(),
        }
    }
}

/// The findings of the route parity check: a route that binds a command that does not exist, or
/// one that is not on the command line, REST, MCP and OpenAPI for a caller that holds every group.
pub fn route_parity(app: &App, routes: &[RouteBinding]) -> Vec<String> {
    let mut findings = Vec::new();
    let s = match seen(app, &admin(app)) {
        Ok(s) => s,
        Err(e) => return vec![e],
    };
    for r in routes {
        let on: Vec<&str> = s
            .all()
            .iter()
            .filter(|(_, set)| set.contains(&r.command))
            .map(|(name, _)| *name)
            .collect();
        let off: Vec<&str> = s
            .all()
            .iter()
            .filter(|(_, set)| !set.contains(&r.command))
            .map(|(name, _)| *name)
            .collect();
        if on.is_empty() {
            findings.push(format!(
                "route {} binds {}, which is not a command of this build",
                r.route, r.command
            ));
        } else if !off.is_empty() {
            findings.push(format!(
                "route {} binds {}, which is on {} but not on {}",
                r.route,
                r.command,
                on.join(", "),
                off.join(", ")
            ));
        }
    }
    findings
}

/// Fail the test when [`route_parity`] finds anything, printing every finding.
#[track_caller]
pub fn assert_route_parity(app: &App, routes: &[RouteBinding]) {
    let findings = route_parity(app, routes);
    assert!(
        findings.is_empty(),
        "route parity failed:\n  {}",
        findings.join("\n  ")
    );
}

// ---- the install gate -----------------------------------------------------------------------

/// What the install gate said about the modules of an app.
#[derive(Debug, Default)]
pub struct Gate {
    /// One line per violation, `module: path: problem`. The gate fails when there is one.
    pub failures: Vec<String>,
    /// One line per warning, `module: text`. A proprietary licence is one; it does not fail.
    pub warnings: Vec<String>,
}

impl Gate {
    /// Fail the test when the gate found a violation. The warnings are not an error.
    #[track_caller]
    pub fn assert_passes(&self) {
        assert!(
            self.failures.is_empty(),
            "the install gate failed:\n  {}",
            self.failures.join("\n  ")
        );
    }
}

/// The D41 install gate over every module of `app`, the built-in ones and the customer's, as
/// `obop modules check` runs it.
pub fn check_all_modules(app: &App) -> Gate {
    let mut gate = Gate::default();
    for m in &app.modules {
        for w in obop_registry::customer::warnings(m) {
            gate.warnings.push(format!("{}: {w}", m.id));
        }
        for v in obop_registry::check_module(m) {
            gate.failures
                .push(format!("{}: {}: {}", m.id, v.path, v.problem));
        }
    }
    gate
}

// ---- the source scan ------------------------------------------------------------------------

/// Names that a customer's code has no reason to spell: the tables obop keeps for itself (the
/// accounts, the keys, the sessions, the security log ...) and the model names it reserves. A
/// reserved name that a built-in module owns and that is an everyday word (`device`, the devices
/// of mobile apps) is left out: a field or a label of that name is common, and a customer
/// reaches that model through its commands like any other.
fn reserved_names() -> BTreeSet<&'static str> {
    obop_registry::INTERNAL_TABLES
        .iter()
        .chain(obop_registry::RESERVED_MODELS.iter())
        .filter(|n| !obop_registry::OWNED_RESERVED.iter().any(|(_, o)| o == *n))
        .copied()
        .collect()
}

/// Scan the `.rs` files under `dir` (normally a customer crate's `src`) for a string literal that
/// is the name of a table that obop keeps for itself. A customer module reaches its own data
/// through its models; a literal like `"auth_user"` handed to the store would reach the accounts
/// without going through a command, a group or the audit trail. The scan is textual: it reads
/// string literals and skips comments, it does not see a name built at run time, and a name in
/// test code is found too (a test has no reason to name the table either). Returns one line per
/// finding, `file:line: "name"`; empty when there is none. A directory that is missing or cannot
/// be read, a directory with no `.rs` file and a file that cannot be read are findings too, so
/// that a wrong path never passes having scanned nothing.
pub fn scan_sources(dir: &Path) -> Vec<String> {
    let names = reserved_names();
    let mut findings = Vec::new();
    let mut files = Vec::new();
    collect(dir, &mut files, &mut findings);
    files.sort();
    if files.is_empty() && findings.is_empty() {
        findings.push(format!("{}: no .rs file found to scan", dir.display()));
    }
    for file in files {
        let shown = file
            .strip_prefix(dir)
            .unwrap_or(&file)
            .display()
            .to_string();
        let text = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) => {
                findings.push(format!("{shown}: cannot be read ({e})"));
                continue;
            }
        };
        let mut in_block = false;
        for (n, line) in text.lines().enumerate() {
            for lit in literals(line, &mut in_block) {
                if names.contains(lit.as_str()) {
                    findings.push(format!("{shown}:{}: {lit:?}", n + 1));
                }
            }
        }
    }
    findings
}

/// Fail the test when [`scan_sources`] finds anything.
#[track_caller]
pub fn assert_sources_clean(dir: &Path) {
    let findings = scan_sources(dir);
    assert!(
        findings.is_empty(),
        "the source names a table of obop:\n  {}",
        findings.join("\n  ")
    );
}

fn collect(dir: &Path, out: &mut Vec<std::path::PathBuf>, problems: &mut Vec<String>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            problems.push(format!("{}: cannot be read ({e})", dir.display()));
            return;
        }
    };
    for e in entries.flatten() {
        let path = e.path();
        if path.is_dir() {
            collect(&path, out, problems);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

/// The contents of the string literals of one line of Rust, outside comments. `in_block` carries
/// an open `/* ... */` from line to line. Escapes are not interpreted (a name has none). A
/// character literal (`'"'`) is skipped, so its quote does not open a string, and a raw string
/// (`r#"..."#`) is read up to its own closing quote, so quotes inside it do not split it. A string
/// or raw string that goes on to the next line is not seen.
fn literals(line: &str, in_block: &mut bool) -> Vec<String> {
    let b: Vec<char> = line.chars().collect();
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if *in_block {
            if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                *in_block = false;
                i += 1;
            }
            i += 1;
            continue;
        }
        match b[i] {
            '/' if b.get(i + 1) == Some(&'/') => break,
            '/' if b.get(i + 1) == Some(&'*') => {
                *in_block = true;
                i += 2;
            }
            // A character literal: `'x'` or `'\x'` (any escape). Anything else with a `'` is a
            // lifetime or a label and has no closing quote.
            '\'' => {
                if b.get(i + 1) == Some(&'\\') {
                    match b[i + 2..].iter().position(|c| *c == '\'') {
                        Some(n) => i += n + 3,
                        None => i += 1,
                    }
                } else if b.get(i + 2) == Some(&'\'') {
                    i += 3;
                } else {
                    i += 1;
                }
            }
            // A raw string: `r"..."`, `r#"..."#`, `br#"..."#`. The `r` must start a token.
            'r' if (i == 0
                || !ident(b[i - 1])
                || (b[i - 1] == 'b' && (i < 2 || !ident(b[i - 2]))))
                && raw_start(&b, i).is_some() =>
            {
                let (hashes, from) = raw_start(&b, i).unwrap_or((0, i + 1));
                let close: Vec<char> = std::iter::once('"')
                    .chain(std::iter::repeat_n('#', hashes))
                    .collect();
                match (from..b.len()).find(|&j| b[j..].starts_with(&close)) {
                    Some(j) => {
                        out.push(b[from..j].iter().collect());
                        i = j + close.len();
                    }
                    None => break,
                }
            }
            '"' => {
                let mut j = i + 1;
                let mut text = String::new();
                while j < b.len() && b[j] != '"' {
                    if b[j] == '\\' {
                        j += 1;
                    }
                    if let Some(c) = b.get(j) {
                        text.push(*c);
                    }
                    j += 1;
                }
                if j < b.len() {
                    out.push(text);
                }
                i = j + 1;
            }
            _ => i += 1,
        }
    }
    out
}

/// For an `r` at `i`: the number of `#` after it and the index where the raw string's text starts,
/// when `r#*"` follows; `None` when the `r` is not the start of a raw string.
fn raw_start(b: &[char], i: usize) -> Option<(usize, usize)> {
    let mut j = i + 1;
    while b.get(j) == Some(&'#') {
        j += 1;
    }
    (b.get(j) == Some(&'"')).then_some((j - i - 1, j + 1))
}

// The kit's own tests are in `tests/testkit.rs`, which links the library as a customer's crate
// does.
// ---- the jobs of a module (D100 Decision 12) ------------------------------------------------

/// A job store and a runner for a test of a module's jobs: a SQLite job store in memory on a clock
/// that moves only when the test says so, attached to the app, the build's schedules declared as a
/// `scheduler` process declares them, and a runner with the `scheduler` and `workers` roles and
/// the build's handlers, as `obop serve --roles all` runs them. Nothing else is shared: each rig is
/// its own store. The runner stops when the rig is dropped.
pub struct JobRig {
    clock: std::sync::Arc<obop_jobs::ManualClock>,
    store: std::sync::Arc<dyn obop_jobs::JobStore>,
    runner: Option<obop_jobs::Runner>,
}

/// Start a [`JobRig`] for `app`. The clock starts at the real time of the call.
pub fn start_jobs(app: &App) -> Result<JobRig, String> {
    use obop_jobs::{Clock, ManualClock, Options, SqliteJobs, SystemClock};
    let clock = std::sync::Arc::new(ManualClock::new(SystemClock.now_ms()));
    let store: std::sync::Arc<dyn obop_jobs::JobStore> = std::sync::Arc::new(
        SqliteJobs::open_with(":memory:", Options::default().with_clock(clock.clone()))
            .map_err(|e| e.to_string())?,
    );
    app.jobs.attach(store.clone());
    crate::jobs_host::declare_schedules(app, &*store)?;
    let mut cfg = obop_jobs::RunnerConfig::new("testkit");
    cfg.max_concurrent = 2;
    cfg.poll = std::time::Duration::from_millis(20);
    cfg.schedule_tick = std::time::Duration::from_millis(20);
    let runner = obop_jobs::Runner::start(store.clone(), crate::jobs_host::handlers(app), cfg);
    Ok(JobRig {
        clock,
        store,
        runner: Some(runner),
    })
}

impl JobRig {
    /// The jobs handle of the module `module`, as its context has it.
    pub fn module(&self, module: &str) -> obop_native::ModuleJobs {
        obop_native::ModuleJobs::over(module, self.store.clone())
    }

    /// The rig's time, in milliseconds since the Unix epoch.
    pub fn now_ms(&self) -> u64 {
        use obop_jobs::Clock;
        self.clock.now_ms()
    }

    /// Move the rig's clock forward. Jobs and slots that come due are taken by the runner.
    pub fn advance(&self, by: std::time::Duration) {
        self.clock
            .advance_ms(u64::try_from(by.as_millis()).unwrap_or(u64::MAX));
    }

    /// Move the clock to the next slot of the schedule `id`, so that the runner fires it on time.
    /// Returns the slot.
    pub fn reach_next_slot(&self, id: &str) -> Result<u64, String> {
        let s = self
            .store
            .schedule(id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no schedule {id}"))?;
        let now = self.now_ms();
        if s.next_slot_ms > now {
            self.clock.advance_ms(s.next_slot_ms - now);
        }
        Ok(s.next_slot_ms)
    }

    /// Wait, in real time up to `timeout`, until a job of `kind` in `queue` has finished as done
    /// at or after `since_ms` (the rig's time, [`JobRig::now_ms`], read before the job was made
    /// due), and return the latest such job.
    pub fn wait_for_done(
        &self,
        queue: &str,
        kind: &str,
        since_ms: u64,
        timeout: std::time::Duration,
    ) -> Result<obop_native::Job, String> {
        let until = std::time::Instant::now() + timeout;
        loop {
            if let Some(j) = self
                .store
                .last_done(queue, kind)
                .map_err(|e| e.to_string())?
                && j.finished_ms >= since_ms
            {
                return Ok(j);
            }
            if std::time::Instant::now() >= until {
                let waiting: Vec<String> = self
                    .store
                    .jobs(None, Some(queue), 20)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .map(|j| format!("{} {} {:?} {}", j.id, j.kind, j.state, j.last_error))
                    .collect();
                return Err(format!(
                    "no job of {kind} in {queue} was done within {timeout:?}; the queue holds: {waiting:?}"
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Stop the runner, waiting up to five seconds for running handlers.
    pub fn stop(mut self) {
        if let Some(r) = self.runner.take() {
            r.shutdown(std::time::Duration::from_secs(5));
        }
    }
}

#[cfg(test)]
mod scan_tests {
    use super::literals;

    fn lits(line: &str) -> Vec<String> {
        literals(line, &mut false)
    }

    #[test]
    fn a_literal_is_read_and_a_comment_is_not() {
        assert_eq!(lits(r#"let a = "auth_user"; // "auth_key""#), ["auth_user"]);
        assert_eq!(lits(r#"f("x", "y")"#), ["x", "y"]);
        assert!(lits("// \"auth_user\"").is_empty());
    }

    #[test]
    fn a_block_comment_is_skipped_across_lines() {
        let mut open = false;
        assert!(literals("/* start \"auth_user\"", &mut open).is_empty());
        assert!(open);
        assert!(literals("still \"auth_user\" */ let x = 1;", &mut open).is_empty());
        assert!(!open);
        assert_eq!(literals("let a = \"b\";", &mut open), ["b"]);
    }

    #[test]
    fn an_escaped_quote_does_not_end_the_literal() {
        assert_eq!(lits(r#"let a = "a\"b";"#), ["a\"b"]);
    }

    #[test]
    fn a_character_literal_with_a_quote_does_not_open_a_string() {
        assert_eq!(
            lits(r#"let q = '"'; s.get("auth_user", q);"#),
            ["auth_user"]
        );
        assert_eq!(lits(r#"let q = '\''; f("x")"#), ["x"]);
        assert_eq!(lits(r#"fn f<'a>(x: &'a str) { g("y") }"#), ["y"]);
    }

    #[test]
    fn a_raw_string_is_read_whole_and_its_inner_quotes_do_not_split_it() {
        assert_eq!(
            lits(r##"let a = r#"x "auth_user" y"#;"##),
            [r#"x "auth_user" y"#]
        );
        assert_eq!(lits(r#"let a = r"auth_user";"#), ["auth_user"]);
        assert_eq!(lits(r##"let a = br#"auth_user"#;"##), ["auth_user"]);
        // A name that ends in `r` is not a raw string prefix.
        assert_eq!(lits(r#"fn bar("auth_user")"#), ["auth_user"]);
    }
}
