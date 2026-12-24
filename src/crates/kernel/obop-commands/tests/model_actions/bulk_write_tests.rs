//! D103: `bulk_upsert` and `bulk_delete`. Every test runs on the memory and SQLite backends and on
//! PostgreSQL when `OBOP_TEST_POSTGRES_URL` is set (a scratch database of its own).
//!
//! The names of the tests are the acceptance tests of the record.

use obop_commands::{
    CallError, Dispatcher, Principal, Response, Store, Surface, Value, Vault, Verdict,
};
use obop_registry::{
    Access, CommandDef, FieldDef as F, FieldKind, Guard, ModelDef, Module, Reset, intern,
};
use obop_storage::{HistoryQuery, Track, Treat};
use obop_types::DataClass;
use std::sync::Arc;

const U: &str = "bw.user";
const MGR: &str = "bw.manager";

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

fn ann() -> Principal {
    Principal::user("ann", &[U])
}

fn bob() -> Principal {
    Principal::user("bob", &[U])
}

fn mia() -> Principal {
    Principal::user("mia", &[U, MGR])
}

fn bot() -> Principal {
    Principal::agent("mia", &[U, MGR], &[U, MGR])
}

fn f(name: &'static str) -> F {
    F::new(name, "d", DataClass::None, false, U)
}

fn personal(name: &'static str) -> F {
    F::new(name, "d", DataClass::Internal, true, U)
}

fn model(p: &str, name: &str, fields: Vec<F>, commands: Vec<CommandDef>) -> ModelDef {
    ModelDef {
        name: intern(&format!("{p}_{name}")),
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields,
        commands,
        ext: Default::default(),
    }
}

fn module(p: &str) -> Module {
    let n = |s: &str| format!("{p}_{s}");
    let mut mine = model(
        p,
        "mine",
        vec![f("code").unique(), f("owner"), f("note")],
        vec![],
    );
    mine.access = Some(Access {
        own: Some("owner"),
        see_all: vec![MGR],
        ..Access::default()
    });
    Module {
        id: p.into(),
        name: "Bulk writes".into(),
        models: vec![
            model(
                p,
                "item",
                vec![
                    f("code").unique().required(),
                    f("slot").unique_with(&["scope"]),
                    f("scope"),
                    f("qty").kind(FieldKind::Number),
                    f("note"),
                    personal("phone"),
                    personal("badge").unique(),
                    f("state").select(&["draft", "active"]),
                ],
                vec![CommandDef::new("activate", "Activate", U).transition(
                    "state",
                    Some("draft"),
                    "active",
                )],
            ),
            model(
                p,
                "part",
                vec![f("item_id").reference(&n("item")), f("label")],
                vec![],
            ),
            model(
                p,
                "ticket",
                vec![
                    f("number").sequence("T-{seq}", true, Reset::Never),
                    f("subject"),
                ],
                vec![],
            ),
            mine,
            // Fixed once created: only the note changes afterwards (D77).
            model(
                p,
                "locked",
                vec![f("code").unique(), personal("phone"), f("note")],
                vec![],
            )
            .with_guard(Guard::default().mutable(&["note"])),
            // A tree: a record may refer to another of its own model.
            model(
                p,
                "node",
                vec![f("name"), f("parent_id").reference(&n("node"))],
                vec![],
            ),
            model(p, "gated", vec![f("code").unique(), f("note")], vec![]),
            model(p, "wrapped", vec![f("code").unique(), f("note")], vec![]),
            model(p, "kept", vec![f("code").unique()], vec![]),
            model(p, "batched", vec![f("code").unique()], vec![]),
        ],
        ..Module::default()
    }
}

fn rig_for(store: Store) -> Rig {
    let p = format!("bw{}", &uuid::Uuid::now_v7().simple().to_string()[22..]);
    let d = Arc::new(Dispatcher::new());
    let module = module(&p);
    let v = obop_registry::check_module(&module);
    assert!(v.is_empty(), "{v:?}");
    d.register_crud(&module, &store);
    for mo in &module.models {
        for c in &mo.commands {
            d.register_transition(&module, mo.name, c.name, &store);
        }
    }
    // A module's own rules on single commands, which a bulk call must not get round.
    d.add_guard(
        &p,
        &format!("{p}_gated.update"),
        true,
        Box::new(|_, input| {
            let Value::Map(m) = input else {
                return Ok(Verdict::default());
            };
            match m.get("note") {
                Some(Value::Text(n)) if n == "forbidden" => {
                    Err("this module refuses a forbidden note".into())
                }
                Some(Value::Text(n)) if n == "needs approval" => Ok(Verdict {
                    approval: true,
                    ..Verdict::default()
                }),
                _ => Ok(Verdict::default()),
            }
        }),
    );
    d.add_guard(
        &p,
        &format!("{p}_gated.create"),
        true,
        Box::new(|_, input| match input {
            Value::Map(m) if m.get("note") == Some(&Value::text("nope")) => {
                Err("this module refuses to create a nope".into())
            }
            Value::Map(m) if m.get("note") == Some(&Value::text("needs approval")) => Ok(Verdict {
                approval: true,
                ..Verdict::default()
            }),
            _ => Ok(Verdict::default()),
        }),
    );
    d.add_guard(
        &p,
        &format!("{p}_gated.delete"),
        true,
        Box::new(|_, _| Err("this module never deletes".into())),
    );
    d.around(
        &format!("{p}_wrapped.update"),
        Box::new(|_, input, next| next(input)),
    );
    for c in ["kept.create", "batched.create", "batched.bulk_create"] {
        d.around(&format!("{p}_{c}"), Box::new(|_, input, next| next(input)));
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
    // `each_rig` adds a scratch database when `OBOP_TEST_POSTGRES_URL` is set; a run that sets it
    // and gets no database would pass every test on two backends and say so nowhere.
    let configured = std::env::var("OBOP_TEST_POSTGRES_URL").is_ok();
    assert_eq!(obop_storage::testing::TestDb::new().is_some(), configured);
}

fn field<'a>(v: &'a Value, k: &str) -> &'a Value {
    match v {
        Value::Map(m) => m.get(k).unwrap_or_else(|| panic!("no {k} in {v:?}")),
        _ => panic!("not an object: {v:?}"),
    }
}

fn int(v: &Value, k: &str) -> i64 {
    match field(v, k) {
        Value::Int(n) => *n,
        other => panic!("{k} is {other:?}"),
    }
}

fn texts(v: &Value, k: &str) -> Vec<String> {
    match field(v, k) {
        Value::List(l) => l
            .iter()
            .map(|x| match x {
                Value::Text(t) => t.to_string(),
                Value::Null => "null".to_string(),
                other => panic!("{other:?}"),
            })
            .collect(),
        other => panic!("{k} is {other:?}"),
    }
}

fn id_at(v: &Value, i: usize) -> String {
    texts(v, "ids")[i].clone()
}

impl Rig {
    fn model(&self, s: &str) -> String {
        format!("{}_{s}", self.p)
    }

    fn call(&self, who: &Principal, s: &str, c: &str, input: Value) -> Result<Response, CallError> {
        self.d.call(
            Surface::Rest,
            who,
            &mut Vault::new(),
            &format!("{}.{c}", self.model(s)),
            &input,
        )
    }

    fn ok(&self, who: &Principal, s: &str, c: &str, input: Value) -> Value {
        match self.call(who, s, c, input) {
            Ok(r) => r.value,
            Err(e) => panic!("{s}.{c}: {e:?}"),
        }
    }

    /// The text of the refusal of a call.
    fn refused(&self, who: &Principal, s: &str, c: &str, input: Value) -> String {
        match self.call(who, s, c, input) {
            Err(CallError::Handler(m)) => m,
            Err(other) => panic!("{s}.{c}: not a refusal of the handler: {other:?}"),
            Ok(r) => panic!("{s}.{c}: should have been refused: {:?}", r.value),
        }
    }

