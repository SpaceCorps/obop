//! Lookups by value that used to read a whole model (D76, package Q9): the public site's
//! `find_by`, the token lookup of a receipt and the records that point at it, the sequence
//! backfill and the sweep of expired idempotency answers.
//!
//! Each asks the same question as before, "the records of this model that meet this condition",
//! and the condition is one that only a few records meet. Before, the answer was `Backend::list`
//! (every record of the model, handed to the caller, which kept the few it wanted). Now, with
//! `OBOP_QUERY_PUSHDOWN` on, it is one `Backend::query` with a spec from `QuerySpec::text_in`,
//! `text_unset` or `int_at_most_or_unset`: a statement with the value as a parameter, over the
//! expression of the field's slot, which an index of D78 on that field has too. Only the records
//! that meet the condition are read.
//!
//! The switch decides, as it does for `list` and `search`:
//!
//! * `off` (the default): the whole-model read of before, unchanged.
//! * `on`: the database answers; a store that does not answer (memory and SQLite, a name that is
//!   not an identifier, a data exception of the database) leaves the call to the whole-model
//!   read. Counted in [`super::metrics`] as `lookup_push` and `lookup_oracle`.
//! * `shadow`: the whole-model read answers and the database's answer is compared with it, in the
//!   same counters as the other shadow comparisons. A difference is logged by model, never by
//!   value.
//!
//! The in-memory condition (`whole`) is the definition of the answer. Each pushed condition is
//! exact on its own, or the caller checks every returned record again (the idempotency sweep).

use super::{LOOKUP_ORACLE, LOOKUP_PUSH, SHADOW_DIFFERENT, SHADOW_FAILED, SHADOW_SAME, Settings};
use obop_storage::spec::QuerySpec;
use obop_storage::{Backend, Fields};
use std::sync::atomic::Ordering::Relaxed;

type Rows = Vec<(String, Fields)>;

/// What a whole-model read answers: the records that meet `whole`, in insertion order, at most
/// `limit` of them.
fn whole_model(
    backend: &dyn Backend,
    model: &str,
    limit: Option<usize>,
    whole: &dyn Fn(&Fields) -> bool,
) -> Result<Rows, String> {
    let rows = backend.list(model)?.into_iter().filter(|(_, f)| whole(f));
    Ok(match limit {
        Some(n) => rows.take(n).collect(),
        None => rows.collect(),
    })
}

/// The records of `model` that meet `whole`, in insertion order, at most `limit`.
///
/// `spec` is the database's form of the same condition: `None` when it cannot be written (a name
/// that is not an identifier), which leaves the call to the whole-model read.
pub(crate) fn rows(
    settings: &Settings,
    backend: &dyn Backend,
    model: &str,
    spec: Option<QuerySpec>,
    limit: Option<usize>,
    whole: &dyn Fn(&Fields) -> bool,
) -> Result<Rows, String> {
    let mode = settings.mode();
    let spec = spec.map(|mut s| {
        s.strict = settings.strict();
        s
    });
    let pushed = |spec: &QuerySpec| -> Result<Option<Rows>, String> {
        Ok(backend.query(spec)?.map(|p| p.rows))
    };
    match (mode, spec) {
        (super::Mode::On, Some(spec)) => match pushed(&spec)? {
            Some(rows) => {
                LOOKUP_PUSH.fetch_add(1, Relaxed);
                Ok(rows)
            }
            None => {
                LOOKUP_ORACLE.fetch_add(1, Relaxed);
                whole_model(backend, model, limit, whole)
            }
        },
        (super::Mode::Shadow, Some(spec)) => {
            let answer = whole_model(backend, model, limit, whole)?;
            if settings.sample() {
                match pushed(&spec) {
                    Ok(None) => {}
                    Ok(Some(p)) => {
                        let same = p.len() == answer.len()
                            && p.iter().zip(&answer).all(|(a, b)| a.0 == b.0 && a.1 == b.1);
                        if same {
                            SHADOW_SAME.fetch_add(1, Relaxed);
                        } else {
                            SHADOW_DIFFERENT.fetch_add(1, Relaxed);
                            eprintln!(
                                "query pushdown shadow: a lookup in {model}: the database's \
                                 answer differs from the whole-model read ({} against {} \
                                 records); a write between the two reads can explain it",
                                p.len(),
                                answer.len()
                            );
                        }
                    }
                    Err(e) => {
                        SHADOW_FAILED.fetch_add(1, Relaxed);
                        let first: String = e.chars().take(200).collect();
                        eprintln!(
                            "query pushdown shadow: a lookup in {model}: the pushed query \
                             failed: {first}"
                        );
                    }
                }
            }
            Ok(answer)
        }
        _ => whole_model(backend, model, limit, whole),
    }
}

/// The records of `model` whose text field `field` is exactly `value`, in insertion order.
pub(crate) fn text_is(
    settings: &Settings,
    backend: &dyn Backend,
    model: &str,
    field: &str,
    value: &str,
) -> Result<Rows, String> {
    let spec = QuerySpec::text_in(model, field, &[value.to_string()], None).ok();
    rows(settings, backend, model, spec, None, &|f| {
        f.get(field).and_then(serde_json::Value::as_str) == Some(value)
    })
}
