//! `bulk_upsert` and `bulk_delete` (D103): many records of one model written or deleted in one
//! call, each row checked as the single command checks it, committed in one transaction.
//!
//! - *Rows* come as a list of objects or, for `bulk_upsert`, as `csv` text, as for `bulk_create`
//!   (D70). At most `MAX_BULK_ROWS` rows.
//! - *Key.* `key` is `id` (the default) or the list of fields of one unique rule of the model
//!   (D57). By id a row names a record that exists; an id that is unknown, or a record the caller
//!   may not see, is refused in the same words, and nothing is created: the caller cannot choose
//!   the id of a record. By key a row whose key is stored is updated and any other row is
//!   created. Two rows with the same key are refused (`duplicate_key`), so the result does not
//!   depend on their order.
//! - *Checks per row.* An update gets the checks of `update` (kinds, limits, references and their
//!   filters, read-only fields, governed fields that move only through their actions, the row
//!   rule that a caller may not move a record out of their own sight, unique keys), a create
//!   those of `create` (`bulk::create_row`), a delete those of `delete` (the record is visible,
//!   not frozen, not numbered without gaps, and nothing refers to it). On top of that the
//!   guards of `create`, `update` and `delete` of the model run on each row (`engine::replay`),
//!   so no rule a module put on the single command is skipped.
//! - *Unchanged rows.* An upsert row whose fields all equal the stored ones writes nothing: no
//!   operation, no history entry, no audit entry. It is counted as `unchanged`. For an agent a
//!   field it is shown masked makes the row count as `updated` whatever its value, so the counts
//!   cannot be used to guess a masked value (K63).
//! - *History and audit.* The commit runs under a write context that names the caller, the
//!   command and the batch (`path` is `batch`), so a model whose history is on gets one entry per
//!   changed record with that context. Every created, updated and deleted record also gets one
//!   entry in `security_event` (kinds `record_bulk_created`, `record_bulk_updated`,
//!   `record_bulk_deleted`), written in the same transaction, naming the model, the id, the batch
//!   and, for an update, the names of the fields that changed and never their values.
//! - *Modes, dry run, idempotency, rate limit* are those of `bulk_create`. The stored answer of a
//!   batch key is the answer of this command only: a key used for another request is refused.

use super::access::{Gate, creator_blocked};
use super::bulk::{
    self, Coded, Incoming, ListedError, Lookup, MAX_KEY_CHARS, MAX_LISTED_ERRORS, Mode, blob_error,
    hex, idempotency_id, now_secs, per_minute, purge_expired, text,
};
use super::computed::Computer;
use super::crud::{check_fields_against, system_error, to_fields};
use super::effects::lookup_fn;
use super::hints::{self, FillCtx, masked_for_agent};
use super::replay::{self, Replay};
use super::seq;
use super::unit::{Mark, R, Reads, Unit};
use super::{Actor, Engine};
use crate::kinds::{self, Path};
use crate::store::declared_fields;
use crate::{Value, Verdict};
use obop_registry::{FieldKind, MAX_BULK_ROWS, ModelDef};
use obop_storage::{Fields, Op};
use serde_json::Value as J;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// The row code of a row whose key another row of the call carries.
pub const DUPLICATE_KEY: &str = "duplicate_key";

/// How the rows of a call name their records.
#[derive(Clone, PartialEq, Eq)]
enum By {
    Id,
    /// The fields of one unique rule: the rule's own field first, then its scope fields.
    Key(Vec<&'static str>),
}

impl By {
    fn show(&self) -> Value {
        match self {
            By::Id => Value::text("id"),
            By::Key(f) => Value::List(f.iter().map(|n| Value::text(n)).collect()),
        }
    }
}

/// What one row of an upsert did.
enum Done {
    Created(String),
    /// The record and the names of the fields that changed (empty: only for an agent whose row
    /// held a masked field, which is reported as an update and writes nothing).
    Updated(String, Vec<String>),
    Unchanged(String),
}

/// What one row of a bulk delete did.
enum Gone {
    Deleted(String),
    /// There is no such record, or the caller may not see it: the two are not told apart.
    Missing,
}

/// What a row needs from the call.
struct Cx<'a> {
    eng: &'a Engine,
    def: &'a Arc<ModelDef>,
    look: Lookup<'a>,
    actor: &'a Actor,
    replay: &'a Replay,
}

/// The unique rules of `def` that a caller can name as a key: the field with its scope fields,
/// without the numbered fields (a number is assigned by the system and cannot be written).
fn key_rules(def: &ModelDef) -> Vec<Vec<&'static str>> {
    seq::unique_specs(def)
        .into_iter()
        .filter(|(field, _)| {
            def.fields
                .iter()
                .any(|f| f.name == *field && f.unique.is_some())
        })
        .map(|(field, with)| {
            let mut v = vec![field];
            v.extend(with);
            v
        })
        .collect()
}

fn show_rules(def: &ModelDef) -> String {
    let rules = key_rules(def);
    if rules.is_empty() {
        return format!(
            "{} declares no unique rule, so only key id can be used",
            def.name
        );
    }
    rules
        .iter()
        .map(|r| r.join(" + "))
        .collect::<Vec<_>>()
        .join("; ")
}

