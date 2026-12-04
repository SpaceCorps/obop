//! D102 Decision 19 (RT1): a route that answers as its command says, through the whole program: the
//! real router, the real dispatcher, the real authenticator and service keys, on the memory, SQLite
//! and (with `OBOP_TEST_POSTGRES_URL`) PostgreSQL stores. The functions below are the acceptance
//! tests of the record; the golden strings are the bytes a caller must get.

use crate::app::App;
use crate::mfa_tests::{PW, post, token};
use crate::routes_tests::{Got, bearer, call};
use obop_auth::{Auth, AuthConfig};
use obop_commands::document::Document;
use obop_commands::{Authenticator, Store, Value};
use obop_http::HttpState;
use obop_http::mcp::McpConfig;
use obop_http::routes::{
    Bind, CorsMode, ErrorMap, KeyReader, Literal, Render, Route, RouteError, RouteTree, Verb,
};
use obop_registry::{CommandDef, FieldDef as F, FieldKind, ModelDef, Module};
use obop_types::DataClass;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;

// The routes are POST routes in these tests, except `rtd.getdoc`. A command that a module writes
// by hand counts as one that changes records (`command_facts` reads only the names get, list and
// search as reads), so the check at start refuses a GET route to it, unless the module registers it
// with `register_document_read` (a handler that only reads): see the tests of GET below.
const MODEL: &str = "rtd_account";
const GROUP: &str = "base.user";
const CONTRACT: &str = "rtd@1";
const EVIL: &str = "https://evil.example";

/// What the statement command writes. The key order is the contract's, not the alphabet's; the
/// amounts keep the scale the store holds (`1.50`, `0.1000`); a long exponent stays as written.
fn statement_text(name: &str, amount: &str, ratio: &str) -> String {
    format!(
        "{{\"ok\":true,\"name\":{},\"amount\":{amount},\"ratio\":{ratio},\"count\":3,\"big\":1e21,\"a\":[10.0,2e3]}}\n",
        serde_json::to_string(name).unwrap()
    )
}

fn the_module() -> Module {
    let f = |n: &'static str| F::new(n, "d", DataClass::None, false, GROUP);
    let model = ModelDef {
        name: MODEL,
        description: "an account of the test",
        read_group: GROUP,
        write_group: GROUP,
        access: None,
        fields: vec![
            f("name"),
            f("amount").decimal(12, 2),
            f("ratio").decimal(12, 4),
            f("note").kind(FieldKind::Text),
        ],
        commands: [
            "statement",
            "refuse",
            "echo",
            "crash",
            "bad_doc",
            "splitter",
            "badheader",
            "cached",
            "empty",
            "plain",
            "typed",
            "getdoc",
        ]
        .into_iter()
        .map(|c| CommandDef::new(c, "a command of the test", GROUP))
        .collect(),
        ext: Default::default(),
    };
    Module {
        id: "rtd".into(),
        name: "Documents".into(),
        models: vec![model],
        ..Module::default()
    }
}

