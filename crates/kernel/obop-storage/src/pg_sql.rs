//! The one emitter of SQL for a [`QuerySpec`] (D76 Decision 3): pure, no connection.
//!
//! What may enter the statement text:
//!
//! * names only as [`Ident`] (`[a-z0-9_]{1,64}`), the model as a literal (`r.model = 'm'`, which
//!   lets the planner prove the predicate of a partial index and does not change with a value);
//! * the expressions of `keyexpr`, the one writer of reads out of a document, through
//!   [`Layout`];
//! * keywords, operators, casts, the names of the collations of a closed set ([`CollTag`]) and
//!   the collation of the database's text rules (a `CollName`, checked and quoted);
//! * placeholders `$n`. Every value, the option list of a select and the pattern of `contains`
//!   included, is a bound parameter; an `in` list is one array parameter.
//!
//! So the text of a statement is a function of the shape of the spec (which columns, operators,
//! types and order keys) and never of a value or of the length of a list: 200 hostile operand
//! sets give one text (`sql_text_is_value_independent`). Every guard is an inline `CASE` of
//! `keyexpr` (no SQL function, so no function DDL and nothing to version in the database). The
//! parameters of the count are a prefix of those of the rows, so one statement shape serves
//! both.
//!
//! The record layout is behind [`Layout`]: the JSON-document table `obop_record` is
//! [`DocLayout`]; the typed layout of OBR-DAT-011 adds a second implementation and nothing else.

use crate::Result;
use crate::keyexpr::{self, Slot};
use crate::spec::{
    AggKey, AggMeasure, AggSpec, AvgForm, BucketUnit, ChildAgg, ChildFn, CmpOp, Col, Ident, Join,
    MAX_JOIN_HOPS, MAX_JOINS, OrderCol, OrderKey, Pred, QuerySpec, Total, Val, Vals, WIDE_INF,
};

/// How deep [`Pred::Parent`] may nest: the hop limit of the row rules (D58, `MAX_HOPS` of the
/// command layer).
pub const MAX_PARENT_DEPTH: usize = 4;

/// A value bound to a placeholder.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Param {
    Text(String),
    Int(i64),
    Bool(bool),
    Texts(Vec<String>),
    Ints(Vec<i64>),
    Bools(Vec<bool>),
    /// `NULL` for "no limit".
    OptInt(Option<i64>),
}

/// One statement and its parameters, `$1` first.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Statement {
    pub sql: String,
    pub params: Vec<Param>,
}

/// What a spec turns into: the statement of the rows and, when the spec asks for a total that
/// the rows cannot give, the statement that counts.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Emitted {
    pub rows: Statement,
    pub count: Option<Statement>,
    /// The number of rows the rows statement asks for at most (`limit`, or `cap + 1`).
    pub fetch: Option<u64>,
    /// The planner's estimate of the number of matching rows (`EXPLAIN (FORMAT JSON)`), for the
    /// totals `Capped` and `Estimate` (D78 Decision 7).
    pub estimate: Option<Statement>,
}

impl Emitted {
    /// The rows statement asking for at most `n` rows: the limit is the parameter before the
    /// offset, the last two of the statement.
    pub(crate) fn rows_limited(&self, n: u64) -> Result<Statement> {
        let mut st = self.rows.clone();
        let at = st
            .params
            .len()
            .checked_sub(2)
            .ok_or("a rows statement has a limit")?;
        st.params[at] = Param::OptInt(Some(as_i64(n)?));
        Ok(st)
    }
}

struct Params(Vec<Param>);

impl Params {
    fn push(&mut self, p: Param) -> String {
        self.0.push(p);
        format!("${}", self.0.len())
    }
}

/// Where a record's columns are, for one way of storing records.
pub(crate) trait Layout {
    /// The table with its alias (`obop_record r`).
    fn from(&self, alias: &str) -> Result<String>;
    /// The condition that selects the records of `model` (`r.model = 'm'`).
    fn model(&self, alias: &str, model: &Ident) -> Result<String>;
    /// The columns a row is read as: the id, then the document.
    fn select(&self, alias: &str) -> Result<String>;
    /// A typed field read (`keyexpr::field_expr`).
    fn field(&self, alias: &str, slot: Slot, field: &Ident) -> Result<String>;
    /// The 1-based option position of a select (`keyexpr::select_pos`); `options` is a
    /// placeholder with its cast.
    fn select_pos(&self, alias: &str, field: &Ident, options: &str) -> Result<String>;
    /// The record id in byte order.
    fn id(&self, alias: &str) -> Result<String>;
    /// `expr`, a value of the column `col` that an aggregate hands back (a group key, a `min` or
    /// a `max`), as the text the document holds. A document column is text already; a typed
    /// column of another type (a `date` or a `timestamptz`) is written as its
    /// document form, so that the answer reads as text (D104, D105).
    fn out_text(&self, _col: &Col, expr: &str) -> String {
        expr.to_string()
    }
    /// The dates and instants of this layout are PostgreSQL's own types over their whole range
    /// (a typed table, D104, OR-47 (e)): a bucket of one is its index on the calendar
    /// ([`wide_bucket`]), with `infinity` and `-infinity` as [`WIDE_INF`], because a date past
    /// 294276 AD has no timestamp to cut and a label cannot order years beyond 9999 or before
    /// 1 AD. The document layout holds the years 0001 to 9999 as text and keeps its labels.
    fn wide_dates(&self) -> bool {
        false
    }
    /// The record id as a filter or an order key compares it: its bytes (`id`), except in a typed
    /// model with an integer key, where it is the key as a number (D104 Decision 5 (d)). The ties
    /// of an order end at it too, so the tie arm of a keyset page and the `ORDER BY` agree (Q176).
    fn id_cmp(&self, alias: &str) -> Result<String> {
        self.id(alias)
    }
    /// The record id as the primary key holds it, for an equality the key serves.
    fn id_key(&self, alias: &str) -> Result<String>;
    /// The insertion order.
    fn insertion(&self, alias: &str) -> Result<String>;
    /// The condition that this table's key equals the text expression `text` (a reference to a
    /// record of this layout): `id = text`, and for a typed key of another type a guarded cast.
    fn id_matches(&self, alias: &str, text: &str) -> Result<String> {
        Ok(format!("{} = {text}", self.id_key(alias)?))
    }
    /// A bound text value `ph` (a placeholder, `$n`), or a bound list of them, as the type that
    /// `col` compares as: `$n::text` for every column of the document layout; a typed column of
    /// another type casts it (`($n::text)::date`).
    fn bound_text(&self, col: &Col, ph: &str, list: bool) -> Result<String> {
        let _ = col;
        Ok(if list {
            format!("{ph}::text[]")
        } else {
            format!("{ph}::text")
        })
    }
}

/// The layout of each model a statement touches: the root of the spec and every parent a row rule
/// follows (a typed model may have a document parent and the reverse, D104 Decision 5 (a)).
pub(crate) trait Layouts {
    fn of(&self, model: &Ident) -> &dyn Layout;
}

impl Layouts for DocLayout {
    fn of(&self, _model: &Ident) -> &dyn Layout {
        self
    }
}

/// The JSON-document table `obop_record(seq, model, id, data)` (D44).
pub(crate) struct DocLayout;

impl Layout for DocLayout {
    fn from(&self, alias: &str) -> Result<String> {
        Ok(format!("obop_record {}", crate::ident(alias)?))
    }
    fn model(&self, alias: &str, model: &Ident) -> Result<String> {
        Ok(format!(
            "{}.model = '{}'",
            crate::ident(alias)?,
            model.as_str()
        ))
    }
    fn select(&self, alias: &str) -> Result<String> {
        let a = crate::ident(alias)?;
        Ok(format!("{a}.id, {a}.data"))
    }
    fn field(&self, alias: &str, slot: Slot, field: &Ident) -> Result<String> {
        keyexpr::field_expr(slot, field.as_str(), Some(alias))
    }
    fn select_pos(&self, alias: &str, field: &Ident, options: &str) -> Result<String> {
        keyexpr::select_pos(field.as_str(), Some(alias), options)
    }
    fn id(&self, alias: &str) -> Result<String> {
        keyexpr::id_expr(Some(alias))
    }
    fn id_key(&self, alias: &str) -> Result<String> {
        keyexpr::id_pk(Some(alias))
    }
    fn insertion(&self, alias: &str) -> Result<String> {
        Ok(format!("{}.seq", crate::ident(alias)?))
    }
}

/// Deliberate mistakes the tests switch on, one at a time, to prove that the differential test
/// of the command layer finds them (`pushdown_mutants_are_caught`). Only a build with the tests
/// or the feature `test-support` can switch one on; in any other build [`mutant`] is `false`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mutant {
    /// Empty values at the other end of the order than the key says.
    NullsFlipped,
    /// `<>` for `ne`, which drops the empty values.
    NeDropsEmpty,
    /// `>=` for `gt`.
    GtIsGte,
    /// A descending key also breaks ties by descending id.
    TieFollowsDirection,
    /// Text order in byte order, ignoring the collation.
    TextOrderBytewise,
    /// The `in` list loses its last value.
    InLosesLast,
    /// The offset is one too far.
    OffsetOffByOne,
    /// A member list matched as a substring of the text.
    MemberAsSubstring,
    /// The pattern of `contains` is not escaped.
    ContainsUnescaped,
    /// A parent that the via field does not name is accepted too (no join on the id).
    ParentAnyRecord,
    /// The database's text rules: a text column compared in byte order, not in its collation.
    CollationIgnored,
    /// The database's text rules: `contains` as `LIKE`, which keeps case.
    ILikeKeepsCase,
    /// An aggregate (D105): the empty group sorts first.
    AggNullsFirst,
    /// An aggregate: the zone of a datetime bucket is dropped (the bucket is cut in UTC).
    AggZoneDropped,
    /// An aggregate: a decimal key is written as the database happens to spell it, not at the
    /// largest scale of its group.
    AggKeyScaleLost,
    /// An aggregate: `count` of a field counts every record.
    AggCountFieldAsAll,
    /// An aggregate: the sum of nothing is 0, not empty.
    AggSumNullIsZero,
    /// An aggregate: the bucket `quarter` is cut as a month.
    AggQuarterIsMonth,
    /// An aggregate: an average is cut where it should round.
    AggAvgTruncates,
    /// A join (D105): an inner join, so a record whose target is empty or hidden drops out.
    JoinInner,
    /// A join: the target's row rule is in the `WHERE` and not in the `ON`, which drops the rows
    /// whose target is hidden.
    JoinRuleInWhere,
    /// A join: the target's row rule is left out, so a hidden record is read.
    JoinRuleDropped,
    /// A child aggregate: the children's row rule is left out, so hidden children count.
    ChildRuleDropped,
    /// A child aggregate: the sum of no child is 0, not empty (the answer before Q195).
    ChildSumNullIsZero,
    /// The tie arm of a keyset page is inclusive: the last row of a page comes again.
    KeysetInclusive,
}

impl Mutant {
    /// The mistakes that only the database's text rules can show (the others show under obop's
    /// own rules).
    pub const DATABASE_RULES: [Mutant; 2] = [Mutant::CollationIgnored, Mutant::ILikeKeepsCase];

    /// The mistakes of the aggregate statement (D105), each of which the differential test of
    /// aggregates finds.
    pub const AGGREGATE: [Mutant; 7] = [
        Mutant::AggNullsFirst,
        Mutant::AggZoneDropped,
        Mutant::AggKeyScaleLost,
        Mutant::AggCountFieldAsAll,
        Mutant::AggSumNullIsZero,
        Mutant::AggQuarterIsMonth,
        Mutant::AggAvgTruncates,
    ];

