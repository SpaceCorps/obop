//! The pass-through of a module route tree (D102 package R3, Decision 15): a route, or the paths of
//! a tree that no route owns, can be answered by one fixed upstream service instead of by the
//! command of the instance, and an operator flips which of the two answers, route by route, with no
//! redeploy.
//!
//! **What is forwarded.** The method, the path and the query exactly as they came; the headers the
//! route allows (its content type, `accept`, the headers its key reader reads, the identity headers
//! it lists) and `If-None-Match`; and `X-Forwarded-For` extended with the address of the peer. The
//! caller's own key goes through unchanged, in the header or the query it came in: obop holds no key
//! of the upstream service and does not look at the key of a forwarded call, so the upstream service
//! stays the judge of its own keys. No cookie is forwarded and no `Set-Cookie` comes back; neither do
//! the hop-by-hop headers, the CORS headers of the upstream service (the route's own mode answers
//! those) or any `X-Obop-*` header (so an upstream service cannot say it was a breaker).
//!
//! **Verbatim headers (Decision 20).** On a route that has literal headers (`Route::literal`, or
//! the tree's), the upstream service's headers go through as they came, a repeated header repeated,
//! the cross-origin headers and `Content-Encoding` among them, and the route adds none of its own
//! pairs to such an answer (it is marked `Relayed`). Still dropped: the hop-by-hop headers and the
//! ones `Connection` names, `Content-Length`, cookies, `X-Obop-*`, and the headers that set a
//! policy for the whole origin of the instance (`Strict-Transport-Security`, `Clear-Site-Data`,
//! `NEL`, `Alt-Svc` and the like: see `dropped_verbatim`).
//!
//! **What is refused.** A path with a dot segment, an empty segment, an encoded slash or backslash or
//! a control character is refused before anything is sent, so the request cannot leave the tree's
//! path (the host is the operator's fixed origin and never comes from a request). A method other
//! than GET and HEAD is forwarded only for a route (or a fallback) that says `relay_writes`. A body
//! over the route's own limit (and the tree's, 2 MiB by default and 16 MiB at most, is the ceiling)
//! is refused with 413, one that does not arrive within the time of the call with 408, and an
//! answer over the limit is a 502. A redirect of the upstream service is a 502: it is never
//! followed. A 304 Not Modified is not a redirect and is relayed as it is.
//!
//! **No retry.** A forwarded call is sent once. Nothing is retried and nothing is replayed, so no
//! write can reach the upstream service twice because of obop. A request that the breaker refuses is
//! answered 503 and is not kept.
//!
//! **The breaker.** One per upstream service and server process: closed, open after a failure rate
//! over a window of calls, half open after a cool-off with one probe. A transport error, a timeout
//! and an answer of 500 or more count as failures; an answer below 500 (the caller's own bad
//! request included) does not. An open breaker answers 503 with `Retry-After` and
//! `X-Obop-Served-By: breaker`. Each change of state is written to the shared store under
//! `routes.breaker:<prefix>`, where `route_owner.list` shows it from any process.
//!
//! **The egress gates (D102 Decision 18).** A forwarded call goes out through the egress gates of
//! D101 that apply to a call which carries no record of the instance. They are asked at every
//! request, before the breaker and before a body is read: the switch of the operator's egress
//! policy (off: 503 `egress_off`), the operator's host allow-list (the fixed origin's host is not on
//! it: 502 `upstream_not_allowed`) and `OBOP_CONNECTORS_ALLOW_LOOPBACK`, read by the connectors'
//! runtime from the environment and not by the build (without it, plain http to a loopback origin
//! is 502 `upstream_not_allowed`, and an https origin whose address is loopback is refused by the
//! client as every address that is not public is). The policy is read from the store at each
//! request; a store that refuses the read is a 503 and never a yes. A refusal of the gates is made
//! before anything is sent: it is not a forwarded call, it is not counted, and the breaker counts it
//! neither as a failure nor as a success (Q215). The call itself goes through the one hardened
//! client of the connectors (`obop_connectors::net::Client`: https only, the host pinned and on the
//! operator's list, every resolved address checked to be public, no redirect, a deadline), which
//! checks the list and the loopback rule again when it sends.
//!
//! **Not here.** The client buffers an answer up to its limit; a streaming pass-through is not
//! built. The gates of a data flow that do not apply to a call that carries no record of the
//! instance (consent, classes, the agreement, EU only, a connection's caps) are not asked, and a
//! forwarded call writes no line in the data flow log: it has no connection.

use super::{HttpState, api_error, blocking};
use crate::literal::Literal;
use crate::routes::{CorsMode, Route, RouteTree, count, header_ok};
use crate::routes::{RefusalKind, refused};
use axum::{
    body::Body,
    extract::OriginalUri,
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header, request::Parts},
    response::Response,
};
use obop_commands::route_owner;
use obop_connectors::model::InstancePolicy;
use obop_connectors::net::{
    Client, ClientConfig, HOSTS_UNREADABLE, NetError, Outbound, Request as NetRequest, host_matches,
};
use obop_storage::Backend;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the pass-through reads of a request body, and of an answer, when the build does not say.
pub const LIMIT_DEFAULT: usize = 2 * 1024 * 1024;
/// The most the build may ask for.
pub const LIMIT_MAX: usize = 16 * 1024 * 1024;
/// The longest path and query a request may have to be forwarded.
const TARGET_MAX: usize = 8 * 1024;
/// How a forwarded call is counted: no obop principal is involved.
pub(crate) const WHO: &str = "relayed";
/// The header that says who answered.
pub const SERVED_BY: &str = "x-obop-served-by";

/// Who answers a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// The command of the instance.
    Local,
    /// The upstream service.
    Upstream,
}

impl Owner {
    pub fn as_str(self) -> &'static str {
        match self {
            Owner::Local => route_owner::LOCAL,
            Owner::Upstream => route_owner::UPSTREAM,
        }
    }
}

