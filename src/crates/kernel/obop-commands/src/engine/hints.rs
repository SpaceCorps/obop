//! The rules of the D95 hints on write, the same on every surface (REST, MCP, the CLI, an import
//! and an action's effects): what the server fills in on create (`default`, `fill_from`), the
//! fields only the server writes (`readonly`), what a picked record must satisfy (`ref_filter`),
//! and the two action rules (`needs`, `not_by`).
//!
//! - A default or a `fill_from` applies only to a field the write leaves out (a value the caller
//!   sends, `null` included, is the caller's).
//! - A price is not copied as the same number into a record of another currency (D122): the
//!   caller gives it. The record says its currency by `currency_from` or a `currency` field.
//! - `fill_from` copies a value only when the caller could read it in clear: the field's group,
//!   the record's visibility and the masking of its data class (D40). Otherwise the field stays
//!   empty, exactly as if the source were empty, so the answer is no oracle for what it holds.
//!   Into the model's `access.own` field the masking is not asked (the stored owner is masked
//!   in the answer the same way), so a record an agent files is the linked person's.
//! - A `fill_from` into the model's `access.own` field is applied again by an update that moves
//!   the record to another source and leaves the owner out (`refill_owner`): the record follows.
//! - The records whose owner is filled from a record follow it when the source field of that
//!   record changes to a new value (`follow_owner`, R12): leave filed before an employee's login
//!   was set or corrected becomes the login's.
//! - `readonly` refuses a value on create and a changed value on update (code `readonly_field`);
//!   the record sent back as it is passes. Defaults, `fill_from` and effects still write it.

use super::access::Gate;
use super::computed::Computer;
use super::crud::system_error;
use super::unit::{R, Reads};
use super::{Actor, Engine, civil};
use crate::errors::{code, coded};
use obop_masking::{PrincipalKind, mode_for};
use obop_registry::limits::{Breach, Pattern};
use obop_registry::ui::{CmpOp, DefaultLit, DefaultSpec, Filter, FilterValue, open_state_field};
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef};
use obop_storage::Fields;
use obop_types::{DataClass, MaskMode};
use serde_json::Value as J;
use std::sync::Arc;

fn is_unset(v: Option<&J>) -> bool {
    match v {
        None | Some(J::Null) => true,
        Some(J::String(s)) => s.is_empty(),
        _ => false,
    }
}

/// Whether the caller reads `f` in clear: holds its group and sees it unmasked.
pub(crate) fn reads_clear(actor: &Actor, f: &FieldDef) -> bool {
    let kind = if actor.agent {
        PrincipalKind::Agent
    } else {
        PrincipalKind::User
    };
    actor.holds(f.permission_group)
        && mode_for(kind, f.class.unwrap_or(DataClass::Secret), f.personal_data) == MaskMode::Allow
}

/// Whether agents are shown `f` masked or not at all for its data class (D40).
pub(crate) fn masked_for_agent(f: &FieldDef) -> bool {
    let class = f.class.unwrap_or(DataClass::Secret);
    mode_for(PrincipalKind::Agent, class, f.personal_data) != MaskMode::Allow
}

/// Today in the platform zone (D72), as `YYYY-MM-DD`.
pub(crate) fn today(eng: &Engine) -> String {
    obop_values::Instant::from_micros(eng.now_micros())
        .map_or_else(|| civil(eng.now()).date(), |at| eng.zones().today(at))
}

/// `date` plus `days`.
pub(crate) fn add_days(date: &str, days: u32) -> String {
    let n = |r: std::ops::Range<usize>| date.get(r).and_then(|s| s.parse::<i64>().ok());
    let (Some(y), Some(m), Some(d)) = (n(0..4), n(5..7), n(8..10)) else {
        return date.to_string();
    };
    // Days from the civil date (Howard Hinnant's algorithm), the inverse of `civil`.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days_since = era * 146_097 + doe - 719_468 + i64::from(days);
    civil(days_since * 86_400).date()
}

