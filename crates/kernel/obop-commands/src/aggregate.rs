//! Server-side aggregation for `<model>.search` (D4): the `aggregate` input.
//!
//! ```json
//! { "filter": [...],
//!   "aggregate": {
//!     "group_by": ["status", {"field": "created", "bucket": "month", "zone": "Europe/Berlin"}],
//!     "measures": [{"op": "count"}, {"op": "sum", "field": "amount_minor"}] } }
//! ```
//!
//! The answer is `{rows: [], total, groups: [{key, count, measures}]}`: `total` is the number of
//! records the filter matches, `key` maps each `group_by` field to its value (`null` for empty;
//! a date or datetime bucket is `YYYY-MM-DD` for `day` and `week` (the Monday), `YYYY-Www` for
//! `iso_week`, `YYYY-MM` for `month` and `YYYY` for `year`), `count` is the number of records in
//! the group and `measures` maps `"sum:field"`, `"min:field"`, `"max:field"` and `"avg:field"`
//! to an integer, or for a `decimal` field to a decimal string (`sum` of nothing is 0, `min`,
//! `max` and `avg` of nothing are `null`). `count` as a measure only documents intent; every
//! group carries it. Groups are ordered by their keys in the field's own order (select option
//! order, numbers, decimals, dates and period labels as such, text by the `lang` collation,
//! empty last).
//!
//! Decimals (D72) are summed, minimised and maximised exactly, in whole units of the field's
//! scale (128 bit; an overflow is an error). `avg` is the exact sum divided by the number of
//! values, rounded once to the measure's `scale` (default: the field's) with its `round`
//! (`half_even` by default, or `half_up` or `down`); only decimal fields have an `avg`.
//!
//! `count` takes an optional `field` (both rules): `{"op": "count", "field": "f"}` counts the
//! records whose `f` is not empty and appears as `count:f`. `quarter` is a bucket (`YYYY-Qn`).
//!
//! Under the database's text rules (D76 Decision 5, D105) the same input has PostgreSQL's
//! answers: see the module `pg` (the evaluator's PostgreSQL mode) and `pgsql` (the same
//! aggregate as one `GROUP BY` statement). `sum` of nothing is `null`, never overflows and is a
//! JSON number with all its digits for whole numbers; `avg` also takes number and money fields
//! and is PostgreSQL's quotient; `min` and `max` also take dates, instants, text and selects; a
//! decimal key groups equal values and is written at the largest scale of its group. Under
//! obop's own rules those measures are refused with the error they always had.
//!
//! A datetime is grouped by the wall clock of a `zone` (an IANA name; the platform zone when the
//! entry names none), with weeks starting on Monday.
//!
//! Rules: at most 2 `group_by` entries and 8 measures; `sum`, `min` and `max` apply to number,
//! money and decimal fields; `bucket` applies to date and datetime fields only (and one of them
//! must be bucketed to be grouped); no `order`, `limit` or `offset` (groups are the page). Every field named here is
//! checked with the same `usable` test as filters and order, so a field the caller may not read in
//! clear gets the error of a field that does not exist (D10): no group, sum or count can leak it.
//!
//! Cost: one pass over the model's records through `Backend::scan` (a record at a time on every
//! backend, `O(n)` time for `n` records of the model). Memory is `O(groups * measures)`, with at
//! most [`MAX_GROUPS`] groups: more is an error that asks for a narrower filter or a coarser
//! grouping, never a silent truncation. The filter is evaluated in the same pass.

mod pg;
mod pgsql;

use crate::Value;
use crate::collate::{DbRules, DbText, TextOrder};
use crate::query::{Key, Query, stored_instant};
use obop_registry::{FieldKind, ModelDef};
use obop_storage::{Backend, Fields};
use obop_values::datetime::{bucket_label, parse_date};
use obop_values::{Bucket, Decimal, Round, Zone, Zones};
use pg::pg_value;
use serde_json::Value as J;
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// Most groups one aggregation may produce.
pub const MAX_GROUPS: usize = 10_000;
const MAX_GROUP_BY: usize = 2;
const MAX_MEASURES: usize = 8;