    fn count(&self, s: &str) -> usize {
        self.store.backend().count(&self.model(s)).unwrap()
    }

    fn stored(&self, s: &str, id: &str) -> serde_json::Map<String, serde_json::Value> {
        self.store
            .backend()
            .get(&self.model(s), id)
            .unwrap()
            .unwrap_or_else(|| panic!("no {s} {id}"))
    }

    /// The security log, kind and detail of the entries of this rig's models.
    fn events(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self
            .store
            .backend()
            .list("security_event")
            .unwrap()
            .into_iter()
            .filter_map(|(_, f)| {
                let detail = f.get("detail")?.as_str()?.to_string();
                let kind = f.get("kind")?.as_str()?.to_string();
                detail.contains(&self.p).then_some((kind, detail))
            })
            .collect();
        out.sort();
        out
    }

    fn track(&self, s: &str) {
        let name = self.model(s);
        let fields = [
            "code", "slot", "scope", "qty", "note", "phone", "badge", "state",
        ]
        .iter()
        .map(|f| (f.to_string(), Treat::Plain))
        .collect();
        self.store.backend().track(
            &name,
            Track {
                history: true,
                fields,
                ..Track::default()
            },
        );
    }

    fn history(&self, s: &str, id: &str) -> Vec<obop_storage::ChangeRow> {
        self.store
            .backend()
            .history(&HistoryQuery::of(&self.model(s), id, 50))
            .unwrap()
    }

    /// An item made through `create`.
    fn item(&self, code: &str) -> String {
        let made = self.ok(&ann(), "item", "create", m(vec![("code", t(code))]));
        match field(&made, "id") {
            Value::Text(i) => i.to_string(),
            other => panic!("{other:?}"),
        }
    }
}

fn by_code() -> Value {
    Value::List(vec![t("code")])
}

#[test]
fn an_upsert_by_key_creates_updates_and_skips_what_did_not_change() {
    each_rig(|r| {
        let call = |list| {
            r.ok(
                &ann(),
                "item",
                "bulk_upsert",
                m(vec![("key", by_code()), ("rows", list)]),
            )
        };
        let first = call(rows(vec![
            vec![("code", t("A")), ("note", t("one")), ("qty", Value::Int(1))],
            vec![("code", t("B")), ("note", t("two"))],
        ]));
        assert_eq!(
            (
                int(&first, "created"),
                int(&first, "updated"),
                int(&first, "unchanged")
            ),
            (2, 0, 0),
            "{first:?}"
        );
        assert_eq!(texts(&first, "outcomes"), ["created", "created"]);
        assert_eq!(r.count("item"), 2);
        // The same call again: every row is found by its key and holds what is stored.
        let again = call(rows(vec![
            vec![("code", t("A")), ("note", t("one")), ("qty", Value::Int(1))],
            vec![("code", t("B")), ("note", t("two"))],
        ]));
        assert_eq!(
            (
                int(&again, "created"),
                int(&again, "updated"),
                int(&again, "unchanged")
            ),
            (0, 0, 2),
            "{again:?}"
        );
        assert_eq!(texts(&again, "ids"), texts(&first, "ids"));
        assert_eq!(r.count("item"), 2);
        // One row changed, one same, one new, in one call.
        let mixed = call(rows(vec![
            vec![("code", t("A")), ("note", t("one"))],
            vec![("code", t("B")), ("note", t("changed"))],
            vec![("code", t("C"))],
        ]));
        assert_eq!(
            texts(&mixed, "outcomes"),
            ["unchanged", "updated", "created"],
            "{mixed:?}"
        );
        let b = id_at(&mixed, 1);
        assert_eq!(r.stored("item", &b)["note"], "changed");
        assert_eq!(r.stored("item", &id_at(&mixed, 0))["note"], "one");
        assert_eq!(r.count("item"), 3);
        // A key with a scope: the pair names the record, a missing scope is the empty one.
        let scoped = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", Value::List(vec![t("slot"), t("scope")])),
                (
                    "rows",
                    rows(vec![
                        vec![("code", t("S1")), ("slot", t("s")), ("scope", t("x"))],
                        vec![("code", t("S2")), ("slot", t("s")), ("scope", t("y"))],
                    ]),
                ),
            ]),
        );
        assert_eq!(texts(&scoped, "outcomes"), ["created", "created"]);
        let again = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", Value::List(vec![t("scope"), t("slot")])),
                (
                    "rows",
                    rows(vec![
                        vec![("slot", t("s")), ("scope", t("y")), ("note", t("n"))],
                        vec![("slot", t("s")), ("scope", t("x")), ("note", t("n"))],
                    ]),
                ),
            ]),
        );
        assert_eq!(texts(&again, "outcomes"), ["updated", "updated"]);
        assert_eq!(texts(&again, "ids"), [id_at(&scoped, 1), id_at(&scoped, 0)]);
        assert_eq!(r.count("item"), 5);
    });
}

#[test]
fn an_upsert_by_id_updates_and_never_creates() {
    each_rig(|r| {
        let a = r.item("A");
        let b = r.item("B");
        let out = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![(
                "rows",
                rows(vec![
                    vec![("id", t(&a)), ("note", t("na"))],
                    vec![("id", t(&b)), ("note", t("nb")), ("code", t("B"))],
                ]),
            )]),
        );
        assert_eq!(texts(&out, "outcomes"), ["updated", "updated"], "{out:?}");
        assert_eq!(r.stored("item", &a)["note"], "na");
        // An unknown id creates nothing, and it is refused the way a record that is not there is.
        let unknown = uuid::Uuid::now_v7().to_string();
        let e = r.refused(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![(
                "rows",
                rows(vec![
                    vec![("id", t(&a)), ("note", t("again"))],
                    vec![("id", t(&unknown)), ("note", t("ghost"))],
                ]),
            )]),
        );
        assert!(e.contains("row 2") && e.contains(&unknown), "{e}");
        assert_eq!(r.stored("item", &a)["note"], "na", "nothing was written");
        assert_eq!(r.count("item"), 2);
        // A row without an id, and a CSV file with the column id.
        let e = r.refused(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![("rows", rows(vec![vec![("note", t("x"))]]))]),
        );
        assert!(e.contains("needs its id"), "{e}");
        let csv = format!("id,note\n{a},from csv\n");
        let out = r.ok(&ann(), "item", "bulk_upsert", m(vec![("csv", t(&csv))]));
        assert_eq!(texts(&out, "outcomes"), ["updated"]);
        assert_eq!(r.stored("item", &a)["note"], "from csv");
        // `bulk_create` still refuses an id column.
        let e = r.refused(
            &ann(),
            "item",
            "bulk_create",
            m(vec![("csv", t(&format!("id,code\n{a},Z\n")))]),
        );
        assert!(e.contains("\"id\""), "{e}");
    });
}

#[test]
fn a_key_must_be_a_unique_rule_of_the_model() {
    each_rig(|r| {
        let one = rows(vec![vec![("code", t("A"))]]);
        for key in [
            Value::List(vec![t("note")]),
            Value::List(vec![t("scope")]),
            Value::List(vec![t("code"), t("slot")]),
            Value::List(vec![]),
            Value::Int(3),
            Value::List(vec![Value::Int(3)]),
            // A numbered field is the system's.
            t("number"),
        ] {
            let e = r.refused(
                &ann(),
                "item",
                "bulk_upsert",
                m(vec![("key", key.clone()), ("rows", one.clone())]),
            );
            assert!(e.contains("key must be"), "{key:?}: {e}");
        }
        let e = r.refused(
            &ann(),
            "ticket",
            "bulk_upsert",
            m(vec![("key", t("number")), ("rows", one.clone())]),
        );
        assert!(
            e.contains("key must be id or the fields of one unique rule"),
            "{e}"
        );
        // A single name is a list of one, `id` is the default, and an unknown input is refused.
        let out = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![("key", t("code")), ("rows", one.clone())]),
        );
        assert_eq!(texts(&out, "outcomes"), ["created"]);
        let e = r.refused(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![("rows", one.clone()), ("dryrun", Value::Bool(true))]),
        );
        assert!(e.contains("unknown input"), "{e}");
        assert_eq!(r.count("item"), 1);
    });
}

