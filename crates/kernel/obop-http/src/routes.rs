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
//! upstream service (R3, `passthrough.rs`), with an owner switch an operator flips. Not here: binary
//! routes and the limit for open routes (R4), the contract documents, `obop routes status` and the
//! sealed-pepper counters (R5).

use super::{
    AuthRejection, HttpState, api_error, api_not_found_response, blocking, request_language,
    respond, unavailable,
};
use crate::document;
pub use crate::document::ErrorMap;
use crate::passthrough::{self, Fallback, Gates, Owner, Pass, Rt, SERVED_BY, Upstream};
use axum::{
    Router,
    body::Body,
    extract::{RawPathParams, Request},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::MethodRouter,
};
use obop_commands::route_owner::{self, RouteTarget};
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
pub const COUNTER_DAYS: u64 = 28;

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

/// What a key reader found in a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Credential {
    Key(String),
    /// No credential, or more than one place that has one (never a guess between them).
    Absent,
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
            read: Arc::new(read),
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
    /// Request headers a browser may send besides the ones the key reader reads and
    /// `content-type`, `accept` and `accept-language`, and the ones a `Header` bind reads.
    pub request_headers: Vec<String>,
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
            request_headers: Vec::new(),
            cache: None,
            body_limit: BODY_LIMIT_DEFAULT,
            rate_per_minute: None,
            ok_status: None,
            pass: None,
            errors: Vec::new(),
        }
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

    pub fn allow_header(mut self, name: &str) -> Self {
        self.request_headers.push(name.to_ascii_lowercase());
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
    pub routes: Vec<Route>,
    /// The one upstream service that routes (and the fallback) of this tree can be handed to.
    pub upstream: Option<Upstream>,
}

