//! D102 part 2, package R1 (module route trees) through the whole program: the real router, the
//! real dispatcher with the stock modules, the real authenticator and service keys. Named
//! acceptance tests are the functions below.

use crate::app::App;
use crate::mfa_tests::{PW, post, token};
use axum::body::Body;
use axum::http::{HeaderMap, Request};
use http_body_util::BodyExt;
use obop_auth::{Auth, AuthConfig};
use obop_commands::Authenticator;
use obop_http::HttpState;
use obop_http::mcp::McpConfig;
use obop_http::routes::{
    Bind, CorsMode, Credential, KeyReader, OBOP_FIRST_SEGMENTS, Out, Render, Route, RouteError,
    RouteTree, Verb, validate,
};
use serde_json::{Value as J, json};
use std::sync::Arc;
use tower::ServiceExt;

const APP: &str = "https://app.example.com";
const EVIL: &str = "https://evil.example";

struct Rig {
    r: axum::Router,
    state: Arc<HttpState>,
    app: App,
}

fn make_app() -> (App, Arc<Auth>) {
    let app = App::new();
    app.seed_demo();
    let auth = Arc::new(Auth::with_test_config(
        app.store.backend(),
        AuthConfig::insecure_dev(),
    ));
    for (name, groups) in [("root", vec!["platform.admin"]), ("ada", vec!["base.user"])] {
        auth.create_user(
            name,
            PW,
            &groups.into_iter().map(String::from).collect::<Vec<_>>(),
        )
        .unwrap();
    }
    app.register_accounts(auth.clone() as Arc<dyn Authenticator>);
    (app, auth)
}

/// The server with these trees, and these browser origins on the instance's own list (D68).
fn build(trees: Vec<RouteTree>, origins: &[&str]) -> Result<Rig, RouteError> {
    let (app, auth) = make_app();
    let state = HttpState::with_mcp(
        app.dispatcher.clone(),
        auth,
        McpConfig {
            allowed_origins: origins.iter().map(|s| s.to_string()).collect(),
            ..McpConfig::default()
        },
    );
    state.set_route_trees(trees)?;
    let r = obop_http::router(state.clone(), None);
    Ok(Rig { r, state, app })
}

/// The same server without any tree, for what must not change when there is one.
fn build_plain(origins: &[&str]) -> Rig {
    let (app, auth) = make_app();
    let state = HttpState::with_mcp(
        app.dispatcher.clone(),
        auth,
        McpConfig {
            allowed_origins: origins.iter().map(|s| s.to_string()).collect(),
            ..McpConfig::default()
        },
    );
    let r = obop_http::router(state.clone(), None);
    Rig { r, state, app }
}

pub(crate) struct Got {
    pub(crate) status: u16,
    pub(crate) h: HeaderMap,
    pub(crate) text: String,
}

