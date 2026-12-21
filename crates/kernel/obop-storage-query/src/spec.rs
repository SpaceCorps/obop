//! The query a backend is asked to answer in the database (D76 query pushdown): `QuerySpec`, a
//! small intermediate form that knows no registry, no JSON grammar and no caller.
//!
//! The command layer (`obop-commands`, module `pushdown`) parses a `list` or `search` input with
//! `Query::parse` as before, compiles the caller's row rule, and lowers both into a `QuerySpec`.
//! Storage only turns the spec into SQL (`pg_sql`) and runs it. Everything a spec holds is either
//! a name that was checked to be an identifier ([`Ident`]), a slot of the one expression writer
//! (`keyexpr`), a constant of a closed set (a collation tag, an operator) or a value that is bound
//! as a parameter. A value never becomes part of the statement text.
//!
//! The in-memory evaluator (`Query::apply` with the row rule of `Gate`) stays the definition of
//! the answer: a backend that cannot answer a spec says so (`Ok(None)`) and the caller runs it.

use crate::Fields;
pub use crate::keyexpr::Slot;

/// A name that may be written into a statement: lowercase ASCII letters, digits and `_`, one to 64
/// characters. Model and field names of the registry have that form; anything else is refused
/// before any SQL is written.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Ident(String);

impl Ident {
    pub fn new(name: &str) -> crate::Result<Ident> {
        crate::ident(name).map(|n| Ident(n.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Ident {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The ICU collations of text order (D76 Decision 5): one deterministic collation per language,
/// at primary strength with numeric digit runs, `obop_l1_<tag>`. A closed set: a `lang` whose
/// language is not one of these, or that has a script, a variant or an extension, has no
/// collation in the database and its text order is not pushed down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CollTag {
    Und,
    En,
    De,
    Fr,
    Pl,
    Fi,
    Sv,
    Es,
}

impl CollTag {
    /// Every tag.
    pub const ALL: [CollTag; 8] = [
        CollTag::Und,
        CollTag::En,
        CollTag::De,
        CollTag::Fr,
        CollTag::Pl,
        CollTag::Fi,
        CollTag::Sv,
        CollTag::Es,
    ];

    /// The BCP-47 language subtag.
    pub fn tag(self) -> &'static str {
        match self {
            CollTag::Und => "und",
            CollTag::En => "en",
            CollTag::De => "de",
            CollTag::Fr => "fr",
            CollTag::Pl => "pl",
            CollTag::Fi => "fi",
            CollTag::Sv => "sv",
            CollTag::Es => "es",
        }
    }

    /// The tag of a language subtag, when it is one of the set.
    pub fn of_language(language: &str) -> Option<CollTag> {
        CollTag::ALL.into_iter().find(|t| t.tag() == language)
    }

    /// The name of the collation in the database.
    pub fn collation(self) -> &'static str {
        match self {
            CollTag::Und => "obop_l1_und",
            CollTag::En => "obop_l1_en",
            CollTag::De => "obop_l1_de",
            CollTag::Fr => "obop_l1_fr",
            CollTag::Pl => "obop_l1_pl",
            CollTag::Fi => "obop_l1_fi",
            CollTag::Sv => "obop_l1_sv",
            CollTag::Es => "obop_l1_es",
        }
    }

    /// The ICU locale of the collation: primary strength (`ks-level1`) and numeric digit runs
    /// (`kn`), the options of `obop_commands::collate::TextOrder`.
    pub fn icu_locale(self) -> String {
        format!("{}-u-kn-ks-level1", self.tag())
    }
}

/// A collation of the database that text follows under the database's text rules (D76 Decision
/// 5): `default`, the collation the database was created with, or any collation the server has
/// (`en_US.utf8`, `und-x-icu`, `C`, one an operator made). It is a parameter of the instance
/// (`OBOP_QUERY_COLLATION`), not a constant of obop. The name is written into a statement quoted,
/// so it is checked first: ASCII letters, digits, `_`, `.`, `@` and `-`, one to 63 bytes (the
/// length of a PostgreSQL name).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CollName(String);

impl CollName {
    pub fn new(name: &str) -> crate::Result<CollName> {
        let ok = !name.is_empty()
            && name.len() <= 63
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'@' | b'-'));
        if ok {
            Ok(CollName(name.to_string()))
        } else {
            Err("a collation name is 1 to 63 of the characters A-Z, a-z, 0-9, _, ., @ and -".into())
        }
    }

