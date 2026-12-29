//! Health and metrics of an instance (D67): `GET /healthz` (the process answers), `GET /readyz`
//! (the database answers and its schema is one this build can serve) and `GET /metrics`
//! (Prometheus text). None of them touches the command layer, a record or a person.
//!
//! `/healthz` and `/readyz` are open and say nothing but a status and a fixed, short reason.
//! `/metrics` is closed unless the operator opened it: with a bearer token (`OBOP_METRICS_TOKEN`),
//! or, with no token, only on a loopback bind and only for a direct loopback caller that sent no
//! proxy header. Every route is registered before the static and public-site fallbacks, so none
//! of them can be shadowed.

use super::HttpState;
use super::plane_counts::{self, PlaneGauges};
use axum::{
    body::Body,
    extract::{ConnectInfo, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use obop_commands::errors::{self, Applied};
use obop_storage::fault::Fault;
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use std::time::{Duration, Instant};

/// Upper bounds of the request-duration histogram, in seconds.
const BUCKETS: [f64; 11] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];
/// `/readyz` asks the database at most this often, however often it is asked.
const READY_TTL: Duration = Duration::from_secs(2);
/// A database that does not answer within this long is not ready.
const READY_TIMEOUT: Duration = Duration::from_secs(3);
/// The session count and queue depth read many rows; scrapes share one reading this long.
const GAUGE_TTL: Duration = Duration::from_secs(15);
/// How long the last reading of a control plane's records is served while they cannot be read. A
/// full connection pool passes, and an alert that waits for a number to stay high begins to wait
/// again when the number is gone for one scrape.
const GAUGE_KEPT: Duration = Duration::from_secs(300);
/// A metrics token shorter than this is refused at start-up.
pub const MIN_TOKEN_LEN: usize = 16;

/// Who may read `/metrics`.
#[derive(Clone)]
pub enum MetricsAccess {
    /// Not served: the route answers 404 as if it did not exist.
    Disabled,
    /// Served to a direct loopback caller without proxy headers (the server is bound to loopback).
    Loopback,
    /// Served to whoever presents this bearer token (kept as a hash).
    Token([u8; 32]),
}

impl MetricsAccess {
    pub fn token(token: &str) -> Self {
        MetricsAccess::Token(Sha256::digest(token.as_bytes()).into())
    }

    /// From `OBOP_METRICS_TOKEN` (if set, at least 16 characters) and whether the server listens
    /// on a loopback address. A token always wins; without one only a loopback bind opens it.
    pub fn from_env(bound_to_loopback: bool) -> Result<Self, String> {
        Self::resolve(
            std::env::var("OBOP_METRICS_TOKEN").ok().as_deref(),
            bound_to_loopback,
        )
    }

    pub fn resolve(token: Option<&str>, bound_to_loopback: bool) -> Result<Self, String> {
        match token.map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) if t.chars().count() < MIN_TOKEN_LEN => Err(format!(
                "OBOP_METRICS_TOKEN must be at least {MIN_TOKEN_LEN} characters (for example `openssl rand -hex 24`)"
            )),
            Some(t) => Ok(Self::token(t)),
            None if bound_to_loopback => Ok(MetricsAccess::Loopback),
            None => Ok(MetricsAccess::Disabled),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ready {
    Yes,
    No(&'static str),
}

#[derive(Clone, Copy, Default)]
struct Gauges {
    sessions: Option<u64>,
    queue: Option<(u64, u64, u64)>,
    backups: Option<BackupGauges>,
    wal: Option<WalGauges>,
    /// Milliseconds the change feed is held back (U43), when the store keeps a feed that can be.
    history_lag_ms: Option<i64>,
}

/// What the catalogue says about backups and drills (D73), read with the other gauges.
#[derive(Clone, Copy, Default)]
struct BackupGauges {
    age: Option<u64>,
    bytes: Option<u64>,
    duration: Option<u64>,
    copy_age: Option<u64>,
    drill_age: Option<u64>,
    last_run_failed: bool,
}

/// The WAL archiver as `pg_stat_archiver` reports it.
#[derive(Clone, Copy, Default)]
struct WalGauges {
    lag: Option<u64>,
    failed: u64,
}

pub(crate) struct Ops {
    started: Instant,
    /// 1xx, 2xx, 3xx, 4xx, 5xx and anything else.
    classes: [AtomicU64; 6],
    buckets: [AtomicU64; BUCKETS.len()],
    count: AtomicU64,
    sum_micros: AtomicU64,
    ready: Mutex<Option<(Instant, Ready)>>,
    gauges: Mutex<Option<(Instant, Gauges)>>,
    access: Mutex<MetricsAccess>,
    /// The PostgreSQL server, when the database is one (the WAL archive series).
    server: std::sync::OnceLock<Arc<dyn obop_ops::pgadmin::ServerInfo>>,
}

impl Ops {
    pub fn new() -> Self {
        Ops {
            started: Instant::now(),
            classes: Default::default(),
            buckets: Default::default(),
            count: AtomicU64::new(0),
            sum_micros: AtomicU64::new(0),
            ready: Mutex::new(None),
            gauges: Mutex::new(None),
            access: Mutex::new(MetricsAccess::Disabled),
            server: std::sync::OnceLock::new(),
        }
    }

    pub fn set_server_info(&self, info: Arc<dyn obop_ops::pgadmin::ServerInfo>) {
        let _ = self.server.set(info);
    }

    pub fn set_access(&self, a: MetricsAccess) {
        *self.access.lock().unwrap_or_else(|e| e.into_inner()) = a;
    }

    fn observe(&self, status: u16, took: Duration) {
        let class = match status {
            100..=199 => 0,
            200..=299 => 1,
            300..=399 => 2,
            400..=499 => 3,
            500..=599 => 4,
            _ => 5,
        };
        self.classes[class].fetch_add(1, Relaxed);
        let secs = took.as_secs_f64();
        if let Some(i) = BUCKETS.iter().position(|b| secs <= *b) {
            self.buckets[i].fetch_add(1, Relaxed);
        }
        self.count.fetch_add(1, Relaxed);
        self.sum_micros.fetch_add(took.as_micros() as u64, Relaxed);
    }
}

/// Counts every response by status class and times it up to the moment the headers are ready
/// (a streamed body is not included). Paths are not labels, so the series cannot multiply.
pub(crate) async fn track(State(s): State<Arc<HttpState>>, req: Request, next: Next) -> Response {
    let t = Instant::now();
    let resp = next.run(req).await;
    s.ops.observe(resp.status().as_u16(), t.elapsed());
    resp
}

/// How often a storage fault decided the answer of a request, by fault and by what was done:
/// `[fault][0]` the answer was replaced by a 503 that says nothing was changed (or, after
/// `storage_unavailable`, that a change in flight may or may not have been applied), `[fault][1]`
/// the request had already committed a change and kept its own answer, `[fault][2]` the answer
/// was replaced by a 503 that says part of the request was applied. Process-wide: the instance,
/// community and control-plane routers all report here.
static FAULT_ANSWERS: [[AtomicU64; 3]; 3] =
    [const { [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)] }; 3];

fn fault_index(f: Fault) -> usize {
    match f {
        Fault::Busy => 0,
        Fault::Unavailable => 1,
        Fault::Timeout => 2,
    }
}

/// Response headers a route set that the replacement must keep: the CORS answer of the OAuth and
/// MCP endpoints (the OAuth token endpoint exposes `Retry-After` to browsers on purpose) and the
/// security headers.
fn keep_header(name: &header::HeaderName) -> bool {
    let n = name.as_str();
    n.starts_with("access-control-")
        || n.starts_with("cross-origin-")
        || matches!(
            n,
            "vary"
                | "x-content-type-options"
                | "x-frame-options"
                | "referrer-policy"
                | "content-security-policy"
                | "strict-transport-security"
                | "permissions-policy"
        )
}

/// The 503 that replaces the answer of a request that hit a storage fault: in the shape the route
/// speaks (an OAuth error for the token endpoints, a JSON-RPC error for `/mcp`, a small page where
/// a page was coming, the REST error elsewhere). What the 503 says (the code word, the hint, the
/// seconds to wait, `applied`) is `obop_commands::errors::storage_fault`, the same for every
/// surface; this only gives it the shape of the route and keeps the route's own headers.
pub(crate) fn replacement(
    fault: Fault,
    applied: Applied,
    path: &str,
    original: &Response,
) -> Response {
    let c = errors::storage_fault(fault, applied, None);
    let hint = c.hint.unwrap_or_default();
    let word = applied.word();
    let is_html = original
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/html"));
    let mut r = if path == "/mcp" || path.starts_with("/mcp/") {
        let body = serde_json::json!({"jsonrpc": "2.0", "id": null, "error": {
            "code": -32000, "message": c.code, "data": c.rpc_data()}});
        (StatusCode::SERVICE_UNAVAILABLE, axum::Json(body)).into_response()
    } else if matches!(path, "/oauth/token" | "/oauth/register" | "/oauth/revoke") {
        let body = serde_json::json!({"error": "temporarily_unavailable",
            "error_description": hint, "applied": word});
        (StatusCode::SERVICE_UNAVAILABLE, axum::Json(body)).into_response()
    } else if is_html {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            Body::from(
                "<!doctype html><meta charset=\"utf-8\"><title>Try again in a moment</title><p>The service is busy right now. Try again in a moment, and check before you repeat something you already sent.</p>",
            ),
        )
            .into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, axum::Json(c.body.clone())).into_response()
    };
    for (name, value) in original.headers() {
        if keep_header(name) {
            r.headers_mut().append(name.clone(), value.clone());
        }
    }
    super::classified_headers(&c, &mut r);
    // An answer of a route tree with an error shape of its own keeps that shape (D102, Q217).
    no_store(crate::routes::shape_fault(r, original, c.code))
}

