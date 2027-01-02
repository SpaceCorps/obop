//! The `sso_provider` model of the Customize module (D91, ratified by OR-38): the one Microsoft Entra
//! tenant people sign in with, and the commands that set it up. It has no records of its own; the
//! handlers call the identity provider (`Authenticator::sso`), which holds the rules and seals
//! the client secret.
//!
//! `configure` and `clear` are refused for an agent, also as an approved proposal: they carry a
//! client secret and decide who may sign in. (D41 puts a command on every surface or on none, so
//! they are listed to agents and refuse when they run.) Binding an account and making it SSO-only are commands of
//! `user_account` (an agent can propose them; a person decides).
//!
//! The open sign-in (D106, PROPOSED): `sso_provider.set_open` changes its settings (a person's
//! command, like `configure`), and the model `sso_grant` is the grant list: `list`, `get`, `add`,
//! `remove`, `import` (a CSV text replaces the list), `export` and `apply`. The four that change
//! the list need approval when an agent proposes them; the identity provider holds the rules.

use crate::accounts::{acting, groups_of, input, s, text};
use obop_commands::{
    ADMIN_GROUP, Authenticator, Dispatcher, GoogleSsoChange, SsoApi, SsoError, SsoGrantRow,
    SsoOpenChange, Value,
};
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef};
use obop_types::DataClass;
use std::sync::{Arc, Weak};

/// Registry metadata of the model.
pub fn sso_provider_model() -> ModelDef {
    let f =
        |name, description| FieldDef::new(name, description, DataClass::None, false, ADMIN_GROUP);
    // D41 puts a command on every surface or on none, so these two cannot be hidden from the MCP
    // tool list; they refuse an agent (and the proposal of one) when they run.
    let configure = CommandDef::new(
        "configure",
        "Set the Microsoft Entra tenant people sign in with. Give tenant (the tenant id, a GUID; common, organizations and consumers are refused), client_id (the application id of the app registration) and, the first time, client_secret; enabled keeps its stored value (a first configuration is switched on). Accounts are bound with user_account.bind_sso. Refused for agents",
        ADMIN_GROUP,
    );
    let clear = CommandDef::new(
        "clear",
        "Remove the Microsoft sign-in configuration. Bindings stay. Accounts that sign in with Microsoft only cannot then sign in at all until the sign-in is configured again or an administrator turns Microsoft only off for them (the administrators who keep a password and a second factor can). Refused for agents",
        ADMIN_GROUP,
    );
    let set_open = CommandDef::new(
        "set_open",
        "Change the open sign-in: auto_create (true: a first Microsoft sign-in of the tenant makes a Microsoft-only account by itself; needs as many administrators who sign in locally with a second factor as the server's OBOP_SSO_BREAK_GLASS_MIN asks for: two unless it says another number), allowed_domains (the domains of the sign-in addresses it admits, separated by commas; empty admits nobody), default_groups (the groups every account it governs holds) and trust_idp_for_admins (true: a Microsoft sign-in is enough for an administrator the grant list made). What is not given keeps its value. Refused for agents",
        ADMIN_GROUP,
    );
    ModelDef {
        name: "sso_provider",
        description: "The Microsoft Entra tenant people sign in with: one tenant, pinned by its id. Changed only by administrators, never by an agent",
        read_group: ADMIN_GROUP,
        write_group: ADMIN_GROUP,
        access: None,
        fields: vec![
            f("tenant", "The tenant id (a GUID) every Microsoft sign-in is checked against"),
            f("client_id", "The application (client) id of the app registration in that tenant"),
            FieldDef::new(
                "client_secret",
                "Input of configure: the client secret of the app registration, kept sealed under the server secret. Never shown",
                DataClass::Secret,
                false,
                ADMIN_GROUP,
            ),
            f("enabled", "Whether the sign-in page offers Sign in with Microsoft").kind(FieldKind::Bool),
            f("secret_set", "Whether a client secret is stored").kind(FieldKind::Bool),
            f("modified_at", "When the configuration was last changed"),
            f("last_editor", "Who changed it last"),
            f("break_glass", "The administrators who sign in locally with a password and a second factor (the way in when Microsoft cannot be reached), separated by commas"),
            f("break_glass_enough", "Whether there are as many of them as are asked for, which making an account sign in with Microsoft only needs").kind(FieldKind::Bool),
            f("break_glass_min", "How many of them are asked for: the server's OBOP_SSO_BREAK_GLASS_MIN, 2 unless it says another number, 0 for none").kind(FieldKind::Number),
            f("auto_create", "Whether a first Microsoft sign-in of the tenant that nobody is bound to makes a Microsoft-only account by itself (the open sign-in)").kind(FieldKind::Bool),
            f("allowed_domains", "The domains of the sign-in addresses the open sign-in admits, separated by commas; empty admits nobody"),
            f("default_groups", "The groups every account the open sign-in governs holds, separated by commas"),
            f("trust_idp_for_admins", "Whether a Microsoft sign-in is enough for an administrator the grant list made, with no obop second factor").kind(FieldKind::Bool),
        ],
        commands: vec![configure, clear, set_open],
        ext: Default::default(),
    }
}

