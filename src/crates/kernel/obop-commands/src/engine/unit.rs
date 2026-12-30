//! A unit of work: the writes of one command, applied together or not at all.
//!
//! The command layer holds one lock while a unit is built and committed, so the reads made while
//! building it (the current quantity of a stock item, the counter of a sequence) cannot be
//! outdated by another command. Writes go to an overlay first, so later steps see earlier ones;
//! `commit` hands the recorded steps to `Backend::apply`, which is one transaction on SQLite and
//! PostgreSQL. Nothing is written before that, so a failure at any step leaves no trace,
//! including no consumed sequence number.

use super::follow::{Kept, copies_of};
use obop_registry::ModelDef;
use obop_registry::rules::MAX_EFFECT_RECORDS;
use obop_storage::{Backend, Fields, Op, unique_matches};
use obop_values::Zones;
use serde_json::Value as J;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// The readonly copies of other models that follow a field of the model named (D123).
pub(crate) type KeptLook<'a> = Box<dyn Fn(&str) -> Vec<Kept> + 'a>;

/// The model definitions a unit asks the immutability guard about (D77).
pub(crate) type DefLook<'a> = Box<dyn Fn(&str) -> Option<Arc<ModelDef>> + 'a>;

pub(crate) type R<T> = Result<T, String>;

/// Read access to records, with or without the writes of a unit in progress.
pub(crate) trait Reads {
    fn get(&self, model: &str, id: &str) -> R<Option<Fields>>;
    fn find(&self, model: &str, field: &str, value: &J) -> R<Vec<(String, Fields)>>;
    /// The records a uniqueness rule (D57) compares with a new value, as [`Backend::find_unique`]
    /// says, seen through the writes of the unit. With the rule's index in the store the cost does
    /// not grow with the model, and the unit's own records are found by key, not by a scan. The
    /// stored records come first, in insertion order; the unit's own come after them in no order
    /// (no caller depends on the order).
    fn find_unique(&self, model: &str, fields: &[&str], values: &[J]) -> R<Vec<(String, Fields)>>;
    fn all(&self, model: &str) -> R<Vec<(String, Fields)>>;
}

/// Reads straight from the store.
pub(crate) struct Plain<'a>(pub &'a dyn Backend);

impl Reads for Plain<'_> {
    fn get(&self, model: &str, id: &str) -> R<Option<Fields>> {
        self.0.get(model, id)
    }
    fn find(&self, model: &str, field: &str, value: &J) -> R<Vec<(String, Fields)>> {
        self.0.find(model, field, value)
    }
    fn find_unique(&self, model: &str, fields: &[&str], values: &[J]) -> R<Vec<(String, Fields)>> {
        self.0.find_unique(model, fields, values)
    }
    fn all(&self, model: &str) -> R<Vec<(String, Fields)>> {
        self.0.list(model)
    }
}

type Key = (String, String);

/// The stored records of each key text of one rule, asked ahead (`Unit::prefetch_unique`).
type Prefetched = HashMap<String, Vec<(String, Fields)>>;

/// The unit's own records of one model by the key of one uniqueness rule, so that the check of a
/// row does not look at every other row the unit has written (a bulk create of 1,000 rows would
/// otherwise compare each row with all the rows before it).
///
/// Invariant: every live record in the overlay is listed under its current key. A list may also
/// hold an id that was rewound, deleted or changed since; a reader checks each candidate against
/// the overlay, so a stale entry costs one look and never gives a wrong answer.
struct Keyed {
    fields: Vec<String>,
    ids: HashMap<String, Vec<String>>,
}

impl Keyed {
    /// The key of `rec` under this rule: its values for the rule's fields as JSON text, a missing
    /// or null scope field as the empty text. `None` when the rule does not constrain the record
    /// (its first field is missing, null or empty).
    fn key_of(&self, rec: &Fields) -> Option<String> {
        let mut values = Vec::with_capacity(self.fields.len());
        for (i, f) in self.fields.iter().enumerate() {
            values.push(match rec.get(f) {
                None | Some(J::Null) if i > 0 => J::from(""),
                None | Some(J::Null) => return None,
                Some(J::String(s)) if i == 0 && s.is_empty() => return None,
                Some(v) => v.clone(),
            });
        }
        Some(key_text(&values))
    }

    fn note(&mut self, id: &str, rec: &Fields) {
        if let Some(key) = self.key_of(rec) {
            let ids = self.ids.entry(key).or_default();
            if !ids.iter().any(|i| i == id) {
                ids.push(id.to_string());
            }
        }
    }
}

