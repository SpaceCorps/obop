//! Server-side list queries (D49): the optional `filter`, `order`, `limit` and `offset` input of
//! the generated `list` and `search` commands.
//!
//! A query is parsed against the model's field kinds, so a bad field, operator or value is an
//! error before any record is read, and then evaluated over the stored records. Comparisons are
//! typed: numbers and money as integers, decimals as exact numbers (never as text: `"9.5"` is
//! below `"10.25"`), instants as points in time whatever offset they were written with, dates as
//! calendar dates, selects by option order, so nothing is ever compared as the wrong kind of
//! text.
//!
//! A condition on a `date` or `datetime` field may carry a `bucket` (`day`, `week`, `iso_week`,
//! `month` or `year`) and, for a datetime, a `zone` (an IANA name, default the platform zone):
//! the field is then cut into that period on the wall clock of the zone before it is compared,
//! and `value` is the period's label (`2026-04`, `2026-W15`, `2026-04-01`). This is also the
//! explicit "date in zone" conversion: `{field, op: "eq", bucket: "day", zone, value: "2026-04-01"}`
//! asks for the instants that fall on that calendar day in that zone. A date never compares with
//! an instant otherwise. Evaluation happens before masking and
//! withholding, which is why the dispatcher refuses to filter or sort on a field the caller
//! cannot read in clear (see `guards::query_guard`): otherwise the result would be an oracle for
//! values the caller is not allowed to see (D10).
//!
//! A field name may be a path `r1.r2.f` (D105 Decision 6): one to three `ref` fields, each of the
//! model the previous one refers to, then a field of the last model. A path is read through the
//! references the caller may follow: a record the caller may not see is as good as no record, so
//! the path is empty for that row and the row stays. The evaluator reads a path by putting its
//! value into the row under the path's own name (`engine::paths`), where every condition, order
//! key and group finds it like any other field; the database reads it with a `LEFT JOIN`.

use crate::Value;
use crate::aggregate::Aggregate;
use crate::collate::{self, DbRules, DbText, TextOrder};
use obop_registry::{FieldKind, ModelDef, is_valid_date};
use obop_storage::Fields;
use obop_storage::TextAsk;
use obop_storage::keyexpr::Slot;
use obop_storage::spec::CollName;
use obop_values::datetime::{bucket_label, days_from_civil, parse_date, weekday};
use obop_values::{Bucket, Decimal, Instant, Zone, Zones};
use serde_json::Value as J;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

/// What a scan calls for each record: `false` stops it.
pub type Visit<'a> = dyn FnMut(&str, &Fields) -> obop_storage::Result<bool> + 'a;

/// Hard maximum of `limit` per call.
pub const MAX_LIMIT: usize = 5000;
const MAX_FILTERS: usize = 50;
const MAX_ORDER: usize = 5;
const MAX_IN: usize = 1000;

/// Input keys with this prefix are placed by guards (who is calling); queries ignore them.
pub const ACTOR_PREFIX: &str = "_actor";

const OPS: &str = "eq, ne, contains, in, gt, gte, lt, lte, is_null";

/// A comparable form of a stored or supplied value of one field. Both sides of a comparison come
/// from the same field, so they always have the same variant.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Int(i64),
    /// An exact decimal; compared as a number whatever its scale (D72).
    Dec(Decimal),
    Str(String),
    /// The order key of a date or an instant of a typed model, or the index of a bucket of one
    /// (`obop_values::wide`): 128 bits, `-infinity` below and `infinity` above every value, and
    /// ordered as the database orders the column (D104 Decision 5, OR-47 (e)).
    Wide(i128),
}

/// A condition's `bucket`: the field is cut into periods before it is compared.
#[derive(Debug, Clone)]
pub(crate) struct Bucketed {
    pub(crate) bucket: Bucket,
    /// The zone of a datetime's wall clock; none for a date.
    pub(crate) zone: Option<Zone>,
}

/// What a condition asks of the field. The match on it is exhaustive wherever a backend lowers
/// it (the pushdown, D76), so a new operator cannot be forgotten there.
#[derive(Debug)]
pub(crate) enum Op {
    Eq(Key),
    Ne(Key),
    /// The needle as the caller wrote it (the database's text rules fold it themselves) and
    /// lower-cased with Rust's `to_lowercase` (obop's own rules).
    Contains {
        raw: String,
        lower: String,
    },
    In(Vec<Key>),
    Gt(Key),
    Gte(Key),
    Lt(Key),
    Lte(Key),
    /// `true`: the field is empty; `false`: it is set.
    IsNull(bool),
}

#[derive(Debug)]
pub(crate) struct Cond {
    pub(crate) field: String,
    pub(crate) kind: FieldKind,
    /// The field is a date or a datetime of a typed model: its keys are [`Key::Wide`].
    pub(crate) wide: bool,
    pub(crate) op: Op,
    pub(crate) bucket: Option<Bucketed>,
}

#[derive(Debug)]
pub struct Sort {
    pub field: String,
    pub kind: FieldKind,
    /// See [`Cond::wide`].
    pub wide: bool,
    pub desc: bool,
}

/// A parsed query taken apart for the pushdown (D76), which lowers the conditions and the order
/// to SQL and leaves paging to the database.
#[derive(Debug)]
pub struct QueryParts<'a> {
    pub(crate) conds: &'a [Cond],
    pub order: &'a [Sort],
    pub limit: Option<usize>,
    pub offset: usize,
    pub(crate) lang: Option<&'a icu_locale::Locale>,
    /// The collation a typed model declares for a text field (D104 Decision 5 (c)); under the
    /// database's text rules it replaces the instance's collation for that field.
    pub(crate) colls: &'a BTreeMap<String, CollName>,
}

/// One step of a path (D105 Decision 6): the `ref` field of the model so far and the model it
/// refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    pub via: &'static str,
    pub model: &'static str,
}

/// A path `r1.r2.f` of a filter, an order or an aggregate: its references and its last field.
#[derive(Debug, Clone)]
pub struct PathInfo {
    pub hops: Vec<Hop>,
    pub leaf: String,
    /// The kind of the last field (`text` for `id`).
    pub kind: FieldKind,
    /// The last field is a date or a datetime of a typed model (see [`Cond::wide`]).
    pub wide: bool,
    /// The collation the last field's typed column declares on its model (D104 Decision 5 (c)).
    pub coll: Option<CollName>,
}

/// A path has at most this many references (D105 Decision 6).
pub const MAX_PATH_HOPS: usize = 3;
/// A statement has at most this many joins: the distinct chains of the paths of one call.
pub const MAX_PATH_JOINS: usize = 8;

/// What a path needs to know about the registry and the caller. Without it (the public routes, a
/// module that parses by itself) a path is a field that does not exist.
pub struct PathEnv<'a> {
    pub lookup: &'a dyn Fn(&str) -> Option<Arc<ModelDef>>,
    /// May the caller list the model at all?
    pub may_list: &'a dyn Fn(&ModelDef) -> bool,
    /// May the caller read the field of that model in clear (`usable`, D76)?
    pub usable: &'a dyn Fn(&ModelDef, &str) -> bool,
}

/// `total` of `search` (D78 Decision 7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TotalMode {
    /// The number of matches: exact up to 50,000, then the planner's estimate when the database
    /// pages (under `OBOP_QUERY_PAGING`); always exact in memory.
    #[default]
    Exact,
    /// The planner's estimate where the database has one; exact in memory.
    Estimate,
    /// No count.
    None,
}

/// The key values of the last row of a page and its id (D78 Decision 8): where a keyset page
/// starts. One value per order key, `None` for an empty value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundKeys {
    pub keys: Vec<Option<Key>>,
    pub id: String,
}

#[derive(Debug, Default)]
pub struct Query {
    pub(crate) conds: Vec<Cond>,
    pub(crate) order: Vec<Sort>,
    pub(crate) limit: Option<usize>,
    pub(crate) offset: usize,
    /// Collation language of text sorts and group order (`lang`), root order when absent.
    lang: Option<icu_locale::Locale>,
    /// Field name to the collation its typed column declares.
    colls: BTreeMap<String, CollName>,
    /// The model's key is an integer (typed layout): ids compare and order as numbers.
    id_int: bool,
    pub(crate) aggregate: Option<Aggregate>,
    /// The paths the call names, by their text (`customer.region`), which is also the name of
    /// the value in a row that the evaluator has filled (`engine::paths`).
    paths: BTreeMap<String, PathInfo>,
    /// The cursor of `after`, as the caller sent it.
    pub(crate) after: Option<String>,
    pub(crate) total: TotalMode,
    /// `updated_since` (an instant), which has added its condition and fixed the order.
    pub(crate) updated_since: Option<String>,
    pub(crate) include_deleted: bool,
    /// Set by the paging rules (`paging::prepare`): order by the record id when there is no order
    /// key, so that a page has a place to continue from.
    pub(crate) by_id: bool,
    /// Rows to read beyond `limit`, so that the extra one says whether there is a next page.
    pub(crate) extra: usize,
    /// The bound of `after`, opened.
    pub(crate) bound: Option<BoundKeys>,
}

/// The kind of a queryable field; `id` is the record id, a string.
fn kind_of(def: &ModelDef, name: &str) -> Option<FieldKind> {
    if name == "id" {
        return Some(FieldKind::Text);
    }
    def.fields
        .iter()
        .find(|f| f.name == name)
        .map(|f| f.kind.clone())
}

/// Whether a field of `kind` of the model `def` holds a date or an instant over PostgreSQL's
/// whole range: it does in a typed model (D104, OR-47 (e)) and nowhere else, where it holds the
/// years 0001 to 9999 and has the keys it always had.
pub(crate) fn is_wide(def: &ModelDef, kind: &FieldKind) -> bool {
    def.ext.typed.is_some() && matches!(kind, FieldKind::Date | FieldKind::Datetime)
}

/// The one error for a field that does not exist and for one the caller may not read.
fn unknown(def: &ModelDef, name: &str) -> String {
    format!("unknown field {}.{name}", def.name)
}