fn text_of(input: &Value, key: &str) -> String {
    match input {
        Value::Map(m) => match m.get(key) {
            Some(Value::Text(t)) => t.clone(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// The commands. Each is a handler of the module under test; the one that reads a record reads it
/// from the store the test runs on.
fn register(app: &App) {
    let module = the_module();
    let d = &app.dispatcher;
    let store = app.store.clone();
    d.register_document(
        &module,
        MODEL,
        "statement",
        Box::new(move |input| {
            let id = text_of(input, "id");
            let field = |f: &str| match store.field(MODEL, &id, f) {
                Some(Value::Text(t)) => Ok(t),
                _ => Err(format!("ACCOUNT_NOT_FOUND: no account {id}")),
            };
            let body = statement_text(&field("name")?, &field("amount")?, &field("ratio")?);
            Ok(Document::new(200, &body)
                .header("ETag", "\"v7\"")
                .header("x-note", "kept as written")
                .into_value())
        }),
    );
    d.register_document(
        &module,
        MODEL,
        "refuse",
        Box::new(|input| {
            let code = text_of(input, "code");
            Err(format!("{code}: no account {}", text_of(input, "id")))
        }),
    );
    // Refuses with the caller's own text first, as a careless handler does.
    d.register_document(
        &module,
        MODEL,
        "echo",
        Box::new(|input| Err(text_of(input, "msg"))),
    );
    d.register_document(
        &module,
        MODEL,
        "crash",
        Box::new(|_| Err("the database fell over".to_string())),
    );
    d.register_document(
        &module,
        MODEL,
        "bad_doc",
        Box::new(|_| {
            Ok(Value::map([
                ("status", Value::Int(200)),
                ("bodie", Value::text("x")),
            ]))
        }),
    );
    d.register_document(
        &module,
        MODEL,
        "splitter",
        Box::new(|input| {
            // What a handler that copies a request header into a response header would write.
            let v = text_of(input, "v");
            Ok(Document::new(200, "{}").header("x-echo", &v).into_value())
        }),
    );
    d.register_document(
        &module,
        MODEL,
        "badheader",
        Box::new(|input| {
            let name = text_of(input, "name");
            Ok(Document::new(200, "{}").header(&name, "1").into_value())
        }),
    );
    d.register_document(
        &module,
        MODEL,
        "cached",
        Box::new(|input| {
            let status: u16 = text_of(input, "status").parse().unwrap_or(200);
            Ok(Document::new(status, "{}")
                .header("cache-control", "public, max-age=600")
                .into_value())
        }),
    );
    d.register_document(
        &module,
        MODEL,
        "empty",
        Box::new(|_| Ok(Document::new(204, "").header("x-gone", "yes").into_value())),
    );
    d.register(
        &module,
        MODEL,
        "plain",
        Box::new(|_| {
            Ok(Value::Map(BTreeMap::from([
                ("ratio".to_string(), Value::Num("1.50".into())),
                ("name".to_string(), Value::text("Zed")),
            ])))
        }),
    );
    d.register_document_read(
        &module,
        MODEL,
        "getdoc",
        Box::new(|_| {
            Ok(Document::new(200, "{\"ok\":true}\n")
                .header("x-empty", "")
                .into_value())
        }),
    );
    d.register_document(
        &module,
        MODEL,
        "typed",
        Box::new(|input| {
            let ct = text_of(input, "ct");
            Ok(Document::new(200, "<b>x</b>")
                .content_type(&ct)
                .into_value())
        }),
    );
}

fn maps() -> Vec<ErrorMap> {
    vec![
        ErrorMap::new(
            "ACCOUNT_NOT_FOUND",
            404,
            "{\"ok\":false,\"error\":\"ACCOUNT_NOT_FOUND\"}",
        ),
        ErrorMap::new(
            "INVALID_ID",
            400,
            "{\"ok\":false,\"error\":\"INVALID_ID\",\"message\":\"{message}\"}",
        )
        .header("x-reason", "id"),
        ErrorMap::any(500, "{\"ok\":false,\"error\":\"FAILED\"}"),
    ]
}

fn route(id: &str, path: &str, command: &str) -> Route {
    Route::new(id, CONTRACT, Verb::Post, path, command, GROUP).render(Render::Document)
}

fn tree() -> RouteTree {
    let mut statement = route(
        "rtd.statement",
        "/accounts/{id}/statement",
        "rtd_account.statement",
    )
    .bind(Bind::path("id", "id"));
    for m in maps() {
        statement = statement.on_error(m);
    }
    let mut refuse = route("rtd.refuse", "/refuse", "rtd_account.refuse")
        .bind(Bind::query("id", "id"))
        .bind(Bind::query("code", "code"));
    for m in maps() {
        refuse = refuse.on_error(m);
    }
    let mut echo = route("rtd.echo", "/echo", "rtd_account.echo").bind(Bind::query("msg", "msg"));
    for m in maps() {
        echo = echo.on_error(m);
    }
    let crash = route("rtd.crash", "/crash", "rtd_account.crash")
        .on_error(ErrorMap::any(500, "{\"ok\":false,\"error\":\"FAILED\"}"));
    let unmapped_crash = route("rtd.unmapped", "/unmapped", "rtd_account.crash");
    RouteTree::new("rtd", "rtd")
        .reader(KeyReader::bearer())
        .cors(CorsMode::Instance)
        .route(statement)
        .route(refuse)
        .route(echo)
        .route(crash)
        .route(unmapped_crash)
        .route(route("rtd.bad", "/bad", "rtd_account.bad_doc"))
        .route(
            route("rtd.splitter", "/splitter", "rtd_account.splitter").bind(Bind::query("v", "v")),
        )
        .route(
            route("rtd.badheader", "/badheader", "rtd_account.badheader")
                .bind(Bind::query("name", "name")),
        )
        .route(
            route("rtd.cached", "/cached", "rtd_account.cached")
                .bind(Bind::query("status", "status"))
                .cache("private, max-age=60"),
        )
        .route(route("rtd.empty", "/empty", "rtd_account.empty"))
        .route(
            Route::new(
                "rtd.getdoc",
                CONTRACT,
                Verb::Get,
                "/getdoc",
                "rtd_account.getdoc",
                GROUP,
            )
            .render(Render::Document),
        )
        .route(
            route("rtd.soft", "/soft", "rtd_account.refuse")
                .bind(Bind::query("id", "id"))
                .bind(Bind::query("code", "code"))
                .cache("public, max-age=600")
                .on_error(
                    ErrorMap::new("SOFT", 200, "{\"ok\":false}")
                        .header("cache-control", "public, max-age=600"),
                ),
        )
        .route(route("rtd.typed", "/typed", "rtd_account.typed").bind(Bind::query("ct", "ct")))
        .route(
            Route::new(
                "rtd.plain",
                CONTRACT,
                Verb::Post,
                "/plain",
                "rtd_account.plain",
                GROUP,
            )
            .render(Render::Raw),
        )
}

struct Rig {
    r: axum::Router,
    key: String,
    app: App,
}

fn rig_over(
    store: Store,
    trees: Vec<RouteTree>,
    rt: &tokio::runtime::Runtime,
) -> Result<Rig, RouteError> {
    let app = App::with_store(store);
    app.seed_demo();
    let auth = Arc::new(Auth::with_test_config(
        app.store.backend(),
        AuthConfig::insecure_dev(),
    ));
    auth.create_user("root", PW, &["platform.admin".to_string()])
        .unwrap();
    app.register_accounts(auth.clone() as Arc<dyn Authenticator>);
    register(&app);
    let state = HttpState::with_mcp(
        app.dispatcher.clone(),
        auth,
        McpConfig {
            allowed_origins: vec![],
            ..McpConfig::default()
        },
    );
    state.set_route_trees(trees)?;
    let r = obop_http::router(state, None);
    let key = rt.block_on(async {
        let root = token(&r, "root").await;
        let (s, b) = post(
            &r,
            Some(&root),
            "/api/service_account/add",
            json!({"id": "rtd-caller", "description": "a test", "groups": GROUP}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        let (s, b) = post(
            &r,
            Some(&root),
            "/api/service_key/issue",
            json!({"account": "rtd-caller", "days": 30, "label": "test", "contracts": CONTRACT}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        b["value"]["key"].as_str().unwrap().to_string()
    });
    Ok(Rig { r, key, app })
}

impl Rig {
    fn account(&self, name: &str, amount: &str, ratio: &str) -> String {
        self.app
            .store
            .insert(
                MODEL,
                BTreeMap::from([
                    ("name".to_string(), Value::text(name)),
                    ("amount".to_string(), Value::text(amount)),
                    ("ratio".to_string(), Value::text(ratio)),
                ]),
            )
            .unwrap()
    }

    /// A real GET, for the routes that are GET routes (`get` below sends POST).
    async fn read(&self, path: &str) -> Got {
        call(
            &self.r,
            "GET",
            path,
            &[("authorization", &bearer(&self.key))],
            None,
        )
        .await
    }

    async fn get(&self, path: &str) -> Got {
        call(
            &self.r,
            "POST",
            path,
            &[("authorization", &bearer(&self.key))],
            None,
        )
        .await
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// Each test runs on the memory store, on SQLite and, when `OBOP_TEST_POSTGRES_URL` is set, on a
/// scratch PostgreSQL database of its own.
fn each_store(f: impl Fn(&tokio::runtime::Runtime, Store)) {
    let rt = runtime();
    for url in ["memory:", "sqlite::memory:"] {
        f(&rt, Store::open(url).unwrap());
    }
    if let Some(db) = obop_storage::testing::TestDb::new() {
        f(&rt, Store::open(db.url()).unwrap());
    }
}

#[test]
fn the_postgres_leg_runs_when_it_is_configured() {
    let configured = std::env::var("OBOP_TEST_POSTGRES_URL").is_ok();
    assert_eq!(obop_storage::testing::TestDb::new().is_some(), configured);
}

#[test]
fn a_route_sends_the_status_headers_and_body_the_command_wrote_byte_for_byte() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        let id = g.account("Ada \"A\" \u{e5}", "1.50", "0.1000");
        rt.block_on(async {
            let got = g.get(&format!("/api/rtd/accounts/{id}/statement")).await;
            // The golden: the contract's key order, 1.50 and 0.1000 as stored, 1e21 and 10.0 as
            // written, the final line break, and the non-ASCII text as UTF-8 and not as \u escapes.
            assert_eq!(
                got.text,
                "{\"ok\":true,\"name\":\"Ada \\\"A\\\" \u{e5}\",\"amount\":1.50,\"ratio\":0.1000,\"count\":3,\"big\":1e21,\"a\":[10.0,2e3]}\n"
            );
            assert_eq!(got.status, 200);
            assert_eq!(got.header("content-type"), "application/json; charset=utf-8");
            assert_eq!(got.header("etag"), "\"v7\"");
            assert_eq!(got.header("x-note"), "kept as written");
            assert_eq!(got.header("x-obop-contract"), CONTRACT);
            assert_eq!(got.header("cache-control"), "no-store");
            assert_eq!(got.header("x-content-type-options"), "nosniff");
            assert_eq!(got.header("vary"), "authorization");
        });
    });
}

#[test]
fn the_answer_is_the_same_bytes_on_every_store_and_every_call() {
    // The golden of the test above is one string; this pins that no store changes it and that two
    // calls give the same bytes.
    let seen = std::cell::RefCell::new(Vec::<String>::new());
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        let id = g.account("Ada", "10.10", "2.0000");
        rt.block_on(async {
            let path = format!("/api/rtd/accounts/{id}/statement");
            let a = g.get(&path).await;
            let b = g.get(&path).await;
            assert_eq!(a.text, b.text);
            assert_eq!(a.text, statement_text("Ada", "10.10", "2.0000"));
            assert!(a.text.contains("\"amount\":10.10,\"ratio\":2.0000"));
            seen.borrow_mut().push(a.text);
        });
    });
    let seen = seen.into_inner();
    assert!(seen.len() >= 2 && seen.windows(2).all(|w| w[0] == w[1]));
}

#[test]
fn a_refusal_the_route_maps_is_answered_with_the_status_and_body_it_chose() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        rt.block_on(async {
            // The handler refuses `ACCOUNT_NOT_FOUND: no account ...`: 404 and the contract's body.
            let got = g.get("/api/rtd/accounts/missing/statement").await;
            assert_eq!(got.status, 404);
            assert_eq!(got.text, "{\"ok\":false,\"error\":\"ACCOUNT_NOT_FOUND\"}");
            assert_eq!(
                got.header("content-type"),
                "application/json; charset=utf-8"
            );
            assert_eq!(got.header("x-obop-contract"), CONTRACT);
            assert_eq!(got.header("cache-control"), "no-store");

            // `{message}` is the text after the code, escaped for the inside of a JSON string.
            let got = g.get("/api/rtd/refuse?code=INVALID_ID&id=a%22b%5Cc").await;
            assert_eq!(got.status, 400);
            assert_eq!(got.header("x-reason"), "id");
            assert_eq!(
                got.text,
                "{\"ok\":false,\"error\":\"INVALID_ID\",\"message\":\"no account a\\\"b\\\\c\"}"
            );
            assert!(got.json()["message"].is_string());

            // A refusal with no code of its own, and a code the route does not map, take `*`.
            let got = g.get("/api/rtd/crash").await;
            assert_eq!(got.status, 500);
            assert_eq!(got.text, "{\"ok\":false,\"error\":\"FAILED\"}");
            let got = g.get("/api/rtd/refuse?code=SOMETHING_ELSE&id=1").await;
            assert_eq!(got.status, 500);
            assert_eq!(got.text, "{\"ok\":false,\"error\":\"FAILED\"}");
        });
    });
}

#[test]
fn a_refusal_the_route_does_not_map_keeps_obops_own_answer() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        rt.block_on(async {
            let got = g.get("/api/rtd/unmapped").await;
            assert_eq!(got.status, 400);
            assert_eq!(got.json(), json!({"error": "the database fell over"}));
            assert_eq!(got.header("cache-control"), "no-store");
            // A key that does not open the route is obop's answer, whatever the maps say.
            let got = call(&g.r, "POST", "/api/rtd/crash", &[], None).await;
            assert_eq!(got.status, 401);
            let got = call(
                &g.r,
                "POST",
                "/api/rtd/crash",
                &[("authorization", "Bearer obop_svc_nothing")],
                None,
            )
            .await;
            assert_eq!(got.status, 401);
        });
    });
}

