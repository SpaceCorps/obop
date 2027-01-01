//! Owner-only portability jobs, deliberately separate from operator backups.
//! The response is bound to the person and their fresh session, even on a different web node.

mod archive;
mod cli;
mod snapshot;
#[cfg(test)]
mod tests;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use obop_commands::{Dispatcher, Principal, Store, Value, Verdict, audit};
use obop_keys::KeyRing;
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef, Module};
use obop_storage::Backend;
use obop_types::DataClass;
use serde_json::{Value as J, json};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) use cli::run;

const OWNER: &str = "api.export_owner";
const TTL: u64 = 2 * 60 * 60;
const STEP_UP: &str = "step_up_required: sign in again and start the export within five minutes";
const GONE: &str = "no such business export in this session";
const CHUNK: usize = 192 * 1024;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn model() -> ModelDef {
    let field =
        |key, description| FieldDef::new(key, description, DataClass::Internal, false, OWNER);
    ModelDef {
        name: "business",
        description: "Private export of this business for the person holding api.export_owner",
        read_group: OWNER,
        write_group: OWNER,
        access: None,
        ext: obop_registry::ModelExt {
            commands_only: true,
            ..Default::default()
        },
        fields: vec![
            field("state", "running, ready or failed"),
            field("expires_at", "Time the download expires in UTC"),
            field("chunks", "Number of parts of the TAR file").kind(FieldKind::Number),
            field("part", "Zero-based part number").kind(FieldKind::Number),
            field("bytes", "Size of the TAR file in bytes").kind(FieldKind::Number),
            field("sha256", "SHA-256 of the entire TAR file"),
            field("data", "One part in base64, for the requesting person only"),
            field("wait", "Wait for completion in this process").kind(FieldKind::Bool),
        ],
        commands: vec![
            CommandDef::new(
                "export",
                "Start a private export with a fresh session. Pass wait=true for a local CLI call",
                OWNER,
            )
            .of_model(),
            CommandDef::new(
                "status",
                "Check an export by id with the session that requested it",
                OWNER,
            ),
            CommandDef::new(
                "download",
                "Read part of a ready TAR by id and zero-based part",
                OWNER,
            ),
        ],
    }
}

fn authorize(
    db: &Arc<dyn Backend>,
    principal: &Principal,
    input: &Value,
    command: &str,
) -> Result<Verdict, String> {
    if !principal.is_person() || !principal.holds_directly(OWNER) {
        return Err("a person with an explicit api.export_owner grant is required".into());
    }
    let Value::Map(mut args) = input.clone() else {
        return Err(STEP_UP.into());
    };
    if command == "status" && !args.contains_key("id") {
        return Ok(Verdict {
            input: Some(Value::map([])),
            ..Default::default()
        });
    }
    // Re-resolve at each part. Long-lived MCP and CLI sessions cannot outlive offboarding.
    let hash = obop_commands::session::fingerprint().ok_or(STEP_UP)?;
    let auth = obop_auth::Auth::new(db.clone());
    if !auth
        .try_principal(&principal.id)?
        .is_some_and(|p| p.holds_directly(OWNER))
    {
        return Err(STEP_UP.into());
    }
    let token = db.get("auth_token", &hash)?.ok_or(STEP_UP)?;
    if token.get("owner").and_then(J::as_str) != Some(principal.id.as_str())
        || token.get("kind").and_then(J::as_str) != Some("user")
        || token.get("revoked").and_then(J::as_bool) != Some(false)
        || token.get("limited").and_then(J::as_bool) != Some(false)
        || token
            .get("expires_at")
            .and_then(J::as_u64)
            .is_none_or(|at| at <= now())
        || token.get("label").and_then(J::as_str) != Some("session")
        || (command == "export"
            && token
                .get("created_at")
                .and_then(J::as_u64)
                .and_then(|at| now().checked_sub(at))
                .is_none_or(|age| age > 300))
    {
        return Err(STEP_UP.into());
    }
    // Never pass the credential to a handler, an observer, the audit trail or the job.
    let mut clean = std::collections::BTreeMap::new();
    for key in ["id", "part", "wait"] {
        if let Some(v) = args.remove(key) {
            clean.insert(key.into(), v);
        }
    }

    Ok(Verdict {
        input: Some(Value::Map(clean)),
        ..Default::default()
    })
}

