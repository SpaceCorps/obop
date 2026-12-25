//! The seven actions of a trip. Each one is a single compare-and-set write of the trip: the
//! state is checked again against the stored record inside the write, so two callers cannot both
//! move the same trip, and what an action stores (the distance, `confirmed_at`, the reviewer)
//! is written in the same step as the new state.
//!
//! Why not the generated transition: it can set the state and run effects, but it cannot compute
//! a value from the children (the distance from the points) or stamp the time of the call into
//! the record itself (`confirmed_at`); docs/spec/mobile.md 5.8 items 4 and 7. The module does it
//! here, and the guards of `guards.rs` have already refused everything the policy does not allow.

use crate::Clock;
use crate::policy::{self, Fields, Who};
use crate::track::{self, Fix, Options};
use obop_commands::errors::{self, code};
use obop_commands::{Dispatcher, Guard, Value, Verdict};
use obop_registry::Module;
use obop_storage::{ApplyError, Backend, Op};
use obop_values::Instant;
use serde_json::Value as J;
use std::collections::HashMap;
use std::sync::Arc;

type Db = Arc<dyn Backend>;

fn text(input: &Value, k: &str) -> String {
    match input {
        Value::Map(m) => match m.get(k) {
            Some(Value::Text(t)) => t.clone(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

fn now_canonical(clock: &Clock) -> Result<String, String> {
    Instant::from_micros(clock())
        .map(|i| i.canonical())
        .ok_or_else(|| "the clock is outside the range of an instant".to_string())
}

fn micros(canonical: &str) -> Option<i64> {
    Instant::parse(canonical).ok().map(|i| i.micros())
}

fn number(trip: &Fields, k: &str) -> Option<i64> {
    trip.get(k).and_then(J::as_i64)
}

/// A whole number the caller gave in the input of the action (a number or its digits).
fn given(input: &Value, k: &str) -> Option<i64> {
    match input {
        Value::Map(m) => match m.get(k) {
            Some(Value::Int(n)) => Some(*n),
            Some(Value::Text(t)) => t.trim().parse().ok(),
            _ => None,
        },
        _ => None,
    }
}

struct Stored {
    seq: i64,
    fix: Fix,
    lat: String,
    lon: String,
    recorded_at: String,
}

fn stored_points(db: &Db, trip_id: &str) -> Result<Vec<Stored>, String> {
    let mut out = Vec::new();
    for (id, p) in db.find(policy::POINT, "trip", &J::from(trip_id))? {
        let bad = |what: &str| format!("the stored point {id} has no usable {what}");
        let seq = p.get("seq").and_then(J::as_i64).ok_or_else(|| bad("seq"))?;
        let recorded_at = policy::text(&p, "recorded_at").to_string();
        let t_us = micros(&recorded_at).ok_or_else(|| bad("recorded_at"))?;
        let lat = policy::text(&p, "lat").to_string();
        let lon = policy::text(&p, "lon").to_string();
        out.push(Stored {
            seq,
            fix: Fix {
                seq,
                t_ms: t_us as f64 / 1000.0,
                lat: lat.parse().map_err(|_| bad("lat"))?,
                lon: lon.parse().map_err(|_| bad("lon"))?,
                accuracy_m: p
                    .get("accuracy_m")
                    .and_then(J::as_str)
                    .and_then(|a| a.parse().ok()),
            },
            lat,
            lon,
            recorded_at,
        });
    }
    out.sort_by_key(|s| s.seq);
    Ok(out)
}

/// The largest `distance_m` the field holds, a decimal of 12 digits with 2 after the point. The
/// handler writes the field with a compare-and-set that does not go through the kinds, so it asks.
const MAX_DISTANCE: &str = "9999999999.99";

fn fits_distance(text: &str) -> bool {
    text.split('.')
        .next()
        .is_some_and(|whole| whole.len() <= 10)
}

/// `end`: the points must all be there, then the server decides the distance.
fn end(db: &Db, id: &str, trip: &Fields, input: &Value) -> Result<Fields, String> {
    // The device may carry the counts in the call itself or have written them to the trip first.
    let expected = given(input, "expected_points").or_else(|| number(trip, "expected_points"));
    let last_seq = given(input, "last_seq").or_else(|| number(trip, "last_seq"));
    let (Some(expected), Some(last_seq)) = (expected, last_seq) else {
        return Err(
            "mileage_trip.end needs expected_points and last_seq, in the call or written to the trip first"
                .into(),
        );
    };
    if expected < 0 || last_seq < 0 {
        return Err("expected_points and last_seq cannot be negative".into());
    }
    let cap = policy::MAX_POINTS_PER_TRIP as i64;
    let points = stored_points(db, id)?;
    let have = points.len() as i64;
    let highest = points.last().map_or(0, |p| p.seq);
    // Numbers no set of points can ever meet: a trip holds at most `cap` points, seq counts from 1
    // (so a trip holds no more points than its last seq), and the call is wrong for good. The
    // retry that the code `incomplete` invites would never end, so these are not that.
    if expected > cap || last_seq > cap || expected > last_seq {
        return Err(format!(
            "expected_points {expected} and last_seq {last_seq} cannot both be right: a trip holds at most {cap} points, seq counts from 1 and a trip holds no more points than its last seq. The trip holds {have} points and the highest seq is {highest}; call end again with expected_points {have} and last_seq {highest}"
        ));
    }
    // Fewer points than the device said, and none beyond its last seq: the rest may still arrive,
    // and the same call can be repeated until it has.
    if have < expected && highest <= last_seq {
        return Err(errors::coded(
            code::INCOMPLETE,
            &format!(
                "{have} of {expected} points are stored and the highest seq is {highest} of {last_seq}; send the missing points, then end the trip again, or, if the device lost them, end it with expected_points and last_seq set to what it really holds"
            ),
        ));
    }
    // More than it said, or a seq beyond its last one, or the right count with another last seq:
    // no point that arrives can make that fit, so waiting does not help. A refusal for good, with
    // what to send instead.
    if have != expected || (have > 0 && highest != last_seq) {
        return Err(format!(
            "the trip holds {have} points and the highest seq is {highest}, which no point that arrives can make the {expected} points and last seq {last_seq} of the call; the counts are wrong. Call end again with expected_points {have} and last_seq {highest}"
        ));
    }
    let m = measure(&points, policy::text(trip, "started_at"));
    let distance = m.analysis.distance_text();
    if m.analysis.first.is_none() || distance == "0.00" {
        return Err(format!(
            "the trip has no distance ({} of {have} points counted, {distance} m): discard it instead",
            m.analysis.accepted
        ));
    }
    if !fits_distance(&distance) {
        return Err(format!(
            "the computed distance of {distance} m is more than the field holds ({MAX_DISTANCE} m): the track is not a real drive; discard the trip instead"
        ));
    }
    let mut patch = m.patch();
    patch.insert("state".into(), J::from(policy::ENDED));
    patch.insert("expected_points".into(), J::from(expected));
    patch.insert("last_seq".into(), J::from(last_seq));
    if let (true, Some(last)) = (policy::text(trip, "ended_at").is_empty(), m.last) {
        patch.insert("ended_at".into(), J::from(last.recorded_at.clone()));
    }
    Ok(patch)
}

/// What the stored points of a trip give for one start of it.
struct Measured<'a> {
    analysis: track::Analysis,
    /// The first and the last point that count.
    first: Option<&'a Stored>,
    last: Option<&'a Stored>,
}

impl Measured<'_> {
    /// The distance, the checks and the start and end positions; the positions are empty when no
    /// point counts.
    fn patch(&self) -> Fields {
        let mut patch = Fields::new();
        patch.insert("distance_m".into(), J::from(self.analysis.distance_text()));
        patch.insert("integrity".into(), J::from(self.analysis.integrity()));
        let ends = [
            ("start_lat", "start_lon", self.first),
            ("end_lat", "end_lon", self.last),
        ];
        for (lat, lon, point) in ends {
            patch.insert(
                lat.into(),
                point.map_or(J::Null, |p| J::from(p.lat.clone())),
            );
            patch.insert(
                lon.into(),
                point.map_or(J::Null, |p| J::from(p.lon.clone())),
            );
        }
        patch
    }
}

fn measure<'a>(points: &'a [Stored], started_at: &str) -> Measured<'a> {
    let fixes: Vec<Fix> = points.iter().map(|p| p.fix).collect();
    // A position from before the trip (a cached fix) is not part of it (5.4, `before_start`).
    let options = Options {
        started_at_ms: micros(started_at).map(|us| us as f64 / 1000.0),
        ..Options::default()
    };
    let analysis = track::analyse(&fixes, &options);
    let by_seq = |seq: Option<i64>| seq.and_then(|seq| points.iter().find(|p| p.seq == seq));
    Measured {
        first: by_seq(analysis.first.map(|f| f.seq)),
        last: by_seq(analysis.last.map(|f| f.seq)),
        analysis,
    }
}

