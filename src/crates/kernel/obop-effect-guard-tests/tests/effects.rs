//! An action effect writes through the engine and runs no guard of a command, so the module of a
//! record whose guards protect it refuses effects on it: the connections, provider policies and
//! consents of Connectors, the mail servers, messages and templates of mail, and the trips and
//! points of mileage. The install gate refuses a package with such an effect, and the engine
//! refuses the write when an effect runs.

use obop::Build;
use obop::app::App;
use obop_commands::{Principal, Surface, Value, Vault};
use obop_registry::{CommandDef, Effect, FieldDef, ModelDef, Module};

/// Every guarded record, with one of its fields for the manifest of a package and the name of the
/// action that tries to write it at run time.
const GUARDED: [(&str, &str, &str); 8] = [
    ("connection", r#"name = "$self.title""#, "link"),
    ("provider_policy", r#"provider = "$self.title""#, "allow"),
    ("consent", r#"purpose = "$self.title""#, "agree"),
    ("mail_server", r#"name = "$self.title""#, "serve"),
    ("outbound_mail", r#"subject = "$self.title""#, "queue"),
    ("mail_template", r#"key = "$self.title""#, "word"),
    ("mileage_trip", r#"purpose = "$self.title""#, "drive"),
    ("mileage_point", "seq = 1", "mark"),
];

fn app() -> App {
    App::in_memory(&Build::stock()).expect("the stock app")
}

/// A package with one action, whose one effect creates a `target` record.
fn package(target: &str, field: &str) -> String {
    format!(
        r#"
[module]
id = "probe"
version = "0.1.0"
name = "Probe"
description = "An action with one effect"
requires_core = "^0.2"

[[model]]
name = "probe_note"
description = "A note"
read_group = "probe.user"
write_group = "probe.user"

  [[model.field]]
  name = "title"
  description = "The title"
  class = "none"

  [[model.field]]
  name = "state"
  description = "new or done"
  class = "none"
  kind = "select"
  options = ["new", "done"]

  [[model.action]]
  name = "apply"
  description = "Apply the note"
  field = "state"
  from = "new"
  to = "done"

    [[model.action.effect]]
    kind = "create"
    model = "{target}"
    map = {{ {field} }}
"#
    )
}

#[test]
fn a_package_whose_effect_writes_a_guarded_record_is_refused_at_install() {
    let app = app();
    for (target, field, _) in GUARDED {
        let e = app
            .installer
            .install(&package(target, field), "upload", "root")
            .expect_err(target);
        assert!(
            e.contains(&format!(
                "writes {target}, which is changed by its own commands only"
            )),
            "{target}: {e}"
        );
    }
    // The same package with an effect on its own record installs.
    app.installer
        .install(
            &package("probe_note", r#"title = "$self.title""#),
            "upload",
            "root",
        )
        .expect("an effect on the package's own record");
}

/// A module registered around the install gate, as a package stored before the gate would be: the
/// engine refuses each write when the effect runs, for an administrator too.
#[test]
fn an_effect_on_a_guarded_record_is_refused_when_it_runs() {
    let app = app();
    let g = "probe.user";
    let field = |n: &'static str| FieldDef::new(n, "d", obop_types::DataClass::None, false, g);
    let module = Module {
        id: "forced".into(),
        name: "forced".into(),
        models: vec![ModelDef {
            name: "forced_note",
            description: "d",
            read_group: g,
            write_group: g,
            access: None,
            fields: vec![field("title"), field("state").select(&["new", "done"])],
            commands: GUARDED
                .into_iter()
                .map(|(target, _, action)| {
                    CommandDef::new(action, "Write a guarded record", g)
                        .transition("state", Some("new"), "done")
                        .effect(Effect::create(target, &[]))
                })
                .collect(),
            ext: Default::default(),
        }],
        network_destinations: vec![],
        description: String::new(),
        translations: Default::default(),
        meta: Default::default(),
    };
    let d = &app.dispatcher;
    d.register_crud(&module, &app.store);
    for (_, _, action) in GUARDED {
        d.register_transition(&module, "forced_note", action, &app.store);
    }
    let who = Principal::user("admin", &["platform.admin"]);
    let input = |pairs: &[(&str, &str)]| {
        Value::Map(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), Value::text(*v)))
                .collect(),
        )
    };
    let made = d
        .call(
            Surface::Rest,
            &who,
            &mut Vault::new(),
            "forced_note.create",
            &input(&[("title", "Forged"), ("state", "new")]),
        )
        .unwrap_or_else(|e| panic!("{e:?}"));
    let id = made.value.to_json()["id"].as_str().unwrap().to_string();
    for (target, _, action) in GUARDED {
        let before = app.store.count(target);
        // A refused effect leaves the note as it was, so each action starts from `new`.
        let e = d
            .call(
                Surface::Rest,
                &who,
                &mut Vault::new(),
                &format!("forced_note.{action}"),
                &input(&[("id", &id)]),
            )
            .expect_err(action);
        assert!(
            format!("{e:?}").contains(&format!("{target} is changed by its own commands only")),
            "{target}: {e:?}"
        );
        assert_eq!(app.store.count(target), before, "{target}");
    }
}

/// Only the guarded records are refused: the records of the built-in apps that packages create
/// with an effect stay writable.
#[test]
fn the_other_records_of_the_built_in_apps_stay_writable_by_an_effect() {
    let app = app();
    for model in ["party", "product", "sale_order", "invoice", "invoice_line"] {
        assert!(app.dispatcher.effects_may_write(model), "{model}");
    }
    for (model, _, _) in GUARDED {
        assert!(app.dispatcher.has_model(model), "{model}");
        assert!(!app.dispatcher.effects_may_write(model), "{model}");
    }
}
