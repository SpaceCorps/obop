use crate::{Provider, message};
use serde::Deserialize;
use serde_json::Value as J;
use std::collections::BTreeMap;
#[derive(Clone, Deserialize)]
pub struct Source {
    pub scope: String,
    pub channel: String,
    #[serde(default)]
    pub chat_type: String,
    #[serde(default)]
    pub public_mirror: bool,
    #[serde(default)]
    pub after: String,
    #[serde(default)]
    pub guild_id: String,
}
pub type Sources = BTreeMap<String, Source>;
#[derive(Debug)]
pub struct Incoming {
    pub record: J,
    pub peer: String,
    pub at: u64,
}
fn s(v: &J) -> Option<String> {
    v.as_str()
        .map(str::to_owned)
        .or_else(|| v.as_i64().map(|n| n.to_string()))
}
fn rows(v: &J) -> impl Iterator<Item = &J> {
    v.as_array().into_iter().flatten()
}
struct Record<'a> {
    peer: &'a str,
    event: &'a str,
    sender: &'a str,
    name: &'a str,
    body: &'a str,
    at: u64,
}
fn add(p: Provider, sources: &Sources, out: &mut Vec<Incoming>, r: Record<'_>, clock: u64) {
    if !p.destination(r.peer) || r.at > clock + 60 {
        return;
    }
    let Some(src) = sources.get(r.peer) else {
        return;
    };
    let Some(record) = message(
        p,
        &src.scope,
        &src.channel,
        r.event,
        r.sender,
        r.name,
        r.body,
    ) else {
        return;
    };
    out.push(Incoming {
        record,
        peer: r.peer.into(),
        at: r.at.min(clock),
    });
}
pub fn parse(p: Provider, d: &J, account: &str, sources: &Sources, clock: u64) -> Vec<Incoming> {
    let mut out = Vec::new();
    match p {
        Provider::Telegram => {
            let m = &d["message"];
            let u = &m["from"];
            let chat = &m["chat"];
            if u["is_bot"] != false || !m["sender_chat"].is_null() || !m["via_bot"].is_null() {
                return out;
            }
            if let (Some(peer), Some(sender), Some(mid), Some(body), Some(at)) = (
                s(&chat["id"]),
                s(&u["id"]),
                s(&m["message_id"]),
                m["text"].as_str(),
                m["date"].as_u64(),
            ) {
                if sources
                    .get(&peer)
                    .is_some_and(|x| Some(x.chat_type.as_str()) == chat["type"].as_str())
                    && matches!(
                        chat["type"].as_str(),
                        Some("private" | "group" | "supergroup")
                    )
                {
                    add(
                        p,
                        sources,
                        &mut out,
                        Record {
                            peer: &peer,
                            event: &mid,
                            sender: &sender,
                            name: u["first_name"].as_str().unwrap_or("Telegram user"),
                            body,
                            at,
                        },
                        clock,
                    )
                }
            }
        }
        Provider::WhatsApp => {
            if d["object"] != "whatsapp_business_account" {
                return out;
            }
            for e in rows(&d["entry"]) {
                for c in rows(&e["changes"]) {
                    let v = &c["value"];
                    if c["field"] != "messages"
                        || v["metadata"]["phone_number_id"].as_str() != Some(account)
                    {
                        continue;
                    }
                    for m in rows(&v["messages"]) {
                        if m["type"] != "text" {
                            continue;
                        }
                        if let (Some(peer), Some(mid), Some(body), Some(at)) = (
                            m["from"].as_str(),
                            m["id"].as_str(),
                            m["text"]["body"].as_str(),
                            m["timestamp"].as_str().and_then(|v| v.parse().ok()),
                        ) {
                            add(
                                p,
                                sources,
                                &mut out,
                                Record {
                                    peer,
                                    event: mid,
                                    sender: peer,
                                    name: "WhatsApp customer",
                                    body,
                                    at,
                                },
                                clock,
                            )
                        }
                    }
                }
            }
        }
        Provider::Instagram => {
            if d["object"] != "instagram" {
                return out;
            }
            for e in rows(&d["entry"]) {
                if e["id"].as_str() != Some(account) {
                    continue;
                }
                for v in rows(&e["messaging"]) {
                    let m = &v["message"];
                    if v["recipient"]["id"].as_str() != Some(account)
                        || m["is_echo"] == true
                        || m["is_self"] == true
                        || m["is_deleted"] == true
                    {
                        continue;
                    }
                    if let (Some(peer), Some(mid), Some(body), Some(at)) = (
                        v["sender"]["id"].as_str(),
                        m["mid"].as_str(),
                        m["text"].as_str(),
                        v["timestamp"].as_u64(),
                    ) {
                        if peer != account {
                            add(
                                p,
                                sources,
                                &mut out,
                                Record {
                                    peer,
                                    event: mid,
                                    sender: peer,
                                    name: "Instagram customer",
                                    body,
                                    at: at / 1000,
                                },
                                clock,
                            )
                        }
                    }
                }
            }
        }
        Provider::Discord => {}
    }
    out
}
/// Explicit bot REST polling, after an operator supplied cursor, no history/member scan.
pub fn discord_message(doc: &J, channel: &str, sources: &Sources, clock: u64) -> Option<Incoming> {
    if doc["author"]["bot"] == true
        || !doc["webhook_id"].is_null()
        || doc["channel_id"].as_str() != Some(channel)
        || doc["type"].as_u64() != Some(0)
    {
        return None;
    }
    let mut out = Vec::new();
    let sender = doc["author"]["id"].as_str()?;
    add(
        Provider::Discord,
        sources,
        &mut out,
        Record {
            peer: channel,
            event: doc["id"].as_str()?,
            sender,
            name: doc["author"]["username"].as_str()?,
            body: doc["content"].as_str()?,
            at: clock,
        },
        clock,
    );
    out.pop()
}
