//! Module route trees (D102 part 2, package R1).
//!
//! A module declares routes under a prefix it owns, and the instance serves them at
//! `/api/<prefix>/...`, in front of the generic command route `/api/{model}/{command}`. A route has
//! a method, a path pattern, a contract (`name@major`), one command it calls, a `bind` that says
//! which input of the command each part of the request fills, and a `render` that says which fields
//! of the answer go to the caller. The credential is read by a function the tree supplies (the
//! default is the bearer header) and checked by `Authenticator::resolve_service`, so a contract key
//! works here and nowhere else, and a core key is refused here (D102 Decision 5). The command is
//! called through the dispatcher on the REST surface as the account, so permissions, row rules,
//! masking and audit are those of every other call.
//!
//! Trees are data of the build, validated once at start by [`HttpState::set_route_trees`]
//! ([`RouteError`] stops the start). A route, or the fallback of a tree, may also be answered by an
//! upstream service (R3, `passthrough.rs`), with an owner switch an operator flips. A route may have
//! a key reader of its own, and a reader may give several candidate keys that are tried in a stated
//! order (Decision 14). A route may also serve a stored file, for a key or to anybody, and an open
//! route has a limit per address (R4, `routes/binary.rs`). A tree, a route and the fallback may write
//! their response headers as literal pairs instead of taking the generated ones, a tree may leave out
//! `X-Obop-Contract` and `X-Obop-Served-By`, and a route with literal headers relays an upstream
//! service's headers as they came (Decision 20, `literal.rs`). Not here: the contract documents,
//! `obop routes status` and the sealed-pepper counters of unknown keys (R5).

use super::{
    AuthRejection, HttpState, api_error, api_not_found_response, blocking, request_language,
    respond, unavailable,
};
use crate::document;
pub use crate::document::ErrorMap;
pub use crate::literal::{Literal, Preflight};
use crate::passthrough::{self, Fallback, Gates, Owner, Pass, Relayed, Rt, SERVED_BY, Upstream};
mod binary;
mod contract_doc;
pub use binary::{OpenRoute, UNKNOWN_CALLERS_PER_DAY};
pub use contract_doc::document_of_build as contract_document_of;

use axum::{
    Router,
    body::Body,
    extract::{RawPathParams, Request},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::MethodRouter,
};
use obop_commands::route_owner::{self, RouteFacts, RouteTarget};
use obop_commands::{
    CallError, Dispatcher, Principal, PrincipalKind, ServiceError, ServiceUse, Surface, Value,
};
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The first path segments below `/api/` that obop serves itself, and the top-level ones that a
/// build may not shadow either (Decision 12). A test (`every_first_segment_the_router_mounts_is_
/// reserved`) reads the routes in the source of this crate and fails when one has a segment that
/// this list does not know, so the list cannot fall behind the router.
pub const OBOP_FIRST_SEGMENTS: [&str; 15] = [
    "approve",
    "auth",
    "blobs",
    "brand",
    "commands",
    "drive",
    "hooks",
    "mcp",
    "meta",
    "oauth",
    "openapi.json",
    "plan",
    "platform",
    "releases",
    "sign",
];

/// The most a route may be asked to read of a request body.
pub const BODY_LIMIT_MAX: usize = 16 * 1024 * 1024;
/// What a route reads of a request body when it does not say.
pub const BODY_LIMIT_DEFAULT: usize = 64 * 1024;
/// How long a day's count of calls is kept after the day ends (Decision 17).
pub const COUNTER_DAYS: u64 = obop_commands::route_owner::COUNTER_DAYS;

/// Why a set of trees is not accepted. Any of these stops the start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteError(pub String);

impl std::fmt::Display for RouteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RouteError {}

fn bad<T>(text: String) -> Result<T, RouteError> {
    Err(RouteError(text))
}

/// A request method a route may answer. `Get` answers `HEAD` too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verb {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Verb {
    pub fn as_str(self) -> &'static str {
        match self {
            Verb::Get => "GET",
            Verb::Post => "POST",
            Verb::Put => "PUT",
            Verb::Patch => "PATCH",
            Verb::Delete => "DELETE",
        }
    }

    fn has_body(self) -> bool {
        matches!(self, Verb::Post | Verb::Put | Verb::Patch)
    }
}

/// Who may read the answer of a route in a browser (Decision 14).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorsMode {
    /// No cross-origin answer at all: the route is for servers. A preflight is refused.
    None,
    /// The origins of `OBOP_ALLOWED_ORIGINS` (D68), with the same rules: an origin that is not on
    /// the list gets nothing, and the origin echoed is never `*`.
    Instance,
    /// `Access-Control-Allow-Origin: *`, never with credentials, for a route whose callers are
    /// browsers anywhere. The only mode that may carry the wildcard.
    Open,
}

/// What a key reader found in a request. Its `Debug` form never holds a key.
#[derive(Clone, PartialEq, Eq)]
pub enum Credential {
    Key(String),
    /// Several candidate keys, in the order in which they are tried (D102 Decision 14). The order
    /// is part of the contract.
    Keys(Vec<String>),
    /// No credential, or a place that holds more than one (never a guess between them).
    Absent,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Credential::Key(_) => f.write_str("Key(..)"),
            Credential::Keys(k) => write!(f, "Keys({} not shown)", k.len()),
            Credential::Absent => f.write_str("Absent"),
        }
    }
}

/// The most candidate keys one request may carry. Each one is looked up in the store, so a request
/// with more is taken to carry none.
pub const CANDIDATES_MAX: usize = 8;

impl Credential {
    /// The candidates to try, in order: an empty or over-long value is no key, one that is given
    /// twice is tried once, and more than [`CANDIDATES_MAX`] are no key at all.
    fn candidates(self) -> Vec<String> {
        let found = match self {
            Credential::Key(k) => vec![k],
            Credential::Keys(k) => k,
            Credential::Absent => Vec::new(),
        };
        let mut out: Vec<String> = Vec::new();
        for k in found {
            if k.is_empty() || k.len() > KEY_MAX || out.contains(&k) {
                continue;
            }
            if out.len() == CANDIDATES_MAX {
                return Vec::new();
            }
            out.push(k);
        }
        out
    }
}

type ReadFn = dyn Fn(&HeaderMap, &Uri) -> Credential + Send + Sync;

/// Where a tree's callers put their key. An outside contract fixes this, so the build supplies the
/// function; obop hands what it finds to `Authenticator::resolve_service` and to nothing else. The
/// reader sees only the headers and the URI.
#[derive(Clone)]
pub struct KeyReader {
    label: String,
    /// The request headers it reads, lower case; a browser route allows them.
    headers: Vec<String>,
    /// It reads the URI, so the key reaches whatever logs the URL (the tree must say so).
    in_url: bool,
    /// The query parameters that may hold a key, for `query`: a tree's error shape is never told
    /// their values.
    url_params: Vec<String>,
    /// A reader of its own reads the URI, so obop cannot know where in it a key is: the shape is
    /// told no value of the path or the query at all (Q218).
    url_unknown: bool,
    /// How many readers an [`KeyReader::in_order`] reader was made of; 1 for every other reader.
    places: usize,
    read: Arc<ReadFn>,
}

/// A key is at most this long; a longer value is no key and is never hashed.
const KEY_MAX: usize = 512;

fn one_value<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut all = h.get_all(name).iter();
    let first = all.next()?;
    if all.next().is_some() {
        return None;
    }
    first.to_str().ok()
}

fn key_of(text: &str) -> Credential {
    let t = text.trim();
    if t.is_empty() || t.len() > KEY_MAX || t.chars().any(|c| c.is_whitespace() || c.is_control()) {
        Credential::Absent
    } else {
        Credential::Key(t.to_string())
    }
}

impl KeyReader {
    /// `Authorization: Bearer <key>`: the default.
    pub fn bearer() -> Self {
        Self::header_with_scheme("authorization", "Bearer")
    }

    /// The whole value of a header is the key (`X-Api-Key: <key>`).
    pub fn header(name: &str) -> Self {
        let n = name.to_ascii_lowercase();
        let read_name = n.clone();
        Self {
            label: format!("header {n}"),
            headers: vec![n],
            in_url: false,
            url_params: Vec::new(),
            url_unknown: false,
            places: 1,
            read: Arc::new(move |h, _| one_value(h, &read_name).map_or(Credential::Absent, key_of)),
        }
    }

    /// A header whose value is `<scheme> <key>`; the scheme is matched without regard to case.
    pub fn header_with_scheme(name: &str, scheme: &str) -> Self {
        let n = name.to_ascii_lowercase();
        let read_name = n.clone();
        let scheme = scheme.to_ascii_lowercase();
        Self {
            label: format!("header {n} ({scheme})"),
            headers: vec![n],
            in_url: false,
            url_params: Vec::new(),
            url_unknown: false,
            places: 1,
            read: Arc::new(move |h, _| {
                let Some(v) = one_value(h, &read_name) else {
                    return Credential::Absent;
                };
                match v.split_once(' ') {
                    Some((s, rest)) if s.to_ascii_lowercase() == scheme => key_of(rest),
                    _ => Credential::Absent,
                }
            }),
        }
    }

    /// A query parameter. A key in a URL reaches proxy logs, so the tree that uses this reader
    /// must say `key_in_url` (Decision 14) or the start is refused.
    pub fn query(param: &str) -> Self {
        let p = param.to_string();
        Self {
            label: format!("query parameter {p}"),
            headers: Vec::new(),
            in_url: true,
            url_params: vec![p.clone()],
            url_unknown: false,
            places: 1,
            read: Arc::new(move |_, uri| {
                let Ok(q) = axum::extract::Query::<Vec<(String, String)>>::try_from_uri(uri) else {
                    return Credential::Absent;
                };
                let mut hits = q.0.iter().filter(|(k, _)| *k == p);
                match (hits.next(), hits.next()) {
                    (Some((_, v)), None) => key_of(v),
                    _ => Credential::Absent,
                }
            }),
        }
    }

    /// Any other place. `headers` are the request headers the function reads (a browser route
    /// allows them), `in_url` says that it reads the URI.
    pub fn custom(
        label: &str,
        headers: &[&str],
        in_url: bool,
        read: impl Fn(&HeaderMap, &Uri) -> Credential + Send + Sync + 'static,
    ) -> Self {
        Self {
            label: label.to_string(),
            headers: headers.iter().map(|h| h.to_ascii_lowercase()).collect(),
            in_url,
            url_params: Vec::new(),
            url_unknown: in_url,
            places: 1,
            read: Arc::new(read),
        }
    }

    /// Several places, tried in this order (D102 Decision 14). What each reader of `readers` finds
    /// is a candidate, in the order given; a place that holds nothing usable (or holds two values)
    /// adds none and does not stop the places after it. The request headers a browser may send and
    /// the answer varies on are those of every place, and the reader reads the URL when one of them
    /// does (the tree then says `key_in_url`). No place at all, or more than [`CANDIDATES_MAX`],
    /// stops the start.
    pub fn in_order(readers: impl IntoIterator<Item = KeyReader>) -> Self {
        let readers: Vec<KeyReader> = readers.into_iter().collect();
        let mut headers: Vec<String> = Vec::new();
        let mut url_params: Vec<String> = Vec::new();
        for r in &readers {
            for h in &r.headers {
                if !headers.contains(h) {
                    headers.push(h.clone());
                }
            }
            for p in &r.url_params {
                if !url_params.contains(p) {
                    url_params.push(p.clone());
                }
            }
        }
        let labels: Vec<&str> = readers.iter().map(|r| r.label.as_str()).collect();
        Self {
            label: format!("in order: {}", labels.join(", ")),
            headers,
            in_url: readers.iter().any(|r| r.in_url),
            url_params,
            url_unknown: readers.iter().any(|r| r.url_unknown),
            places: readers.iter().map(|r| r.places).sum(),
            read: Arc::new(move |h, uri| {
                let mut found = Vec::new();
                for r in &readers {
                    match r.read(h, uri) {
                        Credential::Key(k) => found.push(k),
                        Credential::Keys(k) => found.extend(k),
                        Credential::Absent => {}
                    }
                }
                if found.is_empty() {
                    Credential::Absent
                } else {
                    Credential::Keys(found)
                }
            }),
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn reads_url(&self) -> bool {
        self.in_url
    }

    pub fn read(&self, h: &HeaderMap, uri: &Uri) -> Credential {
        (self.read)(h, uri)
    }
}

impl Default for KeyReader {
    fn default() -> Self {
        Self::bearer()
    }
}

impl std::fmt::Debug for KeyReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "KeyReader({})", self.label)
    }
}

// ---- the tree's own error shape (Decision 14, Q217, Q218) ----------------------------------

/// Why a route refused a request. A tree's [`ErrorShape`] sees this and answers in the shape of
/// the contract it keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RefusalKind {
    /// No key the reader can use: none, a place that holds two, or more candidates than
    /// [`CANDIDATES_MAX`] (obop: 401, no body).
    NoKey,
    /// A key that nobody holds, or one that ended or was revoked (obop: 401, no body).
    UnknownKey,
    /// A key of another contract, or a core key (obop: 403 `service_account`).
    WrongContract,
    /// The account's calls a minute, the route's own rate, a rate the command keeps, or the limit
    /// of an open route per address and day (obop: 429 with `Retry-After`).
    RateLimited,
    /// The account may not call the route or its command (obop: 404 `not_found`, the answer of the
    /// command route for a command the caller may not see), or the route does not forward a write
    /// (obop: 403 `relay_writes_off`).
    Forbidden,
    /// The route could not read the request (a path part, a query parameter, a header or the body
    /// is not what the route reads), or the path of a forwarded call is not one obop sends (obop:
    /// 400 `bad_request`).
    BadRequest,
    /// The body is larger than the route reads (obop: 413 `payload_too_large`).
    TooLarge,
    /// The body of a forwarded call did not arrive in time (obop: 408 `request_timeout`).
    Timeout,
    /// The record the command was asked for does not exist, or the account may not see it (obop:
    /// 400 `record_not_found`, as on every surface); or the file a binary route serves does not
    /// exist or may not be read by the account, or is not public on an open route (obop: 404
    /// `blob_not_found`).
    NotFound,
    /// Any other refusal of the command (a value it does not take, a version that changed, a
    /// state it cannot leave): obop's status and code are those of the command route.
    CommandRefused,
    /// A path under the tree that no route has (obop: 404 `not_found`).
    NoRoute,
    /// A method the route does not answer (obop: 405 `method_not_allowed`, with `Allow`).
    MethodNotAllowed,
    /// The upstream service did not answer, timed out, redirected or answered too much (obop: 502
    /// or 504 `upstream_*`).
    Upstream,
    /// The breaker is open, too many forwarded calls are on their way, or the store did not
    /// answer (obop: 503 with `Retry-After`).
    Unavailable,
    /// The command answered in a shape the route does not render (obop: 500 `route_shape`).
    Internal,
}