impl Got {
    pub(crate) fn json(&self) -> J {
        serde_json::from_str(&self.text).unwrap_or(J::Null)
    }
    pub(crate) fn header(&self, name: &str) -> String {
        self.h
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    }
    pub(crate) fn has(&self, name: &str) -> bool {
        self.h.contains_key(name)
    }
    pub(crate) fn all(&self, name: &str) -> String {
        self.h
            .get_all(name)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub(crate) async fn call(
    r: &axum::Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Got {
    let mut req = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = r
        .clone()
        .oneshot(
            req.body(Body::from(body.unwrap_or("").to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let h = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    Got {
        status,
        h,
        text: String::from_utf8_lossy(&bytes).to_string(),
    }
}

/// The fields a caller put in an input, without the ones the dispatcher adds (`_actor`, ...).
fn user_fields(v: J) -> J {
    match v {
        J::Object(m) => J::Object(m.into_iter().filter(|(k, _)| !k.starts_with('_')).collect()),
        other => other,
    }
}

pub(crate) fn bearer(key: &str) -> String {
    format!("Bearer {key}")
}

/// A service account with `groups` and one key scoped to `contracts` (comma separated; empty for a
/// core key), made by `root` over REST. Returns the key.
async fn key_for(g: &Rig, root: &str, name: &str, groups: &str, contracts: &str) -> String {
    let (s, b) = post(
        &g.r,
        Some(root),
        "/api/service_account/add",
        json!({"id": name, "description": "a test", "groups": groups}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let (s, b) = post(
        &g.r,
        Some(root),
        "/api/service_key/issue",
        json!({"account": name, "days": 30, "label": "test", "contracts": contracts}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    b["value"]["key"].as_str().unwrap().to_string()
}

fn people() -> Vec<Out> {
    vec![Out::same("id"), Out::new("title", "name")]
}

/// The tree most tests use: parties under `/api/par/`, with the longest prefix of a model name
/// (`party`) on purpose.
fn parties() -> RouteTree {
    RouteTree::new("parties", "par")
        .route(
            Route::new(
                "par.list",
                "parties@1",
                Verb::Get,
                "/parties",
                "party.search",
                "base.user",
            )
            .bind(Bind::query("limit", "limit").int().default_to(json!(50)))
            .render(Render::Rows {
                fields: people(),
                wrap: Some("items".into()),
                total: Some("total".into()),
                carry: vec![],
            }),
        )
        .route(
            Route::new(
                "par.get",
                "parties@1",
                Verb::Get,
                "/parties/{id}",
                "party.get",
                "base.user",
            )
            .bind(Bind::path("id", "id"))
            .render(Render::Record(people())),
        )
        .route(
            Route::new(
                "par.rename",
                "parties@1",
                Verb::Put,
                "/parties/{id}",
                "party.update",
                "base.user",
            )
            .bind(Bind::path("id", "id"))
            .bind(Bind::body("name", "title").required())
            .render(Render::Record(people())),
        )
        .route(
            Route::new(
                "par.create",
                "parties@1",
                Verb::Post,
                "/parties",
                "party.create",
                "base.user",
            )
            .bind(Bind::body("name", "title").required())
            .render(Render::Record(people()))
            .ok_status(201),
        )
}

/// A route that lists one party, for the tests of what comes around the call.
fn one(id: &str, mode: Option<CorsMode>) -> Route {
    let r = Route::new(
        id,
        "web@1",
        Verb::Get,
        &format!("/{}", id.replace('.', "-")),
        "party.search",
        "base.user",
    )
    .bind(Bind::fixed("limit", json!(1)))
    .render(Render::Rows {
        fields: vec![Out::same("id")],
        wrap: None,
        total: None,
        carry: vec![],
    });
    match mode {
        Some(m) => r.cors(m),
        None => r,
    }
}

/// Routes of the three CORS modes, and one that carries a header of its own.
fn browser() -> RouteTree {
    RouteTree::new("web", "web")
        .route(one("web.none", Some(CorsMode::None)))
        .route(one("web.inst", Some(CorsMode::Instance)))
        .route(one("web.open", Some(CorsMode::Open)))
        .route(
            Route::new(
                "web.put",
                "web@1",
                Verb::Put,
                "/open-put",
                "party.update",
                "base.user",
            )
            .bind(Bind::body("id", "id").required())
            .bind(Bind::body("name", "title"))
            .bind(Bind::header("note", "x-note"))
            .allow_header("x-note")
            .cors(CorsMode::Open),
        )
}

fn refusal(trees: Vec<RouteTree>, d: &obop_commands::Dispatcher) -> String {
    validate(&trees, d).unwrap_err().0
}

// ---- the order the router gives -------------------------------------------------------------

/// Decision 12 stands on this and is not trusted until it passes: the router takes a static
/// segment before a parameter, so `/api/par/...` goes to the tree and `/api/<model>/<command>`
/// still goes to the command route, also for a model whose name starts like the prefix (`party`).
#[tokio::test]
async fn static_prefix_beats_the_command_route() {
    let g = build(vec![parties()], &[]).unwrap();
    let root = token(&g.r, "root").await;
    let key = key_for(&g, &root, "reports", "base.user", "parties@1").await;
    let auth = bearer(&key);
    let a = call(
        &g.r,
        "GET",
        "/api/par/parties",
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(a.status, 200, "{}", a.text);
    assert_eq!(a.header("x-obop-contract"), "parties@1");
    assert!(
        a.json()["items"].is_array() && a.json()["total"].as_u64().unwrap() > 0,
        "{}",
        a.text
    );
    // The command route is untouched, for a person and for the model that starts like the prefix.
    let (s, b) = post(&g.r, Some(&root), "/api/party/search", json!({"limit": 1})).await;
    assert_eq!(s, 200, "{b}");
    assert!(b["value"]["rows"].is_array(), "{b}");
    let (s, _) = post(&g.r, Some(&root), "/api/product/list", json!({})).await;
    assert_eq!(s, 200);
    // Both ways round, with the prefix itself and with the path right under it.
    assert_eq!(
        call(&g.r, "GET", "/api/par", &[("authorization", &auth)], None)
            .await
            .status,
        404
    );
    assert_eq!(
        call(&g.r, "GET", "/api/par/", &[("authorization", &auth)], None)
            .await
            .status,
        404
    );
}

#[tokio::test]
async fn an_unmatched_path_under_a_tree_never_reaches_the_command_route() {
    let g = build(vec![parties()], &[]).unwrap();
    let root = token(&g.r, "root").await;
    // The person with every group, who could call any command, gets the tree's own 404 for a
    // path the tree does not have: a command named like the path would have been called.
    let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = seen.clone();
    g.app.dispatcher.observe(
        "routes_tests",
        Box::new(move |id, _, _, _| log.lock().unwrap().push(id.to_string())),
    );
    for (method, path) in [
        ("POST", "/api/par/search"),
        ("POST", "/api/par/list"),
        ("GET", "/api/par/parties/x/y"),
        ("POST", "/api/par/nothing/here/at/all"),
    ] {
        let got = call(
            &g.r,
            method,
            path,
            &[("authorization", &bearer(&root))],
            Some("{}"),
        )
        .await;
        assert_eq!(got.status, 404, "{path}: {}", got.text);
        assert_eq!(got.json()["code"], "not_found", "{path}");
        assert!(
            !got.has("x-obop-contract"),
            "{path}: no contract on a path no route has"
        );
    }
    // A person's session is no service key: the tree's routes are not for people.
    let got = call(
        &g.r,
        "GET",
        "/api/par/parties",
        &[("authorization", &bearer(&root))],
        None,
    )
    .await;
    assert_eq!(got.status, 401);
    assert!(
        seen.lock().unwrap().is_empty(),
        "no command ran: {:?}",
        seen.lock().unwrap()
    );
}

// ---- reservations ---------------------------------------------------------------------------

#[test]
fn a_prefix_is_reserved_as_a_model_name() {
    // A model that exists takes the name for good.
    let e = build(vec![parties().prefix("party")], &[]).err().unwrap().0;
    assert!(e.contains("a model has this name"), "{e}");
    let app = App::new();
    let e = app
        .declare_route_tree(parties().prefix("party"))
        .unwrap_err();
    assert!(e.contains("a model has this name"), "{e}");
    // A declared tree keeps the name from every model after it (the installer asks the dispatcher
    // for it: `a_route_prefix_declared_later_is_refused_as_a_model_name_at_the_load`).
    assert!(!app.dispatcher.model_name_reserved("par"));
    app.declare_route_tree(parties()).unwrap();
    assert!(app.dispatcher.model_name_reserved("par"));
    assert!(!app.dispatcher.model_name_reserved("party"));
    assert_eq!(app.route_trees().len(), 1);
    // And through the server's own start, so that a tree set there reserves it too.
    let g = build(vec![parties()], &[]).unwrap();
    assert!(g.app.dispatcher.model_name_reserved("par"));
    assert_eq!(g.state.route_tree_paths(), ["/api/par/"]);
    assert!(
        g.state
            .set_route_trees(vec![parties()])
            .unwrap_err()
            .0
            .contains("already")
    );
}

#[test]
fn a_build_cannot_claim_an_obop_first_segment() {
    let (app, _) = make_app();
    for seg in OBOP_FIRST_SEGMENTS {
        let e = refusal(vec![parties().prefix(seg)], &app.dispatcher);
        assert!(
            e.contains("obop serves this first segment")
                || e.contains("a prefix is one path segment"),
            "{seg}: {e}"
        );
        // The refusal names every reserved segment, the refused one among them.
        if e.contains("obop serves this first segment") {
            for name in OBOP_FIRST_SEGMENTS {
                assert!(e.contains(name), "{seg}: {name} is not named in {e}");
            }
        }
    }
    // Not a segment at all, or not a safe one.
    let long = "p".repeat(33);
    for bad in [
        "",
        "Par",
        "a/b",
        "/par",
        "par/",
        "1par",
        "par.x",
        "pa r",
        "a%2fb",
        long.as_str(),
    ] {
        let e = refusal(vec![parties().prefix(bad)], &app.dispatcher);
        assert!(e.contains("a prefix is one path segment"), "{bad:?}: {e}");
    }
    // Another module's prefix.
    let other = parties().module("someone-else");
    let e = refusal(vec![parties(), other], &app.dispatcher);
    assert!(e.contains("already held by the module \"parties\""), "{e}");
    // The names the router really mounts are the ones the list holds: the list is read against
    // the source of the router by `every_first_segment_the_router_mounts_is_reserved`
    // (`obop-http`).
}

#[test]
fn a_route_is_refused_at_start_for_a_missing_command_group_or_field() {
    let (app, _) = make_app();
    let d = &app.dispatcher;
    assert!(validate(&[parties()], d).is_ok());
    let with = |f: &dyn Fn(&mut Route)| -> String {
        let mut t = parties();
        f(&mut t.routes[1]);
        refusal(vec![t], d)
    };
    // A command that does not exist, one that is not on REST, one that needs approval.
    assert!(with(&|r| r.command = "party.nothing".into()).contains("does not exist"));
    assert!(with(&|r| r.command = "service_key.issue".into()).contains("needs approval"));
    // A group no module declares, and the any-group.
    assert!(with(&|r| r.group = "nobody.here".into()).contains("declared by no module"));
    assert!(with(&|r| r.group = "*".into()).contains("declared by no module"));
    // A GET (which also answers HEAD) cannot be bound to a command that changes records.
    let e = with(&|r| r.command = "party.create".into());
    assert!(e.contains("changes records") && e.contains("GET"), "{e}");
    let e = with(&|r| r.command = "party.update".into());
    assert!(e.contains("changes records"), "{e}");
    // A field the model does not have, and a model with no field list.
    let e = with(&|r| r.render = Render::Record(vec![Out::new("x", "no_such_field")]));
    assert!(e.contains("has no field \"no_such_field\""), "{e}");
    let e = with(&|r| {
        r.render = Render::Rows {
            fields: people(),
            wrap: None,
            total: None,
            carry: vec![],
        }
    });
    assert!(
        e.contains("answers a list") || e.contains("needs a command that answers a list"),
        "{e}"
    );
    let e = with(&|r| {
        r.command = "party.search".into();
        r.render = Render::Record(people());
    });
    assert!(e.contains("answers a list"), "{e}");
    // A bulk command answers a report, not a record: a render of the model's fields is refused,
    // and Raw passes the report on.
    let bulk: Vec<&str> = [
        "party.bulk_create",
        "party.bulk_upsert",
        "party.bulk_delete",
    ]
    .into_iter()
    .filter(|c| {
        d.command_facts(c)
            .is_some_and(|f| f.rest && !f.needs_approval)
    })
    .collect();
    assert!(
        !bulk.is_empty(),
        "the party model has a bulk command on REST"
    );
    for c in bulk {
        let mut t = parties();
        t.routes[2].command = c.into();
        let e = refusal(vec![t.clone()], d);
        assert!(e.contains("answers a report"), "{c}: {e}");
        t.routes[2].render = Render::Raw;
        assert!(validate(&[t], d).is_ok(), "{c}");
    }
    // What a list route may carry beside its rows: only keys a search answers, under names that
    // are not taken, and only for a search with `wrap`.
    let carry = |carry: Vec<Out>, wrap: Option<&str>, command: &str| {
        let mut t = parties();
        t.routes[0].command = command.into();
        t.routes[0].render = Render::Rows {
            fields: people(),
            wrap: wrap.map(String::from),
            total: None,
            carry,
        };
        validate(&[t], d).err().map(|e| e.0)
    };
    assert_eq!(
        carry(
            vec![
                Out::new("cursor", "next"),
                Out::same("next_since"),
                Out::new("estimated", "total_is_estimate")
            ],
            Some("items"),
            "party.search"
        ),
        None
    );
    let e = carry(vec![Out::same("rows")], Some("items"), "party.search").unwrap();
    assert!(e.contains("answers no key \"rows\""), "{e}");
    let e = carry(
        vec![Out::new("items", "next")],
        Some("items"),
        "party.search",
    )
    .unwrap();
    assert!(e.contains("twice"), "{e}");
    let e = carry(vec![Out::same("next")], None, "party.search").unwrap();
    assert!(e.contains("`carry` needs `wrap` and a search"), "{e}");
    let e = carry(vec![Out::same("next")], Some("items"), "party.list").unwrap();
    assert!(e.contains("`carry` needs `wrap` and a search"), "{e}");
    // Ids, contracts, paths, methods.
    assert!(with(&|r| r.id = "par.list".into()).contains("another route has this id"));
    assert!(with(&|r| r.id = "Bad Id".into()).contains("an id is"));
    assert!(with(&|r| r.contract = "parties".into()).contains("not a contract"));
    assert!(with(&|r| r.contract = "parties@v1".into()).contains("not a contract"));
    assert!(with(&|r| r.path = "parties/{id}".into()).contains("starts with /"));
    assert!(with(&|r| r.path = "/parties/{id}/".into()).contains("does not end with /"));
    assert!(with(&|r| r.path = "/parties/{*rest}".into()).contains("not a parameter"));
    assert!(with(&|r| r.path = "/par?ties/{id}".into()).contains("not a static segment"));
    assert!(with(&|r| r.verbs.clear()).contains("no method"));
    assert!(with(&|r| r.verbs = vec![Verb::Get, Verb::Get]).contains("listed twice"));
    // Two routes the router would confuse: the same path and method, other parameter names.
    assert!(
        with(&|r| r.verbs = vec![Verb::Get, Verb::Put])
            .contains("already served for the same method")
    );
    let e = with(&|r| {
        r.path = "/parties/{pid}".into();
        r.bind = vec![Bind::path("id", "pid")];
    });
    assert!(e.contains("other parameter names"), "{e}");
    // Binds that read what is not there, and a path part nobody reads.
    assert!(
        with(&|r| r.bind = vec![Bind::path("id", "nope")]).contains("which the path does not have")
    );
    assert!(with(&|r| r.bind = vec![]).contains("fills no input"));
    assert!(with(&|r| r.bind.push(Bind::path("id", "id"))).contains("bound twice"));
    assert!(
        with(&|r| r.bind.push(Bind::body("x", "x"))).contains("no method of the route has one")
    );
    assert!(
        with(&|r| r.bind.push(Bind::header("x", "x-note")))
            .contains("not in the route's request_headers")
    );
    assert!(
        with(&|r| r.bind.push(Bind::query("Bad-Name", "q")))
            .contains("is not the name of an input")
    );
    assert!(
        with(&|r| r
            .bind
            .push(Bind::query("x", "q").required().default_to(json!(1))))
        .contains("required and has a default")
    );
    // Headers: hop-by-hop, cookie and spelling.
    for h in [
        "connection",
        "transfer-encoding",
        "host",
        "cookie",
        "set-cookie",
        "upgrade",
        "content-length",
    ] {
        let e = with(&|r| r.request_headers.push(h.into()));
        assert!(e.contains("hop-by-hop"), "{h}: {e}");
    }
    assert!(with(&|r| r.request_headers.push("X-Upper".into())).contains("lower case"));
    // Limits and status.
    assert!(with(&|r| r.body_limit = 0).contains("body limit"));
    assert!(with(&|r| r.body_limit = 17 * 1024 * 1024).contains("body limit"));
    assert!(with(&|r| r.rate_per_minute = Some(0)).contains("rate of 0"));
    assert!(with(&|r| r.ok_status = Some(302)).contains("2xx"));
    assert!(with(&|r| r.ok_status = Some(204)).contains("204"));
    // The tree: an empty one, one that reads the URL without saying so.
    let mut t = parties();
    t.routes.clear();
    assert!(refusal(vec![t], d).contains("no route"));
    let e = refusal(vec![parties().reader(KeyReader::query("key"))], d);
    assert!(e.contains("key_in_url"), "{e}");
    assert!(validate(&[parties().reader(KeyReader::query("key")).key_in_url()], d).is_ok());
    // The same id in two trees.
    let e = refusal(
        vec![
            parties(),
            browser()
                .module("w")
                .prefix("web2")
                .route(parties().routes.remove(0)),
        ],
        d,
    );
    assert!(e.contains("another route has this id"), "{e}");
    // The start itself stops: the error reaches `set_route_trees`.
    let mut t = parties();
    t.routes[0].group = "nobody.here".into();
    assert!(
        build(vec![t], &[])
            .err()
            .unwrap()
            .0
            .contains("declared by no module")
    );
}

// ---- what a route does ----------------------------------------------------------------------

#[tokio::test]
async fn a_route_call_is_a_command_call_with_the_same_audit() {
    let g = build(vec![parties()], &[]).unwrap();
    let root = token(&g.r, "root").await;
    let key = key_for(&g, &root, "writer", "base.user", "parties@1").await;
    let core = key_for(&g, &root, "direct", "base.user", "").await;
    let seen = Arc::new(std::sync::Mutex::new(Vec::<(String, String, J)>::new()));
    let log = seen.clone();
    g.app.dispatcher.observe(
        "routes_tests",
        Box::new(move |id, p, input, _| {
            if id.starts_with("party.") {
                log.lock().unwrap().push((
                    id.to_string(),
                    p.id.clone(),
                    user_fields(input.to_json()),
                ));
            }
        }),
    );
    let made = call(
        &g.r,
        "POST",
        "/api/par/parties",
        &[
            ("authorization", &bearer(&key)),
            ("content-type", "application/json"),
        ],
        Some(r#"{"title": "Route Co", "ignored": "this field is not bound"}"#),
    )
    .await;
    assert_eq!(made.status, 201, "{}", made.text);
    assert_eq!(made.json()["title"], "Route Co");
    let id = made.json()["id"].as_str().unwrap().to_string();
    // The same command through the command route, as another account.
    let (s, b) = post(
        &g.r,
        Some(&core),
        "/api/party/create",
        json!({"name": "Direct Co"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    // Same command id, the account as the principal in both; the route sent only what it binds.
    assert_eq!(seen[0].0, "party.create");
    assert_eq!(seen[0].1, "service:writer");
    assert_eq!(
        seen[1],
        (
            "party.create".to_string(),
            "service:direct".to_string(),
            json!({"name": "Direct Co"})
        )
    );
    assert_eq!(seen[0].2["name"], "Route Co");
    assert!(
        seen[0].2.get("ignored").is_none() && seen[0].2.get("title").is_none(),
        "{}",
        seen[0].2
    );
    // The record a route makes is the record the command route makes: the same fields, stored the
    // same way (the same command ran, with the same principal kind).
    let stored = g.app.store.backend().get("party", &id).unwrap().unwrap();
    let direct = g
        .app
        .store
        .backend()
        .get("party", b["value"]["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(stored.get("name"), Some(&json!("Route Co")), "{stored:?}");
    assert_eq!(direct.get("name"), Some(&json!("Direct Co")), "{direct:?}");
    assert_eq!(
        stored.keys().collect::<Vec<_>>(),
        direct.keys().collect::<Vec<_>>()
    );
    // The use of the key is in the security log, with the route as its label.
    let (s, b) = post(
        &g.r,
        Some(&root),
        "/api/security_event/list",
        json!({"limit": 200}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let used: Vec<&J> = b["value"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "service_key_used")
        .collect();
    assert!(
        used.iter()
            .any(|e| e["detail"].to_string().contains("par.create")),
        "{used:?}"
    );
    assert!(
        !b.to_string().contains(&key["obop_svc_".len()..]),
        "the key is nowhere in the log"
    );
}

#[tokio::test]
async fn permissions_hold_at_the_route_and_at_the_command() {
    // The route asks `crm.user`, the command `base.user`: an account needs both.
    let mut t = parties();
    t.routes[0].group = "crm.user".into();
    let g = build(vec![t], &[]).unwrap();
    let root = token(&g.r, "root").await;
    let only_base = key_for(&g, &root, "base-only", "base.user", "parties@1").await;
    let only_crm = key_for(&g, &root, "crm-only", "crm.user", "parties@1").await;
    let both = key_for(&g, &root, "both", "base.user,crm.user", "parties@1").await;
    let got = |k: &str| {
        let k = bearer(k);
        let r = g.r.clone();
        async move {
            call(
                &r,
                "GET",
                "/api/par/parties",
                &[("authorization", &k)],
                None,
            )
            .await
        }
    };
    // Refused as the command route refuses a command the caller may not see: 404, one answer for
    // "no such route" and "not yours".
    let a = got(&only_base).await;
    assert_eq!(
        (a.status, a.json()["error"].clone()),
        (404, json!("not found")),
        "{}",
        a.text
    );
    assert_eq!(a.header("x-obop-contract"), "parties@1");
    let b = got(&only_crm).await;
    assert_eq!(
        b.status, 404,
        "the dispatcher refuses the command: {}",
        b.text
    );
    assert_eq!(got(&both).await.status, 200);
    // A group the account lost stops the route on the next call.
    let (s, _) = post(
        &g.r,
        Some(&root),
        "/api/service_account/set_groups",
        json!({"id": "both", "groups": "base.user"}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(got(&both).await.status, 404);
}

#[tokio::test]
async fn a_contract_key_works_on_its_routes_and_nowhere_else() {
    let g = build(vec![parties()], &[]).unwrap();
    let root = token(&g.r, "root").await;
    let good = key_for(&g, &root, "good", "base.user", "parties@1").await;
    let other = key_for(&g, &root, "other", "base.user", "elsewhere@1").await;
    let older = key_for(&g, &root, "older", "base.user", "parties@2").await;
    let core = key_for(&g, &root, "core", "base.user", "").await;
    let path = "/api/par/parties";
    let status = |k: Option<&str>| {
        let k = k.map(bearer);
        let r = g.r.clone();
        async move {
            let hs: Vec<(&str, &str)> = k
                .as_deref()
                .map(|k| vec![("authorization", k)])
                .unwrap_or_default();
            let got = call(&r, "GET", path, &hs, None).await;
            (got.status, got.json()["code"].as_str().map(String::from))
        }
    };
    assert_eq!(status(Some(&good)).await.0, 200);
    // Another contract, another major, a core key: 403 with the one code every wrong door has.
    for k in [&other, &older, &core] {
        assert_eq!(status(Some(k)).await, (403, Some("service_account".into())));
    }
    // No key, a made-up key, a key of the people's kind, a revoked key: 401.
    assert_eq!(status(None).await.0, 401);
    assert_eq!(status(Some("obop_svc_not_a_real_key")).await.0, 401);
    let (_, b) = post(
        &g.r,
        Some(&root),
        "/api/service_key/list",
        json!({"account": "good"}),
    )
    .await;
    let key_id = b["value"][0]["id"].as_str().unwrap().to_string();
    let (s, _) = post(
        &g.r,
        Some(&root),
        "/api/service_key/revoke",
        json!({"account": "good", "id": key_id}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(
        status(Some(&good)).await.0,
        401,
        "a revoke holds on the next request"
    );
    // The contract key is no good on the command route either (D102 Decision 5).
    let got = call(
        &g.r,
        "POST",
        "/api/party/list",
        &[
            ("authorization", &bearer(&older)),
            ("content-type", "application/json"),
        ],
        Some("{}"),
    )
    .await;
    assert_eq!(got.status, 403);
}

#[tokio::test]
async fn the_key_is_read_where_the_tree_says_and_nowhere_else() {
    let header_tree = RouteTree::new("hk", "hk")
        .reader(KeyReader::header("X-Api-Key"))
        .route(
            Route::new(
                "hk.get",
                "hk@2",
                Verb::Get,
                "/parties",
                "party.search",
                "base.user",
            )
            .bind(Bind::fixed("limit", json!(1)))
            .render(Render::Rows {
                fields: vec![Out::same("id")],
                wrap: None,
                total: None,
                carry: vec![],
            }),
        );
    let url_tree = RouteTree::new("uk", "uk")
        .reader(KeyReader::query("key"))
        .key_in_url()
        .route(
            Route::new(
                "uk.get",
                "uk@1",
                Verb::Get,
                "/parties",
                "party.search",
                "base.user",
            )
            .bind(Bind::fixed("limit", json!(1)))
            .render(Render::Rows {
                fields: vec![Out::same("id")],
                wrap: None,
                total: None,
                carry: vec![],
            }),
        );
    let g = build(vec![parties(), header_tree, url_tree], &[]).unwrap();
    let root = token(&g.r, "root").await;
    let hk = key_for(&g, &root, "hkey", "base.user", "hk@2").await;
    let uk = key_for(&g, &root, "ukey", "base.user", "uk@1").await;
    let bearer_key = key_for(&g, &root, "bkey", "base.user", "parties@1").await;
    // The header reader: the header, and not a bearer header, not a query parameter.
    let ok = call(&g.r, "GET", "/api/hk/parties", &[("x-api-key", &hk)], None).await;
    assert_eq!(ok.status, 200, "{}", ok.text);
    assert_eq!(ok.header("x-obop-contract"), "hk@2");
    for hs in [vec![("authorization", bearer(&hk))], vec![]] {
        let hs: Vec<(&str, &str)> = hs.iter().map(|(k, v)| (*k, v.as_str())).collect();
        assert_eq!(
            call(&g.r, "GET", "/api/hk/parties", &hs, None).await.status,
            401
        );
    }
    assert_eq!(
        call(
            &g.r,
            "GET",
            &format!("/api/hk/parties?x-api-key={hk}"),
            &[],
            None
        )
        .await
        .status,
        401
    );
    // The query reader: the parameter, and not a header.
    let ok = call(&g.r, "GET", &format!("/api/uk/parties?key={uk}"), &[], None).await;
    assert_eq!(ok.status, 200, "{}", ok.text);
    assert!(!ok.text.contains(&uk[9..]) && !ok.all("location").contains(&uk[9..]));
    assert_eq!(
        call(
            &g.r,
            "GET",
            "/api/uk/parties",
            &[("authorization", &bearer(&uk))],
            None
        )
        .await
        .status,
        401
    );
    assert_eq!(
        call(
            &g.r,
            "GET",
            &format!("/api/uk/parties?key={uk}&key={uk}"),
            &[],
            None
        )
        .await
        .status,
        401,
        "a key given twice is no key"
    );
    // A key made for another tree's contract is refused here, whichever reader it is read by, and
    // is told it is at the wrong door (403), which is not "no such key" (401).
    for (path, hs) in [
        (format!("/api/uk/parties?key={bearer_key}"), vec![]),
        (
            "/api/hk/parties".to_string(),
            vec![("x-api-key", bearer_key.as_str())],
        ),
    ] {
        let wrong = call(&g.r, "GET", &path, &hs, None).await;
        assert_eq!(
            wrong.status, 403,
            "a real key of another contract is told it is at the wrong door: {}",
            wrong.text
        );
    }
}

#[tokio::test]
async fn a_request_is_bound_to_the_command_input_and_the_answer_is_rendered() {
    let mut t = parties();
    t.routes.push(
        Route::new(
            "par.tiny",
            "parties@1",
            Verb::Post,
            "/tiny",
            "party.create",
            "base.user",
        )
        .bind(Bind::body("name", "title").required())
        .body_limit(24)
        .render(Render::Empty),
    );
    t.routes.push(
        Route::new(
            "par.slow",
            "parties@1",
            Verb::Get,
            "/slow",
            "party.search",
            "base.user",
        )
        .bind(Bind::fixed("limit", json!(1)))
        .rate_per_minute(2)
        .cache("private, max-age=60")
        .render(Render::Raw),
    );
    let g = build(vec![t], &[]).unwrap();
    let root = token(&g.r, "root").await;
    let key = key_for(&g, &root, "binder", "base.user", "parties@1").await;
    // The demo data holds one party; the limits below need three.
    for name in ["Bea Example", "Cy Example"] {
        let (st, b) = post(
            &g.r,
            Some(&root),
            "/api/party/create",
            json!({"name": name}),
        )
        .await;
        assert_eq!(st, 200, "{b}");
    }
    let auth = bearer(&key);
    let h = [
        ("authorization", auth.as_str()),
        ("content-type", "application/json"),
    ];
    // A query parameter is a whole number, or the route says 400 and names the parameter.
    let ok = call(&g.r, "GET", "/api/par/parties?limit=2", &h, None).await;
    assert_eq!(ok.status, 200);
    assert_eq!(
        ok.json()["items"].as_array().unwrap().len(),
        2,
        "{}",
        ok.text
    );
    assert!(
        ok.json()["items"][0]
            .as_object()
            .unwrap()
            .keys()
            .all(|k| k == "id" || k == "title")
    );
    let bad = call(&g.r, "GET", "/api/par/parties?limit=many", &h, None).await;
    assert_eq!(
        (bad.status, bad.json()["code"].clone()),
        (400, json!("bad_request"))
    );
    assert!(
        bad.json()["error"].as_str().unwrap().contains("limit"),
        "{}",
        bad.text
    );
    assert!(!bad.text.contains("many"), "the value is not echoed");
    assert_eq!(
        call(&g.r, "GET", "/api/par/parties?limit=1&limit=2", &h, None)
            .await
            .status,
        400
    );
    // The default of an input the request leaves out, and a record that does not exist.
    let all = call(&g.r, "GET", "/api/par/parties", &h, None).await;
    assert!(all.json()["items"].as_array().unwrap().len() > 2);
    let missing = call(&g.r, "GET", "/api/par/parties/no-such-id", &h, None).await;
    assert!(
        missing.status == 404 || missing.status == 400,
        "{} {}",
        missing.status,
        missing.text
    );
    // A body that is not an object, a field that is required, an empty body.
    for (body, why) in [
        ("[1]", "JSON object"),
        ("{", "JSON object"),
        ("{}", "title"),
    ] {
        let got = call(&g.r, "POST", "/api/par/parties", &h, Some(body)).await;
        assert_eq!(got.status, 400, "{body}: {}", got.text);
        assert!(
            got.json()["error"].as_str().unwrap().contains(why),
            "{body}: {}",
            got.text
        );
    }
    assert_eq!(
        call(&g.r, "POST", "/api/par/parties", &h, None)
            .await
            .status,
        400
    );
    // A body over the route's limit is 413, and nothing was read into a record.
    let big = format!(r#"{{"title": "{}"}}"#, "x".repeat(100));
    assert_eq!(
        call(&g.r, "POST", "/api/par/tiny", &h, Some(&big))
            .await
            .status,
        413
    );
    let small = call(&g.r, "POST", "/api/par/tiny", &h, Some(r#"{"title":"a"}"#)).await;
    assert_eq!(
        (small.status, small.text.as_str()),
        (204, ""),
        "an empty render has no body"
    );
    // HEAD is GET without the body; a method the path lacks is 405 with the list.
    let head = call(&g.r, "HEAD", "/api/par/parties", &h, None).await;
    assert_eq!((head.status, head.text.as_str()), (200, ""));
    let wrong = call(&g.r, "DELETE", "/api/par/parties", &h, None).await;
    assert_eq!(wrong.status, 405);
    assert!(
        wrong.header("allow").contains("GET") && wrong.header("allow").contains("POST"),
        "{}",
        wrong.header("allow")
    );
    assert_eq!(wrong.json()["code"], "method_not_allowed");
    // The cache rule: no-store unless the route says another; the route's rate a minute.
    assert_eq!(ok.header("cache-control"), "no-store");
    for _ in 0..2 {
        let s = call(&g.r, "GET", "/api/par/slow", &h, None).await;
        assert_eq!(s.status, 200, "{}", s.text);
        assert_eq!(s.header("cache-control"), "private, max-age=60");
    }
    let third = call(&g.r, "GET", "/api/par/slow", &h, None).await;
    assert_eq!(third.status, 429);
    assert!(third.header("retry-after").parse::<u64>().unwrap() >= 1);
    assert_eq!(third.header("x-obop-contract"), "parties@1");
    // A raw render is the command's own answer.
    let s = call(
        &g.r,
        "GET",
        "/api/par/slow",
        &[(
            "authorization",
            &bearer(&key_for(&g, &root, "other", "base.user", "parties@1").await),
        )],
        None,
    )
    .await;
    assert!(s.json()["value"]["rows"].is_array(), "{}", s.text);
}

#[tokio::test]
async fn one_path_can_carry_several_methods_and_a_fixed_field_cannot_be_overridden() {
    let g = build(vec![parties()], &[]).unwrap();
    let root = token(&g.r, "root").await;
    let key = key_for(&g, &root, "methods", "base.user", "parties@1").await;
    let auth = bearer(&key);
    let h = [
        ("authorization", auth.as_str()),
        ("content-type", "application/json"),
    ];
    let made = call(
        &g.r,
        "POST",
        "/api/par/parties",
        &h,
        Some(r#"{"title": "First"}"#),
    )
    .await;
    let id = made.json()["id"].as_str().unwrap().to_string();
    let path = format!("/api/par/parties/{id}");
    assert_eq!(
        call(&g.r, "GET", &path, &h, None).await.json()["title"],
        "First"
    );
    let put = call(&g.r, "PUT", &path, &h, Some(r#"{"title": "Second"}"#)).await;
    assert_eq!(put.status, 200, "{}", put.text);
    assert_eq!(
        call(&g.r, "GET", &path, &h, None).await.json()["title"],
        "Second"
    );
    // The id comes from the path: a body that names another id changes nothing else.
    let other = call(
        &g.r,
        "POST",
        "/api/par/parties",
        &h,
        Some(r#"{"title": "Other"}"#),
    )
    .await;
    let other_id = other.json()["id"].as_str().unwrap().to_string();
    let put = call(
        &g.r,
        "PUT",
        &path,
        &h,
        Some(&format!(r#"{{"title": "Third", "id": "{other_id}"}}"#)),
    )
    .await;
    assert_eq!(put.status, 200);
    let still = call(
        &g.r,
        "GET",
        &format!("/api/par/parties/{other_id}"),
        &h,
        None,
    )
    .await;
    assert_eq!(still.json()["title"], "Other");
}

// ---- browsers -------------------------------------------------------------------------------

fn preflight_headers<'a>(
    origin: &'a str,
    method: &'a str,
    headers: &'a str,
) -> Vec<(&'a str, &'a str)> {
    vec![
        ("origin", origin),
        ("access-control-request-method", method),
        ("access-control-request-headers", headers),
    ]
}

#[tokio::test]
async fn put_and_options_reach_the_tree_and_not_a_405() {
    let g = build(vec![parties().cors(CorsMode::Instance)], &[APP]).unwrap();
    let root = token(&g.r, "root").await;
    let key = key_for(&g, &root, "browser", "base.user", "parties@1").await;
    let auth = bearer(&key);
    let h = [
        ("authorization", auth.as_str()),
        ("content-type", "application/json"),
        ("origin", APP),
    ];
    let made = call(
        &g.r,
        "POST",
        "/api/par/parties",
        &h,
        Some(r#"{"title": "Before"}"#),
    )
    .await;
    let id = made.json()["id"].as_str().unwrap().to_string();
    let path = format!("/api/par/parties/{id}");
    // The preflight of a PUT with a header the instance's layer does not know is answered by the tree.
    let pre = call(
        &g.r,
        "OPTIONS",
        &path,
        &preflight_headers(APP, "PUT", "authorization, content-type"),
        None,
    )
    .await;
    assert_eq!(pre.status, 204, "{}", pre.text);
    assert_eq!(pre.header("access-control-allow-origin"), APP);
    assert!(pre.header("access-control-allow-methods").contains("PUT"));
    assert!(
        !pre.header("access-control-allow-methods").contains("POST"),
        "the methods of this path's route only"
    );
    assert!(pre.all("vary").contains("Origin"));
    // The PUT itself, as the browser sends it after that, is served with the origin echoed.
    let put = call(&g.r, "PUT", &path, &h, Some(r#"{"title": "After"}"#)).await;
    assert_eq!(put.status, 200, "{}", put.text);
    assert_eq!(put.header("access-control-allow-origin"), APP);
    assert_eq!(
        call(&g.r, "GET", &path, &h, None).await.json()["title"],
        "After"
    );
    // A method the path does not have is the tree's 405, and a plain OPTIONS lists the methods.
    let del = call(&g.r, "DELETE", &path, &h, None).await;
    assert_eq!(del.status, 405);
    assert_eq!(del.json()["code"], "method_not_allowed");
    let opt = call(&g.r, "OPTIONS", &path, &[], None).await;
    assert_eq!(opt.status, 204);
    assert!(opt.header("allow").contains("PUT") && opt.header("allow").contains("OPTIONS"));
    // A preflight for a method the path lacks, from an origin that is not on the list, or for a
    // header the route does not allow, is refused.
    for (origin, method, headers) in [
        (APP, "DELETE", "authorization"),
        (EVIL, "PUT", "authorization"),
        (APP, "PUT", "authorization, x-secret-handshake"),
    ] {
        let got = call(
            &g.r,
            "OPTIONS",
            &path,
            &preflight_headers(origin, method, headers),
            None,
        )
        .await;
        assert_eq!(got.status, 403, "{origin} {method} {headers}");
        assert!(!got.has("access-control-allow-origin"));
    }
    // Under a tree nothing is left to the instance's layer, so a path with no route has no CORS
    // answer either.
    let none = call(
        &g.r,
        "OPTIONS",
        "/api/par/nothing",
        &preflight_headers(APP, "GET", "authorization"),
        None,
    )
    .await;
    assert_eq!(none.status, 404);
    assert!(!none.has("access-control-allow-origin"));
}

#[tokio::test]
async fn a_tree_preflight_is_answered_by_the_tree_and_not_by_the_instance_layer() {
    let g = build(vec![browser()], &[APP]).unwrap();
    let plain = build_plain(&[APP]);
    // The instance's layer allows GET, POST and OPTIONS and a fixed list of headers: a PUT and
    // `x-note` it refuses.
    let ask = preflight_headers(APP, "PUT", "authorization, content-type, x-note");
    assert_eq!(
        call(&plain.r, "OPTIONS", "/api/web/open-put", &ask, None)
            .await
            .status,
        403
    );
    // The tree answers: an open route says `*` to any origin, with the headers it declares.
    let pre = call(&g.r, "OPTIONS", "/api/web/open-put", &ask, None).await;
    assert_eq!(pre.status, 204, "{}", pre.text);
    assert_eq!(pre.header("access-control-allow-origin"), "*");
    let allowed = pre.header("access-control-allow-headers").to_lowercase();
    for h in ["authorization", "content-type", "x-note", "accept"] {
        assert!(allowed.contains(h), "{h} in {allowed}");
    }
    assert!(pre.header("access-control-allow-methods").contains("PUT"));
    assert!(!pre.has("access-control-allow-credentials"));
    let other = call(
        &g.r,
        "OPTIONS",
        "/api/web/open-put",
        &preflight_headers(EVIL, "PUT", "x-note"),
        None,
    )
    .await;
    assert_eq!(
        (other.status, other.header("access-control-allow-origin")),
        (204, "*".to_string())
    );
    // The instance-mode route: the list's origin, echoed; any other, refused.
    let inst = call(
        &g.r,
        "OPTIONS",
        "/api/web/web-inst",
        &preflight_headers(APP, "GET", "authorization"),
        None,
    )
    .await;
    assert_eq!(
        (inst.status, inst.header("access-control-allow-origin")),
        (204, APP.to_string())
    );
    let inst = call(
        &g.r,
        "OPTIONS",
        "/api/web/web-inst",
        &preflight_headers(EVIL, "GET", "authorization"),
        None,
    )
    .await;
    assert_eq!(inst.status, 403);
    assert!(!inst.has("access-control-allow-origin"));
    // A route for servers refuses every browser.
    let none = call(
        &g.r,
        "OPTIONS",
        "/api/web/web-none",
        &preflight_headers(APP, "GET", "authorization"),
        None,
    )
    .await;
    assert_eq!(none.status, 403);
    // With no instance list at all, the instance mode refuses and the open mode still answers.
    let empty = build(vec![browser()], &[]).unwrap();
    let inst = call(
        &empty.r,
        "OPTIONS",
        "/api/web/web-inst",
        &preflight_headers(APP, "GET", "authorization"),
        None,
    )
    .await;
    assert_eq!(inst.status, 403);
    let open = call(
        &empty.r,
        "OPTIONS",
        "/api/web/web-open",
        &preflight_headers(APP, "GET", "authorization"),
        None,
    )
    .await;
    assert_eq!(open.header("access-control-allow-origin"), "*");
}

/// The path of each route of the test tree, for the walk.
fn browser_paths() -> Vec<(&'static str, &'static str, CorsMode)> {
    vec![
        ("web.none", "/api/web/web-none", CorsMode::None),
        ("web.inst", "/api/web/web-inst", CorsMode::Instance),
        ("web.open", "/api/web/web-open", CorsMode::Open),
    ]
}

#[tokio::test]
async fn the_wildcard_origin_is_only_on_open_routes() {
    let g = build(vec![browser()], &[APP]).unwrap();
    let root = token(&g.r, "root").await;
    let key = key_for(&g, &root, "wild", "base.user", "web@1").await;
    let other = key_for(&g, &root, "wild-other", "base.user", "elsewhere@1").await;
    let core = key_for(&g, &root, "wild-core", "base.user", "").await;
    let mut checked = 0;
    for (id, path, mode) in browser_paths() {
        for origin in [None, Some(APP), Some(EVIL)] {
            // Every kind of answer the route gives: success, no key, a wrong door, a wrong
            // method, a preflight.
            let mut answers: Vec<(String, Got)> = Vec::new();
            for (what, key) in [
                ("ok", Some(&key)),
                ("no key", None),
                ("wrong contract", Some(&other)),
                ("core key", Some(&core)),
            ] {
                let auth = key.map(|k| bearer(k));
                let mut hs: Vec<(&str, &str)> = Vec::new();
                if let Some(a) = auth.as_deref() {
                    hs.push(("authorization", a));
                }
                if let Some(o) = origin {
                    hs.push(("origin", o));
                }
                answers.push((what.into(), call(&g.r, "GET", path, &hs, None).await));
            }
            let mut hs = vec![("authorization", "Bearer x")];
            if let Some(o) = origin {
                hs.push(("origin", o));
            }
            answers.push((
                "wrong method".into(),
                call(&g.r, "DELETE", path, &hs, None).await,
            ));
            if let Some(o) = origin {
                answers.push((
                    "preflight".into(),
                    call(
                        &g.r,
                        "OPTIONS",
                        path,
                        &preflight_headers(o, "GET", "authorization"),
                        None,
                    )
                    .await,
                ));
            }
            for (what, got) in &answers {
                let acao = got.header("access-control-allow-origin");
                let label = format!("{id} {what} origin {origin:?}: {} {acao}", got.status);
                match mode {
                    CorsMode::Open => {
                        if what != "wrong method" {
                            assert_eq!(acao, "*", "{label}");
                        }
                    }
                    CorsMode::Instance => {
                        assert_ne!(acao, "*", "{label}");
                        if !acao.is_empty() {
                            assert_eq!(Some(acao.as_str()), origin, "{label}");
                            assert_eq!(acao, APP, "{label}: only the listed origin");
                        }
                    }
                    CorsMode::None => assert_eq!(acao, "", "{label}"),
                }
                assert!(!got.has("access-control-allow-credentials"), "{label}");
                checked += 1;
            }
            // The one success of each mode, spelled out.
            let ok = &answers[0].1;
            assert_eq!(ok.status, 200, "{id}: {}", ok.text);
            if mode == CorsMode::Instance && origin == Some(APP) {
                assert_eq!(ok.header("access-control-allow-origin"), APP);
            }
            if mode == CorsMode::Instance && origin == Some(EVIL) {
                assert!(!ok.has("access-control-allow-origin"));
            }
        }
    }
    // Three routes; per route three origins of five answers each, and two preflights.
    assert_eq!(checked, 51, "answers looked at");
    // And a tree that declares no mode has none: a server route answers no browser.
    assert_eq!(RouteTree::new("m", "p").cors, CorsMode::None);
}

/// A method, a path and the request headers of one case.
type Case = (&'static str, &'static str, Vec<(&'static str, String)>);

#[tokio::test]
async fn the_instance_cors_layer_is_unchanged_outside_the_trees() {
    let with = build(vec![parties(), browser()], &[APP]).unwrap();
    let without = build_plain(&[APP]);
    let t_with = token(&with.r, "root").await;
    let t_without = token(&without.r, "root").await;
    let cases: Vec<Case> = vec![
        ("GET", "/api/commands", vec![("origin", APP.into())]),
        ("GET", "/api/commands", vec![("origin", EVIL.into())]),
        ("POST", "/api/party/search", vec![("origin", APP.into())]),
        (
            "OPTIONS",
            "/api/party/search",
            vec![
                ("origin", APP.into()),
                ("access-control-request-method", "POST".into()),
                (
                    "access-control-request-headers",
                    "authorization, content-type".into(),
                ),
            ],
        ),
        (
            "OPTIONS",
            "/api/party/search",
            vec![
                ("origin", APP.into()),
                ("access-control-request-method", "PUT".into()),
            ],
        ),
        (
            "OPTIONS",
            "/api/party/search",
            vec![
                ("origin", EVIL.into()),
                ("access-control-request-method", "POST".into()),
            ],
        ),
        (
            "OPTIONS",
            "/api/party/search",
            vec![
                ("origin", APP.into()),
                ("access-control-request-method", "POST".into()),
                ("access-control-request-headers", "x-note".into()),
            ],
        ),
        // A path that starts like a prefix but is not under it: `/api/par` is the tree's, and
        // `/api/party` and `/api/parx/...` are not.
        (
            "OPTIONS",
            "/api/parx/list",
            vec![
                ("origin", APP.into()),
                ("access-control-request-method", "PUT".into()),
            ],
        ),
        ("GET", "/api/webby/list", vec![("origin", APP.into())]),
    ];
    for (method, path, extra) in cases {
        let mut h1: Vec<(&str, String)> = vec![("content-type", "application/json".into())];
        let mut h2 = h1.clone();
        h1.push(("authorization", bearer(&t_with)));
        h2.push(("authorization", bearer(&t_without)));
        h1.extend(extra.iter().cloned());
        h2.extend(extra.iter().cloned());
        let a: Vec<(&str, &str)> = h1.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let b: Vec<(&str, &str)> = h2.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let x = call(&with.r, method, path, &a, Some("{}")).await;
        let y = call(&without.r, method, path, &b, Some("{}")).await;
        assert_eq!(x.status, y.status, "{method} {path}");
        for name in [
            "access-control-allow-origin",
            "access-control-allow-methods",
            "access-control-allow-headers",
            "access-control-expose-headers",
            "access-control-max-age",
            "vary",
        ] {
            assert_eq!(x.all(name), y.all(name), "{method} {path} {name}");
        }
    }
}

// ---- counters -------------------------------------------------------------------------------

#[tokio::test]
async fn calls_are_counted_per_route_per_day_per_caller_and_kept_28_days() {
    let g = build(vec![parties()], &[]).unwrap();
    let root = token(&g.r, "root").await;
    let key = key_for(&g, &root, "counted", "base.user", "parties@1").await;
    let core = key_for(&g, &root, "counted-core", "base.user", "").await;
    let day = |secs: u64| obop_commands::audit::rfc3339(secs)[..10].replace('-', "");
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    let before = day(now());
    let auth = bearer(&key);
    for _ in 0..3 {
        assert_eq!(
            call(
                &g.r,
                "GET",
                "/api/par/parties",
                &[("authorization", &auth)],
                None
            )
            .await
            .status,
            200
        );
    }
    assert_eq!(
        call(
            &g.r,
            "GET",
            "/api/par/parties/nope",
            &[("authorization", &auth)],
            None
        )
        .await
        .status
            / 100,
        4
    );
    for _ in 0..2 {
        call(
            &g.r,
            "GET",
            "/api/par/parties",
            &[("authorization", "Bearer obop_svc_made_up")],
            None,
        )
        .await;
    }
    call(&g.r, "GET", "/api/par/parties", &[], None).await;
    call(
        &g.r,
        "GET",
        "/api/par/parties",
        &[("authorization", &bearer(&core))],
        None,
    )
    .await;
    let after = day(now());
    if before != after {
        return; // the test ran across midnight; the count is split between two days
    }
    let n = |route: &str, who: Option<&str>| g.state.route_calls(route, &before, "local", who);
    assert_eq!(n("par.list", Some("service:counted")), 3);
    assert_eq!(n("par.get", Some("service:counted")), 1);
    assert_eq!(
        n("par.list", Some("unknown")),
        2,
        "a key nobody holds, counted as one caller"
    );
    assert_eq!(n("par.list", Some("anonymous")), 1);
    assert_eq!(
        n("par.list", Some("refused")),
        1,
        "a real key at the wrong door"
    );
    assert_eq!(n("par.list", None), 7, "the route's total");
    assert_eq!(n("par.create", None), 0);
    assert_eq!(
        g.state.route_calls("par.list", &before, "upstream", None),
        0
    );
    // The key never reaches a counter.
    let backend = g.app.store.backend();
    let k = format!("routes.calls:{before}:par.list:local:service:counted");
    assert_eq!(backend.counter_get(&k).unwrap(), 3);
    assert!(!k.contains(&key[9..]));
    // Kept until 28 days after the day ends: between 28 and 29 days from now.
    let ttl = backend.counter_ttl_ms(&k).unwrap().unwrap();
    let day_ms = 86_400_000u64;
    assert!(ttl > 28 * day_ms && ttl <= 29 * day_ms, "{ttl}");
}

// ---- the router the instance mounts ---------------------------------------------------------

#[test]
fn the_app_keeps_the_trees_a_build_declares() {
    let app = App::new();
    assert!(app.route_trees().is_empty());
    app.declare_route_tree(parties()).unwrap();
    app.declare_route_tree(browser()).unwrap();
    let names: Vec<String> = app.route_trees().into_iter().map(|t| t.prefix).collect();
    assert_eq!(names, ["par", "web"]);
    // The start takes them as they are.
    let (app2, auth) = make_app();
    let state = HttpState::new(app2.dispatcher.clone(), auth);
    state.set_route_trees(app.route_trees()).unwrap();
    assert_eq!(state.route_tree_paths(), ["/api/par/", "/api/web/"]);
}

// ---- what a cache and a rate must not do ----------------------------------------------------

/// A route's cache rule is for its own answers. A refusal says `no-store`, and every answer tells a
/// cache that it depends on the header the key is read from.
#[tokio::test]
async fn a_cache_rule_is_only_for_a_success_and_every_answer_varies_on_the_key() {
    let mut t = parties();
    t.routes[0].cache = Some("public, max-age=3600".into());
    let g = build(vec![t], &[]).unwrap();
    let root = token(&g.r, "root").await;
    let key = key_for(&g, &root, "cacher", "base.user", "parties@1").await;
    let auth = bearer(&key);
    let ok = call(
        &g.r,
        "GET",
        "/api/par/parties",
        &[("authorization", auth.as_str())],
        None,
    )
    .await;
    assert_eq!(ok.status, 200, "{}", ok.text);
    assert_eq!(ok.header("cache-control"), "public, max-age=3600");
    assert!(
        ok.all("vary")
            .to_ascii_lowercase()
            .contains("authorization"),
        "{}",
        ok.all("vary")
    );
    let bad_key = bearer("not-a-key");
    for (what, headers) in [
        ("no key", vec![]),
        ("a wrong key", vec![("authorization", bad_key.as_str())]),
    ] {
        let r = call(&g.r, "GET", "/api/par/parties", &headers, None).await;
        assert_eq!(r.status, 401, "{what}: {}", r.text);
        assert_eq!(r.header("cache-control"), "no-store", "{what}");
        assert!(
            r.all("vary").to_ascii_lowercase().contains("authorization"),
            "{what}"
        );
    }
    let r = call(
        &g.r,
        "GET",
        "/api/par/parties?limit=x",
        &[("authorization", auth.as_str())],
        None,
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.text);
    assert_eq!(r.header("cache-control"), "no-store");
}

/// The route's own rate and its group are checked before the body is read: a caller at the limit
/// who sends a body over the route's limit is told 429, and the refused call still counts.
#[tokio::test]
async fn the_rate_of_a_route_is_checked_before_its_body_is_read() {
    let t = RouteTree::new("parties", "par").route(
        Route::new(
            "par.rated",
            "parties@1",
            Verb::Post,
            "/rated",
            "party.create",
            "base.user",
        )
        .bind(Bind::body("name", "title").required())
        .render(Render::Record(people()))
        .body_limit(64)
        .rate_per_minute(1),
    );
    let g = build(vec![t], &[]).unwrap();
    let root = token(&g.r, "root").await;
    let key = key_for(&g, &root, "rater", "base.user", "parties@1").await;
    let auth = bearer(&key);
    let h = [
        ("authorization", auth.as_str()),
        ("content-type", "application/json"),
    ];
    let first = call(&g.r, "POST", "/api/par/rated", &h, Some(r#"{"title":"a"}"#)).await;
    assert_eq!(first.status, 200, "{}", first.text);
    let big = format!(r#"{{"title":"{}"}}"#, "x".repeat(1000));
    let second = call(&g.r, "POST", "/api/par/rated", &h, Some(&big)).await;
    assert_eq!(second.status, 429, "{}", second.text);
    assert!(second.header("retry-after").parse::<u64>().unwrap() >= 1);
    // A caller outside the route's group who sends a body over the limit is refused for the group
    // (404, as the permissions test says), not for the size: the body was never read.
    let outside = key_for(&g, &root, "outsider", "crm.user", "parties@1").await;
    let auth = bearer(&outside);
    let h = [
        ("authorization", auth.as_str()),
        ("content-type", "application/json"),
    ];
    let refused = call(&g.r, "POST", "/api/par/rated", &h, Some(&big)).await;
    assert_eq!(refused.status, 404, "{}", refused.text);
    assert_eq!(
        refused.json()["error"],
        json!("not found"),
        "{}",
        refused.text
    );
}

/// A list route over `search` passes on the cursor of the next page, so a caller can page to the
/// end through the route (D78's keyset paging), and says whether the total is exact.
#[tokio::test]
async fn a_search_route_carries_the_cursor_of_the_next_page() {
    let t = RouteTree::new("parties", "par").route(
        Route::new(
            "par.pages",
            "parties@1",
            Verb::Get,
            "/pages",
            "party.search",
            "base.user",
        )
        .bind(Bind::fixed(
            "order",
            json!([{"field": "name", "dir": "asc"}]),
        ))
        .bind(Bind::query("limit", "limit").int().required())
        .bind(Bind::query("after", "after"))
        .render(Render::Rows {
            fields: people(),
            wrap: Some("items".into()),
            total: Some("total".into()),
            carry: vec![
                Out::new("cursor", "next"),
                Out::new("estimated", "total_is_estimate"),
            ],
        }),
    );
    let g = build(vec![t], &[]).unwrap();
    let root = token(&g.r, "root").await;
    for name in ["Bea Example", "Cy Example", "Di Example"] {
        let (st, b) = post(
            &g.r,
            Some(&root),
            "/api/party/create",
            json!({"name": name}),
        )
        .await;
        assert_eq!(st, 200, "{b}");
    }
    let key = key_for(&g, &root, "pager", "base.user", "parties@1").await;
    let auth = bearer(&key);
    let h = [("authorization", auth.as_str())];
    let mut seen: Vec<String> = Vec::new();
    let mut total = None;
    let mut path = "/api/par/pages?limit=2".to_string();
    for _ in 0..20 {
        let page = call(&g.r, "GET", &path, &h, None).await;
        assert_eq!(page.status, 200, "{}", page.text);
        let v = page.json();
        assert_eq!(v["estimated"], json!(false), "{}", page.text);
        total = v["total"].as_u64();
        let items = v["items"].as_array().unwrap();
        assert!(items.len() <= 2, "{}", page.text);
        seen.extend(items.iter().map(|r| r["id"].as_str().unwrap().to_string()));
        match &v["cursor"] {
            J::Null => break,
            J::String(c) => {
                let c: String = url::form_urlencoded::byte_serialize(c.as_bytes()).collect();
                path = format!("/api/par/pages?limit=2&after={c}");
            }
            other => panic!("the cursor is a string or null: {other}"),
        }
    }
    let total = total.expect("the search counts its matches") as usize;
    assert!(total >= 4, "{total}");
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        (seen.len(), unique.len()),
        (total, total),
        "every party once, through the route"
    );
}

/// `KeyReader::custom` is where a build plugs in its own spelling of a key.
#[tokio::test]
async fn a_custom_key_reader_is_the_plug_in_for_a_build_spelling() {
    let reader = KeyReader::custom("x-token: key <value>", &["x-token"], false, |h, _| {
        let mut all = h.get_all("x-token").iter();
        match (all.next().and_then(|v| v.to_str().ok()), all.next()) {
            (Some(v), None) => v
                .strip_prefix("key ")
                .map(|k| Credential::Key(k.to_string()))
                .unwrap_or(Credential::Absent),
            _ => Credential::Absent,
        }
    });
    let g = build(vec![parties().reader(reader)], &[]).unwrap();
    let root = token(&g.r, "root").await;
    let key = key_for(&g, &root, "plugged", "base.user", "parties@1").await;
    let spelled = format!("key {key}");
    let ok = call(
        &g.r,
        "GET",
        "/api/par/parties",
        &[("x-token", spelled.as_str())],
        None,
    )
    .await;
    assert_eq!(ok.status, 200, "{}", ok.text);
    assert!(ok.all("vary").to_ascii_lowercase().contains("x-token"));
    // The spelling of another reader finds nothing, and so does a bare key in the custom header.
    let auth = bearer(&key);
    for headers in [
        vec![("authorization", auth.as_str())],
        vec![("x-token", key.as_str())],
    ] {
        let r = call(&g.r, "GET", "/api/par/parties", &headers, None).await;
        assert_eq!(r.status, 401, "{}", r.text);
    }
}

// ---- a reader per route and several candidate keys (Decision 14) ------------------------------

/// The candidates with real service keys: a wrong first one and a right second one, the group
/// deciding between two keys that both resolve, what is counted, and no key in the security log.
#[tokio::test]
async fn several_candidate_keys_are_tried_in_order_with_real_keys() {
    let reader = KeyReader::in_order([
        KeyReader::bearer(),
        KeyReader::header("x-api-key"),
        KeyReader::query("apikey"),
    ]);
    let mut tree = parties().key_in_url();
    // Only the list route has the reader of its own; the tree keeps the bearer header.
    tree.routes[0].reader = Some(reader);
    let g = build(vec![tree], &[]).unwrap();
    let root = token(&g.r, "root").await;
    let good = key_for(&g, &root, "cand-good", "base.user", "parties@1").await;
    let outside = key_for(&g, &root, "cand-outside", "crm.user", "parties@1").await;
    let elsewhere = key_for(&g, &root, "cand-elsewhere", "base.user", "elsewhere@1").await;
    let day = || {
        obop_commands::audit::rfc3339(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        )[..10]
            .replace('-', "")
    };
    let before = day();
    let path = "/api/par/parties";
    let junk = bearer("obop_svc_made_up");
    // A wrong first candidate and a right second one, in a header and in the query.
    let ok = call(
        &g.r,
        "GET",
        path,
        &[("authorization", &junk), ("x-api-key", &good)],
        None,
    )
    .await;
    assert_eq!(ok.status, 200, "{}", ok.text);
    let ok = call(
        &g.r,
        "GET",
        &format!("{path}?apikey={good}"),
        &[("authorization", &bearer(&elsewhere))],
        None,
    )
    .await;
    assert_eq!(ok.status, 200, "{}", ok.text);
    // The first key resolves and may not call the route, the second may.
    let out = bearer(&outside);
    let ok = call(
        &g.r,
        "GET",
        path,
        &[("authorization", &out), ("x-api-key", &good)],
        None,
    )
    .await;
    assert_eq!(ok.status, 200, "{}", ok.text);
    // Alone it is refused as before, and so is a wrong-door key beside an unknown one.
    let refused = call(&g.r, "GET", path, &[("authorization", &out)], None).await;
    assert_eq!(refused.status, 404, "{}", refused.text);
    let door = call(
        &g.r,
        "GET",
        path,
        &[("authorization", &junk), ("x-api-key", &elsewhere)],
        None,
    )
    .await;
    assert_eq!(door.status, 403, "{}", door.text);
    for r in [&refused, &door] {
        for key in [&good, &outside, &elsewhere] {
            let shown = format!("{} {:?}", r.text, r.h);
            assert!(!shown.contains(&key[9..]), "{shown}");
        }
    }
    // The other routes of the tree still read the bearer header only.
    let other = call(
        &g.r,
        "GET",
        "/api/par/parties/nope",
        &[("x-api-key", &good)],
        None,
    )
    .await;
    assert_eq!(other.status, 401, "{}", other.text);
    if before == day() {
        // One count a request, under the caller; not one a candidate.
        let n = |who: Option<&str>| g.state.route_calls("par.list", &before, "local", who);
        assert_eq!(n(Some("service:cand-good")), 3);
        assert_eq!(n(Some("service:cand-outside")), 1);
        assert_eq!(n(Some("refused")), 1);
        assert_eq!(n(Some("unknown")), 0);
        assert_eq!(n(None), 5);
    }
    let (s, b) = post(
        &g.r,
        Some(&root),
        "/api/security_event/list",
        json!({"limit": 200}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let log = b.to_string();
    for key in [&good, &outside, &elsewhere] {
        assert!(
            !log.contains(&key["obop_svc_".len()..]),
            "a key is in the log"
        );
    }
}