/// Values as one string that is equal for two lists exactly when the lists are equal as JSON,
/// except for a float zero inside a list or an object (`[-0.0]` and `[0.0]` are equal as JSON
/// and differ here). No typed kind can hold such a value (K37), and a unique field's value is
/// not a list or an object; a duplicate of one inside a unit would be caught by the unique
/// index at commit, not by the overlay.
fn key_text(values: &[J]) -> String {
    let mut out = String::new();
    for v in values {
        out.push_str(&match v {
            // 0.0 and -0.0 are equal as numbers and differ as text.
            J::Number(n) if n.as_f64() == Some(0.0) && !n.is_i64() && !n.is_u64() => {
                "0.0".to_string()
            }
            other => other.to_string(),
        });
        out.push('\u{1f}');
    }
    out
}

/// What one change did to the overlay, so a part of the unit can be taken back (see `Mark`).
struct Undo {
    key: Key,
    before: Option<Option<Fields>>,
    /// The change added the record to `inserted`.
    inserted: bool,
}

/// A point in a unit that `rewind` returns to, discarding everything done since. A bulk create
/// that keeps the good rows uses it to drop the writes of a row that failed half way.
pub(crate) struct Mark {
    ops: usize,
    undo: usize,
    written: usize,
    touched: usize,
    tickets: usize,
}

/// The writes of a unit that has not committed, apart from the store the unit borrows: what one
/// handler hands to the next when two of them make one unit of work (`Unit::hold`,
/// `Unit::resume`). The generated `update` hands its edits to the action that a move of a
/// governed field implies this way (`engine::implied`). Dropped, it leaves no trace.
pub(crate) struct Held {
    overlay: HashMap<Key, Option<Fields>>,
    inserted: HashMap<String, Vec<String>>,
    ops: Vec<Op>,
    written: usize,
    touched: Vec<Key>,
    undo: Vec<Undo>,
    keyed: HashMap<String, Vec<Keyed>>,
    tickets: Vec<(String, String, &'static str)>,
}

impl Unit<'_> {
    /// The id of a new record of `def`: a version 7 uuid, or, for a typed model whose key draws
    /// its own (D104), the next value the key gives (a random uuid, a sequence or an identity).
    pub(crate) fn new_id(&self, def: &obop_registry::ModelDef) -> R<String> {
        if def.ext.typed.as_ref().is_some_and(|t| t.0.id_is_drawn())
            && let Some(id) = self.backend.next_key(def.name)?
        {
            return Ok(id);
        }
        Ok(uuid::Uuid::now_v7().to_string())
    }
}

pub(crate) struct Unit<'a> {
    backend: &'a dyn Backend,
    /// `None`: deleted in this unit.
    overlay: HashMap<Key, Option<Fields>>,
    /// Ids inserted in this unit, in order, by model.
    inserted: HashMap<String, Vec<String>>,
    ops: Vec<Op>,
    /// Records written, for the cap per action.
    written: usize,
    /// Records inserted or merged, for the uniqueness check.
    touched: Vec<Key>,
    cap: usize,
    /// The number of records the refusal at the cap names: what the caller may write, not the
    /// running total the cap is counted in (K39 b).
    budget: usize,
    undo: Vec<Undo>,
    /// The overlay by the keys of the uniqueness rules asked about so far, by model.
    keyed: RefCell<HashMap<String, Vec<Keyed>>>,
    /// What the store answered for keys asked ahead (K36, `prefetch_unique`): by model and the
    /// rule's fields, the stored records of each key text. A key not in it is asked of the store.
    prefetched: RefCell<HashMap<(String, Vec<String>), Prefetched>>,
    /// The definitions of the models, when the unit checks the immutability guards (D77): every
    /// unit the engine starts does (`Engine::unit`).
    guards: Option<DefLook<'a>>,
    /// The copies that follow a source (D123), asked once per source model and kept.
    kept: Option<KeptLook<'a>>,
    followers: RefCell<HashMap<String, Rc<Vec<Kept>>>>,
    /// The time zones of the instance (D72), for the calendar of a sequence number: every unit
    /// the engine starts has them (`Engine::unit`).
    zones: Option<Arc<Zones>>,
    /// The actions the unit runs, as (model, id, action): the tickets that let a frozen record
    /// leave along an `exit_to` edge (D77 Decision 3).
    tickets: Vec<(String, String, &'static str)>,
    /// For the tests: the records of the unit that `find_unique` has looked at.
    #[cfg(test)]
    examined: std::cell::Cell<usize>,
}

impl<'a> Unit<'a> {
    pub fn new(backend: &'a dyn Backend) -> Self {
        Self {
            backend,
            overlay: HashMap::new(),
            inserted: HashMap::new(),
            ops: Vec::new(),
            written: 0,
            touched: Vec::new(),
            cap: MAX_EFFECT_RECORDS,
            budget: MAX_EFFECT_RECORDS,
            undo: Vec::new(),
            keyed: RefCell::new(HashMap::new()),
            prefetched: RefCell::new(HashMap::new()),
            guards: None,
            kept: None,
            followers: RefCell::new(HashMap::new()),
            zones: None,
            tickets: Vec::new(),
            #[cfg(test)]
            examined: std::cell::Cell::new(0),
        }
    }