impl RefusalKind {
    /// Every kind, in the order above.
    pub const ALL: [RefusalKind; 15] = [
        RefusalKind::NoKey,
        RefusalKind::UnknownKey,
        RefusalKind::WrongContract,
        RefusalKind::RateLimited,
        RefusalKind::Forbidden,
        RefusalKind::BadRequest,
        RefusalKind::TooLarge,
        RefusalKind::Timeout,
        RefusalKind::NotFound,
        RefusalKind::CommandRefused,
        RefusalKind::NoRoute,
        RefusalKind::MethodNotAllowed,
        RefusalKind::Upstream,
        RefusalKind::Unavailable,
        RefusalKind::Internal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            RefusalKind::NoKey => "no_key",
            RefusalKind::UnknownKey => "unknown_key",
            RefusalKind::WrongContract => "wrong_contract",
            RefusalKind::RateLimited => "rate_limited",
            RefusalKind::Forbidden => "forbidden",
            RefusalKind::BadRequest => "bad_request",
            RefusalKind::TooLarge => "too_large",
            RefusalKind::Timeout => "timeout",
            RefusalKind::NotFound => "not_found",
            RefusalKind::CommandRefused => "command_refused",
            RefusalKind::NoRoute => "no_route",
            RefusalKind::MethodNotAllowed => "method_not_allowed",
            RefusalKind::Upstream => "upstream",
            RefusalKind::Unavailable => "unavailable",
            RefusalKind::Internal => "internal",
        }
    }
}

/// One refusal, as a tree's [`ErrorShape`] sees it: the kind, the status and the code word obop
/// would answer, a message obop wrote, the route that refused and the values of the route's own
/// path and query inputs (Q218). It never holds the key, a header value or the body, nor the
/// command's own text (which can quote the body). A message that names a part of the request names
/// it as the route declares it ("the query parameter limit"), never its value.
///
/// More may be told later, so it is `non_exhaustive`: a test of a shape builds one with
/// [`Refusal::new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Refusal<'a> {
    pub kind: RefusalKind,
    /// The status obop's own answer has.
    pub status: u16,
    /// obop's code word (`service_account`, `record_not_found`, `upstream_timeout`, ...);
    /// `unauthorized` for the two kinds whose own answer has no body.
    pub code: &'a str,
    pub message: &'a str,
    /// The id of the route that refused (the fallback's id for a path the fallback serves);
    /// `None` for the tree's own 404 and 405, which belong to no route.
    pub route: Option<&'a str>,
    /// The values of the path parts the route binds, by the name the route declares, as the
    /// request gave them.
    pub path: &'a [(String, String)],
    /// The values of the query parameters the route binds, by name, as the request gave them (a
    /// parameter given twice is left out). The parameter that holds the key is never here, and a
    /// tree whose reader of its own reads the URI is told no path or query value at all.
    pub query: &'a [(String, String)],
}

impl<'a> Refusal<'a> {
    /// A refusal with no route and no values of the request.
    pub fn new(kind: RefusalKind, status: u16, code: &'a str, message: &'a str) -> Self {
        Self {
            kind,
            status,
            code,
            message,
            route: None,
            path: &[],
            query: &[],
        }
    }

    /// The same refusal, of the route `id`, with the values of its path and query inputs.
    pub fn of_route(
        mut self,
        id: &'a str,
        path: &'a [(String, String)],
        query: &'a [(String, String)],
    ) -> Self {
        self.route = Some(id);
        self.path = path;
        self.query = query;
        self
    }

    /// The value of the path part `name`, if the route binds it.
    pub fn path_value(&self, name: &str) -> Option<&'a str> {
        self.path
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// The value of the query parameter `name`, if the route binds it and the request gave it once.
    pub fn query_value(&self, name: &str) -> Option<&'a str> {
        self.query
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// The answer an [`ErrorShape`] gives for a refusal: the status, the `Content-Type` and the body.
/// obop keeps the headers of its own answer that are not about the body (`Retry-After`, `Allow`,
/// `ETag`, `X-Obop-*`) and adds the route's (`X-Obop-Contract`, `Cache-Control: no-store`,
/// `Vary`, cross-origin) as for every answer.
///
/// `non_exhaustive`, like [`Refusal`]: a build makes one with [`Shaped::new`] or [`Shaped::json`], so
/// that a field (the headers Q217 names as the alternative) can be added without breaking it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Shaped {
    /// 200 to 599, but not 204, 205 or 304 (they have no body).
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

impl Shaped {
    pub fn new(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            content_type: content_type.to_string(),
            body: body.into(),
        }
    }

    /// A JSON body (`application/json`).
    pub fn json(status: u16, body: &J) -> Self {
        Self::new(status, "application/json", body.to_string())
    }

    fn checked(&self) -> Option<(StatusCode, HeaderValue)> {
        let status = StatusCode::from_u16(self.status).ok()?;
        if !(200..=599).contains(&self.status) || matches!(self.status, 204 | 205 | 304) {
            return None;
        }
        let ct = HeaderValue::from_str(&self.content_type).ok()?;
        (!self.content_type.trim().is_empty()).then_some((status, ct))
    }
}

type ShapeFn = dyn Fn(&Refusal<'_>) -> Shaped + Send + Sync;

/// How a tree answers its refusals, when its contract fixes an error body of its own (D102
/// Decision 14). The build supplies it beside the key reader. It shapes every refusal of the
/// tree's routes, its own 404 and 405 and obop's 502, 503 and 504 of a forwarded call; it never
/// touches an answer of the upstream service, which is already the contract's. Without one, a
/// tree answers in obop's own shape, as before.
#[derive(Clone)]
pub struct ErrorShape {
    label: String,
    shape: Arc<ShapeFn>,
}

impl ErrorShape {
    pub fn new(
        label: &str,
        shape: impl Fn(&Refusal<'_>) -> Shaped + Send + Sync + 'static,
    ) -> Self {
        Self {
            label: label.to_string(),
            shape: Arc::new(shape),
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn shape(&self, r: &Refusal<'_>) -> Shaped {
        (self.shape)(r)
    }
}

impl std::fmt::Debug for ErrorShape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ErrorShape({})", self.label)
    }
}

/// The mark obop puts on an answer that is its own refusal under a tree: what the shape function
/// is told. An answer without it (a success, an answer of the upstream service) is never shaped.
#[derive(Debug, Clone)]
pub(crate) struct Refused {
    kind: RefusalKind,
    code: &'static str,
    message: String,
}

/// What a shape is told about the request beside the refusal: the route and the values of its
/// path and query inputs (`shape_inputs`).
#[derive(Clone, Debug, Default)]
pub(crate) struct Asked {
    pub(crate) route: Option<String>,
    pub(crate) path: Vec<(String, String)>,
    pub(crate) query: Vec<(String, String)>,
}

/// The shape of the tree an answer belongs to and what it is told, so that the layer that answers
/// a storage fault (`ops::storage_faults`) answers in it too.
#[derive(Clone)]
pub(crate) struct ShapeOf(pub(crate) ErrorShape, pub(crate) Asked);

/// True when the answer is a refusal of obop's, also one a shape answered with a 2xx or a 3xx: the
/// layer of storage faults counts it as an answer that failed (D74).
pub(crate) fn is_refusal(resp: &Response) -> bool {
    resp.status().as_u16() >= 400 || resp.extensions().get::<Refused>().is_some()
}

/// Mark `r` as obop's own refusal of `kind`.
pub(crate) fn refused(
    mut r: Response,
    kind: RefusalKind,
    code: &'static str,
    message: impl Into<String>,
) -> Response {
    r.extensions_mut().insert(Refused {
        kind,
        code,
        message: message.into(),
    });
    r
}

/// The same answer in the tree's shape, when it is a marked refusal and the tree has a shape. A
/// shape that gives a status or a content type that cannot be sent leaves obop's own answer, and
/// the log says so (without the refusal's text).
pub(crate) fn apply_shape(resp: Response, shape: &ErrorShape, asked: &Asked) -> Response {
    let Some(r) = resp.extensions().get::<Refused>().cloned() else {
        return resp;
    };
    let mut told = Refusal::new(r.kind, resp.status().as_u16(), r.code, &r.message);
    told.route = asked.route.as_deref();
    told.path = &asked.path;
    told.query = &asked.query;
    let out = shape.shape(&told);
    let Some((status, ct)) = out.checked() else {
        super::log_line(&format!(
            "route error shape {:?} gave a status or a content type that cannot be sent for {}; obop's own answer was sent",
            shape.label(),
            r.kind.as_str()
        ));
        return resp;
    };
    let (mut parts, _) = resp.into_parts();
    parts.status = status;
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.insert(header::CONTENT_TYPE, ct);
    Response::from_parts(parts, Body::from(out.body))
}

/// An answer of the tree that belongs to no route (its 404 and 405, and the fallback's own 404 and
/// 503): in the tree's shape, if it has one, and then never stored by a cache, whatever status the
/// shape gives. Without a shape it is obop's answer as before.
fn bare(tree: &RouteTree, resp: Response) -> Response {
    bare_with(tree, tree.literal.as_ref(), resp)
}

/// [`bare`] with the literal list that the answer carries: the tree's for its own 404, and for the
/// 405 of a path the list of the routes at that path (see `list_at`).
fn bare_with(tree: &RouteTree, literal: Option<&Literal>, mut resp: Response) -> Response {
    // The literal headers (Decision 20) are on these answers too, and then the default `no-store`
    // below is not added: the list says everything.
    if let Some(l) = literal {
        l.apply(resp.headers_mut());
    }
    match &tree.errors {
        Some(s) => {
            let asked = Asked::default();
            let mut r = apply_shape(resp, s, &asked);
            r.extensions_mut().insert(ShapeOf(s.clone(), asked));
            if literal.is_none() && !r.headers().contains_key(header::CACHE_CONTROL) {
                r.headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            }
            r
        }
        None => resp,
    }
}

/// The 503 that the layer of storage faults puts in place of an answer under a tree, in the tree's
/// shape (`ops::replacement`).
pub(crate) fn shape_fault(r: Response, original: &Response, code: &'static str) -> Response {
    match original.extensions().get::<ShapeOf>() {
        Some(s) => apply_shape(
            refused(
                r,
                RefusalKind::Unavailable,
                code,
                "the server is busy, try again",
            ),
            &s.0,
            &s.1,
        ),
        None => r,
    }
}

/// Where an input of the command comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// A `{param}` of the path.
    Path(String),
    /// A query parameter (the first one of that name; a name given twice is refused).
    Query(String),
    /// A field of the JSON body.
    Body(String),
    /// A request header; it must be in the route's `request_headers`.
    Header(String),
    /// A value the route fixes (a limit, a filter): the caller cannot change it.
    Fixed(J),
}

/// How text from the path, the query or a header becomes the input's value. A field of the body
/// keeps its JSON type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Int,
    Bool,
}

/// One input of the command and the part of the request that fills it.
#[derive(Debug, Clone, PartialEq)]
pub struct Bind {
    pub input: String,
    pub from: Source,
    pub kind: Kind,
    pub required: bool,
    pub default: Option<J>,
}

impl Bind {
    fn new(input: &str, from: Source, required: bool) -> Self {
        Self {
            input: input.to_string(),
            from,
            kind: Kind::Text,
            required,
            default: None,
        }
    }

    /// A segment of the path (always present).
    pub fn path(input: &str, param: &str) -> Self {
        Self::new(input, Source::Path(param.to_string()), true)
    }

    /// A query parameter (optional).
    pub fn query(input: &str, name: &str) -> Self {
        Self::new(input, Source::Query(name.to_string()), false)
    }

    /// A field of the JSON body (optional).
    pub fn body(input: &str, field: &str) -> Self {
        Self::new(input, Source::Body(field.to_string()), false)
    }

    /// A request header (optional).
    pub fn header(input: &str, name: &str) -> Self {
        Self::new(input, Source::Header(name.to_ascii_lowercase()), false)
    }

    /// A value of the route's own.
    pub fn fixed(input: &str, value: J) -> Self {
        Self::new(input, Source::Fixed(value), false)
    }

    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }

    pub fn int(mut self) -> Self {
        self.kind = Kind::Int;
        self
    }

    pub fn flag(mut self) -> Self {
        self.kind = Kind::Bool;
        self
    }

    /// The value when the request has none (not with `required`).
    pub fn default_to(mut self, value: J) -> Self {
        self.default = Some(value);
        self
    }
}

/// One field of an answer: the name the caller sees and the field of the command's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Out {
    pub name: String,
    pub field: String,
}

impl Out {
    pub fn new(name: &str, field: &str) -> Self {
        Self {
            name: name.to_string(),
            field: field.to_string(),
        }
    }

    /// The caller sees the field under its own name.
    pub fn same(field: &str) -> Self {
        Self::new(field, field)
    }
}

/// What goes back to the caller. It reshapes what the command's output model already shaped (what
/// the principal may not read is already left out) and cannot add a field the command did not
/// return: a field of the answer that is absent is `null`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Render {
    /// The answer is one record: an object with these fields.
    Record(Vec<Out>),
    /// The answer is a list (`list`) or `{rows, total}` (`search`): an array of objects with these
    /// fields; with `wrap` the array is the value of that key of an object, and with `total` (and
    /// `wrap`) the total of a `search` is the value of that key beside it. `carry` (with `wrap`
    /// and a search) passes on keys of the search's answer beside the rows, under the caller's
    /// names: `next` (the cursor of the next page, `null` on the last page or when the search
    /// does not page by key), `next_since` (`null` when the answer has none) and
    /// `total_is_estimate` (`false` when the total is exact). A total that the search only
    /// estimated is never passed on as an exact number: when the route does not carry
    /// `total_is_estimate`, the `total` key of such an answer is `null`, as it is for a search
    /// that counts nothing.
    Rows {
        fields: Vec<Out>,
        wrap: Option<String>,
        total: Option<String>,
        carry: Vec<Out>,
    },
    /// The command's answer as the command shaped it, in the JSON of the REST surface.
    Raw,
    /// No body (204 unless the route says another status).
    Empty,
    /// The command answers as a document (`obop_commands::document`: a map of `status`, `body`,
    /// and optionally `content_type` and `headers`) and the route sends it as it is (D102
    /// Decision 19): the status the command chose, the body text byte for byte, the headers it
    /// named under the policy of `obop_commands::document::refused_header`. `ok_status` and the
    /// fields of the other renders do not apply. A command that answers anything else is a 500
    /// `route_shape`. With `Route::on_error`, the command's refusals can have a chosen status
    /// and body too.
    Document,
}

/// Who a route answers to (D102 Decision 16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// A service key of the route's contract, read by the tree's key reader. The default.
    Service,
    /// Nobody in particular (`auth = none`): no key is read and no principal exists. Only a binary
    /// route addressed by a hash may be open, and it serves only a blob that is public.
    Open,
}

/// Where a binary route finds the file it serves (D102 Decision 16).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobFrom {
    /// The path part of this name is the blob's own id (64 lower case hexadecimal digits, the
    /// SHA-256 of the stored bytes): the content is addressed by a hash in the path.
    Hash(String),
    /// This field of the answer of the route's command holds the blob's id: the file of a record.
    /// The same address can come to hold another file, so it is not addressed by a hash.
    Field(String),
}