/// What a request that hit a storage fault is answered (D74). The rule, which the documentation
/// states in the same words:
///
/// - **No change committed yet**: 503 with `Retry-After` and `"applied":"none"` (`"unknown"` after
///   `storage_unavailable`: a change in flight when the connection broke may or may not have been
///   applied). The handlers above the store turn a refused read into "not signed in", "not
///   found" or "zero", and the guard (`obop_storage::guarded`) has refused every change after the
///   first refusal, so nothing was changed and a client may retry.
/// - **A change committed and a step the request needed was refused** (the code said so with
///   `fault::mark_partial`, after trying again), or the request committed and ends in an error
///   answer while a fault was noted: 503 with `"applied":"partial"`. Never a 200, never a 4xx.
/// - **A change committed and only an optional follow-up was refused** (the read-back of what was
///   written): the request keeps its own answer; the fault is counted (`answer="kept"`) and logged.
///
/// The health and metrics routes decide for themselves.
pub(crate) async fn storage_faults(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    if matches!(path.as_str(), "/healthz" | "/readyz" | "/metrics") {
        return next.run(req).await;
    }
    let (resp, outcome) = super::FAULT
        .scope(std::cell::Cell::new(Default::default()), async {
            let resp = next.run(req).await;
            (resp, super::FAULT.with(std::cell::Cell::get))
        })
        .await;
    let Some(fault) = outcome.fault else {
        return resp;
    };
    // An error answer after a commit (a 4xx or 5xx) says the request failed after it changed
    // something. A redirect or any other 2xx or 3xx is an answer that worked: a lost optional step
    // does not turn a purchase or a consent into a failure. A refusal of obop's that a route tree's
    // error shape answers with a 2xx or a 3xx is still a refusal (`routes::is_refusal`). The rule
    // is `errors::applied`.
    let applied = errors::applied(fault, &outcome, super::routes::is_refusal(&resp));
    let Some(applied) = applied else {
        let n = FAULT_ANSWERS[fault_index(fault)][1].fetch_add(1, Relaxed);
        if n.is_multiple_of(100) {
            eprintln!(
                "{} after a committed change: the request keeps its own answer ({} so far)",
                fault.code(),
                n + 1
            );
        }
        return resp;
    };
    // The two addresses of the Microsoft sign-in, and the three of "Continue with Google" on the
    // control plane, are reached by a navigation of the browser and answer every failure with a
    // redirect that names it (`#oidc_error=busy`, `#google_error=unavailable`, or the return page
    // of an app's flow): that redirect is kept, so the person lands on the sign-in page and not on
    // a JSON body (N19). Their success needs a write that worked, so a fault without a commit
    // always comes with a failure redirect here, or with a start whose counter was not read.
    if is_sign_in_navigation(&path) && resp.status().is_redirection() {
        FAULT_ANSWERS[fault_index(fault)][1].fetch_add(1, Relaxed);
        return no_store(resp);
    }
    let column = if applied == Applied::Partial { 2 } else { 0 };
    FAULT_ANSWERS[fault_index(fault)][column].fetch_add(1, Relaxed);
    replacement(fault, applied, &path, &resp)
}

