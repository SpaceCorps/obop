//! What a call put back for mask tokens (D40), taken out again of what it says in words.
//!
//! The dispatcher gives a guard and a handler the values behind the tokens that a caller sent.
//! Their refusals, and the row refusals and source ids of a bulk answer, are free text that often
//! repeats an input, and they go back to the caller as they are. So each value that was put back
//! is replaced by its token again before the answer leaves.

use crate::{CallError, Response, Value, errors};

/// A value that was put back, and the token it was put back for.
pub(crate) type Put = (String, String);

/// The answer of command `id` with no value of `put` in its words.
pub(crate) fn answer(
    id: &str,
    out: Result<Response, CallError>,
    mut put: Vec<Put>,
) -> Result<Response, CallError> {
    if put.is_empty() {
        return out;
    }
    // The longest first: a value that holds another is replaced whole.
    put.sort_by_key(|(real, _)| std::cmp::Reverse(real.len()));
    match out {
        Err(CallError::Handler(said)) => Err(CallError::Handler(text(&said, &put))),
        Ok(mut r) => {
            if matches!(
                id.rsplit_once('.'),
                Some((_, "bulk_create" | "bulk_upsert" | "bulk_delete"))
            ) {
                bulk(&mut r.value, &put);
            }
            Ok(r)
        }
        other => other,
    }
}

/// `said` with the token in place of each value, as it is and as `{:?}` writes it. A code of
/// `errors::TABLE` at the front stays as it is.
fn text(said: &str, put: &[Put]) -> String {
    let start = said
        .split_once(": ")
        .filter(|(head, _)| errors::row(head).is_some())
        .map_or(0, |(head, _)| head.len() + 2);
    let mut rest = said[start..].to_string();
    for (real, token) in put {
        if real.is_empty() {
            continue;
        }
        let quoted = format!("{real:?}");
        for seen in [real.as_str(), &quoted[1..quoted.len() - 1]] {
            rest = rest.replace(seen, token);
        }
    }
    format!("{}{rest}", &said[..start])
}

/// The parts of a bulk answer that repeat what was sent: the refusals of rows and the source ids.
fn bulk(v: &mut Value, put: &[Put]) {
    let Value::Map(m) = v else { return };
    for (list, key) in [("errors", "error"), ("already_imported_rows", "source_id")] {
        let Some(Value::List(rows)) = m.get_mut(list) else {
            continue;
        };
        for row in rows {
            if let Value::Map(r) = row
                && let Some(Value::Text(t)) = r.get_mut(key)
            {
                *t = text(t, put);
            }
        }
    }
}
