//! A route that answers as its command says (D102 Decision 19, package RT1).
//!
//! `Render::Document` sends what the command's answer says (`obop_commands::document`): the status,
//! the headers and the body text as written. `Route::on_error` lets the route choose the answer of
//! the command's refusals as well: an [`ErrorMap`] per code. This file holds the answer, the check
//! of a route's maps at start, and the rule for which refusal an `ErrorMap` may answer.

use crate::routes::{Render, Route, shape_error};
use crate::{log_line, log_safe};
use axum::{
    body::Body,
    http::{HeaderName, HeaderValue, StatusCode, header},
    response::Response,
};
use obop_commands::document::{DEFAULT_CONTENT_TYPE, Document};
use obop_commands::{CallError, Value, errors};

/// The most of a refusal's own text that `{message}` puts into a body. A longer text is cut.
pub const MESSAGE_MAX: usize = 1000;

/// What a refusal of the command is answered, chosen by the route.
///
/// A command refuses with `Err("<code>: <message>")` (see `obop_commands::errors`): the map answers
/// the refusals whose text starts with its `code` and `": "` (or equals it). The code may be a code
/// of obop's table or one of the module's own (`EVENT_NOT_FOUND`); the code `*` answers every
/// refusal of the command that no other map of the route answers. A refusal that obop answers by
/// itself is never mapped: an unknown or forbidden command, an approval, a storage fault, a refused
/// key, a bad request (those are obop's own answers, `ErrorShape` of D102 shapes them).
///
/// The `body` is text written as is. `{message}` in it is replaced by the text after the code,
/// escaped for the inside of a JSON string, and cut at [`MESSAGE_MAX`] characters; it needs a JSON
/// content type. Nothing else in the body is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorMap {
    pub code: String,
    pub status: u16,
    pub content_type: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// The code that answers every refusal no other map answers.
pub const ANY: &str = "*";

impl ErrorMap {
    pub fn new(code: &str, status: u16, body: &str) -> Self {
        Self {
            code: code.to_string(),
            status,
            content_type: None,
            headers: Vec::new(),
            body: body.to_string(),
        }
    }

    /// The map for every refusal that has no map of its own.
    pub fn any(status: u16, body: &str) -> Self {
        Self::new(ANY, status, body)
    }