/// A route that an upstream service may answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pass {
    /// Who answers it until an operator says otherwise.
    pub start: Owner,
    /// Whether a method other than GET and HEAD is forwarded.
    pub relay_writes: bool,
}

/// When the breaker of an upstream service opens and closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreakerConfig {
    /// How many of the last calls are remembered.
    pub window: usize,
    /// How many calls the window must hold before the rate counts.
    pub min_calls: usize,
    /// The percentage of failures in the window at which the breaker opens.
    pub failure_percent: u32,
    /// How long it stays open before one probe call is let through.
    pub cool_off: Duration,
}

impl Default for BreakerConfig {
    fn default() -> Self {
        Self {
            window: 20,
            min_calls: 10,
            failure_percent: 50,
            cool_off: Duration::from_secs(30),
        }
    }
}

/// The paths of a tree that none of its routes owns. They can be forwarded as one target, with its
/// own owner (`<prefix>:fallback`), contract and cross-origin mode; with none, they answer 404.
#[derive(Debug, Clone)]
pub struct Fallback {
    /// `name@major`, sent back in `X-Obop-Contract`.
    pub contract: String,
    pub start: Owner,
    pub relay_writes: bool,
    /// `None` takes the tree's mode.
    pub cors: Option<CorsMode>,
    /// Request headers besides the ones the key reader reads (identity hints).
    pub request_headers: Vec<String>,
    /// What a forwarded write may carry; a route's own limit when it has one.
    pub body_limit: usize,
    /// The literal headers of the fallback (Decision 20); `None` takes the tree's policy. With a
    /// literal policy the upstream service's own headers go through as they came.
    pub literal: Option<Literal>,
}

impl Fallback {
    pub fn new(contract: &str) -> Self {
        Self {
            contract: contract.to_string(),
            start: Owner::Upstream,
            relay_writes: false,
            cors: None,
            request_headers: Vec::new(),
            body_limit: crate::routes::BODY_LIMIT_DEFAULT,
            literal: None,
        }
    }

    /// Answer with these literal headers, and relay the upstream service's own headers as they
    /// came (D102 Decision 20). Not with `cors`.
    pub fn literal(mut self, l: Literal) -> Self {
        self.literal = Some(l);
        self
    }

    pub fn body_limit(mut self, bytes: usize) -> Self {
        self.body_limit = bytes;
        self
    }

    pub fn start(mut self, owner: Owner) -> Self {
        self.start = owner;
        self
    }

    pub fn relay_writes(mut self) -> Self {
        self.relay_writes = true;
        self
    }

    pub fn cors(mut self, mode: CorsMode) -> Self {
        self.cors = Some(mode);
        self
    }

    pub fn allow_header(mut self, name: &str) -> Self {
        self.request_headers.push(name.to_ascii_lowercase());
        self
    }
}

/// The upstream service of a tree: one fixed origin the operator set.
#[derive(Debug, Clone)]
pub struct Upstream {
    /// `https://host[:port][/base]`, no credentials, no query. A request's path is appended to it.
    /// Plain http is accepted here only for a literal loopback address, and a call to it is sent
    /// only when the operator sets `OBOP_CONNECTORS_ALLOW_LOOPBACK` (tests and local development).
    pub origin: String,
    /// The whole call, connect and answer.
    pub timeout: Duration,
    pub request_limit: usize,
    pub response_limit: usize,
    /// How many calls may be on their way at once; more are answered 503.
    pub max_in_flight: usize,
    pub breaker: BreakerConfig,
    pub fallback: Option<Fallback>,
}

impl Upstream {
    pub fn new(origin: &str) -> Self {
        Self {
            origin: origin.to_string(),
            timeout: Duration::from_secs(10),
            request_limit: LIMIT_DEFAULT,
            response_limit: LIMIT_DEFAULT,
            max_in_flight: 64,
            breaker: BreakerConfig::default(),
            fallback: None,
        }
    }

    pub fn timeout(mut self, t: Duration) -> Self {
        self.timeout = t;
        self
    }

    pub fn limits(mut self, request: usize, response: usize) -> Self {
        self.request_limit = request;
        self.response_limit = response;
        self
    }

    pub fn max_in_flight(mut self, n: usize) -> Self {
        self.max_in_flight = n;
        self
    }

    pub fn breaker(mut self, b: BreakerConfig) -> Self {
        self.breaker = b;
        self
    }

    pub fn fallback(mut self, f: Fallback) -> Self {
        self.fallback = Some(f);
        self
    }

    /// Why this is not an upstream service obop may call.
    pub(crate) fn check(&self) -> Result<(), String> {
        let (u, _) = self.parts()?;
        if u.query().is_some() || u.fragment().is_some() {
            return Err("the origin has no query and no fragment".into());
        }
        if !(1..=LIMIT_MAX).contains(&self.request_limit)
            || !(1..=LIMIT_MAX).contains(&self.response_limit)
        {
            return Err("the body limits are 1 byte to 16 MiB".into());
        }
        if self.timeout.is_zero() || self.timeout > Duration::from_secs(120) {
            return Err("the timeout is more than 0 and at most 120 seconds".into());
        }
        if self.max_in_flight == 0 {
            return Err("max_in_flight 0 would close the route".into());
        }
        let b = &self.breaker;
        if b.window == 0
            || b.min_calls == 0
            || b.min_calls > b.window
            || !(1..=100).contains(&b.failure_percent)
            || b.cool_off.is_zero()
        {
            return Err("the breaker needs a window, min_calls within it, a failure percent from 1 to 100 and a cool-off".into());
        }
        if let Some(f) = &self.fallback {
            if !crate::routes::contract_ok(&f.contract) {
                return Err(format!(
                    "{:?} is not a contract: write name@major",
                    f.contract
                ));
            }
            for h in &f.request_headers {
                header_ok(h)?;
            }
            if f.body_limit == 0 || f.body_limit > crate::routes::BODY_LIMIT_MAX {
                return Err("the body limit of the fallback is 1 byte to 16 MiB".into());
            }
            if let Some(l) = &f.literal {
                if f.cors.is_some() {
                    return Err(
                        "the fallback has literal headers and a cross-origin mode: the literal headers say it all".into(),
                    );
                }
                l.check().map_err(|why| format!("the fallback: {why}"))?;
            }
        }
        Ok(())
    }