pub(super) fn register(d: &Arc<Dispatcher>, store: &Store, platform: &Module) {
    for command in ["export", "status", "download"] {
        let start = command == "export";
        let db = store.backend();
        d.register_guard(
            &platform.id,
            &format!("business.{command}"),
            false,
            Box::new(move |p, input| authorize(&db, p, input, command)),
        );
        let weak = Arc::downgrade(d);
        let store = store.clone();
        let handler: obop_commands::Handler = Box::new(move |input| {
            let d = weak.upgrade().ok_or("instance is stopping")?;
            let (db, ring) = d.shared_parts().ok_or("export needs an instance key")?;
            let body = input.to_json();
            if command == "status" && body.get("id").is_none() {
                return Ok(Value::map([("id", Value::text("export_owner"))]));
            }
            let owner = body["_caller"].as_str().ok_or(STEP_UP)?;
            let hash = obop_commands::session::fingerprint().ok_or(STEP_UP)?;
            let session = hash.as_str();
            let value = if start {
                launch(
                    &d,
                    store.clone(),
                    ring,
                    owner,
                    session,
                    body["wait"] == true,
                )?
            } else {
                fetch(
                    db.as_ref(),
                    &ring,
                    owner,
                    session,
                    &body,
                    command == "download",
                )?
            };
            Ok(Value::from_json(&value))
        });
        if start {
            d.register(platform, "business", command, handler);
        } else {
            d.register_read(platform, "business", command, handler);
        }
    }
}

fn launch(
    d: &Dispatcher,
    store: Store,
    ring: KeyRing,
    owner: &str,
    session: &str,
    wait: bool,
) -> Result<J, String> {
    let db = store.backend();
    if db.counter_add(&format!("business_export:{owner}"), 60_000, false)? > 3 {
        return Err("wait a minute before starting another business export".into());
    }
    let lock = obop_storage::with_lock_wait(std::time::Duration::from_millis(100), || {
        db.lock("business.export")
    })?;
    let id = obop_keys::hex(&obop_keys::random::<16>());
    let key = format!("business_export:{id}");
    let expires = now() + TTL;
    let initial = json!({"id":id,"state":"running","expires_at":audit::rfc3339(expires)});
    let started = json!({"owner":owner,"session":session,"status":initial}).to_string();
    let schema = snapshot::Schema::new(d);
    audit::try_record_event(&*db, now(), owner, "export_requested", owner, &id)?;
    if !db.kv_put_new(&key, &started, Some(TTL * 1000))? {
        return Err("export id unavailable".into());
    }
    let owner = owner.to_string();
    let mut status = initial.clone();
    let run = move || -> Result<J, String> {
        let _lock = lock;
        let result = archive::create(&store, &ring, &schema, &id, expires);
        let kind = match result {
            Ok(info) => {
                status["state"] = json!("ready");
                status["chunks"] = json!(info.chunks);
                status["bytes"] = json!(info.bytes);
                status["sha256"] = json!(info.sha256);
                "export_ready"
            }
            Err(_) => {
                status["state"] = json!("failed");
                "export_failed"
            }
        };
        audit::try_record_event(&*db, now(), &owner, kind, &owner, &id)?;
        let mut job: J = serde_json::from_str(&started).map_err(|e| e.to_string())?;
        job["status"] = status.clone();
        if !db.kv_swap(&key, &started, &job.to_string())? {
            return Err(GONE.into());
        }
        Ok(status)
    };
    if wait {
        return run();
    }
    std::thread::Builder::new()
        .name("business-export".into())
        .spawn(move || {
            if run().is_err() {
                eprintln!("business export could not publish its result");
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(initial)
}

fn fetch(
    db: &dyn Backend,
    ring: &KeyRing,
    owner: &str,
    session: &str,
    body: &J,
    download: bool,
) -> Result<J, String> {
    let id = body["id"]
        .as_str()
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(GONE)?;
    let raw = db.kv_get(&format!("business_export:{id}"))?.ok_or(GONE)?;
    let job: J = serde_json::from_str(&raw).map_err(|_| GONE)?;
    if job["owner"] != owner || job["session"] != session {
        return Err(GONE.into());
    }
    let mut status = job["status"].clone();
    if download {
        let part = body["part"]
            .as_u64()
            .filter(|n| *n < status["chunks"].as_u64().unwrap_or_default())
            .ok_or("part unavailable")?;
        let key = format!("business_export:{id}:{part}");
        let sealed = db.kv_get(&key)?.ok_or(GONE)?;
        let bytes = ring
            .open(&key, &sealed)
            .map_err(|_| "export part could not be opened")?;
        if part == 0 {
            audit::try_record_event(db, now(), owner, "export_download", owner, id)?;
        }
        status["part"] = json!(part);
        status["data"] = json!(STANDARD.encode(bytes));
    }
    Ok(status)
}