#[test]
fn two_rows_with_one_key_are_refused_whatever_their_order() {
    each_rig(|r| {
        for pair in [
            vec![("one", "A"), ("two", "A")],
            vec![("two", "A"), ("one", "A")],
        ] {
            let list: Vec<Vec<(&str, Value)>> = pair
                .iter()
                .map(|(note, code)| vec![("code", t(code)), ("note", t(note))])
                .collect();
            let out = r.ok(
                &ann(),
                "item",
                "bulk_upsert",
                m(vec![
                    ("key", by_code()),
                    ("mode", t("partial")),
                    ("rows", rows(list.clone())),
                ]),
            );
            assert_eq!(texts(&out, "outcomes"), ["created", "failed"], "{out:?}");
            assert_eq!(
                field(field(&out, "errors").list_at(0), "code"),
                &t("duplicate_key")
            );
            // Nothing from the call stays: the next pair starts from an empty model.
            for id in texts(&out, "ids").iter().filter(|i| *i != "null") {
                let _ = r.ok(&ann(), "item", "delete", m(vec![("id", t(id))]));
            }
            assert_eq!(r.count("item"), 0);
        }
        let e = r.refused(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("A"))], vec![("code", t("A"))]]),
                ),
            ]),
        );
        assert!(e.contains("row 2") && e.contains("duplicate_key"), "{e}");
        assert_eq!(r.count("item"), 0);
    });
}

trait ListAt {
    fn list_at(&self, i: usize) -> &Value;
}

impl ListAt for Value {
    fn list_at(&self, i: usize) -> &Value {
        match self {
            Value::List(l) => &l[i],
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_row_that_changes_nothing_writes_no_operation_no_history_and_no_audit_entry() {
    each_rig(|r| {
        r.track("item");
        let call = || {
            r.ok(
                &ann(),
                "item",
                "bulk_upsert",
                m(vec![
                    ("key", by_code()),
                    (
                        "rows",
                        rows(vec![vec![
                            ("code", t("A")),
                            ("note", t("n")),
                            ("qty", Value::Int(2)),
                        ]]),
                    ),
                ]),
            )
        };
        let first = call();
        let id = id_at(&first, 0);
        let before = r.stored("item", &id);
        let events = r.events().len();
        assert_eq!((r.history("item", &id).len(), events), (1, 1));
        let second = call();
        assert_eq!(texts(&second, "outcomes"), ["unchanged"]);
        assert_eq!(r.stored("item", &id), before, "not even updated_at moved");
        assert_eq!(r.history("item", &id).len(), 1, "no history entry");
        assert_eq!(r.events().len(), events, "no audit entry");
        // And a record written through the single command is read the same way.
        r.ok(
            &ann(),
            "item",
            "update",
            m(vec![("id", t(&id)), ("note", t("single"))]),
        );
        let third = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("A")), ("note", t("single"))]]),
                ),
            ]),
        );
        assert_eq!(texts(&third, "outcomes"), ["unchanged"]);
        assert_eq!(r.history("item", &id).len(), 2);
    });
}

#[test]
fn a_call_without_a_batch_key_is_idempotent_by_data() {
    each_rig(|r| {
        let list = rows(vec![
            vec![("code", t("A")), ("note", t("1"))],
            vec![("code", t("B")), ("note", t("2"))],
        ]);
        let mut ids = Vec::new();
        for _ in 0..3 {
            let out = r.ok(
                &ann(),
                "item",
                "bulk_upsert",
                m(vec![("key", by_code()), ("rows", list.clone())]),
            );
            ids.push(texts(&out, "ids"));
        }
        assert!(ids.iter().all(|i| *i == ids[0]));
        assert_eq!(r.count("item"), 2);
        assert_eq!(r.events().len(), 2, "two created entries, nothing after");
    });
}

#[test]
fn every_changed_row_gets_one_history_entry_with_the_batch_and_one_audit_entry() {
    each_rig(|r| {
        r.track("item");
        let call = |list| {
            r.ok(
                &ann(),
                "item",
                "bulk_upsert",
                m(vec![("key", by_code()), ("rows", list)]),
            )
        };
        let made = call(rows(vec![
            vec![("code", t("A")), ("note", t("1"))],
            vec![("code", t("B")), ("note", t("2"))],
            vec![("code", t("C")), ("note", t("3"))],
        ]));
        let batch = match field(&made, "batch_id") {
            Value::Text(b) => b.to_string(),
            other => panic!("{other:?}"),
        };
        for i in 0..3 {
            let h = r.history("item", &id_at(&made, i));
            assert_eq!(h.len(), 1, "one entry per record");
            let e = &h[0];
            assert_eq!(e.op, "create");
            assert_eq!(e.actor, "ann");
            assert_eq!(e.batch_id.as_deref(), Some(batch.as_str()));
            assert_eq!(e.via["path"], "batch");
            assert_eq!(
                e.via["command"],
                serde_json::Value::from(format!("{}.bulk_upsert", r.model("item")))
            );
        }
        let events = r.events();
        assert_eq!(events.len(), 3);
        assert!(events.iter().all(|(k, d)| {
            k == "record_bulk_created" && d.contains(&batch) && d.contains(&r.model("item"))
        }));
        // Two of the three change, one does not.
        let next = call(rows(vec![
            vec![("code", t("A")), ("note", t("1"))],
            vec![("code", t("B")), ("note", t("two"))],
            vec![
                ("code", t("C")),
                ("note", t("three")),
                ("qty", Value::Int(4)),
            ],
        ]));
        assert_eq!(
            texts(&next, "outcomes"),
            ["unchanged", "updated", "updated"]
        );
        let batch2 = match field(&next, "batch_id") {
            Value::Text(b) => b.to_string(),
            other => panic!("{other:?}"),
        };
        assert_ne!(batch, batch2);
        assert_eq!(r.history("item", &id_at(&next, 0)).len(), 1);
        for i in [1, 2] {
            let h = r.history("item", &id_at(&next, i));
            assert_eq!(h.len(), 2);
            assert_eq!(h[0].op, "update");
            assert_eq!(h[0].batch_id.as_deref(), Some(batch2.as_str()));
        }
        let updated: Vec<_> = r
            .events()
            .into_iter()
            .filter(|(k, _)| k == "record_bulk_updated")
            .collect();
        assert_eq!(updated.len(), 2);
        assert!(updated.iter().all(|(_, d)| d.contains(&batch2)));
    });
}

#[test]
fn the_audit_entries_name_the_fields_and_never_the_values() {
    each_rig(|r| {
        let made = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![
                        ("code", t("CODE-777")),
                        ("note", t("NOTE-SECRET")),
                    ]]),
                ),
            ]),
        );
        r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![
                        ("code", t("CODE-777")),
                        ("note", t("OTHER-SECRET")),
                        ("phone", t("070-123 45 67")),
                    ]]),
                ),
            ]),
        );
        let events = r.events();
        assert_eq!(events.len(), 2, "{events:?}");
        for (_, d) in &events {
            for value in ["NOTE-SECRET", "OTHER-SECRET", "070-123", "CODE-777"] {
                assert!(!d.contains(value), "{value} is in the log: {d}");
            }
        }
        let upd = events
            .iter()
            .find(|(k, _)| k == "record_bulk_updated")
            .unwrap();
        assert!(upd.1.contains("fields note, phone"), "{}", upd.1);
        assert!(upd.1.contains(&id_at(&made, 0)));
    });
}

