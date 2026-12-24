//! D102 part 2, package R3 (the pass-through with an owner switch) through the whole program: the
//! real router, the real dispatcher with the stock modules, the real authenticator, and a stand-in
//! upstream service on a loopback port that these tests start (nothing else is called). Named
//! acceptance tests are the functions below. The tests that need to see the log of the server, the
//! breaker's clock and the limits are in `obop-http` (`passthrough_tests.rs`).

use crate::app::App;
use crate::login::{PW, post, token};
use crate::route_client::{Got, call};
use obop_auth::{Auth, AuthConfig};
use obop_commands::Authenticator;
use obop_http::HttpState;
use obop_http::mcp::McpConfig;
use obop_http::passthrough::{BreakerConfig, Fallback, Owner, Upstream};
use obop_http::routes::{Bind, CorsMode, Out, Render, Route, RouteError, RouteTree, Verb};
use serde_json::{Value as J, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ---- a stand-in upstream service -----------------------------------------------------------

/// What the stand-in saw of one request.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Clone)]
struct Behave {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

struct Up {
    origin: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    behave: Arc<Mutex<Behave>>,
}

impl Up {
    fn hits(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
    fn last(&self) -> Seen {
        self.seen.lock().unwrap().last().cloned().expect("a hit")
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        302 => "Found",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

fn start_upstream() -> Up {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let behave = Arc::new(Mutex::new(Behave {
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: br#"{"from":"upstream"}"#.to_vec(),
    }));
    let (s2, b2) = (seen.clone(), behave.clone());
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut c) = conn else { break };
            let (seen, behave) = (s2.clone(), b2.clone());
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    let n = c.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let mut lines = head.split("\r\n");
                let first = lines.next().unwrap_or("").to_string();
                let mut it = first.split(' ');
                let (method, target) = (
                    it.next().unwrap_or("").to_string(),
                    it.next().unwrap_or("").to_string(),
                );
                let headers: Vec<(String, String)> = lines
                    .filter_map(|l| l.split_once(':'))
                    .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
                    .collect();
                let want: usize = headers
                    .iter()
                    .find(|(k, _)| k == "content-length")
                    .and_then(|(_, v)| v.parse().ok())
                    .unwrap_or(0);
                while buf.len() < head_end + want {
                    let n = c.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                seen.lock().unwrap().push(Seen {
                    method: method.clone(),
                    target,
                    headers,
                    body: buf[head_end..].to_vec(),
                });
                let b = behave.lock().unwrap().clone();
                let mut out = format!("HTTP/1.1 {} {}\r\n", b.status, reason(b.status));
                for (k, v) in &b.headers {
                    out.push_str(&format!("{k}: {v}\r\n"));
                }
                out.push_str(&format!(
                    "content-length: {}\r\nconnection: close\r\n\r\n",
                    b.body.len()
                ));
                let _ = c.write_all(out.as_bytes());
                if method != "HEAD" {
                    let _ = c.write_all(&b.body);
                }
            });
        }
    });
    Up {
        origin: format!("http://127.0.0.1:{port}"),
        seen,
        behave,
    }
}

// ---- the rig -------------------------------------------------------------------------------

struct Rig {
    r: axum::Router,
    state: Arc<HttpState>,
}