/// A trip that has ended and whose start was written again: the distance, the checks and the
/// positions are those of its points from that start on, as `end` counts them. A trip with no
/// stored points (its route was removed) keeps what it has. The answer is what changed.
fn remeasure(db: &Db, id: &str, trip: &Fields) -> Result<Option<Fields>, String> {
    let st = policy::state(trip);
    if !matches!(st, policy::ENDED | policy::REJECTED) {
        return Ok(None);
    }
    let points = stored_points(db, id)?;
    if points.is_empty() {
        return Ok(None);
    }
    let started_at = policy::text(trip, "started_at");
    let mut patch = measure(&points, started_at).patch();
    patch.retain(|k, v| trip.get(k).unwrap_or(&J::Null) != v);
    if patch.is_empty()
        || !patch
            .get("distance_m")
            .and_then(J::as_str)
            .is_none_or(fits_distance)
    {
        return Ok(None);
    }
    db.apply_checked(&[Op::Patch {
        model: policy::TRIP.into(),
        id: id.to_string(),
        patch: patch.clone(),
        expect: vec![
            ("state".into(), J::from(st)),
            ("started_at".into(), J::from(started_at)),
        ],
    }])
    .map_err(|e| match e {
        ApplyError::Conflict { .. } => errors::coded(
            code::STATE_CONFLICT,
            "the trip changed while its distance was counted again; send the update again",
        ),
        ApplyError::Storage(e) => e,
    })?;
    Ok(Some(patch))
}