fn date_key(s: &str) -> Option<i64> {
    if !is_valid_date(s) {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s[r].parse::<i64>().ok();
    Some(n(0..4)? * 10_000 + n(5..7)? * 100 + n(8..10)?)
}

/// A stored instant: only the canonical text `YYYY-MM-DDTHH:MM:SS.ffffffZ` counts (D72, as the
/// stores write it). Any other spelling of an instant, an offset or fewer digits, can only be
/// data that bypassed validation and counts as empty, exactly as the `Instant` slot of
/// `obop_storage::keyexpr` reads it in SQL. Every place that reads a stored datetime (filters,
/// order, buckets, the groups of an aggregate and computed fields) goes through this one rule.
pub fn stored_instant(s: &str) -> Option<Instant> {
    // The canonical text is 27 bytes: say no to everything else before parsing.
    if s.len() != 27 {
        return None;
    }
    Instant::parse(s).ok().filter(|i| i.canonical() == s)
}

/// The key of a stored JSON value; `None` for null, missing or a value of the wrong type (such
/// a value counts as empty, it can only come from data that bypassed validation).
///
/// `obop_storage::keyexpr` is the same function in SQL, slot for slot (see [`slot_of`]); the
/// test `keyexpr_parity` runs both over the same hostile values on PostgreSQL.
#[cfg(any(test, feature = "test-support"))]
pub fn stored_key(kind: &FieldKind, v: &J) -> Option<Key> {
    stored_key_w(kind, false, v)
}

/// `stored_key` of a field that may be `wide` (see [`is_wide`]): a date or an instant of a typed
/// model is read in the canonical text of `obop_values::wide`, over PostgreSQL's whole range,
/// and in no other form, as the table writes it. The keys of every other value are the same.
pub(crate) fn stored_key_w(kind: &FieldKind, wide: bool, v: &J) -> Option<Key> {
    match (kind, v) {
        (FieldKind::Date, J::String(s)) if wide => obop_values::wide::date_key(s).map(Key::Wide),
        (FieldKind::Datetime, J::String(s)) if wide => {
            obop_values::wide::instant_key(s).map(Key::Wide)
        }
        (FieldKind::Number | FieldKind::Money, J::Number(n)) => n.as_i64().map(Key::Int),
        (FieldKind::Date, J::String(s)) => date_key(s).map(Key::Int),
        // A decimal is read as it is written, whatever its scale: the SQL slot cannot know the
        // field's declared scale either, and the stores check the canonical text on write.
        (FieldKind::Decimal { .. } | FieldKind::Numeric, J::String(s)) => {
            Decimal::parse(s).ok().map(Key::Dec)
        }
        (FieldKind::Datetime, J::String(s)) => stored_instant(s).map(|i| Key::Int(i.micros())),
        (FieldKind::Bool, J::Bool(b)) => Some(Key::Int(i64::from(*b))),
        (FieldKind::Select(o), J::String(s)) => {
            o.iter().position(|x| x == s).map(|i| Key::Int(i as i64))
        }
        (FieldKind::Text | FieldKind::LongText | FieldKind::Ref(_), J::String(s)) => {
            Some(Key::Str(s.clone()))
        }
        _ => None,
    }
}

/// The SQL slot (`obop_storage::keyexpr`) that reads a stored value of `kind` as `stored_key`
/// does, the one place that maps kinds to slots. `None` for an image or a file: their key is
/// always empty. A select's key is the position of its option, so the slot is `SelPos`; an
/// equality on a select may also compare the option text through `Slot::Str`. The match is
/// exhaustive, so a new kind has to say what it is.
pub fn slot_of(kind: &FieldKind) -> Option<Slot> {
    match kind {
        FieldKind::Text | FieldKind::LongText | FieldKind::Ref(_) => Some(Slot::Str),
        FieldKind::Number | FieldKind::Money => Some(Slot::Int),
        FieldKind::Bool => Some(Slot::Bool),
        FieldKind::Date => Some(Slot::Date),
        FieldKind::Datetime => Some(Slot::Instant),
        FieldKind::Decimal { .. } | FieldKind::Numeric => Some(Slot::Dec),
        FieldKind::Select(_) => Some(Slot::SelPos),
        // A json and a text_list field have no sort key (D104 Decision 4): none can be filtered,
        // ordered or grouped.
        FieldKind::Image(_) | FieldKind::File(_) | FieldKind::Json | FieldKind::TextList => None,
    }
}

/// The period label of a stored date or instant, for a condition with a `bucket`.
fn bucket_key(kind: &FieldKind, wide: bool, v: &J, b: &Bucketed) -> Option<Key> {
    match (kind, v) {
        // A typed model: the index of the period on the calendar, which orders as time does and
        // keeps the infinities (`obop_values::wide`). An instant too near an end of the range
        // for its zone has no bucket, as PostgreSQL's `AT TIME ZONE` refuses it.
        (FieldKind::Date, J::String(s)) if wide => obop_values::wide::date_key(s)
            .map(|k| Key::Wide(obop_values::wide::bucket_of_days(k, b.bucket))),
        (FieldKind::Datetime, J::String(s)) if wide => {
            let at = obop_values::wide::instant_key(s)?;
            b.zone
                .as_ref()?
                .bucket_wide(at, b.bucket)
                .ok()
                .map(Key::Wide)
        }
        (FieldKind::Date, J::String(s)) => {
            let (y, m, d) = parse_date(s)?;
            Some(Key::Str(bucket_label(y, m, d, b.bucket)))
        }
        (FieldKind::Datetime, J::String(s)) => {
            let at = stored_instant(s)?;
            Some(Key::Str(b.zone.as_ref()?.bucket(at, b.bucket)))
        }
        _ => None,
    }
}

/// Whether `s` is a label of `bucket`: the day, the Monday, the month, the ISO week or the year
/// it names must exist.
fn label_ok(bucket: Bucket, s: &str) -> bool {
    match bucket {
        Bucket::Day => parse_date(s).is_some(),
        Bucket::Week => {
            parse_date(s).is_some_and(|(y, m, d)| weekday(days_from_civil(y, m, d)) == 0)
        }
        Bucket::Month => s.len() == 7 && parse_date(&format!("{s}-01")).is_some(),
        Bucket::Quarter => {
            let b = s.as_bytes();
            b.len() == 7
                && b[4] == b'-'
                && b[5] == b'Q'
                && matches!(b[6], b'1'..=b'4')
                && parse_date(&format!("{}-01-01", &s[..4])).is_some()
        }
        Bucket::Year => s.len() == 4 && parse_date(&format!("{s}-01-01")).is_some(),
        Bucket::IsoWeek => {
            let b = s.as_bytes();
            b.len() == 8
                && b[4] == b'-'
                && b[5] == b'W'
                && parse_date(&format!("{}-01-01", &s[..4])).is_some()
                && b[6..].iter().all(u8::is_ascii_digit)
                && s[6..].parse::<u32>().is_ok_and(|w| (1..=53).contains(&w))
        }
    }
}

/// The key of a value in the query, which must have the field's type.
fn operand(
    model: &str,
    field: &str,
    kind: &FieldKind,
    wide: bool,
    v: &Value,
) -> Result<Key, String> {
    let bad = || {
        format!(
            "filter on {model}.{field}: value must be {}",
            kind.describe()
        )
    };
    match (kind, v) {
        (FieldKind::Date, Value::Text(t)) if wide => obop_values::wide::date_input(t)
            .map(Key::Wide)
            .map_err(|e| format!("{}; {e}", bad())),
        (FieldKind::Datetime, Value::Text(t)) if wide => obop_values::wide::instant_input(t)
            .map(Key::Wide)
            .map_err(|e| format!("{}; {e}", bad())),
        (FieldKind::Number | FieldKind::Money, Value::Int(i)) => Ok(Key::Int(*i)),
        (FieldKind::Date, Value::Text(t)) => date_key(t).map(Key::Int).ok_or_else(bad),
        // Any exact decimal may be compared with a decimal field, whatever its scale.
        (FieldKind::Decimal { .. } | FieldKind::Numeric, Value::Text(t)) => Decimal::parse(t)
            .map(Key::Dec)
            .map_err(|e| format!("{}; {e}", bad())),
        (FieldKind::Datetime, Value::Text(t)) => Instant::parse(t)
            .map(|i| Key::Int(i.micros()))
            .map_err(|e| format!("{}; {e}", bad())),
        (FieldKind::Bool, Value::Bool(b)) => Ok(Key::Int(i64::from(*b))),
        (FieldKind::Select(o), Value::Text(t)) => o
            .iter()
            .position(|x| x == t)
            .map(|i| Key::Int(i as i64))
            .ok_or_else(bad),
        (FieldKind::Text | FieldKind::LongText | FieldKind::Ref(_), Value::Text(t)) => {
            no_nul(model, field, t)?;
            Ok(Key::Str(t.clone()))
        }
        _ => Err(bad()),
    }
}

/// A NUL (U+0000) cannot be stored in PostgreSQL `text` or `jsonb`, and bound as a parameter it
/// fails the statement. So no backend takes it in a filter value: the answer must not depend on
/// where the data lives (D76, a deliberate narrow change; nothing could ever match it on
/// PostgreSQL).
fn no_nul(model: &str, field: &str, t: &str) -> Result<(), String> {
    if t.contains('\0') {
        return Err(format!(
            "filter on {model}.{field}: text cannot contain NUL"
        ));
    }
    Ok(())
}

fn int_option(
    m: &std::collections::BTreeMap<String, Value>,
    k: &str,
) -> Result<Option<i64>, String> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Int(i)) => Ok(Some(*i)),
        Some(_) => Err(format!("{k} must be an integer")),
    }
}

impl Query {
    /// Apply paging policy after the caller has checked the limit and offset.
    /// The extra row tells a keyset page whether another page exists.
    pub fn prepare_page(&mut self, on: bool, search: bool) -> bool {
        self.by_id = self.after.is_some() || (on && (self.limit.is_some() || self.offset > 0));
        let keyset = search
            && self.limit.is_some()
            && (self.after.is_some() || on || !self.order.is_empty());
        self.extra = usize::from(keyset);
        keyset
    }

    pub fn after(&self) -> Option<&str> {
        self.after.as_deref()
    }

    pub fn updated_since(&self) -> Option<&str> {
        self.updated_since.as_deref()
    }

    pub fn set_bound(&mut self, bound: BoundKeys) {
        self.bound = Some(bound);
    }

    pub fn bound(&self) -> Option<&BoundKeys> {
        self.bound.as_ref()
    }

    pub fn by_id(&self) -> bool {
        self.by_id
    }

    pub fn extra(&self) -> usize {
        self.extra
    }

    pub fn total(&self) -> TotalMode {
        self.total
    }

