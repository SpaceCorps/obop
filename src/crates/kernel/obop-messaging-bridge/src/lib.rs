//! Shared provider message adapter protocol. Nothing connects on install.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value as J, json};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

pub const LIMIT: usize = 65536;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Provider {
    Discord,
    Telegram,
    WhatsApp,
    Instagram,
}
impl Provider {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "discord" => Self::Discord,
            "telegram" => Self::Telegram,
            "whatsapp" => Self::WhatsApp,
            "instagram" => Self::Instagram,
            _ => return None,
        })
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Discord => "discord",
            Self::Telegram => "telegram",
            Self::WhatsApp => "whatsapp",
            Self::Instagram => "instagram",
        }
    }
    pub fn model(self, suffix: &str) -> String {
        format!("{}_connector_{suffix}", self.id())
    }
    pub fn private(self) -> bool {
        matches!(self, Self::WhatsApp | Self::Instagram)
    }
    pub fn destination(self, s: &str) -> bool {
        let d = if self == Self::Telegram {
            s.strip_prefix('-').unwrap_or(s)
        } else {
            s
        };
        !d.starts_with('0')
            && !d.is_empty()
            && d.bytes().all(|x| x.is_ascii_digit())
            && match self {
                Self::Telegram => d.len() <= 16,
                Self::Discord => d.parse::<u64>().is_ok(),
                Self::WhatsApp => (6..=15).contains(&d.len()),
                Self::Instagram => d.len() <= 30,
            }
    }
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 160
        && s.bytes()
            .all(|x| x.is_ascii_alphanumeric() || b"._:-".contains(&x))
}
pub fn text(s: &str, n: usize) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= n
        && s.chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
}
pub fn hash(parts: &[&str]) -> String {
    let raw = serde_json::to_vec(parts).unwrap_or_default();
    Sha256::digest(raw)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn constant(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.bytes().zip(b.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0
}
fn mac(secret: &[u8], body: &[u8]) -> Option<Vec<u8>> {
    let mut h = Hmac::<Sha256>::new_from_slice(secret).ok()?;
    h.update(body);
    Some(h.finalize().into_bytes().to_vec())
}
pub fn standard(secret: &str, id: &str, ts: u64, body: &[u8]) -> Option<String> {
    let secret = if let Some(s) = secret.strip_prefix("whsec_") {
        STANDARD.decode(s).ok()?
    } else {
        secret.as_bytes().to_vec()
    };
    if secret.len() < 16 || !key(id) {
        return None;
    }
    let mut b = format!("{id}.{ts}.").into_bytes();
    b.extend(body);
    Some(format!("v1,{}", STANDARD.encode(mac(&secret, &b)?)))
}
pub fn standard_ok(
    secret: &str,
    id: &str,
    ts: u64,
    signature: &str,
    body: &[u8],
    clock: u64,
) -> bool {
    body.len() <= LIMIT
        && signature.len() <= 2048
        && ts.abs_diff(clock) <= 300
        && standard(secret, id, ts, body)
            .is_some_and(|s| signature.split_whitespace().any(|v| constant(v, &s)))
}
pub fn provider_ok(p: Provider, secret: &str, signature: &str, body: &[u8]) -> bool {
    if secret.len() < 16 || body.len() > LIMIT {
        return false;
    }
    if p == Provider::Telegram {
        return constant(secret, signature);
    }
    if p == Provider::Discord {
        return false;
    }
    let Some(m) = mac(secret.as_bytes(), body) else {
        return false;
    };
    let expected = format!(
        "sha256={}",
        m.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    constant(signature, &expected)
}
pub fn challenge(mode: &str, supplied: &str, secret: &str, value: &str) -> bool {
    mode == "subscribe"
        && secret.len() >= 16
        && constant(supplied, secret)
        && !value.is_empty()
        && value.len() <= 100
        && value.bytes().all(|b| b.is_ascii_digit())
}
#[derive(Debug, PartialEq, Eq)]
pub struct Event {
    pub mode: &'static str,
    pub id: String,
    pub source: String,
    pub origin: String,
    pub body: String,
}
fn masked(s: &str) -> bool {
    s.starts_with("psn_") || s.starts_with("TKN_") || s == "[redacted]"
}
pub fn envelope(p: Provider, id: &str, raw: &[u8]) -> Option<Event> {
    let d = strict_json(raw)?;
    if d["id"].as_str() != Some(id) {
        return None;
    }
    let rows = d["records"].as_array()?;
    if rows.len() != 1 {
        return None;
    }
    let r = &rows[0];
    if masked(r["content"].as_str()?) {
        return None;
    }
    let m = d["model"].as_str()?;
    let t = d["type"].as_str()?;
    let (mode, event, source, origin, body) =
        if m == p.model("outbound") && t == format!("{m}.approve") && r["state"] == "approved" {
            (
                "manual",
                r["number"].as_str()?,
                r["route_key"].as_str()?,
                "manual",
                r["content"].as_str()?.to_owned(),
            )
        } else if !p.private() && m == p.model("public_message") && t == format!("{m}.create") {
            let n = r["sender_name"].as_str()?;
            let o = r["origin"].as_str()?;
            if !matches!(o, "game" | "other")
                || !text(n, 100)
                || masked(n)
                || n.contains(['\n', '\r', '\t'])
            {
                return None;
            }
            (
                "mirror",
                r["event_key"].as_str()?,
                r["source_channel"].as_str()?,
                o,
                format!("{n}: {}", r["content"].as_str()?),
            )
        } else {
            return None;
        };
    if !key(event)
        || !key(source)
        || !text(&body, if p == Provider::Instagram { 1000 } else { 2000 })
    {
        return None;
    }
    Some(Event {
        mode,
        id: event.into(),
        source: source.into(),
        origin: origin.into(),
        body,
    })
}
pub fn message(
    p: Provider,
    scope: &str,
    channel: &str,
    event: &str,
    sender: &str,
    name: &str,
    body: &str,
) -> Option<J> {
    if !key(scope)
        || !key(channel)
        || event.is_empty()
        || event.len() > 512
        || !key(sender)
        || !text(name, 100)
        || name.contains(['\r', '\n', '\t'])
        || !text(body, 2000)
    {
        return None;
    }
    let eid = hash(&[event]);
    Some(
        json!({"event_key":hash(&[p.id(),scope,channel,&eid]),"external_event_id":eid,"source_channel":channel,"origin":p.id(),"sender_id":sender,"sender_name":name,"content":body}),
    )
}
pub mod inbound;
pub mod provider;
pub mod state;

/// Non-sensitive fixed metric names only. Native Observability counts accepted retries again.
pub fn metric(p: Provider, outcome: &str) -> Option<J> {
    if !matches!(
        outcome,
        "received" | "delivered" | "rate_limited" | "review" | "rejected"
    ) {
        return None;
    }
    Some(
        json!({"kind":"counter","name":"messaging.events","value":1,"tags":{"provider":p.id(),"outcome":outcome}}),
    )
}

/// Reject duplicate JSON members before decision-making; a signed payload is not permission to interpret ambiguous data.
pub fn strict_json(bytes: &[u8]) -> Option<J> {
    use serde::de::{self, MapAccess, SeqAccess, Visitor};
    struct Strict(J);
    impl<'de> serde::Deserialize<'de> for Strict {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> Visitor<'de> for V {
                type Value = Strict;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("unambiguous JSON")
                }
                fn visit_bool<E: de::Error>(self, v: bool) -> Result<Strict, E> {
                    Ok(Strict(json!(v)))
                }
                fn visit_i64<E: de::Error>(self, v: i64) -> Result<Strict, E> {
                    Ok(Strict(json!(v)))
                }
                fn visit_u64<E: de::Error>(self, v: u64) -> Result<Strict, E> {
                    Ok(Strict(json!(v)))
                }
                fn visit_f64<E: de::Error>(self, v: f64) -> Result<Strict, E> {
                    serde_json::Number::from_f64(v)
                        .map(|n| Strict(J::Number(n)))
                        .ok_or_else(|| E::custom("invalid number"))
                }
                fn visit_str<E: de::Error>(self, v: &str) -> Result<Strict, E> {
                    Ok(Strict(json!(v)))
                }
                fn visit_string<E: de::Error>(self, v: String) -> Result<Strict, E> {
                    Ok(Strict(J::String(v)))
                }
                fn visit_unit<E: de::Error>(self) -> Result<Strict, E> {
                    Ok(Strict(J::Null))
                }
                fn visit_none<E: de::Error>(self) -> Result<Strict, E> {
                    Ok(Strict(J::Null))
                }
                fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Strict, A::Error> {
                    let mut out = Vec::new();
                    while let Some(v) = a.next_element::<Strict>()? {
                        out.push(v.0)
                    }
                    Ok(Strict(J::Array(out)))
                }
                fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Strict, A::Error> {
                    let mut out = serde_json::Map::new();
                    while let Some((k, v)) = a.next_entry::<String, Strict>()? {
                        if out.insert(k, v.0).is_some() {
                            return Err(de::Error::custom("duplicate member"));
                        }
                    }
                    Ok(Strict(J::Object(out)))
                }
            }
            d.deserialize_any(V)
        }
    }
    serde_json::from_slice::<Strict>(bytes).ok().map(|x| x.0)
}

pub mod handoff;
pub mod service_event;