    fn parts(&self) -> Result<(url::Url, String), String> {
        let u = url::Url::parse(&self.origin).map_err(|_| "the origin is not a URL".to_string())?;
        if !u.username().is_empty() || u.password().is_some() {
            return Err("the origin has credentials in it".into());
        }
        let host = u
            .host_str()
            .ok_or("the origin has no host")?
            .trim_matches(['[', ']'])
            .to_ascii_lowercase();
        // Plain http only for a literal loopback address: whether a call to it may go is the
        // operator's setting, asked at every call (the gates), not the build's.
        let loopback = host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
        match u.scheme() {
            "https" => {}
            "http" if loopback => {}
            _ => return Err("the origin is https".into()),
        }
        Ok((u, host))
    }
}

// ---- the breaker ----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum St {
    Closed,
    Open { until: Instant },
    Half { probe: Option<Instant> },
}

struct Inner {
    st: St,
    since: u64,
    /// `true` is a success; the last `window` calls.
    results: VecDeque<bool>,
}

/// What the breaker allows a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admit {
    /// Send it. `probe` is the one call that decides whether the breaker closes again.
    Go { probe: bool },
    /// Do not send it; the caller may try again after this many seconds.
    Refused { retry_after: u64 },
}

/// A change of the breaker's state, for the store and the operator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    pub state: &'static str,
    pub since: u64,
}

/// What an operator may see of a breaker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreakerView {
    /// `closed`, `open` or `half_open`.
    pub state: &'static str,
    pub since: u64,
    /// The calls in the window, and how many of them failed.
    pub calls: usize,
    pub failures: usize,
}

pub(crate) struct Breaker {
    cfg: BreakerConfig,
    inner: Mutex<Inner>,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn name(st: St) -> &'static str {
    match st {
        St::Closed => "closed",
        St::Open { .. } => "open",
        St::Half { .. } => "half_open",
    }
}