#[test]
fn all_or_nothing_writes_nothing_when_one_row_is_bad_and_partial_keeps_the_good_rows() {
    each_rig(|r| {
        let list = rows(vec![
            vec![("code", t("A"))],
            vec![("code", t("B")), ("qty", t("many"))],
            vec![("code", t("C"))],
        ]);
        let e = r.refused(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![("key", by_code()), ("rows", list.clone())]),
        );
        assert!(
            e.contains("1 of 3 row(s) are invalid, so nothing was written") && e.contains("row 2"),
            "{e}"
        );
        assert_eq!((r.count("item"), r.events().len()), (0, 0));
        let out = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                ("mode", t("partial")),
                ("rows", list),
            ]),
        );
        assert_eq!(int(&out, "failed"), 1);
        assert_eq!(field(&out, "ok"), &Value::Bool(false));
        assert_eq!(texts(&out, "outcomes"), ["created", "failed", "created"]);
        assert_eq!(texts(&out, "ids")[1], "null");
        assert_eq!((r.count("item"), r.events().len()), (2, 2));
        let e = field(field(&out, "errors").list_at(0), "row");
        assert_eq!(e, &Value::Int(2));
    });
}

#[test]
fn a_dry_run_writes_nothing() {
    each_rig(|r| {
        let a = r.item("A");
        let events = r.events().len();
        let out = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                ("dry_run", Value::Bool(true)),
                (
                    "rows",
                    rows(vec![
                        vec![("code", t("A")), ("note", t("changed"))],
                        vec![("code", t("B"))],
                        vec![("code", t("C")), ("qty", t("x"))],
                    ]),
                ),
            ]),
        );
        assert_eq!(texts(&out, "outcomes"), ["updated", "created", "failed"]);
        assert!(
            matches!(out, Value::Map(ref m) if !m.contains_key("ids")),
            "{out:?}"
        );
        assert_eq!(r.count("item"), 1);
        assert_eq!(r.events().len(), events);
        assert!(r.stored("item", &a).get("note").is_none_or(|n| n.is_null()));
        let out = r.ok(
            &ann(),
            "item",
            "bulk_delete",
            m(vec![
                ("dry_run", Value::Bool(true)),
                ("ids", Value::List(vec![t(&a)])),
            ]),
        );
        assert_eq!(int(&out, "deleted"), 1);
        assert_eq!(r.count("item"), 1, "a dry run deleted nothing");
    });
}

#[test]
fn a_repeated_batch_key_returns_the_first_answer_and_writes_nothing() {
    each_rig(|r| {
        let call = |note: &str| {
            m(vec![
                ("key", by_code()),
                ("idempotency_key", t("run-1")),
                (
                    "rows",
                    rows(vec![vec![("code", t("A")), ("note", t(note))]]),
                ),
            ])
        };
        let first = r.ok(&ann(), "item", "bulk_upsert", call("one"));
        assert_eq!(field(&first, "replayed"), &Value::Bool(false));
        let id = id_at(&first, 0);
        // The record changes by another route; the retry does not touch it.
        r.ok(
            &ann(),
            "item",
            "update",
            m(vec![("id", t(&id)), ("note", t("later"))]),
        );
        let again = r.ok(&ann(), "item", "bulk_upsert", call("one"));
        assert_eq!(field(&again, "replayed"), &Value::Bool(true));
        assert_eq!(field(&again, "batch_id"), field(&first, "batch_id"));
        assert_eq!(texts(&again, "ids"), texts(&first, "ids"));
        assert_eq!(r.stored("item", &id)["note"], "later");
        assert_eq!(r.events().len(), 1);
        // Another person has a key of their own.
        let other = r.ok(&bob(), "item", "bulk_upsert", call("one"));
        assert_eq!(field(&other, "replayed"), &Value::Bool(false));
        assert_eq!(int(&other, "unchanged") + int(&other, "updated"), 1);
    });
}

#[test]
fn a_batch_key_used_for_other_rows_or_another_command_is_refused() {
    each_rig(|r| {
        let up = |note: &str| {
            m(vec![
                ("key", by_code()),
                ("idempotency_key", t("k1")),
                (
                    "rows",
                    rows(vec![vec![("code", t("A")), ("note", t(note))]]),
                ),
            ])
        };
        let first = r.ok(&ann(), "item", "bulk_upsert", up("one"));
        let e = r.refused(&ann(), "item", "bulk_upsert", up("two"));
        assert!(e.contains("already used for a different request"), "{e}");
        // The same key for a delete, and for `bulk_create`, is a different request.
        let id = id_at(&first, 0);
        let e = r.refused(
            &ann(),
            "item",
            "bulk_delete",
            m(vec![
                ("idempotency_key", t("k1")),
                ("ids", Value::List(vec![t(&id)])),
            ]),
        );
        assert!(e.contains("already used for a different request"), "{e}");
        let e = r.refused(
            &ann(),
            "item",
            "bulk_create",
            m(vec![
                ("idempotency_key", t("k1")),
                ("rows", rows(vec![vec![("code", t("Q"))]])),
            ]),
        );
        assert!(e.contains("already used for a different request"), "{e}");
        assert_eq!(r.count("item"), 1);
        // A key that is not text, or too long, is refused before anything is read.
        let e = r.refused(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                ("idempotency_key", t(&"k".repeat(129))),
                ("rows", rows(vec![])),
            ]),
        );
        assert!(e.contains("idempotency_key"), "{e}");
    });
}

#[test]
fn a_row_the_caller_may_not_see_reads_as_a_record_that_is_not_there() {
    each_rig(|r| {
        // ann's record: owner defaults to the creator; bob does not see it, mia (see_all) does.
        let made = r.ok(
            &ann(),
            "mine",
            "bulk_create",
            m(vec![(
                "rows",
                rows(vec![vec![("code", t("K1")), ("note", t("n"))]]),
            )]),
        );
        let id = id_at(&made, 0);
        let unknown = uuid::Uuid::now_v7().to_string();
        let by_id = |id: &str| {
            m(vec![(
                "rows",
                rows(vec![vec![("id", t(id)), ("note", t("hijack"))]]),
            )])
        };
        let hidden = r.refused(&bob(), "mine", "bulk_upsert", by_id(&id));
        let missing = r.refused(&bob(), "mine", "bulk_upsert", by_id(&unknown));
        assert_eq!(hidden.replace(&id, "ID"), missing.replace(&unknown, "ID"));
        assert_eq!(r.stored("mine", &id)["note"], "n");
        // By key: a record that bob cannot see holds the key, and the answer is the one a
        // create gives for a key that is taken.
        let by_key = r.refused(
            &bob(),
            "mine",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("K1")), ("note", t("hijack"))]]),
                ),
            ]),
        );
        let created = r.refused(
            &bob(),
            "mine",
            "create",
            m(vec![("code", t("K1")), ("owner", t("bob"))]),
        );
        let tail = |s: &str| s.split_once("must be unique").map(|x| x.1.to_string());
        assert_eq!(tail(&by_key), tail(&created), "{by_key} / {created}");
        assert_eq!(r.stored("mine", &id)["note"], "n");
        // A delete counts it as missing, like a record that does not exist.
        let out = r.ok(
            &bob(),
            "mine",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&id), t(&unknown)]))]),
        );
        assert_eq!(
            (int(&out, "deleted"), int(&out, "missing")),
            (0, 2),
            "{out:?}"
        );
        assert_eq!(r.count("mine"), 1);
        // The person who sees it can write and delete it.
        let out = r.ok(&mia(), "mine", "bulk_upsert", by_id(&id));
        assert_eq!(texts(&out, "outcomes"), ["updated"]);
        let out = r.ok(
            &mia(),
            "mine",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&id)]))]),
        );
        assert_eq!(int(&out, "deleted"), 1);
        assert_eq!(r.count("mine"), 0);
    });
}

