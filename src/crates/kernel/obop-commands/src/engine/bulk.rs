//! `bulk_create` (D70): many records of one model in one call, each row checked exactly as
//! `create` checks a record, written in one storage transaction.
//!
//! - *Rows* come as a list of objects (field name to value, JSON types) or as `csv` text (a
//!   header of field names, cells converted by the field's kind). At most `MAX_BULK_ROWS` rows.
//! - *Checks per row* are those of `create`: the governed fields start at their first option,
//!   computed and numbered fields cannot be set, kinds, required fields, references the caller
//!   may see, sequences, unique values (also among the rows of the same call), the row-level
//!   rule that a creator may not make a record they could not then see. Image and file fields
//!   are not accepted: a blob is uploaded and claimed by the caller, one record at a time.
//! - *Modes.* `all_or_nothing` (default): any bad row writes nothing. `partial`: the good rows
//!   are written and the bad ones reported with their row number.
//! - *Dry run* does all the checking, including numbering, and discards the unit.
//! - *Idempotency.* With an `idempotency_key` a retried call returns the first call's answer
//!   instead of creating the rows again. The answer is stored in the same transaction as the
//!   rows (a record in `bulk_idempotency`, valid 24 hours), so it exists exactly when the rows
//!   do. A key used for a different request is refused.
//! - *Source key (import map).* With `source` {system, table, ids} (`ids`: one source id per row)
//!   each created record gets an entry in the import map (`crate::import_map`), written in the
//!   same transaction. A row whose key is already mapped to a record that still exists is not
//!   created again: with `on_existing` = `skip` (the default) it is reported in
//!   `already_imported` and its id in `ids` is the existing record's; with `error` it is a bad
//!   row with the code `already_imported`. A key carried by two rows of the call is a bad row
//!   with the code `duplicate_source_key`.
//! - *Rate limit.* A person may start `OBOP_BULK_PER_MINUTE` calls a minute (default 12, `0`
//!   for no limit), dry runs included; the counter is shared by all server processes. Over the
//!   limit the call is refused with the code `rate_limited` (429, `Retry-After`). A repeat of a
//!   call that was answered (same key and rows) is looked up first and does not count.

use super::access::{Gate, creator_blocked};
use super::crud::{check_fields, default_governed, own_default, system_error, to_fields};
use super::effects::lookup_fn;
use super::replay;
use super::seq;
use super::unit::{Mark, R, Unit};
use super::{Actor, Engine};
use crate::csv;
use crate::guards::create_guard;
use crate::import_map::{self, Mapped};
use crate::kinds::{self, Path};
use crate::store::declared_fields;
use crate::{Principal, Value};
use obop_registry::{FieldKind, MAX_BULK_ROWS, ModelDef};
use obop_storage::{Backend, Fields, Op};
use serde_json::Value as J;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Table of the stored answers of calls that carried an idempotency key.
pub const IDEMPOTENCY_TABLE: &str = "bulk_idempotency";
/// How long a retried call gets the first answer.
pub(super) const IDEMPOTENCY_SECS: u64 = 24 * 3600;
pub(super) const MAX_KEY_CHARS: usize = 128;
/// Errors listed in an answer; `failed` always counts them all.
pub(super) const MAX_LISTED_ERRORS: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    AllOrNothing,
    Partial,
}

impl Mode {
    pub(super) fn name(self) -> &'static str {
        match self {
            Mode::AllOrNothing => "all_or_nothing",
            Mode::Partial => "partial",
        }
    }
}

/// The lookup of a model by name.
pub(super) type Lookup<'a> = &'a dyn Fn(&str) -> Option<Arc<ModelDef>>;

