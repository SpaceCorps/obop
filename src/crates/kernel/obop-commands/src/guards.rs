//! Guards generated from the registry (D48, D49): the rules that need the principal or the
//! current record and so cannot live in a plain handler.
//!
//! - `create` and `update` of a model with governed fields: a governed field (the target of a
//!   declared transition) is set to its first option on create, and changed on update only as an
//!   implicit run of a declared transition, with that transition's group and approval, and what
//!   the actions it starts ask (`reached`). A caller not shown the field in clear (D40) does not
//!   move it through `update`: what it sends is never compared (`compare_governed`).
//! - A transition action: its `from` state and the model's required fields are checked on the
//!   record before it runs.
//! - `list` and `search`: a filter or order on a field the caller cannot read in clear is refused.
//! - `delete`: refused while another record refers to the one being deleted.

use crate::engine::access::Gate;
use crate::engine::crud::check_fields_against;
use crate::engine::effects::{lookup_fn, precheck, reachable, required_missing};
use crate::engine::hints::{compare_governed, reads_clear};
use crate::engine::unit::{Plain, Reads};
use crate::engine::{Actor, Engine};
use crate::query::{PathEnv, Query};
use crate::store::{Store, declared_fields, id_of};
use crate::{Dispatcher, Guard, Pre, Principal, PrincipalKind, Value, Verdict};
use obop_masking::mode_for;
use obop_registry::expr::{Expr, resolve_child};
use obop_registry::{CommandDef, Effect, EffectKind, Locator, ModelDef, Module, Src, Transition};
use obop_types::{DataClass, MaskMode};
use std::collections::BTreeMap;
use std::sync::Arc;

fn show(v: Option<&str>) -> String {
    v.map_or_else(|| "(empty)".into(), |s| format!("{s:?}"))
}

fn text_of(v: &Value) -> Option<&str> {
    match v {
        Value::Text(t) => Some(t),
        _ => None,
    }
}

pub(crate) fn create_guard(def: &ModelDef) -> Option<Guard> {
    let firsts: Vec<(&'static str, &'static str, obop_registry::FieldKind)> = def
        .governed_fields()
        .into_iter()
        .filter_map(|g| {
            let f = def.fields.iter().find(|f| f.name == g)?;
            Some((g, *f.kind.options().first()?, f.kind.clone()))
        })
        .collect();
    if firsts.is_empty() {
        return None;
    }
    let model = def.name;
    Some(Box::new(move |_, input| {
        let Value::Map(m) = input else {
            return Ok(Verdict::default());
        };
        let mut out = m.clone();
        let mut changed = false;
        for (field, first, kind) in &firsts {
            match m.get(*field) {
                None | Some(Value::Null) => {
                    out.insert((*field).into(), Value::text(first));
                    changed = true;
                }
                Some(Value::Text(t)) if t == first => {}
                Some(Value::Text(t)) if kind.options().contains(&t.as_str()) => {
                    return Err(format!(
                        "{model}.{field} starts as {first:?} when a record is created; it moves on through the model's actions"
                    ));
                }
                // Not an option at all: say what validation says everywhere else.
                Some(_) => return Err(format!("{model}.{field} must be {}", kind.describe())),
            }
        }
        Ok(Verdict {
            input: changed.then_some(Value::Map(out)),
            ..Verdict::default()
        })
    }))
}