#[test]
fn a_caller_cannot_choose_the_answer_of_its_own_request_by_writing_a_code() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        rt.block_on(async {
            // The handler refuses with the text the caller sent. The caller writes the code of the
            // 404 map; it gets the catch-all, as any refusal that no map answers does.
            for msg in [
                "ACCOUNT_NOT_FOUND%3A%20no%20such",
                "account_not_found%3A%20no%20such",
                "Account_Not_Found%3A%20x",
            ] {
                let got = g.get(&format!("/api/rtd/echo?msg={msg}")).await;
                assert_eq!(got.status, 500, "{msg}: {}", got.text);
                assert_eq!(got.text, "{\"ok\":false,\"error\":\"FAILED\"}");
            }
            // Text of the caller that is not a code of a map is the catch-all too.
            let got = g.get("/api/rtd/echo?msg=hello").await;
            assert_eq!(got.status, 500);
            // The route's own handler writing the code is not forged: 404.
            let got = g.get("/api/rtd/refuse?code=ACCOUNT_NOT_FOUND&id=1").await;
            assert_eq!(got.status, 404);
        });
    });
}

#[test]
fn a_command_that_answers_something_else_is_a_500_and_nothing_of_it_is_sent() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        rt.block_on(async {
            let got = g.get("/api/rtd/bad").await;
            assert_eq!(got.status, 500);
            assert_eq!(got.json()["code"], "route_shape");
            assert_eq!(got.header("x-obop-contract"), CONTRACT);
        });
    });
}