/// A refusal of a row, with the code the answer lists for it (`already_imported` and the like).
pub(super) type Coded = (Option<&'static str>, String);
/// A row of the answer's list of problems: row, CSV line, text and code.
pub(super) type ListedError = (usize, Option<usize>, String, Option<&'static str>);

enum Outcome {
    Created(String),
    /// The source key was mapped to this record already; nothing was created.
    Existing(String),
}

/// The source key of one row.
struct ImportKey<'a> {
    system: &'a str,
    table: &'a str,
    id: &'a str,
    row: usize,
    by: &'a str,
    on_existing_error: bool,
}

/// A row that carries a source key: refused or reported when the key is mapped already, otherwise
/// created together with its entry of the import map.
fn import_row(
    (eng, def, look, actor, unit): (&Engine, &Arc<ModelDef>, Lookup<'_>, &Actor, &mut Unit<'_>),
    row: &BTreeMap<String, Value>,
    k: &ImportKey<'_>,
    used: &mut HashMap<(String, String), usize>,
) -> Result<Outcome, Coded> {
    let said = format!("source id {:?} of table {:?}", k.id, k.table);
    let key = (k.table.to_string(), k.id.to_string());
    if let Some(first) = used.get(&key) {
        return Err((
            Some(import_map::DUPLICATE_SOURCE_KEY),
            format!("{said} is also on row {first}; a source key may appear once in a call"),
        ));
    }
    match import_map::lookup(eng, actor, def.name, (k.system, k.table, k.id))
        .map_err(|e| (None, e))?
    {
        Mapped::Record { id, readable } => {
            used.insert(key, k.row);
            if !readable {
                return Err((
                    Some(import_map::ALREADY_IMPORTED),
                    format!(
                        "{said} was already imported, as a {} you may not read",
                        def.name
                    ),
                ));
            }
            if k.on_existing_error {
                return Err((
                    Some(import_map::ALREADY_IMPORTED),
                    format!("{said} was already imported as {} {id}", def.name),
                ));
            }
            Ok(Outcome::Existing(id))
        }
        Mapped::No { stale } => {
            let id = guarded_row(eng, def, look, actor, unit, row).map_err(|e| (None, e))?;
            let entry = import_map::entry_id(def.name, k.system, k.table, k.id);
            if stale {
                // The record of the old entry was deleted: the entry is replaced.
                unit.push_op(Op::Delete {
                    model: import_map::MODEL.into(),
                    id: entry.clone(),
                });
            }
            unit.push_op(Op::Insert {
                model: import_map::MODEL.into(),
                id: entry,
                fields: import_map::entry_fields(
                    (def.name, &id),
                    (k.system, k.table, k.id),
                    now_secs(eng),
                    k.by,
                ),
            });
            used.insert(key, k.row);
            Ok(Outcome::Created(id))
        }
    }
}

/// One row as it arrived: its place in the input and either the fields or why it is unusable.
pub(super) struct Incoming {
    /// 1 based position among the rows.
    pub row: usize,
    /// The line of the CSV file the row starts on.
    pub line: Option<usize>,
    pub fields: Result<BTreeMap<String, Value>, String>,
}

pub(super) fn per_minute() -> u64 {
    std::env::var("OBOP_BULK_PER_MINUTE")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(12)
}

pub(super) fn text<'a>(m: &'a BTreeMap<String, Value>, k: &str) -> Option<&'a str> {
    match m.get(k) {
        Some(Value::Text(t)) => Some(t),
        _ => None,
    }
}

