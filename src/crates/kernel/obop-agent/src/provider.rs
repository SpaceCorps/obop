//! The AI provider that an administrator connects in Customize, AI agents, and the list of models
//! an endpoint offers.
//!
//! An instance asks the endpoint of its environment (`OBOP_AI_BASE_URL`, `OBOP_AI_KEY`) until an
//! administrator connects another one with `ai.connect`: an address that speaks the Anthropic
//! Messages API, such as a LiteLLM proxy (which serves other makers' models through it too), and
//! its key. The key is sealed under the instance's key ring and is never read back: no command
//! answers with it. The row is `obop_setting/ai_provider`; it also keeps the list of models that
//! the endpoint last named, whichever endpoint is in use.

use crate::settings::model_name;
use obop_connectors::net::{CallLimits, Client, ClientConfig, NetError, Request};
use obop_keys::KeyRing;
use serde_json::Value as J;
use std::collections::HashMap;
use std::time::Duration;

pub use obop_connectors::assistant::proxy::*;

/// The most models that are kept of an endpoint's list.
const MAX_CATALOGUE: usize = 1000;
const MAX_URL_CHARS: usize = 300;
const MAX_KEY_CHARS: usize = 500;

pub(crate) fn seal(ring: &KeyRing, key: &str) -> Result<String, String> {
    ring.seal(KEY_PURPOSE, key.as_bytes())
        .map_err(|_| "the instance has no key to seal the AI key with: set OBOP_SECRET_KEY".into())
}

pub(crate) fn open(ring: &KeyRing, sealed: &str) -> Result<String, String> {
    obop_keys::legacy::open_any(ring, KEY_PURPOSE, None, sealed)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or_else(|| {
            "the stored AI key cannot be opened with this instance's keys: enter it again".into()
        })
}

/// The host of an address, without a port.
pub(crate) fn host_of(base: &str) -> String {
    let rest = base.split_once("://").map_or(base, |(_, r)| r);
    let host = rest.split(['/', '?']).next().unwrap_or("");
    if host.starts_with('[') {
        host.split_inclusive(']').next().unwrap_or("").to_string()
    } else {
        host.split(':').next().unwrap_or("").to_string()
    }
}

/// An address as it is kept: `https` (or `http`, which the client allows to a loopback address in
/// tests only), no name or password in it, no query, and without the `/v1` that people paste along.
pub fn base_url(raw: &str) -> Result<String, String> {
    let mut url = raw.trim().trim_end_matches('/');
    url = url.strip_suffix("/v1").unwrap_or(url);
    let ok = url.len() <= MAX_URL_CHARS
        && (url.starts_with("https://") || url.starts_with("http://"))
        && !url.contains(['@', '?', '#'])
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
        && !host_of(url).is_empty();
    ok.then(|| url.to_string())
        .ok_or_else(|| "the address is a URL such as https://llm.example.com".into())
}

/// A key as it is sent in a header.
pub(crate) fn key_text(raw: &str) -> Result<&str, String> {
    let key = raw.trim();
    (!key.is_empty() && key.len() <= MAX_KEY_CHARS && key.chars().all(|c| c.is_ascii_graphic()))
        .then_some(key)
        .ok_or_else(|| "the key has no spaces and at most 500 characters".into())
}

/// Words in a model's name that say it does not chat, for an endpoint that names no kind.
const NOT_CHAT: [&str; 10] = [
    "embed",
    "image",
    "tts",
    "whisper",
    "transcribe",
    "realtime",
    "audio",
    "moderation",
    "gpt-live",
    "dall-e",
];

/// The chat models among `ids`. `kinds` is what the endpoint says of each (LiteLLM's `mode`);
/// without it the name decides.
pub fn chat_models(ids: &[String], kinds: &HashMap<String, String>) -> Vec<String> {
    let mut out: Vec<String> = ids
        .iter()
        .filter_map(|id| model_name(id))
        .filter(|id| match kinds.get(id) {
            Some(k) => k == "chat" || k == "responses",
            None => {
                let lower = id.to_ascii_lowercase();
                !NOT_CHAT.iter().any(|w| lower.contains(w))
            }
        })
        .collect();
    out.sort();
    out.dedup();
    out.truncate(MAX_CATALOGUE);
    out
}

/// Ask the endpoint which models this key may call: `GET /v1/models`, and `GET /model/info` for the
/// kind of each where there is such a route (LiteLLM). The error is a sentence for the
/// administrator; it never holds the key or the endpoint's words.
pub fn fetch(base: &str, key: &str, allow_loopback: bool) -> Result<Vec<String>, String> {
    discover(base, key, allow_loopback).map(|(chat, _)| chat)
}
pub(crate) fn discover(
    base: &str,
    key: &str,
    allow_loopback: bool,
) -> Result<(Vec<String>, Vec<String>), String> {
    let client = Client::new(ClientConfig {
        allow_loopback,
        timeout: Duration::from_secs(20),
        max_response: 4 * 1024 * 1024,
        ..ClientConfig::default()
    });
    let hosts = [host_of(base)];
    let get = |path: &str| -> Result<J, String> {
        let url = format!("{base}{path}");
        let resp = client
            .send_with(
                Request {
                    method: "GET",
                    url: &url,
                    headers: vec![
                        ("authorization".into(), format!("Bearer {key}")),
                        ("x-api-key".into(), key.to_string()),
                        (
                            "anthropic-version".into(),
                            crate::llm::ANTHROPIC_VERSION.into(),
                        ),
                    ],
                    body: None,
                    allowed_hosts: &hosts,
                },
                CallLimits {
                    timeout: None,
                    max_response: None,
                },
            )
            .map_err(|e| match e {
                NetError::Timeout => "the address did not answer in time".to_string(),
                e => format!("the address could not be reached: {e}"),
            })?;
        match resp.status {
            401 | 403 => Err("the address refused the key".into()),
            s if s >= 300 => Err(format!("the model list could not be read (HTTP {s})")),
            _ => serde_json::from_slice(&resp.body)
                .map_err(|_| "the address did not answer with a list of models".into()),
        }
    };
    let mut ids = Vec::new();
    let mut path = "/v1/models?limit=1000".to_owned();
    let mut cursors = std::collections::BTreeSet::new();
    loop {
        let list = get(&path)?;
        let data = list["data"]
            .as_array()
            .ok_or("the address did not answer with a list of models")?;
        ids.extend(
            data.iter()
                .filter_map(|m| m["id"].as_str().map(String::from)),
        );
        if ids.len() > MAX_CATALOGUE {
            return Err("Use a key scoped to at most 1,000 models.".into());
        }
        if list["has_more"] != true {
            break;
        }
        let cursor = list["last_id"]
            .as_str()
            .and_then(model_name)
            .ok_or("The proxy returned a partial catalogue without a cursor.")?;
        if cursors.len() >= 9 || !cursors.insert(cursor.clone()) {
            return Err("The proxy returned an incomplete catalogue.".into());
        }
        path = format!("/v1/models?limit=1000&after_id={cursor}");
    }
    // Only LiteLLM has this route; without it the names decide.
    let kinds: HashMap<String, String> = get("/model/info")
        .ok()
        .and_then(|v| v["data"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            Some((
                m["model_name"].as_str()?.to_string(),
                m["model_info"]["mode"].as_str()?.to_string(),
            ))
        })
        .collect();
    let mut available: Vec<_> = ids.iter().filter_map(|m| model_name(m)).collect();
    available.sort();
    available.dedup();
    let mut chat = chat_models(&available, &kinds);
    chat.retain(|id| !crate::settings::LIVE_MODELS.contains(&id.as_str()));
    Ok((chat, available))
}
