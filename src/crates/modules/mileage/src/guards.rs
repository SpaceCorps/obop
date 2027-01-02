//! Guards: the rules of the module that the generated commands cannot state (docs/spec/mobile.md
//! 5.8). They sit behind the guards the registry already generates (`Dispatcher::add_guard`), so
//! the governed state, the kinds, the row rule and the query checks still apply first, and they
//! run under the dispatcher's transaction lock with the handler of the same call.
//!
//! - Reads: a plain driver sees only their own trips and points; a reviewer sees the trips
//!   from the review on; an administrator sees all. A record the caller may not see answers
//!   exactly as a record that does not exist, for every command that names it: the visibility
//!   guard goes first (`Dispatcher::prepend_guard`), before the generated guards that would
//!   answer in their own words (the state, the referrers, the group). A reviewer or an
//!   administrator cannot sort, group or total the points by a position.
//! - Writes of a trip: the driver writes the fields of `policy::DRIVER_FIELDS` while the trip is
//!   recording, ended or rejected; the reviewer writes `reject_reason` while it is in review;
//!   nobody writes the fields the server sets, nor `state`; nobody deletes a trip.
//! - Points: written only by `bulk_create` or `create` for the caller's own trip while it is
//!   recording, never changed, never deleted.
//! - Actions: the state, the owner and the separation of duties (`policy::check_action`).

use crate::Clock;
use crate::policy::{self, Fields, Who};
use obop_commands::{Dispatcher, Guard, Principal, PrincipalKind, Value, Verdict};
use obop_storage::Backend;
use serde_json::Value as J;
use std::collections::BTreeMap;
use std::sync::Arc;

type Db = Arc<dyn Backend>;
type M = BTreeMap<String, Value>;

fn map(v: &Value) -> Result<&M, String> {
    match v {
        Value::Map(m) => Ok(m),
        _ => Err("expected an object".into()),
    }
}

fn id_of(input: &Value) -> Result<String, String> {
    match map(input)?.get("id") {
        Some(Value::Text(id)) => Ok(id.clone()),
        _ => Err("missing id".into()),
    }
}

fn new_input(m: M) -> Verdict {
    Verdict {
        input: Some(Value::Map(m)),
        ..Verdict::default()
    }
}

/// The trip `id` if it exists and `who` may see it; otherwise the words for a trip that does not
/// exist.
fn visible_trip(db: &Db, who: &Who, id: &str) -> Result<Fields, String> {
    match db.get(policy::TRIP, id)? {
        Some(t) if policy::may_see_trip(who, &t) => Ok(t),
        _ => Err(policy::no_such(policy::TRIP, id)),
    }
}

fn driver_filter(who: &Who) -> Value {
    Value::map([
        ("field", Value::text("driver")),
        ("op", Value::text("eq")),
        ("value", Value::text(&who.id)),
    ])
}

/// The name of a field in a sort key, a group or a measure of a query.
fn named(v: &Value) -> Option<&str> {
    match v {
        Value::Text(t) => Some(t),
        Value::Map(m) => match m.get("field") {
            Some(Value::Text(t)) => Some(t),
            _ => None,
        },
        _ => None,
    }
}

/// A reviewer or an administrator reads positions row by row, with the read logged. Sorting,
/// grouping or measuring by one would hand out the route without a row: a group per coordinate,
/// the minimum of a latitude, a bisection by order and limit.
fn check_position_use(model: &str, positions: &[&str], logged: bool, m: &M) -> Result<(), String> {
    let mut used: Vec<&str> = Vec::new();
    if let Some(Value::List(order)) = m.get("order") {
        used.extend(order.iter().filter_map(named));
    }
    if let Some(Value::Map(a)) = m.get("aggregate") {
        for key in ["group_by", "measures"] {
            if let Some(Value::List(items)) = a.get(key) {
                used.extend(items.iter().filter_map(named));
            }
        }
    }
    match used.into_iter().find(|f| positions.contains(f)) {
        None => Ok(()),
        Some(f) => Err(format!(
            "{model}.{f} cannot be used to sort, group or measure by a reviewer or an administrator: read the {} themselves with get, list or search{}",
            if model == policy::POINT {
                "points"
            } else {
                "trips"
            },
            if logged { ", which are logged" } else { "" }
        )),
    }
}