/// One route of a tree.
#[derive(Debug, Clone)]
pub struct Route {
    /// Unique across the instance; it is the label of the use of a key in the security log and of
    /// the counters.
    pub id: String,
    /// `name@major`, sent back in `X-Obop-Contract`; a key of this contract may call the route.
    pub contract: String,
    pub verbs: Vec<Verb>,
    /// Below the tree's prefix: `/notices`, `/notices/{id}`. Static segments and whole-segment
    /// parameters only.
    pub path: String,
    /// `model.command`.
    pub command: String,
    pub bind: Vec<Bind>,
    pub render: Render,
    /// The group the account must hold for this route (a group some module declares). The
    /// command's own group is checked as well, by the dispatcher.
    pub group: String,
    /// `None` takes the tree's mode.
    pub cors: Option<CorsMode>,
    /// The headers of this route as the build wrote them (Decision 20), in place of the generated
    /// ones and in place of the tree's literal headers. `None` takes the tree's. Not with `cors`,
    /// and not with `cache` (put `cache-control` in the list).
    pub literal: Option<Literal>,
    /// Request headers a browser may send besides the ones the key reader reads and
    /// `content-type`, `accept` and `accept-language`, and the ones a `Header` bind reads.
    pub request_headers: Vec<String>,
    /// This route's own key reader, in place of the tree's (D102 Decision 14); `None` takes the
    /// tree's. What follows from a reader follows from this one on this route: where the key is
    /// read, the headers a browser may send and a forwarded call carries, and `Vary`.
    pub reader: Option<KeyReader>,
    /// The `Cache-Control` of the answer; `no-store` when absent.
    pub cache: Option<String>,
    pub body_limit: usize,
    /// Calls a minute for one account on this route (on top of the account's own limit).
    pub rate_per_minute: Option<u32>,
    /// The status of a success; 200, or 204 with `Render::Empty`.
    pub ok_status: Option<u16>,
    /// Set when an upstream service can answer the route (D102 R3). The tree then needs an
    /// upstream service.
    pub pass: Option<Pass>,
    /// Who the route answers to (D102 R4). `Open` routes read no key and have no group.
    pub access: Access,
    /// Set when the route serves a stored file and not the answer of a command (D102 R4).
    pub blob: Option<BlobFrom>,
    /// The calls one address may make to an open route in a UTC day. It counts only when the server
    /// runs with `--trust-proxy`; `None` is no limit, which `obop routes status` names.
    pub open_limit_per_day: Option<u32>,
    /// What a refusal of the command is answered, by the code that starts its text (D102
    /// Decision 19). Only with `Render::Document`.
    pub errors: Vec<ErrorMap>,
}

impl Route {
    pub fn new(
        id: &str,
        contract: &str,
        verb: Verb,
        path: &str,
        command: &str,
        group: &str,
    ) -> Self {
        Self {
            id: id.to_string(),
            contract: contract.to_string(),
            verbs: vec![verb],
            path: path.to_string(),
            command: command.to_string(),
            bind: Vec::new(),
            render: Render::Raw,
            group: group.to_string(),
            cors: None,
            literal: None,
            request_headers: Vec::new(),
            reader: None,
            cache: None,
            body_limit: BODY_LIMIT_DEFAULT,
            rate_per_minute: None,
            ok_status: None,
            pass: None,
            access: Access::Service,
            blob: None,
            open_limit_per_day: None,
            errors: Vec::new(),
        }
    }

    /// A route that serves the stored file whose id (the hash of its bytes) is the path part
    /// `param`, to an account that holds `group`. The file is read as the account reads any file:
    /// the model's group, the field's group and the row rules of a record that holds it decide, and
    /// a file the account may not read is a 404. GET and HEAD only.
    pub fn blob_by_hash(id: &str, contract: &str, path: &str, param: &str, group: &str) -> Self {
        let mut r = Self::new(id, contract, Verb::Get, path, "none.none", group);
        r.blob = Some(BlobFrom::Hash(param.to_string()));
        r
    }

    /// A route that serves the file one field of a record holds: `command` (a `get`, bound with
    /// `bind`) answers the record and `field` of it holds the file's id. The file is read as the
    /// account reads any file, and the command's own checks apply too. Not addressed by a hash, so
    /// the answer is never given a shared cache's header.
    pub fn blob_of_field(
        id: &str,
        contract: &str,
        path: &str,
        command: &str,
        group: &str,
        field: &str,
    ) -> Self {
        let mut r = Self::new(id, contract, Verb::Get, path, command, group);
        r.blob = Some(BlobFrom::Field(field.to_string()));
        r
    }

    /// Answer anybody, with no key (`auth = none`). Only a route made with `blob_by_hash` may be
    /// open, and it then serves only a blob that a published record holds through a public field,
    /// as the public site's pictures. The route's group is not used.
    pub fn open(mut self) -> Self {
        self.access = Access::Open;
        self
    }

    /// Calls one address may make to an open route in a UTC day; over it the route answers 429 with
    /// `Retry-After`. It counts only when the server runs with `--trust-proxy` (so that the address
    /// can be believed) and keeps the address hashed, never as it is.
    pub fn open_limit_per_day(mut self, n: u32) -> Self {
        self.open_limit_per_day = Some(n);
        self
    }

    /// Let the tree's upstream service answer this route when its owner is `upstream` (D102 R3).
    /// `start` is who answers until an operator flips it. Until then the route is the command, as
    /// before. The key of a forwarded call is not checked here: the upstream service judges it.
    pub fn pass_through(mut self, start: Owner) -> Self {
        let relay = self.pass.is_some_and(|p| p.relay_writes);
        self.pass = Some(Pass {
            start,
            relay_writes: relay,
        });
        self
    }

    /// Forward a method other than GET and HEAD to the upstream service for this route. Off unless
    /// said, because a forwarded write is never undone and never retried (Q147).
    pub fn relay_writes(mut self) -> Self {
        let p = self.pass.get_or_insert(Pass {
            start: Owner::Local,
            relay_writes: false,
        });
        p.relay_writes = true;
        self
    }

    pub fn also(mut self, verb: Verb) -> Self {
        self.verbs.push(verb);
        self
    }

    pub fn bind(mut self, b: Bind) -> Self {
        self.bind.push(b);
        self
    }

    pub fn render(mut self, r: Render) -> Self {
        self.render = r;
        self
    }

    pub fn cors(mut self, mode: CorsMode) -> Self {
        self.cors = Some(mode);
        self
    }

    /// Send exactly these headers, and none of the generated ones, on every answer of this route,
    /// and answer a preflight as the list says (D102 Decision 20). An empty `Literal::new()` is the
    /// way to switch the cross-origin and cache headers off for one route of a tree that has a
    /// literal policy of its own.
    pub fn literal(mut self, l: Literal) -> Self {
        self.literal = Some(l);
        self
    }

    pub fn allow_header(mut self, name: &str) -> Self {
        self.request_headers.push(name.to_ascii_lowercase());
        self
    }

    /// Read the key of this route with `r` and not with the tree's reader. A reader that reads the
    /// URL needs `key_in_url` on the tree.
    pub fn reader(mut self, r: KeyReader) -> Self {
        self.reader = Some(r);
        self
    }

    pub fn cache(mut self, value: &str) -> Self {
        self.cache = Some(value.to_string());
        self
    }

    pub fn body_limit(mut self, bytes: usize) -> Self {
        self.body_limit = bytes;
        self
    }

    pub fn rate_per_minute(mut self, n: u32) -> Self {
        self.rate_per_minute = Some(n);
        self
    }

    pub fn ok_status(mut self, status: u16) -> Self {
        self.ok_status = Some(status);
        self
    }

    /// Answer a refusal of the command in a way the route chooses (needs `Render::Document`).
    pub fn on_error(mut self, map: ErrorMap) -> Self {
        self.errors.push(map);
        self
    }

    fn status(&self) -> StatusCode {
        let default = if self.render == Render::Empty {
            204
        } else {
            200
        };
        StatusCode::from_u16(self.ok_status.unwrap_or(default)).unwrap_or(StatusCode::OK)
    }
}

/// The routes one module serves under one prefix.
#[derive(Debug, Clone)]
pub struct RouteTree {
    /// The id of the module that owns the tree.
    pub module: String,
    /// One path segment: `/api/<prefix>/` is where the routes are served.
    pub prefix: String,
    pub reader: KeyReader,
    /// The reader reads the URI (a key in a URL); the tree says so to be accepted.
    pub key_in_url: bool,
    /// The mode of a route that does not say its own.
    pub cors: CorsMode,
    /// The headers of every route of the tree that has none of its own, as the build wrote them
    /// (Decision 20). When set, it is used in place of `cors` for those routes.
    pub literal: Option<Literal>,
    /// Whether the answers of the tree's routes carry `X-Obop-Contract` and `X-Obop-Served-By`.
    /// True unless the build turns it off (Decision 20).
    pub obop_headers: bool,
    pub routes: Vec<Route>,
    /// The one upstream service that routes (and the fallback) of this tree can be handed to.
    pub upstream: Option<Upstream>,
    /// How the tree answers its refusals; `None` is obop's own JSON shape and status.
    pub errors: Option<ErrorShape>,
}

impl RouteTree {
    pub fn new(module: &str, prefix: &str) -> Self {
        Self {
            module: module.to_string(),
            prefix: prefix.to_string(),
            reader: KeyReader::bearer(),
            key_in_url: false,
            cors: CorsMode::None,
            literal: None,
            obop_headers: true,
            routes: Vec::new(),
            upstream: None,
            errors: None,
        }
    }

    /// Answer every refusal of the tree in the contract's own shape (Q217).
    pub fn error_shape(mut self, shape: ErrorShape) -> Self {
        self.errors = Some(shape);
        self
    }

    /// The upstream service the pass-through forwards to (D102 R3).
    pub fn upstream(mut self, up: Upstream) -> Self {
        self.upstream = Some(up);
        self
    }

    /// The module that owns the tree.
    pub fn module(mut self, module: &str) -> Self {
        self.module = module.to_string();
        self
    }

    pub fn prefix(mut self, prefix: &str) -> Self {
        self.prefix = prefix.to_string();
        self
    }

    pub fn reader(mut self, r: KeyReader) -> Self {
        self.reader = r;
        self
    }

    pub fn key_in_url(mut self) -> Self {
        self.key_in_url = true;
        self
    }

    pub fn cors(mut self, mode: CorsMode) -> Self {
        self.cors = mode;
        self
    }

    /// Send exactly these headers on every answer of the tree's routes (those that have no
    /// `cors` or `literal` of their own), and none of the generated ones (D102 Decision 20).
    pub fn literal(mut self, l: Literal) -> Self {
        self.literal = Some(l);
        self
    }

    /// Say whether the answers of this tree carry `X-Obop-Contract` and `X-Obop-Served-By`; they do
    /// unless it is turned off (an outside contract may fix its headers to the byte, Decision 20).
    /// The 503 of a storage fault keeps the headers D74 names for it, `X-Obop-Applied` among them.
    pub fn obop_headers(mut self, on: bool) -> Self {
        self.obop_headers = on;
        self
    }

    pub fn route(mut self, r: Route) -> Self {
        self.routes.push(r);
        self
    }

    /// The generated cross-origin mode of `r`. A route with a literal policy has none: it is
    /// `None` here, and its preflight is the literal one or a refusal.
    fn mode_of(&self, r: &Route) -> CorsMode {
        if self.literal_of(r).is_some() {
            return CorsMode::None;
        }
        r.cors.unwrap_or(self.cors)
    }

    /// The literal headers that apply to `r`: its own, else the tree's unless the route chose a
    /// generated mode of its own.
    pub(crate) fn literal_of<'a>(&'a self, r: &'a Route) -> Option<&'a Literal> {
        match (&r.literal, r.cors) {
            (Some(l), _) => Some(l),
            (None, Some(_)) => None,
            (None, None) => self.literal.as_ref(),
        }
    }

    /// The reader of `r`: its own, or the tree's.
    fn reader_of<'a>(&'a self, r: &'a Route) -> &'a KeyReader {
        r.reader.as_ref().unwrap_or(&self.reader)
    }

    /// The request headers a browser may send to `r`, lower case.
    pub(crate) fn allowed_headers(&self, r: &Route) -> Vec<String> {
        let mut v: Vec<String> = ["content-type", "accept", "accept-language"]
            .into_iter()
            .map(String::from)
            .chain(self.reader_of(r).headers.iter().cloned())
            .chain(r.request_headers.iter().cloned())
            .chain(r.bind.iter().filter_map(|b| match &b.from {
                Source::Header(h) => Some(h.clone()),
                _ => None,
            }))
            .collect();
        v.sort();
        v.dedup();
        v
    }
}

// ---- validation ----------------------------------------------------------------------------

fn prefix_ok(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 32
        && p.starts_with(|c: char| c.is_ascii_lowercase())
        && p.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

fn id_ok(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 64
        && p.starts_with(|c: char| c.is_ascii_lowercase())
        && p.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

pub(crate) fn contract_ok(c: &str) -> bool {
    let Some((name, major)) = c.split_once('@') else {
        return false;
    };
    !name.is_empty()
        && name.len() <= 32
        && name.starts_with(|ch: char| ch.is_ascii_lowercase())
        && name.chars().all(|ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '.' | '_' | '-')
        })
        && (1..=4).contains(&major.len())
        && major.chars().all(|ch| ch.is_ascii_digit())
}

fn name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The pieces of a path pattern: `Ok(segments)` with `Err(name)` for a parameter.
fn segments(path: &str) -> Result<Vec<Result<&str, &str>>, String> {
    if !path.starts_with('/') {
        return Err("a path starts with /".into());
    }
    if path == "/" {
        return Ok(Vec::new());
    }
    if path.ends_with('/') {
        return Err("a path does not end with /".into());
    }
    let mut out = Vec::new();
    for seg in path[1..].split('/') {
        if seg.is_empty() {
            return Err("a path has no empty segment".into());
        }
        if let Some(inner) = seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            if inner.starts_with('*')
                || !name_ok(inner)
                || inner.starts_with(|c: char| c.is_ascii_digit())
            {
                return Err(format!(
                    "{seg:?} is not a parameter: write {{name}} for one whole segment"
                ));
            }
            out.push(Err(inner));
        } else if seg.contains(['{', '}', '*', '?', '#', '%', ':'])
            || !seg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '~' | '-'))
        {
            return Err(format!(
                "{seg:?} is not a static segment: letters, digits and . _ ~ - only"
            ));
        } else {
            out.push(Ok(seg));
        }
    }
    Ok(out)
}

const HOP_BY_HOP: [&str; 14] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
    "expect",
    "cookie",
    "set-cookie",
];

pub(crate) fn header_ok(n: &str) -> Result<(), String> {
    if HeaderName::from_bytes(n.as_bytes()).is_err() || n != n.to_ascii_lowercase() {
        return Err(format!("{n:?} is not a header name (lower case)"));
    }
    if HOP_BY_HOP.contains(&n) {
        return Err(format!(
            "{n:?} is a hop-by-hop or connection header (or a cookie), which a route may not take"
        ));
    }
    Ok(())
}