pub(crate) fn run(
    db: &Db,
    clock: &Clock,
    action: &'static str,
    input: &Value,
) -> Result<Value, String> {
    let id = text(input, "id");
    let Some(mut trip) = db.get(policy::TRIP, &id)? else {
        return Err(policy::no_such(policy::TRIP, &id));
    };
    // The reason that came with reject or discard (D95 `needs`) is written with the action.
    let reason = policy::reason_in(action, input)?;
    if let Some((field, r)) = &reason {
        trip.insert((*field).into(), J::from(r.clone()));
    }
    // The dispatcher has checked the group and the guard the policy; this is the same decision
    // again on the record as it is now, with the roles the guard decided for the caller (a plan
    // that was approved later runs as the agent that proposed it) and the standing of the person
    // who approved it.
    let who = Who::from_input(input);
    let approver = policy::Approver::of(input);
    if let Some(a) = &approver {
        a.check(action, &id, &trip)?;
    }
    let approver = approver.map(|a| a.who.id);
    policy::check_action(action, &who, approver.as_deref(), &trip)?;
    let decider = approver.clone().unwrap_or_else(|| who.id.clone());
    let mut patch = match action {
        "end" => end(db, &id, &trip, input)?,
        _ => Fields::new(),
    };
    let to = match action {
        "end" | "reopen" => policy::ENDED,
        "submit" => policy::IN_REVIEW,
        "confirm" => policy::CONFIRMED,
        "reject" => policy::REJECTED,
        _ => policy::DISCARDED,
    };
    patch.insert("state".into(), J::from(to));
    if let Some((field, r)) = reason {
        patch.insert(field.into(), J::from(r));
    }
    match action {
        "submit" => {
            // A reason from an earlier round must not stand for this one.
            patch.insert("reject_reason".into(), J::Null);
        }
        "confirm" => {
            // A reason typed for a reject that was cancelled (the form saved it) is not part of a
            // confirmed trip.
            patch.insert("reject_reason".into(), J::Null);
            patch.insert("confirmed_at".into(), J::from(now_canonical(clock)?));
            patch.insert("reviewed_by".into(), J::from(decider.clone()));
        }
        "reject" => {
            patch.insert("reviewed_by".into(), J::from(decider.clone()));
        }
        _ => {}
    }
    // A private trip keeps its distance and its times, not its route: the points and the start and
    // end positions go in the same step as the state leaves `recording` (PT, owner answer of
    // 2026-11-18). While it records, the points are needed to count the distance at `end`.
    let route = if policy::text(&trip, "purpose") == policy::PRIVATE && to != policy::RECORDING {
        drop_route(db, &id, &trip, &mut patch)?
    } else {
        Vec::new()
    };
    let mut batch = vec![Op::Patch {
        model: policy::TRIP.into(),
        id: id.clone(),
        patch: patch.clone(),
        expect: vec![("state".into(), J::from(policy::state(&trip)))],
    }];
    batch.extend(route);
    if action == "discard_stuck" {
        // Who discarded it is in the log, written in the same batch as the discard (no change
        // history keeps it yet, D75 is not active): the entry exists exactly when the discard
        // does, and a refused batch leaves neither.
        batch.push(obop_commands::audit::event_op(
            u64::try_from(clock() / 1_000_000).unwrap_or(0),
            policy::text(&trip, "driver"),
            "mileage_discard_stuck",
            &decider,
            &format!(
                "discard_stuck of trip {id}, which was {}",
                policy::state(&trip)
            ),
        ));
    }
    db.apply_checked(&batch).map_err(|e| match e {
        ApplyError::Conflict { .. } => errors::coded(
            code::STATE_CONFLICT,
            &format!("the trip changed while {action} ran; nothing was changed"),
        ),
        // A store fault keeps its own words, so that every surface answers it as a 503 (D74).
        ApplyError::Storage(e) => e,
    })?;
    // The trip as it is now: what was read inside the lock, with the write on top (no other
    // write of it can land in between, and a second read would only repeat this one).
    for (k, v) in patch {
        trip.insert(k, v);
    }
    answer(db, &who, &id, trip)
}

