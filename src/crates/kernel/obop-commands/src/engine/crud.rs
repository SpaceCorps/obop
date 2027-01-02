//! The generated get, list, search, create, update and delete and the generic action, built on
//! the unit of work, computed fields, row-level access and sequences.

use super::access::{Gate, creator_blocked};
use super::computed::Computer;
use super::effects::{lookup_fn, run_action};
use super::hints::{self, FillCtx};
use super::implied;
use super::seq;
use super::unit::{Plain, R, Reads, Unit};
use super::{Actor, Engine};
use crate::Value;
use crate::collate::DbRules;
use crate::guards;
use crate::kinds::{self, Path};
use crate::paging::Found;
use crate::pushdown::{self, Mode};
use crate::query::{PathEnv, Query};
use crate::store::{declared_fields, id_of};
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef, is_valid_date};
use obop_storage::Fields;
use serde_json::Value as J;
use std::collections::BTreeMap;
use std::sync::Arc;

pub(crate) fn to_row(id: &str, f: &Fields) -> Value {
    let mut m: BTreeMap<String, Value> = f
        .iter()
        .map(|(k, v)| (k.clone(), Value::from_json(v)))
        .collect();
    m.insert("id".into(), Value::text(id));
    Value::Map(m)
}

pub(crate) fn to_fields(m: &BTreeMap<String, Value>) -> Fields {
    m.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()
}

/// Governed fields start at their first option.
pub(crate) fn default_governed(def: &ModelDef, f: &mut Fields) {
    for g in def.governed_fields() {
        if f.get(g).is_none_or(J::is_null)
            && let Some(first) = def
                .fields
                .iter()
                .find(|d| d.name == g)
                .and_then(|d| d.kind.options().first())
        {
            f.insert(g.to_string(), J::from(*first));
        }
    }
}

/// The `own` field of a model with row-level access defaults to the person creating the record.
pub(crate) fn own_default(def: &ModelDef, f: &mut Fields, actor: &Actor) {
    if let Some(own) = def.access.as_ref().and_then(|a| a.own)
        && !actor.id.is_empty()
        && f.get(own)
            .is_none_or(|v| v.is_null() || v.as_str() == Some(""))
    {
        f.insert(own.to_string(), J::from(actor.id.clone()));
    }
}

/// How one value is held to the limits of its field (D90).
#[derive(Clone, Copy)]
struct Held {
    /// The value is the one already stored (an update that sends the record back as it is). It is
    /// checked for its kind like any other, but not against the limits of the field: a value is
    /// held to a limit when it is written, not for being there.
    unchanged: bool,
    /// A refusal may state how long or how large the value is. Not when the caller cannot know
    /// that (an agent holding a masked token, a value an action derived from a record).
    say_value: bool,
}

/// Whether `model` is a typed model (D104): its dates and instants hold PostgreSQL's whole range.
fn typed_model(lookup: &dyn Fn(&str) -> Option<Arc<ModelDef>>, model: &str) -> bool {
    lookup(model).is_some_and(|d| d.ext.typed.is_some())
}

fn check_json(
    reads: &dyn Reads,
    gate: &Gate<'_>,
    lookup: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    model: &str,
    f: &FieldDef,
    v: &J,
    held: Held,
) -> R<()> {
    let Held {
        unchanged,
        say_value,
    } = held;
    let (name, kind) = (f.name, &f.kind);
    let wrong = || Err(format!("{model}.{name} must be {}", kind.describe()));
    match (kind, v) {
        (FieldKind::Text | FieldKind::LongText, J::String(s)) => {
            if unchanged {
                Ok(())
            } else {
                // A btree row above 2,704 bytes makes an INSERT fail (D78), so a value of an
                // indexed field is refused above 1,000 bytes before it reaches the database.
                if s.len() > obop_registry::index::INDEXED_TEXT_MAX_BYTES
                    && lookup(model).is_some_and(|d| crate::indexes::text_is_indexed(&d, f))
                {
                    let size = if say_value {
                        format!("; this value has {} bytes", s.len())
                    } else {
                        String::new()
                    };
                    return Err(format!(
                        "{model}.{name} is indexed and holds at most {} bytes{size}",
                        obop_registry::index::INDEXED_TEXT_MAX_BYTES
                    ));
                }
                kinds::check_text_limits(model, f, s, say_value)
            }
        }
        (FieldKind::Number | FieldKind::Money, J::Number(n)) if n.is_i64() => match n.as_i64() {
            Some(i) if !unchanged => kinds::check_int_limits(model, f, i, say_value),
            _ => Ok(()),
        },
        (FieldKind::Bool, J::Bool(_)) => Ok(()),
        // A stored image or file (D60): a well-formed id of an existing blob of the right sort.
        // Who may use which blob is the reference guard's business.
        (FieldKind::Image(_) | FieldKind::File(_), J::String(id)) => {
            let meta = if obop_storage::blob::valid_id(id) {
                reads.get(obop_storage::blob::MODEL, id)?
            } else {
                None
            };
            let is_picture = meta.as_ref().is_some_and(|m| {
                matches!(
                    m.get("content_type").and_then(J::as_str),
                    Some("image/png" | "image/jpeg")
                )
            });
            if meta.is_some() && (is_picture || !matches!(kind, FieldKind::Image(_))) {
                Ok(())
            } else {
                wrong()
            }
        }
        (FieldKind::Date, J::String(t)) if is_valid_date(t) => match unchanged {
            true => Ok(()),
            false => kinds::check_date_limits(model, f, t, say_value),
        },
        // A date of a typed model over PostgreSQL's whole range, `infinity` included (D104,
        // OR-47 (e)): in the canonical form of `obop_values::wide`, as it is stored.
        (FieldKind::Date, J::String(t)) if typed_model(lookup, model) => {
            kinds::check_canonical(model, name, kind, true, t)?;
            match unchanged {
                true => Ok(()),
                false => kinds::check_date_limits(model, f, t, say_value),
            }
        }
        // Decimals and instants are stored as canonical text (D72); every write path
        // canonicalises first, so anything else here is refused.
        (FieldKind::Decimal { .. } | FieldKind::Datetime | FieldKind::Numeric, J::String(t)) => {
            let wide = matches!(kind, FieldKind::Datetime) && typed_model(lookup, model);
            kinds::check_canonical(model, name, kind, wide, t)?;
            if matches!(kind, FieldKind::Decimal { .. }) && !unchanged {
                kinds::check_decimal_limits(model, f, t, say_value)?;
            }
            Ok(())
        }
        // The kinds of D104 Decision 2: any JSON value (a JSON null is a value of a `json` field
        // that a typed model keeps), and a list of texts and nulls.
        (FieldKind::Json, v) if kinds::json_ok(v) => Ok(()),
        (FieldKind::TextList, v) if kinds::text_list_ok(v) => Ok(()),
        (FieldKind::Select(o), J::String(t)) if o.contains(&t.as_str()) => Ok(()),
        (FieldKind::Ref(to), J::String(id)) => {
            // A typed model (D104) holds its keys in one spelling (a uuid in lower case, a whole
            // number without a sign or zeros). A reference is stored as that text, so a pushed
            // row rule and a join compare it as it is: another spelling of an id is refused.
            if let Some(t) = lookup(to).as_ref().and_then(|d| d.ext.typed.clone())
                && t.0.canon_id(id).as_deref() != Ok(id.as_str())
            {
                return Err(format!(
                    "{model}.{name} must be {}; write the id of a {to} in its canonical form",
                    kind.describe()
                ));
            }
            // A record the caller cannot see is reported exactly like one that is not there.
            let seen = match (reads.get(to, id)?, lookup(to)) {
                (Some(rec), Some(tdef)) => gate.visible(&tdef, &rec),
                (Some(_), None) => true,
                (None, _) => false,
            };
            if seen {
                Ok(())
            } else {
                Err(format!(
                    "{model}.{name} must be {}; there is no {to} {id}",
                    kind.describe()
                ))
            }
        }
        _ => wrong(),
    }
}