#[derive(Debug, Clone)]
struct GroupBy {
    field: String,
    kind: FieldKind,
    /// A date or an instant of a typed model (`query::is_wide`): its bucket is `Key::Wide`.
    wide: bool,
    bucket: Option<Bucket>,
    /// The wall clock a datetime is cut on.
    zone: Option<Zone>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Agg {
    Count,
    /// `count` of a field: the records whose value is not empty (D105; both rules).
    CountOf,
    Sum,
    Min,
    Max,
    Avg,
}

#[derive(Debug, Clone)]
struct Measure {
    f: Agg,
    field: String,
    /// `sum:amount`, `min:amount`, `max:amount`, `avg:amount`, `count:amount`, or `count`.
    name: String,
    /// The kind of the measured field; none for the plain `count`.
    kind: Option<FieldKind>,
    /// The measured field is a date or an instant of a typed model (`query::is_wide`).
    wide: bool,
    /// The scale of a decimal field; none for whole numbers.
    dec_scale: Option<u8>,
    /// Scale and rounding of an `avg` under obop's rules: the scale defaults to the field's, the
    /// rounding to `half_even`.
    out_scale: u8,
    round: Round,
    /// The `scale` and `round` the call gave. Under the database's rules (D105) an `avg` with
    /// neither is PostgreSQL's own quotient, and the rounding of a `scale` defaults to `half_up`.
    scale_given: Option<u8>,
    round_given: Option<Round>,
    /// Set when this measure exists only under the database's rules: the error obop's own rules
    /// (the default) answer with, which is the one the measure always had.
    legacy_error: Option<String>,
}

impl Measure {
    /// The places an `avg` is rounded to under the database's rules: the `scale` the call gave;
    /// a `round` with no `scale` rounds to 0 places, as PostgreSQL's `round(x)` does (Q181, the
    /// owner's ruling of 2026-12-02); neither is PostgreSQL's own quotient.
    fn pg_scale(&self) -> Option<u8> {
        self.scale_given.or(self.round_given.map(|_| 0))
    }
}

type Visit<'a> = dyn FnMut(&str, &Fields) -> obop_storage::Result<bool> + 'a;

#[derive(Debug)]
pub struct Aggregate {
    group_by: Vec<GroupBy>,
    measures: Vec<Measure>,
}

/// A group key: one part per `group_by` entry, `None` for empty.
type GKey = Vec<Option<Key>>;

#[derive(Default)]
struct Acc {
    count: i64,
    /// Per measure: running sum, min or max (`None` until a value is seen). A decimal is held
    /// as whole units of its field's scale.
    vals: Vec<Option<i128>>,
    /// Per measure: how many values were seen (for `avg`).
    seen: Vec<u64>,
}

impl Aggregate {
    pub(crate) fn parse(
        def: &ModelDef,
        v: &Value,
        field: &dyn Fn(&str) -> Result<FieldKind, String>,
        wide_of: &dyn Fn(&str, &FieldKind) -> bool,
        zones: &Zones,
    ) -> Result<Self, String> {
        let Value::Map(m) = v else {
            return Err("aggregate must be an object {group_by, measures}".into());
        };
        for k in m.keys() {
            if k != "group_by" && k != "measures" {
                return Err(format!(
                    "unknown aggregate key {k:?} (use group_by and measures)"
                ));
            }
        }
        let mut group_by = Vec::new();
        match m.get("group_by") {
            None | Some(Value::Null) => {}
            Some(Value::List(items)) => {
                if items.len() > MAX_GROUP_BY {
                    return Err(format!("group_by takes at most {MAX_GROUP_BY} fields"));
                }
                for item in items {
                    let (name, bucket, zone_name) = match item {
                        Value::Text(n) => (n.clone(), None, None),
                        Value::Map(o) => {
                            for k in o.keys() {
                                if k != "field" && k != "bucket" && k != "zone" {
                                    return Err(format!(
                                        "unknown group_by key {k:?} (use field, bucket and zone)"
                                    ));
                                }
                            }
                            let Some(Value::Text(n)) = o.get("field") else {
                                return Err("each group_by entry needs a field".into());
                            };
                            let b = match o.get("bucket") {
                                None | Some(Value::Null) => None,
                                Some(Value::Text(b)) => {
                                    Some(Bucket::parse(b).ok_or_else(|| {
                                        format!("bucket must be {}", Bucket::NAMES)
                                    })?)
                                }
                                Some(_) => {
                                    return Err(format!("bucket must be {}", Bucket::NAMES));
                                }
                            };
                            let z = match o.get("zone") {
                                None | Some(Value::Null) => None,
                                Some(Value::Text(z)) => Some(z.clone()),
                                Some(_) => {
                                    return Err("zone must be an IANA time zone name".into());
                                }
                            };
                            (n.clone(), b, z)
                        }
                        _ => {
                            return Err(
                                "group_by entries are field names or {field, bucket}".into()
                            );
                        }
                    };
                    let kind = field(&name)?;
                    if name == "id" || name.ends_with(".id") {
                        return Err(format!("cannot group {} by id", def.name));
                    }
                    match (&kind, bucket) {
                        (FieldKind::Date | FieldKind::Datetime, None) => {
                            return Err(format!(
                                "group_by on {}.{name}: a {} needs a bucket ({})",
                                def.name,
                                kind.name(),
                                Bucket::NAMES
                            ));
                        }
                        (FieldKind::Date | FieldKind::Datetime, Some(_)) => {}
                        (_, Some(_)) => {
                            return Err(format!(
                                "group_by on {}.{name}: bucket only applies to date and datetime fields",
                                def.name
                            ));
                        }
                        (FieldKind::LongText, None) => {
                            return Err(format!(
                                "group_by on {}.{name}: long text cannot be grouped",
                                def.name
                            ));
                        }
                        (FieldKind::Json | FieldKind::TextList, None) => {
                            return Err(format!(
                                "group_by on {}.{name}: a {} field has no sort key and cannot be grouped",
                                def.name,
                                kind.name()
                            ));
                        }
                        _ => {}
                    }
                    if group_by.iter().any(|g: &GroupBy| g.field == name) {
                        return Err(format!("group_by names {name} twice"));
                    }
                    let zone = match (&kind, zone_name) {
                        (FieldKind::Datetime, z) => Some(
                            zones
                                .zone(z.as_deref())
                                .map_err(|e| format!("group_by on {}.{name}: {e}", def.name))?,
                        ),
                        (_, Some(_)) => {
                            return Err(format!(
                                "group_by on {}.{name}: a date has no time zone; zone only applies to datetime fields",
                                def.name
                            ));
                        }
                        (_, None) => None,
                    };
                    group_by.push(GroupBy {
                        wide: wide_of(&name, &kind),
                        field: name,
                        kind,
                        bucket,
                        zone,
                    });
                }
            }
            Some(_) => return Err("group_by must be an array".into()),
        }
        let mut measures = Vec::new();
        match m.get("measures") {
            None | Some(Value::Null) => {}
            Some(Value::List(items)) => {
                if items.len() > MAX_MEASURES {
                    return Err(format!("at most {MAX_MEASURES} measures"));
                }
                for item in items {
                    let Value::Map(o) = item else {
                        return Err("measures must be an array of {op, field}".into());
                    };
                    for k in o.keys() {
                        if !["op", "field", "scale", "round"].contains(&k.as_str()) {
                            return Err(format!(
                                "unknown measure key {k:?} (use op and field, and for avg scale and round)"
                            ));
                        }
                    }
                    let Some(Value::Text(op)) = o.get("op") else {
                        return Err("each measure needs an op (count, sum, min, max, avg)".into());
                    };
                    let f = match op.as_str() {
                        "count" => Agg::Count,
                        "sum" => Agg::Sum,
                        "min" => Agg::Min,
                        "max" => Agg::Max,
                        "avg" => Agg::Avg,
                        other => {
                            return Err(format!(
                                "unknown measure op {other:?} (use count, sum, min, max, avg)"
                            ));
                        }
                    };
                    let given = |k: &str| o.get(k).filter(|v| **v != Value::Null);
                    if f != Agg::Avg && (given("scale").is_some() || given("round").is_some()) {
                        return Err(format!("{op} takes no scale or round; only avg does"));
                    }
                    let field_given = o.get("field").filter(|v| **v != Value::Null);
                    if f == Agg::Count && field_given.is_none() {
                        measures.push(Measure {
                            f,
                            field: String::new(),
                            name: "count".into(),
                            kind: None,
                            wide: false,
                            dec_scale: None,
                            out_scale: 0,
                            round: Round::HalfEven,
                            scale_given: None,
                            round_given: None,
                            legacy_error: None,
                        });
                        continue;
                    }
                    let Some(Value::Text(name)) = field_given else {
                        return Err(format!("{op} needs a field"));
                    };
                    let f = if f == Agg::Count { Agg::CountOf } else { f };
                    let kind = field(name)?;
                    let decimal = kind.decimal_shape();
                    let numeric =
                        matches!(kind, FieldKind::Number | FieldKind::Money) || decimal.is_some();
                    // What each measure may be applied to (D105 Decision 2): `count` of a field
                    // on anything with a value; `sum` on numbers; `avg` on numbers, which obop's
                    // own rules never allowed on whole numbers; `min` and `max` also on dates,
                    // instants, text and selects, which they never allowed either.
                    let allowed = match f {
                        Agg::CountOf => !matches!(
                            kind,
                            FieldKind::Image(_)
                                | FieldKind::File(_)
                                | FieldKind::Json
                                | FieldKind::TextList
                        ),
                        Agg::Sum | Agg::Avg => numeric,
                        _ => {
                            numeric
                                || matches!(
                                    kind,
                                    FieldKind::Date
                                        | FieldKind::Datetime
                                        | FieldKind::Text
                                        | FieldKind::LongText
                                        | FieldKind::Select(_)
                                )
                        }
                    };
                    // The refusal obop's own rules always had, word for word: with the switch
                    // off the answers, the refusals included, are the ones before D105. It is
                    // also the refusal of a measure that neither set of rules allows.
                    let refusal = match f {
                        Agg::Avg if decimal.is_none() => Some(format!(
                            "avg on {}.{name}: only decimal fields have an average (an average of whole numbers needs a scale; use a decimal field)",
                            def.name
                        )),
                        Agg::Sum | Agg::Min | Agg::Max if !numeric => Some(format!(
                            "{op} on {}.{name}: only number, money and decimal fields can be summed, minimised or maximised",
                            def.name
                        )),
                        _ => None,
                    };
                    if !allowed {
                        // A `count` of a field is the one measure with no refusal from before.
                        return Err(refusal.unwrap_or_else(|| {
                            format!(
                                "count on {}.{name}: {} has no value to count",
                                def.name,
                                match kind {
                                    FieldKind::Json | FieldKind::TextList => {
                                        "a json or text_list field (no sort key, D104)"
                                    }
                                    _ => "an image or a file",
                                }
                            )
                        }));
                    }
                    // Allowed under the database's rules only.
                    let legacy_error = refusal;
                    let field_scale = decimal.map(|(_, s, _)| s);
                    let scale_given = match given("scale") {
                        None => None,
                        Some(Value::Int(s))
                            if (0..=i64::from(obop_values::MAX_SCALE)).contains(s) =>
                        {
                            Some(*s as u8)
                        }
                        Some(_) => {
                            return Err(format!(
                                "scale must be a whole number from 0 to {}",
                                obop_values::MAX_SCALE
                            ));
                        }
                    };
                    let round_given = match given("round") {
                        None => None,
                        Some(Value::Text(r)) => Some(Round::parse(r).ok_or_else(|| {
                            "round must be half_even, half_up or down".to_string()
                        })?),
                        Some(_) => return Err("round must be half_even, half_up or down".into()),
                    };
                    let key = format!("{op}:{name}");
                    if measures.iter().any(|x| x.name == key) {
                        return Err(format!(
                            "the measure {key} is asked for twice; the answer has one {key}"
                        ));
                    }
                    measures.push(Measure {
                        f,
                        field: name.clone(),
                        name: key,
                        wide: wide_of(name, &kind),
                        kind: Some(kind),
                        dec_scale: field_scale,
                        out_scale: scale_given.or(field_scale).unwrap_or(0),
                        round: round_given.unwrap_or(Round::HalfEven),
                        scale_given,
                        round_given,
                        legacy_error,
                    });
                }
            }
            Some(_) => return Err("measures must be an array".into()),
        }
        if group_by.is_empty() && measures.is_empty() {
            return Err("aggregate needs group_by or measures".into());
        }
        Ok(Aggregate { group_by, measures })
    }

