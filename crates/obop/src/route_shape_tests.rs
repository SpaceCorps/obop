//! D102, the error shape of a route tree (Q217, Q218) through the whole program: the real router,
//! the real dispatcher with the stock modules, the real authenticator and service keys. Each kind
//! of refusal a route gives is asked twice, once of a tree with a shape of its own and once of the
//! same tree without one. The shape is told the route and the values of its path and query inputs,
//! and the key, a header value and the body (also as the command quotes it) never reach the shape
//! or its answer. The kinds that only a forwarded call gives (408, 413, 403, 502, 503, 504) are in
//! `passthrough_tests.rs`.

use crate::app::App;
use crate::mfa_tests::{PW, post, token};
use crate::routes_tests::{Got, bearer, call};
use obop_auth::{Auth, AuthConfig};
use obop_commands::Authenticator;
use obop_http::HttpState;
use obop_http::mcp::McpConfig;
use obop_http::routes::{
    Bind, ErrorShape, Out, RefusalKind, Render, Route, RouteTree, Shaped, Verb,
};
use serde_json::json;
use std::sync::{Arc, Mutex};

/// The content type of the customer's error bodies in these tests.
pub(crate) const CUSTOMER: &str = "application/vnd.customer+json";

/// What a shape function was told, one line per refusal.
pub(crate) type Seen = Arc<Mutex<Vec<String>>>;

/// A customer's error shape: its own statuses (a missing record is 404, a refusal of the command
/// 422, a forbidden route 403), its own content type and body (a missing record names the id the
/// caller asked for, and every body names the route, as a contract may), and a line of everything
/// it was told in `seen`: the kind, obop's status, code word and message, then ` @route`,
/// ` name=value` for each path value and ` ?name=value` for each query value.
pub(crate) fn customer_shape(seen: Seen) -> ErrorShape {
    ErrorShape::new("customer", move |r| {
        let mut line = format!("{} {} {} {}", r.kind.as_str(), r.status, r.code, r.message);
        if let Some(route) = r.route {
            line.push_str(&format!(" @{route}"));
        }
        for (k, v) in r.path {
            line.push_str(&format!(" {k}={v}"));
        }
        for (k, v) in r.query {
            line.push_str(&format!(" ?{k}={v}"));
        }
        seen.lock().unwrap().push(line);
        let status = match r.kind {
            RefusalKind::NoKey | RefusalKind::UnknownKey => 401,
            RefusalKind::WrongContract | RefusalKind::Forbidden => 403,
            RefusalKind::RateLimited => 429,
            RefusalKind::BadRequest => 400,
            RefusalKind::TooLarge => 413,
            RefusalKind::Timeout => 408,
            RefusalKind::NotFound | RefusalKind::NoRoute => 404,
            RefusalKind::CommandRefused => 422,
            RefusalKind::MethodNotAllowed => 405,
            RefusalKind::Upstream => 502,
            RefusalKind::Unavailable => 503,
            _ => 500,
        };
        let message = match (r.kind, r.path_value("id")) {
            (RefusalKind::NotFound, Some(id)) => format!("Unknown id: {id}"),
            _ => r.message.to_string(),
        };
        Shaped::new(
            status,
            CUSTOMER,
            json!({
                "message": message,
                "hint": r.kind.as_str(),
                "details": r.code,
                "source": r.route.unwrap_or("none"),
            })
            .to_string(),
        )
    })
}

/// A header value and a body text that must never reach a shape.
const HEADER_MARK: &str = "hdr-mark-4711";
const BODY_MARK: &str = "body-mark-0815";
/// A path value and a query value of a route's own inputs, which the shape is told (Q218).
const PATH_MARK: &str = "path-mark-2024";
const QUERY_MARK: &str = "query-mark-1999";

