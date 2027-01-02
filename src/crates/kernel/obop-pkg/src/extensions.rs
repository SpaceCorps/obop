//! Explicit extension commands. A package can request a capability, never
//! grant itself one. No code runs and no app is contacted by installation,
//! linking, record writes, automatic effects or proposal creation.
use crate::manifest::{Extension, Manifest};
use obop_commands::{Actor, Dispatcher, Store, Surface, Value, Vault, Verdict, audit};
use obop_connector_core::{
    model::InstancePolicy,
    util::{now, random_hex, sha256_hex},
    webhook,
};
use obop_outbound::net::{Client, ClientConfig, OUTBOUND_ENV, Outbound, Request};
use obop_registry::Module;
use obop_storage::Backend;
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

#[cfg(test)]
mod tests;
mod wasm;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grants {
    allow: Vec<Grant>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    instance: String,
    command: String,
    manifest_sha256: String,
    webhook_secret: Option<String>,
}

/// Read-only install/upgrade preview. An uploader cannot hide a request
/// behind the package's own description or grant it by installing.
pub(crate) fn review(manifest: &Manifest, backend: &dyn Backend) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    for model in &manifest.model {
        for ext in &model.extension {
            let target = ext
                .endpoint
                .as_deref()
                .unwrap_or("an isolated Wasm validator");
            notes.push(format!(
                "{}.{} lets {} send {} to {target} with a separate operator grant.",
                model.name,
                ext.name,
                ext.group,
                ext.fields.join(", ")
            ));
        }
    }
    if !notes.is_empty() {
        let db = backend.get(obop_migrate::META_MODEL, obop_migrate::INSTANCE_ID)?;
        let instance = db
            .as_ref()
            .and_then(|f| f.get("id"))
            .and_then(Json::as_str)
            .unwrap_or("unassigned");
        notes.push(format!(
            "Database {instance}, manifest SHA-256 {}. A new digest requires a new grant.",
            sha256_hex(manifest.text.as_bytes())
        ));
    }
    Ok(notes)
}

// The dispatcher strips the actor namespace from client input. Bind the read
// to this registration even if an upgrade replaces a guard during a request.
const SNAPSHOT: &str = "_actor_extension_digest";

const NO_GRANT: &str = "no operator grant for this extension, database and manifest";

fn grants() -> Result<Grants, String> {
    let path = std::env::var_os("OBOP_EXTENSION_GRANTS").ok_or(NO_GRANT)?;
    let mut config = String::new();
    std::fs::File::open(path)
        .map_err(|_| NO_GRANT)?
        .take(65537)
        .read_to_string(&mut config)
        .map_err(|_| NO_GRANT)?;
    if config.len() > 65536 {
        return Err(NO_GRANT.into());
    }
    // A parse error can quote a signing secret.
    toml::from_str(&config).map_err(|_| NO_GRANT.to_string())
}

struct Command {
    module: String,
    id: String,
    digest: String,
    extension: Extension,
    hosts: Vec<String>,
}