#[test]
fn the_row_rules_hold_for_every_row() {
    each_rig(|r| {
        // A row may not make a record its writer could not see: owner is someone else.
        let e = r.refused(
            &bob(),
            "mine",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("K9")), ("owner", t("ann"))]]),
                ),
            ]),
        );
        assert!(e.contains("would not be visible to you"), "{e}");
        assert_eq!(r.count("mine"), 0);
        // A person who sees every record may write one for someone else.
        let out = r.ok(
            &mia(),
            "mine",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("K9")), ("owner", t("ann"))]]),
                ),
            ]),
        );
        assert_eq!(texts(&out, "outcomes"), ["created"]);
        // Moving an own record out of sight is refused for an update too.
        let id = id_at(&out, 0);
        let own = r.ok(
            &bob(),
            "mine",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("B1")), ("note", t("mine"))]]),
                ),
            ]),
        );
        let bid = id_at(&own, 0);
        let e = r.refused(
            &bob(),
            "mine",
            "bulk_upsert",
            m(vec![(
                "rows",
                rows(vec![vec![("id", t(&bid)), ("owner", t("ann"))]]),
            )]),
        );
        assert!(e.contains("would not be visible to you"), "{e}");
        assert_eq!(r.stored("mine", &bid)["owner"], "bob");
        let _ = id;
        // The write group of the model, once for the call.
        let nobody = Principal::user("zed", &[]);
        for c in ["bulk_upsert", "bulk_delete"] {
            match r.call(&nobody, "item", c, m(vec![("rows", rows(vec![]))])) {
                Err(CallError::Forbidden(_)) => {}
                other => panic!("{c}: {other:?}"),
            }
        }
    });
}

#[test]
fn the_guards_of_the_single_commands_run_for_every_row() {
    each_rig(|r| {
        let a = {
            let made = r.ok(&ann(), "gated", "create", m(vec![("code", t("G1"))]));
            match field(&made, "id") {
                Value::Text(i) => i.to_string(),
                other => panic!("{other:?}"),
            }
        };
        // The single command is refused ...
        let single = r.refused(
            &ann(),
            "gated",
            "update",
            m(vec![("id", t(&a)), ("note", t("forbidden"))]),
        );
        assert!(single.contains("this module refuses a forbidden note"));
        // ... and so is the same row of a bulk call, with the same words.
        let a2 = {
            let made = r.ok(&ann(), "gated", "create", m(vec![("code", t("G1b"))]));
            match field(&made, "id") {
                Value::Text(i) => i.to_string(),
                other => panic!("{other:?}"),
            }
        };
        let two = |first: &str, second: &str| {
            rows(vec![
                vec![("id", t(&a)), ("note", t(first))],
                vec![("id", t(&a2)), ("note", t(second))],
            ])
        };
        let e = r.refused(
            &ann(),
            "gated",
            "bulk_upsert",
            m(vec![("rows", two("fine", "forbidden"))]),
        );
        assert!(
            e.contains("row 2") && e.contains("this module refuses a forbidden note"),
            "{e}"
        );
        assert!(
            r.stored("gated", &a).get("note").is_none(),
            "nothing was written"
        );
        let out = r.ok(
            &ann(),
            "gated",
            "bulk_upsert",
            m(vec![
                ("mode", t("partial")),
                ("rows", two("fine", "forbidden")),
            ]),
        );
        assert_eq!(texts(&out, "outcomes"), ["updated", "failed"]);
        let msg = match field(field(&out, "errors").list_at(0), "error") {
            Value::Text(m) => m.to_string(),
            other => panic!("{other:?}"),
        };
        assert!(
            msg.contains("this module refuses a forbidden note"),
            "{msg}"
        );
        // The guard of `create` runs on a row that creates.
        let e = r.refused(
            &ann(),
            "gated",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("G2")), ("note", t("nope"))]]),
                ),
            ]),
        );
        assert!(e.contains("this module refuses to create a nope"), "{e}");
        // The guard of `delete` runs on a row of `bulk_delete`.
        let e = r.refused(
            &ann(),
            "gated",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&a)]))]),
        );
        assert!(e.contains("this module never deletes"), "{e}");
        assert_eq!(r.count("gated"), 2, "nothing was created or deleted");
        // A guard that wants a person's approval cannot be answered for a row an agent sends.
        let out = r.ok(
            &ann(),
            "gated",
            "bulk_upsert",
            m(vec![(
                "rows",
                rows(vec![vec![("id", t(&a)), ("note", t("needs approval"))]]),
            )]),
        );
        assert_eq!(texts(&out, "outcomes"), ["updated"]);
        let e = r.refused(
            &bot(),
            "gated",
            "bulk_upsert",
            m(vec![(
                "rows",
                rows(vec![vec![("id", t(&a)), ("note", t("needs approval"))]]),
            )]),
        );
        assert!(e.contains("needs a person's approval"), "{e}");
    });
}

#[test]
fn a_model_whose_single_command_is_wrapped_refuses_the_bulk_command() {
    each_rig(|r| {
        let made = r.ok(&ann(), "wrapped", "create", m(vec![("code", t("W1"))]));
        let id = match field(&made, "id") {
            Value::Text(i) => i.to_string(),
            other => panic!("{other:?}"),
        };
        let e = r.refused(
            &ann(),
            "wrapped",
            "bulk_upsert",
            m(vec![(
                "rows",
                rows(vec![vec![("id", t(&id)), ("note", t("x"))]]),
            )]),
        );
        assert!(
            e.contains("is not available") && e.contains(".update"),
            "{e}"
        );
        assert!(r.stored("wrapped", &id).get("note").is_none());
        // Only the single commands the call would stand in for count: delete is not wrapped.
        let out = r.ok(
            &ann(),
            "wrapped",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&id)]))]),
        );
        assert_eq!(int(&out, "deleted"), 1);
    });
}

#[test]
fn bulk_create_refuses_the_rows_that_create_would_refuse() {
    each_rig(|r| {
        let call = |mode: &str| {
            m(vec![
                ("mode", t(mode)),
                (
                    "rows",
                    rows(vec![
                        vec![("code", t("G1"))],
                        vec![("code", t("G2")), ("note", t("nope"))],
                    ]),
                ),
            ])
        };
        let e = r.refused(&ann(), "gated", "bulk_create", call("all_or_nothing"));
        assert!(e.contains("row 2: this module refuses to create"), "{e}");
        assert_eq!(r.count("gated"), 0);
        let out = r.ok(&ann(), "gated", "bulk_create", call("partial"));
        assert_eq!((int(&out, "created"), r.count("gated")), (1, 1));
        // A `create` that a module wrapped cannot be stood in for: the bulk command is refused.
        let one = |code: &str| m(vec![("rows", rows(vec![vec![("code", t(code))]]))]);
        let e = r.refused(&ann(), "kept", "bulk_create", one("K1"));
        assert!(
            e.contains("is not available") && e.contains("kept.create"),
            "{e}"
        );
        assert_eq!(r.count("kept"), 0);
        // Unless the module wraps `bulk_create` as well, and so answers for its rows.
        let out = r.ok(&ann(), "batched", "bulk_create", one("B1"));
        assert_eq!(int(&out, "created"), 1);
    });
}

#[test]
fn a_service_account_cannot_write_in_bulk_what_needs_a_persons_approval() {
    // D102 Decision 9: nobody can approve for a service, so the single command refuses it, and
    // so does each row of a bulk call.
    each_rig(|r| {
        let service = Principal::service(
            &format!("service:nightly-{}", uuid::Uuid::now_v7().simple()),
            &[U, MGR],
            obop_commands::ServiceLimits {
                bulk_per_minute: 12,
                ..obop_commands::ServiceLimits::default()
            },
        );
        let made = r.ok(&ann(), "gated", "create", m(vec![("code", t("S0"))]));
        let id = match field(&made, "id") {
            Value::Text(i) => i.to_string(),
            other => panic!("{other:?}"),
        };
        let asks = ("note", t("needs approval"));
        for (command, row) in [
            ("bulk_create", vec![("code", t("S1")), asks.clone()]),
            ("bulk_upsert", vec![("id", t(&id)), asks.clone()]),
        ] {
            let e = r.refused(
                &service,
                "gated",
                command,
                m(vec![("rows", rows(vec![row]))]),
            );
            assert!(e.contains("needs a person's approval"), "{command}: {e}");
        }
        assert_eq!(r.count("gated"), 1);
        assert!(r.stored("gated", &id).get("note").is_none());
    });
}

