//! Sequences and uniqueness (D57).
//!
//! A sequence number is taken from a counter record (`sequence_counter`, one per model, field
//! and period) inside the same unit of work as the record that carries it. The counter step is
//! committed or rolled back together with the record, so a posting that fails halfway never
//! consumes a number, and two postings can never get the same one (the unit is built under the
//! dispatcher's write lock). Uniqueness is checked against the records in the unit's view just
//! before commit, and a unique index in the database backs it up.

use super::hints::reads_clear;
use super::unit::{R, Reads, Unit};
use super::{Actor, Civil, civil};
use crate::Dispatcher;
use crate::Store;
use obop_registry::{FieldDef, ModelDef, Reset, SeqFormat, SequenceSpec};
use obop_storage::Fields;
use obop_values::{Instant, Zones};
use serde_json::Value as J;
use std::sync::Arc;

/// The model of the counter records. Not registered with the dispatcher: no command reaches it.
pub const COUNTER: &str = "sequence_counter";

pub(crate) fn counter_key(model: &str, field: &str, spec: &SequenceSpec, c: &Civil) -> String {
    match spec.reset {
        Reset::Never => format!("{model}.{field}"),
        Reset::Year => format!("{model}.{field}:{:04}", c.year),
        Reset::Month => format!("{model}.{field}:{:04}-{:02}", c.year, c.month),
    }
}

/// The year and month a number is taken in: those of the day of `now` in the platform zone
/// (D72), the same day the server dates the record with. UTC for a unit without zones.
fn calendar(zones: Option<&Zones>, now: i64) -> Civil {
    let utc = civil(now);
    let at = Instant::from_micros(now.saturating_mul(1_000_000));
    let Some((zones, at)) = zones.zip(at) else {
        return utc;
    };
    let day = zones.today(at);
    let part = |r: std::ops::Range<usize>| day.get(r).and_then(|s| s.parse::<i64>().ok());
    match (part(0..4), part(5..7), part(8..10)) {
        (Some(year), Some(month), Some(day)) => Civil {
            year,
            month,
            day,
            ..utc
        },
        _ => utc,
    }
}

fn counter_value(f: &Fields) -> i64 {
    f.get("value").and_then(J::as_i64).unwrap_or(0)
}

/// `OBOP_INVOICE_NUMBER_PREFIX`: invoices are numbered `<prefix>1`, `<prefix>2`, ... without a
/// yearly restart, to go on with the series of an earlier system (`F` goes on `F12` with `F13`).
fn invoice_prefix() -> Option<&'static str> {
    static PREFIX: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let p = PREFIX.get_or_init(|| std::env::var("OBOP_INVOICE_NUMBER_PREFIX").unwrap_or_default());
    Some(p.trim()).filter(|p| !p.is_empty())
}

/// `spec` as the series `<prefix>{seq}`; none when the prefix cannot be part of a number.
fn continued(prefix: &str, spec: &SequenceSpec) -> Option<SequenceSpec> {
    let format = SeqFormat::parse(&format!("{prefix}{{seq}}")).ok()?;
    Some(SequenceSpec {
        format,
        reset: Reset::Never,
        ..spec.clone()
    })
}

/// The highest `n` among the numbers written `<prefix>n`, or 0.
fn highest<'a>(prefix: &str, numbers: impl Iterator<Item = &'a str>) -> i64 {
    numbers
        .filter_map(|x| x.strip_prefix(prefix)?.parse::<i64>().ok())
        .max()
        .unwrap_or(0)
}

/// Take the next number of `field` and return it rendered.
pub(crate) fn next(
    unit: &mut Unit<'_>,
    model: &str,
    field: &FieldDef,
    spec: &SequenceSpec,
    now: i64,
) -> R<String> {
    let prefix = invoice_prefix().filter(|_| model == "invoice" && field.name == "number");
    let earlier = prefix.and_then(|p| continued(p, spec));
    let spec = earlier.as_ref().unwrap_or(spec);
    let c = calendar(unit.zones(), now);
    let key = counter_key(model, field.name, spec, &c);
    let (n, exists) = match unit.get(COUNTER, &key)? {
        Some(f) => (counter_value(&f) + 1, true),
        None => match prefix.filter(|_| earlier.is_some()) {
            // The first number goes on after the highest one that is already there.
            Some(p) => {
                let records = unit.stored_all(model)?;
                let numbers = records
                    .iter()
                    .filter_map(|(_, f)| f.get(field.name).and_then(J::as_str));
                (highest(p, numbers) + 1, false)
            }
            None => (1, false),
        },
    };
    let mut row = Fields::new();
    row.insert("value".into(), J::from(n));
    if exists {
        unit.merge(COUNTER, &key, row)?;
    } else {
        row.insert("model".into(), J::from(model));
        row.insert("field".into(), J::from(field.name));
        unit.insert(COUNTER, &key, row)?;
    }
    Ok(spec.format.render(c.year, c.month, n))
}