pub(crate) fn api(auth: &dyn Authenticator) -> Result<&dyn SsoApi, String> {
    auth.sso()
        .ok_or_else(|| "this instance has no Microsoft sign-in".to_string())
}

pub(crate) fn msg(e: SsoError) -> String {
    match e {
        SsoError::Refused(m) | SsoError::Invalid(m) | SsoError::Unavailable(m) => m,
        SsoError::UnknownKey => "the signing key is not known".into(),
        SsoError::NotFound => "not allowed".into(),
    }
}

/// Registry metadata of the Google sign-in (D125, PROPOSED): the one OAuth client people sign in
/// with through Google. Like `sso_provider` it has no records of its own.
pub fn google_sign_in_model() -> ModelDef {
    let f =
        |name, description| FieldDef::new(name, description, DataClass::None, false, ADMIN_GROUP);
    let configure = CommandDef::new(
        "configure",
        "Set the Google OAuth client people sign in with. Give client_id (of a web application client, ending in .apps.googleusercontent.com) and, the first time, client_secret; enabled keeps its stored value (a first configuration is switched on); allowed_domains (Google Workspace domains, separated by commas; empty allows every Google account that is connected) keeps its value when not given. Accounts are connected with user_account.bind_google. Refused for agents",
        ADMIN_GROUP,
    );
    let clear = CommandDef::new(
        "clear",
        "Remove the Google sign-in configuration. Connections stay. Accounts without a password of their own cannot then sign in until it is configured again or an administrator sets them a temporary password. Refused for agents",
        ADMIN_GROUP,
    );
    ModelDef {
        name: "google_sign_in",
        description: "Sign in with Google: the OAuth client people who are connected to a Google account sign in with. Changed only by administrators, never by an agent",
        read_group: ADMIN_GROUP,
        write_group: ADMIN_GROUP,
        access: None,
        fields: vec![
            f("client_id", "The client id of the Google OAuth client"),
            FieldDef::new(
                "client_secret",
                "Input of configure: the client secret of the Google OAuth client, kept sealed under the server secret. Never shown",
                DataClass::Secret,
                false,
                ADMIN_GROUP,
            ),
            f(
                "enabled",
                "Whether the sign-in page offers Sign in with Google",
            )
            .kind(FieldKind::Bool),
            f("secret_set", "Whether a client secret is stored").kind(FieldKind::Bool),
            f(
                "allowed_domains",
                "The Google Workspace domains that may sign in, separated by commas; empty allows every connected Google account",
            ),
            f("modified_at", "When the configuration was last changed"),
            f("last_editor", "Who changed it last"),
        ],
        commands: vec![configure, clear],
        ext: Default::default(),
    }
}