impl Breaker {
    pub(crate) fn new(cfg: BreakerConfig) -> Self {
        Self {
            cfg,
            inner: Mutex::new(Inner {
                st: St::Closed,
                since: unix_now(),
                results: VecDeque::new(),
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn change(i: &mut Inner, to: St) -> Change {
        i.st = to;
        i.since = unix_now();
        Change {
            state: name(to),
            since: i.since,
        }
    }

    /// Whether a call would be refused now, without changing anything: the check made before a
    /// body is read.
    pub(crate) fn would_refuse(&self) -> Option<u64> {
        let i = self.lock();
        let now = Instant::now();
        match i.st {
            St::Closed => None,
            St::Open { until } if now < until => Some(secs_left(until - now)),
            St::Open { .. } => None,
            St::Half { probe: Some(at) } if now.duration_since(at) < self.cfg.cool_off => Some(1),
            St::Half { .. } => None,
        }
    }

    /// Let a call through or refuse it. An open breaker whose cool-off is over becomes half open and
    /// lets this one call through as the probe.
    pub(crate) fn admit(&self) -> (Admit, Option<Change>) {
        let mut i = self.lock();
        let now = Instant::now();
        match i.st {
            St::Closed => (Admit::Go { probe: false }, None),
            St::Open { until } if now < until => (
                Admit::Refused {
                    retry_after: secs_left(until - now),
                },
                None,
            ),
            St::Open { .. } => {
                let c = Self::change(&mut i, St::Half { probe: Some(now) });
                (Admit::Go { probe: true }, Some(c))
            }
            St::Half { probe: Some(at) } if now.duration_since(at) < self.cfg.cool_off => {
                (Admit::Refused { retry_after: 1 }, None)
            }
            // No probe yet, or one that never reported back: the next call is the probe.
            St::Half { .. } => {
                i.st = St::Half { probe: Some(now) };
                (Admit::Go { probe: true }, None)
            }
        }
    }

    /// Note how a call that was let through ended.
    pub(crate) fn record(&self, probe: bool, ok: bool) -> Option<Change> {
        let mut i = self.lock();
        match i.st {
            St::Half { .. } if probe => {
                i.results.clear();
                Some(if ok {
                    Self::change(&mut i, St::Closed)
                } else {
                    let until = Instant::now() + self.cfg.cool_off;
                    Self::change(&mut i, St::Open { until })
                })
            }
            // A call that was let through while the breaker was closed and ended after it opened
            // says nothing about the upstream service now.
            St::Half { .. } | St::Open { .. } => None,
            St::Closed => {
                i.results.push_back(ok);
                while i.results.len() > self.cfg.window {
                    i.results.pop_front();
                }
                let n = i.results.len();
                let failed = i.results.iter().filter(|r| !**r).count();
                if n >= self.cfg.min_calls && failed * 100 >= self.cfg.failure_percent as usize * n
                {
                    i.results.clear();
                    let until = Instant::now() + self.cfg.cool_off;
                    Some(Self::change(&mut i, St::Open { until }))
                } else {
                    None
                }
            }
        }
    }

    /// A call that was let through and then refused by the egress gates before anything was sent:
    /// it says nothing about the upstream service. A probe is handed back, so the next call is it.
    pub(crate) fn forget(&self, probe: bool) {
        let mut i = self.lock();
        if probe && matches!(i.st, St::Half { .. }) {
            i.st = St::Half { probe: None };
        }
    }

    pub(crate) fn view(&self) -> BreakerView {
        let i = self.lock();
        BreakerView {
            state: name(i.st),
            since: i.since,
            calls: i.results.len(),
            failures: i.results.iter().filter(|r| !**r).count(),
        }
    }
}

fn secs_left(d: Duration) -> u64 {
    d.as_secs() + u64::from(d.subsec_nanos() > 0)
}

// ---- the egress gates ------------------------------------------------------------------------

/// Where the egress gates of D101 that apply to a forwarded call are read (D102 Decision 18): the
/// store that holds the operator's egress policy (its switch and its host allow-list), and
/// `OBOP_CONNECTORS_ALLOW_LOOPBACK` and `OBOP_CONNECTORS_OUTBOUND` (D117) as the connectors'
/// runtime read them. `HttpState::set_route_trees` takes them from the runtime given to
/// `set_connectors`; nothing of a build sets them.
#[derive(Clone)]
pub(crate) struct Gates {
    pub policy: Arc<dyn Backend>,
    pub allow_loopback: bool,
    pub outbound: Outbound,
}

impl Gates {
    pub(crate) fn of(rt: &obop_connectors::Runtime) -> Self {
        Self {
            policy: rt.backend.clone(),
            allow_loopback: rt.cfg.allow_loopback,
            outbound: rt.cfg.outbound,
        }
    }
}

// The refusals of the egress gates are obop's own, so a tree's error shape answers them too
// (Decision 14); without a shape they are the API's JSON shape, as before.
fn not_allowed() -> Response {
    const TEXT: &str = "the operator does not let the instance call the upstream service";
    served(
        refused(
            api_error(
                StatusCode::BAD_GATEWAY,
                TEXT,
                "upstream_not_allowed",
                "The host of the upstream service is not on the operator's host allow-list, or it is a loopback address and OBOP_CONNECTORS_ALLOW_LOOPBACK is not set.",
            ),
            RefusalKind::Upstream,
            "upstream_not_allowed",
            TEXT,
        ),
        "local",
    )
}

fn egress_off() -> Response {
    const TEXT: &str = "outbound calls are switched off for this instance";
    served(
        refused(
            api_error(
                StatusCode::SERVICE_UNAVAILABLE,
                TEXT,
                "egress_off",
                "The operator stops every outbound call of this instance, and a forwarded call is one.",
            ),
            RefusalKind::Unavailable,
            "egress_off",
            TEXT,
        ),
        "local",
    )
}

/// The policy or the host allow-list could not be read: never a yes, and a refusal of obop's.
fn policy_unreadable(why: &str) -> Response {
    served(crate::routes::store_unavailable(why), "local")
}

// ---- the runtime of one tree's upstream service ----------------------------------------------

/// What a server process keeps for the upstream service of one tree.
pub(crate) struct Rt {
    prefix: String,
    cfg: Upstream,
    gates: Gates,
    client: Client,
    host: String,
    /// The origin without a trailing slash: `https://host[:port][/base]`.
    base: String,
    pub breaker: Breaker,
    in_flight: AtomicUsize,
}

/// One call on its way; the place is given back when it ends.
struct Permit(Arc<Rt>);

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Rt {
    pub(crate) fn new(prefix: &str, up: &Upstream, gates: &Gates) -> Result<Arc<Rt>, String> {
        up.check()?;
        let (u, host) = up.parts()?;
        let base = u.as_str().trim_end_matches('/').to_string();
        // The connectors' hardened client, with the tree's own limits, the operator's loopback
        // setting, and the operator's host allow-list followed from the store (a list that cannot
        // be read lets nothing out). The client reads the list again at every send, as `refusal`
        // does at every request: a host the operator adds is let through at once, not after the
        // few seconds the client keeps a list for its other callers.
        let client = Client::new(ClientConfig {
            allow_loopback: gates.allow_loopback,
            outbound: gates.outbound,
            timeout: up.timeout,
            max_request: up.request_limit,
            max_response: up.response_limit,
            instance_hosts: Vec::new(),
            hosts_refresh: Duration::ZERO,
        });
        let source = gates.policy.clone();
        client.follow_instance_hosts(Arc::new(move || {
            InstancePolicy::try_load(&*source).map(|p| p.hosts)
        }));
        Ok(Arc::new(Rt {
            prefix: prefix.to_string(),
            cfg: up.clone(),
            gates: gates.clone(),
            client,
            host,
            base,
            breaker: Breaker::new(up.breaker.clone()),
            in_flight: AtomicUsize::new(0),
        }))
    }

    fn permit(self: &Arc<Self>) -> Option<Permit> {
        let n = self.in_flight.fetch_add(1, Ordering::SeqCst);
        if n >= self.cfg.max_in_flight {
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Permit(self.clone()))
    }

    /// Tell the shared store about a change of the breaker, so the operator sees it from any
    /// process. A store that refuses is let go: the breaker must not depend on it.
    fn report(&self, state: &HttpState, c: &Change) {
        let text = format!("{{\"state\":\"{}\",\"since\":{}}}", c.state, c.since);
        let _ = state
            .shared
            .backend
            .kv_put(&route_owner::breaker_key(&self.prefix), &text, None);
        super::log_line(&format!(
            "route tree {}: the breaker of its upstream service is now {}",
            self.prefix, c.state
        ));
    }

    pub(crate) fn view(&self) -> BreakerView {
        self.breaker.view()
    }

    /// The egress gates of a forwarded call, asked before the breaker and before a body is read:
    /// `None` lets it go, `Some` is the answer of the refusal. Blocking: the operator's policy is
    /// read from the store, at every request.
    pub(crate) fn refusal(&self) -> Option<Response> {
        let policy = match InstancePolicy::try_load(&*self.gates.policy) {
            Ok(p) => p,
            // A policy that cannot be read is never a yes.
            Err(why) => return Some(policy_unreadable(&why)),
        };
        if !policy.flows_enabled || self.gates.outbound.refusal().is_some() {
            return Some(egress_off());
        }
        // The list as it is now; the client checks its own copy again when it sends.
        if !policy.hosts.is_empty() && !policy.hosts.iter().any(|p| host_matches(&self.host, p)) {
            return Some(not_allowed());
        }
        // The scheme and the loopback setting, and the client's copy of the list. A literal address
        // needs no name lookup, so its address rule (not public, loopback without the setting) is
        // asked here too and a refusal is made before the breaker, as for plain http. A name that
        // resolves to such an address cannot be known before a lookup: the client refuses it at
        // send, and that call is counted as forwarded and as a failure of the breaker.
        let literal = self.host.parse::<std::net::IpAddr>().is_ok();
        let allowed = std::slice::from_ref(&self.host);
        let checked = if literal {
            self.client.vet(&self.base, allowed).map(|_| ())
        } else {
            self.client.check_shape(&self.base, allowed).map(|_| ())
        };
        match checked {
            Ok(()) => None,
            // The client's copy of the list could not be read: never a yes.
            Err(NetError::Transport(_)) => Some(policy_unreadable(
                "the operator's host allow-list could not be read",
            )),
            Err(_) => Some(not_allowed()),
        }
    }

    /// [`Rt::send_with`] with the headers of the answer filtered as before Decision 20.
    #[cfg(test)]
    pub(crate) fn send(
        &self,
        state: &HttpState,
        route: &str,
        method: &str,
        target: &str,
        headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
    ) -> Response {
        self.send_with(state, route, method, target, headers, body, false)
    }

    /// Send one call, once. Blocking. The call is counted as forwarded for the route `route` only
    /// when the breaker lets it go and the client does not refuse it before sending: a refusal made
    /// here is not a forwarded call. With `verbatim` the headers of the upstream service's answer
    /// go through as they came (Decision 20) and the answer is marked [`Relayed`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send_with(
        &self,
        state: &HttpState,
        route: &str,
        method: &str,
        target: &str,
        headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
        verbatim: bool,
    ) -> Response {
        let (admit, change) = self.breaker.admit();
        if let Some(c) = &change {
            self.report(state, c);
        }
        let probe = match admit {
            Admit::Go { probe } => probe,
            Admit::Refused { retry_after } => return breaker_refusal(retry_after),
        };
        let url = format!("{}{}", self.base, target);
        let allowed = [self.host.clone()];
        let sent = self.client.send(NetRequest {
            method,
            url: &url,
            headers,
            body,
            allowed_hosts: &allowed,
        });
        // The client checks the operator's list and the loopback rule again; a refusal there (the
        // list changed since `refusal`) is a refusal of the gates: nothing was sent.
        if matches!(sent, Err(NetError::HostNotAllowed(_) | NetError::BadUrl(_))) {
            self.breaker.forget(probe);
            return not_allowed();
        }
        // The client's copy of the list could not be read: never a yes, and nothing was sent.
        if matches!(&sent, Err(NetError::Transport(m)) if m == HOSTS_UNREADABLE) {
            self.breaker.forget(probe);
            return served(
                super::unavailable("the operator's host allow-list could not be read"),
                "local",
            );
        }
        count(state, route, route_owner::UPSTREAM, WHO);
        let (resp, ok) = match sent {
            Ok(r) => {
                let ok = r.status < 500;
                (answer(r, verbatim), ok)
            }
            // No text of the error is kept: it can carry the address of the upstream service.
            Err(NetError::Timeout) => (
                bad_gateway(
                    StatusCode::GATEWAY_TIMEOUT,
                    "upstream_timeout",
                    "The upstream service did not answer in time.",
                ),
                false,
            ),
            Err(NetError::Redirect(_)) => (
                bad_gateway(
                    StatusCode::BAD_GATEWAY,
                    "upstream_redirect",
                    "The upstream service answered with a redirect, which is never followed.",
                ),
                false,
            ),
            // An answer that is larger than the limit says nothing about whether the service is up.
            Err(NetError::TooLarge(_)) => (
                bad_gateway(
                    StatusCode::BAD_GATEWAY,
                    "upstream_too_large",
                    "The answer of the upstream service is larger than the route reads.",
                ),
                true,
            ),
            Err(_) => (
                bad_gateway(
                    StatusCode::BAD_GATEWAY,
                    "upstream_unreachable",
                    "The upstream service could not be reached.",
                ),
                false,
            ),
        };
        if let Some(c) = self.breaker.record(probe, ok) {
            self.report(state, &c);
        }
        served(resp, "upstream")
    }
}

fn served(mut r: Response, by: &'static str) -> Response {
    r.headers_mut()
        .insert(SERVED_BY, HeaderValue::from_static(by));
    r
}

fn bad_gateway(status: StatusCode, code: &'static str, hint: &str) -> Response {
    const TEXT: &str = "the upstream service did not answer";
    refused(
        api_error(status, TEXT, code, hint),
        RefusalKind::Upstream,
        code,
        TEXT,
    )
}

fn breaker_refusal(retry_after: u64) -> Response {
    const TEXT: &str =
        "the upstream service is not answering, and calls to it are stopped for a while";
    let mut r = refused(
        api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            TEXT,
            "upstream_breaker_open",
            "Try again after the time in Retry-After.",
        ),
        RefusalKind::Unavailable,
        "upstream_breaker_open",
        TEXT,
    );
    if let Ok(v) = HeaderValue::from_str(&retry_after.max(1).to_string()) {
        r.headers_mut().insert(header::RETRY_AFTER, v);
    }
    served(r, "breaker")
}

/// The headers of an upstream answer that never reach the caller.
const DROP: [&str; 14] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "content-length",
    "content-encoding",
    "set-cookie",
    "set-cookie2",
    "alt-svc",
];

/// The mark on an answer of the upstream service that was relayed with its own headers (a literal
/// policy, Decision 20): the route adds none of the literal pairs to it, for the upstream service
/// has said its headers already.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Relayed;

/// The headers of an upstream answer that a verbatim relay still drops: the hop-by-hop headers and
/// the ones `Connection` names, the length (the body is written again, and hyper says its length),
/// cookies, `X-Obop-*` (how obop says what it did; an upstream service cannot say it was a
/// breaker) and the headers that set a policy for the whole origin of the instance and not for the
/// answer: they would change what a browser remembers about the instance's own host, which the
/// instance's proxy decides (Q240).
fn dropped_verbatim(name: &str, named_by_connection: &[String]) -> bool {
    const KEEP_OUT: [&str; 23] = [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
        "content-length",
        "set-cookie",
        "set-cookie2",
        "alt-svc",
        "strict-transport-security",
        "clear-site-data",
        "nel",
        "report-to",
        "reporting-endpoints",
        "origin-agent-cluster",
        "service-worker-allowed",
        "public-key-pins",
        "public-key-pins-report-only",
        "expect-ct",
    ];
    KEEP_OUT.contains(&name)
        || name.starts_with("x-obop-")
        || named_by_connection.iter().any(|n| n == name)
}

fn answer(r: obop_connectors::net::Response, verbatim: bool) -> Response {
    let Ok(status) = StatusCode::from_u16(r.status) else {
        return bad_gateway(
            StatusCode::BAD_GATEWAY,
            "upstream_status",
            "The upstream service answered with a status that is not valid.",
        );
    };
    let mut out = Response::new(Body::from(r.body));
    *out.status_mut() = status;
    // The names a `Connection` header lists are hop-by-hop for this one hop (RFC 9110).
    let named: Vec<String> = if verbatim {
        r.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("connection"))
            .flat_map(|(_, v)| v.split(','))
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .collect()
    } else {
        Vec::new()
    };
    for (k, v) in &r.headers {
        let k = k.to_ascii_lowercase();
        if verbatim {
            if dropped_verbatim(&k, &named) {
                continue;
            }
        } else if DROP.contains(&k.as_str())
            || k.starts_with("access-control-")
            || k.starts_with("x-obop-")
        {
            continue;
        }
        if let (Ok(n), Ok(v)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            out.headers_mut().append(n, v);
        }
    }
    if verbatim {
        out.extensions_mut().insert(Relayed);
    }
    out
}