    pub fn skip_total(&mut self) {
        self.total = TotalMode::None;
    }

    /// Whether a filter or order key is a field for which `is` says yes.
    pub fn touches(&self, is: &dyn Fn(&str) -> bool) -> bool {
        self.conds.iter().any(|c| is(&c.field)) || self.order.iter().any(|s| is(&s.field))
    }

    /// Whether the input asks for anything beyond "every record".
    pub fn is_plain(&self) -> bool {
        self.conds.is_empty() && self.order.is_empty() && self.limit.is_none() && self.offset == 0
    }

    /// Parse the input of `list` or `search`. `usable` says whether a field may be used in a
    /// filter or order; one that may not gets the same error as a field that does not exist.
    /// Buckets without a zone of their own use the UTC platform zone; the dispatcher calls
    /// `parse_in` with the instance's.
    pub fn parse(
        def: &ModelDef,
        input: &Value,
        usable: &dyn Fn(&str) -> bool,
    ) -> Result<Self, String> {
        Self::parse_in(def, input, usable, &Zones::default())
    }

    /// `parse` with the time zone settings of the instance (the platform zone and the database
    /// that names the zones a `bucket` may use). A path is a field that does not exist.
    pub fn parse_in(
        def: &ModelDef,
        input: &Value,
        usable: &dyn Fn(&str) -> bool,
        zones: &Zones,
    ) -> Result<Self, String> {
        Self::parse_with(def, input, usable, zones, None)
    }

    /// `parse_in` with the registry and the caller's rights that a path (D105) needs.
    pub fn parse_with(
        def: &ModelDef,
        input: &Value,
        usable: &dyn Fn(&str) -> bool,
        zones: &Zones,
        env: Option<&PathEnv<'_>>,
    ) -> Result<Self, String> {
        let Value::Map(m) = input else {
            return Err("expected an object".into());
        };
        for k in m.keys() {
            // `_caller` and `_actor*` are set by the dispatcher and by guards, never by a client.
            if ![
                "filter",
                "order",
                "limit",
                "offset",
                "aggregate",
                "lang",
                "after",
                "total",
                "updated_since",
                "include_deleted",
                "_caller",
            ]
            .contains(&k.as_str())
                && !k.starts_with(ACTOR_PREFIX)
            {
                return Err(format!(
                    "unknown option {k:?} (use filter, order, limit, offset, aggregate and lang)"
                ));
            }
        }
        let found: std::cell::RefCell<BTreeMap<String, PathInfo>> = Default::default();
        let field = |name: &str| -> Result<FieldKind, String> {
            if name.contains('.') {
                let info = resolve_path(def, name, usable, env)?;
                let kind = info.kind.clone();
                found.borrow_mut().insert(name.to_string(), info);
                return Ok(kind);
            }
            if !usable(name) {
                return Err(unknown(def, name));
            }
            kind_of(def, name).ok_or_else(|| unknown(def, name))
        };
        // Whether the field a call names holds a date or an instant over PostgreSQL's whole range:
        // a field of a typed model, or the last field of a path that ends in one.
        let wide_of = |name: &str, kind: &FieldKind| -> bool {
            if name.contains('.') {
                found.borrow().get(name).is_some_and(|p| p.wide)
            } else {
                is_wide(def, kind)
            }
        };
        let mut q = Query {
            id_int: int_key_model(def),
            ..Query::default()
        };
        if let Some(t) = &def.ext.typed {
            for f in &t.0.fields {
                if let Some(c) = f.collation.as_deref().and_then(|c| CollName::new(c).ok()) {
                    q.colls.insert(f.name.clone(), c);
                }
            }
        }
        match m.get("filter") {
            None | Some(Value::Null) => {}
            Some(Value::List(items)) => {
                if items.len() > MAX_FILTERS {
                    return Err(format!("at most {MAX_FILTERS} filter conditions"));
                }
                for item in items {
                    q.conds
                        .push(parse_cond(def, item, &field, &wide_of, zones)?);
                }
            }
            Some(_) => return Err("filter must be an array of {field, op, value}".into()),
        }
        match m.get("order") {
            None | Some(Value::Null) => {}
            Some(Value::List(items)) => {
                if items.len() > MAX_ORDER {
                    return Err(format!("at most {MAX_ORDER} order keys"));
                }
                for item in items {
                    let Value::Map(o) = item else {
                        return Err("order must be an array of {field, dir}".into());
                    };
                    for k in o.keys() {
                        if k != "field" && k != "dir" {
                            return Err(format!("unknown order key {k:?} (use field and dir)"));
                        }
                    }
                    let Some(Value::Text(name)) = o.get("field") else {
                        return Err("each order key needs a field".into());
                    };
                    let desc = match o.get("dir") {
                        None | Some(Value::Null) => false,
                        Some(Value::Text(d)) if d == "asc" => false,
                        Some(Value::Text(d)) if d == "desc" => true,
                        Some(_) => return Err("dir must be \"asc\" or \"desc\"".into()),
                    };
                    let kind = field(name)?;
                    if matches!(kind, FieldKind::Json | FieldKind::TextList) {
                        return Err(format!(
                            "order on {}.{name}: a {} field has no sort key and cannot be ordered",
                            def.name,
                            kind.name()
                        ));
                    }
                    q.order.push(Sort {
                        wide: wide_of(name, &kind),
                        kind,
                        field: name.clone(),
                        desc,
                    });
                }
            }
            Some(_) => return Err("order must be an array of {field, dir}".into()),
        }
        if let Some(l) = int_option(m, "limit")? {
            if !(1..=MAX_LIMIT as i64).contains(&l) {
                return Err(format!("limit must be an integer from 1 to {MAX_LIMIT}"));
            }
            q.limit = Some(l as usize);
        }
        if let Some(o) = int_option(m, "offset")? {
            if o < 0 {
                return Err("offset must be zero or more".into());
            }
            q.offset = o as usize;
        }
        match m.get("lang") {
            None | Some(Value::Null) => {}
            Some(Value::Text(l)) => q.lang = Some(collate::parse_lang(l)?),
            Some(_) => return Err("lang must be a BCP-47 language tag".into()),
        }
        match m.get("after") {
            None | Some(Value::Null) => {}
            Some(Value::Text(c)) => q.after = Some(c.clone()),
            Some(_) => return Err("after must be the cursor text a previous page returned".into()),
        }
        match m.get("total") {
            None | Some(Value::Null) => {}
            Some(Value::Text(t)) => {
                q.total = match t.as_str() {
                    "exact" => TotalMode::Exact,
                    "estimate" => TotalMode::Estimate,
                    "none" => TotalMode::None,
                    _ => return Err("total must be \"exact\", \"estimate\" or \"none\"".into()),
                }
            }
            Some(_) => return Err("total must be \"exact\", \"estimate\" or \"none\"".into()),
        }
        match m.get("include_deleted") {
            None | Some(Value::Null) => {}
            Some(Value::Bool(b)) => q.include_deleted = *b,
            Some(_) => return Err("include_deleted must be true or false".into()),
        }
        match m.get("updated_since") {
            None | Some(Value::Null) => {}
            Some(Value::Text(t)) => {
                // D78 Decision 9: a tracked model only (D75 gives it `updated_at`).
                if !def.ext.system_fields {
                    return Err(
                        "updated_since needs the system field updated_at, which this model does not have yet (D75)"
                            .into(),
                    );
                }
                if stored_instant(t).is_none() {
                    return Err(
                        "updated_since must be an instant such as 2026-10-25T15:40:00.000000Z"
                            .into(),
                    );
                }
                if !q.order.is_empty() {
                    return Err(
                        "updated_since fixes the order (updated_at, then id): remove order".into(),
                    );
                }
                let kind = field("updated_at")?;
                q.conds.push(Cond {
                    field: "updated_at".into(),
                    kind: kind.clone(),
                    wide: false,
                    op: Op::Gte(Key::Str(t.clone())),
                    bucket: None,
                });
                q.order.push(Sort {
                    field: "updated_at".into(),
                    kind,
                    wide: false,
                    desc: false,
                });
                q.updated_since = Some(t.clone());
            }
            Some(_) => return Err("updated_since must be an instant".into()),
        }
        if q.include_deleted {
            return Err(if q.updated_since.is_none() {
                "include_deleted needs updated_since".to_string()
            } else {
                "include_deleted needs the change history (D75) and the visibility rule of deleted records, which are not built yet"
                    .to_string()
            });
        }
        match m.get("aggregate") {
            None | Some(Value::Null) => {}
            Some(a) => {
                if q.after.is_some() || q.updated_since.is_some() {
                    return Err("aggregate returns groups: it takes filter only".into());
                }
                if !q.order.is_empty() || q.limit.is_some() || q.offset != 0 {
                    return Err(
                        "aggregate returns groups: it takes filter, not order, limit or offset"
                            .into(),
                    );
                }
                q.aggregate = Some(Aggregate::parse(def, a, &field, &wide_of, zones)?);
            }
        }
        q.paths = found.take();
        // A text field at the end of a path has the collation its own model declares, under the
        // name the call gave the path.
        for (name, info) in &q.paths {
            if let Some(c) = &info.coll {
                q.colls.insert(name.clone(), c.clone());
            }
        }
        // The distinct chains of the paths are the joins of a statement.
        let chains: std::collections::BTreeSet<Vec<(&str, &str)>> = q
            .paths
            .values()
            .flat_map(|p| {
                (1..=p.hops.len()).map(|n| p.hops[..n].iter().map(|h| (h.via, h.model)).collect())
            })
            .collect();
        if chains.len() > MAX_PATH_JOINS {
            return Err(format!(
                "a query follows at most {MAX_PATH_JOINS} references in all (the paths of this one reach {} records)",
                chains.len()
            ));
        }
        Ok(q)
    }

    /// The paths of the call, by their text.
    pub fn paths(&self) -> &BTreeMap<String, PathInfo> {
        &self.paths
    }

    /// Does the call name a path (D105)?
    pub fn has_paths(&self) -> bool {
        !self.paths.is_empty()
    }

    /// The collation language of text sorts.
    pub(crate) fn lang(&self) -> Option<&icu_locale::Locale> {
        self.lang.as_ref()
    }