/// Number the sequence fields of `rec` that are numbered at `moment`: `None` when the record is
/// created, `Some(action)` when that action runs. A field that already has a number keeps it.
pub(crate) fn assign(
    unit: &mut Unit<'_>,
    def: &ModelDef,
    rec: &mut Fields,
    moment: Option<&str>,
    now: i64,
) -> R<()> {
    for f in &def.fields {
        let Some(spec) = &f.sequence else { continue };
        let wanted = match (spec.assign_on, moment) {
            (None, None) => true,
            (Some(a), Some(m)) => a == m,
            _ => false,
        };
        if !wanted {
            continue;
        }
        let has = matches!(rec.get(f.name), Some(J::String(s)) if !s.is_empty());
        if has {
            continue;
        }
        let number = next(unit, def.name, f, spec, now)?;
        rec.insert(f.name.to_string(), J::from(number));
    }
    Ok(())
}

/// Whether the record carries a number from a gapless sequence (it cannot be deleted).
pub(crate) fn holds_gapless_number(def: &ModelDef, rec: &Fields) -> Option<&'static str> {
    def.fields
        .iter()
        .find(|f| {
            f.sequence.as_ref().is_some_and(|s| s.gapless)
                && matches!(rec.get(f.name), Some(J::String(s)) if !s.is_empty())
        })
        .map(|f| f.name)
}

// ---- backfill -----------------------------------------------------------------------------

/// States a record is in once `to` has been reached: `to` itself and every state the declared
/// transitions lead on to.
fn states_from(def: &ModelDef, field: &str, to: &str) -> Vec<String> {
    let mut seen = vec![to.to_string()];
    let mut i = 0;
    while i < seen.len() {
        let cur = seen[i].clone();
        for (_, t) in def.transitions() {
            if t.field == field
                && t.from.is_none_or(|f| f == cur)
                && !seen.iter().any(|s| s == t.to)
                && t.to != "cancelled"
            {
                seen.push(t.to.to_string());
            }
        }
        i += 1;
    }
    seen
}

/// What `obop sequences backfill` did: the model, the field and how many records were numbered.
pub type Backfilled = Vec<(String, String, usize)>;