    /// The database's default collation.
    pub fn database_default() -> CollName {
        CollName("default".into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name as a quoted identifier (`"en_US.utf8"`).
    pub fn sql(&self) -> String {
        format!("\"{}\"", self.0)
    }
}

impl std::fmt::Display for CollName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A column of a record as the database reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Col {
    /// The record id, in byte order.
    Id,
    /// A field read through a slot of `keyexpr` (not `SelPos` and not `Id`, which have their own
    /// forms).
    Field { slot: Slot, field: Ident },
    /// The 1-based position of a select field's value among its options (`NULL` when it is not
    /// one). The options are bound as one parameter.
    SelPos { field: Ident, options: Vec<String> },
    /// A text field as the collation `coll` of the database compares it
    /// (`(raw COLLATE "coll")`): equality, ranges and order are the database's. The column of
    /// text and long text under the database's text rules.
    Text { field: Ident, coll: CollName },
    /// The column `col`, read on the joined record `join` of [`QuerySpec::joins`] (D105 Decision
    /// 6): a field of a record that a reference chain leads to. Empty (`NULL`) when the chain
    /// does not reach a record the caller may see.
    At(u8, Box<Col>),
    /// A child aggregate (D105 Decision 8): the count, sum, minimum or maximum of the records of a
    /// child model that refer to this record, over the children the caller may see. A whole
    /// number.
    Child(Box<ChildAgg>),
}

/// The function of a [`ChildAgg`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildFn {
    /// `count(child)`: every visible child.
    Count,
    /// `sum(child.field)`: a whole number; `NULL` when it does not fit 64 bits, and `NULL` over
    /// no child, as PostgreSQL's `sum` is (Q195, the owner's ruling of 2026-12-02).
    Sum,
    Min,
    Max,
}

/// A child aggregate as a correlated subquery (D105 Decision 8): over the records of `child`
/// whose reference `via` names this record and that meet `rule`, the caller's row rule of
/// `child`, which is in the subquery and never left to the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildAgg {
    pub func: ChildFn,
    pub child: Ident,
    pub via: Ident,
    /// The whole-number field that is summed, minimised or maximised; none for `Count`.
    pub field: Option<Ident>,
    pub rule: Pred,
    /// The `where` of the aggregate, a condition on the child (`Pred::True` for none). It is
    /// never `NULL` (see [`Pred::Not`]) and is ANDed to `rule`.
    pub filter: Pred,
}

/// A join of a read (D105 Decision 6): `LEFT JOIN` of the records of `model` that the reference
/// `via` of the record `from` names, and that meet `rule`. The rule is in the join's `ON`, never in
/// the `WHERE`, so a record the caller may not see is an empty join, not a row that disappears.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Join {
    /// The join this one starts from; `None` is the searched record.
    pub from: Option<u8>,
    pub via: Ident,
    pub model: Ident,
    /// The caller's row rule of `model`, as a condition on the joined record.
    pub rule: Pred,
}

/// At most this many joins in one statement.
pub const MAX_JOINS: usize = 8;
/// At most this many references in one chain.
pub const MAX_JOIN_HOPS: usize = 3;

/// One value to compare a column with. Its variant must be the type of the column's slot: `Text`
/// for `Str`, `Date`, `Instant`, `Id` and [`Col::Text`] (the canonical text, which sorts as the value), `Int` for
/// `Int` and `SelPos` (1-based), `Bool` for `Bool`, `Dec` for `Dec` (a decimal that
/// `obop_values::Decimal` wrote).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Val {
    Text(String),
    Int(i64),
    Bool(bool),
    Dec(String),
}

