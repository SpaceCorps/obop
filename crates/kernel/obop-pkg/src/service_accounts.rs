//! The models `service_account` and `service_key` of the Customize module (D102): the machine
//! callers of the instance as an administrator sees them, and the commands that change them. They
//! have no records of their own; the handlers call the identity provider (`Authenticator::services`),
//! which holds the rules. Every command that changes anything needs an administrator and, for an
//! agent, human approval, so an agent can only propose "make a key for the report job" and a person
//! decides. The key of `service_key.issue` is shown once, in the answer to the person who approves;
//! observers never receive it (`observe::SHOWN_ONCE`).

use crate::accounts::{acting, groups_of, input, s, text};
use obop_commands::{
    ADMIN_GROUP, Authenticator, Dispatcher, NewKey, Principal, ServiceApi, ServiceLimits, Value,
};
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef, Module};
use obop_types::DataClass;
use serde_json::Value as J;
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

fn field(name: &'static str, description: &'static str) -> FieldDef {
    FieldDef::new(name, description, DataClass::None, false, ADMIN_GROUP)
}

/// Registry metadata of the model `service_account`.
pub fn service_account_model() -> ModelDef {
    ModelDef {
        name: "service_account",
        description: "A machine caller with permission groups and keys that end, and no password or sign-in. Only administrators change it; an agent can only propose a change",
        read_group: ADMIN_GROUP,
        write_group: ADMIN_GROUP,
        access: None,
        fields: vec![
            field("description", "What the account is for, on one line"),
            field(
                "groups",
                "The permission groups the account holds, separated by commas. Never platform groups or groups named admin",
            ),
            field(
                "per_minute",
                "How many calls a minute the account may make, 1 to 100000",
            )
            .kind(FieldKind::Number),
            field(
                "bulk_per_minute",
                "How many bulk calls a minute (bulk_create, bulk_upsert and bulk_delete share one count); 0 allows none",
            )
            .kind(FieldKind::Number),
            field(
                "uploads_per_10_minutes",
                "How many uploads in ten minutes; 0 allows none",
            )
            .kind(FieldKind::Number),
            field(
                "disabled",
                "Whether its keys are stopped until it is enabled",
            )
            .kind(FieldKind::Bool),
            field(
                "retired",
                "Whether it was retired for good, with every key revoked",
            )
            .kind(FieldKind::Bool),
            field("live_keys", "How many keys work now, at most 2").kind(FieldKind::Number),
            field(
                "last_used_at",
                "When a key was last used, in seconds since 1970",
            )
            .kind(FieldKind::Number),
            field("made_at", "When it was made, in seconds since 1970").kind(FieldKind::Number),
            field("made_by", "Who made it"),
            field(
                "previous_groups",
                "Result of set_groups: the groups it held before",
            ),
            field(
                "note",
                "Input of retire: a short reason for the security log, no secrets",
            ),
            field(
                "revoked_keys",
                "Result of retire: how many keys were revoked",
            )
            .kind(FieldKind::Number),
        ],
        commands: vec![
            CommandDef::new(
                "add",
                "Make a service account: give id, description, groups and optionally the limits",
                ADMIN_GROUP,
            )
            .approval(),
            CommandDef::new(
                "set_groups",
                "Replace the groups: give id and groups",
                ADMIN_GROUP,
            )
            .approval(),
            CommandDef::new(
                "set_limits",
                "Change the limits: give id and any of the three",
                ADMIN_GROUP,
            )
            .approval(),
            CommandDef::new(
                "disable",
                "Stop its keys until it is enabled: give id",
                ADMIN_GROUP,
            )
            .approval(),
            CommandDef::new("enable", "Let its keys work again: give id", ADMIN_GROUP).approval(),
            CommandDef::new(
                "retire",
                "Disable it for good and revoke every key: give id and optionally note",
                ADMIN_GROUP,
            )
            .approval(),
        ],
        ext: Default::default(),
    }
}

