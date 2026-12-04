//! From a parsed query to the conditions and the order of a `QuerySpec` (D76 Decision 1).
//!
//! Each condition and order key is lowered on its own. One that the database cannot evaluate
//! exactly as `Query::apply` does (a computed field, a `bucket`, `contains` without ICU, an id
//! `contains`, a text order whose language has no collation) is left out: the filter is then a
//! superset and the caller finishes the query in memory over the candidates (`Finish`). Every
//! mapping from a kind to a slot goes through `query::slot_of`, and every value is converted to
//! the canonical form of its slot, so a condition means here what it means in memory.
//!
//! Under the database's text rules (a collation `coll`, D76 Decision 5) text and long text
//! compare, range and order as `Col::Text` in that collation, and `contains` is `Pred::ILike`;
//! the `lang` hint does not change the order, and ICU is not needed. Ids and refs keep byte
//! order under both rules.
//!
//! A name may be a path `r1.r2.f` (D105 Decision 6): [`Ctx::locate`] adds the joins it needs to
//! the spec, each with the row rule of its model for the caller in its `ON`, and the condition or
//! the key is lowered on the last field as `At(join, ...)`. A computed field that is exactly one
//! child aggregate (Decision 8) is a column too: a correlated subquery over the children the
//! caller may see. Any other computed field is left to memory.

use crate::engine::Actor;
use crate::query::{Cond, Key, Op, PathInfo, QueryParts, Sort, slot_of, text_ruled};
use obop_registry::expr::{AggFn, Expr};
use obop_registry::{FieldKind, ModelDef};
use obop_storage::spec::{
    ChildAgg, ChildFn, CmpOp, Col, CollName, CollTag, Ident, Join, OrderCol, OrderKey, Pred,
    QueryCaps, Slot, Val, Vals,
};
use obop_values::Instant;
use std::collections::BTreeMap;
use std::sync::Arc;

/// What a name of a query needs to be read in the database: the model searched, the paths of the
/// call, the registry and the caller (for the row rules of the models a path or a child
/// aggregate reads).
pub(crate) struct Ctx<'a> {
    pub def: &'a ModelDef,
    pub paths: &'a BTreeMap<String, PathInfo>,
    pub look: &'a dyn Fn(&str) -> Option<Arc<ModelDef>>,
    pub actor: &'a Actor,
    pub computed: &'a dyn Fn(&str) -> bool,
}

/// Where a name is read: on a joined record or on the searched one, as a field of that record or
/// as the column of a child aggregate.
#[derive(Debug)]
pub(crate) struct Loc {
    pub join: Option<u8>,
    /// The field on the record (`id` is the record's id).
    pub leaf: String,
    /// The column of a computed field that is one child aggregate.
    pub col: Option<Col>,
}