#[test]
fn a_header_that_breaks_the_connection_or_smuggles_a_response_is_never_sent() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        rt.block_on(async {
            // A value with a line break (a handler that echoes a request header into a response
            // header): the whole document is refused, and neither line is sent.
            for v in [
                "a%0d%0aSet-Cookie:%20sid%3D1",
                "a%0aX-Injected:%201",
                "a%0d%0a%0d%0a%3Chtml%3E",
            ] {
                let got = g.get(&format!("/api/rtd/splitter?v={v}")).await;
                assert_eq!(got.status, 500, "{v}");
                assert!(!got.has("set-cookie") && !got.has("x-injected"), "{v}");
                assert!(!got.text.contains("html"), "{v}");
            }
            // A value without one is sent as written.
            let got = g.get("/api/rtd/splitter?v=one%20line").await;
            assert_eq!(got.status, 200);
            assert_eq!(got.header("x-echo"), "one line");
            // Names a command may not set.
            for n in [
                "connection",
                "transfer-encoding",
                "content-length",
                "upgrade",
                "set-cookie",
                "host",
                "te",
                "trailer",
                "keep-alive",
                "proxy-authenticate",
            ] {
                let got = g.get(&format!("/api/rtd/badheader?name={n}")).await;
                assert_eq!(got.status, 500, "{n}");
                // The 500 is built by the server, which may add `content-length` itself.
                assert!(n == "content-length" || !got.has(n), "{n}");
                assert_eq!(got.json()["code"], "route_shape", "{n}");
            }
        });
    });
}

