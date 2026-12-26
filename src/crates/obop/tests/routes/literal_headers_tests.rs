//! D102 Decision 20 (RT3): literal response headers per route and tree, the switch for the headers
//! of obop's own, and the verbatim headers of an upstream service on a pass-through, through the
//! whole program: the real router, the real dispatcher with the stock modules, the real
//! authenticator and service keys, and a stand-in upstream service on a loopback port that these
//! tests start (nothing else is called). The functions below are the acceptance tests of the
//! record.

use crate::app::App;
use crate::login::{PW, post, token};
use crate::route_client::{Got, bearer, call};
use obop_auth::{Auth, AuthConfig};
use obop_commands::Authenticator;
use obop_http::HttpState;
use obop_http::mcp::McpConfig;
use obop_http::passthrough::{Fallback, Owner, Upstream};
use obop_http::routes::{
    Bind, CorsMode, KeyReader, Literal, Out, Preflight, Render, Route, RouteError, RouteTree, Verb,
};
use serde_json::json;
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const APP: &str = "https://app.example.com";
const EVIL: &str = "https://evil.example";

// ---- the rig ---------------------------------------------------------------------------------

struct Rig {
    r: axum::Router,
}

fn make_app() -> (App, Arc<Auth>) {
    make_app_over(App::new())
}

