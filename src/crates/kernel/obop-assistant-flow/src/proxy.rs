//! AI provider records shared by the chat and live audio transports.
//! The default service keeps its original row. Named services use the same
//! api_key field so instance secret rotation covers every proxy.
use obop_storage::{Backend, Fields};
use serde_json::{Value as J, json};
const MODEL: &str = "obop_setting";
const ID: &str = "ai_provider";
/// What the key is sealed for (`obop secrets rotate` has the same words).
pub const KEY_PURPOSE: &str = "ai-provider-key";

/// An endpoint that was connected on the screen.
#[derive(Clone, PartialEq, Eq)]
pub struct Connected {
    pub base_url: String,
    /// The key as stored: sealed.
    pub sealed_key: String,
    /// The administrator says that the service keeps the data in the EU.
    pub in_eu: bool,
}

/// The row: the connected endpoint, when there is one, and the last list of models.
#[derive(Clone, Default)]
pub struct Stored {
    pub connected: Option<Connected>,
    /// Ids of the models the endpoint in use named, chat models only.
    pub catalogue: Vec<String>,
    /// All valid model ids, including those without an OBOP task.
    pub available: Vec<String>,
    pub fetched_at: Option<String>,
}

/// The separator isn't valid in a provider's own model id.
pub fn route(id: &str) -> (&str, &str) {
    id.split_once('#').unwrap_or(("", id))
}
pub fn qualified(name: &str, id: &str) -> String {
    if name.is_empty() {
        id.into()
    } else {
        format!("{name}#{id}")
    }
}
pub fn valid(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name != "primary"
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
const PREFIX: &str = "ai_provider:";
fn row_id(name: &str) -> Result<String, String> {
    if name.is_empty() {
        Ok(ID.into())
    } else if valid(name) {
        Ok(format!("{PREFIX}{name}"))
    } else {
        Err("Use a proxy name of up to 32 lowercase letters, digits and hyphens starting with a letter. The name primary is reserved.".into())
    }
}
pub fn read(b: &dyn Backend) -> Result<Stored, String> {
    get(b, "")
}
pub fn get(b: &dyn Backend, name: &str) -> Result<Stored, String> {
    let Some(row) = b.get(MODEL, &row_id(name)?)? else {
        return Ok(Stored::default());
    };
    Ok(parse(&row))
}
pub fn others(b: &dyn Backend) -> Result<Vec<(String, Stored)>, String> {
    let mut list = Vec::new();
    b.scan(MODEL, &mut |id, row| {
        if let Some(name) = id.strip_prefix(PREFIX).filter(|n| valid(n)) {
            let p = parse(row);
            if p.connected.is_some() {
                list.push((name.to_owned(), p));
            }
        }
        Ok(true)
    })?;
    list.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(list)
}
fn parse(row: &Fields) -> Stored {
    let text = |k: &str| {
        row.get(k)
            .and_then(J::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    let connected = match (text("base_url"), text("api_key")) {
        (Some(base_url), Some(sealed_key)) => Some(Connected {
            base_url,
            sealed_key,
            in_eu: row.get("in_eu").and_then(J::as_bool).unwrap_or(false),
        }),
        _ => None,
    };
    Stored {
        connected,
        catalogue: text("catalogue")
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default(),
        available: text("available")
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default(),
        fetched_at: text("fetched_at"),
    }
}

pub fn save(b: &dyn Backend, name: &str, s: &Stored) -> Result<(), String> {
    let c = s.connected.as_ref();
    let or_null = |v: Option<&str>| v.map_or(J::Null, J::from);
    let mut f = Fields::new();
    f.insert("base_url".into(), or_null(c.map(|c| c.base_url.as_str())));
    f.insert("api_key".into(), or_null(c.map(|c| c.sealed_key.as_str())));
    f.insert("in_eu".into(), J::from(c.is_some_and(|c| c.in_eu)));
    f.insert("catalogue".into(), J::from(json!(s.catalogue).to_string()));
    f.insert("fetched_at".into(), or_null(s.fetched_at.as_deref()));
    f.insert("available".into(), J::from(json!(s.available).to_string()));
    let id = row_id(name)?;
    if !b.update(MODEL, &id, &f)? {
        b.insert(MODEL, &id, &f)?;
    }
    Ok(())
}
