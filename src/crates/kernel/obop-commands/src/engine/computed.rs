//! Computed fields (D57), evaluated when a record is read.
//!
//! Why on read and not stored: a stored total can drift from its lines whenever any write path
//! forgets to update it (an effect, an import, a direct store write, a child edited by another
//! model's action); a value computed from the current children cannot. The price is that a read
//! of a parent costs a look at its children, which is cheap for one record (an indexed lookup)
//! and one scan of the child table for a whole list (children are grouped by parent once), the
//! same order of cost as the in-memory filtering lists already do (D49). Because computed values
//! are put into the record before filtering and sorting, they can be filtered and sorted on like
//! stored fields.
//!
//! While the switch of D105 Decision 8 is on (`OBOP_CHILD_TOTALS_IN_DATABASE`, `Computer::totals`),
//! a total that is computed for a caller counts the children the caller may see (D79: computed
//! totals follow row visibility) and a `sum` of no child is empty. `Computer::seeing` says who is
//! reading; without it every child counts, which is what an assertion, a guard, an effect and a
//! delete rule need, because a rule of the data must not depend on who writes. With the switch off
//! a total is what it was before D105.

use super::Actor;
use super::access::Gate;
use super::unit::{R, Reads};
use obop_registry::expr::{self, AggFn, DecCtx, Env, Expr, V};
use obop_registry::{FieldKind, ModelDef, Round};
use obop_storage::Fields;
use obop_values::{Decimal, Instant};
use serde_json::Value as J;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

pub(crate) type Lookup<'a> = &'a dyn Fn(&str) -> Option<Arc<ModelDef>>;

/// How deep computed fields may refer to other computed fields and aggregates may nest models.
const MAX_DEPTH: usize = 8;
/// The bytes of computed text one pass may build. Past it, the computed texts of the rest of the
/// pass are empty: a list of many records, each repeating long texts, would fill the memory.
const MAX_PASS_TEXT_BYTES: usize = 64 * 1024 * 1024;

/// A stored value as the expression language sees it. The kind matters for decimals and
/// instants, which are stored as text but compute as numbers and points in time (D72); a value
/// that is not valid for its kind (data that bypassed validation) counts as empty.
pub(crate) fn to_v(kind: Option<&FieldKind>, j: Option<&J>) -> V {
    to_v_in(false, kind, j)
}

/// `to_v` for a record of a model that may hold dates and instants over PostgreSQL's whole range
/// (`wide`: a typed model, D104 and OR-47 (e)): a date is its order key (`V::Date`) and an
/// instant its 128-bit count of microseconds, in the canonical text of `obop_values::wide` and in
/// no other, as the stores write it. Every other model reads the years 0001 to 9999.
pub(crate) fn to_v_in(wide: bool, kind: Option<&FieldKind>, j: Option<&J>) -> V {
    match (kind, j) {
        (Some(FieldKind::Date), Some(J::String(s))) if wide => {
            obop_values::wide::date_key(s).map_or(V::Null, V::Date)
        }
        (Some(FieldKind::Datetime), Some(J::String(s))) if wide => {
            obop_values::wide::instant_key(s).map_or(V::Null, V::Instant)
        }
        (Some(FieldKind::Decimal { .. }), Some(J::String(s))) => {
            Decimal::parse(s).map_or(V::Null, V::Dec)
        }
        (Some(FieldKind::Datetime), Some(J::String(s))) => {
            // Only the canonical text is an instant (D72); any other spelling is data that
            // bypassed validation and counts as empty, as it does in a filter.
            crate::query::stored_instant(s).map_or(V::Null, |i| V::Instant(i128::from(i.micros())))
        }
        (_, Some(J::Number(n))) => n.as_i64().map_or(V::Null, V::Int),
        (_, Some(J::String(s))) => V::Text(s.clone()),
        (_, Some(J::Bool(b))) => V::Bool(*b),
        _ => V::Null,
    }
}

/// The value of a computed field as stored JSON. A decimal is rounded to the field's scale with
/// its `round` mode (`half_even` by default) and must fit its precision; a value that cannot be
/// represented is empty, like any computed value that cannot be computed.
pub(crate) fn from_v(kind: &FieldKind, v: V) -> J {
    from_v_in(false, kind, v)
}