#[test]
fn a_governed_field_moves_only_through_its_actions() {
    each_rig(|r| {
        let made = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                ("rows", rows(vec![vec![("code", t("A"))]])),
            ]),
        );
        let id = id_at(&made, 0);
        assert_eq!(r.stored("item", &id)["state"], "draft");
        // A row may repeat the state, and may not change it.
        let out = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("A")), ("state", t("draft"))]]),
                ),
            ]),
        );
        assert_eq!(texts(&out, "outcomes"), ["unchanged"]);
        let e = r.refused(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("A")), ("state", t("active"))]]),
                ),
            ]),
        );
        assert!(
            e.contains("moves through the model's actions") || e.contains("governed"),
            "{e}"
        );
        assert_eq!(r.stored("item", &id)["state"], "draft");
        // A new record starts as the first option, and cannot start anywhere else.
        let e = r.refused(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("N")), ("state", t("active"))]]),
                ),
            ]),
        );
        assert!(e.contains("starts as"), "{e}");
        assert_eq!(r.count("item"), 1);
        // The action itself still moves it, and a row then repeats the new state.
        r.ok(&ann(), "item", "activate", m(vec![("id", t(&id))]));
        let out = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![
                        ("code", t("A")),
                        ("state", t("active")),
                        ("note", t("n")),
                    ]]),
                ),
            ]),
        );
        assert_eq!(texts(&out, "outcomes"), ["updated"]);
    });
}

#[test]
fn an_agent_cannot_tell_a_masked_value_from_the_counts() {
    each_rig(|r| {
        r.track("item");
        let made = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("A")), ("phone", t("070-111"))]]),
                ),
            ]),
        );
        let id = id_at(&made, 0);
        let entries = r.history("item", &id).len();
        let guess = |phone: &str| {
            r.ok(
                &bot(),
                "item",
                "bulk_upsert",
                m(vec![
                    ("key", by_code()),
                    (
                        "rows",
                        rows(vec![vec![("code", t("A")), ("phone", t(phone))]]),
                    ),
                ]),
            )
        };
        // The right guess and a wrong one are answered alike.
        let right = guess("070-111");
        assert_eq!(
            (int(&right, "updated"), int(&right, "unchanged")),
            (1, 0),
            "{right:?}"
        );
        assert_eq!(
            r.history("item", &id).len(),
            entries,
            "the right guess wrote nothing"
        );
        let wrong = guess("070-999");
        assert_eq!(
            (int(&wrong, "updated"), int(&wrong, "unchanged")),
            (1, 0),
            "{wrong:?}"
        );
        assert_eq!(r.history("item", &id).len(), entries + 1);
        // A person is told what is true.
        let person = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("A")), ("phone", t("070-999"))]]),
                ),
            ]),
        );
        assert_eq!(int(&person, "unchanged"), 1);
        // An agent cannot name a record by a field it is shown masked.
        let e = r.refused(
            &bot(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", Value::List(vec![t("badge")])),
                ("rows", rows(vec![vec![("badge", t("B-1"))]])),
            ]),
        );
        assert!(e.contains("shown to agents masked"), "{e}");
        // A person may.
        let out = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", Value::List(vec![t("badge")])),
                (
                    "rows",
                    rows(vec![vec![("badge", t("B-1")), ("code", t("B"))]]),
                ),
            ]),
        );
        assert_eq!(texts(&out, "outcomes"), ["created"]);
    });
}

#[test]
fn bulk_delete_deletes_by_id_and_by_key_and_counts_missing_rows() {
    each_rig(|r| {
        let (a, b, c) = (r.item("A"), r.item("B"), r.item("C"));
        let unknown = uuid::Uuid::now_v7().to_string();
        let out = r.ok(
            &ann(),
            "item",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&a), t(&unknown), t(&b)]))]),
        );
        assert_eq!(
            (
                int(&out, "deleted"),
                int(&out, "missing"),
                int(&out, "failed")
            ),
            (2, 1, 0),
            "{out:?}"
        );
        assert_eq!(texts(&out, "outcomes"), ["deleted", "missing", "deleted"]);
        assert_eq!(
            texts(&out, "ids"),
            [a.clone(), "null".to_string(), b.clone()]
        );
        assert_eq!(r.count("item"), 1);
        // Again: nothing is left of them, which is not an error.
        let out = r.ok(
            &ann(),
            "item",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&a), t(&b)]))]),
        );
        assert_eq!((int(&out, "deleted"), int(&out, "missing")), (0, 2));
        // By key.
        let out = r.ok(
            &ann(),
            "item",
            "bulk_delete",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("C"))], vec![("code", t("nope"))]]),
                ),
            ]),
        );
        assert_eq!(texts(&out, "outcomes"), ["deleted", "missing"]);
        assert_eq!(texts(&out, "ids")[0], c);
        assert_eq!(r.count("item"), 0);
        // A row of a key holds the key and nothing else; ids go with key id; one of the two.
        let e = r.refused(
            &ann(),
            "item",
            "bulk_delete",
            m(vec![
                ("key", by_code()),
                ("rows", rows(vec![vec![("code", t("C")), ("note", t("x"))]])),
            ]),
        );
        assert!(e.contains("holds the key"), "{e}");
        let e = r.refused(
            &ann(),
            "item",
            "bulk_delete",
            m(vec![("key", by_code()), ("ids", Value::List(vec![t(&a)]))]),
        );
        assert!(e.contains("ids go with key id"), "{e}");
        let e = r.refused(&ann(), "item", "bulk_delete", m(vec![]));
        assert!(e.contains("give ids"), "{e}");
        // One audit entry for each record deleted, and none for a record that was not there.
        let deleted: Vec<_> = r
            .events()
            .into_iter()
            .filter(|(k, _)| k == "record_bulk_deleted")
            .collect();
        assert_eq!(deleted.len(), 3);
    });
}

#[test]
fn bulk_delete_refuses_a_record_that_is_referred_to_or_numbered_without_gaps() {
    each_rig(|r| {
        let (a, b) = (r.item("A"), r.item("B"));
        r.ok(
            &ann(),
            "part",
            "create",
            m(vec![("item_id", t(&a)), ("label", t("p"))]),
        );
        let ticket = r.ok(&ann(), "ticket", "create", m(vec![("subject", t("s"))]));
        let tid = match field(&ticket, "id") {
            Value::Text(i) => i.to_string(),
            other => panic!("{other:?}"),
        };
        let e = r.refused(
            &ann(),
            "item",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&b), t(&a)]))]),
        );
        assert!(
            e.contains("row 2") && e.contains("still referenced by"),
            "{e}"
        );
        assert_eq!(r.count("item"), 2, "nothing was deleted");
        let out = r.ok(
            &ann(),
            "item",
            "bulk_delete",
            m(vec![
                ("mode", t("partial")),
                ("ids", Value::List(vec![t(&b), t(&a)])),
            ]),
        );
        assert_eq!(texts(&out, "outcomes"), ["deleted", "failed"]);
        assert_eq!(r.count("item"), 1);
        let e = r.refused(
            &ann(),
            "ticket",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&tid)]))]),
        );
        assert!(e.contains("gapless number"), "{e}");
        assert_eq!(r.count("ticket"), 1);
    });
}

#[test]
fn bulk_delete_checks_the_stored_referrers_so_a_tree_goes_leaves_first() {
    each_rig(|r| {
        let id = |v: Value| match field(&v, "id") {
            Value::Text(i) => i.to_string(),
            other => panic!("{other:?}"),
        };
        let root = id(r.ok(&ann(), "node", "create", m(vec![("name", t("root"))])));
        let leaf = id(r.ok(
            &ann(),
            "node",
            "create",
            m(vec![("name", t("leaf")), ("parent_id", t(&root))]),
        ));
        // A parent and its child in one call: the parent is still referred to by the stored child,
        // so the call is refused and nothing is deleted (D103 Decision 4).
        let e = r.refused(
            &ann(),
            "node",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&leaf), t(&root)]))]),
        );
        assert!(e.contains("still referenced by"), "{e}");
        assert_eq!(r.count("node"), 2);
        // The leaves first, then the root.
        r.ok(
            &ann(),
            "node",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&leaf)]))]),
        );
        let out = r.ok(
            &ann(),
            "node",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&root)]))]),
        );
        assert_eq!(int(&out, "deleted"), 1);
        assert_eq!(r.count("node"), 0);
    });
}

