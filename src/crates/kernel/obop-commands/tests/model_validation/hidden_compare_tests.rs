//! No answer of a write tells a caller how a value it is not shown in clear compares with one it
//! chose (D40): not an update or an upsert of a computed or read-only field, not the words of an
//! effect or of a unique clash, and not an action that a person did not approve.

use obop_commands::{CallError, Dispatcher, Principal, Store, Surface, Value, Vault};
use obop_registry::{
    Assertion, CommandDef, Effect, FieldDef as F, FieldKind, Guard, ModelDef, Module,
};
use obop_types::DataClass;

const U: &str = "hc.user";
/// A field group: its fields are left out of the reads of whoever does not hold it.
const BOSS: &str = "hc.boss";
/// The read and write group of the workers, which the agent does not hold.
const HR: &str = "hc.hr";

fn plain(name: &'static str) -> F {
    F::new(name, "d", DataClass::None, false, U)
}

fn personal(name: &'static str) -> F {
    F::new(name, "d", DataClass::Internal, true, U)
}

fn money(name: &'static str) -> F {
    F::new(name, "d", DataClass::Financial, false, U).kind(FieldKind::Number)
}

fn boss(name: &'static str) -> F {
    F::new(name, "d", DataClass::None, false, BOSS)
}

fn model(name: &'static str, group: &'static str, fields: Vec<F>) -> ModelDef {
    ModelDef {
        name,
        description: "d",
        read_group: group,
        write_group: group,
        access: None,
        fields,
        commands: vec![],
        ext: Default::default(),
    }
}

fn action(name: &'static str) -> CommandDef {
    CommandDef::new(name, "d", U).transition("state", Some("draft"), "done")
}

fn asserting(name: &'static str, assert: &str) -> CommandDef {
    let mut c = action(name);
    c.asserts = vec![Assertion::parse(assert, None).unwrap()];
    c
}

fn state() -> F {
    plain("state").select(&["draft", "done"])
}