/// `from_v` for a model that may hold the whole range of PostgreSQL's dates and instants (see
/// [`to_v_in`]).
pub(crate) fn from_v_in(wide: bool, kind: &FieldKind, v: V) -> J {
    match (kind, v) {
        (_, V::Null) => J::Null,
        (FieldKind::Date, V::Date(k)) if wide => J::from(obop_values::wide::date_text(k)),
        (FieldKind::Datetime, V::Instant(us)) if wide => {
            J::from(obop_values::wide::instant_text(us))
        }
        (_, V::Date(k)) => J::from(obop_values::wide::date_text(k)),
        (
            FieldKind::Decimal {
                precision,
                scale,
                round,
            },
            v,
        ) => {
            let d = match v {
                V::Dec(d) => d,
                V::Int(n) => Decimal::from_i64(n),
                _ => return J::Null,
            };
            d.fit(*precision, *scale, round.unwrap_or_default())
                .map_or(J::Null, |d| J::from(d.to_string()))
        }
        (FieldKind::Datetime, V::Instant(us)) => i64::try_from(us)
            .ok()
            .and_then(Instant::from_micros)
            .map_or(J::Null, |i| J::from(i.canonical())),
        (_, V::Int(n)) => J::from(n),
        (_, V::Text(s)) => J::from(s),
        (_, V::Bool(b)) => J::from(b),
        (_, V::Dec(d)) => J::from(d.to_string()),
        (_, V::Instant(us)) => i64::try_from(us)
            .ok()
            .and_then(Instant::from_micros)
            .map_or(J::Null, |i| J::from(i.canonical())),
    }
}

/// How a decimal division is cut in the expression of a computed field: at the field's scale,
/// rounded by its mode.
fn context_of(kind: &FieldKind) -> DecCtx {
    match kind {
        FieldKind::Decimal { scale, round, .. } => DecCtx {
            scale: *scale,
            round: round.unwrap_or(Round::HalfEven),
        },
        _ => DecCtx::default(),
    }
}

type Groups = HashMap<String, Vec<Fields>>;

/// A child row as the `where` of a child aggregate reads it while Decision 8 is on (Q197, the
/// owner's ruling of 2026-12-02): a whole-number field holds a JSON whole number of 64 bits or is
/// empty, and a text, long text, reference, date or select field holds a JSON string or is empty,
/// which is what the database's slots (`Int`, `Str`) read. A value of another shape is data that
/// bypassed validation; the evaluator and the statement then agree that it is empty.
fn where_view(def: &ModelDef, row: &Fields) -> Fields {
    let mut view = row.clone();
    for f in def.fields.iter().filter(|f| f.computed.is_none()) {
        let keep = match (&f.kind, row.get(f.name)) {
            (FieldKind::Number | FieldKind::Money, Some(J::Number(n))) => n.as_i64().is_some(),
            (FieldKind::Number | FieldKind::Money, _) => false,
            (
                FieldKind::Text
                | FieldKind::LongText
                | FieldKind::Ref(_)
                | FieldKind::Date
                | FieldKind::Select(_),
                v,
            ) => matches!(v, Some(J::String(_))),
            _ => true,
        };
        if !keep {
            view.remove(f.name);
        }
    }
    view
}

const TOO_MUCH_TEXT: &str = "the computed texts of this read are too long together";

pub(crate) struct Computer<'a> {
    reads: &'a dyn Reads,
    lookup: Lookup<'a>,
    preload: bool,
    depth: RefCell<usize>,
    /// (child model, via) -> parent id -> child rows with their computed fields filled.
    grouped: RefCell<HashMap<(String, String), Rc<Groups>>>,
    /// The reader whose visibility the children are counted under; none counts every child.
    actor: Option<&'a Actor>,
    /// The switch of D105 Decision 8 (`OBOP_CHILD_TOTALS_IN_DATABASE`) is on: a reader counts
    /// only the children it may see, and a `sum` of no child is empty (Q195). Off, a total is what
    /// it was before D105, whoever reads.
    db_totals: bool,
    /// The instant of the call and its day in the platform zone, for `now()` (D88 Decision 7):
    /// set only for the assertions of an action (`Computer::clock`).
    clock: Option<(i64, &'a str)>,
    /// What is left of [`MAX_PASS_TEXT_BYTES`].
    text_left: Cell<usize>,
}

struct RecEnv<'a, 'b> {
    c: &'b Computer<'a>,
    def: &'b ModelDef,
    id: &'b str,
    rec: &'b Fields,
    /// The computed fields of this record already evaluated, a failure too: a field that others
    /// repeat is worked out once.
    memo: RefCell<HashMap<String, Result<V, String>>>,
    /// Computed fields being evaluated, to refuse a cycle that slipped past the gate.
    busy: RefCell<Vec<String>>,
}

