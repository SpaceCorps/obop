//! Fact 4: a guard a module puts on `create` and `update` of the records of the connectors app
//! sees who is calling, and it runs for every row of a bulk write too, so a gate there can refuse
//! everyone who is no person. Consent takes no bulk write at all.
//!
//! An action effect runs no command guard, so it would pass such a gate by. The app therefore
//! refuses action effects on these records (`Dispatcher::refuse_effects`), as D130 asks: the
//! install gate refuses a package that declares one, and the engine refuses the write when an
//! effect runs.

use crate::support::{account, agent, app, call, session};
use obop::app::App;
use obop_commands::{Principal, PrincipalKind, Verdict};
use obop_registry::{CommandDef, Effect, FieldDef, ModelDef, Module};
use obop_types::DataClass;
use serde_json::{Value as J, json};
use std::sync::{Arc, Mutex};

const GROUPS: [&str; 4] = [
    "connectors.user",
    "connectors.admin",
    "probe_pkg.user",
    "base.user",
];

const WATCHED: [&str; 6] = [
    "connection.create",
    "connection.update",
    "provider_policy.create",
    "provider_policy.update",
    "consent.create",
    "consent.update",
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct Hit {
    command: &'static str,
    caller: String,
    kind: PrincipalKind,
}

type Seen = Arc<Mutex<Vec<Hit>>>;

/// A guard in front of every watched command that writes down who called.
fn watch(app: &App) -> Seen {
    let seen = Seen::default();
    for command in WATCHED {
        let seen = seen.clone();
        app.dispatcher.prepend_guard(
            "connectors",
            command,
            false,
            Box::new(move |p, _| {
                seen.lock().unwrap().push(Hit {
                    command,
                    caller: p.id.clone(),
                    kind: p.kind,
                });
                Ok(Verdict::default())
            }),
        );
    }
    seen
}

/// Call `command` and check that the guard of `guarded` saw this caller. Gives the answer, so a
/// refusal by a later check is visible to the test.
fn sees(
    app: &App,
    seen: &Seen,
    who: &Principal,
    command: &str,
    input: J,
    guarded: &str,
) -> Result<J, String> {
    seen.lock().unwrap().clear();
    let answer = call(app, who, command, input);
    let hits = seen.lock().unwrap().clone();
    assert!(
        hits.iter()
            .any(|h| h.command == guarded && h.caller == who.id && h.kind == who.kind),
        "{command} by {}: the guard of {guarded} saw {hits:?}, the call answered {answer:?}",
        who.id
    );
    answer
        .map(|r| serde_json::from_str(&r.value.to_json().to_string()).expect("json"))
        .map_err(|e| format!("{e:?}"))
}

fn id_of(answer: &Result<J, String>) -> String {
    let v = answer.as_ref().expect("a created record");
    v["id"]
        .as_str()
        .unwrap_or_else(|| panic!("no id in {v}"))
        .to_string()
}

#[test]
fn the_guards_of_connector_records_see_the_caller_of_single_and_bulk_writes() {
    let app = app();
    let auth = account(&app, "ada", &GROUPS);
    let person = session(&auth, "ada");
    let bot = agent(&auth, &person, &GROUPS);
    assert_eq!(person.kind, PrincipalKind::User);
    assert_eq!(bot.kind, PrincipalKind::Agent);
    let seen = watch(&app);

    // One provider policy per provider, so each caller writes its own.
    for (who, provider, other) in [
        (&person, "csv_export", "webhook_out"),
        (&bot, "webhook_in", "rest_api_pull"),
    ] {
        let see = |command: &str, input: J, guarded: &str| {
            sees(&app, &seen, who, command, input, guarded)
        };
        let connection = id_of(&see(
            "connection.create",
            json!({"name": "one", "provider": "csv_export"}),
            "connection.create",
        ));
        see(
            "connection.update",
            json!({"id": connection, "name": "renamed"}),
            "connection.update",
        )
        .expect("renamed");
        see(
            "connection.bulk_create",
            json!({"rows": [{"name": "two", "provider": "csv_export"}]}),
            "connection.create",
        )
        .expect("bulk create");
        see(
            "connection.bulk_upsert",
            json!({"rows": [{"id": connection, "name": "upserted"}]}),
            "connection.update",
        )
        .expect("bulk upsert");

        let policy = id_of(&see(
            "provider_policy.create",
            json!({"provider": provider}),
            "provider_policy.create",
        ));
        see(
            "provider_policy.update",
            json!({"id": policy, "enabled": true}),
            "provider_policy.update",
        )
        .expect("updated");
        see(
            "provider_policy.bulk_create",
            json!({"rows": [{"provider": other}]}),
            "provider_policy.create",
        )
        .expect("bulk create");
        see(
            "provider_policy.bulk_upsert",
            json!({"rows": [{"id": policy, "enabled": false}]}),
            "provider_policy.update",
        )
        .expect("bulk upsert");

        let consent = id_of(&see(
            "consent.create",
            json!({"connection": connection, "purpose": "a test of the guards", "legal_basis": "contract"}),
            "consent.create",
        ));
        // Consent records are not edited; the guard still sees who tried.
        let refused = see(
            "consent.update",
            json!({"id": consent, "note": "changed"}),
            "consent.update",
        );
        assert!(refused.is_err());
        // Consent has no bulk write: its `create` is the module's own, so the kernel refuses a
        // bulk call that would pass it by.
        for (command, row) in [
            (
                "consent.bulk_create",
                json!({"connection": connection, "purpose": "the same test again", "legal_basis": "contract"}),
            ),
            (
                "consent.bulk_upsert",
                json!({"id": consent, "note": "changed"}),
            ),
        ] {
            let answer = call(&app, who, command, json!({"rows": [row]}));
            assert!(answer.is_err(), "{command}: {answer:?}");
        }
    }
}

/// An uploaded package whose action, as its effects, enables a provider, makes a connection and
/// records a legal basis for it.
const PACKAGE: &str = r#"
[module]
id = "probe_pkg"
version = "0.1.0"
name = "Probe"
description = "An action whose effects write records of the connectors app"
requires_core = "^0.2"

[[model]]
name = "probe_pkg_note"
description = "A note"
read_group = "probe_pkg.user"
write_group = "probe_pkg.user"

  [[model.field]]
  name = "title"
  description = "What it is"
  class = "none"

  [[model.field]]
  name = "state"
  description = "new or done"
  class = "none"
  kind = "select"
  options = ["new", "done"]

  [[model.action]]
  name = "finish"
  description = "Finish the note"
  field = "state"
  from = "new"
  to = "done"

    [[model.action.effect]]
    kind = "create"
    model = "provider_policy"
    map = { provider = "csv_export", enabled = true, legal_basis = "contract", dpa_recorded = true }

    [[model.action.effect]]
    kind = "create"
    model = "connection"
    as = "link"
    map = { name = "made by an effect", provider = "csv_export", owner_scope = "instance" }

    [[model.action.effect]]
    kind = "create"
    model = "consent"
    map = { connection = "$created.link", purpose = "made by an effect", legal_basis = "contract" }
"#;

/// The records of [`PACKAGE`]'s effects, each with the name of an action that creates one.
const REFUSED: [(&str, &str); 3] = [
    ("provider_policy", "allow"),
    ("connection", "link"),
    ("consent", "agree"),
];

/// One action for each of these records, in a module registered around the install gate, as a
/// package stored before the gate would be.
fn register_around_the_gate(app: &App) {
    let g = "probe_pkg.user";
    let field = |name: &'static str| FieldDef::new(name, "d", DataClass::None, false, g);
    let module = Module {
        id: "forced".to_string(),
        name: "Forced".to_string(),
        models: vec![ModelDef {
            name: "forced_note",
            description: "A note",
            read_group: g,
            write_group: g,
            access: None,
            fields: vec![field("title"), field("state").select(&["new", "done"])],
            commands: REFUSED
                .into_iter()
                .map(|(target, action)| {
                    CommandDef::new(action, "Write a record of the connectors app", g)
                        .transition("state", Some("new"), "done")
                        .effect(Effect::create(target, &[]))
                })
                .collect(),
            ext: Default::default(),
        }],
        ..Module::default()
    };
    app.dispatcher.register_crud(&module, &app.store);
    for (_, action) in REFUSED {
        app.dispatcher
            .register_transition(&module, "forced_note", action, &app.store);
    }
}

#[test]
fn an_action_effect_of_a_package_cannot_write_connector_records() {
    let app = app();
    let refused = app
        .installer
        .install(PACKAGE, "upload", "root")
        .expect_err("the package is refused at install");
    for (model, _) in REFUSED {
        assert!(
            refused.contains(&format!(
                "writes {model}, which is changed by its own commands only"
            )),
            "{model}: {refused}"
        );
    }

    // The engine refuses the same writes when such an effect runs, for an agent that holds the
    // write group of each record.
    register_around_the_gate(&app);
    let auth = account(&app, "ada", &GROUPS);
    let person = session(&auth, "ada");
    let bot = agent(&auth, &person, &GROUPS);
    let note = call(
        &app,
        &bot,
        "forced_note.create",
        json!({"title": "x", "state": "new"}),
    )
    .expect("a note");
    let note = note.value.to_json().to_string();
    let note: J = serde_json::from_str(&note).expect("json");
    for (model, action) in REFUSED {
        // A refused effect leaves the note as it was, so each action starts from `new`.
        let e = call(
            &app,
            &bot,
            &format!("forced_note.{action}"),
            json!({"id": note["id"]}),
        )
        .expect_err(action);
        assert!(
            format!("{e:?}").contains(&format!("{model} is changed by its own commands only")),
            "{model}: {e:?}"
        );
        assert_eq!(app.store.count(model), 0, "{model}");
    }
}
