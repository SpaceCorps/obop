//! A state field that actions move (D48), when the caller is not shown it in clear (D40): no
//! refusal names a state the record is in or could go to, and what an `update` or a
//! `bulk_upsert` row sends for it is never compared with what is stored, so a right guess reads
//! like a wrong one. The token the agent was shown, and an empty value where it is shown the
//! field masked, leave the state as it is.

use obop_commands::{CallError, Dispatcher, Principal, Store, Surface, Value, Vault};
use obop_registry::{CommandDef, Effect, FieldDef as F, Guard, ModelDef, Module};
use obop_types::DataClass;

const U: &str = "hs.user";
/// The group of `grade`, which neither `ann` nor her agent holds.
const BOSS: &str = "hs.boss";

/// Every value a state of the module can hold, as a refusal would quote it.
const STATES: [&str; 8] = [
    "\"draft\"",
    "\"review\"",
    "\"done\"",
    "\"a\"",
    "\"b\"",
    "\"c\"",
    "posted",
    "void",
];

fn plain(name: &'static str) -> F {
    F::new(name, "d", DataClass::None, false, U)
}

/// Personal data: an agent is shown it masked, a person in clear.
fn masked(name: &'static str) -> F {
    F::new(name, "d", DataClass::Internal, true, U)
}

fn model(name: &'static str, fields: Vec<F>, commands: Vec<CommandDef>) -> ModelDef {
    ModelDef {
        name,
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields,
        commands,
        ext: Default::default(),
    }
}

fn action(name: &'static str, field: &str, from: &str, to: &str) -> CommandDef {
    CommandDef::new(name, "d", U).transition(field, Some(from), to)
}

fn module() -> Module {
    let doc = model(
        "hs_doc",
        vec![
            plain("title"),
            masked("stage").select(&["draft", "review", "done"]),
            F::new("grade", "d", DataClass::None, false, BOSS).select(&["a", "b", "c"]),
        ],
        vec![
            action("send", "stage", "draft", "review"),
            action("finish", "stage", "review", "done"),
            action("raise", "grade", "a", "b"),
            action("lift", "grade", "b", "c"),
        ],
    );
    // An action of another model that runs `send` on the document it names.
    let parcel = model(
        "hs_parcel",
        vec![
            plain("doc").reference("hs_doc"),
            plain("state").select(&["new", "sent"]),
        ],
        vec![
            action("ship", "state", "new", "sent")
                .effect(Effect::set_state_ref("hs_doc", "doc", "send")),
        ],
    );
    let sheet = model(
        "hs_sheet",
        vec![
            plain("title"),
            plain("code"),
            masked("state").select(&["open", "posted", "void"]),
        ],
        vec![
            action("post", "state", "open", "posted"),
            action("cancel", "state", "open", "void"),
        ],
    )
    .with_guard(
        Guard::frozen_in("state", &["posted"])
            .mutable(&["title"])
            .no_delete_in("state", &["void"]),
    );
    Module {
        id: "hs".into(),
        name: "Hidden states".into(),
        models: vec![doc, parcel, sheet],
        ..Module::default()
    }
}

struct Rig {
    d: Dispatcher,
    person: Principal,
    agent: Principal,
}

impl Rig {
    fn new() -> Self {
        let module = module();
        let v = obop_registry::check_module(&module);
        assert!(v.is_empty(), "{v:?}");
        let store = Store::open("memory:").unwrap();
        let d = Dispatcher::new();
        d.register_crud(&module, &store);
        for m in &module.models {
            for c in &m.commands {
                d.register_transition(&module, m.name, c.name, &store);
            }
        }
        Self {
            d,
            person: Principal::user("ann", &[U]),
            agent: Principal::agent("ann/agent", &[U], &[U]),
        }
    }

    fn call(
        &self,
        who: &Principal,
        vault: &mut Vault,
        c: &str,
        input: Value,
    ) -> Result<Value, CallError> {
        self.d
            .call(Surface::Rest, who, vault, c, &input)
            .map(|r| r.value)
    }

    /// A call by a person who holds every group of the module.
    fn all(&self, c: &str, input: Value) -> Value {
        let all = Principal::user("root", &[U, BOSS]);
        self.call(&all, &mut Vault::new(), c, input)
            .unwrap_or_else(|e| panic!("{c}: {e:?}"))
    }

    fn make(&self, model: &str, fields: &[(&str, Value)]) -> String {
        let made = self.all(&format!("{model}.create"), row(fields));
        text_of(&field(&made, "id"))
    }

    /// A document that is in review, with grade b.
    fn doc(&self) -> String {
        let id = self.make("hs_doc", &[("title", Value::text("T"))]);
        self.all("hs_doc.send", by_id(&id, &[]));
        self.all("hs_doc.raise", by_id(&id, &[]));
        id
    }