    /// Ask the store once for the stored records of many keys of one rule (K36: a bulk create
    /// asks for the keys of all its rows before it checks them one by one), and answer
    /// `find_unique` for those keys from that answer. The unit's own writes are still found as
    /// before. A key that a row ends up with and that was not asked ahead is asked of the store.
    pub fn prefetch_unique(&self, model: &str, fields: &[&str], keys: &[Vec<J>]) -> R<()> {
        let stored = self.backend.find_unique_many(model, fields, keys)?;
        let mut by_key: Prefetched = HashMap::new();
        for values in keys {
            let hits = stored
                .iter()
                .filter(|(_, rec)| unique_matches(rec, fields, values))
                .cloned()
                .collect();
            by_key.insert(key_text(values), hits);
        }
        let rule = (
            model.to_string(),
            fields.iter().map(|f| (*f).to_string()).collect(),
        );
        self.prefetched
            .borrow_mut()
            .entry(rule)
            .or_default()
            .extend(by_key);
        Ok(())
    }

    /// This unit, checking the immutability guards (D77) of the models `look` finds before every
    /// insert, merge and delete.
    pub fn guarded(mut self, look: DefLook<'a>) -> Self {
        self.guards = Some(look);
        self
    }

    /// This unit, keeping the readonly copies `look` finds equal to their source (D123).
    pub fn following(mut self, look: KeptLook<'a>) -> Self {
        self.kept = Some(look);
        self
    }

    /// Set the readonly copies of a record of `model` from their sources as the unit sees them:
    /// every one of a new record (`before` is none), and on a change those whose ref moves.
    fn copy_kept(&self, model: &str, before: Option<&Fields>, patch: &mut Fields) -> R<()> {
        let Some(look) = self.guards.as_ref().filter(|_| self.kept.is_some()) else {
            return Ok(());
        };
        let Some(def) = look(model) else {
            return Ok(());
        };
        for k in copies_of(&def, &|n| look(n)) {
            let via = match (before, patch.get(k.via)) {
                (None, via) => via.cloned(),
                (Some(b), Some(via)) if b.get(k.via) != Some(via) => Some(via.clone()),
                _ => continue,
            };
            let value = match via.as_ref().and_then(J::as_str).filter(|v| !v.is_empty()) {
                Some(id) => self
                    .get(k.target, id)?
                    .and_then(|r| r.get(k.source).cloned()),
                None => None,
            };
            match value {
                Some(v) => {
                    patch.insert(k.field.to_string(), v);
                }
                None if before.is_some() => {
                    patch.insert(k.field.to_string(), J::Null);
                }
                None => {}
            }
        }
        Ok(())
    }

    fn followers(&self, model: &str) -> Rc<Vec<Kept>> {
        let Some(look) = self.kept.as_ref() else {
            return Rc::default();
        };
        if let Some(found) = self.followers.borrow().get(model) {
            return found.clone();
        }
        let found = Rc::new(look(model));
        self.followers
            .borrow_mut()
            .insert(model.to_string(), found.clone());
        found
    }

    /// The record `model` `id` took `patch`: every record that keeps a copy of a field in it
    /// takes the new value, and so on for the copies of those copies. These writes are the
    /// engine's own: the guard of D77 and the cap on records per action do not stop them. A write
    /// is made only where the value differs, so a ring of copies ends.
    fn follow(&mut self, model: &str, id: &str, patch: &Fields) -> R<()> {
        for k in self.followers(model).iter() {
            let Some(value) = patch.get(k.source) else {
                continue;
            };
            for (rid, mut row) in self.find(k.model, k.via, &J::from(id))? {
                if row.get(k.field).unwrap_or(&J::Null) == value {
                    continue;
                }
                let mut own = Fields::new();
                own.insert(k.field.to_string(), value.clone());
                row.insert(k.field.to_string(), value.clone());
                self.write_merge(k.model, &rid, row, own.clone());
                self.follow(k.model, &rid, &own)?;
            }
        }
        Ok(())
    }

    /// Record a merge of `patch` that leaves the record as `after`.
    fn write_merge(&mut self, model: &str, id: &str, after: Fields, patch: Fields) {
        let key = (model.to_string(), id.to_string());
        self.ops.push(Op::Merge {
            model: key.0.clone(),
            id: key.1.clone(),
            patch,
        });
        let before = self.overlay.insert(key.clone(), Some(after));
        self.undo.push(Undo {
            key: key.clone(),
            before,
            inserted: false,
        });
        self.note_keyed(&key);
    }

    /// This unit, numbering by the calendar of the platform zone of `zones`.
    pub fn in_zones(mut self, zones: Arc<Zones>) -> Self {
        self.zones = Some(zones);
        self
    }

    /// The zones the unit was started with.
    pub fn zones(&self) -> Option<&Zones> {
        self.zones.as_deref()
    }