impl Dispatcher {
    /// Number the records that were created before a sequence field existed (or were written
    /// straight into the store): in the order they were created, from the current counter. A
    /// sequence that numbers at creation numbers every record without a number; one that numbers
    /// when an action runs numbers the records that have passed that action (are in its target
    /// state or a state that follows it). Each field is one transaction: it all happens or none
    /// of it does. `model` and `field` narrow the work.
    pub fn backfill_sequences(
        &self,
        store: &Store,
        model: Option<&str>,
        field: Option<&str>,
    ) -> Result<Backfilled, String> {
        let _txn = crate::shared::txn_lock(self.shared.get(), &self.txn)?;
        let eng = self.engine(store);
        let defs: Vec<Arc<ModelDef>> = {
            let g = self.models.read().unwrap();
            let mut v: Vec<_> = g.values().map(|m| m.def.clone()).collect();
            v.sort_by_key(|d| d.name);
            v
        };
        let mut out = Vec::new();
        for def in defs {
            if model.is_some_and(|m| m != def.name) {
                continue;
            }
            for f in def.fields.iter().filter(|f| f.sequence.is_some()) {
                if field.is_some_and(|x| x != f.name) {
                    continue;
                }
                let Some(spec) = f.sequence.clone() else {
                    continue;
                };
                let passed: Option<Vec<String>> = spec.assign_on.and_then(|a| {
                    def.commands
                        .iter()
                        .find(|c| c.name == a)
                        .and_then(|c| c.transition)
                        .map(|t| states_from(&def, t.field, t.to))
                });
                let state_field = spec
                    .assign_on
                    .and_then(|a| def.commands.iter().find(|c| c.name == a))
                    .and_then(|c| c.transition)
                    .map(|t| t.field);
                let mut unit = eng.unit_unbounded();
                let mut n = 0;
                // D76 Q9: only the records that still need a number are read, not the whole
                // model, and a second run reads none. `needs` is the definition of which they
                // are; the database's form of it is checked against it in every read.
                let needs = |rec: &Fields| {
                    if matches!(rec.get(f.name), Some(J::String(s)) if !s.is_empty()) {
                        return false;
                    }
                    match (&passed, state_field) {
                        (Some(ok), Some(sf)) => {
                            let cur = rec.get(sf).and_then(J::as_str).unwrap_or_default();
                            ok.iter().any(|s| s == cur)
                        }
                        _ => true,
                    }
                };
                let state_in = match (&passed, state_field) {
                    // A state that is the empty text would also match a record without one.
                    (Some(ok), _) if ok.iter().any(String::is_empty) => None,
                    (Some(ok), Some(sf)) => Some((sf, ok.as_slice())),
                    _ => None,
                };
                let ask = if matches!((&passed, state_in), (Some(_), None)) {
                    None
                } else {
                    obop_storage::spec::QuerySpec::text_unset(def.name, f.name, state_in).ok()
                };
                let todo = crate::pushdown::lookup::rows(
                    &eng.pushdown,
                    eng.backend(),
                    def.name,
                    ask,
                    None,
                    &needs,
                )?;
                for (id, rec) in todo {
                    if !needs(&rec) {
                        continue;
                    }
                    let number = next(&mut unit, def.name, f, &spec, eng.now())?;
                    let mut patch = Fields::new();
                    patch.insert(f.name.to_string(), J::from(number));
                    unit.merge(def.name, &id, patch)?;
                    n += 1;
                }
                if n > 0 {
                    let touched = unit.touched();
                    let look = |m: &str| eng.def(m);
                    unit.commit()
                        .map_err(|e| explain_db_error(e, &touched, &look))?;
                }
                out.push((def.name.to_string(), f.name.to_string(), n));
            }
        }
        Ok(out)
    }
}

// ---- uniqueness ---------------------------------------------------------------------------

/// Each uniqueness constraint of a model: the field and the fields that scope it. A sequence is
/// unique by construction and is also indexed, so a restore or an import cannot duplicate one.
pub(crate) fn unique_specs(def: &ModelDef) -> Vec<(&'static str, Vec<&'static str>)> {
    def.fields
        .iter()
        .filter_map(|f| match (&f.unique, &f.sequence) {
            (Some(u), _) => Some((f.name, u.with.clone())),
            (None, Some(_)) => Some((f.name, Vec::new())),
            _ => None,
        })
        .collect()
}