fn module() -> Module {
    let till = model(
        "hc_till",
        U,
        vec![
            plain("name"),
            money("opening"),
            money("expected").computed("opening + 0"),
            personal("owner").default_value("$user").readonly(),
            boss("count").kind(FieldKind::Number),
            boss("sealed").kind(FieldKind::Number).computed("count + 1"),
            boss("stamp").default_value("s1").readonly(),
        ],
    );
    let wallet = model("hc_wallet", U, vec![personal("holder"), money("balance")]);
    let mut pay = model(
        "hc_pay",
        U,
        vec![
            state(),
            plain("wallet").reference("hc_wallet"),
            plain("amount").kind(FieldKind::Number),
        ],
    );
    pay.commands = vec![action("run").effect(
        Effect::adjust_ref("hc_wallet", "wallet", "balance", true, "$self.amount").at_least(0),
    )];
    let counter = model(
        "hc_counter",
        U,
        vec![personal("contact"), plain("hits").kind(FieldKind::Number)],
    );
    let mut ping = model(
        "hc_ping",
        U,
        vec![
            state(),
            personal("contact"),
            plain("one").kind(FieldKind::Number),
        ],
    );
    ping.commands = vec![action("hit").effect(Effect::adjust_match(
        "hc_counter",
        &[("contact", "$self.contact")],
        "hits",
        false,
        "$self.one",
        false,
    ))];
    let mut tab = model(
        "hc_tab",
        U,
        vec![
            state(),
            personal("of").reference("hc_counter"),
            plain("amount").kind(FieldKind::Number),
        ],
    );
    tab.commands =
        vec![action("draw").effect(
            Effect::adjust_ref("hc_counter", "of", "hits", true, "$self.amount").at_least(0),
        )];
    let code = model("hc_code", U, vec![boss("code").unique(), plain("title")]);
    let sub = model(
        "hc_sub",
        U,
        vec![plain("list"), personal("email").unique_with(&["list"])],
    );
    let worker = model(
        "hc_worker",
        HR,
        vec![
            F::new("state", "d", DataClass::None, false, HR),
            F::new("secret", "d", DataClass::Internal, true, HR),
        ],
    );
    let job = model(
        "hc_job",
        U,
        vec![
            plain("title"),
            personal("note"),
            plain("tech")
                .reference("hc_worker")
                .ref_filter("state != gone"),
            plain("pick")
                .reference("hc_worker")
                .ref_filter("secret != x"),
        ],
    );
    let mut flag = model(
        "hc_flag",
        U,
        vec![state(), money("pay"), boss("mark"), personal("kept")],
    );
    flag.commands = vec![
        asserting("paid", "is_set(pay)"),
        asserting("marked", "is_set(mark)"),
        asserting("held", "is_set(kept)"),
    ];
    let mut note = model(
        "hc_note",
        U,
        vec![
            plain("title"),
            boss("count").kind(FieldKind::Number),
            state(),
        ],
    );
    note.commands =
        vec![CommandDef::new("post", "d", U).transition("state", Some("draft"), "done")];
    let note = note.with_guard(Guard::frozen_in("state", &["done"]).mutable(&["title"]));
    Module {
        id: "hc".into(),
        name: "Hidden".into(),
        models: vec![
            till, wallet, pay, counter, ping, sub, worker, job, flag, note, tab, code,
        ],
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

    /// A record made by a person who holds every group of the module.
    fn make(&self, model: &str, fields: &[(&str, Value)]) -> String {
        let all = Principal::user("ann", &[U, BOSS, HR]);
        let made = self
            .call(
                &all,
                &mut Vault::new(),
                &format!("{model}.create"),
                row(fields),
            )
            .unwrap();
        field(&made, "id").as_text().to_string()
    }

    fn read(&self, model: &str, id: &str) -> Value {
        let all = Principal::user("boss", &[U, BOSS, HR]);
        self.call(
            &all,
            &mut Vault::new(),
            &format!("{model}.get"),
            by_id(id, &[]),
        )
        .unwrap()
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

fn dry(rows: Vec<Value>) -> Value {
    Value::map([
        ("mode", Value::text("partial")),
        ("dry_run", Value::Bool(true)),
        ("rows", Value::List(rows)),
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

/// A till with a computed Financial total, a masked read-only owner, and a computed and a
/// read-only field of a group that neither `ann` nor her agent holds.
fn till() -> (Rig, String) {
    let r = Rig::new();
    let id = r.make(
        "hc_till",
        &[
            ("name", Value::text("Till")),
            ("opening", Value::Int(5000)),
            ("count", Value::Int(41)),
        ],
    );
    (r, id)
}

/// A computed or read-only field that the caller is not shown in clear is never compared with what
/// a write sends: a right guess reads like a wrong one, in `update` and in `bulk_upsert`, for a
/// field its class hides and for one of a group the caller lacks.
#[test]
fn a_write_does_not_confirm_a_guess_of_a_hidden_computed_or_readonly_field() {
    let text = |t: &str| Value::text(t);
    let guesses = [
        ("expected", Value::Int(5000), Value::Int(4999)),
        ("owner", text("ann"), text("bob")),
        ("sealed", Value::Int(42), Value::Int(41)),
        ("stamp", text("s1"), text("s2")),
    ];
    for (name, right, wrong) in &guesses {
        // One instance for each field: the bulk calls of a person are counted by the minute.
        let (r, id) = till();
        let mut vault = Vault::new();
        for who in [&r.agent, &r.person] {
            // The person reads `expected` and `owner`, and is compared with them as before.
            if who.id == r.person.id && matches!(*name, "expected" | "owner") {
                continue;
            }
            let mut update = |v: &Value| {
                let input = by_id(&id, &[(name, v.clone())]);
                r.call(who, &mut vault, "hc_till.update", input)
            };
            let said = update(right);
            assert_eq!(said, update(wrong), "{} update {name}", who.id);
            assert!(said.is_err(), "{} update {name}: {said:?}", who.id);
            let mut upsert = |v: &Value| {
                let input = dry(vec![by_id(&id, &[(name, v.clone())])]);
                said_of_rows(r.call(who, &mut vault, "hc_till.bulk_upsert", input))
            };
            let said = upsert(right);
            assert!(!said.contains("rate_limited"), "{said}");
            assert_eq!(said, upsert(wrong), "{} upsert {name}", who.id);
        }
    }
    let (r, id) = till();
    let mut vault = Vault::new();
    // A plan a person approves runs under the same rule.
    let mut plan = |v: &str| {
        let input = by_id(&id, &[("owner", text(v))]);
        let asked =
            r.d.call_proposing(Surface::Mcp, &r.agent, &mut vault, "hc_till.update", &input);
        let Err(CallError::ApprovalRequired { plan_id }) = asked else {
            panic!("{asked:?}")
        };
        let out = r.d.approve(&r.person, &mut Vault::new(), &plan_id);
        words(out.map(|x| x.value))
    };
    assert_eq!(plan("ann"), plan("bob"));
    // The record sent back as the agent read it (the token, the nulls) is still taken.
    let seen = r
        .call(&r.agent, &mut vault, "hc_till.get", by_id(&id, &[]))
        .unwrap();
    let owner = field(&seen, "owner");
    assert!(owner.as_text().starts_with("OWNER_"), "{seen:?}");
    let back = by_id(
        &id,
        &[
            ("name", text("Drawer")),
            ("owner", owner),
            ("expected", Value::Null),
            ("sealed", Value::Null),
        ],
    );
    r.call(&r.agent, &mut vault, "hc_till.update", back.clone())
        .unwrap();
    let out = r
        .call(&r.agent, &mut vault, "hc_till.bulk_upsert", dry(vec![back]))
        .unwrap();
    assert_eq!(field(&out, "failed"), Value::Int(0), "{out:?}");
    let now = r.read("hc_till", &id);
    assert_eq!(field(&now, "name"), text("Drawer"));
    assert_eq!(field(&now, "owner"), text("ann"));
    assert_eq!(field(&now, "expected"), Value::Int(5000));
    assert_eq!(field(&now, "stamp"), text("s1"));
    // Whoever reads the field in clear is compared with it as before.
    let boss = Principal::user("boss", &[U, BOSS]);
    let mut sealed = |v: i64| {
        let input = by_id(&id, &[("sealed", Value::Int(v))]);
        r.call(&boss, &mut vault, "hc_till.update", input)
    };
    sealed(42).unwrap();
    let said = words(sealed(1));
    assert!(said.contains("computed and read-only"), "{said}");
}

/// A write of a field of a group the caller lacks does not tell by the counts of an upsert, or by
/// the refusal of a frozen record, whether the value is the stored one.
#[test]
fn a_write_does_not_confirm_a_guess_of_a_field_of_a_group_the_caller_lacks() {
    let (r, id) = till();
    let frozen = r.make(
        "hc_note",
        &[("count", Value::Int(41)), ("title", Value::text("T"))],
    );
    let mut vault = Vault::new();
    r.call(&r.person, &mut vault, "hc_note.post", by_id(&frozen, &[]))
        .unwrap();
    for who in [&r.agent, &r.person] {
        let mut upsert = |v: i64| {
            let input = dry(vec![by_id(&id, &[("count", Value::Int(v))])]);
            said_of_rows(r.call(who, &mut vault, "hc_till.bulk_upsert", input))
        };
        let said = upsert(41);
        assert!(!said.contains("rate_limited"), "{said}");
        assert_eq!(said, upsert(40), "{}", who.id);
    }
    let mut update = |v: i64| {
        let input = by_id(&frozen, &[("count", Value::Int(v))]);
        r.call(&r.agent, &mut vault, "hc_note.update", input)
    };
    let said = update(41);
    assert!(said.is_err(), "{said:?}");
    assert_eq!(said, update(40));
}

/// An `adjust` effect compares too, with a floor or a match: an agent proposes such an action where
/// the value is one it is not shown, and the refusal of the approved run states no such value.
#[test]
fn an_adjustment_that_compares_a_hidden_value_is_proposed_and_its_refusal_quotes_nothing() {
    let r = Rig::new();
    let wallet = r.make(
        "hc_wallet",
        &[("holder", Value::text("Ada")), ("balance", Value::Int(95))],
    );
    let pay = r.make(
        "hc_pay",
        &[
            ("wallet", Value::text(&wallet)),
            ("amount", Value::Int(1000)),
        ],
    );
    let contact = Value::text("ada@secret.example");
    let ping = r.make(
        "hc_ping",
        &[("contact", contact.clone()), ("one", Value::Int(1))],
    );
    let other = Value::text("bob@secret.example");
    let counter = r.make("hc_counter", &[("contact", other), ("hits", Value::Int(7))]);
    let tab = r.make(
        "hc_tab",
        &[("of", Value::text(&counter)), ("amount", Value::Int(1000))],
    );
    let mut vault = Vault::new();
    // What the agent is not told: a value compared, or which record its hidden reference names.
    for (command, id, secret) in [
        ("hc_pay.run", &pay, "95"),
        ("hc_ping.hit", &ping, "ada@secret"),
        ("hc_tab.draw", &tab, "it is 7"),
    ] {
        let asked = r.call(&r.agent, &mut vault, command, by_id(id, &[]));
        let Err(CallError::ApprovalRequired { plan_id }) = asked else {
            panic!("{command}: {asked:?}")
        };
        let said = words(
            r.d.approve(&r.person, &mut Vault::new(), &plan_id)
                .map(|x| x.value),
        );
        assert!(
            said.contains("nothing was changed") && !said.contains(secret) && !said.contains("905"),
            "{command}: {said}"
        );
        // A person who reads the value is told it, as before.
        let said = words(r.call(&r.person, &mut vault, command, by_id(id, &[])));
        assert!(said.contains(secret), "{command}: {said}");
    }
}

/// A clash of a unique rule quotes the value only to who reads the field in clear: the caller may
/// have changed another field of the rule, and the value is the stored one.
#[test]
fn a_unique_clash_does_not_quote_a_value_the_caller_is_not_shown() {
    let r = Rig::new();
    let email = Value::text("ada@secret.example");
    let sub = |list: &str| {
        r.make(
            "hc_sub",
            &[("list", Value::text(list)), ("email", email.clone())],
        )
    };
    let (a, _) = (sub("a"), sub("b"));
    let mut vault = Vault::new();
    let moved = by_id(&a, &[("list", Value::text("b"))]);
    let said = words(r.call(&r.agent, &mut vault, "hc_sub.update", moved.clone()));
    assert!(
        said.contains("must be unique") && !said.contains("secret"),
        "{said}"
    );
    let rows = r.call(
        &r.agent,
        &mut vault,
        "hc_sub.bulk_upsert",
        dry(vec![moved.clone()]),
    );
    let said = said_of_rows(rows);
    assert!(
        said.contains("must be unique") && !said.contains("secret"),
        "{said}"
    );
    let said = words(r.call(&r.person, &mut vault, "hc_sub.update", moved));
    assert!(said.contains("ada@secret.example"), "{said}");
}

/// A reference filter on a field of a group the agent lacks, which its data class does not hide,
/// holds the agent as it holds a person without that group.
#[test]
fn a_filter_on_a_field_of_a_group_the_agent_lacks_holds_it_as_it_holds_a_person() {
    let r = Rig::new();
    let active = r.make("hc_worker", &[("state", Value::text("active"))]);
    let gone = r.make("hc_worker", &[("state", Value::text("gone"))]);
    for who in [&r.agent, &r.person] {
        let job = |tech: &str| {
            let input = row(&[("title", Value::text("t")), ("tech", Value::text(tech))]);
            r.call(who, &mut Vault::new(), "hc_job.create", input)
        };
        let out = job(&active);
        assert!(out.is_ok(), "{}: {out:?}", who.id);
        let said = words(job(&gone));
        assert!(said.contains("cannot be picked here"), "{}: {said}", who.id);
    }
}

/// Where the class of the field hides it, the refusal says to ask a person, also to a call that
/// sent mask tokens: the words are the same for every call.
#[test]
fn the_refusal_to_check_a_hidden_value_says_to_ask_a_person() {
    let r = Rig::new();
    let worker = r.make("hc_worker", &[("state", Value::text("active"))]);
    let job = r.make("hc_job", &[("note", Value::text("hello"))]);
    let mut vault = Vault::new();
    let seen = r
        .call(&r.agent, &mut vault, "hc_job.get", by_id(&job, &[]))
        .unwrap();
    let note = field(&seen, "note");
    assert!(note.as_text().starts_with("NOTE_"), "{seen:?}");
    let one = row(&[("note", note), ("pick", Value::text(&worker))]);
    let said = words(r.call(&r.agent, &mut vault, "hc_job.create", one.clone()));
    assert!(
        said.starts_with("ref_not_allowed: hc_job.pick: ") && said.contains("ask a person"),
        "{said}"
    );
    let rows = r.call(&r.agent, &mut vault, "hc_job.bulk_create", dry(vec![one]));
    let said = said_of_rows(rows);
    assert!(said.contains("ask a person"), "{said}");
}

/// `is_set` says nothing more than a read does only where the field is shown, masked or not: one
/// that is left out of the agent's reads is compared like any other.
#[test]
fn an_action_that_asks_whether_a_left_out_field_is_set_is_proposed() {
    let r = Rig::new();
    let full = [
        ("pay", Value::Int(10)),
        ("mark", Value::text("m")),
        ("kept", Value::text("Ada")),
    ];
    let mut vault = Vault::new();
    for command in ["hc_flag.paid", "hc_flag.marked"] {
        for fields in [&full[..], &[]] {
            let id = r.make("hc_flag", fields);
            let out = r.call(&r.agent, &mut vault, command, by_id(&id, &[]));
            assert!(
                matches!(out, Err(CallError::ApprovalRequired { .. })),
                "{command}: {out:?}"
            );
        }
    }
    // A masked field is shown as null or as a token: whether it is set is no secret.
    let id = r.make("hc_flag", &full);
    r.call(&r.agent, &mut vault, "hc_flag.held", by_id(&id, &[]))
        .unwrap();
}

/// A retry across an upgrade may hold tokens whose stored answer was kept otherwise: the refusal
/// says to look for the rows before using a new key, or they are written twice.
#[test]
fn a_repeat_refused_for_other_values_says_to_check_what_was_written() {
    let r = Rig::new();
    let counter = r.make("hc_counter", &[("contact", Value::text("Ada"))]);
    let mut vault = Vault::new();
    let seen = r
        .call(&r.agent, &mut vault, "hc_counter.get", by_id(&counter, &[]))
        .unwrap();
    let call = |contact: Value| {
        Value::map([
            ("rows", Value::List(vec![row(&[("contact", contact)])])),
            ("idempotency_key", Value::text("k")),
        ])
    };
    // Sent in clear, the call keeps the fingerprint that a call with tokens kept before.
    r.call(
        &r.agent,
        &mut vault,
        "hc_counter.bulk_create",
        call(Value::text("Ada")),
    )
    .unwrap();
    let said = words(r.call(
        &r.agent,
        &mut vault,
        "hc_counter.bulk_create",
        call(field(&seen, "contact")),
    ));
    assert!(
        said.contains("different request") && said.contains("already written"),
        "{said}"
    );
}

/// An agent may not name a record by a value it is not shown: an upsert keyed by one would say
/// whether any record holds it.
#[test]
fn an_agent_cannot_upsert_by_a_key_it_is_not_shown() {
    let r = Rig::new();
    r.make(
        "hc_code",
        &[("code", Value::text("x1")), ("title", Value::text("T"))],
    );
    let mut vault = Vault::new();
    let mut upsert = |code: &str| {
        let line = row(&[("code", Value::text(code)), ("title", Value::text("T"))]);
        let mut input = dry(vec![line]);
        if let Value::Map(m) = &mut input {
            m.insert("key".into(), Value::text("code"));
        }
        said_of_rows(r.call(&r.agent, &mut vault, "hc_code.bulk_upsert", input))
    };
    let said = upsert("x1");
    assert!(said.contains("cannot be used as a key"), "{said}");
    assert_eq!(said, upsert("x2"));
}
