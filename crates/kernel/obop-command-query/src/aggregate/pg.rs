//! The PostgreSQL mode of the aggregate evaluator (D105 Decision 1).
//!
//! Under the database's rules (D76 Decision 5) an aggregate answers what PostgreSQL's own
//! `GROUP BY` answers. A pushed aggregate is one statement; every other strategy (a computed
//! field among the keys or measures, a condition the database cannot check exactly, a store
//! without pushdown) computes the same answers here, in memory, over the records it was given. So
//! this is the oracle that the statement is tested against, byte for byte of the JSON, and the
//! path that serves a call when the statement does not.
//!
//! What differs from obop's own rules (`run_in` of the parent module), as D105 Decisions 2 to 4
//! say, and as PostgreSQL does it:
//!
//! * `sum` never overflows and is `null` over no value; its scale is the largest of its values;
//! * `avg` takes whole numbers and is PostgreSQL's quotient at the scale of its division, or
//!   `round(avg, scale)`, or `trunc(avg, scale)`; the default rounding with a scale is `half_up`,
//!   and a `round` with no scale rounds to 0 places;
//! * `min` and `max` also take dates, instants, text and selects (text under the collation), and
//!   a decimal keeps its own scale;
//! * a decimal key groups the values that are equal and is written at the largest scale of its
//!   group;
//! * a whole-number sum is a JSON number with all its digits, a decimal one is a string.

use super::{Agg, Aggregate, GKey, GroupBy, MAX_GROUPS, Measure, Visit, group_key};
use crate::Value;
use crate::collate::{DbRules, DbText};
use crate::pgnum::PgNum;
use crate::query::{Key, Query, stored_instant};
use obop_registry::FieldKind;
use obop_storage::{Fields, TextAsk};
use obop_values::datetime::parse_date;
use obop_values::{Decimal, Round};
use serde_json::Value as J;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

/// A stored value as a measure reads it. A value that is not valid for the field's kind is
/// empty, as everywhere else (`keyexpr` is `NULL` exactly there).
pub(super) enum PgVal {
    Int(i64),
    Dec(Decimal),
    Str(String),
    /// The order key of a date or an instant of a typed model (`obop_values::wide`).
    Wide(i128),
    /// The 0-based position of a select's option.
    Pos(usize),
    Bool,
}

pub(super) fn pg_value(kind: &FieldKind, wide: bool, v: Option<&J>) -> Option<PgVal> {
    Some(match (kind, v?) {
        (FieldKind::Date, J::String(s)) if wide => PgVal::Wide(obop_values::wide::date_key(s)?),
        (FieldKind::Datetime, J::String(s)) if wide => {
            PgVal::Wide(obop_values::wide::instant_key(s)?)
        }
        (FieldKind::Number | FieldKind::Money, J::Number(n)) => PgVal::Int(n.as_i64()?),
        (FieldKind::Decimal { .. } | FieldKind::Numeric, J::String(s)) => {
            PgVal::Dec(Decimal::parse(s).ok()?)
        }
        (FieldKind::Date, J::String(s)) => {
            parse_date(s)?;
            PgVal::Str(s.clone())
        }
        (FieldKind::Datetime, J::String(s)) => {
            stored_instant(s)?;
            PgVal::Str(s.clone())
        }
        (FieldKind::Text | FieldKind::LongText | FieldKind::Ref(_), J::String(s)) => {
            PgVal::Str(s.clone())
        }
        (FieldKind::Select(o), J::String(s)) => PgVal::Pos(o.iter().position(|x| x == s)?),
        (FieldKind::Bool, J::Bool(_)) => PgVal::Bool,
        _ => return None,
    })
}

fn num(d: Decimal) -> PgNum {
    PgNum::from_units(d.units(), u32::from(d.scale()))
}

/// What one measure of one group has seen.
enum Seen {
    Count(i64),
    Sum {
        sum: Option<PgNum>,
        n: u64,
    },
    Int(Option<i64>),
    Dec(Option<PgNum>),
    Str(Option<String>),
    /// The smallest or largest date or instant of a typed model, by its key.
    Wide(Option<i128>),
    Pos(Option<usize>),
    /// Text is compared by the database, so every distinct value is kept until it can be ranked.
    Texts(BTreeSet<String>),
}

impl Seen {
    fn new(m: &Measure) -> Seen {
        match (m.f, &m.kind) {
            (Agg::CountOf, _) => Seen::Count(0),
            (Agg::Sum | Agg::Avg, _) => Seen::Sum { sum: None, n: 0 },
            (_, Some(FieldKind::Number | FieldKind::Money)) => Seen::Int(None),
            (_, Some(FieldKind::Decimal { .. })) => Seen::Dec(None),
            (_, Some(FieldKind::Date | FieldKind::Datetime)) if m.wide => Seen::Wide(None),
            (_, Some(FieldKind::Date | FieldKind::Datetime)) => Seen::Str(None),
            (_, Some(FieldKind::Select(_))) => Seen::Pos(None),
            _ => Seen::Texts(BTreeSet::new()),
        }
    }