/// A list of values of one type, for `in`: bound as one array parameter, so the statement text
/// does not depend on the length of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Vals {
    Text(Vec<String>),
    Int(Vec<i64>),
    Bool(Vec<bool>),
    Dec(Vec<String>),
}

/// How a column compares with a value. An empty column (`NULL`) matches none of them except `Ne`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    /// Not equal, where an empty column counts as not equal (`IS DISTINCT FROM`), as the
    /// in-memory evaluator says.
    Ne,
    Gt,
    Gte,
    Lt,
    Lte,
}

/// A condition on a record. A rule and a filter are both one of these, ANDed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pred {
    True,
    False,
    And(Vec<Pred>),
    Or(Vec<Pred>),
    Cmp {
        col: Col,
        op: CmpOp,
        val: Val,
    },
    In {
        col: Col,
        vals: Vals,
    },
    /// `null`: the column is empty; otherwise it is set.
    IsNull {
        col: Col,
        null: bool,
    },
    /// The text field, lower-cased by the server's ICU (`keyexpr::Slot::Lower`), contains `needle`,
    /// which the caller lower-cased with Rust's `to_lowercase`. Needs [`QueryCaps::lower`].
    Contains {
        field: Ident,
        needle: String,
    },
    /// The text field contains `needle` as the database's case rules under `coll` say:
    /// `(raw COLLATE "coll") ILIKE '%needle%'`, with `\`, `%` and `_` of the needle escaped. The
    /// needle is as the caller wrote it: the database folds both sides. The `contains` of the
    /// database's text rules.
    ILike {
        field: Ident,
        needle: String,
        coll: CollName,
    },
    /// The member list in `field` (`keyexpr::Slot::Members`) names `who` (non-empty).
    Member {
        field: Ident,
        who: String,
    },
    /// The record that the non-empty text in `via` names, of the model `model`, exists and meets
    /// `pred` (which is about that record). At most four of these are nested, the hop limit of
    /// the row rules (D58).
    Parent {
        via: Ident,
        model: Ident,
        pred: Box<Pred>,
    },
    /// `pred` about the joined record `join` of [`QuerySpec::joins`] (a field of a record that a
    /// reference chain leads to).
    At(u8, Box<Pred>),
    /// Not `pred`. Only for a `pred` that is never empty (`NULL`) in the database: the `where` of
    /// a child aggregate (D105 Decision 8) is written so, every comparison taking an empty value
    /// as the expression language does. Anything else is three-valued and must not be negated.
    Not(Box<Pred>),
}

impl Pred {
    /// `a AND b`, folding constants.
    pub fn and(parts: Vec<Pred>) -> Pred {
        let mut out = Vec::new();
        for p in parts {
            match p {
                Pred::True => {}
                Pred::False => return Pred::False,
                Pred::And(inner) => out.extend(inner),
                other => out.push(other),
            }
        }
        match out.len() {
            0 => Pred::True,
            1 => out.pop().unwrap_or(Pred::True),
            _ => Pred::And(out),
        }
    }

    /// `a OR b`, folding constants.
    pub fn or(parts: Vec<Pred>) -> Pred {
        let mut out = Vec::new();
        for p in parts {
            match p {
                Pred::False => {}
                Pred::True => return Pred::True,
                Pred::Or(inner) => out.extend(inner),
                other => out.push(other),
            }
        }
        match out.len() {
            0 => Pred::False,
            1 => out.pop().unwrap_or(Pred::False),
            _ => Pred::Or(out),
        }
    }

    /// The fields this condition reads on the record it is about (not those of a parent), by
    /// name, for checks of what a caller may filter on.
    pub fn columns(&self, out: &mut Vec<String>) {
        match self {
            Pred::True | Pred::False => {}
            Pred::And(ps) | Pred::Or(ps) => ps.iter().for_each(|p| p.columns(out)),
            Pred::Cmp { col, .. } | Pred::In { col, .. } | Pred::IsNull { col, .. } => {
                out.push(col_name(col));
            }
            Pred::Contains { field, .. }
            | Pred::ILike { field, .. }
            | Pred::Member { field, .. } => {
                out.push(field.to_string());
            }
            Pred::Parent { via, .. } => out.push(via.to_string()),
            // A field of another record: not a column of this one.
            Pred::At(..) => {}
            Pred::Not(p) => p.columns(out),
        }
    }
}

