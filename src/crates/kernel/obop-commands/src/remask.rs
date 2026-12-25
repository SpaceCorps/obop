//! What a call says in words after it put values back for mask tokens (D40).
//!
//! The dispatcher gives a guard and a handler the values behind the tokens that a caller sent.
//! Their refusals, and the row refusals of a bulk answer, are free text that can repeat such a
//! value, and they go back to the caller. Putting the token in the value's place again would not
//! do: the same text repeats what the caller chose (a field name, a key, a line of a file), so a
//! caller could send a list of guesses beside a token and see which of them turned into the
//! token. So the words of such a refusal are not passed on at all: the code of `errors::TABLE`
//! at the front stays, and a fixed sentence follows.

use crate::{CallError, Response, Value, errors};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// What a refusal says instead of its words: the same for every call that put a value back.
const WITHHELD: &str = "refused; the reason is withheld, because the call sent mask tokens and a \
                        reason can repeat what they stand for";

/// The answer of command `id`; `restored` says that values were put back for tokens.
pub(crate) fn answer(
    id: &str,
    out: Result<Response, CallError>,
    restored: bool,
) -> Result<Response, CallError> {
    if !restored {
        return out;
    }
    match out {
        Err(CallError::Handler(said)) => Err(CallError::Handler(withheld(&said))),
        Ok(mut r) => {
            if bulk(id) {
                rows(&mut r.value);
            }
            Ok(r)
        }
        other => other,
    }
}

/// The refusal of a repeat under an `idempotency_key` that a different request used. A retry of a
/// call that sent tokens, whose answer was kept before an upgrade, is refused with it too, so it
/// says to look for the rows: with a new key they would be written twice.
pub(crate) const KEY_USED: &str = "this idempotency_key was already used for a different request; \
                                   use a new key for different rows, and if this repeats an \
                                   earlier call, first check whether its rows were already written";

/// What `engine::hints::check_ref_filters` says, behind `model.field`, of a write that a filter
/// would check against a value whose class hides it from agents.
pub(crate) const ASK_A_PERSON: &str = "what may be picked here is checked against a value that \
                                       agents are not shown, so an agent cannot set it: ask a \
                                       person";

/// Whether `said` is [`ASK_A_PERSON`] behind the name of a model and a field, and nothing else.
fn asks_a_person(said: &str) -> bool {
    said.strip_suffix(ASK_A_PERSON)
        .and_then(|s| s.strip_suffix(": "))
        .is_some_and(|name| {
            name.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
        })
}

/// [`WITHHELD`], behind the code of `errors::TABLE` that `said` begins with, if it has one.
/// [`KEY_USED`] and [`ASK_A_PERSON`] are passed on: they are the same words for every call, and
/// they say what to do.
fn withheld(said: &str) -> String {
    if said == KEY_USED {
        return said.into();
    }
    match said.split_once(": ") {
        Some((errors::code::REF_NOT_ALLOWED, rest)) if asks_a_person(rest) => said.into(),
        Some((head, _)) if errors::row(head).is_some() => format!("{head}: {WITHHELD}"),
        _ => WITHHELD.into(),
    }
}

/// The refusals that a bulk answer lists by row; their row numbers and codes stay.
fn rows(v: &mut Value) {
    let Value::Map(m) = v else { return };
    let Some(Value::List(rows)) = m.get_mut("errors") else {
        return;
    };
    for row in rows {
        if let Value::Map(r) = row
            && let Some(Value::Text(t)) = r.get_mut("error")
            && !asks_a_person(t)
        {
            *t = WITHHELD.into();
        }
    }
}

/// Whether command `id` is one that answers row by row and keeps its answer for a repeat.
pub(crate) fn bulk(id: &str) -> bool {
    matches!(
        id.rsplit_once('.'),
        Some((_, "bulk_create" | "bulk_upsert" | "bulk_delete"))
    )
}

/// Where the dispatcher keeps what the caller sent of a bulk call whose tokens it replaced.
pub(crate) const SENT: &str = "_sent";

/// What the caller sent of the call that runs `m`. The fingerprint of an `idempotency_key` is
/// taken of this: were the values put back part of it, a guess sent in place of a token would be
/// answered from storage when it is right.
pub(crate) fn sent(m: &BTreeMap<String, Value>) -> &BTreeMap<String, Value> {
    match m.get(SENT) {
        Some(Value::Map(as_sent)) => as_sent,
        _ => m,
    }
}

/// Where the dispatcher keeps what the tokens of a bulk call stood for, as a digest.
pub(crate) const PUT_BACK: &str = "_put_back";

/// The digest of the bulk input `m` with the values put back. It is taken of the inputs that the
/// fingerprints of `bulk_create`, `bulk_upsert` and `bulk_delete` are taken of and of no other:
/// one that the fingerprint does not read would be a guess that a repeat tries against the value
/// behind a token of the first call. A default spelt out reads as the input left out.
pub(crate) fn digest(m: &BTreeMap<String, Value>) -> String {
    let part = |k: &str| m.get(k).filter(|v| !matches!(v, Value::Null)).cloned();
    let asked = Value::List(vec![
        part("mode").unwrap_or_else(|| Value::text("all_or_nothing")),
        part("rows")
            .or_else(|| part("csv"))
            .or_else(|| part("ids"))
            .unwrap_or(Value::Null),
        part("key").unwrap_or(Value::Null),
        part("source").unwrap_or(Value::Null),
        part("on_existing").unwrap_or(Value::Null),
    ]);
    let text = asked.to_json().to_string();
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// [`digest`] of the call that runs `m`, if a token of it was replaced. Token names start over in
/// each session, so the same words can stand for other values: a stored answer is given to a call
/// that sent tokens only when they stand for what they stood for when it was made.
pub(crate) fn put_back(m: &BTreeMap<String, Value>) -> Option<&str> {
    match m.get(PUT_BACK) {
        Some(Value::Text(t)) => Some(t),
        _ => None,
    }
}

/// The answer to keep for a repeat of the call that runs `m`. A repeat may come from a session
/// that puts nothing back and is answered as it was kept, so no words are kept that could repeat
/// a value put back.
pub(crate) fn kept(m: &BTreeMap<String, Value>, answer: &Value) -> Value {
    let mut answer = answer.clone();
    if m.contains_key(SENT) {
        rows(&mut answer);
    }
    answer
}
