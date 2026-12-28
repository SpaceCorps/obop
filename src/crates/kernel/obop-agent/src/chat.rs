//! The storage side of a chat (D110): the keyed reads of its rows, the atomic write of one step,
//! the lease that lets one turn run in a chat at a time, the history a retry replays and the delete.
//!
//! Nothing here reads a whole model. A chat's messages are found by the unique index of
//! `ai_message (session, seq)` and a person's chats by the one of `ai_session (owner, recorded_at)`,
//! so what a send or a list reads grows with that chat or that person and not with the instance
//! (audit AGT9, API3, ABU2). A step is written in one batch under the chat's lock, so a chat that
//! is deleted while its turn runs is found gone and nothing is written to it (AGT5, ABU12).

use crate::cut;
use crate::module::{MESSAGE, SESSION};
use crate::turn::{NewMessage, RecordError};
use crate::vault;
use obop_commands::Vault;
use obop_keys::KeyRing;
use obop_masking::restore_text;
use obop_storage::{Backend, Fields, Op};
use serde_json::{Value as J, json};
use std::cell::RefCell;
use std::collections::BTreeMap;

/// How many times one person may send in a minute. A send that passes it is answered
/// `rate_limited` and runs nothing.
pub const SENDS_PER_MINUTE: u64 = 20;
/// How many turns one person may have running at once, in different chats.
pub const MAX_RUNNING_TURNS: usize = 3;
/// How long a running turn holds its lease when nobody releases it (a process that was killed).
/// It is longer than a turn can take: the cap of a turn is 120 seconds.
pub(crate) const LEASE_TTL_MS: u64 = 5 * 60 * 1000;

/// What a person is told when the chat already has a turn running.
pub const BUSY_CHAT: &str = "The assistant is still answering your last message in this chat. Wait for it to finish, then send this again.";
/// What a person is told when too many of their chats are being answered at once.
pub const BUSY_PERSON: &str = "The assistant is already working on several of your chats. Wait for one to finish, then send this again.";

/// What a person is told when a chat that was made before chats kept their own placeholders still
/// holds placeholders: it reads, but it is not continued (a new placeholder would take the number of
/// an old one and restore to another value).
pub const LEGACY_NOTICE: &str = "This chat was made before chats kept their own placeholders, so it can be read here but not continued. Start a new chat.";

/// Whether a chat with no vault record holds placeholders in what the agent read or wrote. Only a
/// chat from before the vault existed has no record: every chat that this code stores gets one with
/// its first message (`vault::keep`), so a code of the token's shape in a record or an answer (an
/// order number, an SKU) never makes a new chat one that cannot be continued.
pub fn holds_orphan_tokens(rows: &[(String, Fields)]) -> bool {
    rows.iter().any(|(_, f)| {
        f.get("role").and_then(J::as_str) != Some("user")
            && f.get("content")
                .and_then(J::as_str)
                .is_some_and(obop_masking::has_token_shaped_word)
    })
}

/// What a person is told when they sent too many messages in a minute.
pub fn rate_notice(wait_secs: u64) -> String {
    format!(
        "You are sending messages faster than the assistant takes them (at most {SENDS_PER_MINUTE} a minute). Wait about {wait_secs} seconds and send this again."
    )
}

fn lock_key(session: &str) -> String {
    format!("ai_session:{session}")
}
fn chat_key(session: &str) -> String {
    format!("ai:turn:chat:{session}")
}
fn person_prefix(owner: &str) -> String {
    format!("ai:turn:person:{owner}:")
}

/// The right to run one turn in one chat. Given back when it is dropped, whatever ended the turn
/// (an answer, an error, a panic), and also when a storage fault was noted during the request: the
/// guard refuses every change of a request that met a fault, and a lease that stays held makes the
/// next send in the chat, and with three of them every chat of the person, answer busy for the five
/// minutes of its expiry. Giving it back rests on nothing the request read, so it is allowed.
pub struct Lease<'a> {
    b: &'a dyn Backend,
    keys: Vec<String>,
    /// The turn that holds it: what the chat's entry says, and what a stop names (`crate::stop`).
    pub turn: String,
}