fn col_name(c: &Col) -> String {
    match c {
        Col::Id => "id".into(),
        Col::Field { field, .. } | Col::SelPos { field, .. } | Col::Text { field, .. } => {
            field.to_string()
        }
        Col::At(_, c) => col_name(c),
        Col::Child(c) => c.child.to_string(),
    }
}

/// What an order key sorts by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrderCol {
    /// A typed column, in its own order (byte order for text slots, the collation's for
    /// [`Col::Text`]).
    Col(Col),
    /// A text field in the order of an ICU collation ([`CollTag`]), which must be in
    /// [`QueryCaps::collations`].
    Text { field: Ident, tag: CollTag },
    /// `col` on the joined record `join` (D105 Decision 6).
    At(u8, Box<OrderCol>),
}

/// One key of the order. `nulls_first` says where the empty values go: under obop's own text
/// rules they sort last in both directions (`false`); under the database's text rules (D76
/// Decision 5) they go where PostgreSQL puts NULLs by default, last for an ascending key and
/// first for a descending one (`nulls_first == desc`). The record id in byte order always ends
/// the order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderKey {
    pub col: OrderCol,
    pub desc: bool,
    pub nulls_first: bool,
}

/// How the number of matching records is reported (D78 Decision 7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Total {
    /// Count them.
    #[default]
    Exact,
    /// Count up to this many; when more match, the planner's estimate (never below the count
    /// reached), flagged by [`Page::total_is_estimate`] (D78).
    Capped(u64),
    /// The planner's estimate only (D78), flagged by [`Page::total_is_estimate`].
    Estimate,
    /// Do not count.
    Skip,
}

/// Where the next page of a keyset pagination starts (D78): [`crate::keyset::Bound`]. A spec that
/// has one is answered as the arms of [`crate::keyset::arms`], one statement each, in one
/// snapshot.
pub mod keyset {
    pub use crate::keyset::*;
}

/// A query for the database: the records of `model` that meet `filter`, in `order` (insertion
/// order when empty), paged by `limit` and `offset`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct QuerySpec {
    pub model: Ident,
    pub filter: Pred,
    pub order: Vec<OrderKey>,
    pub limit: Option<u64>,
    pub offset: u64,
    pub after: Option<keyset::Bound>,
    /// With an empty `order`, order by the record id (byte order) instead of insertion order: the
    /// default order of a call that pages (D78 Decision 7).
    pub id_order: bool,
    pub total: Total,
    /// At most this many rows in all (the candidate cap of D76): when more match, the page says
    /// `overflow` and holds this many. `None` is unbounded.
    pub cap: Option<u64>,
    /// A data exception of the database (SQLSTATE class 22) is an error instead of a fallback
    /// (`OBOP_QUERY_STRICT`, which the tests set).
    pub strict: bool,
    /// The joins of the statement (D105 Decision 6): `Col::At`, `Pred::At`, `OrderCol::At` and
    /// `AggKey::At` name one by its position. At most [`MAX_JOINS`], chains of at most
    /// [`MAX_JOIN_HOPS`].
    pub joins: Vec<Join>,
}

impl QuerySpec {
    /// Every record of `model`, in insertion order, counted.
    pub fn new(model: Ident) -> QuerySpec {
        QuerySpec {
            model,
            filter: Pred::True,
            order: Vec::new(),
            limit: None,
            offset: 0,
            after: None,
            id_order: false,
            total: Total::Exact,
            cap: None,
            strict: false,
            joins: Vec::new(),
        }
    }

    // ---- lookups by value (D76 Q9) -----------------------------------------------------------
    //
    // The few specs the command layer builds for itself, outside `list` and `search`: a lookup
    // by value that used to read the whole model. They read the field through the same slot as
    // the query pushdown (`Slot::Str`, `Slot::Int`), so an index of D78 on that field has the
    // text of the expression and serves them. In insertion order, as `Backend::list` is.