/// What a private trip leaves behind of its route: the start and end positions are cleared in
/// `patch`, and the answer is the deletes of its points. The distance, the times and the checks
/// stay. When points go, the integrity flags say so (`route_removed:N`), so that a trip made
/// business again afterwards reaches the review with no route and the reviewer is told why,
/// never that the track is clean. Nothing else deletes a point: the commands refuse it for
/// everyone.
fn drop_route(db: &Db, id: &str, trip: &Fields, patch: &mut Fields) -> Result<Vec<Op>, String> {
    for f in policy::TRIP_POSITIONS {
        patch.insert(f.into(), J::Null);
    }
    let deletes: Vec<Op> = db
        .find(policy::POINT, "trip", &J::from(id))?
        .into_iter()
        .map(|(point, _)| Op::Delete {
            model: policy::POINT.into(),
            id: point,
        })
        .collect();
    if !deletes.is_empty() {
        let flags = match patch.get("integrity") {
            Some(J::String(t)) => t.clone(),
            _ => policy::text(trip, "integrity").to_string(),
        };
        let mut flags: Vec<String> = flags
            .split_whitespace()
            .filter(|f| !f.starts_with("route_removed:"))
            .map(str::to_string)
            .collect();
        flags.push(format!("route_removed:{}", deletes.len()));
        patch.insert("integrity".into(), J::from(flags.join(" ")));
    }
    Ok(deletes)
}

