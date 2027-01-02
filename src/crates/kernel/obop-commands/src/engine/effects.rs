//! Running an action (D48, D56): the checks of the transition, its assertions, the new state,
//! the sequence numbers it assigns and its effects, all in one unit of work.
//!
//! Effects run with the caller's permissions and never more: creating or changing a record of
//! another model needs that model's write group, a `set_state` effect needs the group of the
//! action it starts and goes through that action's own checks, assertions and effects, and every
//! record involved must be visible to the caller under the row-level rules. A `set_state` effect
//! therefore cannot do what the caller could not have done by pressing that button.
//!
//! An effect writes a record the way the generated `create` and `update` do, so it reaches only a
//! model that has them. A model whose commands are hand-registered (the branding, the single
//! sign-on provider, the settings, the logs) is changed by its own commands alone, with their
//! guards and their audit: an effect on it is refused when it runs, and the install gate refuses
//! it before.
//!
//! An effect runs none of the guards or wrappers that a module puts on a command, not even those
//! of the action that a `set_state` effect starts. A module whose rules on a model no effect may
//! pass by says so (`Dispatcher::refuse_effects`), and that model is then refused in the same two
//! places. Rules that a module adds without saying so are not run for an effect.

use super::access::{Gate, creator_blocked};
use super::computed::Computer;
use super::crud::{check_effect_fields, default_governed, own_default};
use super::hints::reads_clear;
use super::seq;
use super::unit::{R, Reads, Unit};
use super::{Actor, Engine, civil};
use crate::errors;
use crate::kinds::{self, Path};
use crate::locale;
use obop_registry::rules::{MAX_EFFECT_DEPTH, MAX_EFFECT_RECORDS};
use obop_registry::{
    Assertion, CommandDef, Effect, EffectKind, FieldKind, Lit, Locator, ModelDef, Src, Target, expr,
};
use obop_storage::Fields;
use obop_values::Instant;
use serde_json::Value as J;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// The first required field of `def` missing in `rec`. A JSON null counts as missing, except in
/// a `json` field, where it is a value of its own (OR-47, 2026-12-04); an absent key is missing
/// in every kind.
pub(crate) fn required_missing(def: &ModelDef, rec: &Fields) -> Option<&'static str> {
    def.fields
        .iter()
        .find(|f| {
            f.required
                && f.computed.is_none()
                && match rec.get(f.name) {
                    None => true,
                    Some(serde_json::Value::Null) => !f.kind.keeps_json_null(),
                    Some(_) => false,
                }
        })
        .map(|f| f.name)
}

/// The checks every action makes before it runs: the record is in the `from` state and every
/// required field is set.
pub(crate) fn precheck(def: &ModelDef, rec: &Fields, cmd: &CommandDef, actor: &Actor) -> R<()> {
    let Some(t) = cmd.transition else {
        return Ok(());
    };
    if let Some(from) = t.from {
        let cur = rec.get(t.field).and_then(J::as_str);
        if cur != Some(from) {
            // A state the caller is not shown in clear is not named, nor the one asked (D40).
            let fd = def.fields.iter().find(|f| f.name == t.field);
            if !fd.is_some_and(|f| reads_clear(actor, f)) {
                return Err(format!(
                    "{}.{} cannot run on this record: {} is not in a state it starts from",
                    def.name, cmd.name, t.field
                ));
            }
            return Err(format!(
                "{} must be {from} to do this, it is {}",
                t.field,
                match cur {
                    Some(s) => format!("{s:?}"),
                    None => "empty".into(),
                }
            ));
        }
    }
    if let Some(name) = required_missing(def, rec) {
        return Err(format!(
            "{}.{name} is required and must be set before {} can change to {:?}",
            def.name, t.field, t.to
        ));
    }
    Ok(())
}

pub(crate) fn lookup_fn(eng: &Engine) -> impl Fn(&str) -> Option<Arc<ModelDef>> + '_ {
    move |n| eng.def(n)
}

fn lit(l: &Lit) -> J {
    match l {
        Lit::Null => J::Null,
        Lit::Bool(b) => J::from(*b),
        Lit::Int(n) => J::from(*n),
        Lit::Text(t) => J::from(t.clone()),
    }
}