    /// The conditions, order, paging and language, for the pushdown (D76).
    pub fn parts(&self) -> QueryParts<'_> {
        QueryParts {
            conds: &self.conds,
            order: &self.order,
            limit: self.limit,
            offset: self.offset,
            lang: self.lang.as_ref(),
            colls: &self.colls,
        }
    }

    /// The collations that typed fields declare, by field name.
    pub(crate) fn colls(&self) -> &BTreeMap<String, CollName> {
        &self.colls
    }

    /// The collation the database's text rules use for `field`: the one its typed column
    /// declares, else `default` (the instance's).
    pub(crate) fn coll_of<'a>(&'a self, field: &str, default: &'a CollName) -> &'a CollName {
        self.colls.get(field).unwrap_or(default)
    }

    /// `list` and the public routes do not aggregate.
    pub fn no_aggregate(&self) -> Result<(), String> {
        if self.aggregate.is_some() {
            return Err("aggregate is only available on search".into());
        }
        Ok(())
    }

    /// Evaluate `aggregate` over a model without collecting its records: the groups and the number
    /// of records the filter matched. `None` when the query has no `aggregate`.
    pub fn run_aggregate(
        &self,
        backend: &dyn obop_storage::Backend,
        model: &str,
        visible: &dyn Fn(&Fields) -> bool,
    ) -> Option<Result<(Vec<Value>, usize), String>> {
        self.aggregate
            .as_ref()
            .map(|a| a.run(self, backend, model, visible))
    }

    /// `run_aggregate` over rows already in memory (computed fields filled in).
    pub fn run_aggregate_rows(
        &self,
        rows: &[(String, Fields)],
        visible: &dyn Fn(&Fields) -> bool,
        db: Option<&DbRules<'_>>,
    ) -> Option<Result<(Vec<Value>, usize), String>> {
        self.aggregate.as_ref().map(|a| {
            a.run_with(
                self,
                &mut |v| {
                    for (id, f) in rows {
                        if !v(id, f)? {
                            break;
                        }
                    }
                    Ok(())
                },
                visible,
                db,
            )
        })
    }

    /// `run_aggregate` over any source of records, here a scan the database filters (D76), with
    /// the database's text rules when `db` is given.
    pub fn run_aggregate_with(
        &self,
        scan: &mut dyn FnMut(&mut Visit<'_>) -> obop_storage::Result<()>,
        visible: &dyn Fn(&Fields) -> bool,
        db: Option<&DbRules<'_>>,
    ) -> Option<Result<(Vec<Value>, usize), String>> {
        self.aggregate
            .as_ref()
            .map(|a| a.run_with(self, &mut |v| scan(v), visible, db))
    }

    /// The statement of the aggregate over the records `query` selects (D105), when every part of
    /// it can be written exactly in the database.
    pub fn lower_aggregate(
        &self,
        query: obop_storage::spec::QuerySpec,
        coll: &obop_storage::spec::CollName,
        ctx: &crate::pushdown::lower::Ctx<'_>,
    ) -> Option<obop_storage::spec::AggSpec> {
        self.aggregate
            .as_ref()?
            .lower(query, &|f| self.coll_of(f, coll).clone(), ctx)
    }

    /// The groups and the total of the database's answer to the statement of `lower_aggregate`.
    pub fn aggregate_answer(
        &self,
        page: &obop_storage::AggPage,
    ) -> Option<Result<(Vec<Value>, usize), String>> {
        self.aggregate.as_ref().map(|a| a.answer(page))
    }

    /// Whether the input asked for an aggregate.
    pub fn has_aggregate(&self) -> bool {
        self.aggregate.is_some()
    }

    /// Names of the fields the aggregate groups or measures.
    pub fn aggregate_fields(&self) -> Vec<String> {
        self.aggregate
            .as_ref()
            .map(|a| a.fields())
            .unwrap_or_default()
    }

    /// Filter, sort and page `rows`. Returns the page and the number of matches before paging.
    pub fn apply(&self, rows: Vec<(String, Fields)>) -> (Vec<(String, Fields)>, usize) {
        let rows: Vec<_> = rows
            .into_iter()
            .filter(|(id, f)| self.matches(id, f))
            .collect();
        // Text sorts with the collation of `lang` (see `collate`); ties end at the record id,
        // so the order does not depend on how the backend returned the records.
        let text = TextOrder::new(self.lang.as_ref());
        self.order_and_page(rows, &|_, x, y| text.compare(x, y), false)
    }

    /// [`Query::apply`] under the database's text rules when `db` is given (D76 Decision 5):
    /// the conditions the database checked are not evaluated again, and text ranges, `contains`
    /// and text order take the database's answers, which are asked for in one read.
    pub fn apply_rules(
        &self,
        rows: Vec<(String, Fields)>,
        db: Option<&DbRules<'_>>,
    ) -> Result<(Vec<(String, Fields)>, usize), String> {
        let Some(db) = db else {
            return Ok(self.apply(rows));
        };
        let text = self.db_text(&rows, db, true)?;
        let rows: Vec<_> = rows
            .into_iter()
            .filter(|(id, f)| self.matches_with(id, f, Some(&text), &|i| db.skips(i)))
            .collect();
        Ok(self.order_and_page(rows, &|f, x, y| text.compare(f, x, y), true))
    }

    /// Sort `rows` (when there is an order, or the call pages by id), count them, drop what is
    /// not after the bound of `after`, and take the page: `limit` rows and the `extra` one that
    /// says whether there is a next page. Returns the page and the number of matches before the
    /// bound and the offset.
    fn order_and_page(
        &self,
        mut rows: Vec<(String, Fields)>,
        text: &dyn Fn(&str, &str, &str) -> Ordering,
        pg_nulls: bool,
    ) -> (Vec<(String, Fields)>, usize) {
        if !self.order.is_empty() || self.by_id {
            self.sort(&mut rows, text, pg_nulls);
        }
        let total = rows.len();
        if let Some(b) = &self.bound {
            rows.retain(|(id, f)| self.cmp_to_bound(id, f, b, text, pg_nulls) == Ordering::Greater);
        }
        let page = rows
            .into_iter()
            .skip(self.offset)
            .take(
                self.limit
                    .map_or(usize::MAX, |l| l.saturating_add(self.extra)),
            )
            .collect();
        (page, total)
    }

    /// The values of the order keys of a record, in the order of the keys.
    pub fn order_keys(&self, id: &str, f: &Fields) -> Vec<Option<Key>> {
        self.order
            .iter()
            .map(|s| sort_key(&s.field, &s.kind, s.wide, id, self.id_int, f))
            .collect()
    }

    /// How one order key puts two values: the empty ones go where `pg_nulls` says (last in both
    /// directions under obop's own text rules; last when ascending and first when descending
    /// under the database's).
    fn key_cmp(
        &self,
        s: &Sort,
        ka: &Option<Key>,
        kb: &Option<Key>,
        text: &dyn Fn(&str, &str, &str) -> Ordering,
        pg_nulls: bool,
    ) -> Ordering {
        let empty_first = pg_nulls && s.desc;
        match (ka, kb) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) if empty_first => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) if empty_first => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(x), Some(y)) => {
                let o = cmp_sort(text, &s.kind, &s.field, x, y);
                if s.desc { o.reverse() } else { o }
            }
        }
    }

    /// Where a record stands against a bound in the order of the call: `Greater` is after it.
    fn cmp_to_bound(
        &self,
        id: &str,
        f: &Fields,
        b: &BoundKeys,
        text: &dyn Fn(&str, &str, &str) -> Ordering,
        pg_nulls: bool,
    ) -> Ordering {
        for (s, kb) in self.order.iter().zip(&b.keys) {
            let ka = sort_key(&s.field, &s.kind, s.wide, id, self.id_int, f);
            let ord = self.key_cmp(s, &ka, kb, text, pg_nulls);
            if ord != Ordering::Equal {
                return ord;
            }
        }
        self.cmp_ids(id, b.id.as_str())
    }

    /// How the ties of an order end: the ids in byte order, or as numbers for a typed model whose
    /// key is an integer, as the database orders the key column (D104 Decision 5 (d), and Q176 of
    /// the owner's ruling of 2026-12-02: the tie arm of a keyset page is numeric on both paths).
    fn cmp_ids(&self, a: &str, b: &str) -> Ordering {
        if self.id_int
            && let (Ok(x), Ok(y)) = (a.parse::<i64>(), b.parse::<i64>())
        {
            return x.cmp(&y);
        }
        a.cmp(b)
    }

    /// Sort by the order keys; `text` orders two texts of a text or long text field. With
    /// `pg_nulls` (the database's rules) empty values go where PostgreSQL puts NULLs: last when
    /// ascending, first when descending; without it they go last in both directions.
    fn sort(
        &self,
        rows: &mut [(String, Fields)],
        text: &dyn Fn(&str, &str, &str) -> Ordering,
        pg_nulls: bool,
    ) {
        rows.sort_by(|(ia, a), (ib, b)| {
            for s in &self.order {
                let (ka, kb) = (
                    sort_key(&s.field, &s.kind, s.wide, ia, self.id_int, a),
                    sort_key(&s.field, &s.kind, s.wide, ib, self.id_int, b),
                );
                let ord = self.key_cmp(s, &ka, &kb, text, pg_nulls);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            self.cmp_ids(ia, ib)
        });
    }

    /// The text questions of an evaluation of `rows` under the database's text rules, asked
    /// and answered: every value and bound of a text range, the values of each `contains`, and,
    /// with `order`, every value of a text order key. Conditions `db` skips ask nothing.
    pub(crate) fn db_text(
        &self,
        rows: &[(String, Fields)],
        db: &DbRules<'_>,
        order: bool,
    ) -> Result<DbText, String> {
        // One question set per collation: the instance's, and each one a typed field declares.
        #[derive(Default)]
        struct Group {
            rank: std::collections::BTreeSet<String>,
            contains: Vec<(String, Vec<String>)>,
            conds: Vec<usize>,
        }
        let mut groups: BTreeMap<CollName, Group> = BTreeMap::new();
        let value = |c: &Cond, id: &str, f: &Fields| match sort_key(
            &c.field, &c.kind, c.wide, id, false, f,
        ) {
            Some(Key::Str(s)) => Some(s),
            _ => None,
        };
        for (i, c) in self.conds.iter().enumerate() {
            if db.skips(i) || !text_ruled(&c.field, &c.kind) || c.bucket.is_some() {
                continue;
            }
            let g = groups
                .entry(self.coll_of(&c.field, &db.coll).clone())
                .or_default();
            match &c.op {
                Op::Gt(Key::Str(b))
                | Op::Gte(Key::Str(b))
                | Op::Lt(Key::Str(b))
                | Op::Lte(Key::Str(b)) => {
                    g.rank.insert(b.clone());
                    g.rank
                        .extend(rows.iter().filter_map(|(id, f)| value(c, id, f)));
                }
                Op::Contains { raw, .. } => {
                    let hay: std::collections::BTreeSet<String> =
                        rows.iter().filter_map(|(id, f)| value(c, id, f)).collect();
                    g.contains.push((raw.clone(), hay.into_iter().collect()));
                    g.conds.push(i);
                }
                _ => {}
            }
        }
        if order {
            for s in &self.order {
                if text_ruled(&s.field, &s.kind) {
                    groups
                        .entry(self.coll_of(&s.field, &db.coll).clone())
                        .or_default()
                        .rank
                        .extend(rows.iter().filter_map(|(id, f)| {
                            match sort_key(&s.field, &s.kind, s.wide, id, false, f) {
                                Some(Key::Str(v)) => Some(v),
                                _ => None,
                            }
                        }));
                }
            }
        }
        // The bound of a cursor is compared with the rows, so its texts are ranked too, in the
        // collation of their field.
        if let Some(b) = &self.bound {
            for (s, k) in self.order.iter().zip(&b.keys) {
                if order
                    && text_ruled(&s.field, &s.kind)
                    && let Some(Key::Str(v)) = k
                {
                    groups
                        .entry(self.coll_of(&s.field, &db.coll).clone())
                        .or_default()
                        .rank
                        .insert(v.clone());
                }
            }
        }
        let mut text = DbText::new(db.coll.clone(), self.colls.clone());
        for (coll, g) in groups {
            let ask = TextAsk {
                coll: None,
                rank: g.rank.into_iter().collect(),
                contains: g.contains,
            };
            let answer = db.ask_in(&coll, ask.clone())?;
            text.add(&coll, ask, &g.conds, answer)?;
        }
        Ok(text)
    }

    /// Does the evaluation of `rows` under the database's text rules need answers for its
    /// conditions (a text range or `contains` the database did not check)?
    pub(crate) fn needs_text_answers(&self, db: &DbRules<'_>) -> bool {
        self.conds.iter().enumerate().any(|(i, c)| {
            !db.skips(i)
                && c.bucket.is_none()
                && text_ruled(&c.field, &c.kind)
                && matches!(
                    c.op,
                    Op::Gt(_) | Op::Gte(_) | Op::Lt(_) | Op::Lte(_) | Op::Contains { .. }
                )
        })
    }

    pub(crate) fn matches(&self, id: &str, f: &Fields) -> bool {
        self.matches_with(id, f, None, &|_| false)
    }

    /// Does the record meet the conditions that `skip` does not name? With `db`, text ranges and
    /// `contains` follow the database's answers; equality and `in` are byte equality under both
    /// rules (the collations of the database's rules are deterministic).
    pub(crate) fn matches_with(
        &self,
        id: &str,
        f: &Fields,
        db: Option<&DbText>,
        skip: &dyn Fn(usize) -> bool,
    ) -> bool {
        self.conds.iter().enumerate().all(|(i, c)| {
            if skip(i) {
                return true;
            }
            let key = if c.field == "id" {
                Some(id_key(
                    id,
                    self.id_int && !matches!(c.op, Op::Contains { .. }),
                ))
            } else if let Some(b) = &c.bucket {
                f.get(&c.field)
                    .and_then(|v| bucket_key(&c.kind, c.wide, v, b))
            } else {
                f.get(&c.field)
                    .and_then(|v| stored_key_w(&c.kind, c.wide, v))
            };
            let ruled = db.filter(|_| c.bucket.is_none() && text_ruled(&c.field, &c.kind));
            let cmp = |k: &Key, x: &Key| match (ruled, k, x) {
                (Some(t), Key::Str(a), Key::Str(b)) => t.compare(&c.field, a, b),
                _ => k.cmp(x),
            };
            match (&c.op, key) {
                (Op::IsNull(want), k) => k.is_none() == *want,
                (Op::Ne(x), k) => k.as_ref() != Some(x),
                (_, None) => false,
                (Op::Eq(x), Some(k)) => k == *x,
                (Op::In(xs), Some(k)) => xs.contains(&k),
                (Op::Gt(x), Some(k)) => cmp(&k, x) == Ordering::Greater,
                (Op::Gte(x), Some(k)) => cmp(&k, x) != Ordering::Less,
                (Op::Lt(x), Some(k)) => cmp(&k, x) == Ordering::Less,
                (Op::Lte(x), Some(k)) => cmp(&k, x) != Ordering::Greater,
                (Op::Contains { lower, .. }, Some(Key::Str(s))) => match ruled {
                    Some(t) => t.contains(i, &s),
                    None => s.to_lowercase().contains(lower.as_str()),
                },
                (Op::Contains { .. }, Some(_)) => false,
            }
        })
    }
}

