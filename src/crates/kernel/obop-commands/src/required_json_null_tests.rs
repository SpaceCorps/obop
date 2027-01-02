//! A JSON null in a required field of the kind `json` (D104 Decision 2, OR-47 (a) and the owner's
//! ruling of 2026-12-04, "Accept it"): the null is a value of its own, as PostgreSQL's `jsonb`
//! `'null'` is one for a NOT NULL column, so a required `json` field holds it. An absent key is
//! still missing, and in a field of every other kind a null is the one empty value, so a required
//! field there still refuses it.
//!
//! Every test runs on the memory and SQLite stores, in the document layout and in the typed
//! layout, and on PostgreSQL in both layouts when `OBOP_TEST_POSTGRES_URL` is set (a scratch
//! database of each rig's own).
//!
//! Named tests: `a_required_json_field_holds_a_json_null_on_every_store_and_layout` (create,
//! update, bulk create, import, restore), `an_absent_required_json_key_is_still_refused`,
//! `a_required_field_of_any_other_kind_still_refuses_null`,
//! `a_json_null_reads_alike_on_the_evaluator_and_the_statement` (the differential test),
//! `a_json_field_is_refused_by_filters_orders_groups_and_rules_everywhere`,
//! `a_required_json_null_round_trips_through_the_swap_and_the_way_back`.

use crate::pushdown::{self, Mode, Strategy, TextRules};
use crate::{
    ADMIN_GROUP, CallError, Dispatcher, Principal, Store, Surface, Value, Vault, import_map,
};
use obop_registry::{CommandDef, FieldDef as F, FieldKind, ModelDef, Module, intern};
use obop_storage::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
use obop_storage::{Fields, LayoutDirection, SwapOptions};
use obop_types::DataClass;
use serde_json::{Value as J, json};
use std::sync::Arc;

const U: &str = "rj.user";

fn f(name: &'static str) -> F {
    F::new(name, "d", DataClass::None, false, U)
}

fn t(s: &str) -> Value {
    Value::text(s)
}

fn m(pairs: Vec<(&str, Value)>) -> Value {
    Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn j(v: J) -> Value {
    Value::from_json(&v)
}

fn text_of(e: &CallError) -> String {
    match e {
        CallError::Handler(m) => m.clone(),
        other => format!("{other:?}"),
    }
}

fn field<'a>(v: &'a Value, k: &str) -> &'a Value {
    match v {
        Value::Map(m) => m.get(k).unwrap_or(&Value::Null),
        _ => &Value::Null,
    }
}

fn has_key(v: &Value, k: &str) -> bool {
    matches!(v, Value::Map(m) if m.contains_key(k))
}

fn ids(v: &Value) -> Vec<String> {
    match field(v, "rows") {
        Value::List(rows) => rows
            .iter()
            .map(|r| match field(r, "id") {
                Value::Text(s) => s.clone(),
                other => panic!("a row without an id: {other:?}"),
            })
            .collect(),
        other => panic!("no rows: {other:?}"),
    }
}

/// The model `<p>_doc`: a required text, a required `json` field, an optional one and a state
/// that an action moves. `typed`: in a table of its own, with a text key (so the same records convert both ways).
fn module(p: &str, typed: bool) -> Module {
    let mut doc = ModelDef {
        name: intern(&format!("{p}_doc")),
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![
            f("code").required(),
            f("meta").kind(FieldKind::Json).required(),
            f("loose").kind(FieldKind::Json),
            f("state").select(&["draft", "active"]),
        ],
        commands: vec![CommandDef::new("activate", "Activate", U).transition(
            "state",
            Some("draft"),
            "active",
        )],
        ext: Default::default(),
    };
    if typed {
        doc.ext.typed = Some(obop_registry::TypedDecl(Arc::new(doc_spec(doc.name))));
    }
    // One required field of every other kind that can be required, and a target for the ref.
    let kinds = ModelDef {
        name: intern(&format!("{p}_kinds")),
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![
            f("text").required(),
            f("longtext").kind(FieldKind::LongText).required(),
            f("num").kind(FieldKind::Number).required(),
            f("money").kind(FieldKind::Money).required(),
            f("flag").kind(FieldKind::Bool).required(),
            f("day").kind(FieldKind::Date).required(),
            f("at").datetime().required(),
            f("dec").decimal(10, 2).required(),
            f("num_any").kind(FieldKind::Numeric).required(),
            f("pick").select(&["a", "b"]).required(),
            f("link").reference(&format!("{p}_target")).required(),
            f("tags").kind(FieldKind::TextList).required(),
        ],
        commands: vec![],
        ext: Default::default(),
    };
    let target = ModelDef {
        name: intern(&format!("{p}_target")),
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![f("label")],
        commands: vec![],
        ext: Default::default(),
    };
    Module {
        id: p.to_string(),
        name: "Required json null".into(),
        models: vec![doc, kinds, target],
        ..Module::default()
    }
}