fn parse_by(def: &ModelDef, actor: &Actor, m: &BTreeMap<String, Value>) -> R<By> {
    let names: Vec<String> = match m.get("key") {
        None | Some(Value::Null) => return Ok(By::Id),
        Some(Value::Text(t)) if t == "id" => return Ok(By::Id),
        Some(Value::Text(t)) => vec![t.clone()],
        Some(Value::List(l)) => {
            let mut v = Vec::new();
            for x in l {
                match x {
                    Value::Text(t) => v.push(t.clone()),
                    _ => return Err("key must be id or a list of field names".into()),
                }
            }
            v
        }
        Some(_) => return Err("key must be id or a list of field names".into()),
    };
    if names.len() == 1 && names[0] == "id" {
        return Ok(By::Id);
    }
    let found = key_rules(def).into_iter().find(|rule| {
        rule.len() == names.len() && rule.iter().all(|r| names.iter().any(|n| n == r))
    });
    let Some(rule) = found else {
        return Err(format!(
            "key must be id or the fields of one unique rule of {} ({})",
            def.name,
            show_rules(def)
        ));
    };
    // An agent that may not read a field in clear could learn whether a value exists by naming it
    // as a key (K63): it names records by a key it is shown.
    if actor.agent
        && let Some(f) = rule
            .iter()
            .filter_map(|n| def.fields.iter().find(|f| f.name == *n))
            .find(|f| !hints::reads_clear(actor, f))
    {
        let shown = match masked_for_agent(f) {
            true => "is shown to agents masked",
            false => "is not shown to this agent",
        };
        return Err(format!(
            "{}.{} {shown}, so it cannot be used as a key by an agent",
            def.name, f.name
        ));
    }
    Ok(By::Key(rule))
}

/// The mode, the dry run and the batch key of a call; the same words as `bulk_create`.
fn parse_common(m: &BTreeMap<String, Value>, cmd: &str) -> R<(Mode, bool, Option<String>)> {
    let mode = match text(m, "mode") {
        None | Some("all_or_nothing") => Mode::AllOrNothing,
        Some("partial") => Mode::Partial,
        Some(other) => {
            return Err(format!(
                "mode must be all_or_nothing or partial, not {other:?}"
            ));
        }
    };
    let dry_run = match m.get("dry_run") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("dry_run must be true or false".into()),
    };
    let key = match m.get("idempotency_key") {
        None | Some(Value::Null) => None,
        Some(Value::Text(k))
            if !k.is_empty()
                && k.chars().count() <= MAX_KEY_CHARS
                && k.chars().all(|c| c.is_ascii_graphic()) =>
        {
            Some(k.clone())
        }
        Some(_) => {
            return Err(format!(
                "idempotency_key must be 1 to {MAX_KEY_CHARS} visible ASCII characters ({cmd})"
            ));
        }
    };
    Ok((mode, dry_run, key))
}

fn check_inputs(m: &BTreeMap<String, Value>, cmd: &str, known: &[&str]) -> R<()> {
    for k in m.keys() {
        if !known.contains(&k.as_str()) && !k.starts_with('_') {
            return Err(format!(
                "unknown input {k:?}: {cmd} takes {}",
                known.join(", ")
            ));
        }
    }
    Ok(())
}

fn fingerprint(cmd: &str, model: &str, mode: Mode, m: &BTreeMap<String, Value>) -> String {
    let m = crate::remask::sent(m);
    let payload = match (m.get("rows"), m.get("csv"), m.get("ids")) {
        (Some(rows), ..) if !matches!(rows, Value::Null) => format!("rows\n{}", rows.to_json()),
        (_, Some(Value::Text(t)), _) => format!("csv\n{t}"),
        (.., Some(ids)) if !matches!(ids, Value::Null) => format!("ids\n{}", ids.to_json()),
        _ => String::new(),
    };
    let key = m
        .get("key")
        .map(|k| k.to_json().to_string())
        .unwrap_or_default();
    let mut h = Sha256::new();
    h.update(format!("{cmd}\n{model}\n{}\nkey {key}\n{payload}", mode.name()).as_bytes());
    hex(&h.finalize())
}