    /// Stop here without committing: everything the unit has done so far, for another handler to
    /// go on with (`resume`). The frozen checks of what follows still ask about the records as
    /// they are stored, so the two handlers are one unit for the guard of D77 too.
    pub fn hold(self) -> Held {
        Held {
            overlay: self.overlay,
            inserted: self.inserted,
            ops: self.ops,
            written: self.written,
            touched: self.touched,
            undo: self.undo,
            keyed: self.keyed.into_inner(),
            tickets: self.tickets,
        }
    }

    /// This unit, which has done nothing yet, going on from where another stopped (`hold`): it
    /// reads the other's writes, counts them against its own cap (unless it takes a budget of
    /// its own, `own_budget`) and commits them with its own.
    pub fn resume(mut self, held: Held) -> Self {
        debug_assert!(self.ops.is_empty(), "a unit resumes before its first write");
        self.overlay = held.overlay;
        self.inserted = held.inserted;
        self.ops = held.ops;
        self.written = held.written;
        self.touched = held.touched;
        self.undo = held.undo;
        self.keyed = RefCell::new(held.keyed);
        self.tickets = held.tickets;
        self
    }

    /// Give what follows a budget of its own: an action that goes on in the unit of an update
    /// may write as many records as when it is called by itself, whatever was written before it.
    pub fn own_budget(mut self) -> Self {
        self.cap = self.written.saturating_add(MAX_EFFECT_RECORDS);
        self.budget = MAX_EFFECT_RECORDS;
        self
    }

    /// Record that the unit runs `action` on the record `model` `id` (the ticket of an exit edge).
    pub fn ticket(&mut self, model: &str, id: &str, action: &'static str) {
        self.tickets
            .push((model.to_string(), id.to_string(), action));
    }