/// A key as a cursor holds it: a number, or text (a decimal is its canonical text).
pub fn key_to_json(k: &Key) -> J {
    match k {
        Key::Int(i) => J::from(*i),
        Key::Dec(d) => J::from(d.to_string()),
        Key::Str(s) => J::from(s.as_str()),
        // A number of 128 bits is no JSON number: its digits are the text (the cursor of a page
        // that ends on a date beyond the year 9999 or on `infinity`).
        Key::Wide(k) => J::from(k.to_string()),
    }
}

/// Text and long text follow the text rules; the id, refs and every other kind compare by their
/// typed key (byte order for the id and refs, which is also the order of PostgreSQL's `uuid`). The
/// id of a record at the end of a path (`customer.id`) is an id too.
pub(crate) fn text_ruled(field: &str, kind: &FieldKind) -> bool {
    field != "id"
        && !field.ends_with(".id")
        && matches!(kind, FieldKind::Text | FieldKind::LongText)
}

/// The path `name` (it has a dot) as the caller may follow it, or the error of a field that does
/// not exist. `root_usable` is the test of the first model's fields, `env` the registry and the
/// caller's right to read the others.
fn resolve_path(
    def: &ModelDef,
    name: &str,
    root_usable: &dyn Fn(&str) -> bool,
    env: Option<&PathEnv<'_>>,
) -> Result<PathInfo, String> {
    let bad = || unknown(def, name);
    let Some(env) = env else {
        return Err(bad());
    };
    let parts: Vec<&str> = name.split('.').collect();
    if parts.iter().any(|p| p.is_empty()) {
        return Err(bad());
    }
    if parts.len() - 1 > MAX_PATH_HOPS {
        return Err(format!(
            "{}.{name}: a path follows at most {MAX_PATH_HOPS} references",
            def.name
        ));
    }
    let mut hops: Vec<Hop> = Vec::new();
    let mut here: Option<Arc<ModelDef>> = None;
    for (i, part) in parts.iter().enumerate() {
        let cur: &ModelDef = here.as_deref().unwrap_or(def);
        let usable = |n: &str| {
            if i == 0 {
                root_usable(n)
            } else {
                (env.usable)(cur, n)
            }
        };
        if i + 1 == parts.len() {
            let kind = if *part == "id" {
                FieldKind::Text
            } else {
                if !usable(part) {
                    return Err(bad());
                }
                let f = cur
                    .fields
                    .iter()
                    .find(|f| f.name == *part)
                    .ok_or_else(bad)?;
                if f.computed.is_some() {
                    return Err(format!(
                        "{}.{name}: a path cannot end at a computed field",
                        def.name
                    ));
                }
                f.kind.clone()
            };
            let typed = cur.ext.typed.as_ref().map(|t| &t.0);
            let coll = typed
                .and_then(|t| t.fields.iter().find(|f| f.name == *part))
                .and_then(|f| f.collation.as_deref())
                .and_then(|c| CollName::new(c).ok());
            // The database reads the key of an integer-keyed model as a number, and the evaluator
            // reads the value of a path as the text it holds. Rather than answer with a different
            // order or comparison, the key at the end of such a path is refused (Q254).
            if *part == "id" && typed.is_some_and(|t| t.id_type.is_integer()) {
                return Err(format!(
                    "{}.{name}: a path cannot end at the key of a model whose key is an integer",
                    def.name
                ));
            }
            return Ok(PathInfo {
                hops,
                leaf: (*part).to_string(),
                wide: is_wide(cur, &kind),
                kind,
                coll,
            });
        }
        if !usable(part) {
            return Err(bad());
        }
        let f = cur
            .fields
            .iter()
            .find(|f| f.name == *part)
            .filter(|f| f.computed.is_none())
            .ok_or_else(bad)?;
        let target = f
            .kind
            .target()
            .and_then(|t| (env.lookup)(t))
            .ok_or_else(bad)?;
        // The caller may list the model it follows a reference to, or the path is not there.
        if !(env.may_list)(&target) {
            return Err(bad());
        }
        hops.push(Hop {
            via: f.name,
            model: target.name,
        });
        here = Some(target);
    }
    Err(bad())
}

fn sort_key(
    field: &str,
    kind: &FieldKind,
    wide: bool,
    id: &str,
    id_int: bool,
    f: &Fields,
) -> Option<Key> {
    if field == "id" {
        return Some(id_key(id, id_int));
    }
    f.get(field).and_then(|v| stored_key_w(kind, wide, v))
}

/// The key of a record id: its text, or its number for a typed model whose key is an integer
/// (D104 Decision 5 (d): ids then compare and order as numbers, as the database does).
fn id_key(id: &str, id_int: bool) -> Key {
    match id_int.then(|| id.parse::<i64>()) {
        Some(Ok(n)) => Key::Int(n),
        _ => Key::Str(id.to_string()),
    }
}

/// A filter operand on the integer key of a model, as the number it is. A text that is not a
/// whole number is refused, as the database refuses to read it as the key's type.
fn int_operand(def: &ModelDef, k: Key) -> Result<Key, String> {
    match k {
        Key::Str(s) => s.parse::<i64>().map(Key::Int).map_err(|_| {
            format!(
                "filter on {}.id: {s:?} is not a whole number (the key of this model is an integer)",
                def.name
            )
        }),
        other => Ok(other),
    }
}

