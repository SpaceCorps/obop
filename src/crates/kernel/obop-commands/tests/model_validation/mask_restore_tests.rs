//! What an agent is shown of a masked field, and what a token it sends back becomes (D40).
//!
//! O39: a null stays null, and a value that is not text gets a token that restores to the same
//! typed value, so an agent that reads a record and sends it back writes what was there.
//! O37: a token is not restored into a field the agent is shown in clear, where it would read the
//! value the token hides (and so would everyone who reads that field).

use obop_commands::{
    CallError, Dispatcher, Guard, Principal, Store, Surface, Value, Vault, Verdict,
};
use obop_registry::model_rules::no_overlap;
use obop_registry::{FieldDef as F, FieldKind, ModelDef, Module};
use obop_types::DataClass;

const U: &str = "mr.user";

fn module() -> Module {
    let personal = |name: &'static str| F::new(name, "d", DataClass::Internal, true, U);
    let plain = |name: &'static str| F::new(name, "d", DataClass::None, false, U);
    let model = |name: &'static str, fields: Vec<F>| ModelDef {
        name,
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields,
        commands: vec![],
        ext: Default::default(),
    };
    let card = model(
        "mr_card",
        vec![
            personal("holder"),
            personal("nickname"),
            personal("score").kind(FieldKind::Number),
            personal("vip").kind(FieldKind::Bool),
            personal("badge").unique(),
            plain("title"),
            plain("rank").kind(FieldKind::Number),
        ],
    );
    // Rules that compare a masked field with other values: no-overlap rules keyed on a person, by
    // a reference (the planning package's shifts) and by a text, and a reference filter.
    let slot = |key: &'static str, who: F| {
        model(
            key,
            vec![
                who,
                plain("day"),
                plain("start").kind(FieldKind::Number),
                plain("end").kind(FieldKind::Number),
            ],
        )
    };
    let booked = |rule: &str, key: &str| {
        no_overlap(
            rule,
            &[key.into(), "day".into()],
            "start",
            "end",
            None,
            &[],
            "already booked",
        )
    };
    let shift = slot("mr_shift", personal("worker").reference("mr_card"))
        .with_no_overlap(booked("no_double_shift", "worker"));
    let visit = slot("mr_visit", personal("guest")).with_no_overlap(booked("one_visit", "guest"));
    let task = model(
        "mr_task",
        vec![
            personal("lead"),
            plain("card")
                .reference("mr_card")
                .ref_filter("title = $lead"),
            personal("helper")
                .reference("mr_card")
                .ref_filter("title = $note"),
            plain("note"),
        ],
    );
    Module {
        id: "mr".into(),
        name: "Restore".into(),
        models: vec![card, shift, visit, task],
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

/// A guard of the module whose refusal repeats what the call holds, as the words of any may.
fn refuse_nicknames(r: &Rig) {
    for command in ["mr_card.create", "mr_card.update"] {
        let guard: Guard = Box::new(|_, input| match input {
            Value::Map(m) => match m.get("nickname") {
                Some(Value::Text(n)) => Err(format!("the nickname {n} is taken")),
                _ => Ok(Verdict::default()),
            },
            _ => Ok(Verdict::default()),
        });
        r.d.add_guard("mr", command, false, guard);
    }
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
    refuse_nicknames(&r);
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
            Value::map([("nickname", token.clone())]),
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
    let rows = Value::List(vec![Value::map([("nickname", token.clone())])]);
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
    let mut vault = Vault::new();
    let token = field(&r.get(&r.agent, &mut vault, &id), "holder");
    refuse_nicknames(&r);
    for (command, row) in [
        ("mr_card.bulk_create", vec![("nickname", token.clone())]),
        (
            "mr_card.bulk_upsert",
            vec![("id", Value::text(&id)), ("nickname", token.clone())],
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

fn make(r: &Rig, model: &str, fields: &[(&str, Value)]) -> String {
    let input = Value::Map(
        fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    );
    let made = r
        .call(
            &r.person,
            &mut Vault::new(),
            &format!("{model}.create"),
            input,
        )
        .unwrap();
    field(&made, "id").as_text().to_string()
}

fn count(r: &Rig, model: &str) -> usize {
    match r.call(
        &r.person,
        &mut Vault::new(),
        &format!("{model}.list"),
        Value::map([]),
    ) {
        Ok(Value::List(rows)) => rows.len(),
        other => panic!("{other:?}"),
    }
}

fn row(fields: &[(&str, &Value)]) -> Value {
    Value::Map(
        fields
            .iter()
            .map(|(k, v)| (k.to_string(), (*v).clone()))
            .collect(),
    )
}

/// A bulk call of `rows` that writes nothing.
fn dry(rows: Vec<Value>) -> Value {
    Value::map([
        ("mode", Value::text("partial")),
        ("dry_run", Value::Bool(true)),
        ("rows", Value::List(rows)),
    ])
}

fn refused_naming(out: Result<Value, CallError>, field: &str, at: &str) {
    assert!(
        matches!(&out, Err(CallError::Handler(m)) if m.contains(field)),
        "{at}: {out:?}"
    );
}

/// A check that compares values says which of them match, by the row it refuses or by refusing at
/// all, so no token goes into a field of a unique rule: the rows of one call are compared with each
/// other, and a dry run of 1000 rows would name the right guess and write nothing.
#[test]
fn a_token_is_not_sent_where_a_unique_rule_compares_it() {
    let r = Rig::new();
    let id = r.card();
    let other = make(&r, "mr_card", &[("holder", Value::text("Grace Hopper"))]);
    let mut vault = Vault::new();
    let token = field(&r.get(&r.agent, &mut vault, &id), "holder");
    let guesses: Vec<Value> = [
        "Grace Hopper",
        "Alan Turing",
        "Ada Lovelace",
        "Edsger Dijkstra",
    ]
    .into_iter()
    .map(Value::text)
    .collect();
    let mut rows = vec![row(&[("badge", &token)])];
    rows.extend(guesses.iter().map(|g| row(&[("badge", g)])));
    let (first, second) = (Value::text(&id), Value::text(&other));
    let right = Value::text("Ada Lovelace");
    let upsert = dry(vec![
        row(&[("id", &first), ("badge", &token)]),
        row(&[("id", &second), ("badge", &right)]),
    ]);
    for (command, input) in [
        ("mr_card.bulk_create", dry(rows)),
        ("mr_card.bulk_upsert", upsert),
        ("mr_card.create", row(&[("badge", &token)])),
        ("mr_card.update", row(&[("id", &first), ("badge", &token)])),
    ] {
        let out = r.call(&r.agent, &mut vault, command, input);
        refused_naming(out, "mr_card.badge", command);
    }
    assert_eq!(count(&r, "mr_card"), 2, "nothing was written");
    let now = r.get(&r.person, &mut Vault::new(), &id);
    assert_eq!(field(&now, "badge"), Value::Null);
}

/// The other checks that compare a masked field: the key of a no-overlap rule (when it is not a
/// reference) and the fields a reference filter takes from the record. A model rule reads no
/// masked field (the install gate refuses it).
#[test]
fn a_token_is_not_sent_where_an_overlap_rule_or_a_reference_filter_compares_it() {
    let r = Rig::new();
    let id = r.card();
    let mut vault = Vault::new();
    let token = field(&r.get(&r.agent, &mut vault, &id), "holder");
    let day = Value::text("mon");
    let visit = row(&[
        ("guest", &token),
        ("day", &day),
        ("start", &Value::Int(1)),
        ("end", &Value::Int(2)),
    ]);
    let task = row(&[("lead", &token), ("card", &Value::text(&id))]);
    for (model, at, one) in [
        ("mr_visit", "mr_visit.guest", visit),
        ("mr_task", "mr_task.lead", task),
    ] {
        for (command, input) in [
            (format!("{model}.create"), one.clone()),
            (format!("{model}.bulk_create"), dry(vec![one.clone()])),
        ] {
            let out = r.call(&r.agent, &mut vault, &command, input);
            refused_naming(out, at, &command);
        }
    }
    // The reference that carries the filter: a single `create` would answer a guess of the note,
    // and write nothing for a wrong one.
    let note = Value::text("Gold");
    let holding = [("helper", Value::text(&id)), ("note", note.clone())];
    let task = Value::text(&make(&r, "mr_task", &holding));
    let seen = r
        .call(
            &r.agent,
            &mut vault,
            "mr_task.get",
            Value::map([("id", task)]),
        )
        .unwrap();
    let helper = field(&seen, "helper");
    assert_ne!(helper, Value::text(&id), "the helper is masked");
    let again = row(&[("helper", &helper), ("note", &note)]);
    for (command, input) in [
        ("mr_task.create", again.clone()),
        ("mr_task.bulk_create", dry(vec![again])),
    ] {
        let out = r.call(&r.agent, &mut vault, command, input);
        refused_naming(out, "mr_task.helper", command);
    }
}

/// A reference holds only a record id, and writing one by its token is how an agent books the same
/// worker again. Only a dry run, which compares many and writes nothing, does not take it.
#[test]
fn a_dry_run_does_not_say_which_record_a_reference_token_stands_for() {
    let r = Rig::new();
    let worker = Value::text(&r.card());
    let other = Value::text(&make(&r, "mr_card", &[("holder", Value::text("Grace"))]));
    let day = Value::text("mon");
    let shift = |who: &Value, start: i64| {
        let (start, end) = (Value::Int(start), Value::Int(start + 1));
        row(&[
            ("worker", who),
            ("day", &day),
            ("start", &start),
            ("end", &end),
        ])
    };
    let stored = make(
        &r,
        "mr_shift",
        &[
            ("worker", worker.clone()),
            ("day", day.clone()),
            ("start", Value::Int(1)),
            ("end", Value::Int(2)),
        ],
    );
    let mut vault = Vault::new();
    let seen = r
        .call(
            &r.agent,
            &mut vault,
            "mr_shift.get",
            Value::map([("id", Value::text(&stored))]),
        )
        .unwrap();
    let token = field(&seen, "worker");
    assert_ne!(token, worker, "the worker is masked");
    // The row of the right guess would clash with the row of the token.
    let probe = dry(vec![
        shift(&token, 10),
        shift(&other, 10),
        shift(&worker, 10),
    ]);
    let out = r.call(&r.agent, &mut vault, "mr_shift.bulk_create", probe);
    refused_naming(out, "mr_shift.worker", "dry run");
    // A call that writes takes it, as before.
    let booked = r.call(&r.agent, &mut vault, "mr_shift.create", shift(&token, 20));
    assert!(booked.is_ok(), "{booked:?}");
    assert_eq!(count(&r, "mr_shift"), 2);
}

/// An `idempotency_key` names the call and finds its stored answer, so no token in it is replaced
/// by the value: the value would tell itself by a guess sent as the key of another call.
#[test]
fn an_idempotency_key_is_not_replaced_by_what_a_token_hides() {
    let r = Rig::new();
    let mut vault = Vault::new();
    // A key is one for the model, not for the command: each command gets a value of its own.
    for (command, held) in [
        ("mr_card.bulk_create", "ada@example.test"),
        ("mr_card.bulk_upsert", "eve@example.test"),
    ] {
        let id = make(&r, "mr_card", &[("holder", Value::text(held))]);
        let token = field(&r.get(&r.agent, &mut vault, &id), "holder");
        // Rows that fail, so nothing is written and the answer is still kept under the key.
        let call = |rank: &str, key: &Value| {
            Value::map([
                ("mode", Value::text("partial")),
                (
                    "rows",
                    Value::List(vec![row(&[("rank", &Value::text(rank))])]),
                ),
                ("idempotency_key", key.clone()),
            ])
        };
        r.call(&r.agent, &mut vault, command, call("a", &token))
            .unwrap();
        let mut guess = |key: &str| {
            let out = r.call(&r.agent, &mut vault, command, call("b", &Value::text(key)));
            out.map(|v| field(&v, "replayed"))
        };
        let right = guess(held);
        assert_eq!(right, guess(&format!("not-{held}")), "{command}");
        assert_eq!(right, Ok(Value::Bool(false)), "{command}");
    }
}

/// Token names start over in each session, so a textually identical call of another session can
/// hold other values: it is not answered with the first one's stored answer.
#[test]
fn a_repeat_in_another_session_is_told_by_what_its_tokens_stand_for() {
    let r = Rig::new();
    let alice = r.card();
    let bob = make(
        &r,
        "mr_card",
        &[("holder", Value::text("Bob")), ("score", Value::Int(7))],
    );
    let target = Value::text(&make(&r, "mr_card", &[("title", Value::text("copy"))]));
    for command in ["mr_card.bulk_create", "mr_card.bulk_upsert"] {
        let call = |token: &Value| {
            let row = match command.ends_with("upsert") {
                true => row(&[("id", &target), ("nickname", token)]),
                false => row(&[("nickname", token)]),
            };
            Value::map([
                ("rows", Value::List(vec![row])),
                ("idempotency_key", Value::text(&format!("copy-{command}"))),
            ])
        };
        let (mut first, mut second) = (Vault::new(), Vault::new());
        let of_alice = field(&r.get(&r.agent, &mut first, &alice), "holder");
        let of_bob = field(&r.get(&r.agent, &mut second, &bob), "holder");
        assert_eq!(of_alice, of_bob, "the two sessions name them alike");
        r.call(&r.agent, &mut first, command, call(&of_alice))
            .unwrap();
        let before = count(&r, "mr_card");
        let out = r.call(&r.agent, &mut second, command, call(&of_bob));
        assert!(
            matches!(out, Err(CallError::Handler(_))),
            "{command}: {out:?}"
        );
        assert_eq!(count(&r, "mr_card"), before, "{command}");
        // The session that sent it is still answered from storage.
        let again = r.call(&r.agent, &mut first, command, call(&of_alice));
        assert_eq!(
            again.map(|v| field(&v, "replayed")),
            Ok(Value::Bool(true)),
            "{command}"
        );
    }
}