    /// The stored document, as who is shown all of it reads it.
    fn stored(&self, id: &str) -> (String, String, String) {
        let v = self.all("hs_doc.get", by_id(id, &[]));
        let t = |k: &str| text_of(&field(&v, k));
        (t("title"), t("stage"), t("grade"))
    }
}

fn field(v: &Value, k: &str) -> Value {
    match v {
        Value::Map(m) => m.get(k).cloned().unwrap_or(Value::Null),
        other => panic!("{other:?}"),
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::Text(t) => t.to_string(),
        other => panic!("not a text: {other:?}"),
    }
}

fn row(fields: &[(&str, Value)]) -> Value {
    Value::Map(
        fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    )
}

fn by_id(id: &str, fields: &[(&str, Value)]) -> Value {
    let mut all = vec![("id", Value::text(id))];
    all.extend(fields.iter().cloned());
    row(&all)
}

fn upsert(dry_run: bool, one: Value) -> Value {
    Value::map([
        ("mode", Value::text("partial")),
        ("dry_run", Value::Bool(dry_run)),
        ("rows", Value::List(vec![one])),
    ])
}

/// What a bulk answer says of its rows (the batch id differs from call to call).
fn said_of_rows(out: Result<Value, CallError>) -> String {
    match out {
        Ok(v) => format!("{:?} {:?}", field(&v, "outcomes"), field(&v, "errors")),
        Err(e) => format!("{e:?}"),
    }
}

fn words(out: Result<Value, CallError>) -> String {
    match out {
        Err(CallError::Handler(m)) => m,
        other => panic!("{other:?}"),
    }
}

fn names_no_state(said: &str) {
    for s in STATES {
        assert!(!said.contains(s), "names {s}: {said}");
    }
}

#[test]
fn a_refusal_names_no_state_the_caller_is_not_shown() {
    let r = Rig::new();
    let id = r.doc();
    let mut vault = Vault::new();
    let parcel = r.make("hs_parcel", &[("doc", Value::text(&id))]);
    let agent_calls = [
        (
            "hs_doc.update",
            by_id(&id, &[("stage", Value::text("draft"))]),
        ),
        ("hs_doc.update", by_id(&id, &[("grade", Value::text("a"))])),
        ("hs_doc.send", by_id(&id, &[])),
        ("hs_doc.raise", by_id(&id, &[])),
        // The action that an effect starts is refused inside the run.
        ("hs_parcel.ship", by_id(&parcel, &[])),
    ];
    for (c, input) in agent_calls {
        names_no_state(&words(r.call(&r.agent, &mut vault, c, input)));
    }
    for name in ["stage", "grade"] {
        let value = if name == "stage" { "draft" } else { "a" };
        let input = upsert(true, by_id(&id, &[(name, Value::text(value))]));
        names_no_state(&said_of_rows(r.call(
            &r.agent,
            &mut vault,
            "hs_doc.bulk_upsert",
            input,
        )));
    }
    // A person who lacks the group of `grade` is told no more than the agent.
    for (c, input) in [
        ("hs_doc.update", by_id(&id, &[("grade", Value::text("a"))])),
        ("hs_doc.raise", by_id(&id, &[])),
    ] {
        names_no_state(&words(r.call(&r.person, &mut vault, c, input)));
    }
    // Whoever reads the field is told where the record is, as before.
    let said = words(r.call(
        &r.person,
        &mut vault,
        "hs_doc.update",
        by_id(&id, &[("stage", Value::text("draft"))]),
    ));
    assert!(said.contains("cannot change from \"review\""), "{said}");
    let said = words(r.call(&r.person, &mut vault, "hs_doc.send", by_id(&id, &[])));
    assert!(said.contains("it is \"review\""), "{said}");
}

#[test]
fn a_right_guess_of_a_hidden_state_is_answered_like_a_wrong_one() {
    // The agent is shown `stage` masked and `grade` not at all; `ann` is not shown `grade`.
    for (name, options) in [
        ("stage", ["review", "draft", "done"]),
        ("grade", ["b", "a", "c"]),
    ] {
        let r = Rig::new();
        let id = r.doc();
        let mut vault = Vault::new();
        let callers = match name {
            "stage" => vec![&r.agent],
            _ => vec![&r.agent, &r.person],
        };
        for who in callers {
            let mut said = Vec::new();
            for guess in options {
                let sent = by_id(&id, &[(name, Value::text(guess))]);
                let one = r.call(who, &mut vault, "hs_doc.update", sent.clone());
                assert!(one.is_err(), "{} {name}={guess}: {one:?}", who.id);
                let dry = said_of_rows(r.call(
                    who,
                    &mut vault,
                    "hs_doc.bulk_upsert",
                    upsert(true, sent.clone()),
                ));
                let real = said_of_rows(r.call(
                    who,
                    &mut vault,
                    "hs_doc.bulk_upsert",
                    upsert(false, sent),
                ));
                assert!(!dry.contains("rate_limited"), "{dry}");
                said.push((one, dry, real));
            }
            // `options[0]` is the stored value: it reads as the two wrong ones do.
            assert_eq!(said[0], said[1], "{} {name}", who.id);
            assert_eq!(said[0], said[2], "{} {name}", who.id);
        }
        // A proposal that a person would approve is answered alike too.
        let mut proposed = |guess: &str| {
            let sent = by_id(&id, &[(name, Value::text(guess))]);
            r.d.call_proposing(Surface::Mcp, &r.agent, &mut vault, "hs_doc.update", &sent)
                .map(|x| x.value)
        };
        let (right, wrong) = (proposed(options[0]), proposed(options[1]));
        assert_eq!(right, wrong, "{name}");
        assert!(matches!(right, Err(CallError::Handler(_))), "{right:?}");
        assert_eq!(
            r.stored(&id),
            ("T".into(), "review".into(), "b".into()),
            "{name}"
        );
    }
}

