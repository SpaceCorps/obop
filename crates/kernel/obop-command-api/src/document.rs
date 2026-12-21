//! A command's answer that a route sends as the command wrote it (D102 Decision 19, package RT1).
//!
//! A route with `Render::Document` does not shape the answer of its command. The command answers
//! with a map, and the route sends what the map says: the status, the headers and the body text,
//! byte for byte. On REST, MCP and the command line the same command is still an ordinary command
//! whose answer is that map, so nothing about it is special outside the route.
//!
//! The map has these keys and no others:
//!
//! - `status` (`Int`, 200 to 599, required);
//! - `body` (`Text`, required, may be empty; it must be empty for 204, 205 and 304);
//! - `content_type` (`Text`, optional; `application/json; charset=utf-8` when absent);
//! - `headers` (`Map` of header name to `Text`, optional, at most 32).
//!
//! The body is text because the command is the only place that can keep what a contract fixes: the
//! order of the keys (a [`crate::Value::Map`] is sorted), the number text (`1.50` is not `1.5`: a
//! [`crate::Value::Num`] is parsed again when it is shown as JSON) and the spaces. obop never
//! parses, sorts or re-prints it.
//!
//! What the command may not say is decided here, once, for the route and for the map of an error
//! (`obop_http::routes::ErrorMap`): see [`refused_header`] and [`check_content_type`].

use crate::Value;
use std::collections::BTreeMap;

/// The largest body a document may carry.
pub const BODY_MAX: usize = 16 * 1024 * 1024;
/// The most headers a document may carry.
pub const HEADERS_MAX: usize = 32;
/// The longest value of one header.
pub const HEADER_VALUE_MAX: usize = 4096;
/// The content type of a document that names none.
pub const DEFAULT_CONTENT_TYPE: &str = "application/json; charset=utf-8";

/// The keys of the map a command answers with. Any other key is refused, so a misspelt `header` is
/// found at the first call and not by a caller who never gets the header.
pub const KEYS: [&str; 4] = ["status", "body", "content_type", "headers"];

/// Why a map is not a document. The text names a key or a rule and never holds the body or a
/// header value, so it is safe to write to the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentError(pub String);

impl std::fmt::Display for DocumentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DocumentError {}

fn bad<T>(why: impl Into<String>) -> Result<T, DocumentError> {
    Err(DocumentError(why.into()))
}