/// Check every tree, once, against the dispatcher the instance runs. A mistake here stops the
/// start: duplicate ids, two routes the router would confuse, a command that does not exist, a
/// group no module declares, a render field the command's model does not have, a header list with a
/// hop-by-hop header.
pub fn validate(trees: &[RouteTree], d: &Dispatcher) -> Result<(), RouteError> {
    let groups: BTreeSet<String> = d.known_groups().into_iter().collect();
    let mut prefixes: BTreeMap<&str, &str> = BTreeMap::new();
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    for t in trees {
        let at = |what: &str| format!("route tree {:?} of module {:?}: {what}", t.prefix, t.module);
        if t.module.is_empty() {
            return bad(at("the module is empty"));
        }
        if !prefix_ok(&t.prefix) {
            return bad(at(
                "a prefix is one path segment of lower case letters, digits, _ and -, starting with a letter, at most 32 characters",
            ));
        }
        if OBOP_FIRST_SEGMENTS.contains(&t.prefix.as_str()) {
            return bad(at(&format!(
                "obop serves this first segment itself ({}); a build cannot take it",
                OBOP_FIRST_SEGMENTS.join(", ")
            )));
        }
        if let Some(other) = prefixes.insert(&t.prefix, &t.module) {
            return bad(at(&format!(
                "the prefix is already held by the module {other:?}; a module may not take another module's prefix"
            )));
        }
        if d.has_model(&t.prefix) || d.model_names().contains(&t.prefix) {
            return bad(at(
                "a model has this name, and the model route /api/{model}/{command} would never be reached for it",
            ));
        }
        if t.reader.in_url && !t.key_in_url {
            return bad(at(&format!(
                "the key reader ({}) reads the URL, so the tree must say key_in_url: a key in a URL reaches proxy logs",
                t.reader.label
            )));
        }
        if let Some(l) = &t.literal {
            l.check()
                .map_err(|e| RouteError(at(&format!("the literal headers: {e}"))))?;
        }
        reader_usable(&t.reader).map_err(|e| RouteError(at(&e)))?;
        // The tree's reader serves the fallback and the preflight of every route, also when each
        // route has a reader of its own, so its header names are checked here, once.
        reader_headers_ok(&t.reader).map_err(|e| RouteError(at(&e)))?;
        if t.routes.is_empty() {
            return bad(at("it has no route"));
        }
        if let Some(u) = &t.upstream {
            u.check()
                .map_err(|e| RouteError(at(&format!("the upstream service: {e}"))))?;
            if u.fallback.is_none() && t.routes.iter().all(|r| r.pass.is_none()) {
                return bad(at(
                    "it has an upstream service and nothing is handed to it: mark a route pass_through or give the upstream service a fallback",
                ));
            }
        }
        let mut shapes: BTreeMap<String, (Vec<Verb>, String, Vec<String>)> = BTreeMap::new();
        for r in &t.routes {
            let at = |what: &str| format!("route {:?} of tree {:?}: {what}", r.id, t.prefix);
            if !id_ok(&r.id) {
                return bad(at(
                    "an id is lower case letters, digits, . _ and -, at most 64",
                ));
            }
            if !ids.insert(&r.id) {
                return bad(at("another route has this id"));
            }
            if !contract_ok(&r.contract) {
                return bad(at(&format!(
                    "{:?} is not a contract: write name@major, for example notices@1",
                    r.contract
                )));
            }
            if r.verbs.is_empty() {
                return bad(at("it has no method"));
            }
            if let Some(p) = &r.pass {
                let writes = r.verbs.iter().any(|v| *v != Verb::Get);
                if t.upstream.is_none() {
                    return bad(at(
                        "it can be handed to an upstream service and the tree has none",
                    ));
                }
                if p.relay_writes && !writes {
                    return bad(at(
                        "relay_writes is set and no method of the route changes records",
                    ));
                }
                if writes && p.start == Owner::Upstream && !p.relay_writes {
                    return bad(at(
                        "it starts with the upstream service and has a method that changes records, which needs relay_writes: a write is forwarded only when the build says so",
                    ));
                }
            }
            let mut vs = r.verbs.clone();
            vs.sort();
            vs.dedup();
            if vs.len() != r.verbs.len() {
                return bad(at("a method is listed twice"));
            }
            let segs = segments(&r.path).map_err(|e| RouteError(at(&e)))?;
            let mut params: Vec<&str> = Vec::new();
            let mut shape = String::new();
            for s in &segs {
                match s {
                    Ok(x) => {
                        shape.push('/');
                        shape.push_str(x);
                    }
                    Err(p) => {
                        if params.contains(p) {
                            return bad(at(&format!("the parameter {{{p}}} is used twice")));
                        }
                        params.push(p);
                        shape.push_str("/{}");
                    }
                }
            }
            if segs.is_empty() {
                shape.push('/');
            }
            // Two routes the router would confuse: the same shape with a method in common, or the
            // same shape with other parameter names (the router refuses that as a conflict).
            if let Some((verbs, other, names)) = shapes.get(&shape) {
                let names_now: Vec<String> = params.iter().map(|p| p.to_string()).collect();
                if verbs.iter().any(|v| vs.contains(v)) {
                    return bad(at(&format!(
                        "the path {:?} is already served for the same method by route {other:?}",
                        r.path
                    )));
                }
                if *names != names_now {
                    return bad(at(&format!(
                        "the path {:?} has other parameter names than route {other:?}, which serves the same path",
                        r.path
                    )));
                }
            }
            let entry = shapes.entry(shape).or_insert((
                Vec::new(),
                r.id.clone(),
                params.iter().map(|p| p.to_string()).collect(),
            ));
            entry.0.extend(vs.iter().copied());
            // A file addressed by its hash calls no command (D102 R4).
            let facts = match r.blob {
                Some(BlobFrom::Hash(_)) => None,
                _ => Some(d.command_facts(&r.command).ok_or_else(|| {
                    RouteError(at(&format!("the command {:?} does not exist", r.command)))
                })?),
            };
            if let Some(facts) = &facts {
                if !facts.rest {
                    return bad(at(&format!(
                        "the command {:?} is not on the REST surface",
                        r.command
                    )));
                }
                if facts.needs_approval {
                    return bad(at(&format!(
                        "the command {:?} needs approval, and nobody could approve for a service (D102 Decision 9)",
                        r.command
                    )));
                }
                if facts.writes && r.verbs.contains(&Verb::Get) {
                    return bad(at(&format!(
                        "the command {:?} changes records, and GET (which also answers HEAD) must not: a link, a prefetch or a key in a URL would write. Use POST, PUT, PATCH or DELETE",
                        r.command
                    )));
                }
            }
            check_access(r, facts.as_ref(), &params).map_err(|e| RouteError(at(&e)))?;
            if r.access == Access::Service && !groups.contains(&r.group) {
                return bad(at(&format!(
                    "the group {:?} is declared by no module (a route names a group of the instance, not * and not a made-up one)",
                    r.group
                )));
            }
            if r.body_limit == 0 || r.body_limit > BODY_LIMIT_MAX {
                return bad(at("the body limit is 1 byte to 16 MiB"));
            }
            if r.rate_per_minute == Some(0) {
                return bad(at(
                    "a rate of 0 calls a minute would close the route; leave it out or remove the route",
                ));
            }
            if let Some(s) = r.ok_status
                && !(200..=299).contains(&s)
            {
                return bad(at("the success status is a 2xx"));
            }
            if r.ok_status == Some(204) && r.render != Render::Empty {
                return bad(at("a 204 has no body: use Render::Empty"));
            }
            document::check_route(r).map_err(|e| RouteError(at(&e)))?;
            // A file addressed by its hash calls no command, so nothing answers as a document.
            let document = facts.as_ref().is_some_and(|f| f.document);
            if r.render == Render::Document && !document {
                return bad(at(&format!(
                    "Render::Document needs a command registered with `register_document` or `register_document_read`, and {:?} is not one",
                    r.command
                )));
            }
            if r.render != Render::Document && document {
                return bad(at(&format!(
                    "the command {:?} answers as a document, so its route is Render::Document (any other render would answer the key set of a document as a record)",
                    r.command
                )));
            }
            if let Some(c) = &r.cache
                && (HeaderValue::from_str(c).is_err() || c.is_empty())
            {
                return bad(at("the cache header is not a valid header value"));
            }
            if let Some(l) = &r.literal {
                if r.cors.is_some() {
                    return bad(at(
                        "it has literal headers and a cross-origin mode: the literal headers say it all, so leave `cors` out",
                    ));
                }
                l.check()
                    .map_err(|e| RouteError(at(&format!("the literal headers: {e}"))))?;
            }
            if r.cache.is_some() && t.literal_of(r).is_some() {
                return bad(at(
                    "it has a literal policy, which sends no header of its own making: put `cache-control` in the literal headers and leave `cache` out",
                ));
            }
            for h in &r.request_headers {
                header_ok(h).map_err(|e| RouteError(at(&e)))?;
            }
            if let Some(own) = &r.reader {
                if own.in_url && !t.key_in_url {
                    return bad(at(&format!(
                        "the key reader of the route ({}) reads the URL, so the tree must say key_in_url: a key in a URL reaches proxy logs",
                        own.label
                    )));
                }
                reader_usable(own).map_err(|e| RouteError(at(&e)))?;
                reader_headers_ok(own).map_err(|e| RouteError(at(&e)))?;
            }
            let has_body = r.verbs.iter().any(|v| v.has_body());
            let mut inputs: BTreeSet<&str> = BTreeSet::new();
            let mut bound_params: BTreeSet<&str> = BTreeSet::new();
            for b in &r.bind {
                if !name_ok(&b.input) {
                    return bad(at(&format!("{:?} is not the name of an input", b.input)));
                }
                if !inputs.insert(&b.input) {
                    return bad(at(&format!("the input {:?} is bound twice", b.input)));
                }
                if b.required && b.default.is_some() {
                    return bad(at(&format!(
                        "the input {:?} is required and has a default",
                        b.input
                    )));
                }
                match &b.from {
                    Source::Path(p) => {
                        if !params.contains(&p.as_str()) {
                            return bad(at(&format!(
                                "the input {:?} reads {{{p}}}, which the path does not have",
                                b.input
                            )));
                        }
                        bound_params.insert(p);
                    }
                    Source::Query(q) => {
                        if q.is_empty() || q.len() > 64 {
                            return bad(at(&format!(
                                "the query parameter of {:?} has no usable name",
                                b.input
                            )));
                        }
                    }
                    Source::Body(f) => {
                        if !has_body {
                            return bad(at(&format!(
                                "the input {:?} reads the body, and no method of the route has one",
                                b.input
                            )));
                        }
                        if f.is_empty() || f.len() > 64 {
                            return bad(at(&format!(
                                "the body field of {:?} has no usable name",
                                b.input
                            )));
                        }
                    }
                    Source::Header(h) => {
                        header_ok(h).map_err(|e| RouteError(at(&e)))?;
                        if !r.request_headers.contains(h) {
                            return bad(at(&format!(
                                "the input {:?} reads the header {h:?}, which is not in the route's request_headers",
                                b.input
                            )));
                        }
                    }
                    Source::Fixed(_) => {
                        if b.required || b.default.is_some() {
                            return bad(at(&format!(
                                "the input {:?} is fixed: it needs neither required nor a default",
                                b.input
                            )));
                        }
                    }
                }
            }
            if let Some(BlobFrom::Hash(p)) = &r.blob {
                // The hash in the path is read by the route itself, as the id of the file.
                bound_params.insert(p.as_str());
            }
            if let Some(p) = params.iter().find(|p| !bound_params.contains(*p)) {
                return bad(at(&format!(
                    "the path parameter {{{p}}} fills no input, so a caller could change it and nothing would notice"
                )));
            }
            if let Some(facts) = &facts {
                check_render(r, facts).map_err(|e| RouteError(at(&e)))?;
            }
        }
    }
    Ok(())
}

/// What only a binary route or an open route has to satisfy (D102 R4), and what no other route may
/// have: a limit for an open route, a file, a hash.
fn check_access(
    r: &Route,
    facts: Option<&obop_commands::CommandFacts>,
    params: &[&str],
) -> Result<(), String> {
    if r.open_limit_per_day.is_some() && r.access != Access::Open {
        return Err("a limit per address is for an open route; a route with a key has its own rate and the account's".into());
    }
    if r.open_limit_per_day == Some(0) {
        return Err("a limit of 0 calls a day would close the route; leave the limit out or remove the route".into());
    }
    let Some(from) = &r.blob else {
        if r.access == Access::Open {
            return Err("an open route serves a stored file and nothing else: there is no account to call a command as (Q219)".into());
        }
        return Ok(());
    };
    if r.verbs != [Verb::Get] {
        return Err("a binary route answers GET (and HEAD) only".into());
    }
    if r.pass.is_some() {
        return Err("a binary route cannot be handed to an upstream service".into());
    }
    if r.cache.is_some() {
        return Err("the cache header of a binary route is obop's: it is decided by whether the content is addressed by a hash in the path and the route is open (Decision 16)".into());
    }
    if r.render != Render::Raw || r.ok_status.is_some() {
        return Err("a binary route sends the file: it has no render and no success status".into());
    }
    match from {
        BlobFrom::Hash(p) => {
            if !params.contains(&p.as_str()) {
                return Err(format!(
                    "the file's id is read from {{{p}}}, which the path does not have"
                ));
            }
            if !r.bind.is_empty() {
                return Err(
                    "a route that serves the file of a hash calls no command, so it binds nothing"
                        .into(),
                );
            }
        }
        BlobFrom::Field(f) => {
            if r.access == Access::Open {
                return Err("an open route serves a file by its hash: a file read from a record's field needs an account (Q219)".into());
            }
            let Some(facts) = facts else {
                return Err("the command is unknown".into());
            };
            if facts.lists || facts.report {
                return Err(format!(
                    "{:?} answers a list or a report, and a binary route needs one record: use a get",
                    r.command
                ));
            }
            if !facts.blob_fields.contains(f) {
                return Err(format!(
                    "the model {:?} has no image or file field {f:?}, so the answer of {:?} cannot hold a file",
                    facts.model, r.command
                ));
            }
        }
    }
    if r.access == Access::Open && r.rate_per_minute.is_some() {
        return Err("an open route has no account to count a rate for: its limit is per address and day (open_limit_per_day)".into());
    }
    Ok(())
}

/// Every header a key reader names is a header.
fn reader_headers_ok(r: &KeyReader) -> Result<(), String> {
    for h in &r.headers {
        if HeaderName::from_bytes(h.as_bytes()).is_err() {
            return Err(format!("the key reader names {h:?}, which is not a header"));
        }
    }
    Ok(())
}

/// A reader made in order has at least one place and no more than can be tried.
fn reader_usable(r: &KeyReader) -> Result<(), String> {
    if r.places == 0 || r.places > CANDIDATES_MAX {
        return Err(format!(
            "a key reader in order has 1 to {CANDIDATES_MAX} places, not {}",
            r.places
        ));
    }
    Ok(())
}

fn check_render(r: &Route, facts: &obop_commands::CommandFacts) -> Result<(), String> {
    if facts.report && matches!(r.render, Render::Record(_) | Render::Rows { .. }) {
        return Err(format!(
            "{:?} answers a report of a bulk command, not a record: use Render::Raw or Render::Empty",
            r.command
        ));
    }
    let fields = match &r.render {
        Render::Record(f) => f,
        Render::Rows {
            fields,
            wrap,
            total,
            carry,
        } => {
            if !facts.lists {
                return Err(format!(
                    "Render::Rows needs a command that answers a list (list or search); {:?} does not",
                    r.command
                ));
            }
            if total.is_some() && (wrap.is_none() || !facts.envelope) {
                return Err("`total` needs `wrap` and a search, which has a total".into());
            }
            for n in [wrap, total].into_iter().flatten() {
                if !name_ok(n) {
                    return Err(format!("{n:?} is not a name for a key of the answer"));
                }
            }
            if wrap.is_some() && wrap == total {
                return Err("`wrap` and `total` are the same key".into());
            }
            if !carry.is_empty() && (wrap.is_none() || !facts.envelope) {
                return Err(
                    "`carry` needs `wrap` and a search, which has keys beside its rows".into(),
                );
            }
            let mut keys: BTreeSet<&str> = [wrap, total]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect();
            for o in carry {
                if !CARRIED.contains(&o.field.as_str()) {
                    return Err(format!(
                        "a search answers no key {:?} beside its rows; `carry` takes {}",
                        o.field,
                        CARRIED.join(", ")
                    ));
                }
                if !name_ok(&o.name) {
                    return Err(format!(
                        "{:?} is not a name for a key of the answer",
                        o.name
                    ));
                }
                if !keys.insert(&o.name) {
                    return Err(format!("the answer has the key {:?} twice", o.name));
                }
            }
            fields
        }
        Render::Raw | Render::Empty | Render::Document => return Ok(()),
    };
    if matches!(r.render, Render::Record(_)) && facts.lists {
        return Err(format!(
            "Render::Record is for one record, and {:?} answers a list: use Render::Rows",
            r.command
        ));
    }
    if fields.is_empty() {
        return Err("the render lists no field".into());
    }
    let Some(known) = &facts.output_fields else {
        return Err(format!(
            "the model of {:?} has no field list, so a render field cannot be checked: use Render::Raw",
            r.command
        ));
    };
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for o in fields {
        if !name_ok(&o.name) {
            return Err(format!(
                "{:?} is not a name for a field of the answer",
                o.name
            ));
        }
        if !names.insert(&o.name) {
            return Err(format!("the answer has the name {:?} twice", o.name));
        }
        if !known.contains(&o.field) {
            return Err(format!(
                "the model {:?} has no field {:?}, so the command cannot return it",
                facts.model, o.field
            ));
        }
    }
    Ok(())
}