impl Lease<'_> {
    /// Give the lease back, and answer a line for the log for each entry that could not be deleted.
    /// A line does not name the entry: the key of one of them holds the account's name.
    pub(crate) fn give_back(&mut self) -> Vec<String> {
        let b = self.b;
        obop_storage::fault::allow(|| {
            self.keys
                .drain(..)
                .filter_map(|k| b.kv_delete(&k).err())
                .map(|e| {
                    format!(
                        "ai: a turn ended and its lease could not be given back; until it expires, in {} minutes at most, the person may be told that the assistant is still answering: {e}",
                        LEASE_TTL_MS / 60_000
                    )
                })
                .collect()
        })
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        for line in self.give_back() {
            eprintln!("{line}");
        }
    }
}

pub enum Admit<'a> {
    Granted(Lease<'a>),
    /// A turn of this chat is running.
    ChatBusy,
    /// The person has [`MAX_RUNNING_TURNS`] turns running already.
    TooMany,
}

/// Ask to run a turn in `session` for `owner`. The lease is an expiring entry of the shared store,
/// so it holds across processes, and it is not a lock held for the turn (a lock pins a database
/// session for as long as it is held).
pub fn admit<'a>(b: &'a dyn Backend, owner: &str, session: &str) -> Result<Admit<'a>, String> {
    let chat = chat_key(session);
    let turn = uuid::Uuid::now_v7().to_string();
    if !b.kv_put_new(&chat, &turn, Some(LEASE_TTL_MS))? {
        return Ok(Admit::ChatBusy);
    }
    let mut lease = Lease {
        b,
        keys: vec![chat],
        turn,
    };
    let mine = format!("{}{session}", person_prefix(owner));
    b.kv_put_new(&mine, "1", Some(LEASE_TTL_MS))?;
    lease.keys.push(mine);
    if b.kv_scan(&person_prefix(owner))?.len() > MAX_RUNNING_TURNS {
        return Ok(Admit::TooMany);
    }
    Ok(Admit::Granted(lease))
}

/// The chats of `owner` that have a turn running now, by id, in the order of the ids: what the
/// entries of the leases name. A turn that waits for one of the instance's places counts. A chat
/// deleted while it was being answered is left out; its entry stays until the turn ends, which the
/// limit of running turns counts.
pub fn running_sessions(b: &dyn Backend, owner: &str) -> Result<Vec<String>, String> {
    let prefix = person_prefix(owner);
    let mut ids: Vec<String> = b
        .kv_scan(&prefix)?
        .into_iter()
        .filter_map(|(k, _)| k.strip_prefix(&prefix).map(String::from))
        // An account whose name holds a colon would else be taken for the start of another's.
        .filter(|id| !id.contains(':'))
        .collect();
    ids.sort();
    let mut there = Vec::with_capacity(ids.len());
    for id in ids {
        let row = b.get(SESSION, &id)?;
        if row.is_some_and(|f| ours(&f) && f.get("owner").and_then(J::as_str) == Some(owner)) {
            there.push(id);
        }
    }
    Ok(there)
}

/// The turn that runs in `session` now, if one does.
pub fn running_turn(b: &dyn Backend, session: &str) -> Result<Option<String>, String> {
    b.kv_get(&chat_key(session))
}

/// Whether a turn of `session` is running now.
pub fn running(b: &dyn Backend, session: &str) -> bool {
    running_turn(b, session).ok().flatten().is_some()
}

pub fn seq_of(f: &Fields) -> i64 {
    f.get("seq").and_then(J::as_i64).unwrap_or(0)
}

/// The rows of one chat, by the index of `(session, seq)`, in order. Only the chat's own rows.
pub fn messages_of(b: &dyn Backend, session: &str) -> Result<Vec<(String, Fields)>, String> {
    let mut rows = b.find_unique(MESSAGE, &["session"], &[json!(session)])?;
    rows.sort_by_key(|(id, f)| (seq_of(f), id.clone()));
    Ok(rows)
}

/// Whether a row of `ai_session` or `ai_message` was written by the assistant: it stamps every row.
/// An instance that had a package of its own called `ai` before it was updated can hold rows of
/// that package under these names. They are no chats: they are not shown, changed or deleted here,
/// and they wait for the package's own way out (docs/DEPLOY.md).
pub fn ours(f: &Fields) -> bool {
    f.get("recorded_at").and_then(J::as_str).is_some()
}

