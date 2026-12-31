//! Trusted backend input for a *public* service event. Private game chat stays in the game.
use crate::{Provider, hash, key, text};
use serde_json::{Value as J, json};
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Audience {
    Public,
    Private,
    Direct,
    Clan,
    Party,
    Support,
    Staff,
}
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    Game,
    Service,
}
impl Origin {
    fn id(self) -> &'static str {
        match self {
            Self::Game => "game",
            Self::Service => "other",
        }
    }
}
/// Stable server-side source scope and existing OBOP public-channel record; never from an untrusted game client.
pub struct PublicSource<'a> {
    pub destination: Provider,
    pub origin: Origin,
    pub scope: &'a str,
    pub channel: &'a str,
    pub approved_public_mirror: bool,
}
pub fn stage(
    source: &PublicSource<'_>,
    audience: Audience,
    external_id: &str,
    sender_label: &str,
    content: &str,
) -> Option<J> {
    if !source.approved_public_mirror
        || audience != Audience::Public
        || !matches!(source.destination, Provider::Discord | Provider::Telegram)
        || !key(source.scope)
        || !key(source.channel)
        || !key(external_id)
        || !text(sender_label, 100)
        || sender_label.contains(['\n', '\r', '\t'])
        || !text(content, 2000)
    {
        return None;
    }
    Some(
        json!({"event_key":hash(&[source.origin.id(),source.scope,source.channel,external_id]),"source_channel":source.channel,"origin":source.origin.id(),"sender_name":sender_label,"content":content}),
    )
}
/// Fixed low-cardinality telemetry payload. No sender, channel, message, event ID or raw content.
pub fn counter(origin: Origin, staged: bool) -> J {
    json!({"kind":"counter","name":"service.public_message","value":1,"tags":{"origin":origin.id(),"outcome":if staged{"staged"}else{"withheld"}}})
}