/// Validate the fields of a create (`creating`: every required field must be present) or of an
/// update against their kinds (D47), required flags, limits (D90) and refs. A ref must name a
/// record the caller can see.
pub(crate) fn check_fields(
    reads: &dyn Reads,
    lookup: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    actor: &Actor,
    def: &ModelDef,
    fields: &Fields,
    creating: bool,
) -> R<()> {
    check_fields_against(reads, lookup, actor, def, fields, creating, None)
}

/// As [`check_fields`] for an update of a record that is `stored`: a value that equals the stored
/// one is not held to the limits of its field again (D90 Decision 6), so a record above a limit
/// that was lowered later can still be saved with its other fields changed, and a form that sends
/// the whole record back works. Every other check (kind, refs, required) still runs on it.
///
/// A refusal of a limit states the length or the number the caller wrote, unless the caller is an
/// agent: its tokens were restored to the real values before this runs, so the count would tell
/// it about data it may not read (D90 Decision 5).
pub(crate) fn check_fields_against(
    reads: &dyn Reads,
    lookup: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    actor: &Actor,
    def: &ModelDef,
    fields: &Fields,
    creating: bool,
    stored: Option<&Fields>,
) -> R<()> {
    let how = Writing {
        creating,
        stored,
        say_value: !actor.agent,
    };
    check_with(reads, lookup, actor, def, fields, how)
}

/// As [`check_fields_against`] for the values an action effect writes (`create`, `set`, `adjust`):
/// they are the action's, copied from the record or from the author's constants, and the caller
/// may not be allowed to read the field they came from (`$self.salary`), so a refusal of a limit
/// never states their length or number, whoever the caller is (D90 Decision 5).
pub(crate) fn check_effect_fields(
    reads: &dyn Reads,
    lookup: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    actor: &Actor,
    def: &ModelDef,
    fields: &Fields,
    creating: bool,
    stored: Option<&Fields>,
) -> R<()> {
    let how = Writing {
        creating,
        stored,
        say_value: false,
    };
    check_with(reads, lookup, actor, def, fields, how)
}

/// What kind of write `check_with` is checking.
#[derive(Clone, Copy)]
struct Writing<'a> {
    /// A create: every required field must be present.
    creating: bool,
    /// The record as it is stored, for an update.
    stored: Option<&'a Fields>,
    /// A refusal of a limit may state the length or number written.
    say_value: bool,
}

fn check_with(
    reads: &dyn Reads,
    lookup: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    actor: &Actor,
    def: &ModelDef,
    fields: &Fields,
    how: Writing<'_>,
) -> R<()> {
    let Writing {
        creating,
        stored,
        say_value,
    } = how;
    let gate = Gate::new(reads, lookup, actor);
    for f in &def.fields {
        if f.computed.is_some() {
            continue;
        }
        match fields.get(f.name) {
            None if creating && f.required => {
                return Err(format!("{}.{} is required", def.name, f.name));
            }
            None => {}
            // A JSON null of a `json` field is a value, as `jsonb` 'null' is one for a NOT NULL
            // column, so a required `json` field holds it (OR-47, 2026-12-04). In a field of any
            // other kind a null is the one empty value and a required field refuses it.
            Some(J::Null) if f.required && !f.kind.keeps_json_null() => {
                return Err(format!(
                    "{}.{} is required and cannot be null",
                    def.name, f.name
                ));
            }
            Some(J::Null) => {}
            Some(v) => {
                let held = Held {
                    unchanged: stored.is_some_and(|s| s.get(f.name) == Some(v)),
                    say_value,
                };
                check_json(reads, &gate, lookup, def.name, f, v, held)?
            }
        }
    }
    check_index_rows(lookup, def, fields, stored, say_value)
}