/// The row of the Google configuration, or `None` when none is stored.
fn google_row(
    auth: &dyn Authenticator,
    admin: &obop_commands::Principal,
) -> Result<Option<Value>, String> {
    let Some(p) = api(auth)?.google_status(admin).map_err(msg)? else {
        return Ok(None);
    };
    Ok(Some(Value::map([
        ("id", s("google")),
        ("client_id", s(&p.client_id)),
        ("enabled", Value::Bool(p.enabled)),
        ("secret_set", Value::Bool(p.secret_set)),
        ("allowed_domains", Value::Text(p.allowed_domains.join(", "))),
        ("modified_at", s(p.updated_at.as_deref().unwrap_or(""))),
        ("last_editor", s(p.updated_by.as_deref().unwrap_or(""))),
    ])))
}

/// Registry metadata of the grant list of the open sign-in (D106).
pub fn sso_grant_model() -> ModelDef {
    let f =
        |name, description| FieldDef::new(name, description, DataClass::None, false, ADMIN_GROUP);
    // An address and a name are personal data (D9): internal, not public.
    let p = |name, description| {
        FieldDef::new(name, description, DataClass::Internal, false, ADMIN_GROUP)
    };
    ModelDef {
        name: "sso_grant",
        description: "The grant list of the open Microsoft sign-in: the groups each sign-in address is given. It decides the groups it gave to the accounts the open sign-in governs, at once and at every sign-in; groups given by hand are never touched. Changed only by administrators; an agent can only propose a change",
        read_group: ADMIN_GROUP,
        write_group: ADMIN_GROUP,
        access: None,
        fields: vec![
            p("email", "The sign-in address of the entry, compared without regard to case"),
            f("groups", "The groups the address is given, separated by commas. Input of add: the complete list afterwards"),
            f("accounts", "The accounts the open sign-in governs under this address, separated by commas"),
            p("csv", "Input of import: the whole list as CSV text with the columns email and groups (the groups separated by semicolons or spaces); it replaces the list. Result of export: the list in that form"),
            f("dry_run", "Input of import: only say what would change").kind(FieldKind::Bool),
            f("result", "Result of remove, import and apply: what changed, in words"),
        ],
        commands: vec![
            CommandDef::new(
                "add",
                "Give a sign-in address its groups (the complete list; an existing entry is replaced). Applies at once to the account the open sign-in governs under that address. platform.admin is given only while enough administrators who sign in locally with a second factor remain (two, unless the server's OBOP_SSO_BREAK_GLASS_MIN says another number; with 0 none is needed). Give email and groups",
                ADMIN_GROUP,
            )
            .approval(),
            CommandDef::new(
                "remove",
                "Remove the entry of a sign-in address. The groups it gave are taken from the account at once; groups given by hand stay. Give email",
                ADMIN_GROUP,
            )
            .approval(),
            CommandDef::new(
                "import",
                "Replace the whole grant list by a CSV text (columns email and groups) and apply it at once. Every row is checked first; one bad row changes nothing. Give csv and optionally dry_run",
                ADMIN_GROUP,
            )
            .approval(),
            CommandDef::new(
                "export",
                "The whole grant list as CSV text (columns email and groups), the form import reads",
                ADMIN_GROUP,
            ),
            CommandDef::new(
                "apply",
                "Apply the grant list and the default groups to every account the open sign-in governs now (after a restore, or once enough local administrators exist again)",
                ADMIN_GROUP,
            )
            .approval(),
        ],
        ext: Default::default(),
    }
}

/// The grant list as CSV text: a header and one line per address, the groups separated by
/// semicolons.
pub fn grants_csv(entries: &serde_json::Value) -> String {
    let mut out = String::from("email,groups\n");
    for e in entries.as_array().into_iter().flatten() {
        let groups: Vec<&str> = e["groups"]
            .as_array()
            .map(|a| a.iter().filter_map(|g| g.as_str()).collect())
            .unwrap_or_default();
        out.push_str(&format!(
            "{},{}\n",
            e["email"].as_str().unwrap_or(""),
            groups.join(";")
        ));
    }
    out
}