impl Env for RecEnv<'_, '_> {
    fn wide(&self) -> bool {
        self.def.ext.typed.is_some()
    }

    /// The clock as the field reads it: the instant for a `datetime` field, its day in the
    /// platform zone for a `date` field (a typed model's date as its order key, as `field` reads
    /// one). The gate lets `now()` be compared with no other kind.
    fn now(&self, name: &str) -> Result<V, String> {
        let Some((micros, today)) = self.c.clock else {
            return Err("now() is known only to the assertions of an action".into());
        };
        let kind = self
            .def
            .fields
            .iter()
            .find(|f| f.name == name)
            .map(|f| &f.kind);
        match kind {
            Some(FieldKind::Datetime) => Ok(V::Instant(i128::from(micros))),
            Some(FieldKind::Date) => Ok(to_v_in(
                self.wide(),
                kind,
                Some(&J::String(today.to_string())),
            )),
            _ => Err(format!(
                "now() is compared with a date or datetime field, and {}.{name} is neither",
                self.def.name
            )),
        }
    }

    fn field(&self, name: &str) -> Result<V, String> {
        if name == "id" {
            return Ok(V::Text(self.id.to_string()));
        }
        let field = self.def.fields.iter().find(|f| f.name == name);
        let Some((c, kind)) = field.and_then(|f| f.computed.clone().map(|c| (c, &f.kind))) else {
            return Ok(to_v_in(
                self.def.ext.typed.is_some(),
                field.map(|f| &f.kind),
                self.rec.get(name),
            ));
        };
        if let Some(v) = self.memo.borrow().get(name) {
            return v.clone();
        }
        if self.busy.borrow().iter().any(|b| b == name) {
            return Err(format!("{}.{name} depends on itself", self.def.name));
        }
        self.busy.borrow_mut().push(name.to_string());
        let spent =
            matches!(kind, FieldKind::Text | FieldKind::LongText) && self.c.text_left.get() == 0;
        let v = if spent {
            Err(TOO_MUCH_TEXT.to_string())
        } else {
            expr::eval_in(&c.expr, self, context_of(kind)).and_then(|v| self.c.keep(v))
        };
        self.busy.borrow_mut().pop();
        // Every reader sees the value the record shows: a computed decimal is rounded to its
        // own scale and mode before another field, an assertion or an effect reads it.
        let v = v.map(|v| match kind {
            FieldKind::Decimal { .. } => to_v(Some(kind), Some(&from_v(kind, v))),
            _ => v,
        });
        self.memo.borrow_mut().insert(name.to_string(), v.clone());
        v
    }