fn make_app_over(app: App) -> (App, Arc<Auth>) {
    app.seed_demo();
    let auth = Arc::new(Auth::with_test_config(
        app.store.backend(),
        AuthConfig::insecure_dev(),
    ));
    for (name, groups) in [
        ("root", vec!["platform.admin"]),
        ("opr", vec!["routes.operator"]),
    ] {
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

fn build(trees: Vec<RouteTree>) -> Result<Rig, RouteError> {
    let (app, auth) = make_app();
    build_over(app, auth, trees)
}

fn build_over(app: App, auth: Arc<Auth>, trees: Vec<RouteTree>) -> Result<Rig, RouteError> {
    let state = HttpState::with_mcp(
        app.dispatcher.clone(),
        auth,
        McpConfig {
            allowed_origins: vec![APP.to_string()],
            ..McpConfig::default()
        },
    );
    // The connectors' runtime, as `obop serve` sets it before the trees; the stand-in upstream
    // service is plain http on loopback, so the test says so (a test cannot set the environment).
    state.set_connectors(obop_connectors::Runtime::new(
        app.store.backend(),
        app.dispatcher.clone(),
        obop_connectors::secretbox::SecretBox::for_tests(),
        obop_connectors::runtime::Config {
            allow_loopback: true,
            public_url: None,
            ..obop_connectors::runtime::Config::default()
        },
    ));
    state.set_route_trees(trees)?;
    let r = obop_http::router(state.clone(), None);
    Ok(Rig { r })
}

async fn key_for(g: &Rig, root: &str, name: &str, contracts: &str) -> String {
    let (s, b) = post(
        &g.r,
        Some(root),
        "/api/service_account/add",
        json!({"id": name, "description": "a test", "groups": "base.user"}),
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

fn names(g: &Got) -> BTreeSet<String> {
    g.h.keys().map(|k| k.as_str().to_string()).collect()
}

fn set(of: &[&str]) -> BTreeSet<String> {
    of.iter().map(|s| s.to_string()).collect()
}

// ---- the lists -------------------------------------------------------------------------------

/// The hand-written headers of an outside contract: the same list on every answer, and the answer
/// to `OPTIONS` with its own.
const CORS: [(&str, &str); 4] = [
    ("Cache-Control", "no-store"),
    ("Access-Control-Allow-Origin", "*"),
    ("Access-Control-Allow-Methods", "GET, OPTIONS"),
    (
        "Access-Control-Allow-Headers",
        "Content-Type, Authorization, x-client-key",
    ),
];

fn contract_list() -> Literal {
    let mut l = Literal::new();
    for (n, v) in CORS {
        l = l.header(n, v);
    }
    l.preflight(
        Preflight::new(204)
            .header("Access-Control-Allow-Origin", "*")
            .header("Access-Control-Allow-Methods", "GET, OPTIONS")
            .header(
                "Access-Control-Allow-Headers",
                "Content-Type, Authorization, x-client-key",
            )
            .header("Access-Control-Max-Age", "86400"),
    )
}

fn list_route(id: &str, path: &str) -> Route {
    Route::new(id, "lit@1", Verb::Get, path, "party.search", "base.user")
        .bind(Bind::fixed("limit", json!(1)))
        .render(Render::Rows {
            fields: vec![Out::same("id")],
            wrap: Some("items".into()),
            total: None,
            carry: vec![],
        })
}

/// A tree that speaks a contract's literal headers and sends nothing of obop's own.
fn literal_tree() -> RouteTree {
    RouteTree::new("lit", "lit")
        .literal(contract_list())
        .obop_headers(false)
        .route(list_route("lit.list", "/parties"))
}

async fn auth_of(g: &Rig, name: &str, contracts: &str) -> String {
    let root = token(&g.r, "root").await;
    bearer(&key_for(g, &root, name, contracts).await)
}

fn expect_text(got: &Got, name: &str, value: &str) {
    assert_eq!(got.header(name), value, "{name} of {}", got.status);
}

// ---- local answers, byte for byte ------------------------------------------------------------

#[tokio::test]
async fn a_literal_list_is_on_every_answer_of_a_route_and_nothing_generated_is() {
    let g = build(vec![literal_tree()]).unwrap();
    let ok_auth = auth_of(&g, "lit-a", "lit@1").await;
    let other_auth = auth_of(&g, "lit-b", "elsewhere@1").await;

    let mut answers: Vec<(&str, Got)> = Vec::new();
    answers.push((
        "success",
        call(
            &g.r,
            "GET",
            "/api/lit/parties",
            &[("authorization", &ok_auth)],
            None,
        )
        .await,
    ));
    answers.push((
        "no key",
        call(&g.r, "GET", "/api/lit/parties", &[], None).await,
    ));
    answers.push((
        "unknown key",
        call(
            &g.r,
            "GET",
            "/api/lit/parties",
            &[("authorization", "Bearer obop_svc_nope")],
            None,
        )
        .await,
    ));
    answers.push((
        "other contract",
        call(
            &g.r,
            "GET",
            "/api/lit/parties",
            &[("authorization", &other_auth)],
            None,
        )
        .await,
    ));
    answers.push((
        "no such path",
        call(
            &g.r,
            "GET",
            "/api/lit/nothing",
            &[("authorization", &ok_auth)],
            None,
        )
        .await,
    ));
    answers.push((
        "wrong method",
        call(
            &g.r,
            "DELETE",
            "/api/lit/parties",
            &[("authorization", &ok_auth)],
            None,
        )
        .await,
    ));
    let statuses: Vec<(&str, u16)> = answers.iter().map(|(w, g)| (*w, g.status)).collect();
    assert_eq!(statuses[0], ("success", 200), "{}", answers[0].1.text);
    assert_eq!(statuses[1].1, 401);
    assert_eq!(statuses[2].1, 401);
    assert_eq!(statuses[3].1, 403, "a key of another contract is refused");
    assert_eq!(statuses[4].1, 404);
    assert_eq!(statuses[5].1, 405);

    for (what, got) in &answers {
        // The tree's own 404 and 405 carry the tree's list too; the 405 also says its `Allow`.
        for (n, v) in CORS {
            expect_text(got, n, v);
        }
        assert!(!got.has("x-obop-contract"), "{what}");
        assert!(!got.has("x-obop-served-by"), "{what}");
        assert!(!got.has("vary"), "{what}: no generated Vary");
        assert!(!got.has("access-control-expose-headers"), "{what}");
        assert!(!got.has("access-control-max-age"), "{what}");
        let own: BTreeSet<String> = names(got)
            .into_iter()
            .filter(|n| !CORS.iter().any(|(c, _)| c.eq_ignore_ascii_case(n)))
            .collect();
        let allowed = set(&[
            "content-type",
            "content-length",
            "allow",
            "www-authenticate",
        ]);
        assert!(
            own.is_subset(&allowed),
            "{what}: headers beyond the list and the answer's own: {own:?}"
        );
    }
}

#[tokio::test]
async fn the_default_cache_rule_and_the_key_vary_are_not_added_to_a_literal_route() {
    // The same route without a literal list gets both, so the absence above is the policy's.
    let plain = RouteTree::new("lit", "lit")
        .cors(CorsMode::Open)
        .route(list_route("lit.list", "/parties"));
    let g = build(vec![plain]).unwrap();
    let auth = auth_of(&g, "lit-c", "lit@1").await;
    let got = call(
        &g.r,
        "GET",
        "/api/lit/parties",
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(got.status, 200);
    assert_eq!(got.header("cache-control"), "no-store");
    assert_eq!(got.header("x-obop-contract"), "lit@1");
    assert_eq!(got.header("access-control-allow-origin"), "*");
    assert!(got.has("access-control-expose-headers"));

    // A literal list that does not say Cache-Control sends none (Q239).
    let bare = RouteTree::new("lit", "lit")
        .literal(Literal::new().header("x-contract-note", "a"))
        .route(list_route("lit.list", "/parties"));
    let g = build(vec![bare]).unwrap();
    let auth = auth_of(&g, "lit-d", "lit@1").await;
    let got = call(
        &g.r,
        "GET",
        "/api/lit/parties",
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(got.status, 200);
    assert!(!got.has("cache-control"));
    assert!(!got.has("vary"));
    assert_eq!(got.header("x-contract-note"), "a");
    // The contract header is the tree's own switch, and it stays on here.
    assert_eq!(got.header("x-obop-contract"), "lit@1");
}

// ---- the preflight ---------------------------------------------------------------------------

#[tokio::test]
async fn the_literal_preflight_is_the_same_answer_whatever_the_request_says() {
    let g = build(vec![literal_tree()]).unwrap();
    let asks: Vec<Vec<(&str, &str)>> = vec![
        vec![],
        vec![("origin", APP)],
        vec![
            ("origin", EVIL),
            ("access-control-request-method", "GET"),
            ("access-control-request-headers", "authorization"),
        ],
        vec![
            ("origin", "null"),
            ("access-control-request-method", "PUT"),
            ("access-control-request-headers", "x-anything, x-else"),
        ],
        vec![("origin", "https://a.example"), ("x-note", "ignored")],
    ];
    let mut first: Option<(u16, Vec<(String, String)>)> = None;
    for ask in asks {
        let got = call(&g.r, "OPTIONS", "/api/lit/parties", &ask, None).await;
        let mut hs: Vec<(String, String)> = got
            .h
            .iter()
            .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap().to_string()))
            .collect();
        hs.sort();
        match &first {
            None => first = Some((got.status, hs)),
            Some(f) => assert_eq!(f, &(got.status, hs), "{ask:?}"),
        }
    }
    let (status, hs) = first.unwrap();
    assert_eq!(status, 204);
    assert_eq!(
        hs,
        vec![
            (
                "access-control-allow-headers".to_string(),
                "Content-Type, Authorization, x-client-key".to_string()
            ),
            (
                "access-control-allow-methods".to_string(),
                "GET, OPTIONS".to_string()
            ),
            ("access-control-allow-origin".to_string(), "*".to_string()),
            ("access-control-max-age".to_string(), "86400".to_string()),
            ("content-length".to_string(), "0".to_string()),
        ],
        "exactly the answer the build wrote: no Vary, no Allow, no X-Obop-*"
    );
    // The same for a path with no route of its own: the tree's 404 carries the tree's list.
    let none = call(&g.r, "OPTIONS", "/api/lit/nothing", &[], None).await;
    assert_eq!(none.status, 404);
    assert_eq!(none.header("access-control-allow-origin"), "*");
}

#[tokio::test]
async fn a_literal_route_without_a_preflight_refuses_a_cross_origin_one_and_a_chosen_status_is_kept()
 {
    let tree = RouteTree::new("lit", "lit")
        .literal(Literal::new().header("x-list", "1"))
        .route(list_route("lit.list", "/parties"))
        .route(
            list_route("lit.refuse", "/refused")
                .literal(Literal::new().preflight(Preflight::new(405).header("x-refused", "yes"))),
        );
    let g = build(vec![tree]).unwrap();
    let ask = [
        ("origin", APP),
        ("access-control-request-method", "GET"),
        ("access-control-request-headers", "authorization"),
    ];
    let none = call(&g.r, "OPTIONS", "/api/lit/parties", &ask, None).await;
    assert_eq!(none.status, 403, "as a route whose mode is None");
    assert!(!none.has("access-control-allow-origin"));
    assert!(!none.has("x-list"), "a refused preflight carries nothing");
    // A plain OPTIONS says which methods the path has, as on every route.
    let plain = call(&g.r, "OPTIONS", "/api/lit/parties", &[], None).await;
    assert_eq!(plain.status, 204);
    assert_eq!(plain.header("allow"), "GET, HEAD, OPTIONS");
    let refused = call(&g.r, "OPTIONS", "/api/lit/refused", &ask, None).await;
    assert_eq!(refused.status, 405);
    expect_text(&refused, "x-refused", "yes");
    assert!(
        !refused.has("x-list"),
        "the route's list replaced the tree's"
    );
}

// ---- the switches ----------------------------------------------------------------------------

#[tokio::test]
async fn a_route_can_replace_the_trees_list_switch_it_off_or_choose_a_generated_mode() {
    let tree = RouteTree::new("lit", "lit")
        .literal(contract_list())
        .route(list_route("lit.tree", "/tree"))
        .route(
            list_route("lit.own", "/own").literal(
                Literal::new()
                    .header("Access-Control-Allow-Origin", "https://app.example.com")
                    .header("x-own", "yes"),
            ),
        )
        .route(list_route("lit.off", "/off").literal(Literal::new()))
        .route(list_route("lit.generated", "/generated").cors(CorsMode::Open));
    let g = build(vec![tree]).unwrap();
    let auth = auth_of(&g, "lit-e", "lit@1").await;
    let get = |p: &'static str| {
        let (r, a) = (g.r.clone(), auth.clone());
        async move { call(&r, "GET", p, &[("authorization", &a)], None).await }
    };
    let t = get("/api/lit/tree").await;
    assert_eq!(t.status, 200);
    expect_text(&t, "access-control-allow-origin", "*");
    expect_text(&t, "cache-control", "no-store");
    expect_text(&t, "x-obop-contract", "lit@1");

    let own = get("/api/lit/own").await;
    expect_text(
        &own,
        "access-control-allow-origin",
        "https://app.example.com",
    );
    expect_text(&own, "x-own", "yes");
    assert!(
        !own.has("cache-control"),
        "the route's list replaced the tree's"
    );
    assert!(!own.has("access-control-allow-methods"));

    let off = get("/api/lit/off").await;
    assert_eq!(off.status, 200);
    assert_eq!(
        names(&off),
        set(&["content-type", "content-length", "x-obop-contract"]),
        "an empty list: no cross-origin, cache or Vary header at all"
    );

    let generated = get("/api/lit/generated").await;
    expect_text(&generated, "access-control-allow-origin", "*");
    assert!(
        generated.has("access-control-expose-headers"),
        "obop's own answer"
    );
    expect_text(&generated, "cache-control", "no-store");
    assert!(
        !generated.has("access-control-allow-methods"),
        "not the tree's list"
    );
}

#[tokio::test]
async fn the_headers_of_obops_own_are_a_switch_per_tree() {
    let on = RouteTree::new("lit", "lit")
        .literal(Literal::new())
        .route(list_route("lit.list", "/parties"));
    let off = on.clone().obop_headers(false);
    for (tree, want) in [(on, true), (off, false)] {
        let g = build(vec![tree]).unwrap();
        let auth = auth_of(&g, "lit-f", "lit@1").await;
        for (method, path, a) in [
            ("GET", "/api/lit/parties", Some(&auth)),
            ("GET", "/api/lit/parties", None),
            ("DELETE", "/api/lit/parties", Some(&auth)),
            ("OPTIONS", "/api/lit/parties", None),
        ] {
            let hs: Vec<(&str, &str)> = a
                .map(|a| vec![("authorization", a.as_str())])
                .unwrap_or_default();
            let got = call(&g.r, method, path, &hs, None).await;
            // Only an answer of a route carries the contract: not the 405 or the preflight.
            let route_answer = method == "GET";
            assert_eq!(
                got.has("x-obop-contract"),
                want && route_answer,
                "{method} {}",
                got.status
            );
            assert!(!got.has("x-obop-served-by"));
        }
    }
}

/// A wrong method at a path of a route that has its own list, or the empty one, is answered with
/// that list and not the tree's (the 405 is an answer of the route's path).
#[tokio::test]
async fn the_405_of_a_path_carries_the_list_of_the_route_there() {
    let tree = RouteTree::new("lit", "lit")
        .literal(contract_list())
        .route(list_route("lit.tree", "/tree"))
        .route(
            list_route("lit.own", "/own").literal(
                Literal::new()
                    .header("Access-Control-Allow-Origin", "https://app.example.com")
                    .header("x-own", "yes"),
            ),
        )
        .route(list_route("lit.off", "/off").literal(Literal::new()))
        .route(list_route("lit.generated", "/generated").cors(CorsMode::Open))
        // Two routes at one path with different lists: no one is the route the caller meant.
        .route(list_route("lit.a", "/mixed").literal(Literal::new().header("x-a", "1")))
        .route(
            Route::new(
                "lit.b",
                "lit@1",
                Verb::Post,
                "/mixed",
                "party.search",
                "base.user",
            )
            .bind(Bind::fixed("limit", json!(1)))
            .render(Render::Rows {
                fields: vec![Out::same("id")],
                wrap: Some("items".into()),
                total: None,
                carry: vec![],
            })
            .literal(Literal::new().header("x-b", "1")),
        );
    let g = build(vec![tree]).unwrap();
    let del = |p: &'static str| {
        let r = g.r.clone();
        async move { call(&r, "DELETE", p, &[], None).await }
    };
    let tree_405 = del("/api/lit/tree").await;
    assert_eq!(tree_405.status, 405);
    expect_text(&tree_405, "access-control-allow-origin", "*");
    expect_text(&tree_405, "cache-control", "no-store");
    assert!(!tree_405.has("x-obop-contract"), "never on a 405");

    let own = del("/api/lit/own").await;
    assert_eq!(own.status, 405);
    expect_text(
        &own,
        "access-control-allow-origin",
        "https://app.example.com",
    );
    expect_text(&own, "x-own", "yes");
    assert_eq!(
        names(&own),
        set(&[
            "access-control-allow-origin",
            "x-own",
            "allow",
            "content-type",
            "content-length"
        ]),
        "the route's list, not the tree's"
    );

    let off = del("/api/lit/off").await;
    assert_eq!(off.status, 405);
    assert_eq!(
        names(&off),
        set(&["allow", "content-type", "content-length"]),
        "an empty list sends nothing, a 405 included"
    );

    let generated = del("/api/lit/generated").await;
    assert_eq!(generated.status, 405);
    assert!(
        !generated.has("access-control-allow-methods"),
        "not the tree's list"
    );

    let mixed = del("/api/lit/mixed").await;
    assert_eq!(mixed.status, 405);
    expect_text(&mixed, "access-control-allow-origin", "*");
    assert!(!mixed.has("x-a") && !mixed.has("x-b"));
}

/// `Access-Control-Expose-Headers` of a generated mode does not name a header that is not sent.
#[tokio::test]
async fn a_tree_without_the_contract_header_does_not_expose_it() {
    for (on, want) in [
        (true, "Retry-After, X-Obop-Contract, ETag, WWW-Authenticate"),
        (false, "Retry-After, ETag, WWW-Authenticate"),
    ] {
        let tree = RouteTree::new("lit", "lit")
            .obop_headers(on)
            .route(list_route("lit.open", "/open").cors(CorsMode::Open));
        let g = build(vec![tree]).unwrap();
        let auth = auth_of(&g, "lit-x", "lit@1").await;
        let got = call(
            &g.r,
            "GET",
            "/api/lit/open",
            &[("authorization", &auth)],
            None,
        )
        .await;
        assert_eq!(got.status, 200);
        expect_text(&got, "access-control-expose-headers", want);
        assert_eq!(got.has("x-obop-contract"), on);
    }
}

/// The 503 of a storage fault (D74) on a literal route keeps the `access-control-*`, `Vary` and
/// security headers of the route and nothing else of the list, is `no-store`, and says what became
/// of the request, also when the tree sends no header of obop's own.
#[tokio::test]
async fn a_storage_fault_on_a_literal_route_keeps_the_cross_origin_headers_and_no_other_pair() {
    use obop_storage::testing::{Flaky, Mode};
    let (flaky, backend) = Flaky::memory();
    let (app, auth) = make_app_over(App::with_store(obop_commands::Store::over(backend)));
    let tree = RouteTree::new("lit", "lit")
        .literal(
            Literal::new()
                .header("Access-Control-Allow-Origin", "*")
                .header("Cache-Control", "public, max-age=60")
                .header("x-pair", "kept-or-not"),
        )
        .obop_headers(false)
        .route(list_route("lit.list", "/parties"));
    let g = build_over(app, auth, vec![tree]).unwrap();
    let auth = auth_of(&g, "lit-fault", "lit@1").await;
    let ok = call(
        &g.r,
        "GET",
        "/api/lit/parties",
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(ok.status, 200, "healthy: the list as written");
    expect_text(&ok, "x-pair", "kept-or-not");
    flaky.refuse_model("party", Mode::Reads);
    let got = call(
        &g.r,
        "GET",
        "/api/lit/parties",
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(got.status, 503, "{}", got.text);
    expect_text(&got, "access-control-allow-origin", "*");
    expect_text(&got, "cache-control", "no-store");
    expect_text(&got, "x-obop-applied", "none");
    assert!(!got.has("x-pair"), "no other pair of the list");
    assert!(!got.has("x-obop-contract"));
}

// ---- what a request cannot do ----------------------------------------------------------------

#[tokio::test]
async fn nothing_of_a_request_reaches_a_literal_header() {
    let g = build(vec![literal_tree()]).unwrap();
    let auth = auth_of(&g, "lit-g", "lit@1").await;
    let plain = call(
        &g.r,
        "GET",
        "/api/lit/parties",
        &[("authorization", &auth)],
        None,
    )
    .await;
    for hs in [
        vec![("origin", EVIL)],
        vec![("origin", "null")],
        vec![("origin", "https://x.example, https://y.example")],
        vec![("x-client-key", "k v"), ("x-note", "set-cookie: a=b")],
        vec![("access-control-request-method", "PUT")],
        vec![("host", "evil.example")],
    ] {
        let mut all = vec![("authorization", auth.as_str())];
        all.extend(hs.iter().copied());
        let got = call(&g.r, "GET", "/api/lit/parties", &all, None).await;
        assert_eq!(got.status, 200, "{hs:?}: {}", got.text);
        assert_eq!(names(&got), names(&plain), "{hs:?}");
        for n in names(&got) {
            if n != "content-length" {
                assert_eq!(got.header(&n), plain.header(&n), "{n} {hs:?}");
            }
        }
        assert!(!got.has("set-cookie"));
    }
}

// ---- refusals at start -----------------------------------------------------------------------

fn refusal(tree: RouteTree) -> String {
    match build(vec![tree]) {
        Ok(_) => panic!("the tree was accepted"),
        Err(e) => e.0,
    }
}

#[test]
fn a_literal_header_that_breaks_the_framing_or_sets_a_cookie_stops_the_start() {
    for name in [
        "Content-Length",
        "Transfer-Encoding",
        "Connection",
        "Set-Cookie",
        "Content-Encoding",
        "X-Obop-Served-By",
        "Content-Type",
    ] {
        let t = RouteTree::new("lit", "lit")
            .literal(Literal::new().header(name, "x"))
            .route(list_route("lit.list", "/parties"));
        let e = refusal(t);
        assert!(
            e.contains("literal headers")
                && e.to_ascii_lowercase().contains(&name.to_ascii_lowercase()),
            "{name}: {e}"
        );
        // On a route, on a preflight and on the fallback, the same rule.
        let t = RouteTree::new("lit", "lit")
            .route(list_route("lit.list", "/parties").literal(Literal::new().header(name, "x")));
        assert!(refusal(t).contains("literal headers"), "{name}");
        let t = RouteTree::new("lit", "lit").route(
            list_route("lit.list", "/parties")
                .literal(Literal::new().preflight(Preflight::new(204).header(name, "x"))),
        );
        assert!(refusal(t).contains("preflight"), "{name}");
        let t = RouteTree::new("lit", "lit")
            .upstream(
                Upstream::new("https://upstream.example")
                    .fallback(Fallback::new("lit@1").literal(Literal::new().header(name, "x"))),
            )
            .route(list_route("lit.list", "/parties"));
        assert!(refusal(t).contains("fallback"), "{name}");
    }
}

#[test]
fn a_value_with_a_line_break_stops_the_start() {
    let t = RouteTree::new("lit", "lit")
        .literal(Literal::new().header("x-note", "a\r\nset-cookie: s=1"))
        .route(list_route("lit.list", "/parties"));
    let e = refusal(t);
    assert!(e.contains("x-note") && !e.contains("s=1"), "{e}");
}

#[test]
fn a_literal_policy_and_a_mode_or_a_cache_value_of_the_same_route_stop_the_start() {
    let t = RouteTree::new("lit", "lit").route(
        list_route("lit.list", "/parties")
            .literal(Literal::new())
            .cors(CorsMode::Open),
    );
    assert!(refusal(t).contains("leave `cors` out"));
    let t = RouteTree::new("lit", "lit").route(
        list_route("lit.list", "/parties")
            .literal(Literal::new())
            .cache("public"),
    );
    assert!(refusal(t).contains("leave `cache` out"));
    // The tree's list reaches a route that has a `cache` of its own, which would be ignored.
    let t = RouteTree::new("lit", "lit")
        .literal(Literal::new())
        .route(list_route("lit.list", "/parties").cache("public"));
    assert!(refusal(t).contains("leave `cache` out"));
    // A route that chose a generated mode keeps its `cache` under a tree that has a list.
    let t = RouteTree::new("lit", "lit").literal(Literal::new()).route(
        list_route("lit.list", "/parties")
            .cors(CorsMode::None)
            .cache("public"),
    );
    assert!(build(vec![t]).is_ok());
    let t = RouteTree::new("lit", "lit")
        .upstream(
            Upstream::new("https://upstream.example").fallback(
                Fallback::new("lit@1")
                    .cors(CorsMode::Open)
                    .literal(Literal::new()),
            ),
        )
        .route(list_route("lit.list", "/parties"));
    assert!(refusal(t).contains("fallback"));
}

#[test]
fn a_wildcard_with_credentials_and_a_null_origin_stop_the_start() {
    let t = RouteTree::new("lit", "lit")
        .literal(
            Literal::new()
                .header("Access-Control-Allow-Origin", "*")
                .header("Access-Control-Allow-Credentials", "true"),
        )
        .route(list_route("lit.list", "/parties"));
    assert!(refusal(t).contains("Credentials"));
    let t = RouteTree::new("lit", "lit").route(list_route("lit.list", "/parties").literal(
        Literal::new().preflight(Preflight::new(204).header("access-control-allow-origin", "null")),
    ));
    assert!(refusal(t).contains("null"));
}

// ---- pass-through, headers as they came ------------------------------------------------------

#[derive(Clone, Debug)]
struct Seen {
    headers: Vec<(String, String)>,
}

struct Up {
    origin: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    /// The raw header lines the stand-in answers with, after the status line.
    lines: Arc<Mutex<Vec<String>>>,
}

fn start_upstream(lines: Vec<&str>) -> Up {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let lines: Arc<Mutex<Vec<String>>> =
        Arc::new(Mutex::new(lines.into_iter().map(String::from).collect()));
    let (s2, l2) = (seen.clone(), lines.clone());
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut c) = conn else { break };
            let (seen, lines) = (s2.clone(), l2.clone());
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = c.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                let headers = head
                    .split("\r\n")
                    .skip(1)
                    .filter_map(|l| l.split_once(':'))
                    .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
                    .collect();
                seen.lock().unwrap().push(Seen { headers });
                let body = br#"{"from":"upstream"}"#;
                let mut out = String::from("HTTP/1.1 200 OK\r\n");
                for l in lines.lock().unwrap().iter() {
                    out.push_str(l);
                    out.push_str("\r\n");
                }
                out.push_str(&format!(
                    "content-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                ));
                let _ = c.write_all(out.as_bytes());
                let _ = c.write_all(body);
            });
        }
    });
    Up {
        origin: format!("http://127.0.0.1:{port}"),
        seen,
        lines,
    }
}