    fn see(&mut self, m: &Measure, v: PgVal) {
        let max = m.f == Agg::Max;
        let better = |o: Ordering| {
            if max {
                o == Ordering::Greater
            } else {
                o == Ordering::Less
            }
        };
        match (self, v) {
            (Seen::Count(n), _) => *n += 1,
            (Seen::Sum { sum, n }, v) => {
                let x = match v {
                    PgVal::Int(i) => PgNum::from_i64(i),
                    PgVal::Dec(d) => num(d),
                    _ => return,
                };
                *sum = Some(match sum.take() {
                    None => x,
                    Some(s) => s.add(&x),
                });
                *n += 1;
            }
            (Seen::Int(best), PgVal::Int(i)) => {
                if best.is_none_or(|b| better(i.cmp(&b))) {
                    *best = Some(i);
                }
            }
            (Seen::Dec(best), PgVal::Dec(d)) => {
                let x = num(d);
                match best {
                    None => *best = Some(x),
                    // PostgreSQL's `numeric_smaller` and `numeric_larger`: the value keeps its own
                    // scale (Q180). Of equal values in another spelling the later row wins, as
                    // in PostgreSQL's transition function; which spelling the database returns
                    // is its own business, so the differential test compares such a tie by value.
                    Some(b) => match x.cmp_value(b) {
                        o if better(o) || o == Ordering::Equal => *b = x,
                        _ => {}
                    },
                }
            }
            (Seen::Str(best), PgVal::Str(s)) => {
                if best
                    .as_ref()
                    .is_none_or(|b| better(s.as_str().cmp(b.as_str())))
                {
                    *best = Some(s);
                }
            }
            (Seen::Wide(best), PgVal::Wide(k)) => {
                if best.is_none_or(|b| better(k.cmp(&b))) {
                    *best = Some(k);
                }
            }
            (Seen::Pos(best), PgVal::Pos(p)) => {
                if best.is_none_or(|b| better(p.cmp(&b))) {
                    *best = Some(p);
                }
            }
            (Seen::Texts(set), PgVal::Str(s)) => {
                set.insert(s);
            }
            _ => {}
        }
    }
}

struct PgAcc {
    count: i64,
    /// Per key: the largest scale among the spellings of a decimal key (the key itself is the
    /// first spelling, equal in value).
    scales: Vec<u8>,
    seen: Vec<Seen>,
}

/// A sum as the JSON of D105 Decision 3: a whole number with all its digits for a field of
/// whole numbers (a number only when it has no fraction), PostgreSQL's text otherwise.
fn sum_value(m: &Measure, s: &PgNum) -> Value {
    if m.dec_scale.is_none() {
        return match s.as_i64() {
            Some(i) => Value::Int(i),
            None => Value::Num(s.to_text()),
        };
    }
    Value::Text(s.to_text())
}