/// The text values that one index row holds together are at most 1,000 bytes each (checked per
/// field) and 2,000 bytes in all (D78 Q126): a btree row above 2,704 bytes makes an INSERT fail
/// whatever its columns are. A group is checked when one of its values is written and is not the
/// stored one; a value that is not written is read from the stored record.
fn check_index_rows(
    lookup: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    def: &ModelDef,
    fields: &Fields,
    stored: Option<&Fields>,
    say_value: bool,
) -> R<()> {
    let Some(m) = lookup(def.name) else {
        return Ok(());
    };
    let text = |fs: &Fields, c: &str| fs.get(c).and_then(J::as_str).map(str::len);
    for group in obop_registry::index::text_row_groups(&m) {
        let written = group.iter().any(|c| {
            text(fields, c).is_some() && stored.is_none_or(|s| s.get(*c) != fields.get(*c))
        });
        if !written {
            continue;
        }
        let total: usize = group
            .iter()
            .map(|c| {
                text(fields, c)
                    .or_else(|| stored.and_then(|s| text(s, c)))
                    .unwrap_or(0)
            })
            .sum();
        if total > obop_registry::index::INDEXED_ROW_TEXT_MAX_BYTES {
            let size = if say_value {
                format!("; these values have {total} bytes")
            } else {
                String::new()
            };
            return Err(format!(
                "{}.{} are indexed together and hold at most {} bytes in all{size}",
                def.name,
                group.join(", "),
                obop_registry::index::INDEXED_ROW_TEXT_MAX_BYTES
            ));
        }
    }
    Ok(())
}

/// A stored record as a row, computed fields filled in, over the children `actor` may see.
pub(crate) fn row(eng: &Engine, def: &ModelDef, id: &str, actor: &Actor) -> R<Value> {
    let reads = Plain(eng.backend());
    let look = lookup_fn(eng);
    let mut f = reads
        .get(def.name, id)?
        .ok_or_else(|| "record vanished".to_string())?;
    Computer::new(&reads, &look, false)
        .for_reader(eng, actor)
        .fill(def, id, &mut f);
    Ok(to_row(id, &f))
}

fn commit(eng: &Engine, unit: Unit<'_>) -> R<()> {
    let touched = unit.touched();
    let look = lookup_fn(eng);
    unit.commit()
        .map_err(|e| seq::explain_db_error(e, &touched, &look))
}

/// `commit` for a unit that may hold records the server filled a picture into (an action's
/// effect, a module's `create_all`): their files are held once the records are stored.
fn commit_holding(eng: &Engine, unit: Unit<'_>, actor: &Actor) -> R<()> {
    let look = lookup_fn(eng);
    let filled = crate::blobs::filled_of(&unit, &look);
    commit(eng, unit)?;
    crate::blobs::hold_filled(&eng.store, &look, &filled, &actor.caller);
    Ok(())
}

pub(crate) fn get(eng: &Engine, def: &Arc<ModelDef>, input: &Value) -> R<Value> {
    let id = id_of(input)?;
    let actor = Actor::from_input(input);
    let reads = Plain(eng.backend());
    let look = lookup_fn(eng);
    let mut f = Gate::new(&reads, &look, &actor).load(def, &id)?;
    Computer::new(&reads, &look, false)
        .for_reader(eng, &actor)
        .fill(def, &id, &mut f);
    Ok(to_row(&id, &f))
}

/// Require the live row and field permissions even when an entry predates a rule.
pub(crate) fn history(eng: &Engine, def: &ModelDef, input: &Value) -> R<Value> {
    let id = id_of(input)?;
    let actor = Actor::from_input(input);
    let Value::Map(args) = input else {
        return Err("expected an object".into());
    };
    let limit = match args.get("limit") {
        None => 50,
        Some(Value::Int(n @ 1..=200)) => *n as usize,
        _ => return Err("limit must be an integer from 1 to 200".into()),
    };
    let mut q = obop_storage::HistoryQuery::of(def.name, &id, limit);
    q.before_seq = match args.get("after") {
        None => None,
        Some(Value::Int(n)) if *n > 0 => Some(*n),
        _ => return Err("after must be a positive entry number".into()),
    };
    let reads = Plain(eng.backend());
    let look = lookup_fn(eng);
    let gate = Gate::new(&reads, &look, &actor);
    let missing = || crate::errors::no_record(def.name, &id);
    match reads.get(def.name, &id)? {
        Some(row) if gate.visible(def, &row) => (),
        None if actor.admin => {
            let last = eng
                .backend()
                .history(&obop_storage::HistoryQuery::of(def.name, &id, 1))?;
            if last.first().is_none_or(|x| x.op != "delete") {
                return Err(missing());
            }
        }
        _ => return Err(missing()),
    }
    let entries = eng.backend().history(&q)?;
    let kind = if actor.agent {
        crate::PrincipalKind::Agent
    } else {
        crate::PrincipalKind::User
    };
    Ok(Value::List(
        entries
            .into_iter()
            .map(|row| {
                let mut values = BTreeMap::new();
                let changed: Vec<_> = def
                    .fields
                    .iter()
                    .filter(|f| {
                        actor.holds(f.permission_group)
                            && f.class.is_some_and(|class| {
                                !matches!(
                                    crate::mode_for(kind, class, f.personal_data),
                                    obop_types::MaskMode::Deny
                                )
                            })
                            && row.changed.contains_key(f.name)
                    })
                    .map(|f| {
                        let change = &row.changed[f.name];
                        if !actor.agent && crate::store::visible_history_values(f, change) {
                            let mut pair = BTreeMap::new();
                            for (key, name) in [("b", "before"), ("a", "after")] {
                                if let Some(value) = change.get(key) {
                                    pair.insert(name, value);
                                }
                            }
                            values.insert(f.name, pair);
                        }
                        f.name
                    })
                    .collect();
                Value::from_json(&serde_json::json!({
                    "values": values,
                    "seq": row.seq, "at": row.at, "actor": row.actor, "op": row.op,
                    "changed": changed, "row_version": row.row_version,
                    "agent": row.via.get("agent"), "surface": row.via.get("surface"),
                    "batch_id": row.batch_id
                }))
            })
            .collect(),
    ))
}

