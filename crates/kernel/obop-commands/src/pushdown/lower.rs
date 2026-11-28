//! From a parsed query to the conditions and the order of a `QuerySpec` (D76 Decision 1).
//!
//! Each condition and order key is lowered on its own. One that the database cannot evaluate
//! exactly as `Query::apply` does (a computed field, a `bucket`, `contains` without ICU, an id
//! `contains`, a text order whose language has no collation) is left out: the filter is then a
//! superset and the caller finishes the query in memory over the candidates (`Finish`). Every
//! mapping from a kind to a slot goes through `query::slot_of`, and every value is converted to
//! the canonical form of its slot, so a condition means here what it means in memory.

use crate::query::{Cond, Key, Op, QueryParts, Sort, slot_of};
use obop_registry::FieldKind;
use obop_storage::spec::{
    CmpOp, Col, CollTag, Ident, OrderCol, OrderKey, Pred, QueryCaps, Slot, Val, Vals,
};
use obop_values::Instant;

/// What a query becomes in the database.
#[derive(Debug)]
pub(crate) struct Lowered {
    /// The conditions the database checks, ANDed.
    pub filter: Pred,
    /// Every condition is in `filter`.
    pub exact: bool,
    /// The order, when every key can be sorted in the database.
    pub order: Option<Vec<OrderKey>>,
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
fn val(kind: &FieldKind, id_field: bool, key: &Key) -> Option<Val> {
    if id_field {
        return match key {
            Key::Str(s) => Some(Val::Text(s.clone())),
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
        (FieldKind::Decimal { .. }, Key::Dec(d)) => Some(Val::Dec(d.to_string())),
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

/// One condition, or `None` when the database cannot check it exactly.
fn cond(c: &Cond, caps: &QueryCaps, computed: &dyn Fn(&str) -> bool) -> Option<Pred> {
    if c.bucket.is_some() || computed(&c.field) {
        return None;
    }
    let id_field = c.field == "id";
    let col = column(&c.field, &c.kind).ok()?;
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
        Op::Contains(needle) => {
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
                        needle: needle.clone(),
                    })
                }
                _ => None,
            }
        }
    }
}

fn order_key(
    s: &Sort,
    lang: Option<&icu_locale::Locale>,
    caps: &QueryCaps,
    computed: &dyn Fn(&str) -> bool,
) -> Option<Option<OrderKey>> {
    if s.field != "id" && computed(&s.field) {
        return None;
    }
    let col = match (&s.kind, s.field.as_str()) {
        (_, "id") => OrderCol::Col(Col::Id),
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
    Some(Some(OrderKey { col, desc: s.desc }))
}

/// Lower the conditions and the order of `parts`. `computed` says which fields are computed.
pub(crate) fn lower(
    parts: &QueryParts<'_>,
    caps: &QueryCaps,
    computed: &dyn Fn(&str) -> bool,
) -> Lowered {
    let mut preds = Vec::new();
    let mut exact = true;
    for c in parts.conds {
        match cond(c, caps, computed) {
            Some(p) => preds.push(p),
            None => exact = false,
        }
    }
    let mut keys = Vec::new();
    let mut order_ok = true;
    for s in parts.order {
        match order_key(s, parts.lang, caps, computed) {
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
        });
    }
    super::mutate_order(&mut keys);
    Lowered {
        filter: Pred::and(preds),
        exact,
        order: order_ok.then_some(keys),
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
        let l = lower(&query.parts(), &caps(true, &[]), &|_| false);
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
        let l = lower(&query.parts(), &caps(false, &[]), &|_| false);
        assert!(!l.exact);
        assert!(matches!(l.filter, Pred::Cmp { .. }), "{:?}", l.filter);
        let l = lower(&query.parts(), &caps(true, &[]), &|_| false);
        assert!(!l.exact);
        assert!(
            matches!(&l.filter, Pred::And(p) if p.len() == 2),
            "{:?}",
            l.filter
        );
        // A computed field is never checked.
        let only = q(vec![c("n", "eq", Value::Int(1))], vec![], None);
        let l = lower(&only.parts(), &caps(true, &[]), &|f| f == "n");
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
            let l = lower(&query.parts(), &caps(true, all), &|_| false);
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
            let l = lower(&query.parts(), &caps(true, &[]), &|_| false);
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
        let l = lower(&query.parts(), &caps(true, &[]), &|_| false);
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
            let keys = lower(&query.parts(), &caps(true, &[]), &|_| false)
                .order
                .unwrap();
            assert_eq!(keys.len(), 1, "{dir}");
            assert!(matches!(&keys[0].col, OrderCol::Col(Col::Id)) && !keys[0].desc);
        }
        // No order at all stays insertion order.
        let query = q(vec![], vec![], None);
        let l = lower(&query.parts(), &caps(true, &[]), &|_| false);
        assert!(l.order.unwrap().is_empty());
    }
}
