//! What the hand-written commands of a model take (audit API6; review of wave 2, B6).
//!
//! The generated documents, the OpenAPI document and the MCP `tools/list`, build the request of
//! `create` and `update` from every field of a model, and name the operation in one generic
//! sentence. A model whose commands are written by hand takes fewer fields, and a document that
//! lists a field the command does not take, says "agents only propose" of a command that no agent
//! can see, or says "a status field moves along an action" of a model with no status tells the
//! reader something false. This table says, for those commands, which fields the request has, how
//! long its text fields may be and what to call it. Both documents read it, and the tests of the
//! `obop` crate hold the handlers to it: what a document lists is what the command accepts, and
//! nothing else.
//!
//! Today the table holds the chats of the in-app agent (D110): `ai_session.create`, `update` and
//! `delete`, whose handlers are in `obop-agent/src/module.rs`. The fields of the model that the
//! requests leave out are the ones the server keeps (`owner`, the counts, the times, the preview)
//! and the two that only the answer of `delete` carries (`deleted_messages`, `turn_stopped`).

/// One command of a model with a request shape of its own.
pub struct Shape {
    pub model: &'static str,
    pub command: &'static str,
    /// The fields of the request, the record's `id` included where it is sent, and no others.
    pub takes: &'static [&'static str],
    /// Those of them that a request must carry.
    pub requires: &'static [&'static str],
    /// The length the handler holds a text field to, in characters: the field, the fewest and the
    /// most. The documents say it as `minLength` (when it is above 0) and `maxLength`.
    pub lengths: &'static [(&'static str, u32, u32)],
    /// The one line that names the operation in the OpenAPI document.
    pub summary: &'static str,
}

/// The most characters the title of a chat has (a title is text a person types or the first words of
/// a question; the handlers of `obop-agent` refuse more).
pub const CHAT_TITLE_MAX: u32 = 120;

/// The chat of a person with the agent.
pub const CHAT_SESSION: &str = "ai_session";
/// One message of a chat.
pub const CHAT_MESSAGE: &str = "ai_message";

pub const SHAPES: &[Shape] = &[
    Shape {
        model: CHAT_SESSION,
        command: "create",
        takes: &["title"],
        requires: &[],
        lengths: &[("title", 0, CHAT_TITLE_MAX)],
        summary: "Start an empty chat of your own (a person only); the title is the only field it takes, and `ai.send` names a chat after its first message when the title is empty",
    },
    Shape {
        model: CHAT_SESSION,
        command: "update",
        takes: &["id", "title", "archived"],
        requires: &["id"],
        lengths: &[("title", 1, CHAT_TITLE_MAX)],
        summary: "Rename or archive a chat of your own (a person only); title and archived are the only fields it takes",
    },
    Shape {
        model: CHAT_SESSION,
        command: "delete",
        takes: &["id"],
        requires: &["id"],
        lengths: &[],
        summary: "Delete a chat of your own and its messages for good (a person only); the answer says how many messages went and whether a turn of the chat was running",
    },
];

/// The shape of `command` of `model`, when the table has one.
pub fn shape(model: &str, command: &str) -> Option<&'static Shape> {
    SHAPES
        .iter()
        .find(|s| s.model == model && s.command == command)
}

/// Fields that carry a unique rule only so that the chat's rows are found by an index (the owner's
/// chats are told apart by the time they began, a chat's messages by their place in it). Their
/// value is no more unique than any other owner or chat, so the generated documents do not say
/// "unique" of them.
pub fn unique_is_only_an_index(model: &str, field: &str) -> bool {
    matches!(
        (model, field),
        (CHAT_SESSION, "owner") | (CHAT_MESSAGE, "session")
    )
}