fn doc_spec(model: &str) -> TypedSpec {
    let mut code = TypedField::new("code", PgType::Text);
    code.not_null = true;
    let mut meta = TypedField::new("meta", PgType::Jsonb);
    meta.not_null = true;
    TypedSpec::new(
        model,
        IdType::Text,
        IdDefault::None,
        vec![
            code,
            meta,
            TypedField::new("loose", PgType::Jsonb),
            TypedField::new("state", PgType::Text),
        ],
        vec![],
    )
    .unwrap()
}

struct Rig {
    /// Which store and layout, for a message.
    name: String,
    d: Arc<Dispatcher>,
    p: String,
    store: Store,
    who: Principal,
    db: Option<obop_storage::testing::TestDb>,
}

impl Rig {
    fn new(
        name: &str,
        store: Store,
        db: Option<obop_storage::testing::TestDb>,
        typed: bool,
    ) -> Rig {
        let p = format!("rj{}", &uuid::Uuid::now_v7().simple().to_string()[22..]);
        Rig::with_prefix(&p, name, store, db, typed)
    }

    fn with_prefix(
        p: &str,
        name: &str,
        store: Store,
        db: Option<obop_storage::testing::TestDb>,
        typed: bool,
    ) -> Rig {
        let p = p.to_string();
        let d = Arc::new(Dispatcher::new());
        let m = module(&p, typed);
        let v = obop_registry::check_module(&m);
        assert!(v.is_empty(), "{v:?}");
        d.register_crud(&m, &store);
        for mo in &m.models {
            for c in &mo.commands {
                d.register_transition(&m, mo.name, c.name, &store);
            }
        }
        let admin = Module {
            id: format!("{p}_admin"),
            name: "Admin".into(),
            models: vec![import_map::model_def()],
            ..Module::default()
        };
        d.register_import_map(&admin, &store);
        d.query_pushdown().set_strict(true);
        d.query_pushdown().set_text_rules(TextRules::Obop);
        let on_pg = db.is_some();
        d.query_pushdown()
            .set_mode(if on_pg { Mode::On } else { Mode::Off });
        d.query_pushdown().set_paging(on_pg);
        // The bulk rate limit counts per person: every rig is its own person.
        let who = Principal::user(&format!("root{p}"), &[U, ADMIN_GROUP]);
        Rig {
            name: format!("{name}{}", if typed { ", typed" } else { ", documents" }),
            d,
            p,
            store,
            who,
            db,
        }
    }

    fn model(&self, s: &str) -> String {
        format!("{}_{s}", self.p)
    }

    fn call(&self, model: &str, cmd: &str, input: Value) -> Result<Value, String> {
        self.d
            .call(
                Surface::Rest,
                &self.who,
                &mut Vault::new(),
                &format!("{}.{cmd}", self.model(model)),
                &input,
            )
            .map(|r| r.value)
            .map_err(|e| text_of(&e))
    }

    fn create(&self, input: Vec<(&str, Value)>) -> Result<String, String> {
        match field(&self.call("doc", "create", m(input))?, "id") {
            Value::Text(s) => Ok(s.clone()),
            other => panic!("{}: no id: {other:?}", self.name),
        }
    }

    fn update(&self, id: &str, mut input: Vec<(&str, Value)>) -> Result<Value, String> {
        input.push(("id", t(id)));
        self.call("doc", "update", m(input))
    }

    fn stored(&self, id: &str) -> Fields {
        self.store
            .backend()
            .get(&self.model("doc"), id)
            .unwrap()
            .unwrap_or_else(|| panic!("{}: no record {id}", self.name))
    }

    fn count(&self) -> usize {
        self.store.backend().list(&self.model("doc")).unwrap().len()
    }
}

/// A rig of every store and layout this run can have.
fn rigs() -> Vec<Rig> {
    let mut v = Vec::new();
    for typed in [false, true] {
        v.push(Rig::new(
            "memory",
            Store::open("memory:").unwrap(),
            None,
            typed,
        ));
        v.push(Rig::new(
            "sqlite",
            Store::open("sqlite::memory:").unwrap(),
            None,
            typed,
        ));
        // A scratch database of the rig's own, dropped afterwards.
        if let Some(db) = obop_storage::testing::TestDb::new() {
            let store = Store::open(db.url()).unwrap();
            v.push(Rig::new("postgresql", store, Some(db), typed));
        }
    }
    v
}

