//! D102 R3: the parts of the pass-through that need the log of the server, the breaker's clock and
//! the limits, tested by calling [`passthrough::serve`] against a stand-in upstream service on a
//! loopback port. The tests through the whole program (the router, the owner switch, the commands)
//! are in `crates/obop/tests/routes/passthrough_tests.rs`.

use crate::HttpState;
use crate::passkeys::tests::Nobody;
use crate::passthrough::{self, BreakerConfig, Gates, Rt, Target, Upstream};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use obop_commands::route_owner;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A body that has promised bytes and sends none.
struct Stalled;

impl http_body::Body for Stalled {
    type Data = axum::body::Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        std::task::Poll::Pending
    }
}

struct Up {
    origin: String,
    hits: Arc<AtomicUsize>,
    methods: Arc<Mutex<Vec<String>>>,
    status: Arc<AtomicUsize>,
    delay_ms: Arc<AtomicUsize>,
    body_len: Arc<AtomicUsize>,
}

fn upstream() -> Up {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let up = Up {
        origin: format!("http://127.0.0.1:{port}"),
        hits: Arc::default(),
        methods: Arc::default(),
        status: Arc::new(AtomicUsize::new(200)),
        delay_ms: Arc::default(),
        body_len: Arc::new(AtomicUsize::new(2)),
    };
    let (hits, methods, status, delay, len) = (
        up.hits.clone(),
        up.methods.clone(),
        up.status.clone(),
        up.delay_ms.clone(),
        up.body_len.clone(),
    );
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { break };
            let (hits, methods, status, delay, len) = (
                hits.clone(),
                methods.clone(),
                status.clone(),
                delay.clone(),
                len.clone(),
            );
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let end = loop {
                    let n = c.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..end]).to_string();
                let want: usize = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(str::to_string)
                    })
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                while buf.len() < end + want {
                    let n = c.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                hits.fetch_add(1, Ordering::SeqCst);
                methods
                    .lock()
                    .unwrap()
                    .push(head.split(' ').next().unwrap_or("").to_string());
                std::thread::sleep(Duration::from_millis(delay.load(Ordering::SeqCst) as u64));
                let body = "x".repeat(len.load(Ordering::SeqCst));
                let _ = write!(
                    c,
                    "HTTP/1.1 {} S\r\netag: \"v1\"\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    status.load(Ordering::SeqCst),
                    body.len()
                );
            });
        }
    });
    up
}

fn state() -> Arc<HttpState> {
    HttpState::with_mcp(
        Arc::new(obop_commands::Dispatcher::new()),
        Arc::new(Nobody),
        crate::mcp::McpConfig::default(),
    )
}

/// The egress gates as the connectors' runtime hands them over: the policy in this server's store,
/// and `OBOP_CONNECTORS_ALLOW_LOOPBACK` as given (a test cannot set the environment of its process
/// safely, so it passes what the runtime would have read).
fn gates(s: &HttpState, allow_loopback: bool) -> Gates {
    Gates {
        policy: s.shared.backend.clone(),
        allow_loopback,
        outbound: Default::default(),
    }
}

/// A pass-through with loopback allowed, as every test of the stand-in on a loopback port needs.
fn rt_open(s: &HttpState, prefix: &str, up: &Upstream) -> Result<Arc<Rt>, String> {
    Rt::new(prefix, up, &gates(s, true))
}

/// Save the operator's egress policy, as `egress_policy` holds it.
fn set_policy(s: &HttpState, fields: serde_json::Value) {
    use obop_connectors::model::{EGRESS_POLICY, INSTANCE};
    let b = &s.shared.backend;
    let f = fields.as_object().unwrap();
    if b.get(EGRESS_POLICY, INSTANCE).unwrap().is_some() {
        b.update(EGRESS_POLICY, INSTANCE, f).unwrap();
    } else {
        b.insert(EGRESS_POLICY, INSTANCE, f).unwrap();
    }
}

fn quick(origin: &str) -> Upstream {
    Upstream::new(origin)
        .timeout(Duration::from_millis(400))
        .breaker(BreakerConfig {
            window: 4,
            min_calls: 2,
            failure_percent: 50,
            cool_off: Duration::from_millis(250),
        })
}

fn target(relay: bool) -> Target {
    Target {
        id: "r1".into(),
        allowed: ["accept", "content-type", "authorization"]
            .into_iter()
            .map(String::from)
            .collect(),
        relay_writes: relay,
        body_limit: 1 << 20,
        verbatim: false,
    }
}