struct Vars<'a> {
    me: &'a Fields,
    me_id: &'a str,
    line: Option<(&'a str, &'a Fields)>,
    created: &'a HashMap<String, String>,
    now: i64,
    /// The same instant in microseconds, for a datetime field.
    now_us: i64,
    /// Today's date in the platform zone (D72).
    today: &'a str,
    actor: &'a Actor,
}

impl Vars<'_> {
    /// The value for field `field` of `def`: `$now` is the instant to the microsecond for a
    /// datetime field, and a decimal or instant copied from another field is written in the
    /// canonical form of the field it goes into (a decimal of another scale is padded).
    fn value_for(&self, s: &Src, def: &ModelDef, field: &str) -> R<J> {
        let kind = def.fields.iter().find(|f| f.name == field).map(|f| &f.kind);
        let v = match (s, kind) {
            (Src::Now, Some(FieldKind::Datetime)) => {
                Instant::from_micros(self.now_us).map_or(J::Null, |i| J::from(i.canonical()))
            }
            _ => self.value(s)?,
        };
        // A whole-number constant (`rate = 0`) into a decimal is that decimal's text: the gate
        // accepts it, and a JSON number is never a decimal.
        let v = match (&v, kind) {
            (J::Number(n), Some(FieldKind::Decimal { .. })) if n.is_i64() => J::from(n.to_string()),
            _ => v,
        };
        if matches!(kind, Some(FieldKind::Decimal { .. } | FieldKind::Datetime)) && v.is_string() {
            let mut one = Fields::new();
            one.insert(field.to_string(), v);
            kinds::canonicalise(def, &mut one, Path::Write)?;
            return Ok(one.remove(field).unwrap_or(J::Null));
        }
        Ok(v)
    }

    fn value(&self, s: &Src) -> R<J> {
        Ok(match s {
            Src::Const(l) => lit(l),
            Src::SelfField(f) => self.me.get(f).cloned().unwrap_or(J::Null),
            Src::SelfId => J::from(self.me_id),
            Src::Line(f) => self
                .line
                .map_or(J::Null, |(_, l)| l.get(f).cloned().unwrap_or(J::Null)),
            Src::LineId => self.line.map_or(J::Null, |(id, _)| J::from(id)),
            Src::Created(n) => match self.created.get(n) {
                Some(id) => J::from(id.clone()),
                None => return Err(format!("no record named {n} was created yet")),
            },
            Src::Now => J::from(civil(self.now).rfc3339()),
            Src::Today => J::from(self.today.to_string()),
            Src::Caller => J::from(self.actor.caller.clone()),
        })
    }

    fn int(&self, s: &Src) -> R<i64> {
        match self.value(s)? {
            J::Number(n) => n
                .as_i64()
                .ok_or_else(|| "the amount is not a whole number".into()),
            J::Null => Ok(0),
            _ => Err("the amount is not a number".into()),
        }
    }
}

fn is_empty(v: &J) -> bool {
    matches!(v, J::Null) || matches!(v, J::String(s) if s.is_empty())
}

struct Runner<'e> {
    eng: &'e Engine,
    actor: &'e Actor,
    now: i64,
    now_us: i64,
    /// Today's date on the wall clock of the platform zone.
    today: String,
    /// The module of the action the caller named: what its effects may write depends on it
    /// (`sign::effect_may_write_from`).
    origin: String,
}

/// Run the action `cmd` of `def` on record `id` inside `unit`. `depth` is 0 for the action the
/// caller named and grows with every `set_state` effect. `stamped` is the instant the dispatcher
/// stamped into the call (D88 Decision 7); a handler called outside it reads the engine clock once
/// for its unit. The assertions' `now()`, `$now`, `$today` and the sequences all read that one
/// instant.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_action(
    eng: &Engine,
    actor: &Actor,
    unit: &mut Unit<'_>,
    def: &Arc<ModelDef>,
    cmd: &CommandDef,
    id: &str,
    depth: usize,
    stamped: Option<i64>,
) -> R<Fields> {
    let (now, now_us) = match stamped {
        Some(us) => (us.div_euclid(1_000_000), us),
        None => (eng.now(), eng.now_micros()),
    };
    let today =
        Instant::from_micros(now_us).map_or_else(|| civil(now).date(), |at| eng.zones().today(at));
    let r = Runner {
        eng,
        actor,
        now,
        now_us,
        today,
        origin: eng
            .models
            .read()
            .unwrap()
            .get(def.name)
            .map(|m| m.module.clone())
            .unwrap_or_default(),
    };
    r.action(unit, def, cmd, id, depth)
}