/// The addresses of the Microsoft sign-in (D91) and of the control plane's Google sign-in that a
/// browser navigates to.
fn is_sign_in_navigation(path: &str) -> bool {
    matches!(
        path,
        "/api/auth/oidc/start"
            | "/api/auth/oidc/callback"
            | "/api/auth/oidc/hosted"
            | "/api/platform/microsoft/start"
            | "/api/platform/microsoft/confirm"
            | "/api/platform/microsoft/callback"
            | "/api/platform/google/start"
            | "/api/platform/google/confirm"
            | "/api/platform/google/callback"
    )
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn json(status: StatusCode, body: &'static str) -> Response {
    no_store(
        (
            status,
            [(header::CONTENT_TYPE, "application/json")],
            Body::from(body),
        )
            .into_response(),
    )
}

/// `GET /healthz`: the process is running and serving requests. No database, no state.
pub(crate) async fn healthz() -> Response {
    json(StatusCode::OK, "{\"status\":\"ok\"}")
}

/// What the pieces say, as one verdict with a fixed reason that names no host, version or path.
fn classify(ping_ok: bool, status: Result<obop_migrate::Status, String>) -> Ready {
    if !ping_ok {
        return Ready::No("database unreachable");
    }
    match status {
        // Every connection busy is a load signal, not an outage: the pool is full of work.
        Err(m) if Fault::of_message(&m) == Some(Fault::Busy) => Ready::Yes,
        Err(_) => Ready::No("database unreachable"),
        Ok(st) if st.ahead => Ready::No("database is newer than this server"),
        // A database with no records at all is at the latest version by construction.
        Ok(st) if st.pending.is_empty() || (st.stored.is_none() && st.empty) => Ready::Yes,
        Ok(_) => Ready::No("database needs migration"),
    }
}

/// A ping that fails only because the pool is saturated still shows that the database is there.
fn reachable<T>(ping: &Result<T, String>) -> bool {
    match ping {
        Ok(_) => true,
        Err(m) => Fault::of_message(m) == Some(Fault::Busy),
    }
}

fn check_ready(s: &HttpState) -> Ready {
    let backend = &s.shared.backend;
    let ping = backend.counter_get("health.ping");
    // A full pool refuses the ping after the acquire timeout. Ask nothing more of it (a second
    // refusal would make the probe take twice as long as it is allowed to): the database is there
    // and busy, which is no reason to take the process out of rotation.
    if matches!(&ping, Err(m) if Fault::of_message(m) == Some(Fault::Busy)) {
        return Ready::Yes;
    }
    let ping_ok = ping.is_ok();
    if !ping_ok {
        return Ready::No("database unreachable");
    }
    let status = obop_migrate::Migrator::new(backend.clone(), s.shared.ring.clone()).status();
    classify(ping_ok, status)
}

/// Is the main connection pool of this process full or has callers waiting? Then a probe that did
/// not finish in time was queued behind work, not stuck on a dead database.
fn pool_is_saturated() -> bool {
    obop_storage::pool::stats()
        .iter()
        .any(|p| p.name == "main" && (p.waiting > 0 || p.in_use >= p.max_size))
}

/// `GET /readyz`: 200 when the database answers and its schema is compatible, else 503 with a
/// short reason. The answer is shared for two seconds, so asking often costs the database nothing.
pub(crate) async fn readyz(State(s): State<Arc<HttpState>>) -> Response {
    let cached = {
        let g = s.ops.ready.lock().unwrap_or_else(|e| e.into_inner());
        g.filter(|(at, _)| at.elapsed() < READY_TTL).map(|(_, r)| r)
    };
    let ready = match cached {
        Some(r) => r,
        None => {
            let s2 = s.clone();
            let r = match tokio::time::timeout(
                READY_TIMEOUT,
                super::blocking(move || check_ready(&s2)),
            )
            .await
            {
                Ok(r) => r,
                Err(_) if pool_is_saturated() => Ready::Yes,
                Err(_) => Ready::No("database did not answer in time"),
            };
            *s.ops.ready.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), r));
            r
        }
    };
    match ready {
        Ready::Yes => json(StatusCode::OK, "{\"status\":\"ready\"}"),
        Ready::No(reason) => {
            let body = format!("{{\"status\":\"unavailable\",\"reason\":\"{reason}\"}}");
            no_store(
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    [(header::CONTENT_TYPE, "application/json")],
                    body,
                )
                    .into_response(),
            )
        }
    }
}

fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A request that crossed a proxy says so; a loopback-only metrics page must not answer it.
fn has_proxy_header(h: &axum::http::HeaderMap) -> bool {
    [
        "x-forwarded-for",
        "x-forwarded-host",
        "x-forwarded-proto",
        "x-real-ip",
        "forwarded",
        "via",
    ]
    .iter()
    .any(|n| h.contains_key(*n))
}

enum Verdict {
    Allowed,
    Hidden,
    Unauthorized,
}

fn authorize(access: &MetricsAccess, req: &Request) -> Verdict {
    match access {
        MetricsAccess::Disabled => Verdict::Hidden,
        MetricsAccess::Loopback => {
            let peer_is_loopback = req
                .extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .is_some_and(|c| c.0.ip().is_loopback());
            if peer_is_loopback && !has_proxy_header(req.headers()) {
                Verdict::Allowed
            } else {
                Verdict::Hidden
            }
        }
        MetricsAccess::Token(want) => {
            let presented = req
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| {
                    v.get(..7)
                        .filter(|p| p.eq_ignore_ascii_case("bearer "))
                        .map(|_| &v[7..])
                })
                .map(|t| -> [u8; 32] { Sha256::digest(t.trim().as_bytes()).into() });
            match presented {
                Some(h) if ct_eq(&h, want) => Verdict::Allowed,
                _ => Verdict::Unauthorized,
            }
        }
    }
}

fn gauges(s: &HttpState) -> Gauges {
    {
        let g = s.ops.gauges.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, v)) = *g
            && at.elapsed() < GAUGE_TTL
        {
            return v;
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let v = Gauges {
        sessions: s.auth.active_session_count(),
        queue: s.connectors.get().map(|rt| {
            let st = rt.queue.stats(now);
            let n = |k: &str| st[k].as_u64().unwrap_or(0);
            (n("waiting"), n("leased"), n("dead"))
        }),
        wal: s
            .ops
            .server
            .get()
            .and_then(|srv| srv.archiver().ok())
            .map(|a| WalGauges {
                lag: a.last_archived_age,
                failed: a.failed_count,
            }),
        history_lag_ms: s.shared.backend.history_lag_ms().ok().flatten(),
        backups: obop_ops::schedule::stats(&*s.shared.backend, now)
            .ok()
            .map(|st| BackupGauges {
                age: st.backup_age_seconds,
                bytes: st.backup_bytes,
                duration: st.backup_duration_seconds,
                copy_age: st.copy_age_seconds,
                drill_age: st.drill_age_seconds,
                last_run_failed: st.last_failure.is_some(),
            }),
    };
    *s.ops.gauges.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), v));
    v
}