impl Aggregate {
    /// The PostgreSQL mode: group and measure the records `scan` gives, which `visible` and the
    /// query's conditions admit.
    pub(super) fn run_pg(
        &self,
        q: &Query,
        scan: &mut dyn FnMut(&mut Visit<'_>) -> obop_storage::Result<()>,
        visible: &dyn Fn(&Fields) -> bool,
        rules: &DbRules<'_>,
        text: Option<&DbText>,
    ) -> Result<(Vec<Value>, usize), String> {
        // A zone the database lacks is refused by name, as the statement refuses it.
        let zones: Vec<String> = self
            .group_by
            .iter()
            .filter_map(|g| g.zone.as_ref().map(|z| z.name().to_string()))
            .collect();
        if !zones.is_empty()
            && let Some(missing) = rules
                .backend
                .unknown_time_zones(&zones)?
                .and_then(|m| m.into_iter().next())
        {
            return Err(format!(
                "the time zone {missing:?} is not known to the database"
            ));
        }
        let skip = |i: usize| rules.skips(i);
        let measured: Vec<&Measure> = self.measures.iter().filter(|m| m.f != Agg::Count).collect();
        let mut groups: BTreeMap<GKey, PgAcc> = BTreeMap::new();
        let mut total = 0usize;
        scan(&mut |id, f| {
            if !visible(f) || !q.matches_with(id, f, text, &skip) {
                return Ok(true);
            }
            self.wide_range(f)?;
            total += 1;
            let key: GKey = self
                .group_by
                .iter()
                .map(|g| group_key(g, f, true))
                .collect();
            if !groups.contains_key(&key) && groups.len() >= MAX_GROUPS {
                return Err(format!(
                    "aggregate would produce more than {MAX_GROUPS} groups; narrow the filter or group by a coarser field"
                ));
            }
            let acc = groups.entry(key).or_insert_with(|| PgAcc {
                count: 0,
                scales: vec![0; self.group_by.len()],
                seen: measured.iter().map(|m| Seen::new(m)).collect(),
            });
            acc.count += 1;
            for (i, g) in self.group_by.iter().enumerate() {
                if matches!(g.kind, FieldKind::Decimal { .. } | FieldKind::Numeric)
                    && let Some(J::String(s)) = f.get(&g.field)
                    && let Ok(d) = Decimal::parse(s)
                {
                    acc.scales[i] = acc.scales[i].max(d.scale());
                }
            }
            for (i, m) in measured.iter().enumerate() {
                if let Some(kind) = &m.kind
                    && let Some(v) = pg_value(kind, m.wide, f.get(&m.field))
                {
                    acc.seen[i].see(m, v);
                }
            }
            Ok(true)
        })?;
        let mut entries: Vec<(GKey, PgAcc)> = groups.into_iter().collect();
        // Text keys and text extremes are ranked by the database, in one read.
        let ruled = |k: &FieldKind| matches!(k, FieldKind::Text | FieldKind::LongText);
        // One set of strings per collation: the instance's, and each one a typed field declares
        // (D104 Decision 5 (c)).
        let mut strings: BTreeMap<_, BTreeSet<String>> = BTreeMap::new();
        for (key, acc) in &entries {
            for (g, part) in self.group_by.iter().zip(key) {
                if let (true, Some(Key::Str(s))) = (ruled(&g.kind), part) {
                    strings
                        .entry(q.coll_of(&g.field, &rules.coll).clone())
                        .or_default()
                        .insert(s.clone());
                }
            }
            for (m, s) in measured.iter().zip(&acc.seen) {
                if let Seen::Texts(set) = s {
                    strings
                        .entry(q.coll_of(&m.field, &rules.coll).clone())
                        .or_default()
                        .extend(set.iter().cloned());
                }
            }
        }
        let mut ranks = DbText::new(rules.coll.clone(), q.colls().clone());
        for (coll, set) in strings {
            let ask = TextAsk {
                coll: None,
                rank: set.into_iter().collect(),
                contains: Vec::new(),
            };
            let answer = rules.ask_in(&coll, ask.clone())?;
            ranks.add(&coll, ask, &[], answer)?;
        }
        entries.sort_by(|(a, _), (b, _)| {
            self.cmp_keys(&|f, x, y| ranks.compare(f, x, y), &ruled, a, b)
        });
        let mut out = Vec::with_capacity(entries.len());
        for (key, acc) in entries {
            let mut k = BTreeMap::new();
            for (i, (g, part)) in self.group_by.iter().zip(&key).enumerate() {
                k.insert(g.field.clone(), render_key(g, part, acc.scales[i]));
            }
            let mut ms = BTreeMap::new();
            for (m, seen) in measured.iter().zip(&acc.seen) {
                ms.insert(m.name.clone(), render_measure(m, seen, &ranks));
            }
            out.push(Value::map([
                ("key", Value::Map(k)),
                ("count", Value::Int(acc.count)),
                ("measures", Value::Map(ms)),
            ]));
        }
        Ok((out, total))
    }
}

/// A key as the answer shows it. A decimal key is written at the largest scale of the
/// spellings in its group.
fn render_key(g: &GroupBy, k: &Option<Key>, scale: u8) -> Value {
    match (k, &g.kind) {
        (Some(Key::Dec(d)), _) => Value::Text(num(*d).round(u32::from(scale)).to_text()),
        _ => super::render(g, k),
    }
}

fn render_measure(m: &Measure, seen: &Seen, ranks: &DbText) -> Value {
    match seen {
        Seen::Count(n) => Value::Int(*n),
        Seen::Sum { sum: None, .. } => Value::Null,
        Seen::Sum { sum: Some(s), n } => match m.f {
            Agg::Avg => {
                let n = *n;
                let v = match (m.pg_scale(), m.round_given.unwrap_or(Round::HalfUp)) {
                    (None, _) => s.avg(n),
                    (Some(sc), Round::HalfUp) => s.avg(n).round(u32::from(sc)),
                    (Some(sc), Round::Down) => s.avg(n).trunc(u32::from(sc)),
                    (Some(sc), Round::HalfEven) => s.div_half_even(n, u32::from(sc)),
                };
                Value::Text(v.to_text())
            }
            _ => sum_value(m, s),
        },
        Seen::Int(None)
        | Seen::Dec(None)
        | Seen::Str(None)
        | Seen::Wide(None)
        | Seen::Pos(None) => Value::Null,
        Seen::Wide(Some(k)) => Value::Text(match &m.kind {
            Some(FieldKind::Datetime) => obop_values::wide::instant_text(*k),
            _ => obop_values::wide::date_text(*k),
        }),
        Seen::Int(Some(i)) => Value::Int(*i),
        Seen::Dec(Some(d)) => Value::Text(d.to_text()),
        Seen::Str(Some(s)) => Value::Text(s.clone()),
        Seen::Pos(Some(p)) => match &m.kind {
            Some(FieldKind::Select(o)) => o.get(*p).map_or(Value::Null, |s| Value::text(s)),
            _ => Value::Null,
        },
        Seen::Texts(set) => {
            let pick = |a: &&String, b: &&String| ranks.compare(&m.field, a, b);
            let best = if m.f == Agg::Max {
                set.iter().max_by(pick)
            } else {
                set.iter().min_by(pick)
            };
            best.map_or(Value::Null, |s| Value::text(s))
        }
    }
}
