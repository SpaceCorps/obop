//! An aggregate as one statement of the database (D105 Decision 1): the lowering of the parsed
//! keys and measures into an [`AggSpec`], and the reading of the answer back into the groups of
//! `search`. The statement is written by `obop-storage`; this module knows the registry and the
//! JSON forms, storage knows neither.
//!
//! The answer is built here in the same forms as the PostgreSQL mode of the evaluator (`pg`), so
//! the two are compared byte for byte.

use super::{Agg, Aggregate, GroupBy, Measure};
use crate::Value;
use crate::pgnum::PgNum;
use crate::pushdown::lower::{Ctx, Loc};
use obop_registry::FieldKind;
use obop_storage::spec::{
    AggGroup, AggKey, AggMeasure, AggPage, AggSpec, AvgForm, BucketUnit, Cell, Col, CollName,
    Ident, QuerySpec, Slot, WIDE_INF,
};
use obop_values::{Bucket, Round};
use std::collections::BTreeMap;

fn unit(b: Bucket) -> BucketUnit {
    match b {
        Bucket::Day => BucketUnit::Day,
        Bucket::Week => BucketUnit::Week,
        Bucket::IsoWeek => BucketUnit::IsoWeek,
        Bucket::Month => BucketUnit::Month,
        Bucket::Quarter => BucketUnit::Quarter,
        Bucket::Year => BucketUnit::Year,
    }
}

/// The column a field of `kind` is read as, in the database: `Slot` by kind, a select by option
/// position, text in the collation of the database's text rules.
fn column(field: &str, kind: &FieldKind, coll: &CollName) -> Option<Col> {
    let f = Ident::new(field).ok()?;
    let slot = |slot| {
        Some(Col::Field {
            slot,
            field: f.clone(),
        })
    };
    match kind {
        FieldKind::Text | FieldKind::LongText => Some(Col::Text {
            field: f,
            coll: coll.clone(),
        }),
        FieldKind::Select(o) => Some(Col::SelPos {
            field: f,
            options: o.iter().map(|s| s.to_string()).collect(),
        }),
        FieldKind::Ref(_) => slot(Slot::Str),
        FieldKind::Number | FieldKind::Money => slot(Slot::Int),
        FieldKind::Bool => slot(Slot::Bool),
        FieldKind::Date => slot(Slot::Date),
        FieldKind::Datetime => slot(Slot::Instant),
        FieldKind::Decimal { .. } | FieldKind::Numeric => slot(Slot::Dec),
        // A kind with no sort key (D104) is neither a key nor a measure: refused when the
        // aggregate is read, so it never gets here.
        FieldKind::Json | FieldKind::TextList | FieldKind::Image(_) | FieldKind::File(_) => None,
    }
}

/// The key of a group, read where `loc` says: on the searched record, on a joined one
/// (D105 Decision 6) or as a child aggregate (Decision 8). `coll` is the collation of the field's
/// text rules.
fn key_of(g: &GroupBy, loc: &Loc, coll: &CollName) -> Option<AggKey> {
    let field = Ident::new(&loc.leaf).ok();
    let key = match (&g.kind, g.bucket) {
        (FieldKind::Date, Some(b)) => AggKey::DateBucket {
            field: field?,
            unit: unit(b),
        },
        (FieldKind::Datetime, Some(b)) => AggKey::InstantBucket {
            field: field?,
            unit: unit(b),
            zone: g.zone.as_ref()?.name().to_string(),
        },
        (kind, None) => AggKey::Col(match &loc.col {
            Some(c) => c.clone(),
            None => column(&loc.leaf, kind, coll)?,
        }),
        _ => return None,
    };
    Some(match loc.join {
        Some(j) => AggKey::At(j, Box::new(key)),
        None => key,
    })
}

fn measure_of(m: &Measure, loc: &Loc, coll: &CollName) -> Option<AggMeasure> {
    let col = match &loc.col {
        Some(c) => c.clone(),
        None => column(&loc.leaf, m.kind.as_ref()?, coll)?,
    };
    let col = match loc.join {
        Some(j) => Col::At(j, Box::new(col)),
        None => col,
    };
    Some(match m.f {
        Agg::CountOf => AggMeasure::CountOf(col),
        Agg::Sum => AggMeasure::Sum(col),
        Agg::Min => AggMeasure::Min(col),
        Agg::Max => AggMeasure::Max(col),
        Agg::Avg => AggMeasure::Avg(
            col,
            match (m.pg_scale(), m.round_given.unwrap_or(Round::HalfUp)) {
                (None, _) => AvgForm::Natural,
                (Some(s), Round::HalfUp) => AvgForm::Round(s),
                (Some(s), Round::Down) => AvgForm::Trunc(s),
                (Some(_), Round::HalfEven) => AvgForm::Parts,
            },
        ),
        Agg::Count => return None,
    })
}