impl RouteTree {
    pub fn new(module: &str, prefix: &str) -> Self {
        Self {
            module: module.to_string(),
            prefix: prefix.to_string(),
            reader: KeyReader::bearer(),
            key_in_url: false,
            cors: CorsMode::None,
            routes: Vec::new(),
            upstream: None,
        }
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

    pub fn route(mut self, r: Route) -> Self {
        self.routes.push(r);
        self
    }

    fn mode_of(&self, r: &Route) -> CorsMode {
        r.cors.unwrap_or(self.cors)
    }

    /// The request headers a browser may send to `r`, lower case.
    pub(crate) fn allowed_headers(&self, r: &Route) -> Vec<String> {
        let mut v: Vec<String> = ["content-type", "accept", "accept-language"]
            .into_iter()
            .map(String::from)
            .chain(self.reader.headers.iter().cloned())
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
            let facts = d.command_facts(&r.command).ok_or_else(|| {
                RouteError(at(&format!("the command {:?} does not exist", r.command)))
            })?;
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
            if !groups.contains(&r.group) {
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
            if r.render == Render::Document && !facts.document {
                return bad(at(&format!(
                    "Render::Document needs a command registered with `register_document`, and {:?} is not one",
                    r.command
                )));
            }
            if r.render != Render::Document && facts.document {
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
            for h in &r.request_headers {
                header_ok(h).map_err(|e| RouteError(at(&e)))?;
            }
            for h in &t.reader.headers {
                if HeaderName::from_bytes(h.as_bytes()).is_err() {
                    return bad(at(&format!(
                        "the key reader names {h:?}, which is not a header"
                    )));
                }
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
            if let Some(p) = params.iter().find(|p| !bound_params.contains(*p)) {
                return bad(at(&format!(
                    "the path parameter {{{p}}} fills no input, so a caller could change it and nothing would notice"
                )));
            }
            check_render(r, &facts).map_err(|e| RouteError(at(&e)))?;
        }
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
        let key = match who {
            Some(w) => format!("routes.calls:{day}:{route}:{owner}:{w}"),
            None => format!("routes.calls:{day}:{route}:{owner}"),
        };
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
    obop_commands::audit::rfc3339(secs)[..10].replace('-', "")
}

pub(crate) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Count one call of `route` today for `who` (Decision 17), and in the total of the route. A day's
/// count lives until 28 days after the day ends. A store that refuses the count is let go: a count
/// must not close a route.
pub(crate) fn count(state: &HttpState, route: &str, owner: &str, who: &str) {
    let now = now_secs();
    let ttl_ms = (COUNTER_DAYS * 86_400 + (86_400 - now % 86_400)) * 1000;
    let day = day_of(now);
    let b = &state.shared.backend;
    let _ = b.counter_add(
        &format!("routes.calls:{day}:{route}:{owner}"),
        ttl_ms,
        false,
    );
    let _ = b.counter_add(
        &format!("routes.calls:{day}:{route}:{owner}:{who}"),
        ttl_ms,
        false,
    );
}

// ---- the router of one tree -----------------------------------------------------------------

const OWNER_LOCAL: &str = "local";
const EXPOSE: &str = "Retry-After, X-Obop-Contract, ETag, WWW-Authenticate";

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
        mr = mr.fallback(move || {
            let allow_text = allow_text.clone();
            async move { tag(method_not_allowed(&allow_text)) }
        });
        router = router.route(path, mr);
    }
    let (s, t) = (state.clone(), tree.clone());
    router.fallback(move |req: Request| {
        let (s, t) = (s.clone(), t.clone());
        async move { serve_fallback(s, t, req).await }
    })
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
        return api_not_found_response();
    };
    let Some(rt) = upstream_of(&state, &tree) else {
        return api_not_found_response();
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
        Err(e) => served_local(unavailable(&e)),
        Ok(Owner::Local) => served_local(api_not_found_response()),
        Ok(Owner::Upstream) => {
            let target = passthrough::target_of_route(&tree, &route, f.relay_writes);
            let resp = passthrough::serve(state.clone(), rt, target, parts, body).await;
            finish(resp, &state, &tree, &route, origin.as_deref())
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
    let mut r = api_error(
        StatusCode::METHOD_NOT_ALLOWED,
        "this route does not answer this method",
        "method_not_allowed",
        "The Allow header lists the methods of the route.",
    );
    if let Ok(v) = HeaderValue::from_str(allow) {
        r.headers_mut().insert(header::ALLOW, v);
    }
    r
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
/// answer its mode allows. The wildcard origin is written only for `Open`.
fn finish(
    mut resp: Response,
    state: &HttpState,
    tree: &RouteTree,
    route: &Route,
    origin: Option<&str>,
) -> Response {
    let success = resp.status().is_success();
    let hs = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&route.contract) {
        hs.insert("x-obop-contract", v);
    }
    // The answer depends on the key, so a cache must tell callers apart by the headers the reader
    // looks at. (A key in the URL is part of the cache key already.)
    for h in &tree.reader.headers {
        if let Ok(v) = HeaderValue::from_str(h) {
            hs.append(header::VARY, v);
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
    match tree.mode_of(route) {
        CorsMode::None => {}
        CorsMode::Open => {
            hs.insert(
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            );
            hs.insert(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                HeaderValue::from_static(EXPOSE),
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
                    HeaderValue::from_static(EXPOSE),
                );
            }
        }
    }
    resp
}

fn bad_request(what: &str) -> Response {
    api_error(
        StatusCode::BAD_REQUEST,
        what,
        "bad_request",
        "The contract of the route says which parts of the request it reads.",
    )
}

/// The key of the request, and the principal it names, or the refusal and what to count it as.
fn authenticate(
    state: &HttpState,
    tree: &RouteTree,
    route: &Route,
    h: &HeaderMap,
    uri: &Uri,
) -> Result<(Principal, String), (AuthRejection, &'static str)> {
    let Credential::Key(key) = tree.reader.read(h, uri) else {
        return Err((AuthRejection::Unauthorized, "anonymous"));
    };
    let door = ServiceUse {
        contract: Some(&route.contract),
        via: &route.id,
    };
    match state.auth.resolve_service(&key, door) {
        Ok(p) if p.kind == PrincipalKind::Service => Ok((p, key)),
        Ok(_) | Err(ServiceError::Unknown) => Err((AuthRejection::Unauthorized, "unknown")),
        Err(ServiceError::WrongSurface) => Err((AuthRejection::ServiceNotHere, "refused")),
        Err(ServiceError::RateLimited { retry_after }) => {
            Err((AuthRejection::RateLimited(retry_after), "refused"))
        }
        Err(ServiceError::Unavailable(why)) => {
            Err((AuthRejection::Unavailable(why), "unavailable"))
        }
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
    let done = |resp: Response| finish(resp, &state, &tree, route, origin.as_deref());

    // A route an upstream service can answer: who answers is read now, and the upstream service
    // judges the caller's key, so a forwarded call is not checked here (D102 Decision 15).
    if let Some(pass) = route.pass
        && let Some(rt) = upstream_of(&state, &tree)
    {
        match owner_now(&state, &route.id, pass.start).await {
            Err(e) => return done(served_local(unavailable(&e))),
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
        let r = finish(resp, &state, &tree, route, origin.as_deref());
        if route.pass.is_some() {
            served_local(r)
        } else {
            r
        }
    };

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
                    count(&s, &r.id, OWNER_LOCAL, who);
                }
                Err(rej)
            }
        }
    })
    .await;
    let (principal, key) = match auth {
        Ok(x) => x,
        Err(rej) => return done(rej.into_response()),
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
        return done(api_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "the request body is larger than this route reads",
            "payload_too_large",
            "The contract of the route says how large a body may be.",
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
        return Some(respond(Err(CallError::Forbidden(route.command.clone()))));
    }
    if let Some(n) = route.rate_per_minute
        && let Err(wait) = obop_storage::limit::hit(
            &*state.shared.backend,
            &format!("routes.rate:{}:{}", route.id, p.id),
            u64::from(n),
            60_000,
        )
    {
        return Some(AuthRejection::RateLimited(wait).into_response());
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
    let input = match build_input(route, h, uri, params, body) {
        Ok(v) => v,
        Err(why) => return bad_request(&why),
    };
    let _lang = obop_commands::locale::scope(lang);
    let session = state.shared.vault(key, false);
    let out = match session.with(|vault| {
        state
            .dispatcher
            .call(Surface::Rest, &p, vault, &route.command, &input)
    }) {
        Ok(r) => r,
        Err(e) => return unavailable(&e),
    };
    match out {
        Ok(r) if route.render == Render::Document => document::answer(route, &r.value),
        Ok(r) => render(route, r.value.to_json()),
        Err(e) => document::refusal(route, &e, &input).unwrap_or_else(|| respond(Err(e))),
    }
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
    api_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "the command answered in a shape this route does not render",
        "route_shape",
        "The route was declared for another answer; tell the operator.",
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