/// The chats of one person, by the index of `(owner, recorded_at)`. Only that person's.
pub fn sessions_of(b: &dyn Backend, owner: &str) -> Result<Vec<(String, Fields)>, String> {
    let mut rows = b.find_unique(SESSION, &["owner"], &[json!(owner)])?;
    rows.retain(|(_, f)| ours(f) && f.get("owner").and_then(J::as_str) == Some(owner));
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(rows)
}

/// Make the two indexes that the reads above rely on (the module's models declare them as unique
/// rules, so the install gate and the orphan check know them). A database that refuses one still
/// answers right, by scanning.
pub fn ensure_indexes(b: &dyn Backend, defs: &[obop_registry::ModelDef]) {
    obop_commands::ensure_unique_indexes(b, "ai", defs.iter());
}

/// A message row as stored.
#[allow(clippy::too_many_arguments)]
pub fn message_fields(
    session: &str,
    owner: &str,
    seq: i64,
    role: &str,
    content: &str,
    tool_calls: J,
    plan_ids: J,
    usage: J,
    note: Option<&str>,
    now: &str,
) -> Fields {
    let mut f = Fields::new();
    f.insert("session".into(), J::from(session));
    f.insert("owner".into(), J::from(owner));
    f.insert("seq".into(), J::from(seq));
    f.insert("role".into(), J::from(role));
    f.insert("content".into(), J::from(content));
    f.insert("tool_calls".into(), tool_calls);
    f.insert("plan_ids".into(), plan_ids);
    if !usage.is_null() {
        f.insert("usage".into(), usage);
    }
    if let Some(n) = note {
        f.insert("note".into(), J::from(n));
    }
    f.insert("recorded_at".into(), J::from(now));
    f
}

/// Where the rows that were stored are collected for the reply (with their ids and places).
pub type Shown = RefCell<Vec<J>>;

/// Keep `rows` as the next messages of `session`, and the chat's vault before them, in one step
/// under the chat's lock. `Gone` when the chat does not exist (its owner deleted it): nothing is
/// written. The write is the turn's own bookkeeping, so a storage fault that an earlier read of
/// the request met does not stop it (ABU6).
#[allow(clippy::too_many_arguments)]
pub fn record(
    b: &dyn Backend,
    ring: &KeyRing,
    session: &str,
    owner: &str,
    first_text: &str,
    rows: &[NewMessage],
    vault: &mut Vault,
    shown: &Shown,
    now: &dyn Fn() -> String,
) -> Result<(), RecordError> {
    obop_storage::fault::allow(|| {
        let _guard = b.lock(&lock_key(session)).map_err(RecordError::Store)?;
        let sf = match b.get(SESSION, session).map_err(RecordError::Store)? {
            Some(f) if f.get("owner").and_then(J::as_str) == Some(owner) => f,
            _ => return Err(RecordError::Gone),
        };
        // The chat has its vault record from its first message on (empty while no token was made):
        // a chat with no record is one from before the vault existed, and only that one is held to
        // `holds_orphan_tokens`.
        vault::keep(b, ring, session, owner, vault, &now()).map_err(RecordError::Store)?;
        let base = sf.get("message_count").and_then(J::as_i64).unwrap_or(0);
        let mut ops: Vec<Op> = Vec::with_capacity(rows.len() + 1);
        let mut kept: Vec<J> = Vec::with_capacity(rows.len());
        for (i, m) in rows.iter().enumerate() {
            let id = uuid::Uuid::now_v7().to_string();
            let mut f = message_fields(
                session,
                owner,
                base + 1 + i64::try_from(i).unwrap_or(0),
                m.role,
                &m.content,
                J::Array(m.tool_calls.clone()),
                json!(m.plan_ids),
                m.usage.clone(),
                m.note.as_deref(),
                &now(),
            );
            if let Some(q) = &m.questions {
                f.insert("questions".into(), q.clone());
            }
            ops.push(Op::Insert {
                model: MESSAGE.into(),
                id: id.clone(),
                fields: f.clone(),
            });
            let mut o = f;
            o.insert("id".into(), J::from(id));
            kept.push(J::Object(o));
        }
        // The latest thing the assistant said: its text, else the first question it asked.
        let last = rows
            .iter()
            .rev()
            .filter(|m| m.role == "assistant")
            .find_map(|m| {
                if m.content.is_empty() {
                    m.questions.as_ref().and_then(crate::ask::first_question)
                } else {
                    Some(m.content.as_str())
                }
            })
            .unwrap_or(first_text);
        let mut patch = Fields::new();
        patch.insert(
            "message_count".into(),
            J::from(base + i64::try_from(rows.len()).unwrap_or(0)),
        );
        patch.insert("modified_at".into(), J::from(now()));
        patch.insert("preview".into(), J::from(crate::module::preview_of(last)));
        // A chat made with no title is named after its first question.
        if sf
            .get("title")
            .and_then(J::as_str)
            .is_none_or(str::is_empty)
        {
            patch.insert("title".into(), J::from(crate::module::title_of(first_text)));
        }
        ops.push(Op::Merge {
            model: SESSION.into(),
            id: session.into(),
            patch,
        });
        b.apply(&ops).map_err(RecordError::Store)?;
        shown.borrow_mut().extend(kept);
        Ok(())
    })
}