// ---- the request ----------------------------------------------------------------------------

/// The path and query of a request as they go to the upstream service, or why they may not.
pub(crate) fn checked_target(uri: &Uri) -> Result<String, &'static str> {
    let path = uri.path();
    let mut out = String::with_capacity(path.len() + 1);
    if !path.starts_with('/') {
        return Err("the path does not start with /");
    }
    let segs: Vec<&str> = path[1..].split('/').collect();
    for (n, seg) in segs.iter().enumerate() {
        if seg.is_empty() && n + 1 != segs.len() {
            return Err("the path has an empty segment");
        }
        let mut decoded = Vec::with_capacity(seg.len());
        let b = seg.as_bytes();
        let mut k = 0;
        while k < b.len() {
            match b[k] {
                b'%' => {
                    let hex = b.get(k + 1..k + 3).ok_or("a % without two digits")?;
                    let v = u8::from_str_radix(
                        std::str::from_utf8(hex).map_err(|_| "a % without two digits")?,
                        16,
                    )
                    .map_err(|_| "a % without two digits")?;
                    decoded.push(v);
                    k += 3;
                }
                c => {
                    decoded.push(c);
                    k += 1;
                }
            }
        }
        if decoded
            .iter()
            .any(|c| *c == b'/' || *c == b'\\' || *c < 0x20 || *c == 0x7f)
        {
            return Err("the path has an encoded slash, a backslash or a control character");
        }
        if decoded == b"." || decoded == b".." {
            return Err("the path has a dot segment");
        }
    }
    out.push_str(path);
    if let Some(q) = uri.query() {
        if q.bytes().any(|c| c < 0x20 || c == 0x7f || c == b'\\') {
            return Err("the query has a control character or a backslash");
        }
        out.push('?');
        out.push_str(q);
    }
    if out.len() > TARGET_MAX {
        return Err("the path and query are longer than 8 KiB");
    }
    Ok(out)
}

