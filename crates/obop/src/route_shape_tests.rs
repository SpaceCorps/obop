//! D102, the error shape of a route tree (Q217, Q218) through the whole program: the real router,
//! the real dispatcher with the stock modules, the real authenticator and service keys. Each kind
//! of refusal a route gives is asked twice, once of a tree with a shape of its own and once of the
//! same tree without one, and the key, a header value and the body never reach the shape or its
//! answer. The kinds that only a forwarded call gives (502, 503) are in `passthrough_tests.rs`.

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
/// 422, a forbidden route 403), its own content type and body, and a line of everything it was
/// told in `seen`.
pub(crate) fn customer_shape(seen: Seen) -> ErrorShape {
    ErrorShape::new("customer", move |r| {
        seen.lock().unwrap().push(format!(
            "{} {} {} {}",
            r.kind.as_str(),
            r.status,
            r.code,
            r.message
        ));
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
        Shaped::new(
            status,
            CUSTOMER,
            json!({"message": r.message, "hint": r.kind.as_str(), "details": r.code}).to_string(),
        )
    })
}

/// A header value and a body text that must never reach a shape.
const HEADER_MARK: &str = "hdr-mark-4711";
const BODY_MARK: &str = "body-mark-0815";
const PATH_MARK: &str = "path-mark-2024";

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
            let mut h = mine.to_vec();
            h.push(("x-limit", HEADER_MARK));
            // `par.counted` reads x-limit, but its rate is spent by now, so the list is asked.
            let q = format!("/api/par/parties?limit={HEADER_MARK}");
            call(&g.r, "GET", &q, &h, None).await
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
        // (the tree's own 404 and 405 belong to no route and carry none, as before).
        if !matches!(c.kind, RefusalKind::NoRoute | RefusalKind::MethodNotAllowed) {
            assert_eq!(got.header("cache-control"), "no-store", "{:?}", c.kind);
        }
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

/// The key, a header value, the body and a part of the path never reach the shape function, and
/// so never its answer: it is told the kind, obop's status, obop's code word and obop's own text.
#[tokio::test]
async fn the_key_never_reaches_the_shape_or_its_body() {
    let seen: Seen = Arc::default();
    let g = rig(Some(customer_shape(seen.clone()))).await;
    let secrets = [
        g.key.clone(),
        g.key["obop_svc_".len()..].to_string(),
        g.other.clone(),
        UNKNOWN_KEY.to_string(),
        HEADER_MARK.to_string(),
        BODY_MARK.to_string(),
        PATH_MARK.to_string(),
    ];
    for c in cases() {
        let got = ask(&g, c.kind).await;
        for s in &secrets {
            assert!(!got.text.contains(s.as_str()), "{:?}: {}", c.kind, got.text);
            for (name, v) in &got.h {
                assert!(
                    !v.to_str().unwrap_or("").contains(s.as_str()),
                    "{:?}: the header {name}",
                    c.kind
                );
            }
        }
    }
    let told = seen.lock().unwrap().join("\n");
    assert_eq!(seen.lock().unwrap().len(), cases().len(), "{told}");
    for s in &secrets {
        assert!(
            !told.contains(s.as_str()),
            "the shape was told {s:?}: {told}"
        );
    }
}