#[test]
fn the_postgres_leg_runs_when_it_is_configured() {
    let configured = std::env::var("OBOP_TEST_POSTGRES_URL").is_ok();
    assert_eq!(obop_storage::testing::TestDb::new().is_some(), configured);
}

/// Create, update, bulk create, bulk upsert, import (a bulk create with a source) and restore all
/// hold a JSON null in a required `json` field, and every store and layout reads it back as a
/// JSON null, apart from an absent key.
#[test]
fn a_required_json_field_holds_a_json_null_on_every_store_and_layout() {
    for r in rigs() {
        let n = &r.name;
        // Create: a JSON null is a value.
        let a = r
            .create(vec![("code", t("a")), ("meta", Value::Null)])
            .unwrap_or_else(|e| panic!("{n}: {e}"));
        let stored = r.stored(&a);
        assert_eq!(stored.get("meta"), Some(&J::Null), "{n}: the key is kept");
        let shown = r.call("doc", "get", m(vec![("id", t(&a))])).unwrap();
        assert!(
            has_key(&shown, "meta"),
            "{n}: get answers the key: {shown:?}"
        );
        assert_eq!(field(&shown, "meta"), &Value::Null, "{n}");
        // The optional field a create leaves out stays absent: null and absent are apart.
        assert!(!stored.contains_key("loose"), "{n}");
        assert!(!has_key(&shown, "loose") || field(&shown, "loose") == &Value::Null);
        // Create with a real value, and with a value that holds a null inside.
        let b = r
            .create(vec![("code", t("b")), ("meta", j(json!({"k": [1, null]})))])
            .unwrap();
        assert_eq!(r.stored(&b)["meta"], json!({"k": [1, null]}), "{n}");
        // Update: a real value to JSON null, and back; the required rule holds both.
        r.update(&b, vec![("meta", Value::Null)])
            .unwrap_or_else(|e| panic!("{n}: {e}"));
        assert_eq!(
            r.stored(&b).get("meta"),
            Some(&J::Null),
            "{n}: update to null"
        );
        r.update(&b, vec![("code", t("bb"))]).unwrap();
        assert_eq!(
            r.stored(&b).get("meta"),
            Some(&J::Null),
            "{n}: an update that leaves the key out keeps the null"
        );
        r.update(&b, vec![("meta", j(json!({"a": 1})))]).unwrap();
        assert_eq!(r.stored(&b)["meta"], json!({"a": 1}), "{n}");
        r.update(&b, vec![("meta", Value::Null)]).unwrap();
        // A null in the optional field is a value too, and apart from an absent key.
        r.update(&a, vec![("loose", Value::Null)]).unwrap();
        assert_eq!(r.stored(&a).get("loose"), Some(&J::Null), "{n}");

        // Bulk create: the null row is accepted, a row without the key is refused with the
        // message of an absent key.
        let out = r
            .call(
                "doc",
                "bulk_create",
                m(vec![(
                    "rows",
                    Value::List(vec![
                        m(vec![("code", t("c")), ("meta", Value::Null)]),
                        m(vec![("code", t("d")), ("meta", j(json!(7)))]),
                    ]),
                )]),
            )
            .unwrap_or_else(|e| panic!("{n}: {e}"));
        assert_eq!(field(&out, "created"), &Value::Int(2), "{n}: {out:?}");
        let e = r
            .call(
                "doc",
                "bulk_create",
                m(vec![("rows", Value::List(vec![m(vec![("code", t("e"))])]))]),
            )
            .unwrap_err();
        assert!(
            e.contains("doc.meta is required") && !e.contains("cannot be null"),
            "{n}: {e}"
        );
        // A CSV cell holds JSON text: `null` is the JSON null, an empty cell is nothing.
        let out = r
            .call(
                "doc",
                "bulk_create",
                m(vec![(
                    "csv",
                    t("code,meta\ncsv1,null\ncsv2,\"{\"\"x\"\": null}\"\n"),
                )]),
            )
            .unwrap_or_else(|e| panic!("{n}: {e}"));
        assert_eq!(field(&out, "created"), &Value::Int(2), "{n}: {out:?}");
        let e = r
            .call(
                "doc",
                "bulk_create",
                m(vec![("csv", t("code,meta\ncsv3,\n"))]),
            )
            .unwrap_err();
        assert!(
            e.contains("doc.meta is required") && !e.contains("cannot be null"),
            "{n}: {e}"
        );

        // Import: a bulk create with a source key.
        let out = r
            .call(
                "doc",
                "bulk_create",
                m(vec![
                    (
                        "rows",
                        Value::List(vec![
                            m(vec![("code", t("i1")), ("meta", Value::Null)]),
                            m(vec![("code", t("i2")), ("meta", j(json!({"v": 1})))]),
                        ]),
                    ),
                    (
                        "source",
                        m(vec![
                            ("system", t("legacy")),
                            ("table", t("docs")),
                            ("ids", Value::List(vec![t("S-1"), t("S-2")])),
                        ]),
                    ),
                ]),
            )
            .unwrap_or_else(|e| panic!("{n}: {e}"));
        assert_eq!(field(&out, "created"), &Value::Int(2), "{n}: {out:?}");

        // Bulk upsert by id: an update to null passes, and a row without the key keeps it.
        let out = r
            .call(
                "doc",
                "bulk_upsert",
                m(vec![(
                    "rows",
                    Value::List(vec![
                        m(vec![("id", t(&b)), ("meta", j(json!({"u": 1})))]),
                        m(vec![("id", t(&a)), ("meta", Value::Null)]),
                    ]),
                )]),
            )
            .unwrap_or_else(|e| panic!("{n}: {e}"));
        assert_eq!(field(&out, "updated"), &Value::Int(1), "{n}: {out:?}");
        assert_eq!(field(&out, "unchanged"), &Value::Int(1), "{n}: {out:?}");

        // An action reads the required rule too: a null `meta` is set, an absent one is not.
        r.update(&a, vec![("state", t("draft"))]).unwrap();
        r.call("doc", "activate", m(vec![("id", t(&a))]))
            .unwrap_or_else(|e| panic!("{n}: {e}"));
        assert_eq!(r.stored(&a)["state"], "active", "{n}");
        // A record that has no `meta` at all (written straight to the store, as an old record
        // is) is still refused by the action. A typed layout refuses to hold such a record.
        let bare = r.model("doc");
        let mut doc = Fields::new();
        doc.insert("code".into(), json!("bare"));
        doc.insert("state".into(), json!("draft"));
        match r.store.backend().insert(&bare, "9", &doc) {
            Ok(()) => {
                assert!(
                    !n.ends_with("typed"),
                    "{n}: a typed layout held a record with no meta"
                );
                let e = r
                    .call("doc", "activate", m(vec![("id", t("9"))]))
                    .unwrap_err();
                assert!(
                    e.contains("doc.meta is required and must be set before state can change"),
                    "{n}: {e}"
                );
                r.store.backend().delete(&bare, "9").unwrap();
            }
            Err(_) => assert!(n.ends_with("typed"), "{n}"),
        }

        // Restore: the records of this store, exported and imported into a clean store of the
        // same kind and layout, are the same records, and every JSON null is still there.
        let mut before = Vec::new();
        r.store
            .backend()
            .export(100, &mut |rows| {
                before.extend(
                    rows.iter()
                        .filter(|(mo, _, _)| mo == &r.model("doc"))
                        .cloned(),
                );
                Ok(())
            })
            .unwrap();
        assert!(
            before
                .iter()
                .any(|(_, _, f)| f.get("meta") == Some(&J::Null)),
            "{n}: the export holds a JSON null"
        );
        let again = rigs_like(&r);
        let mut feed = Some(before.clone());
        again
            .store
            .backend()
            .import(true, &mut || Ok(feed.take()))
            .unwrap_or_else(|e| panic!("{n}: restore: {e}"));
        let mut after = Vec::new();
        again
            .store
            .backend()
            .export(100, &mut |rows| {
                after.extend(
                    rows.iter()
                        .filter(|(mo, _, _)| mo == &again.model("doc"))
                        .cloned(),
                );
                Ok(())
            })
            .unwrap();
        let strip = |v: &[(String, String, Fields)]| -> Vec<(String, Fields)> {
            v.iter().map(|(_, id, f)| (id.clone(), f.clone())).collect()
        };
        assert_eq!(
            strip(&after),
            strip(&before),
            "{n}: a restore keeps every record"
        );
        let _ = &r.db;
    }
}