/// The request headers that go to the upstream service: those the route allows (its key reader's
/// among them), `If-None-Match`, and the extended chain of addresses (`chain`, made by
/// `addr::outgoing_chain`, which is the one place that reads them). Everything else, cookies
/// included, stays here.
fn forwarded_headers(
    h: &HeaderMap,
    allowed: &[String],
    chain: Option<(&'static str, String)>,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for name in allowed.iter().map(String::as_str).chain(["if-none-match"]) {
        if seen.contains(&name) || chain.as_ref().is_some_and(|(n, _)| *n == name) {
            continue;
        }
        seen.push(name);
        for v in h.get_all(name) {
            // A value that is not text cannot be sent as it came, and is left out.
            if let Ok(v) = v.to_str() {
                out.push((name.to_string(), v.to_string()));
            }
        }
    }
    if let Some((name, value)) = chain {
        out.push((name.into(), value));
    }
    // The answer is read as it is, never decoded here.
    out.push(("accept-encoding".into(), "identity".into()));
    out
}

/// What answers for a route or a fallback that may be forwarded.
pub(crate) struct Target {
    /// The id of the route, or of the fallback.
    pub id: String,
    pub allowed: Vec<String>,
    pub relay_writes: bool,
    /// What the route itself reads of a request body: the same limit whoever answers.
    pub body_limit: usize,
    /// The route has a literal policy: the upstream service's headers go through as they came
    /// (Decision 20).
    pub verbatim: bool,
}

/// The request headers a route or a fallback allows: the ones of its key reader (the route's own,
/// or the tree's), the content type and the identity hints it lists.
pub(crate) fn target_of_route(tree: &RouteTree, route: &Route, relay_writes: bool) -> Target {
    Target {
        id: route.id.clone(),
        allowed: tree.allowed_headers(route),
        relay_writes,
        body_limit: route.body_limit,
        verbatim: tree.literal_of(route).is_some(),
    }
}