/// Whether the action `cmd` of `def`, or one it starts, compares a value that the agent `p` is not
/// shown in clear: in an assertion or the condition of an effect (from the record or its
/// children), or by an `adjust` effect. Whether the action runs, and what it does, then says how
/// that value compares with one the agent chose, as often as it asks, so the agent proposes the
/// action and a person runs it (D40).
fn compares_hidden(eng: &Engine, p: &Principal, def: &Arc<ModelDef>, cmd: &CommandDef) -> bool {
    if p.kind != PrincipalKind::Agent {
        return false;
    }
    let actor = Actor::of(p);
    let look = lookup_fn(eng);
    let field = |m: &ModelDef, name: &str| m.fields.iter().find(|f| f.name == name).cloned();
    // Shown masked or not at all.
    let hidden =
        |m: &ModelDef, name: &str| field(m, name).is_some_and(|f| !reads_clear(&actor, &f));
    // Not shown at all, for its class or its group: not even whether it is set.
    let left_out = |m: &ModelDef, name: &str| {
        field(m, name).is_some_and(|f| {
            let class = f.class.unwrap_or(DataClass::Secret);
            !actor.holds(f.permission_group)
                || mode_for(p.kind, class, f.personal_data) == MaskMode::Deny
        })
    };
    // `is_set` of a masked field says no more than a read does: a null is shown as a null.
    let tells = |m: &ModelDef, x: &Expr| {
        x.values_read().iter().any(|f| hidden(m, f)) || x.fields().iter().any(|f| left_out(m, f))
    };
    // An `adjust` compares the value it changes (a floor, a limit, the overflow) with the amount,
    // and a `match` the record it looks for.
    let adjusts = |d: &ModelDef, e: &Effect| {
        let EffectKind::Adjust {
            model,
            locator,
            field,
            by,
            min,
            ..
        } = &e.kind
        else {
            return false;
        };
        let Some(target) = eng.def(model) else {
            return false;
        };
        let line = e.for_each.as_deref().and_then(|child| {
            resolve_child(d, child, e.for_each_via.as_deref(), &look)
                .ok()
                .map(|(m, _)| m)
        });
        let source = |s: &Src| match s {
            Src::SelfField(f) => hidden(d, f),
            Src::Line(f) => line.as_ref().is_some_and(|m| hidden(m, f)),
            _ => false,
        };
        let matched = match locator {
            Locator::Match(m) => m.iter().any(|(k, s)| hidden(&target, k) || source(s)),
            // With a floor, whether it holds says which record the hidden reference names.
            Locator::Ref(f) => min.is_some() && hidden(d, f),
        };
        matched || hidden(&target, field) || source(by)
    };
    let mut all = vec![(def.clone(), cmd.clone())];
    all.extend(reachable(eng, cmd));
    all.iter().any(|(d, c)| {
        let conditions = c.effects.iter().filter_map(|e| e.when.as_deref());
        let mut conditions = c.asserts.iter().map(|a| &*a.expr).chain(conditions);
        conditions.any(|x| {
            tells(d, x)
                || x.aggregates().iter().any(|a| {
                    let child = resolve_child(d, a.child, a.via, &look);
                    child.is_ok_and(|(m, _)| {
                        a.field.is_some_and(|f| hidden(&m, f))
                            || a.filter.is_some_and(|w| tells(&m, w))
                    })
                })
        }) || c.effects.iter().any(|e| adjusts(d, e))
    })
}

struct T {
    command: &'static str,
    group: &'static str,
    approval: bool,
    t: Transition,
}