    pub fn content_type(mut self, value: &str) -> Self {
        self.content_type = Some(value.to_string());
        self
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    fn document(&self, message: &str) -> Document {
        let text = self.body.replace("{message}", &json_inside(message));
        Document {
            status: self.status,
            content_type: self.content_type.clone(),
            headers: self.headers.clone(),
            body: text,
        }
    }

    fn check(&self) -> Result<(), String> {
        let code_ok = self.code == ANY
            || (!self.code.is_empty()
                && self.code.len() <= 64
                && self
                    .code
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')));
        if !code_ok {
            return Err(format!(
                "the code {:?} of an error map is `*` or 1 to 64 letters, digits, _ . and -",
                self.code
            ));
        }
        if self.body.contains("{message}") && !json_type(self.content_type.as_deref()) {
            return Err(format!(
                "the map for {:?} puts {{message}} in a body that is not JSON",
                self.code
            ));
        }
        self.document("a message \"with\" quotes")
            .checked()
            .map(|_| ())
            .map_err(|e| format!("the map for {:?}: {e}", self.code))
    }
}

/// Is a content type JSON (the default, or `application/json` or `application/*+json`)?
fn json_type(ct: Option<&str>) -> bool {
    let Some(ct) = ct else { return true };
    let essence = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    essence == "application/json" || essence.ends_with("+json")
}

/// The inside of a JSON string for a text: its escapes, without the quotes, cut at
/// [`MESSAGE_MAX`] characters.
fn json_inside(text: &str) -> String {
    let cut: String = text.chars().take(MESSAGE_MAX).collect();
    let quoted = serde_json::to_string(&cut).unwrap_or_else(|_| "\"\"".to_string());
    quoted[1..quoted.len() - 1].to_string()
}

/// What a route's document settings must satisfy, checked once at start (`validate`).
pub(crate) fn check_route(r: &Route) -> Result<(), String> {
    if r.render != Render::Document {
        if r.errors.is_empty() {
            return Ok(());
        }
        return Err("`on_error` needs Render::Document: the other renders have the API's own shape for a refusal".into());
    }
    if r.ok_status.is_some() {
        return Err(
            "a Render::Document route has no `ok_status`: the command chooses the status".into(),
        );
    }
    let mut seen: Vec<&str> = Vec::new();
    for m in &r.errors {
        m.check()?;
        if seen.contains(&m.code.as_str()) {
            return Err(format!("two error maps for the code {:?}", m.code));
        }
        seen.push(&m.code);
    }
    Ok(())
}

/// The response for a document. `None` of its parts is trusted beyond [`Document::checked`].
fn respond(d: &Document) -> Response {
    let status = StatusCode::from_u16(d.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut r = Response::new(Body::from(d.body.clone()));
    *r.status_mut() = status;
    let h = r.headers_mut();
    if !matches!(d.status, 204 | 205 | 304) {
        let ct = d.content_type.as_deref().unwrap_or(DEFAULT_CONTENT_TYPE);
        if let Ok(v) = HeaderValue::from_str(ct) {
            h.insert(header::CONTENT_TYPE, v);
        }
    }
    for (name, value) in &d.headers {
        if let (Ok(n), Ok(v)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            h.insert(n, v);
        }
    }
    // A body that a browser may not guess the type of, whatever the command said.
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    // A refusal or an error is never stored by a shared cache, whatever the command said: one bad
    // answer must not become an outage for everyone behind the same cache (D102 Decision 13).
    if d.status >= 400 {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    r
}

/// The answer of a `Render::Document` route to the command's value.
pub(crate) fn answer(route: &Route, value: &Value) -> Response {
    match Document::from_value(value) {
        Ok(d) => respond(&d),
        Err(e) => {
            // An empty map is what the output gate leaves of an answer with a key a document does
            // not have (or of a command that answered nothing): the key itself is gone by now.
            let why = if matches!(value, Value::Map(m) if m.is_empty()) {
                "the answer is empty: the command answered nothing, or a key outside status, body, content_type and headers (withheld by the output gate)"
            } else {
                e.0.as_str()
            };
            log_line(&format!(
                "route {}: the answer of {} is not a document: {}",
                log_safe(&route.id),
                log_safe(&route.command),
                log_safe(why)
            ));
            shape_error()
        }
    }
}

/// The answer a route chose for a refusal of its command, or `None` when obop answers it itself.
///
/// Only a refusal that the command's own handler made is mapped (`CallError::Handler`), and only
/// when the request hit no storage fault (those are 503, with what became of the request's own
/// changes, on every route). A map for a code is skipped when the request's own input carries
/// `<code>: `, so a caller cannot choose the answer of its request by writing a code into a
/// field a handler echoes first (the rule `errors::unforge` has for obop's own table, for the
/// module's codes too).
pub(crate) fn refusal(route: &Route, e: &CallError, input: &Value) -> Option<Response> {
    if route.render != Render::Document || route.errors.is_empty() {
        return None;
    }
    let CallError::Handler(text) = e else {
        return None;
    };
    if errors::seen().fault.is_some() {
        return None;
    }
    let (head, message) = text.split_once(": ").unwrap_or((text.as_str(), ""));
    let forged = |code: &str| errors::carries(input, &format!("{code}: ").to_ascii_lowercase());
    let found = route
        .errors
        .iter()
        .find(|m| m.code == head && !forged(&m.code))
        .or_else(|| route.errors.iter().find(|m| m.code == ANY));
    let map = found?;
    match map.document(message).checked() {
        Ok(d) => {
            // A refusal is never stored by a shared cache, also when the route's map answers it
            // with a 2xx (the route's public cache rule is for its successes), and whatever the
            // map's own `cache-control` says.
            let mut r = respond(&d);
            r.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            Some(r)
        }
        Err(why) => {
            // The map was checked at start with a sample text; only a body grown past the limit
            // can fail here, and then the caller gets obop's own answer.
            log_line(&format!(
                "route {}: the map for {} cannot be sent: {}",
                log_safe(&route.id),
                log_safe(&map.code),
                log_safe(&why.0)
            ));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use obop_commands::document::refused_header;

    /// The headers that `finish` (every answer of a route) and `respond` (a document) write, read
    /// from the source, so that the list of headers a command may not set cannot fall behind the
    /// code that sets them (Decision 19, Q231). `cache-control` is the one that a command may set,
    /// by rule (below 400).
    fn written_in(src: &str, from: &str, to: &str) -> Vec<String> {
        let start = src.find(from).expect("the function is there");
        let end = start
            + src[start..]
                .find(to)
                .expect("the end of the function is there");
        let body = &src[start..end];
        let mut names = Vec::new();
        for (i, _) in body.match_indices("header::") {
            let rest = &body[i + "header::".len()..];
            let word: String = rest
                .chars()
                .take_while(|c| c.is_ascii_uppercase() || *c == '_' || c.is_ascii_digit())
                .collect();
            if !word.is_empty() {
                names.push(word.to_ascii_lowercase().replace('_', "-"));
            }
        }
        for (i, _) in body.match_indices("\"x-") {
            let rest = &body[i + 1..];
            let end = rest.find('"').unwrap();
            names.push(rest[..end].to_string());
        }
        names.sort();
        names.dedup();
        names
    }

    #[test]
    fn the_headers_a_route_sets_are_the_headers_a_command_may_not_set() {
        let routes = include_str!("routes.rs");
        let mut names = written_in(routes, "fn finish(", "fn bad_request(");
        names.extend(written_in(
            include_str!("document.rs"),
            "fn respond(",
            "/// The answer of a `Render::Document` route",
        ));
        assert!(
            names.len() >= 6,
            "the scan found too little to be trusted: {names:?}"
        );
        for n in &names {
            // The route's own cache rule is the one header a command may also write, on a success.
            if n == "cache-control" || n == "content-type" {
                continue;
            }
            assert!(
                refused_header(n).is_some(),
                "{n} is set by a route's answer, so a command must not be able to set it"
            );
        }
        assert!(names.iter().any(|n| n == "access-control-allow-origin"));
        assert!(names.iter().any(|n| n == "x-obop-contract"));
        assert!(names.iter().any(|n| n == "x-content-type-options"));
        assert!(names.iter().any(|n| n == "vary"));
    }

    #[test]
    fn a_map_answers_with_the_message_escaped_for_json_and_cut() {
        let m = ErrorMap::new("C", 400, "{\"m\":\"{message}\"}");
        let d = m.document("say \"hi\"\\n\u{1}");
        assert_eq!(d.body, "{\"m\":\"say \\\"hi\\\"\\\\n\\u0001\"}");
        let long = "x".repeat(MESSAGE_MAX + 50);
        let d = m.document(&long);
        assert_eq!(d.body.len(), MESSAGE_MAX + "{\"m\":\"\"}".len());
        // The body is parsed by nobody, but with a JSON type it stays JSON whatever the message.
        let parsed: serde_json::Value = serde_json::from_str(&m.document("a\"b").body).unwrap();
        assert_eq!(parsed["m"], "a\"b");
    }

    fn a_route() -> Route {
        Route::new("t.r", "t@1", crate::routes::Verb::Post, "/x", "m.c", "g")
            .render(Render::Document)
    }

    #[test]
    fn the_log_line_of_a_document_that_is_refused_names_the_rule_and_never_a_value() {
        use crate::log_capture::captured;
        let cases = [
            (
                Document::new(200, "{}")
                    .header("set-cookie", "sid=SECRET1")
                    .into_value(),
                "set-cookie",
            ),
            (
                Document::new(200, "{}")
                    .header(
                        "x-a",
                        "a

SECRET2",
                    )
                    .into_value(),
                "x-a",
            ),
            (
                Document::new(200, "{}")
                    .content_type("text/html")
                    .into_value(),
                "content_type",
            ),
        ];
        for (value, rule) in cases {
            let (r, lines) = captured(|| answer(&a_route(), &value));
            assert_eq!(r.status(), StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(
                lines[0].contains("t.r") && lines[0].contains(rule),
                "{lines:?}"
            );
            assert!(!lines[0].contains("SECRET"), "{lines:?}");
            assert!(!lines[0].contains("is missing"), "{lines:?}");
        }
        // An empty map is what the output gate leaves of a key a document does not have: the line
        // says so, and does not claim that `status` is missing.
        let (_, lines) = captured(|| answer(&a_route(), &Value::map([])));
        assert!(lines[0].contains("output gate"), "{lines:?}");
    }

    #[test]
    fn a_mapped_refusal_is_never_stored_by_a_cache_also_with_a_2xx_status() {
        let route = a_route().on_error(
            ErrorMap::new("SOFT", 200, "{\"ok\":false}")
                .header("cache-control", "public, max-age=600"),
        );
        let e = CallError::Handler("SOFT: nothing".into());
        let r = refusal(&route, &e, &Value::map([])).expect("the map answers");
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
    }
}