/// A clean store of the same kind and layout, and the same models.
fn rigs_like(r: &Rig) -> Rig {
    let typed = r.name.ends_with("typed");
    let kind = r.name.split(',').next().unwrap();
    match kind {
        "memory" => Rig::with_prefix(&r.p, "memory", Store::open("memory:").unwrap(), None, typed),
        "sqlite" => Rig::with_prefix(
            &r.p,
            "sqlite",
            Store::open("sqlite::memory:").unwrap(),
            None,
            typed,
        ),
        _ => {
            let db = obop_storage::testing::TestDb::new().unwrap();
            let store = Store::open(db.url()).unwrap();
            Rig::with_prefix(&r.p, "postgresql", store, Some(db), typed)
        }
    }
}

/// An absent key of a required `json` field is refused as it always was, by every path that
/// checks a create; a JSON null is the only thing that changed.
#[test]
fn an_absent_required_json_key_is_still_refused() {
    let configured = std::env::var("OBOP_TEST_POSTGRES_URL").is_ok();
    let all = rigs();
    assert_eq!(all.len(), if configured { 6 } else { 4 });
    for r in all {
        let n = &r.name;
        let e = r.create(vec![("code", t("x"))]).unwrap_err();
        assert!(
            e.contains("doc.meta is required") && !e.contains("cannot be null"),
            "{n}: {e}"
        );
        assert_eq!(r.count(), 0, "{n}: nothing was written");
        // The text of the error is the one of any other required field that is absent.
        let e = r.create(vec![("meta", Value::Null)]).unwrap_err();
        assert!(e.contains("doc.code is required"), "{n}: {e}");
        // A required field of the other kind that is null still names the null.
        let e = r
            .create(vec![("code", Value::Null), ("meta", Value::Null)])
            .unwrap_err();
        assert!(
            e.contains("doc.code is required and cannot be null"),
            "{n}: {e}"
        );
        // An update that leaves `meta` out is no create: it is not refused.
        let id = r
            .create(vec![("code", t("a")), ("meta", j(json!({})))])
            .unwrap();
        r.update(&id, vec![("code", t("b"))]).unwrap();
        // Dry run and partial mode report the same row error.
        let out = r
            .call(
                "doc",
                "bulk_create",
                m(vec![
                    ("mode", t("partial")),
                    (
                        "rows",
                        Value::List(vec![
                            m(vec![("code", t("ok")), ("meta", Value::Null)]),
                            m(vec![("code", t("bad"))]),
                        ]),
                    ),
                ]),
            )
            .unwrap_or_else(|e| panic!("{n}: {e}"));
        assert_eq!(field(&out, "created"), &Value::Int(1), "{n}: {out:?}");
        assert_eq!(field(&out, "failed"), &Value::Int(1), "{n}: {out:?}");
        assert!(
            format!("{out:?}").contains("doc.meta is required"),
            "{n}: {out:?}"
        );
    }
}

