//! The model `route_owner` of the Customize module (D102 R3, Decision 15): who answers a route that
//! a build lets an upstream service answer, the command of the instance or the upstream service.
//!
//! It has two commands. `list` shows every such route with its owner, where the owner came from, the
//! state of the breaker of its tree's upstream and when and by whom the owner was last flipped. `set`
//! flips one route, and takes effect on the next request: the forwarding code reads the record at
//! every request and nothing caches it.
//!
//! **Who.** The group `routes.operator`, held by named operators. `platform.admin` holds every
//! group, so the dispatcher lets an administrator through, and the guard below turns an
//! administrator away unless the account itself holds `routes.operator` (Q147). The guard also
//! refuses anything that is not a person (an agent, a scoped token, a phone app, a service account),
//! so nobody can propose a flip for an operator to approve and nobody can flip as a machine.
//!
//! **What it checks.** The id must be a route the build declared as able to be forwarded (or the
//! fallback of a tree). A route that changes records and that the build does not let be relayed
//! cannot be flipped to the upstream service at all. Each real flip is a line of the security log
//! (`settings_change`), written in the same batch as the record.

use crate::accounts::{input, s, text};
use obop_commands::route_owner::{self as ro, RouteTarget};
use obop_commands::{Around, Dispatcher, Value, audit};
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef, Module};
use obop_storage::{Backend, Fields, Op};
use obop_types::DataClass;
use serde_json::{Value as J, json};
use std::sync::{Arc, RwLock};

fn field(name: &'static str, description: &'static str) -> FieldDef {
    FieldDef::new(
        name,
        description,
        DataClass::None,
        false,
        ro::OPERATOR_GROUP,
    )
}