/// The refusal of a call that is not run by the dispatcher or whose model cannot be written in
/// bulk, as the replay says.
fn replay_of(
    def: &ModelDef,
    cmd: &'static str,
    through: &[&'static str],
) -> R<std::rc::Rc<Replay>> {
    let r = replay::current().ok_or_else(|| {
        format!(
            "{}.{cmd} is run by the dispatcher only, which supplies the guards of the single commands",
            def.name
        )
    })?;
    if let Some(why) = r.refusal(def.name, cmd, through) {
        return Err(why);
    }
    Ok(r)
}

/// What a guard said about a row of a bulk write: the input to run instead, or the refusal.
pub(super) fn verdict(v: Verdict, actor: &Actor, command: &str) -> R<Option<Value>> {
    if !v.pre.is_empty() {
        return Err(format!(
            "this row moves a governed field, which only the model's actions do; use {command} and the action for that record"
        ));
    }
    // An agent proposes and a person decides; nobody can decide for a service account (D102
    // Decision 9), the only principal with a bulk limit of its own. Neither writes it in bulk.
    if v.approval && (actor.agent || actor.bulk_limit.is_some()) {
        return Err(format!(
            "this row needs a person's approval, which a bulk call cannot ask for; use {command} for this record"
        ));
    }
    Ok(v.input)
}

fn show_value(v: &J) -> String {
    match v {
        J::String(s) => format!("{s:?}"),
        other => other.to_string(),
    }
}

/// The values of the key fields of a row, as the unique rule's index holds them: the rule's own
/// field must be given and not empty, the scope fields may be left out (the empty text).
fn key_values(def: &ModelDef, fields: &[&'static str], row: &Fields) -> R<Vec<J>> {
    let mut out = Vec::with_capacity(fields.len());
    for (i, name) in fields.iter().enumerate() {
        match row.get(*name) {
            None | Some(J::Null) if i > 0 => out.push(J::from("")),
            None | Some(J::Null) => {
                return Err(format!("{}.{name} is the key and must be given", def.name));
            }
            Some(J::String(s)) if i == 0 && s.is_empty() => {
                return Err(format!(
                    "{}.{name} is the key and must not be empty",
                    def.name
                ));
            }
            Some(v) => out.push(v.clone()),
        }
    }
    Ok(out)
}

fn dup_key(values: &[J]) -> String {
    values
        .iter()
        .map(J::to_string)
        .collect::<Vec<_>>()
        .join("\u{1f}")
}

// ---- an upsert row ------------------------------------------------------------------------

/// One row of `bulk_upsert`: find its record, then update it or create it.
fn upsert_row(
    cx: &Cx<'_>,
    unit: &mut Unit<'_>,
    row: &BTreeMap<String, Value>,
    by: &By,
    seen: &mut HashMap<String, usize>,
    n: usize,
) -> Result<Done, Coded> {
    let refuse = |e: String| -> Coded { (None, e) };
    let def = cx.def;
    match by {
        By::Id => {
            let id = match row.get("id") {
                Some(Value::Text(t)) if !t.is_empty() => t.clone(),
                _ => return Err(refuse("a row needs its id when key is id".into())),
            };
            if let Some(first) = seen.insert(format!("id\u{1f}{id}"), n) {
                return Err((
                    Some(DUPLICATE_KEY),
                    format!("id {id:?} is also on row {first}; a record may appear once in a call"),
                ));
            }
            // An id that does not exist and one the caller may not see are answered alike.
            let cur = Gate::new(&*unit, cx.look, cx.actor)
                .load(def, &id)
                .map_err(refuse)?;
            update_row(cx, unit, &id, &cur, row, &[]).map_err(refuse)
        }
        By::Key(fields) => {
            if row.contains_key("id") {
                return Err(refuse(
                    "a row found by its key does not carry an id: ids are assigned by the system"
                        .into(),
                ));
            }
            // The key as stored: canonical (a decimal or an instant has one spelling).
            let mut keyed: Fields = row
                .iter()
                .filter(|(k, _)| fields.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.to_json()))
                .collect();
            kinds::canonicalise(def, &mut keyed, Path::Import).map_err(refuse)?;
            let values = key_values(def, fields, &keyed).map_err(refuse)?;
            if let Some(first) = seen.insert(dup_key(&values), n) {
                return Err((
                    Some(DUPLICATE_KEY),
                    format!(
                        "the key ({}) is also on row {first}; a key may appear once in a call",
                        fields.join(", ")
                    ),
                ));
            }
            let found = Reads::find_unique(&*unit, def.name, fields, &values).map_err(refuse)?;
            match found.len() {
                0 => {
                    let mut input = Value::Map(row.clone());
                    let v = cx.replay.guard("create", &input).map_err(refuse)?;
                    if let Some(i) =
                        verdict(v, cx.actor, &format!("{}.create", def.name)).map_err(refuse)?
                    {
                        input = i;
                    }
                    let Value::Map(m) = input else {
                        return Err(refuse("a row must be an object".into()));
                    };
                    bulk::create_row(cx.eng, def, cx.look, cx.actor, unit, &m)
                        .map(Done::Created)
                        .map_err(refuse)
                }
                1 => {
                    let (id, cur) = &found[0];
                    // A record the caller may not see holds the key. It cannot be written, and the
                    // answer is the one a create gives for a key that is taken (D57), so the
                    // refusal tells nothing a create would not.
                    if !Gate::new(&*unit, cx.look, cx.actor).visible(def, cur) {
                        return Err(refuse(format!(
                            "{}.{} must be unique: {} is already used by another record",
                            def.name,
                            fields[0],
                            show_value(&values[0])
                        )));
                    }
                    update_row(cx, unit, id, cur, row, fields).map_err(refuse)
                }
                _ => Err(refuse(format!(
                    "more than one {} has the key ({}); the rule is broken in the stored records",
                    def.name,
                    fields.join(", ")
                ))),
            }
        }
    }
}

/// The update of one record by one row, with the checks of the generated `update` that apply to
/// plain edits, in `unit`. `keys` are the fields the record was found by.
fn update_row(
    cx: &Cx<'_>,
    unit: &mut Unit<'_>,
    id: &str,
    cur: &Fields,
    row: &BTreeMap<String, Value>,
    keys: &[&str],
) -> R<Done> {
    let (eng, def, look, actor) = (cx.eng, cx.def, cx.look, cx.actor);
    let mut input = {
        let mut m = row.clone();
        // A record found by a governed field holds what the row sends for it: no move.
        for g in def.governed_fields() {
            if keys.contains(&g) {
                m.remove(g);
            }
        }
        m.insert("id".into(), Value::text(id));
        Value::Map(m)
    };
    let v = cx.replay.guard("update", &input)?;
    if let Some(i) = verdict(v, actor, &format!("{}.update", def.name))? {
        input = i;
    }
    for f in &def.fields {
        if matches!(f.kind, FieldKind::Image(_) | FieldKind::File(_)) {
            let given = match &input {
                Value::Map(m) => m.get(f.name),
                _ => None,
            };
            if !matches!(given, None | Some(Value::Null)) {
                return Err(blob_error(def, f.name));
            }
        }
    }
    let given = declared_fields(def, &input)?;
    crate::blobs::check_write_groups(def, &mut given.keys(), actor)?;
    let mut patch = to_fields(&given);
    hints::leave_unread(actor, def, &mut patch, keys)?;
    // A computed or numbered field may be sent back unchanged (a sheet that holds the whole
    // record); any other value is refused, as for `update`.
    let system: Vec<String> = patch
        .keys()
        .filter(|k| def.is_system_field(k))
        .cloned()
        .collect();
    if !system.is_empty() {
        let mut shown = cur.clone();
        Computer::new(&*unit, look, false)
            .for_reader(eng, actor)
            .fill(def, id, &mut shown);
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
    kinds::canonicalise(def, &mut patch, Path::Import)?;
    hints::refuse_readonly(def, &patch, Some(cur))?;
    // A governed field moves only through the model's actions: a row may repeat the state the
    // record is in, and nothing else. One the caller is not shown in clear is not compared.
    for g in def.governed_fields() {
        let Some(v) = patch.get(g) else { continue };
        let fd = def.fields.iter().find(|f| f.name == g);
        let fd = fd.expect("governed fields are declared");
        if !hints::compare_governed(actor, def, fd)?
            || cur.get(g) == Some(v)
            || (v.is_null() && cur.get(g).is_none_or(J::is_null))
        {
            patch.remove(g);
        } else {
            return Err(format!(
                "{}.{g} moves through the model's actions; a row cannot change it",
                def.name
            ));
        }
    }
    check_fields_against(&*unit, look, actor, def, &patch, false, Some(cur))?;
    let changed: Fields = patch
        .iter()
        .filter(|(k, v)| cur.get(*k) != Some(*v) || super::frozen::sent_clear(def.name, k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    // A caller that does not read a field in clear must not learn from the counts whether the
    // value it sent is the stored one (K63): such a row counts as updated whatever it holds.
    // Asked of the row as sent: a value that was not compared has left the patch by now.
    let hide = row.keys().any(|k| {
        def.fields
            .iter()
            .any(|f| f.name == k.as_str() && !hints::reads_clear(actor, f))
    });
    if changed.is_empty() {
        return Ok(if hide {
            Done::Updated(id.to_string(), Vec::new())
        } else {
            Done::Unchanged(id.to_string())
        });
    }
    let mut changed = changed;
    let mut after = cur.clone();
    after.extend(changed.clone());
    let today = hints::today(eng);
    let follow = {
        let fx = FillCtx {
            eng,
            reads: &*unit,
            look,
            actor,
            today: &today,
        };
        if let Some((k, v)) = hints::refill_owner(&fx, def, &changed, &after)?
            && cur.get(&k) != Some(&v)
        {
            after.insert(k.clone(), v.clone());
            changed.insert(k, v);
        }
        hints::check_ref_filters(&fx, def, &after, Some(&changed))?;
        // The caller may not move a record out of their own sight.
        if let Some(why) = creator_blocked(&Gate::new(&*unit, look, actor), def, &after) {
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
        hints::follow_owner(&fx, &models, def, id, &changed)?
    };
    let names: Vec<String> = changed.keys().cloned().collect();
    unit.merge(def.name, id, changed)?;
    for (model, rid, own, value) in follow {
        let mut f = Fields::new();
        f.insert(own.to_string(), value);
        unit.merge(model, &rid, f)?;
    }
    let this = [(def.name.to_string(), id.to_string())];
    seq::check_unique_keys(&*unit, look, actor, &this)?;
    Ok(Done::Updated(id.to_string(), names))
}

// ---- a delete row -------------------------------------------------------------------------

/// One row of `bulk_delete`.
fn delete_row(
    cx: &Cx<'_>,
    unit: &mut Unit<'_>,
    row: &BTreeMap<String, Value>,
    by: &By,
) -> Result<Gone, Coded> {
    let refuse = |e: String| -> Coded { (None, e) };
    let def = cx.def;
    let (id, rec) = match by {
        By::Id => {
            let id = match row.get("id") {
                Some(Value::Text(t)) if !t.is_empty() => t.clone(),
                _ => return Err(refuse("a row needs its id when key is id".into())),
            };
            match Reads::get(&*unit, def.name, &id).map_err(refuse)? {
                Some(rec) => (id, rec),
                None => return Ok(Gone::Missing),
            }
        }
        By::Key(fields) => {
            let mut keyed: Fields = row
                .iter()
                .filter(|(k, _)| fields.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.to_json()))
                .collect();
            if let Some(k) = row.keys().find(|k| !fields.contains(&k.as_str())) {
                return Err(refuse(format!(
                    "a row of bulk_delete holds the key ({}) only, not {k:?}",
                    fields.join(", ")
                )));
            }
            kinds::canonicalise(def, &mut keyed, Path::Import).map_err(refuse)?;
            let values = key_values(def, fields, &keyed).map_err(refuse)?;
            let found = Reads::find_unique(&*unit, def.name, fields, &values).map_err(refuse)?;
            match found.len() {
                0 => return Ok(Gone::Missing),
                1 => found.into_iter().next().unwrap(),
                _ => {
                    return Err(refuse(format!(
                        "more than one {} has the key ({}); the rule is broken in the stored records",
                        def.name,
                        fields.join(", ")
                    )));
                }
            }
        }
    };
    // A record the caller may not see is treated as one that does not exist.
    if !Gate::new(&*unit, cx.look, cx.actor).visible(def, &rec) {
        return Ok(Gone::Missing);
    }
    let input = Value::map([("id", Value::text(&id))]);
    let v = cx.replay.guard("delete", &input).map_err(refuse)?;
    verdict(v, cx.actor, &format!("{}.delete", def.name)).map_err(refuse)?;
    if let Some(field) = seq::holds_gapless_number(def, &rec) {
        return Err(refuse(super::crud::gapless_message(def, &id, field)));
    }
    if let Some(why) = crate::guards::referrers(cx.eng, cx.actor, def.name, &id).map_err(refuse)? {
        return Err(refuse(why));
    }
    unit.delete(def.name, &id).map_err(refuse)?;
    Ok(Gone::Deleted(id))
}

// ---- the commands -------------------------------------------------------------------------

/// The part of the call that both commands share, up to the unit: the replay of the single
/// commands' guards, a stored answer for a repeated batch key, and the rate limit.
enum Start {
    Replayed(Value),
    Go(Option<String>),
}

fn start(
    eng: &Engine,
    actor: &Actor,
    model: &str,
    fp: &str,
    put_back: Option<&str>,
    key: Option<&String>,
    dry_run: bool,
) -> R<Start> {
    let idem = key
        .filter(|_| !dry_run)
        .map(|k| idempotency_id(model, actor, k));
    if let Some(id) = &idem
        && let Some(stored) = eng.backend().get(bulk::IDEMPOTENCY_TABLE, id)?
        && stored.get("expires_at").and_then(J::as_u64).unwrap_or(0) > now_secs(eng)
    {
        if !bulk::answers(&stored, fp, put_back) {
            return Err(crate::remask::KEY_USED.into());
        }
        let mut first: J = stored
            .get("result")
            .and_then(J::as_str)
            .and_then(|s| serde_json::from_str(s).ok())
            .ok_or("the stored answer for this idempotency_key cannot be read")?;
        first["replayed"] = J::Bool(true);
        return Ok(Start::Replayed(Value::from_json(&first)));
    }
    // The limit is the one of `bulk_create`: a person may start so many bulk calls a minute, and
    // a service account has its own number (D102), `Some(0)` allowing no bulk call at all.
    if actor.bulk_limit == Some(0) {
        return Err(crate::errors::coded(
            crate::errors::code::RATE_LIMITED,
            "this service account may not make bulk calls (its limit is 0)",
        ));
    }
    let limit = actor.bulk_limit.unwrap_or_else(per_minute);
    if limit > 0 {
        let n = eng
            .backend()
            .counter_add(&format!("bulk:{}", actor.id), 60_000, false)?;
        if n > limit {
            return Err(crate::errors::coded(
                crate::errors::code::RATE_LIMITED,
                &format!("too many bulk calls: at most {limit} a minute; wait a minute and retry"),
            ));
        }
    }
    Ok(Start::Go(idem))
}

fn errors_value(errors: &[ListedError]) -> Value {
    Value::List(
        errors
            .iter()
            .map(|(row, line, e, code)| {
                let mut o = BTreeMap::new();
                o.insert("row".to_string(), Value::Int(*row as i64));
                if let Some(l) = line {
                    o.insert("line".to_string(), Value::Int(*l as i64));
                }
                o.insert("error".to_string(), Value::text(e));
                if let Some(c) = code {
                    o.insert("code".to_string(), Value::text(c));
                }
                Value::Map(o)
            })
            .collect(),
    )
}

fn refusal_text(errors: &[ListedError], failed: usize, total: usize, what: &str) -> String {
    let first: Vec<String> = errors
        .iter()
        .take(5)
        .map(|(row, line, e, code)| {
            let e = code.map_or(e.clone(), |c| format!("{c}: {e}"));
            match line {
                Some(l) => format!("row {row} (line {l}): {e}"),
                None => format!("row {row}: {e}"),
            }
        })
        .collect();
    format!(
        "{failed} of {total} row(s) are invalid, so nothing was {what}. {}{}",
        first.join("; "),
        if failed > first.len() {
            format!(
                "; and {} more (use dry_run for the full list)",
                failed - first.len()
            )
        } else {
            String::new()
        }
    )
}

/// The write context of the commit: who, by which command, as one batch.
fn write_scope(actor: &Actor, command: &str, batch: &str) -> obop_storage::ctx::Scope {
    let mut ctx = obop_storage::WriteCtx::new(&actor.id, "", command)
        .path("batch")
        .batch(batch);
    ctx.via.agent = actor.agent;
    // What the caller's own context already says stays: the surface, the request, the token and
    // the person who approved the plan this call executes (N15), as for the single commands.
    if let Some(ambient) = obop_storage::ctx::current() {
        ctx.via.surface = ambient.via.surface;
        ctx.via.request_id = ambient.via.request_id;
        ctx.via.token_ref = ambient.via.token_ref;
        ctx.via.approver = ambient.via.approver;
    }
    obop_storage::ctx::scope(ctx)
}

pub(crate) fn bulk_upsert(eng: &Engine, def: &Arc<ModelDef>, input: &Value) -> R<Value> {
    let actor = Actor::from_input(input);
    let Value::Map(m) = input else {
        return Err("expected an object".into());
    };
    let cmd = "bulk_upsert";
    check_inputs(
        m,
        cmd,
        &["rows", "csv", "key", "mode", "dry_run", "idempotency_key"],
    )?;
    let (mode, dry_run, key) = parse_common(m, cmd)?;
    let by = parse_by(def, &actor, m)?;
    let (rows, from_csv) = bulk::incoming_with(def, m, by == By::Id)?;
    let replay = replay_of(def, cmd, &["create", "update"])?;

    let fp = fingerprint(cmd, def.name, mode, m);
    let put_back = crate::remask::put_back(m);
    let idem = match start(eng, &actor, def.name, &fp, put_back, key.as_ref(), dry_run)? {
        Start::Replayed(v) => return Ok(v),
        Start::Go(idem) => idem,
    };

    let look = lookup_fn(eng);
    let cx = Cx {
        eng,
        def,
        look: &look,
        actor: &actor,
        replay: &replay,
    };
    let mut unit = eng.unit_with_cap(MAX_BULK_ROWS * 4);
    let given: Vec<Fields> = rows
        .iter()
        .filter_map(|r| r.fields.as_ref().ok())
        .map(|f| f.iter().map(|(k, v)| (k.clone(), v.to_json())).collect())
        .collect();
    seq::prefetch_unique_keys(&unit, def, given.iter())?;
    let mut done: Vec<Option<Done>> = Vec::with_capacity(rows.len());
    let mut errors: Vec<ListedError> = Vec::new();
    let mut failed = 0usize;
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (i, r) in rows.iter().enumerate() {
        // What this row sent in clear is judged by itself (K63).
        let _sent = super::frozen::RowScope::enter(i);
        let mark: Mark = unit.mark();
        let one: Result<Done, Coded> = match &r.fields {
            Err(e) => Err((None, e.clone())),
            Ok(f) => upsert_row(&cx, &mut unit, f, &by, &mut seen, r.row),
        };
        match one {
            Ok(d) => done.push(Some(d)),
            Err((code, e)) => {
                unit.rewind(mark);
                done.push(None);
                failed += 1;
                if errors.len() < MAX_LISTED_ERRORS {
                    errors.push((r.row, r.line, crate::errors::plain(&e).to_string(), code));
                }
            }
        }
    }
    let total = rows.len();
    let ok = failed == 0;
    if !ok && mode == Mode::AllOrNothing && !dry_run {
        return Err(refusal_text(&errors, failed, total, "written"));
    }
    let count = |f: fn(&Done) -> bool| done.iter().flatten().filter(|d| f(d)).count();
    let created = count(|d| matches!(d, Done::Created(_)));
    let updated = count(|d| matches!(d, Done::Updated(..)));
    let unchanged = count(|d| matches!(d, Done::Unchanged(_)));
    let write = !dry_run && !(mode == Mode::AllOrNothing && !ok);
    let batch = uuid::Uuid::now_v7().to_string();
    let answer = {
        let mut o = BTreeMap::new();
        o.insert("ok".to_string(), Value::Bool(ok));
        o.insert("dry_run".to_string(), Value::Bool(dry_run));
        o.insert("mode".to_string(), Value::text(mode.name()));
        o.insert(
            "source".to_string(),
            Value::text(if from_csv { "csv" } else { "rows" }),
        );
        o.insert("key".to_string(), by.show());
        o.insert("total".to_string(), Value::Int(total as i64));
        o.insert("created".to_string(), Value::Int(created as i64));
        o.insert("updated".to_string(), Value::Int(updated as i64));
        o.insert("unchanged".to_string(), Value::Int(unchanged as i64));
        o.insert("failed".to_string(), Value::Int(failed as i64));
        o.insert("errors".to_string(), errors_value(&errors));
        o.insert(
            "errors_truncated".to_string(),
            Value::Bool(failed > errors.len()),
        );
        o.insert(
            "outcomes".to_string(),
            Value::List(
                done.iter()
                    .map(|d| {
                        Value::text(match d {
                            Some(Done::Created(_)) => "created",
                            Some(Done::Updated(..)) => "updated",
                            Some(Done::Unchanged(_)) => "unchanged",
                            None => "failed",
                        })
                    })
                    .collect(),
            ),
        );
        if !dry_run {
            o.insert(
                "ids".to_string(),
                Value::List(
                    done.iter()
                        .map(|d| match d {
                            Some(Done::Created(i) | Done::Updated(i, _) | Done::Unchanged(i)) => {
                                Value::text(i)
                            }
                            None => Value::Null,
                        })
                        .collect(),
                ),
            );
        }
        o.insert("batch_id".to_string(), Value::text(&batch));
        o.insert("replayed".to_string(), Value::Bool(false));
        Value::Map(o)
    };
    if write {
        let at = now_secs(eng);
        let model = def.name;
        for d in done.iter().flatten() {
            let op = match d {
                Done::Created(id) => crate::audit::event_op(
                    at,
                    &actor.id,
                    "record_bulk_created",
                    &actor.caller,
                    &format!("{model} {id} batch {batch}"),
                ),
                Done::Updated(id, fields) if !fields.is_empty() => crate::audit::event_op(
                    at,
                    &actor.id,
                    "record_bulk_updated",
                    &actor.caller,
                    &format!("{model} {id} batch {batch} fields {}", fields.join(", ")),
                ),
                _ => continue,
            };
            unit.push_op(op);
        }
        let kept = crate::remask::kept(m, &answer);
        store_answer(&mut unit, eng, idem.as_deref(), &fp, put_back, &kept);
        let touched = unit.touched();
        let filled = crate::blobs::filled_of(&unit, &look);
        let _scope = write_scope(&actor, &format!("{}.{cmd}", def.name), &batch);
        unit.commit_checked()
            .map_err(|e| seq::explain_db_error(e, &touched, &look))?;
        crate::blobs::hold_filled(&eng.store, &look, &filled, &actor.caller);
        purge_expired(eng);
    }
    Ok(answer)
}

fn store_answer(
    unit: &mut Unit<'_>,
    eng: &Engine,
    idem: Option<&str>,
    fp: &str,
    put_back: Option<&str>,
    answer: &Value,
) {
    if let Some(id) = idem {
        let mut rec = Fields::new();
        rec.insert("fingerprint".into(), J::from(fp));
        if let Some(d) = put_back {
            rec.insert("put_back".into(), J::from(d));
        }
        rec.insert("result".into(), J::from(answer.to_json().to_string()));
        rec.insert(
            "expires_at".into(),
            J::from(now_secs(eng) + bulk::IDEMPOTENCY_SECS),
        );
        unit.push_op(Op::Put {
            model: bulk::IDEMPOTENCY_TABLE.into(),
            id: id.to_string(),
            fields: rec,
        });
    }
}

/// The rows of `bulk_delete`: the `ids` of a call by id, or the `rows` of keys.
fn delete_rows(m: &BTreeMap<String, Value>, by: &By) -> R<Vec<Incoming>> {
    let given = |k: &str| m.get(k).filter(|v| !matches!(v, Value::Null));
    let list = match (given("ids"), given("rows")) {
        (None, None) => {
            return Err("give ids (a list of record ids) or rows (a list of keys)".into());
        }
        (Some(_), Some(_)) => return Err("give ids or rows, not both".into()),
        (Some(Value::List(ids)), None) => {
            if *by != By::Id {
                return Err("ids go with key id; give rows of keys for another key".into());
            }
            ids.iter()
                .map(|i| match i {
                    Value::Text(t) => Ok(Value::map([("id", Value::text(t))])),
                    _ => Err("ids must be a list of record ids".to_string()),
                })
                .collect::<Result<Vec<_>, _>>()?
        }
        (Some(_), None) => return Err("ids must be a list of record ids".into()),
        (None, Some(Value::List(rows))) => rows.clone(),
        (None, Some(_)) => return Err("rows must be a list of objects".into()),
    };
    if list.len() > MAX_BULK_ROWS {
        return Err(format!(
            "at most {MAX_BULK_ROWS} rows per call (got {}); split the work into several calls",
            list.len()
        ));
    }
    Ok(list
        .into_iter()
        .enumerate()
        .map(|(i, r)| Incoming {
            row: i + 1,
            line: None,
            fields: match r {
                Value::Map(f) => Ok(f),
                _ => Err("a row must be an object of field names and values".into()),
            },
        })
        .collect())
}

pub(crate) fn bulk_delete(eng: &Engine, def: &Arc<ModelDef>, input: &Value) -> R<Value> {
    let actor = Actor::from_input(input);
    let Value::Map(m) = input else {
        return Err("expected an object".into());
    };
    let cmd = "bulk_delete";
    check_inputs(
        m,
        cmd,
        &["ids", "rows", "key", "mode", "dry_run", "idempotency_key"],
    )?;
    let (mode, dry_run, key) = parse_common(m, cmd)?;
    let by = parse_by(def, &actor, m)?;
    let rows = delete_rows(m, &by)?;
    let replay = replay_of(def, cmd, &["delete"])?;

    let fp = fingerprint(cmd, def.name, mode, m);
    let put_back = crate::remask::put_back(m);
    let idem = match start(eng, &actor, def.name, &fp, put_back, key.as_ref(), dry_run)? {
        Start::Replayed(v) => return Ok(v),
        Start::Go(idem) => idem,
    };

    let look = lookup_fn(eng);
    let cx = Cx {
        eng,
        def,
        look: &look,
        actor: &actor,
        replay: &replay,
    };
    let mut unit = eng.unit_with_cap(MAX_BULK_ROWS * 4);
    let given: Vec<Fields> = rows
        .iter()
        .filter_map(|r| r.fields.as_ref().ok())
        .map(|f| f.iter().map(|(k, v)| (k.clone(), v.to_json())).collect())
        .collect();
    if matches!(by, By::Key(_)) {
        seq::prefetch_unique_keys(&unit, def, given.iter())?;
    }
    let mut gone: Vec<Option<Gone>> = Vec::with_capacity(rows.len());
    let mut errors: Vec<ListedError> = Vec::new();
    let mut failed = 0usize;
    for r in &rows {
        let mark: Mark = unit.mark();
        let one: Result<Gone, Coded> = match &r.fields {
            Err(e) => Err((None, e.clone())),
            Ok(f) => delete_row(&cx, &mut unit, f, &by),
        };
        match one {
            Ok(g) => gone.push(Some(g)),
            Err((code, e)) => {
                unit.rewind(mark);
                gone.push(None);
                failed += 1;
                if errors.len() < MAX_LISTED_ERRORS {
                    errors.push((r.row, r.line, crate::errors::plain(&e).to_string(), code));
                }
            }
        }
    }
    let total = rows.len();
    let ok = failed == 0;
    if !ok && mode == Mode::AllOrNothing && !dry_run {
        return Err(refusal_text(&errors, failed, total, "deleted"));
    }
    let deleted = gone
        .iter()
        .flatten()
        .filter(|g| matches!(g, Gone::Deleted(_)))
        .count();
    let missing = gone
        .iter()
        .flatten()
        .filter(|g| matches!(g, Gone::Missing))
        .count();
    let write = !dry_run && !(mode == Mode::AllOrNothing && !ok);
    let batch = uuid::Uuid::now_v7().to_string();
    let answer = {
        let mut o = BTreeMap::new();
        o.insert("ok".to_string(), Value::Bool(ok));
        o.insert("dry_run".to_string(), Value::Bool(dry_run));
        o.insert("mode".to_string(), Value::text(mode.name()));
        o.insert("key".to_string(), by.show());
        o.insert("total".to_string(), Value::Int(total as i64));
        o.insert("deleted".to_string(), Value::Int(deleted as i64));
        o.insert("missing".to_string(), Value::Int(missing as i64));
        o.insert("failed".to_string(), Value::Int(failed as i64));
        o.insert("errors".to_string(), errors_value(&errors));
        o.insert(
            "errors_truncated".to_string(),
            Value::Bool(failed > errors.len()),
        );
        o.insert(
            "outcomes".to_string(),
            Value::List(
                gone.iter()
                    .map(|g| {
                        Value::text(match g {
                            Some(Gone::Deleted(_)) => "deleted",
                            Some(Gone::Missing) => "missing",
                            None => "failed",
                        })
                    })
                    .collect(),
            ),
        );
        // The ids of the records this call deleted, in row order; a row that deleted nothing has
        // none.
        o.insert(
            "ids".to_string(),
            Value::List(
                gone.iter()
                    .map(|g| match g {
                        Some(Gone::Deleted(i)) => Value::text(i),
                        _ => Value::Null,
                    })
                    .collect(),
            ),
        );
        o.insert("batch_id".to_string(), Value::text(&batch));
        o.insert("replayed".to_string(), Value::Bool(false));
        Value::Map(o)
    };
    if write {
        let at = now_secs(eng);
        for g in gone.iter().flatten() {
            if let Gone::Deleted(id) = g {
                unit.push_op(crate::audit::event_op(
                    at,
                    &actor.id,
                    "record_bulk_deleted",
                    &actor.caller,
                    &format!("{} {id} batch {batch}", def.name),
                ));
            }
        }
        let kept = crate::remask::kept(m, &answer);
        store_answer(&mut unit, eng, idem.as_deref(), &fp, put_back, &kept);
        let touched = unit.touched();
        let _scope = write_scope(&actor, &format!("{}.{cmd}", def.name), &batch);
        unit.commit_checked()
            .map_err(|e| seq::explain_db_error(e, &touched, &look))?;
        for g in gone.iter().flatten() {
            if let Gone::Deleted(id) = g {
                crate::blobs::release_record(&eng.store, def.name, id);
            }
        }
        purge_expired(eng);
    }
    Ok(answer)
}