/// In a field of any other kind a null and an absent key are one value, so a required field there
/// still refuses a null on create and on update, and an absent key on create.
#[test]
fn a_required_field_of_any_other_kind_still_refuses_null() {
    let valid = |link: &str| -> Vec<(&'static str, Value)> {
        vec![
            ("text", t("x")),
            ("longtext", t("long")),
            ("num", Value::Int(3)),
            ("money", Value::Int(500)),
            ("flag", Value::Bool(false)),
            ("day", t("2026-01-15")),
            ("at", t("2026-03-29T01:30:00.000000Z")),
            ("dec", t("12.50")),
            ("num_any", t("1.50")),
            ("pick", t("a")),
            ("link", t(link)),
            ("tags", j(json!(["a", null]))),
        ]
    };
    for r in rigs() {
        let n = &r.name;
        let target = match field(
            &r.call("target", "create", m(vec![("label", t("t"))]))
                .unwrap(),
            "id",
        ) {
            Value::Text(s) => s.clone(),
            other => panic!("{other:?}"),
        };
        // The complete record is accepted.
        let ok = r
            .call("kinds", "create", m(valid(&target)))
            .unwrap_or_else(|e| panic!("{n}: {e}"));
        let id = match field(&ok, "id") {
            Value::Text(s) => s.clone(),
            other => panic!("{other:?}"),
        };
        for (name, _) in valid(&target) {
            // Null in place of the value: refused, naming the null.
            let mut input = valid(&target);
            for (k, v) in &mut input {
                if *k == name {
                    *v = Value::Null;
                }
            }
            let e = r.call("kinds", "create", m(input)).unwrap_err();
            assert!(
                e.contains(&format!("kinds.{name} is required and cannot be null")),
                "{n}: {name}: {e}"
            );
            // The key left out: refused as missing.
            let input: Vec<_> = valid(&target)
                .into_iter()
                .filter(|(k, _)| *k != name)
                .collect();
            let e = r.call("kinds", "create", m(input)).unwrap_err();
            assert!(
                e.contains(&format!("kinds.{name} is required")) && !e.contains("cannot be null"),
                "{n}: {name}: {e}"
            );
            // An update to null is refused too.
            let e = r
                .call(
                    "kinds",
                    "update",
                    m(vec![("id", t(&id)), (name, Value::Null)]),
                )
                .unwrap_err();
            assert!(
                e.contains(&format!("kinds.{name} is required and cannot be null")),
                "{n}: update {name}: {e}"
            );
        }
        // The record is as it was.
        assert_eq!(
            r.store.backend().list(&r.model("kinds")).unwrap().len(),
            1,
            "{n}"
        );
    }
}