#[test]
fn a_command_cannot_override_the_headers_obop_sets_on_an_answer() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        rt.block_on(async {
            for n in [
                "access-control-allow-origin",
                "access-control-allow-credentials",
                "vary",
                "x-obop-contract",
                "x-content-type-options",
                "content-security-policy",
                "strict-transport-security",
                "x-frame-options",
                "referrer-policy",
                "cross-origin-resource-policy",
                "clear-site-data",
                "service-worker-allowed",
            ] {
                let got = g.get(&format!("/api/rtd/badheader?name={n}")).await;
                assert_eq!(got.status, 500, "{n}");
                assert_eq!(got.header("x-obop-contract"), CONTRACT);
                assert!(!got.has("access-control-allow-origin"), "{n}");
                assert!(!got.has("content-security-policy"), "{n}");
            }
            // What obop sets stays what obop set, on a good answer too: this tree is `Instance`,
            // and an origin the instance does not allow gets no cross-origin answer.
            let got = call(
                &g.r,
                "POST",
                "/api/rtd/empty",
                &[("authorization", &bearer(&g.key)), ("origin", EVIL)],
                None,
            )
            .await;
            assert_eq!(got.status, 204);
            assert!(!got.has("access-control-allow-origin"));
            assert_eq!(got.header("x-obop-contract"), CONTRACT);
            assert_eq!(got.header("x-content-type-options"), "nosniff");
        });
    });
}

#[test]
fn a_content_type_that_a_browser_would_run_is_refused() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        rt.block_on(async {
            for ct in [
                "text%2Fhtml",
                "text%2Fhtml%3B%20charset%3Dutf-8",
                "image%2Fsvg%2Bxml",
                "application%2Fxml",
                "text%2Fjavascript",
                "application%2Fjson%3B%20charset%3Dlatin1",
            ] {
                let got = g.get(&format!("/api/rtd/typed?ct={ct}")).await;
                assert_eq!(got.status, 500, "{ct}");
                assert!(!got.text.contains("<b>"), "{ct}");
            }
            for (ct, sent) in [
                ("text%2Fplain", "text/plain"),
                ("text%2Fcsv%3B%20charset%3Dutf-8", "text/csv; charset=utf-8"),
                ("application%2Fproblem%2Bjson", "application/problem+json"),
            ] {
                let got = g.get(&format!("/api/rtd/typed?ct={ct}")).await;
                assert_eq!(got.status, 200, "{ct}");
                assert_eq!(got.header("content-type"), sent);
                assert_eq!(got.header("x-content-type-options"), "nosniff");
            }
        });
    });
}