/// What a fill needs to know besides the record.
pub(crate) struct FillCtx<'a> {
    pub eng: &'a Engine,
    pub reads: &'a dyn Reads,
    pub look: &'a dyn Fn(&str) -> Option<Arc<ModelDef>>,
    pub actor: &'a Actor,
    pub today: &'a str,
}

/// Fill the defaults and then the `fill_from` fields of a record being created, for the fields
/// it leaves out.
pub(crate) fn fill_in(cx: &FillCtx<'_>, def: &ModelDef, f: &mut Fields) -> R<()> {
    let mut defaults = Vec::new();
    for fd in &def.fields {
        let Some(h) = &fd.hints else { continue };
        let Some(d) = &h.default else { continue };
        if f.contains_key(fd.name) {
            continue;
        }
        if let Some(v) = default_value(cx, fd, d)? {
            defaults.push((fd.name, v));
        }
    }
    for (k, v) in defaults {
        f.insert(k.to_string(), v);
    }
    // Money comes last: the currency it is compared with may itself be filled.
    for money in [false, true] {
        for fd in &def.fields {
            if (fd.kind == FieldKind::Money) != money {
                continue;
            }
            let Some(h) = &fd.hints else { continue };
            let Some(p) = &h.fill_from else { continue };
            let Some(via) = &p.via else { continue };
            if f.contains_key(fd.name) || is_unset(f.get(via.as_str())) {
                continue;
            }
            let owner = def.access.as_ref().and_then(|a| a.own) == Some(fd.name);
            if let Some(v) = copied(cx, def, via, &p.field, f, owner, Some(fd))? {
                if fd.required || h.readonly || !no_address(fd, &v) {
                    f.insert(fd.name.to_string(), v);
                }
            }
        }
    }
    Ok(())
}

/// Whether `v` is no email address and `fd` takes only one. A copied address may be anything (a
/// contact record's own is not checked). It is not copied into a field that may stay empty: an
/// empty value is filled again, so the caller could not save the record without the address.
fn no_address(fd: &FieldDef, v: &J) -> bool {
    v.as_str()
        .is_some_and(|s| matches!(fd.check_pattern(s), Err(Breach::Format(Pattern::Email))))
}

/// The currency of the money field `fd` of the record `f` of `def`: what its `currency_from`
/// path leads to, else the record's own `currency`, else the instance currency.
fn money_currency(cx: &FillCtx<'_>, def: &ModelDef, fd: &FieldDef, f: &Fields) -> R<String> {
    let path = fd
        .hints
        .as_ref()
        .and_then(|h| h.ui.currency_from.as_deref());
    let text = |r: &Fields, k: &str| r.get(k).and_then(J::as_str).map(str::to_string);
    let value = match path.and_then(|p| p.split_once('.')) {
        None => text(f, path.unwrap_or("currency")),
        Some((via, of)) => {
            let to = def.fields.iter().find(|x| x.name == via);
            match (
                to.and_then(|x| x.kind.target()),
                f.get(via).and_then(J::as_str),
            ) {
                (Some(to), Some(id)) => cx.reads.get(to, id)?.and_then(|r| text(&r, of)),
                _ => None,
            }
        }
    };
    Ok(value
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| cx.eng.currency_in(cx.reads)))
}

/// The owner (the model's `access.own` field) that its `fill_from` gives again when an update
/// moves the record to another source (the `via` ref changes) and does not change the owner
/// itself (a form that sends the stored owner back still moves it): leave moved to another
/// employee becomes that employee's. When nothing can be copied the caller owns it, as on create
/// (`own_default`).
pub(crate) fn refill_owner(
    cx: &FillCtx<'_>,
    def: &ModelDef,
    changed: &Fields,
    after: &Fields,
) -> R<Option<(String, J)>> {
    let Some(own) = def.access.as_ref().and_then(|a| a.own) else {
        return Ok(None);
    };
    let Some(p) = def
        .fields
        .iter()
        .find(|x| x.name == own)
        .and_then(|x| x.hints.as_ref())
        .and_then(|h| h.fill_from.as_ref())
    else {
        return Ok(None);
    };
    let Some(via) = &p.via else {
        return Ok(None);
    };
    if changed.contains_key(own) || !changed.contains_key(via.as_str()) {
        return Ok(None);
    }
    let copied = if is_unset(after.get(via.as_str())) {
        None
    } else {
        copied(cx, def, via, &p.field, after, true, None)?
    };
    let v = copied.or_else(|| (!cx.actor.id.is_empty()).then(|| J::from(cx.actor.id.clone())));
    Ok(v.map(|v| (own.to_string(), v)))
}