impl Ctx<'_> {
    /// Where `name` is read, adding the joins of a path to `joins`; `None` when the database
    /// cannot read it exactly (a computed field of another shape, a rule that is not compiled).
    pub(crate) fn locate(&self, joins: &mut Vec<Join>, name: &str) -> Option<Loc> {
        if name.contains('.') {
            let info = self.paths.get(name)?;
            // The database reads the key of an integer-keyed model as a number, which no operand
            // of a path is: the key at the end of a path is left to memory.
            if info.int_id {
                return None;
            }
            let mut work = joins.clone();
            let mut from: Option<u8> = None;
            for hop in &info.hops {
                let (via, model) = (Ident::new(hop.via).ok()?, Ident::new(hop.model).ok()?);
                let at = match work
                    .iter()
                    .position(|j| j.from == from && j.via == via && j.model == model)
                {
                    Some(i) => i,
                    None => {
                        let target = (self.look)(hop.model)?;
                        let rule = super::rule::compile(&target, self.actor, self.look).ok()?;
                        work.push(Join {
                            from,
                            via,
                            model,
                            rule,
                        });
                        work.len() - 1
                    }
                };
                from = Some(u8::try_from(at).ok()?);
            }
            *joins = work;
            return Some(Loc {
                join: from,
                leaf: info.leaf.clone(),
                col: None,
            });
        }
        if (self.computed)(name) {
            let col = self.child_col(name)?;
            return Some(Loc {
                join: None,
                leaf: name.to_string(),
                col: Some(col),
            });
        }
        Some(Loc {
            join: None,
            leaf: name.to_string(),
            col: None,
        })
    }

    /// The column of the computed field `name` when its expression is exactly the count, sum,
    /// minimum or maximum of the children (no `where`, a whole number held in a stored field of
    /// the child), which the database computes over the children the caller may see
    /// (D105 Decision 8). Every other computed field, and a `where`, an amount of decimals or
    /// arithmetic around the aggregate, is evaluated in memory.
    fn child_col(&self, name: &str) -> Option<Col> {
        let field = self.def.fields.iter().find(|f| f.name == name)?;
        if !matches!(field.kind, FieldKind::Number | FieldKind::Money) {
            return None;
        }
        let computed = field.computed.as_ref()?;
        let Expr::Agg {
            func,
            child,
            via,
            field: measured,
            filter: None,
        } = &computed.expr
        else {
            return None;
        };
        let (cm, via) =
            obop_registry::expr::resolve_child(self.def, child, via.as_deref(), self.look).ok()?;
        let rule = super::rule::compile(&cm, self.actor, self.look).ok()?;
        let whole = |f: &str| {
            cm.fields.iter().any(|d| {
                d.name == f
                    && d.computed.is_none()
                    && matches!(d.kind, FieldKind::Number | FieldKind::Money)
            })
        };
        let (func, measured) = match (func, measured.as_deref()) {
            (AggFn::Count, None) => (ChildFn::Count, None),
            (AggFn::Sum, Some(f)) if whole(f) => (ChildFn::Sum, Some(Ident::new(f).ok()?)),
            (AggFn::Min, Some(f)) if whole(f) => (ChildFn::Min, Some(Ident::new(f).ok()?)),
            (AggFn::Max, Some(f)) if whole(f) => (ChildFn::Max, Some(Ident::new(f).ok()?)),
            _ => return None,
        };
        Some(Col::Child(Box::new(ChildAgg {
            func,
            child: Ident::new(cm.name).ok()?,
            via: Ident::new(via).ok()?,
            field: measured,
            rule,
        })))
    }
}

/// `pred` about the joined record `join`, when there is one.
fn at(join: Option<u8>, pred: Pred) -> Pred {
    match (join, pred) {
        (Some(j), p) if !matches!(p, Pred::True | Pred::False) => Pred::At(j, Box::new(p)),
        (_, p) => p,
    }
}

/// What a query becomes in the database.
#[derive(Debug)]
pub(crate) struct Lowered {
    /// The conditions the database checks, ANDed.
    pub filter: Pred,
    /// Every condition is in `filter`.
    pub exact: bool,
    /// The order, when every key can be sorted in the database.
    pub order: Option<Vec<OrderKey>>,
    /// By condition index: in `filter`.
    pub pushed: Vec<bool>,
}

/// The collation of a `lang` (none: the root order): only a language of the set, with no script,
/// no variant and no extension (a region is allowed: it orders as its language).
pub(crate) fn tag_of(lang: Option<&icu_locale::Locale>) -> Option<CollTag> {
    let Some(l) = lang else {
        return Some(CollTag::Und);
    };
    if l.id.script.is_some() || !l.id.variants.is_empty() || !l.extensions.is_empty() {
        return None;
    }
    CollTag::of_language(l.id.language.as_str())
}

/// The value of a key in the form of its slot.
pub(crate) fn val(kind: &FieldKind, id_field: bool, key: &Key) -> Option<Val> {
    if id_field {
        return match key {
            Key::Str(s) => Some(Val::Text(s.clone())),
            // The integer key of a typed model: the layout reads the text as a number.
            Key::Int(n) => Some(Val::Text(n.to_string())),
            _ => None,
        };
    }
    match (kind, key) {
        (FieldKind::Number | FieldKind::Money, Key::Int(i)) => Some(Val::Int(*i)),
        (FieldKind::Bool, Key::Int(i)) => Some(Val::Bool(*i != 0)),
        // `date_key` is y * 10000 + m * 100 + d of a real date; the slot is the text.
        (FieldKind::Date, Key::Int(n)) if (10_101..=99_991_231).contains(n) => Some(Val::Text(
            format!("{:04}-{:02}-{:02}", n / 10_000, n / 100 % 100, n % 100),
        )),
        // Microseconds of an instant; the slot is its canonical text, which sorts as the instant
        // (four-digit years: `Instant` holds 0001 to 9999).
        (FieldKind::Datetime, Key::Int(us)) => Instant::from_micros(*us)
            .map(Instant::canonical)
            .filter(|t| t.len() == 27)
            .map(Val::Text),
        (FieldKind::Decimal { .. } | FieldKind::Numeric, Key::Dec(d)) => {
            Some(Val::Dec(d.to_string()))
        }
        // The key is the 0-based option position, the slot is 1-based.
        (FieldKind::Select(_), Key::Int(p)) => p.checked_add(1).map(Val::Int),
        (FieldKind::Text | FieldKind::LongText | FieldKind::Ref(_), Key::Str(s)) => {
            Some(Val::Text(s.clone()))
        }
        _ => None,
    }
}