/// `GET /api/openapi-<contract>.json` (D102 R5, Decision 17): the OpenAPI document of one contract,
/// for a principal that holds the group of its routes. The route is `/api/{doc}`; a name that is
/// not a contract document, and a contract the caller may not see, are the 404 of the layout the
/// server runs in (`not_found`), as every unknown path under `/api/` was before the route existed.
pub(crate) async fn contract_document(
    s: Arc<HttpState>,
    file: String,
    method: axum::http::Method,
    h: HeaderMap,
    not_found: fn() -> Response,
) -> Response {
    blocking(move || contract_doc::serve(&s, &file, &method, &h, not_found)).await
}

/// The routes of a tree that an upstream service can answer, and its fallback, as the owner switch
/// knows them (D102 R3). A build declares them in every process with `Build::route_tree` (which
/// reaches `App::declare_route_tree` when an app is made), so the command line can flip an owner
/// as the server reads it.
pub fn targets_of(tree: &RouteTree) -> Vec<RouteTarget> {
    let mut out: Vec<RouteTarget> = tree
        .routes
        .iter()
        .filter_map(|r| {
            r.pass.map(|p| RouteTarget {
                id: r.id.clone(),
                tree: tree.prefix.clone(),
                fallback: false,
                start: p.start.as_str().to_string(),
                relay_writes: p.relay_writes,
                writes: r.verbs.iter().any(|v| *v != Verb::Get),
            })
        })
        .collect();
    if let Some(f) = tree.upstream.as_ref().and_then(|u| u.fallback.as_ref()) {
        out.push(RouteTarget {
            id: route_owner::fallback_id(&tree.prefix),
            tree: tree.prefix.clone(),
            fallback: true,
            start: f.start.as_str().to_string(),
            relay_writes: f.relay_writes,
            // Its writes are decided by relay_writes at each request; flipping it is not a write.
            writes: false,
        });
    }
    out
}

/// Every route of a tree as `obop routes status` knows it (D102 R5). A build declares the trees in
/// every process, so the command line shows the same routes the server serves.
pub fn facts_of(tree: &RouteTree) -> Vec<RouteFacts> {
    tree.routes
        .iter()
        .map(|r| RouteFacts {
            id: r.id.clone(),
            tree: tree.prefix.clone(),
            contract: r.contract.clone(),
            methods: r.verbs.iter().map(|v| v.as_str().to_string()).collect(),
            path: r.path.clone(),
            group: if r.access == Access::Open {
                String::new()
            } else {
                r.group.clone()
            },
            open: r.access == Access::Open,
            limit_per_day: r.open_limit_per_day,
            start: r.pass.map(|p| p.start.as_str().to_string()),
        })
        .collect()
}

// ---- the mounted set ------------------------------------------------------------------------

/// The trees the instance serves, after [`validate`].
pub(crate) struct Mounted {
    pub trees: Vec<Arc<RouteTree>>,
    /// The upstream service of each tree that has one, by prefix (D102 R3).
    pub upstreams: BTreeMap<String, Arc<Rt>>,
    /// `/api/<prefix>/` of each tree.
    pub paths: Vec<String>,
}

impl Mounted {
    pub fn covers(&self, path: &str) -> bool {
        self.paths
            .iter()
            .any(|p| path.starts_with(p.as_str()) || path == &p[..p.len() - 1])
    }
}

impl HttpState {
    /// Serve these route trees (D102 R1). Check them first, with [`validate`], against the
    /// dispatcher this server runs, and keep each prefix from being taken by a model later. Call
    /// once, before `router`; the error stops the start. The trees' prefixes are then the paths
    /// under which the instance's own CORS layer (D68) steps aside for the tree's own. A tree with
    /// an upstream service (R3) needs the connectors' runtime first (`set_connectors`): its egress
    /// gates are what a forwarded call goes through (Decision 18).
    pub fn set_route_trees(self: &Arc<Self>, trees: Vec<RouteTree>) -> Result<(), RouteError> {
        validate(&trees, &self.dispatcher)?;
        let trees: Vec<Arc<RouteTree>> = trees.into_iter().map(Arc::new).collect();
        // The router refuses some conflicts that the checks above did not name by panicking; the
        // start is the place to learn that, so the routers are built once here and thrown away.
        for t in &trees {
            let t = t.clone();
            let me = self.clone();
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tree_router(&me, &t)))
                .map_err(|_| {
                    RouteError(format!(
                        "route tree {:?}: the router would confuse two of its paths",
                        t.prefix
                    ))
                })?;
        }
        let names: Vec<String> = trees.iter().map(|t| t.prefix.clone()).collect();
        let mut upstreams = BTreeMap::new();
        for t in &trees {
            if let Some(u) = &t.upstream {
                // A forwarded call goes through the connectors' egress gates (D102 Decision 18):
                // the operator's policy and loopback setting are those of the connectors' runtime.
                let gates = self.connectors.get().map(|c| Gates::of(c)).ok_or_else(|| {
                    RouteError(format!(
                        "route tree {:?}: an upstream service needs the connectors' egress gates: call set_connectors before set_route_trees",
                        t.prefix
                    ))
                })?;
                let rt = Rt::new(&t.prefix, u, &gates).map_err(|e| {
                    RouteError(format!(
                        "route tree {:?}: the upstream service: {e}",
                        t.prefix
                    ))
                })?;
                upstreams.insert(t.prefix.clone(), rt);
            }
        }
        let mounted = Mounted {
            upstreams,
            paths: trees
                .iter()
                .map(|t| format!("/api/{}/", t.prefix))
                .collect(),
            trees,
        };
        if self.routes.set(mounted).is_err() {
            return bad("route trees were set already".into());
        }
        self.dispatcher.reserve_model_names(&names);
        if let Some(m) = self.routes.get() {
            for t in &m.trees {
                self.dispatcher.add_route_targets(targets_of(t));
                self.dispatcher.add_route_facts(facts_of(t));
            }
        }
        Ok(())
    }

    /// The prefixes of the mounted trees, as `/api/<prefix>/`.
    pub fn route_tree_paths(&self) -> Vec<String> {
        self.routes.get().map_or_else(Vec::new, |m| m.paths.clone())
    }

    /// Whether `path` is under a mounted tree.
    pub(crate) fn under_tree(&self, path: &str) -> bool {
        self.routes.get().is_some_and(|m| m.covers(path))
    }

    /// The calls a route counted on `day` (`YYYYMMDD`), by who answered (`local`; `upstream` is
    /// R3's) and, with `who`, by caller: the id of the service account, `unknown` for a key nobody
    /// holds, `refused` for a key at a door it is not for, `anonymous` for no key.
    pub fn route_calls(&self, route: &str, day: &str, owner: &str, who: Option<&str>) -> u64 {
        let key = route_owner::calls_key(day, route, owner, who);
        self.shared.backend.counter_get(&key).unwrap_or(0)
    }
}

/// Merge the trees into the router: each is nested at `/api/<prefix>`, in front of the command
/// route (Decision 12).
pub(crate) fn mount(state: &Arc<HttpState>, app: Router) -> Router {
    let Some(m) = state.routes.get() else {
        return app;
    };
    let mut app = app;
    for t in &m.trees {
        app = app.nest_service(&format!("/api/{}", t.prefix), tree_router(state, t));
    }
    app
}

// ---- counters -------------------------------------------------------------------------------

/// `YYYYMMDD` of a Unix time.
pub(crate) fn day_of(secs: u64) -> String {
    route_owner::day_of(secs)
}

pub(crate) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// How long a count made at `now` lives: until 28 days after the end of its UTC day.
pub(crate) fn counter_ttl_ms(now: u64) -> u64 {
    (COUNTER_DAYS * 86_400 + (86_400 - now % 86_400)) * 1000
}

/// Count one call of `route` today for `who` (Decision 17), and in the total of the route. A day's
/// count lives until 28 days after the day ends. A store that refuses the count is let go: a count
/// must not close a route.
pub(crate) fn count(state: &HttpState, route: &str, owner: &str, who: &str) {
    let now = now_secs();
    let ttl_ms = counter_ttl_ms(now);
    let day = day_of(now);
    let b = &state.shared.backend;
    let _ = b.counter_add(
        &route_owner::calls_key(&day, route, owner, None),
        ttl_ms,
        false,
    );
    let _ = b.counter_add(
        &route_owner::calls_key(&day, route, owner, Some(who)),
        ttl_ms,
        false,
    );
}

// ---- the router of one tree -----------------------------------------------------------------

const OWNER_LOCAL: &str = "local";
const EXPOSE: &str = "Retry-After, X-Obop-Contract, ETag, WWW-Authenticate";
/// The same for a tree that sends no `X-Obop-Contract` (Decision 20): it names no header that is
/// not sent.
const EXPOSE_BARE: &str = "Retry-After, ETag, WWW-Authenticate";

/// The routes at one path: which routes of the tree, by index.
fn tree_router(state: &Arc<HttpState>, tree: &Arc<RouteTree>) -> Router {
    let mut by_path: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, r) in tree.routes.iter().enumerate() {
        by_path.entry(&r.path).or_default().push(i);
    }
    let mut router = Router::new();
    for (path, at) in by_path {
        let mut mr: MethodRouter = MethodRouter::new();
        let mut allow: Vec<Verb> = Vec::new();
        for &i in &at {
            let r = &tree.routes[i];
            for &v in &r.verbs {
                allow.push(v);
                let (s, t) = (state.clone(), tree.clone());
                let h = move |p: RawPathParams, req: Request| {
                    let (s, t) = (s.clone(), t.clone());
                    async move { serve_route(s, t, i, p, req).await }
                };
                mr = match v {
                    Verb::Get => mr.get(h),
                    Verb::Post => mr.post(h),
                    Verb::Put => mr.put(h),
                    Verb::Patch => mr.patch(h),
                    Verb::Delete => mr.delete(h),
                };
            }
        }
        allow.sort();
        allow.dedup();
        // A path where an upstream service could answer says who answered on every answer, also
        // on the preflight and the 405 that the instance always gives itself.
        let either = at.iter().any(|&i| tree.routes[i].pass.is_some());
        let tag = move |r: Response| if either { served_local(r) } else { r };
        let (s, t, here) = (state.clone(), tree.clone(), at.clone());
        mr = mr.options(move |req: Request| {
            let (s, t, here) = (s.clone(), t.clone(), here.clone());
            async move {
                let rs: Vec<&Route> = here.iter().map(|&i| &t.routes[i]).collect();
                tag(preflight(&s, &t, &rs, req))
            }
        });
        let allow_text = allow_header(&allow);
        let t = tree.clone();
        let here = at.clone();
        mr = mr.fallback(move || {
            let (allow_text, t, here) = (allow_text.clone(), t.clone(), here.clone());
            async move {
                let l = list_at(&t, &here);
                tag(bare_with(&t, l, method_not_allowed(&allow_text)))
            }
        });
        router = router.route(path, mr);
    }
    let (s, t) = (state.clone(), tree.clone());
    let router = router.fallback(move |req: Request| {
        let (s, t) = (s.clone(), t.clone());
        async move { serve_fallback(s, t, req).await }
    });
    // A tree that says no to the headers of obop's own (Decision 20) sends no `X-Obop-Served-By`,
    // whichever path of the router made the answer.
    if tree.obop_headers {
        router
    } else {
        router.layer(axum::middleware::from_fn(without_served_by))
    }
}

/// The literal list of the 405 at a path (Decision 20): the list that the routes at the path have,
/// when they all have the same one (or all have none, which is `None` and the generated answer),
/// so a route with its own list or with an empty one (the switch-off) is answered by it. When the
/// routes at one path differ, no one of them is the route the caller meant, and the 405 carries
/// the tree's list, as the tree's own 404 does.
fn list_at<'a>(tree: &'a RouteTree, at: &[usize]) -> Option<&'a Literal> {
    let mut lists = at.iter().map(|&i| tree.literal_of(&tree.routes[i]));
    let first = lists.next().flatten();
    if lists.all(|l| l == first) {
        first
    } else {
        tree.literal.as_ref()
    }
}

async fn without_served_by(req: Request, next: axum::middleware::Next) -> Response {
    let mut r = next.run(req).await;
    r.headers_mut().remove(SERVED_BY);
    r
}

/// The route that stands for the fallback of a tree: it has no command, only the contract, the
/// cross-origin mode and the identity headers the fallback declares.
fn fallback_route(tree: &RouteTree, f: &Fallback) -> Route {
    let mut r = Route::new(
        &route_owner::fallback_id(&tree.prefix),
        &f.contract,
        Verb::Get,
        "/",
        "none.none",
        "*",
    );
    if f.relay_writes {
        r.verbs = vec![Verb::Get, Verb::Post, Verb::Put, Verb::Patch, Verb::Delete];
    }
    r.cors = f.cors;
    r.literal = f.literal.clone();
    r.request_headers = f.request_headers.clone();
    r.body_limit = f.body_limit;
    r
}

/// The upstream service of a tree.
fn upstream_of(state: &HttpState, tree: &RouteTree) -> Option<Arc<Rt>> {
    state.routes.get()?.upstreams.get(&tree.prefix).cloned()
}

/// Who answers the route `id` now: read from the store at every request, so a flip takes effect on
/// the next one. A store that refuses is a 503 and never a guess (a guess could send a write to
/// the service the operator just left).
async fn owner_now(state: &Arc<HttpState>, id: &str, start: Owner) -> Result<Owner, String> {
    let (s, id) = (state.clone(), id.to_string());
    let read = blocking(move || {
        route_owner::owner_of(&*s.shared.backend, &id, start.as_str()).map(|(o, _)| o)
    })
    .await?;
    Ok(if read == route_owner::UPSTREAM {
        Owner::Upstream
    } else {
        Owner::Local
    })
}

/// A request to a path under the tree that no route has: the upstream service answers when the
/// tree has a fallback and its owner is `upstream`; otherwise it is a 404 in the API's JSON shape,
/// and never reaches `/api/{model}/{command}`.
async fn serve_fallback(state: Arc<HttpState>, tree: Arc<RouteTree>, req: Request) -> Response {
    let Some(f) = tree.upstream.as_ref().and_then(|u| u.fallback.as_ref()) else {
        return bare(&tree, no_route());
    };
    let Some(rt) = upstream_of(&state, &tree) else {
        return bare(&tree, no_route());
    };
    let route = fallback_route(&tree, f);
    let (parts, body) = req.into_parts();
    let origin = origin_of(&parts.headers);
    if parts.method == axum::http::Method::OPTIONS {
        // A preflight of the fallback is answered by the tree, from the fallback's own mode.
        let req = Request::from_parts(parts, body);
        return preflight(&state, &tree, &[&route], req);
    }
    match owner_now(&state, &route.id, f.start).await {
        Err(e) => bare(&tree, served_local(store_unavailable(&e))),
        Ok(Owner::Local) => bare(&tree, served_local(no_route())),
        Ok(Owner::Upstream) => {
            let target = passthrough::target_of_route(&tree, &route, f.relay_writes);
            let resp = passthrough::serve(state.clone(), rt, target, parts, body).await;
            finish(
                resp,
                &state,
                &tree,
                &route,
                origin.as_deref(),
                Asked::default(),
            )
        }
    }
}