async fn go(
    s: &Arc<HttpState>,
    rt: &Arc<Rt>,
    method: &str,
    uri: &str,
    body: &str,
    relay: bool,
) -> axum::response::Response {
    go_with(s, rt, target(relay), method, uri, body).await
}

async fn go_with(
    s: &Arc<HttpState>,
    rt: &Arc<Rt>,
    target: Target,
    method: &str,
    uri: &str,
    body: &str,
) -> axum::response::Response {
    // The tail of a path under the tree `ext`. (Not spelled `/api/ext/...`: the scan that lists the
    // first segments of the router reads this file, which it cannot tell is test code.)
    let (parts, _) = Request::builder()
        .method(method)
        .uri(format!("/api/{}{}", "ext", uri))
        .header("authorization", "Bearer SECRETKEY")
        .header("content-length", body.len().to_string())
        .body(())
        .unwrap()
        .into_parts();
    passthrough::serve(
        s.clone(),
        rt.clone(),
        target,
        parts,
        Body::from(body.to_string()),
    )
    .await
}

fn code(r: &axum::response::Response) -> String {
    r.headers()
        .get("x-obop-served-by")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

async fn text(r: axum::response::Response) -> String {
    let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
    String::from_utf8_lossy(&b).to_string()
}

fn breaker_state(s: &HttpState, prefix: &str) -> String {
    let v = s
        .shared
        .backend
        .kv_get(&route_owner::breaker_key(prefix))
        .unwrap()
        .unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&v)
        .map(|j| j["state"].as_str().unwrap_or("").to_string())
        .unwrap_or_default()
}