    /// The mistakes of joins and child aggregates (D105 Q8), each of which the differential test
    /// of joins finds.
    pub const JOIN: [Mutant; 5] = [
        Mutant::JoinInner,
        Mutant::JoinRuleInWhere,
        Mutant::JoinRuleDropped,
        Mutant::ChildRuleDropped,
        Mutant::ChildSumNullIsZero,
    ];

    pub const ALL: [Mutant; 13] = [
        Mutant::NullsFlipped,
        Mutant::NeDropsEmpty,
        Mutant::GtIsGte,
        Mutant::TieFollowsDirection,
        Mutant::TextOrderBytewise,
        Mutant::InLosesLast,
        Mutant::OffsetOffByOne,
        Mutant::MemberAsSubstring,
        Mutant::ContainsUnescaped,
        Mutant::ParentAnyRecord,
        Mutant::CollationIgnored,
        Mutant::ILikeKeepsCase,
        Mutant::KeysetInclusive,
    ];
}

/// The switch of the mutants, per thread.
#[cfg(any(test, feature = "test-support"))]
pub mod mutants {
    pub use super::Mutant;
    use std::cell::Cell;

    thread_local! {
        static ON: Cell<Option<Mutant>> = const { Cell::new(None) };
    }

    /// Switch `m` on for this thread (`None` switches every mutant off).
    pub fn set(m: Option<Mutant>) {
        ON.with(|c| c.set(m));
    }

    pub(crate) fn is(m: Mutant) -> bool {
        ON.with(|c| c.get()) == Some(m)
    }
}

/// Is the mutant `m` switched on (never, outside the tests)?
pub(crate) fn mutant(m: Mutant) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    {
        mutants::is(m)
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        let _ = m;
        false
    }
}

use Mutant as M;

/// The type a column compares as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ty {
    Text,
    Int,
    Bool,
    Dec,
}

fn col_ty(col: &Col) -> Result<Ty> {
    match col {
        Col::Id | Col::Text { .. } => Ok(Ty::Text),
        Col::SelPos { .. } | Col::Child(_) => Ok(Ty::Int),
        Col::At(_, c) => col_ty(c),
        Col::Field { slot, field } => match slot {
            Slot::Str | Slot::Date | Slot::Instant => Ok(Ty::Text),
            Slot::Int => Ok(Ty::Int),
            Slot::Bool => Ok(Ty::Bool),
            Slot::Dec => Ok(Ty::Dec),
            Slot::Raw | Slot::Lower | Slot::Members | Slot::SelPos | Slot::Id => Err(format!(
                "the {} slot of {field} is not a column to compare or order by",
                slot.name()
            )),
        },
    }
}

fn val_ty(v: &Val) -> Ty {
    match v {
        Val::Text(_) => Ty::Text,
        Val::Int(_) => Ty::Int,
        Val::Bool(_) => Ty::Bool,
        Val::Dec(_) => Ty::Dec,
    }
}

fn vals_ty(v: &Vals) -> Ty {
    match v {
        Vals::Text(_) => Ty::Text,
        Vals::Int(_) => Ty::Int,
        Vals::Bool(_) => Ty::Bool,
        Vals::Dec(_) => Ty::Dec,
    }
}

/// A decimal value as `obop_values::Decimal` writes it: an optional minus, digits, an optional
/// fraction. Checked so that the cast of the bound text can never raise.
fn decimal_text(s: &str) -> Result<()> {
    let body = s.strip_prefix('-').unwrap_or(s);
    let mut parts = body.splitn(2, '.');
    let int = parts.next().unwrap_or("");
    let frac = parts.next();
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    if s.len() <= 80 && digits(int) && frac.is_none_or(digits) {
        Ok(())
    } else {
        Err("a decimal value must be written as -?digits(.digits)?".into())
    }
}

fn bind_val(v: &Val, p: &mut Params) -> Result<String> {
    Ok(match v {
        Val::Text(t) => format!("{}::text", p.push(Param::Text(t.clone()))),
        Val::Int(i) => format!("{}::int8", p.push(Param::Int(*i))),
        Val::Bool(b) => format!("{}::bool", p.push(Param::Bool(*b))),
        Val::Dec(d) => {
            decimal_text(d)?;
            format!("({}::text)::numeric", p.push(Param::Text(d.clone())))
        }
    })
}

fn bind_vals(v: &Vals, p: &mut Params) -> Result<String> {
    let lose_last = mutant(M::InLosesLast);
    let cut = |n: usize| if lose_last { n.saturating_sub(1) } else { n };
    Ok(match v {
        Vals::Text(t) => format!(
            "{}::text[]",
            p.push(Param::Texts(t[..cut(t.len())].to_vec()))
        ),
        Vals::Int(t) => format!(
            "{}::int8[]",
            p.push(Param::Ints(t[..cut(t.len())].to_vec()))
        ),
        Vals::Bool(t) => format!(
            "{}::bool[]",
            p.push(Param::Bools(t[..cut(t.len())].to_vec()))
        ),
        Vals::Dec(t) => {
            for d in t {
                decimal_text(d)?;
            }
            format!(
                "({}::text[])::numeric[]",
                p.push(Param::Texts(t[..cut(t.len())].to_vec()))
            )
        }
    })
}

struct Emitter<'a> {
    layouts: &'a dyn Layouts,
    /// The joins of the spec: an `At` beyond them is refused.
    joins: &'a [Join],
}

fn alias_at(depth: usize) -> String {
    if depth == 0 {
        "r".to_string()
    } else {
        format!("p{depth}")
    }
}

/// The column itself, under the joins that read it: what its answer looks like depends on it.
fn peel(col: &Col) -> &Col {
    match col {
        Col::At(_, c) => peel(c),
        c => c,
    }
}

/// The alias of join `i` (D105): `j1` for the first.
fn join_alias(i: usize) -> String {
    format!("j{}", i + 1)
}

