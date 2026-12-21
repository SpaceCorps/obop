//! D102 Decision 14: a key reader per route and several candidate keys tried in order, against an
//! authenticator that records which keys it was asked about. The same through real service keys,
//! counters and the security log is in `crates/obop/tests/routes/routes_tests.rs`.

use crate::routes::{
    Bind, CANDIDATES_MAX, CorsMode, Credential, ErrorShape, KeyReader, Out, Render, Route,
    RouteTree, Shaped, Verb, validate,
};
use crate::{HttpState, router};
use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request};
use obop_commands::{
    Authenticator, Dispatcher, Principal, ServiceError, ServiceLimits, ServiceUse, Store,
};
use obop_registry::{FieldDef, ModelDef, Module, intern};
use obop_types::DataClass;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const GROUP: &str = "ky.user";
const OTHER: &str = "ky.other";

// Every key of these tests holds the word SECRET, so that one search finds any of them.
const GOOD: &str = "SECRET-good";
const SECOND: &str = "SECRET-second";
const NO_GROUP: &str = "SECRET-nogroup";
const NO_GROUP_2: &str = "SECRET-nogroup-2";
const ELSEWHERE: &str = "SECRET-elsewhere";
const BUSY: &str = "SECRET-busy";
const DOWN: &str = "SECRET-down";
const JUNK: &str = "SECRET-junk";

/// Knows a fixed set of service keys and records every key it is asked about.
#[derive(Default)]
struct Keys {
    asked: Mutex<Vec<String>>,
}

impl Keys {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

fn account(name: &str, group: &str) -> Principal {
    Principal::service(
        &format!("service:{name}"),
        &[group],
        ServiceLimits::default(),
    )
}

impl Authenticator for Keys {
    fn resolve(&self, _: &str) -> Option<Principal> {
        None
    }
    fn login(&self, _: &str, _: &str) -> Result<String, String> {
        Err("no login in this test".into())
    }
    fn issue_agent_token(&self, _: &Principal, _: &[String], _: &str) -> Result<String, String> {
        Err("no agent tokens in this test".into())
    }
    fn resolve_service(&self, key: &str, _: ServiceUse<'_>) -> Result<Principal, ServiceError> {
        self.asked.lock().unwrap().push(key.to_string());
        match key {
            GOOD => Ok(account("good", GROUP)),
            SECOND => Ok(account("second", GROUP)),
            NO_GROUP => Ok(account("nogroup", OTHER)),
            NO_GROUP_2 => Ok(account("nogroup2", OTHER)),
            ELSEWHERE => Err(ServiceError::WrongSurface),
            BUSY => Err(ServiceError::RateLimited { retry_after: 7 }),
            DOWN => Err(ServiceError::Unavailable("the store is down".into())),
            _ => Err(ServiceError::Unknown),
        }
    }
}

fn dispatcher() -> Arc<Dispatcher> {
    let model = |name: &str, group: &'static str| ModelDef {
        name: intern(name),
        description: "d",
        read_group: group,
        write_group: group,
        access: None,
        fields: vec![FieldDef::new("title", "d", DataClass::None, false, group)],
        commands: vec![],
        ext: Default::default(),
    };
    // The second model only declares the other group, so that an account can hold it.
    let module = Module {
        id: "ky".into(),
        name: "Keys".into(),
        models: vec![model("ky_item", GROUP), model("ky_other", OTHER)],
        ..Module::default()
    };
    let store = Store::open("memory:").unwrap();
    let d = Arc::new(Dispatcher::new());
    d.register_crud(&module, &store);
    d
}

fn list(id: &str) -> Route {
    Route::new(
        id,
        "ky@1",
        Verb::Get,
        &format!("/{id}"),
        "ky_item.list",
        GROUP,
    )
    .render(Render::Rows {
        fields: vec![Out::same("id")],
        wrap: None,
        total: None,
        carry: vec![],
    })
}

/// A bearer token, a header, a header with a scheme and a query parameter, in that order.
fn four_places() -> KeyReader {
    KeyReader::in_order([
        KeyReader::bearer(),
        KeyReader::header("x-one"),
        KeyReader::header_with_scheme("x-two", "Token"),
        KeyReader::query("apikey"),
    ])
}

fn tree() -> RouteTree {
    RouteTree::new("ky", "ky")
        .cors(CorsMode::Open)
        .reader(four_places())
        .key_in_url()
        .route(list("all"))
        .route(list("narrow").reader(KeyReader::in_order([
            KeyReader::header("x-narrow"),
            KeyReader::bearer(),
        ])))
}