#[tokio::test]
async fn a_post_is_sent_once_and_never_retried_after_a_timeout() {
    let up = upstream();
    up.delay_ms.store(1200, Ordering::SeqCst);
    let s = state();
    let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
    let r = go(&s, &rt, "POST", "/budget", r#"{"v":1}"#, true).await;
    assert_eq!(r.status(), StatusCode::GATEWAY_TIMEOUT);
    // Wait for the stand-in to finish its slow answer, and for any retry to show.
    tokio::time::sleep(Duration::from_millis(1600)).await;
    assert_eq!(up.hits.load(Ordering::SeqCst), 1, "sent once, not retried");
    // A GET is not retried either: nothing in the pass-through repeats a call.
    let r = go(&s, &rt, "GET", "/kpi", "", false).await;
    assert_eq!(r.status(), StatusCode::GATEWAY_TIMEOUT);
    tokio::time::sleep(Duration::from_millis(1600)).await;
    assert_eq!(up.hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn the_breaker_opens_answers_503_stops_the_calls_and_closes_after_a_probe() {
    let up = upstream();
    up.status.store(500, Ordering::SeqCst);
    let s = state();
    let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
    for _ in 0..2 {
        let r = go(&s, &rt, "GET", "/kpi", "", false).await;
        assert_eq!(
            r.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "the answer as it is"
        );
        assert_eq!(code(&r), "upstream");
    }
    assert_eq!(
        breaker_state(&s, "ext"),
        "open",
        "reported to the shared store"
    );
    // Refused at once: no call is sent, and the answer says when to try again and who answered.
    let before = up.hits.load(Ordering::SeqCst);
    let r = go(&s, &rt, "GET", "/kpi", "", false).await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(code(&r), "breaker");
    assert!(r.headers().contains_key("retry-after"));
    assert_eq!(up.hits.load(Ordering::SeqCst), before);
    // A write is refused the same way, and nothing is queued to be sent when it closes.
    let r = go(&s, &rt, "POST", "/budget", r#"{"v":1}"#, true).await;
    assert_eq!(code(&r), "breaker");
    assert_eq!(up.hits.load(Ordering::SeqCst), before);
    // After the cool-off one probe goes; it succeeds and the breaker closes.
    tokio::time::sleep(Duration::from_millis(350)).await;
    up.status.store(200, Ordering::SeqCst);
    let r = go(&s, &rt, "GET", "/kpi", "", false).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(code(&r), "upstream");
    assert_eq!(breaker_state(&s, "ext"), "closed");
    assert_eq!(
        up.methods.lock().unwrap().as_slice(),
        ["GET", "GET", "GET"],
        "the refused POST was never replayed"
    );
    assert_eq!(rt.view().state, "closed");
}

#[tokio::test]
async fn a_caller_s_own_bad_request_does_not_count_against_the_upstream() {
    let up = upstream();
    up.status.store(404, Ordering::SeqCst);
    let s = state();
    let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
    for _ in 0..6 {
        let r = go(&s, &rt, "GET", "/nothing", "", false).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
    assert_eq!(rt.view().state, "closed");
    // Nor do the refusals that never reach it.
    for _ in 0..6 {
        let r = go(&s, &rt, "GET", "/../x", "", false).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let r = go(&s, &rt, "POST", "/x", "{}", false).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
    }
    assert_eq!(rt.view().state, "closed");
    assert_eq!(up.hits.load(Ordering::SeqCst), 6);
}

#[tokio::test]
async fn the_limits_hold_a_big_request_is_413_and_a_big_answer_is_502() {
    let up = upstream();
    up.body_len.store(100, Ordering::SeqCst);
    let s = state();
    let rt = rt_open(&s, "ext", &quick(&up.origin).limits(16, 50)).unwrap();
    let r = go(&s, &rt, "PUT", "/x", &"a".repeat(100), true).await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(up.hits.load(Ordering::SeqCst), 0, "nothing was sent");
    let r = go(&s, &rt, "GET", "/x", "", false).await;
    assert_eq!(r.status(), StatusCode::BAD_GATEWAY);
    assert!(text(r).await.contains("upstream_too_large"));
    // An answer that is too large says nothing about whether the service is up.
    assert_eq!(rt.view().state, "closed");
}

#[tokio::test]
async fn a_conditional_get_answered_304_is_relayed_and_is_not_a_failure() {
    let up = upstream();
    up.status.store(304, Ordering::SeqCst);
    up.body_len.store(0, Ordering::SeqCst);
    let s = state();
    let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
    // More revalidations than the window holds: a failure each would have opened the breaker.
    for _ in 0..8 {
        let r = go(&s, &rt, "GET", "/kpi", "", false).await;
        assert_eq!(r.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(r.headers().get("etag").unwrap(), "\"v1\"");
        assert_eq!(code(&r), "upstream");
    }
    assert_eq!(rt.view().state, "closed");
    assert_eq!(up.hits.load(Ordering::SeqCst), 8);
    // A redirect is still never followed, and still a failure.
    up.status.store(302, Ordering::SeqCst);
    let r = go(&s, &rt, "GET", "/kpi", "", false).await;
    assert_eq!(r.status(), StatusCode::BAD_GATEWAY);
    assert!(text(r).await.contains("upstream_redirect"));
}

#[tokio::test]
async fn the_route_s_own_body_limit_holds_when_the_upstream_service_owns_it() {
    let up = upstream();
    let s = state();
    let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
    let mut t = target(true);
    t.body_limit = 16;
    let r = go_with(&s, &rt, t, "POST", "/x", &"a".repeat(17)).await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(up.hits.load(Ordering::SeqCst), 0);
    let mut t = target(true);
    t.body_limit = 16;
    let r = go_with(&s, &rt, t, "POST", "/x", &"a".repeat(16)).await;
    assert_eq!(r.status(), StatusCode::OK);
    // The tree's limit is the ceiling even for a route that asks for more.
    let rt = rt_open(&s, "ext", &quick(&up.origin).limits(8, 50)).unwrap();
    let mut t = target(true);
    t.body_limit = 1 << 20;
    let r = go_with(&s, &rt, t, "POST", "/x", &"a".repeat(9)).await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn a_body_that_never_arrives_gives_the_place_back() {
    let up = upstream();
    let s = state();
    let rt = rt_open(&s, "ext", &quick(&up.origin).max_in_flight(1)).unwrap();
    let (parts, _) = Request::builder()
        .method("POST")
        .uri(format!("/api/{}{}", "ext", "/x"))
        .header("content-length", "100")
        .body(())
        .unwrap()
        .into_parts();
    // A caller with no key sends a header that promises a body and then says nothing.
    let started = std::time::Instant::now();
    let r = passthrough::serve(
        s.clone(),
        rt.clone(),
        target(true),
        parts,
        Body::new(Stalled),
    )
    .await;
    assert_eq!(r.status(), StatusCode::REQUEST_TIMEOUT);
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(text(r).await.contains("request_timeout"));
    assert_eq!(up.hits.load(Ordering::SeqCst), 0);
    // The only place is free again.
    let r = go(&s, &rt, "GET", "/x", "", false).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_refused_call_is_not_counted_as_forwarded_and_a_sent_one_is() {
    let up = upstream();
    let s = state();
    let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
    let total = |s: &HttpState| {
        let day = crate::routes::day_of(crate::routes::now_secs());
        s.shared
            .backend
            .counter_get(&format!("routes.calls:{day}:r1:upstream"))
            .unwrap_or(0)
    };
    assert_eq!(go(&s, &rt, "GET", "/../x", "", false).await.status(), 400);
    assert_eq!(go(&s, &rt, "POST", "/x", "{}", false).await.status(), 403);
    assert_eq!(go(&s, &rt, "TRACE", "/x", "", false).await.status(), 405);
    assert_eq!(total(&s), 0, "refusals made here are not forwarded calls");
    assert_eq!(go(&s, &rt, "GET", "/x", "", false).await.status(), 200);
    assert!(total(&s) > 0, "a sent call is counted");
}

/// The breaker is asked again when the call is sent: two calls can both pass the early check after
/// the cool-off, and only the first becomes the probe. The second is refused there and must not be
/// counted as forwarded. `send` is called directly so the race is not left to timing.
#[tokio::test]
async fn a_call_the_breaker_refuses_at_send_is_not_counted_as_forwarded() {
    let up = upstream();
    up.status.store(500, Ordering::SeqCst);
    let s = state();
    let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
    let total = |s: &HttpState| {
        let day = crate::routes::day_of(crate::routes::now_secs());
        s.shared
            .backend
            .counter_get(&format!("routes.calls:{day}:r1:upstream"))
            .unwrap_or(0)
    };
    for _ in 0..2 {
        assert_eq!(go(&s, &rt, "GET", "/kpi", "", false).await.status(), 500);
    }
    assert_eq!(breaker_state(&s, "ext"), "open");
    let sent = total(&s);
    let hits = up.hits.load(Ordering::SeqCst);
    let send = |s: Arc<HttpState>, rt: Arc<Rt>| {
        tokio::task::spawn_blocking(move || rt.send(&s, "r1", "GET", "/kpi", Vec::new(), None))
    };
    // The breaker is open: refused at send, nothing sent, nothing counted.
    let r = send(s.clone(), rt.clone()).await.unwrap();
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(code(&r), "breaker");
    assert_eq!(total(&s), sent, "an open breaker's refusal is not counted");
    // After the cool-off the first call takes the probe; a second one while the probe is out is
    // refused at send and is not counted either.
    tokio::time::sleep(Duration::from_millis(350)).await;
    up.status.store(200, Ordering::SeqCst);
    let (admit, _) = rt.breaker.admit();
    assert_eq!(admit, passthrough::Admit::Go { probe: true });
    let r = send(s.clone(), rt.clone()).await.unwrap();
    assert_eq!(code(&r), "breaker");
    assert_eq!(
        total(&s),
        sent,
        "a call refused while the probe is out is not counted"
    );
    assert_eq!(up.hits.load(Ordering::SeqCst), hits, "nothing was sent");
}

#[tokio::test]
async fn calls_on_their_way_are_capped_and_the_rest_are_told_to_wait() {
    let up = upstream();
    up.delay_ms.store(600, Ordering::SeqCst);
    let s = state();
    let rt = rt_open(
        &s,
        "ext",
        &quick(&up.origin)
            .max_in_flight(1)
            .timeout(Duration::from_secs(3)),
    )
    .unwrap();
    let (a, b) = tokio::join!(go(&s, &rt, "GET", "/a", "", false), async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        go(&s, &rt, "GET", "/b", "", false).await
    });
    assert_eq!(a.status(), StatusCode::OK);
    assert_eq!(b.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(b.headers().get("retry-after").unwrap(), "1");
    assert!(text(b).await.contains("upstream_busy"));
    assert_eq!(up.hits.load(Ordering::SeqCst), 1);
}

// ---- the egress gates (D102 Decision 18) ------------------------------------------------------

/// The calls of the route `r1` counted as forwarded today.
fn forwarded(s: &HttpState) -> u64 {
    let day = crate::routes::day_of(crate::routes::now_secs());
    s.shared
        .backend
        .counter_get(&format!("routes.calls:{day}:r1:upstream"))
        .unwrap_or(0)
}

/// A refusal of the gates: made here, before anything is sent, in the API's JSON shape.
async fn refused_by_the_gates(r: axum::response::Response, status: StatusCode, want: &str) {
    assert_eq!(r.status(), status);
    assert_eq!(
        code(&r),
        "local",
        "the instance refused it, not the upstream"
    );
    let body = text(r).await;
    assert!(body.contains(want), "{body}");
    assert!(
        !body.contains("127.0.0.1"),
        "the address is never told: {body}"
    );
}

#[tokio::test]
async fn an_upstream_host_outside_the_operators_allow_list_is_refused_and_the_breaker_does_not_count_it()
 {
    let up = upstream();
    let s = state();
    // The operator keeps a list, and the fixed origin's host is not on it.
    set_policy(
        &s,
        serde_json::json!({"host_allowlist": "up.example.com, *.example.org"}),
    );
    let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
    // More refusals than the breaker's window needs to open: none of them is a failure.
    for _ in 0..6 {
        let r = go(&s, &rt, "GET", "/kpi", "", false).await;
        refused_by_the_gates(r, StatusCode::BAD_GATEWAY, "upstream_not_allowed").await;
        let r = go(&s, &rt, "POST", "/budget", r#"{"v":1}"#, true).await;
        refused_by_the_gates(r, StatusCode::BAD_GATEWAY, "upstream_not_allowed").await;
    }
    assert_eq!(up.hits.load(Ordering::SeqCst), 0, "nothing was sent");
    assert_eq!(
        forwarded(&s),
        0,
        "a refusal of the gates is not a forwarded call"
    );
    let v = rt.view();
    assert_eq!(
        (v.state, v.calls, v.failures),
        ("closed", 0, 0),
        "the breaker counts it neither as a failure nor as a success"
    );
    assert_eq!(
        breaker_state(&s, "ext"),
        "",
        "no change of state was reported"
    );
    // The host on the list: the same call goes.
    set_policy(&s, serde_json::json!({"host_allowlist": "127.0.0.1"}));
    let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
    let r = go(&s, &rt, "GET", "/kpi", "", false).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(code(&r), "upstream");
    assert_eq!(up.hits.load(Ordering::SeqCst), 1);
    assert_eq!(forwarded(&s), 1);
}

/// The list is read at every request: a host the operator takes off the list is refused on the
/// next call, with no restart.
#[tokio::test]
async fn the_operators_list_is_read_at_every_request() {
    let up = upstream();
    let s = state();
    let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
    assert_eq!(go(&s, &rt, "GET", "/a", "", false).await.status(), 200);
    set_policy(&s, serde_json::json!({"host_allowlist": "up.example.com"}));
    let r = go(&s, &rt, "GET", "/a", "", false).await;
    refused_by_the_gates(r, StatusCode::BAD_GATEWAY, "upstream_not_allowed").await;
    assert_eq!(up.hits.load(Ordering::SeqCst), 1);
}

/// The client checks the operator's list again when it sends (its own copy, the one the
/// connectors' client keeps). `send` is called directly, past the early check, so the second
/// check is what refuses: nothing is sent, nothing is counted, and a probe is handed back.
#[tokio::test]
async fn the_client_checks_the_list_again_when_it_sends() {
    let up = upstream();
    let s = state();
    set_policy(&s, serde_json::json!({"host_allowlist": "up.example.com"}));
    let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
    let send = |s: Arc<HttpState>, rt: Arc<Rt>| {
        tokio::task::spawn_blocking(move || rt.send(&s, "r1", "GET", "/kpi", Vec::new(), None))
    };
    let r = send(s.clone(), rt.clone()).await.unwrap();
    refused_by_the_gates(r, StatusCode::BAD_GATEWAY, "upstream_not_allowed").await;
    assert_eq!(up.hits.load(Ordering::SeqCst), 0);
    assert_eq!(forwarded(&s), 0);
    assert_eq!(rt.view().calls, 0);
}

#[tokio::test]
async fn loopback_is_refused_unless_the_operator_allows_it() {
    let up = upstream();
    let s = state();
    // `OBOP_CONNECTORS_ALLOW_LOOPBACK` not set: the tree still starts (its local routes are
    // served), and every forwarded call to plain http on loopback is refused before it is sent.
    let rt = Rt::new("ext", &quick(&up.origin), &gates(&s, false)).unwrap();
    for _ in 0..4 {
        let r = go(&s, &rt, "GET", "/kpi", "", false).await;
        refused_by_the_gates(r, StatusCode::BAD_GATEWAY, "upstream_not_allowed").await;
    }
    assert_eq!(up.hits.load(Ordering::SeqCst), 0);
    assert_eq!(forwarded(&s), 0);
    assert_eq!(rt.view().calls, 0, "not counted by the breaker");
    // The client refuses it too, past the early check.
    let rt2 = rt.clone();
    let s2 = s.clone();
    let r =
        tokio::task::spawn_blocking(move || rt2.send(&s2, "r1", "GET", "/kpi", Vec::new(), None))
            .await
            .unwrap();
    refused_by_the_gates(r, StatusCode::BAD_GATEWAY, "upstream_not_allowed").await;
    assert_eq!(up.hits.load(Ordering::SeqCst), 0);
    // With the setting, the same origin is called.
    let rt = Rt::new("ext", &quick(&up.origin), &gates(&s, true)).unwrap();
    assert_eq!(go(&s, &rt, "GET", "/kpi", "", false).await.status(), 200);
    assert_eq!(up.hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn the_egress_switch_off_refuses_every_forwarded_call() {
    let up = upstream();
    let s = state();
    let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
    set_policy(&s, serde_json::json!({"flows_enabled": false}));
    for _ in 0..6 {
        let r = go(&s, &rt, "GET", "/kpi", "", false).await;
        refused_by_the_gates(r, StatusCode::SERVICE_UNAVAILABLE, "egress_off").await;
        let r = go(&s, &rt, "POST", "/budget", r#"{"v":1}"#, true).await;
        refused_by_the_gates(r, StatusCode::SERVICE_UNAVAILABLE, "egress_off").await;
    }
    assert_eq!(up.hits.load(Ordering::SeqCst), 0, "nothing left");
    assert_eq!(forwarded(&s), 0);
    assert_eq!(rt.view().calls, 0, "not counted by the breaker");
    // The switch is read at every request: on again, the next call goes.
    set_policy(&s, serde_json::json!({"flows_enabled": true}));
    assert_eq!(go(&s, &rt, "GET", "/kpi", "", false).await.status(), 200);
    assert_eq!(up.hits.load(Ordering::SeqCst), 1);
}

/// An instance that may not call out (D117) forwards nothing either.
#[tokio::test]
async fn an_instance_that_may_not_call_out_forwards_nothing() {
    let up = upstream();
    let s = state();
    let g = Gates {
        outbound: obop_connectors::net::Outbound::Off,
        ..gates(&s, true)
    };
    let rt = Rt::new("ext", &quick(&up.origin), &g).unwrap();
    let r = go(&s, &rt, "GET", "/kpi", "", false).await;
    refused_by_the_gates(r, StatusCode::SERVICE_UNAVAILABLE, "egress_off").await;
    assert_eq!(up.hits.load(Ordering::SeqCst), 0);
    assert_eq!(rt.view().calls, 0);
}

/// A store that cannot read the operator's policy is a 503, never a yes: nothing is sent.
#[tokio::test]
async fn a_policy_that_cannot_be_read_lets_nothing_out() {
    let up = upstream();
    let s = state();
    let flaky = obop_storage::testing::Flaky::new(s.shared.backend.clone());
    let g = Gates {
        policy: flaky.clone(),
        allow_loopback: true,
        outbound: Default::default(),
    };
    let rt = Rt::new("ext", &quick(&up.origin), &g).unwrap();
    flaky.refuse_model(
        obop_connectors::model::EGRESS_POLICY,
        obop_storage::testing::Mode::Reads,
    );
    let r = go(&s, &rt, "GET", "/kpi", "", false).await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(code(&r), "local");
    assert_eq!(up.hits.load(Ordering::SeqCst), 0);
    assert_eq!(rt.view().calls, 0);
}

/// A listener that counts the connections made to it and answers none: proof that a call was
/// not sent at all (a refusal that happens after the connect would show here).
fn watched_port() -> (u16, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(AtomicUsize::new(0));
    let n = seen.clone();
    std::thread::spawn(move || {
        for c in l.incoming() {
            if c.is_err() {
                break;
            }
            n.fetch_add(1, Ordering::SeqCst);
        }
    });
    (port, seen)
}

/// A literal address that is not public needs no name lookup, so it is refused with the other
/// gates: before the breaker, not counted, nothing sent, and told only that the operator does not
/// let the instance call it (never the address). More calls than the breaker's window needs to
/// open, so a count as failures would show.
#[tokio::test]
async fn a_literal_address_that_is_not_public_is_refused_before_the_breaker_and_never_called() {
    let s = state();
    let (port, seen) = watched_port();
    let loopback = format!("https://127.0.0.1:{port}");
    for origin in [
        "https://169.254.169.254",
        "https://10.0.0.5",
        "https://192.168.1.1",
        "https://[::1]",
        "https://[fd00::1]",
        loopback.as_str(),
    ] {
        // No `OBOP_CONNECTORS_ALLOW_LOOPBACK`.
        let rt = Rt::new("ext", &quick(origin), &gates(&s, false)).unwrap();
        for _ in 0..6 {
            let started = std::time::Instant::now();
            let r = go(&s, &rt, "GET", "/latest/meta-data", "", false).await;
            refused_by_the_gates(r, StatusCode::BAD_GATEWAY, "upstream_not_allowed").await;
            assert!(started.elapsed() < Duration::from_millis(300), "{origin}");
        }
        let v = rt.view();
        assert_eq!((v.state, v.calls, v.failures), ("closed", 0, 0), "{origin}");
    }
    assert_eq!(
        forwarded(&s),
        0,
        "a refusal of the gates is not a forwarded call"
    );
    assert_eq!(
        breaker_state(&s, "ext"),
        "",
        "no change of state was reported"
    );
    assert_eq!(
        seen.load(Ordering::SeqCst),
        0,
        "nothing reached the loopback port"
    );
}

/// The same loopback origin with the operator's setting is called: the refusal above is the
/// setting's, and the listener would have shown a connection.
#[tokio::test]
async fn a_literal_loopback_origin_is_called_when_the_operator_allows_it() {
    let s = state();
    let (port, seen) = watched_port();
    let rt = rt_open(&s, "ext", &quick(&format!("https://127.0.0.1:{port}"))).unwrap();
    let r = go(&s, &rt, "GET", "/x", "", false).await;
    // The stand-in does not speak TLS, so the call fails after the connect: sent, and a failure.
    assert_eq!(r.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(code(&r), "upstream");
    assert!(text(r).await.contains("upstream_unreachable"));
    assert!(seen.load(Ordering::SeqCst) >= 1, "the call was made");
    assert_eq!(forwarded(&s), 1);
}

/// What cannot be known before a name lookup: a name that resolves to a loopback address is
/// refused by the client when it sends, before any connection. It is counted as a forwarded call
/// and as a failure of the breaker, and answered 502 `upstream_unreachable` by the upstream path
/// (Decision 18 names this exception).
#[tokio::test]
async fn a_name_that_resolves_to_loopback_is_refused_at_send_and_counted_as_a_failure() {
    let s = state();
    let (port, seen) = watched_port();
    let rt = Rt::new(
        "ext",
        &quick(&format!("https://localhost:{port}")),
        &gates(&s, false),
    )
    .unwrap();
    let r = go(&s, &rt, "GET", "/x", "", false).await;
    assert_eq!(r.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(code(&r), "upstream");
    let body = text(r).await;
    assert!(body.contains("upstream_unreachable"), "{body}");
    assert!(
        !body.contains("localhost") && !body.contains("127.0.0.1"),
        "{body}"
    );
    assert_eq!(seen.load(Ordering::SeqCst), 0, "no connection was made");
    assert_eq!(forwarded(&s), 1, "counted as a forwarded call");
    let v = rt.view();
    assert_eq!(
        (v.calls, v.failures),
        (1, 1),
        "and as a failure of the breaker"
    );
}

/// A host the operator adds to the list is let through on the next call: the client's own copy of
/// the list is read at every send, not kept for a few seconds.
#[tokio::test]
async fn a_host_the_operator_adds_is_let_through_on_the_next_call() {
    let up = upstream();
    let s = state();
    set_policy(&s, serde_json::json!({"host_allowlist": "up.example.com"}));
    let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
    let r = go(&s, &rt, "GET", "/a", "", false).await;
    refused_by_the_gates(r, StatusCode::BAD_GATEWAY, "upstream_not_allowed").await;
    set_policy(
        &s,
        serde_json::json!({"host_allowlist": "up.example.com, 127.0.0.1"}),
    );
    let r = go(&s, &rt, "GET", "/a", "", false).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(code(&r), "upstream");
    assert_eq!(up.hits.load(Ordering::SeqCst), 1);
}

/// The client's copy of the list cannot be read when it sends (`send` is called past the early
/// check): a 503 of the instance, as the early check gives, never a failure of the upstream
/// service. Nothing is sent, nothing is counted, and the breaker does not see it.
#[tokio::test]
async fn a_list_the_client_cannot_read_at_send_is_a_503_and_not_a_failure() {
    let up = upstream();
    let s = state();
    let flaky = obop_storage::testing::Flaky::new(s.shared.backend.clone());
    flaky.refuse_model(
        obop_connectors::model::EGRESS_POLICY,
        obop_storage::testing::Mode::Reads,
    );
    let g = Gates {
        policy: flaky.clone(),
        allow_loopback: true,
        outbound: Default::default(),
    };
    let rt = Rt::new("ext", &quick(&up.origin), &g).unwrap();
    let rt2 = rt.clone();
    let s2 = s.clone();
    let r =
        tokio::task::spawn_blocking(move || rt2.send(&s2, "r1", "GET", "/kpi", Vec::new(), None))
            .await
            .unwrap();
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(code(&r), "local");
    assert_eq!(up.hits.load(Ordering::SeqCst), 0);
    assert_eq!(forwarded(&s), 0);
    let v = rt.view();
    assert_eq!((v.state, v.calls, v.failures), ("closed", 0, 0));
}

/// The key, the body and the address of the upstream service are in no line of the log, through a
/// success, a timeout, the answers that open the breaker and the refusals after it.
#[test]
fn keys_and_bodies_are_never_logged() {
    let rt_ = tokio::runtime::Runtime::new().unwrap();
    let (_, lines) = crate::log_capture::captured_everywhere(|| {
        rt_.block_on(async {
            let up = upstream();
            let s = state();
            let rt = rt_open(&s, "ext", &quick(&up.origin)).unwrap();
            let secret_path = "/SECRETPATH?token=SECRETQUERY";
            let r = go(&s, &rt, "POST", secret_path, r#"{"p":"SECRETBODY"}"#, true).await;
            assert_eq!(r.status(), StatusCode::OK);
            up.delay_ms.store(900, Ordering::SeqCst);
            let r = go(&s, &rt, "POST", secret_path, r#"{"p":"SECRETBODY"}"#, true).await;
            assert_eq!(r.status(), StatusCode::GATEWAY_TIMEOUT);
            // One success and one failure are half of two calls: the breaker opens, and this is
            // refused.
            let r = go(&s, &rt, "POST", secret_path, r#"{"p":"SECRETBODY"}"#, true).await;
            assert_eq!(code(&r), "breaker");
            // The origin, with its port, is what an error of the client could carry.
            let port = up.origin.rsplit(':').next().unwrap().to_string();
            (port, rt.view().state)
        })
    });
    // The capture is global while this runs, so lines of other tests may be in it; none may hold
    // what these calls carried.
    let all = lines.join("\n");
    assert!(
        all.contains("the breaker of its upstream service is now open"),
        "the capture sees this server's lines: {all}"
    );
    for secret in [
        "SECRETKEY",
        "SECRETBODY",
        "SECRETPATH",
        "SECRETQUERY",
        "127.0.0.1:",
    ] {
        assert!(!all.contains(secret), "{secret} reached the log: {all}");
    }
}

/// The text of `passthrough.rs` before its tests: what runs on a request. The pass-through writes
/// one kind of line, about the breaker's state and the tree's prefix, and prints nothing else.
#[test]
fn the_pass_through_writes_one_kind_of_line_and_never_formats_a_request() {
    let src = include_str!("passthrough.rs");
    let code = &src[..src.find("#[cfg(test)]").unwrap()];
    for banned in ["eprintln!", "println!", "dbg!", "print!(", "tracing::"] {
        assert!(!code.contains(banned), "{banned} in the pass-through");
    }
    assert_eq!(
        code.matches("log_line(").count(),
        1,
        "one place writes a line"
    );
    assert!(code.contains("\"route tree {}: the breaker of its upstream service is now {}\","));
    // No error of the client is formatted into text: `{e}`, `{err}` and `{:?}` of one are what
    // could carry an address.
    for fmt in [
        "{e}",
        "{e:?}",
        "{err}",
        "{err:?}",
        "{:?}\", e",
        "{:?}\", err",
    ] {
        assert!(!code.contains(fmt), "{fmt} formats an error");
    }
}