/// Registry metadata of the model `service_key`.
pub fn service_key_model() -> ModelDef {
    ModelDef {
        name: "service_key",
        description: "A key of a service account: it ends on a date, at most two work at once, and only a hash is kept. Only administrators change it; an agent can only propose a change",
        read_group: ADMIN_GROUP,
        write_group: ADMIN_GROUP,
        access: None,
        fields: vec![
            field("account", "The service account the key belongs to"),
            field("label", "What the key is for, on one line, no secrets"),
            field("days", "Input of issue and import: how many days the key works, 1 to 180").kind(FieldKind::Number),
            field("contracts", "The contracts the key is scoped to, separated by commas; empty for a key that calls commands"),
            field("hash", "Input of import: the line of the hash tool for the existing key, never the key"),
            field("unchecked", "Input of import: true for a bare hash that nobody checked").kind(FieldKind::Bool),
            field("key", "Result of issue: shown once to the person who approves, never stored"),
            field("imported", "Whether it was imported by its hash").kind(FieldKind::Bool),
            field("status", "live, ended or revoked"),
            field("expires_at", "When it ends, in seconds since 1970").kind(FieldKind::Number),
            field("days_left", "Days until it ends").kind(FieldKind::Number),
            field("expiring_soon", "Whether it ends within 14 days").kind(FieldKind::Bool),
            field("last_used_at", "When it was last used, to the nearest five minutes, in seconds since 1970").kind(FieldKind::Number),
            field("made_at", "When it was made, in seconds since 1970").kind(FieldKind::Number),
            field("made_by", "Who made it"),
        ],
        commands: vec![
            CommandDef::new(
                "issue",
                "Make a key that ends in days days, 1 to 180: give account, days and optionally label and contracts. The answer shows the key once",
                ADMIN_GROUP,
            )
            .approval(),
            CommandDef::new(
                "import",
                "Take over an existing key by its hash: give account, hash, days and optionally label and contracts",
                ADMIN_GROUP,
            )
            .approval(),
            CommandDef::new(
                "revoke",
                "End a key for good: give account and id",
                ADMIN_GROUP,
            )
            .approval(),
        ],
        ext: Default::default(),
    }
}

/// `groups`/`contracts` arrays as comma separated text, the way the other account rows show them.
fn flat(j: &J) -> Value {
    let mut v = Value::from_json(j);
    if let Value::Map(m) = &mut v {
        for k in ["groups", "contracts"] {
            if let Some(Value::List(l)) = m.get(k) {
                let names: Vec<String> = l
                    .iter()
                    .filter_map(|x| match x {
                        Value::Text(t) => Some(t.clone()),
                        _ => None,
                    })
                    .collect();
                m.insert(k.to_string(), Value::Text(names.join(", ")));
            }
        }
        // Rows name the account `id`, as the rows of a user do.
        if let Some(n) = m.remove("name") {
            m.insert("id".into(), n);
        }
    }
    v
}

fn list_of(x: &BTreeMap<String, Value>, k: &str) -> Result<Vec<String>, String> {
    match x.get(k) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Text(t)) => Ok(t
            .split(',')
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
            .collect()),
        Some(Value::List(l)) => l
            .iter()
            .map(|g| match g {
                Value::Text(t) => Ok(t.clone()),
                _ => Err(format!("{k} must be a list of names")),
            })
            .collect(),
        Some(_) => Err(format!("{k} must be a list of names")),
    }
}

/// A whole number the caller gave as a number or as text; `None` when it is not given.
fn whole(x: &BTreeMap<String, Value>, k: &str) -> Result<Option<u64>, String> {
    match x.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Int(n)) => u64::try_from(*n)
            .map(Some)
            .map_err(|_| format!("{k} must not be negative")),
        Some(Value::Text(t)) if t.trim().is_empty() => Ok(None),
        Some(Value::Text(t)) => t
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| format!("{k} must be a whole number")),
        Some(_) => Err(format!("{k} must be a whole number")),
    }
}

