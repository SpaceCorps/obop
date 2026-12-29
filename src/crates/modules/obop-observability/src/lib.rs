//! First-party observability. Delivery credentials grant no command access.
//! Only the source and dashboard definitions are ordinary business records.
use obop_commands::{Actor, Dispatcher, Store, Value, audit};
use obop_registry::{
    Access, CommandDef, FieldDef as F, FieldKind, ModelDef, ModelUi, Module, ModuleMeta,
};
use obop_storage::{Backend, Result};
use obop_types::DataClass::Internal;
use serde_json::{Value as J, json};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

mod query;
mod series;

const READ: &str = "observability.user";
const MANAGE: &str = "observability.manager";
const SOURCE: &str = "observation_source";
const BOARD: &str = "observation_board";
const OBS: &str = "observation";

fn text(name: &'static str, desc: &'static str) -> F {
    F::new(name, desc, Internal, false, READ)
}
fn config(
    name: &'static str,
    description: &'static str,
    fields: Vec<F>,
    access: Option<Access>,
) -> ModelDef {
    ModelDef {
        name,
        description,
        read_group: READ,
        write_group: if name == BOARD { READ } else { MANAGE },
        access,
        fields,
        commands: vec![],
        ext: Default::default(),
    }
    .with_ui(ModelUi {
        title: Some("{title}".into()),
        menu: Some("configuration".into()),
        ..Default::default()
    })
}

pub fn module() -> Module {
    let source = config(
        SOURCE,
        "A project sending observations",
        vec![
            text("title", "Project name").required().unique(),
            text(
                "origin",
                "Browser collection only from this exact origin, including scheme and port. Leave blank for server only",
            ),
            text("paused", "Suspend all ingestion")
                .kind(FieldKind::Bool)
                .default_bool(false),
        ],
        None,
    );
    let board = config(
        BOARD,
        "A saved observability dashboard",
        vec![
            text("title", "Dashboard title").required(),
            F::new(
                "owner",
                "Login of the dashboard owner",
                Internal,
                true,
                READ,
            )
            .required()
            .default_value("$user"),
            F::new(
                "members",
                "Logins to share the board with, separated by commas",
                Internal,
                true,
                READ,
            ),
            text(
                "widgets",
                "Ordered tiles with source, query, display and size",
            )
            .kind(FieldKind::Json)
            .required(),
        ],
        Some(Access {
            own: Some("owner"),
            shared_with: Some("members"),
            ..Default::default()
        }),
    );
    let model = ModelDef {
        name: OBS,
        description: "Incoming signals and time series reports",
        read_group: READ,
        write_group: MANAGE,
        access: None,
        fields: vec![
            text("source", "Source record id"),
            text(
                "sample",
                "One signal: kind, name, optional value, tags, level and message",
            )
            .kind(FieldKind::Json),
            text(
                "request",
                "Report options: source, hours or from_ms and to_ms, queries, search and level",
            )
            .kind(FieldKind::Json),
            text("result", "Report, source receipt or ingestion timestamp")
                .kind(FieldKind::Json)
                .readonly(),
            F::new(
                "write_key",
                "Server credential returned only at rotation",
                Internal,
                false,
                MANAGE,
            )
            .hidden()
            .readonly(),
        ],
        commands: vec![
            CommandDef::new("ingest", "Record one sample for a source", MANAGE).of_model(),
            CommandDef::new(
                "query",
                "Discover signals and aggregate a batch of dashboard queries",
                READ,
            )
            .of_model(),
            CommandDef::new(
                "logs",
                "Search recent log messages by source, level, text and time",
                READ,
            )
            .of_model(),
            CommandDef::new(
                "rotate",
                "Issue a write key for one source and invalidate its previous key",
                MANAGE,
            )
            .of_model()
            .approval(),
            CommandDef::new("revoke", "Revoke a source write key", MANAGE)
                .of_model()
                .approval(),
        ],
        ext: Default::default(),
    };
    Module {
        id: "observability".into(),
        name: "Observability".into(),
        models: vec![source, board, model],
        network_destinations: vec![],
        description:
            "Monitor projects with custom metrics, events, structured logs and shared dashboards."
                .into(),
        translations: Default::default(),
        meta: ModuleMeta::first_party(
            "Metrics, events, logs and dashboards for your projects.",
            &["platform"],
            &["monitoring", "metrics", "logs"],
            "chart",
            &[],
        )
        .home("overview"),
    }
    .translated(&[
        include_str!("../../../../packages/labels/en/observability.toml"),
        include_str!("../../../../packages/labels/de/observability.toml"),
        include_str!("../../../../packages/labels/fr/observability.toml"),
        include_str!("../../../../packages/labels/pl/observability.toml"),
        include_str!("../../../../packages/labels/fi/observability.toml"),
        include_str!("../../../../packages/labels/sv/observability.toml"),
        include_str!("../../../../packages/labels/es/observability.toml"),
    ])
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn key(id: &str) -> String {
    format!("obs:key:{id}")
}
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for b in bytes {
        write!(out, "{b:02x}").unwrap();
    }
    out
}
fn digest(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}
fn source(db: &dyn Backend, id: &str) -> Result<J> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err("invalid source".into());
    }
    db.get(SOURCE, id)?
        .map(J::Object)
        .ok_or("unknown source".into())
}

