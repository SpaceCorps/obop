//! The chat's mask vault (D110; audit AGT3, AGT4, UI1, PRV4, ABU10, BLG3, API10).
//!
//! A turn masks the personal data that its tools return: the model reads `CONTACT_NAME_1` and never
//! the name. For that to mean anything across the turns of a chat, the table behind the tokens has
//! to live as long as the chat does. The stored answer says `CONTACT_NAME_1`, the person's screen has
//! to show the name, a later turn must be able to write the token back as the name, and the same
//! number must never mean somebody else the next time. So each chat has one vault, kept here:
//!
//! - a hidden record per chat, in the table [`TABLE`], whose id is the chat's. It is no model of any
//!   module: no command, route, tool or list reaches it, and it is in `INTERNAL_TABLES`, so no
//!   package can declare a model by that name;
//! - sealed under the key ring, with `ai-vault:<chat>` as the purpose so that a value cannot be moved
//!   to another chat, and listed in `obop_keys::reseal::FIELDS`, so that `obop secrets rotate`
//!   re-seals it;
//! - owned by the person who owns the chat, and deleted with it by `ai_session.delete`;
//! - loaded when a turn starts, extended by what the tools return, saved when the turn ends.
//!
//! A vault that exists and cannot be read is an error and never an empty vault: numbering the tokens
//! again from 1 under the old ones is exactly the wrong-person bug the vault exists to prevent (D74).
//! Two turns of one chat do not run at the same time (the chat's lease, `chat::admit`), so a vault is
//! read and written by one turn at a time. Every chat that this code stores has a record from its
//! first message on (`keep`), empty while no token was made; a chat with no record was made before the
//! vault existed.

use obop_commands::Vault;
use obop_keys::KeyRing;
use obop_masking::{restore_json, restore_text};
use obop_storage::{Backend, Fields};
use serde_json::Value as J;
use std::collections::HashMap;

/// The hidden table of chat vaults: one record per chat, the chat's id as its id.
pub const TABLE: &str = "obop_ai_vault";

/// How much one chat keeps apart, in bytes ([`Vault::size`]): some 9,000 names or addresses. The
/// table is opened, sealed and written as a whole for every step that reads something new, so it
/// cannot grow without an end. A chat that is full reads nothing more in the turn that filled it, and
/// is not continued after it; the one read that fills it may go past the number.
pub const MAX_BYTES: usize = 1_000_000;

/// Whether the chat of `vault` holds as much as a chat can.
pub fn is_full(vault: &Vault) -> bool {
    vault.size() >= MAX_BYTES
}

/// The purpose the sealed value is bound to.
fn purpose(session: &str) -> String {
    format!("ai-vault:{session}")
}

/// Said when a vault is there and cannot be opened: the instance's key changed, or the record is
/// not what it should be. The person starts a new chat; the old one still reads, with its tokens.
const CANNOT_OPEN: &str = "This chat's placeholders can no longer be opened (the instance's key was changed). Start a new chat.";

/// The vault of `session`, an empty one when the chat has none yet.
pub fn load(b: &dyn Backend, ring: &KeyRing, session: &str, owner: &str) -> Result<Vault, String> {
    let rec = b
        .get(TABLE, session)
        .map_err(|e| format!("the chat's placeholders could not be read: {e}"))?;
    let Some(rec) = rec else {
        return Ok(Vault::new());
    };
    if rec.get("owner").and_then(J::as_str) != Some(owner) {
        return Err("the chat's placeholders belong to somebody else".into());
    }
    let sealed = rec
        .get("value")
        .and_then(J::as_str)
        .ok_or_else(|| CANNOT_OPEN.to_string())?;
    let plain = ring
        .open_str(&purpose(session), sealed)
        .map_err(|_| CANNOT_OPEN.to_string())?;
    let json: J = serde_json::from_str(&plain).map_err(|_| CANNOT_OPEN.to_string())?;
    Ok(Vault::from_json(&json))
}

/// Keep `vault` as the vault of `session`, when the turn changed it. `now` is the time to stamp it
/// with.
pub fn save(
    b: &dyn Backend,
    ring: &KeyRing,
    session: &str,
    owner: &str,
    vault: &mut Vault,
    now: &str,
) -> Result<(), String> {
    if !vault.is_dirty() {
        return Ok(());
    }
    write(b, ring, session, owner, vault, now)
}