/// What the calls of one step returned, by call id, as a short line: `rows` is what the chat holds
/// after the assistant's message that made them, and the step's answers are the tool rows right
/// after it. A model may give two calls of a chat the same id, so an id means nothing further on.
fn results_of(rows: &[(String, Fields)]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (_, f) in rows
        .iter()
        .take_while(|(_, f)| f.get("role").and_then(J::as_str) == Some("tool"))
    {
        let id = f
            .get("tool_calls")
            .and_then(J::as_array)
            .and_then(|a| a.first())
            .and_then(|c| c["id"].as_str())
            .unwrap_or("");
        if id.is_empty() {
            continue;
        }
        let kept = f.get("content").and_then(J::as_str).unwrap_or("");
        out.insert(id.to_string(), cut::for_a_later_turn(kept));
    }
    out
}

/// What the model is told of a chat's past: the person's messages and the assistant's, with each
/// tool call an assistant message made written out as a line (the tool, what became of it, the plan
/// when it waits, a short copy of what it returned inside the `<tool_result>` wrapper that marks it
/// as data), and with what it asked the person (`ask_user`) and the options, so that the answer in
/// the next message can be read. A retry after a turn that stopped half way therefore sees what
/// that turn already changed. Rows in the same role are joined.
pub fn history_of(rows: &[(String, Fields)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (at, (_, f)) in rows.iter().enumerate() {
        let role = f.get("role").and_then(J::as_str).unwrap_or("");
        if role != "user" && role != "assistant" {
            continue;
        }
        let mut text = f
            .get("content")
            .and_then(J::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if role == "assistant"
            && let Some(calls) = f.get("tool_calls").and_then(J::as_array)
        {
            let results = results_of(&rows[at + 1..]);
            for c in calls {
                let name = crate::turn::tool_label(c["name"].as_str().unwrap_or(""));
                let status = c["status"].as_str().unwrap_or("done");
                let plan = c["plan_id"]
                    .as_str()
                    .map(|p| format!(", waiting for approval as {p}"))
                    .unwrap_or_default();
                // What the tool returned is text from the business's records or from other people:
                // in the assistant's turn of the history it would read as the assistant's own words,
                // so it keeps the wrapper that marks it as data, as it had when it was fresh.
                // What `ask_user` answered says nothing that the line below does not.
                let what = c["id"]
                    .as_str()
                    .filter(|_| name != crate::ask::ASK)
                    .and_then(|id| results.get(id))
                    .map(|r| format!(" returned: {}", crate::turn::wrap_result(&name, r)))
                    .unwrap_or_default();
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&format!("[Tool call {name}: {status}{plan}{what}]"));
            }
        }
        if role == "assistant"
            && let Some(questions) = f.get("questions").filter(|q| !q.is_null())
        {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&crate::ask::history_line(questions));
        }
        if text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some((r, t)) if r == role => {
                t.push_str("\n\n");
                t.push_str(&text);
            }
            _ => out.push((role.to_string(), text)),
        }
    }
    out
}