/// The answer of a command as a route sends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub status: u16,
    /// `None` is [`DEFAULT_CONTENT_TYPE`].
    pub content_type: Option<String>,
    /// Name (lower case after [`Document::checked`]) and value, in the order they are sent.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Document {
    pub fn new(status: u16, body: &str) -> Self {
        Self {
            status,
            content_type: None,
            headers: Vec::new(),
            body: body.to_string(),
        }
    }

    pub fn content_type(mut self, value: &str) -> Self {
        self.content_type = Some(value.to_string());
        self
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    /// The map a command answers with. Headers sit in a map, so on the way through a [`Value`] they
    /// are ordered by name (the order of header lines means nothing to a caller).
    pub fn into_value(self) -> Value {
        let mut m = BTreeMap::new();
        m.insert("status".to_string(), Value::Int(i64::from(self.status)));
        m.insert("body".to_string(), Value::Text(self.body));
        if let Some(ct) = self.content_type {
            m.insert("content_type".to_string(), Value::Text(ct));
        }
        if !self.headers.is_empty() {
            m.insert(
                "headers".to_string(),
                Value::Map(
                    self.headers
                        .into_iter()
                        .map(|(k, v)| (k, Value::Text(v)))
                        .collect(),
                ),
            );
        }
        Value::Map(m)
    }

    /// Read the answer of a command. Refuses what [`Document::checked`] refuses, and a map with a
    /// key outside [`KEYS`], a `status` that is not an integer, a `body` that is not text.
    pub fn from_value(v: &Value) -> Result<Self, DocumentError> {
        let Value::Map(m) = v else {
            return bad("the answer of the command is not a map");
        };
        if let Some(k) = m.keys().find(|k| !KEYS.contains(&k.as_str())) {
            return bad(format!(
                "the answer has a key that a document does not: {}",
                printable(k)
            ));
        }
        let status = match m.get("status") {
            Some(Value::Int(n)) => u16::try_from(*n).unwrap_or(0),
            Some(_) => return bad("`status` is not an integer"),
            None => return bad("`status` is missing"),
        };
        let body = match m.get("body") {
            Some(Value::Text(t)) => t.clone(),
            Some(_) => return bad("`body` is not text"),
            None => return bad("`body` is missing"),
        };
        let content_type = match m.get("content_type") {
            Some(Value::Text(t)) => Some(t.clone()),
            Some(Value::Null) | None => None,
            Some(_) => return bad("`content_type` is not text"),
        };
        let mut headers = Vec::new();
        match m.get("headers") {
            Some(Value::Map(h)) => {
                for (k, v) in h {
                    let Value::Text(t) = v else {
                        return bad(format!("the value of header {} is not text", printable(k)));
                    };
                    headers.push((k.clone(), t.clone()));
                }
            }
            Some(Value::Null) | None => {}
            Some(_) => return bad("`headers` is not a map"),
        }
        Self {
            status,
            content_type,
            headers,
            body,
        }
        .checked()
    }

    /// The document with its header names in lower case, or why it may not be sent.
    pub fn checked(mut self) -> Result<Self, DocumentError> {
        if !(200..=599).contains(&self.status) {
            return bad("`status` is outside 200 to 599");
        }
        if matches!(self.status, 204 | 205 | 304) && !self.body.is_empty() {
            return bad("a 204, 205 or 304 answer has no body");
        }
        if self.body.len() > BODY_MAX {
            return bad("`body` is larger than a document may be");
        }
        if let Some(ct) = &self.content_type {
            check_content_type(ct).map_err(DocumentError)?;
        }
        if self.headers.len() > HEADERS_MAX {
            return bad(format!("more than {HEADERS_MAX} headers"));
        }
        let mut seen: Vec<String> = Vec::new();
        for (name, value) in &mut self.headers {
            *name = name.to_ascii_lowercase();
            if !header_name_ok(name) {
                return bad(format!("{} is not a header name", printable(name)));
            }
            if let Some(why) = refused_header(name) {
                return bad(format!("header {}: {why}", printable(name)));
            }
            if !header_value_ok(value) {
                return bad(format!(
                    "the value of header {} is not one line of visible text of at most {HEADER_VALUE_MAX} characters",
                    printable(name)
                ));
            }
            if seen.contains(name) {
                return bad(format!("header {} is given twice", printable(name)));
            }
            seen.push(name.clone());
        }
        Ok(self)
    }
}

/// Is `v` a map of the document's own keys, and only those (and at least one)? Such a map is the
/// command's attempt at a document: the dispatcher leaves it whole for a person or a service, and
/// the route that reads it refuses it with the rule it breaks. It says nothing of whether the map
/// is valid: that is [`Document::from_value`].
pub fn looks_like_document(v: &Value) -> bool {
    matches!(v, Value::Map(m) if !m.is_empty() && m.keys().all(|k| KEYS.contains(&k.as_str())))
}

/// A key or name of the command's own, made safe to put in a message.
fn printable(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| if c.is_ascii_graphic() { c } else { '?' })
        .take(40)
        .collect();
    format!("{t:?}")
}

fn tchar(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '!' | '#'
                | '$'
                | '%'
                | '&'
                | '\''
                | '*'
                | '+'
                | '-'
                | '.'
                | '^'
                | '_'
                | '`'
                | '|'
                | '~'
        )
}

/// A header name: the characters of a token, 1 to 64 of them.
pub fn header_name_ok(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.chars().all(tchar)
}

/// A header value: one line of visible ASCII, spaces and tabs, no control character (so no CR, LF
/// or NUL that could end the line and start another header or a second response), and not longer
/// than [`HEADER_VALUE_MAX`]. An empty value is allowed (a header with no value is legal HTTP, and
/// an outside contract may send one).
pub fn header_value_ok(value: &str) -> bool {
    value.len() <= HEADER_VALUE_MAX
        && value
            .bytes()
            .all(|b| b == b'\t' || (0x20..=0x7e).contains(&b))
}