/// One cell of a CSV file as the field's kind wants it. `None`: the cell is empty, the field is
/// left out (a default or "required" decides).
fn cell(def: &ModelDef, name: &str, raw: &str) -> Result<Option<Value>, String> {
    // The column `id` is let through only for a call that names records by id (`check_header`).
    if name == "id" {
        let t = raw.trim();
        return Ok((!t.is_empty()).then(|| Value::Text(t.to_string())));
    }
    let f = def
        .fields
        .iter()
        .find(|f| f.name == name)
        .ok_or_else(|| format!("unknown field {}.{name}", def.name))?;
    let t = raw.trim();
    if t.is_empty() {
        // Spaces are not "nothing" in a decimal or datetime column: the strict parser refuses
        // them, as it does everywhere else (D72).
        if !raw.is_empty() && matches!(f.kind, FieldKind::Decimal { .. } | FieldKind::Datetime) {
            return Ok(Some(Value::Text(raw.to_string())));
        }
        return Ok(None);
    }
    let bad = |what: &str| format!("{}.{name} must be {what}, not {t:?}", def.name);
    Ok(Some(match &f.kind {
        FieldKind::Text | FieldKind::LongText => Value::Text(raw.to_string()),
        FieldKind::Number => Value::Int(t.parse().map_err(|_| bad("a whole number"))?),
        FieldKind::Money => Value::Int(t.parse().map_err(|_| {
            bad("a whole number of minor currency units such as cents, without a decimal point")
        })?),
        FieldKind::Bool => match t.to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => Value::Bool(true),
            "false" | "no" | "0" => Value::Bool(false),
            _ => return Err(bad("true or false")),
        },
        FieldKind::Date | FieldKind::Select(_) | FieldKind::Ref(_) => Value::Text(t.to_string()),
        // A decimal or an instant stays text, exactly as the file has it (spaces included, so
        // they are refused as everywhere else); `create_row` checks it, and rounds it when the
        // field declares a mode, with the very code every other write uses (D72).
        FieldKind::Decimal { .. } | FieldKind::Datetime => Value::Text(raw.to_string()),
        // A numeric stays text, checked and printed as PostgreSQL does by the write (D104).
        FieldKind::Numeric => Value::Text(t.to_string()),
        // A json value or a list of texts is the JSON text of the cell.
        FieldKind::Json | FieldKind::TextList => {
            let j: serde_json::Value = serde_json::from_str(t)
                .map_err(|_| bad(&format!("{} written as JSON", f.kind.describe())))?;
            Value::from_json(&j)
        }
        FieldKind::Image(_) | FieldKind::File(_) => {
            return Err(blob_error(def, name));
        }
    }))
}

pub(super) fn blob_error(def: &ModelDef, name: &str) -> String {
    format!(
        "{}.{name} is an image or file; upload it and attach it with create or update, a bulk write does not take those",
        def.name
    )
}