/// Answer a request from the upstream service of `tree`.
pub(crate) async fn serve(
    state: Arc<HttpState>,
    rt: Arc<Rt>,
    target: Target,
    parts: Parts,
    body: Body,
) -> Response {
    let m = &parts.method;
    let write = !(m == Method::GET || m == Method::HEAD);
    if write && ![Method::POST, Method::PUT, Method::PATCH, Method::DELETE].contains(m) {
        const TEXT: &str = "this route does not answer this method";
        return served(
            refused(
                api_error(
                    StatusCode::METHOD_NOT_ALLOWED,
                    TEXT,
                    "method_not_allowed",
                    "The Allow header lists the methods of the route.",
                ),
                RefusalKind::MethodNotAllowed,
                "method_not_allowed",
                TEXT,
            ),
            "local",
        );
    }
    if write && !target.relay_writes {
        const TEXT: &str = "this route does not forward a method that changes records";
        return served(
            refused(
                api_error(
                    StatusCode::FORBIDDEN,
                    TEXT,
                    "relay_writes_off",
                    "The build did not let this route relay writes to the upstream service.",
                ),
                RefusalKind::Forbidden,
                "relay_writes_off",
                TEXT,
            ),
            "local",
        );
    }
    let original = parts
        .extensions
        .get::<OriginalUri>()
        .map_or_else(|| parts.uri.clone(), |o| o.0.clone());
    let path = match checked_target(&original) {
        Ok(p) => p,
        Err(why) => {
            return served(
                refused(
                    api_error(
                        StatusCode::BAD_REQUEST,
                        why,
                        "bad_request",
                        "The path of a forwarded call is checked before anything is sent.",
                    ),
                    RefusalKind::BadRequest,
                    "bad_request",
                    why,
                ),
                "local",
            );
        }
    };
    // The place first: a caller with no key is let through to the upstream service, so the number
    // of calls that hold a thread and a buffer is bounded here.
    let Some(permit) = rt.permit() else {
        const TEXT: &str = "too many calls to the upstream service are on their way";
        let mut r = refused(
            api_error(
                StatusCode::SERVICE_UNAVAILABLE,
                TEXT,
                "upstream_busy",
                "Try again after the time in Retry-After.",
            ),
            RefusalKind::Unavailable,
            "upstream_busy",
            TEXT,
        );
        r.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        return served(r, "local");
    };
    // The egress gates, before the breaker and before a body is read (D102 Decision 18).
    let gate = {
        let rt = rt.clone();
        blocking(move || rt.refusal()).await
    };
    if let Some(r) = gate {
        return r;
    }
    // An open breaker is answered before a body is read.
    if let Some(wait) = rt.breaker.would_refuse() {
        return breaker_refusal(wait);
    }
    let bytes = if write {
        // The route's own limit holds whoever answers; the tree's limit is the ceiling.
        let limit = target.body_limit.min(rt.cfg.request_limit);
        let declared = parts
            .headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<usize>().ok());
        let read = if declared.is_some_and(|n| n > limit) {
            None
        } else {
            // A caller that sends no key is let through to the upstream service, so a slow body must
            // not hold a place for longer than the call may take.
            match tokio::time::timeout(rt.cfg.timeout, axum::body::to_bytes(body, limit)).await {
                Ok(r) => r.ok(),
                Err(_) => {
                    const TEXT: &str = "the request body did not arrive in time";
                    return served(
                        refused(
                            api_error(
                                StatusCode::REQUEST_TIMEOUT,
                                TEXT,
                                "request_timeout",
                                "The body of a forwarded call must arrive within the time of the call.",
                            ),
                            RefusalKind::Timeout,
                            "request_timeout",
                            TEXT,
                        ),
                        "local",
                    );
                }
            }
        };
        match read {
            Some(b) => Some(b.to_vec()),
            None => {
                const TEXT: &str = "the request body is larger than this route forwards";
                return served(
                    refused(
                        api_error(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            TEXT,
                            "payload_too_large",
                            "The contract of the route says how large a body may be.",
                        ),
                        RefusalKind::TooLarge,
                        "payload_too_large",
                        TEXT,
                    ),
                    "local",
                );
            }
        }
    } else {
        drop(body);
        None
    };
    let chain = crate::addr::outgoing_chain(&parts.headers, &parts.extensions);
    let headers = forwarded_headers(&parts.headers, &target.allowed, chain);
    let method = parts.method.as_str().to_string();
    let id = target.id;
    let verbatim = target.verbatim;
    blocking(move || {
        let _permit = permit;
        // Counted in `send`, once the breaker lets the call go.
        rt.send_with(&state, &id, &method, &path, headers, bytes, verbatim)
    })
    .await
}