/// A tree whose one route an upstream service can answer, under a literal list.
fn pass_tree(origin: &str, literal: Option<Literal>) -> RouteTree {
    let mut route = list_route("lit.list", "/parties").pass_through(Owner::Local);
    if let Some(l) = &literal {
        route = route.literal(l.clone());
    }
    RouteTree::new("lit", "lit")
        .reader(KeyReader::header("x-client-key"))
        .upstream(
            Upstream::new(origin)
                .timeout(Duration::from_secs(5))
                .fallback(Fallback::new("lit@1")),
        )
        .route(route)
}

async fn flip(g: &Rig, id: &str, owner: &str) {
    let t = token(&g.r, "opr").await;
    let (s, b) = post(
        &g.r,
        Some(&t),
        "/api/route_owner/set",
        json!({"id": id, "owner": owner}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
}

async fn client_key(g: &Rig, name: &str) -> String {
    let root = token(&g.r, "root").await;
    key_for(g, &root, name, "lit@1").await
}

#[tokio::test]
async fn a_literal_route_relays_the_upstream_headers_as_they_came_and_adds_none_of_its_own() {
    let up = start_upstream(vec![
        "content-type: application/json; charset=utf-8",
        "access-control-allow-origin: https://upstream.example",
        "access-control-expose-headers: x-total",
        "access-control-allow-credentials: true",
        "vary: Origin",
        "vary: x-client-key",
        "cache-control: public, max-age=60",
        "etag: \"u1\"",
        "x-total: 41",
        "x-multi: a",
        "x-multi: b",
        "content-encoding: identity",
        "connection: x-hop",
        "x-hop: not-for-the-caller",
        "keep-alive: timeout=5",
        "set-cookie: sid=1; Path=/",
        "set-cookie2: sid=2",
        "alt-svc: h3=\":443\"",
        "x-obop-served-by: breaker",
        "x-obop-contract: forged@9",
        "proxy-authenticate: Basic",
        "strict-transport-security: max-age=0",
        "clear-site-data: \"cookies\"",
        "nel: {\"max_age\":1}",
        "report-to: {}",
        "service-worker-allowed: /",
    ]);
    let g = build(vec![pass_tree(&up.origin, Some(contract_list()))]).unwrap();
    let key = client_key(&g, "lit-h").await;
    let ask = [("x-client-key", key.as_str())];

    // Local first: the build's list.
    let local = call(&g.r, "GET", "/api/lit/parties", &ask, None).await;
    assert_eq!(local.status, 200, "{}", local.text);
    for (n, v) in CORS {
        expect_text(&local, n, v);
    }
    assert_eq!(up.seen.lock().unwrap().len(), 0);

    flip(&g, "lit.list", "upstream").await;
    let got = call(&g.r, "GET", "/api/lit/parties", &ask, None).await;
    assert_eq!(got.status, 200, "{}", got.text);
    assert_eq!(got.text, r#"{"from":"upstream"}"#);
    // The upstream service's own headers, value for value.
    expect_text(&got, "content-type", "application/json; charset=utf-8");
    expect_text(
        &got,
        "access-control-allow-origin",
        "https://upstream.example",
    );
    expect_text(&got, "access-control-expose-headers", "x-total");
    expect_text(&got, "access-control-allow-credentials", "true");
    expect_text(&got, "cache-control", "public, max-age=60");
    expect_text(&got, "etag", "\"u1\"");
    expect_text(&got, "x-total", "41");
    expect_text(&got, "content-encoding", "identity");
    assert_eq!(
        got.all("vary"),
        "Origin, x-client-key",
        "a repeated header stays repeated"
    );
    assert_eq!(got.all("x-multi"), "a, b");
    assert_eq!(got.h.get_all("x-multi").iter().count(), 2);
    // None of the build's own pairs is added to it, and no header of obop's is invented.
    assert!(!got.has("access-control-allow-methods"));
    assert!(!got.has("access-control-allow-headers"));
    // What never goes through: hop-by-hop headers, the ones `Connection` names, cookies, Alt-Svc,
    // and anything in the namespace of obop.
    for n in [
        "x-hop",
        "keep-alive",
        "set-cookie",
        "set-cookie2",
        "alt-svc",
        "proxy-authenticate",
        "transfer-encoding",
        "strict-transport-security",
        "clear-site-data",
        "nel",
        "report-to",
        "service-worker-allowed",
    ] {
        assert!(!got.has(n), "{n} reached the caller");
    }
    // The two the upstream service forged are obop's own words: where the answer came from, and
    // the route's contract (this tree did not turn them off).
    expect_text(&got, "x-obop-served-by", "upstream");
    expect_text(&got, "x-obop-contract", "lit@1");
    assert_eq!(
        got.header("connection"),
        "",
        "the upstream's connection header is its own"
    );
    assert_eq!(
        names(&got),
        set(&[
            "content-type",
            "content-length",
            "access-control-allow-origin",
            "access-control-expose-headers",
            "access-control-allow-credentials",
            "cache-control",
            "etag",
            "x-total",
            "x-multi",
            "vary",
            "content-encoding",
            "x-obop-served-by",
            "x-obop-contract",
        ])
    );
    // What the stand-in was sent: the key as it came, and nothing the caller did not allow.
    let seen = up.seen.lock().unwrap().last().cloned().unwrap();
    assert!(
        seen.headers
            .iter()
            .any(|(k, v)| k == "x-client-key" && *v == key)
    );
}

#[tokio::test]
async fn a_route_without_a_literal_policy_still_drops_the_upstream_cross_origin_headers() {
    let up = start_upstream(vec![
        "access-control-allow-origin: https://upstream.example",
        "x-total: 41",
        "set-cookie: sid=1",
        "x-obop-served-by: breaker",
    ]);
    let g = build(vec![pass_tree(&up.origin, None)]).unwrap();
    let key = client_key(&g, "lit-i").await;
    flip(&g, "lit.list", "upstream").await;
    let got = call(
        &g.r,
        "GET",
        "/api/lit/parties",
        &[("x-client-key", &key)],
        None,
    )
    .await;
    assert_eq!(got.status, 200, "{}", got.text);
    expect_text(&got, "x-total", "41");
    assert!(
        !got.has("access-control-allow-origin"),
        "the route's own mode answers"
    );
    assert!(!got.has("set-cookie"));
    assert_eq!(
        got.header("x-obop-served-by"),
        "upstream",
        "never the upstream's own word"
    );
    assert_eq!(got.header("x-obop-contract"), "lit@1");
    assert_eq!(got.header("cache-control"), "no-store");
}

#[tokio::test]
async fn obops_own_refusal_of_a_forwarded_call_carries_the_build_list_and_not_the_upstreams() {
    // Nothing listens at the port: the call cannot be made, and the 502 is obop's own.
    let dead = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://127.0.0.1:{}", l.local_addr().unwrap().port())
    };
    let g = build(vec![pass_tree(&dead, Some(contract_list()))]).unwrap();
    let key = client_key(&g, "lit-j").await;
    flip(&g, "lit.list", "upstream").await;
    let got = call(
        &g.r,
        "GET",
        "/api/lit/parties",
        &[("x-client-key", &key)],
        None,
    )
    .await;
    assert_eq!(got.status, 502, "{}", got.text);
    for (n, v) in CORS {
        expect_text(&got, n, v);
    }
    // The tree keeps the headers of obop's own here: it did not turn them off.
    assert_eq!(got.header("x-obop-served-by"), "upstream");
}

#[tokio::test]
async fn the_switch_also_takes_x_obop_served_by_off_a_pass_through_route() {
    let up = start_upstream(vec!["x-total: 1"]);
    let g = build(vec![
        pass_tree(&up.origin, Some(Literal::new())).obop_headers(false),
    ])
    .unwrap();
    let key = client_key(&g, "lit-k").await;
    let ask = [("x-client-key", key.as_str())];
    let local = call(&g.r, "GET", "/api/lit/parties", &ask, None).await;
    assert_eq!(local.status, 200, "{}", local.text);
    assert!(!local.has("x-obop-served-by") && !local.has("x-obop-contract"));
    flip(&g, "lit.list", "upstream").await;
    let got = call(&g.r, "GET", "/api/lit/parties", &ask, None).await;
    assert_eq!(got.status, 200);
    expect_text(&got, "x-total", "1");
    assert!(!got.has("x-obop-served-by") && !got.has("x-obop-contract"));
    // A path no route has goes to the fallback, whose answer is the upstream service's here.
    let other = call(&g.r, "GET", "/api/lit/other", &ask, None).await;
    assert_eq!(other.status, 200, "{}", other.text);
    assert!(!other.has("x-obop-served-by") && !other.has("x-obop-contract"));
    // The preflight and the 405 that the instance always gives itself.
    let pre = call(&g.r, "OPTIONS", "/api/lit/parties", &[], None).await;
    assert!(!pre.has("x-obop-served-by"));
    let no = call(&g.r, "DELETE", "/api/lit/parties", &ask, None).await;
    assert_eq!(no.status, 405);
    assert!(!no.has("x-obop-served-by"));
    // A line the stand-in is told to add later still goes through (the list is read per call).
    up.lines.lock().unwrap().push("x-late: 1".into());
    let got = call(&g.r, "GET", "/api/lit/parties", &ask, None).await;
    expect_text(&got, "x-late", "1");
}

#[tokio::test]
async fn the_fallback_of_a_tree_can_have_a_literal_policy_too() {
    let up = start_upstream(vec![
        "access-control-allow-origin: https://upstream.example",
        "x-from: up",
    ]);
    let tree = RouteTree::new("lit", "lit")
        .reader(KeyReader::header("x-client-key"))
        .upstream(
            Upstream::new(&up.origin)
                .timeout(Duration::from_secs(5))
                .fallback(
                    Fallback::new("lit@1").literal(
                        Literal::new()
                            .preflight(Preflight::new(204).header("x-fallback-preflight", "1")),
                    ),
                ),
        )
        .route(list_route("lit.list", "/parties"));
    let g = build(vec![tree]).unwrap();
    let key = client_key(&g, "lit-l").await;
    let got = call(
        &g.r,
        "GET",
        "/api/lit/anything/else",
        &[("x-client-key", &key)],
        None,
    )
    .await;
    assert_eq!(got.status, 200, "{}", got.text);
    expect_text(
        &got,
        "access-control-allow-origin",
        "https://upstream.example",
    );
    expect_text(&got, "x-from", "up");
    let pre = call(&g.r, "OPTIONS", "/api/lit/anything/else", &[], None).await;
    assert_eq!(pre.status, 204);
    expect_text(&pre, "x-fallback-preflight", "1");
}
