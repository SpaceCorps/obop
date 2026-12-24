//! What an agent is shown of a masked field, and what a token it sends back becomes (D40).
//!
//! O39: a null stays null, and a value that is not text gets a token that restores to the same
//! typed value, so an agent that reads a record and sends it back writes what was there.
//! O37: a token is not restored into a field the agent is shown in clear, where it would read the
//! value the token hides (and so would everyone who reads that field).

use obop_commands::{CallError, Dispatcher, Principal, Store, Surface, Value, Vault};
use obop_registry::{FieldDef as F, FieldKind, ModelDef, Module};
use obop_types::DataClass;

const U: &str = "mr.user";

fn module() -> Module {
    let personal = |name: &'static str| F::new(name, "d", DataClass::Internal, true, U);
    let plain = |name: &'static str| F::new(name, "d", DataClass::None, false, U);
    let card = ModelDef {
        name: "mr_card",
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![
            personal("holder"),
            personal("nickname"),
            personal("score").kind(FieldKind::Number),
            personal("vip").kind(FieldKind::Bool),
            personal("badge").unique(),
            plain("title"),
            plain("rank").kind(FieldKind::Number),
        ],
        commands: vec![],
        ext: Default::default(),
    };
    Module {
        id: "mr".into(),
        name: "Restore".into(),
        models: vec![card],
        ..Module::default()
    }
}

