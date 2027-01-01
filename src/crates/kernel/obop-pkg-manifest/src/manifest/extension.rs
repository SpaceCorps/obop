//! The capability requested by a named X3 validator or X4 webhook. Each is
//! confined to declared, non-personal scalar fields of one model in the pack.
use super::{Manifest, group_ok, ident_ok};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use obop_registry::{CommandDef, GENERATED_COMMANDS, intern};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extension {
    pub name: String,
    pub description: String,
    pub group: String,
    pub fields: Vec<String>,
    /// Base64-encoded WebAssembly component, mutually exclusive with endpoint.
    pub component: Option<String>,
    /// Fixed remote app URL. No userinfo, fragment, query or substitutions.
    pub endpoint: Option<String>,
}

impl Extension {
    pub fn bytes(&self) -> Result<Vec<u8>, String> {
        self.component
            .as_ref()
            .and_then(|b| STANDARD.decode(b).ok())
            .filter(|b| b.starts_with(b"\0asm\x0d\0\x01\0") && b.len() <= 128 * 1024)
            .ok_or_else(|| "expected a base64 Wasm component of at most 128 KiB".to_owned())
    }

    pub fn command(&self) -> CommandDef {
        let c = CommandDef::new(
            intern(&self.name),
            intern(&self.description),
            intern(&self.group),
        )
        .approval();
        if let Some(url) = &self.endpoint {
            c.confirm(&format!("Send {} to {url}?", self.fields.join(", ")))
                .done("The remote app accepted the request.")
        } else {
            c.done("The component accepted the record.")
        }
    }

    fn destination(&self) -> Result<Option<String>, String> {
        match (&self.component, &self.endpoint) {
            (Some(_), None) => {
                self.bytes()?;
                Ok(None)
            }
            (None, Some(raw)) => {
                let url = url::Url::parse(raw).map_err(|_| "invalid remote app endpoint")?;
                if url.scheme() != "https"
                    || url.domain().is_none_or(|host| {
                        host.len() > 253
                            || host.split('.').any(|label| {
                                label.is_empty()
                                    || label.len() > 63
                                    || label.starts_with('-')
                                    || label.ends_with('-')
                                    || !label
                                        .bytes()
                                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                            })
                    })
                    || url.query().is_some()
                    || url.fragment().is_some()
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || raw.len() > 256
                    || !raw.is_ascii()
                    || raw.contains(['{', '}', '@', '\\'])
                    || raw
                        .bytes()
                        .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
                {
                    return Err("use a fixed HTTPS endpoint with a DNS name, no credentials, query or fragment".into());
                }
                Ok(url.domain().map(str::to_owned))
            }
            _ => Err("declare exactly one of component or endpoint".into()),
        }
    }
}

impl Manifest {
    pub(super) fn validate_extensions(&self) -> Result<(), String> {
        let mut hosts = BTreeSet::new();
        if self.model.iter().map(|m| m.extension.len()).sum::<usize>() > 16 {
            return Err("a package may declare at most 16 extension commands".into());
        }
        for m in &self.model {
            let mut names: BTreeSet<_> = m.action.iter().map(|a| &a.name).collect();
            for e in &m.extension {
                let cmd = format!("{}.{}", m.name, e.name);
                if !ident_ok(&e.name)
                    || GENERATED_COMMANDS.contains(&e.name.as_str())
                    || !names.insert(&e.name)
                    || !group_ok(&e.group)
                    || e.description.trim().is_empty()
                {
                    return Err(format!(
                        "{cmd}: invalid or duplicate command, group or description"
                    ));
                }
                if let Some(host) = e.destination().map_err(|why| format!("{cmd}: {why}"))? {
                    hosts.insert(host);
                }
                if !(1..=16).contains(&e.fields.len())
                    || (e.component.is_some() && e.fields.len() != 1)
                    || e.fields.iter().collect::<BTreeSet<_>>().len() != e.fields.len()
                {
                    return Err(format!(
                        "{cmd}: declare one field for a component or 1 to 16 different fields for a remote app"
                    ));
                }
                for name in &e.fields {
                    let Some(f) = m.field.iter().find(|f| f.name == *name) else {
                        return Err(format!("{cmd}: unknown field {name}"));
                    };
                    if f.class != "none"
                        || f.personal_data
                        || f.computed.is_some()
                        || !matches!(f.kind.as_str(), "text" | "select" | "number" | "bool")
                        || (e.component.is_some() && f.kind != "number")
                    {
                        return Err(format!(
                            "{cmd}: {name} must be a stored non-personal field of class none (number for a component, number/text/select/bool for a remote app)"
                        ));
                    }
                }
            }
        }
        let declared = &self.module.network_destinations;
        if hosts.is_empty() && !declared.is_empty() {
            return Err(
                "declarative packages run no code and may not declare network destinations".into(),
            );
        }
        if hosts.len() != declared.len()
            || declared.iter().any(|h| !hosts.contains(h))
            || hosts.iter().any(|h| !declared.contains(h))
        {
            return Err(
                "module.network_destinations must list exactly the remote app hosts, once each"
                    .into(),
            );
        }
        Ok(())
    }
}