    /// The records of `model` whose field `field` holds, as a JSON string, one of `values`, at
    /// most `limit` of them. A value with a NUL matches nothing (PostgreSQL cannot hold one).
    pub fn text_in(
        model: &str,
        field: &str,
        values: &[String],
        limit: Option<u64>,
    ) -> crate::Result<QuerySpec> {
        let mut spec = QuerySpec::new(Ident::new(model)?);
        let field = Ident::new(field)?;
        let values: Vec<String> = values
            .iter()
            .filter(|v| !v.contains('\0'))
            .cloned()
            .collect();
        spec.filter = if values.is_empty() || limit == Some(0) {
            Pred::False
        } else {
            Pred::In {
                col: Col::Field {
                    slot: Slot::Str,
                    field,
                },
                vals: Vals::Text(values),
            }
        };
        spec.limit = limit;
        spec.total = Total::Skip;
        Ok(spec)
    }

    /// The records of `model` whose `field` is not a non-empty JSON string (missing, null, empty
    /// or of another type), and, when `state_in` names a field and its allowed values, whose
    /// state field holds one of them as a JSON string.
    pub fn text_unset(
        model: &str,
        field: &str,
        state_in: Option<(&str, &[String])>,
    ) -> crate::Result<QuerySpec> {
        let mut spec = QuerySpec::new(Ident::new(model)?);
        let col = Col::Field {
            slot: Slot::Str,
            field: Ident::new(field)?,
        };
        let mut parts = vec![Pred::or(vec![
            Pred::IsNull {
                col: col.clone(),
                null: true,
            },
            Pred::Cmp {
                col,
                op: CmpOp::Eq,
                val: Val::Text(String::new()),
            },
        ])];
        if let Some((state, allowed)) = state_in {
            let allowed: Vec<String> = allowed
                .iter()
                .filter(|v| !v.contains('\0'))
                .cloned()
                .collect();
            parts.push(if allowed.is_empty() {
                Pred::False
            } else {
                Pred::In {
                    col: Col::Field {
                        slot: Slot::Str,
                        field: Ident::new(state)?,
                    },
                    vals: Vals::Text(allowed),
                }
            });
        }
        spec.filter = Pred::and(parts);
        spec.total = Total::Skip;
        Ok(spec)
    }

    /// The records of `model` whose `field` is a whole number at most `bound`, the smallest
    /// first (the id ends the order). Two statements ask for the candidates of "an unsigned
    /// integer, or else 0, at most `bound`": this one, and [`QuerySpec::int_unset`] for the
    /// values that are no whole number that fits. They are two because one statement with
    /// "at most `bound` or unset" is not served by an index when the planner has no statistics
    /// (a partial index has none for it): it walks the model in insertion order and stops at
    /// `limit` matches. This one asks for the field's own order, which the index of the field
    /// gives, and the range is read from the index.
    pub fn int_at_most(
        model: &str,
        field: &str,
        bound: i64,
        limit: Option<u64>,
    ) -> crate::Result<QuerySpec> {
        let mut spec = QuerySpec::new(Ident::new(model)?);
        let col = Col::Field {
            slot: Slot::Int,
            field: Ident::new(field)?,
        };
        spec.filter = Pred::Cmp {
            col: col.clone(),
            op: CmpOp::Lte,
            val: Val::Int(bound),
        };
        spec.order = vec![OrderKey {
            col: OrderCol::Col(col),
            desc: false,
            nulls_first: false,
        }];
        spec.limit = limit;
        spec.total = Total::Skip;
        Ok(spec)
    }

    /// The records of `model` whose `field` is not a whole number that fits (missing, null,
    /// another type, a fraction, out of range), in insertion order. With
    /// [`QuerySpec::int_at_most`] these are the candidates of "an unsigned integer, or else 0,
    /// at most `bound`"; the caller checks each candidate again with the exact test.
    pub fn int_unset(model: &str, field: &str, limit: Option<u64>) -> crate::Result<QuerySpec> {
        let mut spec = QuerySpec::new(Ident::new(model)?);
        spec.filter = Pred::IsNull {
            col: Col::Field {
                slot: Slot::Int,
                field: Ident::new(field)?,
            },
            null: true,
        };
        spec.limit = limit;
        spec.total = Total::Skip;
        Ok(spec)
    }
}