struct Rig {
    d: Dispatcher,
    store: Store,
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
        Self {
            d,
            store,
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

    fn get(&self, who: &Principal, vault: &mut Vault, id: &str) -> Value {
        self.call(
            who,
            vault,
            "mr_card.get",
            Value::map([("id", Value::text(id))]),
        )
        .unwrap()
    }

    /// A card with a holder, a score and an empty nickname and vip, made by a person.
    fn card(&self) -> String {
        let v = self
            .call(
                &self.person,
                &mut Vault::new(),
                "mr_card.create",
                Value::map([
                    ("holder", Value::text("Ada Lovelace")),
                    ("score", Value::Int(42)),
                    ("title", Value::text("Gold")),
                    ("rank", Value::Int(1)),
                ]),
            )
            .unwrap();
        field(&v, "id").as_text().to_string()
    }
}

fn field(v: &Value, k: &str) -> Value {
    match v {
        Value::Map(m) => m.get(k).cloned().unwrap_or(Value::Null),
        other => panic!("{other:?}"),
    }
}

trait AsText {
    fn as_text(&self) -> &str;
}

impl AsText for Value {
    fn as_text(&self) -> &str {
        match self {
            Value::Text(t) => t,
            other => panic!("not a text: {other:?}"),
        }
    }
}

/// O39: the agent's read; and the same record sent back whole changes nothing.
#[test]
fn an_agent_is_shown_null_as_null_and_a_number_as_a_token_of_that_number() {
    let r = Rig::new();
    let id = r.card();
    let mut vault = Vault::new();
    let seen = r.get(&r.agent, &mut vault, &id);
    assert!(field(&seen, "holder").as_text().starts_with("HOLDER_"));
    assert_eq!(
        field(&seen, "nickname"),
        Value::Null,
        "a null is not a secret"
    );
    assert_eq!(field(&seen, "vip"), Value::Null);
    let score = field(&seen, "score");
    assert!(score.as_text().starts_with("SCORE_"), "{score:?}");
    // Sent back whole (the id, the tokens, the nulls and the plain fields as read).
    let Value::Map(mut back) = seen else { panic!() };
    back.retain(|k, _| k != "row_version");
    r.call(&r.agent, &mut vault, "mr_card.update", Value::Map(back))
        .unwrap();
    let now = r.get(&r.person, &mut Vault::new(), &id);
    assert_eq!(field(&now, "holder"), Value::text("Ada Lovelace"));
    assert_eq!(
        field(&now, "score"),
        Value::Int(42),
        "the number, not a text"
    );
    assert_eq!(
        field(&now, "nickname"),
        Value::Null,
        "not the text [masked]"
    );
    assert_eq!(field(&now, "vip"), Value::Null);
}

/// What a token hides is not read back out of a refusal: not by naming a record or a field with
/// the token, which puts nothing back, and not through a refusal that quotes a value the token
/// did put back, whose words are withheld.
#[test]
fn a_refusal_does_not_say_what_a_token_hides() {
    let r = Rig::new();
    let id = r.card();
    let mut vault = Vault::new();
    let token = field(&r.get(&r.agent, &mut vault, &id), "holder");
    r.call(
        &r.person,
        &mut Vault::new(),
        "mr_card.create",
        Value::map([("badge", Value::text("Ada Lovelace"))]),
    )
    .unwrap();
    let condition = Value::map([
        ("field", token.clone()),
        ("op", Value::text("eq")),
        ("value", Value::text("x")),
    ]);
    let sort = Value::map([("field", token.clone()), ("dir", Value::text("asc"))]);
    for (command, input, put_back) in [
        ("mr_card.get", Value::map([("id", token.clone())]), false),
        (
            "mr_card.search",
            Value::map([("filter", Value::List(vec![condition]))]),
            false,
        ),
        (
            "mr_card.search",
            Value::map([("order", Value::List(vec![sort]))]),
            false,
        ),
        (
            "mr_card.create",
            Value::map([("badge", token.clone())]),
            true,
        ),
    ] {
        let e = r.call(&r.agent, &mut vault, command, input).unwrap_err();
        let CallError::Handler(said) = &e else {
            panic!("{command}: {e:?}")
        };
        let says = if put_back {
            "the reason is withheld"
        } else {
            token.as_text()
        };
        assert!(
            said.contains(says) && !said.contains("Lovelace"),
            "{command}: {said}"
        );
    }
    // The rows a bulk write lists as refused, too.
    let rows = Value::List(vec![Value::map([("badge", token.clone())])]);
    let listed = r
        .call(
            &r.agent,
            &mut vault,
            "mr_card.bulk_create",
            Value::map([("dry_run", Value::Bool(true)), ("rows", rows)]),
        )
        .unwrap();
    let said = format!("{:?}", field(&listed, "errors"));
    assert!(
        said.contains("the reason is withheld") && !said.contains("Lovelace"),
        "{said}"
    );
    // A proposal names its record and the agent may read that back: it holds the token.
    r.d.register_plans(&Module {
        id: "mrp".into(),
        models: vec![obop_commands::plans::model_def()],
        ..Module::default()
    });
    let change = Value::map([("id", token.clone()), ("title", Value::text("x"))]);
    let proposed = r.d.call_proposing(
        Surface::Rest,
        &r.agent,
        &mut vault,
        "mr_card.update",
        &change,
    );
    let Err(CallError::ApprovalRequired { plan_id }) = proposed else {
        panic!("{proposed:?}")
    };
    let plan = r
        .call(
            &r.agent,
            &mut vault,
            "plan.get",
            Value::map([("id", Value::text(&plan_id))]),
        )
        .unwrap();
    assert_eq!(field(&plan, "record_id"), token);
}

/// O37: a token goes back into a masked field, never into one the agent reads in clear.
#[test]
fn an_agent_cannot_write_a_token_into_a_field_it_reads_in_clear() {
    let r = Rig::new();
    let id = r.card();
    let mut vault = Vault::new();
    let seen = r.get(&r.agent, &mut vault, &id);
    let holder = field(&seen, "holder");
    let score = field(&seen, "score");
    for (target, token) in [("title", &holder), ("rank", &score)] {
        let e = r
            .call(
                &r.agent,
                &mut vault,
                "mr_card.update",
                Value::map([("id", Value::text(&id)), (target, token.clone())]),
            )
            .unwrap_err();
        let CallError::Handler(m) = &e else {
            panic!("{e:?}")
        };
        assert!(m.contains(&format!("mr_card.{target}")), "{m}");
        let e = r
            .call(
                &r.agent,
                &mut vault,
                "mr_card.create",
                Value::map([("holder", Value::text("x")), (target, token.clone())]),
            )
            .unwrap_err();
        assert!(matches!(e, CallError::Handler(_)), "{e:?}");
        let e = r
            .call(
                &r.agent,
                &mut vault,
                "mr_card.bulk_create",
                Value::map([(
                    "rows",
                    Value::List(vec![Value::map([
                        ("holder", Value::text("x")),
                        (target, token.clone()),
                    ])]),
                )]),
            )
            .unwrap_err();
        assert!(matches!(e, CallError::Handler(_)), "{e:?}");
    }
    let now = r.get(&r.person, &mut Vault::new(), &id);
    assert_eq!(field(&now, "title"), Value::text("Gold"), "nothing written");
    // Into a field it is shown masked, the token is restored (copying without seeing, D40).
    r.call(
        &r.agent,
        &mut vault,
        "mr_card.update",
        Value::map([("id", Value::text(&id)), ("nickname", holder.clone())]),
    )
    .unwrap();
    let now = r.get(&r.person, &mut Vault::new(), &id);
    assert_eq!(field(&now, "nickname"), Value::text("Ada Lovelace"));
    // A person is never refused for this (a person has no tokens in clear fields to send).
    r.call(
        &r.person,
        &mut Vault::new(),
        "mr_card.update",
        Value::map([("id", Value::text(&id)), ("title", Value::text("HOLDER_1"))]),
    )
    .unwrap();
}

/// A refusal repeats what the caller chose as well as what a token put back, so it must not tell
/// them apart: a guess sent beside a token reads the same whether it is right or not.
#[test]
fn a_refusal_does_not_confirm_a_guess_of_what_a_token_hides() {
    let r = Rig::new();
    let id = r.card();
    let mut vault = Vault::new();
    let token = field(&r.get(&r.agent, &mut vault, &id), "holder");
    let mut said = |command: &str, input: Value| {
        let e = r.call(&r.agent, &mut vault, command, input).unwrap_err();
        let CallError::Handler(said) = e else {
            panic!("{command}: {e:?}")
        };
        said
    };
    let search = |name: &str, value: &Value| {
        let condition = Value::map([
            ("field", Value::text(name)),
            ("op", Value::text("eq")),
            ("value", value.clone()),
        ]);
        Value::map([("filter", Value::List(vec![condition]))])
    };
    let get = |name: &str, value: &Value| {
        Value::map([("id", Value::text(name)), ("holder", value.clone())])
    };
    // A read puts nothing back: a token is refused in the words an ordinary word is refused in.
    let word = Value::text("x");
    for name in ["Ada Lovelace", "Alan M Turing"] {
        assert_eq!(
            said("mr_card.search", search(name, &token)),
            said("mr_card.search", search(name, &word))
        );
        assert_eq!(
            said("mr_card.get", get(name, &token)),
            said("mr_card.get", get(name, &word))
        );
    }
    // A write puts the value back and says nothing, for a right guess as for a wrong one.
    let right = said("mr_card.update", get("Ada Lovelace", &token));
    assert_eq!(
        right,
        said("mr_card.update", get("Alan M Turing", &token)),
        "a right guess reads differently"
    );
    assert!(right.contains("the reason is withheld"), "{right}");
}

/// Where an imported row came from is kept and shown in clear, so no token is written there.
#[test]
fn an_agent_cannot_keep_what_a_token_hides_as_the_source_of_an_import() {
    let r = Rig::new();
    let id = r.card();
    r.d.register_import_map(
        &Module {
            id: "mri".into(),
            models: vec![obop_commands::import_map::model_def()],
            ..Module::default()
        },
        &r.store,
    );
    let agent = Principal::agent(
        "ann/agent",
        &[U, "api.import_map_read"],
        &[U, "api.import_map_read"],
    );
    let mut vault = Vault::new();
    let token = field(&r.get(&agent, &mut vault, &id), "holder");
    for part in ["system", "table", "ids", "tables"] {
        let mut source = vec![
            ("system", Value::text("crm")),
            ("table", Value::text("people")),
            ("ids", Value::List(vec![Value::text("1")])),
        ];
        match part {
            "system" | "table" => source.iter_mut().for_each(|(k, v)| {
                if *k == part {
                    *v = token.clone();
                }
            }),
            _ => {
                source.retain(|(k, _)| *k != part);
                source.push((part, Value::List(vec![token.clone()])));
            }
        }
        let input = Value::map([
            (
                "rows",
                Value::List(vec![Value::map([("title", Value::text(part))])]),
            ),
            (
                "source",
                Value::Map(source.into_iter().map(|(k, v)| (k.into(), v)).collect()),
            ),
        ]);
        let done = r.call(&agent, &mut vault, "mr_card.bulk_create", input);
        assert!(
            matches!(&done, Err(CallError::Handler(m)) if m.contains("source")),
            "{part}: {done:?}"
        );
    }
}

/// A token stands for its value only in a call that writes. Put back in a read, the value would
/// tell itself by the rows that come back: a search for a clear field below the token of a hidden
/// score would name the score.
#[test]
fn a_read_does_not_put_back_what_a_token_hides() {
    let r = Rig::new();
    let id = r.card();
    let make = |fields: [(&str, Value); 1]| {
        r.call(
            &r.person,
            &mut Vault::new(),
            "mr_card.create",
            Value::map(fields),
        )
        .unwrap();
    };
    for rank in [10, 41, 42, 90] {
        make([("rank", Value::Int(rank))]);
    }
    make([("title", Value::text("Ada Lovelace"))]);
    let mut vault = Vault::new();
    let seen = r.get(&r.agent, &mut vault, &id);
    let (holder, score) = (field(&seen, "holder"), field(&seen, "score"));
    let by = |name: &str, op: &str, value: &Value| {
        let condition = Value::map([
            ("field", Value::text(name)),
            ("op", Value::text(op)),
            ("value", value.clone()),
        ]);
        Value::map([("filter", Value::List(vec![condition]))])
    };
    let mut ask = |command: &str, input: Value| r.call(&r.agent, &mut vault, command, input);
    // To a number field the token of the hidden score is a word like any other: the answer is the
    // one an unknown word gets.
    let groups = Value::map([(
        "measures",
        Value::List(vec![Value::map([("op", Value::text("count"))])]),
    )]);
    for (command, aggregate) in [
        ("mr_card.search", false),
        ("mr_card.list", false),
        ("mr_card.search", true),
    ] {
        let mut said = |value: &Value| {
            let Value::Map(mut input) = by("rank", "lt", value) else {
                panic!()
            };
            if aggregate {
                input.insert("aggregate".into(), groups.clone());
            }
            format!("{:?}", ask(command, Value::Map(input)))
        };
        let (hidden, unknown) = (said(&score), said(&Value::text("SCORE_999")));
        assert_eq!(
            hidden.replace(score.as_text(), "SCORE_999"),
            unknown,
            "{command} (aggregate: {aggregate})"
        );
    }
    // A text field is searched for the letters of the token, which no record has.
    let found = ask("mr_card.search", by("title", "eq", &holder)).unwrap();
    assert_eq!(field(&found, "total"), Value::Int(0));
    let found = ask("mr_card.list", by("title", "contains", &holder)).unwrap();
    assert_eq!(found, Value::List(vec![]));
}

/// A repeat of a bulk call is told by what the caller sent. Were the values behind its tokens in
/// the fingerprint, the same call with a guess in place of a token would be answered from storage
/// when the guess is right.
#[test]
fn a_repeat_with_a_guess_in_place_of_a_token_is_another_request() {
    let r = Rig::new();
    let id = r.card();
    let mut vault = Vault::new();
    let token = field(&r.get(&r.agent, &mut vault, &id), "holder");
    for command in ["mr_card.bulk_create", "mr_card.bulk_upsert"] {
        let input = |nickname: &Value| {
            // A row that creates a record, or one that writes the card again.
            let named = match command.ends_with("upsert") {
                true => ("id", Value::text(&id)),
                false => ("badge", Value::text(command)),
            };
            Value::map([
                (
                    "rows",
                    Value::List(vec![Value::map([named, ("nickname", nickname.clone())])]),
                ),
                ("idempotency_key", Value::text(command)),
            ])
        };
        let mut say = |nickname: &Value| r.call(&r.agent, &mut vault, command, input(nickname));
        say(&token).unwrap();
        let again = say(&token).unwrap();
        assert_eq!(field(&again, "replayed"), Value::Bool(true), "{command}");
        let right = say(&Value::text("Ada Lovelace"));
        let wrong = say(&Value::text("Alan Turing"));
        assert_eq!(right, wrong, "{command}: a right guess reads differently");
        assert!(
            matches!(&right, Err(CallError::Handler(m)) if m.contains("different request")),
            "{command}: {right:?}"
        );
    }
}

/// A repeat from a session that does not know the token is answered from storage too, so the
/// answer kept there has no words that repeat what the token stands for.
#[test]
fn a_stored_answer_says_nothing_of_what_a_token_hides() {
    let r = Rig::new();
    let id = r.card();
    r.call(
        &r.person,
        &mut Vault::new(),
        "mr_card.create",
        Value::map([("badge", Value::text("Ada Lovelace"))]),
    )
    .unwrap();
    let mut vault = Vault::new();
    let token = field(&r.get(&r.agent, &mut vault, &id), "holder");
    for (command, row) in [
        ("mr_card.bulk_create", vec![("badge", token.clone())]),
        (
            "mr_card.bulk_upsert",
            vec![("id", Value::text(&id)), ("badge", token.clone())],
        ),
    ] {
        let row = Value::Map(row.into_iter().map(|(k, v)| (k.into(), v)).collect());
        let input = Value::map([
            ("mode", Value::text("partial")),
            ("rows", Value::List(vec![row])),
            ("idempotency_key", Value::text(command)),
        ]);
        let first = r
            .call(&r.agent, &mut vault, command, input.clone())
            .unwrap();
        // A new session knows no token: the word is the text it is, and the call is the same.
        let again = r.call(&r.agent, &mut Vault::new(), command, input).unwrap();
        assert_eq!(field(&again, "replayed"), Value::Bool(true), "{command}");
        for answer in [first, again] {
            let said = format!("{:?}", field(&answer, "errors"));
            assert!(
                said.contains("the reason is withheld") && !said.contains("Lovelace"),
                "{command}: {said}"
            );
        }
    }
}
