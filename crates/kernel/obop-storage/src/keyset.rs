//! The arms of a keyset page (D78 Decision 6): pure, no connection.
//!
//! The rows after a bound `(v1..vn, bid)` in an order `[K1 d1, ..., Kn dn, id asc]` are the
//! concatenation, in this order, of the tie arm (all keys equal, an empty key equal to an empty
//! bound, and `id > bid`) and, for `j` from `n` down to 1, the rows whose keys before `j` equal
//! the bound and whose `Kj` comes after `vj`:
//!
//! * `vj` set: the rows whose `Kj` is strictly after `vj` ([`Tail::After`]), followed, when empty
//!   values sort last for that key, by the rows whose `Kj` is empty ([`Tail::Empty`]);
//! * `vj` empty and empty values sort first for that key: every set `Kj` ([`Tail::Set`]);
//! * `vj` empty and empty values sort last: nothing.
//!
//! Each arm is an equality prefix plus one range, so an index ordered the same way serves it, and
//! each runs with the full `ORDER BY` and a `LIMIT` of what remains. An OR chain was measured and
//! removed (D78 Decision 6). Where empty values go is the key's `nulls_first`
//! ([`crate::spec::OrderKey`]), which is what makes the arms follow obop's own text rules (empty
//! last in both directions) and the database's (last ascending, first descending) alike.

use crate::Result;
use crate::spec::{CmpOp, Col, CollName, OrderCol, OrderKey, Pred, Val};

/// Where the next page of a keyset pagination starts: the key values of the last row of a page
/// (`None` for an empty value) and its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bound {
    pub keys: Vec<Option<Val>>,
    pub id: String,
}

/// What an arm asks of the key at its position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    /// Every key equals the bound and the id is after the bound's id.
    Id,
    /// The key is strictly after the bound's value (in its direction).
    After,
    /// The key is empty (the bound's value is set and empty values sort last).
    Empty,
    /// The key is set (the bound's value is empty and empty values sort first).
    Set,
}

/// One statement of a keyset page: the keys before `prefix` equal the bound, and `tail` says what
/// the key at `prefix` is (for [`Tail::Id`] the prefix is every key).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arm {
    pub prefix: usize,
    pub tail: Tail,
}

/// The arms after `bound` in `order`, in the order their rows come.
pub fn arms(order: &[OrderKey], bound: &Bound) -> Result<Vec<Arm>> {
    if bound.keys.len() != order.len() {
        return Err("the bound does not have a value for every order key".into());
    }
    let mut out = vec![Arm {
        prefix: order.len(),
        tail: Tail::Id,
    }];
    for j in (0..order.len()).rev() {
        match (&bound.keys[j], order[j].nulls_first) {
            (Some(_), nulls_first) => {
                out.push(Arm {
                    prefix: j,
                    tail: Tail::After,
                });
                if !nulls_first {
                    out.push(Arm {
                        prefix: j,
                        tail: Tail::Empty,
                    });
                }
            }
            (None, true) => out.push(Arm {
                prefix: j,
                tail: Tail::Set,
            }),
            (None, false) => {}
        }
    }
    Ok(out)
}

/// The column an order key compares as, and the joins that read it (D105 Decision 6; none for a
/// field of the model itself). A text field under an ICU collation of obop's own rules is the
/// column in that collation (`obop_l1_<tag>` is a valid collation name).
fn col_of(k: &OrderKey) -> Result<(Vec<u8>, Col)> {
    fn of(c: &OrderCol) -> Result<(Vec<u8>, Col)> {
        Ok(match c {
            OrderCol::Col(c) => (Vec::new(), c.clone()),
            OrderCol::Text { field, tag } => (
                Vec::new(),
                Col::Text {
                    field: field.clone(),
                    coll: CollName::new(tag.collation())?,
                },
            ),
            OrderCol::At(j, inner) => {
                let (mut joins, col) = of(inner)?;
                joins.push(*j);
                (joins, col)
            }
        })
    }
    of(&k.col)
}

/// `p` read on the joined records `joins` (innermost first), as the order key reads its column.
fn on_joins(joins: &[u8], p: Pred) -> Pred {
    joins
        .iter()
        .fold(p, |p, j| Pred::At(*j, Box::new(p)))
}