/// The answer to a [`QuerySpec`].
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Page {
    pub rows: Vec<(String, Fields)>,
    /// The number of matching records before `limit` and `offset` (`None` with `Total::Skip`).
    pub total: Option<u64>,
    pub total_is_estimate: bool,
    /// The id of the last row (the keyset bound of D78 adds the key values).
    pub last: Option<String>,
    /// More records matched than the spec's `cap`.
    pub overflow: bool,
}

impl Page {
    /// Build a result page using the last returned row as the continuation point.
    pub fn from_rows(
        rows: Vec<(String, Fields)>,
        total: Option<u64>,
        total_is_estimate: bool,
        overflow: bool,
    ) -> Self {
        Self {
            last: rows.last().map(|(id, _)| id.clone()),
            rows,
            total,
            total_is_estimate,
            overflow,
        }
    }
}

/// The period a date or an instant is cut into (D105): the units of `date_trunc` and the labels
/// that sort in time order as text. A closed set, so a unit and a label form are written into a
/// statement as constants and never as values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BucketUnit {
    Day,
    /// The Monday of the week, `YYYY-MM-DD`.
    Week,
    /// The ISO week, `IYYY-"W"IW`.
    IsoWeek,
    Month,
    /// `YYYY-"Q"Q`.
    Quarter,
    Year,
}

impl BucketUnit {
    /// The unit `date_trunc` takes.
    pub fn trunc(self) -> &'static str {
        match self {
            BucketUnit::Day => "day",
            BucketUnit::Week | BucketUnit::IsoWeek => "week",
            BucketUnit::Month => "month",
            BucketUnit::Quarter => "quarter",
            BucketUnit::Year => "year",
        }
    }

    /// The `to_char` form of the label.
    pub fn form(self) -> &'static str {
        match self {
            BucketUnit::Day | BucketUnit::Week => "YYYY-MM-DD",
            BucketUnit::IsoWeek => "IYYY-\"W\"IW",
            BucketUnit::Month => "YYYY-MM",
            BucketUnit::Quarter => "YYYY-\"Q\"Q",
            BucketUnit::Year => "YYYY",
        }
    }
}

/// What the index of a bucket of a date or an instant of a typed table (D104, OR-47 (e)) is for
/// `infinity`: above the index of every period, and `-WIDE_INF` below every one for `-infinity`.
/// A bucket of such a column is the index of its period on the calendar and not a label, because
/// a date past 294276 AD has no timestamp to cut and a label does not order years beyond 9999 or
/// before 1 AD (`obop_values::wide::bucket_of_days`).
pub const WIDE_INF: i64 = 4_611_686_018_427_387_904;

/// A key of a `GROUP BY` (D105): what a record is grouped by. An empty value (`NULL`) is the group
/// `null`, ordered last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AggKey {
    /// A column, grouped by equality and ordered in its own order (the database's collation for
    /// [`Col::Text`], byte order for a ref, the option position for [`Col::SelPos`], the number
    /// for a number or a decimal). A decimal key is written at the largest scale among the
    /// values that PostgreSQL holds equal.
    Col(Col),
    /// A `date` field cut into periods: the label of the period, as text.
    DateBucket { field: Ident, unit: BucketUnit },
    /// A `datetime` field (an instant) cut into periods on the wall clock of `zone`, an IANA name
    /// that obop checked; it is bound as a value.
    InstantBucket {
        field: Ident,
        unit: BucketUnit,
        zone: String,
    },
    /// The key `key` on the joined record `join` (D105 Decision 6).
    At(u8, Box<AggKey>),
}

/// How an `avg` is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvgForm {
    /// PostgreSQL's `avg` at the scale of its division.
    Natural,
    /// `round(avg, scale)`: half away from zero.
    Round(u8),
    /// `trunc(avg, scale)`.
    Trunc(u8),
    /// The exact sum and the number of values, for the caller to divide and round once.
    Parts,
}