#[test]
fn a_command_cache_rule_holds_for_a_success_and_never_for_an_error() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        rt.block_on(async {
            // The command's own rule beats the route's, on a 2xx.
            let got = g.get("/api/rtd/cached?status=200").await;
            assert_eq!(got.status, 200);
            assert_eq!(got.header("cache-control"), "public, max-age=600");
            // On a 4xx or 5xx the answer says no-store, whatever the command wrote.
            for s in ["400", "404", "429", "500", "503"] {
                let got = g.get(&format!("/api/rtd/cached?status={s}")).await;
                assert_eq!(got.status.to_string(), s);
                assert_eq!(got.header("cache-control"), "no-store", "{s}");
            }
            // No rule from the command: the route's own, on a success.
            let got = g.get("/api/rtd/empty").await;
            assert_eq!(got.status, 204);
            assert_eq!(got.header("cache-control"), "no-store");
        });
    });
}

#[test]
fn a_document_route_may_be_a_get_route_when_its_command_only_reads() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        rt.block_on(async {
            let got = g.read("/api/rtd/getdoc").await;
            assert_eq!(got.status, 200);
            assert_eq!(got.text, "{\"ok\":true}\n");
            // A header with no value is sent as it is.
            assert!(got.has("x-empty"));
            assert_eq!(got.header("x-empty"), "");
            assert_eq!(got.header("x-obop-contract"), CONTRACT);
        });
        // A document command that is not registered as a read still counts as one that changes
        // records, so a GET route to it does not start (the rule for every command by name).
        let got = rig_over(
            Store::open("memory:").unwrap(),
            vec![
                RouteTree::new("rtd", "rtd")
                    .reader(KeyReader::bearer())
                    .route(
                        Route::new(
                            "rtd.g",
                            CONTRACT,
                            Verb::Get,
                            "/g",
                            "rtd_account.empty",
                            GROUP,
                        )
                        .render(Render::Document),
                    ),
            ],
            rt,
        );
        let why = got.err().expect("a GET to a writing command is refused").0;
        assert!(why.contains("changes records"), "{why}");
    });
}

#[test]
fn a_mapped_refusal_with_a_2xx_is_never_stored_by_a_shared_cache() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        rt.block_on(async {
            let got = g.get("/api/rtd/soft?code=SOFT&id=1").await;
            assert_eq!(got.status, 200);
            assert_eq!(got.text, "{\"ok\":false}");
            assert_eq!(got.header("cache-control"), "no-store");
        });
    });
}

#[test]
fn a_204_has_no_body_and_no_content_type() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        rt.block_on(async {
            let got = g.get("/api/rtd/empty").await;
            assert_eq!(got.status, 204);
            assert_eq!(got.text, "");
            assert_eq!(got.header("x-gone"), "yes");
            assert!(!got.has("content-type"));
        });
    });
}

#[test]
fn the_default_render_is_unchanged() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        rt.block_on(async {
            // `Render::Raw` still wraps the answer, sorts the keys and prints 1.50 as 1.5.
            let got = g.get("/api/rtd/plain").await;
            assert_eq!(got.status, 200);
            assert_eq!(got.text, "{\"value\":{\"name\":\"Zed\",\"ratio\":1.5}}");
            assert!(!got.has("x-content-type-options"));
            // The same command is an ordinary command on the generic route: a plain map.
            let (s, b) = post(&g.r, Some(&g.key), "/api/rtd_account/plain", json!({})).await;
            // A contract key is refused on the generic route (D102 Decision 5), as before.
            assert_ne!(s, 200, "{b}");
        });
        // And called as a command (the CLI and MCP surfaces use the same dispatcher), the document
        // command answers its map and nothing else.
        let id = g.account("Ada", "1.50", "0.1000");
        let p = obop_commands::Principal::user("root", &[GROUP]);
        let mut vault = obop_commands::Vault::new();
        let out = g
            .app
            .dispatcher
            .call(
                obop_commands::Surface::Cli,
                &p,
                &mut vault,
                "rtd_account.statement",
                &Value::map([("id", Value::text(&id))]),
            )
            .unwrap();
        let doc = Document::from_value(&out.value).unwrap();
        assert_eq!(doc.status, 200);
        assert_eq!(doc.body, statement_text("Ada", "1.50", "0.1000"));
    });
}