/// R12: an update of `def` record `id` changed `changed`; every record of another model whose
/// `access.own` field is filled from `<ref to def>.<a changed field>` gets the new value as its
/// owner (an employee's `user` and the leave filed for the employee). A value that becomes empty
/// moves nothing: the records keep the owner they have. The caller must hold the write group of
/// the model whose records move; the records are found whatever the caller sees of them, since
/// the owner is the server's to keep. Returns the writes to make: (model, id, owner field, value).
pub(crate) fn follow_owner(
    cx: &FillCtx<'_>,
    models: &[Arc<ModelDef>],
    def: &ModelDef,
    id: &str,
    changed: &Fields,
) -> R<Vec<(&'static str, String, &'static str, J)>> {
    let mut out = Vec::new();
    for m in models {
        let Some(own) = m.access.as_ref().and_then(|a| a.own) else {
            continue;
        };
        let Some(p) = m
            .fields
            .iter()
            .find(|f| f.name == own)
            .and_then(|f| f.hints.as_ref())
            .and_then(|h| h.fill_from.as_ref())
        else {
            continue;
        };
        let Some(via) = p.via.as_deref() else {
            continue;
        };
        let points_here = m
            .fields
            .iter()
            .any(|f| f.name == via && f.kind.target() == Some(def.name));
        let Some(value) = changed.get(p.field.as_str()).filter(|_| points_here) else {
            continue;
        };
        if is_unset(Some(value)) {
            continue;
        }
        let rows = cx.reads.find(m.name, via, &J::from(id))?;
        let moved: Vec<String> = rows
            .into_iter()
            .filter(|(_, r)| r.get(own) != Some(value))
            .map(|(rid, _)| rid)
            .collect();
        if moved.is_empty() {
            continue;
        }
        if !cx.actor.may_write(m) {
            return Err(format!(
                "changing {}.{} also gives {} {} record(s) of it to the new value, which needs the {} group; nothing was changed",
                def.name,
                p.field,
                moved.len(),
                m.name,
                m.write_group
            ));
        }
        for rid in moved {
            out.push((m.name, rid, own, value.clone()));
        }
    }
    Ok(out)
}

fn default_value(cx: &FillCtx<'_>, fd: &FieldDef, d: &DefaultSpec) -> R<Option<J>> {
    Ok(match d {
        DefaultSpec::Literal(DefaultLit::Text(t)) => Some(J::from(t.clone())),
        DefaultSpec::Literal(DefaultLit::Int(n)) => Some(match fd.kind {
            // A whole number into a decimal is that decimal's text (canonicalised after).
            obop_registry::FieldKind::Decimal { .. } => J::from(n.to_string()),
            _ => J::from(*n),
        }),
        DefaultSpec::Literal(DefaultLit::Bool(b)) => Some(J::from(*b)),
        DefaultSpec::Today(n) => Some(J::from(add_days(cx.today, *n))),
        DefaultSpec::User => (!cx.actor.id.is_empty()).then(|| J::from(cx.actor.id.clone())),
        DefaultSpec::InstanceCurrency => Some(J::from(cx.eng.currency_in(cx.reads))),
        DefaultSpec::Open(m) => {
            let Some(target) = (cx.look)(m) else {
                return Ok(None);
            };
            let Some(state) = open_state_field(&target) else {
                return Ok(None);
            };
            let gate = Gate::new(cx.reads, cx.look, cx.actor);
            let open: Vec<(String, Fields)> = cx
                .reads
                .find(target.name, state, &J::from("open"))?
                .into_iter()
                .filter(|(_, r)| gate.visible(&target, r))
                .collect();
            // Exactly one open record the caller sees; none or several leave the field empty.
            match open.as_slice() {
                [(id, _)] if cx.actor.holds(target.read_group) => Some(J::from(id.clone())),
                _ => None,
            }
        }
    })
}