/// The three paths that answer a search agree on a record that holds a JSON null, one that holds
/// a value and one that holds nothing: the evaluator on every store, and on PostgreSQL the
/// statement too (the pushdown, D76). A `json` field has no sort key, so no filter, order or
/// group reads one on any path (D104 Decision 4): all three refuse it in the same words.
#[test]
fn a_json_null_reads_alike_on_the_evaluator_and_the_statement() {
    for r in rigs() {
        let n = &r.name;
        let a = r
            .create(vec![
                ("code", t("a")),
                ("meta", Value::Null),
                ("loose", Value::Null),
            ])
            .unwrap();
        let b = r
            .create(vec![
                ("code", t("b")),
                ("meta", j(json!({"k": null}))),
                ("loose", j(json!([1]))),
            ])
            .unwrap();
        let c = r
            .create(vec![("code", t("c")), ("meta", j(json!(null)))])
            .unwrap();
        let want = |v: &Value| -> Vec<(String, J, Option<J>)> {
            let Value::List(rows) = field(v, "rows") else {
                panic!("{n}: no rows: {v:?}")
            };
            rows.iter()
                .map(|row| {
                    let j = row.to_json();
                    (
                        j["id"].as_str().unwrap().to_string(),
                        j.get("meta").cloned().unwrap_or(json!("<absent>")),
                        j.get("loose").cloned(),
                    )
                })
                .collect()
        };
        let search = |input: Value, forced: bool| {
            pushdown::force::ORACLE.with(|c| c.set(forced));
            pushdown::trace::LAST.with(|c| c.set(None));
            let out = r.call("doc", "search", input);
            pushdown::force::ORACLE.with(|c| c.set(false));
            (out, pushdown::trace::LAST.with(|c| c.get()))
        };
        let by_code = m(vec![(
            "order",
            Value::List(vec![m(vec![("field", t("code")), ("dir", t("asc"))])]),
        )]);
        let (eval, _) = search(by_code.clone(), true);
        let eval = want(&eval.unwrap_or_else(|e| panic!("{n}: {e}")));
        assert_eq!(eval.len(), 3, "{n}");
        // Record a: both fields hold a JSON null. Record b: values. Record c: `meta` holds a JSON
        // null and `loose` is absent (the key is not in the answer).
        assert_eq!(eval[0], (a.clone(), J::Null, Some(J::Null)), "{n}");
        assert_eq!(
            eval[1],
            (b.clone(), json!({"k": null}), Some(json!([1]))),
            "{n}"
        );
        assert_eq!(eval[2], (c.clone(), J::Null, None), "{n}");
        if r.db.is_some() {
            let (stmt, how) = search(by_code.clone(), false);
            assert_eq!(how, Some(Strategy::Push), "{n}: {stmt:?}");
            assert_eq!(
                want(&stmt.unwrap()),
                eval,
                "{n}: the statement answers as the evaluator"
            );
            // A filter on another field answers alike, with or without a null in the row.
            for code in ["a", "b", "c"] {
                let input = m(vec![(
                    "filter",
                    Value::List(vec![m(vec![
                        ("field", t("code")),
                        ("op", t("eq")),
                        ("value", t(code)),
                    ])]),
                )]);
                let e = want(&search(input.clone(), true).0.unwrap());
                let s = want(&search(input, false).0.unwrap());
                assert_eq!(s, e, "{n}: {code}");
                assert_eq!(e.len(), 1, "{n}");
            }
        }
        // The single read and the list agree with the search.
        let one = r.call("doc", "get", m(vec![("id", t(&c))])).unwrap();
        assert_eq!(field(&one, "meta"), &Value::Null, "{n}");
        assert!(
            !has_key(&one, "loose") || field(&one, "loose") == &Value::Null,
            "{n}"
        );
        // Every other path that reads the field refuses it (see the next test); the ids still
        // come back in the order of the stored records.
        let (eval_ids, _) = search(by_code, true);
        assert_eq!(ids(&eval_ids.unwrap()), vec![a, b, c], "{n}");
    }
}