#[test]
fn a_route_that_is_set_up_wrongly_stops_the_start() {
    let rt = runtime();
    let attempt = |route: Route| {
        rig_over(
            Store::new(),
            vec![RouteTree::new("rtd", "rtd").route(route)],
            &rt,
        )
        .err()
        .map(|e| e.0)
    };
    // An error map without Render::Document has nothing to be answered in.
    let why = attempt(
        Route::new("a", CONTRACT, Verb::Post, "/a", "rtd_account.plain", GROUP)
            .on_error(ErrorMap::any(500, "{}")),
    )
    .unwrap();
    assert!(why.contains("Render::Document"), "{why}");
    // The command chooses the status.
    let why = attempt(route("a", "/a", "rtd_account.empty").ok_status(201)).unwrap();
    assert!(why.contains("ok_status"), "{why}");
    // Two maps for one code; a status outside 200 to 599; a header a command may not set; a body
    // with {message} and a type that is not JSON; a code that is not a word.
    let bad = |m: ErrorMap| attempt(route("a", "/a", "rtd_account.empty").on_error(m));
    assert!(
        attempt(
            route("a", "/a", "rtd_account.empty")
                .on_error(ErrorMap::new("X", 400, "{}"))
                .on_error(ErrorMap::new("X", 404, "{}"))
        )
        .unwrap()
        .contains("two error maps")
    );
    assert!(bad(ErrorMap::new("X", 99, "{}")).is_some());
    assert!(bad(ErrorMap::new("X", 700, "{}")).is_some());
    assert!(bad(ErrorMap::new("X", 400, "{}").header("set-cookie", "a=b")).is_some());
    assert!(bad(ErrorMap::new("X", 400, "{}").header("x-a", "a\r\nb")).is_some());
    assert!(bad(ErrorMap::new("X", 400, "{}").content_type("text/html")).is_some());
    assert!(
        bad(ErrorMap::new("X", 400, "{\"m\":\"{message}\"}").content_type("text/plain")).is_some()
    );
    assert!(bad(ErrorMap::new("a b", 400, "{}")).is_some());
    assert!(bad(ErrorMap::new("", 400, "{}")).is_some());
    assert!(bad(ErrorMap::new("X", 204, "not empty")).is_some());
    // Render::Document needs a command that answers as a document, and such a command needs
    // Render::Document.
    let why = attempt(route("a", "/a", "rtd_account.plain")).unwrap();
    assert!(why.contains("register_document"), "{why}");
    let why = attempt(
        Route::new("a", CONTRACT, Verb::Post, "/a", "rtd_account.empty", GROUP).render(Render::Raw),
    )
    .unwrap();
    assert!(why.contains("Render::Document"), "{why}");
    // A good one starts.
    assert!(bad(ErrorMap::new("X", 400, "{\"m\":\"{message}\"}")).is_none());
}

#[test]
fn the_output_gate_gives_a_document_to_a_person_and_never_to_an_agent() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![tree()], rt).unwrap();
        let id = g.account("Ada", "1.50", "0.1000");
        let input = Value::map([("id", Value::text(&id))]);
        let call = |p: &obop_commands::Principal, command: &str| {
            let mut vault = obop_commands::Vault::new();
            g.app
                .dispatcher
                .call(obop_commands::Surface::Mcp, p, &mut vault, command, &input)
                .map(|r| r.value)
        };
        // A person is given the document whole, the body as written.
        let person = obop_commands::Principal::user("root", &[GROUP]);
        let doc = Document::from_value(&call(&person, "rtd_account.statement").unwrap()).unwrap();
        assert_eq!(doc.body, statement_text("Ada", "1.50", "0.1000"));
        // An agent is shaped by the fields of the model, which hold none of the document's keys:
        // it is given nothing of the body.
        let agent = obop_commands::Principal::agent("bot", &[GROUP], &[GROUP]);
        if let Ok(v) = call(&agent, "rtd_account.statement") {
            assert!(!format!("{v:?}").contains("Ada"), "{v:?}");
            assert!(Document::from_value(&v).is_err(), "{v:?}");
        }
        // A command that is a document command but answers a map that is not one is shaped like
        // any other: its keys that the model does not declare are withheld.
        let v = call(&person, "rtd_account.bad_doc").unwrap();
        assert_eq!(v, Value::map([]));
        // A map of the document's own four keys that breaks a rule (a header it may not set) is
        // left whole, so that the route can name the rule in its log: it is never sent.
        let bad_header = Value::map([("name", Value::text("set-cookie"))]);
        let mut vault = obop_commands::Vault::new();
        let v = g
            .app
            .dispatcher
            .call(
                obop_commands::Surface::Cli,
                &person,
                &mut vault,
                "rtd_account.badheader",
                &bad_header,
            )
            .unwrap()
            .value;
        let why = Document::from_value(&v).unwrap_err().0;
        assert!(why.contains("set-cookie"), "{why}");
    });
}

