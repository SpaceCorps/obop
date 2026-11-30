//! The indexes the registry wants (D78): the lowering of declared and automatic indexes to
//! storage specs, and the refusal of a value over 1,000 bytes in an indexed text field.

use crate::indexes::{desired, slot_of, spec_of};
use crate::{CallError, Dispatcher, Principal, Store, Surface, Value, Vault};
use obop_registry::{
    CondOp, FieldDef as F, FieldKind, IndexCond, IndexDef, IndexKind, Lit, ModelDef, Module, intern,
};
use obop_storage::keyexpr::Slot;
use obop_storage::{Origin, SpecKind, SpecLit, SpecOp};
use obop_types::DataClass;
use std::sync::Arc;

const U: &str = "ix.user";

fn model(name: &'static str, fields: Vec<F>, indexes: Vec<IndexDef>) -> ModelDef {
    ModelDef {
        name,
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields,
        commands: vec![],
        ext: obop_registry::ModelExt {
            indexes,
            ..Default::default()
        },
    }
}

fn f(name: &'static str) -> F {
    F::new(name, "d", DataClass::None, false, U)
}

#[test]
fn every_kind_reads_as_the_slot_the_pushdown_reads_it() {
    assert_eq!(slot_of(&FieldKind::Text), Slot::Str);
    assert_eq!(slot_of(&FieldKind::Ref("x")), Slot::Str);
    assert_eq!(slot_of(&FieldKind::Number), Slot::Int);
    assert_eq!(slot_of(&FieldKind::Money), Slot::Int);
    assert_eq!(slot_of(&FieldKind::Bool), Slot::Bool);
    assert_eq!(slot_of(&FieldKind::Date), Slot::Date);
    assert_eq!(slot_of(&FieldKind::Datetime), Slot::Instant);
    assert_eq!(slot_of(&FieldKind::Select(vec!["a"].into())), Slot::Str);
}

#[test]
fn declared_and_automatic_indexes_become_specs_with_stable_names() {
    let m = model(
        "ix_order",
        vec![
            f("customer_id").reference("ix_customer"),
            f("total").kind(FieldKind::Money),
            f("day").kind(FieldKind::Date),
            f("state").select(&["open", "done"]),
        ],
        vec![
            IndexDef {
                cols: vec![("day", true), ("total", false)],
                kind: IndexKind::Btree,
                filter: vec![IndexCond {
                    field: "state",
                    op: CondOp::Ne,
                    values: vec![Lit::Text("done".into())],
                }],
            },
            // Equal to the automatic index of the ref: not wanted twice.
            IndexDef {
                cols: vec![("customer_id", false)],
                kind: IndexKind::Btree,
                filter: vec![],
            },
        ],
    );
    let wanted = desired([&m]);
    assert_eq!(
        wanted[0].origin,
        Origin::System,
        "the system index comes first"
    );
    let auto: Vec<_> = wanted
        .iter()
        .filter(|d| d.origin == Origin::Automatic)
        .collect();
    let declared: Vec<_> = wanted
        .iter()
        .filter(|d| d.origin == Origin::Declared)
        .collect();
    assert_eq!(auto.len(), 1, "the ref");
    assert!(auto[0].protected, "a ref index is protected");
    assert_eq!(
        declared.len(),
        1,
        "the declared one that equals the automatic one is not listed"
    );
    let d = &declared[0].spec;
    assert_eq!(d.kind, SpecKind::Btree);
    assert_eq!(
        d.cols
            .iter()
            .map(|c| (c.field.as_str(), c.slot, c.desc))
            .collect::<Vec<_>>(),
        [("day", Slot::Date, true), ("total", Slot::Int, false)]
    );
    assert_eq!(d.filter[0].op, SpecOp::Ne);
    assert_eq!(d.filter[0].values, [SpecLit::Text("done".into())]);
    // The name is the definition's hash, the same every time, and the SQL builds from it.
    assert_eq!(d.name(), desired([&m])[2].spec.name());
    assert!(
        d.create_sql()
            .unwrap()
            .contains("WHERE model = 'ix_order' AND ")
    );
    // A definition that names a field that is not there is dropped, never built.
    let bad = IndexDef {
        cols: vec![("nope", false)],
        kind: IndexKind::Btree,
        filter: vec![],
    };
    assert!(spec_of(&m, &bad).is_none());
    // Every name is unique among the wanted ones.
    let names: std::collections::HashSet<String> = wanted.iter().map(|d| d.spec.name()).collect();
    assert_eq!(names.len(), wanted.len());
}

#[test]
fn a_value_over_1000_bytes_is_refused_in_an_indexed_text_field_only() {
    let p = format!("x{}", &uuid::Uuid::now_v7().simple().to_string()[22..]);
    let n = |s: &str| intern(&format!("{p}_{s}"));
    let module = Module {
        id: p.clone(),
        name: "I".into(),
        models: vec![model(
            n("doc"),
            vec![
                f("code"),
                f("plain"),
                f("note").kind(FieldKind::LongText),
                f("tag"),
            ],
            vec![
                IndexDef {
                    cols: vec![("code", false)],
                    kind: IndexKind::Btree,
                    filter: vec![],
                },
                IndexDef {
                    cols: vec![("tag", false)],
                    kind: IndexKind::Trigram,
                    filter: vec![],
                },
            ],
        )],
        network_destinations: vec![],
        description: String::new(),
        translations: Default::default(),
        meta: Default::default(),
    };
    let mut module = module;
    // Trigram needs a text field; the gate allows it. Fix up the module's field group names.
    for m in &mut module.models {
        m.read_group = U;
    }
    let store = Store::open("memory:").unwrap();
    let d = Arc::new(Dispatcher::new());
    d.register_crud(&module, &store);
    let who = Principal::user("u1", &[U]);
    let call = |c: &str, pairs: Vec<(&str, Value)>| {
        d.call(
            Surface::Rest,
            &who,
            &mut Vault::new(),
            &format!("{p}_doc.{c}"),
            &Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()),
        )
    };
    let long = "x".repeat(1_001);
    let at_limit = "y".repeat(1_000);
    // An indexed field: at 1,000 bytes it is accepted, at 1,001 it is refused with its limit.
    assert!(call("create", vec![("code", Value::text(&at_limit))]).is_ok());
    match call("create", vec![("code", Value::text(&long))]) {
        Err(CallError::Handler(m)) => {
            assert!(
                m.contains("code is indexed and holds at most 1000 bytes"),
                "{m}"
            );
            assert!(m.contains("1001 bytes"), "{m}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    // A field that is a column of a trigram index only (a GIN index has no row limit), a plain
    // field and a long text field are not held to it.
    for field in ["tag", "plain", "note"] {
        assert!(
            call("create", vec![(field, Value::text(&long))]).is_ok(),
            "{field} is not indexed by a btree"
        );
    }
}