/// Removes the route of a stored trip that is private and no longer recording, in one batch that
/// holds only while the trip is still private in the same state. `None` when it holds no route.
fn clear_route(db: &Db, id: &str, trip: &Fields) -> Result<Option<Fields>, String> {
    let st = policy::state(trip);
    if policy::text(trip, "purpose") != policy::PRIVATE || st == policy::RECORDING {
        return Ok(None);
    }
    let mut patch = Fields::new();
    let route = drop_route(db, id, trip, &mut patch)?;
    let holds = !route.is_empty()
        || policy::TRIP_POSITIONS
            .iter()
            .any(|f| !matches!(trip.get(*f), None | Some(J::Null)));
    if !holds {
        return Ok(None);
    }
    let mut batch = vec![Op::Patch {
        model: policy::TRIP.into(),
        id: id.to_string(),
        patch: patch.clone(),
        expect: vec![
            ("state".into(), J::from(st)),
            ("purpose".into(), J::from(policy::PRIVATE)),
        ],
    }];
    batch.extend(route);
    db.apply_checked(&batch).map_err(|e| match e {
        ApplyError::Conflict { .. } => errors::coded(
            code::STATE_CONFLICT,
            "the trip changed while its route was removed; send the update again",
        ),
        ApplyError::Storage(e) => e,
    })?;
    Ok(Some(patch))
}

/// After an `update`: a trip whose start was written is measured again (`remeasure`), and a trip
/// that is private and no longer recording holds no route. This is where a driver who marks an
/// ended or rejected trip private loses its route, in the call that marks it (under the
/// dispatcher's lock, as the update itself); a later update finds nothing left to drop. The answer
/// is then the trip without the positions, with no points.
pub(crate) fn after_update(db: &Db, input: &Value, mut out: Value) -> Result<Value, String> {
    let id = text(input, "id");
    let Some(mut trip) = db.get(policy::TRIP, &id)? else {
        return Ok(out);
    };
    if matches!(input, Value::Map(m) if m.contains_key("started_at"))
        && let Some(patch) = remeasure(db, &id, &trip)?
    {
        if let Value::Map(m) = &mut out {
            // Only where the answer shows the stored value: a masked one stays masked.
            for (k, v) in &patch {
                let was = Value::from_json(trip.get(k).unwrap_or(&J::Null));
                if m.get(k) == Some(&was) {
                    m.insert(k.clone(), Value::from_json(v));
                }
            }
        }
        trip.extend(patch);
    }
    if policy::text(&trip, "purpose") != policy::PRIVATE
        || policy::state(&trip) == policy::RECORDING
    {
        return Ok(out);
    }
    let patch = clear_route(db, &id, &trip)?;
    if let Value::Map(m) = &mut out {
        for f in policy::TRIP_POSITIONS {
            if m.contains_key(f) {
                m.insert(f.into(), Value::Null);
            }
        }
        if m.contains_key("point_count") {
            m.insert("point_count".into(), Value::Int(0));
        }
        if m.contains_key("max_seq") {
            m.insert("max_seq".into(), Value::Null);
        }
        if let Some(J::String(flags)) = patch.as_ref().and_then(|p| p.get("integrity"))
            && m.contains_key("integrity")
        {
            m.insert("integrity".into(), Value::Text(flags.clone()));
        }
    }
    Ok(out)
}