#[test]
fn an_agent_only_proposes_bulk_delete() {
    each_rig(|r| {
        let a = r.item("A");
        let input = m(vec![("ids", Value::List(vec![t(&a)]))]);
        let plan = match r.call(&bot(), "item", "bulk_delete", input) {
            Err(CallError::ApprovalRequired { plan_id }) => plan_id,
            other => panic!("{other:?}"),
        };
        assert_eq!(r.count("item"), 1);
        let done =
            r.d.approve(&mia(), &mut Vault::new(), &plan)
                .unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(int(&done.value, "deleted"), 1);
        assert_eq!(r.count("item"), 0);
        // An upsert is not held back for an agent that holds the group.
        let out = r.ok(
            &bot(),
            "item",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                ("rows", rows(vec![vec![("code", t("Z"))]])),
            ]),
        );
        assert_eq!(texts(&out, "outcomes"), ["created"]);
    });
}

#[test]
fn a_person_sees_what_a_proposed_bulk_delete_deletes_and_is_asked_once_more() {
    each_rig(|r| {
        // The inbox's own commands (`plan.get`), as a server registers them.
        r.d.register_plans(&obop_registry::Module {
            id: format!("{}p", r.p),
            models: vec![obop_commands::plans::model_def()],
            ..obop_registry::Module::default()
        });
        let a = r.item("A");
        let b = r.item("B");
        let plan = match r.call(
            &bot(),
            "item",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&a), t(&b), t("gone")]))]),
        ) {
            Err(CallError::ApprovalRequired { plan_id }) => plan_id,
            other => panic!("{other:?}"),
        };
        let view =
            r.d.call(
                Surface::Rest,
                &mia(),
                &mut Vault::new(),
                "plan.get",
                &m(vec![("id", t(&plan))]),
            )
            .unwrap_or_else(|e| panic!("{e:?}"))
            .value
            .to_json();
        // A delete of many records is a delete: its own kind, and the screen asks once more.
        assert_eq!(view["kind"], "bulk_delete", "{view}");
        assert_eq!(view["destructive"], true, "{view}");
        assert_eq!(view["rows_total"], 3, "{view}");
        let got = view["rows"].as_array().unwrap_or_else(|| panic!("{view}"));
        assert_eq!(got.len(), 3, "{view}");
        // The records that go, as the person reads them now: the code is the value `from`.
        let code_of = |row: &serde_json::Value| {
            row.as_array()
                .and_then(|cells| cells.iter().find(|c| c["field"] == "code"))
                .map(|c| (c["from"].clone(), c["to"].clone()))
        };
        assert_eq!(
            code_of(&got[0]),
            Some((serde_json::json!("A"), serde_json::Value::Null))
        );
        assert_eq!(
            code_of(&got[1]),
            Some((serde_json::json!("B"), serde_json::Value::Null))
        );
        // An id that names no record shows nothing.
        assert!(got[2].is_null(), "{view}");
        // A row named by its key shows the key it gives; the plan's generic field list is empty.
        let plan = match r.call(
            &bot(),
            "item",
            "bulk_delete",
            m(vec![
                ("key", by_code()),
                ("rows", rows(vec![vec![("code", t("A"))]])),
            ]),
        ) {
            Err(CallError::ApprovalRequired { plan_id }) => plan_id,
            other => panic!("{other:?}"),
        };
        let view =
            r.d.call(
                Surface::Rest,
                &mia(),
                &mut Vault::new(),
                "plan.get",
                &m(vec![("id", t(&plan))]),
            )
            .unwrap()
            .value
            .to_json();
        assert_eq!(view["rows_total"], 1, "{view}");
        assert_eq!(
            code_of(&view["rows"][0]),
            Some((serde_json::json!("A"), serde_json::Value::Null))
        );
        assert_eq!(view["changes"], serde_json::json!([]), "{view}");
    });
}

#[test]
fn an_approved_bulk_delete_names_the_approver_in_its_history() {
    each_rig(|r| {
        r.track("item");
        let a = r.item("A");
        let single = r.item("S");
        // The single delete, approved the same way, is the reference.
        let plan = match r.call(&bot(), "item", "delete", m(vec![("id", t(&single))])) {
            Err(CallError::ApprovalRequired { plan_id }) => plan_id,
            other => panic!("{other:?}"),
        };
        r.d.approve(&mia(), &mut Vault::new(), &plan).unwrap();
        let plan = match r.call(
            &bot(),
            "item",
            "bulk_delete",
            m(vec![("ids", Value::List(vec![t(&a)]))]),
        ) {
            Err(CallError::ApprovalRequired { plan_id }) => plan_id,
            other => panic!("{other:?}"),
        };
        r.d.approve(&mia(), &mut Vault::new(), &plan).unwrap();
        let last = |id: &str| {
            let rows = r.history("item", id);
            rows.into_iter()
                .find(|c| c.op == "delete")
                .unwrap_or_else(|| panic!("no delete entry for {id}"))
        };
        let (bulk, one) = (last(&a), last(&single));
        assert_eq!(
            one.via.get("approver"),
            Some(&serde_json::json!("mia")),
            "{:?}",
            one.via
        );
        assert_eq!(
            bulk.via.get("approver"),
            Some(&serde_json::json!("mia")),
            "{:?}",
            bulk.via
        );
        assert_eq!(bulk.via.get("agent"), one.via.get("agent"));
        assert_eq!(bulk.via.get("surface"), one.via.get("surface"));
        assert!(bulk.batch_id.is_some());
    });
}

#[test]
fn a_masked_value_of_a_fixed_record_is_refused_right_or_wrong() {
    each_rig(|r| {
        let made = r.ok(
            &ann(),
            "locked",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("A")), ("phone", t("070-111"))]]),
                ),
            ]),
        );
        let id = id_at(&made, 0);
        let guess = |phone: &str| {
            r.call(
                &bot(),
                "locked",
                "bulk_upsert",
                m(vec![
                    ("key", by_code()),
                    (
                        "rows",
                        rows(vec![vec![("code", t("A")), ("phone", t(phone))]]),
                    ),
                ]),
            )
        };
        // The agent is told the same whether or not it guessed right: both are refused.
        let right = guess("070-111");
        let wrong = guess("070-999");
        let text = |x: Result<Response, CallError>| match x {
            Err(CallError::Handler(e)) => e,
            Ok(v) => panic!("an agent got through a fixed record: {:?}", v.value),
            Err(other) => panic!("{other:?}"),
        };
        let (right, wrong) = (text(right), text(wrong));
        assert_eq!(right, wrong, "the refusal tells a right guess from a wrong");
        assert_eq!(r.stored("locked", &id)["phone"], "070-111");
        // A person who sends the stored value changes nothing and is told so; the mutable note
        // moves.
        let same = r.ok(
            &ann(),
            "locked",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("A")), ("phone", t("070-111"))]]),
                ),
            ]),
        );
        assert_eq!(int(&same, "unchanged"), 1);
        let noted = r.ok(
            &ann(),
            "locked",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                ("rows", rows(vec![vec![("code", t("A")), ("note", t("n"))]])),
            ]),
        );
        assert_eq!(int(&noted, "updated"), 1);
    });
}