/// An answer of the instance itself, on a route that an upstream service could have answered.
fn served_local(mut r: Response) -> Response {
    r.headers_mut()
        .insert(SERVED_BY, HeaderValue::from_static("local"));
    r
}

fn allow_header(verbs: &[Verb]) -> String {
    let mut v: Vec<&str> = verbs.iter().map(|v| v.as_str()).collect();
    if verbs.contains(&Verb::Get) {
        v.push("HEAD");
    }
    v.push("OPTIONS");
    v.join(", ")
}

fn method_not_allowed(allow: &str) -> Response {
    const TEXT: &str = "this route does not answer this method";
    let mut r = api_error(
        StatusCode::METHOD_NOT_ALLOWED,
        TEXT,
        "method_not_allowed",
        "The Allow header lists the methods of the route.",
    );
    if let Ok(v) = HeaderValue::from_str(allow) {
        r.headers_mut().insert(header::ALLOW, v);
    }
    refused(r, RefusalKind::MethodNotAllowed, "method_not_allowed", TEXT)
}

/// The tree's 404 for a path that no route has, in the API's JSON shape.
fn no_route() -> Response {
    refused(
        api_not_found_response(),
        RefusalKind::NoRoute,
        "not_found",
        "not found",
    )
}

/// The 503 of a store that did not answer (`unavailable`), marked as a refusal; the code word is
/// the storage fault's when the text names one.
pub(crate) fn store_unavailable(why: &str) -> Response {
    let code = obop_commands::errors::of_storage_text(why).map_or("unavailable", |c| c.code);
    refused(
        unavailable(why),
        RefusalKind::Unavailable,
        code,
        "the server is busy, try again",
    )
}

fn origin_of(h: &HeaderMap) -> Option<String> {
    h.get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

fn refused_preflight(vary: bool) -> Response {
    let mut r = Response::builder()
        .status(StatusCode::FORBIDDEN)
        .body(Body::empty())
        .expect("static response");
    if vary {
        r.headers_mut()
            .append(header::VARY, HeaderValue::from_static("Origin"));
    }
    r
}

/// The answer to `OPTIONS` at one path: a preflight is answered from the routes there, by the
/// tree and not by the instance's layer (Decision 12); a plain `OPTIONS` says which methods the
/// path has.
fn preflight(state: &HttpState, tree: &RouteTree, at: &[&Route], req: Request) -> Response {
    let h = req.headers();
    let verbs: Vec<Verb> = at.iter().flat_map(|r| r.verbs.clone()).collect();
    // A route with a literal preflight answers every `OPTIONS` at its path with that answer and
    // nothing else, whatever the request says (Decision 20): the build wrote the answer, and no
    // part of the request chooses or changes it. The route is the one the request asks about, or
    // the first at the path.
    let asked = h
        .get(header::ACCESS_CONTROL_REQUEST_METHOD)
        .and_then(|v| v.to_str().ok());
    let chosen = asked
        .and_then(|want| {
            at.iter().copied().find(|r| {
                r.verbs
                    .iter()
                    .any(|v| v.as_str() == want || (*v == Verb::Get && want == "HEAD"))
            })
        })
        .or_else(|| at.first().copied());
    if let Some(answer) = chosen
        .and_then(|r| tree.literal_of(r))
        .and_then(Literal::preflight_answer)
    {
        return answer;
    }
    let Some(want) = h
        .get(header::ACCESS_CONTROL_REQUEST_METHOD)
        .and_then(|v| v.to_str().ok())
    else {
        let mut r = Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Body::empty())
            .expect("static response");
        if let Ok(v) = HeaderValue::from_str(&allow_header(&verbs)) {
            r.headers_mut().insert(header::ALLOW, v);
        }
        return r;
    };
    let Some(route) = at.iter().copied().find(|r| {
        r.verbs
            .iter()
            .any(|v| v.as_str() == want || (*v == Verb::Get && want == "HEAD"))
    }) else {
        return refused_preflight(true);
    };
    let mode = tree.mode_of(route);
    let origin = origin_of(h);
    let allow_origin = match mode {
        CorsMode::None => return refused_preflight(false),
        CorsMode::Open => HeaderValue::from_static("*"),
        CorsMode::Instance => match origin
            .as_deref()
            .filter(|o| state.cors.allows(o))
            .and_then(|o| HeaderValue::from_str(o).ok())
        {
            Some(v) => v,
            None => return refused_preflight(true),
        },
    };
    let allowed = tree.allowed_headers(route);
    let asked_ok = h
        .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
        .and_then(|v| v.to_str().ok())
        .is_none_or(|list| {
            list.split(',')
                .map(|x| x.trim().to_ascii_lowercase())
                .filter(|x| !x.is_empty())
                .all(|x| allowed.contains(&x))
        });
    if !asked_ok {
        return refused_preflight(mode == CorsMode::Instance);
    }
    let methods = {
        let mut v: Vec<&str> = route.verbs.iter().map(|v| v.as_str()).collect();
        v.push("OPTIONS");
        v.join(", ")
    };
    let mut r = Response::builder()
        .status(StatusCode::NO_CONTENT)
        .body(Body::empty())
        .expect("static response");
    let hs = r.headers_mut();
    hs.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, allow_origin);
    if let Ok(v) = HeaderValue::from_str(&methods) {
        hs.insert(header::ACCESS_CONTROL_ALLOW_METHODS, v);
    }
    if let Ok(v) = HeaderValue::from_str(&allowed.join(", ")) {
        hs.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, v);
    }
    hs.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
    if mode == CorsMode::Instance {
        hs.append(header::VARY, HeaderValue::from_static("Origin"));
    }
    r
}

/// The headers every answer of a route carries: the contract, the cache rule and the cross-origin
/// answer its mode allows. The wildcard origin is written only for `Open`. A refusal of obop's own
/// is first put in the tree's error shape, if it has one.
fn finish(
    resp: Response,
    state: &HttpState,
    tree: &RouteTree,
    route: &Route,
    origin: Option<&str>,
    mut asked: Asked,
) -> Response {
    let mut resp = match &tree.errors {
        Some(s) => {
            asked.route = Some(route.id.clone());
            let mut r = apply_shape(resp, s, &asked);
            r.extensions_mut().insert(ShapeOf(s.clone(), asked));
            r
        }
        None => resp,
    };
    // A refusal is never stored, also when a shape answers it with a 2xx.
    let success = resp.status().is_success() && resp.extensions().get::<Refused>().is_none();
    let relayed = resp.extensions().get::<Relayed>().is_some();
    let hs = resp.headers_mut();
    if tree.obop_headers
        && let Ok(v) = HeaderValue::from_str(&route.contract)
    {
        hs.insert("x-obop-contract", v);
    }
    // A literal policy sends the build's pairs and none of the generated headers below. An answer
    // of the upstream service that was relayed with its own headers has said its headers already.
    if let Some(l) = tree.literal_of(route) {
        if !relayed {
            // A document is never left to be sniffed (Decision 19), whatever the list says.
            let nosniff = (route.render == Render::Document)
                .then(|| hs.get(header::X_CONTENT_TYPE_OPTIONS).cloned())
                .flatten();
            l.apply(hs);
            if let Some(v) = nosniff {
                hs.insert(header::X_CONTENT_TYPE_OPTIONS, v);
            }
        }
        return resp;
    }
    // The answer depends on the key, so a cache must tell callers apart by the headers the reader
    // looks at. (A key in the URL is part of the cache key already.)
    // (An open route reads no key: its answer is the same for everybody, so a cache may share it.)
    if route.access == Access::Service {
        for h in &tree.reader_of(route).headers {
            if let Ok(v) = HeaderValue::from_str(h) {
                hs.append(header::VARY, v);
            }
        }
    }
    // The route's cache rule is for its own answers. A refusal or an error is never stored, so one
    // bad key cannot become an outage of the route for everyone behind the same cache.
    if !hs.contains_key(header::CACHE_CONTROL) {
        let cc = if success {
            route.cache.as_deref().unwrap_or("no-store")
        } else {
            "no-store"
        };
        if let Ok(v) = HeaderValue::from_str(cc) {
            hs.insert(header::CACHE_CONTROL, v);
        }
    }
    let expose = if tree.obop_headers {
        EXPOSE
    } else {
        EXPOSE_BARE
    };
    match tree.mode_of(route) {
        CorsMode::None => {}
        CorsMode::Open => {
            hs.insert(
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            );
            hs.insert(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                HeaderValue::from_static(expose),
            );
        }
        CorsMode::Instance => {
            hs.append(header::VARY, HeaderValue::from_static("Origin"));
            if let Some(v) = origin
                .filter(|o| state.cors.allows(o))
                .and_then(|o| HeaderValue::from_str(o).ok())
            {
                hs.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
                hs.insert(
                    header::ACCESS_CONTROL_EXPOSE_HEADERS,
                    HeaderValue::from_static(expose),
                );
            }
        }
    }
    resp
}

/// `what` names the part of the request as the route declares it, never its value (see
/// `build_input`), so it is safe for a shape function.
fn bad_request(what: &str) -> Response {
    refused(
        api_error(
            StatusCode::BAD_REQUEST,
            what,
            "bad_request",
            "The contract of the route says which parts of the request it reads.",
        ),
        RefusalKind::BadRequest,
        "bad_request",
        what,
    )
}

/// A refusal of the key, as obop answers it, marked with its kind.
fn key_refusal(rej: AuthRejection, who: &str) -> Response {
    let (kind, code, text) = match &rej {
        AuthRejection::Unauthorized if who == "anonymous" => (
            RefusalKind::NoKey,
            "unauthorized",
            "a key is needed for this route",
        ),
        AuthRejection::Unauthorized => (
            RefusalKind::UnknownKey,
            "unauthorized",
            "the key is not known",
        ),
        AuthRejection::ServiceNotHere => (
            RefusalKind::WrongContract,
            "service_account",
            "this service key is not for this route",
        ),
        AuthRejection::RateLimited(_) => (
            RefusalKind::RateLimited,
            "rate_limited",
            "this service account has used its calls for this minute",
        ),
        AuthRejection::Unavailable(why) => return store_unavailable(why),
        // Not given by a service key; answered as obop answers them, with no shape.
        AuthRejection::MfaEnrolmentRequired | AuthRejection::PasswordChangeRequired => {
            return rej.into_response();
        }
    };
    refused(rej.into_response(), kind, code, text)
}

/// A refusal of the route's command, marked with its kind. The message is obop's own sentence for
/// the kind, never the command's text, which can quote what the caller sent (Q218).
fn command_refusal(e: CallError) -> Response {
    use obop_commands::errors::{self, code};
    let c = errors::classify(&e);
    let (kind, text) = match (&c.kind, c.code) {
        (errors::Kind::Hidden, _) => (
            RefusalKind::Forbidden,
            "the account of the key may not call this route",
        ),
        (_, code::RECORD_NOT_FOUND) => (RefusalKind::NotFound, "the record was not found"),
        (_, code::RATE_LIMITED) => (RefusalKind::RateLimited, "too many calls, try again later"),
        (_, code::STORAGE_BUSY | code::STORAGE_UNAVAILABLE | code::STORAGE_TIMEOUT) => {
            (RefusalKind::Unavailable, "the server is busy, try again")
        }
        _ => (
            RefusalKind::CommandRefused,
            "the command refused the request",
        ),
    };
    refused(respond(Err(e)), kind, c.code, text)
}

/// The key of the request, and the principal it names, or the refusal and what to count it as.
///
/// The route's reader gives the candidates and they are tried in its order (Decision 14). The
/// caller is the first whose key is a service key for this route's contract and whose account holds
/// the route's group; the ones after it are not looked at. When none holds the group, the first that
/// resolved is the caller, and `admit` refuses it as it refuses any account outside the group. An
/// unknown key and a key for another door are passed over. A candidate over its account's limit, and
/// a store that does not answer, end the tries: which caller a request is must not depend on load
/// or on a guess. No text of this function holds a candidate.
fn authenticate(
    state: &HttpState,
    tree: &RouteTree,
    route: &Route,
    h: &HeaderMap,
    uri: &Uri,
) -> Result<(Principal, String), (AuthRejection, String)> {
    let candidates = tree.reader_of(route).read(h, uri).candidates();
    if candidates.is_empty() {
        return Err((AuthRejection::Unauthorized, "anonymous".into()));
    }
    // The caller of a key nobody holds is counted by a tag of the first candidate (Decision 17).
    let first = candidates[0].clone();
    let door = ServiceUse {
        contract: Some(&route.contract),
        via: &route.id,
    };
    let mut without_group = None;
    let mut wrong_door = false;
    for key in candidates {
        match state.auth.resolve_service(&key, door) {
            Ok(p) if p.kind == PrincipalKind::Service => {
                if p.allows(&route.group) {
                    return Ok((p, key));
                }
                without_group.get_or_insert((p, key));
            }
            Ok(_) | Err(ServiceError::Unknown) => {}
            Err(ServiceError::WrongSurface) => wrong_door = true,
            Err(ServiceError::RateLimited { retry_after }) => {
                return Err((AuthRejection::RateLimited(retry_after), "refused".into()));
            }
            Err(ServiceError::Unavailable(why)) => {
                return Err((AuthRejection::Unavailable(why), "unavailable".into()));
            }
        }
    }
    match without_group {
        Some(caller) => Ok(caller),
        None if wrong_door => Err((AuthRejection::ServiceNotHere, "refused".into())),
        None => Err((
            AuthRejection::Unauthorized,
            binary::unknown_caller(state, &route.id, &first),
        )),
    }
}