/// The rows of a grant list file: the columns `email` and `groups` (the groups in a cell
/// separated by semicolons, bars or spaces, or by commas inside a quoted cell).
pub fn grant_rows(bytes: &[u8]) -> Result<Vec<SsoGrantRow>, String> {
    let table = obop_commands::csv::parse(bytes, obop_commands::csv::MAX_ROWS)?;
    let col = |name: &str| {
        table
            .headers
            .iter()
            .position(|h| h.trim().eq_ignore_ascii_case(name))
    };
    let (Some(e), Some(g)) = (col("email"), col("groups")) else {
        return Err("the first line must name the columns email and groups".into());
    };
    if let Some(bad) = table
        .headers
        .iter()
        .enumerate()
        .find(|(i, _)| *i != e && *i != g)
        .map(|(_, h)| h)
    {
        return Err(format!(
            "unknown column {bad:?}; the columns are email and groups"
        ));
    }
    Ok(table
        .rows
        .iter()
        .zip(&table.lines)
        .map(|(r, line)| SsoGrantRow {
            line: *line,
            email: r[e].clone(),
            groups: r[g]
                .split([',', ';', '|', ' '])
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(String::from)
                .collect(),
        })
        .collect())
}

fn names(v: &serde_json::Value) -> String {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

/// What an application of the list changed, in words.
fn applied_words(v: &serde_json::Value) -> String {
    let changed: Vec<String> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| {
            a["changed"].as_bool() == Some(true)
                || !names(&a["held"]).is_empty()
                || !names(&a["kept"]).is_empty()
        })
        .map(|a| {
            let mut w = format!(
                "{}: added {}; removed {}",
                a["user"].as_str().unwrap_or(""),
                or_none(names(&a["added"])),
                or_none(names(&a["removed"]))
            );
            let kept = names(&a["kept"]);
            if !kept.is_empty() {
                w.push_str(&format!("; kept {kept} (last enabled administrator)"));
            }
            let held = names(&a["held"]);
            if !held.is_empty() {
                w.push_str(&format!("; held back {held}"));
            }
            w
        })
        .collect();
    if changed.is_empty() {
        "no account changed".into()
    } else {
        changed.join(". ")
    }
}

fn or_none(s: String) -> String {
    if s.is_empty() { "(none)".into() } else { s }
}

/// The rows of the list as `list` and `get` show them.
fn grant_rows_of(list: &serde_json::Value) -> Vec<Value> {
    list["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| {
            Value::map([
                ("id", s(e["email"].as_str().unwrap_or(""))),
                ("email", s(e["email"].as_str().unwrap_or(""))),
                ("groups", Value::Text(names(&e["groups"]))),
                ("accounts", Value::Text(names(&e["accounts"]))),
            ])
        })
        .collect()
}

fn flag_of(x: &std::collections::BTreeMap<String, Value>, k: &str) -> Result<Option<bool>, String> {
    match x.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(Value::Text(t)) if t == "true" => Ok(Some(true)),
        Some(Value::Text(t)) if t == "false" => Ok(Some(false)),
        Some(_) => Err(format!("{k} must be true or false")),
    }
}

fn csv_list(
    x: &std::collections::BTreeMap<String, Value>,
    k: &str,
) -> Result<Option<Vec<String>>, String> {
    match x.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Text(t)) => Ok(Some(
            t.split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(String::from)
                .collect(),
        )),
        Some(Value::List(l)) => l
            .iter()
            .map(|v| match v {
                Value::Text(t) => Ok(t.clone()),
                _ => Err(format!("{k} must be a list of names")),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(format!("{k} must be a list of names")),
    }
}