/// Private trips stored before a private trip lost its route (by an earlier build of the module)
/// keep their points. Every private trip that is no longer recording loses its route as
/// `after_update` would remove it. A trip that changes in between is left as it is and counted in
/// the second number (cleared, left).
pub fn drop_private_routes(db: &Db) -> Result<(usize, usize), String> {
    let mut cleared = 0;
    let mut left = 0;
    for (id, trip) in db.find(policy::TRIP, "purpose", &J::from(policy::PRIVATE))? {
        match clear_route(db, &id, &trip) {
            Ok(Some(_)) => cleared += 1,
            Ok(None) => {}
            Err(e) if e.starts_with(code::STATE_CONFLICT) => left += 1,
            Err(e) => return Err(e),
        }
    }
    Ok((cleared, left))
}

/// The answer of an action: the trip as `get` gives it (its computed fields filled in), as the
/// write left it, so that the answer is the record the OpenAPI document names (L21). A caller
/// who may no longer read the trip after the action (a reviewer who reopened it) gets its `id`
/// and `state` only, and the start and end are left out for anyone but the driver and an
/// administrator, as `get` leaves them out (M6; `audit.rs`). An administrator reads them with
/// `get`, which logs the read; the answer of an action does not carry them, so it needs no entry.
fn answer(db: &Db, who: &Who, id: &str, mut trip: Fields) -> Result<Value, String> {
    if !policy::may_see_trip(who, &trip) {
        return Ok(Value::map([
            ("id", Value::text(id)),
            ("state", Value::text(policy::state(&trip))),
        ]));
    }
    let points = db.find(policy::POINT, "trip", &J::from(id))?;
    let max_seq = points
        .iter()
        .filter_map(|(_, p)| p.get("seq").and_then(J::as_i64))
        .max();
    trip.insert("point_count".into(), J::from(points.len()));
    trip.insert("max_seq".into(), max_seq.map_or(J::Null, J::from));
    trip.insert("reviewable".into(), J::from(policy::reviewable_trip(&trip)));
    if !policy::owns(who, &trip) {
        for f in policy::TRIP_POSITIONS {
            trip.remove(f);
        }
    }
    let mut out: HashMap<String, Value> = trip
        .iter()
        .map(|(k, v)| (k.clone(), Value::from_json(v)))
        .collect();
    out.insert("id".into(), Value::text(id));
    Ok(Value::Map(out.into_iter().collect()))
}

/// Bind the seven actions. The guards of the registry (the `from` state, visibility) and of
/// `guards.rs` run before these.
/// A trip ends after it starts (docs/spec/mobile.md 5.4): an `update` that writes either of the two
/// times is refused when they would be the other way round. A model rule cannot say it, because the
/// times are personal data, which a rule may not read.
fn times_in_order(db: Db) -> Guard {
    Box::new(move |_, input| {
        let (start, end) = (text(input, "started_at"), text(input, "ended_at"));
        if start.is_empty() && end.is_empty() {
            return Ok(Verdict::default());
        }
        let Some(trip) = db.get(policy::TRIP, &text(input, "id"))? else {
            return Ok(Verdict::default());
        };
        let or_stored = |given: String, k: &str| {
            if given.is_empty() {
                micros(policy::text(&trip, k))
            } else {
                micros(&given)
            }
        };
        match (or_stored(start, "started_at"), or_stored(end, "ended_at")) {
            (Some(start), Some(end)) if end < start => Err(errors::coded(
                code::ASSERTION_FAILED,
                "a trip ends after it starts: ended_at cannot be before started_at",
            )),
            _ => Ok(Verdict::default()),
        }
    })
}

pub fn install(d: &Dispatcher, module: &Module, db: Db, clock: Clock) {
    // Runs after the guard of `guards.rs`, which has shown that the caller may change the trip.
    let update = format!("{}.update", policy::TRIP);
    d.add_guard(&module.id, &update, true, times_in_order(db.clone()));
    for action in policy::ACTIONS {
        let (db, clock) = (db.clone(), clock.clone());
        d.register_with_actor(
            module,
            policy::TRIP,
            action,
            Box::new(move |input| run(&db, &clock, action, input)),
        );
    }
}