async fn serve_route(
    state: Arc<HttpState>,
    tree: Arc<RouteTree>,
    idx: usize,
    params: RawPathParams,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let route = &tree.routes[idx];
    let origin = origin_of(&parts.headers);
    let params: Vec<(String, String)> = params
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    // What the tree's error shape is told of the request, read only when the tree has one.
    let asked = match &tree.errors {
        Some(_) => shape_inputs(tree.reader_of(route), route, &parts.uri, &params),
        None => Asked::default(),
    };
    let done =
        |resp: Response| finish(resp, &state, &tree, route, origin.as_deref(), asked.clone());

    // A route an upstream service can answer: who answers is read now, and the upstream service
    // judges the caller's key, so a forwarded call is not checked here (D102 Decision 15).
    if let Some(pass) = route.pass
        && let Some(rt) = upstream_of(&state, &tree)
    {
        match owner_now(&state, &route.id, pass.start).await {
            Err(e) => return done(served_local(store_unavailable(&e))),
            Ok(Owner::Upstream) => {
                let target = passthrough::target_of_route(&tree, route, pass.relay_writes);
                let resp = passthrough::serve(state.clone(), rt, target, parts, body).await;
                return done(resp);
            }
            Ok(Owner::Local) => {}
        }
    }
    // The answer of the command says so, where either could have answered.
    let done = |resp: Response| {
        let r = finish(resp, &state, &tree, route, origin.as_deref(), asked.clone());
        if route.pass.is_some() {
            served_local(r)
        } else {
            r
        }
    };

    // An open route has no key and no account (D102 Decision 16): it is counted, limited and
    // answered from what is public, and nothing is read from the request but its headers.
    if route.access == Access::Open {
        drop(body);
        let (s, t, h) = (state.clone(), tree.clone(), parts.headers.clone());
        let resp = blocking(move || binary::serve_open(&s, &t.routes[idx], &params, &h)).await;
        return done(resp);
    }

    // The key first, so that nobody who has none makes the server read a body.
    let (s, t, h, u) = (
        state.clone(),
        tree.clone(),
        parts.headers.clone(),
        parts.uri.clone(),
    );
    let auth = blocking(move || {
        let r = &t.routes[idx];
        match authenticate(&s, &t, r, &h, &u) {
            Ok(x) => Ok(x),
            Err((rej, who)) => {
                if who != "unavailable" {
                    count(&s, &r.id, OWNER_LOCAL, &who);
                }
                Err((rej, who))
            }
        }
    })
    .await;
    let (principal, key) = match auth {
        Ok(x) => x,
        Err((rej, who)) => return done(key_refusal(rej, &who)),
    };

    // The call is counted and the account's group and the route's own rate are checked before the
    // body is read, so a caller who is refused or at the limit makes the server buffer nothing.
    let (s, t, p) = (state.clone(), tree.clone(), principal.clone());
    if let Some(refusal) = blocking(move || admit(&s, &t.routes[idx], &p)).await {
        return done(refusal);
    }

    let is_body_verb = parts.method != axum::http::Method::GET
        && parts.method != axum::http::Method::HEAD
        && parts.method != axum::http::Method::DELETE;
    let bytes = if is_body_verb {
        let declared = parts
            .headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<usize>().ok());
        if declared.is_some_and(|n| n > route.body_limit) {
            None
        } else {
            axum::body::to_bytes(body, route.body_limit).await.ok()
        }
    } else {
        drop(body);
        Some(axum::body::Bytes::new())
    };
    let Some(bytes) = bytes else {
        const TEXT: &str = "the request body is larger than this route reads";
        return done(refused(
            api_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                TEXT,
                "payload_too_large",
                "The contract of the route says how large a body may be.",
            ),
            RefusalKind::TooLarge,
            "payload_too_large",
            TEXT,
        ));
    };

    let (s, t) = (state.clone(), tree.clone());
    let lang = request_language(&parts.uri, &parts.headers);
    let (h, uri) = (parts.headers, parts.uri);
    let resp = blocking(move || {
        run(
            &s, &t, idx, principal, &key, lang, &h, &uri, &params, &bytes,
        )
    })
    .await;
    done(resp)
}

/// Count the call, then refuse an account outside the route's group and one over the route's own
/// rate; the answer is the refusal, if any. It runs before the body is read.
fn admit(state: &HttpState, route: &Route, p: &Principal) -> Option<Response> {
    count(state, &route.id, OWNER_LOCAL, &p.id);
    if !p.allows(&route.group) {
        return Some(command_refusal(CallError::Forbidden(route.command.clone())));
    }
    if let Some(n) = route.rate_per_minute
        && let Err(wait) = obop_storage::limit::hit(
            &*state.shared.backend,
            &format!("routes.rate:{}:{}", route.id, p.id),
            u64::from(n),
            60_000,
        )
    {
        return Some(key_refusal(AuthRejection::RateLimited(wait), "refused"));
    }
    None
}

/// The route's command, called as the account.
#[allow(clippy::too_many_arguments)]
fn run(
    state: &Arc<HttpState>,
    tree: &RouteTree,
    idx: usize,
    p: Principal,
    key: &str,
    lang: Option<&'static str>,
    h: &HeaderMap,
    uri: &Uri,
    params: &[(String, String)],
    body: &[u8],
) -> Response {
    let route = &tree.routes[idx];
    if route.blob.is_some() {
        return binary::serve_blob(state, tree, idx, p, key, lang, h, uri, params);
    }
    let input = match build_input(route, h, uri, params, body) {
        Ok(v) => v,
        Err(why) => return bad_request(&why),
    };
    match call_command(state, route, &p, key, lang, &input) {
        Ok(Ok(r)) if route.render == Render::Document => document::answer(route, &r.value),
        Ok(Ok(r)) => render(route, r.value.to_json()),
        Ok(Err(e)) => document::refusal(route, &e, &input).unwrap_or_else(|| command_refusal(e)),
        Err(unavailable) => unavailable,
    }
}

/// The route's command, called as the account with `input`: what the dispatcher answered, or, as
/// the error, the response of a server whose store did not answer.
#[allow(clippy::result_large_err)]
fn call_command(
    state: &Arc<HttpState>,
    route: &Route,
    p: &Principal,
    key: &str,
    lang: Option<&'static str>,
    input: &Value,
) -> Result<Result<obop_commands::Response, CallError>, Response> {
    let _lang = obop_commands::locale::scope(lang);
    let session = state.shared.vault(key, false);
    session
        .with(|vault| {
            state
                .dispatcher
                .call(Surface::Rest, p, vault, &route.command, input)
        })
        .map_err(|e| store_unavailable(&e))
}

fn convert(kind: Kind, text: &str, what: &str) -> Result<J, String> {
    match kind {
        Kind::Text => Ok(J::String(text.to_string())),
        Kind::Int => {
            let digits = text.strip_prefix('-').unwrap_or(text);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("{what} is not a whole number"));
            }
            text.parse::<i64>()
                .map(J::from)
                .map_err(|_| format!("{what} is not a whole number in range"))
        }
        Kind::Bool => match text {
            "true" => Ok(J::Bool(true)),
            "false" => Ok(J::Bool(false)),
            _ => Err(format!("{what} is true or false")),
        },
    }
}

fn build_input(
    route: &Route,
    h: &HeaderMap,
    uri: &Uri,
    params: &[(String, String)],
    body: &[u8],
) -> Result<Value, String> {
    let wants_body = route.bind.iter().any(|b| matches!(b.from, Source::Body(_)));
    let parsed: Option<serde_json::Map<String, J>> = if wants_body && !body.is_empty() {
        match serde_json::from_slice::<J>(body) {
            Ok(J::Object(m)) => Some(m),
            _ => return Err("the body is not a JSON object".into()),
        }
    } else {
        None
    };
    let query: Vec<(String, String)> = if route
        .bind
        .iter()
        .any(|b| matches!(b.from, Source::Query(_)))
    {
        axum::extract::Query::<Vec<(String, String)>>::try_from_uri(uri)
            .map(|q| q.0)
            .map_err(|_| "the query string is not valid".to_string())?
    } else {
        Vec::new()
    };
    let mut map: BTreeMap<String, Value> = BTreeMap::new();
    for b in &route.bind {
        let found: Option<J> = match &b.from {
            Source::Path(name) => {
                let v = params
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.as_str())
                    .ok_or_else(|| format!("the path has no {name}"))?;
                Some(convert(b.kind, v, &format!("the path part {name}"))?)
            }
            Source::Query(name) => {
                let mut hits = query.iter().filter(|(k, _)| k == name);
                match (hits.next(), hits.next()) {
                    (Some((_, v)), None) => {
                        Some(convert(b.kind, v, &format!("the query parameter {name}"))?)
                    }
                    (Some(_), Some(_)) => {
                        return Err(format!("the query parameter {name} is given twice"));
                    }
                    _ => None,
                }
            }
            Source::Body(field) => parsed
                .as_ref()
                .and_then(|m| m.get(field))
                .filter(|v| !v.is_null())
                .cloned(),
            Source::Header(name) => match h.get_all(name.as_str()).iter().count() {
                0 => None,
                1 => {
                    let v = h
                        .get(name.as_str())
                        .and_then(|v| v.to_str().ok())
                        .ok_or_else(|| format!("the header {name} is not text"))?;
                    Some(convert(b.kind, v, &format!("the header {name}"))?)
                }
                _ => return Err(format!("the header {name} is given twice")),
            },
            Source::Fixed(v) => Some(v.clone()),
        };
        match found.or_else(|| b.default.clone()) {
            Some(v) => {
                map.insert(b.input.clone(), Value::from_json(&v));
            }
            None if b.required => {
                return Err(format!("{} is required", describe(&b.from)));
            }
            None => {}
        }
    }
    Ok(Value::Map(map))
}

/// The values of the route's path and query inputs as the request gave them, by the name the route
/// declares, for the tree's error shape (Q218). Never a header or the body. `reader` is the route's
/// reader. Every query parameter it may find a key in is left out. A reader of its own that reads
/// the URI leaves out every value, since obop cannot know where in the URI it found the key. A
/// query parameter given twice, or a query string that cannot be read, gives no value.
fn shape_inputs(
    reader: &KeyReader,
    route: &Route,
    uri: &Uri,
    params: &[(String, String)],
) -> Asked {
    let mut asked = Asked::default();
    if reader.url_unknown {
        return asked;
    }
    let query: Vec<(String, String)> = if route
        .bind
        .iter()
        .any(|b| matches!(b.from, Source::Query(_)))
    {
        axum::extract::Query::<Vec<(String, String)>>::try_from_uri(uri)
            .map(|q| q.0)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    for b in &route.bind {
        match &b.from {
            Source::Path(name) => {
                if let Some((_, v)) = params.iter().find(|(k, _)| k == name)
                    && !asked.path.iter().any(|(k, _)| k == name)
                {
                    asked.path.push((name.clone(), v.clone()));
                }
            }
            Source::Query(name) if !reader.url_params.contains(name) => {
                let mut hits = query.iter().filter(|(k, _)| k == name);
                if let (Some((_, v)), None) = (hits.next(), hits.next())
                    && !asked.query.iter().any(|(k, _)| k == name)
                {
                    asked.query.push((name.clone(), v.clone()));
                }
            }
            _ => {}
        }
    }
    asked
}

fn describe(s: &Source) -> String {
    match s {
        Source::Path(n) => format!("the path part {n}"),
        Source::Query(n) => format!("the query parameter {n}"),
        Source::Body(n) => format!("the body field {n}"),
        Source::Header(n) => format!("the header {n}"),
        Source::Fixed(_) => "a fixed value".into(),
    }
}

fn pick(row: &J, fields: &[Out]) -> J {
    let mut m = serde_json::Map::new();
    for o in fields {
        m.insert(
            o.name.clone(),
            row.get(&o.field).cloned().unwrap_or(J::Null),
        );
    }
    J::Object(m)
}

pub(crate) fn shape_error() -> Response {
    const TEXT: &str = "the command answered in a shape this route does not render";
    refused(
        api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            TEXT,
            "route_shape",
            "The route was declared for another answer; tell the operator.",
        ),
        RefusalKind::Internal,
        "route_shape",
        TEXT,
    )
}

/// The keys of a search's answer, beside its rows, that `Render::Rows` can carry.
const CARRIED: [&str; 3] = ["next", "next_since", "total_is_estimate"];