/// `op` on the integer key of a model: its operands as numbers.
fn int_op(def: &ModelDef, op: Op) -> Result<Op, String> {
    Ok(match op {
        Op::Eq(k) => Op::Eq(int_operand(def, k)?),
        Op::Ne(k) => Op::Ne(int_operand(def, k)?),
        Op::Gt(k) => Op::Gt(int_operand(def, k)?),
        Op::Gte(k) => Op::Gte(int_operand(def, k)?),
        Op::Lt(k) => Op::Lt(int_operand(def, k)?),
        Op::Lte(k) => Op::Lte(int_operand(def, k)?),
        Op::In(keys) => Op::In(
            keys.into_iter()
                .map(|k| int_operand(def, k))
                .collect::<Result<_, _>>()?,
        ),
        other => other,
    })
}

/// `op` on a `uuid` column of a typed model (or on a `uuid` key), its operands in the one form the
/// column holds: the database reads `A0EE...`, `{a0ee...}` and the form without hyphens as the
/// same uuid, so a filter on any of them finds the record. An operand that is no uuid is left as
/// it is and finds nothing (the database would refuse to read it).
fn uuid_op(def: &ModelDef, name: &str, op: Op) -> Op {
    let Some(typed) = def.ext.typed.as_ref().map(|t| &t.0) else {
        return op;
    };
    let is_uuid = if name == "id" {
        typed.id_type == obop_storage::typed::IdType::Uuid
    } else {
        typed
            .field(name)
            .is_some_and(|f| f.ty == obop_storage::typed::PgType::Uuid)
    };
    if !is_uuid {
        return op;
    }
    let canon = |k: Key| match k {
        Key::Str(s) => Key::Str(obop_storage::typed_num::uuid_canonical(&s).unwrap_or(s)),
        other => other,
    };
    match op {
        Op::Eq(k) => Op::Eq(canon(k)),
        Op::Ne(k) => Op::Ne(canon(k)),
        Op::Gt(k) => Op::Gt(canon(k)),
        Op::Gte(k) => Op::Gte(canon(k)),
        Op::Lt(k) => Op::Lt(canon(k)),
        Op::Lte(k) => Op::Lte(canon(k)),
        Op::In(keys) => Op::In(keys.into_iter().map(canon).collect()),
        other => other,
    }
}

/// Does this model key its records by an integer (a typed model with `id_type` bigint, integer
/// or smallint)?
fn int_key_model(def: &ModelDef) -> bool {
    def.ext
        .typed
        .as_ref()
        .is_some_and(|t| t.0.id_type.is_integer())
}

/// Text and long text sort by collation; ids, refs and everything else by their typed key.
fn cmp_sort(
    text: &dyn Fn(&str, &str, &str) -> Ordering,
    kind: &FieldKind,
    field: &str,
    a: &Key,
    b: &Key,
) -> Ordering {
    match (a, b) {
        (Key::Str(x), Key::Str(y)) if text_ruled(field, kind) => text(field, x, y),
        _ => a.cmp(b),
    }
}

fn parse_cond(
    def: &ModelDef,
    item: &Value,
    field: &dyn Fn(&str) -> Result<FieldKind, String>,
    wide_of: &dyn Fn(&str, &FieldKind) -> bool,
    zones: &Zones,
) -> Result<Cond, String> {
    let Value::Map(c) = item else {
        return Err("each filter must be an object {field, op, value}".into());
    };
    for k in c.keys() {
        if !["field", "op", "value", "bucket", "zone"].contains(&k.as_str()) {
            return Err(format!(
                "unknown filter key {k:?} (use field, op, value, and for a date or datetime bucket and zone)"
            ));
        }
    }
    let Some(Value::Text(name)) = c.get("field") else {
        return Err("each filter needs a field".into());
    };
    let kind = field(name)?;
    let wide = wide_of(name, &kind);
    // A json and a text_list field have no sort key (D104 Decision 4): a filter on one is refused.
    if matches!(kind, FieldKind::Json | FieldKind::TextList) {
        return Err(format!(
            "filter on {}.{name}: a {} field has no sort key and cannot be filtered",
            def.name,
            kind.name()
        ));
    }
    let Some(Value::Text(op)) = c.get("op") else {
        return Err(format!("each filter needs an op ({OPS})"));
    };
    let value = c.get("value").unwrap_or(&Value::Null);
    let bucket = bucketed(def, name, &kind, c, zones)?;
    let one = |v: &Value| -> Result<Key, String> {
        if *v == Value::Null {
            return Err(format!(
                "filter on {}.{name}: use is_null to test for empty",
                def.name
            ));
        }
        match &bucket {
            // A bucketed condition compares period labels, which sort in time order as text. On a
            // typed model the label names the period on the calendar (a year beyond 9999 or
            // before 1 AD does not sort as text), and `infinity` is the bucket of `infinity`.
            Some(b) => match v {
                Value::Text(t) if wide => match obop_values::wide::bucket_parse(t, b.bucket) {
                    Some(k) => Ok(Key::Wide(k)),
                    None => Err(format!(
                        "filter on {}.{name}: with bucket {} the value must be a {} label of a period that exists, such as {}",
                        def.name,
                        b.bucket.name(),
                        b.bucket.name(),
                        obop_values::wide::bucket_label(
                            obop_values::wide::bucket_of_days(19_000, b.bucket),
                            b.bucket
                        )
                    )),
                },
                Value::Text(t) if label_ok(b.bucket, t) => Ok(Key::Str(t.clone())),
                _ => Err(format!(
                    "filter on {}.{name}: with bucket {} the value must be a {} label such as {}",
                    def.name,
                    b.bucket.name(),
                    b.bucket.name(),
                    match b.bucket {
                        Bucket::Day => "2026-04-01",
                        Bucket::Week => "2026-03-30 (the Monday)",
                        Bucket::IsoWeek => "2026-W14",
                        Bucket::Month => "2026-04",
                        Bucket::Quarter => "2026-Q2",
                        Bucket::Year => "2026",
                    }
                )),
            },
            None => operand(def.name, name, &kind, wide, v),
        }
    };
    let ranged = !matches!(kind, FieldKind::Ref(_) | FieldKind::Bool);
    let op = match op.as_str() {
        "eq" => Op::Eq(one(value)?),
        "ne" => Op::Ne(one(value)?),
        "in" => {
            let Value::List(vs) = value else {
                return Err(format!(
                    "filter on {}.{name}: `in` needs an array",
                    def.name
                ));
            };
            if vs.len() > MAX_IN {
                return Err(format!("`in` takes at most {MAX_IN} values"));
            }
            Op::In(vs.iter().map(&one).collect::<Result<_, _>>()?)
        }
        "contains" => {
            if !matches!(kind, FieldKind::Text | FieldKind::LongText) || bucket.is_some() {
                return Err(format!(
                    "filter on {}.{name}: contains only works on text fields",
                    def.name
                ));
            }
            match value {
                Value::Text(t) => {
                    no_nul(def.name, name, t)?;
                    Op::Contains {
                        raw: t.clone(),
                        lower: t.to_lowercase(),
                    }
                }
                _ => {
                    return Err(format!(
                        "filter on {}.{name}: contains needs a string",
                        def.name
                    ));
                }
            }
        }
        "gt" | "gte" | "lt" | "lte" => {
            if !ranged {
                return Err(format!(
                    "filter on {}.{name}: {op} does not apply to {} fields",
                    def.name,
                    kind.name()
                ));
            }
            let k = one(value)?;
            match op.as_str() {
                "gt" => Op::Gt(k),
                "gte" => Op::Gte(k),
                "lt" => Op::Lt(k),
                _ => Op::Lte(k),
            }
        }
        "is_null" => Op::IsNull(match value {
            Value::Null => true,
            Value::Bool(b) => *b,
            _ => {
                return Err(format!(
                    "filter on {}.{name}: is_null takes true or false",
                    def.name
                ));
            }
        }),
        other => return Err(format!("unknown op {other:?} (use {OPS})")),
    };
    let op = if name == "id" && int_key_model(def) {
        int_op(def, op)?
    } else {
        op
    };
    let op = uuid_op(def, name, op);
    Ok(Cond {
        field: name.clone(),
        kind,
        wide,
        op,
        bucket,
    })
}