/// The row of the one provider, or `None` when none is stored.
fn row(
    auth: &dyn Authenticator,
    admin: &obop_commands::Principal,
) -> Result<Option<Value>, String> {
    let b = api(auth)?.bindings(admin).map_err(msg)?;
    let p = &b["provider"];
    if p.is_null() {
        return Ok(None);
    }
    let flag = |v: &serde_json::Value| Value::Bool(v.as_bool() == Some(true));
    let names: Vec<&str> = b["break_glass"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
        .unwrap_or_default();
    Ok(Some(Value::map([
        ("id", s("provider")),
        ("tenant", s(p["tenant"].as_str().unwrap_or(""))),
        ("client_id", s(p["client_id"].as_str().unwrap_or(""))),
        ("enabled", flag(&p["enabled"])),
        ("secret_set", flag(&p["secret_set"])),
        ("modified_at", s(p["updated_at"].as_str().unwrap_or(""))),
        ("last_editor", s(p["updated_by"].as_str().unwrap_or(""))),
        ("break_glass", Value::Text(names.join(", "))),
        ("break_glass_enough", flag(&b["break_glass_enough"])),
        (
            "break_glass_min",
            Value::Int(b["break_glass_min"].as_i64().unwrap_or(2)),
        ),
        ("auto_create", flag(&p["auto_create"])),
        (
            "allowed_domains",
            Value::Text(self::names(&p["allowed_domains"])),
        ),
        (
            "default_groups",
            Value::Text(self::names(&p["default_groups"])),
        ),
        ("trust_idp_for_admins", flag(&p["trust_idp_for_admins"])),
    ])))
}

/// The command is a person's: it carries a client secret and decides who may sign in, so an agent
/// does not run it, not even as an approved proposal.
fn person_only(x: &std::collections::BTreeMap<String, Value>) -> Result<(), String> {
    person_only_of("Microsoft", x)
}

fn person_only_of(
    provider: &str,
    x: &std::collections::BTreeMap<String, Value>,
) -> Result<(), String> {
    let caller = text(x, "_caller").unwrap_or("");
    if obop_commands::account_of(caller) != caller {
        return Err(format!(
            "the {provider} sign-in configuration is changed by a person, not by an agent or a proposal of one"
        ));
    }
    Ok(())
}

type Handler = Box<dyn Fn(&dyn Authenticator, &Value) -> Result<Value, String> + Send + Sync>;
/// A handler that also needs the dispatcher (for the registered groups).
type GrantHandler =
    Box<dyn Fn(&dyn Authenticator, &Dispatcher, &Value) -> Result<Value, String> + Send + Sync>;

/// Bind the handlers. Called with the account handlers, once at start-up.
pub(crate) fn register(d: &Arc<Dispatcher>, auth: Arc<dyn Authenticator>) {
    let m = crate::installer::admin_module();
    let reg = |cmd: &str, h: Handler| {
        let (a, _w): (Arc<dyn Authenticator>, Weak<Dispatcher>) = (auth.clone(), Arc::downgrade(d));
        d.register(&m, "sso_provider", cmd, Box::new(move |v| h(&*a, v)));
    };
    reg(
        "list",
        Box::new(|auth, v| {
            let admin = acting(auth, input(v)?)?;
            Ok(Value::List(row(auth, &admin)?.into_iter().collect()))
        }),
    );
    reg(
        "get",
        Box::new(|auth, v| {
            let admin = acting(auth, input(v)?)?;
            row(auth, &admin)?.ok_or_else(|| "no Microsoft sign-in is configured".to_string())
        }),
    );
    reg(
        "configure",
        Box::new(|auth, v| {
            let x = input(v)?;
            person_only(x)?;
            let admin = acting(auth, x)?;
            let tenant = text(x, "tenant").ok_or("missing tenant (the tenant id, a GUID)")?;
            let client_id = text(x, "client_id").ok_or("missing client_id")?;
            let enabled = match x.get("enabled") {
                None | Some(Value::Null) => None,
                Some(Value::Bool(b)) => Some(*b),
                Some(Value::Text(t)) if t == "true" => Some(true),
                Some(Value::Text(t)) if t == "false" => Some(false),
                Some(_) => return Err("enabled must be true or false".into()),
            };
            api(auth)?
                .configure(&admin, tenant, client_id, text(x, "client_secret"), enabled)
                .map_err(msg)?;
            row(auth, &admin)?.ok_or_else(|| "the configuration was not stored".to_string())
        }),
    );
    reg(
        "clear",
        Box::new(|auth, v| {
            let x = input(v)?;
            person_only(x)?;
            let admin = acting(auth, x)?;
            api(auth)?.clear(&admin).map_err(msg)?;
            Ok(Value::map([("id", s("provider"))]))
        }),
    );
    let google = |cmd: &str, h: Handler| {
        let a: Arc<dyn Authenticator> = auth.clone();
        d.register(&m, "google_sign_in", cmd, Box::new(move |v| h(&*a, v)));
    };
    google(
        "list",
        Box::new(|auth, v| {
            let admin = acting(auth, input(v)?)?;
            Ok(Value::List(google_row(auth, &admin)?.into_iter().collect()))
        }),
    );
    google(
        "get",
        Box::new(|auth, v| {
            let admin = acting(auth, input(v)?)?;
            google_row(auth, &admin)?.ok_or_else(|| "Google sign-in is not configured".to_string())
        }),
    );
    google(
        "configure",
        Box::new(|auth, v| {
            let x = input(v)?;
            person_only_of("Google", x)?;
            let admin = acting(auth, x)?;
            let mut change = GoogleSsoChange::of(text(x, "client_id").ok_or("missing client_id")?);
            change.client_secret = text(x, "client_secret").map(String::from);
            change.enabled = flag_of(x, "enabled")?;
            // Given and empty means every domain; not given keeps what is stored.
            change.allowed_domains = match x.get("allowed_domains") {
                Some(Value::Text(t)) if t.trim().is_empty() => Some(Vec::new()),
                _ => csv_list(x, "allowed_domains")?,
            };
            api(auth)?.google_configure(&admin, &change).map_err(msg)?;
            google_row(auth, &admin)?.ok_or_else(|| "the configuration was not stored".to_string())
        }),
    );
    google(
        "clear",
        Box::new(|auth, v| {
            let x = input(v)?;
            person_only_of("Google", x)?;
            let admin = acting(auth, x)?;
            api(auth)?.google_clear(&admin).map_err(msg)?;
            Ok(Value::map([("id", s("google"))]))
        }),
    );
    let regd = |model: &'static str, cmd: &str, h: GrantHandler| {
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
    regd(
        "sso_provider",
        "set_open",
        Box::new(|auth, d, v| {
            let x = input(v)?;
            person_only(x)?;
            let admin = acting(auth, x)?;
            let change = SsoOpenChange {
                auto_create: flag_of(x, "auto_create")?,
                allowed_domains: csv_list(x, "allowed_domains")?,
                default_groups: csv_list(x, "default_groups")?,
                trust_idp_for_admins: flag_of(x, "trust_idp_for_admins")?,
            };
            api(auth)?
                .set_open(&admin, &change, &d.known_groups())
                .map_err(msg)?;
            row(auth, &admin)?.ok_or_else(|| "no Microsoft sign-in is configured".to_string())
        }),
    );
    regd(
        "sso_grant",
        "list",
        Box::new(|auth, _, v| {
            let admin = acting(auth, input(v)?)?;
            Ok(Value::List(grant_rows_of(
                &api(auth)?.grants(&admin).map_err(msg)?,
            )))
        }),
    );
    regd(
        "sso_grant",
        "get",
        Box::new(|auth, _, v| {
            let x = input(v)?;
            let admin = acting(auth, x)?;
            let id = text(x, "id")
                .or_else(|| text(x, "email"))
                .ok_or("missing id (the address)")?
                .trim()
                .to_lowercase();
            grant_rows_of(&api(auth)?.grants(&admin).map_err(msg)?)
                .into_iter()
                .find(|r| matches!(r, Value::Map(m) if m.get("id") == Some(&Value::text(&id))))
                .ok_or_else(|| format!("{id} is not on the grant list"))
        }),
    );
    regd(
        "sso_grant",
        "add",
        Box::new(|auth, d, v| {
            let x = input(v)?;
            let admin = acting(auth, x)?;
            let email = text(x, "email")
                .or_else(|| text(x, "id"))
                .ok_or("missing email")?;
            let groups = groups_of(x)?;
            let done = api(auth)?
                .grant_set(&admin, email, &groups, &d.known_groups())
                .map_err(msg)?;
            let email = done["email"].as_str().unwrap_or(email).to_string();
            let mut r = grant_rows_of(&api(auth)?.grants(&admin).map_err(msg)?)
                .into_iter()
                .find(|r| matches!(r, Value::Map(m) if m.get("id") == Some(&Value::text(&email))))
                .unwrap_or_else(|| Value::map([("id", s(&email)), ("email", s(&email))]));
            if let Value::Map(m) = &mut r {
                m.insert(
                    "result".into(),
                    Value::Text(applied_words(&done["applied"])),
                );
            }
            Ok(r)
        }),
    );
    regd(
        "sso_grant",
        "remove",
        Box::new(|auth, _, v| {
            let x = input(v)?;
            let admin = acting(auth, x)?;
            let email = text(x, "email")
                .or_else(|| text(x, "id"))
                .ok_or("missing email")?;
            let done = api(auth)?.grant_remove(&admin, email).map_err(msg)?;
            let email = done["email"].as_str().unwrap_or(email).to_string();
            Ok(Value::map([
                ("id", s(&email)),
                ("email", s(&email)),
                ("result", Value::Text(applied_words(&done["applied"]))),
            ]))
        }),
    );
    regd(
        "sso_grant",
        "import",
        Box::new(|auth, d, v| {
            let x = input(v)?;
            let admin = acting(auth, x)?;
            let csv = text(x, "csv").ok_or("missing csv (the list as CSV text: email,groups)")?;
            let rows = grant_rows(csv.as_bytes())?;
            let dry = flag_of(x, "dry_run")?.unwrap_or(false);
            let done = api(auth)?
                .grants_import(&admin, &rows, &d.known_groups(), dry)
                .map_err(msg)?;
            let n = |k: &str| done[k].as_array().map_or(0, Vec::len);
            let mut words = format!(
                "{} {} entries: {} added, {} changed, {} removed",
                if dry { "would hold" } else { "holds" },
                done["entries"].as_u64().unwrap_or(0),
                n("added"),
                n("changed"),
                n("removed")
            );
            if !dry {
                words.push_str(&format!("; {}", applied_words(&done["applied"])));
            }
            Ok(Value::map([
                ("id", s("import")),
                ("dry_run", Value::Bool(dry)),
                ("result", Value::Text(words)),
            ]))
        }),
    );
    regd(
        "sso_grant",
        "export",
        Box::new(|auth, _, v| {
            let admin = acting(auth, input(v)?)?;
            let list = api(auth)?.grants(&admin).map_err(msg)?;
            Ok(Value::map([
                ("id", s("export")),
                ("csv", Value::Text(grants_csv(&list["entries"]))),
            ]))
        }),
    );
    regd(
        "sso_grant",
        "apply",
        Box::new(|auth, _, v| {
            let admin = acting(auth, input(v)?)?;
            let done = api(auth)?.grants_apply(&admin).map_err(msg)?;
            Ok(Value::map([
                ("id", s("apply")),
                ("result", Value::Text(applied_words(&done["applied"]))),
            ]))
        }),
    );
}
