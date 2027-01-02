use crate::refusal::{Refusal, Why};

/// The HTTP methods a declared call may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }
}

/// The longest value a path placeholder or a query name may be given.
pub const MAX_VALUE: usize = 64;

/// One call: a method, a path with no wildcard and the names of its query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub method: Method,
    /// `/api/Invoice/Send/{id}`: literal segments and placeholders that are a whole segment.
    /// `{id}` takes a whole number; `{name:token}` takes letters, digits, `-` and `_`. A
    /// number is the default, so that an id cannot be given as the name of another endpoint.
    pub path: String,
    /// The query names the call carries, each exactly once. No other is allowed.
    pub query: Vec<String>,
}

enum Segment<'a> {
    Literal(&'a str),
    Placeholder { name: &'a str, token: bool },
}

impl Call {
    pub fn new(method: Method, path: &str) -> Self {
        Self {
            method,
            path: path.to_owned(),
            query: Vec::new(),
        }
    }

    pub fn get(path: &str) -> Self {
        Self::new(Method::Get, path)
    }

    pub fn post(path: &str) -> Self {
        Self::new(Method::Post, path)
    }

    pub fn with_query(mut self, name: &str) -> Self {
        self.query.push(name.to_owned());
        self
    }

    /// Whether the template is one a declaration may hold.
    pub fn check(&self) -> Result<(), Refusal> {
        let bad = || Refusal::new("path", Why::BadDeclaration);
        let mut placeholders = Vec::new();
        for segment in self.segments().ok_or_else(bad)? {
            if let Segment::Placeholder { name, .. } = segment {
                if placeholders.contains(&name) {
                    return Err(bad());
                }
                placeholders.push(name);
            }
        }
        for (index, name) in self.query.iter().enumerate() {
            if !is_name(name) || self.query[..index].contains(name) {
                return Err(Refusal::new("query", Why::BadDeclaration));
            }
        }
        Ok(())
    }

    /// The path and query to send: every placeholder and every query name given exactly once,
    /// and nothing else.
    pub fn target(&self, path: &[(&str, &str)], query: &[(&str, &str)]) -> Result<String, Refusal> {
        self.check()?;
        let mut target = String::new();
        let mut used = 0;
        for segment in self.segments().into_iter().flatten() {
            target.push('/');
            match segment {
                Segment::Literal(text) => target.push_str(text),
                Segment::Placeholder { name, token } => {
                    let value = one(path, name)?;
                    if !token && !is_number(value) {
                        return Err(Refusal::new(name, Why::BadValue));
                    }
                    target.push_str(value);
                    used += 1;
                }
            }
        }
        if used != path.len() {
            return Err(Refusal::new("path", Why::Undeclared));
        }
        for (index, name) in self.query.iter().enumerate() {
            target.push(if index == 0 { '?' } else { '&' });
            target.push_str(name);
            target.push('=');
            target.push_str(one(query, name)?);
        }
        if self.query.len() != query.len() {
            return Err(Refusal::new("query", Why::Undeclared));
        }
        Ok(target)
    }

    /// Whether a request with this method and path-and-query is this call. Strict: nothing
    /// percent-encoded, no extra segment, no extra or repeated query name.
    pub fn matches(&self, method: Method, target: &str) -> bool {
        if method != self.method || self.check().is_err() {
            return false;
        }
        let (path, query) = match target.split_once('?') {
            Some((path, query)) => (path, Some(query)),
            None => (target, None),
        };
        let Some(given) = path.strip_prefix('/') else {
            return false;
        };
        let mut given = given.split('/');
        for segment in self.segments().into_iter().flatten() {
            let fits = match (segment, given.next()) {
                (Segment::Literal(text), Some(part)) => text == part,
                (Segment::Placeholder { token, .. }, Some(part)) => {
                    is_value(part) && (token || is_number(part))
                }
                (_, None) => false,
            };
            if !fits {
                return false;
            }
        }
        if given.next().is_some() {
            return false;
        }
        let Some(query) = query else {
            return self.query.is_empty();
        };
        let mut seen = Vec::new();
        for part in query.split('&') {
            let Some((name, value)) = part.split_once('=') else {
                return false;
            };
            if !self.query.iter().any(|q| q == name) || seen.contains(&name) || !is_value(value) {
                return false;
            }
            seen.push(name);
        }
        seen.len() == self.query.len()
    }

    /// The segments, or none when the template is not well formed.
    fn segments(&self) -> Option<Vec<Segment<'_>>> {
        let rest = self.path.strip_prefix('/')?;
        rest.split('/')
            .map(|part| {
                if let Some(inside) = part.strip_prefix('{').and_then(|p| p.strip_suffix('}')) {
                    let (name, token) = match inside.split_once(':') {
                        Some((name, "token")) => (name, true),
                        Some(_) => return None,
                        None => (inside, false),
                    };
                    is_name(name).then_some(Segment::Placeholder { name, token })
                } else {
                    is_literal(part).then_some(Segment::Literal(part))
                }
            })
            .collect()
    }
}

fn one<'a>(given: &[(&str, &'a str)], name: &str) -> Result<&'a str, Refusal> {
    let mut found = given.iter().filter(|(n, _)| *n == name);
    match (found.next(), found.next()) {
        (Some(&(_, value)), None) if is_value(value) => Ok(value),
        (Some(_), _) => Err(Refusal::new(name, Why::BadValue)),
        (None, _) => Err(Refusal::new(name, Why::Missing)),
    }
}

/// A value for a placeholder or a query name: a plain token, so it cannot name another path.
fn is_value(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_VALUE
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_number(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit())
}

fn is_literal(text: &str) -> bool {
    !text.is_empty()
        && text != "."
        && text != ".."
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_name(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