    fn aggregate(
        &self,
        func: AggFn,
        child: &str,
        via: Option<&str>,
        field: Option<&str>,
        filter: Option<&Expr>,
    ) -> Result<V, String> {
        let (cm, via) = expr::resolve_child(self.def, child, via, self.c.lookup)?;
        let rows = self.c.children(&cm, via, self.id)?;
        // `where`: keep the children for which the condition holds.
        let rows: Vec<&Fields> = match filter {
            None => rows.iter().collect(),
            Some(w) => {
                let mut keep = Vec::new();
                for r in rows.iter() {
                    // While Decision 8 is on, a `where` reads a stored value as the database's
                    // slot does, so a pushed `where` and this one agree on every row.
                    let view;
                    let read: &Fields = if self.c.db_totals {
                        view = where_view(&cm, r);
                        &view
                    } else {
                        r
                    };
                    let env = RecEnv {
                        c: self.c,
                        def: &cm,
                        id: "",
                        rec: read,
                        memo: RefCell::new(HashMap::new()),
                        busy: RefCell::new(Vec::new()),
                    };
                    if expr::eval(w, &env)? == V::Bool(true) {
                        keep.push(r);
                    }
                }
                keep
            }
        };
        if func == AggFn::Count {
            return Ok(V::Int(rows.len() as i64));
        }
        let Some(field) = field else {
            return Err("this aggregate needs a field".into());
        };
        // A decimal child field sums, minimises and maximises exactly.
        if let Some(FieldKind::Decimal { .. }) =
            cm.fields.iter().find(|f| f.name == field).map(|f| &f.kind)
        {
            let mut vals: Vec<Decimal> = Vec::new();
            for r in rows {
                if let Some(J::String(s)) = r.get(field)
                    && let Ok(d) = Decimal::parse(s)
                {
                    vals.push(d);
                }
            }
            return Ok(match func {
                // A `sum` of no value is empty while Decision 8 is on (Q195), as PostgreSQL's.
                AggFn::Sum if vals.is_empty() && self.c.db_totals => V::Null,
                AggFn::Sum => {
                    let scale = vals.iter().map(|d| d.scale()).max().unwrap_or(0);
                    let mut sum = Decimal::zero(scale);
                    for d in &vals {
                        sum = sum.checked_add(*d).map_err(|e| format!("the sum: {e}"))?;
                    }
                    V::Dec(sum)
                }
                AggFn::Min => vals.iter().min().map_or(V::Null, |d| V::Dec(*d)),
                AggFn::Max => vals.iter().max().map_or(V::Null, |d| V::Dec(*d)),
                AggFn::Count => V::Null,
            });
        }
        let mut sum: i128 = 0;
        let mut seen = 0usize;
        let (mut min, mut max): (Option<i64>, Option<i64>) = (None, None);
        for r in rows {
            // A number that is not a whole number of 64 bits is data that bypassed validation:
            // while Decision 8 is on it is empty, as in a filter, a group and the SQL slot (Q196);
            // off, it counts as 0, as it did before D105.
            let n = match r.get(field) {
                Some(J::Number(n)) if self.c.db_totals => match n.as_i64() {
                    Some(n) => n,
                    None => continue,
                },
                Some(J::Number(n)) => n.as_i64().unwrap_or(0),
                _ => continue,
            };
            sum += i128::from(n);
            seen += 1;
            min = Some(min.map_or(n, |m| m.min(n)));
            max = Some(max.map_or(n, |m| m.max(n)));
        }
        Ok(match func {
            // Q195: a `sum` of no whole number is empty while Decision 8 is on, as PostgreSQL's.
            AggFn::Sum if seen == 0 && self.c.db_totals => V::Null,
            AggFn::Sum => V::Int(
                i64::try_from(sum).map_err(|_| "the sum does not fit in 64 bits".to_string())?,
            ),
            AggFn::Min => min.map_or(V::Null, V::Int),
            AggFn::Max => max.map_or(V::Null, V::Int),
            AggFn::Count => V::Null,
        })
    }
}

impl<'a> Computer<'a> {
    pub fn new(reads: &'a dyn Reads, lookup: Lookup<'a>, preload: bool) -> Self {
        Self {
            reads,
            lookup,
            preload,
            depth: RefCell::new(0),
            grouped: RefCell::new(HashMap::new()),
            actor: None,
            db_totals: false,
            clock: None,
            text_left: Cell::new(MAX_PASS_TEXT_BYTES),
        }
    }

    /// Count the bytes of a computed text against the pass's budget.
    fn keep(&self, v: V) -> Result<V, String> {
        if let V::Text(t) = &v {
            match self.text_left.get().checked_sub(t.len()) {
                Some(left) => self.text_left.set(left),
                None => {
                    self.text_left.set(0);
                    return Err(TOO_MUCH_TEXT.to_string());
                }
            }
        }
        Ok(v)
    }

    /// The instant `now()` reads, in microseconds, and its day in the platform zone
    /// (`YYYY-MM-DD`): for the assertions of an action (D88 Decision 7).
    pub fn clock(mut self, micros: i64, today: &'a str) -> Self {
        self.clock = Some((micros, today));
        self
    }

    /// Whether D105 Decision 8 is on (`OBOP_CHILD_TOTALS_IN_DATABASE`): a `sum` of no child is
    /// empty, as PostgreSQL's `sum` is (Q195, the owner's ruling of 2026-12-02), and a reader named
    /// by [`Computer::seeing`] counts only the children it may see. Off, nothing changes.
    pub fn totals(mut self, on: bool) -> Self {
        self.db_totals = on;
        self
    }

    /// Count only the children `actor` may see (D105 Decision 8). Only while the switch of
    /// [`Computer::totals`] is on; off, every child counts, as before D105.
    pub fn seeing(mut self, actor: &'a Actor) -> Self {
        self.actor = Some(actor);
        self
    }

    /// The reader of a read: the switch of the engine decides what its totals count.
    pub fn for_reader(self, eng: &super::Engine, actor: &'a Actor) -> Self {
        self.totals(eng.pushdown.child_totals()).seeing(actor)
    }

    /// Keep the child rows that the reader may see, before their computed fields are filled.
    fn visible_children(&self, child: &ModelDef, rows: &mut Vec<(String, Fields)>) {
        if let (Some(actor), true) = (self.actor, self.db_totals) {
            Gate::new(self.reads, self.lookup, actor).retain(child, rows);
        }
    }