impl HttpState {
    /// The breaker of the upstream service of the tree `prefix`, as this process sees it; `None`
    /// when the tree has no upstream service.
    pub fn upstream_breaker(&self, prefix: &str) -> Option<BreakerView> {
        self.routes.get()?.upstreams.get(prefix).map(|rt| rt.view())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(window: usize, min: usize, pct: u32, cool_ms: u64) -> BreakerConfig {
        BreakerConfig {
            window,
            min_calls: min,
            failure_percent: pct,
            cool_off: Duration::from_millis(cool_ms),
        }
    }

    #[test]
    fn the_breaker_opens_at_the_failure_rate_and_not_before_min_calls() {
        let b = Breaker::new(cfg(10, 4, 50, 60_000));
        for _ in 0..3 {
            assert_eq!(b.admit().0, Admit::Go { probe: false });
            assert_eq!(b.record(false, false), None, "three calls are too few");
        }
        let c = b.record(false, false).expect("the fourth failure opens it");
        assert_eq!(c.state, "open");
        assert!(matches!(b.admit().0, Admit::Refused { retry_after } if retry_after >= 59));
        assert_eq!(b.view().state, "open");
    }

    #[test]
    fn successes_keep_it_closed_and_old_failures_leave_the_window() {
        let b = Breaker::new(cfg(4, 4, 75, 60_000));
        // 2 failures in 4 is 50 percent, below 75.
        for ok in [true, false, true, false, true, true, true, true] {
            assert_eq!(b.record(false, ok), None);
        }
        assert_eq!(b.view().state, "closed");
        assert_eq!(b.view().calls, 4);
        assert_eq!(b.view().failures, 0);
    }

    #[test]
    fn after_the_cool_off_one_probe_decides() {
        let b = Breaker::new(cfg(4, 2, 50, 100));
        b.record(false, false);
        assert_eq!(b.record(false, false).unwrap().state, "open");
        std::thread::sleep(Duration::from_millis(150));
        let (a, c) = b.admit();
        assert_eq!(a, Admit::Go { probe: true });
        assert_eq!(c.unwrap().state, "half_open");
        // A second call while the probe is out is refused.
        assert!(matches!(b.admit().0, Admit::Refused { .. }));
        assert_eq!(b.would_refuse(), Some(1));
        // A failed probe opens it again.
        assert_eq!(b.record(true, false).unwrap().state, "open");
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(b.admit().0, Admit::Go { probe: true });
        assert_eq!(b.record(true, true).unwrap().state, "closed");
        assert_eq!(b.admit().0, Admit::Go { probe: false });
    }

    #[test]
    fn a_probe_the_gates_refuse_is_handed_back_and_counts_nothing() {
        let b = Breaker::new(cfg(4, 2, 50, 100));
        b.record(false, false);
        assert_eq!(b.record(false, false).unwrap().state, "open");
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(b.admit().0, Admit::Go { probe: true });
        // The gates refused it before anything was sent: the next call is the probe.
        b.forget(true);
        assert_eq!(b.view().state, "half_open");
        assert_eq!(b.would_refuse(), None);
        assert_eq!(b.admit().0, Admit::Go { probe: true });
        assert_eq!(b.record(true, true).unwrap().state, "closed");
        // A call that was not a probe: nothing changes, nothing is counted.
        b.forget(false);
        assert_eq!((b.view().state, b.view().calls), ("closed", 0));
    }

    #[test]
    fn a_call_that_ends_after_the_breaker_opened_says_nothing() {
        let b = Breaker::new(cfg(4, 2, 50, 60_000));
        b.record(false, false);
        b.record(false, false);
        assert_eq!(b.view().state, "open");
        assert_eq!(b.record(false, true), None);
        assert_eq!(b.view().state, "open");
    }

    fn uri(s: &str) -> Uri {
        s.parse().unwrap()
    }

    #[test]
    fn a_path_that_could_leave_the_tree_is_refused_before_anything_is_sent() {
        assert_eq!(
            checked_target(&uri("/api/ext/kpi/7?a=1&b=2")).unwrap(),
            "/api/ext/kpi/7?a=1&b=2"
        );
        assert_eq!(
            checked_target(&uri("/api/ext/kpi/")).unwrap(),
            "/api/ext/kpi/"
        );
        for bad in [
            "/api/ext/../admin",
            "/api/ext/./x",
            "/api/ext/%2e%2e/admin",
            "/api/ext/%2E/x",
            "/api/ext/a%2fb",
            "/api/ext/a%2Fb",
            "/api/ext/a%5cb",
            "/api/ext/a%00b",
            "/api/ext/a%0ab",
            "/api/ext//x",
            "/api/ext/a%zz",
            "/api/ext/a%4",
        ] {
            assert!(checked_target(&uri(bad)).is_err(), "{bad}");
        }
        let long = format!("/api/ext/{}", "a".repeat(9000));
        assert!(checked_target(&uri(&long)).is_err());
        // An encoded letter or a space is an ordinary character and goes as it came.
        assert_eq!(
            checked_target(&uri("/api/ext/a%20b%41")).unwrap(),
            "/api/ext/a%20b%41"
        );
    }

    #[test]
    fn only_the_allowed_headers_go_and_the_chain_is_added_once() {
        let mut h = HeaderMap::new();
        h.append("authorization", HeaderValue::from_static("Bearer k1"));
        h.append("cookie", HeaderValue::from_static("session=abc"));
        h.append("x-actor-email", HeaderValue::from_static("a@example.com"));
        h.append("x-other", HeaderValue::from_static("nope"));
        h.append("if-none-match", HeaderValue::from_static("\"v1\""));
        // A route that lists the chain header as its own does not send it twice.
        let allowed: Vec<String> = ["accept", "authorization", "x-actor-email", "x-chain"]
            .into_iter()
            .map(String::from)
            .collect();
        h.append("x-chain", HeaderValue::from_static("the caller's own"));
        let out = forwarded_headers(
            &h,
            &allowed,
            Some(("x-chain", "203.0.113.9, 198.51.100.7".into())),
        );
        let get = |k: &str| out.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(
            get("authorization"),
            Some("Bearer k1"),
            "the key as it came"
        );
        assert_eq!(get("x-actor-email"), Some("a@example.com"));
        assert_eq!(get("if-none-match"), Some("\"v1\""));
        assert_eq!(get("x-chain"), Some("203.0.113.9, 198.51.100.7"));
        assert_eq!(out.iter().filter(|(n, _)| n == "x-chain").count(), 1);
        assert_eq!(get("accept-encoding"), Some("identity"));
        assert_eq!(get("cookie"), None);
        assert_eq!(get("x-other"), None);
    }

    #[test]
    fn an_origin_is_checked() {
        assert!(Upstream::new("https://up.example.com").check().is_ok());
        assert!(
            Upstream::new("https://up.example.com/base/v1")
                .check()
                .is_ok()
        );
        for bad in [
            "http://up.example.com",
            "https://user:pw@up.example.com",
            "https://up.example.com/?x=1",
            "https://up.example.com/#f",
            "ftp://up.example.com",
            "up.example.com",
        ] {
            assert!(Upstream::new(bad).check().is_err(), "{bad}");
        }
        // Plain http only to a literal loopback address; whether a call goes is the operator's
        // setting, asked at each call.
        assert!(Upstream::new("http://127.0.0.1:9").check().is_ok());
        assert!(Upstream::new("http://[::1]:9").check().is_ok());
        assert!(Upstream::new("http://localhost:9").check().is_err());
        assert!(Upstream::new("http://10.0.0.5:9").check().is_err());
        assert!(
            Upstream::new("https://up.example.com")
                .limits(0, 1)
                .check()
                .is_err()
        );
        assert!(
            Upstream::new("https://up.example.com")
                .limits(1, LIMIT_MAX + 1)
                .check()
                .is_err()
        );
    }
}
