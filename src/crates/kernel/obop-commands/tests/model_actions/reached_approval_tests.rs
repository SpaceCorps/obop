//! An `update` that moves a governed field asks of an agent, of a service account and of the
//! person who approves an agent's call what a call of the action asks (D48, D56, D40): also for
//! the actions the action starts through `set_state` effects, at any depth. A person's own
//! update is as it was.
//!
//! Every test runs on the memory and SQLite backends, and on PostgreSQL when
//! `OBOP_TEST_POSTGRES_URL` is set.

use obop_commands::{
    CallError, Dispatcher, Principal, ServiceLimits, Store, Surface, Value, Vault,
};
use obop_registry::{Assertion, CommandDef, Effect, FieldDef as F, ModelDef, Module, intern};
use obop_types::DataClass;

const U: &str = "rch.user";
const APPROVER: &str = "rch.approver";
/// The write group of the ledger, a read-only model (D103, P2).
const ACCOUNTS: &str = "rch.accounts";

fn m(pairs: Vec<(&str, Value)>) -> Value {
    Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
fn t(s: &str) -> Value {
    Value::text(s)
}

fn user(id: &str, groups: &[&str]) -> Principal {
    Principal::user(id, groups)
}
/// Holds every group of the module, by name.
fn ann() -> Principal {
    user("ann", &[U, APPROVER, ACCOUNTS])
}
fn bot() -> Principal {
    let all = [U, APPROVER, ACCOUNTS];
    Principal::agent("ann/agent", &all, &all)
}

fn f(name: &'static str) -> F {
    F::new(name, "d", DataClass::None, false, U)
}

/// A model of `rch.user` with a state, `draft` or `done`, and these further fields.
fn model(name: &'static str, mut fields: Vec<F>, commands: Vec<CommandDef>) -> ModelDef {
    fields.push(f("state").select(&["draft", "done"]));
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

/// The action that moves the state from `draft` to `done`.
fn go(name: &'static str, group: &'static str) -> CommandDef {
    CommandDef::new(name, "d", group).transition("state", Some("draft"), "done")
}

fn module(id: &str, models: Vec<ModelDef>) -> Module {
    Module {
        id: id.into(),
        name: "Reach".into(),
        models,
        ..Module::default()
    }
}

/// `batch.close` (no approval) starts `doc.release` (approval, another group), which writes the
/// ledger for a document titled "book". `gate.pass` starts `safe.check`, which compares a value
/// an agent is shown masked.
fn actions(p: &str) -> Module {
    let name = |s: &str| intern(&format!("{p}_{s}"));
    let mut ledger = model(name("ledger"), vec![f("what")], vec![]).read_only();
    ledger.write_group = ACCOUNTS;
    let mut entry = Effect::create(name("ledger"), &[("what", "$self.title")]);
    entry = entry.when("title == \"book\"");
    let mut check = go("check", U);
    check.asserts = vec![Assertion::parse("secret != \"x\"", None).unwrap()];
    module(
        &format!("{p}a"),
        vec![
            model(
                name("batch"),
                vec![f("doc_id").reference(name("doc"))],
                vec![go("close", U).effect(Effect::set_state_ref(
                    name("doc"),
                    "doc_id",
                    "release",
                ))],
            ),
            model(
                name("doc"),
                vec![f("title")],
                vec![go("release", APPROVER).approval().effect(entry)],
            ),
            ledger,
            model(
                name("gate"),
                vec![f("safe_id").reference(name("safe"))],
                vec![go("pass", U).effect(Effect::set_state_ref(name("safe"), "safe_id", "check"))],
            ),
            model(
                name("safe"),
                vec![F::new("secret", "d", DataClass::Internal, true, U)],
                vec![check],
            ),
        ],
    )
}

/// What the install gate refuses, and the walk over the effects must not rely on it: a cycle
/// (`ping.go` and `pong.go` start each other) and chains longer than `MAX_EFFECT_DEPTH`. `top`
/// starts `short` and then `long`; the way through `long` reaches `x` four actions deep, the one
/// through `short` two deep, and only by that way is `z`, which needs approval, near enough to
/// run.
fn chains(p: &str) -> Module {
    let name = |s: &str| intern(&format!("{p}_{s}"));
    let link = |from: &str, to: &str, command: CommandDef| {
        model(
            name(from),
            vec![f("next").reference(name(to))],
            vec![command.effect(Effect::set_state_ref(name(to), "next", "go"))],
        )
    };
    let top = go("go", U)
        .effect(Effect::set_state_ref(name("short"), "short_id", "go"))
        .effect(Effect::set_state_ref(name("long"), "long_id", "go"));
    module(
        &format!("{p}c"),
        vec![
            link("ping", "pong", go("go", U)),
            link("pong", "ping", go("go", U).approval()),
            model(
                name("top"),
                vec![
                    f("short_id").reference(name("short")),
                    f("long_id").reference(name("long")),
                ],
                vec![top],
            ),
            link("short", "x", go("go", U)),
            link("long", "d2", go("go", U)),
            link("d2", "d3", go("go", U)),
            link("d3", "x", go("go", U)),
            link("x", "y", go("go", U)),
            link("y", "z", go("go", U)),
            model(name("z"), vec![], vec![go("go", U).approval()]),
        ],
    )
}

struct Rig {
    d: Dispatcher,
    store: Store,
    p: String,
}

fn each(f: impl Fn(&Rig)) {
    let mut urls = vec!["memory:".to_string(), "sqlite::memory:".to_string()];
    if let Ok(u) = std::env::var("OBOP_TEST_POSTGRES_URL") {
        urls.push(u);
    }
    for url in urls {
        f(&rig(Store::open(&url).unwrap()));
    }
}

fn rig(store: Store) -> Rig {
    let p = format!("r{}", &uuid::Uuid::now_v7().simple().to_string()[22..]);
    let gated = actions(&p);
    let v = obop_registry::check_module(&gated);
    assert!(v.is_empty(), "{v:?}");
    let d = Dispatcher::new();
    for module in [gated, chains(&p)] {
        d.register_crud(&module, &store);
        for mo in &module.models {
            for c in mo.commands.iter() {
                d.register_transition(&module, mo.name, c.name, &store);
            }
        }
    }
    Rig { d, store, p }
}

impl Rig {
    fn call(&self, who: &Principal, command: &str, input: Value) -> Result<Value, CallError> {
        let id = format!("{}_{command}", self.p);
        self.d
            .call(Surface::Rest, who, &mut Vault::new(), &id, &input)
            .map(|r| r.value)
    }

    fn make(&self, model: &str, pairs: Vec<(&str, Value)>) -> String {
        let made = self
            .call(&ann(), &format!("{model}.create"), m(pairs))
            .unwrap();
        match made {
            Value::Map(r) => match &r["id"] {
                Value::Text(id) => id.clone(),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
    }

    /// The action `action` of record `id`, called by its name.
    fn act(
        &self,
        who: &Principal,
        model: &str,
        action: &str,
        id: &str,
    ) -> Result<Value, CallError> {
        self.call(who, &format!("{model}.{action}"), m(vec![("id", t(id))]))
    }

    /// The `update` that moves the state of record `id` to `done`.
    fn done(&self, who: &Principal, model: &str, id: &str) -> Result<Value, CallError> {
        let input = m(vec![("id", t(id)), ("state", t("done"))]);
        self.call(who, &format!("{model}.update"), input)
    }

    /// The state as stored.
    fn state(&self, model: &str, id: &str) -> String {
        let model = format!("{}_{model}", self.p);
        match self.store.field(&model, id, "state") {
            Some(Value::Text(s)) => s,
            other => panic!("{other:?}"),
        }
    }

    fn ledger_entries(&self) -> usize {
        match self.call(&ann(), "ledger.list", m(vec![])).unwrap() {
            Value::List(rows) => rows.len(),
            other => panic!("{other:?}"),
        }
    }

    fn approve(&self, who: &Principal, plan: &str) -> Result<Value, CallError> {
        self.d
            .approve(who, &mut Vault::new(), plan)
            .map(|r| r.value)
    }

    /// A batch of a document with this title, both drafts.
    fn batch(&self, title: &str) -> (String, String) {
        let doc = self.make("doc", vec![("title", t(title))]);
        let batch = self.make("batch", vec![("doc_id", t(&doc))]);
        (batch, doc)
    }
}

/// The plan of a call that an agent may only propose.
fn plan_of(out: Result<Value, CallError>) -> String {
    match out {
        Err(CallError::ApprovalRequired { plan_id }) => plan_id,
        other => panic!("expected an approval plan, got {other:?}"),
    }
}

fn refusal(out: Result<Value, CallError>) -> String {
    match out {
        Err(CallError::Handler(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn an_update_asks_the_approval_of_an_action_that_its_action_starts() {
    each(|r| {
        let (batch, doc) = r.batch("book");
        // By its name the action is proposed, and so is the update that implies it.
        plan_of(r.act(&bot(), "batch", "close", &batch));
        let plan = plan_of(r.done(&bot(), "batch", &batch));
        assert_eq!(r.state("batch", &batch), "draft");
        assert_eq!(r.state("doc", &doc), "draft");
        assert_eq!(r.ledger_entries(), 0);

        // Whoever approves holds the groups of everything it reaches: not the approver's group,
        // then not the ledger's, then the ledger's only as an administrator and not by name.
        for who in [user("bo", &[U]), user("cy", &[U, APPROVER])] {
            let out = r.approve(&who, &plan);
            assert!(
                matches!(out, Err(CallError::Forbidden(_))),
                "{}: {out:?}",
                who.id
            );
        }
        let why = refusal(r.approve(&user("root", &["platform.admin"]), &plan));
        assert!(why.contains("read-only"), "{why}");
        assert_eq!(r.state("batch", &batch), "draft");
        assert_eq!(r.state("doc", &doc), "draft");

        r.approve(&user("dee", &[U, APPROVER, ACCOUNTS]), &plan)
            .unwrap();
        assert_eq!(r.state("batch", &batch), "done");
        assert_eq!(r.state("doc", &doc), "done");
        assert_eq!(r.ledger_entries(), 1);
    });
}

#[test]
fn an_update_asks_approval_when_a_started_action_compares_a_hidden_value() {
    each(|r| {
        let safe = r.make("safe", vec![("secret", t("y"))]);
        let gate = r.make("gate", vec![("safe_id", t(&safe))]);
        plan_of(r.act(&bot(), "gate", "pass", &gate));
        let plan = plan_of(r.done(&bot(), "gate", &gate));
        assert_eq!(r.state("safe", &safe), "draft");
        r.approve(&ann(), &plan).unwrap();
        assert_eq!(r.state("gate", &gate), "done");
        assert_eq!(r.state("safe", &safe), "done");
    });
}

#[test]
fn a_service_account_cannot_make_by_an_update_a_move_that_needs_approval() {
    each(|r| {
        let (batch, doc) = r.batch("book");
        let service = Principal::service(
            "service:nightly",
            &[U, APPROVER, ACCOUNTS],
            ServiceLimits::default(),
        );
        for out in [
            r.act(&service, "batch", "close", &batch),
            r.done(&service, "batch", &batch),
        ] {
            assert!(matches!(out, Err(CallError::Forbidden(_))), "{out:?}");
        }
        assert_eq!(r.state("batch", &batch), "draft");
        assert_eq!(r.state("doc", &doc), "draft");
        assert_eq!(r.ledger_entries(), 0);
    });
}

#[test]
fn a_persons_own_update_is_as_before() {
    each(|r| {
        // With every group the move runs at once, and everything it starts with it.
        let (batch, doc) = r.batch("book");
        r.done(&ann(), "batch", &batch).unwrap();
        assert_eq!(r.state("doc", &doc), "done");
        assert_eq!(r.ledger_entries(), 1);

        // The action by its name asks for the ledger's group whatever the title is. The update
        // asks what the run needs: for this title the ledger is not written.
        let (batch, doc) = r.batch("memo");
        let cy = user("cy", &[U, APPROVER]);
        let why = refusal(r.act(&cy, "batch", "close", &batch));
        assert!(why.contains("also changes"), "{why}");
        r.done(&cy, "batch", &batch).unwrap();
        assert_eq!(r.state("doc", &doc), "done");

        // Without the group of the action that is started, the run refuses the move.
        let (batch, doc) = r.batch("memo");
        let why = refusal(r.done(&user("bo", &[U]), "batch", &batch));
        assert!(why.contains(APPROVER), "{why}");
        assert_eq!(r.state("batch", &batch), "draft");
        assert_eq!(r.state("doc", &doc), "draft");
    });
}

#[test]
fn a_bulk_write_moves_no_state_and_so_starts_nothing() {
    each(|r| {
        let (batch, doc) = r.batch("book");
        let input = m(vec![(
            "rows",
            Value::List(vec![m(vec![("id", t(&batch)), ("state", t("done"))])]),
        )]);
        let why = refusal(r.call(&bot(), "batch.bulk_upsert", input));
        assert!(why.contains("moves a governed field"), "{why}");
        let row = m(vec![("doc_id", t(&doc)), ("state", t("done"))]);
        let input = m(vec![("rows", Value::List(vec![row]))]);
        let why = refusal(r.call(&bot(), "batch.bulk_create", input));
        assert!(why.contains("starts as"), "{why}");
        assert_eq!(r.state("batch", &batch), "draft");
        assert_eq!(r.state("doc", &doc), "draft");
    });
}

#[test]
fn a_cycle_of_effects_is_walked_to_its_end() {
    each(|r| {
        let pong = r.make("pong", vec![]);
        let ping = r.make("ping", vec![("next", t(&pong))]);
        plan_of(r.act(&bot(), "ping", "go", &ping));
        let plan = plan_of(r.done(&bot(), "ping", &ping));
        assert_eq!(r.state("ping", &ping), "draft");
        r.approve(&ann(), &plan).unwrap();
        assert_eq!(r.state("ping", &ping), "done");
        assert_eq!(r.state("pong", &pong), "done");
    });
}

#[test]
fn an_action_that_runs_by_a_shorter_way_than_the_first_found_asks_too() {
    each(|r| {
        let z = r.make("z", vec![]);
        let y = r.make("y", vec![("next", t(&z))]);
        let x = r.make("x", vec![("next", t(&y))]);
        let short = r.make("short", vec![("next", t(&x))]);
        // The long way ends at an `x` of its own that starts nothing more.
        let other = r.make("x", vec![]);
        let d3 = r.make("d3", vec![("next", t(&other))]);
        let d2 = r.make("d2", vec![("next", t(&d3))]);
        let long = r.make("long", vec![("next", t(&d2))]);
        let top = r.make("top", vec![("short_id", t(&short)), ("long_id", t(&long))]);
        plan_of(r.act(&bot(), "top", "go", &top));
        let plan = plan_of(r.done(&bot(), "top", &top));
        assert_eq!(r.state("z", &z), "draft");
        r.approve(&ann(), &plan).unwrap();
        assert_eq!(r.state("z", &z), "done");
        assert_eq!(r.state("x", &other), "done");
    });
}
