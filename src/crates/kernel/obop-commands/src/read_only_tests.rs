//! D103, P2: read-only models. Every test runs on the memory and SQLite backends and on PostgreSQL
//! when `OBOP_TEST_POSTGRES_URL` is set (a scratch database of its own).
//!
//! The names of the tests are the acceptance tests of the record.

use crate::{
    ADMIN_GROUP, CallError, Dispatcher, Principal, Response, Store, Surface, Value, Vault,
};
use obop_registry::{
    CommandDef, Effect, FieldDef as F, FieldKind, ModelDef, Module, Violation, check_module, intern,
};
use obop_types::DataClass;
use std::sync::Arc;

const U: &str = "ro.user";
const PUB: &str = "ro.publisher";

/// The generated commands that write a model, in the order `ModelDef::all_commands` lists them.
const WRITING: [&str; 6] = [
    "create",
    "bulk_create",
    "update",
    "delete",
    "bulk_upsert",
    "bulk_delete",
];

struct Rig {
    d: Arc<Dispatcher>,
    store: Store,
    p: String,
}

fn t(s: &str) -> Value {
    Value::text(s)
}

fn m(pairs: Vec<(&str, Value)>) -> Value {
    Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn rows(list: Vec<Vec<(&str, Value)>>) -> Value {
    Value::List(list.into_iter().map(m).collect())
}

fn by_id(id: &str) -> Value {
    m(vec![("id", t(id))])
}

/// The instance administrator: holds every group, and none by name.
fn root() -> Principal {
    Principal::user("root", &[ADMIN_GROUP])
}

/// A person who may read.
fn ann() -> Principal {
    Principal::user("ann", &[U])
}

/// The publisher: an account that holds the write group by name.
fn svc() -> Principal {
    Principal::user("svc", &[U, PUB])
}

fn f(name: &'static str) -> F {
    F::new(name, "d", DataClass::None, false, U)
}

fn model(
    p: &str,
    name: &str,
    write: &'static str,
    fields: Vec<F>,
    commands: Vec<CommandDef>,
) -> ModelDef {
    ModelDef {
        name: intern(&format!("{p}_{name}")),
        description: "d",
        read_group: U,
        write_group: write,
        access: None,
        fields,
        commands,
        ext: Default::default(),
    }
}

fn feed(p: &str) -> ModelDef {
    model(
        p,
        "feed",
        PUB,
        vec![
            f("code").unique().required(),
            f("title"),
            f("n").kind(FieldKind::Number),
        ],
        vec![],
    )
    .read_only()
}

fn module(p: &str) -> Module {
    let n = |s: &str| format!("{p}_{s}");
    Module {
        id: p.into(),
        name: "Read only".into(),
        models: vec![
            feed(p),
            // An ordinary model of the same module, written by the people who hold `U`.
            model(p, "plain", U, vec![f("code").unique(), f("title")], vec![]),
            // An action of another model whose effect writes the read-only one.
            model(
                p,
                "task",
                U,
                vec![f("subject"), f("state").select(&["draft", "filed"])],
                vec![
                    // An agent only proposes it, so a person approves what its effect writes.
                    CommandDef::new("file", "File", U)
                        .approval()
                        .transition("state", Some("draft"), "filed")
                        .effect(Effect::create(
                            &n("feed"),
                            &[("code", "$self.subject"), ("title", "$self.subject")],
                        )),
                ],
            ),
        ],
        ..Module::default()
    }
}

fn rig_for(store: Store) -> Rig {
    let p = format!("ro{}", &uuid::Uuid::now_v7().simple().to_string()[22..]);
    let d = Arc::new(Dispatcher::new());
    let module = module(&p);
    let v = check_module(&module);
    assert!(v.is_empty(), "{v:?}");
    d.register_crud(&module, &store);
    // The plans of the approvals inbox (D97), so a test can read what a person is offered.
    d.register_plans(&Module {
        id: format!("{p}p"),
        name: "Plans".into(),
        models: vec![crate::plans::model_def()],
        ..Module::default()
    });
    for mo in &module.models {
        for c in &mo.commands {
            d.register_transition(&module, mo.name, c.name, &store);
        }
    }
    Rig { d, store, p }
}

fn each_rig(f: impl Fn(&Rig)) {
    for url in ["memory:", "sqlite::memory:"] {
        f(&rig_for(Store::open(url).unwrap()));
    }
    // A scratch database of the test's own, dropped afterwards (K41).
    if let Some(db) = obop_storage::testing::TestDb::new() {
        f(&rig_for(Store::open(db.url()).unwrap()));
    }
}

#[test]
fn the_postgres_leg_runs_when_it_is_configured() {
    let configured = std::env::var("OBOP_TEST_POSTGRES_URL").is_ok();
    assert_eq!(obop_storage::testing::TestDb::new().is_some(), configured);
}

fn field<'a>(v: &'a Value, k: &str) -> &'a Value {
    match v {
        Value::Map(m) => m.get(k).unwrap_or_else(|| panic!("no {k} in {v:?}")),
        _ => panic!("not an object: {v:?}"),
    }
}