impl Emitter<'_> {
    /// The alias and the model of join `j`, which the spec must have.
    fn at(&self, j: u8) -> Result<(String, &Ident)> {
        match self.joins.get(usize::from(j)) {
            Some(join) => Ok((join_alias(usize::from(j)), &join.model)),
            None => Err(format!(
                "the spec reads join {j} but has {}",
                self.joins.len()
            )),
        }
    }

    fn col(&self, col: &Col, alias: &str, model: &Ident, p: &mut Params) -> Result<String> {
        col_ty(col)?;
        let layout = self.layouts.of(model);
        match col {
            Col::At(j, inner) => {
                let (a, m) = self.at(*j)?;
                self.col(inner, &a, m, p)
            }
            Col::Child(c) => self.child(c, alias, model, p),
            Col::Id => layout.id_cmp(alias),
            Col::Field { slot, field } => layout.field(alias, *slot, field),
            Col::SelPos { field, options } => {
                let ph = p.push(Param::Texts(options.clone()));
                layout.select_pos(alias, field, &format!("{ph}::text[]"))
            }
            Col::Text { field, coll } => {
                let raw = layout.field(alias, Slot::Raw, field)?;
                if mutant(M::CollationIgnored) {
                    Ok(format!("({raw} COLLATE \"C\")"))
                } else {
                    Ok(format!("({raw} COLLATE {})", coll.sql()))
                }
            }
        }
    }

    /// A value bound with the cast its column needs: the layout says what a text becomes.
    fn bind_one(&self, model: &Ident, col: &Col, v: &Val, p: &mut Params) -> Result<String> {
        match v {
            Val::Text(t) => {
                let ph = p.push(Param::Text(t.clone()));
                self.layouts.of(model).bound_text(col, &ph, false)
            }
            other => bind_val(other, p),
        }
    }

    fn bind_many(&self, model: &Ident, col: &Col, v: &Vals, p: &mut Params) -> Result<String> {
        match v {
            Vals::Text(t) => {
                let cut = if mutant(M::InLosesLast) {
                    t.len().saturating_sub(1)
                } else {
                    t.len()
                };
                let ph = p.push(Param::Texts(t[..cut].to_vec()));
                self.layouts.of(model).bound_text(col, &ph, true)
            }
            other => bind_vals(other, p),
        }
    }

    /// `pred` about the record `model` at `alias`; `depth` counts the parents followed so far.
    fn pred(
        &self,
        pred: &Pred,
        alias: &str,
        depth: usize,
        model: &Ident,
        p: &mut Params,
    ) -> Result<String> {
        let layout = self.layouts.of(model);
        Ok(match pred {
            Pred::True => "TRUE".into(),
            Pred::False => "FALSE".into(),
            Pred::And(ps) | Pred::Or(ps) if ps.is_empty() => {
                if matches!(pred, Pred::And(_)) {
                    "TRUE".into()
                } else {
                    "FALSE".into()
                }
            }
            Pred::And(ps) => {
                let parts: Vec<String> = ps
                    .iter()
                    .map(|x| self.pred(x, alias, depth, model, p))
                    .collect::<Result<_>>()?;
                format!("({})", parts.join(" AND "))
            }
            Pred::Or(ps) => {
                let parts: Vec<String> = ps
                    .iter()
                    .map(|x| self.pred(x, alias, depth, model, p))
                    .collect::<Result<_>>()?;
                format!("({})", parts.join(" OR "))
            }
            Pred::Cmp { col, op, val } => {
                if col_ty(col)? != val_ty(val) {
                    // The kinds only: a value of the filter or the rule never enters a message.
                    return Err(format!(
                        "a {:?} value cannot be compared with {col:?}",
                        val_ty(val)
                    ));
                }
                let c = self.col(col, alias, model, p)?;
                let v = self.bind_one(model, col, val, p)?;
                let o = match op {
                    CmpOp::Eq => "=",
                    CmpOp::Ne if mutant(M::NeDropsEmpty) => "<>",
                    CmpOp::Ne => "IS DISTINCT FROM",
                    CmpOp::Gt if mutant(M::GtIsGte) => ">=",
                    CmpOp::Gt => ">",
                    CmpOp::Gte => ">=",
                    CmpOp::Lt => "<",
                    CmpOp::Lte => "<=",
                };
                format!("({c} {o} {v})")
            }
            Pred::In { col, vals } => {
                if col_ty(col)? != vals_ty(vals) {
                    return Err(format!(
                        "a list of {:?} values cannot be compared with {col:?}",
                        vals_ty(vals)
                    ));
                }
                let c = self.col(col, alias, model, p)?;
                let v = self.bind_many(model, col, vals, p)?;
                format!("({c} = ANY({v}))")
            }
            Pred::IsNull { col, null } => {
                let c = self.col(col, alias, model, p)?;
                if *null {
                    format!("({c} IS NULL)")
                } else {
                    format!("({c} IS NOT NULL)")
                }
            }
            Pred::Contains { field, needle } => {
                let e = layout.field(alias, Slot::Lower, field)?;
                let pattern = if mutant(M::ContainsUnescaped) {
                    format!("%{needle}%")
                } else {
                    keyexpr::like_pattern(needle)
                };
                let ph = p.push(Param::Text(pattern));
                format!("({e} LIKE {ph}::text)")
            }
            Pred::ILike {
                field,
                needle,
                coll,
            } => {
                // The database folds the case of both sides under the collation; the needle is
                // only escaped (`like_pattern` adds the `%` and escapes `\`, `%` and `_`).
                let raw = layout.field(alias, Slot::Raw, field)?;
                let ph = p.push(Param::Text(keyexpr::like_pattern(needle)));
                let op = if mutant(M::ILikeKeepsCase) {
                    "LIKE"
                } else {
                    "ILIKE"
                };
                format!("(({raw} COLLATE {}) {op} {ph}::text)", coll.sql())
            }
            Pred::Member { field, who } => {
                if who.is_empty() {
                    return Err("an empty id is a member of no list".into());
                }
                if mutant(M::MemberAsSubstring) {
                    let e = layout.field(alias, Slot::Raw, field)?;
                    let ph = p.push(Param::Text(format!("%{who}%")));
                    return Ok(format!("({e} LIKE {ph}::text)"));
                }
                let e = layout.field(alias, Slot::Members, field)?;
                let ph = p.push(Param::Text(who.clone()));
                format!("({e} @> ARRAY[{ph}::text])")
            }
            Pred::Parent {
                via,
                model: parent,
                pred,
            } => {
                let next = depth + 1;
                if next > MAX_PARENT_DEPTH {
                    return Err(format!(
                        "a row rule may follow at most {MAX_PARENT_DEPTH} parents"
                    ));
                }
                let pa = alias_at(next);
                let player = self.layouts.of(parent);
                let fk = layout.field(alias, Slot::Raw, via)?;
                let inner = self.pred(pred, &pa, next, parent, p)?;
                let join = if mutant(M::ParentAnyRecord) {
                    String::new()
                } else {
                    format!(" AND {}", player.id_matches(&pa, &fk)?)
                };
                format!(
                    "EXISTS (SELECT 1 FROM {} WHERE {}{join} AND {fk} <> '' AND {inner})",
                    player.from(&pa)?,
                    player.model(&pa, parent)?,
                )
            }
            Pred::At(j, inner) => {
                let (a, m) = self.at(*j)?;
                self.pred(inner, &a, 0, m, p)?
            }
            Pred::Not(inner) => format!("(NOT {})", self.pred(inner, alias, depth, model, p)?),
        })
    }

    /// A child aggregate as a correlated subquery over the records of `child` that name the
    /// record `model` at `alias` and meet the caller's rule of `child`, which is in the subquery.
    /// Each side is read in its own layout (a typed model may have a document child and the
    /// reverse).
    fn child(&self, c: &ChildAgg, alias: &str, model: &Ident, p: &mut Params) -> Result<String> {
        // `c1` cannot meet an alias of a join (`j1`) or of a parent (`p1`).
        let ca = "c1";
        let (clayout, layout) = (self.layouts.of(&c.child), self.layouts.of(model));
        let fk = clayout.field(ca, Slot::Raw, &c.via)?;
        let rule = if mutant(M::ChildRuleDropped) {
            "TRUE".to_string()
        } else {
            self.pred(&c.rule, ca, 0, &c.child, p)?
        };
        let filter = self.pred(&c.filter, ca, 0, &c.child, p)?;
        let from = format!(
            "FROM {} WHERE {} AND {} AND {rule} AND {filter}",
            clayout.from(ca)?,
            clayout.model(ca, &c.child)?,
            layout.id_matches(alias, &fk)?
        );
        let slot = |f: &Option<Ident>| -> Result<String> {
            let f = f
                .as_ref()
                .ok_or_else(|| "a sum, minimum or maximum of children needs a field".to_string())?;
            clayout.field(ca, Slot::Int, f)
        };
        Ok(match c.func {
            ChildFn::Count => format!("(SELECT count(*) {from})"),
            ChildFn::Sum => {
                // The sum is a whole number, or empty when it leaves 64 bits; a sum of no child
                // is empty too, as PostgreSQL's `sum` is (Q195, the owner's ruling of 2026-12-02).
                let total = if mutant(M::ChildSumNullIsZero) {
                    format!("coalesce(sum({}), 0)", slot(&c.field)?)
                } else {
                    format!("sum({})", slot(&c.field)?)
                };
                format!(
                    "(SELECT CASE WHEN t.s BETWEEN -9223372036854775808 AND 9223372036854775807 \
                     THEN t.s::int8 END FROM (SELECT {total} AS s {from}) t)"
                )
            }
            ChildFn::Min => format!("(SELECT min({}) {from})", slot(&c.field)?),
            ChildFn::Max => format!("(SELECT max({}) {from})", slot(&c.field)?),
        })
    }

    /// The `LEFT JOIN`s of the spec, in order, and the conditions that the mutant of the rule in
    /// the `WHERE` moves there.
    fn joins(&self, root: &Ident, p: &mut Params) -> Result<(String, Vec<String>)> {
        let joins = self.joins;
        if joins.len() > MAX_JOINS {
            return Err(format!("a statement joins at most {MAX_JOINS} records"));
        }
        let mut sql = String::new();
        let mut wheres = Vec::new();
        let mut hops: Vec<usize> = Vec::new();
        for (i, j) in joins.iter().enumerate() {
            let ja = join_alias(i);
            // The record a join starts from may be in another layout than the one it reaches.
            let (from, from_model, depth) = match j.from {
                None => (alias_at(0), root, 1),
                Some(k) if usize::from(k) < i => (
                    join_alias(usize::from(k)),
                    &joins[usize::from(k)].model,
                    hops[usize::from(k)] + 1,
                ),
                Some(_) => return Err("a join starts from a join that comes before it".into()),
            };
            if depth > MAX_JOIN_HOPS {
                return Err(format!("a join follows at most {MAX_JOIN_HOPS} references"));
            }
            hops.push(depth);
            let jlayout = self.layouts.of(&j.model);
            let fk = self
                .layouts
                .of(from_model)
                .field(&from, Slot::Raw, &j.via)?;
            let rule = self.pred(&j.rule, &ja, 0, &j.model, p)?;
            let (kind, on_rule) = if mutant(M::JoinInner) {
                ("JOIN", format!(" AND {rule}"))
            } else if mutant(M::JoinRuleInWhere) {
                wheres.push(rule);
                ("LEFT JOIN", String::new())
            } else if mutant(M::JoinRuleDropped) {
                ("LEFT JOIN", String::new())
            } else {
                ("LEFT JOIN", format!(" AND {rule}"))
            };
            sql.push_str(&format!(
                " {kind} {} ON {} AND {} AND {fk} <> ''{on_rule}",
                jlayout.from(&ja)?,
                jlayout.model(&ja, &j.model)?,
                jlayout.id_matches(&ja, &fk)?,
            ));
        }
        Ok((sql, wheres))
    }

    fn order_col(
        &self,
        col: &OrderCol,
        alias: &str,
        model: &Ident,
        p: &mut Params,
    ) -> Result<String> {
        Ok(match col {
            OrderCol::Col(c) => self.col(c, alias, model, p)?,
            OrderCol::Text { field, tag } => {
                let raw = self.layouts.of(model).field(alias, Slot::Raw, field)?;
                if mutant(M::TextOrderBytewise) {
                    format!("({raw} COLLATE \"C\")")
                } else {
                    format!("({raw} COLLATE {})", tag.collation())
                }
            }
            OrderCol::At(j, inner) => {
                let (a, m) = self.at(*j)?;
                self.order_col(inner, &a, m, p)?
            }
        })
    }

    fn order(
        &self,
        order: &[OrderKey],
        model: &Ident,
        id_order: bool,
        p: &mut Params,
    ) -> Result<String> {
        let alias = alias_at(0);
        let layout = self.layouts.of(model);
        if order.is_empty() {
            if id_order {
                return Ok(format!("ORDER BY {} ASC", layout.id_cmp(&alias)?));
            }
            return Ok(format!("ORDER BY {}", layout.insertion(&alias)?));
        }
        let mut keys = Vec::new();
        let mut last_desc = false;
        for k in order {
            let e = self.order_col(&k.col, &alias, model, p)?;
            let dir = if k.desc { "DESC" } else { "ASC" };
            let nulls = if k.nulls_first != mutant(M::NullsFlipped) {
                "NULLS FIRST"
            } else {
                "NULLS LAST"
            };
            keys.push(format!("{e} {dir} {nulls}"));
            last_desc = k.desc;
        }
        let tie = if last_desc && mutant(M::TieFollowsDirection) {
            "DESC"
        } else {
            "ASC"
        };
        keys.push(format!("{} {tie}", layout.id_cmp(&alias)?));
        Ok(format!("ORDER BY {}", keys.join(", ")))
    }
}

/// The `WHERE` of a spec over the root alias `r`, its parameters starting at `$1`.
fn filter(layouts: &dyn Layouts, spec: &QuerySpec, p: &mut Params) -> Result<String> {
    let em = Emitter {
        layouts,
        joins: &spec.joins,
    };
    let layout = layouts.of(&spec.model);
    let alias = alias_at(0);
    let (joins, moved) = em.joins(&spec.model, p)?;
    let pred = em.pred(&spec.filter, &alias, 0, &spec.model, p)?;
    let extra: String = moved.iter().map(|m| format!(" AND {m}")).collect();
    Ok(format!(
        "FROM {}{joins} WHERE {} AND {pred}{extra}",
        layout.from(&alias)?,
        layout.model(&alias, &spec.model)?
    ))
}

fn as_i64(n: u64) -> Result<i64> {
    i64::try_from(n).map_err(|_| "a limit or offset is too large".to_string())
}

/// The statements of `spec`.
pub(crate) fn emit(spec: &QuerySpec, layouts: &dyn Layouts) -> Result<Emitted> {
    let layout = layouts.of(&spec.model);
    if spec.after.is_some() {
        return Err(
            "a spec with `after` is answered as its arms (keyset::arms), one statement each".into(),
        );
    }
    let mut p = Params(Vec::new());
    let from_where = filter(layouts, spec, &mut p)?;
    let filter_params = p.0.len();
    let em = Emitter {
        layouts,
        joins: &spec.joins,
    };
    let order = em.order(&spec.order, &spec.model, spec.id_order, &mut p)?;
    let fetch = match (spec.limit, spec.cap) {
        (Some(l), Some(c)) => Some(l.min(c.saturating_add(1))),
        (Some(l), None) => Some(l),
        (None, Some(c)) => Some(c.saturating_add(1)),
        (None, None) => None,
    };
    let offset = if mutant(M::OffsetOffByOne) {
        spec.offset + 1
    } else {
        spec.offset
    };
    let lim = p.push(Param::OptInt(fetch.map(as_i64).transpose()?));
    let off = p.push(Param::Int(as_i64(offset)?));
    let alias = alias_at(0);
    let rows = Statement {
        sql: format!(
            "SELECT {} {from_where} {order} LIMIT {lim}::int8 OFFSET {off}::int8",
            layout.select(&alias)?
        ),
        params: p.0.clone(),
    };
    let count_params = p.0[..filter_params].to_vec();
    let count = match spec.total {
        Total::Skip => None,
        Total::Exact => Some(Statement {
            sql: format!("SELECT count(*) {from_where}"),
            params: count_params,
        }),
        Total::Capped(n) => {
            // The bound is a parameter too, so the text does not depend on it.
            let mut params = count_params;
            params.push(Param::Int(as_i64(n.saturating_add(1))?));
            Some(Statement {
                sql: format!(
                    "SELECT count(*) FROM (SELECT 1 {from_where} LIMIT ${}::int8) c",
                    params.len()
                ),
                params,
            })
        }
        Total::Estimate => None,
    };
    let estimate = match spec.total {
        Total::Capped(_) | Total::Estimate => Some(Statement {
            sql: format!("EXPLAIN (FORMAT JSON) SELECT 1 {from_where}"),
            params: p.0[..filter_params].to_vec(),
        }),
        _ => None,
    };
    Ok(Emitted {
        rows,
        count,
        fetch,
        estimate,
    })
}

/// The statement of a streaming read of every record that meets the filter of `spec`, in
/// insertion order (order, paging and total of the spec are not used).
pub(crate) fn emit_scan(spec: &QuerySpec, layouts: &dyn Layouts) -> Result<Statement> {
    let layout = layouts.of(&spec.model);
    let mut p = Params(Vec::new());
    let from_where = filter(layouts, spec, &mut p)?;
    let alias = alias_at(0);
    Ok(Statement {
        sql: format!(
            "SELECT {} {from_where} ORDER BY {}",
            layout.select(&alias)?,
            layout.insertion(&alias)?
        ),
        params: p.0,
    })
}

