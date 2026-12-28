//! The model `job` (D100, J3): the jobs of the store as the Jobs page reads them, and the command
//! `revive` for a dead one. Jobs are made by code (`JobStore::enqueue`) and by schedules; the
//! model has no create, update or delete.
//!
//! A list holds every dead letter and every running job (each up to 1,000), the newest 500 that
//! wait and the newest 200 that finished, so that what an operator must act on is never cut off
//! by a long history of done jobs.

use crate::{ADMIN, Jobs, failed, instant, map, now_secs, t, txt, with_id};
use obop_commands::{Actor, Dispatcher, Store, Value, audit};
use obop_jobs::{Job, JobStore, State};
use obop_registry::{CommandDef, FieldDef as F, FieldKind, ModelDef, Module};
use obop_storage::Fields;
use obop_types::DataClass::Internal;
use serde_json::{Value as J, json};
use std::collections::BTreeSet;
use std::sync::Arc;

pub const JOB: &str = "job";

/// Why nobody makes, changes or removes a job by hand.
const BY_CODE: &str =
    "jobs are made by code and by schedules, not by hand; a dead job can be revived";

/// How many of each group a list holds.
const DEAD_CAP: usize = 1_000;
const RUNNING_CAP: usize = 1_000;
const QUEUED_CAP: usize = 500;
const DONE_CAP: usize = 200;

pub(crate) fn model() -> ModelDef {
    let count =
        |name: &'static str, desc: &'static str| t(name, desc).kind(FieldKind::Number).readonly();
    let when = |name: &'static str, desc: &'static str| t(name, desc).datetime().readonly();
    ModelDef {
        name: JOB,
        description: "A unit of background work: a queue, a kind, an input and a state. Made by code and by schedules, never by hand. The id of a record is the job id",
        read_group: ADMIN,
        write_group: ADMIN,
        access: None,
        fields: vec![
            t("queue", "The queue the job is in").readonly(),
            t("kind", "What the job does: the kind a handler is registered for").readonly(),
            t("state", "queued waits for its time, running is held by a worker, done finished, dead failed for good or ran out of retries")
                .select(&["queued", "running", "done", "dead"])
                .readonly(),
            count("priority", "Higher runs first"),
            when("run_at", "When the job is due"),
            count("attempts", "Attempts started so far"),
            count("failures", "Failed attempts since the last progress or revive"),
            count("max_attempts", "How many failed attempts end in a dead letter"),
            count("fence", "Counts the claims of the job; a holder's writes name the fence it was given"),
            t("lease_owner", "The worker that holds the job").readonly(),
            when("lease_until", "When the lease of the holder runs out unless it is renewed"),
            t("last_error", "Why the latest failed attempt failed").readonly(),
            t("dead_reason", "Why the job failed for good").readonly(),
            t("key", "The idempotency key, when the job has one").readonly(),
            F::new(
                "payload",
                "The input of the job, as JSON text. Ids and cursors, never personal data; shown to jobs administrators only",
                Internal,
                false,
                ADMIN,
            )
            .kind(FieldKind::LongText)
            .readonly(),
            when("recorded_at", "When the job was made"),
            when("modified_at", "When the job last changed"),
            when("finished_at", "When the job reached done or dead"),
        ],
        commands: vec![
            // Running a dead job again is starting work: a person approves what an agent proposes.
            CommandDef::new(
                "revive",
                "Run a job that failed for good again: it goes back in its queue, due now, with a fresh failure budget",
                ADMIN,
            )
            .transition("state", Some("dead"), "queued")
            .approval(),
        ],
        ext: Default::default(),
    }
}

