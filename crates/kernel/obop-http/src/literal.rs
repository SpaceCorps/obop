//! Literal response headers of a route tree (D102 Decision 20).
//!
//! An outside contract may fix the headers of its answers to the byte: a hand-written list of CORS
//! headers per route, no header of obop's own, the headers of an upstream service as they came.
//! [`Literal`] is that list. The build declares it for a tree or for one route as name and value
//! pairs, and the route sends exactly those pairs on every answer it makes, a refusal included,
//! and none of the headers that obop generates for a route (the cross-origin answer of a
//! `CorsMode`, `Vary` for the key headers, the default `Cache-Control`). [`Preflight`] is the exact
//! answer to `OPTIONS` on the route.
//!
//! **Where the pairs come from.** Only from the build. A pair is text in the code of the build,
//! checked once at start ([`Literal::check`]); nothing of a request (its `Origin`, a header, the
//! path) is ever copied into one, so a caller cannot put a header into an answer, and a preflight
//! answers the same to every origin. A name that would break the framing of the message or set a
//! cookie is refused at start, and so is a name in the namespace of obop (`x-obop-*`), which says
//! how obop itself answered; see [`refused_name`] for the whole list and the reason of each part.
//!
//! **What stays.** A literal policy does not make the answer bare. The status, `Content-Type` and
//! the framing of the body are the answer's own; `Retry-After`, `Allow`, `ETag` and
//! `WWW-Authenticate` are what the answer needs to be understood; an answer of a `Render::Document`
//! route keeps `X-Content-Type-Options: nosniff` (Decision 19) and, below 400, the command's own
//! headers. Names are compared in lower case and a message of HTTP/1.1 carries them in lower case,
//! as every answer of obop does, so what is exact is the set of names and the bytes of each value.
//! The order of the lines is not promised.

use axum::{
    body::Body,
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::Response,
};
use obop_commands::document::{HEADER_VALUE_MAX, header_name_ok, header_value_ok};

/// The most pairs one list holds.
pub const LITERAL_HEADERS_MAX: usize = 32;

/// The headers a route sends, as the build wrote them (Decision 20).
///
/// Without a `Literal` a route's headers are generated, as before. With one, they are these pairs
/// and what the answer needs of its own (see the module text). An empty `Literal` is the way to say
/// "nothing of obop's in the cross-origin or cache headers of this route": it sends none.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Literal {
    headers: Vec<(String, String)>,
    preflight: Option<Preflight>,
}

impl Literal {
    /// A policy that sends no header of its own.
    pub fn new() -> Self {
        Self::default()
    }

    /// Send `name: value` on every answer. The name is kept in lower case. A value may be empty. A
    /// name given twice is refused at start: write the values as one line, as a list header is
    /// allowed to be.
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers
            .push((name.to_ascii_lowercase(), value.to_string()));
        self
    }

    /// The exact answer to `OPTIONS` on a route with this policy. Without one, a request that
    /// carries `Access-Control-Request-Method` is refused with an empty 403, as for a route whose
    /// `CorsMode` is `None`.
    pub fn preflight(mut self, p: Preflight) -> Self {
        self.preflight = Some(p);
        self
    }

    /// The pairs, in the order the build wrote them.
    pub fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    pub(crate) fn preflight_answer(&self) -> Option<Response> {
        self.preflight.as_ref().map(Preflight::answer)
    }

    /// Refuse a list that could break an answer, once, at start. The text names a header, never a
    /// value.
    pub fn check(&self) -> Result<(), String> {
        check_pairs(&self.headers, "a literal header")?;
        if let Some(p) = &self.preflight {
            p.check()?;
        }
        Ok(())
    }

    /// Put the pairs on an answer. A pair replaces a header of the same name that the answer
    /// already has: the build's list is the contract of the route, and a command's `Cache-Control`
    /// or a default does not outrank it.
    pub(crate) fn apply(&self, hs: &mut HeaderMap) {
        put(hs, &self.headers);
    }
}

/// The exact answer to a preflight (`OPTIONS`) of a route: a status, the headers and no body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preflight {
    status: u16,
    headers: Vec<(String, String)>,
}