// ---- aggregates (D105) --------------------------------------------------------------------

/// The type of one column of an aggregate statement's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Out {
    Int,
    Bool,
    Text,
}

/// The statement of an [`AggSpec`] and the types of its columns: the keys, then the count of the
/// group, then the measures, then the total of all groups.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AggEmitted {
    pub stmt: Statement,
    pub keys: Vec<Out>,
    pub measures: Vec<Out>,
    /// The zones that the statement binds, for the check that the database knows them.
    pub zones: Vec<String>,
}

/// The index of the period of `unit` that holds the date `day` (a `date` expression), which is
/// `obop_values::wide::bucket_of_days`: the day count, the Monday's week number, the astronomical
/// year times 12 plus the month, times 4 plus the quarter, or the year (1 BC is year 0). `test`
/// is the expression whose value says `infinity`, `-infinity` or NULL, the column itself.
/// Only integers and `extract` are used, so no date near either end of the range of `date` can
/// fall outside the range of a `timestamp`.
fn wide_bucket(test: &str, day: &str, unit: BucketUnit) -> String {
    let y = format!("extract(year FROM {day})::int8");
    let astro = format!("(CASE WHEN {y} < 0 THEN {y} + 1 ELSE {y} END)");
    let m = format!("extract(month FROM {day})::int8");
    let days = format!("({day} - DATE '1970-01-01')::int8");
    let idx = match unit {
        BucketUnit::Day => days,
        BucketUnit::Week | BucketUnit::IsoWeek => {
            format!("floor((({days} + 3)::numeric) / 7)::int8")
        }
        BucketUnit::Month => format!("({astro} * 12 + {m} - 1)"),
        BucketUnit::Quarter => format!("({astro} * 4 + ({m} - 1) / 3)"),
        BucketUnit::Year => astro,
    };
    format!(
        "(CASE WHEN ({test}) IS NULL THEN NULL          WHEN ({test}) = 'infinity' THEN {WIDE_INF}::int8          WHEN ({test}) = '-infinity' THEN -{WIDE_INF}::int8          ELSE {idx} END)"
    )
}

impl Emitter<'_> {
    /// The inner expression of a key, its outer expression over the key's column `k`, and its type.
    fn agg_key(
        &self,
        key: &AggKey,
        alias: &str,
        model: &Ident,
        k: &str,
        p: &mut Params,
        zones: &mut Vec<String>,
    ) -> Result<(String, String, Out)> {
        let quarter_as_month =
            |unit: BucketUnit| mutant(M::AggQuarterIsMonth) && unit == BucketUnit::Quarter;
        let unit_of = |unit: BucketUnit| {
            if quarter_as_month(unit) {
                BucketUnit::Month
            } else {
                unit
            }
        };
        Ok(match key {
            AggKey::At(j, inner) => {
                let (a, m) = self.at(*j)?;
                self.agg_key(inner, &a, m, k, p, zones)?
            }
            AggKey::Col(col) => {
                let ty = col_ty(col)?;
                let e = self.col(col, alias, model, p)?;
                match (peel(col), ty) {
                    (Col::SelPos { .. }, _) => (e, format!("{k}::int8"), Out::Int),
                    (_, Ty::Int) => (e, k.to_string(), Out::Int),
                    (_, Ty::Bool) => (e, k.to_string(), Out::Bool),
                    (_, Ty::Dec) => {
                        let written = if mutant(M::AggKeyScaleLost) {
                            format!("{k}::text")
                        } else {
                            format!("coalesce(round({k}, max(scale({k}))), {k})::text")
                        };
                        (e, written, Out::Text)
                    }
                    (_, Ty::Text) => (e, self.layouts.of(model).out_text(col, k), Out::Text),
                }
            }
            AggKey::DateBucket { field, unit } if self.layouts.of(model).wide_dates() => {
                let unit = unit_of(*unit);
                let d = self.layouts.of(model).field(alias, Slot::Date, field)?;
                (wide_bucket(&d, &d, unit), format!("{k}::int8"), Out::Int)
            }
            AggKey::InstantBucket { field, unit, zone } if self.layouts.of(model).wide_dates() => {
                let unit = unit_of(*unit);
                let i = self.layouts.of(model).field(alias, Slot::Instant, field)?;
                let z = if mutant(M::AggZoneDropped) {
                    "UTC".to_string()
                } else {
                    zone.clone()
                };
                zones.push(zone.clone());
                let z1 = p.push(Param::Text(z));
                // The local date of the instant, which PostgreSQL refuses (`timestamp out of
                // range`) for an instant within a day of either end of its range in a zone that
                // moves the clock out of it; the in-memory evaluator refuses the same.
                let local = format!("(({i}) AT TIME ZONE {z1}::text)::date");
                (
                    wide_bucket(&i, &local, unit),
                    format!("{k}::int8"),
                    Out::Int,
                )
            }
            AggKey::DateBucket { field, unit } => {
                let unit = unit_of(*unit);
                let d = self.layouts.of(model).field(alias, Slot::Date, field)?;
                let ts = format!("date_trunc('{}', ({d})::date::timestamp)", unit.trunc());
                (
                    format!("(to_char({ts}, '{}') COLLATE \"C\")", unit.form()),
                    k.to_string(),
                    Out::Text,
                )
            }
            AggKey::InstantBucket { field, unit, zone } => {
                let unit = unit_of(*unit);
                let i = self.layouts.of(model).field(alias, Slot::Instant, field)?;
                let z = if mutant(M::AggZoneDropped) {
                    "UTC".to_string()
                } else {
                    zone.clone()
                };
                zones.push(zone.clone());
                let z1 = p.push(Param::Text(z.clone()));
                let z2 = p.push(Param::Text(z));
                let ts = format!(
                    "date_trunc('{}', ({i})::timestamptz, {z1}::text) AT TIME ZONE {z2}::text",
                    unit.trunc()
                );
                (
                    format!("(to_char({ts}, '{}') COLLATE \"C\")", unit.form()),
                    k.to_string(),
                    Out::Text,
                )
            }
        })
    }

    /// The column itself and the model it is a column of: `col` under the joins that read it.
    fn home<'c>(&'c self, col: &'c Col, model: &'c Ident) -> Result<(&'c Col, &'c Ident)> {
        match col {
            Col::At(j, inner) => {
                let (_, m) = self.at(*j)?;
                self.home(inner, m)
            }
            c => Ok((c, model)),
        }
    }

    /// The outer expressions of a measure over its column `m`, and their types.
    fn agg_measure<'s>(
        &self,
        measure: &'s AggMeasure,
        model: &Ident,
        m: &str,
        p: &mut Params,
    ) -> Result<(&'s Col, Vec<(String, Out)>)> {
        let all = mutant(M::AggCountFieldAsAll);
        Ok(match measure {
            AggMeasure::CountOf(c) => (
                c,
                vec![(
                    if all {
                        "count(*)".to_string()
                    } else {
                        format!("count({m})")
                    },
                    Out::Int,
                )],
            ),
            AggMeasure::Sum(c) => {
                let sum = format!("sum({m})");
                let e = if mutant(M::AggSumNullIsZero) {
                    format!("coalesce({sum}, 0)::text")
                } else {
                    format!("{sum}::text")
                };
                (c, vec![(e, Out::Text)])
            }
            AggMeasure::Avg(c, form) => {
                let avg = format!("avg({m})");
                let outs = match form {
                    AvgForm::Natural => vec![(format!("{avg}::text"), Out::Text)],
                    AvgForm::Round(s) | AvgForm::Trunc(s) => {
                        let ph = p.push(Param::Int(i64::from(*s)));
                        let f = if matches!(form, AvgForm::Round(_)) && !mutant(M::AggAvgTruncates)
                        {
                            "round"
                        } else {
                            "trunc"
                        };
                        vec![(format!("{f}({avg}, ({ph}::int8)::int4)::text"), Out::Text)]
                    }
                    AvgForm::Parts => vec![
                        (format!("sum({m})::text"), Out::Text),
                        (format!("count({m})"), Out::Int),
                    ],
                };
                (c, outs)
            }
            AggMeasure::Min(c) | AggMeasure::Max(c) => {
                let max = matches!(measure, AggMeasure::Max(_));
                let f = if max { "max" } else { "min" };
                let out = match (peel(c), col_ty(c)?) {
                    (Col::SelPos { .. }, _) => (format!("{f}({m})::int8"), Out::Int),
                    (_, Ty::Int) => (format!("{f}({m})"), Out::Int),
                    (_, Ty::Bool) => {
                        return Err("min and max of a boolean are not asked for".to_string());
                    }
                    // PostgreSQL's plain `min` and `max`: the value keeps its own scale (Q180,
                    // the owner's ruling of 2026-12-02). Of equal numerics that differ in
                    // spelling (1.5 and 1.50) PostgreSQL returns one of them, and which one is
                    // its own business.
                    (_, Ty::Dec) => (format!("{f}({m})::text"), Out::Text),
                    (_, Ty::Text) => {
                        // The column may be read on a joined record, in that model's layout.
                        let (inner, home) = self.home(c, model)?;
                        (
                            self.layouts.of(home).out_text(inner, &format!("{f}({m})")),
                            Out::Text,
                        )
                    }
                };
                (c, vec![out])
            }
        })
    }
}