#[test]
fn the_token_an_agent_was_shown_leaves_the_hidden_state_as_it_is() {
    let r = Rig::new();
    let id = r.doc();
    let other = r.make("hs_doc", &[("title", Value::text("Other"))]);
    let mut vault = Vault::new();
    let get = |vault: &mut Vault, id: &str| {
        r.call(&r.agent, vault, "hs_doc.get", by_id(id, &[]))
            .unwrap()
    };
    let token = field(&get(&mut vault, &id), "stage");
    assert!(text_of(&token).starts_with("STAGE_"), "{token:?}");
    // The token of another record holds another state; it is not compared either.
    let stranger = field(&get(&mut vault, &other), "stage");
    assert_ne!(token, stranger);
    for (n, value) in [token.clone(), stranger, Value::text(""), Value::Null]
        .into_iter()
        .enumerate()
    {
        let title = format!("T{n}");
        let back = by_id(
            &id,
            &[("title", Value::text(&title)), ("stage", value.clone())],
        );
        r.call(&r.agent, &mut vault, "hs_doc.update", back)
            .unwrap_or_else(|e| panic!("{value:?}: {e:?}"));
        assert_eq!(
            r.stored(&id),
            (title, "review".into(), "b".into()),
            "{value:?}"
        );
        // A row that sends a field the caller does not read in clear counts as updated (D40).
        for dry_run in [true, false] {
            let sent = upsert(dry_run, by_id(&id, &[("stage", value.clone())]));
            let out = r
                .call(&r.agent, &mut vault, "hs_doc.bulk_upsert", sent)
                .unwrap();
            assert_eq!(
                field(&out, "outcomes"),
                Value::List(vec![Value::text("updated")]),
                "{value:?}: {out:?}"
            );
        }
    }
    // A plan a person approves runs under the same rule.
    let sent = by_id(&id, &[("title", Value::text("P")), ("stage", token)]);
    let asked =
        r.d.call_proposing(Surface::Mcp, &r.agent, &mut vault, "hs_doc.update", &sent);
    let Err(CallError::ApprovalRequired { plan_id }) = asked else {
        panic!("{asked:?}")
    };
    r.d.approve(&r.person, &mut Vault::new(), &plan_id).unwrap();
    assert_eq!(r.stored(&id), ("P".into(), "review".into(), "b".into()));
}

#[test]
fn a_frozen_or_undeletable_record_names_no_hidden_state() {
    let r = Rig::new();
    let posted = r.make("hs_sheet", &[("title", Value::text("P"))]);
    r.all("hs_sheet.post", by_id(&posted, &[]));
    let void = r.make("hs_sheet", &[("title", Value::text("V"))]);
    r.all("hs_sheet.cancel", by_id(&void, &[]));
    let mut vault = Vault::new();
    let changed = by_id(&posted, &[("code", Value::text("x"))]);
    for (c, input) in [
        ("hs_sheet.update", changed.clone()),
        ("hs_sheet.delete", by_id(&posted, &[])),
        ("hs_sheet.delete", by_id(&void, &[])),
    ] {
        let said = words(r.call(&r.agent, &mut vault, c, input));
        assert!(said.contains("hs_sheet"), "{said}");
        names_no_state(&said);
    }
    for (input, c) in [
        (upsert(true, changed), "hs_sheet.bulk_upsert"),
        (
            Value::map([
                ("ids", Value::List(vec![Value::text(&posted)])),
                ("dry_run", Value::Bool(true)),
                ("mode", Value::text("partial")),
            ]),
            "hs_sheet.bulk_delete",
        ),
    ] {
        let out = r.call(&r.agent, &mut vault, c, input);
        names_no_state(&said_of_rows(out));
    }
    // A person who reads the state is told it, as before.
    let said = words(r.call(
        &r.person,
        &mut vault,
        "hs_sheet.delete",
        by_id(&posted, &[]),
    ));
    assert!(said.contains("is posted and cannot be deleted"), "{said}");
    let said = words(r.call(&r.person, &mut vault, "hs_sheet.delete", by_id(&void, &[])));
    assert!(said.contains("is void and cannot be deleted"), "{said}");
}