fn tree() -> RouteTree {
    let people = || vec![Out::same("id"), Out::new("title", "name")];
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
            .bind(Bind::query("limit", "limit").int().default_to(json!(5)))
            .render(Render::Rows {
                fields: people(),
                wrap: Some("items".into()),
                total: None,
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
                "par.create",
                "parties@1",
                Verb::Post,
                "/parties",
                "party.create",
                "base.user",
            )
            .bind(Bind::body("name", "title"))
            .render(Render::Record(people()))
            .body_limit(256),
        )
        .route(
            Route::new(
                "par.fetch",
                "parties@1",
                Verb::Post,
                "/fetch",
                "party.get",
                "base.user",
            )
            .bind(Bind::body("id", "id").required())
            .render(Render::Record(people())),
        )
        .route(
            Route::new(
                "par.counted",
                "parties@1",
                Verb::Get,
                "/counted",
                "party.search",
                "base.user",
            )
            .bind(Bind::header("limit", "x-limit").int())
            .allow_header("x-limit")
            .render(Render::Raw)
            .rate_per_minute(1),
        )
        .route(
            Route::new(
                "par.headed",
                "parties@1",
                Verb::Get,
                "/headed",
                "party.search",
                "base.user",
            )
            .bind(Bind::header("limit", "x-limit").int())
            .allow_header("x-limit")
            .render(Render::Raw),
        )
        .route(
            Route::new(
                "par.crm",
                "parties@1",
                Verb::Get,
                "/crm",
                "party.search",
                "crm.user",
            )
            .bind(Bind::fixed("limit", json!(1)))
            .render(Render::Raw),
        )
}

struct Rig {
    r: axum::Router,
    key: String,
    other: String,
}