/// The statement of a grouped read.
pub(crate) fn emit_aggregate(spec: &AggSpec, layouts: &dyn Layouts) -> Result<AggEmitted> {
    if spec.query.after.is_some() {
        return Err("keyset paging (D78) is not built: a spec with `after` is not answered".into());
    }
    if spec.keys.len() > 8 || spec.measures.len() > 16 {
        return Err("an aggregate has at most 8 keys and 16 measures".into());
    }
    let mut p = Params(Vec::new());
    let from_where = filter(layouts, &spec.query, &mut p)?;
    let em = Emitter {
        layouts,
        joins: &spec.query.joins,
    };
    let model = &spec.query.model;
    let mut inner = Vec::new();
    let mut outer = Vec::new();
    let mut keys = Vec::new();
    let mut zones = Vec::new();
    for (i, key) in spec.keys.iter().enumerate() {
        let k = format!("k{}", i + 1);
        let (e, o, ty) = em.agg_key(key, &alias_at(0), model, &k, &mut p, &mut zones)?;
        inner.push(format!("{e} AS {k}"));
        outer.push(o);
        keys.push(ty);
    }
    outer.push("count(*)".to_string());
    let mut measures = Vec::new();
    for (i, measure) in spec.measures.iter().enumerate() {
        let m = format!("m{}", i + 1);
        let (col, outs) = em.agg_measure(measure, model, &m, &mut p)?;
        let e = em.col(col, &alias_at(0), model, &mut p)?;
        inner.push(format!("{e} AS {m}"));
        for (e, ty) in outs {
            outer.push(e);
            measures.push(ty);
        }
    }
    outer.push("(sum(count(*)) OVER ())::int8".to_string());
    if inner.is_empty() {
        // Nothing but the count: the inner select still needs a column.
        inner.push("1 AS k0".to_string());
    }
    let group = if spec.keys.is_empty() {
        "HAVING count(*) > 0".to_string()
    } else {
        let ks: Vec<String> = (1..=spec.keys.len()).map(|i| format!("k{i}")).collect();
        let nulls = if mutant(M::AggNullsFirst) {
            "NULLS FIRST"
        } else {
            "NULLS LAST"
        };
        let order: Vec<String> = ks.iter().map(|k| format!("{k} ASC {nulls}")).collect();
        format!("GROUP BY {} ORDER BY {}", ks.join(", "), order.join(", "))
    };
    // One more than the cap, so that a group beyond it is seen and refused, never cut.
    let lim = p.push(Param::Int(as_i64(spec.max_groups.saturating_add(1))?));
    let sql = format!(
        "SELECT {} FROM (SELECT {} {from_where}) s {group} LIMIT {lim}::int8",
        outer.join(", "),
        inner.join(", ")
    );
    Ok(AggEmitted {
        stmt: Statement { sql, params: p.0 },
        keys,
        measures,
        zones,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::{CollName, CollTag, keyset};

    fn id(s: &str) -> Ident {
        Ident::new(s).unwrap()
    }

    fn spec(filter: Pred) -> QuerySpec {
        let mut s = QuerySpec::new(id("t_thing"));
        s.filter = filter;
        s
    }

    fn field(slot: Slot, f: &str) -> Col {
        Col::Field { slot, field: id(f) }
    }

    fn rows_sql(s: &QuerySpec) -> String {
        emit(s, &DocLayout).unwrap().rows.sql
    }

    /// The uncollated text of `field` on the root alias, as `keyexpr` writes it (its texts are
    /// pinned there; the one-writer lint keeps them out of this file).
    fn raw(field: &str) -> String {
        keyexpr::field_expr(Slot::Raw, field, Some("r")).unwrap()
    }

    #[test]
    fn emit_golden_every_record_in_insertion_order() {
        let e = emit(&spec(Pred::True), &DocLayout).unwrap();
        assert_eq!(
            e.rows.sql,
            "SELECT r.id, r.data FROM obop_record r WHERE r.model = 't_thing' AND TRUE \
             ORDER BY r.seq LIMIT $1::int8 OFFSET $2::int8"
        );
        assert_eq!(e.rows.params, [Param::OptInt(None), Param::Int(0)]);
        let c = e.count.unwrap();
        assert_eq!(
            c.sql,
            "SELECT count(*) FROM obop_record r WHERE r.model = 't_thing' AND TRUE"
        );
        assert!(c.params.is_empty());
    }

    #[test]
    fn emit_golden_each_comparison() {
        let raw_name = raw("name");
        let s = |op, val| {
            spec(Pred::Cmp {
                col: field(Slot::Str, "name"),
                op,
                val,
            })
        };
        let str_name = format!("({raw_name} COLLATE \"C\")");
        for (op, sql) in [
            (CmpOp::Eq, "="),
            (CmpOp::Ne, "IS DISTINCT FROM"),
            (CmpOp::Gt, ">"),
            (CmpOp::Gte, ">="),
            (CmpOp::Lt, "<"),
            (CmpOp::Lte, "<="),
        ] {
            let text = rows_sql(&s(op, Val::Text("x".into())));
            assert!(
                text.contains(&format!("AND ({str_name} {sql} $1::text) ORDER BY")),
                "{text}"
            );
        }
        // Each value type has its own cast.
        let typed = |slot, val| {
            rows_sql(&spec(Pred::Cmp {
                col: field(slot, "n"),
                op: CmpOp::Eq,
                val,
            }))
        };
        assert!(typed(Slot::Int, Val::Int(5)).contains(" = $1::int8)"));
        assert!(typed(Slot::Bool, Val::Bool(true)).contains(" = $1::bool)"));
        assert!(typed(Slot::Dec, Val::Dec("1.5".into())).contains(" = ($1::text)::numeric)"));
        assert!(typed(Slot::Date, Val::Text("2026-01-01".into())).contains(" = $1::text)"));
        // The id compares in byte order, the select by option position.
        let i = rows_sql(&spec(Pred::Cmp {
            col: Col::Id,
            op: CmpOp::Gt,
            val: Val::Text("a".into()),
        }));
        assert!(i.contains("AND ((r.id COLLATE \"C\") > $1::text)"), "{i}");
        let e = emit(
            &spec(Pred::Cmp {
                col: Col::SelPos {
                    field: id("state"),
                    options: vec!["open".into(), "done".into()],
                },
                op: CmpOp::Lt,
                val: Val::Int(2),
            }),
            &DocLayout,
        )
        .unwrap();
        assert!(
            e.rows.sql.contains(&format!(
                "(array_position($1::text[], {}) < $2::int8)",
                raw("state")
            )),
            "{}",
            e.rows.sql
        );
        assert_eq!(
            e.rows.params[..2],
            [
                Param::Texts(vec!["open".into(), "done".into()]),
                Param::Int(2)
            ]
        );
    }

    #[test]
    fn emit_golden_in_null_contains_and_member() {
        let raw_name = raw("name");
        let i = emit(
            &spec(Pred::In {
                col: field(Slot::Int, "n"),
                vals: Vals::Int(vec![1, 2, 3]),
            }),
            &DocLayout,
        )
        .unwrap();
        assert!(i.rows.sql.contains(" = ANY($1::int8[]))"), "{}", i.rows.sql);
        assert_eq!(i.rows.params[0], Param::Ints(vec![1, 2, 3]));
        let d = rows_sql(&spec(Pred::In {
            col: field(Slot::Dec, "n"),
            vals: Vals::Dec(vec!["1".into()]),
        }));
        assert!(d.contains(" = ANY(($1::text[])::numeric[]))"), "{d}");
        let n = rows_sql(&spec(Pred::IsNull {
            col: field(Slot::Date, "due"),
            null: true,
        }));
        assert!(n.contains(" IS NULL) ORDER BY"), "{n}");
        let n = rows_sql(&spec(Pred::IsNull {
            col: field(Slot::Date, "due"),
            null: false,
        }));
        assert!(n.contains(" IS NOT NULL) ORDER BY"), "{n}");
        let c = emit(
            &spec(Pred::Contains {
                field: id("name"),
                needle: "50%_off".into(),
            }),
            &DocLayout,
        )
        .unwrap();
        assert!(
            c.rows.sql.contains(&format!(
                "AND (lower({raw_name} COLLATE \"und-x-icu\") LIKE $1::text)"
            )),
            "{}",
            c.rows.sql
        );
        assert_eq!(c.rows.params[0], Param::Text("%50\\%\\_off%".into()));
        let m = emit(
            &spec(Pred::Member {
                field: id("members"),
                who: "ann".into(),
            }),
            &DocLayout,
        )
        .unwrap();
        assert!(
            m.rows.sql.contains(") @> ARRAY[$1::text])"),
            "{}",
            m.rows.sql
        );
        assert!(
            emit(
                &spec(Pred::Member {
                    field: id("members"),
                    who: String::new(),
                }),
                &DocLayout
            )
            .is_err(),
            "an empty id is in no list"
        );
    }

    #[test]
    fn emit_golden_parents_nest_up_to_four() {
        let own = |f: &str| Pred::Cmp {
            col: field(Slot::Str, f),
            op: CmpOp::Eq,
            val: Val::Text("ann".into()),
        };
        let mut p = own("owner");
        for _ in 0..4 {
            p = Pred::or(vec![
                own("owner"),
                Pred::Parent {
                    via: id("parent_id"),
                    model: id("t_node"),
                    pred: Box::new(p),
                },
            ]);
        }
        let sql = rows_sql(&spec(p.clone()));
        assert!(
            sql.contains(&format!(
                "EXISTS (SELECT 1 FROM obop_record p1 WHERE p1.model = 't_node' AND p1.id = {up} AND {up} <> '' AND ",
                up = raw("parent_id")
            )),
            "{sql}"
        );
        assert!(sql.contains("FROM obop_record p4 WHERE p4.model = 't_node'"));
        assert!(!sql.contains(" p5"));
        // A fifth parent is refused.
        let five = Pred::Parent {
            via: id("parent_id"),
            model: id("t_node"),
            pred: Box::new(p),
        };
        assert!(emit(&spec(five), &DocLayout).is_err());
    }

    #[test]
    fn emit_golden_order_keys() {
        let raw_name = raw("name");
        let int_n = keyexpr::field_expr(Slot::Int, "n", Some("r")).unwrap();
        let mut s = spec(Pred::True);
        s.order = vec![
            OrderKey {
                col: OrderCol::Text {
                    field: id("name"),
                    tag: CollTag::Sv,
                },
                desc: true,
                nulls_first: false,
            },
            OrderKey {
                col: OrderCol::Col(field(Slot::Int, "n")),
                desc: false,
                nulls_first: false,
            },
        ];
        s.limit = Some(10);
        s.offset = 20;
        let e = emit(&s, &DocLayout).unwrap();
        assert!(
            e.rows.sql.ends_with(&format!(
                "ORDER BY ({raw_name} COLLATE obop_l1_sv) DESC NULLS LAST, {int_n} ASC NULLS LAST, (r.id COLLATE \"C\") ASC LIMIT $1::int8 OFFSET $2::int8"
            )),
            "{}",
            e.rows.sql
        );
        assert_eq!(e.rows.params, [Param::OptInt(Some(10)), Param::Int(20)]);
        // Members, raw and lower text are not order keys.
        for slot in [Slot::Members, Slot::Raw, Slot::Lower] {
            let mut s = spec(Pred::True);
            s.order = vec![OrderKey {
                col: OrderCol::Col(field(slot, "x")),
                desc: false,
                nulls_first: false,
            }];
            assert!(emit(&s, &DocLayout).is_err(), "{slot:?}");
        }
    }

    #[test]
    fn emit_golden_database_text_rules() {
        // Under the database's text rules a text column compares, ranges and orders in the
        // collation the instance names, and `contains` is the database's ILIKE with the needle
        // only escaped.
        let raw_title = raw("title");
        let en = CollName::new("en_US.utf8").unwrap();
        let col = Col::Text {
            field: id("title"),
            coll: en.clone(),
        };
        for (op, sql) in [
            (CmpOp::Eq, "="),
            (CmpOp::Ne, "IS DISTINCT FROM"),
            (CmpOp::Gt, ">"),
            (CmpOp::Lte, "<="),
        ] {
            let text = rows_sql(&spec(Pred::Cmp {
                col: col.clone(),
                op,
                val: Val::Text("M".into()),
            }));
            assert!(
                text.contains(&format!(
                    "AND (({raw_title} COLLATE \"en_US.utf8\") {sql} $1::text) ORDER BY"
                )),
                "{text}"
            );
        }
        let e = emit(
            &spec(Pred::In {
                col: col.clone(),
                vals: Vals::Text(vec!["a".into(), "B".into()]),
            }),
            &DocLayout,
        )
        .unwrap();
        assert!(
            e.rows.sql.contains(&format!(
                "(({raw_title} COLLATE \"en_US.utf8\") = ANY($1::text[]))"
            )),
            "{}",
            e.rows.sql
        );
        let e = emit(
            &spec(Pred::ILike {
                field: id("title"),
                needle: "Ab%_\\".into(),
                coll: en.clone(),
            }),
            &DocLayout,
        )
        .unwrap();
        assert!(
            e.rows.sql.contains(&format!(
                "AND (({raw_title} COLLATE \"en_US.utf8\") ILIKE $1::text) ORDER BY"
            )),
            "{}",
            e.rows.sql
        );
        // Not lower-cased: the database folds both sides.
        assert_eq!(e.rows.params[0], Param::Text("%Ab\\%\\_\\\\%".into()));
        let mut s = spec(Pred::True);
        s.order = vec![OrderKey {
            col: OrderCol::Col(Col::Text {
                field: id("title"),
                coll: CollName::database_default(),
            }),
            desc: true,
            nulls_first: true,
        }];
        // PostgreSQL's place for NULLs: first in a descending key under the database's rules.
        assert!(
            rows_sql(&s).contains(&format!(
                "ORDER BY ({raw_title} COLLATE \"default\") DESC NULLS FIRST, (r.id COLLATE \"C\") ASC"
            )),
            "{}",
            rows_sql(&s)
        );
    }

    #[test]
    fn the_cap_asks_for_one_more_row_and_totals_are_counted_or_capped_or_skipped() {
        let mut s = spec(Pred::True);
        s.cap = Some(100);
        let e = emit(&s, &DocLayout).unwrap();
        assert_eq!(e.fetch, Some(101));
        s.limit = Some(5);
        assert_eq!(emit(&s, &DocLayout).unwrap().fetch, Some(5));
        s.total = Total::Skip;
        assert!(emit(&s, &DocLayout).unwrap().count.is_none());
        s.total = Total::Capped(50_000);
        let c = emit(&s, &DocLayout).unwrap().count.unwrap();
        assert!(c.sql.ends_with("::int8) c"), "{}", c.sql);
        assert_eq!(c.params.last(), Some(&Param::Int(50_001)));
        assert!(!c.sql.contains("50001"));
        assert!(emit(&s, &DocLayout).unwrap().estimate.is_some());
        s.total = Total::Estimate;
        let e = emit(&s, &DocLayout).unwrap();
        assert!(e.count.is_none());
        assert!(
            e.estimate
                .unwrap()
                .sql
                .starts_with("EXPLAIN (FORMAT JSON) SELECT 1 FROM")
        );
        s.total = Total::Exact;
        assert!(emit(&s, &DocLayout).unwrap().estimate.is_none());
        s.after = Some(keyset::Bound {
            keys: vec![],
            id: "x".into(),
        });
        assert!(
            emit(&s, &DocLayout).is_err(),
            "the arms are made before emitting"
        );
    }

    #[test]
    fn a_value_of_the_wrong_type_or_a_bad_decimal_is_refused() {
        for (col, val) in [
            (field(Slot::Int, "n"), Val::Text("1".into())),
            (field(Slot::Str, "n"), Val::Int(1)),
            (field(Slot::Bool, "n"), Val::Int(1)),
            (Col::Id, Val::Int(1)),
            (field(Slot::Dec, "n"), Val::Dec("1e5".into())),
            (field(Slot::Dec, "n"), Val::Dec("1.".into())),
            (field(Slot::Dec, "n"), Val::Dec("'; DROP".into())),
            (field(Slot::Members, "n"), Val::Text("a".into())),
        ] {
            let s = spec(Pred::Cmp {
                col: col.clone(),
                op: CmpOp::Eq,
                val: val.clone(),
            });
            assert!(emit(&s, &DocLayout).is_err(), "{col:?} {val:?}");
        }
        let s = spec(Pred::In {
            col: field(Slot::Int, "n"),
            vals: Vals::Text(vec![]),
        });
        assert!(emit(&s, &DocLayout).is_err());
    }

    /// One spec of every operator, over the given operands.
    fn every_shape(t: &str, n: i64, list: Vec<String>) -> QuerySpec {
        let mut s = spec(Pred::and(vec![
            Pred::Cmp {
                col: field(Slot::Str, "name"),
                op: CmpOp::Eq,
                val: Val::Text(t.into()),
            },
            Pred::Cmp {
                col: field(Slot::Str, "name"),
                op: CmpOp::Ne,
                val: Val::Text(t.into()),
            },
            Pred::Cmp {
                col: Col::Id,
                op: CmpOp::Gte,
                val: Val::Text(t.into()),
            },
            Pred::Cmp {
                col: field(Slot::Int, "n"),
                op: CmpOp::Lt,
                val: Val::Int(n),
            },
            Pred::In {
                col: field(Slot::Str, "name"),
                vals: Vals::Text(list.clone()),
            },
            Pred::Contains {
                field: id("name"),
                needle: t.into(),
            },
            // The database's text rules.
            Pred::ILike {
                field: id("title"),
                needle: t.into(),
                coll: CollName::new("en_US.utf8").unwrap(),
            },
            Pred::Cmp {
                col: Col::Text {
                    field: id("title"),
                    coll: CollName::database_default(),
                },
                op: CmpOp::Gt,
                val: Val::Text(t.into()),
            },
            Pred::or(vec![
                Pred::Member {
                    field: id("members"),
                    who: format!("{t}x"),
                },
                Pred::Parent {
                    via: id("parent_id"),
                    model: id("t_parent"),
                    pred: Box::new(Pred::Cmp {
                        col: field(Slot::Str, "owner"),
                        op: CmpOp::Eq,
                        val: Val::Text(t.into()),
                    }),
                },
            ]),
            Pred::Cmp {
                col: Col::SelPos {
                    field: id("state"),
                    options: list,
                },
                op: CmpOp::Eq,
                val: Val::Int(n),
            },
        ]));
        s.order = vec![
            OrderKey {
                col: OrderCol::Text {
                    field: id("name"),
                    tag: CollTag::De,
                },
                desc: n % 2 == 0,
                nulls_first: false,
            },
            OrderKey {
                col: OrderCol::Col(Col::Text {
                    field: id("title"),
                    coll: CollName::database_default(),
                }),
                // Opposite to the first key, so every odd shape (the
                // operand sets below) also emits `DESC NULLS FIRST`.
                desc: n % 2 != 0,
                nulls_first: n % 2 != 0,
            },
        ];
        s.limit = Some(n.unsigned_abs() % 5000 + 1);
        s.offset = n.unsigned_abs() % 1000;
        s
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        fn text(&mut self, max: usize) -> String {
            const HOSTILE: &[&str] = &[
                "'",
                "\"",
                ";",
                "--",
                "/*",
                "*/",
                "$1",
                "$$",
                "\\",
                "%",
                "_",
                "\u{0}x",
                "é",
                "\u{202e}",
                "\u{feff}",
                " OR 1=1",
                "') OR ('1'='1",
                "\n",
                "\r",
                "\t",
                "E'",
                "::text",
                "COLLATE",
                "obop_record",
            ];
            let n = (self.next() as usize) % (max + 1);
            let mut s = String::new();
            for _ in 0..n {
                if self.next().is_multiple_of(3) {
                    s.push_str(HOSTILE[(self.next() as usize) % HOSTILE.len()]);
                } else {
                    s.push(char::from(b'a' + (self.next() % 26) as u8));
                }
            }
            s
        }
    }

    #[test]
    fn sql_text_is_value_independent() {
        let mut r = Rng(76);
        let reference = emit(&every_shape("x", 1, vec!["a".into()]), &DocLayout).unwrap();
        for i in 0..200 {
            // Some operand sets are 1 MB long; lists have 0 to 1,000 entries.
            let t = if i % 50 == 0 {
                "'".repeat(1 << 20)
            } else {
                r.text(40)
            };
            let n = r.next() as i64;
            let list: Vec<String> = (0..(r.next() % 1001)).map(|_| r.text(12)).collect();
            let e = emit(&every_shape(&t, n | 1, list), &DocLayout).unwrap();
            // The direction of the order key is shape: `n | 1` keeps it the same.
            assert_eq!(e.rows.sql, reference.rows.sql, "operand set {i}");
            assert_eq!(
                e.count.as_ref().unwrap().sql,
                reference.count.as_ref().unwrap().sql
            );
        }
    }

    #[test]
    fn no_operand_bytes_in_sql() {
        let mut r = Rng(7_676);
        for _ in 0..200 {
            // A marker that cannot be part of any keyword, name or expression.
            let marker = format!("zq{}qz", r.next());
            let t = format!("{marker}{}", r.text(20));
            let list = vec![format!("{marker}l"), t.clone()];
            let e = emit(&every_shape(&t, 3, list), &DocLayout).unwrap();
            for sql in [&e.rows.sql, &e.count.as_ref().unwrap().sql] {
                assert!(!sql.contains(&marker), "{sql}");
                assert!(!sql.contains('\0'));
            }
        }
    }

    #[test]
    fn count_params_are_a_prefix_of_select_params() {
        let e = emit(
            &every_shape("x", 7, vec!["a".into(), "b".into()]),
            &DocLayout,
        )
        .unwrap();
        let c = e.count.unwrap();
        assert!(!c.params.is_empty());
        assert_eq!(c.params[..], e.rows.params[..c.params.len()]);
        // The count names no placeholder beyond its parameters.
        let n = c.params.len();
        assert!(c.sql.contains(&format!("${n}")));
        assert!(!c.sql.contains(&format!("${}", n + 1)));
    }

    #[test]
    fn the_scan_reads_in_insertion_order_and_binds_only_the_filter() {
        let s = every_shape("x", 7, vec!["a".into()]);
        let scan = emit_scan(&s, &DocLayout).unwrap();
        let e = emit(&s, &DocLayout).unwrap();
        assert!(scan.sql.ends_with("ORDER BY r.seq"), "{}", scan.sql);
        assert_eq!(scan.params, e.count.unwrap().params);
    }

    #[test]
    fn a_mutant_changes_the_text_only_while_it_is_on() {
        use mutants::set;
        let s = {
            let mut s = spec(Pred::Cmp {
                col: field(Slot::Str, "name"),
                op: CmpOp::Ne,
                val: Val::Text("x".into()),
            });
            s.order = vec![OrderKey {
                col: OrderCol::Col(field(Slot::Int, "n")),
                desc: true,
                nulls_first: false,
            }];
            s
        };
        let plain = rows_sql(&s);
        set(Some(Mutant::NeDropsEmpty));
        let mutated = rows_sql(&s);
        set(None);
        assert_ne!(plain, mutated);
        assert_eq!(plain, rows_sql(&s));
        set(Some(Mutant::NullsFlipped));
        assert!(rows_sql(&s).contains("NULLS FIRST"));
        set(Some(Mutant::TieFollowsDirection));
        assert!(rows_sql(&s).contains("(r.id COLLATE \"C\") DESC"));
        set(None);
    }

    // ---- the typed layout (D104 Decision 15) ----------------------------------------------

    /// `t_thing` typed (text columns, a bigint, an enum-free state as text) and `t_parent` a
    /// document: a typed child that follows a document parent.
    fn typed_layouts() -> crate::pg_typed::PgLayouts {
        use crate::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
        let fields = vec![
            TypedField::new("name", PgType::Text),
            TypedField::new("n", PgType::BigInt),
            TypedField::new("title", PgType::Text),
            TypedField::new("members", PgType::Text),
            TypedField::new("parent_id", PgType::Text),
            TypedField::new("owner", PgType::Text),
            TypedField::new("state", PgType::Text),
        ];
        let spec = TypedSpec::new("t_thing", IdType::Uuid, IdDefault::None, fields, vec![])
            .expect("a typed spec");
        crate::pg_typed::PgLayouts::new(vec![std::sync::Arc::new(spec)])
    }

    #[test]
    fn typed_emit_golden_each_comparison() {
        let layouts = typed_layouts();
        let sql = |p: Pred| emit(&spec(p), &layouts).unwrap().rows.sql;
        let cmp = |col: Col, op, val| Pred::Cmp { col, op, val };
        let eq = sql(cmp(
            field(Slot::Str, "name"),
            CmpOp::Eq,
            Val::Text("x".into()),
        ));
        assert!(
            eq.contains(
                "FROM \"t_thing\" r WHERE TRUE AND ((r.\"name\" COLLATE \"C\") = $1::text)"
            ),
            "{eq}"
        );
        let int = sql(cmp(field(Slot::Int, "n"), CmpOp::Lt, Val::Int(5)));
        assert!(int.contains("((r.\"n\"::bigint) < $1::int8)"), "{int}");
        // The key is a uuid: it compares as its text in byte order, whatever the operand.
        let key = sql(cmp(Col::Id, CmpOp::Gt, Val::Text("x".into())));
        assert!(
            key.contains("(((r.\"id\"::text) COLLATE \"C\") > $1::text)"),
            "{key}"
        );
        // The order of the table is the insertion counter, not a document's `seq`.
        let all = sql(Pred::True);
        assert!(all.contains("ORDER BY r.\"obop_seq\""), "{all}");
        assert!(!all.contains("obop_record"), "{all}");
    }

    #[test]
    fn a_parent_in_the_other_layout_joins_its_own_table_in_sql() {
        let layouts = typed_layouts();
        let s = spec(Pred::Parent {
            via: id("parent_id"),
            model: id("t_parent"),
            pred: Box::new(Pred::Cmp {
                col: field(Slot::Str, "owner"),
                op: CmpOp::Eq,
                val: Val::Text("x".into()),
            }),
        });
        let text = emit(&s, &layouts).unwrap().rows.sql;
        // The child is a typed table, the parent a document: the join reads `obop_record` for the
        // parent only.
        assert!(text.contains("FROM \"t_thing\" r"), "{text}");
        assert!(text.contains("obop_record"), "{text}");
        assert!(text.contains("model = 't_parent'"), "{text}");
    }

    #[test]
    fn typed_sql_text_is_value_independent() {
        let layouts = typed_layouts();
        let mut r = Rng(104);
        let reference = emit(&every_shape("x", 1, vec!["a".into()]), &layouts).unwrap();
        for i in 0..200 {
            let t = if i % 50 == 0 {
                "'".repeat(1 << 20)
            } else {
                r.text(40)
            };
            let n = r.next() as i64;
            let list: Vec<String> = (0..(r.next() % 1001)).map(|_| r.text(12)).collect();
            let e = emit(&every_shape(&t, n | 1, list), &layouts).unwrap();
            assert_eq!(e.rows.sql, reference.rows.sql, "operand set {i}");
            assert_eq!(
                e.count.as_ref().unwrap().sql,
                reference.count.as_ref().unwrap().sql
            );
        }
    }

    // ---- aggregates (D105) ------------------------------------------------------------------

    fn agg_spec(zone: &str, scale: u8, needle: &str) -> AggSpec {
        let q = spec(Pred::Cmp {
            col: field(Slot::Str, "name"),
            op: CmpOp::Eq,
            val: Val::Text(needle.into()),
        });
        let coll = CollName::new("C").unwrap();
        AggSpec::new(
            q,
            vec![
                AggKey::Col(Col::Text {
                    field: id("city"),
                    coll: coll.clone(),
                }),
                AggKey::InstantBucket {
                    field: id("at"),
                    unit: BucketUnit::Quarter,
                    zone: zone.into(),
                },
                AggKey::DateBucket {
                    field: id("due"),
                    unit: BucketUnit::IsoWeek,
                },
            ],
            vec![
                AggMeasure::CountOf(field(Slot::Int, "n")),
                AggMeasure::Sum(field(Slot::Dec, "price")),
                AggMeasure::Avg(field(Slot::Dec, "price"), AvgForm::Round(scale)),
                AggMeasure::Avg(field(Slot::Int, "n"), AvgForm::Parts),
                AggMeasure::Min(field(Slot::Dec, "price")),
                AggMeasure::Max(Col::Text {
                    field: id("city"),
                    coll,
                }),
            ],
        )
    }

    #[test]
    fn aggregate_statement_is_one_group_by_over_a_subselect() {
        let e = emit_aggregate(&agg_spec("Europe/Stockholm", 2, "x"), &DocLayout).unwrap();
        let sql = &e.stmt.sql;
        assert!(sql.starts_with("SELECT "), "{sql}");
        assert!(sql.contains(" FROM (SELECT "), "{sql}");
        assert!(sql.contains(") s GROUP BY k1, k2, k3 ORDER BY k1 ASC NULLS LAST, k2 ASC NULLS LAST, k3 ASC NULLS LAST LIMIT $"), "{sql}");
        // The unit, the label form and the zone: closed constants and bound values.
        assert!(sql.contains("date_trunc('quarter', "), "{sql}");
        assert!(sql.contains("to_char("), "{sql}");
        assert!(sql.contains("'YYYY-\"Q\"Q'"), "{sql}");
        assert!(sql.contains("'IYYY-\"W\"IW'"), "{sql}");
        assert!(sql.contains("AT TIME ZONE $"), "{sql}");
        assert!(!sql.contains("Europe/Stockholm"), "{sql}");
        assert!(
            e.stmt
                .params
                .contains(&Param::Text("Europe/Stockholm".into()))
        );
        // The total comes from the same statement, before the cut.
        assert!(sql.contains("(sum(count(*)) OVER ())::int8"), "{sql}");
        assert_eq!(e.zones, ["Europe/Stockholm"]);
        // Three keys, the count, then the measures: count of, sum, avg, the sum and the count
        // of the third average, min, max, then the total.
        assert_eq!(e.keys, [Out::Text, Out::Text, Out::Text]);
        assert_eq!(
            e.measures,
            [
                Out::Int,
                Out::Text,
                Out::Text,
                Out::Text,
                Out::Int,
                Out::Text,
                Out::Text
            ]
        );
    }

    #[test]
    fn aggregate_without_keys_asks_for_no_group_that_is_empty() {
        let s = AggSpec::new(
            spec(Pred::True),
            vec![],
            vec![AggMeasure::Sum(field(Slot::Int, "n"))],
        );
        let sql = emit_aggregate(&s, &DocLayout).unwrap().stmt.sql;
        assert!(sql.contains(") s HAVING count(*) > 0 LIMIT $"), "{sql}");
        assert!(!sql.contains("GROUP BY"), "{sql}");
        let none = AggSpec::new(spec(Pred::True), vec![], vec![]);
        assert!(emit_aggregate(&none, &DocLayout).is_ok());
    }

    #[test]
    fn aggregate_sql_text_is_value_independent() {
        let mut r = Rng(105);
        let reference = emit_aggregate(&agg_spec("Europe/Stockholm", 2, "x"), &DocLayout).unwrap();
        for i in 0..100 {
            let needle = if i % 25 == 0 {
                "'".repeat(1 << 16)
            } else {
                r.text(40)
            };
            let zone = r.text(30);
            let e = emit_aggregate(&agg_spec(&zone, (r.next() % 13) as u8, &needle), &DocLayout)
                .unwrap();
            assert_eq!(e.stmt.sql, reference.stmt.sql, "operand set {i}");
        }
    }

    #[test]
    fn typed_no_operand_bytes_in_sql() {
        let layouts = typed_layouts();
        let mut r = Rng(10_404);
        for _ in 0..200 {
            let marker = format!("zq{}qz", r.next());
            let t = format!("{marker}{}", r.text(20));
            let list = vec![format!("{marker}l"), t.clone()];
            let e = emit(&every_shape(&t, 3, list), &layouts).unwrap();
            for sql in [&e.rows.sql, &e.count.as_ref().unwrap().sql] {
                assert!(!sql.contains(&marker), "{sql}");
                assert!(!sql.contains('\0'));
            }
        }
    }

    #[test]
    fn aggregate_names_only_closed_constants() {
        // A hostile zone, scale or needle never reaches the text: they are parameters.
        let hostile = "x'); DROP TABLE obop_record; --";
        let e = emit_aggregate(&agg_spec(hostile, 3, hostile), &DocLayout).unwrap();
        assert!(!e.stmt.sql.contains("DROP"), "{}", e.stmt.sql);
        assert!(e.stmt.params.contains(&Param::Text(hostile.into())));
        // The count of every placeholder is the number of parameters.
        let n = e.stmt.params.len();
        assert!(e.stmt.sql.contains(&format!("${n}")));
        assert!(!e.stmt.sql.contains(&format!("${}", n + 1)));
    }

    #[test]
    fn a_decimal_key_is_written_at_the_largest_scale_of_its_group() {
        let s = AggSpec::new(
            spec(Pred::True),
            vec![AggKey::Col(field(Slot::Dec, "price"))],
            vec![],
        );
        let sql = emit_aggregate(&s, &DocLayout).unwrap().stmt.sql;
        assert!(
            sql.contains("coalesce(round(k1, max(scale(k1))), k1)::text"),
            "{sql}"
        );
        use mutants::set;
        set(Some(Mutant::AggKeyScaleLost));
        let lost = emit_aggregate(&s, &DocLayout).unwrap().stmt.sql;
        set(None);
        assert!(!lost.contains("max(scale(k1))"), "{lost}");
    }

    /// The key `NaN`, `Infinity` and `-Infinity` of a numeric column stays as it is (D105
    /// Decision 4 (a), amended 2026-12-02): they have no scale, so `round(k, max(scale(k)))` alone
    /// would write `null`. The document layout cannot hold them (its decimal slot refuses them),
    /// so the key expression of the statement is run here over a table of numerics.
    #[test]
    fn nan_and_infinities_are_group_keys_unrounded() {
        let s = AggSpec::new(
            spec(Pred::True),
            vec![AggKey::Col(field(Slot::Dec, "price"))],
            vec![],
        );
        let sql = emit_aggregate(&s, &DocLayout).unwrap().stmt.sql;
        let key = sql
            .strip_prefix("SELECT ")
            .and_then(|r| r.split_once(", count(*)"))
            .map(|(k, _)| k.to_string())
            .unwrap();
        let Some(db) = crate::testing::TestDb::new() else {
            return;
        };
        let q = format!(
            "SELECT {key}, count(*) FROM (SELECT v::numeric AS k1 FROM unnest(ARRAY['NaN',              'Infinity', '-Infinity', '1.5', '1.50', '2', 'NaN']) AS v) s GROUP BY k1              ORDER BY k1 ASC NULLS LAST"
        );
        let rows = db.connect().query(&q, &[]).unwrap();
        let got: Vec<(String, i64)> = rows
            .iter()
            .map(|r| (r.get::<_, String>(0), r.get::<_, i64>(1)))
            .collect();
        let want = [
            ("-Infinity", 1),
            ("1.50", 2),
            ("2", 1),
            ("Infinity", 1),
            ("NaN", 2),
        ];
        let want: Vec<(String, i64)> = want.iter().map(|(k, n)| (k.to_string(), *n)).collect();
        assert_eq!(got, want, "{q}");
    }

    #[test]
    fn each_aggregate_mutant_changes_the_text_only_while_it_is_on() {
        use mutants::set;
        let s = agg_spec("Europe/Stockholm", 2, "x");
        let plain = emit_aggregate(&s, &DocLayout).unwrap().stmt;
        assert_eq!(plain, emit_aggregate(&s, &DocLayout).unwrap().stmt);
        let with_count = {
            let mut s = s.clone();
            s.keys = vec![AggKey::Col(field(Slot::Dec, "price"))];
            s
        };
        for m in Mutant::AGGREGATE {
            let target = if m == Mutant::AggKeyScaleLost {
                &with_count
            } else {
                &s
            };
            let base = emit_aggregate(target, &DocLayout).unwrap().stmt;
            set(Some(m));
            let mutated = emit_aggregate(target, &DocLayout).unwrap().stmt;
            set(None);
            let sum_is_zero = m == Mutant::AggSumNullIsZero;
            let _ = sum_is_zero;
            assert_ne!(base, mutated, "{m:?} does not change the statement");
            assert_eq!(base, emit_aggregate(target, &DocLayout).unwrap().stmt);
        }
    }

    // ---- joins and child aggregates (D105 Q8) -----------------------------------------------

    /// `item.owner_id.region`: one join, the target's rule `own` in its `ON`.
    fn joined(rule: Pred) -> QuerySpec {
        let mut s = spec(Pred::At(
            0,
            Box::new(Pred::Cmp {
                col: field(Slot::Str, "region"),
                op: CmpOp::Eq,
                val: Val::Text("north".into()),
            }),
        ));
        s.joins = vec![Join {
            from: None,
            via: id("owner_id"),
            model: id("t_person"),
            rule,
        }];
        s.order = vec![OrderKey {
            col: OrderCol::At(0, Box::new(OrderCol::Col(field(Slot::Str, "region")))),
            desc: false,
            nulls_first: false,
        }];
        s
    }

    fn own(who: &str) -> Pred {
        Pred::Cmp {
            col: field(Slot::Str, "owner"),
            op: CmpOp::Eq,
            val: Val::Text(who.into()),
        }
    }

    #[test]
    fn a_join_is_a_left_join_with_the_targets_rule_in_its_on() {
        let e = emit(&joined(own("ann")), &DocLayout).unwrap();
        let sql = &e.rows.sql;
        let fk = raw("owner_id");
        let on = format!(
            "FROM obop_record r LEFT JOIN obop_record j1 ON j1.model = 't_person' AND j1.id = {fk} AND {fk} <> '' AND "
        );
        assert!(sql.contains(&on), "{sql}");
        // The rule is about the joined record and is in the ON, before the WHERE.
        let (on_part, where_part) = sql.split_once(" WHERE ").unwrap();
        let j1_owner = keyexpr::field_expr(Slot::Str, "owner", Some("j1")).unwrap();
        assert!(on_part.contains(&j1_owner), "{sql}");
        assert!(!where_part.contains(&j1_owner), "{sql}");
        // The condition and the order read the joined record.
        let region = keyexpr::field_expr(Slot::Str, "region", Some("j1")).unwrap();
        assert!(where_part.contains(&format!("({region} = $")), "{sql}");
        assert!(
            where_part.contains(&format!("ORDER BY {region} ASC NULLS LAST")),
            "{sql}"
        );
        // The count has the same joins, with the same parameters as a prefix.
        let c = e.count.unwrap();
        assert!(c.sql.contains(" LEFT JOIN obop_record j1 ON "), "{}", c.sql);
        assert_eq!(c.params[..], e.rows.params[..c.params.len()]);
        // A scan has them too.
        let scan = emit_scan(&joined(own("ann")), &DocLayout).unwrap();
        assert!(
            scan.sql.contains(" LEFT JOIN obop_record j1 ON "),
            "{}",
            scan.sql
        );
    }

    #[test]
    fn joins_chain_up_to_three_and_a_statement_has_at_most_eight() {
        let chain = |n: usize| {
            let mut s = spec(Pred::True);
            for i in 0..n {
                s.joins.push(Join {
                    from: i.checked_sub(1).map(|k| k as u8),
                    via: id("up_id"),
                    model: id("t_node"),
                    rule: Pred::True,
                });
            }
            s
        };
        for n in 1..=3 {
            let sql = rows_sql(&chain(n));
            assert!(
                sql.contains(&format!("LEFT JOIN obop_record j{n} ON ")),
                "{sql}"
            );
            // Each join starts from the one before it.
            if n > 1 {
                let from =
                    keyexpr::field_expr(Slot::Raw, "up_id", Some(&format!("j{}", n - 1))).unwrap();
                assert!(sql.contains(&format!("j{n}.id = {from}")), "{sql}");
            }
        }
        assert!(emit(&chain(4), &DocLayout).is_err(), "a fourth reference");
        // Eight joins from the record itself are allowed, nine are not.
        let flat = |n: usize| {
            let mut s = spec(Pred::True);
            for i in 0..n {
                s.joins.push(Join {
                    from: None,
                    via: id(&format!("r{i}")),
                    model: id("t_node"),
                    rule: Pred::True,
                });
            }
            s
        };
        assert!(emit(&flat(8), &DocLayout).is_ok());
        assert!(emit(&flat(9), &DocLayout).is_err());
        // A join that starts from a later one, and a column of a join that is not there.
        let mut bad = flat(2);
        bad.joins[0].from = Some(1);
        assert!(emit(&bad, &DocLayout).is_err());
        let missing = spec(Pred::At(0, Box::new(Pred::True)));
        assert!(emit(&missing, &DocLayout).is_err());
        let mut col = spec(Pred::Cmp {
            col: Col::At(3, Box::new(Col::Id)),
            op: CmpOp::Eq,
            val: Val::Text("x".into()),
        });
        col.joins = flat(1).joins;
        assert!(emit(&col, &DocLayout).is_err());
    }

    #[test]
    fn a_join_text_is_value_independent() {
        let mut r = Rng(105);
        let a = emit(&joined(own("ann")), &DocLayout).unwrap();
        for _ in 0..100 {
            let who = r.text(30);
            let e = emit(&joined(own(&who)), &DocLayout).unwrap();
            assert_eq!(e.rows.sql, a.rows.sql);
            assert_eq!(e.count.as_ref().unwrap().sql, a.count.as_ref().unwrap().sql);
        }
    }

    #[test]
    fn a_join_mutant_changes_the_text_only_while_it_is_on() {
        use mutants::set;
        let s = joined(own("ann"));
        let plain = rows_sql(&s);
        for m in [
            Mutant::JoinInner,
            Mutant::JoinRuleInWhere,
            Mutant::JoinRuleDropped,
        ] {
            set(Some(m));
            let mutated = rows_sql(&s);
            set(None);
            assert_ne!(plain, mutated, "{m:?}");
            assert_eq!(plain, rows_sql(&s));
        }
        set(Some(Mutant::JoinInner));
        let inner = rows_sql(&s);
        set(Some(Mutant::JoinRuleInWhere));
        let moved = rows_sql(&s);
        set(None);
        assert!(inner.contains(" JOIN obop_record j1 ON ") && !inner.contains(" LEFT JOIN "));
        let (on_part, where_part) = moved.split_once(" WHERE ").unwrap();
        let j1_owner = keyexpr::field_expr(Slot::Str, "owner", Some("j1")).unwrap();
        assert!(
            !on_part.contains(&j1_owner) && where_part.contains(&j1_owner),
            "{moved}"
        );
    }

    fn child(func: ChildFn, field: Option<&str>) -> Col {
        Col::Child(Box::new(ChildAgg {
            func,
            child: id("t_line"),
            via: id("order_id"),
            field: field.map(id),
            rule: own("ann"),
            filter: Pred::True,
        }))
    }

    fn child_cmp(col: Col) -> QuerySpec {
        spec(Pred::Cmp {
            col,
            op: CmpOp::Gte,
            val: Val::Int(2),
        })
    }

    #[test]
    fn a_child_aggregate_is_a_correlated_subquery_with_the_childrens_rule() {
        let via = keyexpr::field_expr(Slot::Raw, "order_id", Some("c1")).unwrap();
        let amount = keyexpr::field_expr(Slot::Int, "amount", Some("c1")).unwrap();
        let rule = keyexpr::field_expr(Slot::Str, "owner", Some("c1")).unwrap();
        let from = format!(
            "FROM obop_record c1 WHERE c1.model = 't_line' AND r.id = {via} AND ({rule} = $1::text) AND TRUE"
        );
        let sql = |col: Col| rows_sql(&child_cmp(col));
        assert!(
            sql(child(ChildFn::Count, None)).contains(&format!("((SELECT count(*) {from}) >= $"))
        );
        assert!(
            sql(child(ChildFn::Min, Some("amount")))
                .contains(&format!("(SELECT min({amount}) {from})"))
        );
        assert!(
            sql(child(ChildFn::Max, Some("amount")))
                .contains(&format!("(SELECT max({amount}) {from})"))
        );
        let sum = sql(child(ChildFn::Sum, Some("amount")));
        assert!(
            sum.contains(&format!("(SELECT sum({amount}) AS s {from}) t)")),
            "{sum}"
        );
        assert!(
            sum.contains("BETWEEN -9223372036854775808 AND 9223372036854775807"),
            "{sum}"
        );
        // A sum needs a field.
        assert!(emit(&child_cmp(child(ChildFn::Sum, None)), &DocLayout).is_err());
        // A child aggregate is a whole number: it does not compare with text.
        let text = spec(Pred::Cmp {
            col: child(ChildFn::Count, None),
            op: CmpOp::Eq,
            val: Val::Text("1".into()),
        });
        assert!(emit(&text, &DocLayout).is_err());
        // On a joined record it counts the children of that record.
        let mut on = spec(Pred::At(
            0,
            Box::new(Pred::Cmp {
                col: child(ChildFn::Count, None),
                op: CmpOp::Eq,
                val: Val::Int(1),
            }),
        ));
        on.joins = vec![Join {
            from: None,
            via: id("p_id"),
            model: id("t_order"),
            rule: Pred::True,
        }];
        let sql = rows_sql(&on);
        assert!(sql.contains("AND j1.id = ("), "{sql}");
    }

    #[test]
    fn a_child_where_is_anded_to_the_rule_and_a_not_negates_it() {
        let amount = keyexpr::field_expr(Slot::Int, "amount", Some("c1")).unwrap();
        let rule = keyexpr::field_expr(Slot::Str, "owner", Some("c1")).unwrap();
        let big = Pred::Cmp {
            col: Col::Field {
                slot: Slot::Int,
                field: id("amount"),
            },
            op: CmpOp::Gt,
            val: Val::Int(3),
        };
        let child = |filter: Pred| {
            Col::Child(Box::new(ChildAgg {
                func: ChildFn::Count,
                child: id("t_line"),
                via: id("order_id"),
                field: None,
                rule: own("ann"),
                filter,
            }))
        };
        let plain = rows_sql(&child_cmp(child(big.clone())));
        assert!(
            plain.contains(&format!(
                "AND ({rule} = $1::text) AND ({amount} > $2::int8)"
            )),
            "{plain}"
        );
        let negated = rows_sql(&child_cmp(child(Pred::Not(Box::new(big)))));
        assert!(
            negated.contains(&format!(
                "AND ({rule} = $1::text) AND (NOT ({amount} > $2::int8))"
            )),
            "{negated}"
        );
        // No `where`: the constant, and the rule still comes first.
        let none = rows_sql(&child_cmp(child(Pred::True)));
        assert!(
            none.contains(&format!("AND ({rule} = $1::text) AND TRUE")),
            "{none}"
        );
    }

    #[test]
    fn a_child_mutant_changes_the_text_only_while_it_is_on() {
        use mutants::set;
        let s = child_cmp(child(ChildFn::Sum, Some("amount")));
        let plain = rows_sql(&s);
        for m in [Mutant::ChildRuleDropped, Mutant::ChildSumNullIsZero] {
            set(Some(m));
            let mutated = rows_sql(&s);
            set(None);
            assert_ne!(plain, mutated, "{m:?}");
            assert_eq!(plain, rows_sql(&s));
        }
    }

    #[test]
    fn an_aggregate_over_a_path_groups_on_the_joined_record() {
        let mut q = spec(Pred::True);
        q.joins = vec![Join {
            from: None,
            via: id("owner_id"),
            model: id("t_person"),
            rule: own("ann"),
        }];
        let s = AggSpec::new(
            q,
            vec![AggKey::At(
                0,
                Box::new(AggKey::Col(field(Slot::Str, "region"))),
            )],
            vec![AggMeasure::Sum(Col::At(
                0,
                Box::new(field(Slot::Int, "pay")),
            ))],
        );
        let sql = emit_aggregate(&s, &DocLayout).unwrap().stmt.sql;
        let region = keyexpr::field_expr(Slot::Str, "region", Some("j1")).unwrap();
        let pay = keyexpr::field_expr(Slot::Int, "pay", Some("j1")).unwrap();
        assert!(sql.contains(&format!("{region} AS k1")), "{sql}");
        assert!(sql.contains(&format!("{pay} AS m1")), "{sql}");
        assert!(sql.contains(" LEFT JOIN obop_record j1 ON "), "{sql}");
    }
}