    /// Fields the aggregate groups on or measures.
    pub(crate) fn fields(&self) -> Vec<String> {
        self.group_by
            .iter()
            .map(|g| g.field.clone())
            .chain(
                self.measures
                    .iter()
                    .filter(|m| m.f != Agg::Count)
                    .map(|m| m.field.clone()),
            )
            .collect()
    }

    /// Evaluate over the records of `model`, streaming. Returns the groups (ordered) and the
    /// number of matching records.
    pub(crate) fn run(
        &self,
        q: &Query,
        backend: &dyn Backend,
        model: &str,
        visible: &dyn Fn(&Fields) -> bool,
    ) -> Result<(Vec<Value>, usize), String> {
        self.run_with(q, &mut |v| backend.scan(model, v), visible, None)
    }

    /// `run` over any source of records: the streaming scan of a backend, or rows already loaded
    /// (when computed fields had to be evaluated first). With `db`, text follows the database's
    /// text rules (D76 Decision 5) and the answers are PostgreSQL's (D105, the module `pg`): the
    /// conditions the database checked are not evaluated again, a text range or `contains` it did
    /// not check takes its answers (the visible records are then read into memory first, to ask
    /// about them in one read), and text groups are ordered as its collation orders them.
    pub(crate) fn run_with(
        &self,
        q: &Query,
        scan: &mut dyn FnMut(&mut Visit<'_>) -> obop_storage::Result<()>,
        visible: &dyn Fn(&Fields) -> bool,
        db: Option<&DbRules<'_>>,
    ) -> Result<(Vec<Value>, usize), String> {
        if let Some(rules) = db
            && q.needs_text_answers(rules)
        {
            let mut rows: Vec<(String, Fields)> = Vec::new();
            scan(&mut |id, f| {
                if visible(f) {
                    rows.push((id.to_string(), f.clone()));
                }
                Ok(true)
            })?;
            let text = q.db_text(&rows, rules, false)?;
            return self.run_in(
                q,
                &mut |v| {
                    for (id, f) in &rows {
                        if !v(id, f)? {
                            break;
                        }
                    }
                    Ok(())
                },
                &|_| true,
                Some(rules),
                Some(&text),
            );
        }
        self.run_in(q, scan, visible, db, None)
    }

    fn run_in(
        &self,
        q: &Query,
        scan: &mut dyn FnMut(&mut Visit<'_>) -> obop_storage::Result<()>,
        visible: &dyn Fn(&Fields) -> bool,
        db: Option<&DbRules<'_>>,
        text: Option<&DbText>,
    ) -> Result<(Vec<Value>, usize), String> {
        if let Some(rules) = db {
            // The database's rules are the PostgreSQL mode of the evaluator (D105).
            return self.run_pg(q, scan, visible, rules, text);
        }
        // Obop's own rules: a measure that exists only under the database's rules is refused
        // with the error it always had.
        if let Some(e) = self.measures.iter().find_map(|m| m.legacy_error.clone()) {
            return Err(e);
        }
        let mut groups: BTreeMap<GKey, Acc> = BTreeMap::new();
        let mut total = 0usize;
        let measured: Vec<&Measure> = self.measures.iter().filter(|m| m.f != Agg::Count).collect();
        let skip = |_: usize| false;
        scan(&mut |id, f| {
            // Row-level access (D58): a record the caller may not see is not counted, summed or
            // grouped, so an aggregate never reveals what a list would hide.
            if !visible(f) || !q.matches_with(id, f, text, &skip) {
                return Ok(true);
            }
            self.wide_range(f)?;
            total += 1;
            let key: GKey = self
                .group_by
                .iter()
                .map(|g| group_key(g, f, false))
                .collect();
            if !groups.contains_key(&key) && groups.len() >= MAX_GROUPS {
                return Err(format!(
                    "aggregate would produce more than {MAX_GROUPS} groups; narrow the filter or group by a coarser field"
                ));
            }
            let acc = groups.entry(key).or_insert_with(|| Acc {
                count: 0,
                vals: vec![None; measured.len()],
                seen: vec![0; measured.len()],
            });
            acc.count += 1;
            for (i, m) in measured.iter().enumerate() {
                if m.f == Agg::CountOf {
                    if m.kind
                        .as_ref()
                        .is_some_and(|k| pg_value(k, m.wide, f.get(&m.field)).is_some())
                    {
                        acc.seen[i] += 1;
                    }
                    continue;
                }
                let Some(n) = measured_units(m, f.get(&m.field))? else {
                    continue;
                };
                let slot = &mut acc.vals[i];
                acc.seen[i] += 1;
                *slot = Some(match (m.f, *slot) {
                    (_, None) => n,
                    (Agg::Sum | Agg::Avg, Some(s)) => s
                        .checked_add(n)
                        .ok_or_else(|| format!("{} overflows", m.name))?,
                    (Agg::Min, Some(s)) => s.min(n),
                    (_, Some(s)) => s.max(n),
                });
            }
            Ok(true)
        })?;
        let mut entries: Vec<(GKey, Acc)> = groups.into_iter().collect();
        let order = TextOrder::new(q.lang());
        let ruled = |k: &FieldKind| matches!(k, FieldKind::Text);
        entries
            .sort_by(|(a, _), (b, _)| self.cmp_keys(&|_, x, y| order.compare(x, y), &ruled, a, b));
        let mut out = Vec::with_capacity(entries.len());
        for (key, acc) in entries {
            let mut k = BTreeMap::new();
            for (g, part) in self.group_by.iter().zip(&key) {
                k.insert(g.field.clone(), render(g, part));
            }
            let mut ms = BTreeMap::new();
            for (i, m) in measured.iter().enumerate() {
                let overflow = || format!("{} overflows", m.name);
                if m.f == Agg::CountOf {
                    ms.insert(m.name.clone(), Value::Int(acc.seen[i] as i64));
                    continue;
                }
                let v = match (m.f, acc.vals[i], m.dec_scale) {
                    (Agg::Sum, None, None) => Value::Int(0),
                    (Agg::Sum, None, Some(s)) => Value::Text(Decimal::zero(s).to_string()),
                    (_, None, _) => Value::Null,
                    (Agg::Avg, Some(n), Some(s)) => Value::Text(
                        Decimal::average(n, s, acc.seen[i], m.out_scale, m.round)
                            .map_err(|e| format!("{}: {e}", m.name))?
                            .to_string(),
                    ),
                    (_, Some(n), Some(s)) => {
                        Value::Text(Decimal::new(n, s).ok_or_else(overflow)?.to_string())
                    }
                    (_, Some(n), None) => Value::Int(i64::try_from(n).map_err(|_| overflow())?),
                };
                ms.insert(m.name.clone(), v);
            }
            out.push(Value::map([
                ("key", Value::Map(k)),
                ("count", Value::Int(acc.count)),
                ("measures", Value::Map(ms)),
            ]));
        }
        Ok((out, total))
    }

    fn cmp_keys(
        &self,
        text: &dyn Fn(&str, &str, &str) -> Ordering,
        ruled: &dyn Fn(&FieldKind) -> bool,
        a: &GKey,
        b: &GKey,
    ) -> Ordering {
        for (g, (x, y)) in self.group_by.iter().zip(a.iter().zip(b)) {
            let o = match (x, y) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(Key::Str(x)), Some(Key::Str(y))) if ruled(&g.kind) => text(&g.field, x, y),
                (Some(x), Some(y)) => x.cmp(y),
            };
            if o != Ordering::Equal {
                return o;
            }
        }
        Ordering::Equal
    }
}

/// A value to be summed, compared or averaged, as whole units: an integer, or a decimal in
/// units of its field's scale. Empty and malformed values (data that bypassed validation) are
/// skipped; a decimal with more digits than the field keeps is an error and not a quietly
/// shortened number: it means the field's scale was cut in an update without rewriting the
/// stored values (a `reformat_field` migration step does that).
fn measured_units(m: &Measure, v: Option<&J>) -> Result<Option<i128>, String> {
    Ok(match (m.dec_scale, v) {
        (None, Some(J::Number(n))) => n.as_i64().map(i128::from),
        (Some(scale), Some(J::String(s))) => match Decimal::parse(s) {
            Ok(d) if d.scale() > scale => {
                return Err(format!(
                    "{}: a stored value ({s}) has more than the {scale} fractional digits the field keeps; the field was narrowed without rewriting its values",
                    m.name
                ));
            }
            Ok(d) => d.rescale(scale, Round::Down).ok().map(Decimal::units),
            Err(_) => None,
        },
        _ => None,
    })
}

/// The key of a record. `pg`: the PostgreSQL mode, whose date of an instant in a zone is not held
/// inside years 1 to 9999 (`Zone::bucket_pg`).
fn group_key(g: &GroupBy, f: &Fields, pg: bool) -> Option<Key> {
    let v = f.get(&g.field)?;
    match (&g.kind, v) {
        // A typed model (D104, OR-47 (e)): the index of the period on the calendar, which orders
        // as time does, keeps `infinity` and `-infinity`, and is written as a label by `render`.
        (FieldKind::Date, J::String(s)) if g.wide => {
            let day = obop_values::wide::date_key(s)?;
            Some(Key::Wide(obop_values::wide::bucket_of_days(day, g.bucket?)))
        }
        (FieldKind::Datetime, J::String(s)) if g.wide => {
            let at = obop_values::wide::instant_key(s)?;
            g.zone
                .as_ref()?
                .bucket_wide(at, g.bucket?)
                .ok()
                .map(Key::Wide)
        }
        (FieldKind::Date, J::String(s)) => bucket_of(s, g.bucket?).map(Key::Str),
        (FieldKind::Datetime, J::String(s)) => {
            // A stored instant in any form but the canonical one is empty, as in a filter.
            let at = stored_instant(s)?;
            let zone = g.zone.as_ref()?;
            let label = if pg {
                zone.bucket_pg(at, g.bucket?)
            } else {
                zone.bucket(at, g.bucket?)
            };
            Some(Key::Str(label))
        }
        (FieldKind::Decimal { .. } | FieldKind::Numeric, J::String(s)) => {
            Decimal::parse(s).ok().map(Key::Dec)
        }
        (FieldKind::Number | FieldKind::Money, J::Number(n)) => n.as_i64().map(Key::Int),
        (FieldKind::Bool, J::Bool(b)) => Some(Key::Int(i64::from(*b))),
        (FieldKind::Select(o), J::String(s)) => {
            o.iter().position(|x| x == s).map(|i| Key::Int(i as i64))
        }
        (FieldKind::Text | FieldKind::Ref(_), J::String(s)) => Some(Key::Str(s.clone())),
        _ => None,
    }
}

fn render(g: &GroupBy, k: &Option<Key>) -> Value {
    match (k, &g.kind) {
        (None, _) => Value::Null,
        (Some(Key::Int(i)), FieldKind::Select(o)) => {
            o.get(*i as usize).map_or(Value::Null, |s| Value::text(s))
        }
        (Some(Key::Int(i)), FieldKind::Bool) => Value::Bool(*i != 0),
        (Some(Key::Int(i)), _) => Value::Int(*i),
        (Some(Key::Dec(d)), FieldKind::Decimal { scale, .. }) => Value::Text(
            d.rescale(*scale, Round::Down)
                .map_or_else(|_| d.to_string(), |d| d.to_string()),
        ),
        (Some(Key::Dec(d)), _) => Value::Text(d.to_string()),
        (Some(Key::Str(s)), _) => Value::text(s),
        (Some(Key::Wide(k)), _) => match g.bucket {
            Some(b) => Value::Text(obop_values::wide::bucket_label(*k, b)),
            None => Value::Null,
        },
    }
}

impl Aggregate {
    /// The error PostgreSQL gives for an instant it cannot cut in a zone, where the call must
    /// fail as its statement would: the time of a typed model's instant in the zone of a bucket
    /// lies outside the years PostgreSQL holds (within a day of either end of its range).
    fn wide_range(&self, f: &Fields) -> Result<(), String> {
        for g in &self.group_by {
            if let (true, FieldKind::Datetime, Some(zone), Some(b), Some(J::String(s))) =
                (g.wide, &g.kind, &g.zone, g.bucket, f.get(&g.field))
                && let Some(at) = obop_values::wide::instant_key(s)
            {
                zone.bucket_wide(at, b)?;
            }
        }
        Ok(())
    }
}

/// The bucket of a stored `YYYY-MM-DD`; `None` for a malformed value (it counts as empty).
pub(crate) fn bucket_of(s: &str, b: Bucket) -> Option<String> {
    let (y, m, d) = parse_date(s)?;
    Some(bucket_label(y, m, d, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn week_buckets_start_on_monday() {
        // 2026-10-17 is a Saturday; its Monday is 2026-10-12.
        assert_eq!(bucket_of("2026-10-17", Bucket::Week).unwrap(), "2026-10-12");
        assert_eq!(bucket_of("2026-10-12", Bucket::Week).unwrap(), "2026-10-12");
        assert_eq!(bucket_of("2026-10-18", Bucket::Week).unwrap(), "2026-10-12");
        assert_eq!(bucket_of("2026-01-01", Bucket::Week).unwrap(), "2025-12-29");
        assert_eq!(bucket_of("2024-02-29", Bucket::Month).unwrap(), "2024-02");
        assert_eq!(bucket_of("2024-03-01", Bucket::Week).unwrap(), "2024-02-26");
        assert!(bucket_of("2024-02-30", Bucket::Day).is_none());
    }

    /// A stored datetime groups into a bucket only in its canonical form; every other spelling
    /// is empty, as it is in a filter and in the SQL `Instant` slot (D72).
    #[test]
    fn a_stored_datetime_is_grouped_only_in_its_canonical_form() {
        use obop_types::DataClass;
        let def = ModelDef {
            name: "t_visit",
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            fields: vec![
                obop_registry::FieldDef::new("at", "d", DataClass::None, false, "t.user")
                    .kind(FieldKind::Datetime),
            ],
            commands: vec![],
            access: None,
            ext: Default::default(),
        };
        let map = |pairs: Vec<(&str, Value)>| {
            Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
        };
        let input = map(vec![(
            "aggregate",
            map(vec![
                (
                    "group_by",
                    Value::List(vec![map(vec![
                        ("field", Value::text("at")),
                        ("bucket", Value::text("day")),
                    ])]),
                ),
                (
                    "measures",
                    Value::List(vec![map(vec![("op", Value::text("count"))])]),
                ),
            ]),
        )]);
        let q = Query::parse(&def, &input, &|_| true).unwrap();
        let row = |id: &str, at: Option<&str>| {
            let mut f = Fields::new();
            if let Some(at) = at {
                f.insert("at".into(), J::from(at));
            }
            (id.to_string(), f)
        };
        let rows = vec![
            row("a", Some("2026-03-29T01:30:00.000000Z")),
            row("b", Some("2026-03-29T23:59:59.999999Z")),
            // The same instant as `a`, written with an offset; and one without microseconds.
            row("c", Some("2026-03-29T03:30:00.000000+02:00")),
            row("d", Some("2026-03-29T01:30:00Z")),
            row("e", None),
        ];
        let (groups, total) = q
            .run_aggregate_rows(&rows, &|_| true, None)
            .unwrap()
            .unwrap();
        assert_eq!(total, 5);
        let summary: Vec<(Value, Value)> = groups
            .into_iter()
            .map(|g| {
                let Value::Map(mut m) = g else {
                    panic!("{g:?}")
                };
                let Some(Value::Map(mut key)) = m.remove("key") else {
                    panic!("no key")
                };
                (key.remove("at").unwrap(), m.remove("count").unwrap())
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                (Value::text("2026-03-29"), Value::Int(2)),
                (Value::Null, Value::Int(3)),
            ]
        );
    }
}