/// Headers that only the connection, the server or obop's own routes may set. A document that names
/// one is refused whole, so that a mistake is found by the first call and nothing half-right is
/// sent. The name is in lower case.
///
/// - **The connection and the framing of the message**: the hop-by-hop headers of RFC 9110 and
///   `content-length`, `content-encoding`, `content-range`, `expect`, `host`, `date`, `server`, `via`,
///   `alt-svc`, `forwarded` and `x-forwarded-*`. A handler that could set them could end a message early,
///   start a second one behind it (response splitting and smuggling) or lie about the length.
/// - **The type of the body**: `content-type` (its own key, with its own list) and `x-content-type-options`.
/// - **Cookies**: `set-cookie` and `cookie`. A route is served on the origin of the instance, whose
///   sign-in cookies a cookie from a route could replace or fix.
/// - **What obop sets on a route's answers**: `x-obop-*` (the contract), `vary` (the key headers),
///   `access-control-*` (the cross-origin mode of the route, which decides who may read the
///   answer) and `cross-origin-*`.
/// - **The security headers of the instance**: `content-security-policy` and its report-only form,
///   `strict-transport-security`, `x-frame-options`, `referrer-policy`, `permissions-policy`,
///   `clear-site-data`, `service-worker-allowed`, `reporting-endpoints`, `report-to`, `nel`,
///   `origin-agent-cluster`, `timing-allow-origin`, `x-permitted-cross-domain-policies`, `sec-*`,
///   `refresh` and `pragma`.
pub fn refused_header(name: &str) -> Option<&'static str> {
    const CONNECTION: &[&str] = &[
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
        "content-encoding",
        "content-range",
        "expect",
        "date",
        "server",
        "via",
        "alt-svc",
        "forwarded",
    ];
    const OBOP: &[&str] = &[
        "content-type",
        "x-content-type-options",
        "set-cookie",
        "cookie",
        "vary",
        "content-security-policy",
        "content-security-policy-report-only",
        "strict-transport-security",
        "x-frame-options",
        "referrer-policy",
        "permissions-policy",
        "clear-site-data",
        "service-worker-allowed",
        "reporting-endpoints",
        "report-to",
        "nel",
        "origin-agent-cluster",
        "timing-allow-origin",
        "x-permitted-cross-domain-policies",
        "refresh",
        "pragma",
    ];
    if CONNECTION.contains(&name) || name.starts_with("x-forwarded-") {
        return Some("the connection and the framing of the message are not the command's");
    }
    if name == "content-type" {
        return Some("use the key `content_type`");
    }
    if OBOP.contains(&name)
        || name.starts_with("x-obop-")
        || name.starts_with("access-control-")
        || name.starts_with("cross-origin-")
        || name.starts_with("sec-")
    {
        return Some(
            "the server sets it on every answer of a route and a command may not change it",
        );
    }
    None
}

/// The content types a document may have, written as the command wrote them: `application/json`,
/// any `application/*+json`, `application/x-ndjson`, `text/plain` and `text/csv`, with no
/// parameter or with `charset=utf-8` (in any case). A type that a browser would show as a page or
/// run (HTML, SVG, XML, JavaScript) is refused: a route is served on the origin of the instance,
/// and a command that echoes a request into such a body would run it there.
pub fn check_content_type(value: &str) -> Result<(), String> {
    if !header_value_ok(value) {
        return Err("`content_type` is not one line of visible text".into());
    }
    let mut parts = value.split(';');
    let essence = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let ok = matches!(
        essence.as_str(),
        "application/json" | "application/x-ndjson" | "text/plain" | "text/csv"
    ) || (essence.starts_with("application/")
        && essence.ends_with("+json")
        && essence.len() > "application/+json".len()
        && essence["application/".len()..essence.len() - "+json".len()]
            .chars()
            .all(|c| tchar(c) && c != '/'));
    if !ok {
        return Err(
            "`content_type` is one of application/json, application/*+json, application/x-ndjson, text/plain, text/csv"
                .into(),
        );
    }
    for p in parts {
        let p = p.trim();
        let Some((k, v)) = p.split_once('=') else {
            return Err("`content_type` has a parameter that is not name=value".into());
        };
        if !(k.trim().eq_ignore_ascii_case("charset") && v.trim().eq_ignore_ascii_case("utf-8")) {
            return Err("`content_type` may have the parameter charset=utf-8 and no other".into());
        }
    }
    Ok(())
}