/// A measure of a `GROUP BY` (D105): the PostgreSQL aggregate of the same name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AggMeasure {
    /// `count(col)`: the records whose value is not empty.
    CountOf(Col),
    /// `sum(col)`, a `numeric` written as text.
    Sum(Col),
    /// `avg(col)`, a `numeric` written as text (`Parts`: the sum as text, then the count).
    Avg(Col, AvgForm),
    Min(Col),
    Max(Col),
}

/// A grouped read: the records of `query.model` that meet `query.filter`, grouped by `keys`, each
/// group with its count and `measures`, ordered by the keys ascending with empty values last
/// (D105 Decision 4 (d)), at most `max_groups` groups. The order, paging and total of `query` are
/// not used: the total is the sum of the counts, taken before the cut.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AggSpec {
    pub query: QuerySpec,
    pub keys: Vec<AggKey>,
    pub measures: Vec<AggMeasure>,
    /// More groups than this is `overflow`; the statement asks for one more.
    pub max_groups: u64,
}

impl AggSpec {
    pub fn new(query: QuerySpec, keys: Vec<AggKey>, measures: Vec<AggMeasure>) -> AggSpec {
        AggSpec {
            query,
            keys,
            measures,
            max_groups: 10_000,
        }
    }
}

/// One value of an aggregate answer, as the database typed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cell {
    Null,
    Int(i64),
    Bool(bool),
    /// Text, and every `numeric` as PostgreSQL writes it.
    Text(String),
}

/// A group of the answer: its keys, the number of records, and its measures (`Parts` of an
/// `avg` is two cells: the sum, then the count).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AggGroup {
    pub keys: Vec<Cell>,
    pub count: i64,
    pub measures: Vec<Cell>,
}

/// The answer to an [`AggSpec`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AggPage {
    pub groups: Vec<AggGroup>,
    /// The number of records in all groups (the sum of the counts, before the cut).
    pub total: u64,
    /// More groups than `max_groups`; `groups` holds none then.
    pub overflow: bool,
}

impl AggPage {
    pub fn from_groups(groups: Vec<AggGroup>, total: u64) -> Self {
        Self {
            groups,
            total,
            overflow: false,
        }
    }

    /// The group limit was exceeded. No partial groups are returned.
    pub fn overflow() -> Self {
        Self {
            overflow: true,
            ..Self::default()
        }
    }
}

/// What a backend can answer in the database (D76). The default is nothing: memory and SQLite
/// keep the in-memory evaluator.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct QueryCaps {
    /// The backend answers `Backend::query` and `Backend::scan_query`.
    pub pushdown: bool,
    /// The server has ICU's `und-x-icu`, which [`Pred::Contains`] needs.
    pub lower: bool,
    /// The collations that exist and order the probe as the caller does.
    pub collations: Vec<CollTag>,
    /// The tags whose collation exists but ordered the probe differently (logged once).
    pub collations_failed: Vec<CollTag>,
    /// `Backend::ensure_query_support` has run: `lower` and the collations are known.
    pub checked: bool,
    /// The database collation the probe asked about ([`CollationProbe::database`]), and whether
    /// it exists and is deterministic, which the database's text rules need.
    pub database: Option<(CollName, bool)>,
}

impl QueryCaps {
    /// A backend that executes queries before any collation probes have run.
    pub fn pushdown() -> Self {
        Self {
            pushdown: true,
            ..Self::default()
        }
    }

    /// The database's text rules can follow `coll` here.
    pub fn follows(&self, coll: &CollName) -> bool {
        matches!(&self.database, Some((c, true)) if c == coll)
    }
}

/// The strings `Backend::ensure_query_support` orders under each collation, in the order
/// the caller's own collator gives them: a tag whose collation orders them otherwise is not used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollationProbe {
    pub expected: Vec<(CollTag, Vec<String>)>,
    /// The collation of the database's text rules, to check that it exists and is deterministic.
    pub database: Option<CollName>,
}