struct Rig {
    r: Router,
    keys: Arc<Keys>,
}

fn rig(tree: RouteTree) -> Rig {
    let keys = Arc::new(Keys::default());
    let state = HttpState::with_mcp(dispatcher(), keys.clone(), crate::mcp::McpConfig::default());
    state.set_route_trees(vec![tree]).unwrap();
    Rig {
        r: router(state, None),
        keys,
    }
}

struct Got {
    status: u16,
    headers: HeaderMap,
    body: String,
}

impl Got {
    fn all(&self, name: &str) -> String {
        self.headers
            .get_all(name)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

async fn send(r: &Router, method: &str, path: &str, headers: &[(&str, &str)]) -> Got {
    // The paths are written below `/api`: `every_first_segment_the_router_mounts_is_reserved`
    // reads this file too, and a path of a test is not a route that obop serves.
    let mut req = Request::builder().method(method).uri(format!("/api{path}"));
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = r
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (parts, body) = resp.into_parts();
    let bytes = axum::body::to_bytes(body, 1 << 20).await.unwrap();
    Got {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

async fn get(g: &Rig, path: &str, headers: &[(&str, &str)]) -> (u16, Vec<String>) {
    let got = send(&g.r, "GET", path, headers).await;
    (got.status, g.keys.take())
}

fn bearer(k: &str) -> String {
    format!("Bearer {k}")
}

#[tokio::test]
async fn each_place_of_a_reader_in_order_carries_a_key_on_its_own() {
    let g = rig(tree());
    let b = bearer(GOOD);
    let token = format!("Token {GOOD}");
    for (path, headers) in [
        ("/ky/all", vec![("authorization", b.as_str())]),
        ("/ky/all", vec![("x-one", GOOD)]),
        ("/ky/all", vec![("x-two", token.as_str())]),
        ("/ky/all?apikey=SECRET-good", vec![]),
    ] {
        let (status, asked) = get(&g, path, &headers).await;
        assert_eq!(
            (status, asked),
            (200, vec![GOOD.to_string()]),
            "{path} {headers:?}"
        );
    }
}

#[tokio::test]
async fn candidates_are_tried_in_the_order_of_the_places_and_the_first_wins() {
    let g = rig(tree());
    let junk = bearer(JUNK);
    let token = format!("Token {ELSEWHERE}");
    // Sent in another order than the reader's: the reader's order is the one that counts.
    let (status, asked) = get(
        &g,
        "/ky/all?apikey=SECRET-second",
        &[("x-two", &token), ("x-one", GOOD), ("authorization", &junk)],
    )
    .await;
    // The wrong first candidate is passed over, the right second one wins, and nothing after it is
    // looked at.
    assert_eq!(status, 200);
    assert_eq!(asked, [JUNK, GOOD]);
    // Two keys that may both call: the first place wins.
    let first = bearer(SECOND);
    let (status, asked) = get(&g, "/ky/all", &[("x-one", GOOD), ("authorization", &first)]).await;
    assert_eq!((status, asked), (200, vec![SECOND.to_string()]));
    // A key for another door is passed over too.
    let (status, asked) = get(&g, "/ky/all?apikey=SECRET-good", &[("x-two", &token)]).await;
    assert_eq!(status, 200);
    assert_eq!(asked, [ELSEWHERE, GOOD]);
    // A place that holds two values adds no candidate and does not stop the places after it.
    let (status, asked) = get(
        &g,
        "/ky/all",
        &[
            ("x-one", JUNK),
            ("x-one", SECOND),
            ("authorization", &junk),
            ("x-two", "Token SECRET-good"),
        ],
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(asked, [JUNK, GOOD]);
}

#[tokio::test]
async fn the_first_candidate_that_may_call_the_route_is_the_caller() {
    let g = rig(tree());
    // The first resolves and lacks the route's group, the second holds it.
    let b = bearer(NO_GROUP);
    let (status, asked) = get(&g, "/ky/all", &[("authorization", &b), ("x-one", GOOD)]).await;
    assert_eq!(
        (status, asked),
        (200, vec![NO_GROUP.to_string(), GOOD.to_string()])
    );
    // None holds it: refused as an account outside the group is (404), after every candidate.
    let (status, asked) = get(
        &g,
        "/ky/all?apikey=SECRET-junk",
        &[("authorization", &b), ("x-one", NO_GROUP_2)],
    )
    .await;
    assert_eq!(status, 404);
    assert_eq!(asked, [NO_GROUP, NO_GROUP_2, JUNK]);
}

#[tokio::test]
async fn when_no_candidate_resolves_the_refusal_says_the_most_it_knows() {
    let g = rig(tree());
    let junk = bearer(JUNK);
    let (status, asked) = get(
        &g,
        "/ky/all",
        &[("authorization", &junk), ("x-one", "SECRET-more")],
    )
    .await;
    assert_eq!((status, asked.len()), (401, 2));
    // One of them is a live key at the wrong door: 403, wherever it stands.
    for headers in [
        vec![("authorization", junk.as_str()), ("x-one", ELSEWHERE)],
        vec![("x-one", JUNK), ("x-two", "Token SECRET-elsewhere")],
    ] {
        assert_eq!(get(&g, "/ky/all", &headers).await.0, 403, "{headers:?}");
    }
    // No candidate at all: 401, and the authenticator is not asked.
    for (path, headers) in [
        ("/ky/all", vec![]),
        ("/ky/all?apikey=", vec![("x-one", "")]),
        (
            "/ky/all?apikey=a&apikey=b",
            vec![("authorization", "Basic abc")],
        ),
        ("/ky/all?other=SECRET-good", vec![("x-three", GOOD)]),
    ] {
        assert_eq!(
            get(&g, path, &headers).await,
            (401, vec![]),
            "{path} {headers:?}"
        );
    }
}

#[tokio::test]
async fn a_candidate_over_its_limit_or_a_silent_store_ends_the_tries() {
    let g = rig(tree());
    for (stop, status) in [(BUSY, 429), (DOWN, 503)] {
        let first = bearer(stop);
        let got = send(
            &g.r,
            "GET",
            "/ky/all",
            &[("authorization", &first), ("x-one", GOOD)],
        )
        .await;
        assert_eq!(got.status, status, "{}", got.body);
        assert_eq!(g.keys.take(), [stop], "the next candidate is not tried");
        // Also after a candidate that resolved without the group: no guess.
        let first = bearer(NO_GROUP);
        let got = send(
            &g.r,
            "GET",
            "/ky/all",
            &[("authorization", &first), ("x-one", stop)],
        )
        .await;
        assert_eq!(got.status, status, "{}", got.body);
        assert_eq!(g.keys.take(), [NO_GROUP, stop]);
    }
}

#[tokio::test]
async fn more_candidates_than_the_most_are_none_and_a_repeated_one_is_tried_once() {
    // A reader of the build's own that gives one candidate per comma.
    let split = KeyReader::custom("x-many: a,b,c", &["x-many"], false, |h, _| {
        h.get("x-many")
            .and_then(|v| v.to_str().ok())
            .map_or(Credential::Absent, |v| {
                Credential::Keys(v.split(',').map(String::from).collect())
            })
    });
    let g = rig(RouteTree::new("ky", "ky").reader(split).route(list("all")));
    let numbered = |n: usize| {
        (0..n)
            .map(|i| format!("SECRET-{i}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let (status, asked) = get(&g, "/ky/all", &[("x-many", &numbered(CANDIDATES_MAX))]).await;
    assert_eq!((status, asked.len()), (401, CANDIDATES_MAX));
    let too_many = format!("{GOOD},{}", numbered(CANDIDATES_MAX));
    assert_eq!(
        get(&g, "/ky/all", &[("x-many", &too_many)]).await,
        (401, vec![]),
        "one too many: nothing is tried, not even the good first one"
    );
    // Empty and over-long values are no candidates; the same key twice is one try.
    let long = "S".repeat(513);
    let list_of = format!(",{long},{JUNK},{JUNK},{NO_GROUP},{NO_GROUP}");
    let (status, asked) = get(&g, "/ky/all", &[("x-many", &list_of)]).await;
    assert_eq!(
        (status, asked),
        (404, vec![JUNK.to_string(), NO_GROUP.to_string()])
    );
}

#[tokio::test]
async fn a_routes_own_reader_replaces_the_trees_on_that_route_only() {
    let g = rig(tree());
    // The route's reader, in its own order.
    let b = bearer(SECOND);
    let (status, asked) = get(
        &g,
        "/ky/narrow",
        &[("authorization", &b), ("x-narrow", GOOD)],
    )
    .await;
    assert_eq!((status, asked), (200, vec![GOOD.to_string()]));
    // The tree's places are not read there.
    for (path, headers) in [
        ("/ky/narrow", vec![("x-one", GOOD)]),
        ("/ky/narrow", vec![("x-two", "Token SECRET-good")]),
        ("/ky/narrow?apikey=SECRET-good", vec![]),
    ] {
        assert_eq!(
            get(&g, path, &headers).await,
            (401, vec![]),
            "{path} {headers:?}"
        );
    }
    // And the route's places are not read by the other routes.
    assert_eq!(
        get(&g, "/ky/all", &[("x-narrow", GOOD)]).await,
        (401, vec![])
    );
    // `Vary` and the preflight follow the reader of the route.
    let narrow = send(&g.r, "GET", "/ky/narrow", &[("x-narrow", GOOD)]).await;
    let vary = narrow.all("vary").to_ascii_lowercase();
    assert!(
        vary.contains("x-narrow") && vary.contains("authorization"),
        "{vary}"
    );
    assert!(!vary.contains("x-one") && !vary.contains("x-two"), "{vary}");
    let all = send(&g.r, "GET", "/ky/all", &[("x-one", GOOD)]).await;
    let vary = all.all("vary").to_ascii_lowercase();
    assert!(
        vary.contains("x-one") && !vary.contains("x-narrow"),
        "{vary}"
    );
    let preflight = |path: &'static str, asks: &'static str| {
        let r = g.r.clone();
        async move {
            send(
                &r,
                "OPTIONS",
                path,
                &[
                    ("origin", "https://page.example"),
                    ("access-control-request-method", "GET"),
                    ("access-control-request-headers", asks),
                ],
            )
            .await
            .status
        }
    };
    assert_eq!(
        preflight("/ky/narrow", "x-narrow, authorization").await,
        204
    );
    assert_eq!(preflight("/ky/narrow", "x-one").await, 403);
    assert_eq!(
        preflight("/ky/all", "x-one, x-two, authorization").await,
        204
    );
    assert_eq!(preflight("/ky/all", "x-narrow").await, 403);
}

#[test]
fn a_reader_of_a_route_is_checked_at_start_like_the_trees() {
    let d = dispatcher();
    let said = |t: RouteTree| validate(&[t], &d).unwrap_err().0;
    let plain = || RouteTree::new("ky", "ky");
    // A key in a URL needs key_in_url, on the route's reader as on the tree's, also when the URL is
    // only one of several places.
    for reader in [
        KeyReader::query("apikey"),
        KeyReader::in_order([KeyReader::bearer(), KeyReader::query("apikey")]),
        KeyReader::custom("own", &[], true, |_, _| Credential::Absent),
    ] {
        let e = said(plain().route(list("all").reader(reader.clone())));
        assert!(e.contains("key_in_url") && e.contains("\"all\""), "{e}");
        assert!(
            validate(
                &[plain()
                    .key_in_url()
                    .route(list("all").reader(reader.clone()))],
                &d
            )
            .is_ok()
        );
        assert!(said(plain().reader(reader).route(list("all"))).contains("key_in_url"));
    }
    // A reader made in order has at least one place and no more than can be tried.
    let places =
        |n: usize| KeyReader::in_order((0..n).map(|i| KeyReader::header(&format!("x-{i}"))));
    assert!(
        validate(
            &[plain().route(list("all").reader(places(CANDIDATES_MAX)))],
            &d
        )
        .is_ok()
    );
    for n in [0, CANDIDATES_MAX + 1] {
        assert!(said(plain().route(list("all").reader(places(n)))).contains("places"));
        assert!(said(plain().reader(places(n)).route(list("all"))).contains("places"));
    }
    // A reader of a reader counts every place.
    let nested = KeyReader::in_order([places(CANDIDATES_MAX), KeyReader::bearer()]);
    assert!(said(plain().route(list("all").reader(nested))).contains("places"));
    // A route's reader names real headers.
    let bad = KeyReader::custom("own", &["not a header"], false, |_, _| Credential::Absent);
    assert!(said(plain().route(list("all").reader(bad))).contains("not a header"));
    // The tree's reader serves its fallback and every preflight, so its names are checked also when
    // every route has a reader of its own.
    let bad = || KeyReader::custom("own", &["not a header"], false, |_, _| Credential::Absent);
    let e = said(
        plain()
            .reader(bad())
            .route(list("all").reader(KeyReader::bearer())),
    );
    assert!(e.contains("not a header"), "{e}");
    assert!(
        validate(
            &[plain()
                .reader(KeyReader::bearer())
                .route(list("all").reader(KeyReader::bearer()))],
            &d
        )
        .is_ok()
    );
}

#[test]
fn a_reader_in_order_gives_its_finds_in_order_and_a_credential_never_prints_a_key() {
    let r = four_places();
    assert!(r.reads_url());
    let mut h = HeaderMap::new();
    h.insert("authorization", "Bearer SECRET-1".parse().unwrap());
    h.insert("x-two", "token SECRET-3".parse().unwrap());
    let uri = "/x?apikey=SECRET-4".parse().unwrap();
    let found = r.read(&h, &uri);
    assert_eq!(
        found,
        Credential::Keys(vec![
            "SECRET-1".into(),
            "SECRET-3".into(),
            "SECRET-4".into()
        ])
    );
    assert_eq!(
        r.read(&HeaderMap::new(), &"/x".parse().unwrap()),
        Credential::Absent
    );
    for c in [
        found,
        Credential::Key("SECRET-1".into()),
        Credential::Absent,
    ] {
        let shown = format!("{c:?} {c:#?}");
        assert!(!shown.contains("SECRET"), "{shown}");
    }
    assert!(!format!("{r:?}").contains("SECRET"));
}

/// No candidate, the winner's included, is in an answer, a header of an answer, what the tree's
/// error shape is told, or a line of the server's log, through every way the tries can end.
#[test]
fn no_candidate_reaches_a_log_or_an_error() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = told.clone();
    // Told everything it can be, and echoes it; one kind gets an answer that cannot be sent, which
    // is the line the server logs on this path.
    let shape = ErrorShape::new("echo", move |r| {
        let text = format!("{r:?}");
        seen.lock().unwrap().push(text.clone());
        if r.status == 429 {
            return Shaped::new(204, "text/plain", Vec::new());
        }
        Shaped::new(r.status, "text/plain", text)
    });
    let routes = || {
        RouteTree::new("ky", "ky")
            .reader(four_places())
            .key_in_url()
            .error_shape(shape.clone())
            .route(
                list("all")
                    // The route binds the parameter that holds the key and one that does not.
                    .bind(Bind::query("apikey", "apikey"))
                    .bind(Bind::query("limit", "limit").int()),
            )
    };
    let (answers, lines) = crate::log_capture::captured_everywhere(|| {
        rt.block_on(async {
            let g = rig(routes());
            let mut answers = String::new();
            for (first, second) in [
                (GOOD, SECOND),
                (JUNK, GOOD),
                (JUNK, JUNK),
                (NO_GROUP, JUNK),
                (ELSEWHERE, JUNK),
                (BUSY, GOOD),
                (DOWN, GOOD),
            ] {
                let first = bearer(first);
                for path in [
                    "/ky/all?apikey=SECRET-query",
                    "/ky/all?apikey=SECRET-query&limit=nope",
                ] {
                    let got = send(
                        &g.r,
                        "GET",
                        path,
                        &[("authorization", &first), ("x-one", second)],
                    )
                    .await;
                    answers.push_str(&format!("{} {:?} {}\n", got.status, got.headers, got.body));
                }
            }
            answers
        })
    });
    let log = lines.join("\n");
    assert!(
        log.contains("route error shape \"echo\""),
        "the capture sees this server's lines: {log}"
    );
    let told = told.lock().unwrap().join("\n");
    assert!(
        told.contains("RateLimited") && told.contains("UnknownKey"),
        "{told}"
    );
    for (what, text) in [
        ("an answer", &answers),
        ("the log", &log),
        ("the shape", &told),
    ] {
        assert!(
            !text.contains("SECRET"),
            "a candidate reached {what}: {text}"
        );
    }
}

/// The code that tries the candidates and the reader write no line and format nothing of a request.
#[test]
fn the_code_that_tries_the_candidates_writes_no_line() {
    let src = include_str!("routes.rs");
    let from = src.find("fn authenticate(").unwrap();
    let to = from + src[from..].find("async fn serve_route(").unwrap();
    let start = src.find("pub enum Credential").unwrap();
    let end = start
        + src[start..]
            .find("// ---- the tree's own error shape")
            .unwrap();
    for part in [&src[from..to], &src[start..end]] {
        for banned in [
            "log_line",
            "eprintln!",
            "println!",
            "dbg!",
            "print!(",
            "tracing::",
        ] {
            assert!(!part.contains(banned), "{banned} where keys are handled");
        }
    }
}