/// The value of `field` of the record `via` points at, when the caller may read it in clear.
/// Into the model's owner field (`owner`) the masking of the source is not asked: the value is
/// stored, never shown to the caller (the owner field is masked the same way in the answer), so
/// leave an agent files for a linked employee is the employee's, as when a person files it.
fn copied(
    cx: &FillCtx<'_>,
    def: &ModelDef,
    via: &str,
    field: &str,
    f: &Fields,
    owner: bool,
    into: Option<&FieldDef>,
) -> R<Option<J>> {
    let Some(to) = def
        .fields
        .iter()
        .find(|x| x.name == via)
        .and_then(|x| x.kind.target())
    else {
        return Ok(None);
    };
    let Some(target) = (cx.look)(to) else {
        return Ok(None);
    };
    let Some(src) = target.fields.iter().find(|x| x.name == field) else {
        return Ok(None);
    };
    let clear = if owner {
        cx.actor.holds(src.permission_group)
    } else {
        reads_clear(cx.actor, src)
    };
    if !cx.actor.holds(target.read_group) || !clear {
        return Ok(None);
    }
    let Some(J::String(id)) = f.get(via) else {
        return Ok(None);
    };
    let gate = Gate::new(cx.reads, cx.look, cx.actor);
    let mut rec = match cx.reads.get(target.name, id)? {
        Some(rec) if gate.visible(&target, &rec) => rec,
        // Not there or not visible: the ref check of the write says so in its own words.
        _ => return Ok(None),
    };
    if src.computed.is_some() {
        // The total a caller copies counts the children the caller may read, as its own read of
        // the record does.
        Computer::new(cx.reads, cx.look, false)
            .for_reader(cx.eng, cx.actor)
            .fill(&target, id, &mut rec);
    }
    // A record that says nothing of a currency of its own is filled as before: there is nothing
    // to compare with.
    let says_currency = |x: &FieldDef| {
        x.hints
            .as_ref()
            .is_some_and(|h| h.ui.currency_from.is_some())
            || def.fields.iter().any(|c| c.name == "currency")
    };
    if let Some(into) = into.filter(|x| x.kind == FieldKind::Money && says_currency(x))
        && src.kind == FieldKind::Money
        && rec.get(field).is_some_and(|v| !v.is_null())
    {
        let from = money_currency(cx, &target, src, &rec)?;
        let to = money_currency(cx, def, into, f)?;
        if from != to {
            if into.required {
                return Err(format!(
                    "{}.{}: the price to copy is in {from} and this record is in {to}; give the price in {to} (nothing was written)",
                    def.name, into.name
                ));
            }
            return Ok(None);
        }
    }
    Ok(rec.get(field).filter(|v| !v.is_null()).cloned())
}

/// Refuse a value of a `readonly` field: any non-null value on create (`stored` is `None`), a
/// changed one on update.
pub(crate) fn refuse_readonly(def: &ModelDef, given: &Fields, stored: Option<&Fields>) -> R<()> {
    for fd in def.fields.iter().filter(|f| f.is_readonly()) {
        let Some(v) = given.get(fd.name) else {
            continue;
        };
        let same = match stored {
            None => v.is_null(),
            Some(s) => s.get(fd.name) == Some(v) || (v.is_null() && is_unset(s.get(fd.name))),
        };
        if !same {
            return Err(readonly_refusal(def, fd.name));
        }
    }
    Ok(())
}

fn readonly_refusal(def: &ModelDef, field: &str) -> String {
    coded(
        code::READONLY_FIELD,
        &format!(
            "{}.{field} is set by the server and cannot be written",
            def.name
        ),
    )
}