/// The header of a CSV file must name fields a caller may set.
pub(super) fn check_header(def: &ModelDef, headers: &[String], allow_id: bool) -> R<()> {
    for h in headers {
        if h == "id" && allow_id {
            continue;
        }
        if h == "id" {
            return Err(
                "the column \"id\" cannot be imported: ids are assigned by the system, and references are written as the id of the record they point to".into(),
            );
        }
        let Some(f) = def.fields.iter().find(|f| f.name == h) else {
            return Err(format!(
                "unknown column {h:?}: the columns must be field names of {} ({})",
                def.name,
                def.fields
                    .iter()
                    .filter(|f| f.computed.is_none() && f.sequence.is_none())
                    .map(|f| f.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        };
        if def.is_system_field(h) {
            return Err(system_error(def, h));
        }
        if matches!(f.kind, FieldKind::Image(_) | FieldKind::File(_)) {
            return Err(blob_error(def, h));
        }
    }
    Ok(())
}

/// The input as rows: a list of objects, or the converted lines of the CSV text.
fn incoming(def: &ModelDef, m: &BTreeMap<String, Value>) -> R<(Vec<Incoming>, bool)> {
    incoming_with(def, m, false)
}

/// As `incoming`; with `allow_id` a CSV file may have the column `id` (a call that names records
/// by their ids, D103).
pub(super) fn incoming_with(
    def: &ModelDef,
    m: &BTreeMap<String, Value>,
    allow_id: bool,
) -> R<(Vec<Incoming>, bool)> {
    match (m.get("rows"), m.get("csv")) {
        (Some(_), Some(_)) => Err("give rows or csv, not both".into()),
        (None | Some(Value::Null), None | Some(Value::Null)) => {
            Err("give rows (a list of objects) or csv (the text of a CSV file)".into())
        }
        (Some(Value::List(rows)), _) => {
            if rows.len() > MAX_BULK_ROWS {
                return Err(format!(
                    "at most {MAX_BULK_ROWS} rows per call (got {}); split the work into several calls",
                    rows.len()
                ));
            }
            Ok((
                rows.iter()
                    .enumerate()
                    .map(|(i, r)| Incoming {
                        row: i + 1,
                        line: None,
                        fields: match r {
                            Value::Map(f) => Ok(f.clone()),
                            _ => Err("a row must be an object of field names and values".into()),
                        },
                    })
                    .collect(),
                false,
            ))
        }
        (Some(_), _) => Err("rows must be a list of objects".into()),
        (_, Some(Value::Text(t))) => {
            let table = csv::parse(t.as_bytes(), MAX_BULK_ROWS)?;
            check_header(def, &table.headers, allow_id)?;
            Ok((
                table
                    .rows
                    .iter()
                    .zip(&table.lines)
                    .enumerate()
                    .map(|(i, (cells, line))| {
                        let mut f = BTreeMap::new();
                        let mut err = None;
                        for (h, c) in table.headers.iter().zip(cells) {
                            match cell(def, h, c) {
                                Ok(Some(v)) => {
                                    f.insert(h.clone(), v);
                                }
                                Ok(None) => {}
                                Err(e) => {
                                    err = Some(e);
                                    break;
                                }
                            }
                        }
                        Incoming {
                            row: i + 1,
                            line: Some(*line),
                            fields: err.map_or(Ok(f), Err),
                        }
                    })
                    .collect(),
                true,
            ))
        }
        (_, Some(_)) => Err("csv must be the text of a CSV file".into()),
    }
}

fn fingerprint(model: &str, mode: Mode, m: &BTreeMap<String, Value>) -> String {
    let m = crate::remask::sent(m);
    let payload = match (m.get("rows"), m.get("csv")) {
        (Some(rows), _) if !matches!(rows, Value::Null) => format!("rows\n{}", rows.to_json()),
        (_, Some(Value::Text(t))) => format!("csv\n{t}"),
        _ => String::new(),
    };
    // The source key and the policy are part of the request; a call without them keeps the
    // fingerprint it always had.
    let extra = match (m.get("source"), m.get("on_existing")) {
        (None | Some(Value::Null), None | Some(Value::Null)) => String::new(),
        (s, e) => format!(
            "\nsource\n{}\n{}",
            s.map(|v| v.to_json().to_string()).unwrap_or_default(),
            e.map(|v| v.to_json().to_string()).unwrap_or_default()
        ),
    };
    let mut h = Sha256::new();
    h.update(format!("{model}\n{}\n{payload}{extra}", mode.name()).as_bytes());
    hex(&h.finalize())
}

pub(super) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Whether this exact call (the model, the person, the idempotency key and the rows) already has
/// an unexpired stored answer: `bulk_create` will give that answer again and write nothing. For a
/// module guard that must let a repeat through although what the call would write is no longer
/// allowed (a trip that has ended since, a cap that is near); a call with a new key keeps every
/// check. `now` is in Unix seconds.
pub fn has_stored_answer(
    backend: &dyn Backend,
    now: u64,
    model: &str,
    p: &Principal,
    input: &Value,
) -> bool {
    let Value::Map(m) = input else {
        return false;
    };
    let mode = match text(m, "mode") {
        None | Some("all_or_nothing") => Mode::AllOrNothing,
        Some("partial") => Mode::Partial,
        Some(_) => return false,
    };
    if m.get("dry_run") == Some(&Value::Bool(true)) {
        return false;
    }
    let Some(key) = text(m, "idempotency_key") else {
        return false;
    };
    let id = idempotency_id(model, &Actor::of(p), key);
    let Ok(Some(stored)) = backend.get(IDEMPOTENCY_TABLE, &id) else {
        return false;
    };
    stored.get("expires_at").and_then(J::as_u64).unwrap_or(0) > now
        && answers(
            &stored,
            &fingerprint(model, mode, m),
            crate::remask::put_back(m),
        )
}

/// Whether the stored answer `stored` is the answer of a call with the fingerprint `fp` (what was
/// sent) whose tokens stood for `put_back`. A call that put nothing back is told by what it sent.
pub(super) fn answers(stored: &Fields, fp: &str, put_back: Option<&str>) -> bool {
    stored.get("fingerprint").and_then(J::as_str) == Some(fp)
        && put_back.is_none_or(|d| stored.get("put_back").and_then(J::as_str) == Some(d))
}

pub(super) fn idempotency_id(model: &str, actor: &Actor, key: &str) -> String {
    let mut h = Sha256::new();
    h.update(format!("{model}\0{}\0{key}", actor.id).as_bytes());
    hex(&h.finalize())
}

/// One row of `bulk_create`: the guard of `create` first (`replay`), with the row as the input of
/// that command, so a row is refused where the create of it by itself would be; then the row.
fn guarded_row(
    eng: &Engine,
    def: &Arc<ModelDef>,
    look: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    actor: &Actor,
    unit: &mut Unit<'_>,
    row: &BTreeMap<String, Value>,
) -> R<String> {
    let Some(replay) = replay::current() else {
        return create_row(eng, def, look, actor, unit, row);
    };
    refuse_unsettable(def, row)?;
    let v = replay.guard("create", &Value::Map(row.clone()))?;
    match super::upsert::verdict(v, actor, &format!("{}.create", def.name))? {
        Some(Value::Map(m)) => create_row(eng, def, look, actor, unit, &m),
        Some(_) => Err("a row must be an object".into()),
        None => create_row(eng, def, look, actor, unit, row),
    }
}

/// What no bulk write takes from a row, said before anything else looks at it.
fn refuse_unsettable(def: &ModelDef, row: &BTreeMap<String, Value>) -> R<()> {
    if row.contains_key("id") {
        return Err("id is assigned by the system and cannot be set".into());
    }
    for f in &def.fields {
        if matches!(f.kind, FieldKind::Image(_) | FieldKind::File(_))
            && !matches!(row.get(f.name), None | Some(Value::Null))
        {
            return Err(blob_error(def, f.name));
        }
    }
    Ok(())
}

/// One row, checked and added to `unit` exactly as `create` does it.
pub(super) fn create_row(
    eng: &Engine,
    def: &Arc<ModelDef>,
    look: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    actor: &Actor,
    unit: &mut Unit<'_>,
    row: &BTreeMap<String, Value>,
) -> R<String> {
    refuse_unsettable(def, row)?;
    let mut row = Value::Map(row.clone());
    // Governed fields start at their first option, as the guard of `create` decides.
    if let Some(g) = create_guard(def) {
        let nobody = crate::Principal::user("", &[]);
        if let Some(v) = g(&nobody, &row)?.input {
            row = v;
        }
    }
    let given = declared_fields(def, &row)?;
    if let Some(k) = given.keys().find(|k| def.is_system_field(k)) {
        return Err(system_error(def, k));
    }
    let mut f = to_fields(&given);
    // An import rounds a decimal that has too many fractional digits when its field declares
    // how (`round`); a create never does.
    super::hints::refuse_readonly(def, &f, None)?;
    {
        let today = super::hints::today(eng);
        let cx = super::hints::FillCtx {
            eng,
            reads: &*unit,
            look,
            actor,
            today: &today,
        };
        super::hints::fill_in(&cx, def, &mut f)?;
    }
    kinds::canonicalise(def, &mut f, Path::Import)?;
    default_governed(def, &mut f);
    own_default(def, &mut f, actor);
    // What the row sent, as `create` checks it: a picture the server filled is not the caller's
    // to be refused.
    crate::blobs::check_write_groups(def, &mut given.keys(), actor)?;
    check_fields(unit, look, actor, def, &f, true)?;
    {
        let today = super::hints::today(eng);
        let cx = super::hints::FillCtx {
            eng,
            reads: &*unit,
            look,
            actor,
            today: &today,
        };
        super::hints::check_ref_filters(&cx, def, &f, None)?;
    }
    seq::assign(unit, def, &mut f, None, eng.now())?;
    if let Some(why) = creator_blocked(&Gate::new(unit, look, actor), def, &f) {
        return Err(why);
    }
    let id = unit.new_id(def)?;
    unit.insert(def.name, &id, f)?;
    seq::check_unique_keys(unit, look, actor, &[(def.name.to_string(), id.clone())])?;
    Ok(id)
}

pub(super) fn now_secs(eng: &Engine) -> u64 {
    eng.now().max(0) as u64
}

pub(crate) fn bulk_create(eng: &Engine, def: &Arc<ModelDef>, input: &Value) -> R<Value> {
    let actor = Actor::from_input(input);
    let Value::Map(m) = input else {
        return Err("expected an object".into());
    };
    for k in m.keys() {
        let known = matches!(
            k.as_str(),
            "rows" | "csv" | "mode" | "dry_run" | "idempotency_key" | "source" | "on_existing"
        );
        if !known && !k.starts_with('_') {
            return Err(format!(
                "unknown input {k:?}: bulk_create takes rows or csv, mode, dry_run, idempotency_key, source and on_existing"
            ));
        }
    }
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
                "idempotency_key must be 1 to {MAX_KEY_CHARS} visible ASCII characters"
            ));
        }
    };
    // A `create` that a module wrapped or wrote by hand holds rules that no row here would meet.
    if let Some(why) =
        replay::current().and_then(|r| r.refusal(def.name, "bulk_create", &["create"]))
    {
        return Err(why);
    }
    let (rows, from_csv) = incoming(def, m)?;
    let source = import_map::parse_source(m.get("source"), rows.len())?;
    let on_existing_error = match (m.get("on_existing"), &source) {
        (None | Some(Value::Null), _) => false,
        (Some(_), None) => return Err("on_existing needs a source".into()),
        (Some(Value::Text(t)), _) if t == "skip" => false,
        (Some(Value::Text(t)), _) if t == "error" => true,
        (Some(_), _) => return Err("on_existing must be skip or error".into()),
    };

    // A repeat of a call that was answered is answered from storage and costs nothing, so it is
    // looked up before the minute's counter: a retry never uses up the budget and is never
    // refused for it.
    let fp = fingerprint(def.name, mode, m);
    let idem = key
        .as_ref()
        .filter(|_| !dry_run)
        .map(|k| idempotency_id(def.name, &actor, k));
    if let Some(id) = &idem
        && let Some(stored) = eng.backend().get(IDEMPOTENCY_TABLE, id)?
        && stored.get("expires_at").and_then(J::as_u64).unwrap_or(0) > now_secs(eng)
    {
        if !answers(&stored, &fp, crate::remask::put_back(m)) {
            return Err(crate::remask::KEY_USED.into());
        }
        let mut first: J = stored
            .get("result")
            .and_then(J::as_str)
            .and_then(|s| serde_json::from_str(s).ok())
            .ok_or("the stored answer for this idempotency_key cannot be read")?;
        first["replayed"] = J::Bool(true);
        return Ok(Value::from_json(&first));
    }

    // A person may start only so many calls a minute, whatever their size. Over the limit the call
    // is refused with a code and a wait, and nothing was changed: the same call can be repeated.
    // A service account has its own number (D102); `Some(0)` allows no bulk call at all.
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
                &format!(
                    "too many bulk imports: at most {limit} a minute; wait a minute and retry"
                ),
            ));
        }
    }

    let look = lookup_fn(eng);
    let mut unit = eng.unit_with_cap(MAX_BULK_ROWS * 4);
    // The keys of all the rows in one question per rule (K36), before the rows are checked.
    let given: Vec<obop_storage::Fields> = rows
        .iter()
        .filter_map(|r| r.fields.as_ref().ok())
        .map(|f| f.iter().map(|(k, v)| (k.clone(), v.to_json())).collect())
        .collect();
    seq::prefetch_unique_keys(&unit, def, given.iter())?;
    let mut ids: Vec<Option<String>> = Vec::with_capacity(rows.len());
    let mut errors: Vec<ListedError> = Vec::new();
    let mut failed = 0usize;
    // Rows whose source key was mapped already: (row, record id, source id).
    let mut existing: Vec<(usize, String, String)> = Vec::new();
    // The source keys this call has used, to refuse a key that two rows carry.
    let mut used: HashMap<(String, String), usize> = HashMap::new();
    let by = actor.caller.clone();
    for r in &rows {
        let mark: Mark = unit.mark();
        let key = source.as_ref().and_then(|s| s.key_of(r.row - 1));
        let done: Result<Outcome, Coded> = match (&r.fields, &source, key) {
            (Err(e), ..) => Err((None, e.clone())),
            (Ok(f), Some(src), Some((table, sid))) => import_row(
                (eng, def, &look, &actor, &mut unit),
                f,
                &ImportKey {
                    system: &src.system,
                    table,
                    id: sid,
                    row: r.row,
                    by: &by,
                    on_existing_error,
                },
                &mut used,
            ),
            (Ok(f), ..) => guarded_row(eng, def, &look, &actor, &mut unit, f)
                .map(Outcome::Created)
                .map_err(|e| (None, e)),
        };
        match done {
            Ok(Outcome::Created(id)) => ids.push(Some(id)),
            // The key was mapped already: nothing is created, and the id is the record's.
            Ok(Outcome::Existing(id)) => {
                existing.push((
                    r.row,
                    id.clone(),
                    key.map(|k| k.1.to_string()).unwrap_or_default(),
                ));
                ids.push(Some(id));
            }
            Err((code, e)) => {
                unit.rewind(mark);
                ids.push(None);
                failed += 1;
                if errors.len() < MAX_LISTED_ERRORS {
                    // The list names the row; a refusal with a code (D90) is listed by its text.
                    errors.push((r.row, r.line, crate::errors::plain(&e).to_string(), code));
                }
            }
        }
    }
    let total = rows.len();
    let created = total - failed - existing.len();
    let ok = failed == 0;

    if !ok && mode == Mode::AllOrNothing && !dry_run {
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
        return Err(format!(
            "{failed} of {total} row(s) are invalid, so nothing was created. {}{}",
            first.join("; "),
            if failed > first.len() {
                format!(
                    "; and {} more (use dry_run for the full list)",
                    failed - first.len()
                )
            } else {
                String::new()
            }
        ));
    }

    let write = !dry_run && !(mode == Mode::AllOrNothing && !ok);
    let to_value = |replayed: bool| {
        let errs = errors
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
            .collect();
        let mut o = BTreeMap::new();
        o.insert("ok".to_string(), Value::Bool(ok));
        o.insert("dry_run".to_string(), Value::Bool(dry_run));
        o.insert("mode".to_string(), Value::text(mode.name()));
        o.insert(
            "source".to_string(),
            Value::text(if from_csv { "csv" } else { "rows" }),
        );
        o.insert("total".to_string(), Value::Int(total as i64));
        o.insert(
            if dry_run { "valid" } else { "created" }.to_string(),
            Value::Int(created as i64),
        );
        o.insert("failed".to_string(), Value::Int(failed as i64));
        o.insert("errors".to_string(), Value::List(errs));
        o.insert(
            "errors_truncated".to_string(),
            Value::Bool(failed > errors.len()),
        );
        if !dry_run {
            o.insert(
                "ids".to_string(),
                Value::List(
                    ids.iter()
                        .map(|i| i.as_deref().map_or(Value::Null, Value::text))
                        .collect(),
                ),
            );
        }
        if source.is_some() {
            // Rows whose source key was imported before: not created again; their id in `ids`
            // is the record's.
            o.insert(
                "already_imported".to_string(),
                Value::Int(existing.len() as i64),
            );
            o.insert(
                "already_imported_rows".to_string(),
                Value::List(
                    existing
                        .iter()
                        .map(|(row, id, sid)| {
                            Value::map([
                                ("row", Value::Int(*row as i64)),
                                ("id", Value::text(id)),
                                ("source_id", Value::text(sid)),
                            ])
                        })
                        .collect(),
                ),
            );
        }
        o.insert("replayed".to_string(), Value::Bool(replayed));
        Value::Map(o)
    };
    let answer = to_value(false);

    if write {
        if let Some(id) = &idem {
            let mut rec = Fields::new();
            rec.insert("fingerprint".into(), J::from(fp));
            if let Some(d) = crate::remask::put_back(m) {
                rec.insert("put_back".into(), J::from(d));
            }
            let kept = crate::remask::kept(m, &answer).to_json().to_string();
            rec.insert("result".into(), J::from(kept));
            rec.insert(
                "expires_at".into(),
                J::from(now_secs(eng) + IDEMPOTENCY_SECS),
            );
            unit.push_op(Op::Put {
                model: IDEMPOTENCY_TABLE.into(),
                id: id.clone(),
                fields: rec,
            });
        }
        let touched = unit.touched();
        let filled = crate::blobs::filled_of(&unit, &look);
        unit.commit_checked()
            .map_err(|e| seq::explain_db_error(e, &touched, &look))?;
        crate::blobs::hold_filled(&eng.store, &look, &filled, &actor.caller);
        purge_expired(eng);
    }
    Ok(answer)
}