fn id_of(v: &Value) -> String {
    match field(v, "id") {
        Value::Text(i) => i.to_string(),
        other => panic!("{other:?}"),
    }
}

impl Rig {
    fn model(&self, s: &str) -> String {
        format!("{}_{s}", self.p)
    }

    fn call_on(
        &self,
        surface: Surface,
        who: &Principal,
        s: &str,
        c: &str,
        input: Value,
    ) -> Result<Response, CallError> {
        self.d.call(
            surface,
            who,
            &mut Vault::new(),
            &format!("{}.{c}", self.model(s)),
            &input,
        )
    }

    fn call(&self, who: &Principal, s: &str, c: &str, input: Value) -> Result<Response, CallError> {
        self.call_on(Surface::Rest, who, s, c, input)
    }

    fn ok(&self, who: &Principal, s: &str, c: &str, input: Value) -> Value {
        match self.call(who, s, c, input) {
            Ok(r) => r.value,
            Err(e) => panic!("{s}.{c}: {e:?}"),
        }
    }

    /// The text of the refusal of a call by the handler's layer.
    fn refused(&self, who: &Principal, s: &str, c: &str, input: Value) -> String {
        match self.call(who, s, c, input) {
            Err(CallError::Handler(m)) => m,
            Err(other) => panic!("{s}.{c}: not a refusal with a text: {other:?}"),
            Ok(r) => panic!("{s}.{c}: should have been refused: {:?}", r.value),
        }
    }

    fn count(&self, s: &str) -> usize {
        self.store.backend.count(&self.model(s)).unwrap()
    }

    /// A feed record, written as the publisher.
    fn published(&self, code: &str) -> String {
        id_of(&self.ok(&svc(), "feed", "create", m(vec![("code", t(code))])))
    }
}

/// What a refusal of a read-only model says on every surface: the code of `errors::TABLE` that
/// the REST status, the MCP error and the CLI line are made from, and the reason.
fn assert_read_only_refusal(e: &str) {
    assert!(e.starts_with("denied: "), "{e}");
    assert!(e.contains("is read-only"), "{e}");
    assert!(e.contains("not held by name"), "{e}");
}

