//! The errors that a route may expose and the callback that shapes them for its contract.

use serde_json::Value as J;
use std::sync::Arc;

/// Why a route refused a request. A tree's [`ErrorShape`] sees this and answers in the shape of
/// the contract it keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RefusalKind {
    /// No key the reader can use: none, a place that holds two, or more candidates than
    /// `CANDIDATES_MAX` (obop: 401, no body).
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