impl Aggregate {
    /// The statement of this aggregate over the records that `query` selects, or `None` when a
    /// part of it cannot be written exactly in the database (a computed field that is not one
    /// child aggregate among the keys or measures, a name that is not an identifier). A path adds
    /// its joins to `query`. `coll` is the collation of the database's text rules for a field:
    /// the instance's, or the one a typed column declares (by the name the call gave the field).
    pub(crate) fn lower(
        &self,
        mut query: QuerySpec,
        coll: &dyn Fn(&str) -> CollName,
        ctx: &Ctx<'_>,
    ) -> Option<AggSpec> {
        let mut keys = Vec::new();
        for g in &self.group_by {
            let loc = ctx.locate(&mut query.joins, &g.field)?;
            keys.push(key_of(g, &loc, &coll(&g.field))?);
        }
        let mut measures = Vec::new();
        for m in self.measures.iter().filter(|m| m.f != Agg::Count) {
            let loc = ctx.locate(&mut query.joins, &m.field)?;
            measures.push(measure_of(m, &loc, &coll(&m.field))?);
        }
        let mut spec = AggSpec::new(query, keys, measures);
        spec.max_groups = super::MAX_GROUPS as u64;
        Some(spec)
    }

    /// The groups and the total of an answer of the database, in the forms of the PostgreSQL mode.
    pub(crate) fn answer(&self, page: &AggPage) -> Result<(Vec<Value>, usize), String> {
        let odd =
            || "the database answered an aggregate in a form that was not asked for".to_string();
        let measured: Vec<&Measure> = self.measures.iter().filter(|m| m.f != Agg::Count).collect();
        let mut out = Vec::with_capacity(page.groups.len());
        for group in &page.groups {
            out.push(self.group(group, &measured).ok_or_else(odd)?);
        }
        Ok((out, usize::try_from(page.total).unwrap_or(usize::MAX)))
    }

    fn group(&self, group: &AggGroup, measured: &[&Measure]) -> Option<Value> {
        let mut key = BTreeMap::new();
        for (g, cell) in self.group_by.iter().zip(&group.keys) {
            key.insert(g.field.clone(), key_value(g, cell)?);
        }
        let mut measures = BTreeMap::new();
        let mut cells = group.measures.iter();
        for m in measured {
            let value = match (m.f, &m.kind) {
                (Agg::Avg, _) if m.round_given == Some(Round::HalfEven) => {
                    let (sum, n) = (cells.next()?, cells.next()?);
                    match (sum, n) {
                        (Cell::Text(s), Cell::Int(n)) if *n > 0 => Value::Text(
                            PgNum::parse(s)?
                                .div_half_even(u64::try_from(*n).ok()?, u32::from(m.pg_scale()?))
                                .to_text(),
                        ),
                        _ => Value::Null,
                    }
                }
                _ => measure_value(m, cells.next()?)?,
            };
            measures.insert(m.name.clone(), value);
        }
        Some(Value::map([
            ("key", Value::Map(key)),
            ("count", Value::Int(group.count)),
            ("measures", Value::Map(measures)),
        ]))
    }
}

fn key_value(g: &GroupBy, cell: &Cell) -> Option<Value> {
    Some(match (cell, &g.kind) {
        (Cell::Null, _) => Value::Null,
        (Cell::Int(p), FieldKind::Select(o)) => o
            .get(usize::try_from(p.checked_sub(1)?).ok()?)
            .map(|s| Value::text(s))?,
        // The bucket of a date or an instant of a typed table is the index of its period on the
        // calendar, `infinity` and `-infinity` as `WIDE_INF`: the label is written here, as the
        // in-memory evaluator writes it (`aggregate::render`).
        (Cell::Int(i), FieldKind::Date | FieldKind::Datetime) if g.wide => {
            let key = match *i {
                WIDE_INF => obop_values::wide::POS_INF,
                i if i == -WIDE_INF => obop_values::wide::NEG_INF,
                i => i128::from(i),
            };
            Value::Text(obop_values::wide::bucket_label(key, g.bucket?))
        }
        (Cell::Int(i), _) => Value::Int(*i),
        (Cell::Bool(b), _) => Value::Bool(*b),
        (Cell::Text(t), _) => Value::text(t),
    })
}

fn measure_value(m: &Measure, cell: &Cell) -> Option<Value> {
    Some(match (m.f, cell) {
        (_, Cell::Null) => Value::Null,
        (Agg::CountOf, Cell::Int(n)) => Value::Int(*n),
        (Agg::Sum, Cell::Text(t)) => {
            if m.dec_scale.is_none() {
                t.parse::<i64>()
                    .map_or_else(|_| Value::Num(t.clone()), Value::Int)
            } else {
                Value::Text(t.clone())
            }
        }
        (Agg::Avg, Cell::Text(t)) => Value::Text(t.clone()),
        (Agg::Min | Agg::Max, Cell::Int(p)) if matches!(m.kind, Some(FieldKind::Select(_))) => {
            let Some(FieldKind::Select(o)) = &m.kind else {
                return None;
            };
            Value::text(o.get(usize::try_from(p.checked_sub(1)?).ok()?)?)
        }
        (Agg::Min | Agg::Max, Cell::Int(i)) => Value::Int(*i),
        (Agg::Min | Agg::Max, Cell::Text(t)) => Value::Text(t.clone()),
        _ => return None,
    })
}
