//! The model `queue` (D100, J3): the queues that have a job or a pause, with their counts, and the
//! commands `pause` and `resume`. A queue exists when a job names it; the model has no create,
//! update or delete.

use crate::{ADMIN, Jobs, M, failed, instant, map, now_secs, present, t, txt, with_id};
use obop_commands::{Actor, Dispatcher, Store, Value, audit};
use obop_jobs::{JobStore, QueueStats};
use obop_registry::{CommandDef, FieldKind, ModelDef, ModelUi, Module};
use obop_storage::Fields;
use serde_json::json;
use std::sync::Arc;

pub const QUEUE: &str = "queue";

/// Why nobody makes, changes or removes a queue by hand.
const BY_NAMING: &str = "a queue exists when a job names it: it is not made, changed or removed by hand; pause and resume it";

pub(crate) fn model() -> ModelDef {
    let count =
        |name: &'static str, desc: &'static str| t(name, desc).kind(FieldKind::Number).readonly();
    ModelDef {
        name: QUEUE,
        description: "A queue of background jobs: how many are waiting, running, done and dead, and whether claims are paused. A queue exists when a job names it; the id of a record is its name",
        read_group: ADMIN,
        write_group: ADMIN,
        access: None,
        fields: vec![
            t("name", "The name of the queue").readonly(),
            t("paused", "A paused queue is not claimed: its jobs wait, new jobs are still accepted and running jobs finish")
                .kind(FieldKind::Bool)
                .readonly(),
            t("paused_reason", "Why it was paused").readonly(),
            t("reason", "Input of pause: why the queue is paused; stored as paused_reason"),
            count("queued", "Jobs that wait to run"),
            count("running", "Jobs a worker holds now"),
            count("done", "Jobs that finished"),
            count("dead", "Dead letters: jobs that ran out of retries or failed for good. Revive one from the job"),
            t("oldest_queued", "When the oldest waiting job is due; a date long ago means the queue is behind")
                .datetime()
                .readonly(),
        ],
        commands: vec![
            // Stopping work is the safe direction and a kill switch: an agent may do it without a
            // person's approval. Starting it again needs one.
            CommandDef::new(
                "pause",
                "Stop claims from a queue; the reason is kept. Jobs still arrive and running jobs finish",
                ADMIN,
            )
            .needs(&["reason"]),
            CommandDef::new("resume", "Let a paused queue be claimed again", ADMIN).approval(),
        ],
        ext: Default::default(),
    }
    // Its name, not the date of its oldest waiting job (U048).
    .with_ui(ModelUi {
        title: Some("{name}".into()),
        ..ModelUi::default()
    })
}

fn fields_of(q: &QueueStats) -> Fields {
    let mut f = Fields::new();
    f.insert("name".into(), json!(q.queue));
    f.insert("paused".into(), json!(q.paused));
    f.insert("paused_reason".into(), json!(q.pause_reason));
    f.insert("queued".into(), json!(q.queued));
    f.insert("running".into(), json!(q.running));
    f.insert("done".into(), json!(q.done));
    f.insert("dead".into(), json!(q.dead));
    if let Some(ms) = q.oldest_queued_ms {
        let at = instant(ms);
        if !at.is_null() {
            f.insert("oldest_queued".into(), at);
        }
    }
    f
}

fn rows_of(store: &dyn JobStore) -> Result<Vec<(String, Fields)>, String> {
    Ok(store
        .stats()
        .map_err(failed)?
        .iter()
        .map(|q| (q.queue.clone(), fields_of(q)))
        .collect())
}

fn one(store: &dyn JobStore, name: &str) -> Result<Value, String> {
    store
        .stats()
        .map_err(failed)?
        .iter()
        .find(|q| q.queue == name)
        .map(|q| with_id(&q.queue, &fields_of(q)))
        .ok_or_else(|| obop_commands::errors::no_record(QUEUE, name))
}

pub(crate) fn register(d: &Arc<Dispatcher>, store: &Store, jobs: &Arc<Jobs>, m: &Module) {
    let backend = store.backend();
    let def = m
        .models
        .iter()
        .find(|x| x.name == QUEUE)
        .expect("declared")
        .clone();

    let j = jobs.clone();
    d.register(
        m,
        QUEUE,
        "get",
        Box::new(move |input| {
            let name = txt(map(input)?, "id").to_string();
            match j.current() {
                Some(s) => one(&*s, &name),
                None => Err(obop_commands::errors::no_record(QUEUE, &name)),
            }
        }),
    );
    let (j, dd, st, w) = (jobs.clone(), def.clone(), store.clone(), Arc::downgrade(d));
    d.register_with_actor(
        m,
        QUEUE,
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
        QUEUE,
        "search",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            let rows = j.current().map_or(Ok(Vec::new()), |s| rows_of(&*s))?;
            d.search_rows(&st, &dd, input, rows)
        }),
    );
    for name in ["create", "bulk_create", "update", "delete"] {
        d.register(m, QUEUE, name, Box::new(|_| Err(BY_NAMING.into())));
        // For everyone, so that the metadata offers none of them (U031).
        d.refuse_always(&m.id, &format!("{QUEUE}.{name}"), BY_NAMING);
    }

    let (j, b) = (jobs.clone(), backend.clone());
    d.register_with_actor(
        m,
        QUEUE,
        "pause",
        Box::new(move |input| {
            let who = Actor::from_input(input);
            let m: &M = map(input)?;
            let name = txt(m, "id");
            let reason = if present(m, "reason") {
                txt(m, "reason")
            } else {
                ""
            };
            let s = j.get()?;
            s.pause(name, &who.caller, reason).map_err(failed)?;
            audit::record_event(
                &*b,
                now_secs(),
                name,
                "queue_paused",
                &who.caller,
                &format!("reason: {reason}"),
            );
            one(&*s, name)
        }),
    );
    let (j, b) = (jobs.clone(), backend);
    d.register_with_actor(
        m,
        QUEUE,
        "resume",
        Box::new(move |input| {
            let who = Actor::from_input(input);
            let name = txt(map(input)?, "id");
            let s = j.get()?;
            // A queue that does not exist is an error and leaves nothing in the security log.
            one(&*s, name)?;
            s.resume(name).map_err(failed)?;
            audit::record_event(&*b, now_secs(), name, "queue_resumed", &who.caller, "");
            one(&*s, name)
        }),
    );
}