impl Command {
    fn grant(&self, backend: &dyn Backend, grants: Grants) -> Result<Grant, String> {
        let db = backend
            .get(obop_migrate::META_MODEL, obop_migrate::INSTANCE_ID)?
            .ok_or(NO_GRANT)?;
        let instance = db
            .get("id")
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())
            .ok_or(NO_GRANT)?;
        let mut matches = grants.allow.into_iter().filter(|g| {
            g.instance == instance && g.command == self.id && g.manifest_sha256 == self.digest
        });
        let grant = matches.next().ok_or(NO_GRANT)?;
        if matches.next().is_some() {
            return Err(NO_GRANT.into());
        }
        // Another process may have replaced or removed this package since registration.
        let installed = backend.get("obop_package", &self.module)?.ok_or(NO_GRANT)?;
        if installed
            .get("manifest")
            .and_then(Json::as_str)
            .is_none_or(|s| sha256_hex(s.as_bytes()) != self.digest)
        {
            return Err(NO_GRANT.into());
        }
        Ok(grant)
    }

    fn execute(
        &self,
        backend: &dyn Backend,
        input: &Value,
        grants: Grants,
    ) -> Result<Value, String> {
        let grant = self.grant(backend, grants)?;
        let Value::Map(m) = input else {
            return Err("expected record id".into());
        };
        if m.get(SNAPSHOT) != Some(&Value::text(&self.digest)) {
            return Err("extension changed during the call".into());
        }
        let record = m.get("id").ok_or("missing id")?;
        let mut fields = serde_json::Map::new();
        for f in &self.extension.fields {
            let v = m.get(f).ok_or("missing extension field")?;
            if !matches!(v, Value::Text(_) | Value::Int(_) | Value::Bool(_)) {
                return Err("extension needs populated scalar fields".into());
            }
            fields.insert(f.clone(), v.to_json());
        }
        let actor = Actor::from_input(input);
        let event = random_hex(16);
        let detail = format!("{} {} {event}", self.id, self.digest);
        audit::try_record_event(
            backend,
            now(),
            &self.module,
            "extension_started",
            &actor.caller,
            &detail,
        )?;
        let result = if self.extension.endpoint.is_some() {
            self.send(backend, &grant, &event, fields)
        } else {
            self.check(&fields)
        };
        let kind = if result.is_ok() {
            "extension_succeeded"
        } else {
            "extension_failed"
        };
        audit::record_event(backend, now(), &self.module, kind, &actor.caller, &detail);
        result?;
        Ok(Value::map([("id", record.clone())]))
    }

    fn check(&self, fields: &serde_json::Map<String, Json>) -> Result<(), String> {
        let value = fields[&self.extension.fields[0]]
            .as_i64()
            .ok_or("expected an integer")?;
        let path = std::env::var_os("OBOP_WASM_HOST")
            .ok_or("set OBOP_WASM_HOST to the isolated validator executable")?;
        wasm::validate(std::path::Path::new(&path), value, self.extension.bytes()?)
    }

    fn send(
        &self,
        backend: &dyn Backend,
        grant: &Grant,
        event: &str,
        fields: serde_json::Map<String, Json>,
    ) -> Result<(), String> {
        let policy = InstancePolicy::try_load(backend)?;
        if !policy.flows_enabled {
            return Err("outbound flows are switched off".into());
        }
        let client = Client::new(ClientConfig {
            outbound: Outbound::parse(std::env::var(OUTBOUND_ENV).ok().as_deref()),
            instance_hosts: policy.hosts,
            max_response: 4096,
            max_request: 65536,
            timeout: Duration::from_secs(5),
            ..ClientConfig::default()
        });
        self.post(&client, grant, event, fields)
    }

    fn post(
        &self,
        client: &Client,
        grant: &Grant,
        event: &str,
        fields: serde_json::Map<String, Json>,
    ) -> Result<(), String> {
        let secret = grant
            .webhook_secret
            .as_deref()
            .filter(|s| webhook::secret_bytes(s).len() >= 32)
            .ok_or("remote app needs a webhook signing key of at least 32 bytes")?;
        let body = json!({"command": self.id, "fields": fields})
            .to_string()
            .into_bytes();
        let mut headers = webhook::outgoing_headers(secret, event, now(), &body);
        headers.push(("content-type".into(), "application/json".into()));
        let response = client
            .send(Request {
                method: "POST",
                url: self
                    .extension
                    .endpoint
                    .as_deref()
                    .ok_or("missing endpoint")?,
                allowed_hosts: &self.hosts,
                headers,
                body: Some(body),
            })
            .map_err(|e| format!("remote app delivery failed: {e}"))?;
        if !(200..300).contains(&response.status) {
            return Err(format!("remote app returned HTTP {}", response.status));
        }
        Ok(())
    }
}

pub(crate) fn register(d: &Arc<Dispatcher>, module: &Module, manifest: &Manifest, store: &Store) {
    for model in &manifest.model {
        for ext in &model.extension {
            let id = format!("{}.{}", model.name, ext.name);
            let dispatcher = Arc::downgrade(d);
            let get = format!("{}.get", model.name);
            let fields = ext.fields.clone();
            let mut required = vec![obop_registry::intern(&model.read_group)];
            for field in &model.field {
                if fields.contains(&field.name)
                    && let Some(group) = &field.group
                {
                    required.push(obop_registry::intern(group));
                }
            }
            let digest = sha256_hex(manifest.text.as_bytes());
            let snapshot = Value::text(&digest);
            // Always read through the generated get as this exact principal. Take
            // values only from its projected result. Approval reruns the guard.
            d.register_guard(
                &module.id,
                &id,
                false,
                Box::new(move |p, input| {
                    let Value::Map(raw) = input else {
                        return Err("expected record id".into());
                    };
                    if raw.get(SNAPSHOT).is_some_and(|pinned| pinned != &snapshot) {
                        return Err("the extension changed since this proposal".into());
                    }
                    let record = raw.get("id").ok_or("missing id")?;
                    let lookup = Value::map([("id", record.clone())]);
                    let d = dispatcher.upgrade().ok_or("dispatcher unavailable")?;
                    let answer = d
                        .call(Surface::Rest, p, &mut Vault::new(), &get, &lookup)
                        .map_err(|_| "record unavailable")?;
                    let Value::Map(row) = answer.value else {
                        return Err("record unavailable".into());
                    };
                    let mut selected = std::collections::BTreeMap::new();
                    selected.insert("id".to_string(), record.clone());
                    selected.insert(SNAPSHOT.into(), snapshot.clone());
                    for f in &fields {
                        let value = row.get(f).ok_or("field unavailable")?;
                        if raw.contains_key(SNAPSHOT) && raw.get(f) != Some(value) {
                            return Err("extension input changed since this proposal".into());
                        }
                        selected.insert(f.clone(), value.clone());
                    }
                    Ok(Verdict {
                        input: Some(Value::Map(selected)),
                        requires: required.clone(),
                        ..Verdict::default()
                    })
                }),
            );
            let command = Command {
                module: module.id.clone(),
                id,
                digest,
                extension: ext.clone(),
                hosts: manifest.module.network_destinations.clone(),
            };
            let backend = store.backend();
            d.register_with_actor(
                module,
                &model.name,
                &ext.name,
                Box::new(move |input| command.execute(&*backend, input, grants()?)),
            );
        }
    }
}