fn make_app() -> (App, Arc<Auth>) {
    let app = App::new();
    app.seed_demo();
    let auth = Arc::new(Auth::with_test_config(
        app.store.backend(),
        AuthConfig::insecure_dev(),
    ));
    for (name, groups) in [
        ("root", vec!["platform.admin"]),
        ("opr", vec!["routes.operator"]),
        ("ada", vec!["base.user"]),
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
    build_with(trees, true)
}

/// The rig, with the connectors' runtime over the app's store as `obop serve` sets it before the
/// trees (D102 Decision 18). `allow_loopback` is what the runtime would have read from
/// `OBOP_CONNECTORS_ALLOW_LOOPBACK`: a test cannot set the environment of its process safely. The
/// stand-in upstream service is plain http on loopback, so the tests that reach it pass `true`.
fn build_with(trees: Vec<RouteTree>, allow_loopback: bool) -> Result<Rig, RouteError> {
    let (app, auth) = make_app();
    let state = HttpState::with_mcp(app.dispatcher.clone(), auth, McpConfig::default());
    state.set_connectors(obop_connectors::Runtime::new(
        app.store.backend(),
        app.dispatcher.clone(),
        obop_connectors::secretbox::SecretBox::for_tests(),
        obop_connectors::runtime::Config {
            allow_loopback,
            public_url: None,
            ..obop_connectors::runtime::Config::default()
        },
    ));
    state.set_route_trees(trees)?;
    let r = obop_http::router(state.clone(), None);
    Ok(Rig { r, state })
}

fn people() -> Vec<Out> {
    vec![Out::same("id"), Out::new("title", "name")]
}

/// A tree whose routes an upstream service can answer. `ext.list` and `ext.rename` start local;
/// `ext.rename` relays writes, `ext.create` does not; `ext.plain` cannot be forwarded at all.
fn ext(origin: &str) -> RouteTree {
    RouteTree::new("ext", "ext")
        .cors(CorsMode::Open)
        .reader(obop_http::routes::KeyReader::header("x-api-key"))
        .upstream(
            Upstream::new(origin)
                .timeout(Duration::from_secs(5))
                .fallback(Fallback::new("ext@1").allow_header("x-actor-email")),
        )
        .route(
            Route::new(
                "ext.list",
                "ext@1",
                Verb::Get,
                "/parties",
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
            .allow_header("x-actor-email")
            .pass_through(Owner::Local),
        )
        .route(
            Route::new(
                "ext.rename",
                "ext@1",
                Verb::Put,
                "/parties/{id}",
                "party.update",
                "base.user",
            )
            .bind(Bind::path("id", "id"))
            .bind(Bind::body("name", "title").required())
            .render(Render::Record(people()))
            .pass_through(Owner::Local)
            .relay_writes(),
        )
        .route(
            Route::new(
                "ext.create",
                "ext@1",
                Verb::Post,
                "/parties",
                "party.create",
                "base.user",
            )
            .bind(Bind::body("name", "title").required())
            .render(Render::Record(people()))
            .pass_through(Owner::Local),
        )
        .route(
            Route::new(
                "ext.plain",
                "ext@1",
                Verb::Get,
                "/plain",
                "party.search",
                "base.user",
            )
            .bind(Bind::fixed("limit", json!(1)))
            .render(Render::Raw),
        )
}

async fn contract_key(g: &Rig, root: &str, name: &str) -> String {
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
        json!({"account": name, "days": 30, "label": "test", "contracts": "ext@1"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    b["value"]["key"].as_str().unwrap().to_string()
}

async fn flip(g: &Rig, who: &str, id: &str, owner: &str) -> (u16, J) {
    let t = token(&g.r, who).await;
    post(
        &g.r,
        Some(&t),
        "/api/route_owner/set",
        json!({"id": id, "owner": owner}),
    )
    .await
}

fn served_by(g: &Got) -> String {
    g.header("x-obop-served-by")
}

// ---- the owner switch ----------------------------------------------------------------------

#[tokio::test]
async fn a_flip_takes_effect_on_the_next_request_and_no_redeploy() {
    let up = start_upstream();
    let g = build(vec![ext(&up.origin)]).unwrap();
    let root = token(&g.r, "root").await;
    let key = contract_key(&g, &root, "reports").await;

    // Local at the start: the command answers, the upstream service is not asked.
    let a = call(
        &g.r,
        "GET",
        "/api/ext/parties",
        &[("x-api-key", &key)],
        None,
    )
    .await;
    assert_eq!(a.status, 200, "{}", a.text);
    assert_eq!(served_by(&a), "local");
    assert!(a.json()["items"].is_array(), "{}", a.text);
    assert_eq!(up.hits(), 0);

    // An operator flips it; the very next request goes upstream.
    let (s, b) = flip(&g, "opr", "ext.list", "upstream").await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["value"]["owner"], "upstream");
    assert_eq!(b["value"]["previous"], "local");
    assert_eq!(b["value"]["source"], "record");
    let a = call(
        &g.r,
        "GET",
        "/api/ext/parties",
        &[("x-api-key", &key)],
        None,
    )
    .await;
    assert_eq!(a.status, 200, "{}", a.text);
    assert_eq!(served_by(&a), "upstream");
    assert_eq!(a.json(), json!({"from": "upstream"}));
    assert_eq!(up.hits(), 1);

    // And back, with the same effect.
    let (s, _) = flip(&g, "opr", "ext.list", "local").await;
    assert_eq!(s, 200);
    let a = call(
        &g.r,
        "GET",
        "/api/ext/parties",
        &[("x-api-key", &key)],
        None,
    )
    .await;
    assert_eq!(served_by(&a), "local");
    assert_eq!(up.hits(), 1);
}

#[tokio::test]
async fn only_a_person_who_holds_routes_operator_may_flip_and_every_flip_is_logged() {
    let up = start_upstream();
    let g = build(vec![ext(&up.origin)]).unwrap();
    // An administrator holds every group, and is still not an operator (Q147).
    let root = token(&g.r, "root").await;
    let (s, b) = flip(&g, "root", "ext.list", "upstream").await;
    assert_ne!(s, 200, "{b}");
    assert!(b.to_string().contains("routes.operator"), "{b}");
    // A person with another group is refused by the permission check.
    let (s, _) = flip(&g, "ada", "ext.list", "upstream").await;
    assert!(s == 403 || s == 404, "{s}");
    // An agent token of the operator, scoped to the operator group, is not a person: refused.
    let opr = token(&g.r, "opr").await;
    let (s, b) = post(
        &g.r,
        Some(&opr),
        "/api/auth/agent-token",
        json!({"scopes": [obop_commands::route_owner::OPERATOR_GROUP]}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let agent = b["token"].as_str().unwrap().to_string();
    let (s, b) = post(
        &g.r,
        Some(&agent),
        "/api/route_owner/set",
        json!({"id": "ext.list", "owner": "upstream"}),
    )
    .await;
    assert_ne!(s, 200, "an agent cannot flip: {b}");
    assert!(b.to_string().contains("not an agent"), "{b}");
    // A service account that holds the operator group is not a person either.
    let (s, b) = post(
        &g.r,
        Some(&root),
        "/api/service_account/add",
        json!({"id": "opsvc", "description": "a test", "groups": obop_commands::route_owner::OPERATOR_GROUP}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let (s, b) = post(
        &g.r,
        Some(&root),
        "/api/service_key/issue",
        json!({"account": "opsvc", "days": 30, "label": "test", "contracts": "ext@1"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let svc = b["value"]["key"].as_str().unwrap().to_string();
    let (s, b) = post(
        &g.r,
        Some(&svc),
        "/api/route_owner/set",
        json!({"id": "ext.list", "owner": "upstream"}),
    )
    .await;
    assert_ne!(s, 200, "a service key cannot flip: {b}");
    // Nothing changed.
    let call1 = call(&g.r, "GET", "/api/ext/parties", &[], None).await;
    assert_eq!(call1.status, 401, "still the command, which needs a key");
    assert_eq!(up.hits(), 0);

    // The operator may; a flip to what is already so changes nothing and logs nothing new.
    let (s, b) = flip(&g, "opr", "ext.list", "upstream").await;
    assert_eq!(s, 200, "{b}");
    let (s, b) = flip(&g, "opr", "ext.list", "upstream").await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["value"]["previous"], "upstream");
    let (s, b) = post(&g.r, Some(&root), "/api/security_event/list", json!({})).await;
    assert_eq!(s, 200);
    let lines: Vec<&J> = b["value"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "settings_change" && e["detail"].to_string().contains("ext.list"))
        .collect();
    assert_eq!(lines.len(), 1, "one real flip, one line: {lines:?}");
    assert_eq!(lines[0]["actor"], "opr");
    assert!(
        lines[0]["detail"]
            .as_str()
            .unwrap()
            .contains("is now upstream (was local)"),
        "{}",
        lines[0]
    );
}

#[tokio::test]
async fn the_owner_switch_refuses_what_is_not_forwardable_and_a_write_that_may_not_be_relayed() {
    let up = start_upstream();
    let g = build(vec![ext(&up.origin)]).unwrap();
    for (id, owner, why) in [
        (
            "ext.plain",
            "upstream",
            "no route ext.plain can be answered",
        ),
        ("nothing", "upstream", "no route nothing can be answered"),
        ("ext.list", "both", "owner is local or upstream"),
        ("ext.create", "upstream", "relay_writes is off"),
    ] {
        let (s, b) = flip(&g, "opr", id, owner).await;
        assert_ne!(s, 200, "{id}: {b}");
        assert!(b.to_string().contains(why), "{id}: {b}");
    }
    // A route that relays writes can be flipped, and the fallback too.
    assert_eq!(flip(&g, "opr", "ext.rename", "upstream").await.0, 200);
    assert_eq!(flip(&g, "opr", "ext:fallback", "local").await.0, 200);
    // The list shows each target, where its owner came from and the breaker.
    let t = token(&g.r, "opr").await;
    let (s, b) = post(&g.r, Some(&t), "/api/route_owner/list", json!({})).await;
    assert_eq!(s, 200, "{b}");
    let rows = b["value"].as_array().unwrap();
    let by = |id: &str| rows.iter().find(|r| r["id"] == id).unwrap().clone();
    assert_eq!(rows.len(), 4, "three routes and the fallback: {b}");
    assert_eq!(by("ext.list")["source"], "start");
    assert_eq!(by("ext.rename")["owner"], "upstream");
    assert_eq!(by("ext.rename")["source"], "record");
    assert_eq!(by("ext:fallback")["kind"], "fallback");
    assert_eq!(by("ext:fallback")["owner"], "local");
    assert_eq!(by("ext.list")["breaker"], "unknown");
}

#[test]
fn a_build_declares_its_targets_in_every_process_with_no_server() {
    let app = App::new();
    app.declare_route_tree(ext("http://127.0.0.1:9")).unwrap();
    let ids: Vec<String> = app
        .dispatcher
        .route_targets()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(
        ids,
        ["ext.list", "ext.rename", "ext.create", "ext:fallback"]
    );
}

// ---- what is forwarded ---------------------------------------------------------------------

#[tokio::test]
async fn the_callers_key_reaches_the_upstream_unchanged_and_obop_does_not_judge_it() {
    let up = start_upstream();
    let g = build(vec![ext(&up.origin)]).unwrap();
    assert_eq!(flip(&g, "opr", "ext.list", "upstream").await.0, 200);
    // The key is one obop has never seen: the upstream service is the judge of it.
    let got = call(
        &g.r,
        "GET",
        "/api/ext/parties?limit=5&q=a%20b",
        &[
            ("x-api-key", "legacy-key-abc"),
            ("x-actor-email", "a@example.com"),
            ("cookie", "session=secret-cookie"),
            ("x-other", "no"),
            ("host", "evil.example"),
            ("x-forwarded-for", "203.0.113.9"),
            ("if-none-match", "\"v1\""),
        ],
        None,
    )
    .await;
    assert_eq!(got.status, 200, "{}", got.text);
    let seen = up.last();
    assert_eq!(seen.method, "GET");
    assert_eq!(seen.target, "/api/ext/parties?limit=5&q=a%20b", "unchanged");
    assert_eq!(seen.header("x-api-key"), Some("legacy-key-abc"));
    assert_eq!(seen.header("x-actor-email"), Some("a@example.com"));
    assert_eq!(seen.header("if-none-match"), Some("\"v1\""));
    assert!(seen.header("cookie").is_none(), "{:?}", seen.headers);
    assert!(seen.header("x-other").is_none());
    assert!(
        seen.header("host").unwrap().starts_with("127.0.0.1"),
        "the host is the fixed origin's: {:?}",
        seen.header("host")
    );
    // The chain is extended, never replaced. (A test rig has no socket, so no peer is added.)
    assert_eq!(seen.header("x-forwarded-for"), Some("203.0.113.9"));
    // The unauthenticated call is not counted as anyone's.
    let day = {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        obop_commands::audit::rfc3339(now)[..10].replace('-', "")
    };
    assert_eq!(
        g.state
            .route_calls("ext.list", &day, "upstream", Some("relayed")),
        1
    );
    assert_eq!(g.state.route_calls("ext.list", &day, "local", None), 0);
}

#[tokio::test]
async fn what_comes_back_is_the_upstreams_answer_without_its_cookies_or_cross_origin_headers() {
    let up = start_upstream();
    {
        let mut b = up.behave.lock().unwrap();
        b.status = 201;
        b.headers = vec![
            ("content-type".into(), "application/json".into()),
            ("etag".into(), "\"u1\"".into()),
            ("set-cookie".into(), "sid=upstream-cookie".into()),
            (
                "access-control-allow-origin".into(),
                "https://other.example".into(),
            ),
            ("x-obop-served-by".into(), "local".into()),
            ("x-obop-contract".into(), "forged@9".into()),
            ("x-request-id".into(), "r-17".into()),
            ("cache-control".into(), "max-age=5".into()),
        ];
    }
    let g = build(vec![ext(&up.origin)]).unwrap();
    assert_eq!(flip(&g, "opr", "ext.list", "upstream").await.0, 200);
    let got = call(&g.r, "GET", "/api/ext/parties", &[("x-api-key", "k")], None).await;
    assert_eq!(got.status, 201);
    assert_eq!(got.header("etag"), "\"u1\"");
    assert_eq!(got.header("x-request-id"), "r-17");
    assert_eq!(got.header("cache-control"), "max-age=5");
    assert!(!got.has("set-cookie"), "{:?}", got.h);
    assert_eq!(
        served_by(&got),
        "upstream",
        "an upstream cannot say it was local"
    );
    assert_eq!(
        got.header("x-obop-contract"),
        "ext@1",
        "the route's own contract"
    );
    // The route's cross-origin mode answers (Open: the wildcard), not the upstream service's.
    assert_eq!(got.header("access-control-allow-origin"), "*");
}

#[tokio::test]
async fn a_write_is_forwarded_only_for_a_route_that_relays_writes() {
    let up = start_upstream();
    let g = build(vec![ext(&up.origin)]).unwrap();
    assert_eq!(flip(&g, "opr", "ext.rename", "upstream").await.0, 200);
    let got = call(
        &g.r,
        "PUT",
        "/api/ext/parties/p1",
        &[("x-api-key", "k"), ("content-type", "application/json")],
        Some(r#"{"title":"New"}"#),
    )
    .await;
    assert_eq!(got.status, 200, "{}", got.text);
    let seen = up.last();
    assert_eq!(seen.method, "PUT");
    assert_eq!(seen.body, br#"{"title":"New"}"#);
    assert_eq!(seen.header("content-type"), Some("application/json"));

    // The fallback does not relay writes either, unless the build says so.
    let before = up.hits();
    let got = call(
        &g.r,
        "POST",
        "/api/ext/anything/else",
        &[("x-api-key", "k")],
        Some("{}"),
    )
    .await;
    assert_eq!(got.status, 403, "{}", got.text);
    assert_eq!(got.json()["code"], "relay_writes_off");
    assert_eq!(up.hits(), before, "nothing was sent");
}

// ---- the fallback --------------------------------------------------------------------------

#[tokio::test]
async fn the_paths_a_tree_does_not_own_go_upstream_and_never_to_the_command_route() {
    let up = start_upstream();
    let g = build(vec![ext(&up.origin)]).unwrap();
    // The fallback starts upstream: an unlisted path is answered by the upstream service.
    let got = call(
        &g.r,
        "GET",
        "/api/ext/admin/news/sync?x=1",
        &[("x-api-key", "k"), ("origin", "https://app.example.com")],
        None,
    )
    .await;
    assert_eq!(got.status, 200, "{}", got.text);
    assert_eq!(served_by(&got), "upstream");
    assert_eq!(got.header("x-obop-contract"), "ext@1");
    assert_eq!(up.last().target, "/api/ext/admin/news/sync?x=1");
    // A command named like the path is never called.
    let got = call(
        &g.r,
        "POST",
        "/api/ext/party/search",
        &[("x-api-key", "k")],
        Some("{}"),
    )
    .await;
    assert_eq!(
        got.status, 403,
        "a write is not relayed by the fallback: {}",
        got.text
    );
    // A preflight is answered by the tree and not forwarded.
    let before = up.hits();
    let got = call(
        &g.r,
        "OPTIONS",
        "/api/ext/admin/news/sync",
        &[
            ("origin", "https://app.example.com"),
            ("access-control-request-method", "GET"),
            ("access-control-request-headers", "x-api-key, x-actor-email"),
        ],
        None,
    )
    .await;
    assert_eq!(got.status, 204, "{}", got.text);
    assert_eq!(got.header("access-control-allow-origin"), "*");
    assert!(
        got.header("access-control-allow-headers")
            .contains("x-actor-email")
    );
    assert!(!got.header("access-control-allow-methods").contains("POST"));
    assert_eq!(up.hits(), before);
    // Flipped to local, an unlisted path is the tree's own 404 again.
    assert_eq!(flip(&g, "opr", "ext:fallback", "local").await.0, 200);
    let got = call(
        &g.r,
        "GET",
        "/api/ext/admin/news/sync",
        &[("x-api-key", "k")],
        None,
    )
    .await;
    assert_eq!(got.status, 404);
    assert!(!got.has("x-obop-contract"));
    assert_eq!(
        served_by(&got),
        "local",
        "a route that can be either says who answered"
    );
    assert_eq!(up.hits(), before);
}

#[tokio::test]
async fn the_preflight_and_the_405_of_a_route_that_can_be_either_say_who_answered() {
    let up = start_upstream();
    let g = build(vec![ext(&up.origin)]).unwrap();
    // `/parties` has routes an upstream service can answer: its preflight and its 405 are the
    // instance's own answers, and they say so.
    let got = call(
        &g.r,
        "OPTIONS",
        "/api/ext/parties",
        &[
            ("origin", "https://app.example.com"),
            ("access-control-request-method", "GET"),
        ],
        None,
    )
    .await;
    assert_eq!(got.status, 204, "{}", got.text);
    assert_eq!(served_by(&got), "local");
    let got = call(
        &g.r,
        "DELETE",
        "/api/ext/parties",
        &[("x-api-key", "k")],
        None,
    )
    .await;
    assert_eq!(got.status, 405, "{}", got.text);
    assert_eq!(served_by(&got), "local");
    // `/plain` can never be forwarded, so its answers do not carry the header.
    let got = call(
        &g.r,
        "DELETE",
        "/api/ext/plain",
        &[("x-api-key", "k")],
        None,
    )
    .await;
    assert_eq!(got.status, 405, "{}", got.text);
    assert!(!got.has("x-obop-served-by"));
    assert_eq!(up.hits(), 0);
}

#[tokio::test]
async fn a_path_that_could_leave_the_tree_is_refused_and_the_host_is_never_the_requests() {
    let up = start_upstream();
    let g = build(vec![ext(&up.origin)]).unwrap();
    for path in [
        "/api/ext/../auth/login",
        "/api/ext/%2e%2e/auth/login",
        "/api/ext/a%2fb",
        "/api/ext//evil.example/x",
        "/api/ext/a%5cb",
    ] {
        let got = call(&g.r, "GET", path, &[("x-api-key", "k")], None).await;
        assert_eq!(got.status, 400, "{path}: {}", got.text);
    }
    assert_eq!(up.hits(), 0, "nothing was sent");
    // An absolute-form request line names another host; only its path is used.
    let got = call(
        &g.r,
        "GET",
        "http://evil.example/api/ext/news",
        &[("x-api-key", "k")],
        None,
    )
    .await;
    assert_eq!(got.status, 200, "{}", got.text);
    assert_eq!(up.last().target, "/api/ext/news");
    assert!(up.last().header("host").unwrap().starts_with("127.0.0.1"));
}

#[tokio::test]
async fn a_redirect_of_the_upstream_is_a_502_and_is_never_followed() {
    let up = start_upstream();
    let evil = start_upstream();
    {
        let mut b = up.behave.lock().unwrap();
        b.status = 302;
        b.headers = vec![("location".into(), format!("{}/stolen", evil.origin))];
        b.body = Vec::new();
    }
    let g = build(vec![ext(&up.origin)]).unwrap();
    let got = call(
        &g.r,
        "GET",
        "/api/ext/anything",
        &[("x-api-key", "k")],
        None,
    )
    .await;
    assert_eq!(got.status, 502, "{}", got.text);
    assert_eq!(got.json()["code"], "upstream_redirect");
    assert!(!got.has("location"));
    assert_eq!(evil.hits(), 0);
}

// ---- the egress gates (D102 Decision 18) ----------------------------------------------------

async fn set_egress(g: &Rig, root: &str, policy: J) {
    let (s, b) = post(&g.r, Some(root), "/api/egress_policy/update", policy).await;
    assert_eq!(s, 200, "{b}");
}

/// The operator's egress policy, saved with its own command, holds for a forwarded call on the
/// next request: the switch off stops it, and a host allow-list without the upstream's host
/// refuses it. Neither is a failure of the upstream service, and neither is a forwarded call.
#[tokio::test]
async fn a_forwarded_call_goes_through_the_operators_egress_policy() {
    let up = start_upstream();
    let g = build(vec![ext(&up.origin)]).unwrap();
    let root = token(&g.r, "root").await;
    let get = |g: &Rig| {
        let r = g.r.clone();
        async move {
            call(
                &r,
                "GET",
                "/api/ext/anything",
                &[("x-api-key", "legacy-key")],
                None,
            )
            .await
        }
    };
    let got = get(&g).await;
    assert_eq!(got.status, 200, "{}", got.text);
    assert_eq!(up.hits(), 1);

    set_egress(&g, &root, json!({"flows_enabled": false})).await;
    let got = get(&g).await;
    assert_eq!(got.status, 503, "{}", got.text);
    assert_eq!(got.json()["code"], "egress_off");
    assert_eq!(served_by(&got), "local");
    assert_eq!(up.hits(), 1, "nothing left");

    set_egress(
        &g,
        &root,
        json!({"flows_enabled": true, "host_allowlist": "up.example.com"}),
    )
    .await;
    let got = get(&g).await;
    assert_eq!(got.status, 502, "{}", got.text);
    assert_eq!(got.json()["code"], "upstream_not_allowed");
    assert_eq!(served_by(&got), "local");
    assert!(!got.text.contains("127.0.0.1"), "{}", got.text);
    assert_eq!(up.hits(), 1);

    // Counted once (the call that went), and the breaker saw one success and nothing else.
    let day = {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        obop_commands::audit::rfc3339(now)[..10].replace('-', "")
    };
    assert_eq!(
        g.state
            .route_calls("ext:fallback", &day, "upstream", Some("relayed")),
        1
    );
    let v = g.state.upstream_breaker("ext").unwrap();
    assert_eq!((v.state, v.calls, v.failures), ("closed", 1, 0));
}

/// Without `OBOP_CONNECTORS_ALLOW_LOOPBACK` the tree starts and its local routes answer, and a
/// forwarded call to the stand-in on loopback is refused before it is sent.
#[tokio::test]
async fn loopback_is_refused_for_a_forwarded_call_unless_the_operator_allows_it() {
    let up = start_upstream();
    let g = build_with(vec![ext(&up.origin)], false).unwrap();
    let root = token(&g.r, "root").await;
    let key = contract_key(&g, &root, "reports").await;
    let local = call(
        &g.r,
        "GET",
        "/api/ext/parties",
        &[("x-api-key", &key)],
        None,
    )
    .await;
    assert_eq!(local.status, 200, "{}", local.text);
    assert_eq!(served_by(&local), "local");
    let got = call(
        &g.r,
        "GET",
        "/api/ext/anything",
        &[("x-api-key", "legacy-key")],
        None,
    )
    .await;
    assert_eq!(got.status, 502, "{}", got.text);
    assert_eq!(got.json()["code"], "upstream_not_allowed");
    assert_eq!(served_by(&got), "local");
    assert_eq!(up.hits(), 0);
}

/// The egress gates are the connectors' runtime's: a tree with an upstream service and no runtime
/// to take them from stops the start.
#[test]
fn a_tree_with_an_upstream_service_needs_the_connectors_gates() {
    let (app, auth) = make_app();
    let state = HttpState::with_mcp(app.dispatcher.clone(), auth, McpConfig::default());
    let e = state
        .set_route_trees(vec![ext("http://127.0.0.1:9")])
        .unwrap_err();
    assert!(e.0.contains("set_connectors"), "{}", e.0);
}

// ---- the tree's checks ---------------------------------------------------------------------

#[test]
fn a_tree_that_hands_routes_to_an_upstream_is_checked_at_start() {
    let (app, _) = make_app();
    let d = &app.dispatcher;
    let origin = "http://127.0.0.1:9";
    let refusal = |t: RouteTree| obop_http::routes::validate(&[t], d).unwrap_err().0;
    // A route that can be forwarded, in a tree with no upstream service.
    let mut t = ext(origin);
    t.upstream = None;
    assert!(refusal(t).contains("the tree has none"));
    // An upstream service and nothing handed to it.
    let t = RouteTree::new("ext", "ext")
        .upstream(Upstream::new(origin))
        .route(
            Route::new(
                "ext.plain",
                "ext@1",
                Verb::Get,
                "/p",
                "party.search",
                "base.user",
            )
            .bind(Bind::fixed("limit", json!(1)))
            .render(Render::Raw),
        );
    assert!(refusal(t).contains("nothing is handed to it"));
    // A write that starts upstream must be relayed on purpose.
    let t = ext(origin).route(
        Route::new(
            "ext.w",
            "ext@1",
            Verb::Delete,
            "/w/{id}",
            "party.delete",
            "base.user",
        )
        .bind(Bind::path("id", "id"))
        .render(Render::Empty)
        .pass_through(Owner::Upstream),
    );
    assert!(refusal(t).contains("needs relay_writes"));
    // relay_writes where nothing writes.
    let t = ext(origin).route(
        Route::new(
            "ext.r",
            "ext@1",
            Verb::Get,
            "/r",
            "party.search",
            "base.user",
        )
        .bind(Bind::fixed("limit", json!(1)))
        .render(Render::Raw)
        .pass_through(Owner::Local)
        .relay_writes(),
    );
    assert!(refusal(t).contains("no method of the route changes records"));
    // The origin: https, no credentials, no query.
    for bad in [
        "http://up.example.com",
        "https://u:p@up.example.com",
        "https://up.example.com/?k=1",
        "nonsense",
    ] {
        let mut t = ext(origin);
        t.upstream = Some(Upstream::new(bad).fallback(Fallback::new("ext@1")));
        assert!(refusal(t).contains("the upstream service"), "{bad}");
    }
    // A fallback with a bad contract.
    let mut t = ext(origin);
    t.upstream = Some(Upstream::new(origin).fallback(Fallback::new("nope")));
    assert!(refusal(t).contains("not a contract"));
    // Limits and breaker.
    for u in [
        Upstream::new(origin)
            .limits(0, 10)
            .fallback(Fallback::new("a@1")),
        Upstream::new(origin)
            .max_in_flight(0)
            .fallback(Fallback::new("a@1")),
        Upstream::new(origin)
            .breaker(BreakerConfig {
                window: 4,
                min_calls: 9,
                failure_percent: 50,
                cool_off: Duration::from_secs(1),
            })
            .fallback(Fallback::new("a@1")),
    ] {
        let mut t = ext(origin);
        t.upstream = Some(u);
        assert!(refusal(t).contains("the upstream service"));
    }
    // And the good one passes.
    obop_http::routes::validate(&[ext(origin)], d).unwrap();
}

// ---- the tree's error shape (Q217, Q218) ---------------------------------------------------

/// obop's own 502 and 503 of a forwarded call are answered in the tree's error shape; an answer of
/// the upstream service, an error included, is the contract's already and passes on unchanged.
#[tokio::test]
async fn obops_own_upstream_refusals_take_the_trees_shape_and_the_upstreams_answers_do_not() {
    use crate::route_shape_tests::{CUSTOMER, Seen, customer_shape};
    // The upstream service answers an error of its own: relayed as it is, never shaped.
    let up = start_upstream();
    *up.behave.lock().unwrap() = Behave {
        status: 500,
        headers: vec![("content-type".into(), "application/problem+json".into())],
        body: br#"{"upstream":"failed"}"#.to_vec(),
    };
    let seen: Seen = Arc::default();
    let g = build(vec![
        ext(&up.origin).error_shape(customer_shape(seen.clone())),
    ])
    .unwrap();
    assert_eq!(flip(&g, "opr", "ext.list", "upstream").await.0, 200);
    let got = call(&g.r, "GET", "/api/ext/parties", &[], None).await;
    assert_eq!(got.status, 500, "{}", got.text);
    assert_eq!(got.text, r#"{"upstream":"failed"}"#);
    assert_eq!(got.header("content-type"), "application/problem+json");
    assert!(
        seen.lock().unwrap().is_empty(),
        "{:?}",
        seen.lock().unwrap()
    );

    // An upstream service that cannot be reached: obop's 502, in the shape; then the breaker's
    // 503, in the shape, with its Retry-After and who answered.
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://127.0.0.1:{}", l.local_addr().unwrap().port())
    };
    let mut t = ext(&closed).error_shape(customer_shape(seen.clone()));
    t.upstream = Some(
        Upstream::new(&closed)
            .timeout(Duration::from_secs(5))
            .breaker(BreakerConfig {
                window: 2,
                min_calls: 1,
                failure_percent: 50,
                cool_off: Duration::from_secs(60),
            })
            .fallback(Fallback::new("ext@1")),
    );
    let g = build(vec![t]).unwrap();
    assert_eq!(flip(&g, "opr", "ext.list", "upstream").await.0, 200);
    let first = call(&g.r, "GET", "/api/ext/parties", &[], None).await;
    assert_eq!(first.status, 502, "{}", first.text);
    assert_eq!(first.header("content-type"), CUSTOMER);
    assert_eq!(first.json()["hint"], "upstream", "{}", first.text);
    assert_eq!(first.json()["details"], "upstream_unreachable");
    assert_eq!(first.header("x-obop-contract"), "ext@1");
    let second = call(&g.r, "GET", "/api/ext/parties", &[], None).await;
    assert_eq!(second.status, 503, "{}", second.text);
    assert_eq!(second.header("content-type"), CUSTOMER);
    assert_eq!(second.json()["hint"], "unavailable", "{}", second.text);
    assert_eq!(second.json()["details"], "upstream_breaker_open");
    assert_eq!(served_by(&second), "breaker");
    assert!(second.header("retry-after").parse::<u64>().unwrap() >= 1);
    assert_eq!(second.header("cache-control"), "no-store");
    let told = seen.lock().unwrap().clone();
    assert_eq!(
        told,
        [
            "upstream 502 upstream_unreachable the upstream service did not answer @ext.list",
            "unavailable 503 upstream_breaker_open the upstream service is not answering, and calls to it are stopped for a while @ext.list",
        ]
    );
}

/// The refusals of the egress gates (Decision 18) are obop's own: under a tree with an error shape
/// they take the shape, told the kind, the status and the code word and never the upstream's host;
/// without one they are the API's JSON shape, as before. Nothing is sent either way.
#[tokio::test]
async fn the_refusals_of_the_egress_gates_take_the_trees_shape_or_stay_obops() {
    use crate::route_shape_tests::{CUSTOMER, Seen, customer_shape};
    for shaped in [false, true] {
        let up = start_upstream();
        let seen: Seen = Arc::default();
        let tree = |seen: &Seen| {
            let t = ext(&up.origin);
            if shaped {
                t.error_shape(customer_shape(seen.clone()))
            } else {
                t
            }
        };
        let check = |what: &str, got: &Got, status: u16, kind: &str, code: &str| {
            assert_eq!(got.status, status, "{what}: {}", got.text);
            if shaped {
                assert_eq!(got.header("content-type"), CUSTOMER, "{what}");
                assert_eq!(got.json()["hint"], kind, "{what}: {}", got.text);
                assert_eq!(got.json()["details"], code, "{what}: {}", got.text);
            } else {
                assert_eq!(got.json()["code"], code, "{what}: {}", got.text);
            }
            assert_eq!(got.header("cache-control"), "no-store", "{what}");
            assert_eq!(served_by(got), "local", "{what}");
            assert!(!got.text.contains("127.0.0.1"), "{what}: {}", got.text);
        };
        let get = |r: axum::Router| async move {
            call(
                &r,
                "GET",
                "/api/ext/anything",
                &[("x-api-key", "legacy-key")],
                None,
            )
            .await
        };

        let g = build(vec![tree(&seen)]).unwrap();
        let root = token(&g.r, "root").await;
        set_egress(&g, &root, json!({"flows_enabled": false})).await;
        check(
            "off",
            &get(g.r.clone()).await,
            503,
            "unavailable",
            "egress_off",
        );
        set_egress(
            &g,
            &root,
            json!({"flows_enabled": true, "host_allowlist": "up.example.com"}),
        )
        .await;
        check(
            "list",
            &get(g.r.clone()).await,
            502,
            "upstream",
            "upstream_not_allowed",
        );

        // Plain http on loopback without the operator's setting.
        let g = build_with(vec![tree(&seen)], false).unwrap();
        check(
            "loopback",
            &get(g.r.clone()).await,
            502,
            "upstream",
            "upstream_not_allowed",
        );
        assert_eq!(up.hits(), 0, "nothing left");

        let told = seen.lock().unwrap().clone();
        if shaped {
            assert_eq!(told.len(), 3, "{told:?}");
            assert!(
                told[0].starts_with(
                    "unavailable 503 egress_off outbound calls are switched off for this instance"
                ),
                "{told:?}"
            );
            for line in &told[1..] {
                assert!(
                    line.starts_with("upstream 502 upstream_not_allowed the operator does not let the instance call the upstream service"),
                    "{told:?}"
                );
            }
            assert!(told.iter().all(|l| !l.contains("127.0.0.1")), "{told:?}");
            assert!(told.iter().all(|l| !l.contains("legacy-key")), "{told:?}");
        } else {
            assert!(told.is_empty(), "{told:?}");
        }
    }
}

/// An upstream service that takes every connection and never answers.
fn silent_upstream() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for c in l.incoming().flatten() {
            held.push(c);
        }
    });
    origin
}

/// A forwarded write whose body never arrives, sent over a real socket: the status and the whole
/// answer as text.
async fn a_body_that_never_arrives(r: axum::Router) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            r.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
    c.write_all(
        b"PUT /api/ext/parties/p1 HTTP/1.1\r\nHost: obop.test\r\ncontent-type: application/json\r\ncontent-length: 64\r\nconnection: close\r\n\r\n{",
    )
    .await
    .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), c.read_to_end(&mut out))
        .await
        .expect("an answer in time")
        .unwrap();
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, text)
}

/// The refusals of a forwarded call that no other test asks with a shape: the 413 of a body too
/// large, the 403 of a write the fallback does not relay, the 504 of an upstream service that does
/// not answer in time, the 503 of too many calls on their way and the 408 of a body that does not
/// arrive in time. Each is asked of the tree without a shape (obop's own answer, unchanged) and
/// with the customer's shape (its status, content type and body, never stored, told the route).
#[tokio::test]
async fn every_refusal_of_a_forwarded_call_takes_the_trees_shape_or_stays_obops() {
    use crate::route_shape_tests::{CUSTOMER, Seen, customer_shape};
    let silent = silent_upstream();
    for shaped in [false, true] {
        let seen: Seen = Arc::default();
        let mut t = ext(&silent);
        t.upstream = Some(
            Upstream::new(&silent)
                .timeout(Duration::from_millis(600))
                .limits(64, 1 << 20)
                .max_in_flight(1)
                .breaker(BreakerConfig {
                    window: 100,
                    min_calls: 100,
                    failure_percent: 100,
                    cool_off: Duration::from_secs(60),
                })
                .fallback(Fallback::new("ext@1")),
        );
        if shaped {
            t = t.error_shape(customer_shape(seen.clone()));
        }
        let g = build(vec![t]).unwrap();
        assert_eq!(flip(&g, "opr", "ext.list", "upstream").await.0, 200);
        assert_eq!(flip(&g, "opr", "ext.rename", "upstream").await.0, 200);
        let check = |what: &str, got: &Got, obop: (u16, &str), mine: (u16, &str)| {
            if shaped {
                assert_eq!(got.status, mine.0, "{what}: {}", got.text);
                assert_eq!(got.header("content-type"), CUSTOMER, "{what}");
                assert_eq!(got.json()["hint"], mine.1, "{what}: {}", got.text);
                assert_eq!(got.json()["details"], obop.1, "{what}: {}", got.text);
            } else {
                assert_eq!(got.status, obop.0, "{what}: {}", got.text);
                assert_eq!(got.json()["code"], obop.1, "{what}: {}", got.text);
            }
            assert_eq!(got.header("cache-control"), "no-store", "{what}");
            assert_eq!(served_by(got), "local", "{what}");
        };

        let big = format!(r#"{{"title":"{}"}}"#, "x".repeat(100));
        let got = call(
            &g.r,
            "PUT",
            "/api/ext/parties/p1",
            &[("content-type", "application/json")],
            Some(&big),
        )
        .await;
        check("413", &got, (413, "payload_too_large"), (413, "too_large"));

        let got = call(&g.r, "POST", "/api/ext/party/search", &[], Some("{}")).await;
        check("403", &got, (403, "relay_writes_off"), (403, "forbidden"));

        let got = call(&g.r, "GET", "/api/ext/parties", &[], None).await;
        assert_eq!(served_by(&got), "upstream", "{}", got.text);
        assert_eq!(got.header("cache-control"), "no-store");
        if shaped {
            assert_eq!(got.status, 502, "{}", got.text);
            assert_eq!(got.header("content-type"), CUSTOMER);
            assert_eq!(got.json()["details"], "upstream_timeout");
        } else {
            assert_eq!(got.status, 504, "{}", got.text);
            assert_eq!(got.json()["code"], "upstream_timeout");
        }

        // One call holds the only place while the upstream service keeps silent.
        let r = g.r.clone();
        let holder =
            tokio::spawn(async move { call(&r, "GET", "/api/ext/parties", &[], None).await });
        tokio::time::sleep(Duration::from_millis(200)).await;
        let got = call(&g.r, "GET", "/api/ext/parties", &[], None).await;
        check("busy", &got, (503, "upstream_busy"), (503, "unavailable"));
        assert_eq!(got.header("retry-after"), "1");
        holder.await.unwrap();

        let (status, text) = a_body_that_never_arrives(g.r.clone()).await;
        let lower = text.to_ascii_lowercase();
        assert_eq!(status, 408, "{text}");
        assert!(lower.contains("cache-control: no-store"), "{text}");
        if shaped {
            assert!(
                lower.contains(&format!("content-type: {CUSTOMER}")),
                "{text}"
            );
            assert!(text.contains(r#""hint":"timeout""#), "{text}");
        } else {
            assert!(text.contains(r#""code":"request_timeout""#), "{text}");
        }

        let told = seen.lock().unwrap().clone();
        if shaped {
            assert_eq!(
                told,
                [
                    "too_large 413 payload_too_large the request body is larger than this route forwards @ext.rename id=p1",
                    "forbidden 403 relay_writes_off this route does not forward a method that changes records @ext:fallback",
                    "upstream 504 upstream_timeout the upstream service did not answer @ext.list",
                    "unavailable 503 upstream_busy too many calls to the upstream service are on their way @ext.list",
                    "upstream 504 upstream_timeout the upstream service did not answer @ext.list",
                    "timeout 408 request_timeout the request body did not arrive in time @ext.rename id=p1",
                ]
            );
        } else {
            assert!(told.is_empty(), "{told:?}");
        }
    }
}

/// A route's own key reader replaces the tree's also for a forwarded call (D102 Decision 14): what
/// goes to the upstream service is the headers of the route's reader, not those of the tree's.
#[tokio::test]
async fn a_forwarded_call_carries_the_headers_of_the_routes_own_reader() {
    use obop_http::routes::KeyReader;
    let up = start_upstream();
    let mut tree = ext(&up.origin);
    tree.routes[0].reader = Some(KeyReader::in_order([
        KeyReader::bearer(),
        KeyReader::header("x-route-key"),
    ]));
    let g = build(vec![tree]).unwrap();
    let (s, b) = flip(&g, "opr", "ext.list", "upstream").await;
    assert_eq!(s, 200, "{b}");
    let a = call(
        &g.r,
        "GET",
        "/api/ext/parties",
        &[
            ("authorization", "Bearer one"),
            ("x-route-key", "two"),
            // The tree's reader reads this one; the route's does not.
            ("x-api-key", "three"),
        ],
        None,
    )
    .await;
    assert_eq!(a.status, 200, "{}", a.text);
    assert_eq!(served_by(&a), "upstream");
    let seen = up.last();
    assert_eq!(seen.header("authorization"), Some("Bearer one"));
    assert_eq!(seen.header("x-route-key"), Some("two"));
    assert_eq!(seen.header("x-api-key"), None, "{seen:?}");
}