async fn rig(shape: Option<ErrorShape>) -> Rig {
    let app = App::new();
    app.seed_demo();
    let auth = Arc::new(Auth::with_test_config(
        app.store.backend(),
        AuthConfig::insecure_dev(),
    ));
    auth.create_user("root", PW, &["platform.admin".to_string()])
        .unwrap();
    app.register_accounts(auth.clone() as Arc<dyn Authenticator>);
    let state = HttpState::with_mcp(app.dispatcher.clone(), auth, McpConfig::default());
    let mut t = tree();
    t.errors = shape;
    state.set_route_trees(vec![t]).unwrap();
    let r = obop_http::router(state.clone(), None);
    let root = token(&r, "root").await;
    let mut keys = Vec::new();
    for (name, contracts) in [("reports", "parties@1"), ("elsewhere", "other@1")] {
        let (s, b) = post(
            &r,
            Some(&root),
            "/api/service_account/add",
            json!({"id": name, "description": "a test", "groups": "base.user"}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        let (s, b) = post(
            &r,
            Some(&root),
            "/api/service_key/issue",
            json!({"account": name, "days": 30, "label": "test", "contracts": contracts}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        keys.push(b["value"]["key"].as_str().unwrap().to_string());
    }
    Rig {
        r,
        key: keys[0].clone(),
        other: keys[1].clone(),
    }
}

/// One refusal of every kind a route of this tree can give, in the order of `RefusalKind`, with
/// the key, a header value and a body that carry the marks.
struct Case {
    kind: RefusalKind,
    /// obop's status and code word, the default answer that must not change.
    obop: (u16, &'static str),
    /// The customer's status for it (`customer_shape`).
    shaped: u16,
}

const UNKNOWN_KEY: &str =
    "obop_svc_00000000000000000000000000000000000000000000000000000000deadbeef";

async fn ask(g: &Rig, kind: RefusalKind) -> Got {
    let key = bearer(&g.key);
    let mine = [
        ("authorization", key.as_str()),
        ("x-trace", HEADER_MARK),
        ("content-type", "application/json"),
    ];
    match kind {
        RefusalKind::NoKey => {
            call(
                &g.r,
                "GET",
                "/api/par/parties",
                &[("x-trace", HEADER_MARK)],
                None,
            )
            .await
        }
        RefusalKind::UnknownKey => {
            let k = bearer(UNKNOWN_KEY);
            call(
                &g.r,
                "GET",
                "/api/par/parties",
                &[("authorization", &k), ("x-trace", HEADER_MARK)],
                None,
            )
            .await
        }
        RefusalKind::WrongContract => {
            let k = bearer(&g.other);
            call(
                &g.r,
                "GET",
                "/api/par/parties",
                &[("authorization", &k), ("x-trace", HEADER_MARK)],
                None,
            )
            .await
        }
        RefusalKind::RateLimited => {
            let first = call(&g.r, "GET", "/api/par/counted", &mine, None).await;
            assert_eq!(first.status, 200, "{}", first.text);
            call(&g.r, "GET", "/api/par/counted", &mine, None).await
        }
        RefusalKind::Forbidden => call(&g.r, "GET", "/api/par/crm", &mine, None).await,
        RefusalKind::BadRequest => {
            let q = format!("/api/par/parties?limit={QUERY_MARK}");
            call(&g.r, "GET", &q, &mine, None).await
        }
        RefusalKind::TooLarge => {
            let big = format!(r#"{{"title":"{}"}}"#, BODY_MARK.repeat(40));
            call(&g.r, "POST", "/api/par/parties", &mine, Some(&big)).await
        }
        RefusalKind::NotFound => {
            let p = format!("/api/par/parties/{PATH_MARK}");
            call(&g.r, "GET", &p, &mine, None).await
        }
        RefusalKind::CommandRefused => {
            // No name: the command refuses with "party.name is required".
            let body = format!(r#"{{"other":"{BODY_MARK}"}}"#);
            call(&g.r, "POST", "/api/par/parties", &mine, Some(&body)).await
        }
        RefusalKind::NoRoute => call(&g.r, "GET", "/api/par/nothing-here", &mine, None).await,
        RefusalKind::MethodNotAllowed => {
            call(&g.r, "DELETE", "/api/par/parties", &mine, None).await
        }
        other => panic!("{other:?} is not asked here"),
    }
}

fn cases() -> Vec<Case> {
    use RefusalKind as K;
    let c = |kind, obop, shaped| Case { kind, obop, shaped };
    vec![
        c(K::NoKey, (401, ""), 401),
        c(K::UnknownKey, (401, ""), 401),
        c(K::WrongContract, (403, "service_account"), 403),
        c(K::RateLimited, (429, "rate_limited"), 429),
        c(K::Forbidden, (404, ""), 403),
        c(K::BadRequest, (400, "bad_request"), 400),
        c(K::TooLarge, (413, "payload_too_large"), 413),
        c(K::NotFound, (400, "record_not_found"), 404),
        c(K::CommandRefused, (400, ""), 422),
        c(K::NoRoute, (404, "not_found"), 404),
        c(K::MethodNotAllowed, (405, "method_not_allowed"), 405),
    ]
}

/// Without a shape, every refusal is today's answer: obop's status and JSON (or the empty 401).
#[tokio::test]
async fn without_a_shape_every_refusal_keeps_obops_own_answer() {
    let g = rig(None).await;
    for c in cases() {
        let got = ask(&g, c.kind).await;
        assert_eq!(got.status, c.obop.0, "{:?}: {}", c.kind, got.text);
        if c.obop.0 == 401 {
            assert_eq!(got.text, "", "{:?}: the 401 has no body", c.kind);
            continue;
        }
        assert!(
            got.header("content-type").starts_with("application/json"),
            "{:?}",
            c.kind
        );
        let j = got.json();
        if c.obop.1.is_empty() {
            assert!(j["error"].is_string(), "{:?}: {}", c.kind, got.text);
        } else {
            assert_eq!(j["code"], c.obop.1, "{:?}: {}", c.kind, got.text);
        }
    }
}

/// With a shape, every refusal is the customer's: its status, content type and body, built from
/// the kind, obop's status, obop's code word and a message, and the headers obop keeps.
#[tokio::test]
async fn with_a_shape_every_refusal_is_answered_in_the_customers_shape() {
    let seen: Seen = Arc::default();
    let g = rig(Some(customer_shape(seen.clone()))).await;
    for c in cases() {
        let before = seen.lock().unwrap().len();
        let got = ask(&g, c.kind).await;
        assert_eq!(got.status, c.shaped, "{:?}: {}", c.kind, got.text);
        assert_eq!(got.header("content-type"), CUSTOMER, "{:?}", c.kind);
        let j = got.json();
        assert_eq!(j["hint"], c.kind.as_str(), "{:?}: {}", c.kind, got.text);
        assert!(j["message"].as_str().is_some_and(|m| !m.is_empty()));
        // Told once, with obop's own status.
        let lines = seen.lock().unwrap()[before..].to_vec();
        assert_eq!(lines.len(), 1, "{:?}: {lines:?}", c.kind);
        assert!(
            lines[0].starts_with(&format!("{} {} ", c.kind.as_str(), c.obop.0)),
            "{:?}: {lines:?}",
            c.kind
        );
        // The refusal is never stored by a cache, and the headers of a route answer are there
        // (the tree's own 404 and 405 belong to no route and carry no contract).
        assert_eq!(got.header("cache-control"), "no-store", "{:?}", c.kind);
        if !matches!(c.kind, RefusalKind::NoRoute | RefusalKind::MethodNotAllowed) {
            assert_eq!(got.header("x-obop-contract"), "parties@1", "{:?}", c.kind);
        }
        if c.kind == RefusalKind::RateLimited {
            assert!(got.header("retry-after").parse::<u64>().unwrap() >= 1);
        }
        if c.kind == RefusalKind::MethodNotAllowed {
            assert!(
                got.header("allow").contains("GET"),
                "{}",
                got.header("allow")
            );
        }
    }
    // A success is the route's own answer, never shaped.
    let ok = call(
        &g.r,
        "GET",
        "/api/par/parties",
        &[("authorization", &bearer(&g.key))],
        None,
    )
    .await;
    assert_eq!(ok.status, 200, "{}", ok.text);
    assert!(ok.json()["items"].is_array());
}

/// A body whose value the command quotes in its own refusal ("no party <id>"): the proof that the
/// body reached the command, and so a test that the command's text never reaches the shape.
async fn quoted_body(g: &Rig) -> Got {
    let key = bearer(&g.key);
    let body = format!(r#"{{"id":"{BODY_MARK}"}}"#);
    call(
        &g.r,
        "POST",
        "/api/par/fetch",
        &[
            ("authorization", key.as_str()),
            ("content-type", "application/json"),
        ],
        Some(&body),
    )
    .await
}

/// A refusal of a header the route reads: the value of `x-limit` is the mark and is not a number,
/// so the route refuses it, and the refusal may name the header but never its value.
async fn bad_header(g: &Rig) -> Got {
    let key = bearer(&g.key);
    call(
        &g.r,
        "GET",
        "/api/par/headed",
        &[("authorization", key.as_str()), ("x-limit", HEADER_MARK)],
        None,
    )
    .await
}

/// The key, a header value and the body never reach the shape function, and so never its answer:
/// not as the caller sent them and not as the command quotes them in its own text.
#[tokio::test]
async fn the_key_never_reaches_the_shape_or_its_body() {
    // Without a shape, obop's own answer quotes the body's value: it did reach the command.
    let plain = rig(None).await;
    let own = quoted_body(&plain).await;
    assert_eq!(own.status, 400, "{}", own.text);
    assert!(own.text.contains(BODY_MARK), "{}", own.text);

    let seen: Seen = Arc::default();
    let g = rig(Some(customer_shape(seen.clone()))).await;
    let secrets = [
        g.key.clone(),
        g.key["obop_svc_".len()..].to_string(),
        g.other.clone(),
        UNKNOWN_KEY.to_string(),
        HEADER_MARK.to_string(),
        BODY_MARK.to_string(),
    ];
    let mut answers = Vec::new();
    for c in cases() {
        answers.push((format!("{:?}", c.kind), ask(&g, c.kind).await));
    }
    let quoted = quoted_body(&g).await;
    assert_eq!(quoted.status, 404, "{}", quoted.text);
    assert_eq!(quoted.json()["source"], "par.fetch", "{}", quoted.text);
    answers.push(("the quoted body".into(), quoted));
    // A header value the route reads and refuses: the refusal names the header, not its value.
    let headed = bad_header(&g).await;
    assert_eq!(headed.status, 400, "{}", headed.text);
    assert_eq!(headed.json()["source"], "par.headed", "{}", headed.text);
    assert!(
        headed.json()["message"]
            .as_str()
            .is_some_and(|m| m.contains("x-limit")),
        "the refusal came from the header: {}",
        headed.text
    );
    answers.push(("the bad header".into(), headed));
    for (what, got) in &answers {
        for s in &secrets {
            assert!(!got.text.contains(s.as_str()), "{what}: {}", got.text);
            for (name, v) in &got.h {
                assert!(
                    !v.to_str().unwrap_or("").contains(s.as_str()),
                    "{what}: the header {name}"
                );
            }
        }
    }
    let told = seen.lock().unwrap().join(
        "
",
    );
    assert_eq!(seen.lock().unwrap().len(), answers.len(), "{told}");
    for s in &secrets {
        assert!(
            !told.contains(s.as_str()),
            "the shape was told {s:?}: {told}"
        );
    }
}

/// The shape is told the route that refused and the values of the route's own path and query
/// inputs, so a contract's body can name the route and repeat the value it did not find (Q218).
/// The tree's own 404 belongs to no route and is told neither.
#[tokio::test]
async fn the_route_and_the_values_of_its_path_and_query_reach_the_shape() {
    let seen: Seen = Arc::default();
    let g = rig(Some(customer_shape(seen.clone()))).await;

    let missing = ask(&g, RefusalKind::NotFound).await;
    assert_eq!(missing.status, 404, "{}", missing.text);
    assert_eq!(
        missing.json()["message"],
        format!("Unknown id: {PATH_MARK}"),
        "{}",
        missing.text
    );
    assert_eq!(missing.json()["source"], "par.get");

    let bad = ask(&g, RefusalKind::BadRequest).await;
    assert_eq!(bad.status, 400, "{}", bad.text);
    assert_eq!(bad.json()["source"], "par.list");

    let nothing = ask(&g, RefusalKind::NoRoute).await;
    assert_eq!(nothing.status, 404, "{}", nothing.text);
    assert_eq!(nothing.json()["source"], "none");

    let told = seen.lock().unwrap().clone();
    assert_eq!(
        told,
        [
            format!(
                "not_found 400 record_not_found the record was not found @par.get id={PATH_MARK}"
            ),
            format!(
                "bad_request 400 bad_request the query parameter limit is not a whole number @par.list ?limit={QUERY_MARK}"
            ),
            "no_route 404 not_found not found".to_string(),
        ]
    );
}

/// A shape may answer a refusal with a 2xx; the answer is still never stored by a cache, also the
/// tree's own 404 and 405, which belong to no route.
#[tokio::test]
async fn a_refusal_a_shape_answers_with_a_2xx_is_never_stored() {
    let shape = ErrorShape::new("always ok", |r| {
        Shaped::json(200, &json!({"ok": false, "why": r.kind.as_str()}))
    });
    let g = rig(Some(shape)).await;
    for c in cases() {
        let got = ask(&g, c.kind).await;
        assert_eq!(got.status, 200, "{:?}: {}", c.kind, got.text);
        assert_eq!(got.json()["why"], c.kind.as_str(), "{:?}", c.kind);
        assert_eq!(got.header("cache-control"), "no-store", "{:?}", c.kind);
    }
}