/// A `json` field has no sort key: a filter on it (equal, not equal, in, is_null, contains, ...),
/// an order and a group by it are refused, on the evaluator and the statement alike, so a JSON null
/// can neither be told from an absent key nor from a value there. An expression, a rule of
/// uniqueness and a row rule are refused when the module is registered.
#[test]
fn a_json_field_is_refused_by_filters_orders_groups_and_rules_everywhere() {
    for r in rigs() {
        let n = &r.name;
        r.create(vec![("code", t("a")), ("meta", Value::Null)])
            .unwrap();
        r.create(vec![("code", t("b")), ("meta", j(json!({"k": 1})))])
            .unwrap();
        for op in ["eq", "ne", "in", "is_null", "contains", "gt", "lt"] {
            for value in [Value::Null, j(json!({"k": 1})), t("x")] {
                let input = m(vec![(
                    "filter",
                    Value::List(vec![m(vec![
                        ("field", t("meta")),
                        ("op", t(op)),
                        ("value", value.clone()),
                    ])]),
                )]);
                for forced in [true, false] {
                    pushdown::force::ORACLE.with(|c| c.set(forced));
                    let e = r.call("doc", "search", input.clone());
                    pushdown::force::ORACLE.with(|c| c.set(false));
                    let e = e.unwrap_err();
                    assert!(
                        e.contains("filter on ") && e.contains("a json field has no sort key"),
                        "{n}: {op} {value:?}: {e}"
                    );
                }
            }
        }
        let order = m(vec![(
            "order",
            Value::List(vec![m(vec![("field", t("meta")), ("dir", t("asc"))])]),
        )]);
        let e = r.call("doc", "search", order).unwrap_err();
        assert!(
            e.contains("a json field has no sort key and cannot be ordered"),
            "{n}: {e}"
        );
        let group = m(vec![(
            "aggregate",
            m(vec![
                ("group_by", Value::List(vec![t("meta")])),
                ("measures", Value::List(vec![m(vec![("op", t("count"))])])),
            ]),
        )]);
        assert!(
            r.call("doc", "search", group).is_err(),
            "{n}: group by a json field"
        );
    }
}

/// The registry refuses a rule, an expression, a unique rule or an index that reads a `json`
/// field, whether the field is required or not (so no row rule can read a JSON null).
#[test]
fn no_rule_reads_a_required_json_field() {
    let model = |extra: Vec<F>, cmds: Vec<CommandDef>| Module {
        id: "rjr".into(),
        name: "x".into(),
        models: vec![ModelDef {
            name: "rjr_doc",
            description: "d",
            read_group: U,
            write_group: U,
            access: None,
            fields: [vec![f("meta").kind(FieldKind::Json).required()], extra].concat(),
            commands: cmds,
            ext: Default::default(),
        }],
        ..Module::default()
    };
    let refused = |m: &Module, what: &str| {
        let v = obop_registry::check_module(m);
        assert!(v.iter().any(|x| x.problem.contains(what)), "{what}: {v:?}");
    };
    refused(
        &model(
            vec![f("note")],
            vec![CommandDef::new("close", "d", U).assertion("is_set(meta)")],
        ),
        "meta is a json field, which an expression does not read",
    );
    refused(
        &model(vec![f("copy").computed("meta")], vec![]),
        "meta is a json field, which an expression does not read",
    );
    refused(
        &model(vec![f("note").unique_with(&["meta"])], vec![]),
        "unique_with: meta is a json field",
    );
}

fn export_of(b: &dyn obop_storage::Backend, model: &str) -> Vec<(String, Fields)> {
    let mut v = Vec::new();
    b.export(100, &mut |rows| {
        v.extend(
            rows.iter()
                .filter(|(m, _, _)| m == model)
                .map(|(_, id, f)| (id.clone(), f.clone())),
        );
        Ok(())
    })
    .unwrap();
    v
}