/// Registry metadata of the model. It declares the group `routes.operator`, which a route of a
/// build may then name.
pub fn route_owner_model() -> ModelDef {
    ModelDef {
        name: ro::MODEL,
        description: "Who answers a route that an upstream service can answer: the instance (local) or the upstream service. A flip takes effect on the next request. Only operators who hold routes.operator themselves may flip a route, and only a person",
        read_group: ro::OPERATOR_GROUP,
        write_group: ro::OPERATOR_GROUP,
        access: None,
        fields: vec![
            field(
                "owner",
                "local or upstream. Input of set: who answers the route from now on",
            ),
            field("tree", "The prefix of the route tree the route belongs to"),
            field(
                "kind",
                "route, or fallback for the paths of the tree that no route owns",
            ),
            field(
                "source",
                "record when an operator set the owner, start when it is the owner the build declared",
            ),
            field("start", "The owner the build declared"),
            field(
                "relay_writes",
                "Whether the route forwards a method other than GET and HEAD when the upstream service owns it",
            )
            .kind(FieldKind::Bool),
            field(
                "writes",
                "Whether the route answers a method other than GET and HEAD",
            )
            .kind(FieldKind::Bool),
            field(
                "breaker",
                "The breaker of the tree's upstream service as the server last reported it: closed, open or half_open, or unknown before a request",
            ),
            field(
                "breaker_since",
                "When the breaker last changed state, in seconds since 1970",
            )
            .kind(FieldKind::Number),
            field(
                "changed_at",
                "When an operator last set the owner, in seconds since 1970",
            )
            .kind(FieldKind::Number),
            field("changed_by", "Who last set the owner"),
            field("previous", "Result of set: the owner before"),
        ],
        commands: vec![CommandDef::new(
            "set",
            "Say who answers a route from the next request: give id (a route id, or TREE:fallback for the paths of a tree that no route owns) and owner (local or upstream). Only a person who holds routes.operator may run it",
            ro::OPERATOR_GROUP,
        )],
        ext: Default::default(),
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn find(targets: &RwLock<Vec<RouteTarget>>, id: &str) -> Option<RouteTarget> {
    targets
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|t| t.id == id)
        .cloned()
}

/// The breaker a server process last reported for a tree: (state, since).
fn breaker_of(backend: &dyn Backend, tree: &str) -> (String, i64) {
    let Ok(Some(text)) = backend.kv_get(&ro::breaker_key(tree)) else {
        return ("unknown".into(), 0);
    };
    match serde_json::from_str::<J>(&text) {
        Ok(j) => (
            j["state"].as_str().unwrap_or("unknown").to_string(),
            j["since"].as_i64().unwrap_or(0),
        ),
        Err(_) => ("unknown".into(), 0),
    }
}

fn row(backend: &dyn Backend, t: &RouteTarget) -> Result<Value, String> {
    let (owner, source) = ro::owner_of(backend, &t.id, &t.start)?;
    let rec = backend.get(ro::MODEL, &t.id)?.unwrap_or_default();
    let (breaker, since) = breaker_of(backend, &t.tree);
    Ok(Value::map([
        ("id", s(&t.id)),
        ("tree", s(&t.tree)),
        ("kind", s(if t.fallback { "fallback" } else { "route" })),
        ("owner", s(&owner)),
        (
            "source",
            s(match source {
                ro::Source::Record => "record",
                ro::Source::Start => "start",
            }),
        ),
        ("start", s(&t.start)),
        ("relay_writes", Value::Bool(t.relay_writes)),
        ("writes", Value::Bool(t.writes)),
        ("breaker", s(&breaker)),
        ("breaker_since", Value::Int(since)),
        (
            "changed_at",
            Value::Int(rec.get("changed_at").and_then(J::as_i64).unwrap_or(0)),
        ),
        (
            "changed_by",
            s(rec.get("changed_by").and_then(J::as_str).unwrap_or("")),
        ),
    ]))
}

fn set(
    backend: &dyn Backend,
    targets: &RwLock<Vec<RouteTarget>>,
    v: &Value,
) -> Result<Value, String> {
    let x = input(v)?;
    let id = text(x, "id").ok_or("missing id (a route id, or TREE:fallback)")?;
    let owner = text(x, "owner").ok_or("missing owner (local or upstream)")?;
    if owner != ro::LOCAL && owner != ro::UPSTREAM {
        return Err("owner is local or upstream".into());
    }
    let t = find(targets, id).ok_or_else(|| {
        format!("no route {id} can be answered by an upstream service; `route_owner list` shows the ones that can")
    })?;
    if owner == ro::UPSTREAM && t.writes && !t.relay_writes {
        return Err(format!(
            "the route {id} changes records and the build does not let it be relayed to the upstream service (relay_writes is off), so the upstream service cannot own it"
        ));
    }
    let (before, _) = ro::owner_of(backend, &t.id, &t.start)?;
    let who = text(x, "_caller").unwrap_or("").to_string();
    if before != owner {
        let at = now();
        let mut f = Fields::new();
        f.insert("owner".into(), json!(owner));
        f.insert("tree".into(), json!(t.tree));
        f.insert("changed_at".into(), json!(at));
        f.insert("changed_by".into(), json!(who));
        f.insert("previous".into(), json!(before));
        backend
            .apply_checked(&[
                Op::Put {
                    model: ro::MODEL.into(),
                    id: t.id.clone(),
                    fields: f,
                },
                audit::event_op(
                    at,
                    "(instance)",
                    "settings_change",
                    &who,
                    &format!(
                        "the owner of the route {} is now {owner} (was {before})",
                        t.id
                    ),
                ),
            ])
            .map_err(|e| format!("the owner was not changed: {e:?}"))?;
    }
    let Value::Map(mut r) = row(backend, &t)? else {
        unreachable!()
    };
    r.insert("previous".into(), s(&before));
    Ok(Value::Map(r))
}

/// The guard of `set`: a person who holds the group of the operators themselves. It runs when the
/// command really runs, after the permission check.
fn operators_only() -> Box<Around> {
    Box::new(|p, input, inner| {
        if !p.is_person() || !p.groups.contains(ro::OPERATOR_GROUP) {
            return Err(format!(
                "route_owner: only a person who holds {} may flip a route, not an agent, a scoped token, a service account or an administrator who does not hold it",
                ro::OPERATOR_GROUP
            ));
        }
        inner(input)
    })
}

/// Bind the handlers and the guard. Called by `register_admin`; `m` is the built-in module that
/// holds the model. The targets are the ones a build declares later (`Build::route_tree`, which
/// reaches `App::declare_route_tree` when an app is made).
pub(crate) fn register(d: &Dispatcher, backend: &Arc<dyn Backend>, m: &Module) {
    let (b, cell) = (backend.clone(), d.route_target_cell());
    d.register(
        m,
        ro::MODEL,
        "list",
        Box::new(move |_| {
            let targets = cell.read().unwrap_or_else(|e| e.into_inner()).clone();
            targets
                .iter()
                .map(|t| row(&*b, t))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::List)
        }),
    );
    let (b, cell) = (backend.clone(), d.route_target_cell());
    d.register(m, ro::MODEL, "set", Box::new(move |v| set(&*b, &cell, v)));
    d.around(&format!("{}.set", ro::MODEL), operators_only());
}
