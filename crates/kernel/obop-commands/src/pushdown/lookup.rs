//! Lookups by value that used to read a whole model (D76, package Q9): the public site's
//! `find_by`, the token lookup of a receipt and the records that point at it, the sequence
//! backfill and the sweep of expired idempotency answers.
//!
//! Each asks the same question as before, "the records of this model that meet this condition",
//! and the condition is one that only a few records meet. Before, the answer was `Backend::list`
//! (every record of the model, handed to the caller, which kept the few it wanted). Now, with
//! `OBOP_QUERY_PUSHDOWN` on, it is one `Backend::query` with a spec from `QuerySpec::text_in`,
//! `text_unset`, `int_at_most` or `int_unset`: a statement with the value as a parameter, over the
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

/// The candidates of a condition that the database is asked for in several statements, each
/// ordered as its spec says and at most `limit` records long (D76 Q9: the sweep of expired
/// idempotency answers).
///
/// Together the specs ask for a superset of the records that meet `whole`; the caller checks each
/// returned record again with `whole` before it acts. The answer is the records of the specs one
/// after the other, each once, and `false`: a page, which may be followed by another.
///
/// With the switch off, or on a store that does not answer, the answer is every record that meets
/// `whole`, in insertion order, from one whole-model read, and `true`: nothing is left for a
/// second call to find, so the caller does not ask again (and does not read the model again). In
/// shadow mode the same whole-model read answers, and the records of the specs that meet `whole`
/// are compared with it: the same set when no statement reached its limit, otherwise at least a
/// full page of them.
pub(crate) fn candidates(
    settings: &Settings,
    backend: &dyn Backend,
    model: &str,
    specs: Option<Vec<QuerySpec>>,
    limit: usize,
    whole: &dyn Fn(&Fields) -> bool,
) -> Result<(Rows, bool), String> {
    let mode = settings.mode();
    let specs = specs.map(|v| {
        v.into_iter()
            .map(|mut s| {
                s.strict = settings.strict();
                s
            })
            .collect::<Vec<_>>()
    });
    // `None`: a store that does not answer. Otherwise the rows and whether a statement was full.
    let pushed = |specs: &[QuerySpec]| -> Result<Option<(Rows, bool)>, String> {
        let mut out: Rows = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut full = false;
        for spec in specs {
            let Some(page) = backend.query(spec)? else {
                return Ok(None);
            };
            full |= page.rows.len() >= limit;
            for row in page.rows {
                if seen.insert(row.0.clone()) {
                    out.push(row);
                }
            }
        }
        Ok(Some((out, full)))
    };
    match (mode, specs) {
        (super::Mode::On, Some(specs)) => match pushed(&specs)? {
            Some((rows, _)) => {
                LOOKUP_PUSH.fetch_add(1, Relaxed);
                Ok((rows, false))
            }
            None => {
                LOOKUP_ORACLE.fetch_add(1, Relaxed);
                Ok((whole_model(backend, model, None, whole)?, true))
            }
        },
        (super::Mode::Shadow, Some(specs)) => {
            let answer = whole_model(backend, model, None, whole)?;
            if settings.sample() {
                match pushed(&specs) {
                    Ok(None) => {}
                    Ok(Some((rows, full))) => {
                        let all: std::collections::HashSet<&str> =
                            answer.iter().map(|r| r.0.as_str()).collect();
                        let meet: Vec<&str> = rows
                            .iter()
                            .filter(|r| whole(&r.1))
                            .map(|r| r.0.as_str())
                            .collect();
                        let inside = meet.iter().all(|id| all.contains(id));
                        let same = inside
                            && if full {
                                meet.len() >= limit.min(answer.len())
                            } else {
                                meet.len() == answer.len()
                            };
                        if same {
                            SHADOW_SAME.fetch_add(1, Relaxed);
                        } else {
                            SHADOW_DIFFERENT.fetch_add(1, Relaxed);
                            eprintln!(
                                "query pushdown shadow: a lookup in {model}: the database's                                  candidates differ from the whole-model read ({} of {}                                  records); a write between the two reads can explain it",
                                meet.len(),
                                answer.len()
                            );
                        }
                    }
                    Err(e) => {
                        SHADOW_FAILED.fetch_add(1, Relaxed);
                        let first: String = e.chars().take(200).collect();
                        eprintln!(
                            "query pushdown shadow: a lookup in {model}: the pushed query                              failed: {first}"
                        );
                    }
                }
            }
            Ok((answer, true))
        }
        _ => Ok((whole_model(backend, model, None, whole)?, true)),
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
    text_is_by(settings, backend, model, field, value, &|a, b| a == b)
}

/// [`text_is`] where the whole-model read compares each stored text with `value` by `same`.
///
/// The token lookup of a receipt passes a constant-time compare: with the switch off, in shadow
/// mode, and on a store that does not answer, the whole-model read then compares every stored
/// token the same way, without stopping at the first difference, as it did before Q9. `same`
/// must mean what `==` means; only how long it takes may differ.
pub(crate) fn text_is_by(
    settings: &Settings,
    backend: &dyn Backend,
    model: &str,
    field: &str,
    value: &str,
    same: &dyn Fn(&str, &str) -> bool,
) -> Result<Rows, String> {
    let spec = QuerySpec::text_in(model, field, &[value.to_string()], None).ok();
    rows(settings, backend, model, spec, None, &|f| {
        f.get(field)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|t| same(t, value))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn fields(v: serde_json::Value) -> Fields {
        match v {
            serde_json::Value::Object(m) => m,
            _ => panic!("an object"),
        }
    }

    // The whole-model read compares every stored text by the compare it is given, also the ones
    // after the match: with the switch off, in shadow mode, and on a store that does not answer
    // (memory). The token lookup relies on it for its constant-time compare.
    #[test]
    fn the_whole_model_read_compares_every_stored_text_by_the_given_compare() {
        let store = obop_storage::open("memory:").unwrap();
        let ops: Vec<obop_storage::Op> = [
            ("a", serde_json::json!({"t": "one"})),
            ("b", serde_json::json!({"t": "two"})),
            ("c", serde_json::json!({"t": "three"})),
            ("d", serde_json::json!({"t": 4})),
            ("e", serde_json::json!({})),
        ]
        .into_iter()
        .map(|(id, f)| obop_storage::Op::Insert {
            model: "m".into(),
            id: id.into(),
            fields: fields(f),
        })
        .collect();
        store.apply(&ops).unwrap();
        for mode in [super::super::Mode::Off, super::super::Mode::Shadow, super::super::Mode::On] {
            let settings = Settings::new();
            settings.set_mode(mode);
            settings.set_shadow_percent(100);
            let seen = Cell::new(Vec::<String>::new());
            let rows = text_is_by(&settings, &*store, "m", "t", "two", &|a, b| {
                let mut v = seen.take();
                v.push(a.to_string());
                seen.set(v);
                a == b
            })
            .unwrap();
            assert_eq!(
                rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
                ["b"],
                "{mode:?}"
            );
            assert_eq!(seen.take(), ["one", "two", "three"], "{mode:?}");
        }
    }
}