fn fields_of(j: &Job) -> Fields {
    let mut f = Fields::new();
    let mut put = |k: &str, v: J| {
        if !v.is_null() {
            f.insert(k.into(), v);
        }
    };
    put("queue", json!(j.queue));
    put("kind", json!(j.kind));
    put("state", json!(j.state.as_str()));
    put("priority", json!(j.priority));
    put("run_at", instant(j.run_at_ms));
    put("attempts", json!(j.attempts));
    put("failures", json!(j.failures));
    put("max_attempts", json!(j.max_attempts));
    put("fence", json!(j.fence));
    put("lease_owner", json!(j.lease_owner));
    if j.state == State::Running {
        put("lease_until", instant(j.lease_until_ms));
    }
    put("last_error", json!(j.last_error));
    put("dead_reason", json!(j.dead_reason));
    if let Some(k) = &j.key {
        put("key", json!(k));
    }
    put("payload", json!(j.payload.to_string()));
    put("recorded_at", instant(j.created_ms));
    put("modified_at", instant(j.updated_ms));
    put("finished_at", instant(j.finished_ms));
    f
}

fn rows_of(store: &dyn JobStore) -> Result<Vec<(String, Fields)>, String> {
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for (state, cap) in [
        (State::Dead, DEAD_CAP),
        (State::Running, RUNNING_CAP),
        (State::Queued, QUEUED_CAP),
        (State::Done, DONE_CAP),
    ] {
        for j in store.jobs(Some(state), None, cap).map_err(failed)? {
            if seen.insert(j.id.clone()) {
                rows.push((j.id.clone(), fields_of(&j)));
            }
        }
    }
    Ok(rows)
}

fn read_one(store: &dyn JobStore, id: &str) -> Result<Value, String> {
    match store.get(id).map_err(failed)? {
        Some(j) => Ok(with_id(&j.id, &fields_of(&j))),
        None => Err(obop_commands::errors::no_record(JOB, id)),
    }
}

pub(crate) fn register(d: &Arc<Dispatcher>, store: &Store, jobs: &Arc<Jobs>, m: &Module) {
    let backend = store.backend();
    let def = m
        .models
        .iter()
        .find(|x| x.name == JOB)
        .expect("declared")
        .clone();

    let j = jobs.clone();
    d.register(
        m,
        JOB,
        "get",
        Box::new(move |input| {
            let id = txt(map(input)?, "id").to_string();
            match j.current() {
                Some(s) => read_one(&*s, &id),
                None => Err(obop_commands::errors::no_record(JOB, &id)),
            }
        }),
    );
    let (j, dd, st, w) = (jobs.clone(), def.clone(), store.clone(), Arc::downgrade(d));
    d.register_with_actor(
        m,
        JOB,
        "list",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            let rows = j.current().map_or(Ok(Vec::new()), |s| rows_of(&*s))?;
            Ok(Value::List(d.list_rows(&st, &dd, input, rows)?))
        }),
    );
    let (j, dd, st, w) = (jobs.clone(), def.clone(), store.clone(), Arc::downgrade(d));
    d.register_with_actor(
        m,
        JOB,
        "search",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            let rows = j.current().map_or(Ok(Vec::new()), |s| rows_of(&*s))?;
            d.search_rows(&st, &dd, input, rows)
        }),
    );
    for name in ["create", "bulk_create", "update", "delete"] {
        d.register(m, JOB, name, Box::new(|_| Err(BY_CODE.into())));
        // For everyone, so that the metadata offers none of them (U031).
        d.refuse_always(&m.id, &format!("{JOB}.{name}"), BY_CODE);
    }

    let (j, b) = (jobs.clone(), backend);
    d.register_with_actor(
        m,
        JOB,
        "revive",
        Box::new(move |input| {
            let who = Actor::from_input(input);
            let id = txt(map(input)?, "id");
            let s = j.get()?;
            // An id that names no job answers as `job.get` does.
            let Some(old) = s.get(id).map_err(failed)? else {
                return Err(obop_commands::errors::no_record(JOB, id));
            };
            s.revive(id).map_err(failed)?;
            audit::record_event(
                &*b,
                now_secs(),
                id,
                "job_revived",
                &who.caller,
                &format!("{} in {}: {}", old.kind, old.queue, old.dead_reason),
            );
            read_one(&*s, id)
        }),
    );
}
