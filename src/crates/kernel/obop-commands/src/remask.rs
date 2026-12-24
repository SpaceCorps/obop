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
            if matches!(
                id.rsplit_once('.'),
                Some((_, "bulk_create" | "bulk_upsert" | "bulk_delete"))
            ) {
                rows(&mut r.value);
            }
            Ok(r)
        }
        other => other,
    }
}

/// [`WITHHELD`], behind the code of `errors::TABLE` that `said` begins with, if it has one.
fn withheld(said: &str) -> String {
    match said.split_once(": ") {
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
        {
            *t = WITHHELD.into();
        }
    }
}