impl Preflight {
    /// An answer with this status: 200, 204 or a 4xx (a contract may refuse a method with 405).
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
        }
    }

    /// `name: value`, under the rules of [`Literal::header`].
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers
            .push((name.to_ascii_lowercase(), value.to_string()));
        self
    }

    fn check(&self) -> Result<(), String> {
        if !matches!(self.status, 200 | 204 | 400..=499) {
            return Err(format!(
                "a literal preflight answers 200, 204 or a 4xx, not {}",
                self.status
            ));
        }
        check_pairs(&self.headers, "a header of the literal preflight")
    }

    fn answer(&self) -> Response {
        let mut r = Response::new(Body::empty());
        *r.status_mut() = StatusCode::from_u16(self.status).unwrap_or(StatusCode::NO_CONTENT);
        put(r.headers_mut(), &self.headers);
        r
    }
}

fn put(hs: &mut HeaderMap, pairs: &[(String, String)]) {
    for (n, v) in pairs {
        if let (Ok(n), Ok(v)) = (
            HeaderName::from_bytes(n.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            hs.insert(n, v);
        }
    }
}

/// Why a name may not be a literal header, or `None`. The name is in lower case.
///
/// - **The framing and the connection**: the hop-by-hop headers of RFC 9110, `host`, `expect`,
///   `content-length`, `content-encoding` and `content-range`. A fixed value on every answer lies
///   about the length or the coding of one of them, or ends a message early.
/// - **Cookies**: `set-cookie`, `set-cookie2` and `cookie`. A route is served on the origin of the
///   instance, whose sign-in cookies a fixed cookie could replace.
/// - **What the answer says of itself**: `content-type`, `retry-after`, `allow`, `etag`,
///   `last-modified`, `location` and `www-authenticate`. They differ from answer to answer, and the
///   one answer that has the right one must not be overwritten by a fixed one.
/// - **Where it came from**: `date`, `server`, `via`, `alt-svc`, `forwarded` and `x-forwarded-*`,
///   which say how a message travelled, and `x-obop-*`, which is how obop says what it did (a
///   build could otherwise forge `X-Obop-Served-By: breaker`).
///
/// Everything else is the build's, the cross-origin, cache, security and `Vary` headers included.
pub fn refused_name(name: &str) -> Option<&'static str> {
    const FRAMING: &[&str] = &[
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
        "expect",
        "content-length",
        "content-encoding",
        "content-range",
    ];
    const COOKIES: &[&str] = &["set-cookie", "set-cookie2", "cookie"];
    const OWN: &[&str] = &[
        "content-type",
        "retry-after",
        "allow",
        "etag",
        "last-modified",
        "location",
        "www-authenticate",
    ];
    const ORIGIN: &[&str] = &["date", "server", "via", "alt-svc", "forwarded"];
    if FRAMING.contains(&name) {
        return Some("it belongs to the framing of the message or to the connection");
    }
    if COOKIES.contains(&name) {
        return Some("a route may not set or read a cookie");
    }
    if OWN.contains(&name) {
        return Some("the answer itself says it, and it differs from answer to answer");
    }
    if ORIGIN.contains(&name) || name.starts_with("x-forwarded-") || name.starts_with("x-obop-") {
        return Some(
            "it says how the message travelled or what obop did, and is not the build's to fix",
        );
    }
    None
}

