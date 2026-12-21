//! Route contracts independent of the router, dispatcher and database.
//! The HTTP adapter authenticates requests and builds the actual responses.

mod refusal;
pub use refusal::{ErrorShape, Refusal, RefusalKind, Shaped};
use serde_json::{Value as J, json};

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

    pub fn has_body(self) -> bool {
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

pub fn prefix_ok(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 32
        && p.starts_with(|c: char| c.is_ascii_lowercase())
        && p.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

pub fn id_ok(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 64
        && p.starts_with(|c: char| c.is_ascii_lowercase())
        && p.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

pub fn contract_ok(c: &str) -> bool {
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

pub fn name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The pieces of a path pattern: `Ok(segments)` with `Err(name)` for a parameter.
pub fn segments(path: &str) -> Result<Vec<Result<&str, &str>>, String> {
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

pub fn convert(kind: Kind, text: &str, what: &str) -> Result<J, String> {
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

pub fn describe(s: &Source) -> String {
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

/// The keys of a search's answer, beside its rows, that `Render::Rows` can carry.
pub const CARRIED: [&str; 3] = ["next", "next_since", "total_is_estimate"];

/// Project a command answer onto the fields declared by a JSON route.
/// Empty and document responses are sent directly by the HTTP adapter.
pub fn project(render: &Render, value: J) -> Option<J> {
    Some(match render {
        Render::Empty | Render::Document => return None,
        Render::Raw => json!({"value": value}),
        Render::Record(fields) => {
            if !value.is_object() {
                return None;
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
                J::Array(a) => (a, None),
                J::Object(m) => match m.get("rows") {
                    Some(J::Array(a)) => (a, Some(m)),
                    _ => return None,
                },
                _ => return None,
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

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
}