/// As [`save`], and the chat has a record from here on, an empty one when no token was made. A chat
/// made by this code is stored through this, from its first message, so that "no record" means one
/// thing only: the chat was made before the vault existed. The guard that keeps such a chat from
/// being continued (`chat::holds_orphan_tokens`) rests on that, and a chat that never held personal
/// data (it has no token, and a code of the token's shape in a record or an answer is only a code)
/// is never taken for one.
pub fn keep(
    b: &dyn Backend,
    ring: &KeyRing,
    session: &str,
    owner: &str,
    vault: &mut Vault,
    now: &str,
) -> Result<(), String> {
    if vault.is_dirty() || !exists(b, session)? {
        return write(b, ring, session, owner, vault, now);
    }
    Ok(())
}

/// Seal `vault` and write it as the record of `session`, over the old one when there is one.
fn write(
    b: &dyn Backend,
    ring: &KeyRing,
    session: &str,
    owner: &str,
    vault: &mut Vault,
    now: &str,
) -> Result<(), String> {
    let sealed = ring
        .seal_str(&purpose(session), &vault.to_json().to_string())
        .map_err(|e| format!("the chat's placeholders could not be sealed: {e}"))?;
    let mut f = Fields::new();
    f.insert("owner".into(), J::from(owner));
    f.insert("value".into(), J::from(sealed));
    f.insert("modified_at".into(), J::from(now));
    let wrote = b
        .update(TABLE, session, &f)
        .map_err(|e| format!("the chat's placeholders could not be kept: {e}"))?;
    if !wrote && let Err(first) = b.insert(TABLE, session, &f) {
        // The record was made between the two calls (another turn of the same chat): write over it.
        let again = b.update(TABLE, session, &f).unwrap_or(false);
        if !again {
            return Err(format!(
                "the chat's placeholders could not be kept: {first}"
            ));
        }
    }
    vault.mark_clean();
    Ok(())
}

/// Whether `session` has a vault record.
pub fn exists(b: &dyn Backend, session: &str) -> Result<bool, String> {
    Ok(b.get(TABLE, session)
        .map_err(|e| format!("the chat's placeholders could not be read: {e}"))?
        .is_some())
}

/// Delete the vault of `session`. Nothing there is not an error.
pub fn delete(b: &dyn Backend, session: &str) -> Result<(), String> {
    b.delete(TABLE, session)?;
    Ok(())
}

/// Puts the values back into the texts of a chat for the person who owns it, one request at a time.
/// A chat's vault is opened at most once per request and only when a text of that chat has a word
/// in the shape of a token. A vault that cannot be opened leaves the tokens as written: a read does
/// not fail for it.
pub struct Restorer<'a> {
    b: &'a dyn Backend,
    ring: Option<KeyRing>,
    owner: &'a str,
    vaults: HashMap<String, Option<Vault>>,
}

impl<'a> Restorer<'a> {
    pub fn new(b: &'a dyn Backend, ring: Option<KeyRing>, owner: &'a str) -> Self {
        Self {
            b,
            ring,
            owner,
            vaults: HashMap::new(),
        }
    }

    fn vault(&mut self, session: &str) -> Option<&Vault> {
        let (b, ring, owner) = (self.b, self.ring.as_ref(), self.owner);
        self.vaults
            .entry(session.to_string())
            .or_insert_with(|| load(b, ring?, session, owner).ok())
            .as_ref()
    }

    /// `text` of the chat `session` with its tokens put back.
    pub fn text(&mut self, session: &str, text: &str) -> String {
        if session.is_empty() || !obop_masking::has_token_shaped_word(text) {
            return text.to_string();
        }
        match self.vault(session) {
            Some(v) => restore_text(v, text),
            None => text.to_string(),
        }
    }

    /// Every string of `value`, a part of the chat `session`, with its tokens put back.
    pub fn json(&mut self, session: &str, value: &mut J) {
        if session.is_empty() {
            return;
        }
        let mut shaped = false;
        visit_strings(value, &mut |s| {
            shaped |= obop_masking::has_token_shaped_word(s)
        });
        if !shaped {
            return;
        }
        if let Some(v) = self.vault(session) {
            restore_json(v, value);
        }
    }
}

fn visit_strings(v: &J, f: &mut impl FnMut(&str)) {
    match v {
        J::String(s) => f(s),
        J::Array(a) => a.iter().for_each(|x| visit_strings(x, f)),
        J::Object(o) => o.values().for_each(|x| visit_strings(x, f)),
        _ => {}
    }
}