impl Runner<'_> {
    fn look(&self, n: &str) -> Option<Arc<ModelDef>> {
        self.eng.def(n)
    }

    fn action(
        &self,
        unit: &mut Unit<'_>,
        def: &Arc<ModelDef>,
        cmd: &CommandDef,
        id: &str,
        depth: usize,
    ) -> R<Fields> {
        let Some(t) = cmd.transition else {
            return Err(format!(
                "{}.{} is not a state transition",
                def.name, cmd.name
            ));
        };
        if depth > MAX_EFFECT_DEPTH {
            return Err("actions started by effects are nested too deeply".into());
        }
        // An action started by an effect writes the record the way the generated `update` does,
        // so it reaches only a model that has it. The action the caller named runs for the model
        // it was registered for, and needs no such check.
        if depth > 0 {
            self.writable(def)?;
        }
        if !self.actor.holds(cmd.permission_group) {
            return Err(format!(
                "{}.{} needs the {} group",
                def.name, cmd.name, cmd.permission_group
            ));
        }
        let look = |n: &str| self.look(n);
        let rec = Gate::new(&*unit, &look, self.actor).load(def, id)?;
        // The dispatcher's guard has made these checks for the action the caller named (or, for
        // an implicit transition, for the update as a whole); actions started by effects make
        // them here.
        if depth > 0 {
            precheck(def, &rec, cmd, self.actor)?;
            if let Some(n) = super::hints::need_missing(cmd, &rec) {
                return Err(super::hints::need_message(def, cmd, n));
            }
        }
        // Whoever the record names in `not_by` may not run the action, at any depth (D95).
        super::hints::not_by(def, cmd, &rec, &self.actor.id)?;
        // Assertions look at the record as it is now, children included. Every one is asked, and
        // the refusal names all that fail (Q17), so the caller can fix them in one go.
        if !cmd.asserts.is_empty() {
            let c = Computer::new(&*unit, &look, false)
                .totals(self.eng.pushdown.child_totals())
                .clock(self.now_us, &self.today);
            let mut failed: Vec<String> = Vec::new();
            for a in &cmd.asserts {
                match c.evaluate(def, id, &rec, &a.expr) {
                    Ok(expr::V::Bool(true)) => {}
                    Ok(_) => failed.push(self.refusal(def, cmd, a)),
                    // A refusal of the store is the store's error, not a reason about the record
                    // (D74): it goes up unchanged, so it is recognised as one.
                    Err(e) if obop_storage::fault::Fault::is_transient(&e) => return Err(e),
                    // An assertion that cannot be evaluated after another one failed most often
                    // reads what that one asks for: only the first failure is named then.
                    Err(e) if failed.is_empty() => {
                        failed.push(format!("{} ({e})", self.refusal(def, cmd, a)));
                    }
                    Err(_) => {}
                }
            }
            match failed.len() {
                0 => {}
                1 => return Err(failed.remove(0)),
                _ => return Err(locale::note_joined(&failed)),
            }
        }
        // The new state and the numbers this action assigns.
        let mut after = rec.clone();
        after.insert(t.field.to_string(), J::from(t.to));
        seq::assign(unit, def, &mut after, Some(cmd.name), self.now)?;
        let patch: Fields = after
            .iter()
            .filter(|(k, v)| rec.get(*k) != Some(*v))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        // The ticket of this action on this record: a frozen record may leave by it along an
        // `exit_to` edge (D77).
        unit.ticket(def.name, id, cmd.name);
        unit.merge(def.name, id, patch.clone())?;
        // Effects, in order.
        let mut created: HashMap<String, String> = HashMap::new();
        for (i, e) in cmd.effects.iter().enumerate() {
            self.effect(unit, def, id, e, &mut created, depth)
                .map_err(|m| {
                    if obop_storage::fault::Fault::is_transient(&m) {
                        return m;
                    }
                    errors::wrap(
                        &format!(
                            "{}.{}: effect {} ({}) failed, nothing was changed",
                            def.name,
                            cmd.name,
                            i + 1,
                            e.kind_name()
                        ),
                        &m,
                    )
                })?;
        }
        Ok(patch)
    }

    /// The text of the refusal when assertion `a` of `def.cmd` does not hold. A request that
    /// asked for a language (REST: `?lang=`, the `obop_lang` cookie, `Accept-Language`) gets the
    /// message the package translated for that language, under the assertion's key; any other
    /// call, and a language without a message, gets the manifest's own. Either way the text has
    /// the pattern of the manifest's (`<message> (assertion <expression> failed)`). The refusal
    /// is noted for `errors::classify`, which names its `code` and `assert_key`.
    fn refusal(&self, def: &ModelDef, cmd: &CommandDef, a: &Assertion) -> String {
        let translated = locale::language()
            .zip(a.key.as_deref())
            .and_then(|(lang, key)| {
                let models = self.eng.models.read().unwrap();
                let meta = models.get(def.name)?;
                meta.translations
                    .assertion_message(def.name, cmd.name, key, lang)
                    .map(String::from)
            });
        let text = a.failure_in(translated.as_deref());
        locale::note_assertion(&text, a.key.as_deref());
        text
    }

    /// The record with its computed fields, as `$self` sees it.
    fn me(&self, unit: &Unit<'_>, def: &ModelDef, id: &str) -> R<Fields> {
        let look = |n: &str| self.look(n);
        let mut rec = Reads::get(unit, def.name, id)?
            .ok_or_else(|| crate::errors::no_record(def.name, id))?;
        Computer::new(unit, &look, false)
            .totals(self.eng.pushdown.child_totals())
            .fill(def, id, &mut rec);
        Ok(rec)
    }

    fn effect(
        &self,
        unit: &mut Unit<'_>,
        def: &Arc<ModelDef>,
        id: &str,
        e: &Effect,
        created: &mut HashMap<String, String>,
        depth: usize,
    ) -> R<()> {
        let me = self.me(unit, def, id)?;
        let look = |n: &str| self.look(n);
        if let Some(w) = &e.when {
            let v = Computer::new(&*unit, &look, false)
                .totals(self.eng.pushdown.child_totals())
                .evaluate(def, id, &me, w)?;
            if v != expr::V::Bool(true) {
                return Ok(());
            }
        }
        let Some(target) = self.look(e.model()) else {
            return Err(format!("model {} is not installed", e.model()));
        };
        // The rows of the loop: none for an effect without `for_each`.
        let mut line_def = None;
        let rows: Vec<Option<(String, Fields)>> = match &e.for_each {
            None => vec![None],
            Some(child) => {
                let (cm, via) = expr::resolve_child(def, child, e.for_each_via.as_deref(), &look)?;
                let mut rows = Reads::find(&*unit, cm.name, via, &J::from(id))?;
                if rows.len() > MAX_EFFECT_RECORDS {
                    return Err(format!(
                        "there are {} {} rows; at most {MAX_EFFECT_RECORDS} can be handled by one action",
                        rows.len(),
                        cm.name
                    ));
                }
                // Lines are copied as they are read: computed fields included.
                let c = Computer::new(&*unit, &look, true).totals(self.eng.pushdown.child_totals());
                c.fill_all(&cm, &mut rows);
                line_def = Some(cm);
                rows.into_iter().map(Some).collect()
            }
        };
        for row in rows {
            let line = row.as_ref().map(|(i, f)| (i.as_str(), f));
            // A created name refers to the record of this effect; inside a loop there is none.
            let vars = Vars {
                me: &me,
                me_id: id,
                line,
                created,
                now: self.now,
                now_us: self.now_us,
                today: &self.today,
                actor: self.actor,
            };
            match &e.kind {
                EffectKind::Create { map, name, .. } => {
                    let mut f = Fields::new();
                    for (k, s) in map {
                        let v = vars.value_for(s, &target, k)?;
                        // An empty ref is an unset ref.
                        let unset_ref = v.as_str() == Some("")
                            && target
                                .fields
                                .iter()
                                .any(|d| d.name == *k && d.kind.target().is_some());
                        if !v.is_null() && !unset_ref {
                            f.insert((*k).into(), v);
                        }
                    }
                    let new_id = self.create(unit, &target, f)?;
                    if let Some(n) = name {
                        created.insert(n.clone(), new_id);
                    }
                }
                EffectKind::Update { target: t, set, .. } => {
                    let ids = self.targets(unit, def, &me, id, &target, t)?;
                    let mut patch = Fields::new();
                    for (k, s) in set {
                        patch.insert((*k).into(), vars.value_for(s, &target, k)?);
                    }
                    // A `set` on the record itself is part of the action, which its own group
                    // already authorises; any other record needs the model's write group.
                    let own = *t == Target::This;
                    for tid in ids {
                        self.change_as(unit, &target, &tid, patch.clone(), own)?;
                    }
                }
                EffectKind::Adjust {
                    locator,
                    field,
                    subtract,
                    by,
                    create_missing,
                    min,
                    ..
                } => {
                    let amount = vars.int(by)?;
                    if amount == 0 {
                        continue;
                    }
                    let delta = if *subtract { -amount } else { amount };
                    // A refusal states the amounts only where the caller reads them, and what
                    // says which record they are of (D40).
                    let found_shown = match locator {
                        Locator::Ref(f) => self.reads(def, f),
                        Locator::Match(m) => m.iter().all(|(k, s)| {
                            self.reads(&target, k) && self.reads_source(s, def, line_def.as_deref())
                        }),
                    };
                    let stated = found_shown
                        && self.reads_source(by, def, line_def.as_deref())
                        && self.reads(&target, field);
                    let tid = match locator {
                        Locator::Ref(f) => match me.get(*f) {
                            Some(J::String(s)) if !s.is_empty() => Some(s.clone()),
                            _ => {
                                return Err(format!(
                                    "{}.{f} is empty, so there is nothing to adjust",
                                    def.name
                                ));
                            }
                        },
                        Locator::Match(m) => {
                            let mut want = Vec::new();
                            for (k, s) in m {
                                // `$null` in the package says the field is empty; an empty value
                                // from a field or a text is a mistake.
                                if matches!(s, Src::Const(Lit::Null)) {
                                    want.push((*k, J::Null));
                                    continue;
                                }
                                let v = vars.value_for(s, &target, k)?;
                                if is_empty(&v) {
                                    return Err(format!(
                                        "the value to match {}.{k} is empty",
                                        target.name
                                    ));
                                }
                                want.push((*k, v));
                            }
                            // The records are read by the first value there is (the install gate
                            // refuses a match of `$null` only).
                            let Some((k0, v0)) = want.iter().find(|(_, v)| !v.is_null()) else {
                                return Err(format!("the match of {} has no value", target.name));
                            };
                            let hits: Vec<_> = Reads::find(&*unit, target.name, k0, v0)?
                                .into_iter()
                                .filter(|(_, f)| {
                                    want.iter().all(|(k, v)| match v {
                                        J::Null => f.get(*k).is_none_or(is_empty),
                                        v => f.get(*k) == Some(v),
                                    })
                                })
                                .collect();
                            match hits.len() {
                                1 => Some(hits[0].0.clone()),
                                0 if *create_missing => {
                                    let mut f: Fields = want
                                        .iter()
                                        .filter(|(_, v)| !v.is_null())
                                        .map(|(k, v)| ((*k).to_string(), v.clone()))
                                        .collect();
                                    if let Some(floor) = min
                                        && delta < *floor
                                    {
                                        return Err(self.floor_error(
                                            &target,
                                            field,
                                            *floor,
                                            stated.then_some((0, delta)),
                                        ));
                                    }
                                    f.insert((*field).into(), J::from(delta));
                                    self.create(unit, &target, f)?;
                                    None
                                }
                                0 => {
                                    let sought = m.iter().zip(&want).map(|((k, s), (_, v))| {
                                        let shown = self.reads(&target, k)
                                            && self.reads_source(s, def, line_def.as_deref());
                                        match shown {
                                            true if v.is_null() => format!("no {k}"),
                                            true => format!("{k} = {v}"),
                                            false => format!("that {k}"),
                                        }
                                    });
                                    return Err(format!(
                                        "there is no {} with {}",
                                        target.name,
                                        sought.collect::<Vec<_>>().join(" and ")
                                    ));
                                }
                                n => {
                                    return Err(format!(
                                        "{n} records of {} match; it must be exactly one",
                                        target.name
                                    ));
                                }
                            }
                        }
                    };
                    if let Some(tid) = tid {
                        let cur = {
                            let g = Gate::new(&*unit, &look, self.actor);
                            let rec = g
                                .load(&target, &tid)
                                .map_err(|_| self.unavailable(&target))?;
                            match rec.get(*field) {
                                Some(J::Number(n)) => n.as_i64().unwrap_or(0),
                                _ => 0,
                            }
                        };
                        let new = cur
                            .checked_add(delta)
                            .ok_or_else(|| format!("{}.{field} would overflow", target.name))?;
                        if let Some(floor) = min
                            && new < *floor
                        {
                            let amounts = stated.then_some((cur, delta));
                            return Err(self.floor_error(&target, field, *floor, amounts));
                        }
                        let mut patch = Fields::new();
                        patch.insert((*field).into(), J::from(new));
                        self.change(unit, &target, &tid, patch)?;
                    }
                }
                EffectKind::SetState {
                    target: t, action, ..
                } => {
                    let ids = self.targets(unit, def, &me, id, &target, t)?;
                    let Some(next) = target.commands.iter().find(|c| c.name == *action) else {
                        return Err(format!("{} has no action {action}", target.name));
                    };
                    for tid in ids {
                        self.action(unit, &target, next, &tid, depth + 1)
                            .map_err(|m| {
                                errors::wrap(
                                    &format!("{}.{action} on the related record", target.name),
                                    &m,
                                )
                            })?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Whether the caller reads `field` of `def` in clear.
    fn reads(&self, def: &ModelDef, field: &str) -> bool {
        def.fields
            .iter()
            .find(|f| f.name == field)
            .is_none_or(|f| reads_clear(self.actor, f))
    }

    /// Whether the caller reads in clear the field that `s` takes its value from, of the record
    /// the action runs on (`def`) or of the row of its `for_each` (`line`).
    fn reads_source(&self, s: &Src, def: &ModelDef, line: Option<&ModelDef>) -> bool {
        match s {
            Src::SelfField(f) => self.reads(def, f),
            Src::Line(f) => line.is_some_and(|m| self.reads(m, f)),
            _ => true,
        }
    }

    /// The refusal of an adjustment below its floor; `amounts` is the value and the change, to a
    /// caller who reads both.
    fn floor_error(
        &self,
        target: &ModelDef,
        field: &str,
        floor: i64,
        amounts: Option<(i64, i64)>,
    ) -> String {
        match amounts {
            Some((cur, delta)) => format!(
                "{}.{field} would go to {}, below {floor} (it is {cur}, the change is {delta})",
                target.name,
                cur + delta
            ),
            None => format!("{}.{field} would go below {floor}", target.name),
        }
    }

    fn unavailable(&self, target: &ModelDef) -> String {
        format!("the related {} record is not available to you", target.name)
    }

    /// The ids an `update` or `set_state` effect affects.
    fn targets(
        &self,
        unit: &Unit<'_>,
        def: &ModelDef,
        me: &Fields,
        id: &str,
        target: &Arc<ModelDef>,
        t: &Target,
    ) -> R<Vec<String>> {
        match t {
            Target::Ref(f) => match me.get(*f) {
                Some(J::String(s)) if !s.is_empty() => Ok(vec![s.clone()]),
                _ => Ok(vec![]),
            },
            Target::This => Ok(vec![id.to_string()]),
            Target::Children(via) => {
                let via = match via {
                    Some(v) => (*v).to_string(),
                    None => target
                        .fields
                        .iter()
                        .find(|f| f.kind.target() == Some(def.name))
                        .map(|f| f.name.to_string())
                        .ok_or_else(|| format!("{} has no ref to {}", target.name, def.name))?,
                };
                let rows = Reads::find(unit, target.name, &via, &J::from(id))?;
                if rows.len() > MAX_EFFECT_RECORDS {
                    return Err(format!(
                        "there are {} related {} records; at most {MAX_EFFECT_RECORDS} can be handled by one action",
                        rows.len(),
                        target.name
                    ));
                }
                Ok(rows.into_iter().map(|(i, _)| i).collect())
            }
        }
    }

    /// An effect writes only a model that has the generated `create` and `update`.
    fn writable(&self, def: &ModelDef) -> R<()> {
        // A read-only model is written by its publisher only (D103, P2): an action of another
        // model reaches it for a caller who holds its write group by name, and for nobody else.
        if def.ext.read_only && !self.actor.may_write(def) {
            return Err(errors::coded(
                errors::code::DENIED,
                &format!(
                    "{} is read-only: its records are written by the module that owns them, so an action cannot write it for you",
                    def.name
                ),
            ));
        }
        if !crate::sign::effect_may_write_from(def.name, &self.origin) {
            return Err(format!(
                "{} is changed by the actions of its own module only, so an action of {} cannot write it",
                def.name, self.origin
            ));
        }
        if self.eng.effects_may_write(def.name) {
            return Ok(());
        }
        Err(format!(
            "{} is changed by its own commands only, so an action cannot write it",
            def.name
        ))
    }

    /// Create a record the way the generated `create` does, for the caller.
    fn create(&self, unit: &mut Unit<'_>, def: &Arc<ModelDef>, mut f: Fields) -> R<String> {
        self.writable(def)?;
        if !self.actor.holds(def.write_group) {
            return Err(format!(
                "creating a {} needs the {} group",
                def.name, def.write_group
            ));
        }
        let look = |n: &str| self.look(n);
        // A record an effect creates gets the defaults and fills of D95 like any other create.
        {
            let cx = super::hints::FillCtx {
                eng: self.eng,
                reads: &*unit,
                look: &look,
                actor: self.actor,
                today: &self.today,
            };
            super::hints::fill_in(&cx, def, &mut f)?;
        }
        kinds::canonicalise(def, &mut f, Path::Write)?;
        default_governed(def, &mut f);
        own_default(def, &mut f, self.actor);
        check_effect_fields(&*unit, &look, self.actor, def, &f, true, None)?;
        seq::assign(unit, def, &mut f, None, self.now)?;
        if let Some(why) = creator_blocked(&Gate::new(&*unit, &look, self.actor), def, &f) {
            return Err(why);
        }
        let id = unit.new_id(def)?;
        unit.insert(def.name, &id, f)?;
        Ok(id)
    }

    /// Change fields of a record the way the generated `update` does, for the caller.
    fn change(&self, unit: &mut Unit<'_>, def: &Arc<ModelDef>, id: &str, patch: Fields) -> R<()> {
        self.change_as(unit, def, id, patch, false)
    }

    /// `change`; `own` is a `set` effect on the record the action runs on (D95), which the
    /// action's group authorises, so the model's write group is not asked for. The kinds, the
    /// limits and the frozen checks still apply.
    fn change_as(
        &self,
        unit: &mut Unit<'_>,
        def: &Arc<ModelDef>,
        id: &str,
        mut patch: Fields,
        own: bool,
    ) -> R<()> {
        self.writable(def)?;
        if !own && !self.actor.holds(def.write_group) {
            return Err(format!(
                "changing a {} needs the {} group",
                def.name, def.write_group
            ));
        }
        let look = |n: &str| self.look(n);
        let cur = Gate::new(&*unit, &look, self.actor)
            .load(def, id)
            .map_err(|_| self.unavailable(def))?;
        kinds::canonicalise(def, &mut patch, Path::Write)?;
        check_effect_fields(&*unit, &look, self.actor, def, &patch, false, Some(&cur))?;
        let mut after = cur;
        after.extend(patch.clone());
        if let Some(why) = creator_blocked(&Gate::new(&*unit, &look, self.actor), def, &after) {
            return Err(why);
        }
        unit.merge(def.name, id, patch)
    }
}

/// Everything an action may start, directly or through `set_state` effects: the model, the
/// command, and what the caller needs. Used to decide, before anything runs, whether an agent
/// must propose the whole operation and which groups the caller and the approver must hold.
pub(crate) fn reachable(eng: &Engine, cmd: &CommandDef) -> Vec<(Arc<ModelDef>, CommandDef)> {
    let mut out: Vec<(Arc<ModelDef>, CommandDef)> = Vec::new();
    // Breadth first: an action is met first at the least depth it is reached at, so the limit
    // does not cut off what runs by a shorter way than another one. One met again is not walked
    // again, which also ends a cycle.
    let mut todo = VecDeque::from([(cmd.clone(), 0usize)]);
    while let Some((c, depth)) = todo.pop_front() {
        if depth > MAX_EFFECT_DEPTH {
            continue;
        }
        for e in &c.effects {
            if let EffectKind::SetState { model, action, .. } = &e.kind
                && let Some(t) = eng.def(model)
                && let Some(next) = t.commands.iter().find(|x| x.name == *action)
                && !out
                    .iter()
                    .any(|(m, x)| m.name == t.name && x.name == next.name)
            {
                out.push((t.clone(), next.clone()));
                todo.push_back((next.clone(), depth + 1));
            }
        }
    }
    out
}
