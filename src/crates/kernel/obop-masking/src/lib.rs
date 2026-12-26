//! D40 mask-and-restore. Policy resolution and a token vault; storage is in-memory here and
//! moves to the business database when `obop-orm` exists.

use obop_types::{DataClass, MaskMode};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrincipalKind {
    User,
    Agent,
    /// A machine caller with its own account and key (D102): no person behind it, no password and
    /// no session. It reads under the rules of a user: its groups are the gate.
    Service,
}

/// Resolve the mode for a field (D40 defaults). Users see data under normal permissions;
/// agents get `deny` for sensitive and secret classes and `mask` for other personal data.
pub fn mode_for(kind: PrincipalKind, class: DataClass, personal_data: bool) -> MaskMode {
    match kind {
        PrincipalKind::User | PrincipalKind::Service => {
            if class == DataClass::Secret {
                MaskMode::Deny
            } else {
                MaskMode::Allow
            }
        }
        PrincipalKind::Agent => {
            if class.is_sensitive() || class == DataClass::Secret {
                MaskMode::Deny
            } else if personal_data {
                MaskMode::Mask
            } else {
                MaskMode::Allow
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum RestoreError {
    UnknownToken(String),
    NotPermitted(String),
}

struct Entry {
    label: String,
    value: String,
    record: String,
    /// `value` is the JSON text of a value that is not text (a number, a bool, a list), so that
    /// the token restores to the same typed value (O39).
    json: bool,
}

/// What a token stands for: a text, or a value of another JSON type (O39).
#[derive(Debug, PartialEq)]
pub enum Restored<'a> {
    Text(&'a str),
    Json(serde_json::Value),
}

/// The key under which a value that is not text is remembered, apart from a text of the same
/// letters (`12` the number is not `"12"` the text).
fn json_key(text: &str) -> String {
    format!("\u{0}json:{text}")
}

/// Reversible tokens, stable inside one vault (one business and principal session).
#[derive(Default)]
pub struct Vault {
    by_token: HashMap<String, Entry>,
    by_value: HashMap<(String, String), String>,
    next: u64,
    /// Changed since it was loaded or last marked clean: a shared store saves only then.
    dirty: bool,
}

impl Vault {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace `value` with a stable token such as `PERSON_1`. `record` names the underlying
    /// record so a later restore can be permission-checked.
    pub fn mask(&mut self, label: &str, record: &str, value: &str) -> String {
        self.mask_entry(label, record, value.to_string(), false)
    }

    /// As `mask`, for a value that is not text: the token restores to the same JSON value (O39).
    /// A text passed here is masked as a text.
    pub fn mask_json(&mut self, label: &str, record: &str, value: &serde_json::Value) -> String {
        match value {
            serde_json::Value::String(t) => self.mask(label, record, t),
            other => self.mask_entry(label, record, other.to_string(), true),
        }
    }

    fn mask_entry(&mut self, label: &str, record: &str, value: String, json: bool) -> String {
        let key = (
            label.to_string(),
            if json {
                json_key(&value)
            } else {
                value.clone()
            },
        );
        if let Some(t) = self.by_value.get(&key) {
            return t.clone();
        }
        self.next += 1;
        self.dirty = true;
        let token = format!("{label}_{}", self.next);
        self.by_value.insert(key, token.clone());
        self.by_token.insert(
            token.clone(),
            Entry {
                label: label.into(),
                value,
                record: record.into(),
                json,
            },
        );
        token
    }

    /// As `restore`, with the type of the value: a token of a value that is not text gives that
    /// value back as JSON (O39).
    pub fn restore_typed(
        &self,
        token: &str,
        can_read: impl Fn(&str) -> bool,
    ) -> Result<Restored<'_>, RestoreError> {
        let text = self.restore(token, can_read)?;
        let json = self.by_token.get(token).is_some_and(|e| e.json);
        Ok(match json {
            true => match serde_json::from_str(text) {
                Ok(v) => Restored::Json(v),
                Err(_) => Restored::Text(text),
            },
            false => Restored::Text(text),
        })
    }

    /// Resolve a token back to its value, only if `can_read(record)` allows it (D10).
    pub fn restore(
        &self,
        token: &str,
        can_read: impl Fn(&str) -> bool,
    ) -> Result<&str, RestoreError> {
        let e = self
            .by_token
            .get(token)
            .ok_or_else(|| RestoreError::UnknownToken(token.into()))?;
        if can_read(&e.record) {
            Ok(&e.value)
        } else {
            Err(RestoreError::NotPermitted(token.into()))
        }
    }

    /// How many bytes the values take, with their tokens and the names of their records.
    pub fn size(&self) -> usize {
        self.by_token
            .iter()
            .map(|(token, e)| token.len() + e.label.len() + e.value.len() + e.record.len())
            .sum()
    }

    /// Whether tokens were added or erased since the vault was loaded or marked clean.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_clean(&mut self) {
        self.dirty = false;
    }

    /// The vault as JSON, for a shared store (it holds personal data: seal it before it is kept).
    pub fn to_json(&self) -> serde_json::Value {
        let mut entries: Vec<_> = self.by_token.iter().collect();
        entries.sort_by(|a, b| a.0.cmp(b.0));
        serde_json::json!({
            "next": self.next,
            "entries": entries.into_iter().map(|(t, e)| {
                let mut j = serde_json::json!({
                    "token": t, "label": e.label, "value": e.value, "record": e.record,
                });
                if e.json {
                    j["json"] = serde_json::Value::Bool(true);
                }
                j
            }).collect::<Vec<_>>(),
        })
    }

    /// A vault from `to_json` output. A malformed document yields an empty vault.
    pub fn from_json(j: &serde_json::Value) -> Vault {
        let mut v = Vault::new();
        v.next = j["next"].as_u64().unwrap_or(0);
        for e in j["entries"].as_array().into_iter().flatten() {
            let (Some(token), Some(label), Some(value), Some(record)) = (
                e["token"].as_str(),
                e["label"].as_str(),
                e["value"].as_str(),
                e["record"].as_str(),
            ) else {
                continue;
            };
            let json = e["json"].as_bool().unwrap_or(false);
            let key = if json {
                json_key(value)
            } else {
                value.to_string()
            };
            v.by_value
                .insert((label.to_string(), key), token.to_string());
            v.by_token.insert(
                token.to_string(),
                Entry {
                    label: label.into(),
                    value: value.into(),
                    record: record.into(),
                    json,
                },
            );
        }
        v
    }

    /// Erase every token of a record (data-subject erasure).
    pub fn erase_record(&mut self, record: &str) {
        self.dirty = true;
        self.by_token.retain(|_, e| e.record != record);
        let live: std::collections::HashSet<_> = self.by_token.keys().cloned().collect();
        self.by_value.retain(|_, t| live.contains(t));
    }
}

// ---- tokens inside text (D110: the chat of the in-app agent keeps one vault) ----------------------

/// The words of `text` with the byte offset of each: runs of letters, digits and underscores. Any
/// letter counts, not only the ASCII ones, so that a token inside a longer word (`xNAME_1`,
/// `NAME_1é`) is part of that word and not a word of its own.
fn words(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in text.char_indices() {
        let part = c.is_alphanumeric() || c == '_';
        match (part, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push((s, &text[s..i]));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, &text[s..]));
    }
    out
}

/// Whether `word` has the shape of a mask token, `LABEL_n`: upper-case ASCII letters, digits and
/// underscores, a letter first, and an underscore and digits at the end. Only the vault can say that
/// a word of that shape is a token; plenty of codes have it (`SKU_12`).
pub fn is_token_shaped(word: &str) -> bool {
    word.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && word
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && word.rsplit_once('_').is_some_and(|(label, n)| {
            !label.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
        })
}

/// Whether `text` has a word of the shape of a token: the cheap test that tells a caller it is worth
/// looking up a vault.
pub fn has_token_shaped_word(text: &str) -> bool {
    words(text).into_iter().any(|(_, w)| is_token_shaped(w))
}

/// `text` with each token of `vault` that stands as a word of its own replaced by the value it
/// stands for. A word that is not a token of this vault stays as it is, and so does a token inside
/// a longer word. For the screen of the person whose vault it is; the permission to see the value
/// was theirs when the token was made.
pub fn restore_text(vault: &Vault, text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for (at, word) in words(text) {
        if !is_token_shaped(word) {
            continue;
        }
        if let Ok(value) = vault.restore(word, |_| true) {
            out.push_str(&text[done..at]);
            out.push_str(value);
            done = at + word.len();
        }
    }
    out.push_str(&text[done..]);
    out
}

/// [`restore_text`] over every string of a JSON value (the keys stay).
pub fn restore_json(vault: &Vault, value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) => {
            if has_token_shaped_word(s) {
                *s = restore_text(vault, s);
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(|v| restore_json(vault, v)),
        serde_json::Value::Object(map) => map.values_mut().for_each(|v| restore_json(vault, v)),
        _ => {}
    }
}

/// The tokens of `vault` that `text` holds as words inside a longer text. A text that is exactly
/// one token is not such a case: that is the form in which a token is put back when it is written
/// (a whole field value). An embedded one is not put back by anything, so a caller that is about to
/// write `text` can refuse it instead of storing the placeholder as if it were the data.
pub fn embedded_tokens(vault: &Vault, text: &str) -> Vec<String> {
    if is_token_shaped(text) && vault.restore(text, |_| true).is_ok() {
        return Vec::new();
    }
    let mut found: Vec<String> = Vec::new();
    for (_, word) in words(text) {
        if is_token_shaped(word)
            && vault.restore(word, |_| true).is_ok()
            && !found.iter().any(|f| f == word)
        {
            found.push(word.to_string());
        }
    }
    found
}

/// The first token of `vault` that a string inside `value` holds embedded (see [`embedded_tokens`]).
pub fn first_embedded_token(vault: &Vault, value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(s) => embedded_tokens(vault, s).into_iter().next(),
        serde_json::Value::Array(items) => {
            items.iter().find_map(|v| first_embedded_token(vault, v))
        }
        serde_json::Value::Object(map) => map.values().find_map(|v| first_embedded_token(vault, v)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_defaults() {
        use DataClass::*;
        assert_eq!(
            mode_for(PrincipalKind::Agent, Financial, true),
            MaskMode::Deny
        );
        assert_eq!(
            mode_for(PrincipalKind::Agent, Secret, false),
            MaskMode::Deny
        );
        assert_eq!(
            mode_for(PrincipalKind::Agent, Internal, true),
            MaskMode::Mask
        );
        assert_eq!(mode_for(PrincipalKind::Agent, None, false), MaskMode::Allow);
        assert_eq!(
            mode_for(PrincipalKind::User, Financial, true),
            MaskMode::Allow
        );
    }

    #[test]
    fn a_service_reads_under_the_rules_of_a_user() {
        use DataClass::*;
        for (class, personal) in [
            (Financial, true),
            (Internal, true),
            (None, false),
            (ConfidentialHr, true),
        ] {
            assert_eq!(
                mode_for(PrincipalKind::Service, class, personal),
                mode_for(PrincipalKind::User, class, personal)
            );
        }
        assert_eq!(
            mode_for(PrincipalKind::Service, Secret, false),
            MaskMode::Deny
        );
    }

    #[test]
    fn tokens_are_stable_and_restorable() {
        let mut v = Vault::new();
        let a = v.mask("PERSON", "party:1", "Ada Lovelace");
        assert_eq!(a, v.mask("PERSON", "party:1", "Ada Lovelace"));
        assert_ne!(a, v.mask("PERSON", "party:2", "Alan Turing"));
        assert_eq!(v.restore(&a, |_| true), Ok("Ada Lovelace"));
    }

    #[test]
    fn restore_respects_permission() {
        let mut v = Vault::new();
        let t = v.mask("PERSON", "party:1", "Ada");
        assert_eq!(
            v.restore(&t, |_| false),
            Err(RestoreError::NotPermitted(t.clone()))
        );
        assert_eq!(
            v.restore("PERSON_99", |_| true),
            Err(RestoreError::UnknownToken("PERSON_99".into()))
        );
    }

    #[test]
    fn a_vault_survives_a_round_trip_through_json_and_tracks_changes() {
        let mut v = Vault::new();
        assert!(!v.is_dirty());
        let a = v.mask("PERSON", "party:1", "Ada Lovelace");
        assert!(v.is_dirty());
        let mut w = Vault::from_json(&v.to_json());
        assert!(!w.is_dirty());
        assert_eq!(w.restore(&a, |_| true), Ok("Ada Lovelace"));
        assert_eq!(
            w.mask("PERSON", "party:1", "Ada Lovelace"),
            a,
            "stays stable"
        );
        assert!(!w.is_dirty(), "a known value changes nothing");
        let b = w.mask("PERSON", "party:2", "Alan Turing");
        assert_ne!(a, b, "the counter continues");
        assert!(w.is_dirty());
        assert_eq!(
            Vault::from_json(&serde_json::json!("junk")).to_json()["next"],
            0
        );
    }

    /// O39: a value that is not text gets a token that restores to the same typed value, apart
    /// from a text of the same letters, and survives the shared store.
    #[test]
    fn a_value_that_is_not_text_restores_to_the_same_type() {
        use serde_json::json;
        let mut v = Vault::new();
        let n = v.mask_json("AGE", "party:1", &json!(36));
        let s = v.mask("AGE", "party:1", "36");
        let b = v.mask_json("VIP", "party:1", &json!(true));
        assert_ne!(n, s, "the number and the text are two values");
        assert_eq!(v.mask_json("AGE", "party:1", &json!(36)), n, "stable");
        assert_eq!(v.restore_typed(&n, |_| true), Ok(Restored::Json(json!(36))));
        assert_eq!(v.restore_typed(&s, |_| true), Ok(Restored::Text("36")));
        assert_eq!(
            v.restore_typed(&b, |_| true),
            Ok(Restored::Json(json!(true)))
        );
        let w = Vault::from_json(&v.to_json());
        assert_eq!(w.restore_typed(&n, |_| true), Ok(Restored::Json(json!(36))));
        assert_eq!(w.restore_typed(&s, |_| true), Ok(Restored::Text("36")));
        assert_eq!(
            v.mask_json("NAME", "party:1", &json!("Ada")),
            v.mask("NAME", "party:1", "Ada"),
            "a text is masked as a text"
        );
    }

    #[test]
    fn erasure_removes_tokens() {
        let mut v = Vault::new();
        let t = v.mask("PERSON", "party:1", "Ada");
        v.erase_record("party:1");
        assert!(matches!(
            v.restore(&t, |_| true),
            Err(RestoreError::UnknownToken(_))
        ));
        assert_ne!(v.mask("PERSON", "party:1", "Ada"), t);
    }

    // ---- tokens inside text ----------------------------------------------------------------

    fn vault_with_two() -> (Vault, String, String) {
        let mut v = Vault::new();
        let a = v.mask("CONTACT_NAME", "lead:1", "Erika Example");
        let b = v.mask("EMAIL", "lead:1", "erika@example.test");
        (v, a, b)
    }

    #[test]
    fn a_token_has_a_shape_and_a_code_can_have_it_too() {
        for ok in ["NAME_1", "CONTACT_NAME_12", "A_1", "EMAIL_300"] {
            assert!(is_token_shaped(ok), "{ok}");
        }
        for no in [
            "",
            "name_1",
            "Name_1",
            "NAME",
            "NAME_",
            "_NAME_1",
            "NAME_1a",
            "NAME__",
            "NAME-1",
            "1_2",
            "_1",
            "NAME_1_",
            "\u{c5}NAME_1",
            "NAME_\u{661}",
        ] {
            assert!(!is_token_shaped(no), "{no:?}");
        }
        assert!(has_token_shaped_word("call NAME_1 on Monday"));
        assert!(!has_token_shaped_word("call Erika on Monday"));
    }

    #[test]
    fn a_token_is_put_back_where_it_stands_as_a_word() {
        let (v, name, email) = vault_with_two();
        assert_eq!(
            (name.as_str(), email.as_str()),
            ("CONTACT_NAME_1", "EMAIL_2")
        );
        assert_eq!(
            restore_text(&v, "The contact is CONTACT_NAME_1 (EMAIL_2)."),
            "The contact is Erika Example (erika@example.test)."
        );
        // At the edges of the text and next to punctuation, a quote, a bracket, a dash.
        assert_eq!(restore_text(&v, "CONTACT_NAME_1"), "Erika Example");
        assert_eq!(
            restore_text(&v, "\"CONTACT_NAME_1\"/EMAIL_2"),
            "\"Erika Example\"/erika@example.test"
        );
        assert_eq!(restore_text(&v, "a-CONTACT_NAME_1-b"), "a-Erika Example-b");
        // Several times, and the empty text.
        assert_eq!(
            restore_text(&v, "CONTACT_NAME_1, CONTACT_NAME_1"),
            "Erika Example, Erika Example"
        );
        assert_eq!(restore_text(&v, ""), "");
    }

    #[test]
    fn a_token_is_not_put_back_inside_a_longer_word_and_an_unknown_one_stays() {
        let (v, _, _) = vault_with_two();
        for text in [
            "xCONTACT_NAME_1",
            "CONTACT_NAME_1x",
            "CONTACT_NAME_12",
            "_CONTACT_NAME_1",
            "CONTACT_NAME_1_",
            "\u{c5}CONTACT_NAME_1",
            "CONTACT_NAME_1\u{e9}",
            "CONTACT_NAME_9",
            "PHONE_1",
            "contact_name_1",
            "no token here",
        ] {
            assert_eq!(restore_text(&v, text), text, "{text}");
        }
    }

    #[test]
    fn a_value_that_looks_like_a_token_is_put_back_once_and_not_again() {
        let mut v = Vault::new();
        let t = v.mask("NOTE", "lead:1", "see NOTE_1 and EMAIL_2");
        assert_eq!(t, "NOTE_1");
        assert_eq!(restore_text(&v, "NOTE_1"), "see NOTE_1 and EMAIL_2");
    }

    #[test]
    fn a_value_that_is_not_text_is_put_back_as_its_text() {
        let mut v = Vault::new();
        let t = v.mask_json("AGE", "lead:1", &serde_json::json!(42));
        assert_eq!(restore_text(&v, &format!("is {t}.")), "is 42.");
    }

    #[test]
    fn every_string_of_a_json_value_is_restored_and_the_keys_stay() {
        let (v, _, _) = vault_with_two();
        let mut j = serde_json::json!({
            "CONTACT_NAME_1": "CONTACT_NAME_1",
            "list": ["a CONTACT_NAME_1", 3, null, {"x": "EMAIL_2"}],
            "n": 7
        });
        restore_json(&v, &mut j);
        assert_eq!(
            j,
            serde_json::json!({
                "CONTACT_NAME_1": "Erika Example",
                "list": ["a Erika Example", 3, null, {"x": "erika@example.test"}],
                "n": 7
            })
        );
    }

    #[test]
    fn a_token_inside_a_longer_text_is_found_and_a_whole_value_is_not() {
        let (v, name, _) = vault_with_two();
        // The whole value is the form that is put back when it is written.
        assert!(embedded_tokens(&v, &name).is_empty());
        assert_eq!(
            embedded_tokens(&v, "Call CONTACT_NAME_1 on Monday"),
            std::slice::from_ref(&name)
        );
        assert_eq!(
            embedded_tokens(&v, &format!("{name} ")),
            std::slice::from_ref(&name)
        );
        assert_eq!(
            embedded_tokens(&v, "CONTACT_NAME_1 and EMAIL_2 and CONTACT_NAME_1"),
            ["CONTACT_NAME_1", "EMAIL_2"]
        );
        // Not a token of this vault, not a word of its own, or no token at all.
        assert!(embedded_tokens(&v, "Call PHONE_9 on Monday").is_empty());
        assert!(embedded_tokens(&v, "xCONTACT_NAME_1").is_empty());
        assert!(embedded_tokens(&v, "Call Erika on Monday").is_empty());
        let j = serde_json::json!({"id": "l1", "rows": [{"note": "Call CONTACT_NAME_1"}]});
        assert_eq!(
            first_embedded_token(&v, &j).as_deref(),
            Some("CONTACT_NAME_1")
        );
        assert_eq!(
            first_embedded_token(&v, &serde_json::json!({"contact_name": "CONTACT_NAME_1"})),
            None
        );
    }
}
