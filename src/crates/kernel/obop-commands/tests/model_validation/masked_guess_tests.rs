//! K63: an update cannot tell an agent whether a value it sends equals the stored one for a field
//! it is shown masked. A value sent in clear for such a field counts as a change whatever it is;
//! only the token the agent was shown stands for the value unchanged. Both rules that compare a
//! sent value with the stored one answer the same for a right and a wrong guess: the frozen guard
//! of D77 and the rule that a wrapped action is not mixed with an edit.

use obop_commands::{CallError, Dispatcher, Principal, Store, Surface, Value, Vault, errors};
use obop_registry::{CommandDef, FieldDef as F, Guard, ModelDef, Module};
use obop_types::DataClass;

const U: &str = "mg.user";

fn module() -> Module {
    let f =
        |name: &'static str, personal: bool| F::new(name, "d", DataClass::Internal, personal, U);
    let doc = ModelDef {
        name: "mg_doc",
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![
            f("title", false),
            f("holder", true),
            f("state", false).select(&["draft", "posted"]),
            f("requester", true).default_value("$user").readonly(),
            F::new("since", "d", DataClass::ConfidentialHr, true, U),
        ],
        commands: vec![
            CommandDef::new("post", "Post", U).transition("state", Some("draft"), "posted"),
            CommandDef::new("reopen", "Reopen", U)
                .transition("state", Some("posted"), "draft")
                .approval(),
        ],
        ext: Default::default(),
    }
    .with_guard(
        Guard::frozen_in("state", &["posted"])
            .mutable(&["title"])
            .exit("draft", "reopen", &[]),
    );
    Module {
        id: "mg".into(),
        name: "Guess".into(),
        models: vec![doc],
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
        d.register_transition(&module, "mg_doc", "post", &store);
        d.register_transition(&module, "mg_doc", "reopen", &store);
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

    fn text(v: &Value, k: &str) -> String {
        match v {
            Value::Map(m) => match &m[k] {
                Value::Text(t) => t.clone(),
                other => panic!("{k}: {other:?}"),
            },
            other => panic!("{other:?}"),
        }
    }
}

fn update(id: &str, field: &str, value: &str) -> Value {
    Value::map([("id", Value::text(id)), (field, Value::text(value))])
}

#[test]
fn a_guess_of_a_masked_value_of_a_frozen_record_is_refused_right_or_wrong() {
    let r = Rig::new();
    let mut none = Vault::new();
    let doc = r
        .call(
            &r.person,
            &mut none,
            "mg_doc.create",
            Value::map([
                ("title", Value::text("T")),
                ("holder", Value::text("Alice")),
            ]),
        )
        .unwrap();
    let id = Rig::text(&doc, "id");
    r.call(
        &r.person,
        &mut none,
        "mg_doc.post",
        Value::map([("id", Value::text(&id))]),
    )
    .unwrap();

    // The agent reads the record and is shown the holder masked.
    let mut vault = Vault::new();
    let seen = r
        .call(
            &r.agent,
            &mut vault,
            "mg_doc.get",
            Value::map([("id", Value::text(&id))]),
        )
        .unwrap();
    let token = Rig::text(&seen, "holder");
    assert_ne!(token, "Alice", "the agent is shown a token");

    // A right and a wrong guess get the same answer: the frozen record refuses both.
    let mut answers = Vec::new();
    for guess in ["Alice", "Bob"] {
        let e = r
            .call(
                &r.agent,
                &mut vault,
                "mg_doc.update",
                update(&id, "holder", guess),
            )
            .unwrap_err();
        let c = errors::classify(&e);
        assert_eq!(c.code, "immutable_record", "{guess}: {:?}", c.body);
        answers.push(c.status);
    }
    assert_eq!(answers[0], answers[1]);
    // The token it was shown stands for the value unchanged, and a mutable field still changes.
    let input = Value::map([
        ("id", Value::text(&id)),
        ("holder", Value::text(&token)),
        ("title", Value::text("New")),
    ]);
    r.call(&r.agent, &mut vault, "mg_doc.update", input)
        .unwrap();
    // A person sees the value in clear and may send it back unchanged.
    r.call(
        &r.person,
        &mut none,
        "mg_doc.update",
        update(&id, "holder", "Alice"),
    )
    .unwrap();
}

#[test]
fn a_plan_an_agent_proposed_keeps_what_it_sent_in_clear_until_a_person_approves_it() {
    // K63, the rest: an update that reopens a posted record needs a person's approval, and the
    // agent puts a guess of the masked holder in it. Approving the plan answers the same for a
    // right and a wrong guess.
    let r = Rig::new();
    let mut none = Vault::new();
    let mut answers = Vec::new();
    for guess in ["Alice", "Bob"] {
        let doc = r
            .call(
                &r.person,
                &mut none,
                "mg_doc.create",
                Value::map([
                    ("title", Value::text("T")),
                    ("holder", Value::text("Alice")),
                ]),
            )
            .unwrap();
        let id = Rig::text(&doc, "id");
        r.call(
            &r.person,
            &mut none,
            "mg_doc.post",
            Value::map([("id", Value::text(&id))]),
        )
        .unwrap();
        let mut vault = Vault::new();
        let input = Value::map([
            ("id", Value::text(&id)),
            ("state", Value::text("draft")),
            ("holder", Value::text(guess)),
        ]);
        let plan = match r.call(&r.agent, &mut vault, "mg_doc.update", input) {
            Err(CallError::ApprovalRequired { plan_id }) => plan_id,
            other => panic!("{guess}: expected a plan, got {other:?}"),
        };
        let e =
            r.d.approve(&r.person, &mut Vault::new(), &plan)
                .map(|_| ())
                .unwrap_err();
        answers.push(errors::classify(&e).code);
    }
    assert_eq!(answers[0], answers[1], "{answers:?}");
    assert_eq!(answers[0], "immutable_record");
}

/// What a write says: "ok" or the code of its refusal.
fn code_of(out: Result<Value, CallError>) -> String {
    match out {
        Ok(_) => "ok".into(),
        Err(e) => errors::classify(&e).code.to_string(),
    }
}

impl Rig {
    fn make(&self, fields: &[(&str, Value)]) -> String {
        let made = self
            .call(
                &self.person,
                &mut Vault::new(),
                "mg_doc.create",
                row(fields),
            )
            .unwrap();
        Rig::text(&made, "id")
    }

    fn post(&self, id: &str) {
        let input = row(&[("id", Value::text(id))]);
        self.call(&self.person, &mut Vault::new(), "mg_doc.post", input)
            .unwrap();
    }

    fn shown(&self, vault: &mut Vault, id: &str, field: &str) -> String {
        let input = row(&[("id", Value::text(id))]);
        let seen = self.call(&self.agent, vault, "mg_doc.get", input).unwrap();
        Rig::text(&seen, field)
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

fn upsert(mode: &str, rows: Vec<Value>) -> Value {
    Value::map([("mode", Value::text(mode)), ("rows", Value::List(rows))])
}

/// The outcomes of the rows of a bulk answer.
fn outcomes(v: &Value) -> Vec<String> {
    match v {
        Value::Map(m) => match &m["outcomes"] {
            Value::List(l) => l
                .iter()
                .map(|o| match o {
                    Value::Text(t) => t.clone(),
                    other => panic!("{other:?}"),
                })
                .collect(),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// A row of a bulk upsert is judged by what that row sent: a null (or a guess) in one row does
/// not make the token that another row sends back count as a value sent in clear.
#[test]
fn a_row_of_a_bulk_upsert_is_not_judged_by_the_other_rows() {
    let r = Rig::new();
    let mut vault = Vault::new();
    let text = Value::text;
    let bare = r.make(&[("title", text("A")), ("requester", Value::Null)]);
    let held = r.make(&[("title", text("B"))]);
    let token = r.shown(&mut vault, &held, "requester");
    assert_ne!(token, "ann", "the agent is shown a token");
    let rows = |name: &str| {
        vec![
            row(&[
                ("id", text(&bare)),
                ("requester", Value::Null),
                ("title", text(name)),
            ]),
            row(&[
                ("id", text(&held)),
                ("requester", text(&token)),
                ("title", text(name)),
            ]),
        ]
    };

    // A read-only field: the rows go back as they were read.
    let done = r
        .call(
            &r.agent,
            &mut vault,
            "mg_doc.bulk_upsert",
            upsert("all_or_nothing", rows("T1")),
        )
        .unwrap();
    assert_eq!(outcomes(&done), ["updated", "updated"]);

    // The same as a proposal that a person approves.
    let plan = match r.d.call_proposing(
        Surface::Rest,
        &r.agent,
        &mut vault,
        "mg_doc.bulk_upsert",
        &upsert("all_or_nothing", rows("T2")),
    ) {
        Err(CallError::ApprovalRequired { plan_id }) => plan_id,
        other => panic!("{other:?}"),
    };
    let done = r.d.approve(&r.person, &mut Vault::new(), &plan).unwrap();
    assert_eq!(outcomes(&done.value), ["updated", "updated"]);

    // A guess in one row is refused there and nowhere else.
    let mut guessed = rows("T3");
    guessed[0] = row(&[("id", text(&bare)), ("requester", text("zed"))]);
    let done = r
        .call(
            &r.agent,
            &mut vault,
            "mg_doc.bulk_upsert",
            upsert("partial", guessed),
        )
        .unwrap();
    assert_eq!(outcomes(&done), ["failed", "updated"]);

    // A frozen record whose masked field comes back as its token is not changed by the row
    // beside it, which empties the same field or fills it.
    let filled = r.make(&[("title", text("C")), ("holder", text("Alice"))]);
    r.post(&filled);
    let holder = r.shown(&mut vault, &filled, "holder");
    for beside in [Value::Null, text("Bob")] {
        let rows = vec![
            row(&[("id", text(&bare)), ("holder", beside.clone())]),
            row(&[
                ("id", text(&filled)),
                ("holder", text(&holder)),
                ("title", text("T4")),
            ]),
        ];
        let done = r
            .call(
                &r.agent,
                &mut vault,
                "mg_doc.bulk_upsert",
                upsert("all_or_nothing", rows),
            )
            .unwrap_or_else(|e| panic!("{beside:?}: {e:?}"));
        assert_eq!(outcomes(&done), ["updated", "updated"], "{beside:?}");
    }
    // A null for a masked field of a frozen record that has none is what the agent was shown.
    let empty = r.make(&[("title", text("D"))]);
    r.post(&empty);
    let back = row(&[("id", text(&empty)), ("holder", Value::Null)]);
    r.call(&r.agent, &mut vault, "mg_doc.update", back).unwrap();
}

/// A token stands for the value it was shown for, in the field it was shown in. An agent can have
/// a token of any text by writing the text into a masked field and reading it back, so a token in
/// another field counts as a value the agent chose, whatever it stands for.
#[test]
fn a_token_of_another_field_is_no_way_to_try_a_guess() {
    let r = Rig::new();
    let mut vault = Vault::new();
    let text = Value::text;
    let posted = r.make(&[
        ("title", text("T")),
        ("since", text("2026-01-01")),
        ("holder", text("Alice")),
    ]);
    r.post(&posted);
    // `since` is withheld from the agent; `holder` is masked. It makes tokens of both guesses.
    let answers: Vec<(String, String)> = ["2026-01-01", "2026-02-02"]
        .into_iter()
        .map(|guess| {
            let own = row(&[("title", text("own")), ("holder", text(guess))]);
            let made = r.call(&r.agent, &mut vault, "mg_doc.create", own).unwrap();
            let token = Rig::text(&made, "holder");
            assert!(token.starts_with("HOLDER_"), "{token}");
            let mut ask = |field: &str| {
                let input = row(&[("id", text(&posted)), (field, text(&token))]);
                code_of(r.call(&r.agent, &mut vault, "mg_doc.update", input))
            };
            (ask("since"), ask("requester"))
        })
        .collect();
    assert_eq!(answers[0], answers[1], "{answers:?}");
    assert_eq!(answers[0].0, "immutable_record", "{answers:?}");
}

/// The wrapper that keeps a sent or signed request from staff and agents judges a value sent in
/// clear for a masked field as a change, right or wrong (the model needs only the name the
/// wrapper is put around).
#[test]
fn a_sent_or_signed_request_confirms_no_guess_of_its_signer() {
    let f =
        |name: &'static str, personal: bool| F::new(name, "d", DataClass::Internal, personal, U);
    let request = ModelDef {
        name: "sign_request",
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![
            f("title", false),
            f("signer_email", true),
            f("state", false).select(&["draft", "sent", "signed"]),
        ],
        commands: vec![],
        ext: Default::default(),
    };
    let module = Module {
        id: "sg".into(),
        name: "Requests".into(),
        models: vec![request],
        ..Module::default()
    };
    let store = Store::open("memory:").unwrap();
    let d = Dispatcher::new();
    d.register_crud(&module, &store);
    let person = Principal::user("ann", &[U]);
    let agent = Principal::agent("ann/agent", &[U], &[U]);
    let call = |who: &Principal, vault: &mut Vault, c: &str, input: Value| {
        d.call(Surface::Rest, who, vault, c, &input)
            .map(|r| r.value)
    };
    let text = Value::text;
    for state in ["sent", "signed"] {
        let made = call(
            &person,
            &mut Vault::new(),
            "sign_request.create",
            row(&[
                ("title", text("T")),
                ("signer_email", text("sam@example.com")),
                ("state", text(state)),
            ]),
        )
        .unwrap();
        let id = Rig::text(&made, "id");
        let mut vault = Vault::new();
        let mut ask = |email: &str| {
            let input = row(&[("id", text(&id)), ("signer_email", text(email))]);
            match call(&agent, &mut vault, "sign_request.update", input) {
                Ok(_) => "ok".to_string(),
                Err(CallError::Handler(m)) => m,
                Err(other) => format!("{other:?}"),
            }
        };
        let right = ask("sam@example.com");
        assert_eq!(right, ask("kim@example.com"), "{state}");
        assert_ne!(right, "ok", "{state}");
        // The token the agent was shown still stands for the request as it is.
        let get = row(&[("id", text(&id))]);
        let seen = call(&agent, &mut vault, "sign_request.get", get).unwrap();
        let back = row(&[
            ("id", text(&id)),
            ("signer_email", text(&Rig::text(&seen, "signer_email"))),
        ]);
        call(&agent, &mut vault, "sign_request.update", back).unwrap();
    }
}