/// Whether what a write sends for the governed field `fd` (D48) is a value to compare with the
/// stored one. A caller that does not read the field in clear is never compared, or the answer
/// would say whether a guess is right (D40): `false` where what it sent stands for the field as
/// it is (the agent's own token for it, or an empty value where it is shown the field masked),
/// which the writer then leaves out of what it writes; any other value is refused, the same way
/// whatever it is and whatever is stored. Such a caller moves the state by calling the action.
pub(crate) fn compare_governed(actor: &Actor, def: &ModelDef, fd: &FieldDef) -> R<bool> {
    if reads_clear(actor, fd) {
        return Ok(true);
    }
    // What an agent holds the group of and did not send in clear is a token or an empty value.
    if actor.agent
        && actor.holds(fd.permission_group)
        && !super::frozen::sent_clear(def.name, fd.name)
    {
        return Ok(false);
    }
    Err(format!(
        "{}.{} is not shown to you in clear, so a write cannot set it: leave it out, or send it \
         back as you were shown it; the model's actions change it",
        def.name, fd.name
    ))
}

/// Take out of `patch`, what an update or an upsert row sends, the computed, numbered and
/// read-only fields that the caller does not read in clear, `keys` (the ones the record was found
/// by) apart. Their values are never compared with what is stored: the answer would say whether a
/// guess is right (D40). A null or an empty text, and the token an agent was shown, stand for the
/// field as it is (a record sent back whole); any other value is refused, whatever it is.
pub(crate) fn leave_unread(
    actor: &Actor,
    def: &ModelDef,
    patch: &mut Fields,
    keys: &[&str],
) -> R<()> {
    for fd in &def.fields {
        if !(def.is_system_field(fd.name) || fd.is_readonly())
            || keys.contains(&fd.name)
            || reads_clear(actor, fd)
        {
            continue;
        }
        let Some(v) = patch.remove(fd.name) else {
            continue;
        };
        // What an agent holds the group of and did not send in clear is a token of its vault.
        let token = actor.agent
            && actor.holds(fd.permission_group)
            && !super::frozen::sent_clear(def.name, fd.name);
        if !token && !is_unset(Some(&v)) {
            return Err(match fd.is_readonly() {
                true => readonly_refusal(def, fd.name),
                false => system_error(def, fd.name),
            });
        }
    }
    Ok(())
}