/// The name of the database constraint for a model and its fields (at most 63 characters, which
/// is the PostgreSQL limit, with a hash when the readable name would be longer).
pub(crate) fn index_name(model: &str, fields: &[&str]) -> String {
    let readable = format!("obop_uq_{model}_{}", fields.join("_"));
    if readable.len() <= 63 {
        return readable;
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in readable.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{}_{:016x}", &readable[..46], h)
}

/// The names of the database constraints `def` declares (what [`ensure_indexes`] makes).
pub(crate) fn index_names(def: &ModelDef) -> Vec<String> {
    unique_specs(def)
        .into_iter()
        .map(|(field, with)| {
            let mut cols = vec![field];
            cols.extend(with.iter().copied());
            index_name(def.name, &cols)
        })
        .collect()
}

/// Declare the typed layout of `def` to the store (D104): on PostgreSQL its table is made or
/// checked here, and on every backend the contract of its columns is kept from now on. A model
/// whose table cannot be had is not served: a process that went on would write its records as
/// documents next to a table of the same name. The error says which model and why.
pub(crate) fn ensure_layout(
    backend: &dyn obop_storage::Backend,
    module: &obop_registry::Module,
    def: &ModelDef,
) -> Result<(), String> {
    match &def.ext.typed {
        Some(typed) => backend.layout_set(&typed.0, &module.id).map_err(|e| {
            format!(
                "the typed layout of {} could not be set up, and the model is not served: {e}",
                def.name
            )
        }),
        None => Ok(()),
    }
}

/// Create the database constraints of `defs` (the models of one module) that the database does not
/// have yet. The names it has are read once (`Backend::unique_indexes`) and only a missing one is
/// asked for: the same meaning as `CREATE UNIQUE INDEX IF NOT EXISTS`, which on PostgreSQL needs
/// the ownership of `obop_record` even when the index is there, so a serving role that does not
/// own it printed one warning per rule at every start. A backend that lists none (memory) or
/// cannot list them is asked for every rule, as before. A database that already holds duplicates
/// keeps working (the write-time check still applies). What could not be made is said in ONE
/// line for the module: how many, which rules, why, and how the owner makes them.
pub(crate) fn ensure_indexes<'a>(
    backend: &dyn obop_storage::Backend,
    module: &str,
    defs: impl IntoIterator<Item = &'a ModelDef>,
) {
    // The names the module needs first: a module with no unique rule asks the database nothing
    // (a start asked once per module, and every ask is a round trip: D108).
    let mut wanted: Vec<(String, &'static str, &'static str, Vec<&'static str>)> = Vec::new();
    for def in defs {
        for (field, with) in unique_specs(def) {
            let mut cols = vec![field];
            cols.extend(with.iter().copied());
            wanted.push((index_name(def.name, &cols), def.name, field, cols));
        }
    }
    if wanted.is_empty() {
        return;
    }
    let have: std::collections::HashSet<String> = backend
        .unique_indexes()
        .map(|names| names.into_iter().collect())
        .unwrap_or_default();
    let mut refused: Vec<(String, String)> = Vec::new();
    for (name, model, field, cols) in &wanted {
        if have.contains(name) {
            continue;
        }
        if let Err(e) = backend.ensure_unique(name, model, cols) {
            refused.push((format!("{model}.{field}"), e));
        }
    }
    if let Some(line) = missing_indexes_line(module, &refused) {
        warn(line);
    }
}

/// How many rule names and reasons the line names before it says how many more there are.
const NAMED: usize = 10;

/// The one line for the unique indexes of `module` that could not be made, or `None` when all
/// could. `refused` holds the rule (`model.field`) and the database's reason.
pub(crate) fn missing_indexes_line(module: &str, refused: &[(String, String)]) -> Option<String> {
    if refused.is_empty() {
        return None;
    }
    let more = |n: usize| {
        if n > NAMED {
            format!(" and {} more", n - NAMED)
        } else {
            String::new()
        }
    };
    let rules: Vec<&str> = refused.iter().map(|(r, _)| r.as_str()).collect();
    let mut reasons: Vec<&str> = Vec::new();
    for (_, e) in refused {
        if !reasons.contains(&e.as_str()) {
            reasons.push(e);
        }
    }
    let n = refused.len();
    Some(format!(
        "warning: {n} unique {} of module {module} could not be made ({}{}): {}{}. \
         The rules are still checked on every write. When the reason is the ownership of \
         obop_record, a command of this program that opens the database as its owner makes \
         them (its `storage indexes` command with OBOP_DATABASE_URL set to the owner's \
         address); when the data breaks a rule, the records that share its key must be changed \
         first",
        if n == 1 { "index" } else { "indexes" },
        rules
            .iter()
            .take(NAMED)
            .copied()
            .collect::<Vec<_>>()
            .join(", "),
        more(rules.len()),
        reasons
            .iter()
            .take(3)
            .copied()
            .collect::<Vec<_>>()
            .join("; "),
        if reasons.len() > 3 {
            format!(" and {} other reasons", reasons.len() - 3)
        } else {
            String::new()
        },
    ))
}

/// Print a warning of the start-up on stderr. In a test, the lines are also kept for the thread
/// that asked (`warnings_of`), so a test can count them.
fn warn(line: String) {
    keep(&line);
    eprintln!("{line}");
}

#[cfg(not(test))]
fn keep(_line: &str) {}

#[cfg(test)]
fn keep(line: &str) {
    sink::WARNINGS.with(|w| {
        if let Some(lines) = w.borrow_mut().as_mut() {
            lines.push(line.to_string());
        }
    });
}

/// The warnings a test asked to see, per thread (`warnings_of`).
#[cfg(test)]
mod sink {
    thread_local! {
        pub(super) static WARNINGS: std::cell::RefCell<Option<Vec<String>>> =
            const { std::cell::RefCell::new(None) };
    }
}

/// Runs `f` and returns, with its result, the warnings `warn` printed on this thread meanwhile.
#[cfg(test)]
pub(crate) fn warnings_of<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
    let before = sink::WARNINGS.with(|w| w.replace(Some(Vec::new())));
    let out = f();
    let lines = sink::WARNINGS
        .with(|w| w.replace(before))
        .unwrap_or_default();
    (out, lines)
}