    /// The child rows of `parent_id`, computed fields filled.
    fn children(&self, child: &Arc<ModelDef>, via: &str, parent_id: &str) -> R<Rc<Vec<Fields>>> {
        let key = (child.name.to_string(), via.to_string());
        if self.preload {
            let cached = self.grouped.borrow().get(&key).cloned();
            let groups = match cached {
                Some(g) => g,
                None => {
                    let mut map: HashMap<String, Vec<Fields>> = HashMap::new();
                    let mut rows = self.reads.all(child.name)?;
                    self.visible_children(child, &mut rows);
                    self.fill_all(child, &mut rows);
                    for (_, f) in rows {
                        if let Some(J::String(p)) = f.get(via) {
                            map.entry(p.clone()).or_default().push(f);
                        }
                    }
                    let g = Rc::new(map);
                    self.grouped.borrow_mut().insert(key, g.clone());
                    g
                }
            };
            return Ok(Rc::new(groups.get(parent_id).cloned().unwrap_or_default()));
        }
        let mut rows = self
            .reads
            .find(child.name, via, &J::String(parent_id.to_string()))?;
        self.visible_children(child, &mut rows);
        self.fill_all(child, &mut rows);
        Ok(Rc::new(rows.into_iter().map(|(_, f)| f).collect()))
    }

    /// Put the computed fields into every row. A computed value that cannot be computed (a
    /// division by zero, an overflow) is empty rather than failing the read.
    pub fn fill_all(&self, def: &ModelDef, rows: &mut [(String, Fields)]) {
        if def.computed_fields().next().is_none() {
            return;
        }
        for (id, rec) in rows.iter_mut() {
            self.fill(def, id, rec);
        }
    }

    pub fn fill(&self, def: &ModelDef, id: &str, rec: &mut Fields) {
        if def.computed_fields().next().is_none() {
            return;
        }
        {
            let mut d = self.depth.borrow_mut();
            if *d >= MAX_DEPTH {
                for f in def.computed_fields() {
                    rec.insert(f.name.to_string(), J::Null);
                }
                return;
            }
            *d += 1;
        }
        let values: Vec<(String, J)> = {
            let env = RecEnv {
                c: self,
                def,
                id,
                rec,
                memo: RefCell::new(HashMap::new()),
                busy: RefCell::new(Vec::new()),
            };
            def.computed_fields()
                .map(|f| {
                    (
                        f.name.to_string(),
                        from_v_in(
                            def.ext.typed.is_some(),
                            &f.kind,
                            env.field(f.name).unwrap_or(V::Null),
                        ),
                    )
                })
                .collect()
        };
        *self.depth.borrow_mut() -= 1;
        for (k, v) in values {
            rec.insert(k, v);
        }
    }