/// Milliseconds as seconds with three decimals, never negative.
fn history_lag_seconds(ms: i64) -> String {
    let ms = ms.max(0);
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

type PoolReading = fn(&obop_storage::pool::PoolStats) -> f64;

/// Pool series that are one number per pool: name, kind, help, reading.
const POOL_SERIES: [(&str, &str, &str, PoolReading); 9] = [
    (
        "obop_db_pool_max_connections",
        "gauge",
        "Connections the pool may hold.",
        |p| p.max_size as f64,
    ),
    (
        "obop_db_pool_in_use",
        "gauge",
        "Connections checked out right now.",
        |p| p.in_use as f64,
    ),
    (
        "obop_db_pool_idle",
        "gauge",
        "Connections open and free.",
        |p| p.idle as f64,
    ),
    (
        "obop_db_pool_waiting",
        "gauge",
        "Callers waiting for a connection right now.",
        |p| p.waiting as f64,
    ),
    (
        "obop_db_pool_acquire_timeouts_total",
        "counter",
        "Callers that waited the whole acquire timeout and were refused (storage_busy).",
        |p| p.timeouts as f64,
    ),
    (
        "obop_db_pool_acquire_rejected_total",
        "counter",
        "Callers refused at once because too many already waited (storage_busy).",
        |p| p.rejected as f64,
    ),
    (
        "obop_db_pool_connect_failures_total",
        "counter",
        "Connection attempts that failed.",
        |p| p.connect_failures as f64,
    ),
    (
        "obop_db_pool_connections_opened_total",
        "counter",
        "Connections opened.",
        |p| p.connections_opened as f64,
    ),
    (
        "obop_db_pool_connections_closed_total",
        "counter",
        "Connections closed (too old, idle too long, dead or failed).",
        |p| p.connections_closed as f64,
    ),
];

/// The connection pools of this process (D74): how full they are, how long callers waited, how
/// often they were refused. Read from the pools' own counters; no connection is needed, so a
/// saturated pool can still be looked at.
fn render_pools(t: &mut String) {
    use std::fmt::Write;
    let pools = obop_storage::pool::stats();
    for (name, kind, help, read) in POOL_SERIES {
        if pools.is_empty() {
            break;
        }
        let _ = writeln!(t, "# HELP {name} {help}");
        let _ = writeln!(t, "# TYPE {name} {kind}");
        for p in &pools {
            let _ = writeln!(t, "{name}{{pool=\"{}\"}} {}", p.name, read(p));
        }
    }
    if !pools.is_empty() {
        let _ = writeln!(
            t,
            "# HELP obop_db_pool_acquire_seconds Time to get a connection, refusals included."
        );
        let _ = writeln!(t, "# TYPE obop_db_pool_acquire_seconds histogram");
        for p in &pools {
            let mut cumulative = 0;
            for (i, b) in obop_storage::pool::ACQUIRE_BUCKETS.iter().enumerate() {
                cumulative += p.acquire_buckets[i];
                let _ = writeln!(
                    t,
                    "obop_db_pool_acquire_seconds_bucket{{pool=\"{}\",le=\"{b}\"}} {cumulative}",
                    p.name
                );
            }
            let _ = writeln!(
                t,
                "obop_db_pool_acquire_seconds_bucket{{pool=\"{}\",le=\"+Inf\"}} {}",
                p.name, p.acquire_count
            );
            let _ = writeln!(
                t,
                "obop_db_pool_acquire_seconds_sum{{pool=\"{}\"}} {:.6}",
                p.name, p.acquire_sum_secs
            );
            let _ = writeln!(
                t,
                "obop_db_pool_acquire_seconds_count{{pool=\"{}\"}} {}",
                p.name, p.acquire_count
            );
        }
    }
    let _ = writeln!(
        t,
        "# HELP obop_db_statement_timeouts_total Statements cancelled by their time limit."
    );
    let _ = writeln!(t, "# TYPE obop_db_statement_timeouts_total counter");
    let _ = writeln!(
        t,
        "obop_db_statement_timeouts_total {}",
        obop_storage::statement_timeouts()
    );
    let _ = writeln!(
        t,
        "# HELP obop_storage_faults_total Requests that hit a storage fault, by fault and by answer: 503 (answered 503 with applied none, or unknown after storage_unavailable: nothing was changed, or a change in flight may or may not have been applied), partial (answered 503 with applied partial: a change was committed and a step the request needed was refused, so somebody should read the records it touched) or kept (a change was committed and only an optional step was lost, so the request kept its own answer)."
    );
    let _ = writeln!(t, "# TYPE obop_storage_faults_total counter");
    for (i, name) in ["busy", "unavailable", "timeout"].iter().enumerate() {
        for (j, answer) in [(0, "503"), (1, "kept"), (2, "partial")] {
            let _ = writeln!(
                t,
                "obop_storage_faults_total{{fault=\"{name}\",answer=\"{answer}\"}} {}",
                FAULT_ANSWERS[i][j].load(Relaxed)
            );
        }
    }
    render_query_pushdown(t);
}

/// The counters of the query pushdown (D76) since the process started.
fn render_query_pushdown(t: &mut String) {
    use std::fmt::Write;
    let m = obop_commands::pushdown::metrics();
    let _ = writeln!(
        t,
        "# HELP obop_query_strategy_total list and search calls by how they were answered while OBOP_QUERY_PUSHDOWN was on or shadow: push (in the database), finish (the database filtered, memory finished) or oracle (in memory)."
    );
    let _ = writeln!(t, "# TYPE obop_query_strategy_total counter");
    for (name, n) in [("push", m.push), ("finish", m.finish), ("oracle", m.oracle)] {
        let _ = writeln!(t, "obop_query_strategy_total{{strategy=\"{name}\"}} {n}");
    }
    let _ = writeln!(
        t,
        "# HELP obop_query_fallback_total Calls that were answered in memory although the pushdown was on, by reason; gate_refused (the compiled row rule let through a record the gate refuses) and collation_missing (the collation of OBOP_QUERY_COLLATION is missing or not deterministic, so text followed obop's own rules) should stay 0."
    );
    let _ = writeln!(t, "# TYPE obop_query_fallback_total counter");
    for (name, n) in [
        ("rule_not_compiled", m.rule_not_compiled),
        ("not_answered", m.not_answered),
        ("gate_refused", m.gate_refused),
        ("data_exception", m.data_exceptions),
        ("collation_missing", m.collation_missing),
    ] {
        let _ = writeln!(t, "obop_query_fallback_total{{reason=\"{name}\"}} {n}");
    }
    let _ = writeln!(
        t,
        "# HELP obop_query_lookup_total Lookups by value that used to read a whole model (the public site, a receipt, the sequence backfill, the sweep of idempotency answers) while OBOP_QUERY_PUSHDOWN was on: push (one query in the database) or oracle (the whole-model read, because the store does not answer)."
    );
    let _ = writeln!(t, "# TYPE obop_query_lookup_total counter");
    for (name, n) in [("push", m.lookup_push), ("oracle", m.lookup_oracle)] {
        let _ = writeln!(t, "obop_query_lookup_total{{path=\"{name}\"}} {n}");
    }
    let _ = writeln!(
        t,
        "# HELP obop_query_shadow_total Shadow comparisons of the pushed answer with the in-memory one: same, different (logged by model and id, never by value) or failed."
    );
    let _ = writeln!(t, "# TYPE obop_query_shadow_total counter");
    for (name, n) in [
        ("same", m.shadow_same),
        ("different", m.shadow_different),
        ("failed", m.shadow_failed),
    ] {
        let _ = writeln!(t, "obop_query_shadow_total{{result=\"{name}\"}} {n}");
    }
}

fn render(s: &HttpState) -> String {
    let mut t = render_process(&s.ops);
    render_db_up(&mut t, || {
        s.shared.backend.counter_get("health.ping").map(drop)
    });
    render_pools(&mut t);
    render_rest(s, t)
}

/// The series every obop process has: build, uptime and the HTTP counters of `o`.
fn render_process(o: &Ops) -> String {
    use std::fmt::Write;
    let mut t = String::new();
    let _ = writeln!(
        t,
        "# HELP obop_build_info The version of this build (always 1)."
    );
    let _ = writeln!(t, "# TYPE obop_build_info gauge");
    let _ = writeln!(
        t,
        "obop_build_info{{core_version=\"{}\"}} 1",
        obop_types::CORE_VERSION
    );
    let _ = writeln!(
        t,
        "# HELP obop_process_uptime_seconds Seconds since the server started."
    );
    let _ = writeln!(t, "# TYPE obop_process_uptime_seconds gauge");
    let _ = writeln!(
        t,
        "obop_process_uptime_seconds {:.3}",
        o.started.elapsed().as_secs_f64()
    );
    let _ = writeln!(
        t,
        "# HELP obop_http_requests_total Responses sent, by status class."
    );
    let _ = writeln!(t, "# TYPE obop_http_requests_total counter");
    for (i, name) in ["1xx", "2xx", "3xx", "4xx", "5xx", "other"]
        .iter()
        .enumerate()
    {
        let _ = writeln!(
            t,
            "obop_http_requests_total{{class=\"{name}\"}} {}",
            o.classes[i].load(Relaxed)
        );
    }
    let _ = writeln!(
        t,
        "# HELP obop_http_request_duration_seconds Time to produce a response (headers), in seconds."
    );
    let _ = writeln!(t, "# TYPE obop_http_request_duration_seconds histogram");
    let mut cumulative = 0;
    for (i, b) in BUCKETS.iter().enumerate() {
        cumulative += o.buckets[i].load(Relaxed);
        let _ = writeln!(
            t,
            "obop_http_request_duration_seconds_bucket{{le=\"{b}\"}} {cumulative}"
        );
    }
    let count = o.count.load(Relaxed);
    let _ = writeln!(
        t,
        "obop_http_request_duration_seconds_bucket{{le=\"+Inf\"}} {count}"
    );
    let _ = writeln!(
        t,
        "obop_http_request_duration_seconds_sum {:.6}",
        o.sum_micros.load(Relaxed) as f64 / 1e6
    );
    let _ = writeln!(t, "obop_http_request_duration_seconds_count {count}");
    t
}

/// `obop_db_up` and `obop_db_ping_seconds` from one ping, timed here.
fn render_db_up(t: &mut String, ping: impl FnOnce() -> Result<(), String>) {
    use std::fmt::Write;
    let started = Instant::now();
    let up = reachable(&ping());
    let ping = started.elapsed().as_secs_f64();
    let _ = writeln!(t, "# HELP obop_db_up 1 when the database answered a ping.");
    let _ = writeln!(t, "# TYPE obop_db_up gauge");
    let _ = writeln!(t, "obop_db_up {}", u8::from(up));
    let _ = writeln!(
        t,
        "# HELP obop_db_ping_seconds How long the last database ping took."
    );
    let _ = writeln!(t, "# TYPE obop_db_ping_seconds gauge");
    let _ = writeln!(t, "obop_db_ping_seconds {ping:.6}");
}

fn render_rest(s: &HttpState, mut t: String) -> String {
    use std::fmt::Write;
    let g = gauges(s);
    if let Some(n) = g.sessions {
        let _ = writeln!(
            t,
            "# HELP obop_active_sessions Sign-in sessions that are valid now (read at most every 15 seconds)."
        );
        let _ = writeln!(t, "# TYPE obop_active_sessions gauge");
        let _ = writeln!(t, "obop_active_sessions {n}");
    }
    if let Some((waiting, leased, dead)) = g.queue {
        let _ = writeln!(
            t,
            "# HELP obop_job_queue_depth Connector deliveries by state (read at most every 15 seconds)."
        );
        let _ = writeln!(t, "# TYPE obop_job_queue_depth gauge");
        for (state, n) in [("waiting", waiting), ("leased", leased), ("dead", dead)] {
            let _ = writeln!(
                t,
                "obop_job_queue_depth{{queue=\"connectors\",state=\"{state}\"}} {n}"
            );
        }
    }
    if let Some(b) = g.backups {
        let mut gauge = |name: &str, help: &str, v: Option<u64>| {
            if let Some(v) = v {
                let _ = writeln!(t, "# HELP {name} {help}");
                let _ = writeln!(t, "# TYPE {name} gauge");
                let _ = writeln!(t, "{name} {v}");
            }
        };
        gauge(
            "obop_backup_age_seconds",
            "Seconds since the newest verified backup (absent when there is none: alert on absent() too).",
            b.age,
        );
        gauge(
            "obop_backup_size_bytes",
            "Size of the newest verified backup file.",
            b.bytes,
        );
        gauge(
            "obop_backup_duration_seconds",
            "How long the newest verified backup took to write and verify.",
            b.duration,
        );
        gauge(
            "obop_backup_copy_age_seconds",
            "Seconds since the newest backup that has a verified copy off this host.",
            b.copy_age,
        );
        gauge(
            "obop_restore_drill_age_seconds",
            "Seconds since the newest restore drill that passed (alert above 35 days).",
            b.drill_age,
        );
        gauge(
            "obop_backup_last_run_failed",
            "1 when the last scheduled backup run reported a failure (a backup or its copy).",
            Some(u64::from(b.last_run_failed)),
        );
    }
    if let Some(ms) = g.history_lag_ms {
        let _ = writeln!(
            t,
            "# HELP obop_history_feed_lag_seconds Seconds the change feed is held back by the oldest open transaction of the PostgreSQL server (alert above 60)."
        );
        let _ = writeln!(t, "# TYPE obop_history_feed_lag_seconds gauge");
        let _ = writeln!(
            t,
            "obop_history_feed_lag_seconds {}",
            history_lag_seconds(ms)
        );
    }
    if let Some(w) = g.wal {
        if let Some(lag) = w.lag {
            let _ = writeln!(
                t,
                "# HELP obop_wal_archive_lag_seconds Seconds since PostgreSQL last archived a WAL segment (an idle database archives rarely: alert above 300 together with a rise of the failure counter, or on a database that has activity)."
            );
            let _ = writeln!(t, "# TYPE obop_wal_archive_lag_seconds gauge");
            let _ = writeln!(t, "obop_wal_archive_lag_seconds {lag}");
        }
        let _ = writeln!(
            t,
            "# HELP obop_wal_archive_failed_total Failed WAL archive attempts since the statistics were last reset (pg_stat_archiver)."
        );
        let _ = writeln!(t, "# TYPE obop_wal_archive_failed_total counter");
        let _ = writeln!(t, "obop_wal_archive_failed_total {}", w.failed);
    }
    t
}

/// The metrics of the control plane (`obop platform serve`, I6): who may read them, the HTTP
/// counters of its router and the last reading of its records.
pub struct PlaneOps {
    ops: Ops,
    gauges: Mutex<Option<(Instant, PlaneGauges)>>,
}

impl PlaneOps {
    pub fn new(access: MetricsAccess) -> Arc<Self> {
        let ops = Ops::new();
        ops.set_access(access);
        Arc::new(PlaneOps {
            ops,
            gauges: Mutex::new(None),
        })
    }

    /// What the records say, read at most every [`GAUGE_TTL`] however often it is scraped. While
    /// they cannot be read the last reading stands for [`GAUGE_KEPT`]; then the series are absent.
    fn gauges(&self, read: impl FnOnce() -> Option<PlaneGauges>) -> Option<PlaneGauges> {
        let held = self
            .gauges
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let younger = |than: Duration| {
            held.as_ref()
                .filter(|(at, _)| at.elapsed() < than)
                .map(|(_, g)| g.clone())
        };
        if let Some(g) = younger(GAUGE_TTL) {
            return Some(g);
        }
        let Some(g) = read() else {
            return younger(GAUGE_KEPT);
        };
        *self.gauges.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), g.clone()));
        Some(g)
    }
}

