//! Keyset paging for `search` and `list` (D78 Decisions 6 to 9): the rules that a call that pages
//! follows, the cursor, and the answer's `next`, `total` and `next_since`.
//!
//! The arms of a keyset page are `obop_storage::keyset` (pure; PostgreSQL runs them as one
//! statement each) and `Query::apply` / `Query::apply_rules` in memory (the comparison with the
//! bound uses the sort's own comparison, so both read the same order). This module owns what is
//! the same on every path:
//!
//! * the switch `OBOP_QUERY_PAGING` (off by default): the refusals of Decision 7 (an offset above
//!   10,000, an unbounded call on a model of more than `OBOP_QUERY_CANDIDATE_CAP` records) and the
//!   default order by id of a call that pages apply only when it is on, so that nothing a client
//!   relies on changes while the owner has not answered Q54. The new arguments (`after`, `total`,
//!   `updated_since`) and the answer's `next` work either way;
//! * the cursor `after`: a `KeyRing` seal of the key values of the last row, its id, a digest of
//!   the request and the time it ends, bound to the model and the caller. The checks run in a
//!   fixed order and everything that is not an authentic, unexpired cursor of this call is one
//!   text, so nothing says which check failed.

use crate::Value;
use crate::engine::{Actor, Engine};
use crate::errors::{code, coded};
use crate::query::{BoundKeys, Key, Query, TotalMode, key_to_json};
use obop_registry::{FieldKind, ModelDef};
use obop_storage::Fields;
use serde_json::{Value as J, json};
use sha2::{Digest, Sha256};

/// An offset above this is refused while `OBOP_QUERY_PAGING` is on.
pub const MAX_OFFSET: usize = 10_000;
/// How long a cursor lives, in seconds.
pub const CURSOR_TTL_SECS: i64 = 24 * 3600;
/// The longest sealed cursor that is looked at; a longer one is refused before it is decoded.
pub const MAX_CURSOR_BYTES: usize = 8 * 1024;
/// The longest text order key a cursor carries.
pub const MAX_KEY_BYTES: usize = 256;
/// The exact total counts up to this many records; beyond it the planner's estimate answers.
pub const EXACT_TOTAL_UP_TO: u64 = 50_000;

const INVALID: &str = "the cursor does not belong to this request; start again without after";
const EXPIRED: &str = "the cursor is older than 24 hours; start again without after";

/// The arguments that only `search` has.
const SEARCH_ONLY: [&str; 4] = ["after", "total", "updated_since", "include_deleted"];