fn render(route: &Route, value: J) -> Response {
    let status = route.status();
    let body = match &route.render {
        Render::Empty => return (status, Body::empty()).into_response(),
        // `run` answers a document from the command's own value and never gets here.
        Render::Document => return shape_error(),
        Render::Raw => json!({"value": value}),
        Render::Record(fields) => {
            if !value.is_object() {
                return shape_error();
            }
            pick(&value, fields)
        }
        Render::Rows {
            fields,
            wrap,
            total,
            carry,
        } => {
            let (rows, envelope) = match &value {
                J::Array(a) => (a.clone(), None),
                J::Object(m) => match m.get("rows") {
                    Some(J::Array(a)) => (a.clone(), Some(m)),
                    _ => return shape_error(),
                },
                _ => return shape_error(),
            };
            let items = J::Array(rows.iter().map(|r| pick(r, fields)).collect());
            match wrap {
                None => items,
                Some(w) => {
                    let mut m = serde_json::Map::new();
                    m.insert(w.clone(), items);
                    if let (Some(t), Some(env)) = (total, envelope) {
                        let estimate = env.get("total_is_estimate") == Some(&J::Bool(true));
                        let says_estimate = carry.iter().any(|o| o.field == "total_is_estimate");
                        let v = if estimate && !says_estimate {
                            J::Null
                        } else {
                            env.get("total").cloned().unwrap_or(J::Null)
                        };
                        m.insert(t.clone(), v);
                    }
                    for o in carry {
                        let v = match (o.field.as_str(), envelope.and_then(|e| e.get(&o.field))) {
                            (_, Some(v)) => v.clone(),
                            ("total_is_estimate", None) => J::Bool(false),
                            (_, None) => J::Null,
                        };
                        m.insert(o.name.clone(), v);
                    }
                    J::Object(m)
                }
            }
        }
    };
    (status, axum::Json(body)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn rendered(render: Render, value: J) -> J {
        let r =
            Route::new("t.x", "t@1", Verb::Get, "/x", "party.search", "base.user").render(render);
        let resp = super::render(&r, value);
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn rows(carry: Vec<Out>) -> Render {
        Render::Rows {
            fields: vec![Out::same("id")],
            wrap: Some("items".into()),
            total: Some("total".into()),
            carry,
        }
    }

    #[tokio::test]
    async fn a_total_that_is_only_an_estimate_is_not_passed_on_as_exact() {
        let estimated =
            json!({"rows": [{"id": "a"}], "total": 60000, "total_is_estimate": true, "next": "c"});
        let exact = json!({"rows": [{"id": "a"}], "total": 1});
        // Without the flag the caller cannot tell, so the estimated total is not given.
        assert_eq!(
            rendered(rows(vec![]), estimated.clone()).await,
            json!({"items": [{"id": "a"}], "total": null})
        );
        assert_eq!(
            rendered(rows(vec![]), exact.clone()).await,
            json!({"items": [{"id": "a"}], "total": 1})
        );
        // With the flag carried, the estimate is given and said to be one.
        let carry = vec![
            Out::new("more", "next"),
            Out::new("approx", "total_is_estimate"),
        ];
        assert_eq!(
            rendered(rows(carry.clone()), estimated).await,
            json!({"items": [{"id": "a"}], "total": 60000, "approx": true, "more": "c"})
        );
        assert_eq!(
            rendered(rows(carry), exact).await,
            json!({"items": [{"id": "a"}], "total": 1, "approx": false, "more": null})
        );
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(
                HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    fn uri(s: &str) -> Uri {
        s.parse().unwrap()
    }

    /// The list a build may not claim from is held against the routes the router mounts: every
    /// string literal of the non-test code of this crate that is a path under `/api/` names a first
    /// segment, and each is in [`OBOP_FIRST_SEGMENTS`] (a segment that starts a parameter is the
    /// model route). A new route with a new first segment fails here until it is listed, so a
    /// build can never be handed a prefix that obop serves itself.
    #[test]
    fn every_first_segment_the_router_mounts_is_reserved() {
        use crate::src_scan::{non_test, read_tree};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = BTreeMap::new();
        read_tree(&root, &root, &mut files);
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for (path, lexed) in non_test(&files) {
            for (_, _, text) in &lexed.strings {
                let Some(rest) = text.strip_prefix("/api/") else {
                    continue;
                };
                let first = rest.split(['/', '?', ' ']).next().unwrap_or("");
                if first.is_empty() || first.starts_with('{') {
                    continue;
                }
                seen.insert(first.to_string());
                assert!(
                    OBOP_FIRST_SEGMENTS.contains(&first),
                    "{path}: the path {text:?} has the first segment {first:?}, which OBOP_FIRST_SEGMENTS does not hold: add it, so that no build can take it"
                );
            }
        }
        // The scan sees the routes it is meant to see.
        for must in [
            "auth",
            "approve",
            "blobs",
            "commands",
            "drive",
            "meta",
            "openapi.json",
        ] {
            assert!(
                seen.contains(must),
                "the scan did not find {must}: {seen:?}"
            );
        }
        // The list holds no name twice and is sorted.
        let mut sorted = OBOP_FIRST_SEGMENTS.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted, OBOP_FIRST_SEGMENTS);
    }

    #[test]
    fn the_bearer_reader_takes_one_bearer_header_and_nothing_else() {
        let r = KeyReader::bearer();
        let key = |h: HeaderMap| r.read(&h, &uri("/x"));
        assert_eq!(
            key(headers(&[("authorization", "Bearer abc")])),
            Credential::Key("abc".into())
        );
        assert_eq!(
            key(headers(&[("authorization", "bearer abc")])),
            Credential::Key("abc".into())
        );
        for none in [
            headers(&[]),
            headers(&[("authorization", "Basic abc")]),
            headers(&[("authorization", "Bearer")]),
            headers(&[("authorization", "Bearer a b")]),
            headers(&[("authorization", "Bearer a"), ("authorization", "Bearer b")]),
            headers(&[("x-api-key", "abc")]),
        ] {
            assert_eq!(key(none), Credential::Absent);
        }
        let long = format!("Bearer {}", "a".repeat(KEY_MAX + 1));
        assert_eq!(
            key(headers(&[("authorization", &long)])),
            Credential::Absent
        );
    }

    #[test]
    fn a_header_reader_and_a_query_reader_read_their_own_place_only() {
        let h = KeyReader::header("X-Api-Key");
        assert_eq!(
            h.read(&headers(&[("x-api-key", "k1")]), &uri("/x")),
            Credential::Key("k1".into())
        );
        assert_eq!(
            h.read(
                &headers(&[("authorization", "Bearer k1")]),
                &uri("/x?x-api-key=k1")
            ),
            Credential::Absent
        );
        assert!(!h.reads_url());
        let q = KeyReader::query("key");
        assert!(q.reads_url());
        assert_eq!(
            q.read(&headers(&[]), &uri("/x?a=1&key=k2")),
            Credential::Key("k2".into())
        );
        assert_eq!(
            q.read(&headers(&[]), &uri("/x?key=k2&key=k3")),
            Credential::Absent,
            "twice is no key"
        );
        assert_eq!(
            q.read(&headers(&[("authorization", "Bearer k2")]), &uri("/x")),
            Credential::Absent
        );
        let s = KeyReader::header_with_scheme("x-token", "Token");
        assert_eq!(
            s.read(&headers(&[("x-token", "token k4")]), &uri("/x")),
            Credential::Key("k4".into())
        );
    }

    #[test]
    fn paths_are_static_segments_and_whole_segment_parameters() {
        assert_eq!(segments("/").unwrap().len(), 0);
        assert_eq!(
            segments("/notices/{id}/photos").unwrap(),
            [Ok("notices"), Err("id"), Ok("photos")]
        );
        for bad in [
            "",
            "notices",
            "/notices/",
            "//a",
            "/a//b",
            "/a/{}",
            "/a/{*rest}",
            "/a/b{id}",
            "/a/{id}x",
            "/a/{1x}",
            "/a/%41",
            "/a?x=1",
            "/a b",
            "/a/:id",
        ] {
            assert!(segments(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_day_of_a_counter_is_the_utc_date() {
        assert_eq!(day_of(0), "19700101");
        assert_eq!(day_of(1_700_000_000), "20231114");
        assert_eq!(day_of(951_782_399), "20000228");
        assert_eq!(day_of(951_782_400), "20000229");
    }

    #[test]
    fn a_conversion_refuses_what_is_not_the_kind() {
        assert_eq!(convert(Kind::Int, "-12", "x").unwrap(), json!(-12));
        for bad in [
            "",
            "+1",
            "1.5",
            "1e3",
            "x",
            "99999999999999999999",
            "-",
            " 1",
        ] {
            assert!(convert(Kind::Int, bad, "x").is_err(), "{bad:?}");
        }
        assert_eq!(convert(Kind::Bool, "true", "x").unwrap(), json!(true));
        assert!(convert(Kind::Bool, "yes", "x").is_err());
        assert_eq!(convert(Kind::Text, "a b", "x").unwrap(), json!("a b"));
    }

    async fn body_text(r: Response) -> String {
        let bytes = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        String::from_utf8_lossy(&bytes).to_string()
    }

    fn teapot() -> ErrorShape {
        ErrorShape::new("test", |r| {
            Shaped::new(
                418,
                "text/plain; charset=utf-8",
                format!("{} {} {} {}", r.kind.as_str(), r.status, r.code, r.message),
            )
        })
    }

    #[tokio::test]
    async fn only_a_marked_refusal_takes_the_shape_and_its_headers_stay() {
        // A refusal obop made: shaped, with its Retry-After kept and its length recomputed.
        let mut r = api_error(StatusCode::TOO_MANY_REQUESTS, "x", "rate_limited", "h");
        r.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("7"));
        let r = apply_shape(
            refused(r, RefusalKind::RateLimited, "rate_limited", "wait"),
            &teapot(),
            &Asked::default(),
        );
        assert_eq!(r.status(), 418);
        assert_eq!(r.headers()[header::RETRY_AFTER], "7");
        assert_eq!(
            r.headers()[header::CONTENT_TYPE],
            "text/plain; charset=utf-8"
        );
        assert!(r.headers().get(header::CONTENT_LENGTH).is_none());
        assert_eq!(body_text(r).await, "rate_limited 429 rate_limited wait");
        // An answer with no mark (a success, or an answer of the upstream service): unchanged.
        let plain = (StatusCode::BAD_GATEWAY, "from upstream").into_response();
        let r = apply_shape(plain, &teapot(), &Asked::default());
        assert_eq!(r.status(), 502);
        assert_eq!(body_text(r).await, "from upstream");
    }

    #[tokio::test]
    async fn a_shape_that_cannot_be_sent_leaves_obops_own_answer() {
        for bad in [
            Shaped::new(204, "application/json", "{}"),
            Shaped::new(304, "application/json", "{}"),
            Shaped::new(101, "application/json", "{}"),
            Shaped::new(600, "application/json", "{}"),
            Shaped::new(400, "", "{}"),
            Shaped::new(400, "bad\nvalue", "{}"),
        ] {
            let shape = ErrorShape::new("broken", move |_| bad.clone());
            let r = apply_shape(
                refused(
                    api_error(StatusCode::BAD_REQUEST, "x", "bad_request", "h"),
                    RefusalKind::BadRequest,
                    "bad_request",
                    "x",
                ),
                &shape,
                &Asked::default(),
            );
            assert_eq!(r.status(), 400);
            let j: J = serde_json::from_str(&body_text(r).await).unwrap();
            assert_eq!(j["code"], "bad_request");
        }
    }

    #[tokio::test]
    async fn a_storage_fault_answer_under_a_tree_keeps_the_trees_shape() {
        use obop_commands::errors::Applied;
        use obop_storage::fault::Fault;
        let mut original = (StatusCode::OK, "{}").into_response();
        original
            .extensions_mut()
            .insert(ShapeOf(teapot(), Asked::default()));
        let r = crate::ops::replacement(Fault::Busy, Applied::None, "/api/par/x", &original);
        assert_eq!(r.status(), 418);
        assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
        assert!(r.headers().contains_key(header::RETRY_AFTER));
        assert_eq!(
            body_text(r).await,
            "unavailable 503 storage_busy the server is busy, try again"
        );
        // Outside a tree with a shape, the answer of D74 is unchanged.
        let plain = (StatusCode::OK, "{}").into_response();
        let r = crate::ops::replacement(Fault::Busy, Applied::None, "/api/par/x", &plain);
        assert_eq!(r.status(), 503);
        let j: J = serde_json::from_str(&body_text(r).await).unwrap();
        assert_eq!(j["code"], "storage_busy");
    }

    #[tokio::test]
    async fn an_answer_the_route_cannot_render_is_an_internal_refusal_in_the_shape() {
        let r = Route::new("t.x", "t@1", Verb::Get, "/x", "party.get", "base.user")
            .render(Render::Record(vec![Out::same("id")]));
        let resp = super::render(&r, json!([1, 2]));
        assert_eq!(resp.status(), 500);
        let shaped = apply_shape(resp, &teapot(), &Asked::default());
        assert_eq!(shaped.status(), 418);
        assert_eq!(
            body_text(shaped).await,
            "internal 500 route_shape the command answered in a shape this route does not render"
        );
    }

    /// Without a shape the same answer is obop's own: the 500 and its JSON with the code word. A
    /// tree that passed `validate` cannot give it (a render is checked against the command's
    /// facts at start), so no request through the router reaches it; it is the guard against a
    /// command that answers otherwise than it declared.
    #[tokio::test]
    async fn an_answer_the_route_cannot_render_stays_obops_500_without_a_shape() {
        let r = Route::new("t.x", "t@1", Verb::Get, "/x", "party.get", "base.user")
            .render(Render::Record(vec![Out::same("id")]));
        let resp = super::render(&r, json!([1, 2]));
        assert_eq!(resp.status(), 500);
        let j: J = serde_json::from_str(&body_text(resp).await).unwrap();
        assert_eq!(j["code"], "route_shape");
    }

    #[tokio::test]
    async fn a_refusal_a_shape_answers_with_a_2xx_still_failed_for_the_storage_fault_layer() {
        use obop_commands::errors::{Applied, applied};
        use obop_storage::fault::{Fault, Outcome};
        let ok = ErrorShape::new("always ok", |_| Shaped::new(200, "text/plain", "ok"));
        let r = apply_shape(
            refused(
                api_error(StatusCode::BAD_REQUEST, "x", "bad_request", "h"),
                RefusalKind::CommandRefused,
                "bad_request",
                "x",
            ),
            &ok,
            &Asked::default(),
        );
        assert_eq!(r.status(), 200);
        assert!(is_refusal(&r));
        // A request that committed a change and then met a fault: a 503 with "partial", never the
        // shaped 200 (D74).
        let wrote = Outcome {
            fault: Some(Fault::Busy),
            wrote: true,
            ..Default::default()
        };
        assert_eq!(
            applied(Fault::Busy, &wrote, is_refusal(&r)),
            Some(Applied::Partial)
        );
        // A real success keeps its own answer, as before.
        let success = (StatusCode::OK, "{}").into_response();
        assert!(!is_refusal(&success));
        assert_eq!(applied(Fault::Busy, &wrote, is_refusal(&success)), None);
    }

    #[tokio::test]
    async fn the_shape_is_told_the_route_and_the_values_of_its_path_and_query() {
        let shape = ErrorShape::new("echo", |r| {
            Shaped::new(
                400,
                "text/plain",
                format!(
                    "{:?} {:?} {:?} {:?}",
                    r.route,
                    r.path_value("id"),
                    r.query_value("limit"),
                    r.query_value("missing")
                ),
            )
        });
        let asked = Asked {
            route: Some("t.get".into()),
            path: vec![("id".into(), "p1".into())],
            query: vec![("limit".into(), "x".into())],
        };
        let r = apply_shape(
            refused(
                api_error(StatusCode::BAD_REQUEST, "x", "bad_request", "h"),
                RefusalKind::BadRequest,
                "bad_request",
                "x",
            ),
            &shape,
            &asked,
        );
        assert_eq!(
            body_text(r).await,
            r#"Some("t.get") Some("p1") Some("x") None"#
        );
        // A refusal built by hand, as a customer's test of its shape builds one.
        let path = vec![("id".to_string(), "p2".to_string())];
        let told = Refusal::new(RefusalKind::NotFound, 400, "record_not_found", "gone").of_route(
            "t.get",
            &path,
            &[],
        );
        assert_eq!(
            (told.route, told.path_value("id")),
            (Some("t.get"), Some("p2"))
        );
    }

    #[test]
    fn a_shape_is_told_the_routes_path_and_query_values_and_never_the_key_or_a_header() {
        let route = Route::new("r", "c@1", Verb::Get, "/n/{id}", "party.get", "base.user")
            .bind(Bind::path("id", "id"))
            .bind(Bind::query("limit", "limit").int())
            .bind(Bind::query("twice", "twice"))
            .bind(Bind::query("key", "key"))
            .bind(Bind::header("trace", "x-trace"));
        let uri: Uri = "/api/n/p1?limit=7&twice=a&twice=b&key=secret-key&other=z"
            .parse()
            .unwrap();
        let params = vec![("id".to_string(), "p1".to_string())];
        let pairs = |v: &[(String, String)]| {
            v.iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("&")
        };
        // A key in a header: the route's path and query values, once each; never a header.
        let a = shape_inputs(&KeyReader::bearer(), &route, &uri, &params);
        assert_eq!(pairs(&a.path), "id=p1");
        assert_eq!(pairs(&a.query), "limit=7&key=secret-key");
        // A key in the query: that parameter is never told, even when a route binds it.
        let a = shape_inputs(&KeyReader::query("key"), &route, &uri, &params);
        assert_eq!(pairs(&a.path), "id=p1");
        assert_eq!(pairs(&a.query), "limit=7");
        // A reader of its own that reads the URI: obop cannot know where the key is, so nothing.
        let custom = KeyReader::custom("own", &[], true, |_, _| Credential::Absent);
        let a = shape_inputs(&custom, &route, &uri, &params);
        assert!(a.path.is_empty() && a.query.is_empty(), "{a:?}");
    }

    #[test]
    fn every_kind_has_its_own_word() {
        let words: BTreeSet<&str> = RefusalKind::ALL.iter().map(|k| k.as_str()).collect();
        assert_eq!(words.len(), RefusalKind::ALL.len());
    }

    #[test]
    fn a_render_takes_the_named_fields_and_never_adds_one() {
        let row = json!({"id": "1", "name": "a", "secret": "no"});
        let out = pick(&row, &[Out::new("title", "name"), Out::same("missing")]);
        assert_eq!(out, json!({"title": "a", "missing": null}));
    }

    #[test]
    fn a_single_bind_reads_the_parts_of_a_request() {
        let route = Route::new(
            "r",
            "c@1",
            Verb::Post,
            "/n/{id}",
            "party.update",
            "base.user",
        )
        .bind(Bind::path("id", "id"))
        .bind(Bind::query("limit", "limit").int())
        .bind(Bind::body("name", "title").required())
        .bind(Bind::header("note", "x-note"))
        .bind(Bind::fixed("kind", json!("fixed")));
        let h = headers(&[("x-note", "hello")]);
        let v = build_input(
            &route,
            &h,
            &uri("/n/7?limit=5"),
            &[("id".into(), "7".into())],
            br#"{"title":"T","other":1}"#,
        )
        .unwrap();
        let j = v.to_json();
        assert_eq!(
            j,
            json!({"id": "7", "limit": 5, "name": "T", "note": "hello", "kind": "fixed"})
        );
        let missing = build_input(
            &route,
            &h,
            &uri("/n/7"),
            &[("id".into(), "7".into())],
            b"{}",
        );
        assert!(missing.unwrap_err().contains("body field title"));
        let twice = build_input(
            &route,
            &h,
            &uri("/n/7?limit=1&limit=2"),
            &[("id".into(), "7".into())],
            br#"{"title":"T"}"#,
        );
        assert!(twice.unwrap_err().contains("twice"));
        let notjson = build_input(
            &route,
            &h,
            &uri("/n/7"),
            &[("id".into(), "7".into())],
            b"[1]",
        );
        assert!(notjson.unwrap_err().contains("JSON object"));
    }
}