#[test]
fn an_administrator_without_the_group_cannot_write_a_read_only_model() {
    each_rig(|r| {
        let e = r.refused(&root(), "feed", "create", m(vec![("code", t("A"))]));
        assert_read_only_refusal(&e);
        assert_eq!(r.count("feed"), 0);
        // The same person writes an ordinary model of the module: the flag is the model's.
        r.ok(&root(), "plain", "create", m(vec![("code", t("A"))]));
        assert_eq!(r.count("plain"), 1);
        // A person without the write group is refused as before, and is not told the model's
        // setting: the answer is the plain refusal.
        assert!(matches!(
            r.call(&ann(), "feed", "create", m(vec![("code", t("A"))])),
            Err(CallError::Forbidden(_))
        ));
        // Granting the administrator's agent the group as a scope does not make it a holder.
        let agent = Principal::agent("root/agent", &[ADMIN_GROUP], &[U, PUB]);
        let e = r.refused(&agent, "feed", "create", m(vec![("code", t("B"))]));
        assert_read_only_refusal(&e);
        assert_eq!(r.count("feed"), 0);
        // Reading is unchanged for all three.
        let id = r.published("R");
        for who in [root(), ann(), svc()] {
            let got = r.ok(&who, "feed", "get", by_id(&id));
            assert_eq!(field(&got, "code"), &t("R"));
        }
    });
}

#[test]
fn a_direct_holder_can_write_it_by_every_generated_command() {
    each_rig(|r| {
        let who = svc();
        let id = r.published("A");
        r.ok(
            &who,
            "feed",
            "update",
            m(vec![("id", t(&id)), ("title", t("one"))]),
        );
        let made = r.ok(
            &who,
            "feed",
            "bulk_create",
            m(vec![(
                "rows",
                rows(vec![vec![("code", t("B"))], vec![("code", t("C"))]]),
            )]),
        );
        assert_eq!(field(&made, "created"), &Value::Int(2), "{made:?}");
        let up = r.ok(
            &who,
            "feed",
            "bulk_upsert",
            m(vec![
                ("key", Value::List(vec![t("code")])),
                (
                    "rows",
                    rows(vec![
                        vec![("code", t("A")), ("title", t("two"))],
                        vec![("code", t("D"))],
                    ]),
                ),
            ]),
        );
        assert_eq!(field(&up, "updated"), &Value::Int(1), "{up:?}");
        assert_eq!(field(&up, "created"), &Value::Int(1), "{up:?}");
        assert_eq!(r.count("feed"), 4);
        let gone = r.ok(
            &who,
            "feed",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&id)]))]),
        );
        assert_eq!(field(&gone, "deleted"), &Value::Int(1), "{gone:?}");
        let other = r.published("E");
        r.ok(&who, "feed", "delete", by_id(&other));
        assert_eq!(r.count("feed"), 3);
        // A person who was given the group holds it by name as well: no kind of account is named.
        let pat = Principal::user("pat", &[U, PUB]);
        r.ok(&pat, "feed", "create", m(vec![("code", t("P"))]));
        // So does the agent of such a person when its scopes name the group.
        let bot = Principal::agent("svc", &[U, PUB], &[U, PUB]);
        r.ok(&bot, "feed", "create", m(vec![("code", t("Q"))]));
        // An agent scoped to reading is not a holder of anything it was not scoped to.
        let reader = Principal::agent("svc", &[U, PUB], &[U]);
        assert!(matches!(
            r.call(&reader, "feed", "create", m(vec![("code", t("Z"))])),
            Err(CallError::Forbidden(_))
        ));
        assert_eq!(r.count("feed"), 5);
    });
}