/// The `bucket` and `zone` of a condition, checked against the kind of the field.
fn bucketed(
    def: &ModelDef,
    name: &str,
    kind: &FieldKind,
    c: &std::collections::BTreeMap<String, Value>,
    zones: &Zones,
) -> Result<Option<Bucketed>, String> {
    let at = || format!("filter on {}.{name}", def.name);
    let given = |k: &str| c.get(k).filter(|v| **v != Value::Null);
    let Some(b) = given("bucket") else {
        if given("zone").is_some() {
            return Err(format!("{}: zone needs a bucket", at()));
        }
        return Ok(None);
    };
    if !matches!(kind, FieldKind::Date | FieldKind::Datetime) {
        return Err(format!(
            "{}: bucket only applies to date and datetime fields",
            at()
        ));
    }
    let bucket = match b {
        Value::Text(t) => Bucket::parse(t),
        _ => None,
    }
    .ok_or_else(|| format!("{}: bucket must be {}", at(), Bucket::NAMES))?;
    let zone = match (kind, given("zone")) {
        (FieldKind::Datetime, None) => Some(zones.zone(None).map_err(|e| e.to_string())?),
        (FieldKind::Datetime, Some(Value::Text(z))) => {
            Some(zones.zone(Some(z)).map_err(|e| format!("{}: {e}", at()))?)
        }
        (FieldKind::Datetime, Some(_)) => {
            return Err(format!("{}: zone must be an IANA time zone name", at()));
        }
        (_, Some(_)) => {
            return Err(format!(
                "{}: a date has no time zone; zone only applies to datetime fields",
                at()
            ));
        }
        (_, None) => None,
    };
    Ok(Some(Bucketed { bucket, zone }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use obop_types::DataClass;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    fn field(name: &'static str, kind: FieldKind) -> obop_registry::FieldDef {
        obop_registry::FieldDef::new(name, "d", DataClass::None, false, "t.user").kind(kind)
    }

    fn model() -> ModelDef {
        ModelDef {
            name: "t_thing",
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            fields: vec![
                field("title", FieldKind::Text),
                field("notes", FieldKind::LongText),
                field("owner", FieldKind::Ref("t_user")),
                field("state", FieldKind::Select(Arc::from(vec!["open", "done"]))),
                field("due", FieldKind::Date),
                field(
                    "price",
                    FieldKind::Decimal {
                        precision: 12,
                        scale: 2,
                        round: None,
                    },
                ),
                field("at", FieldKind::Datetime),
            ],
            commands: vec![],
            access: None,
            ext: Default::default(),
        }
    }

    fn text(s: &str) -> Value {
        Value::Text(s.into())
    }

    fn map(pairs: Vec<(&str, Value)>) -> Value {
        Value::Map(
            pairs
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect::<BTreeMap<_, _>>(),
        )
    }

    fn parse(filter: Vec<Value>) -> Result<Query, String> {
        Query::parse(
            &model(),
            &map(vec![("filter", Value::List(filter))]),
            &|_| true,
        )
    }

    fn cond(field: &str, op: &str, value: Value) -> Value {
        map(vec![
            ("field", text(field)),
            ("op", text(op)),
            ("value", value),
        ])
    }

    #[test]
    fn a_nul_in_a_filter_value_is_refused_wherever_a_text_is_compared() {
        for field in ["title", "notes", "owner", "id"] {
            for op in ["eq", "ne", "gt", "gte", "lt", "lte", "contains"] {
                if field == "owner" && matches!(op, "gt" | "gte" | "lt" | "lte" | "contains") {
                    continue; // a ref has no range and no contains
                }
                for bad in ["\0", "a\0", "\0b", "a\0b", "caf\u{e9}\0"] {
                    let e = parse(vec![cond(field, op, text(bad))]).unwrap_err();
                    assert_eq!(
                        e,
                        format!("filter on t_thing.{field}: text cannot contain NUL"),
                        "{field} {op} {bad:?}"
                    );
                }
            }
            // Inside `in`, in any position.
            for list in [vec!["\0"], vec!["a", "b\0"], vec!["\0", "a"]] {
                let items = list.into_iter().map(text).collect();
                let e = parse(vec![cond(field, "in", Value::List(items))]).unwrap_err();
                assert!(e.ends_with("text cannot contain NUL"), "{field}: {e}");
            }
            // Text without a NUL is as welcome as before, including its odd characters.
            for ok in [
                "",
                "a b",
                "%_\\'\"",
                "\u{fffd}",
                "\u{1}",
                "caf\u{e9}",
                "\u{10ffff}",
            ] {
                parse(vec![cond(field, "eq", text(ok))]).unwrap_or_else(|e| panic!("{ok:?}: {e}"));
            }
        }
        // Kinds that cannot hold a NUL anyway keep their own error.
        for (f, bad) in [
            ("state", "\0"),
            ("due", "2026-01-01\0"),
            ("price", "1\0"),
            ("at", "x\0"),
        ] {
            let e = parse(vec![cond(f, "eq", text(bad))]).unwrap_err();
            assert!(!e.contains("NUL"), "{f}: {e}");
        }
        // The empty-check is untouched.
        parse(vec![cond("title", "is_null", Value::Bool(true))]).unwrap();
    }

    #[test]
    fn a_stored_instant_counts_only_in_its_canonical_form() {
        let at = |s: &str| stored_key(&FieldKind::Datetime, &J::from(s));
        let micros = |s: &str| Instant::parse(s).unwrap().micros();
        for ok in [
            "2026-03-29T01:30:00.000000Z",
            "0001-01-01T00:00:00.000000Z",
            "9999-12-31T23:59:59.999999Z",
            "2024-02-29T12:00:00.123456Z",
        ] {
            assert_eq!(at(ok), Some(Key::Int(micros(ok))), "{ok}");
        }
        // Valid RFC 3339, but not what the stores write: the other spellings are empty.
        for other in [
            "2026-03-29T01:30:00Z",
            "2026-03-29T01:30:00.5Z",
            "2026-03-29T03:30:00.000000+02:00",
            "2026-03-29T01:30:00.000000-00:00",
            "2026-03-29t01:30:00.000000Z",
            "2026-03-29T01:30:00.000000z",
            "2026-03-29 01:30:00.000000Z",
            " 2026-03-29T01:30:00.000000Z",
            "2026-03-29T01:30:00.000000Z ",
            "2026-03-29T01:30:00.000000Z\n",
            "2026-02-30T01:30:00.000000Z",
            "2026-03-29T24:00:00.000000Z",
            "2026-03-29T23:60:00.000000Z",
            "2026-03-29T23:59:60.000000Z",
            "0000-01-01T00:00:00.000000Z",
            "\u{ff12}026-03-29T01:30:00.000000Z",
            "",
        ] {
            assert_eq!(at(other), None, "{other:?}");
        }
        assert_eq!(at("not a time"), None);
        assert_eq!(stored_key(&FieldKind::Datetime, &J::from(5)), None);
        // The bucket filter reads stored instants the same way.
        let b = Bucketed {
            bucket: Bucket::Day,
            zone: Some(Zones::default().zone(None).unwrap()),
        };
        let canonical = J::from("2026-03-29T01:30:00.000000Z");
        assert!(bucket_key(&FieldKind::Datetime, false, &canonical, &b).is_some());
        let other = J::from("2026-03-29T01:30:00Z");
        assert!(bucket_key(&FieldKind::Datetime, false, &other, &b).is_none());
    }

    #[test]
    fn a_stored_decimal_counts_when_the_strict_grammar_accepts_it() {
        // The rule of the SQL slot too: grammar and limits of Decimal::parse, whatever the scale
        // the field declares (that is checked when a value is written).
        let kind = FieldKind::Decimal {
            precision: 12,
            scale: 2,
            round: None,
        };
        let d = |s: &str| stored_key(&kind, &J::from(s));
        let val = |s: &str| Some(Key::Dec(Decimal::parse(s).unwrap()));
        let nines = "9".repeat(38);
        for ok in [
            "0",
            "-0",
            "7",
            "-0.05",
            "12.3400",
            "007.5",
            "1.234567890123",
            &nines,
        ] {
            assert_eq!(d(ok), val(ok), "{ok}");
        }
        assert_eq!(d("1.50"), d("1.5"), "compared by value, not by scale");
        let long = format!("0.{}1", "0".repeat(37)); // 38 fractional digits: the most
        assert!(d(&long).is_some());
        let (too_many, too_fine, too_long) = (
            "9".repeat(39),
            format!("0.{}1", "0".repeat(38)), // 39 fractional digits
            format!("1{}", "0".repeat(80)),   // 81 characters
        );
        for bad in [
            "", "-", "+5", ".5", "5.", "1e3", "1E3", " 1", "1 ", "1\n", "1,5", "NaN", "Infinity",
            "0x10", "\u{ff11}", "\u{661}", "1_000", "--1", "1.2.3", &too_many, &too_fine,
            &too_long,
        ] {
            assert_eq!(d(bad), None, "{bad:?}");
        }
        assert_eq!(
            stored_key(&kind, &J::from(5)),
            None,
            "a number is not a decimal"
        );
        assert_eq!(stored_key(&kind, &J::from(5.5)), None);
    }

    #[test]
    fn every_kind_has_a_slot_that_reads_it_like_stored_key() {
        let all: Vec<(FieldKind, Option<Slot>)> = vec![
            (FieldKind::Text, Some(Slot::Str)),
            (FieldKind::LongText, Some(Slot::Str)),
            (FieldKind::Ref("x"), Some(Slot::Str)),
            (FieldKind::Number, Some(Slot::Int)),
            (FieldKind::Money, Some(Slot::Int)),
            (FieldKind::Bool, Some(Slot::Bool)),
            (FieldKind::Date, Some(Slot::Date)),
            (FieldKind::Datetime, Some(Slot::Instant)),
            (
                FieldKind::Decimal {
                    precision: 5,
                    scale: 2,
                    round: None,
                },
                Some(Slot::Dec),
            ),
            (FieldKind::Select(Arc::from(vec!["a"])), Some(Slot::SelPos)),
            (FieldKind::Image(0), None),
            (FieldKind::File(0), None),
            // D104 Decision 2: a numeric is read as a number, and a json and a text_list have no
            // sort key.
            (FieldKind::Numeric, Some(Slot::Dec)),
            (FieldKind::Json, None),
            (FieldKind::TextList, None),
        ];
        for (kind, slot) in &all {
            assert_eq!(slot_of(kind), *slot, "{kind:?}");
        }
        // Images, files, json and text_list have no key at all, whatever is stored.
        for v in [
            J::from("a"),
            J::from(1),
            J::Null,
            J::from(true),
            serde_json::json!(["a", null]),
        ] {
            assert_eq!(stored_key(&FieldKind::Image(0), &v), None);
            assert_eq!(stored_key(&FieldKind::File(0), &v), None);
            assert_eq!(stored_key(&FieldKind::Json, &v), None);
            assert_eq!(stored_key(&FieldKind::TextList, &v), None);
        }
        // A numeric compares as a number whatever its scale.
        assert_eq!(
            stored_key(&FieldKind::Numeric, &J::from("1.50")),
            stored_key(&FieldKind::Numeric, &J::from("1.5"))
        );
        assert!(
            stored_key(&FieldKind::Numeric, &J::from("10"))
                > stored_key(&FieldKind::Numeric, &J::from("2"))
        );
    }

    #[test]
    fn the_parts_of_a_parsed_query_are_what_was_asked() {
        let q = Query::parse(
            &model(),
            &map(vec![
                ("filter", Value::List(vec![cond("title", "eq", text("a"))])),
                (
                    "order",
                    Value::List(vec![map(vec![
                        ("field", text("due")),
                        ("dir", text("desc")),
                    ])]),
                ),
                ("limit", Value::Int(7)),
                ("offset", Value::Int(3)),
                ("lang", text("sv")),
            ]),
            &|_| true,
        )
        .unwrap();
        let p = q.parts();
        assert_eq!(
            (p.conds.len(), p.order.len(), p.limit, p.offset),
            (1, 1, Some(7), 3)
        );
        assert!(p.order[0].desc && p.order[0].field == "due");
        assert!(matches!(&p.conds[0].op, Op::Eq(Key::Str(s)) if s == "a"));
        assert_eq!(p.lang.map(ToString::to_string).as_deref(), Some("sv"));
    }

    // ---- paths (D105 Decision 6) ------------------------------------------------------------

    /// A user with a boss (a reference to a user), an age and a computed field.
    fn user() -> Arc<ModelDef> {
        Arc::new(ModelDef {
            name: "t_user",
            description: "d",
            read_group: "t.hr",
            write_group: "t.hr",
            fields: vec![
                field("name", FieldKind::Text),
                field("boss", FieldKind::Ref("t_user")),
                field("age", FieldKind::Number),
                field("next_age", FieldKind::Number).computed("age + 1"),
                field("badge", FieldKind::Image(0)),
            ],
            commands: vec![],
            access: None,
            ext: Default::default(),
        })
    }

    /// A model with nine references to itself, for the limit of joins.
    fn wide() -> Arc<ModelDef> {
        let names = ["a1", "a2", "a3", "a4", "a5", "a6", "a7", "a8", "a9"];
        let mut fields: Vec<_> = names
            .into_iter()
            .map(|n| field(n, FieldKind::Ref("t_wide")))
            .collect();
        fields.push(field("label", FieldKind::Text));
        Arc::new(ModelDef {
            name: "t_wide",
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            fields,
            commands: vec![],
            access: None,
            ext: Default::default(),
        })
    }

    fn registry(n: &str) -> Option<Arc<ModelDef>> {
        match n {
            "t_user" => Some(user()),
            "t_wide" => Some(wide()),
            "t_keyed" => Some(keyed()),
            _ => None,
        }
    }

    /// A typed model whose key is a bigint (D104).
    fn keyed() -> Arc<ModelDef> {
        use obop_storage::typed::{IdDefault, IdType, TypedSpec};
        let mut def = ModelDef {
            name: "t_keyed",
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            fields: vec![field("label", FieldKind::Text)],
            commands: vec![],
            access: None,
            ext: Default::default(),
        };
        let spec = TypedSpec::new(
            def.name,
            IdType::BigInt,
            IdDefault::Sequence,
            vec![obop_storage::typed::TypedField::new(
                "label",
                obop_storage::typed::PgType::Text,
            )],
            vec![],
        )
        .unwrap();
        def.ext.typed = Some(obop_registry::TypedDecl(Arc::new(spec)));
        Arc::new(def)
    }

    /// A model with a reference to the integer-keyed model.
    fn tick() -> ModelDef {
        ModelDef {
            name: "t_tick",
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            fields: vec![field("keyed", FieldKind::Ref("t_keyed"))],
            commands: vec![],
            access: None,
            ext: Default::default(),
        }
    }

    /// `usable` for fields of the first model, and what the caller may do on the others.
    fn parse_path(
        def: &ModelDef,
        filter: Vec<Value>,
        root_usable: &dyn Fn(&str) -> bool,
        may_list: &dyn Fn(&ModelDef) -> bool,
        usable: &dyn Fn(&ModelDef, &str) -> bool,
        order: Vec<(&str, &str)>,
    ) -> Result<Query, String> {
        let env = PathEnv {
            lookup: &registry,
            may_list,
            usable,
        };
        let mut input = vec![("filter", Value::List(filter))];
        input.push((
            "order",
            Value::List(
                order
                    .into_iter()
                    .map(|(f, d)| map(vec![("field", text(f)), ("dir", text(d))]))
                    .collect(),
            ),
        ));
        Query::parse_with(def, &map(input), root_usable, &Zones::default(), Some(&env))
    }

    fn open(def: &ModelDef, filter: Vec<Value>, order: Vec<(&str, &str)>) -> Result<Query, String> {
        parse_path(def, filter, &|_| true, &|_| true, &|_, _| true, order)
    }

    #[test]
    fn a_path_is_up_to_three_references_and_a_field() {
        let def = model();
        let q = open(
            &def,
            vec![
                cond("owner.name", "eq", text("ann")),
                cond("owner.boss.boss.age", "gt", Value::Int(3)),
                cond("owner.id", "eq", text("u1")),
            ],
            vec![("owner.boss.name", "desc")],
        )
        .unwrap();
        let p = q.paths();
        assert_eq!(p.len(), 4);
        let one = &p["owner.name"];
        assert_eq!(one.hops.len(), 1);
        assert_eq!((one.hops[0].via, one.hops[0].model), ("owner", "t_user"));
        assert_eq!(one.leaf, "name");
        assert_eq!(one.kind, FieldKind::Text);
        let three = &p["owner.boss.boss.age"];
        assert_eq!(three.hops.len(), 3);
        assert_eq!(three.kind, FieldKind::Number);
        assert_eq!(p["owner.id"].leaf, "id");
        assert_eq!(p["owner.id"].kind, FieldKind::Text);
        assert!(q.has_paths());
        // Plain names are not paths.
        let plain = open(&def, vec![cond("title", "eq", text("x"))], vec![]).unwrap();
        assert!(!plain.has_paths());
        // A fourth reference has its own message, whatever the caller may read.
        let e = open(
            &def,
            vec![cond("owner.boss.boss.boss.name", "eq", text("x"))],
            vec![],
        )
        .unwrap_err();
        assert!(e.contains("at most 3 references"), "{e}");
    }

    #[test]
    fn without_a_registry_a_path_is_a_field_that_does_not_exist() {
        let def = model();
        let input = map(vec![(
            "filter",
            Value::List(vec![cond("owner.name", "eq", text("ann"))]),
        )]);
        let e = Query::parse(&def, &input, &|_| true).unwrap_err();
        assert_eq!(e, "unknown field t_thing.owner.name");
        let e = Query::parse_in(&def, &input, &|_| true, &Zones::default()).unwrap_err();
        assert_eq!(e, "unknown field t_thing.owner.name");
    }

    #[test]
    fn a_path_cannot_end_at_the_integer_key_of_a_typed_model() {
        // The database orders and compares such a key as a number and the evaluator reads the
        // value of a path as text, so the key is refused (Q254) rather than answered differently.
        // A text field of the same model is allowed.
        let def = tick();
        let f = |p: &str| vec![cond(p, "is_null", Value::Bool(true))];
        let e = open(&def, f("keyed.id"), vec![]).unwrap_err();
        assert!(
            e.contains("cannot end at the key of a model whose key is an integer"),
            "{e}"
        );
        let e = open(&def, vec![], vec![("keyed.id", "asc")]).unwrap_err();
        assert!(e.contains("whose key is an integer"), "{e}");
        assert!(open(&def, f("keyed.label"), vec![]).is_ok());
    }

    #[test]
    fn a_path_the_caller_may_not_follow_is_unknown_field() {
        let def = model();
        let f = |p: &str| vec![cond(p, "is_null", Value::Bool(true))];
        let unknown = "unknown field t_thing.";
        // A reference the caller may not read, a model it may not list, a last field it may not
        // read, and names that are not there: one error.
        let cases: Vec<(String, Result<Query, String>)> = vec![
            (
                "owner.name".into(),
                parse_path(
                    &def,
                    f("owner.name"),
                    &|n| n != "owner",
                    &|_| true,
                    &|_, _| true,
                    vec![],
                ),
            ),
            (
                "owner.name".into(),
                parse_path(
                    &def,
                    f("owner.name"),
                    &|_| true,
                    &|m| m.name != "t_user",
                    &|_, _| true,
                    vec![],
                ),
            ),
            (
                "owner.age".into(),
                parse_path(
                    &def,
                    f("owner.age"),
                    &|_| true,
                    &|_| true,
                    &|_, n| n != "age",
                    vec![],
                ),
            ),
            (
                "owner.boss.name".into(),
                parse_path(
                    &def,
                    f("owner.boss.name"),
                    &|_| true,
                    &|_| true,
                    &|_, n| n != "boss",
                    vec![],
                ),
            ),
            ("owner.nosuch".into(), open(&def, f("owner.nosuch"), vec![])),
            ("nosuch.name".into(), open(&def, f("nosuch.name"), vec![])),
            ("title.name".into(), open(&def, f("title.name"), vec![])),
            ("owner.".into(), open(&def, f("owner."), vec![])),
            (".name".into(), open(&def, f(".name"), vec![])),
            ("owner..name".into(), open(&def, f("owner..name"), vec![])),
            // The same in an order.
            (
                "owner.age".into(),
                parse_path(
                    &def,
                    vec![],
                    &|_| true,
                    &|_| true,
                    &|_, n| n != "age",
                    vec![("owner.age", "asc")],
                ),
            ),
        ];
        for (name, got) in cases {
            let e = got.unwrap_err();
            assert_eq!(e, format!("{unknown}{name}"), "{name}");
        }
        // A computed field cannot end a path, and a computed field is not a step either.
        let e = open(&def, f("owner.next_age"), vec![]).unwrap_err();
        assert!(e.contains("cannot end at a computed field"), "{e}");
        // The id of the record at the end needs no read right on a field.
        parse_path(
            &def,
            f("owner.id"),
            &|_| true,
            &|_| true,
            &|_, n| n == "id",
            vec![],
        )
        .unwrap();
        // An image has no key: allowed, and always empty.
        open(&def, f("owner.badge"), vec![]).unwrap();
    }

    #[test]
    fn a_call_follows_at_most_eight_chains() {
        let def = wide();
        let eight: Vec<Value> = (1..=8)
            .map(|i| cond(&format!("a{i}.label"), "is_null", Value::Bool(true)))
            .collect();
        open(&def, eight.clone(), vec![]).unwrap();
        // Nine distinct chains are one too many.
        let mut nine = eight.clone();
        nine.push(cond("a9.label", "is_null", Value::Bool(true)));
        let e = open(&def, nine, vec![]).unwrap_err();
        assert!(e.contains("at most 8"), "{e}");
        let mut deep = eight[..7].to_vec();
        deep.push(cond("a1.a1.label", "is_null", Value::Bool(true)));
        deep.push(cond("a1.a1.a1.label", "is_null", Value::Bool(true)));
        let e = open(&def, deep, vec![]).unwrap_err();
        assert!(e.contains("at most 8"), "{e}");
        // Paths with one prefix share its joins.
        let shared: Vec<Value> = (1..=9)
            .map(|_| cond("a1.a2.a3.label", "is_null", Value::Bool(true)))
            .collect();
        open(&def, shared, vec![]).unwrap();
    }

    #[test]
    fn the_id_at_the_end_of_a_path_is_byte_ordered_not_text_ruled() {
        assert!(text_ruled("name", &FieldKind::Text));
        assert!(text_ruled("owner.name", &FieldKind::Text));
        assert!(!text_ruled("id", &FieldKind::Text));
        assert!(!text_ruled("owner.id", &FieldKind::Text));
        assert!(!text_ruled("owner.boss.id", &FieldKind::Text));
    }
}