fn small(x: &BTreeMap<String, Value>, k: &str) -> Result<Option<u32>, String> {
    whole(x, k)?
        .map(|n| u32::try_from(n).map_err(|_| format!("{k} is too large")))
        .transpose()
}

fn flag(x: &BTreeMap<String, Value>, k: &str) -> Result<bool, String> {
    match x.get(k) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::Text(t)) if t == "true" => Ok(true),
        Some(Value::Text(t)) if t == "false" || t.is_empty() => Ok(false),
        _ => Err(format!("{k} must be true or false")),
    }
}

fn api(auth: &dyn Authenticator) -> Result<&dyn ServiceApi, String> {
    auth.services()
        .ok_or_else(|| "this instance has no service accounts".to_string())
}

type Handler =
    Box<dyn Fn(&dyn Authenticator, &Dispatcher, &Value) -> Result<Value, String> + Send + Sync>;

/// Bind the handlers. `auth` is the identity provider the instance serves with; `d` supplies the
/// registered permission groups. Call once at start-up, after the dispatcher has its modules.
pub fn register_service_accounts(d: &Arc<Dispatcher>, auth: Arc<dyn Authenticator>) {
    let m: Module = crate::installer::admin_module();
    let reg = |model: &'static str, cmd: &str, h: Handler| {
        let (a, w): (Arc<dyn Authenticator>, Weak<Dispatcher>) = (auth.clone(), Arc::downgrade(d));
        d.register(
            &m,
            model,
            cmd,
            Box::new(move |v| {
                let d = w.upgrade().ok_or("shutting down")?;
                h(&*a, &d, v)
            }),
        );
    };
    let acct = "service_account";
    reg(
        acct,
        "list",
        Box::new(|auth, _, v| {
            let admin = acting(auth, input(v)?)?;
            Ok(Value::List(
                api(auth)?.list_accounts(&admin)?.iter().map(flat).collect(),
            ))
        }),
    );
    reg(
        acct,
        "get",
        Box::new(|auth, _, v| {
            let x = input(v)?;
            let admin = acting(auth, x)?;
            Ok(flat(&api(auth)?.get_account(
                &admin,
                text(x, "id").ok_or("missing id (the name of the account)")?,
            )?))
        }),
    );
    reg(
        acct,
        "add",
        Box::new(|auth, d, v| {
            let x = input(v)?;
            let admin = acting(auth, x)?;
            let defaults = ServiceLimits::default();
            let limits = ServiceLimits {
                per_minute: small(x, "per_minute")?.unwrap_or(defaults.per_minute),
                bulk_per_minute: small(x, "bulk_per_minute")?.unwrap_or(defaults.bulk_per_minute),
                uploads_per_10_minutes: small(x, "uploads_per_10_minutes")?
                    .unwrap_or(defaults.uploads_per_10_minutes),
            };
            let row = api(auth)?.create(
                &admin,
                text(x, "id").ok_or("missing id (the name of the account)")?,
                text(x, "description").unwrap_or(""),
                &groups_of(x)?,
                limits,
                &d.known_groups(),
            )?;
            Ok(flat(&row))
        }),
    );
    reg(
        acct,
        "set_groups",
        Box::new(|auth, d, v| {
            let x = input(v)?;
            let admin = acting(auth, x)?;
            let done = api(auth)?.set_groups(
                &admin,
                text(x, "id").ok_or("missing id")?,
                &groups_of(x)?,
                &d.known_groups(),
            )?;
            let Value::Map(mut r) = flat(&done["account"]) else {
                unreachable!()
            };
            r.insert(
                "previous_groups".into(),
                Value::Text(
                    done["before"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|g| g.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default(),
                ),
            );
            Ok(Value::Map(r))
        }),
    );
    reg(
        acct,
        "set_limits",
        Box::new(|auth, _, v| {
            let x = input(v)?;
            let admin = acting(auth, x)?;
            let (a, b, c) = (
                small(x, "per_minute")?,
                small(x, "bulk_per_minute")?,
                small(x, "uploads_per_10_minutes")?,
            );
            if a.is_none() && b.is_none() && c.is_none() {
                return Err(
                    "give at least one of per_minute, bulk_per_minute and uploads_per_10_minutes"
                        .into(),
                );
            }
            Ok(flat(&api(auth)?.set_limits(
                &admin,
                text(x, "id").ok_or("missing id")?,
                a,
                b,
                c,
            )?))
        }),
    );
    for (cmd, disabled) in [("disable", true), ("enable", false)] {
        reg(
            acct,
            cmd,
            Box::new(move |auth, _, v| {
                let x = input(v)?;
                let admin = acting(auth, x)?;
                Ok(flat(&api(auth)?.set_disabled(
                    &admin,
                    text(x, "id").ok_or("missing id")?,
                    disabled,
                )?))
            }),
        );
    }
    reg(
        acct,
        "retire",
        Box::new(|auth, _, v| {
            let x = input(v)?;
            let admin = acting(auth, x)?;
            let done = api(auth)?.retire(
                &admin,
                text(x, "id").ok_or("missing id")?,
                text(x, "note").unwrap_or(""),
            )?;
            let Value::Map(mut r) = flat(&done["account"]) else {
                unreachable!()
            };
            r.insert(
                "revoked_keys".into(),
                Value::Int(done["revoked_keys"].as_i64().unwrap_or(0)),
            );
            Ok(Value::Map(r))
        }),
    );

    let key = "service_key";
    reg(
        key,
        "list",
        Box::new(|auth, _, v| {
            let x = input(v)?;
            let admin = acting(auth, x)?;
            Ok(Value::List(
                api(auth)?
                    .list_keys(&admin, text(x, "account"))?
                    .iter()
                    .map(flat)
                    .collect(),
            ))
        }),
    );
    reg(
        key,
        "issue",
        Box::new(|auth, _, v| {
            let x = input(v)?;
            let admin = acting(auth, x)?;
            let contracts = list_of(x, "contracts")?;
            let days = whole(x, "days")?.ok_or(
                "a key must end: give days, from 1 to 180 (there is no key that lasts for ever)",
            )?;
            let row = api(auth)?.issue_key(
                &admin,
                text(x, "account").ok_or("missing account")?,
                &NewKey {
                    label: text(x, "label").unwrap_or(""),
                    days,
                    contracts: &contracts,
                },
            )?;
            let Value::Map(mut r) = flat(&row) else {
                unreachable!()
            };
            // The key is in the answer to the one who approves, once. It is not in the next list.
            if let Some(k) = row["key"].as_str() {
                r.insert("key".into(), s(k));
            }
            Ok(Value::Map(r))
        }),
    );
    reg(
        key,
        "import",
        Box::new(|auth, _, v| {
            let x = input(v)?;
            let admin = acting(auth, x)?;
            let contracts = list_of(x, "contracts")?;
            let days = whole(x, "days")?
                .ok_or("an imported key must end too: give days, from 1 to 180")?;
            Ok(flat(&api(auth)?.import_key(
                &admin,
                text(x, "account").ok_or("missing account")?,
                text(x, "hash").ok_or("missing hash")?,
                &NewKey {
                    label: text(x, "label").unwrap_or(""),
                    days,
                    contracts: &contracts,
                },
                flag(x, "unchecked")?,
            )?))
        }),
    );
    reg(
        key,
        "revoke",
        Box::new(|auth, _, v| {
            let x = input(v)?;
            let admin = acting(auth, x)?;
            Ok(flat(&api(auth)?.revoke_key(
                &admin,
                text(x, "account").ok_or("missing account")?,
                text(x, "id").ok_or("missing id (the key id)")?,
            )?))
        }),
    );
}

/// The principal an in-process job or publisher acts as (D102), when the identity provider keeps
/// service accounts.
pub fn service_principal(auth: &dyn Authenticator, name: &str) -> Option<Principal> {
    auth.services()?.account_principal(name)
}