/// Parse the input of `list` or `search`. The dispatcher's guard has already refused the fields
/// and the paths the caller cannot read; the handler only needs the structure, and the registry
/// to follow a path (D105 Decision 6).
fn parse_query(eng: &Engine, def: &ModelDef, input: &Value) -> R<Query> {
    let look = lookup_fn(eng);
    let env = PathEnv {
        lookup: &look,
        may_list: &|_| true,
        usable: &|_, _| true,
    };
    let paths = eng.pushdown.paths().then_some(&env);
    Query::parse_with(def, input, &|_| true, &eng.zones(), paths)
}

/// `list`: the rows of the page and the number of matches before paging, over the records the
/// caller may see. (`search` has its own answer, [`search`].)
pub(crate) fn query(eng: &Engine, def: &Arc<ModelDef>, input: &Value) -> R<(Vec<Value>, usize)> {
    let actor = Actor::from_input(input);
    let mut q = parse_query(eng, def, input)?;
    q.no_aggregate()?;
    if eng.pushdown.paging() {
        // `list` answers a bare array: nobody asks for the count.
        q.skip_total();
    }
    crate::paging::prepare(eng, def, &mut q, input, &actor, false)?;
    Ok(find(eng, def, &q, &actor)?.values())
}

/// The rows of a call and its total, by the strategy the switch of the pushdown says.
pub(crate) fn find(eng: &Engine, def: &Arc<ModelDef>, q: &Query, actor: &Actor) -> R<Found> {
    match eng.pushdown.mode() {
        Mode::Off => oracle_query(eng, def, q, actor, None),
        Mode::On => match pushdown::pushed_list(eng, def, q, actor)? {
            Some(r) => Ok(r),
            // In memory, but with the database's text rules where the store has them.
            None => oracle_query(eng, def, q, actor, pushdown::oracle_rules(eng).as_ref()),
        },
        Mode::Shadow => {
            let r = oracle_query(eng, def, q, actor, None)?;
            pushdown::shadow(eng, def, &r.values(), || {
                Ok(pushdown::pushed_list(eng, def, q, actor)?.map(|f| f.values()))
            });
            Ok(r)
        }
    }
}

/// The in-memory evaluator (D49), the definition of what `list` and `search` answer: every record
/// of the model is read, the row rule applied by the gate, and `Query::apply` filters, orders and
/// pages. With `db`, text follows the database's text rules (D76 Decision 5).
pub(crate) fn oracle_query(
    eng: &Engine,
    def: &Arc<ModelDef>,
    q: &Query,
    actor: &Actor,
    db: Option<&DbRules<'_>>,
) -> R<Found> {
    let reads = Plain(eng.backend());
    let look = lookup_fn(eng);
    let mut rows = reads.all(def.name)?;
    Gate::new(&reads, &look, actor).retain(def, &mut rows);
    // A path is read into the rows first (D105 Decision 6) and taken out of the page after.
    super::paths::fill(q, &reads, &look, actor, &mut rows)?;
    let has_computed = def.computed_fields().next().is_some();
    let needs_early = has_computed && q.touches(&|n| def.computed_fields().any(|f| f.name == n));
    let (mut page, total) = if needs_early {
        let c = Computer::new(&reads, &look, rows.len() > 16).for_reader(eng, actor);
        c.fill_all(def, &mut rows);
        q.apply_rules(rows, db)?
    } else {
        let (mut page, total) = q.apply_rules(rows, db)?;
        if has_computed {
            Computer::new(&reads, &look, page.len() > 16)
                .for_reader(eng, actor)
                .fill_all(def, &mut page);
        }
        (page, total)
    };
    super::paths::strip(&mut page);
    Ok(Found {
        rows: page,
        total: Some(total as u64),
        estimate: false,
    })
}

