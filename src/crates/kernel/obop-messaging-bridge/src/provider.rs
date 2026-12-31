use crate::{Provider, text};
use serde_json::{Value as J, json};
pub struct Send {
    pub host: &'static str,
    pub url: String,
    pub auth: Option<String>,
    pub data: J,
}
pub fn request(
    p: Provider,
    token: &str,
    account: &str,
    version: &str,
    to: &str,
    body: &str,
    nonce: &str,
) -> Option<Send> {
    if token.len() < 20
        || token.chars().any(|c| c.is_whitespace() || c.is_control())
        || !p.destination(to)
        || !text(body, if p == Provider::Instagram { 1000 } else { 2000 })
    {
        return None;
    }
    let (host, url, auth, data) = match p {
        Provider::Discord => (
            "discord.com",
            format!("https://discord.com/api/v10/channels/{to}/messages"),
            Some(format!("Bot {token}")),
            json!({"content":body,"allowed_mentions":{"parse":[]},"nonce":nonce,"enforce_nonce":true}),
        ),
        Provider::Telegram => {
            let (a, b) = token.split_once(':')?;
            if a.is_empty()
                || !a.bytes().all(|c| c.is_ascii_digit())
                || b.is_empty()
                || !b
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                || body.contains('@')
            {
                return None;
            }
            (
                "api.telegram.org",
                format!("https://api.telegram.org/bot{token}/sendMessage"),
                None,
                json!({"chat_id":to,"text":body,"link_preview_options":{"is_disabled":true},"disable_notification":true}),
            )
        }
        Provider::WhatsApp | Provider::Instagram => {
            let v = version.strip_prefix('v')?.strip_suffix(".0")?;
            if v.is_empty()
                || v.len() > 2
                || !v.bytes().all(|c| c.is_ascii_digit())
                || !Provider::Instagram.destination(account)
            {
                return None;
            }
            if p == Provider::WhatsApp {
                (
                    "graph.facebook.com",
                    format!("https://graph.facebook.com/{version}/{account}/messages"),
                    Some(format!("Bearer {token}")),
                    json!({"messaging_product":"whatsapp","recipient_type":"individual","to":to,"type":"text","text":{"preview_url":false,"body":body}}),
                )
            } else {
                (
                    "graph.instagram.com",
                    format!("https://graph.instagram.com/{version}/{account}/messages"),
                    Some(format!("Bearer {token}")),
                    json!({"recipient":{"id":to},"message":{"text":body}}),
                )
            }
        }
    };
    Some(Send {
        host,
        url,
        auth,
        data,
    })
}
pub fn accepted(p: Provider, doc: &J) -> bool {
    match p {
        Provider::Discord => doc["id"].as_str().is_some_and(|v| p.destination(v)),
        Provider::Telegram => doc["ok"] == true && doc["result"]["message_id"].as_i64().is_some(),
        Provider::WhatsApp => doc["messages"][0]["id"]
            .as_str()
            .is_some_and(|v| !v.is_empty()),
        Provider::Instagram => doc["message_id"].as_str().is_some_and(|v| !v.is_empty()),
    }
}