#[test]
fn every_writing_generated_command_is_refused_to_an_administrator_of_a_read_only_model() {
    each_rig(|r| {
        let def = module(&r.p).models.remove(0);
        // The list of the commands that write is pinned: a new generated command that writes is a
        // new way round the flag until this test names it.
        let writing: Vec<&str> = def
            .all_commands()
            .iter()
            .map(|c| c.name)
            .filter(|n| !matches!(*n, "get" | "list" | "search" | "history"))
            .collect();
        assert_eq!(
            writing, WRITING,
            "the generated commands of a model changed"
        );
        let id = r.published("A");
        let inputs = |c: &str| match c {
            "create" => m(vec![("code", t("N"))]),
            "bulk_create" => m(vec![("rows", rows(vec![vec![("code", t("N"))]]))]),
            "update" => m(vec![("id", t(&id)), ("title", t("changed"))]),
            "delete" => by_id(&id),
            "bulk_upsert" => m(vec![
                ("key", Value::List(vec![t("code")])),
                (
                    "rows",
                    rows(vec![vec![("code", t("A")), ("title", t("changed"))]]),
                ),
            ]),
            "bulk_delete" => m(vec![("ids", Value::List(vec![t(&id)]))]),
            other => panic!("{other}"),
        };
        for surface in [Surface::Rest, Surface::Mcp, Surface::Cli] {
            for c in WRITING {
                let e = match r.call_on(surface, &root(), "feed", c, inputs(c)) {
                    Err(CallError::Handler(e)) => e,
                    other => panic!("{surface:?} {c}: {other:?}"),
                };
                assert_read_only_refusal(&e);
            }
        }
        // Nothing changed.
        assert_eq!(r.count("feed"), 1);
        let kept = r.ok(&svc(), "feed", "get", by_id(&id));
        match &kept {
            Value::Map(m) => assert!(m.get("title").is_none_or(|v| *v == Value::Null), "{kept:?}"),
            other => panic!("{other:?}"),
        }
        // The catalogue the MCP tool list and the CLI help are made from leaves them out for the
        // administrator, keeps the reads, and lists all of them for the publisher.
        for surface in [Surface::Rest, Surface::Mcp, Surface::Cli] {
            let seen = |who: &Principal| -> Vec<String> {
                r.d.catalog(surface, who)
                    .into_iter()
                    .map(|c| c.id)
                    .filter(|c| c.starts_with(&format!("{}.", r.model("feed"))))
                    .collect()
            };
            let admin = seen(&root());
            for c in WRITING {
                assert!(!admin.contains(&format!("{}.{c}", r.model("feed"))), "{c}");
            }
            for c in ["get", "list", "search"] {
                assert!(admin.contains(&format!("{}.{c}", r.model("feed"))), "{c}");
            }
            let publisher = seen(&svc());
            for c in WRITING {
                assert!(
                    publisher.contains(&format!("{}.{c}", r.model("feed"))),
                    "{c}"
                );
            }
        }
    });
}

#[test]
fn an_effect_cannot_write_a_read_only_model_for_a_caller_who_is_not_a_direct_holder() {
    each_rig(|r| {
        let task = |who: &Principal, subject: &str| {
            id_of(&r.ok(who, "task", "create", m(vec![("subject", t(subject))])))
        };
        // The administrator may file the task, and the effect that writes the feed is refused with
        // the action: nothing is half done.
        let a = task(&root(), "a");
        let e = r.refused(&root(), "task", "file", by_id(&a));
        assert!(e.contains("is read-only"), "{e}");
        assert_eq!(r.count("feed"), 0);
        let state = r.ok(&root(), "task", "get", by_id(&a));
        assert_eq!(field(&state, "state"), &t("draft"));
        // A person who holds the task's group and the feed's write group by name files it, and the
        // record of the feed is made.
        let b = task(&svc(), "b");
        r.ok(&svc(), "task", "file", by_id(&b));
        assert_eq!(r.count("feed"), 1);
        let state = r.ok(&svc(), "task", "get", by_id(&b));
        assert_eq!(field(&state, "state"), &t("filed"));
        // A person who holds the task's group only is refused before the action runs, as for any
        // model: it also changes records of a model whose write group she does not hold.
        let c = task(&ann(), "c");
        let e = r.refused(&ann(), "task", "file", by_id(&c));
        assert!(e.contains(PUB), "{e}");
        assert_eq!(r.count("feed"), 1);
    });
}