    /// The actions the unit runs on the record `model` `id`.
    pub fn tickets_of(&self, model: &str, id: &str) -> Vec<&'static str> {
        self.tickets
            .iter()
            .filter(|(m, i, _)| m == model && i == id)
            .map(|(_, _, a)| *a)
            .collect()
    }

    /// The record as it is stored, before any write of this unit.
    pub fn stored(&self, model: &str, id: &str) -> R<Option<Fields>> {
        self.backend.get(model, id)
    }

    /// Every stored record of `model`, without this unit's own writes.
    pub(crate) fn stored_all(&self, model: &str) -> R<Vec<(String, Fields)>> {
        self.backend.list(model)
    }

    /// The definition of `model`, when the unit checks guards and the model declares one.
    fn guarded_def(&self, model: &str) -> Option<Arc<ModelDef>> {
        let look = self.guards.as_ref()?;
        look(model).filter(|d| d.guard().is_some())
    }

    /// The record at `key` was just written to the overlay: list it under its key in each rule
    /// that is being asked about.
    fn note_keyed(&mut self, key: &Key) {
        let Some(Some(rec)) = self.overlay.get(key) else {
            return;
        };
        if let Some(rules) = self.keyed.get_mut().get_mut(&key.0) {
            for rule in rules {
                rule.note(&key.1, rec);
            }
        }
    }

    /// A unit that may write up to `cap` records (a bulk create).
    pub fn with_cap(backend: &'a dyn Backend, cap: usize) -> Self {
        let mut u = Self::new(backend);
        u.cap = cap;
        u.budget = cap;
        u
    }

    /// Where the unit is now.
    pub fn mark(&self) -> Mark {
        Mark {
            ops: self.ops.len(),
            undo: self.undo.len(),
            written: self.written,
            touched: self.touched.len(),
            tickets: self.tickets.len(),
        }
    }

    /// Take back everything done since `mark`.
    pub fn rewind(&mut self, mark: Mark) {
        while self.undo.len() > mark.undo {
            let Some(u) = self.undo.pop() else { break };
            if u.inserted
                && let Some(ids) = self.inserted.get_mut(&u.key.0)
            {
                ids.pop();
            }
            match u.before {
                None => {
                    self.overlay.remove(&u.key);
                }
                Some(prev) => {
                    self.overlay.insert(u.key.clone(), prev);
                    // The record is back as it was: list it under that key again.
                    self.note_keyed(&u.key);
                }
            }
        }
        self.ops.truncate(mark.ops);
        self.touched.truncate(mark.touched);
        self.tickets.truncate(mark.tickets);
        self.written = mark.written;
    }

    /// Add a step that is not a record write of the engine (a replay record, for example).
    pub fn push_op(&mut self, op: Op) {
        self.ops.push(op);
    }

    /// A unit for maintenance work that may touch any number of records (still one transaction).
    pub fn unbounded(backend: &'a dyn Backend) -> Self {
        let mut u = Self::new(backend);
        u.cap = usize::MAX;
        u.budget = usize::MAX;
        u
    }

    /// Count work against the cap.
    pub fn spend(&mut self, n: usize) -> R<()> {
        self.written += n;
        if self.written > self.cap {
            return Err(format!(
                "this action would touch more than {} records; nothing was changed. Split the work into smaller parts",
                self.budget
            ));
        }
        Ok(())
    }

    /// The records this unit inserts, as they will be stored (one it deletes again is left out),
    /// of the models `wanted` names.
    pub fn inserted_records(&self, wanted: &dyn Fn(&str) -> bool) -> Vec<(String, String, Fields)> {
        self.inserted
            .iter()
            .filter(|(model, _)| wanted(model))
            .flat_map(|(model, ids)| {
                ids.iter().filter_map(move |id| {
                    let fields = self.overlay.get(&(model.clone(), id.clone()))?.clone()?;
                    Some((model.clone(), id.clone(), fields))
                })
            })
            .collect()
    }

    /// Records inserted or merged so far (each once), in order.
    pub fn touched(&self) -> Vec<Key> {
        let mut seen = std::collections::HashSet::new();
        self.touched
            .iter()
            .filter(|k| seen.insert((*k).clone()))
            .cloned()
            .collect()
    }

    pub fn insert(&mut self, model: &str, id: &str, mut fields: Fields) -> R<()> {
        self.copy_kept(model, None, &mut fields)?;
        if let Some(def) = self.guarded_def(model) {
            let look = |n: &str| self.guards.as_ref().and_then(|l| l(n));
            super::frozen::on_insert(self, &look, &def, &fields)?;
        }
        self.spend(1)?;
        let key = (model.to_string(), id.to_string());
        self.ops.push(Op::Insert {
            model: key.0.clone(),
            id: key.1.clone(),
            fields: fields.clone(),
        });
        let before = self.overlay.insert(key.clone(), Some(fields));
        self.undo.push(Undo {
            key: key.clone(),
            before,
            inserted: true,
        });
        self.inserted
            .entry(model.to_string())
            .or_default()
            .push(id.to_string());
        self.note_keyed(&key);
        self.touched.push(key);
        Ok(())
    }

    /// Merge `patch` into an existing record.
    pub fn merge(&mut self, model: &str, id: &str, mut patch: Fields) -> R<()> {
        let Some(mut cur) = self.get(model, id)? else {
            return Err(crate::errors::no_record(model, id));
        };
        self.copy_kept(model, Some(&cur), &mut patch)?;
        if let Some(def) = self.guarded_def(model) {
            let look = |n: &str| self.guards.as_ref().and_then(|l| l(n));
            super::frozen::on_merge(self, &look, &def, id, &cur, &patch)?;
        }
        self.spend(1)?;
        cur.extend(patch.clone());
        let followed = self
            .followers(model)
            .iter()
            .any(|k| patch.contains_key(k.source))
            .then(|| patch.clone());
        self.write_merge(model, id, cur, patch);
        self.touched.push((model.to_string(), id.to_string()));
        match followed {
            Some(patch) => self.follow(model, id, &patch),
            None => Ok(()),
        }
    }

    pub fn delete(&mut self, model: &str, id: &str) -> R<()> {
        let Some(cur) = self.get(model, id)? else {
            return Err(crate::errors::no_record(model, id));
        };
        if let Some(def) = self.guarded_def(model) {
            let look = |n: &str| self.guards.as_ref().and_then(|l| l(n));
            super::frozen::on_delete(self, &look, &def, id, &cur)?;
        }
        self.spend(1)?;
        let key = (model.to_string(), id.to_string());
        self.ops.push(Op::Delete {
            model: key.0.clone(),
            id: key.1.clone(),
        });
        let before = self.overlay.insert(key.clone(), None);
        self.undo.push(Undo {
            key,
            before,
            inserted: false,
        });
        Ok(())
    }

    /// Apply every recorded step, steps that need `apply_checked` included, in one transaction.
    pub fn commit_checked(self) -> R<()> {
        if self.ops.is_empty() {
            return Ok(());
        }
        self.backend
            .apply_checked(&self.ops)
            .map_err(|e| e.to_string())
    }

    /// Apply every recorded step in one transaction.
    pub fn commit(self) -> R<()> {
        if self.ops.is_empty() {
            return Ok(());
        }
        self.backend.apply(&self.ops)
    }
}