/// `search`: a page of visible records and the total, with `next` when the call pages by cursor
/// (D78), or, with `aggregate`, the groups over the records the caller may see.
pub(crate) fn search(eng: &Engine, def: &Arc<ModelDef>, input: &Value) -> R<Value> {
    let mut q = parse_query(eng, def, input)?;
    let actor = Actor::from_input(input);
    if q.aggregate_fields().is_empty() && !q.has_aggregate() {
        let prepared = crate::paging::prepare(eng, def, &mut q, input, &actor, true)?;
        let found = find(eng, def, &q, &actor)?;
        return crate::paging::answer(eng, def, &q, input, &actor, &prepared, found);
    }
    let (groups, total) = match eng.pushdown.mode() {
        Mode::Off => oracle_aggregate(eng, def, &q, &actor, None)?,
        Mode::On => match pushdown::aggregate(eng, def, &q, &actor)? {
            Some(r) => r,
            None => oracle_aggregate(eng, def, &q, &actor, pushdown::oracle_rules(eng).as_ref())?,
        },
        Mode::Shadow => {
            let r = oracle_aggregate(eng, def, &q, &actor, None)?;
            pushdown::shadow(eng, def, &r, || pushdown::aggregate(eng, def, &q, &actor));
            r
        }
    };
    Ok(Value::map([
        ("rows", Value::List(Vec::new())),
        ("total", Value::Int(total as i64)),
        ("groups", Value::List(groups)),
    ]))
}

/// The groups of an aggregate and the number of records counted, in memory. An aggregate over a
/// computed field loads and evaluates the visible records first (memory grows with the model),
/// and so does one over a model whose row rule reads the store (`via`, a computed
/// `public_field`); otherwise it streams. With `db`, text follows the database's text rules
/// (D76 Decision 5).
pub(crate) fn oracle_aggregate(
    eng: &Engine,
    def: &Arc<ModelDef>,
    q: &Query,
    actor: &Actor,
    db: Option<&DbRules<'_>>,
) -> R<(Vec<Value>, usize)> {
    let is_computed = |n: &str| def.computed_fields().any(|f| f.name == n);
    let reads = Plain(eng.backend());
    let look = lookup_fn(eng);
    let gate = Gate::new(&reads, &look, actor);
    let visible = |f: &Fields| gate.visible(def, f);
    let result = if q.aggregate_fields().iter().any(|n| is_computed(n))
        || q.touches(&|n| is_computed(n))
        || q.has_paths()
        || gate.reads_store(def)
    {
        // A computed field exists only once evaluated, a path is read from other records, and a
        // row rule that follows a parent (`via`) or a computed `public_field` reads the store to
        // decide; the streaming scan cannot read the store while it holds it (it would wait for
        // itself). So the records are loaded, the rule is applied to them and they are filled
        // first.
        let mut rows = reads.all(def.name)?;
        gate.retain(def, &mut rows);
        super::paths::fill(q, &reads, &look, actor, &mut rows)?;
        Computer::new(&reads, &look, rows.len() > 16)
            .for_reader(eng, actor)
            .fill_all(def, &mut rows);
        q.run_aggregate_rows(&rows, &|_| true, db)
    } else {
        q.run_aggregate_with(&mut |v| eng.backend().scan(def.name, v), &visible, db)
    };
    match result {
        Some(r) => r,
        None => Err("aggregate input could not be read".into()),
    }
}

pub(crate) fn system_error(def: &ModelDef, name: &str) -> String {
    let f = def.fields.iter().find(|f| f.name == name);
    if f.is_some_and(|f| f.computed.is_some()) {
        format!("{}.{name} is computed and read-only", def.name)
    } else {
        format!(
            "{}.{name} is a number the system assigns and cannot be set",
            def.name
        )
    }
}

pub(crate) fn create(eng: &Engine, def: &Arc<ModelDef>, input: &Value) -> R<Value> {
    let actor = Actor::from_input(input);
    let mut unit = eng.unit();
    let id = unit.new_id(def)?;
    let held = create_in(eng, &mut unit, def, &actor, input, &id, &[])?;
    commit(eng, unit)?;
    crate::blobs::hold_created(&eng.store, def, &id, &held, &actor.caller);
    row_after_commit(eng, def, &id, &held, &actor)
}

/// What the generated `create` checks and writes, inside `unit` under the id given: the declared
/// fields, the fills and defaults (D95), the kinds, the required fields and references with their
/// filters, the limits, the sequences, the guard (D77) and the unique keys. Returns the fields
/// written. The caller commits the unit and has checked the model's write group.
pub(crate) fn create_in(
    eng: &Engine,
    unit: &mut Unit<'_>,
    def: &Arc<ModelDef>,
    actor: &Actor,
    input: &Value,
    id: &str,
    kept: &[(&str, &str)],
) -> R<Fields> {
    let given = declared_fields(def, input)?;
    crate::blobs::check_write_groups(def, &mut given.keys(), actor)?;
    if let Some(k) = given.keys().find(|k| def.is_system_field(k)) {
        return Err(system_error(def, k));
    }
    let mut f = to_fields(&given);
    hints::refuse_readonly(def, &f, None)?;
    let look = lookup_fn(eng);
    let today = hints::today(eng);
    let cx = FillCtx {
        eng,
        reads: &*unit,
        look: &look,
        actor,
        today: &today,
    };
    hints::fill_in(&cx, def, &mut f)?;
    kinds::canonicalise(def, &mut f, Path::Write)?;
    default_governed(def, &mut f);
    own_default(def, &mut f, actor);
    check_fields(&*unit, &look, actor, def, &f, true)?;
    hints::check_ref_filters_but(&cx, def, &f, None, kept)?;
    seq::assign(unit, def, &mut f, None, eng.now())?;
    if let Some(why) = creator_blocked(&Gate::new(&*unit, &look, actor), def, &f) {
        return Err(why);
    }
    let held = f.clone();
    unit.insert(def.name, id, f)?;
    seq::check_unique(&*unit, &look, actor)?;
    Ok(held)
}