#[test]
fn meta_says_the_commands_are_not_available_and_the_back_office_hides_them() {
    each_rig(|r| {
        let info = |who: &Principal, s: &str| {
            let name = r.model(s);
            r.d.meta(Surface::Rest, who)
                .into_iter()
                .flat_map(|m| m.models)
                .find(|x| x.name == name)
                .unwrap_or_else(|| panic!("{name} is not in the metadata"))
        };
        for who in [root(), ann()] {
            let x = info(&who, "feed");
            assert!(
                x.read_only,
                "the flag is said to everyone who lists the model"
            );
            assert!(
                !x.can_create
                    && !x.can_bulk_create
                    && !x.can_bulk_upsert
                    && !x.can_bulk_delete
                    && !x.can_update
                    && !x.can_delete,
                "{}: no write is offered",
                who.id
            );
        }
        let x = info(&svc(), "feed");
        assert!(x.read_only);
        assert!(
            x.can_create
                && x.can_bulk_create
                && x.can_bulk_upsert
                && x.can_bulk_delete
                && x.can_update
                && x.can_delete,
            "the publisher is offered every write"
        );
        // An ordinary model is not touched.
        let x = info(&root(), "plain");
        assert!(!x.read_only && x.can_create && x.can_update && x.can_delete);
        // The administrator still sees the fields of the read-only model: reading is unchanged.
        assert!(
            info(&root(), "feed")
                .fields
                .iter()
                .any(|f| f.name == "code")
        );
    });
}

fn problems(m: &Module) -> Vec<Violation> {
    check_module(m)
}

#[test]
fn the_gate_refuses_read_only_on_a_model_with_an_action() {
    let mut bad = module("rg");
    // An action on the read-only model: a governed record is written by people.
    bad.models[0] = model(
        "rg",
        "feed",
        PUB,
        vec![
            f("code").unique(),
            f("title"),
            f("state").select(&["draft", "filed"]),
        ],
        vec![CommandDef::new("file", "File", PUB).transition("state", Some("draft"), "filed")],
    )
    .read_only();
    let v = problems(&bad);
    assert_eq!(v.len(), 1, "{v:?}");
    assert!(v[0].path.ends_with("rg_feed.read_only"), "{v:?}");
    assert!(v[0].problem.contains("cannot have an action"), "{v:?}");
    // A write group the administrator holds, or everybody, would refuse nobody.
    for group in [ADMIN_GROUP, "*"] {
        let mut bad = module("rg");
        bad.models[0] = model(
            "rg",
            "feed",
            group,
            vec![f("code").unique(), f("title")],
            vec![],
        )
        .read_only();
        let v = problems(&bad);
        assert_eq!(v.len(), 1, "{group}: {v:?}");
        assert!(v[0].problem.contains("write_group"), "{v:?}");
    }
    // The good module passes, and the same model without the flag may have an action.
    assert!(problems(&module("rg")).is_empty());
}

#[test]
fn an_agent_of_a_direct_holder_proposes_a_delete_and_the_approver_holds_the_group_too() {
    each_rig(|r| {
        let id = r.published("A");
        let bot = Principal::agent("svc", &[U, PUB], &[U, PUB]);
        let plan = match r.call(&bot, "feed", "delete", by_id(&id)) {
            Err(CallError::ApprovalRequired { plan_id }) => plan_id,
            other => panic!("{other:?}"),
        };
        // An administrator may not approve a write to a read-only model by hand.
        match r.d.approve(&root(), &mut Vault::new(), &plan) {
            Err(CallError::Handler(e)) => assert_read_only_refusal(&e),
            other => panic!("{other:?}"),
        }
        assert_eq!(r.count("feed"), 1);
        // A person who holds the group by name does.
        let pat = Principal::user("pat", &[U, PUB]);
        r.d.approve(&pat, &mut Vault::new(), &plan).unwrap();
        assert_eq!(r.count("feed"), 0);
        // The agent of an administrator proposes nothing: the refusal comes before the plan.
        let id = r.published("B");
        let admin_bot = Principal::agent("root/agent", &[ADMIN_GROUP], &[U, PUB]);
        let e = r.refused(&admin_bot, "feed", "delete", by_id(&id));
        assert_read_only_refusal(&e);
    });
}