fn norm(rec: &Fields, f: &str) -> J {
    match rec.get(f) {
        None | Some(J::Null) => J::from(""),
        Some(v) => v.clone(),
    }
}

fn shown(v: &J) -> String {
    match v {
        J::String(s) => format!("{s:?}"),
        other => other.to_string(),
    }
}

/// Refuse the unit if any record it inserted or changed would share a unique value with another
/// record, as the unit would leave things.
pub(crate) fn check_unique(
    unit: &Unit<'_>,
    lookup: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    actor: &Actor,
) -> R<()> {
    check_unique_keys(unit, lookup, actor, &unit.touched())
}

/// Ask the store at once for the keys the rows of a bulk create carry, one statement per rule on
/// PostgreSQL (K36). The keys are read from the rows as given; a row whose key changes on the way
/// (a default, a number, a canonical form) is asked about on its own when it is checked, so the
/// answers are the same as without this. Only keys of exact text (a text, a whole number, a
/// yes/no) are asked ahead: any other value (a fraction, a list, an object) is refused by the
/// row's checks before its key is looked up, and asking for it would read the model.
pub(crate) fn prefetch_unique_keys<'r>(
    unit: &Unit<'_>,
    def: &ModelDef,
    rows: impl Iterator<Item = &'r Fields> + Clone,
) -> R<()> {
    fn exact(v: &J) -> bool {
        match v {
            J::String(s) => !s.contains('\0'),
            J::Number(n) => n.is_i64() || n.is_u64(),
            J::Bool(_) => true,
            _ => false,
        }
    }
    for (field, with) in unique_specs(def) {
        let keys: Vec<Vec<J>> = rows
            .clone()
            .filter_map(|rec| {
                let value = match rec.get(field) {
                    None | Some(J::Null) => return None,
                    Some(J::String(s)) if s.is_empty() => return None,
                    Some(v) => v.clone(),
                };
                let mut values = vec![value];
                values.extend(with.iter().map(|w| norm(rec, w)));
                values.iter().all(exact).then_some(values)
            })
            .collect();
        if keys.len() < 2 {
            continue;
        }
        let mut fields = vec![field];
        fields.extend(with.iter().copied());
        unit.prefetch_unique(def.name, &fields, &keys)?;
    }
    Ok(())
}

/// Like `check_unique`, for the given records only (a bulk create checks each new row as it adds
/// it, instead of every row again).
pub(crate) fn check_unique_keys(
    unit: &Unit<'_>,
    lookup: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    actor: &Actor,
    keys: &[(String, String)],
) -> R<()> {
    // The model rules (D88) first: a rule refuses before a duplicate does.
    super::model_rules::check(unit, lookup, keys)?;
    for (model, id) in keys.iter().cloned() {
        let Some(def) = lookup(&model) else { continue };
        let specs = unique_specs(&def);
        if specs.is_empty() {
            continue;
        }
        let Some(rec) = Reads::get(unit, &model, &id)? else {
            continue;
        };
        for (field, with) in specs {
            let value = match rec.get(field) {
                None | Some(J::Null) => continue,
                Some(J::String(s)) if s.is_empty() => continue,
                Some(v) => v.clone(),
            };
            // The rule's key as the unique index holds it: the field, then each scope field (a
            // missing one is the empty text). One keyed lookup finds the records that share it;
            // the record itself is not a collision.
            let mut fields = vec![field];
            fields.extend(with.iter().copied());
            let mut values = vec![value.clone()];
            values.extend(with.iter().map(|w| norm(&rec, w)));
            let shared = Reads::find_unique(unit, &model, &fields, &values)?;
            if shared.iter().any(|(other, _)| *other != id) {
                let scope = if with.is_empty() {
                    String::new()
                } else {
                    format!(" with the same {}", with.join(" and "))
                };
                // The value may be a stored one that the caller did not send (it changed a
                // field of the scope): quoted only to who reads the field in clear (D40).
                let clear = def.fields.iter().find(|f| f.name == field);
                let quoted = match clear.is_some_and(|f| reads_clear(actor, f)) {
                    true => shown(&value),
                    false => "that value".into(),
                };
                return Err(format!(
                    "{model}.{field} must be unique: {quoted} is already used by another record{scope}"
                ));
            }
        }
    }
    Ok(())
}