impl Reads for Unit<'_> {
    fn get(&self, model: &str, id: &str) -> R<Option<Fields>> {
        match self.overlay.get(&(model.to_string(), id.to_string())) {
            Some(slot) => Ok(slot.clone()),
            None => self.backend.get(model, id),
        }
    }

    fn find(&self, model: &str, field: &str, value: &J) -> R<Vec<(String, Fields)>> {
        let mut out: Vec<(String, Fields)> = Vec::new();
        for (id, f) in self.backend.find(model, field, value)? {
            match self.overlay.get(&(model.to_string(), id.clone())) {
                Some(Some(now)) if now.get(field) == Some(value) => out.push((id, now.clone())),
                Some(_) => {}
                None => out.push((id, f)),
            }
        }
        // Records the unit changed or added that now match.
        for ((m, id), slot) in &self.overlay {
            if m == model
                && let Some(f) = slot
                && f.get(field) == Some(value)
                && !out.iter().any(|(i, _)| i == id)
            {
                out.push((id.clone(), f.clone()));
            }
        }
        Ok(out)
    }

    fn find_unique(&self, model: &str, fields: &[&str], values: &[J]) -> R<Vec<(String, Fields)>> {
        // What is stored and the unit has not touched counts as it is stored. A stored record the
        // unit changed or deleted is judged by the unit's version, found below.
        let mut out: Vec<(String, Fields)> = Vec::new();
        let ahead = self
            .prefetched
            .borrow()
            .iter()
            .find(|((m, f), _)| {
                m == model && f.iter().map(String::as_str).eq(fields.iter().copied())
            })
            .and_then(|(_, by_key)| by_key.get(&key_text(values)).cloned());
        let stored = match ahead {
            Some(rows) => rows,
            None => self.backend.find_unique(model, fields, values)?,
        };
        for (id, f) in stored {
            if !self.overlay.contains_key(&(model.to_string(), id.clone())) {
                out.push((id, f));
            }
        }
        // The unit's own records with that key: from the rule's list, built from the overlay the
        // first time the rule is asked about and kept up to date by every later write.
        let key = key_text(values);
        let candidates: Vec<String> = {
            let mut by_model = self.keyed.borrow_mut();
            let rules = by_model.entry(model.to_string()).or_default();
            let at = match rules.iter().position(|r| r.fields == fields) {
                Some(at) => at,
                None => {
                    let mut rule = Keyed {
                        fields: fields.iter().map(|f| (*f).to_string()).collect(),
                        ids: HashMap::new(),
                    };
                    for ((m, id), slot) in &self.overlay {
                        #[cfg(test)]
                        self.examined.set(self.examined.get() + 1);
                        if m == model
                            && let Some(rec) = slot
                        {
                            rule.note(id, rec);
                        }
                    }
                    rules.push(rule);
                    rules.len() - 1
                }
            };
            rules[at].ids.get(&key).cloned().unwrap_or_default()
        };
        for id in candidates {
            #[cfg(test)]
            self.examined.set(self.examined.get() + 1);
            if let Some(Some(rec)) = self.overlay.get(&(model.to_string(), id.clone()))
                && unique_matches(rec, fields, values)
                && !out.iter().any(|(i, _)| *i == id)
            {
                out.push((id, rec.clone()));
            }
        }
        Ok(out)
    }

    fn all(&self, model: &str) -> R<Vec<(String, Fields)>> {
        let mut out = Vec::new();
        for (id, f) in self.backend.list(model)? {
            match self.overlay.get(&(model.to_string(), id.clone())) {
                Some(Some(now)) => out.push((id, now.clone())),
                Some(None) => {}
                None => out.push((id, f)),
            }
        }
        for id in self.inserted.get(model).into_iter().flatten() {
            if let Some(Some(f)) = self.overlay.get(&(model.to_string(), id.clone()))
                && !out.iter().any(|(i, _)| i == id)
            {
                out.push((id.clone(), f.clone()));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(k: &str, v: J) -> Fields {
        let mut m = Fields::new();
        m.insert(k.into(), v);
        m
    }

    #[test]
    fn writes_are_invisible_until_commit_and_all_or_nothing() {
        let b = obop_storage::open("memory:").unwrap();
        b.insert("t", "a", &f("n", J::from(1))).unwrap();
        let mut u = Unit::new(&*b);
        u.merge("t", "a", f("n", J::from(2))).unwrap();
        u.insert("t", "b", f("n", J::from(3))).unwrap();
        // The unit sees its own writes; the store does not yet.
        assert_eq!(Reads::get(&u, "t", "a").unwrap().unwrap()["n"], J::from(2));
        assert_eq!(Reads::all(&u, "t").unwrap().len(), 2);
        assert_eq!(Reads::find(&u, "t", "n", &J::from(3)).unwrap().len(), 1);
        assert!(Reads::find(&u, "t", "n", &J::from(1)).unwrap().is_empty());
        assert_eq!(b.get("t", "a").unwrap().unwrap()["n"], J::from(1));
        assert!(b.get("t", "b").unwrap().is_none());
        u.commit().unwrap();
        assert_eq!(b.get("t", "a").unwrap().unwrap()["n"], J::from(2));
        assert!(b.get("t", "b").unwrap().is_some());
        // A step that cannot be applied fails the whole unit.
        let mut u = Unit::new(&*b);
        u.merge("t", "a", f("n", J::from(9))).unwrap();
        u.insert("t", "b", Fields::new()).unwrap(); // duplicate id
        assert!(u.commit().is_err());
        assert_eq!(
            b.get("t", "a").unwrap().unwrap()["n"],
            J::from(2),
            "rolled back"
        );
    }

    #[test]
    fn deletes_and_the_cap() {
        let b = obop_storage::open("memory:").unwrap();
        b.insert("t", "a", &Fields::new()).unwrap();
        let mut u = Unit::new(&*b);
        u.delete("t", "a").unwrap();
        assert!(Reads::get(&u, "t", "a").unwrap().is_none());
        assert!(u.merge("t", "a", Fields::new()).is_err());
        assert!(u.delete("t", "a").is_err());
        let mut u = Unit::new(&*b);
        for i in 0..MAX_EFFECT_RECORDS {
            u.insert("t", &format!("x{i}"), Fields::new()).unwrap();
        }
        let e = u.insert("t", "over", Fields::new()).unwrap_err();
        assert!(e.contains("more than 500 records"), "{e}");
    }

    /// K39 (b): the refusal at the cap names the cap the unit was made with (a bulk create's).
    #[test]
    fn the_refusal_at_the_cap_names_the_cap_of_the_unit() {
        let b = obop_storage::open("memory:").unwrap();
        let mut u = Unit::with_cap(&*b, 3);
        for i in 0..3 {
            u.insert("t", &format!("x{i}"), Fields::new()).unwrap();
        }
        let e = u.insert("t", "over", Fields::new()).unwrap_err();
        assert!(e.contains("more than 3 records"), "{e}");
        // A budget of its own after earlier writes names the budget, not the running total.
        let mut u = Unit::new(&*b);
        u.insert("t", "y0", Fields::new()).unwrap();
        let mut u = u.own_budget();
        for i in 0..MAX_EFFECT_RECORDS {
            u.insert("t", &format!("z{i}"), Fields::new()).unwrap();
        }
        let e = u.insert("t", "over", Fields::new()).unwrap_err();
        assert!(e.contains("more than 500 records"), "{e}");
    }

    // The lookup of a uniqueness rule through the unit (D57, ask 11.4).
    fn two(code: &str, scope: Option<&str>) -> Fields {
        let mut m = f("code", J::from(code));
        if let Some(s) = scope {
            m.insert("scope".into(), J::from(s));
        }
        m
    }

    fn ask(u: &Unit<'_>, code: &str, scope: &str) -> Vec<String> {
        let mut ids: Vec<String> =
            Reads::find_unique(u, "t", &["code", "scope"], &[J::from(code), J::from(scope)])
                .unwrap()
                .into_iter()
                .map(|(id, _)| id)
                .collect();
        ids.sort();
        ids
    }

    #[test]
    fn find_unique_sees_the_units_writes_and_not_what_they_replaced() {
        for url in ["memory:", "sqlite::memory:"] {
            let b = obop_storage::open(url).unwrap();
            b.ensure_unique("obop_uq_t_code_scope", "t", &["code", "scope"])
                .unwrap();
            b.insert("t", "stored", &two("A", Some("x"))).unwrap();
            b.insert("t", "bare", &two("A", None)).unwrap();
            b.insert("t", "gone", &two("G", Some("x"))).unwrap();
            let mut u = Unit::new(&*b);
            // Stored and untouched; a missing scope is the empty text.
            assert_eq!(ask(&u, "A", "x"), ["stored"], "{url}");
            assert_eq!(ask(&u, "A", ""), ["bare"], "{url}");
            assert!(ask(&u, "A", "y").is_empty(), "{url}");
            // Added by the unit, with and without a scope.
            u.insert("t", "new", two("N", Some("x"))).unwrap();
            u.insert("t", "newbare", two("N", None)).unwrap();
            assert_eq!(ask(&u, "N", "x"), ["new"], "{url}");
            assert_eq!(ask(&u, "N", ""), ["newbare"], "{url}");
            // A stored record the unit changed is found under its new key and not its old one.
            u.merge("t", "stored", f("code", J::from("B"))).unwrap();
            assert!(ask(&u, "A", "x").is_empty(), "{url}");
            assert_eq!(ask(&u, "B", "x"), ["stored"], "{url}");
            // A scope that becomes empty again.
            u.merge("t", "new", f("scope", J::Null)).unwrap();
            assert!(ask(&u, "N", "x").is_empty(), "{url}");
            assert_eq!(ask(&u, "N", ""), ["new", "newbare"], "{url}");
            // A stored record the unit deleted is not there.
            u.delete("t", "gone").unwrap();
            assert!(ask(&u, "G", "x").is_empty(), "{url}");
            // Zero has two spellings as a float, equal as numbers: the unit's key text makes them
            // one, as `unique_matches` does, and keeps them apart from the integer 0. (No typed
            // kind holds a float, K37; this keeps a record that bypassed validation from being
            // missed inside a unit.)
            let mut z = two("", Some("x"));
            z.insert("code".into(), J::from(-0.0));
            u.insert("t", "negzero", z).unwrap();
            for probe in [J::from(0.0), J::from(-0.0)] {
                assert_eq!(ask_value(&u, probe.clone()), ["negzero"], "{url} {probe}");
            }
            assert!(ask_value(&u, J::from(0)).is_empty(), "{url}");
            // Nothing was written: the store still has the old keys.
            assert_eq!(ask_plain(&*b, "A", "x"), ["stored"], "{url}");
            assert_eq!(ask_plain(&*b, "G", "x"), ["gone"], "{url}");
        }
    }

    /// The ids a lookup of `code` (any JSON value) under the scope `"x"` finds in the unit.
    fn ask_value(u: &Unit<'_>, code: J) -> Vec<String> {
        let mut ids: Vec<String> =
            Reads::find_unique(u, "t", &["code", "scope"], &[code, J::from("x")])
                .unwrap()
                .into_iter()
                .map(|(id, _)| id)
                .collect();
        ids.sort();
        ids
    }

    fn ask_plain(b: &dyn Backend, code: &str, scope: &str) -> Vec<String> {
        Plain(b)
            .find_unique("t", &["code", "scope"], &[J::from(code), J::from(scope)])
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    #[test]
    fn find_unique_follows_a_rewind_in_both_directions() {
        let b = obop_storage::open("sqlite::memory:").unwrap();
        let mut u = Unit::new(&*b);
        u.insert("t", "a", two("K0", Some("x"))).unwrap();
        let mark = u.mark();
        // The first question comes after the change, so the list is built from the changed record
        // and has never seen the key it had before.
        u.merge("t", "a", f("code", J::from("K1"))).unwrap();
        u.insert("t", "dropped", two("D", Some("x"))).unwrap();
        assert_eq!(ask(&u, "K1", "x"), ["a"]);
        assert_eq!(ask(&u, "D", "x"), ["dropped"]);
        u.rewind(mark);
        // The record is as it was: found under the old key, and a stale entry does not show.
        assert_eq!(ask(&u, "K0", "x"), ["a"]);
        assert!(ask(&u, "K1", "x").is_empty());
        assert!(ask(&u, "D", "x").is_empty());
        // And a new write after the rewind is found too.
        u.insert("t", "later", two("D", Some("x"))).unwrap();
        assert_eq!(ask(&u, "D", "x"), ["later"]);
    }

    #[test]
    fn find_unique_does_not_look_at_every_record_of_the_unit() {
        // 2,000 rows in one unit, each asked about twice: the list answers by key.
        let b = obop_storage::open("sqlite::memory:").unwrap();
        let mut u = Unit::with_cap(&*b, 5000);
        for i in 0..2000 {
            let code = format!("C{i}");
            assert!(ask(&u, &code, "x").is_empty());
            u.insert("t", &format!("r{i}"), two(&code, Some("x")))
                .unwrap();
            assert_eq!(ask(&u, &code, "x"), [format!("r{i}")]);
        }
        assert_eq!(ask(&u, "C1999", "x"), ["r1999"]);
        // Count, not time: 4,001 questions looked at 2,000 candidates (one for each question
        // that had an answer) and at no other record of the unit. A scan of the unit for each
        // question would have looked at about 4 million.
        assert_eq!(u.examined.get(), 2001);
    }

    // Rewinding a unit (D70).
    #[test]
    fn rewind_takes_back_what_was_done_since_a_mark() {
        let b = obop_storage::open("memory:").unwrap();
        b.insert("t", "a", &f("n", J::from(1))).unwrap();
        let mut u = Unit::new(&*b);
        u.insert("t", "kept", f("n", J::from(10))).unwrap();
        let mark = u.mark();
        u.merge("t", "a", f("n", J::from(2))).unwrap();
        u.merge("t", "kept", f("n", J::from(11))).unwrap();
        u.insert("t", "dropped", f("n", J::from(3))).unwrap();
        u.delete("t", "a").unwrap();
        u.rewind(mark);
        assert_eq!(Reads::get(&u, "t", "a").unwrap().unwrap()["n"], J::from(1));
        assert_eq!(
            Reads::get(&u, "t", "kept").unwrap().unwrap()["n"],
            J::from(10)
        );
        assert!(Reads::get(&u, "t", "dropped").unwrap().is_none());
        assert_eq!(Reads::all(&u, "t").unwrap().len(), 2);
        assert_eq!(u.touched(), [("t".to_string(), "kept".to_string())]);
        u.commit().unwrap();
        assert_eq!(b.get("t", "a").unwrap().unwrap()["n"], J::from(1));
        assert_eq!(b.get("t", "kept").unwrap().unwrap()["n"], J::from(10));
        assert!(b.get("t", "dropped").unwrap().is_none());
    }
}