/// Counts the control plane's responses, as [`track`] does for an instance.
pub(crate) async fn plane_track(
    State(p): State<Arc<PlaneOps>>,
    req: Request,
    next: Next,
) -> Response {
    let t = Instant::now();
    let resp = next.run(req).await;
    p.ops.observe(resp.status().as_u16(), t.elapsed());
    resp
}

/// `GET /metrics` of the control plane: build, uptime, the HTTP counters, whether its database
/// answers, the connection pools of the process and what the control plane counts about its own
/// work (D116, `plane_counts`). The same access rule as an instance (`OBOP_METRICS_TOKEN`, or a
/// direct loopback caller on a loopback bind).
pub(crate) async fn plane_metrics(
    State((p, api)): State<(Arc<PlaneOps>, Arc<dyn super::PlatformApi>)>,
    req: Request,
) -> Response {
    let access = p
        .ops
        .access
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    match authorize(&access, &req) {
        Verdict::Allowed => {
            let body = super::blocking(move || {
                let mut t = render_process(&p.ops);
                render_db_up(&mut t, || api.ready());
                render_pools(&mut t);
                t += &plane_counts::text(api.counts().as_ref(), p.gauges(|| api.gauges()).as_ref());
                t
            })
            .await;
            metrics_text(body)
        }
        other => refused(other),
    }
}