/// Create records with the checks of the generated `create` (`create_in`) and add the caller's
/// own steps `extra`, all in one unit committed in one transaction: all of it or none (U6). The
/// records are made in order, so a later one may refer to an earlier one by its given id. The
/// actor must hold the write group of every model it creates.
pub(crate) fn create_all(
    eng: &Engine,
    actor: &Actor,
    records: &[(&str, String, Value)],
    extra: Vec<obop_storage::Op>,
) -> R<()> {
    create_all_checked(eng, actor, records, extra, true, &[])
}

/// As `create_all`; with `write` false every check runs and the unit is dropped uncommitted, so
/// nothing is written (a guard that must refuse what the write after it would refuse).
pub(crate) fn create_all_checked(
    eng: &Engine,
    actor: &Actor,
    records: &[(&str, String, Value)],
    extra: Vec<obop_storage::Op>,
    write: bool,
    kept: &[(&str, &str)],
) -> R<()> {
    let mut unit = eng.unit();
    for (model, id, input) in records {
        let def = eng.def(model).ok_or_else(|| format!("no model {model}"))?;
        if !eng.has_generated_writes(def.name) {
            return Err(format!("{} is changed by its own commands only", def.name));
        }
        if !actor.may_write(&def) {
            return Err(format!(
                "creating a {} needs the {} group",
                def.name, def.write_group
            ));
        }
        create_in(eng, &mut unit, &def, actor, input, id, kept)?;
    }
    if !write {
        return Ok(());
    }
    for op in extra {
        unit.push_op(op);
    }
    commit_holding(eng, unit, actor)
}

/// The record as the caller gets it back after a change that has committed: read again, so that
/// computed fields are filled. If the store refuses that read (a full pool, D74) the change has
/// been made all the same, and failing the call would only tempt a client to repeat it; the answer
/// is then built from what was written (computed fields missing).
fn row_after_commit(
    eng: &Engine,
    def: &ModelDef,
    id: &str,
    written: &Fields,
    actor: &Actor,
) -> R<Value> {
    match row(eng, def, id, actor) {
        Err(e) if obop_storage::fault::Fault::is_transient(&e) => Ok(to_row(id, written)),
        other => other,
    }
}

