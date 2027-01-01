//! Projection from one consistent record snapshot. Start with the registry allow-list,
//! never a backup with a few columns removed.
use obop_commands::{Dispatcher, Principal, Surface};
use obop_registry::{FieldDef, ModelDef};
use obop_storage::{Fields, blob};
use obop_types::DataClass;
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Schema {
    models: BTreeMap<String, ModelDef>,
    pub modules: Vec<String>,
    pub openapi: J,
    pub json: J,
}

fn allowed(f: &FieldDef) -> bool {
    f.class.is_some_and(|c| c != DataClass::Secret) && f.computed.is_none()
}

fn sealed(value: &J) -> bool {
    match value {
        J::String(v) => obop_keys::is_sealed(v),
        J::Array(a) => a.iter().any(sealed),
        J::Object(m) => m.values().any(sealed),
        _ => false,
    }
}

impl Schema {
    pub fn new(d: &Dispatcher) -> Self {
        let models: BTreeMap<_, _> = d
            .model_names()
            .into_iter()
            .filter(|m| {
                !obop_registry::INTERNAL_TABLES.contains(&m.as_str())
                    || matches!(
                        m.as_str(),
                        "security_event"
                            | "import_map"
                            | "invoice_posting"
                            | "invoice_credit"
                            | "time_billing"
                            | "bank_matching"
                            | "sie_exchange"
                    )
            })
            .filter_map(|m| d.model_def(&m).map(|def| (m, def)))
            .collect();
        let mut definitions = Fields::new();
        for (name, def) in &models {
            let mut props = Fields::new();
            props.insert("id".into(), json!({"type":"string"}));
            for f in def.fields.iter().filter(|f| allowed(f)) {
                props.insert(f.name.into(),json!({"description":f.description,"x-obop-kind":f.kind.name(),"x-obop-target":f.kind.target()}));
            }
            definitions.insert(
                name.clone(),
                json!({"type":"object","required":["id"],"properties":props}),
            );
        }
        let admin = Principal::user("system:internal", &[obop_commands::ADMIN_GROUP]);
        let mut openapi = obop_http::openapi::instance("/", &d.meta(Surface::Rest, &admin));
        obop_http::openapi::describe_commands(
            &mut openapi,
            &d.commands_outside_meta(Surface::Rest, &admin),
        );
        Self {
            models,
            modules: d.module_ids(),
            openapi,
            json: json!({"$schema":"https://json-schema.org/draft/2020-12/schema","$defs":definitions}),
        }
    }

    // Only registered data fields survive, even when a package upgrade changed a
    // classification. Never carry an envelope that a later restore might unseal.
    fn change(&self, rec: &Fields) -> Fields {
        let mut row = Fields::new();
        for key in [
            "at",
            "model",
            "record_id",
            "op",
            "actor",
            "row_version",
            "batch_id",
            "run_id",
        ] {
            if let Some(value) = rec.get(key) {
                row.insert(key.into(), value.clone());
            }
        }
        let model = rec.get("model").and_then(J::as_str).unwrap_or_default();
        let mut changed = Fields::new();
        if let Some(values) = rec.get("changed").and_then(J::as_object) {
            for (name, value) in values {
                if let Some(field) = self
                    .models
                    .get(model)
                    .and_then(|def| def.fields.iter().find(|f| f.name == name && allowed(f)))
                {
                    let safe = if !sealed(value)
                        && obop_commands::store::visible_history_values(field, value)
                    {
                        value.clone()
                    } else {
                        json!({"t":"redacted"})
                    };
                    changed.insert(name.clone(), safe);
                }
            }
        }
        row.insert("changed".into(), J::Object(changed));
        row
    }

    pub fn project(
        &self,
        model: &str,
        id: &str,
        rec: &Fields,
        files: &mut BTreeSet<String>,
    ) -> Result<Option<(String, Vec<u8>)>, String> {
        let mut row = match model {
            "record_change" if obop_storage::sysfields::is_entry_row(model, rec) => {
                self.change(rec)
            }
            "obop_package" => {
                let text = rec
                    .get("manifest")
                    .and_then(J::as_str)
                    .ok_or("unsupported installed package")?;
                let package =
                    obop_pkg::Manifest::parse_installed(text).map_err(|_| "invalid package")?;
                if package.module.id != id || !self.modules.iter().any(|m| m == id) {
                    return Err("load installed packages before exporting".into());
                }
                return Ok(Some((
                    format!("packages/{id}/obop.toml"),
                    text.as_bytes().to_vec(),
                )));
            }
            "obop_setting" if id == "instance" => {
                let settings: J = serde_json::from_str(
                    rec.get("value")
                        .and_then(J::as_str)
                        .ok_or("invalid settings")?,
                )
                .map_err(|_| "invalid settings")?;
                let mut out = Fields::new();
                for key in [
                    "theme",
                    "apps",
                    "language",
                    "time",
                    "currency",
                    "currencies",
                    "security",
                ] {
                    if let Some(v) = settings.get(key).filter(|v| !sealed(v)) {
                        out.insert(key.into(), v.clone());
                    }
                }
                return Ok(Some((
                    "settings.json".into(),
                    J::Object(out).to_string().into_bytes(),
                )));
            }
            _ => {
                let Some(def) = self.models.get(model) else {
                    return Ok(None);
                };
                let mut out = Fields::new();
                for field in def.fields.iter().filter(|f| allowed(f)) {
                    if let Some(v) = rec.get(field.name).filter(|v| !sealed(v)) {
                        if field.kind.is_blob()
                            && let Some(file) = v.as_str().filter(|s| !s.is_empty())
                        {
                            if !blob::valid_id(file) {
                                return Err("invalid attachment id".into());
                            }
                            files.insert(file.to_owned());
                        }
                        out.insert(field.name.into(), v.clone());
                    }
                }
                for name in obop_registry::SYSTEM_FIELDS {
                    if let Some(value) = rec.get(name).filter(|v| !sealed(v))
                        && !def.fields.iter().any(|f| f.name == name)
                    {
                        out.insert(name.into(), value.clone());
                    }
                }
                if model == "connection" {
                    out.insert("state".into(), json!("needs_reauth"));
                }
                out
            }
        };
        row.insert("id".into(), json!(id));
        let mut data = J::Object(row).to_string().into_bytes();
        data.push(b'\n');
        Ok(Some((format!("records/{model}.ndjson"), data)))
    }
}