/// `list` answers a plain array and has none of `search`'s paging arguments.
pub(crate) fn refuse_for_list(input: &Value) -> Result<(), String> {
    if let Value::Map(m) = input {
        for k in SEARCH_ONLY {
            if m.get(k).is_some_and(|v| *v != Value::Null) {
                return Err(coded(
                    code::USE_SEARCH,
                    &format!(
                        "{k} is an option of search; list answers a plain array and has no {k}"
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// What `prepare` learnt that the answer needs.
#[derive(Debug, Default)]
pub(crate) struct Prepared {
    /// The call pages by cursor: it reads one row more than `limit` and answers `next`.
    pub(crate) keyset: bool,
    /// The `next_since` of this iteration (Decision 9): the one its first page fixed, carried
    /// in the cursor, or, on the first page of a `search` with `updated_since`, the store's
    /// clock read before the page is read, minus the overlap.
    pub(crate) since: Option<String>,
}

/// Apply the rules of paging to a parsed call and open its cursor: refusals, the default order,
/// the extra row. `search` is false for `list`.
pub(crate) fn prepare(
    eng: &Engine,
    def: &ModelDef,
    q: &mut Query,
    input: &Value,
    actor: &Actor,
    search: bool,
) -> Result<Prepared, String> {
    prepare_counted(eng, def, q, input, actor, search, &|| {
        eng.backend().count(def.name)
    })
}

/// [`prepare`] with the number of candidate rows given by `count` (asked only when the switch
/// is on and the call has no limit): a computed model counts the rows its module computed, not
/// records of the store.
pub(crate) fn prepare_counted(
    eng: &Engine,
    def: &ModelDef,
    q: &mut Query,
    input: &Value,
    actor: &Actor,
    search: bool,
    count: &dyn Fn() -> Result<usize, String>,
) -> Result<Prepared, String> {
    if !search {
        refuse_for_list(input)?;
    }
    let on = eng.pushdown.paging();
    // What a new argument refuses, whatever the switch says.
    if q.after.is_some() {
        if q.offset != 0 {
            return Err(
                "offset cannot be used with after: the cursor already says where to continue"
                    .into(),
            );
        }
        if q.limit.is_none() {
            return Err(coded(
                code::LIMIT_REQUIRED,
                "after needs a limit (1 to 5000)",
            ));
        }
    }
    // What changes a call that works today: only with the switch on (Q54).
    if on {
        if q.offset > MAX_OFFSET {
            return Err(coded(
                code::OFFSET_TOO_LARGE,
                &format!(
                    "offset is at most {MAX_OFFSET}; continue with after (use search and pass the next of the previous page)"
                ),
            ));
        }
        if q.limit.is_none()
            && let Some(cap) = eng.pushdown.candidate_cap()
            && count()? as u64 > cap
        {
            return Err(coded(
                code::LIMIT_REQUIRED,
                &format!(
                    "{} has more than {cap} records: pass limit (1 to 5000) and continue with after",
                    def.name
                ),
            ));
        }
    }
    q.by_id = q.after.is_some() || (on && (q.limit.is_some() || q.offset > 0));
    let keyset = search && q.limit.is_some() && (q.after.is_some() || on || !q.order.is_empty());
    q.extra = usize::from(keyset);
    let mut prepared = Prepared {
        keyset,
        since: None,
    };
    if let Some(c) = q.after.clone() {
        let (bound, since) = open(eng, def, q, input, actor, &c)?;
        q.bound = Some(bound);
        prepared.since = since;
    }
    // One iteration reports one `next_since`: the store's clock at its first page minus the
    // overlap (Decision 9). The clock is the database's on PostgreSQL (`Backend::clock_micros`),
    // the one the stamps of `updated_at` come from, never the engine's, so a host clock that is
    // ahead or behind the database's neither loses nor repeats a change. It is read before the
    // page, so a change the page does not see is stamped after it.
    if search && q.updated_since.is_some() && prepared.since.is_none() {
        let overlap = eng.pushdown.sync_overlap_ms() as i64;
        let at = eng
            .backend()
            .clock_micros()?
            .saturating_sub(overlap.saturating_mul(1000));
        prepared.since = Some(obop_storage::sysfields::fmt_micros(at));
    }
    Ok(prepared)
}

fn purpose(def: &ModelDef, actor: &Actor) -> String {
    format!("cursor:v1:{}:{}", def.name, actor.caller)
}

/// A request's digest: the model, filter, order, `lang`, `updated_since` and `include_deleted`
/// (not `limit`, `total`, `offset` or `after`), 16 hex characters. A cursor made for another
/// request is refused.
pub(crate) fn digest(def: &ModelDef, input: &Value) -> String {
    fn canon(v: &Value, out: &mut String) {
        match v {
            Value::Null => out.push('n'),
            Value::Bool(b) => out.push(if *b { 't' } else { 'f' }),
            Value::Int(i) => out.push_str(&format!("i{i};")),
            Value::Num(s) => out.push_str(&format!("d{s};")),
            Value::Text(s) => out.push_str(&format!("s{}:{s}", s.len())),
            Value::List(l) => {
                out.push('[');
                l.iter().for_each(|x| canon(x, out));
                out.push(']');
            }
            Value::Map(m) => {
                out.push('{');
                for (k, x) in m {
                    out.push_str(&format!("{}:{k}", k.len()));
                    canon(x, out);
                }
                out.push('}');
            }
        }
    }
    let mut text = format!("{}\0", def.name);
    if let Value::Map(m) = input {
        for k in [
            "filter",
            "order",
            "lang",
            "updated_since",
            "include_deleted",
        ] {
            // An absent option and a null one are the same request.
            match m.get(k) {
                None | Some(Value::Null) => {}
                Some(Value::Bool(false)) if k == "include_deleted" => {}
                Some(v) => {
                    text.push_str(k);
                    canon(v, &mut text);
                }
            }
            text.push('\0');
        }
    }
    let sum = Sha256::digest(text.as_bytes());
    obop_keys::hex(&sum[..])[..16].to_string()
}

fn invalid() -> String {
    coded(code::CURSOR_INVALID, INVALID)
}

fn key_from_json(kind: &FieldKind, wide: bool, field: &str, j: &J) -> Option<Option<Key>> {
    if j.is_null() {
        return Some(None);
    }
    Some(Some(match (field, kind) {
        // The id of a typed model with an integer key is a number when it is an order key (D104
        // Decision 5 (d), Q176); every other id is text. The cursor is sealed, so the number is
        // one the server wrote.
        ("id", _) if j.is_i64() => Key::Int(j.as_i64()?),
        ("id", _) | (_, FieldKind::Text | FieldKind::LongText | FieldKind::Ref(_)) => {
            Key::Str(j.as_str()?.to_string())
        }
        (_, FieldKind::Decimal { .. } | FieldKind::Numeric) => {
            Key::Dec(obop_values::Decimal::parse(j.as_str()?).ok()?)
        }
        // The key of a date or an instant of a typed model has 128 bits and is written as its
        // digits (D104, OR-47 (e)); the cursor is sealed, so they are digits the server wrote.
        (_, FieldKind::Date | FieldKind::Datetime) if wide && j.is_string() => {
            Key::Wide(j.as_str()?.parse::<i128>().ok()?)
        }
        // An image or a file has no key at all.
        (_, FieldKind::Image(_) | FieldKind::File(_) | FieldKind::Json | FieldKind::TextList) => {
            return None;
        }
        _ => Key::Int(j.as_i64()?),
    }))
}

/// The cursor of a page that ends with `last`: the key values of that row, its id and the
/// request's digest, sealed for this model and caller. `next_since` is the watermark an
/// incremental read carries (Decision 9).
pub(crate) fn seal(
    eng: &Engine,
    def: &ModelDef,
    q: &Query,
    input: &Value,
    actor: &Actor,
    last: &(String, Fields),
    next_since: Option<&str>,
) -> Result<String, String> {
    // The page was shown without the values of paths (D105 Decision 6), and a key of the order
    // may be one: read them again for this one row, as the page's own read did.
    let mut row = [last.clone()];
    if q.has_paths() {
        let reads = crate::engine::unit::Plain(eng.backend());
        let look = crate::engine::effects::lookup_fn(eng);
        crate::engine::paths::fill(q, &reads, &look, actor, &mut row)
            .map_err(|e| format!("could not read the path of the last row: {e}"))?;
    }
    let last = &row[0];
    let keys = q.order_keys(&last.0, &last.1);
    let mut ks = Vec::new();
    for k in &keys {
        if let Some(Key::Str(s)) = k
            && s.len() > MAX_KEY_BYTES
        {
            return Err(coded(
                code::CURSOR_KEY_TOO_LONG,
                &format!(
                    "a value of the order key is longer than {MAX_KEY_BYTES} bytes, so the page cannot continue from it; order by another field"
                ),
            ));
        }
        ks.push(k.as_ref().map_or(J::Null, key_to_json));
    }
    let mut body = json!({
        "v": 1,
        "k": ks,
        "i": last.0,
        "q": digest(def, input),
        "x": eng.now().saturating_add(CURSOR_TTL_SECS),
    });
    if let Some(s) = next_since {
        body["s"] = json!(s);
    }
    let ring = eng.pushdown.cursor_ring();
    ring.seal(&purpose(def, actor), body.to_string().as_bytes())
        .map_err(|e| format!("could not make the cursor: {e}"))
}

/// Open a cursor for this call. The checks run in a fixed order and all but the last say the same
/// words: too long, not sealed, does not open for this model and caller, a payload that does not
/// fit the request (its digest, the number and the types of its keys); only an authentic cursor
/// of this request past its time is `cursor_expired`.
fn open(
    eng: &Engine,
    def: &ModelDef,
    q: &Query,
    input: &Value,
    actor: &Actor,
    cursor: &str,
) -> Result<(BoundKeys, Option<String>), String> {
    if cursor.len() > MAX_CURSOR_BYTES || !obop_keys::is_sealed(cursor) {
        return Err(invalid());
    }
    let ring = eng.pushdown.cursor_ring();
    let plain = ring
        .open(&purpose(def, actor), cursor)
        .map_err(|_| invalid())?;
    let body: J = serde_json::from_slice(&plain).map_err(|_| invalid())?;
    let fits = (|| {
        if body["v"] != 1 || body["q"].as_str()? != digest(def, input) {
            return None;
        }
        let ks = body["k"].as_array()?;
        if ks.len() != q.order.len() {
            return None;
        }
        let keys = ks
            .iter()
            .zip(&q.order)
            .map(|(j, s)| key_from_json(&s.kind, s.wide, &s.field, j))
            .collect::<Option<Vec<_>>>()?;
        let id = body["i"].as_str()?.to_string();
        let ends = body["x"].as_i64()?;
        let since = body["s"].as_str().map(String::from);
        Some((BoundKeys { keys, id }, ends, since))
    })();
    let Some((bound, ends, since)) = fits else {
        return Err(invalid());
    };
    if eng.now() > ends {
        return Err(coded(code::CURSOR_EXPIRED, EXPIRED));
    }
    Ok((bound, since))
}

/// What a read found: the rows (with the extra one when the call asked for it), the total and
/// whether it is an estimate.
pub(crate) struct Found {
    pub(crate) rows: Vec<(String, Fields)>,
    pub(crate) total: Option<u64>,
    pub(crate) estimate: bool,
}

impl Found {
    pub(crate) fn values(&self) -> (Vec<Value>, usize) {
        (
            self.rows
                .iter()
                .map(|(id, f)| crate::engine::crud::to_row(id, f))
                .collect(),
            self.total.unwrap_or(0) as usize,
        )
    }
}

/// The answer of `search` for a page: the rows, the total, `next` and `next_since`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn answer(
    eng: &Engine,
    def: &ModelDef,
    q: &Query,
    input: &Value,
    actor: &Actor,
    prepared: &Prepared,
    mut found: Found,
) -> Result<Value, String> {
    let limit = q.limit.unwrap_or(usize::MAX);
    let more = prepared.keyset && found.rows.len() > limit;
    found.rows.truncate(limit);
    // The watermark `prepare` fixed (Decision 9), carried in the cursor.
    let since = q
        .updated_since
        .as_ref()
        .and_then(|_| prepared.since.clone());
    let next = if more {
        let last = found.rows.last().ok_or("an empty page has a next")?;
        Some(seal(eng, def, q, input, actor, last, since.as_deref())?)
    } else {
        None
    };
    let mut out = std::collections::BTreeMap::new();
    out.insert(
        "rows".to_string(),
        Value::List(
            found
                .rows
                .iter()
                .map(|(id, f)| crate::engine::crud::to_row(id, f))
                .collect(),
        ),
    );
    out.insert(
        "total".to_string(),
        match (q.total, found.total) {
            (TotalMode::None, _) | (_, None) => Value::Null,
            (_, Some(n)) => Value::Int(n as i64),
        },
    );
    if found.estimate {
        out.insert("total_is_estimate".to_string(), Value::Bool(true));
    }
    if prepared.keyset {
        out.insert(
            "next".to_string(),
            next.clone().map_or(Value::Null, Value::Text),
        );
    }
    if next.is_none()
        && let Some(s) = since
    {
        out.insert("next_since".to_string(), Value::Text(s));
    }
    Ok(Value::Map(out))
}