/// Questions about text for the database's text rules (D76 Decision 5), from an evaluation in
/// memory (the `Finish` and `Oracle` strategies), so that it orders, compares and matches text as
/// a pushed query does: the database answers all of them in one read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextAsk {
    pub coll: Option<CollName>,
    /// Strings to rank in the order of `coll`.
    pub rank: Vec<String>,
    /// For each needle, the strings to match with `ILIKE` under `coll` (as [`Pred::ILike`]).
    pub contains: Vec<(String, Vec<String>)>,
}

/// The answers to a [`TextAsk`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextAnswer {
    /// One rank per string of [`TextAsk::rank`], in its order, from 0: equal ranks only for equal
    /// strings (the collation is deterministic).
    pub rank: Vec<u64>,
    /// One answer per string of each question of [`TextAsk::contains`].
    pub contains: Vec<Vec<bool>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_cursor_follows_the_returned_rows_even_when_more_matched() {
        let empty = Page::from_rows(Vec::new(), None, false, false);
        assert_eq!(empty, Page::default());

        let rows = vec![("z".into(), Fields::new()), ("a".into(), Fields::new())];
        let page = Page::from_rows(rows, Some(4), true, true);
        assert_eq!(page.last.as_deref(), Some("a"));
        assert_eq!(page.total, Some(4));
        assert!(page.total_is_estimate && page.overflow);
    }

    #[test]
    fn ident_accepts_only_registry_names() {
        for ok in ["a", "crm_lead", "x9", "_", &"a".repeat(64)] {
            assert_eq!(Ident::new(ok).unwrap().as_str(), ok);
        }
        for bad in [
            "",
            "A",
            "a-b",
            "a b",
            "a'b",
            "a\"b",
            "a;b",
            "é",
            "a\0",
            "a.b",
            &"a".repeat(65),
            "x) OR (1=1",
        ] {
            assert!(Ident::new(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn collation_tags_are_a_closed_set() {
        let names: Vec<&str> = CollTag::ALL.iter().map(|t| t.tag()).collect();
        assert_eq!(names, ["und", "en", "de", "fr", "pl", "fi", "sv", "es"]);
        for t in CollTag::ALL {
            assert_eq!(CollTag::of_language(t.tag()), Some(t));
            assert_eq!(t.collation(), format!("obop_l1_{}", t.tag()));
            Ident::new(t.collation()).unwrap();
            assert_eq!(t.icu_locale(), format!("{}-u-kn-ks-level1", t.tag()));
        }
        for other in ["", "EN", "nb", "de-AT", "sr", "zh", "und-x-icu", "sv_SE"] {
            assert_eq!(CollTag::of_language(other), None, "{other}");
        }
    }

    #[test]
    fn collation_names_are_checked_and_quoted() {
        for ok in [
            "default",
            "C",
            "POSIX",
            "en_US.utf8",
            "und-x-icu",
            "sv-SE-x-icu",
            "a@b",
            "x",
        ] {
            let c = CollName::new(ok).unwrap();
            assert_eq!(c.sql(), format!("\"{ok}\""));
        }
        for bad in [
            "",
            "a b",
            "a\"b",
            "a'b",
            "é",
            "a;b",
            "a\0",
            "a)",
            &"a".repeat(64),
        ] {
            assert!(CollName::new(bad).is_err(), "{bad:?}");
        }
        assert_eq!(CollName::database_default().sql(), "\"default\"");
    }

    #[test]
    fn constants_fold_in_and_and_or() {
        let c = || Pred::IsNull {
            col: Col::Id,
            null: false,
        };
        assert_eq!(Pred::and(vec![]), Pred::True);
        assert_eq!(Pred::or(vec![]), Pred::False);
        assert_eq!(Pred::and(vec![Pred::True, c()]), c());
        assert_eq!(Pred::and(vec![c(), Pred::False]), Pred::False);
        assert_eq!(Pred::or(vec![Pred::False, c()]), c());
        assert_eq!(Pred::or(vec![c(), Pred::True]), Pred::True);
        assert_eq!(
            Pred::and(vec![Pred::And(vec![c(), c()]), c()]),
            Pred::And(vec![c(), c(), c()])
        );
    }
}