/// The row of the approvals inbox for `plan`, as `who` reads it.
fn inbox_row(r: &Rig, who: &Principal, plan: &str) -> serde_json::Value {
    let list = r.d.call(
        Surface::Rest,
        who,
        &mut Vault::new(),
        "plan.list",
        &m(vec![]),
    );
    let rows = list.unwrap().value.to_json()["rows"].clone();
    rows.as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == plan)
        .unwrap_or_else(|| panic!("{plan} is not listed for {}: {rows}", who.id))
        .clone()
}

#[test]
fn the_inbox_does_not_offer_an_administrator_to_approve_a_write_to_a_read_only_model() {
    each_rig(|r| {
        let id = r.published("A");
        let bot = Principal::agent("svc", &[U, PUB], &[U, PUB]);
        let plan = match r.call(&bot, "feed", "delete", by_id(&id)) {
            Err(CallError::ApprovalRequired { plan_id }) => plan_id,
            other => panic!("{other:?}"),
        };
        // The administrator sees the plan and may reject it, and is not offered to approve it,
        // which the approval would refuse.
        let row = inbox_row(r, &root(), &plan);
        assert_eq!(row["can_approve"], false, "{row}");
        assert_eq!(row["can_reject"], true, "{row}");
        assert_eq!(row["proposer_can_run"], true, "{row}");
        // A person who holds the group by name is offered it.
        let pat = Principal::user("pat", &[U, PUB]);
        let row = inbox_row(r, &pat, &plan);
        assert_eq!(row["can_approve"], true, "{row}");
    });
}

#[test]
fn an_approver_of_an_agents_action_that_writes_a_read_only_model_holds_the_group_by_name() {
    each_rig(|r| {
        let id = id_of(&r.ok(&svc(), "task", "create", m(vec![("subject", t("a"))])));
        // The agent of the publisher proposes the action of another model; its effect writes the
        // read-only feed.
        let bot = Principal::agent("svc", &[U, PUB], &[U, PUB]);
        let plan = match r.call(&bot, "task", "file", by_id(&id)) {
            Err(CallError::ApprovalRequired { plan_id }) => plan_id,
            other => panic!("{other:?}"),
        };
        // An administrator holds the feed's write group only by being one: refused, and the plan
        // is not spent, so it waits for another approver.
        match r.d.approve(&root(), &mut Vault::new(), &plan) {
            Err(CallError::Handler(e)) => assert_read_only_refusal(&e),
            other => panic!("{other:?}"),
        }
        assert_eq!(r.count("feed"), 0);
        let state = r.ok(&svc(), "task", "get", by_id(&id));
        assert_eq!(field(&state, "state"), &t("draft"));
        // A person who holds the feed's write group by name approves it, and the record is made.
        let pat = Principal::user("pat", &[U, PUB]);
        r.d.approve(&pat, &mut Vault::new(), &plan).unwrap();
        assert_eq!(r.count("feed"), 1);
        let state = r.ok(&svc(), "task", "get", by_id(&id));
        assert_eq!(field(&state, "state"), &t("filed"));
    });
}

#[test]
fn the_run_of_an_approved_call_holds_a_read_only_model_to_the_approver_too() {
    // The engine's own check, under the approval's: the actor of an approved call holds a group by
    // name only when the proposer and the approver both do (`Actor::from_input`).
    let mut input = m(vec![]);
    obop_command_api::input::stamp(
        &crate::engine::Actor::of(&Principal::agent("svc", &[U, PUB], &[U, PUB])),
        match &mut input {
            Value::Map(x) => x,
            _ => unreachable!(),
        },
    );
    let proposer = crate::engine::Actor::from_input(&input);
    assert!(proposer.direct.contains(PUB));
    let mut by_root = input.clone();
    crate::stamp_approver(&mut by_root, &root());
    assert!(crate::engine::Actor::from_input(&by_root).direct.is_empty());
    let mut by_pat = input.clone();
    crate::stamp_approver(&mut by_pat, &Principal::user("pat", &[U, PUB]));
    assert!(
        crate::engine::Actor::from_input(&by_pat)
            .direct
            .contains(PUB)
    );
}