/// The questions of the assistant's latest answer, if it asked any: what a next message answers.
/// They stay open while the messages after them ended in a note of the server.
pub fn open_questions(rows: &[(String, Fields)]) -> Option<&J> {
    // Whether the rows after the message looked at next end its turn in a note of the server: the
    // answer in it did not get through, and the questions stay open.
    let mut noted = false;
    for (_, f) in rows.iter().rev() {
        if let Some(q) = f.get("questions").filter(|q| !q.is_null()) {
            return Some(q);
        }
        match f.get("role").and_then(J::as_str) {
            Some("user") if !noted => break,
            Some("user") => noted = false,
            _ => noted |= f.get("note").and_then(J::as_str).is_some(),
        }
    }
    None
}

/// An earlier message of the person that reads as `text` to them and holds tokens, in the form
/// the chat keeps: a message sent again (after a turn that did not get through) goes as it went the
/// first time, and the values behind its tokens stay with the chat.
pub fn sent_before(rows: &[(String, Fields)], vault: &Vault, text: &str) -> Option<String> {
    rows.iter()
        .rev()
        .filter(|(_, f)| f.get("role").and_then(J::as_str) == Some("user"))
        .filter_map(|(_, f)| f.get("content").and_then(J::as_str))
        .find(|kept| {
            let shown = restore_text(vault, kept);
            shown != *kept && shown.trim() == text
        })
        .map(String::from)
}

/// The proposals that the assistant made in a chat, by id.
pub fn plans_of(rows: &[(String, Fields)]) -> Vec<String> {
    rows.iter()
        .filter_map(|(_, f)| f.get("plan_ids").and_then(J::as_array))
        .flatten()
        .filter_map(|id| id.as_str().map(String::from))
        .collect()
}

/// The most of a chat's past that one call to the model sends again: messages and characters.
const REPLAY_MESSAGES: usize = 30;
const REPLAY_CHARS: usize = 24_000;

/// The part of `history` (oldest first) that a turn sends again. A chat that is over one of the two
/// bounds loses its oldest messages down to half of them, and then grows again: the messages that
/// are sent therefore begin with the same ones for many turns, which is what the provider's cache of
/// a prompt needs (D118). The latest message is always there. The choice depends on nothing but the
/// messages before it, so every process makes the same one.
pub(crate) fn replayed(history: &[(String, String)]) -> &[(String, String)] {
    let (mut from, mut chars) = (0, 0);
    let long = |n: usize| history[n].1.chars().count();
    for n in 0..history.len() {
        chars += long(n);
        if n + 1 - from <= REPLAY_MESSAGES && chars <= REPLAY_CHARS {
            continue;
        }
        while from < n && (n + 1 - from > REPLAY_MESSAGES / 2 || chars > REPLAY_CHARS / 2) {
            chars -= long(from);
            from += 1;
        }
    }
    &history[from..]
}

/// What the delete of a chat removed.
pub struct Deleted {
    pub messages: usize,
    /// A turn of the chat was running; it finds the chat gone at its next write and stops.
    pub turn_stopped: bool,
}

/// Delete a chat for good: its messages, the sealed table of its mask tokens, then the chat, under
/// the chat's lock, so a turn that is writing is either before it (and its rows go too) or after
/// it (and finds the chat gone). A failure leaves a chat that can be deleted again.
pub fn delete_chat(b: &dyn Backend, session: &str) -> Result<Deleted, String> {
    let _guard = b.lock(&lock_key(session))?;
    let rows = messages_of(b, session)?;
    for part in rows.chunks(200) {
        let ops: Vec<Op> = part
            .iter()
            .map(|(id, _)| Op::Delete {
                model: MESSAGE.into(),
                id: id.clone(),
            })
            .collect();
        b.apply(&ops)?;
    }
    vault::delete(b, session)?;
    b.delete(SESSION, session)?;
    Ok(Deleted {
        messages: rows.len(),
        turn_stopped: running(b, session),
    })
}