fn num(v: &J) -> Option<f64> {
    match v {
        J::Number(n) => n.as_f64(),
        // Decimals are canonical text (D72): they compare as numbers.
        J::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// Numbers by value, texts as text. `wide`: the target is a typed model, whose dates and instants
/// reach years beyond 0001 to 9999, BC and `infinity`, so two of them compare by their order keys
/// (the text of a year with five digits sorts before the text of 2026).
fn ordering(a: &J, b: &J, wide: bool) -> Option<std::cmp::Ordering> {
    if wide && let (J::String(x), J::String(y)) = (a, b) {
        let key =
            |s: &str| obop_values::wide::instant_key(s).or_else(|| obop_values::wide::date_key(s));
        if let (Some(p), Some(q)) = (key(x), key(y)) {
            return Some(p.cmp(&q));
        }
    }
    if let (Some(x), Some(y)) = (num(a), num(b)) {
        return x.partial_cmp(&y);
    }
    match (a, b) {
        (J::String(x), J::String(y)) => Some(x.cmp(y)),
        _ => None,
    }
}

fn equal(a: Option<&J>, b: &J, wide: bool) -> bool {
    match (a, b) {
        (None | Some(J::Null), J::Null | J::Bool(false)) => true,
        (Some(x), y) => {
            x == y
                || ((num(x).is_some() || wide)
                    && ordering(x, y, wide) == Some(std::cmp::Ordering::Equal))
        }
        _ => false,
    }
}

/// Whether `filter`, on a ref field of `def` that names a record of `target`, reads a value whose
/// data class hides it from agents: a field of the record named, or a `$field` of the record
/// written. A field of a group the agent lacks is not one: the filter holds such an agent as it
/// holds a person without that group.
fn reads_hidden(def: &ModelDef, target: &ModelDef, filter: &Filter) -> bool {
    let hidden = |m: &ModelDef, name: &str| {
        m.fields
            .iter()
            .any(|f| f.name == name && masked_for_agent(f))
    };
    filter.clauses.iter().any(|c| {
        hidden(target, &c.field) || matches!(&c.value, FilterValue::Field(own) if hidden(def, own))
    })
}

/// Check the `ref_filter` of every ref field the write sets: on create every set ref, on update
/// the refs that change or whose filter reads a field that changes. `after` is the record as it
/// will be stored. An agent's write is refused, whatever the values, where the filter reads one
/// whose class hides it (D40): else whether it is refused would say how that value compares with
/// what the agent chose. A person who approves the agent's proposal decides it, so the run of an
/// approved plan is checked as a person's write is.
pub(crate) fn check_ref_filters(
    cx: &FillCtx<'_>,
    def: &ModelDef,
    after: &Fields,
    changed: Option<&Fields>,
) -> R<()> {
    check_ref_filters_but(cx, def, after, changed, &[])
}

/// As [`check_ref_filters`], but a reference in `kept`, as `(model, id)`, is not held to its
/// filter (`Dispatcher::create_copy_checked`).
pub(crate) fn check_ref_filters_but(
    cx: &FillCtx<'_>,
    def: &ModelDef,
    after: &Fields,
    changed: Option<&Fields>,
    kept: &[(&str, &str)],
) -> R<()> {
    for fd in &def.fields {
        let Some(rf) = fd.hints.as_ref().and_then(|h| h.ref_filter.as_ref()) else {
            continue;
        };
        let Some(J::String(id)) = after.get(fd.name) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        if let Some(ch) = changed
            && !ch.contains_key(fd.name)
            && !rf.self_fields().iter().any(|s| ch.contains_key(*s))
        {
            continue;
        }
        let Some(to) = fd.kind.target() else { continue };
        if kept.iter().any(|(m, i)| *m == to && *i == id.as_str()) {
            continue;
        }
        let Some(target) = (cx.look)(to) else {
            continue;
        };
        let approved = || obop_storage::ctx::current().is_some_and(|c| c.via.approver.is_some());
        if cx.actor.agent && reads_hidden(def, &target, rf) && !approved() {
            return Err(coded(
                code::REF_NOT_ALLOWED,
                &format!("{}.{}: {}", def.name, fd.name, crate::remask::ASK_A_PERSON),
            ));
        }
        let Some(mut rec) = cx.reads.get(to, id)? else {
            // The ref check of the write reports a record that is not there.
            continue;
        };
        if rf.clauses.iter().any(|c| {
            target
                .fields
                .iter()
                .any(|f| f.name == c.field && f.computed.is_some())
        }) {
            // Q198 (the owner's ruling of 2026-12-02): while Decision 8 is on, a reference filter
            // counts only the children the caller may see; off, it counts every child.
            Computer::new(cx.reads, cx.look, false)
                .for_reader(cx.eng, cx.actor)
                .fill(&target, id, &mut rec);
        }
        let wide = target.ext.typed.is_some();
        let holds = rf.clauses.iter().all(|c| {
            let want = match &c.value {
                FilterValue::Null => J::Null,
                FilterValue::Bool(b) => J::from(*b),
                FilterValue::Int(n) => J::from(*n),
                FilterValue::Text(t) => J::from(t.clone()),
                FilterValue::Field(f) => after.get(f.as_str()).cloned().unwrap_or(J::Null),
                FilterValue::User => J::from(cx.actor.id.clone()),
                FilterValue::Today(n) => J::from(add_days(cx.today, *n)),
            };
            let have = rec.get(c.field.as_str());
            match c.op {
                CmpOp::Eq => equal(have, &want, wide),
                CmpOp::Ne => !equal(have, &want, wide),
                op => {
                    let Some(o) = have.and_then(|h| ordering(h, &want, wide)) else {
                        return false;
                    };
                    match op {
                        CmpOp::Lt => o.is_lt(),
                        CmpOp::Le => o.is_le(),
                        CmpOp::Gt => o.is_gt(),
                        _ => o.is_ge(),
                    }
                }
            }
        });
        if !holds {
            return Err(coded(
                code::REF_NOT_ALLOWED,
                &format!(
                    "{}.{}: the {to} {id} cannot be picked here; it must satisfy {}",
                    def.name, fd.name, rf.source
                ),
            ));
        }
    }
    Ok(())
}

/// The `needs` fields an action's input carries (D95): the values to write in the same unit
/// before the assertions. A key of the input that the action does not need is ignored, as before.
pub(crate) fn needs_of(cmd: &CommandDef, input: &crate::Value) -> Fields {
    let mut out = Fields::new();
    let (Some(ui), crate::Value::Map(m)) = (&cmd.ui, input) else {
        return out;
    };
    for n in &ui.needs {
        if let Some(v) = m.get(n.as_str()) {
            out.insert(n.clone(), v.to_json());
        }
    }
    out
}

/// The first `needs` field that is still empty on `rec` once the input is applied.
pub(crate) fn need_missing<'a>(cmd: &'a CommandDef, rec: &Fields) -> Option<&'a str> {
    cmd.ui
        .as_ref()?
        .needs
        .iter()
        .find(|n| is_unset(rec.get(n.as_str())))
        .map(String::as_str)
}