fn vals(kind: &FieldKind, id_field: bool, keys: &[Key]) -> Option<Vals> {
    let vs: Vec<Val> = keys
        .iter()
        .map(|k| val(kind, id_field, k))
        .collect::<Option<_>>()?;
    let text = |vs: &[Val]| -> Option<Vec<String>> {
        vs.iter()
            .map(|v| match v {
                Val::Text(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    };
    Some(match vs.first() {
        // An empty list matches nothing; its type does not matter.
        None => Vals::Text(Vec::new()),
        Some(Val::Text(_)) => Vals::Text(text(&vs)?),
        Some(Val::Dec(_)) => Vals::Dec(
            vs.iter()
                .map(|v| match v {
                    Val::Dec(d) => Some(d.clone()),
                    _ => None,
                })
                .collect::<Option<_>>()?,
        ),
        Some(Val::Int(_)) => Vals::Int(
            vs.iter()
                .map(|v| match v {
                    Val::Int(i) => Some(*i),
                    _ => None,
                })
                .collect::<Option<_>>()?,
        ),
        Some(Val::Bool(_)) => Vals::Bool(
            vs.iter()
                .map(|v| match v {
                    Val::Bool(b) => Some(*b),
                    _ => None,
                })
                .collect::<Option<_>>()?,
        ),
    })
}

/// The column a field of `kind` compares as, or `None` for a kind whose key is always empty.
fn column(field: &str, kind: &FieldKind) -> Result<Option<Col>, ()> {
    if field == "id" {
        return Ok(Some(Col::Id));
    }
    let f = Ident::new(field).map_err(|_| ())?;
    Ok(match (kind, slot_of(kind)) {
        (FieldKind::Select(o), _) => Some(Col::SelPos {
            field: f,
            options: o.iter().map(|s| s.to_string()).collect(),
        }),
        (_, Some(slot)) => Some(Col::Field { slot, field: f }),
        (_, None) => None,
    })
}

/// One condition on the field `leaf` of a record (the condition's own field, or the last field of
/// its path), or `None` when the database cannot check it exactly. `over` is the column of a
/// computed child aggregate.
fn cond(
    c: &Cond,
    leaf: &str,
    over: Option<Col>,
    caps: &QueryCaps,
    coll: Option<&CollName>,
) -> Option<Pred> {
    if c.bucket.is_some() {
        return None;
    }
    let id_field = leaf == "id";
    if over.is_none()
        && let Some(coll) = coll.filter(|_| text_ruled(leaf, &c.kind))
    {
        return database_text(c, leaf, coll);
    }
    let col = match over {
        Some(o) => Some(o),
        None => column(leaf, &c.kind).ok()?,
    };
    let Some(col) = col else {
        // An image or a file: its key is always empty (`stored_key` says so for every value).
        return Some(match &c.op {
            Op::IsNull(empty) => {
                if *empty {
                    Pred::True
                } else {
                    Pred::False
                }
            }
            Op::Ne(_) => Pred::True,
            _ => Pred::False,
        });
    };
    let cmp = |op: CmpOp, k: &Key| -> Option<Pred> {
        Some(Pred::Cmp {
            col: col.clone(),
            op,
            val: val(&c.kind, id_field, k)?,
        })
    };
    match &c.op {
        Op::Eq(k) => cmp(CmpOp::Eq, k),
        Op::Ne(k) => cmp(CmpOp::Ne, k),
        Op::Gt(k) => cmp(CmpOp::Gt, k),
        Op::Gte(k) => cmp(CmpOp::Gte, k),
        Op::Lt(k) => cmp(CmpOp::Lt, k),
        Op::Lte(k) => cmp(CmpOp::Lte, k),
        Op::In(keys) if keys.is_empty() => Some(Pred::False),
        Op::In(keys) => Some(Pred::In {
            col,
            vals: vals(&c.kind, id_field, keys)?,
        }),
        Op::IsNull(empty) => Some(Pred::IsNull { col, null: *empty }),
        Op::Contains { lower, .. } => {
            // The id is not a document field, and lower-casing needs ICU.
            if id_field || !caps.lower {
                return None;
            }
            match col {
                Col::Field {
                    slot: Slot::Str,
                    field,
                } if matches!(c.kind, FieldKind::Text | FieldKind::LongText) => {
                    Some(Pred::Contains {
                        field,
                        needle: lower.clone(),
                    })
                }
                _ => None,
            }
        }
    }
}

/// A condition on a text or long text field under the database's text rules: the column in the
/// collation, `contains` as the database's `ILIKE` of the needle as written.
fn database_text(c: &Cond, leaf: &str, coll: &CollName) -> Option<Pred> {
    let field = Ident::new(leaf).ok()?;
    let col = Col::Text {
        field: field.clone(),
        coll: coll.clone(),
    };
    let text = |k: &Key| match k {
        Key::Str(s) => Some(Val::Text(s.clone())),
        _ => None,
    };
    let cmp = |op: CmpOp, k: &Key| -> Option<Pred> {
        Some(Pred::Cmp {
            col: col.clone(),
            op,
            val: text(k)?,
        })
    };
    match &c.op {
        Op::Eq(k) => cmp(CmpOp::Eq, k),
        Op::Ne(k) => cmp(CmpOp::Ne, k),
        Op::Gt(k) => cmp(CmpOp::Gt, k),
        Op::Gte(k) => cmp(CmpOp::Gte, k),
        Op::Lt(k) => cmp(CmpOp::Lt, k),
        Op::Lte(k) => cmp(CmpOp::Lte, k),
        Op::In(keys) if keys.is_empty() => Some(Pred::False),
        Op::In(keys) => Some(Pred::In {
            col,
            vals: Vals::Text(
                keys.iter()
                    .map(|k| match k {
                        Key::Str(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect::<Option<_>>()?,
            ),
        }),
        Op::IsNull(empty) => Some(Pred::IsNull { col, null: *empty }),
        Op::Contains { raw, .. } => Some(Pred::ILike {
            field,
            needle: raw.clone(),
            coll: coll.clone(),
        }),
    }
}

fn order_key(
    s: &Sort,
    loc: &Loc,
    lang: Option<&icu_locale::Locale>,
    caps: &QueryCaps,
    coll: Option<&CollName>,
) -> Option<Option<OrderKey>> {
    let col = match (&s.kind, loc.leaf.as_str()) {
        _ if loc.col.is_some() => OrderCol::Col(loc.col.clone()?),
        (_, "id") => OrderCol::Col(Col::Id),
        // Under the database's text rules: its collation, whatever the `lang` hint says.
        (FieldKind::Text | FieldKind::LongText, f) if coll.is_some() => OrderCol::Col(Col::Text {
            field: Ident::new(f).ok()?,
            coll: coll?.clone(),
        }),
        // Text and long text sort by the collation of `lang`; a ref sorts in byte order.
        (FieldKind::Text | FieldKind::LongText, f) => {
            let tag = tag_of(lang)?;
            if !caps.collations.contains(&tag) {
                return None;
            }
            OrderCol::Text {
                field: Ident::new(f).ok()?,
                tag,
            }
        }
        (kind, f) => match column(f, kind).ok()? {
            Some(c) => OrderCol::Col(c),
            // An image or a file has no key: every record ties on it.
            None => return Some(None),
        },
    };
    let col = match loc.join {
        Some(j) => OrderCol::At(j, Box::new(col)),
        None => col,
    };
    // Under the database's rules empty values go where PostgreSQL puts NULLs: last when
    // ascending, first when descending. Under obop's own rules they go last in both directions.
    Some(Some(OrderKey {
        col,
        desc: s.desc,
        nulls_first: coll.is_some() && s.desc,
    }))
}

/// The collation of the database's text rules for `field`: the one a typed column declares
/// (D104 Decision 5 (c)), else the instance's. Under obop's own rules (`None`) nothing changes.
/// `field` is the name the call gave, so a path has the collation of the model it ends at.
fn field_coll<'a>(
    coll: Option<&'a CollName>,
    parts: &'a QueryParts<'_>,
    field: &str,
) -> Option<&'a CollName> {
    coll.map(|d| parts.colls.get(field).unwrap_or(d))
}

/// Lower the conditions and the order of `parts`; the joins that paths need are added to
/// `joins`. `coll` is the collation of the database's text rules (`None`: obop's own rules).
pub(crate) fn lower(
    parts: &QueryParts<'_>,
    caps: &QueryCaps,
    ctx: &Ctx<'_>,
    joins: &mut Vec<Join>,
    coll: Option<&CollName>,
) -> Lowered {
    let mut preds = Vec::new();
    let mut exact = true;
    let mut pushed = Vec::with_capacity(parts.conds.len());
    for c in parts.conds {
        let lowered = ctx.locate(joins, &c.field).and_then(|loc| {
            cond(
                c,
                &loc.leaf,
                loc.col,
                caps,
                field_coll(coll, parts, &c.field),
            )
            .map(|p| at(loc.join, p))
        });
        match lowered {
            Some(p) => {
                preds.push(p);
                pushed.push(true);
            }
            None => {
                exact = false;
                pushed.push(false);
            }
        }
    }
    let mut keys = Vec::new();
    let mut order_ok = true;
    for s in parts.order {
        let key = ctx.locate(joins, &s.field).and_then(|loc| {
            order_key(s, &loc, parts.lang, caps, field_coll(coll, parts, &s.field))
        });
        match key {
            Some(Some(k)) => keys.push(k),
            Some(None) => {}
            None => {
                order_ok = false;
                break;
            }
        }
    }
    // An order whose every key is an image or a file still sorts: every record ties, so the
    // oracle ends at the id. No keys at all would be insertion order.
    if order_ok && keys.is_empty() && !parts.order.is_empty() {
        keys.push(OrderKey {
            col: OrderCol::Col(Col::Id),
            desc: false,
            nulls_first: false,
        });
    }
    super::mutate_order(&mut keys);
    Lowered {
        filter: Pred::and(preds),
        exact,
        order: order_ok.then_some(keys),
        pushed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;
    use crate::query::Query;
    use obop_registry::{FieldDef, ModelDef};
    use obop_types::DataClass;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    fn field(name: &'static str, kind: FieldKind) -> FieldDef {
        FieldDef::new(name, "d", DataClass::None, false, "t.user").kind(kind)
    }

    fn model() -> ModelDef {
        ModelDef {
            name: "t_thing",
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            fields: vec![
                field("title", FieldKind::Text),
                field("owner", FieldKind::Ref("t_user")),
                field("state", FieldKind::Select(Arc::from(vec!["open", "done"]))),
                field("due", FieldKind::Date),
                field("at", FieldKind::Datetime),
                field("n", FieldKind::Number),
                field("ok", FieldKind::Bool),
                field(
                    "price",
                    FieldKind::Decimal {
                        precision: 12,
                        scale: 2,
                        round: None,
                    },
                ),
                field("pic", FieldKind::Image(0)),
            ],
            commands: vec![],
            access: None,
            ext: Default::default(),
        }
    }

    fn t(s: &str) -> Value {
        Value::Text(s.into())
    }

    fn m(pairs: Vec<(&str, Value)>) -> Value {
        Value::Map(
            pairs
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect::<BTreeMap<_, _>>(),
        )
    }

    fn q(filter: Vec<Value>, order: Vec<(&str, &str)>, lang: Option<&str>) -> Query {
        let mut input = vec![
            ("filter", Value::List(filter)),
            (
                "order",
                Value::List(
                    order
                        .into_iter()
                        .map(|(f, d)| m(vec![("field", t(f)), ("dir", t(d))]))
                        .collect(),
                ),
            ),
        ];
        if let Some(l) = lang {
            input.push(("lang", t(l)));
        }
        Query::parse(&model(), &m(input), &|_| true).unwrap()
    }

    fn c(f: &str, op: &str, v: Value) -> Value {
        m(vec![("field", t(f)), ("op", t(op)), ("value", v)])
    }

    /// `lower` over a model whose names are not paths and whose computed fields are the ones
    /// `computed` says (none of them a child aggregate).
    fn lw(
        query: &Query,
        caps: &QueryCaps,
        computed: &dyn Fn(&str) -> bool,
        coll: Option<&CollName>,
    ) -> Lowered {
        let def = model();
        let actor = Actor::default();
        let ctx = Ctx {
            def: &def,
            paths: query.paths(),
            look: &|_| None,
            actor: &actor,
            computed,
        };
        let mut joins = Vec::new();
        lower(&query.parts(), caps, &ctx, &mut joins, coll)
    }

    fn caps(lower: bool, tags: &[CollTag]) -> QueryCaps {
        let mut c = QueryCaps::default();
        c.pushdown = true;
        c.lower = lower;
        c.collations = tags.to_vec();
        c
    }

    #[test]
    fn values_take_the_form_of_their_slot() {
        let query = q(
            vec![
                c("due", "gte", t("2026-02-03")),
                c("at", "lt", t("2026-03-29T03:30:00+02:00")),
                c("state", "eq", t("done")),
                c("ok", "eq", Value::Bool(true)),
                c("price", "in", Value::List(vec![t("1.50"), t("-2")])),
                c("pic", "is_null", Value::Bool(true)),
            ],
            vec![],
            None,
        );
        let l = lw(&query, &caps(true, &[]), &|_| false, None);
        assert!(l.exact);
        let Pred::And(ps) = l.filter else {
            panic!("{:?}", l.filter)
        };
        assert!(
            matches!(&ps[0], Pred::Cmp { val: Val::Text(d), op: CmpOp::Gte, .. } if d == "2026-02-03")
        );
        assert!(
            matches!(&ps[1], Pred::Cmp { val: Val::Text(d), .. } if d == "2026-03-29T01:30:00.000000Z")
        );
        assert!(matches!(
            &ps[2],
            Pred::Cmp {
                col: Col::SelPos { .. },
                val: Val::Int(2),
                ..
            }
        ));
        assert!(matches!(
            &ps[3],
            Pred::Cmp {
                val: Val::Bool(true),
                ..
            }
        ));
        assert!(matches!(&ps[4], Pred::In { vals: Vals::Dec(v), .. } if v == &["1.50", "-2"]));
        // The image's `is_null true` is always true and folded away.
        assert_eq!(ps.len(), 5);
    }

    #[test]
    fn under_the_database_rules_text_takes_the_collation() {
        // Text compares, ranges and orders in the collation, `contains` is ILIKE of the needle as
        // written, and neither ICU nor a collation tag of `lang` is needed. A ref keeps its byte
        // order, and a computed field is still left to memory.
        let en = CollName::new("en_US.utf8").unwrap();
        let query = q(
            vec![
                c("title", "eq", t("Äpple")),
                c("title", "gt", t("M")),
                c("title", "in", Value::List(vec![t("a"), t("B")])),
                c("title", "contains", t("ÄP")),
                c("owner", "eq", t("u1")),
                c("n", "eq", Value::Int(1)),
            ],
            vec![("title", "desc"), ("owner", "asc")],
            Some("sv"),
        );
        let l = lw(&query, &caps(false, &[]), &|f| f == "n", Some(&en));
        assert!(!l.exact);
        assert_eq!(l.pushed, [true, true, true, true, true, false]);
        let text = Col::Text {
            field: Ident::new("title").unwrap(),
            coll: en.clone(),
        };
        let Pred::And(ps) = l.filter else {
            panic!("{:?}", l.filter)
        };
        assert_eq!(
            ps[0],
            Pred::Cmp {
                col: text.clone(),
                op: CmpOp::Eq,
                val: Val::Text("Äpple".into())
            }
        );
        assert!(matches!(&ps[1], Pred::Cmp { col, op: CmpOp::Gt, .. } if *col == text));
        assert!(
            matches!(&ps[2], Pred::In { col, vals: Vals::Text(v) } if *col == text && v == &["a", "B"])
        );
        assert_eq!(
            ps[3],
            Pred::ILike {
                field: Ident::new("title").unwrap(),
                needle: "ÄP".into(),
                coll: en.clone()
            }
        );
        assert!(matches!(
            &ps[4],
            Pred::Cmp {
                col: Col::Field {
                    slot: Slot::Str,
                    ..
                },
                ..
            }
        ));
        let order = l.order.unwrap();
        assert_eq!(
            order[0],
            OrderKey {
                col: OrderCol::Col(text),
                desc: true,
                nulls_first: true,
            }
        );
        assert!(matches!(
            &order[1].col,
            OrderCol::Col(Col::Field {
                slot: Slot::Str,
                ..
            })
        ));
        // Without a collation the same query needs ICU and a tag for `sv`.
        let own = lw(&query, &caps(false, &[]), &|_| false, None);
        assert!(!own.exact && own.order.is_none());
    }

    #[test]
    fn what_the_database_cannot_check_exactly_is_left_out() {
        let query = q(
            vec![
                m(vec![
                    ("field", t("due")),
                    ("op", t("eq")),
                    ("value", t("2026-04")),
                    ("bucket", t("month")),
                ]),
                c("title", "contains", t("x")),
                c("id", "contains", t("x")),
                c("n", "eq", Value::Int(1)),
            ],
            vec![],
            None,
        );
        // Without ICU, contains is not checked; a bucket never is; the id is never a contains.
        let l = lw(&query, &caps(false, &[]), &|_| false, None);
        assert!(!l.exact);
        assert!(matches!(l.filter, Pred::Cmp { .. }), "{:?}", l.filter);
        let l = lw(&query, &caps(true, &[]), &|_| false, None);
        assert!(!l.exact);
        assert!(
            matches!(&l.filter, Pred::And(p) if p.len() == 2),
            "{:?}",
            l.filter
        );
        // A computed field is never checked.
        let only = q(vec![c("n", "eq", Value::Int(1))], vec![], None);
        let l = lw(&only, &caps(true, &[]), &|f| f == "n", None);
        assert!(!l.exact && l.filter == Pred::True);
    }

    #[test]
    fn text_order_needs_a_collation_of_the_language() {
        let all = &CollTag::ALL;
        for (lang, pushed) in [
            (None, Some(CollTag::Und)),
            (Some("sv"), Some(CollTag::Sv)),
            (Some("de-AT"), Some(CollTag::De)),
            (Some("und"), Some(CollTag::Und)),
            (Some("de-u-co-phonebk"), None),
            (Some("sr-Latn"), None),
            (Some("nb"), None),
            (Some("en-US-posix"), None),
        ] {
            let query = q(vec![], vec![("title", "desc")], lang);
            let l = lw(&query, &caps(true, all), &|_| false, None);
            match pushed {
                Some(tag) => assert_eq!(
                    l.order.unwrap()[0].col,
                    OrderCol::Text {
                        field: Ident::new("title").unwrap(),
                        tag
                    },
                    "{lang:?}"
                ),
                None => assert!(l.order.is_none(), "{lang:?}"),
            }
            // A collation that failed its probe is not used.
            let l = lw(&query, &caps(true, &[]), &|_| false, None);
            assert!(l.order.is_none());
        }
        // A ref, the id and the typed kinds need no collation; an image key is dropped.
        let query = q(
            vec![],
            vec![
                ("owner", "asc"),
                ("id", "desc"),
                ("pic", "asc"),
                ("state", "asc"),
            ],
            Some("nb"),
        );
        let l = lw(&query, &caps(true, &[]), &|_| false, None);
        let keys = l.order.unwrap();
        assert_eq!(keys.len(), 3);
        assert!(matches!(
            &keys[0].col,
            OrderCol::Col(Col::Field {
                slot: Slot::Str,
                ..
            })
        ));
        assert!(matches!(&keys[1].col, OrderCol::Col(Col::Id)) && keys[1].desc);
        assert!(matches!(&keys[2].col, OrderCol::Col(Col::SelPos { .. })));
        // An order by an image alone is the id order of the oracle, not insertion order.
        for dir in ["asc", "desc"] {
            let query = q(vec![], vec![("pic", dir)], None);
            let keys = lw(&query, &caps(true, &[]), &|_| false, None)
                .order
                .unwrap();
            assert_eq!(keys.len(), 1, "{dir}");
            assert!(matches!(&keys[0].col, OrderCol::Col(Col::Id)) && !keys[0].desc);
        }
        // No order at all stays insertion order.
        let query = q(vec![], vec![], None);
        let l = lw(&query, &caps(true, &[]), &|_| false, None);
        assert!(l.order.unwrap().is_empty());
    }
}