fn digest(rows: &[(String, Fields)]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for (id, f) in rows {
        h.update(id.as_bytes());
        h.update(J::Object(f.clone()).to_string().as_bytes());
        h.update(b"\n");
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A model written through the commands as documents, with a required `json` field that holds a
/// JSON null on some records and a value on the rest, is converted to its own table (the swap),
/// written through the commands there, and converted back. The records are the same, and so is
/// the digest of the export, after each step: the digest counts the null key. A JSON null of the
/// required field does not stop the conversion, and a record with no `meta` at all does.
#[test]
fn a_required_json_null_round_trips_through_the_swap_and_the_way_back() {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    let store = Store::open(db.url()).unwrap();
    let r = Rig::new("postgresql", store, None, false);
    let model = r.model("doc");
    let mut ids = Vec::new();
    for (i, meta) in [
        Value::Null,
        j(json!({"a": [1, null]})),
        Value::Null,
        j(json!(0)),
        j(json!("text")),
        Value::Null,
    ]
    .into_iter()
    .enumerate()
    {
        ids.push(
            r.create(vec![("code", t(&format!("c{i}"))), ("meta", meta)])
                .unwrap(),
        );
    }
    // A record with a null `loose` and one without it: the optional field keeps them apart.
    r.update(&ids[0], vec![("loose", Value::Null)]).unwrap();
    let b = r.store.backend();
    let before = export_of(&*b, &model);
    let want = digest(&before);
    assert_eq!(before.len(), 6);
    assert_eq!(
        before.iter().filter(|(_, f)| f["meta"].is_null()).count(),
        3
    );

    // Declare columns for the stamps as well. The full digest below includes
    // them on both sides, so a conversion that loses a stamp cannot pass.
    let spec = obop_storage::sysfields::tracked_layout(doc_spec(&model)).unwrap();
    let history = || {
        b.history(&obop_storage::HistoryQuery::of(&model, &ids[1], 10))
            .unwrap()
    };
    let events = history();
    assert!(!events.is_empty());
    b.layout_set(&spec, &r.p).unwrap();
    let plan = b.layout_plan(&model, LayoutDirection::Apply).unwrap();
    assert!(plan.clean(), "{plan:?}");
    assert_eq!(
        plan.null_keys, 0,
        "a JSON null of a json field is not lost: {plan:?}"
    );
    b.layout_apply(&model, &SwapOptions::default()).unwrap();
    assert_eq!(digest(&export_of(&*b, &model)), want, "after the swap");
    assert_eq!(export_of(&*b, &model), before);
    assert_eq!(history(), events);
    // The table holds `'null'` and not SQL NULL, and the NOT NULL column accepted it.
    let mut c = postgres::Client::connect(db.url(), postgres::NoTls).unwrap();
    let row = c
        .query_one(
            &format!(
                "SELECT count(*) FILTER (WHERE meta = 'null'::jsonb), count(*) FILTER (WHERE meta IS NULL) FROM \"{model}\""
            ),
            &[],
        )
        .unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (3, 0));
    // The commands write the table: a null, an update to null, an absent key refused.
    let d = r
        .create(vec![("code", t("typed")), ("meta", Value::Null)])
        .unwrap();
    r.update(&ids[1], vec![("meta", Value::Null)]).unwrap();
    r.update(&ids[1], vec![("meta", j(json!({"a": [1, null]})))])
        .unwrap();
    assert!(r.create(vec![("code", t("no meta"))]).is_err());
    let after_writes = export_of(&*b, &model);
    assert_eq!(after_writes.len(), 7);
    assert!(
        after_writes
            .iter()
            .any(|(id, f)| id == &d && f["meta"].is_null())
    );
    // The way back keeps every record, the nulls included.
    b.layout_revert(&model, &SwapOptions::default()).unwrap();
    assert_eq!(export_of(&*b, &model), after_writes, "after the way back");
    // The two actual edits of ids[1] advanced its version. Check the stamps
    // separately, then compare the business keys of every record byte for byte.
    r.call("doc", "delete", m(vec![("id", t(&d))])).unwrap();
    let after = export_of(&*b, &model);
    let version = |rows: &[(String, Fields)]| {
        let (_, fields) = rows.iter().find(|(id, _)| id == &ids[1]).unwrap();
        obop_storage::sysfields::row_version(fields).unwrap()
    };
    assert_eq!(version(&after), version(&before) + 2);
    assert_eq!(history().len(), events.len() + 2);
    let business = |mut rows: Vec<(String, Fields)>| {
        for (_, fields) in &mut rows {
            obop_storage::sysfields::strip_system(fields);
        }
        digest(&rows)
    };
    assert_eq!(business(after), business(before));

    // A record with no `meta` at all cannot be converted: the plan lists it, never its value.
    let mut bare = Fields::new();
    bare.insert("code".into(), json!("bare"));
    b.insert(&model, "bare", &bare).unwrap();
    let plan = b.layout_plan(&model, LayoutDirection::Apply).unwrap();
    assert!(!plan.clean(), "{plan:?}");
    assert!(
        plan.refused
            .iter()
            .any(|x| x.id == "bare" && x.field == "meta"),
        "{plan:?}"
    );
    assert_eq!(
        plan.refused.len(),
        1,
        "only the record with no meta: {plan:?}"
    );
    drop(c);
}