/// The refusal of `need_missing`.
pub(crate) fn need_message(def: &ModelDef, cmd: &CommandDef, field: &str) -> String {
    format!(
        "{}.{} needs {field}: give it in the input of the action (or set it on the record first)",
        def.name, cmd.name
    )
}

/// `not_by`: the person named in the field may not run the action (D95).
pub(crate) fn not_by(def: &ModelDef, cmd: &CommandDef, rec: &Fields, actor_id: &str) -> R<()> {
    let Some(f) = cmd.ui.as_ref().and_then(|u| u.not_by.as_deref()) else {
        return Ok(());
    };
    if !actor_id.is_empty() && rec.get(f).and_then(J::as_str) == Some(actor_id) {
        return Err(coded(
            code::DENIED,
            &format!(
                "{}.{} cannot be done by the person in {f}; someone else must do it",
                def.name, cmd.name
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_added_across_months_and_leap_years() {
        assert_eq!(add_days("2026-11-15", 0), "2026-11-15");
        assert_eq!(add_days("2026-11-15", 30), "2026-12-15");
        assert_eq!(add_days("2028-02-28", 1), "2028-02-29");
        assert_eq!(add_days("2027-12-31", 1), "2028-01-01");
        assert_eq!(add_days("2026-01-31", 365), "2027-01-31");
    }

    #[test]
    fn numbers_and_decimals_compare_as_numbers() {
        assert_eq!(
            ordering(&J::from("10.50"), &J::from("9.00"), false),
            Some(std::cmp::Ordering::Greater)
        );
        assert_eq!(
            ordering(&J::from("2026-01-02"), &J::from("2026-01-10"), false),
            Some(std::cmp::Ordering::Less)
        );
        assert!(equal(Some(&J::from(true)), &J::from(true), false));
        assert!(equal(None, &J::from(false), false));
        assert!(!equal(Some(&J::from("a")), &J::from("b"), false));
    }

    #[test]
    fn wide_dates_compare_by_their_keys_on_a_typed_target() {
        use std::cmp::Ordering::{Greater, Less};
        let (today, far, bc) = (
            J::from("2026-12-05"),
            J::from("10000-01-01"),
            J::from("4714-11-24 BC"),
        );
        assert_eq!(ordering(&far, &today, true), Some(Greater));
        assert_eq!(ordering(&bc, &today, true), Some(Less));
        assert_eq!(ordering(&J::from("infinity"), &far, true), Some(Greater));
        assert_eq!(ordering(&J::from("-infinity"), &bc, true), Some(Less));
        assert_eq!(
            ordering(&J::from("infinity"), &J::from("infinity"), true),
            Some(std::cmp::Ordering::Equal)
        );
        // The text order of the same values is wrong, which is why the plain kinds keep it.
        assert_eq!(ordering(&far, &today, false), Some(Less));
        assert!(equal(Some(&far), &far, true));
    }
}