pub fn register(d: &Dispatcher, store: &Store) {
    let mut m = module();
    // The computed observation model must never acquire generic CRUD.
    m.models.retain(|model| model.name != OBS);
    d.register_crud(&m, store);
    let m = module();
    for op in ["query", "logs"] {
        let db = store.backend();
        d.register_read(
            &m,
            OBS,
            op,
            Box::new(move |input| {
                let report = query::run(&*db, &input.to_json()["request"], now(), op == "logs")?;
                Ok(Value::from_json(&json!({"result":report})))
            }),
        );
    }
    for op in ["rotate", "revoke", "ingest"] {
        let db = store.backend();
        d.register_with_actor(
            &m,
            OBS,
            op,
            Box::new(move |input| {
                let body = input.to_json();
                let id = body["source"].as_str().ok_or("source is required")?;
                let project = source(&*db, id)?;
                let time = now();
                if op == "ingest" {
                    series::append(&*db, id, &project, &body["sample"], time, "command")?;
                    return Ok(Value::from_json(&json!({"result":{"at":time}})));
                }
                let mut answer = json!({"result":{"source":id}});
                if op == "rotate" {
                    let mut bytes = [0u8; 32];
                    getrandom::fill(&mut bytes).map_err(|_| "cannot generate credential")?;
                    let secret = format!("obs_{}", hex(&bytes));
                    db.kv_put(&key(id), &digest(&secret), None)?;
                    answer["write_key"] = J::String(secret);
                } else {
                    db.kv_delete(&key(id))?;
                }
                audit::record_event(
                    &*db,
                    time / 1000,
                    id,
                    &format!("observation_{op}"),
                    &Actor::from_input(input).caller,
                    "Source write credential",
                );
                Ok(Value::from_json(&answer))
            }),
        );
    }
}

/// A public browser submission is always distinguishable from a server measurement.
pub fn collect(
    db: &dyn Backend,
    id: &str,
    origin: Option<&str>,
    secret: Option<&str>,
    sample: &J,
) -> Result<()> {
    let project = source(db, id)?;
    let channel = if let Some(token) = secret {
        if !token.starts_with("obs_") || db.kv_get(&key(id))?.as_deref() != Some(&digest(token)) {
            return Err("unauthorized".into());
        }
        "server"
    } else {
        let site = origin
            .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
            .ok_or("unauthorized")?;
        if project["origin"] != site || sample["kind"] == "log" {
            return Err("unauthorized".into());
        }
        "web"
    };
    series::append(db, id, &project, sample, now(), channel)
}

#[cfg(test)]
mod tests;