/// Turn a database constraint violation into the message of the rule it enforces. Anything else
/// is returned as it is.
pub(crate) fn explain_db_error(
    e: String,
    touched: &[(String, String)],
    lookup: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
) -> String {
    if !e.contains("obop_uq_") {
        return e;
    }
    for (model, _) in touched {
        let Some(def) = lookup(model) else { continue };
        for (field, with) in unique_specs(&def) {
            let mut cols = vec![field];
            cols.extend(with.iter().copied());
            if e.contains(&index_name(def.name, &cols)) {
                return format!(
                    "{}.{field} must be unique: another record with that value was saved at the same moment",
                    def.name
                );
            }
        }
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;
    use obop_registry::SeqFormat;

    #[test]
    fn formats_render_and_validate() {
        let f = SeqFormat::parse("INV-{year}-{seq:05}").unwrap();
        assert_eq!(f.render(2026, 3, 42), "INV-2026-00042");
        let f = SeqFormat::parse("{seq}/{month}.{year}").unwrap();
        assert_eq!(f.render(2026, 3, 123456), "123456/03.2026");
        for bad in [
            "",
            "INV",
            "{seq}{seq}",
            "{seq:0}",
            "{seq:13}",
            "{seqx}",
            "{year",
            "X{seq}!",
            "{seq:ab}",
        ] {
            assert!(SeqFormat::parse(bad).is_err(), "{bad:?}");
        }
        assert!(SeqFormat::parse(&"a".repeat(41)).is_err());
    }

    #[test]
    fn counters_are_per_period_and_roll_back_with_the_unit() {
        let b = obop_storage::open("memory:").unwrap();
        let field = FieldDef::new("number", "n", obop_types::DataClass::None, false, "g").sequence(
            "INV-{year}-{seq:03}",
            true,
            Reset::Year,
        );
        let spec = field.sequence.clone().unwrap();
        let y2026 = 1_790_000_000; // 2026-09
        let y2027 = 1_810_000_000; // 2027-04
        let mut u = Unit::new(&*b);
        assert_eq!(
            next(&mut u, "inv", &field, &spec, y2026).unwrap(),
            "INV-2026-001"
        );
        assert_eq!(
            next(&mut u, "inv", &field, &spec, y2026).unwrap(),
            "INV-2026-002"
        );
        assert_eq!(
            next(&mut u, "inv", &field, &spec, y2027).unwrap(),
            "INV-2027-001"
        );
        // Nothing was committed: a dropped unit consumed nothing.
        drop(u);
        assert_eq!(b.count(COUNTER).unwrap(), 0);
        let mut u = Unit::new(&*b);
        assert_eq!(
            next(&mut u, "inv", &field, &spec, y2026).unwrap(),
            "INV-2026-001"
        );
        u.commit().unwrap();
        let mut u = Unit::new(&*b);
        assert_eq!(
            next(&mut u, "inv", &field, &spec, y2026).unwrap(),
            "INV-2026-002"
        );
    }

    #[test]
    fn index_names_fit_postgres() {
        assert_eq!(index_name("a", &["b"]), "obop_uq_a_b");
        let long = index_name(&"m".repeat(40), &["field_one", "field_two"]);
        assert!(long.len() <= 63, "{long}");
        assert_ne!(
            long,
            index_name(&"m".repeat(40), &["field_one", "field_three"])
        );
    }
}

#[cfg(test)]
mod continued_tests {
    use super::*;

    #[test]
    fn a_prefix_goes_on_after_the_highest_number_that_is_there() {
        let numbers = ["F8", "K8", "F12", "F9", "INV-2026-00001", "Fx"];
        assert_eq!(highest("F", numbers.into_iter()), 12);
        assert_eq!(highest("R", numbers.into_iter()), 0);
        let spec = SequenceSpec {
            format: SeqFormat::parse("INV-{year}-{seq:05}").unwrap(),
            assign_on: Some("post"),
            gapless: true,
            reset: Reset::Year,
        };
        let f = continued("F", &spec).unwrap();
        assert_eq!(f.format.render(2026, 12, 13), "F13");
        assert_eq!(f.reset, Reset::Never);
        assert!(continued("{x}", &spec).is_none());
    }
}