/// `list` and `search`: a plain driver asks only for their own records. (The row rule of the
/// models would show them every trip in review, and the points of those trips.) Anybody else asks
/// for rows, not for a sort, a group or a total by a position.
fn narrow_list(model: &'static str, positions: &'static [&'static str], logged: bool) -> Guard {
    Box::new(move |p, input| {
        let who = Who::of(p);
        if !who.plain_driver() {
            check_position_use(model, positions, logged, map(input)?)?;
            // A reviewer does not read the start and end of another driver's trip (M6), so a
            // filter by one (a bisection by count) is refused too; an administrator's is logged.
            if model == policy::TRIP && !who.admin && crate::audit::filters_by_position(input) {
                return Err(format!(
                    "{model} cannot be filtered by its start or end position by a reviewer: a reviewer reads the distance, not where a trip began or ended"
                ));
            }
            return Ok(Verdict::default());
        }
        let mut m = map(input)?.clone();
        let mut filter = match m.remove("filter") {
            Some(Value::List(l)) => l,
            _ => vec![],
        };
        filter.push(driver_filter(&who));
        m.insert("filter".into(), Value::List(filter));
        Ok(new_input(m))
    })
}

fn get_trip(db: Db) -> Guard {
    Box::new(move |p, input| {
        visible_trip(&db, &Who::of(p), &id_of(input)?).map(|_| Verdict::default())
    })
}

fn get_point(db: Db) -> Guard {
    Box::new(move |p, input| {
        let (who, id) = (Who::of(p), id_of(input)?);
        // A point is as visible as its trip: a reviewer does not learn that the point of a trip
        // they may not read exists (the model's own row rule would hide it from `get`, but not
        // from the refusals of `update` and `delete`, which no generated guard stands in front of).
        let point = db.get(policy::POINT, &id)?;
        let trip = match &point {
            Some(pt) => db.get(policy::TRIP, policy::text(pt, "trip"))?,
            None => None,
        };
        match (&point, &trip) {
            (Some(pt), Some(t))
                if policy::may_see_trip(&who, t)
                    && (!who.plain_driver() || policy::text(pt, "driver") == who.id) =>
            {
                Ok(Verdict::default())
            }
            _ => Err(policy::no_such(policy::POINT, &id)),
        }
    })
}

/// As [`get_trip`], for the guard that goes in front of the generated ones: a call without an id
/// is left to them to refuse in their words.
fn trip_first(db: Db) -> Guard {
    let check = get_trip(db);
    Box::new(move |p, input| match id_of(input) {
        Ok(_) => check(p, input),
        Err(_) => Ok(Verdict::default()),
    })
}

/// As [`get_point`], in front of the generated guards.
fn point_first(db: Db) -> Guard {
    let check = get_point(db);
    Box::new(move |p, input| match id_of(input) {
        Ok(_) => check(p, input),
        Err(_) => Ok(Verdict::default()),
    })
}

// ---- writing a trip -------------------------------------------------------------------------

/// The declared fields a client may not give: the server sets them.
const SERVER_SET: [&str; 10] = [
    "distance_m",
    "integrity",
    "start_lat",
    "start_lon",
    "end_lat",
    "end_lon",
    "reject_reason",
    "discard_reason",
    "reviewed_by",
    "confirmed_at",
];

fn update_trip(db: Db) -> Guard {
    Box::new(move |p, input| {
        let who = Who::of(p);
        let m = map(input)?;
        let id = id_of(input)?;
        let trip = visible_trip(&db, &who, &id)?;
        for (k, v) in m {
            policy::check_count(k, v)?;
        }
        let changed: Vec<&String> = m
            .iter()
            .filter(|(k, v)| {
                let k = k.as_str();
                if k == "id" || k.starts_with('_') || policy::COMPUTED.contains(&k) {
                    return false;
                }
                // A value the caller chose for a field it is not shown in clear is never compared
                // with the stored one (D40): it counts as a change, right or wrong.
                if obop_commands::sent_in_clear(policy::TRIP, k) {
                    return true;
                }
                let stored = trip.get(k).cloned().unwrap_or(J::Null);
                let given = v.to_json();
                stored != given && !(stored.is_null() && given == J::String(String::new()))
            })
            .map(|(k, _)| k)
            .collect();
        if changed.is_empty() {
            return Ok(Verdict::default());
        }
        // Marking a trip private removes its route for good (5.6), so an agent's token does not do
        // it: the driver does, in the app (whose token names its device) or in the back office.
        if p.kind == PrincipalKind::Agent
            && p.device.is_none()
            && changed.iter().any(|k| k.as_str() == "purpose")
            && m.get("purpose").map(Value::to_json) == Some(J::from(policy::PRIVATE))
        {
            return Err(
                "mileage_trip.purpose private removes the route of the trip for good, so an agent cannot set it; the driver does, in the app or in the back office"
                    .into(),
            );
        }
        let allowed = policy::writable_fields(&who, &trip)?;
        for k in changed {
            if k == "state" {
                return Err(
                    "mileage_trip.state moves only through the actions: end, submit, confirm, reject, reopen, discard and discard_stuck"
                        .into(),
                );
            }
            if !allowed.contains(&k.as_str()) {
                return Err(match k.as_str() {
                    "reject_reason" if who.reviewer => format!(
                        "mileage_trip.reject_reason can be written while the trip is in review, by a reviewer who is not its driver; this trip is {}",
                        policy::state(&trip)
                    ),
                    f if SERVER_SET.contains(&f) || f == "client_trip_id" || f == "driver" => {
                        format!("mileage_trip.{f} cannot be changed by update: the server sets it")
                    }
                    f => format!("mileage_trip.{f} cannot be changed by you on this trip"),
                });
            }
        }
        Ok(Verdict::default())
    })
}

/// One trip row of `create` or `bulk_create`: only what the device knows at the start, and the
/// driver is the caller.
fn trip_row(who: &Who, row: &Value) -> Result<Value, String> {
    let Value::Map(r) = row else {
        return Ok(row.clone()); // the engine says "a row must be an object"
    };
    for (k, v) in r {
        let k = k.as_str();
        policy::check_count(k, v)?;
        if policy::CREATE_FIELDS.contains(&k) {
            continue;
        }
        if k == "state" {
            if matches!(v, Value::Null) || v == &Value::text(policy::RECORDING) {
                continue;
            }
            return Err(
                "mileage_trip.state starts as \"recording\" when a trip is created; it moves on through the actions"
                    .into(),
            );
        }
        if SERVER_SET.contains(&k) || policy::COMPUTED.contains(&k) {
            return Err(format!(
                "mileage_trip.{k} is set by the server and cannot be given"
            ));
        }
    }
    match r.get("driver") {
        None | Some(Value::Null) => {}
        Some(Value::Text(d)) if d == &who.id => {}
        Some(_) => {
            return Err("a trip belongs to the person who records it: driver is you".into());
        }
    }
    let mut r = r.clone();
    r.insert("driver".into(), Value::text(&who.id));
    Ok(Value::Map(r))
}

fn create_trip() -> Guard {
    Box::new(|p, input| {
        let row = trip_row(&Who::of(p), input)?;
        Ok(match row {
            Value::Map(m) => new_input(m),
            _ => Verdict::default(),
        })
    })
}

fn rows_of(m: &M) -> Result<Option<&Vec<Value>>, String> {
    if m.contains_key("csv") && !matches!(m.get("csv"), Some(Value::Null)) {
        return Err(
            "the Mileage models take rows (a list of objects), not csv: the positions and the owner are checked row by row"
                .into(),
        );
    }
    match m.get("rows") {
        Some(Value::List(l)) => Ok(Some(l)),
        _ => Ok(None), // the engine says what is missing
    }
}

fn bulk_trips() -> Guard {
    Box::new(|p, input| {
        let who = Who::of(p);
        let m = map(input)?;
        let Some(rows) = rows_of(m)? else {
            return Ok(Verdict::default());
        };
        let rewritten = rows
            .iter()
            .map(|r| trip_row(&who, r))
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = m.clone();
        out.insert("rows".into(), Value::List(rewritten));
        Ok(new_input(out))
    })
}

// ---- writing points -------------------------------------------------------------------------

fn degrees(v: &Value, name: &str, limit: f64) -> Result<(), String> {
    let n = match v {
        Value::Text(t) => t.trim().parse::<f64>().ok(),
        Value::Int(i) => Some(*i as f64),
        _ => None,
    };
    match n {
        Some(n) if n.is_finite() && n.abs() <= limit => Ok(()),
        // Not a number at all: the kind check of the engine says so, with the field's words.
        None => Ok(()),
        Some(_) => Err(format!(
            "mileage_point.{name} must be between -{limit} and {limit} degrees"
        )),
    }
}

fn non_negative(v: &Value, name: &str) -> Result<(), String> {
    let n = match v {
        Value::Text(t) => t.trim().parse::<f64>().ok(),
        Value::Int(i) => Some(*i as f64),
        _ => None,
    };
    match n {
        Some(n) if n < 0.0 || !n.is_finite() => {
            Err(format!("mileage_point.{name} cannot be negative"))
        }
        _ => Ok(()),
    }
}

fn point_values(r: &M) -> Result<(), String> {
    for (k, v) in r {
        match k.as_str() {
            "lat" => degrees(v, "lat", 90.0)?,
            "lon" => degrees(v, "lon", 180.0)?,
            "accuracy_m" => non_negative(v, "accuracy_m")?,
            "speed_mps" => non_negative(v, "speed_mps")?,
            // The range of `seq` is checked for a call that writes (`point_rows`).
            k if policy::POINT_FIELDS.contains(&k) => {}
            other => {
                // A declared field that is not the client's, or one that does not exist (the
                // engine names it).
                if other == "id" {
                    return Err("id is assigned by the system and cannot be set".into());
                }
            }
        }
    }
    Ok(())
}

/// The trip a batch of points belongs to: the caller's own, and, for a call that writes, still
/// recording. A repeat of a call that was answered writes nothing, so it needs no more than the
/// trip being the caller's.
fn trip_for_points(db: &Db, who: &Who, id: &str, writes: bool) -> Result<(), String> {
    // Another person's trip looks exactly like a trip that does not exist, whatever its state.
    let trip = match db.get(policy::TRIP, id)? {
        Some(t) if policy::owns(who, &t) => t,
        _ => return Err(policy::no_such(policy::TRIP, id)),
    };
    let st = policy::state(&trip);
    if writes && st != policy::RECORDING {
        return Err(format!(
            "mileage_trip {id} is {st}: points can only be added while the trip is recording"
        ));
    }
    Ok(())
}

/// The range of `seq` of the rows that are written.
fn check_seqs(rows: &[Value]) -> Result<(), String> {
    for r in rows {
        if let Value::Map(m) = r
            && let Some(Value::Int(seq)) = m.get("seq")
        {
            policy::check_seq(*seq)?;
        }
    }
    Ok(())
}

/// Rows of points for one trip: checked against the trip, stamped with its driver. `replay` says
/// that the call is the repeat of one that was answered (`replay_of`): it writes nothing, so the
/// state of the trip and the range of `seq` are not asked again.
fn point_rows(
    db: &Db,
    who: &Who,
    rows: &[Value],
    replay: impl FnOnce(&[Value]) -> bool,
) -> Result<Vec<Value>, String> {
    let mut trips: Vec<&str> = rows
        .iter()
        .filter_map(|r| match r {
            Value::Map(m) => match m.get("trip") {
                Some(Value::Text(t)) => Some(t.as_str()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    trips.sort_unstable();
    trips.dedup();
    if trips.len() > 1 {
        return Err("a batch holds the points of one trip".into());
    }
    for r in rows {
        if let Value::Map(m) = r {
            point_values(m)?;
            match m.get("driver") {
                None | Some(Value::Null) => {}
                Some(Value::Text(d)) if d == &who.id => {}
                Some(_) => {
                    return Err("driver is the driver of the trip; the server sets it".into());
                }
            }
        }
    }
    let stamped: Vec<Value> = rows
        .iter()
        .map(|r| match r {
            Value::Map(m) => {
                let mut m = m.clone();
                m.insert("driver".into(), Value::text(&who.id));
                Value::Map(m)
            }
            other => other.clone(),
        })
        .collect();
    let writes = !replay(&stamped);
    if let Some(trip) = trips.first() {
        trip_for_points(db, who, trip, writes)?;
    }
    if writes {
        check_seqs(&stamped)?;
    }
    Ok(stamped)
}

pub(crate) fn create_point(db: Db) -> Guard {
    Box::new(move |p, input| {
        let rows = point_rows(&db, &Who::of(p), std::slice::from_ref(input), |_| false)?;
        Ok(match rows.into_iter().next() {
            Some(Value::Map(m)) => new_input(m),
            _ => Verdict::default(),
        })
    })
}

pub(crate) fn bulk_points(db: Db, clock: Clock) -> Guard {
    Box::new(move |p, input| {
        let m = map(input)?;
        let Some(rows) = rows_of(m)? else {
            return Ok(Verdict::default());
        };
        // The stored answer is found by the key and the rows as the engine will see them, stamped.
        let replay = |stamped: &[Value]| {
            let mut call = m.clone();
            call.insert("rows".into(), Value::List(stamped.to_vec()));
            obop_commands::has_stored_answer(
                &*db,
                u64::try_from(clock() / 1_000_000).unwrap_or(0),
                policy::POINT,
                p,
                &Value::Map(call),
            )
        };
        let rewritten = point_rows(&db, &Who::of(p), rows, replay)?;
        let mut out = m.clone();
        out.insert("rows".into(), Value::List(rewritten));
        Ok(new_input(out))
    })
}

// ---- actions --------------------------------------------------------------------------------

fn action(db: Db, name: &'static str) -> Guard {
    Box::new(move |p: &Principal, input| {
        let who = Who::of(p);
        let id = id_of(input)?;
        let mut trip = visible_trip(&db, &who, &id)?;
        // The reason may come with the action (D95 `needs`): the checks see it.
        if let Some((field, reason)) = policy::reason_in(name, input)? {
            trip.insert(field.into(), J::from(reason));
        }
        // The run of an approved plan: the approver stands behind the action, and is held to the
        // same rule as a caller before the plan is spent.
        let approver = policy::Approver::of(input);
        if let Some(a) = &approver {
            a.check(name, &id, &trip)?;
        }
        policy::check_action(
            name,
            &who,
            approver.as_ref().map(|a| a.who.id.as_str()),
            &trip,
        )?;
        // The roles are decided here, once, for the principal, and the handler uses them.
        Ok(new_input(who.stamp_roles(input)))
    })
}

pub fn install(d: &Dispatcher, module: &str, db: Db, clock: Clock) {
    let id = |model: &str, c: &str| format!("{model}.{c}");
    let (t, pt) = (policy::TRIP, policy::POINT);
    // What the caller may know exists is decided before the generated guards speak: they name the
    // state, the referrers and the group of a trip in their own words. (The generated guards of a
    // point say nothing of the kind, so the guard of a point only has to come before the refusals
    // below, which it does by being added first.)
    for c in ["delete", "update"].into_iter().chain(policy::ACTIONS) {
        d.prepend_guard(module, &id(t, c), true, trip_first(db.clone()));
    }
    for c in ["delete", "update"] {
        d.add_guard(module, &id(pt, c), true, point_first(db.clone()));
    }
    d.add_guard(module, &id(t, "get"), false, get_trip(db.clone()));
    d.add_guard(module, &id(pt, "get"), false, get_point(db.clone()));
    for c in ["list", "search"] {
        d.add_guard(
            module,
            &id(t, c),
            false,
            narrow_list(t, &policy::TRIP_POSITIONS, false),
        );
        d.add_guard(
            module,
            &id(pt, c),
            false,
            narrow_list(pt, &policy::POINT_POSITIONS, true),
        );
    }
    d.add_guard(module, &id(t, "create"), true, create_trip());
    d.add_guard(module, &id(t, "bulk_create"), true, bulk_trips());
    d.add_guard(module, &id(t, "update"), true, update_trip(db.clone()));
    // Refused for everyone, and said so in the metadata (`can_delete: false`, D95).
    d.refuse_always(
        module,
        &id(t, "delete"),
        "a trip is kept for the audit and cannot be deleted; the driver discards it, an administrator discards a stuck one",
    );
    d.add_guard(module, &id(pt, "create"), true, create_point(db.clone()));
    d.add_guard(
        module,
        &id(pt, "bulk_create"),
        true,
        bulk_points(db.clone(), clock),
    );
    d.refuse_always(
        module,
        &id(pt, "update"),
        "a point is never changed after it is stored",
    );
    d.refuse_always(
        module,
        &id(pt, "delete"),
        "a point is never deleted by a command; the retention job thins them",
    );
    for a in policy::ACTIONS {
        d.add_guard(module, &id(t, a), true, action(db.clone(), a));
    }
    // An action effect of a package runs none of the guards above, so none writes these records:
    // whose a trip is, what may still change on it and that a point is never changed are decided
    // by these commands alone.
    for model in [t, pt] {
        d.refuse_effects(model);
    }
}