fn update_guard(def: &ModelDef, eng: &Engine) -> Option<Guard> {
    let governed = def.governed_fields();
    // A module may add guards that inspect the stored row (e.g. invoice currency).
    // Always check visibility before those, even on an ordinary edit with no move.
    let restricted = def.access.as_ref().is_some_and(|a| !a.is_empty());
    if governed.is_empty() && !restricted {
        return None;
    }
    let (def, eng) = (def.clone(), eng.clone());
    let trans: Vec<T> = def
        .transitions()
        .map(|(c, t)| T {
            command: c.name,
            group: c.permission_group,
            approval: c.needs_approval,
            t,
        })
        .collect();
    Some(Box::new(move |p, input| {
        let Value::Map(sent) = input else {
            return Ok(Verdict::default());
        };
        let moves = governed.iter().any(|g| sent.contains_key(*g));
        if !moves && !restricted {
            return Ok(Verdict::default());
        }
        let id = id_of(input)?;
        let actor = Actor::of(p);
        let look = lookup_fn(&eng);
        let reads = Plain(eng.backend());
        let current = Gate::new(&reads, &look, &actor).load(&def, &id)?;
        if !moves {
            return Ok(Verdict::default());
        }
        let mut verdict = Verdict::default();
        // A governed field the caller is not shown in clear is not compared (D40): refused, or
        // taken out of the input so that nothing later compares or writes it.
        let mut m = sent.clone();
        for field in &governed {
            let fd = def.fields.iter().find(|f| f.name == *field);
            let fd = fd.expect("governed fields are declared");
            if m.contains_key(*field) && !compare_governed(&actor, &def, fd)? {
                m.remove(*field);
            }
        }
        let kept = Value::Map(m.clone());
        let input = &kept;
        if m.len() != sent.len() {
            verdict.input = Some(kept.clone());
        }
        let wanted: Vec<(&'static str, &Value)> = governed
            .iter()
            .filter_map(|g| m.get(*g).map(|v| (*g, v)))
            .collect();
        let mut moved = Vec::new();
        for (field, new) in wanted {
            let cur = current
                .get(field)
                .map(Value::from_json)
                .unwrap_or(Value::Null);
            if &cur == new {
                continue; // not a change, so not a transition
            }
            let kind = &def
                .fields
                .iter()
                .find(|f| f.name == field)
                .expect("governed fields are declared")
                .kind;
            let to = match new {
                Value::Text(t) if kind.options().contains(&t.as_str()) => t.as_str(),
                _ => return Err(format!("{}.{field} must be {}", def.name, kind.describe())),
            };
            let cur_s = text_of(&cur);
            let leaves_here =
                |x: &&T| x.t.field == field && x.t.from.is_none_or(|f| Some(f) == cur_s);
            let mut cands: Vec<&T> = trans
                .iter()
                .filter(leaves_here)
                .filter(|x| x.t.to == to)
                .collect();
            // A transition that names the current state beats one that works from any state.
            cands.sort_by_key(|x| x.t.from.is_none());
            if cands.is_empty() {
                let mut targets: Vec<&str> = trans
                    .iter()
                    .filter(leaves_here)
                    .map(|x| x.t.to)
                    .filter(|t| Some(*t) != cur_s)
                    .collect();
                targets.dedup();
                let here = show(cur_s);
                return Err(if targets.is_empty() {
                    format!(
                        "{}.{field} cannot change from {here} to {to:?}: no transition leaves {here}",
                        def.name
                    )
                } else {
                    format!(
                        "{}.{field} cannot change from {here} to {to:?}; from {here} it can only go to: {}",
                        def.name,
                        targets.join(", ")
                    )
                });
            }
            let Some(chosen) = cands.iter().find(|x| p.allows(x.group)) else {
                let x = cands[0];
                return Err(format!(
                    "{}.{field}: moving from {} to {to:?} is the {} action, which needs the {} group",
                    def.name,
                    show(cur_s),
                    x.command,
                    x.group
                ));
            };
            verdict.requires.push(chosen.group);
            verdict.approval |= chosen.approval;
            if let Some(d) = eng.def(def.name)
                && let Some(cmd) = d.commands.iter().find(|c| c.name == chosen.command)
            {
                // The move asks for what a call of the action asks. What the caller lacks of
                // the groups is left to the run, which refuses only what it does run, so a
                // person's own update is not held to an effect whose condition is false.
                reached(&eng, p, &d, cmd, &mut verdict);
            }
            // The fields the action needs (D95) that came with the update go to the action,
            // which writes them in its own unit: one call is enough for an agent.
            let mut step = std::collections::BTreeMap::new();
            step.insert("id".to_string(), Value::text(&id));
            if let Some(cmd) = def.commands.iter().find(|c| c.name == chosen.command)
                && let Some(ui) = &cmd.ui
            {
                for n in &ui.needs {
                    if let Some(v) = m.get(n.as_str()) {
                        step.insert(n.clone(), v.clone());
                    }
                }
            }
            verdict.pre.push(Pre {
                command: format!("{}.{}", def.name, chosen.command),
                input: Value::Map(step),
                field,
            });
            moved.push((field, to.to_string()));
        }
        if let Some((field, to)) = moved.first() {
            let mut merged = current.clone();
            for (k, v) in &m {
                if k != "id" {
                    merged.insert(k.clone(), v.to_json());
                }
            }
            if let Some(name) = required_missing(&def, &merged) {
                return Err(format!(
                    "{}.{name} is required and must be set before {field} can change to {to:?}",
                    def.name
                ));
            }
            // The actions run before the update does, so everything the update would refuse
            // is refused now, before any of them has written.
            let mut given: serde_json::Map<String, serde_json::Value> =
                declared_fields(&def, input)?
                    .into_iter()
                    .map(|(k, v)| (k, v.to_json()))
                    .collect();
            crate::kinds::canonicalise(&def, &mut given, crate::kinds::Path::Write)?;
            check_fields_against(&reads, &look, &actor, &def, &given, false, Some(&current))?;
        }
        Ok(verdict)
    }))
}

/// What the action `cmd` of `def` asks beyond its own group and approval, from its effects and
/// from the actions they start at any depth (D56): the write groups of the records they write,
/// the groups of those actions, and an approval when one of them needs it or compares a value an
/// agent is not shown (D40). All of it is added to `verdict`, so that whoever approves an agent's
/// call holds the groups too, whether the action is called by its name or implied by an `update`
/// (D48). Answers the first of the groups that `p` lacks, in words.
fn reached(
    eng: &Engine,
    p: &Principal,
    def: &Arc<ModelDef>,
    cmd: &CommandDef,
    verdict: &mut Verdict,
) -> Option<String> {
    let mut lacks = None;
    let mut all = vec![(def.clone(), cmd.clone())];
    all.extend(reachable(eng, cmd));
    for (d, c) in &all {
        for e in &c.effects {
            let Some(t) = eng.def(e.model()) else {
                continue;
            };
            // A `set` on the record itself (D95) is part of the action: its own group
            // authorises it, so the model's write group is not asked for.
            let own = matches!(
                e.kind,
                EffectKind::Update {
                    target: obop_registry::Target::This,
                    ..
                }
            );
            if !own
                && matches!(
                    e.kind,
                    EffectKind::Create { .. }
                        | EffectKind::Update { .. }
                        | EffectKind::Adjust { .. }
                )
            {
                if !p.allows(t.write_group) {
                    lacks.get_or_insert_with(|| {
                        format!(
                            "{}.{} also changes {} records, which needs the {} group",
                            d.name, c.name, t.name, t.write_group
                        )
                    });
                }
                verdict.requires.push(t.write_group);
                // A read-only model (D103, P2) is written by a direct holder of its write
                // group only: the administrator holds it through `platform.admin`, not by
                // name. Asked here, so the action is refused before anything runs, and kept
                // in the verdict, so the person who approves an agent's call is asked too.
                if t.ext.read_only {
                    if !p.holds_directly(t.write_group) {
                        lacks.get_or_insert_with(|| {
                            crate::errors::coded(
                                crate::errors::code::DENIED,
                                &format!(
                                    "{}.{} also changes {} records, and {} is read-only: its records are written by the module that owns them, not by hand ({} is not held by name)",
                                    d.name, c.name, t.name, t.name, t.write_group
                                ),
                            )
                        });
                    }
                    verdict.requires_direct.push((t.name, t.write_group));
                }
            }
        }
    }
    verdict.approval |= compares_hidden(eng, p, def, cmd);
    for (d, c) in all.iter().skip(1) {
        if !p.allows(c.permission_group) {
            lacks.get_or_insert_with(|| {
                format!(
                    "{}.{} also runs {}.{}, which needs the {} group",
                    def.name, cmd.name, d.name, c.name, c.permission_group
                )
            });
        }
        verdict.requires.push(c.permission_group);
        verdict.approval |= c.needs_approval;
    }
    lacks
}

/// Checks before a transition action runs: the record exists (and is visible to the caller), it
/// is in the `from` state, every required field is set, and the caller may do everything the
/// action's effects do (D56): the groups of the records it writes and of the actions it starts.
/// If any of those actions needs approval, so does this one for an agent, and the approver must
/// hold their groups too.
fn action_guard(def: &ModelDef, eng: &Engine, command: &'static str) -> Guard {
    let (def, eng) = (def.clone(), eng.clone());
    Box::new(move |p, input| {
        let id = id_of(input)?;
        let actor = Actor::of(p);
        let look = lookup_fn(&eng);
        let reads = Plain(eng.backend());
        let mut rec = Gate::new(&reads, &look, &actor).load(&def, &id)?;
        let cmd = def
            .commands
            .iter()
            .find(|c| c.name == command)
            .ok_or_else(|| format!("{}.{command} is not declared", def.name))?;
        // The fields the action needs may come with its input (D95): the checks see them.
        rec.extend(crate::engine::hints::needs_of(cmd, input));
        precheck(&def, &rec, cmd, &actor)?;
        if let Some(n) = crate::engine::hints::need_missing(cmd, &rec) {
            return Err(crate::engine::hints::need_message(&def, cmd, n));
        }
        crate::engine::hints::not_by(&def, cmd, &rec, &actor.id)?;
        let mut verdict = Verdict::default();
        let def = eng
            .def(def.name)
            .ok_or_else(|| format!("no model {}", def.name))?;
        if let Some(why) = reached(&eng, p, &def, cmd, &mut verdict) {
            return Err(why);
        }
        Ok(verdict)
    })
}

/// `list` and `search`: refuse a filter or order on a field the caller cannot read in clear
/// (masked, withheld or not permitted). The error is the one for a field that does not exist, so
/// the refusal is no oracle for the values behind it (D10).
pub(crate) fn query_guard(def: &ModelDef, eng: &Engine, list: bool) -> Guard {
    let def = def.clone();
    let eng = eng.clone();
    Box::new(move |p, input| {
        if list {
            crate::paging::refuse_for_list(input)?;
        }
        // May the caller read `name` of `m` in clear?
        let readable = |m: &ModelDef, name: &str| {
            name == "id"
                || m.fields.iter().any(|f| {
                    f.name == name
                        && p.allows(f.permission_group)
                        && mode_for(
                            p.kind,
                            f.class.unwrap_or(DataClass::Secret),
                            f.personal_data,
                        ) == MaskMode::Allow
                })
        };
        let usable = |name: &str| readable(&def, name);
        // A path (D105 Decision 6) is allowed only when the caller may list every model it
        // follows and read every reference and the last field in clear; otherwise it is a field
        // that does not exist.
        let look = lookup_fn(&eng);
        let env = PathEnv {
            lookup: &look,
            may_list: &|m| p.allows(m.read_group),
            usable: &readable,
        };
        let paths = eng.pushdown.paths().then_some(&env);
        Query::parse_with(&def, input, &usable, &eng.zones(), paths).map(|_| Verdict::default())
    })
}

/// A message naming the records that still refer to `model` `id`, or `None` if nothing does.
/// Only records the caller can see are named; the others are mentioned without ids or counts.
pub(crate) fn referrers(
    eng: &Engine,
    actor: &Actor,
    model: &str,
    id: &str,
) -> Result<Option<String>, String> {
    // A snapshot, so the registry is not locked while the store is read.
    let defs: Vec<Arc<ModelDef>> = eng
        .models
        .read()
        .unwrap()
        .values()
        .map(|m| m.def.clone())
        .collect();
    let look = lookup_fn(eng);
    let reads = Plain(eng.backend());
    let gate = Gate::new(&reads, &look, actor);
    let mut by_model: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut hidden = false;
    for def in &defs {
        let fields: Vec<&str> = def
            .fields
            .iter()
            .filter(|f| f.kind.target() == Some(model))
            .map(|f| f.name)
            .collect();
        if fields.is_empty() {
            continue;
        }
        for (rid, rec) in reads.all(def.name)? {
            if def.name == model && rid == id {
                continue;
            }
            if fields
                .iter()
                .any(|f| rec.get(*f).and_then(serde_json::Value::as_str) == Some(id))
            {
                if gate.visible(def, &rec) {
                    by_model.entry(def.name).or_default().push(rid);
                } else {
                    hidden = true;
                }
            }
        }
    }
    if by_model.is_empty() && !hidden {
        return Ok(None);
    }
    let mut parts: Vec<String> = by_model
        .iter()
        .map(|(name, ids)| {
            let shown: Vec<&str> = ids.iter().take(5).map(String::as_str).collect();
            let more = if ids.len() > 5 { ", ..." } else { "" };
            format!("{name} ({}): {}{more}", ids.len(), shown.join(", "))
        })
        .collect();
    if hidden {
        parts.push("records you cannot see".into());
    }
    Ok(Some(format!(
        "cannot delete {model} {id}: still referenced by {}",
        parts.join("; ")
    )))
}

fn delete_guard(def: &ModelDef, eng: &Engine) -> Guard {
    let (name, eng) = (def.name, eng.clone());
    Box::new(move |p, input| {
        let id = id_of(input)?;
        let actor = Actor::of(p);
        let look = lookup_fn(&eng);
        let reads = Plain(eng.backend());
        let def = eng.def(name).ok_or_else(|| format!("no model {name}"))?;
        let rec = Gate::new(&reads, &look, &actor).load(&def, &id)?;
        // A frozen record (D77) says so before anything else is said about it.
        crate::engine::frozen::delete_refused(&eng, &def, &id)?;
        if let Some(field) = crate::engine::seq::holds_gapless_number(&def, &rec) {
            return Err(crate::engine::crud::gapless_message(&def, &id, field));
        }
        match referrers(&eng, &actor, name, &id)? {
            Some(why) => Err(why),
            None => Ok(Verdict::default()),
        }
    })
}

impl Dispatcher {
    /// Apply the model's read group and row rules in a hand-written command.
    /// This does not grant access to any field. Use the normal get for projection.
    pub fn record_visible(&self, store: &Store, actor: &Actor, model: &str, id: &str) -> bool {
        let eng = self.engine(store);
        let Some(def) = eng.def(model) else {
            return false;
        };
        let look = lookup_fn(&eng);
        let reads = Plain(eng.backend());
        actor.holds(def.read_group) && Gate::new(&reads, &look, actor).load(&def, id).is_ok()
    }

    /// Register the guards the registry metadata of `module` implies (see the module docs).
    pub(crate) fn register_guards(&self, module: &Module, store: &Store) {
        let eng = self.engine(store);
        for def in &module.models {
            let id = |c: &str| format!("{}.{c}", def.name);
            if let Some(g) = create_guard(def) {
                self.register_guard(&module.id, &id("create"), true, g);
            }
            // A bulk create holds the write lock from its first check to its commit; the rows
            // get the checks of create inside the handler, one by one (D70).
            self.register_guard(
                &module.id,
                &id("bulk_create"),
                true,
                Box::new(|_, _| Ok(Verdict::default())),
            );
            // The same for the bulk writes of D103: the rows get the guards of the single
            // commands inside the handler (`engine::replay`), so there is nothing to check here,
            // and the call holds the write lock like the single commands do.
            for c in ["bulk_upsert", "bulk_delete"] {
                if def.is_generated_command(c) {
                    self.register_guard(
                        &module.id,
                        &id(c),
                        true,
                        Box::new(|_, _| Ok(Verdict::default())),
                    );
                }
            }
            if let Some(g) = update_guard(def, &eng) {
                self.register_guard(&module.id, &id("update"), true, g);
            }
            // Who may put which uploaded image or file into a field (D60).
            for c in ["create", "update"] {
                if let Some(g) = crate::blobs::reference_guard(def, store, self.models.clone()) {
                    self.add_guard(&module.id, &id(c), true, g);
                }
            }
            for (c, _) in def.transitions() {
                self.register_guard(
                    &module.id,
                    &id(c.name),
                    true,
                    action_guard(def, &eng, c.name),
                );
            }
            self.register_guard(&module.id, &id("delete"), true, delete_guard(def, &eng));
            for c in ["list", "search"] {
                self.register_guard(
                    &module.id,
                    &id(c),
                    false,
                    query_guard(def, &eng, c == "list"),
                );
            }
        }
    }
}