/// Forget stored answers that expired; at most once every ten minutes across all processes.
pub(super) fn purge_expired(eng: &Engine) {
    let first = eng
        .backend()
        .counter_add("bulk.purge", 600_000, false)
        .is_ok_and(|n| n == 1);
    if !first {
        return;
    }
    let now = now_secs(eng);
    let expired = |rec: &Fields| rec.get("expires_at").and_then(J::as_u64).unwrap_or(0) <= now;
    // D76 Q9: the expired answers are asked for by their expiry, a batch at a time, not read with
    // every answer of the last day: the whole numbers at most now, the oldest first (an index of
    // the field gives that order), and the values that are no whole number that fits. The
    // database's form is a superset (a value out of range is a candidate); each candidate is
    // checked again with `expired` before it is deleted. A pass that deletes nothing ends the
    // sweep, so a candidate that is not expired can never keep it going.
    let specs = i64::try_from(now).ok().and_then(|bound| {
        use obop_storage::spec::QuerySpec;
        let limit = Some(PURGE_BATCH as u64);
        Some(vec![
            QuerySpec::int_at_most(IDEMPOTENCY_TABLE, "expires_at", bound, limit).ok()?,
            QuerySpec::int_unset(IDEMPOTENCY_TABLE, "expires_at", limit).ok()?,
        ])
    });
    loop {
        let (rows, complete) = crate::pushdown::lookup::candidates(
            &eng.pushdown,
            eng.backend(),
            IDEMPOTENCY_TABLE,
            specs.clone(),
            PURGE_BATCH,
            &expired,
        )
        .unwrap_or_default();
        let asked = rows.len();
        let mut deleted = 0;
        for (id, rec) in rows {
            if expired(&rec)
                && eng
                    .backend()
                    .delete(IDEMPOTENCY_TABLE, &id)
                    .unwrap_or(false)
            {
                deleted += 1;
            }
        }
        // `complete`: the whole-model read handed over every expired answer, so a second pass
        // would only read the model again to find none.
        if complete || asked < PURGE_BATCH || deleted == 0 {
            break;
        }
    }
}

/// Answers forgotten per statement of the sweep of expired idempotency answers.
const PURGE_BATCH: usize = 500;
