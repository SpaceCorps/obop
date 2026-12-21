//! The model `route_owner` of the Customize module (D102 R3, Decision 15): who answers a route that
//! a build lets an upstream service answer, the command of the instance or the upstream service.
//!
//! It has three commands. `status` (D102 R5) shows every route of the build's trees with its owner,
//! its calls of the last 28 days by owner and whether an open route has no limit; `obop routes
//! status` is the command line's word for it. `list` shows every such route with its owner, where the owner came from, the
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
use obop_commands::route_owner::{self as ro, RouteFacts, RouteTarget};
use obop_commands::{Around, Dispatcher, Value, audit};
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef, Module};
use obop_storage::{Backend, Fields, Op};
use obop_types::DataClass;
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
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
            field("contract", "Result of status: the contract of the route, name@major"),
            field(
                "path",
                "Result of status: the path of the route below its tree's prefix",
            ),
            field(
                "methods",
                "Result of status: the methods of the route, separated by commas",
            ),
            field(
                "access",
                "Result of status: key when the route asks for a service key, open when it asks for none",
            ),
            field(
                "group",
                "Result of status: the group an account needs for the route; empty for an open route",
            ),
            field(
                "calls",
                "Result of status: the calls of the last 28 days (today and the 27 days before), both owners together",
            )
            .kind(FieldKind::Number),
            field(
                "calls_local",
                "Result of status: the calls of the last 28 days that the instance answered",
            )
            .kind(FieldKind::Number),
            field(
                "calls_upstream",
                "Result of status: the calls of the last 28 days that the upstream service answered",
            )
            .kind(FieldKind::Number),
            field(
                "idle",
                "Result of status: true when the route had no call in the last 28 days",
            )
            .kind(FieldKind::Bool),
            field(
                "limit_per_day",
                "Result of status: the calls one address may make to an open route in a UTC day; empty when there is none or the route is not open",
            )
            .kind(FieldKind::Number),
            field(
                "no_limit",
                "Result of status: true for an open route that has no limit per address",
            )
            .kind(FieldKind::Bool),
            field(
                "caller",
                "Input of status: a caller to count (the id of a service account, or unknown:XXXXXXXX for an unknown key as the log shows it). Result: the same",
            ),
            field(
                "caller_calls",
                "Result of status when caller is given: the calls of that caller in the last 28 days",
            )
            .kind(FieldKind::Number),
        ],
        commands: vec![
            CommandDef::new(
                "set",
                "Say who answers a route from the next request: give id (a route id, or TREE:fallback for the paths of a tree that no route owns) and owner (local or upstream). Only a person who holds routes.operator may run it",
                ro::OPERATOR_GROUP,
            ),
            CommandDef::new(
                "status",
                "Read-only: every route of the module route trees with its owner, its calls of the last 28 days by owner (the instance or the upstream service), and whether an open route has no limit per address. Give id for one route and caller for the calls of one caller. A route with no call in 28 days says idle",
                ro::OPERATOR_GROUP,
            ),
        ],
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

/// The calls of `route` in the last 28 days that `owner` answered, and with `who` those of one
/// caller. A store that does not answer is an error and not zero: a route must not look idle because
/// the count could not be read.
fn calls_in_window(
    backend: &dyn Backend,
    days: &[String],
    route: &str,
    owner: &str,
    who: Option<&str>,
) -> Result<i64, String> {
    let mut total = 0i64;
    for day in days {
        let key = ro::calls_key(day, route, owner, who);
        let n = backend
            .counter_get(&key)
            .map_err(|e| format!("the counts could not be read: {e}"))?;
        total = total.saturating_add(i64::try_from(n).unwrap_or(i64::MAX));
    }
    Ok(total)
}

fn status_row(
    backend: &dyn Backend,
    days: &[String],
    f: &RouteFacts,
    caller: Option<&str>,
) -> Result<Value, String> {
    let (owner, source) = match &f.start {
        Some(start) => {
            let (o, src) = ro::owner_of(backend, &f.id, start)?;
            (
                o,
                match src {
                    ro::Source::Record => "record",
                    ro::Source::Start => "start",
                },
            )
        }
        // Only the instance can answer it; no record exists or is read.
        None => (ro::LOCAL.to_string(), "build"),
    };
    let local = calls_in_window(backend, days, &f.id, ro::LOCAL, None)?;
    let upstream = calls_in_window(backend, days, &f.id, ro::UPSTREAM, None)?;
    let mut r = BTreeMap::new();
    let mut put = |k: &str, v: Value| {
        r.insert(k.to_string(), v);
    };
    put("id", s(&f.id));
    put("tree", s(&f.tree));
    put("contract", s(&f.contract));
    put("path", s(&f.path));
    put("methods", s(&f.methods.join(",")));
    put("access", s(if f.open { "open" } else { "key" }));
    put("group", s(&f.group));
    put("owner", s(&owner));
    put("source", s(source));
    put("calls", Value::Int(local.saturating_add(upstream)));
    put("calls_local", Value::Int(local));
    put("calls_upstream", Value::Int(upstream));
    put("idle", Value::Bool(local == 0 && upstream == 0));
    put(
        "limit_per_day",
        match f.limit_per_day {
            Some(n) if f.open => Value::Int(i64::from(n)),
            _ => Value::Null,
        },
    );
    put("no_limit", Value::Bool(f.open && f.limit_per_day.is_none()));
    if let Some(who) = caller {
        put("caller", s(who));
        let a = calls_in_window(backend, days, &f.id, ro::LOCAL, Some(who))?;
        let b = calls_in_window(backend, days, &f.id, ro::UPSTREAM, Some(who))?;
        put("caller_calls", Value::Int(a.saturating_add(b)));
    }
    Ok(Value::Map(r))
}

/// `status` (D102 R5): the routes the build declared, in the order it declared them, with their
/// owner and their calls of the last 28 UTC days.
fn status(
    backend: &dyn Backend,
    facts: &RwLock<Vec<RouteFacts>>,
    v: &Value,
) -> Result<Value, String> {
    let x = input(v)?;
    let only = text(x, "id");
    let caller = text(x, "caller");
    if let Some(who) = caller
        && (who.len() > 96 || who.chars().any(|c| c.is_control() || c.is_whitespace()))
    {
        return Err("caller is an account id or unknown:XXXXXXXX, with no spaces".into());
    }
    let all = facts.read().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(id) = only
        && !all.iter().any(|f| f.id == id)
    {
        return Err(format!(
            "no route {id} is declared; `route_owner status` with no id lists them"
        ));
    }
    let days = ro::window_days(now());
    all.iter()
        .filter(|f| only.is_none_or(|id| f.id == id))
        .map(|f| status_row(backend, &days, f, caller))
        .collect::<Result<Vec<_>, _>>()
        .map(Value::List)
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
    let (b, cell) = (backend.clone(), d.route_facts_cell());
    d.register(
        m,
        ro::MODEL,
        "status",
        Box::new(move |v| status(&*b, &cell, v)),
    );
}