/// The generated `update`. When the call also moves a governed field, the dispatcher has taken
/// that field out of the input and hands over the action the move implies (D48,
/// `engine::implied`): the fields that are left are edits of the record as it was, so they are
/// checked and written first, and the action then runs in the same unit of work, on the record
/// as edited. All of it is stored together or none of it.
pub(crate) fn update(eng: &Engine, def: &Arc<ModelDef>, input: &Value) -> R<Value> {
    let steps = implied::take_steps();
    let id = id_of(input)?;
    let actor = Actor::from_input(input);
    let given = declared_fields(def, input)?;
    let look = lookup_fn(eng);
    let mut unit = eng.unit();
    let cur = Gate::new(&unit, &look, &actor).load(def, &id)?;
    crate::blobs::check_write_groups(def, &mut given.keys(), &actor)?;
    let mut patch = to_fields(&given);
    if implied::asking() {
        // The dispatcher only asks whether the call is mixed (`implied::ask`): before it stores
        // the plan of an agent, and ahead of the wrapper of this update. The answer goes by
        // what was sent, never by a comparison with what is stored: the agent may be shown a
        // field masked, and a right guess must not be answered differently from a wrong one.
        // So every other field of the call counts here, whatever its value.
        implied::answer(implied::not_mixed(&steps, !patch.is_empty()));
        return Ok(Value::Null);
    }
    // What the server writes and the caller does not read in clear is not compared (D40).
    hints::leave_unread(&actor, def, &mut patch, &[])?;
    // A computed or numbered field may be sent back unchanged (a form saves the whole record);
    // any other value is refused.
    let system: Vec<String> = patch
        .keys()
        .filter(|k| def.is_system_field(k))
        .cloned()
        .collect();
    if !system.is_empty() {
        let mut shown = cur.clone();
        // The value the caller was shown: over the children it may see.
        Computer::new(&unit, &look, false)
            .for_reader(eng, &actor)
            .fill(def, &id, &mut shown);
        for k in system {
            if shown.get(&k) == patch.get(&k)
                || (shown.get(&k).is_none_or(J::is_null) && patch[&k].is_null())
            {
                patch.remove(&k);
            } else {
                return Err(system_error(def, &k));
            }
        }
    }
    kinds::canonicalise(def, &mut patch, Path::Write)?;
    hints::refuse_readonly(def, &patch, Some(&cur))?;
    check_fields_against(&unit, &look, &actor, def, &patch, false, Some(&cur))?;
    // A field the caller sent in clear although it is shown masked counts as changed whatever
    // its value (K63): the answer must not tell whether a guess equals what is stored.
    let clear = |k: &str| super::frozen::sent_clear(def.name, k);
    let mut changed: Fields = patch
        .iter()
        .filter(|(k, v)| cur.get(*k) != Some(*v) || clear(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let edited = !changed.is_empty();
    // An action that a module wraps or binds to a handler of its own is run by itself: it is
    // not mixed with an edit or with another action (`engine::implied`). Nothing is written yet.
    // A null for a field the record never had is no edit here (the rule of the frozen guard,
    // `frozen::changed_keys`): a form that saves the whole record sends one for every empty
    // field, and that is the move by itself. What an update with edits of its own writes is
    // as before.
    let alters = changed
        .iter()
        .any(|(k, v)| cur.contains_key(k) || !v.is_null() || clear(k));
    if let Some(why) = implied::not_mixed(&steps, alters) {
        return Err(why);
    }
    let mut after = cur.clone();
    if edited {
        after.extend(changed.clone());
        let today = hints::today(eng);
        let cx = FillCtx {
            eng,
            reads: &unit,
            look: &look,
            actor: &actor,
            today: &today,
        };
        if let Some((k, v)) = hints::refill_owner(&cx, def, &changed, &after)?
            && cur.get(&k) != Some(&v)
        {
            after.insert(k.clone(), v.clone());
            changed.insert(k, v);
        }
        hints::check_ref_filters(&cx, def, &after, Some(&changed))?;
        // The caller may not move a record out of their own sight.
        if let Some(why) = creator_blocked(&Gate::new(&unit, &look, &actor), def, &after) {
            return Err(why);
        }
        // Records whose owner is filled from this one follow a changed source (R12).
        let models: Vec<Arc<ModelDef>> = eng
            .models
            .read()
            .unwrap()
            .values()
            .map(|m| m.def.clone())
            .collect();
        let follow = hints::follow_owner(&cx, &models, def, &id, &changed)?;
        unit.merge(def.name, &id, changed)?;
        for (model, rid, own, value) in follow {
            let mut f = Fields::new();
            f.insert(own.to_string(), value);
            unit.merge(model, &rid, f)?;
        }
        seq::check_unique(&unit, &look, &actor)?;
    }
    if steps.is_empty() {
        if !edited {
            return row(eng, def, &id, &actor);
        }
        for op in take_also(def.name, &id) {
            unit.push_op(op);
        }
        commit(eng, unit)?;
    } else {
        let answers = if steps.iter().all(|s| s.joins) {
            // The move. Every check of the edits has passed and they are written in the unit,
            // not in the store: each action takes the unit up and runs on the record as edited,
            // and the last one commits the edits with every action's writes. A refusal ends the
            // call here with nothing stored.
            let (left, answers) = implied::run(&steps, def.name, &id, unit.hold())?;
            // What no action committed (none took the unit up; this does not happen).
            if let Some(held) = left {
                commit_holding(eng, eng.unit().resume(held), &actor)?;
            }
            answers
        } else {
            // The one action that is run by itself (`implied::not_mixed`): the update has no
            // edit of its own to store, and the action runs as a call of the action runs it.
            vec![(steps[0].run)()?]
        };
        // What the actions wrote, should the record not be readable for the answer below.
        for answer in answers {
            if let Value::Map(m) = answer {
                after.extend(
                    m.iter()
                        .filter(|(k, _)| k.as_str() != "id")
                        .map(|(k, v)| (k.clone(), v.to_json())),
                );
            }
        }
    }
    if edited {
        crate::blobs::hold_updated(&eng.store, def, &id, &cur, &after, &actor.caller);
    }
    row_after_commit(eng, def, &id, &after, &actor)
}

thread_local! {
    /// Writes that a wrapper of `update` asks to be stored with the update of one record
    /// ([`update_with`]): the model, the id and the operations.
    static ALSO: std::cell::RefCell<Option<(String, String, Vec<obop_storage::Op>)>> =
        const { std::cell::RefCell::new(None) };
}

/// The operations [`update_with`] left for the update of `model` `id`, taken once.
fn take_also(model: &str, id: &str) -> Vec<obop_storage::Op> {
    ALSO.with(|a| {
        let mut a = a.borrow_mut();
        match a.as_ref() {
            Some((m, i, _)) if m == model && i == id => a.take().map(|t| t.2).unwrap_or_default(),
            _ => Vec::new(),
        }
    })
}

/// Run `call` (a call of the generated `update` of `model` record `id`, on this thread) so that
/// `ops` are stored in the same batch as the update's own writes, or not at all: a log line that
/// must exist exactly when the change does (docs/ISSUES.md UB14). An update that changes nothing,
/// or one that runs an implied action, writes none of them.
pub(crate) fn update_with<T>(
    model: &str,
    id: &str,
    ops: Vec<obop_storage::Op>,
    call: impl FnOnce() -> T,
) -> T {
    ALSO.with(|a| *a.borrow_mut() = Some((model.to_string(), id.to_string(), ops)));
    let out = call();
    ALSO.with(|a| *a.borrow_mut() = None);
    out
}

pub(crate) fn gapless_message(def: &ModelDef, id: &str, field: &str) -> String {
    format!(
        "cannot delete {} {id}: it holds the gapless number in {field}; cancel it instead, so the series keeps no hole",
        def.name
    )
}

pub(crate) fn delete(eng: &Engine, def: &Arc<ModelDef>, input: &Value) -> R<Value> {
    let id = id_of(input)?;
    let actor = Actor::from_input(input);
    let look = lookup_fn(eng);
    let mut unit = eng.unit();
    let rec = Gate::new(&unit, &look, &actor).load(def, &id)?;
    // Checked here, not only in the guard, so the rule holds for any caller of the handler.
    if let Some(field) = seq::holds_gapless_number(def, &rec) {
        return Err(gapless_message(def, &id, field));
    }
    if let Some(why) = guards::referrers(eng, &actor, def.name, &id)? {
        return Err(why);
    }
    unit.delete(def.name, &id)?;
    commit(eng, unit)?;
    crate::blobs::release_record(&eng.store, def.name, &id);
    Ok(Value::map([("id", Value::text(&id))]))
}

/// The generic handler of a declared action: assertions, the transition, sequences and effects
/// as one unit of work.
pub(crate) fn transition(
    eng: &Engine,
    def: &Arc<ModelDef>,
    command: &str,
    input: &Value,
) -> R<Value> {
    let id = id_of(input)?;
    let actor = Actor::from_input(input);
    let cmd = def
        .commands
        .iter()
        .find(|c| c.name == command)
        .ok_or_else(|| format!("{}.{command} is not declared", def.name))?;
    // An action that an `update` implies (D48) goes on in the unit of that update, where the
    // other fields of the call are already written: it runs on the record as edited, and the
    // edits and the action are stored together or not at all (`engine::implied`).
    let (mut unit, joined) = match implied::adopt(def.name, &id) {
        // The action may write as many records as when it is called by itself, whatever the
        // update and the actions before it wrote.
        Some(a) => (eng.unit().resume(a.held).own_budget(), Some(a.hand_on)),
        None => (eng.unit(), None),
    };
    let mark = unit.mark();
    let patch = match act(eng, def, cmd, &id, &actor, input, &mut unit) {
        Ok(patch) => patch,
        Err(e) => {
            // The update's unit goes back as it came, and the refusal ends the update.
            if joined.is_some() {
                unit.rewind(mark);
                implied::give_back(def.name, &id, unit.hold());
            }
            return Err(e);
        }
    };
    match joined {
        // Another action of the same update follows: it, or the update, commits for all.
        Some(true) => implied::give_back(def.name, &id, unit.hold()),
        _ => commit_holding(eng, unit, &actor)?,
    }
    let mut out: BTreeMap<String, Value> = patch
        .iter()
        .map(|(k, v)| (k.clone(), Value::from_json(v)))
        .collect();
    out.insert("id".into(), Value::text(&id));
    Ok(Value::Map(out))
}

/// The input key under which a server-side wrapper of an action hands it fields to write with
/// the move (U20: the drawer a POS refund is paid out of). It starts with the actor prefix, which
/// the dispatcher strips from what a client sends.
pub const STAMP: &str = "_actor_stamp";

fn stamp_of(input: &Value) -> Fields {
    match input {
        Value::Map(m) => match m.get(STAMP) {
            Some(Value::Map(f)) => f.iter().map(|(k, v)| (k.clone(), v.to_json())).collect(),
            _ => Fields::new(),
        },
        _ => Fields::new(),
    }
}

/// What an action does in its unit: the fields it needs, its assertions, the new state, the
/// numbers and the effects, and the uniqueness of everything the unit has written. Returns what
/// the action changed on its record.
fn act(
    eng: &Engine,
    def: &Arc<ModelDef>,
    cmd: &CommandDef,
    id: &str,
    actor: &Actor,
    input: &Value,
    unit: &mut Unit<'_>,
) -> R<Fields> {
    let look = lookup_fn(eng);
    // The action's ticket on this record comes first, so the fields it needs may be written on a
    // frozen record that it takes out along an `exit_to` edge with them in `may_change` (D77).
    unit.ticket(def.name, id, cmd.name);
    // The fields the action needs (D95 `needs`), from its input, are written first in the same
    // unit, so the assertions and the transition see them and an agent needs one call.
    let mut needs = hints::needs_of(cmd, input);
    if !needs.is_empty() {
        let cur = Gate::new(&*unit, &look, actor).load(def, id)?;
        kinds::canonicalise(def, &mut needs, Path::Write)?;
        check_fields_against(&*unit, &look, actor, def, &needs, false, Some(&cur))?;
        let changed: Fields = needs
            .into_iter()
            .filter(|(k, v)| cur.get(k) != Some(v))
            .collect();
        if !changed.is_empty() {
            let mut after = cur.clone();
            after.extend(changed.clone());
            let today = hints::today(eng);
            let cx = FillCtx {
                eng,
                reads: &*unit,
                look: &look,
                actor,
                today: &today,
            };
            hints::check_ref_filters(&cx, def, &after, Some(&changed))?;
            unit.merge(def.name, id, changed)?;
        }
    }
    // Fields a wrapper on the server sets with the action (`STAMP`, U20): written in the same
    // unit, so they are stored together with the move or not at all. A client cannot send them
    // (the dispatcher drops every `_actor` key of a call); the immutability guard still holds, so
    // a frozen record takes them only as `may_change` of the action's `exit_to` edge.
    let mut stamp = stamp_of(input);
    let mut stamped = Fields::new();
    if !stamp.is_empty() {
        let cur = Gate::new(&*unit, &look, actor).load(def, id)?;
        kinds::canonicalise(def, &mut stamp, Path::Write)?;
        stamped = stamp
            .into_iter()
            .filter(|(k, v)| cur.get(k) != Some(v))
            .collect();
        if !stamped.is_empty() {
            unit.merge(def.name, id, stamped.clone())?;
        }
    }
    {
        let rec = Gate::new(&*unit, &look, actor).load(def, id)?;
        if let Some(n) = hints::need_missing(cmd, &rec) {
            return Err(hints::need_message(def, cmd, n));
        }
        // What the action needs must still be pickable, also when the call leaves it as it is:
        // a repaired item is not given back to an employee who has left.
        let needed: Fields = (cmd.ui.iter().flat_map(|u| &u.needs))
            .map(|n| (n.clone(), serde_json::Value::Null))
            .collect();
        if !needed.is_empty() {
            let today = hints::today(eng);
            let cx = FillCtx {
                eng,
                reads: &*unit,
                look: &look,
                actor,
                today: &today,
            };
            hints::check_ref_filters(&cx, def, &rec, Some(&needed))?;
        }
    }
    let call_now = obop_command_api::input::now_of(input);
    let mut patch = run_action(eng, actor, unit, def, cmd, id, 0, call_now)?;
    seq::check_unique(unit, &look, actor)?;
    // The answer names what the move changed, the stamped fields included.
    for (k, v) in stamped {
        patch.entry(k).or_insert(v);
    }
    Ok(patch)
}