fn check_pairs(pairs: &[(String, String)], what: &str) -> Result<(), String> {
    if pairs.len() > LITERAL_HEADERS_MAX {
        return Err(format!(
            "{what}s are at most {LITERAL_HEADERS_MAX} in one list"
        ));
    }
    let mut seen: Vec<&str> = Vec::new();
    for (n, v) in pairs {
        if !header_name_ok(n) || HeaderName::from_bytes(n.as_bytes()).is_err() {
            return Err(format!("{n:?} is not a header name"));
        }
        if let Some(why) = refused_name(n) {
            return Err(format!("{n:?} may not be {what}: {why}"));
        }
        if seen.contains(&n.as_str()) {
            return Err(format!(
                "{n:?} is given twice; write its values as one line"
            ));
        }
        seen.push(n);
        if !header_value_ok(v) || HeaderValue::from_str(v).is_err() {
            return Err(format!(
                "the value of {n:?} is not one line of visible text of at most {HEADER_VALUE_MAX} characters"
            ));
        }
    }
    let value = |name: &str| {
        pairs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.trim().to_ascii_lowercase())
    };
    let origin = value("access-control-allow-origin");
    if origin.as_deref() == Some("null") {
        return Err(
            "Access-Control-Allow-Origin: null would let any sandboxed page read the answer".into(),
        );
    }
    if origin.as_deref() == Some("*")
        && value("access-control-allow-credentials").as_deref() == Some("true")
    {
        return Err(
            "Access-Control-Allow-Origin: * with Access-Control-Allow-Credentials: true is refused by browsers, and a build that wrote it meant something else".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_names_and_values_is_accepted_and_kept_in_lower_case() {
        let l = Literal::new()
            .header("Access-Control-Allow-Origin", "*")
            .header("Access-Control-Allow-Methods", "GET, OPTIONS")
            .header("Cache-Control", "no-store")
            .header("X-Empty", "");
        assert_eq!(l.check(), Ok(()));
        assert_eq!(l.headers()[0].0, "access-control-allow-origin");
        let mut hs = HeaderMap::new();
        hs.insert("cache-control", HeaderValue::from_static("public"));
        l.apply(&mut hs);
        assert_eq!(hs["cache-control"], "no-store", "a literal pair replaces");
        assert_eq!(hs["x-empty"], "");
    }

    #[test]
    fn a_name_that_breaks_the_framing_or_sets_a_cookie_is_refused() {
        for name in [
            "content-length",
            "transfer-encoding",
            "connection",
            "content-encoding",
            "content-range",
            "te",
            "upgrade",
            "set-cookie",
            "set-cookie2",
            "cookie",
            "content-type",
            "x-obop-served-by",
            "x-obop-contract",
            "x-forwarded-for",
            "server",
        ] {
            let e = Literal::new().header(name, "x").check().unwrap_err();
            assert!(e.contains(name), "{name}: {e}");
            let e = Literal::new()
                .preflight(Preflight::new(204).header(name, "x"))
                .check()
                .unwrap_err();
            assert!(e.contains(name), "preflight {name}: {e}");
        }
    }

    #[test]
    fn a_value_with_a_line_break_a_control_character_or_a_high_byte_is_refused() {
        for v in [
            "a\r\nset-cookie: x=1",
            "a\nb",
            "a\rb",
            "a\0b",
            "caf\u{e9}",
            "a\x7f",
        ] {
            assert!(Literal::new().header("x-note", v).check().is_err(), "{v:?}");
        }
        assert!(
            Literal::new()
                .header("x-note", &"a".repeat(HEADER_VALUE_MAX + 1))
                .check()
                .is_err()
        );
        assert!(
            Literal::new()
                .header("x-note", &"a".repeat(HEADER_VALUE_MAX))
                .check()
                .is_ok()
        );
        assert!(Literal::new().header("x-note", "a\tb c").check().is_ok());
    }

    #[test]
    fn a_name_that_is_not_a_header_a_name_given_twice_and_too_many_are_refused() {
        assert!(Literal::new().header("bad name", "x").check().is_err());
        assert!(Literal::new().header("", "x").check().is_err());
        let twice = Literal::new().header("vary", "a").header("Vary", "b");
        assert!(twice.check().unwrap_err().contains("twice"));
        let mut many = Literal::new();
        for i in 0..=LITERAL_HEADERS_MAX {
            many = many.header(&format!("x-h{i}"), "v");
        }
        assert!(many.check().is_err());
    }

    #[test]
    fn the_wildcard_with_credentials_and_the_null_origin_are_refused() {
        let l = Literal::new()
            .header("access-control-allow-origin", "*")
            .header("access-control-allow-credentials", "true");
        assert!(l.check().is_err());
        assert!(
            Literal::new()
                .header("access-control-allow-origin", "null")
                .check()
                .is_err()
        );
        assert!(
            Literal::new()
                .header("access-control-allow-origin", "https://a.example")
                .header("access-control-allow-credentials", "true")
                .check()
                .is_ok()
        );
    }

    #[test]
    fn a_preflight_answers_200_204_or_a_4xx_with_its_own_headers_and_no_body() {
        for s in [100, 201, 205, 301, 304, 500] {
            assert!(
                Literal::new().preflight(Preflight::new(s)).check().is_err(),
                "{s}"
            );
        }
        for s in [200, 204, 403, 405] {
            let l = Literal::new().preflight(Preflight::new(s).header("X-A", "b"));
            assert!(l.check().is_ok(), "{s}");
            let r = l.preflight_answer().unwrap();
            assert_eq!(r.status().as_u16(), s);
            assert_eq!(r.headers()["x-a"], "b");
        }
        assert!(Literal::new().preflight_answer().is_none());
    }
}