/// The routes of a contract whose headers are fixed to the byte (D102 Decision 20): one literal list
/// for the tree, no header of obop's own, and the same documents and maps as above.
fn literal_tree() -> RouteTree {
    let mut statement = route(
        "rtd.statement",
        "/accounts/{id}/statement",
        "rtd_account.statement",
    )
    .bind(Bind::path("id", "id"));
    for m in maps() {
        statement = statement.on_error(m);
    }
    RouteTree::new("rtd", "rtd")
        .reader(KeyReader::bearer())
        .literal(
            Literal::new()
                .header("Cache-Control", "no-store")
                .header("Access-Control-Allow-Origin", "*")
                .header("X-Contract", "rtd"),
        )
        .obop_headers(false)
        .route(statement)
        .route(
            route("rtd.cached", "/cached", "rtd_account.cached")
                .bind(Bind::query("status", "status")),
        )
}

/// A list cannot take the `nosniff` off a document (Decision 19): a pair of that name on the list
/// does not replace it, on a success or on a refusal the route maps.
#[test]
fn a_literal_list_cannot_remove_the_nosniff_of_a_document() {
    each_store(|rt, store| {
        let mut tree = literal_tree();
        tree.literal = Some(
            Literal::new()
                .header("Access-Control-Allow-Origin", "*")
                .header("X-Content-Type-Options", ""),
        );
        let g = rig_over(store, vec![tree], rt).unwrap();
        let id = g.account("Ada", "1.50", "0.1000");
        rt.block_on(async {
            let ok = g.get(&format!("/api/rtd/accounts/{id}/statement")).await;
            assert_eq!(ok.status, 200, "{}", ok.text);
            assert_eq!(ok.header("x-content-type-options"), "nosniff");
            let nf = g.get("/api/rtd/accounts/missing/statement").await;
            assert_eq!(nf.status, 404);
            assert_eq!(nf.header("access-control-allow-origin"), "*");
        });
    });
}

#[test]
fn a_literal_policy_gives_a_document_exactly_the_headers_the_command_and_the_list_say() {
    each_store(|rt, store| {
        let g = rig_over(store, vec![literal_tree()], rt).unwrap();
        let id = g.account("Ada", "1.50", "0.1000");
        rt.block_on(async {
            let names = |got: &Got| {
                got.h
                    .keys()
                    .map(|k| k.as_str().to_string())
                    .collect::<std::collections::BTreeSet<_>>()
            };
            let ok = g.get(&format!("/api/rtd/accounts/{id}/statement")).await;
            assert_eq!(ok.status, 200, "{}", ok.text);
            // The body is the command's, byte for byte, as without a list.
            assert_eq!(ok.text, statement_text("Ada", "1.50", "0.1000"));
            // The command's own headers (`etag`, `x-note`), the list, the answer's own framing and
            // the `nosniff` of every document: nothing else (no Vary, no X-Obop-*).
            let want: std::collections::BTreeSet<String> = [
                "content-type",
                "content-length",
                "etag",
                "x-note",
                "x-content-type-options",
                "cache-control",
                "access-control-allow-origin",
                "x-contract",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
            assert_eq!(names(&ok), want);
            assert_eq!(ok.header("cache-control"), "no-store");
            assert_eq!(ok.header("access-control-allow-origin"), "*");
            assert_eq!(ok.header("x-contract"), "rtd");
            // A list that says `Cache-Control` outranks the command's own rule on a success.
            let cached = g.get("/api/rtd/cached?status=200").await;
            assert_eq!(cached.status, 200);
            assert_eq!(cached.header("cache-control"), "no-store");
            // A refusal the route maps carries the list as well.
            let nf = g.get("/api/rtd/accounts/missing/statement").await;
            assert_eq!(nf.status, 404);
            assert_eq!(nf.text, "{\"ok\":false,\"error\":\"ACCOUNT_NOT_FOUND\"}");
            assert_eq!(nf.header("access-control-allow-origin"), "*");
            assert_eq!(nf.header("x-contract"), "rtd");
            assert!(!nf.has("x-obop-contract") && !nf.has("vary"));
        });
    });
}