fn metrics_text(body: String) -> Response {
    no_store(
        (
            StatusCode::OK,
            [(
                header::CONTENT_TYPE,
                "text/plain; version=0.0.4; charset=utf-8",
            )],
            body,
        )
            .into_response(),
    )
}

fn refused(v: Verdict) -> Response {
    match v {
        Verdict::Unauthorized => no_store(
            (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Bearer realm=\"metrics\"")],
            )
                .into_response(),
        ),
        _ => no_store(StatusCode::NOT_FOUND.into_response()),
    }
}

/// `GET /metrics`: Prometheus text, for whoever the operator opened it to.
pub(crate) async fn metrics(State(s): State<Arc<HttpState>>, req: Request) -> Response {
    let access = s
        .ops
        .access
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    match authorize(&access, &req) {
        Verdict::Hidden => no_store(StatusCode::NOT_FOUND.into_response()),
        Verdict::Unauthorized => no_store(
            (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Bearer realm=\"metrics\"")],
            )
                .into_response(),
        ),
        Verdict::Allowed => {
            let body = super::blocking(move || render(&s)).await;
            no_store(
                (
                    StatusCode::OK,
                    [(
                        header::CONTENT_TYPE,
                        "text/plain; version=0.0.4; charset=utf-8",
                    )],
                    body,
                )
                    .into_response(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use obop_migrate::Status;

    // ---- the answer to a request that hit a storage fault (D74) ---------------------------

    use axum::Router;
    use axum::http::Request as HttpRequest;
    use axum::routing::{get, post};
    use obop_storage::testing::Flaky;
    use obop_storage::{Backend, Fields};
    use tower::ServiceExt;

    fn fields(n: i64) -> Fields {
        let mut f = Fields::new();
        f.insert("n".into(), n.into());
        f
    }

    /// A router of a few handlers over a store whose reads can be refused, behind the layer.
    fn app() -> (Arc<Flaky>, Arc<dyn Backend>, Router) {
        let (flaky, db) = Flaky::memory();
        db.insert("t", "a", &fields(1)).unwrap();
        // A handler that swallows a refused read and answers "not signed in", as the layers above
        // the store do with `.ok()`.
        let d = db.clone();
        let swallows = get(move || async move {
            let d = d.clone();
            crate::blocking(move || match d.get("t", "a") {
                Ok(Some(_)) => (StatusCode::OK, "found"),
                _ => (StatusCode::UNAUTHORIZED, "not signed in"),
            })
            .await
        });
        // A handler that writes first and then has its read-back refused (swallowed).
        let d = db.clone();
        let writes_then_reads = post(move || async move {
            let d = d.clone();
            crate::blocking(move || {
                d.insert("t", "new", &fields(2)).unwrap();
                let _ = d.get("t", "new");
                (StatusCode::CREATED, "created")
            })
            .await
        });
        // A handler that writes, loses an optional read-back and answers a redirect (a checkout,
        // a consent): the answer worked.
        let d = db.clone();
        let writes_then_redirects = post(move || async move {
            let d = d.clone();
            crate::blocking(move || {
                d.insert("t", "redirected", &fields(4)).unwrap();
                let _ = d.get("t", "redirected");
                (StatusCode::SEE_OTHER, [("location", "/done")], "")
            })
            .await
        });
        // A handler that writes and then answers an error (a step it needed failed).
        let d = db.clone();
        let writes_then_fails = post(move || async move {
            let d = d.clone();
            crate::blocking(move || {
                d.insert("t", "half", &fields(5)).unwrap();
                let _ = d.get("t", "half");
                (StatusCode::BAD_REQUEST, "a step failed")
            })
            .await
        });
        // A handler that swallows a refused read and goes on to write (a vault, a plan).
        let d = db.clone();
        let reads_then_writes = post(move || async move {
            let d = d.clone();
            crate::blocking(move || {
                let _ = d.get("t", "a");
                let w = d.insert("t", "late", &fields(3));
                (
                    StatusCode::OK,
                    if w.is_ok() { "written" } else { "refused" },
                )
            })
            .await
        });
        // The same on routes with their own shapes and headers.
        let d = db.clone();
        let shaped = get(move || async move {
            let d = d.clone();
            crate::blocking(move || {
                let _ = d.get("t", "a");
                (
                    StatusCode::BAD_REQUEST,
                    [
                        ("access-control-allow-origin", "https://app.example"),
                        ("x-content-type-options", "nosniff"),
                        ("content-type", "application/json"),
                    ],
                    "{}",
                )
            })
            .await
        });
        let page = get(|| async {
            crate::blocking(|| {
                obop_storage::fault::note(obop_storage::fault::Fault::Busy);
                (
                    StatusCode::OK,
                    [("content-type", "text/html; charset=utf-8")],
                    "<p>page</p>",
                )
            })
            .await
        });
        // A refused read answered with the redirect of a failed sign-in (`sso::back`).
        let busy_redirect = get(|| async {
            crate::blocking(|| {
                obop_storage::fault::note(obop_storage::fault::Fault::Busy);
                (
                    StatusCode::SEE_OTHER,
                    [("location", "/#oidc_error=busy")],
                    "",
                )
            })
            .await
        });
        let router = Router::new()
            .route("/api/read", swallows)
            .route("/api/create", writes_then_reads)
            .route("/api/redirect", writes_then_redirects)
            .route("/api/shaped_after_write", writes_then_fails)
            .route("/api/derived", reads_then_writes)
            .route("/mcp", shaped.clone())
            .route("/oauth/token", shaped.clone())
            .route("/api/shaped", shaped)
            .route("/page", page)
            .route("/api/auth/oidc/callback", busy_redirect.clone())
            .route("/api/auth/oidc/start", busy_redirect.clone())
            .route("/api/platform/google/callback", busy_redirect.clone())
            .route("/api/platform/google/start", busy_redirect.clone())
            .route("/api/platform/google/confirm", busy_redirect.clone())
            .route("/api/redirect_busy", busy_redirect)
            .layer(axum::middleware::from_fn(storage_faults));
        (flaky, db, router)
    }

    async fn call(
        r: &Router,
        method: &str,
        path: &str,
    ) -> (StatusCode, axum::http::HeaderMap, String) {
        let req = HttpRequest::builder()
            .method(method)
            .uri(path)
            .body(Body::empty())
            .unwrap();
        let resp = r.clone().oneshot(req).await.unwrap();
        let (status, headers) = (resp.status(), resp.headers().clone());
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, headers, String::from_utf8_lossy(&bytes).to_string())
    }

    #[tokio::test]
    async fn a_swallowed_refusal_before_any_change_is_answered_503_with_retry_after() {
        let (flaky, _db, r) = app();
        let (s, _, body) = call(&r, "GET", "/api/read").await;
        assert_eq!(
            (s, body.as_str()),
            (StatusCode::OK, "found"),
            "healthy: untouched"
        );
        flaky.refuse_next(1);
        let (s, h, body) = call(&r, "GET", "/api/read").await;
        // The handler said "not signed in"; the client is told the truth.
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(h["retry-after"], "1");
        assert_eq!(h["cache-control"], "no-store");
        let j: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(j["error"], "storage_busy");
        assert!(j["hint"].as_str().unwrap().contains("Nothing was changed"));
    }

    #[tokio::test]
    async fn a_request_that_committed_a_change_keeps_its_answer() {
        let (flaky, db, r) = app();
        flaky.refuse_reads_after_the_next_write();
        let before = FAULT_ANSWERS[0][1].load(Relaxed);
        let (s, _, body) = call(&r, "POST", "/api/create").await;
        assert_eq!((s, body.as_str()), (StatusCode::CREATED, "created"));
        assert!(
            FAULT_ANSWERS[0][1].load(Relaxed) > before,
            "the lost fault is counted"
        );
        flaky.allow_models();
        assert!(
            db.get("t", "new").unwrap().is_some(),
            "the change is there, once"
        );
    }

    #[tokio::test]
    async fn a_redirect_after_a_commit_is_an_answer_that_worked_and_a_partial_503_is_counted_apart()
    {
        let (flaky, db, r) = app();
        // A redirect after a commit whose optional read-back was refused keeps its answer: it is
        // not a failure, and not "do not repeat it blindly" (a purchase, a consent).
        flaky.refuse_reads_after_the_next_write();
        let before = FAULT_ANSWERS[0][1].load(Relaxed);
        let (s, h, _) = call(&r, "POST", "/api/redirect").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h["location"], "/done");
        assert!(h.get("x-obop-applied").is_none());
        assert!(
            FAULT_ANSWERS[0][1].load(Relaxed) > before,
            "counted as kept"
        );
        flaky.allow_models();
        assert!(db.get("t", "redirected").unwrap().is_some());
        // An error answer after a commit is a partial 503, and the metrics count it as such.
        let partial_before = FAULT_ANSWERS[0][2].load(Relaxed);
        flaky.refuse_reads_after_the_next_write();
        let (s, h, _) = call(&r, "POST", "/api/shaped_after_write").await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(h["x-obop-applied"], "partial");
        assert!(FAULT_ANSWERS[0][2].load(Relaxed) > partial_before);
        let mut text = String::new();
        render_pools(&mut text);
        assert!(
            text.contains("obop_storage_faults_total{fault=\"busy\",answer=\"partial\"}"),
            "{text}"
        );
        assert!(
            text.contains("applied partial"),
            "the help text says what partial is"
        );
    }

    #[tokio::test]
    async fn after_a_refused_read_the_request_writes_nothing_and_says_503() {
        let (flaky, db, r) = app();
        flaky.refuse_next(1);
        let (s, h, _) = call(&r, "POST", "/api/derived").await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "not the handler's 200");
        assert!(h.contains_key("retry-after"));
        assert!(
            db.get("t", "late").unwrap().is_none(),
            "nothing was written"
        );
    }

    #[tokio::test]
    async fn the_503_speaks_the_shape_of_its_route_and_keeps_its_headers() {
        let (flaky, _db, r) = app();
        flaky.refuse_next(1);
        let (s, h, body) = call(&r, "GET", "/mcp").await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
        let j: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(j["jsonrpc"], "2.0");
        assert_eq!(j["error"]["message"], "storage_busy");
        assert_eq!(
            h["access-control-allow-origin"], "https://app.example",
            "CORS kept"
        );
        assert_eq!(h["x-content-type-options"], "nosniff");

        flaky.refuse_next(1);
        let (s, h, body) = call(&r, "GET", "/oauth/token").await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
        let j: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            j["error"], "temporarily_unavailable",
            "an OAuth error, not a REST one"
        );
        assert_eq!(h["access-control-allow-origin"], "https://app.example");
        assert_eq!(h["retry-after"], "1");

        flaky.refuse_next(1);
        let (s, h, body) = call(&r, "GET", "/page").await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
        assert!(h["content-type"].to_str().unwrap().starts_with("text/html"));
        assert!(body.contains("Try again"), "a page, not raw JSON: {body}");

        // The Microsoft sign-in's callback is a navigation that answers its failure with a
        // redirect naming it: the redirect is kept (N19), and an ordinary route's is not.
        for path in [
            "/api/auth/oidc/callback",
            "/api/auth/oidc/start",
            "/api/platform/google/callback",
            "/api/platform/google/start",
            "/api/platform/google/confirm",
        ] {
            let (s, h, body) = call(&r, "GET", path).await;
            assert_eq!(s, StatusCode::SEE_OTHER, "{path}: {body}");
            assert_eq!(h["location"], "/#oidc_error=busy");
            assert_eq!(h["cache-control"], "no-store");
        }
        let (s, _, _) = call(&r, "GET", "/api/redirect_busy").await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);

        // The REST shape elsewhere, and the route's own headers are kept there too.
        flaky.refuse_next(1);
        let (s, h, body) = call(&r, "GET", "/api/shaped").await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.contains("\"code\":\"storage_busy\""));
        assert_eq!(h["access-control-allow-origin"], "https://app.example");
    }

    /// The three things a 503 can say about the request's own changes, said by the seam
    /// (`errors::storage_fault`) in the shape of each route: the REST body and headers, and the
    /// `data` of the JSON-RPC error of `/mcp`. A handler answers with the store's own words
    /// (`CallError::Handler("storage_busy: ...")`, as the engine does) after the pool noted the
    /// fault; the layer knows more than the text (a commit, a connection that broke in flight).
    #[tokio::test]
    async fn the_three_outcomes_are_said_alike_on_rest_and_json_rpc() {
        use obop_commands::CallError;
        use obop_storage::fault;

        let (_flaky, db) = Flaky::memory();
        fn refused(f: Fault) -> Response {
            crate::respond(Err(CallError::Handler(f.message("x"))))
        }
        // Nothing changed: a pool that was full.
        let none = || {
            fault::note(Fault::Busy);
            refused(Fault::Busy)
        };
        // A connection that broke with a change on it.
        let unknown = || {
            fault::note_in_flight();
            refused(Fault::Unavailable)
        };
        // A change committed, then a step the request needed was refused.
        let d = db.clone();
        let partial = move || {
            // Each call writes a record of its own (the route is called once per shape).
            static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = CALLS.fetch_add(1, Relaxed);
            d.insert("t", &format!("half{n}"), &fields(5)).unwrap();
            fault::note(Fault::Timeout);
            refused(Fault::Timeout)
        };
        let mut router = Router::new();
        for (name, f) in [
            (
                "none",
                Arc::new(none) as Arc<dyn Fn() -> Response + Send + Sync>,
            ),
            ("unknown", Arc::new(unknown)),
            ("partial", Arc::new(partial)),
        ] {
            for prefix in ["/api/", "/mcp/"] {
                let f = f.clone();
                router = router.route(
                    &format!("{prefix}{name}"),
                    get(move || {
                        let f = f.clone();
                        async move { crate::blocking(move || f()).await }
                    }),
                );
            }
        }
        let router = router.layer(axum::middleware::from_fn(storage_faults));

        for (name, fault, applied, wait) in [
            ("none", Fault::Busy, Applied::None, "1"),
            ("unknown", Fault::Unavailable, Applied::Unknown, "5"),
            ("partial", Fault::Timeout, Applied::Partial, "5"),
        ] {
            let c = errors::storage_fault(fault, applied, None);

            // REST: the body of the seam, the wait and the word in the headers.
            let (s, h, body) = call(&router, "GET", &format!("/api/{name}")).await;
            assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{name}: {body}");
            assert_eq!(h["retry-after"], wait, "{name}");
            assert_eq!(h["x-obop-applied"], applied.word(), "{name}");
            assert_eq!(h["cache-control"], "no-store", "{name}");
            let j: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(j, c.body, "{name}");
            assert_eq!(j["applied"], applied.word());
            assert_eq!(j["code"], fault.code());

            // JSON-RPC: the same words in `error.data`, the code word as the message.
            let (s, h, body) = call(&router, "GET", &format!("/mcp/{name}")).await;
            assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{name}: {body}");
            assert_eq!(h["retry-after"], wait, "{name}");
            assert_eq!(h["x-obop-applied"], applied.word(), "{name}");
            let j: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(j["jsonrpc"], "2.0");
            assert_eq!(j["error"]["code"], -32000);
            assert_eq!(j["error"]["message"], fault.code(), "{name}");
            assert_eq!(j["error"]["data"], c.rpc_data(), "{name}");
            assert_eq!(j["error"]["data"]["applied"], applied.word());
            assert_eq!(
                j["error"]["data"]["retry_after"]
                    .as_u64()
                    .map(|n| n.to_string()),
                Some(wait.to_string())
            );
        }

        // What the handler's own text said (the seam's answer when no layer is in front, for
        // `none` and `unknown`) is the answer the layer gives too: one function made both.
        for (f, applied) in [
            (Fault::Busy, Applied::None),
            (Fault::Unavailable, Applied::Unknown),
        ] {
            fault::clear();
            fault::note(f);
            let direct = crate::respond(Err(CallError::Handler(f.message("x"))));
            fault::clear();
            let bytes = axum::body::to_bytes(direct.into_body(), 1 << 20)
                .await
                .unwrap();
            let j: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(j, errors::storage_fault(f, applied, None).body);
        }
    }

    #[tokio::test]
    async fn the_health_routes_decide_for_themselves() {
        // `/healthz`, `/readyz` and `/metrics` are not given a scope: whatever their handlers hit,
        // the layer does not rewrite their answer.
        let (flaky, db, _) = app();
        let d = db.clone();
        let r = Router::new()
            .route(
                "/readyz",
                get(move || async move {
                    let d = d.clone();
                    crate::blocking(move || {
                        let _ = d.get("t", "a");
                        (StatusCode::OK, "ready")
                    })
                    .await
                }),
            )
            .layer(axum::middleware::from_fn(storage_faults));
        flaky.refuse_next(1);
        let (s, _, body) = call(&r, "GET", "/readyz").await;
        assert_eq!((s, body.as_str()), (StatusCode::OK, "ready"));
    }

    fn status(stored: Option<u32>, latest: u32, empty: bool) -> Status {
        let current = stored.unwrap_or(0);
        Status {
            stored,
            latest,
            empty,
            pending: (current + 1..=latest).map(|_| (0, "step")).collect(),
            ahead: current > latest,
        }
    }

    #[test]
    fn readiness_names_only_fixed_short_reasons() {
        assert_eq!(classify(true, Ok(status(Some(3), 3, false))), Ready::Yes);
        assert_eq!(classify(true, Ok(status(None, 3, true))), Ready::Yes);
        assert_eq!(
            classify(false, Ok(status(Some(3), 3, false))),
            Ready::No("database unreachable")
        );
        assert_eq!(
            classify(true, Err("connection refused to db.internal:5432".into())),
            Ready::No("database unreachable")
        );
        assert_eq!(
            classify(true, Ok(status(Some(9), 3, false))),
            Ready::No("database is newer than this server")
        );
        assert_eq!(
            classify(true, Ok(status(Some(1), 3, false))),
            Ready::No("database needs migration")
        );
        // Records without a version record are an old, unmigrated database, not a fresh one.
        assert_eq!(
            classify(true, Ok(status(None, 3, false))),
            Ready::No("database needs migration")
        );
    }

    #[test]
    fn a_saturated_pool_is_busy_not_down() {
        let busy = Fault::Busy.message("all database connections are in use, try again");
        // The database answered the pool's refusal: it is there, and ready.
        assert!(reachable::<u64>(&Err(busy.clone())));
        assert!(!reachable::<u64>(&Err("connection refused".into())));
        assert!(!reachable::<u64>(&Err(
            Fault::Unavailable.message("cannot reach")
        )));
        assert_eq!(classify(true, Err(busy)), Ready::Yes);
        assert_eq!(
            classify(true, Err(Fault::Unavailable.message("cannot reach"))),
            Ready::No("database unreachable")
        );
    }

    #[test]
    fn the_last_reading_of_the_records_stands_for_a_while_when_they_cannot_be_read() {
        let p = PlaneOps::new(MetricsAccess::Disabled);
        let reading = |n| PlaneGauges {
            key_changes_waiting: n,
            ..PlaneGauges::default()
        };
        let make_older = |secs: u64| {
            let mut held = p.gauges.lock().unwrap();
            let at = Instant::now().checked_sub(Duration::from_secs(secs));
            held.as_mut().unwrap().0 = at.unwrap();
        };
        assert_eq!(p.gauges(|| None), None, "nothing was ever read");
        assert_eq!(p.gauges(|| Some(reading(1))), Some(reading(1)));
        assert_eq!(p.gauges(|| panic!("read again at once")), Some(reading(1)));
        make_older(60);
        assert_eq!(p.gauges(|| None), Some(reading(1)), "the store is busy");
        assert_eq!(p.gauges(|| Some(reading(2))), Some(reading(2)));
        make_older(301);
        assert_eq!(p.gauges(|| None), None, "too old to be true");
    }

    #[test]
    fn a_metrics_token_is_checked_for_length_and_wins_over_the_bind() {
        assert!(MetricsAccess::resolve(Some("short"), true).is_err());
        assert!(matches!(
            MetricsAccess::resolve(Some("0123456789abcdef"), false),
            Ok(MetricsAccess::Token(_))
        ));
        assert!(matches!(
            MetricsAccess::resolve(Some("0123456789abcdef"), true),
            Ok(MetricsAccess::Token(_))
        ));
        assert!(matches!(
            MetricsAccess::resolve(None, true),
            Ok(MetricsAccess::Loopback)
        ));
        assert!(matches!(
            MetricsAccess::resolve(Some("  "), false),
            Ok(MetricsAccess::Disabled)
        ));
    }
}