impl Arm {
    /// The condition that selects this arm's rows (to be ANDed with the call's filter).
    pub fn pred(&self, order: &[OrderKey], bound: &Bound) -> Result<Pred> {
        let mut parts = Vec::new();
        for (key, value) in order.iter().zip(&bound.keys).take(self.prefix) {
            let (joins, col) = col_of(key)?;
            parts.push(on_joins(
                &joins,
                match value {
                    Some(v) => Pred::Cmp {
                        col,
                        op: CmpOp::Eq,
                        val: v.clone(),
                    },
                    None => Pred::IsNull { col, null: true },
                },
            ));
        }
        let tail = match self.tail {
            Tail::Id => Pred::Cmp {
                col: Col::Id,
                // The mutant: the last row of the page comes again at the start of the next.
                op: if crate::pg_sql::mutant(crate::pg_sql::Mutant::KeysetInclusive) {
                    CmpOp::Gte
                } else {
                    CmpOp::Gt
                },
                val: Val::Text(bound.id.clone()),
            },
            Tail::After => {
                let k = &order[self.prefix];
                let v = bound.keys[self.prefix]
                    .clone()
                    .ok_or("an arm after an empty value")?;
                let (joins, col) = col_of(k)?;
                on_joins(
                    &joins,
                    Pred::Cmp {
                        col,
                        op: if k.desc { CmpOp::Lt } else { CmpOp::Gt },
                        val: v,
                    },
                )
            }
            Tail::Empty => {
                let (joins, col) = col_of(&order[self.prefix])?;
                on_joins(&joins, Pred::IsNull { col, null: true })
            }
            Tail::Set => {
                let (joins, col) = col_of(&order[self.prefix])?;
                on_joins(&joins, Pred::IsNull { col, null: false })
            }
        };
        parts.push(tail);
        Ok(Pred::and(parts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::{Ident, Slot};

    fn key(f: &str, desc: bool, nulls_first: bool) -> OrderKey {
        OrderKey {
            col: OrderCol::Col(Col::Field {
                slot: Slot::Int,
                field: Ident::new(f).unwrap(),
            }),
            desc,
            nulls_first,
        }
    }

    fn bound(keys: Vec<Option<i64>>) -> Bound {
        Bound {
            keys: keys.into_iter().map(|k| k.map(Val::Int)).collect(),
            id: "i".into(),
        }
    }

    fn shape(arms: &[Arm]) -> Vec<(usize, Tail)> {
        arms.iter().map(|a| (a.prefix, a.tail)).collect()
    }

    #[test]
    fn arms_golden() {
        // No order key: the tie arm alone, which is `id > bid`.
        assert_eq!(shape(&arms(&[], &bound(vec![])).unwrap()), [(0, Tail::Id)]);
        // One ascending key, empty values last: after, then the empty ones.
        let asc = [key("a", false, false)];
        assert_eq!(
            shape(&arms(&asc, &bound(vec![Some(5)])).unwrap()),
            [(1, Tail::Id), (0, Tail::After), (0, Tail::Empty)]
        );
        // ... with an empty bound nothing sorts after the empty values, only the ties.
        assert_eq!(
            shape(&arms(&asc, &bound(vec![None])).unwrap()),
            [(1, Tail::Id)]
        );
        // One descending key under the database's rules (empty values first).
        let desc = [key("a", true, true)];
        assert_eq!(
            shape(&arms(&desc, &bound(vec![Some(5)])).unwrap()),
            [(1, Tail::Id), (0, Tail::After)]
        );
        assert_eq!(
            shape(&arms(&desc, &bound(vec![None])).unwrap()),
            [(1, Tail::Id), (0, Tail::Set)]
        );
        // One descending key under obop's own rules (empty values last in both directions).
        let own = [key("a", true, false)];
        assert_eq!(
            shape(&arms(&own, &bound(vec![Some(5)])).unwrap()),
            [(1, Tail::Id), (0, Tail::After), (0, Tail::Empty)]
        );
        // Two keys: the deepest key's arms come first.
        let two = [key("a", false, false), key("b", true, false)];
        assert_eq!(
            shape(&arms(&two, &bound(vec![Some(1), Some(2)])).unwrap()),
            [
                (2, Tail::Id),
                (1, Tail::After),
                (1, Tail::Empty),
                (0, Tail::After),
                (0, Tail::Empty)
            ]
        );
        // A bound of the wrong length is refused.
        assert!(arms(&two, &bound(vec![Some(1)])).is_err());
    }

    #[test]
    fn arm_conditions_are_an_equality_prefix_and_one_range() {
        let two = [key("a", false, false), key("b", true, false)];
        let b = bound(vec![Some(1), None]);
        let id_arm = Arm {
            prefix: 2,
            tail: Tail::Id,
        };
        let Pred::And(parts) = id_arm.pred(&two, &b).unwrap() else {
            panic!("an and")
        };
        assert!(matches!(
            &parts[0],
            Pred::Cmp {
                op: CmpOp::Eq,
                val: Val::Int(1),
                ..
            }
        ));
        assert!(matches!(&parts[1], Pred::IsNull { null: true, .. }));
        assert!(matches!(
            &parts[2],
            Pred::Cmp {
                col: Col::Id,
                op: CmpOp::Gt,
                ..
            }
        ));
        // A descending key's range is "less than".
        let after_b = Arm {
            prefix: 1,
            tail: Tail::After,
        };
        let b = bound(vec![Some(1), Some(7)]);
        let Pred::And(parts) = after_b.pred(&two, &b).unwrap() else {
            panic!("an and")
        };
        assert!(matches!(
            &parts[1],
            Pred::Cmp {
                op: CmpOp::Lt,
                val: Val::Int(7),
                ..
            }
        ));
    }
}