    /// Evaluate an expression over a record (assertions and conditions). Errors are reported.
    pub fn evaluate(&self, def: &ModelDef, id: &str, rec: &Fields, e: &Expr) -> R<V> {
        let env = RecEnv {
            c: self,
            def,
            id,
            rec,
            memo: RefCell::new(HashMap::new()),
            busy: RefCell::new(Vec::new()),
        };
        expr::eval(e, &env)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::unit::Plain;
    use obop_registry::{FieldDef, FieldKind};
    use obop_types::DataClass;

    fn f(name: &'static str) -> FieldDef {
        FieldDef::new(name, "d", DataClass::None, false, "t.user")
    }

    fn defs() -> (Arc<ModelDef>, Arc<ModelDef>) {
        let order = ModelDef {
            name: "t_order",
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            fields: vec![
                f("title"),
                f("discount").kind(FieldKind::Money),
                f("total")
                    .kind(FieldKind::Money)
                    .computed("sum(lines.amount)"),
                f("net").kind(FieldKind::Money).computed("total - discount"),
                f("label").computed("concat(title, \" (\", count(lines), \")\")"),
                f("big").kind(FieldKind::Bool).computed("total >= 1000"),
                f("avg")
                    .kind(FieldKind::Money)
                    .computed("total / count(lines)"),
            ],
            commands: vec![],
            access: None,
            ext: Default::default(),
        };
        let line = ModelDef {
            name: "t_order_line",
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            fields: vec![
                f("order_id").reference("t_order"),
                f("qty").kind(FieldKind::Number),
                f("price").kind(FieldKind::Money),
                f("amount").kind(FieldKind::Money).computed("qty * price"),
            ],
            commands: vec![],
            access: None,
            ext: Default::default(),
        };
        (Arc::new(order), Arc::new(line))
    }

    fn rec(pairs: &[(&str, J)]) -> Fields {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    /// A model whose computed texts repeat one another: each level is twenty times the one before.
    fn chain() -> Arc<ModelDef> {
        fn twenty(of: &str) -> String {
            format!("concat({})", [of; 20].join(","))
        }
        let (order, _) = defs();
        let mut m = (*order).clone();
        m.name = "t_chain";
        m.fields = vec![
            f("seed"),
            f("c1").computed(&twenty("seed")),
            f("c2").computed(&twenty("c1")),
            f("c3").computed(&twenty("c2")),
            f("n").kind(FieldKind::Number).computed("1 + 1"),
        ];
        Arc::new(m)
    }

    #[test]
    fn computed_texts_do_not_grow_without_bound() {
        let chain = chain();
        let lookup = |_: &str| None;
        let b = obop_storage::open("memory:").unwrap();
        let reads = Plain(&*b);
        let text = |r: &Fields, k: &str| r[k].as_str().map(str::len);
        // A single value past what a text may hold is empty; the ones under it are whole.
        let mut r = rec(&[("seed", "x".repeat(1000).into())]);
        Computer::new(&reads, &lookup, false).fill(&chain, "1", &mut r);
        assert_eq!(text(&r, "c1"), Some(20_000));
        assert_eq!(text(&r, "c2"), Some(400_000));
        assert_eq!(r["c3"], J::Null, "8 MB is more than a text holds");
        // A whole pass builds only so many bytes, however many records it has; numbers are still
        // computed.
        let computer = Computer::new(&reads, &lookup, false);
        computer.text_left.set(50_000);
        let mut rows: Vec<(String, Fields)> = (0..4)
            .map(|i| (i.to_string(), rec(&[("seed", "x".repeat(10).into())])))
            .collect();
        computer.fill_all(&chain, &mut rows);
        let (first, last) = (&rows[0].1, &rows[3].1);
        assert_eq!(text(first, "c1"), Some(200));
        assert_eq!(text(first, "c2"), Some(4_000));
        assert_eq!(last["c1"], J::Null);
        assert_eq!(last["c3"], J::Null);
        assert_eq!(last["n"], J::from(2));
    }

    #[test]
    fn totals_come_from_the_current_lines_one_record_or_a_whole_list() {
        let (order, line) = defs();
        let (o, l) = (order.clone(), line.clone());
        let lookup = move |n: &str| match n {
            "t_order" => Some(o.clone()),
            "t_order_line" => Some(l.clone()),
            _ => None,
        };
        let b = obop_storage::open("memory:").unwrap();
        b.insert(
            "t_order",
            "o1",
            &rec(&[("title", "A".into()), ("discount", 50.into())]),
        )
        .unwrap();
        b.insert("t_order", "o2", &rec(&[("title", "B".into())]))
            .unwrap();
        for (id, o, q, p) in [
            ("l1", "o1", 2, 300),
            ("l2", "o1", 1, 1000),
            ("l3", "o2", 5, 7),
        ] {
            b.insert(
                "t_order_line",
                id,
                &rec(&[
                    ("order_id", o.into()),
                    ("qty", q.into()),
                    ("price", p.into()),
                ]),
            )
            .unwrap();
        }
        for preload in [false, true] {
            let reads = Plain(&*b);
            let c = Computer::new(&reads, &lookup, preload);
            let mut rows = reads.all("t_order").unwrap();
            c.fill_all(&order, &mut rows);
            let (o1, o2) = (&rows[0].1, &rows[1].1);
            assert_eq!(o1["total"], J::from(1600), "preload={preload}");
            assert_eq!(o1["net"], J::from(1550), "computed from computed");
            assert_eq!(o1["label"], J::from("A (2)"));
            assert_eq!(o1["big"], J::from(true));
            assert_eq!(o1["avg"], J::from(800));
            assert_eq!(o2["total"], J::from(35));
            assert_eq!(o2["big"], J::from(false));
        }
        // An order with no lines: sum 0, and a division by zero is empty, not an error.
        b.insert("t_order", "o3", &rec(&[("title", "C".into())]))
            .unwrap();
        let reads = Plain(&*b);
        let c = Computer::new(&reads, &lookup, false);
        let mut r = reads.get("t_order", "o3").unwrap().unwrap();
        c.fill(&order, "o3", &mut r);
        assert_eq!(
            (r["total"].clone(), r["avg"].clone()),
            (J::from(0), J::Null)
        );
    }

    /// A stored datetime is an instant in an expression only in its canonical form; any other
    /// spelling counts as empty, as in a filter, in a group and in the SQL `Instant` slot (D72).
    #[test]
    fn a_stored_datetime_is_an_instant_only_in_its_canonical_form() {
        let at = |s: &str| to_v(Some(&FieldKind::Datetime), Some(&J::from(s)));
        let canonical = "2026-03-29T01:30:00.000000Z";
        let micros = Instant::parse(canonical).unwrap().micros();
        assert!(matches!(at(canonical), V::Instant(us) if us == i128::from(micros)));
        for other in [
            "2026-03-29T01:30:00Z",
            "2026-03-29T03:30:00.000000+02:00",
            "2026-03-29t01:30:00.000000Z",
            "2026-02-30T01:30:00.000000Z",
            "not a time",
            "",
        ] {
            assert!(matches!(at(other), V::Null), "{other:?}");
        }
        assert!(matches!(
            to_v(Some(&FieldKind::Datetime), Some(&J::from(5))),
            V::Int(5)
        ));
        assert!(matches!(to_v(Some(&FieldKind::Datetime), None), V::Null));
    }

    // ---- the children a reader may see (D105 Decision 8) ------------------------------------

    fn actor(id: &str, admin: bool) -> Actor {
        Actor {
            id: id.into(),
            admin,
            ..Actor::default()
        }
    }

    /// Orders with lines whose rule is `own`: each line belongs to the person who owns it.
    fn owned() -> (Arc<ModelDef>, Arc<ModelDef>) {
        let order = ModelDef {
            name: "t_order",
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            fields: vec![
                f("title"),
                f("total").kind(FieldKind::Money).computed("sum(lines.qty)"),
                f("n").kind(FieldKind::Number).computed("count(lines)"),
                f("big").kind(FieldKind::Bool).computed("total >= 10"),
            ],
            commands: vec![],
            access: None,
            ext: Default::default(),
        };
        let line = ModelDef {
            name: "t_order_line",
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            fields: vec![
                f("order_id").reference("t_order"),
                f("qty").kind(FieldKind::Number),
                f("owner"),
            ],
            commands: vec![],
            access: Some(obop_registry::Access {
                own: Some("owner"),
                ..Default::default()
            }),
            ext: Default::default(),
        };
        (Arc::new(order), Arc::new(line))
    }

    fn owned_store() -> Arc<dyn obop_storage::Backend> {
        let b = obop_storage::open("memory:").unwrap();
        b.insert("t_order", "o1", &rec(&[("title", "A".into())]))
            .unwrap();
        b.insert("t_order", "o2", &rec(&[("title", "B".into())]))
            .unwrap();
        for (id, order, qty, owner) in [
            ("l1", "o1", 2, "ann"),
            ("l2", "o1", 5, "bob"),
            ("l3", "o1", 7, "ann"),
            ("l4", "o2", 1, "bob"),
        ] {
            b.insert(
                "t_order_line",
                id,
                &rec(&[
                    ("order_id", order.into()),
                    ("qty", qty.into()),
                    ("owner", owner.into()),
                ]),
            )
            .unwrap();
        }
        b
    }

    #[test]
    fn child_total_counts_only_the_children_the_reader_may_see() {
        let (order, line) = owned();
        let lookup = move |n: &str| match n {
            "t_order" => Some(order.clone()),
            "t_order_line" => Some(line.clone()),
            _ => None,
        };
        let def = lookup("t_order").unwrap();
        let b = owned_store();
        let reads = Plain(&*b);
        let (ann, bob, root) = (actor("ann", false), actor("bob", false), actor("", true));
        for preload in [false, true] {
            let total = |who: Option<&Actor>, id: &str| {
                let mut c = Computer::new(&reads, &lookup, preload).totals(true);
                if let Some(a) = who {
                    c = c.seeing(a);
                }
                let mut r = reads.get("t_order", id).unwrap().unwrap();
                c.fill(&def, id, &mut r);
                (r["total"].clone(), r["n"].clone(), r["big"].clone())
            };
            // Nobody named: every child, as an assertion, a guard and an effect read.
            assert_eq!(
                total(None, "o1"),
                (J::from(14), J::from(3), J::from(true)),
                "preload={preload}"
            );
            // Two readers of one record, two totals; a computed field of the total follows.
            assert_eq!(
                total(Some(&ann), "o1"),
                (J::from(9), J::from(2), J::from(false)),
                "preload={preload}"
            );
            assert_eq!(
                total(Some(&bob), "o1"),
                (J::from(5), J::from(1), J::from(false))
            );
            // The administrator sees every child.
            assert_eq!(total(Some(&root), "o1").0, J::from(14));
            // A reader who sees no child has an empty sum (Q195) and the count 0.
            assert_eq!(total(Some(&ann), "o2").0, J::Null);
            assert_eq!(total(Some(&ann), "o2").1, J::from(0));
        }
    }

    /// With the switch off (the default) a reader counts every child and a sum of no child is 0,
    /// as before D105 (the owner's ruling of 2026-12-02, OR-46).
    #[test]
    fn child_totals_are_unchanged_with_the_switch_off() {
        let (order, line) = owned();
        let lookup = move |n: &str| match n {
            "t_order" => Some(order.clone()),
            "t_order_line" => Some(line.clone()),
            _ => None,
        };
        let def = lookup("t_order").unwrap();
        let b = owned_store();
        b.insert("t_order", "o3", &rec(&[("title", "C".into())]))
            .unwrap();
        let reads = Plain(&*b);
        let ann = actor("ann", false);
        for preload in [false, true] {
            let total = |id: &str| {
                let mut r = reads.get("t_order", id).unwrap().unwrap();
                Computer::new(&reads, &lookup, preload)
                    .totals(false)
                    .seeing(&ann)
                    .fill(&def, id, &mut r);
                (r["total"].clone(), r["n"].clone())
            };
            assert_eq!(total("o1"), (J::from(14), J::from(3)), "preload={preload}");
            assert_eq!(total("o3"), (J::from(0), J::from(0)));
        }
    }

    #[test]
    fn assertion_reads_every_child() {
        // The evaluation of an assertion, a guard, an effect or a delete rule (`evaluate`) is the
        // one of a `Computer` that no reader is named for, so it counts every child whoever
        // writes: a rule of the data must not depend on who is asking.
        let (order, line) = owned();
        let (o, l) = (order.clone(), line.clone());
        let lookup = move |n: &str| match n {
            "t_order" => Some(o.clone()),
            "t_order_line" => Some(l.clone()),
            _ => None,
        };
        let b = owned_store();
        let reads = Plain(&*b);
        let rec = reads.get("t_order", "o1").unwrap().unwrap();
        let cap = Expr::parse("sum(lines.qty) <= 12").unwrap();
        let ann = actor("ann", false);
        let unseen = Computer::new(&reads, &lookup, false);
        assert_eq!(
            unseen.evaluate(&order, "o1", &rec, &cap),
            Ok(V::Bool(false)),
            "14 in all"
        );
        // A reader's own evaluation counts 9, which is what its reads show, not what a rule needs.
        let seen = Computer::new(&reads, &lookup, false)
            .totals(true)
            .seeing(&ann);
        assert_eq!(
            seen.evaluate(&order, "o1", &rec, &cap),
            Ok(V::Bool(true)),
            "9 are visible to ann"
        );
    }

    #[test]
    fn a_number_that_is_not_a_whole_number_is_not_a_child_value() {
        // Data that bypassed validation: a float, a string or a number beyond 64 bits among the
        // children is empty, as in a filter, a group and the SQL slot (D105 Decision 8).
        let (order, line) = owned();
        let (o, l) = (order.clone(), line.clone());
        let lookup = move |n: &str| match n {
            "t_order" => Some(o.clone()),
            "t_order_line" => Some(l.clone()),
            _ => None,
        };
        let b = obop_storage::open("memory:").unwrap();
        b.insert("t_order", "o1", &rec(&[("title", "A".into())]))
            .unwrap();
        for (i, qty) in [
            J::from(3),
            J::from(1.5),
            J::from("7"),
            J::from(u64::MAX),
            J::Null,
            J::from(-2),
        ]
        .into_iter()
        .enumerate()
        {
            b.insert(
                "t_order_line",
                &format!("l{i}"),
                &rec(&[("order_id", "o1".into()), ("qty", qty)]),
            )
            .unwrap();
        }
        let reads = Plain(&*b);
        let mut r = reads.get("t_order", "o1").unwrap().unwrap();
        Computer::new(&reads, &lookup, false)
            .totals(true)
            .fill(&order, "o1", &mut r);
        assert_eq!(r["total"], J::from(1), "3 and -2");
        assert_eq!(r["n"], J::from(6), "a count counts every child");
    }
}