#[test]
fn a_masked_value_of_a_fixed_record_sent_as_csv_is_refused_right_or_wrong() {
    // As above, with the rows in `csv`: a cell is a value in clear as much as a row field is.
    each_rig(|r| {
        let made = r.ok(
            &ann(),
            "locked",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "rows",
                    rows(vec![vec![("code", t("A")), ("phone", t("070-111"))]]),
                ),
            ]),
        );
        let id = id_at(&made, 0);
        let guess = |phone: &str| {
            r.call(
                &bot(),
                "locked",
                "bulk_upsert",
                m(vec![
                    ("key", by_code()),
                    (
                        "csv",
                        t(&format!(
                            "code,phone
A,{phone}
"
                        )),
                    ),
                ]),
            )
        };
        let right = guess("070-111");
        let wrong = guess("070-999");
        let text = |x: Result<Response, CallError>| match x {
            Err(CallError::Handler(e)) => e,
            Ok(v) => panic!("an agent got through a fixed record: {:?}", v.value),
            Err(other) => panic!("{other:?}"),
        };
        let (right, wrong) = (text(right), text(wrong));
        assert_eq!(
            right, wrong,
            "the refusal tells a right csv guess from a wrong"
        );
        assert_eq!(r.stored("locked", &id)["phone"], "070-111");
        // An empty cell of the masked column sets nothing: the mutable note still moves.
        let noted = r.ok(
            &bot(),
            "locked",
            "bulk_upsert",
            m(vec![
                ("key", by_code()),
                (
                    "csv",
                    t("code,phone,note
A,,n
"),
                ),
            ]),
        );
        assert_eq!(int(&noted, "updated"), 1);
        assert_eq!(r.stored("locked", &id)["phone"], "070-111");
    });
}

#[test]
fn more_than_a_thousand_rows_are_refused() {
    each_rig(|r| {
        let many = |n: usize| {
            Value::List(
                (0..n)
                    .map(|i| m(vec![("code", t(&format!("C{i:04}")))]))
                    .collect(),
            )
        };
        let e = r.refused(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![("key", by_code()), ("rows", many(1001))]),
        );
        assert!(e.contains("at most 1000"), "{e}");
        let ids = Value::List((0..1001).map(|i| t(&format!("id{i}"))).collect());
        let e = r.refused(&ann(), "item", "bulk_delete", m(vec![("ids", ids)]));
        assert!(e.contains("at most 1000"), "{e}");
        assert_eq!(r.count("item"), 0);
        // The cap is met exactly: 1000 rows in one transaction, one audit entry each.
        let out = r.ok(
            &ann(),
            "item",
            "bulk_upsert",
            m(vec![("key", by_code()), ("rows", many(1000))]),
        );
        assert_eq!(int(&out, "created"), 1000);
        assert_eq!((r.count("item"), r.events().len()), (1000, 1000));
        let ids = Value::List(texts(&out, "ids").iter().map(|i| t(i)).collect());
        let out = r.ok(&ann(), "item", "bulk_delete", m(vec![("ids", ids)]));
        assert_eq!(int(&out, "deleted"), 1000);
        assert_eq!(r.count("item"), 0);
    });
}

#[test]
fn a_commit_that_fails_leaves_no_row_no_history_and_no_audit_entry() {
    use obop_storage::testing::Flaky;
    let flaky = Flaky::new(obop_storage::open("memory:").unwrap());
    let backend = obop_storage::guarded(flaky.clone());
    let store = Store::over(backend);
    let r = rig_for(store);
    r.track("item");
    let first = r.ok(
        &ann(),
        "item",
        "bulk_upsert",
        m(vec![
            ("key", by_code()),
            ("rows", rows(vec![vec![("code", t("A")), ("note", t("1"))]])),
        ]),
    );
    let id = id_at(&first, 0);
    let events = r.events().len();
    flaky.refuse_applies(1);
    let call = m(vec![
        ("key", by_code()),
        ("idempotency_key", t("k")),
        (
            "rows",
            rows(vec![
                vec![("code", t("A")), ("note", t("2"))],
                vec![("code", t("B"))],
            ]),
        ),
    ]);
    let e = match r.call(&ann(), "item", "bulk_upsert", call.clone()) {
        Err(e) => format!("{e:?}"),
        Ok(v) => panic!("{v:?}"),
    };
    assert!(!e.is_empty());
    assert_eq!(r.count("item"), 1, "no row");
    assert_eq!(r.stored("item", &id)["note"], "1", "no change");
    assert_eq!(r.history("item", &id).len(), 1, "no history entry");
    assert_eq!(r.events().len(), events, "no audit entry");
    // Nor was the answer kept: the same call with the same key runs.
    let again = r.ok(&ann(), "item", "bulk_upsert", call);
    assert_eq!(field(&again, "replayed"), &Value::Bool(false));
    assert_eq!(texts(&again, "outcomes"), ["updated", "created"]);
}

#[test]
fn the_rate_limit_is_shared_with_bulk_create() {
    let r = rig_for(Store::open("memory:").unwrap());
    let who = Principal::user(&format!("limit-{}", uuid::Uuid::now_v7().simple()), &[U]);
    let mut refused = None;
    for i in 0..14 {
        let (c, input) = if i % 2 == 0 {
            (
                "bulk_create",
                m(vec![(
                    "rows",
                    rows(vec![vec![("code", t(&format!("c{i}")))]]),
                )]),
            )
        } else {
            (
                "bulk_upsert",
                m(vec![
                    ("key", by_code()),
                    ("rows", rows(vec![vec![("code", t(&format!("c{i}")))]])),
                ]),
            )
        };
        match r.call(&who, "item", c, input) {
            Ok(_) => assert!(refused.is_none(), "answered after a refusal"),
            Err(CallError::Handler(m)) => {
                refused.get_or_insert((i, m));
            }
            Err(other) => panic!("{other:?}"),
        }
    }
    let (at, why) = refused.expect("the limit was not reached");
    assert_eq!(
        at, 12,
        "the thirteenth call is the first one over 12 a minute"
    );
    assert!(why.contains("rate_limited"), "{why}");
}

#[test]
fn a_service_accounts_own_bulk_limit_holds_for_the_new_commands() {
    // D102: a service account has its own number of bulk calls a minute, and 0 allows none. The
    // count is the one of bulk_create, shared by bulk_upsert.
    let r = rig_for(Store::open("memory:").unwrap());
    let service = |name: &str, bulk_per_minute: u32| {
        Principal::service(
            &format!("service:{name}-{}", uuid::Uuid::now_v7().simple()),
            &[U, MGR],
            obop_commands::ServiceLimits {
                bulk_per_minute,
                ..obop_commands::ServiceLimits::default()
            },
        )
    };
    let upsert = |i: usize| {
        m(vec![
            ("key", by_code()),
            ("rows", rows(vec![vec![("code", t(&format!("s{i}")))]])),
        ])
    };
    let refusal = |x: Result<Response, CallError>| match x {
        Err(CallError::Handler(e)) => e,
        Ok(v) => panic!("over the limit and answered: {:?}", v.value),
        Err(other) => panic!("{other:?}"),
    };
    let none = service("none", 0);
    let e = refusal(r.call(&none, "item", "bulk_upsert", upsert(0)));
    assert!(e.contains("rate_limited"), "{e}");
    assert_eq!(r.count("item"), 0);
    // A limit of one: one bulk call of any kind, then the next is refused.
    let one = service("one", 1);
    r.ok(
        &one,
        "item",
        "bulk_create",
        m(vec![("rows", rows(vec![vec![("code", t("s1"))]]))]),
    );
    let e = refusal(r.call(&one, "item", "bulk_upsert", upsert(2)));
    assert!(e.contains("rate_limited"), "{e}");
    assert_eq!(r.count("item"), 1);
    // bulk_delete needs a person's approval for a caller who is not a person, as delete does,
    // and nobody can approve for a service: it is refused outright (D102 Decision 9).
    let a = r.item("A");
    let ids = m(vec![("ids", Value::List(vec![t(&a)]))]);
    match r.call(&service("del", 12), "item", "bulk_delete", ids) {
        Err(CallError::Forbidden(_)) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(r.count("item"), 2);
}
