//! Keyset paging, totals, caps and incremental reads (D78 Decisions 6 to 9), through the
//! dispatcher: the memory store for the engine path and, with `OBOP_TEST_POSTGRES_URL`, PostgreSQL
//! for the pushed path, where every chain of pages is held against the unpaged answer of the
//! in-memory evaluator, the oracle.

use crate::keyexpr_parity::Rng;
use crate::pushdown::{self, Mode, TextRules};
use crate::{ADMIN_GROUP, CallError, Dispatcher, Principal, Store, Surface, Value, Vault, errors};
use obop_registry::{Access, FieldDef as F, FieldKind, ModelDef, Module, intern};
use obop_storage::Op;
use obop_storage::pg_sql::{Mutant, mutants};
use obop_types::DataClass;
use serde_json::Value as J;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

const U: &str = "pg.user";
const MGR: &str = "pg.manager";
const OPTS: [&str; 4] = ["open", "in progress", "done", "ünï"];
const WORDS: [&str; 9] = [
    "apple", "Apple", "banana", "cherry", "Åke", "ärlig", "zebra", "item 2", "item 10",
];

fn f(name: &'static str) -> F {
    F::new(name, "d", DataClass::None, false, U)
}

fn module(p: &str) -> Module {
    let model = |name: &str, access: Option<Access>| ModelDef {
        name: intern(&format!("{p}_{name}")),
        description: "d",
        read_group: U,
        write_group: U,
        access,
        fields: vec![
            f("title"),
            f("n").kind(FieldKind::Number),
            f("d").kind(FieldKind::Date),
            f("dec").kind(FieldKind::Decimal {
                precision: 12,
                scale: 2,
                round: None,
            }),
            f("st").select(&OPTS),
            f("flag").kind(FieldKind::Bool),
            f("owner"),
            F::new("salary", "d", DataClass::None, false, MGR).kind(FieldKind::Number),
        ],
        commands: vec![],
        ext: Default::default(),
    };
    Module {
        id: p.into(),
        name: "Paging".into(),
        models: vec![
            model("item", None),
            model(
                "note",
                Some(Access {
                    own: Some("owner"),
                    see_all: vec![MGR],
                    ..Access::default()
                }),
            ),
        ],
        ..Module::default()
    }
}

struct Rig {
    d: Arc<Dispatcher>,
    p: String,
    store: Store,
    _db: Option<obop_storage::testing::TestDb>,
}

/// Row `i` of `n`: ids in an order that is not the insertion order, values with many ties and
/// empty values (`title`, `n`, `d`, `dec` and `st` each go missing for some rows).
fn row(r: &mut Rng, owners: &[&str]) -> obop_storage::Fields {
    let mut fields = obop_storage::Fields::new();
    let mut put = |k: &str, v: J, miss: u64, r: &mut Rng| {
        if !r.chance(miss) {
            fields.insert(k.to_string(), v);
        }
    };
    put("title", J::from(*r.pick(&WORDS)), 25, r);
    put("n", J::from(r.below(5) as i64), 25, r);
    put(
        "d",
        J::from(["2026-01-01", "2026-01-02", "2025-12-31"][r.below(3)]),
        25,
        r,
    );
    put(
        "dec",
        J::from(["1.50", "1.5", "-2", "10.25"][r.below(4)]),
        25,
        r,
    );
    put("st", J::from(*r.pick(&OPTS)), 25, r);
    put("flag", J::from(r.chance(50)), 25, r);
    put("owner", J::from(*r.pick(owners)), 0, r);
    put("salary", J::from(1000 + r.below(9) as i64), 0, r);
    fields
}

fn seed(store: &Store, p: &str, model: &str, n: usize, seed: u64, owners: &[&str]) -> Vec<String> {
    let mut r = Rng(seed);
    // Ids that sort differently from the order they are inserted in.
    let mut order: Vec<usize> = (0..n).collect();
    for i in (1..n).rev() {
        order.swap(i, r.below(i + 1));
    }
    let ids: Vec<String> = order.iter().map(|k| format!("r{k:06}")).collect();
    let ops: Vec<Op> = ids
        .iter()
        .map(|id| Op::Insert {
            model: format!("{p}_{model}"),
            id: id.clone(),
            fields: row(&mut r, owners),
        })
        .collect();
    for chunk in ops.chunks(1000) {
        store.backend.apply(chunk).unwrap();
    }
    ids
}

fn rig(store: Store, db: Option<obop_storage::testing::TestDb>, n: usize, seed_: u64) -> Rig {
    let p = format!("pg{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
    let d = Arc::new(Dispatcher::new());
    let m = module(&p);
    let v = obop_registry::check_module(&m);
    assert!(v.is_empty(), "{v:?}");
    d.register_crud(&m, &store);
    d.query_pushdown().set_strict(true);
    d.query_pushdown().set_mode(Mode::Off);
    d.query_pushdown().set_text_rules(TextRules::Obop);
    d.query_pushdown().set_paging(false);
    seed(&store, &p, "item", n, seed_, &["ann", "bob"]);
    Rig {
        d,
        p,
        store,
        _db: db,
    }
}

fn memory(n: usize) -> Rig {
    rig(Store::open("memory:").unwrap(), None, n, 7)
}

fn pg(n: usize) -> Option<Rig> {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the PostgreSQL paging test is skipped");
        return None;
    };
    let store = Store::open(db.url()).unwrap();
    Some(rig(store, Some(db), n, 7))
}

fn admin() -> Principal {
    Principal::user("root", &[U, MGR, ADMIN_GROUP])
}

fn user(name: &str) -> Principal {
    Principal::user(name, &[U])
}

fn m(pairs: Vec<(&str, Value)>) -> Value {
    Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn t(s: &str) -> Value {
    Value::text(s)
}

fn order(keys: &[(&str, bool)]) -> Value {
    Value::List(
        keys.iter()
            .map(|(f, desc)| {
                m(vec![
                    ("field", t(f)),
                    ("dir", t(if *desc { "desc" } else { "asc" })),
                ])
            })
            .collect(),
    )
}

fn text_of(e: &CallError) -> String {
    match e {
        CallError::Handler(m) => m.clone(),
        other => format!("{other:?}"),
    }
}

impl Rig {
    fn call(&self, who: &Principal, model: &str, cmd: &str, input: Value) -> Result<Value, String> {
        self.d
            .call(
                Surface::Rest,
                who,
                &mut Vault::new(),
                &format!("{}_{model}.{cmd}", self.p),
                &input,
            )
            .map(|r| r.value)
            .map_err(|e| text_of(&e))
    }

    fn search(&self, who: &Principal, input: Vec<(&str, Value)>) -> Result<Value, String> {
        self.call(who, "item", "search", m(input))
    }
}

fn field<'a>(v: &'a Value, k: &str) -> &'a Value {
    match v {
        Value::Map(m) => m.get(k).unwrap_or(&Value::Null),
        _ => &Value::Null,
    }
}

fn ids(v: &Value) -> Vec<String> {
    match field(v, "rows") {
        Value::List(rows) => rows
            .iter()
            .map(|r| match field(r, "id") {
                Value::Text(s) => s.clone(),
                _ => panic!("a row without an id"),
            })
            .collect(),
        other => panic!("no rows: {other:?}"),
    }
}

fn next(v: &Value) -> Option<String> {
    match field(v, "next") {
        Value::Text(s) => Some(s.clone()),
        _ => None,
    }
}

/// Follow `next` from the first page of `base` with pages of `limit`; the ids of every page.
fn chain(
    rig: &Rig,
    who: &Principal,
    base: &[(&str, Value)],
    limit: i64,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..10_000 {
        let mut input: Vec<(&str, Value)> = base.to_vec();
        input.push(("limit", Value::Int(limit)));
        input.push(("total", t("none")));
        if let Some(a) = &after {
            input.push(("after", Value::Text(a.clone())));
        }
        let page = rig.search(who, input)?;
        let got = ids(&page);
        assert!(got.len() <= limit as usize, "a page of {} rows", got.len());
        out.extend(got);
        match next(&page) {
            Some(n) => after = Some(n),
            None => return Ok(out),
        }
    }
    panic!("the pages do not end");
}

/// The unpaged answer: the whole filter in the order of the call, from the evaluator.
fn whole(rig: &Rig, who: &Principal, base: &[(&str, Value)]) -> Vec<String> {
    ids(&rig.search(who, base.to_vec()).unwrap())
}

// ---- the cursor ----------------------------------------------------------------------------

#[test]
fn cursor_roundtrip() {
    let r = memory(40);
    let who = admin();
    let base = vec![("order", order(&[("n", false)]))];
    let all = whole(&r, &who, &base);
    let mut input = base.clone();
    input.push(("limit", Value::Int(7)));
    let first = r.search(&who, input.clone()).unwrap();
    assert_eq!(ids(&first), all[..7]);
    let cursor = next(&first).expect("more rows follow");
    input.push(("after", Value::Text(cursor)));
    let second = r.search(&who, input).unwrap();
    assert_eq!(ids(&second), all[7..14]);
    // The whole chain is the whole answer, and the last page says there is no next.
    assert_eq!(chain(&r, &who, &base, 7).unwrap(), all);
    let last = r
        .search(
            &who,
            vec![
                ("limit", Value::Int(500)),
                ("order", order(&[("n", false)])),
            ],
        )
        .unwrap();
    assert_eq!(field(&last, "next"), &Value::Null);
}

/// `search_rows` and `list_rows` (a computed model's reads) answer what the generated reads
/// answer over the same rows: the same pages, the same cursors' chain, the same groups, with the
/// paging switch off and on.
#[test]
fn computed_rows_page_like_the_generated_search() {
    for paging in [false, true] {
        let r = memory(40);
        r.d.query_pushdown().set_paging(paging);
        let who = admin();
        let def = r.d.model_def(&format!("{}_item", r.p)).unwrap();
        let rows = r.store.backend().list(def.name).unwrap();
        let computed = |input: Vec<(&str, Value)>| {
            let mut input = input;
            input.push(("_caller", t("root")));
            r.d.search_rows(&r.store, &def, &m(input), rows.clone())
        };
        for base in [
            vec![("order", order(&[("n", false), ("title", true)]))],
            vec![
                ("order", order(&[("d", true)])),
                (
                    "filter",
                    Value::List(vec![m(vec![
                        ("field", t("st")),
                        ("op", t("ne")),
                        ("value", t("done")),
                    ])]),
                ),
            ],
        ] {
            let mut after: Option<String> = None;
            let mut got = Vec::new();
            for _ in 0..100 {
                let mut input = base.clone();
                input.push(("limit", Value::Int(6)));
                if let Some(a) = &after {
                    input.push(("after", Value::Text(a.clone())));
                }
                let mine = computed(input.clone()).unwrap();
                let theirs = r.search(&who, input).unwrap();
                assert_eq!(ids(&mine), ids(&theirs), "paging {paging}");
                assert_eq!(field(&mine, "total"), field(&theirs, "total"));
                assert_eq!(next(&mine).is_some(), next(&theirs).is_some());
                got.extend(ids(&mine));
                match next(&mine) {
                    Some(n) => after = Some(n),
                    None => break,
                }
            }
            assert_eq!(got, whole(&r, &who, &base), "paging {paging}");
        }
        // A made-up cursor is refused, as on the generated search.
        let e = computed(vec![("limit", Value::Int(6)), ("after", t("made-up"))]).unwrap_err();
        assert!(e.starts_with(errors::code::CURSOR_INVALID), "{e}");
        // The groups of an aggregate are the generated search's.
        let agg = vec![(
            "aggregate",
            m(vec![
                ("group_by", Value::List(vec![t("st")])),
                ("measures", Value::List(vec![m(vec![("op", t("count"))])])),
            ]),
        )];
        assert_eq!(computed(agg.clone()).unwrap(), r.search(&who, agg).unwrap());
        // `list_rows` refuses search's arguments and answers the generated list's array.
        let mut list_in = vec![("order", order(&[("n", false)])), ("limit", Value::Int(5))];
        let listed =
            r.d.list_rows(&r.store, &def, &m(list_in.clone()), rows.clone())
                .unwrap();
        assert_eq!(
            Value::List(listed),
            r.call(&who, "item", "list", m(list_in.clone())).unwrap()
        );
        list_in.push(("total", t("none")));
        let e =
            r.d.list_rows(&r.store, &def, &m(list_in), rows.clone())
                .unwrap_err();
        assert!(e.starts_with(errors::code::USE_SEARCH), "{e}");
    }
}

#[test]
fn cursor_expires_after_24h_410() {
    let r = memory(10);
    let now = Arc::new(AtomicI64::new(1_800_000_000));
    let c = now.clone();
    r.d.set_clock(Arc::new(move || c.load(Ordering::Relaxed)));
    let who = admin();
    let base = vec![("order", order(&[("n", false)])), ("limit", Value::Int(3))];
    let cursor = next(&r.search(&who, base.clone()).unwrap()).unwrap();
    let with = |cursor: &str| {
        let mut i = base.clone();
        i.push(("after", Value::Text(cursor.to_string())));
        r.search(&who, i)
    };
    now.store(1_800_000_000 + 24 * 3600, Ordering::Relaxed);
    assert!(with(&cursor).is_ok(), "24 hours to the second still works");
    now.store(1_800_000_000 + 24 * 3600 + 1, Ordering::Relaxed);
    let e = with(&cursor).unwrap_err();
    assert!(e.starts_with("cursor_expired:"), "{e}");
    let c = errors::classify(&CallError::Handler(e));
    assert_eq!((c.status, c.code), (410, "cursor_expired"));
    // A cursor that is not authentic is never "expired": it says nothing about time.
    let mut forged = cursor.clone();
    forged.replace_range(
        forged.len() - 2..,
        if forged.ends_with("AA") { "BB" } else { "AA" },
    );
    let e = with(&forged).unwrap_err();
    assert!(e.starts_with("cursor_invalid:"), "{e}");
}

const INVALID: &str =
    "cursor_invalid: the cursor does not belong to this request; start again without after";

#[test]
fn cursor_bitflip_every_byte() {
    let r = memory(12);
    let who = admin();
    let base = vec![("order", order(&[("n", false)])), ("limit", Value::Int(3))];
    let cursor = next(&r.search(&who, base.clone()).unwrap()).unwrap();
    assert!(cursor.len() > 40, "{cursor}");
    let mut open = 0;
    for i in 0..cursor.len() {
        let mut flipped: Vec<u8> = cursor.clone().into_bytes();
        let orig = flipped[i];
        // Flip the lowest bit; keep the text a valid text.
        flipped[i] = if orig == b'A' { b'B' } else { orig ^ 1 };
        let flipped = String::from_utf8(flipped).unwrap();
        let mut input = base.clone();
        input.push(("after", Value::Text(flipped)));
        match r.search(&who, input) {
            Err(e) => assert_eq!(e, INVALID, "byte {i}"),
            // Bits that no byte of the sealed value depends on (the end of the last base-64
            // group) would decode to the same bytes; there must be at most the last character.
            Ok(_) => {
                assert!(
                    i + 1 >= cursor.len(),
                    "byte {i} of {} was not checked",
                    cursor.len()
                );
                open += 1;
            }
        }
    }
    assert!(open <= 1, "{open}");
}

#[test]
fn cursor_cross_user_agent_model_query_all_invalid() {
    let r = memory(30);
    let ann = user("ann");
    let base = vec![("order", order(&[("n", false)])), ("limit", Value::Int(3))];
    let cursor = next(&r.search(&ann, base.clone()).unwrap()).unwrap();
    let with = |who: &Principal, model: &str, extra: Vec<(&str, Value)>| {
        let mut i = base.clone();
        i.extend(extra);
        i.push(("after", Value::Text(cursor.clone())));
        r.call(who, model, "search", m(i))
    };
    // The caller itself, the same request: it works.
    assert!(with(&ann, "item", vec![]).is_ok());
    // Another person, that person's agent, another model, another filter, another order and
    // another language: one text for all of them.
    let agent = Principal::agent("ann/agent", &[U], &[U]);
    let other_filter = vec![(
        "filter",
        Value::List(vec![m(vec![
            ("field", t("n")),
            ("op", t("gte")),
            ("value", Value::Int(0)),
        ])]),
    )];
    let cases: Vec<(&str, Result<Value, String>)> = vec![
        ("another user", with(&user("bob"), "item", vec![])),
        ("the agent", with(&agent, "item", vec![])),
        ("another model", with(&ann, "note", vec![])),
        ("another filter", with(&ann, "item", other_filter)),
        ("another lang", with(&ann, "item", vec![("lang", t("sv"))])),
    ];
    for (what, got) in cases {
        assert_eq!(got.unwrap_err(), INVALID, "{what}");
    }
    // Another order: the same request apart from `order` (the base has one, so replace it).
    let mut other_order = vec![("order", order(&[("n", true)])), ("limit", Value::Int(3))];
    other_order.push(("after", Value::Text(cursor.clone())));
    assert_eq!(r.search(&ann, other_order).unwrap_err(), INVALID);
}

#[test]
fn cursor_1mib_rejected_before_decode() {
    let r = memory(5);
    let who = admin();
    let big = "A".repeat(1 << 20);
    let started = std::time::Instant::now();
    let e = r
        .search(
            &who,
            vec![
                ("limit", Value::Int(2)),
                ("order", order(&[("n", false)])),
                ("after", Value::Text(big)),
            ],
        )
        .unwrap_err();
    assert_eq!(e, INVALID);
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    // Not sealed at all, and empty, say the same.
    for bad in ["", "garbage", "obop1.x.y.z"] {
        let e = r
            .search(
                &who,
                vec![
                    ("limit", Value::Int(2)),
                    ("order", order(&[("n", false)])),
                    ("after", t(bad)),
                ],
            )
            .unwrap_err();
        assert_eq!(e, INVALID, "{bad:?}");
    }
}

#[test]
fn cursor_never_contains_invisible_keys() {
    let r = memory(30);
    let ann = user("ann");
    // A field the caller's groups do not include is no order key for them, so no cursor holds it.
    let e = r
        .search(
            &ann,
            vec![
                ("order", order(&[("salary", false)])),
                ("limit", Value::Int(3)),
            ],
        )
        .unwrap_err();
    assert_eq!(e, format!("unknown field {}_item.salary", r.p));
    // What a cursor holds: the values of the keys asked for, the id and the request's digest.
    let page = r
        .search(
            &ann,
            vec![("order", order(&[("n", false)])), ("limit", Value::Int(3))],
        )
        .unwrap();
    let cursor = next(&page).unwrap();
    let ring = r.d.query_pushdown().cursor_ring();
    let plain = ring
        .open(&format!("cursor:v1:{}_item:ann", r.p), &cursor)
        .unwrap();
    let body: J = serde_json::from_slice(&plain).unwrap();
    let keys: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["i", "k", "q", "v", "x"]);
    assert_eq!(body["k"].as_array().unwrap().len(), 1);
    // A manager may order by salary; that cursor holds a salary and the other caller's does not
    // open for anyone else.
    let mgr = Principal::user("mia", &[U, MGR]);
    let page = r
        .search(
            &mgr,
            vec![
                ("order", order(&[("salary", false)])),
                ("limit", Value::Int(3)),
            ],
        )
        .unwrap();
    assert!(next(&page).is_some());
}

#[test]
fn cursor_key_too_long() {
    let r = memory(0);
    let long = "b".repeat(300);
    let ok = "a".repeat(256);
    r.store
        .backend
        .apply(&[
            Op::Insert {
                model: format!("{}_item", r.p),
                id: "a".into(),
                fields: [("title".to_string(), J::from(ok.clone()))]
                    .into_iter()
                    .collect(),
            },
            Op::Insert {
                model: format!("{}_item", r.p),
                id: "b".into(),
                fields: [("title".to_string(), J::from(long.clone()))]
                    .into_iter()
                    .collect(),
            },
            Op::Insert {
                model: format!("{}_item", r.p),
                id: "c".into(),
                fields: [("title".to_string(), J::from("c"))].into_iter().collect(),
            },
        ])
        .unwrap();
    let who = admin();
    let base = |limit: i64| {
        vec![
            ("order", order(&[("title", false)])),
            ("limit", Value::Int(limit)),
        ]
    };
    // A page that ends at 256 bytes continues; one that ends at 257 or more cannot.
    assert!(next(&r.search(&who, base(1)).unwrap()).is_some());
    let e = r.search(&who, base(2)).unwrap_err();
    assert!(e.starts_with("cursor_key_too_long:"), "{e}");
    let c = errors::classify(&CallError::Handler(e));
    assert_eq!((c.status, c.code), (400, "cursor_key_too_long"));
    // The last page needs no cursor, so a long value at its end is no refusal.
    assert!(r.search(&who, base(3)).is_ok());
}

// ---- pages ---------------------------------------------------------------------------------

#[test]
fn ties_straddling_page_boundary() {
    let r = memory(0);
    let ops: Vec<Op> = (0..9)
        .map(|i| Op::Insert {
            model: format!("{}_item", r.p),
            id: format!("t{}", 8 - i),
            fields: [("n".to_string(), J::from(1))].into_iter().collect(),
        })
        .collect();
    r.store.backend.apply(&ops).unwrap();
    let who = admin();
    for limit in 1..=9 {
        let got = chain(&r, &who, &[("order", order(&[("n", true)]))], limit).unwrap();
        let want: Vec<String> = (0..9).map(|i| format!("t{i}")).collect();
        assert_eq!(got, want, "pages of {limit}");
    }
}

/// D104 Decision 2 (OR-47, OR-48 Q174): the kinds `numeric`, `json` and `text_list` through the
/// generated commands. A numeric is stored as PostgreSQL prints it and ordered as a number, a JSON
/// null stays apart from an absent key, a list keeps its null elements, and a filter on a json
/// value is refused.
#[test]
fn the_kinds_of_d104_go_through_the_commands() {
    use obop_storage::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
    for on_pg in [false, true] {
        let (store, db) = if on_pg {
            let Some(db) = obop_storage::testing::TestDb::new() else {
                eprintln!("OBOP_TEST_POSTGRES_URL is not set: the PostgreSQL half is skipped");
                continue;
            };
            (Store::open(db.url()).unwrap(), Some(db))
        } else {
            (Store::open("memory:").unwrap(), None)
        };
        let p = format!("pg{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
        let mut model = ModelDef {
            name: intern(&format!("{p}_item")),
            description: "d",
            read_group: U,
            write_group: U,
            access: None,
            fields: vec![
                f("price").kind(FieldKind::Numeric),
                f("meta").kind(FieldKind::Json),
                f("tags").kind(FieldKind::TextList),
            ],
            commands: vec![],
            ext: Default::default(),
        };
        let spec = TypedSpec::new(
            model.name,
            IdType::BigInt,
            IdDefault::Sequence,
            vec![
                TypedField::new("price", PgType::Numeric),
                TypedField::new("meta", PgType::Jsonb),
                TypedField::new("tags", PgType::TextArray),
            ],
            vec![],
        )
        .unwrap();
        model.ext.typed = Some(obop_registry::TypedDecl(Arc::new(spec)));
        let module = Module {
            id: p.clone(),
            name: "Kinds".into(),
            models: vec![model],
            ..Module::default()
        };
        assert!(obop_registry::check_module(&module).is_empty());
        let d = Arc::new(Dispatcher::new());
        d.register_crud(&module, &store);
        d.query_pushdown().set_strict(true);
        d.query_pushdown()
            .set_mode(if on_pg { Mode::On } else { Mode::Off });
        d.query_pushdown().set_text_rules(TextRules::Obop);
        let r = Rig {
            d,
            p,
            store,
            _db: db,
        };
        let who = admin();
        let stored = |id: &str| {
            let model = format!("{}_item", r.p);
            r.store.backend.get(&model, id).unwrap().unwrap()
        };
        let create = |input: Vec<(&str, Value)>| {
            let row = r.call(&who, "item", "create", m(input)).unwrap();
            match field(&row, "id") {
                Value::Text(s) => s.clone(),
                other => panic!("no id: {other:?}"),
            }
        };
        let list = Value::List(vec![t("a"), Value::Null]);
        let first = create(vec![
            ("price", t("1.0e1")),
            ("meta", Value::Null),
            ("tags", list),
        ]);
        let second = create(vec![("price", t("2.50"))]);
        let kept = stored(&first);
        assert_eq!(kept["price"], J::from("10"), "postgres {on_pg}");
        assert_eq!(kept.get("meta"), Some(&J::Null), "postgres {on_pg}");
        assert_eq!(kept["tags"], serde_json::json!(["a", null]));
        assert_eq!(stored(&second)["price"], J::from("2.50"));
        assert!(!stored(&second).contains_key("meta"), "postgres {on_pg}");
        // An update that sets a JSON null makes a key that was absent present.
        r.call(
            &who,
            "item",
            "update",
            m(vec![("id", t(&second)), ("meta", Value::Null)]),
        )
        .unwrap();
        assert_eq!(stored(&second).get("meta"), Some(&J::Null));
        // 2.50 before 10, as numbers.
        let page = r
            .search(&who, vec![("order", order(&[("price", false)]))])
            .unwrap();
        assert_eq!(ids(&page), [second.clone(), first.clone()]);
        let filter = Value::List(vec![m(vec![("field", t("meta")), ("op", t("is_null"))])]);
        let refused = r.search(&who, vec![("filter", filter)]).unwrap_err();
        assert!(refused.contains("cannot be filtered"), "{refused}");
    }
}

/// The ties of an order end at the key as a number for a typed model with an integer key, in
/// memory and in the database, so a keyset page of such a model follows the database's order and is
/// answered by it (the owner's ruling of 2026-12-02, Q176). Before, the ties ended at the key's
/// bytes and such a page was answered in memory.
#[test]
fn integer_key_ties_page_by_number_on_both_paths() {
    use obop_storage::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
    let keys = ["2", "10", "9", "100", "1", "20", "33", "7"];
    let want: Vec<String> = ["1", "2", "7", "9", "10", "20", "33", "100"]
        .iter()
        .map(ToString::to_string)
        .collect();
    for on_pg in [false, true] {
        let (store, db) = if on_pg {
            let Some(db) = obop_storage::testing::TestDb::new() else {
                eprintln!("OBOP_TEST_POSTGRES_URL is not set: the PostgreSQL half is skipped");
                continue;
            };
            (Store::open(db.url()).unwrap(), Some(db))
        } else {
            (Store::open("memory:").unwrap(), None)
        };
        let p = format!("pg{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
        let mut model = ModelDef {
            name: intern(&format!("{p}_item")),
            description: "d",
            read_group: U,
            write_group: U,
            access: None,
            fields: vec![f("n").kind(FieldKind::Number)],
            commands: vec![],
            ext: Default::default(),
        };
        let spec = TypedSpec::new(
            model.name,
            IdType::BigInt,
            IdDefault::None,
            vec![TypedField::new("n", PgType::BigInt)],
            vec![],
        )
        .unwrap();
        model.ext.typed = Some(obop_registry::TypedDecl(Arc::new(spec)));
        let module = Module {
            id: p.clone(),
            name: "Ties".into(),
            models: vec![model],
            ..Module::default()
        };
        assert!(obop_registry::check_module(&module).is_empty());
        let d = Arc::new(Dispatcher::new());
        d.register_crud(&module, &store);
        d.query_pushdown().set_strict(true);
        d.query_pushdown()
            .set_mode(if on_pg { Mode::On } else { Mode::Off });
        d.query_pushdown().set_text_rules(TextRules::Obop);
        d.query_pushdown().set_paging(false);
        let ops: Vec<Op> = keys
            .iter()
            .map(|k| Op::Insert {
                model: format!("{p}_item"),
                id: (*k).to_string(),
                fields: [("n".to_string(), J::from(1))].into_iter().collect(),
            })
            .collect();
        store.backend.apply(&ops).unwrap();
        let r = Rig {
            d,
            p,
            store,
            _db: db,
        };
        let who = admin();
        // Every record ties on `n`, so the order is the ties: ascending ids as numbers, whichever
        // way `n` is ordered, in every size of page.
        for desc in [false, true] {
            let base = vec![("order", order(&[("n", desc)]))];
            for limit in 1..=8 {
                assert_eq!(
                    chain(&r, &who, &base, limit).unwrap(),
                    want,
                    "pages of {limit}, desc {desc}, postgres {on_pg}"
                );
            }
        }
        // The same when the id is an order key of the call: the cursor then holds the key as a
        // number, and the next page reads it back.
        for desc in [false, true] {
            let base = vec![("order", order(&[("id", desc)]))];
            let mut by_id = want.clone();
            if desc {
                by_id.reverse();
            }
            for limit in 1..=8 {
                assert_eq!(
                    chain(&r, &who, &base, limit),
                    Ok(by_id.clone()),
                    "ordered by id, pages of {limit}, desc {desc}, postgres {on_pg}"
                );
            }
        }
        if on_pg {
            // The page after a cursor is the database's own, not the evaluator's.
            let first = r
                .search(
                    &who,
                    vec![("order", order(&[("n", false)])), ("limit", Value::Int(3))],
                )
                .unwrap();
            let cursor = next(&first).expect("more rows follow");
            pushdown::trace::LAST.with(|c| c.set(None));
            let second = r
                .search(
                    &who,
                    vec![
                        ("order", order(&[("n", false)])),
                        ("limit", Value::Int(3)),
                        ("after", Value::Text(cursor)),
                    ],
                )
                .unwrap();
            assert_eq!(ids(&second), want[3..6]);
            assert_eq!(
                pushdown::trace::LAST.with(|c| c.get()),
                Some(pushdown::Strategy::Push)
            );
        }
    }
}

fn gen_base(r: &mut Rng) -> Vec<(&'static str, Value)> {
    const KEYS: [&str; 7] = ["title", "n", "d", "dec", "st", "flag", "id"];
    let mut keys: Vec<(&str, bool)> = Vec::new();
    for _ in 0..=r.below(5) {
        let k = *r.pick(&KEYS);
        if !keys.iter().any(|(x, _)| *x == k) {
            keys.push((k, r.chance(50)));
        }
    }
    let mut base = vec![("order", order(&keys))];
    if r.chance(40) {
        let cond = match r.below(3) {
            0 => m(vec![
                ("field", t("n")),
                ("op", t("gte")),
                ("value", Value::Int(r.below(4) as i64)),
            ]),
            1 => m(vec![
                ("field", t("title")),
                ("op", t("is_null")),
                ("value", Value::Bool(false)),
            ]),
            _ => m(vec![
                ("field", t("st")),
                ("op", t("ne")),
                ("value", t(OPTS[r.below(4)])),
            ]),
        };
        base.push(("filter", Value::List(vec![cond])));
    }
    if r.chance(30) {
        base.push(("lang", t(["sv", "de", "en"][r.below(3)])));
    }
    base
}

fn per_run(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

#[test]
fn keyset_pages_equal_oracle_property() {
    // The engine path (memory) under obop's own text rules.
    let r = memory(300);
    let who = admin();
    let mut g = Rng(0x0D78_0001);
    for k in 0..per_run("OBOP_PAGING_PER_RUN", 120) {
        let base = gen_base(&mut g);
        let limit = 1 + g.below(13) as i64;
        let want = whole(&r, &who, &base);
        assert_eq!(
            chain(&r, &who, &base, limit).unwrap(),
            want,
            "query {k}: {base:?} in pages of {limit}"
        );
    }
}

/// The pushed path and the evaluator under both text rules: the pages chained through `next`
/// equal the unpaged answer of the evaluator (under the database's rules, the evaluator that asks
/// the database for text order, which a test forces).
#[test]
fn keyset_pushed_pages_equal_oracle_property() {
    let Some(r) = pg(400) else { return };
    let who = admin();
    for rules in ["obop", "database", "und-x-icu"] {
        let tr = match rules {
            "obop" => TextRules::Obop,
            c => TextRules::Database(obop_storage::spec::CollName::new(c).unwrap()),
        };
        r.d.query_pushdown().set_text_rules(tr);
        r.d.query_pushdown().set_mode(Mode::On);
        // A collation the server lacks falls back to obop's rules and is not what this checks.
        let caps = r.d.query_pushdown().caps(&*r.store.backend);
        if let TextRules::Database(c) = r.d.query_pushdown().text_rules()
            && !caps.follows(&c)
        {
            eprintln!("the collation {c} is not here: skipped");
            continue;
        }
        let mut g = Rng(0x0D78_0002);
        for k in 0..per_run("OBOP_PAGING_PER_RUN", 120) {
            let base = gen_base(&mut g);
            let limit = 1 + g.below(13) as i64;
            pushdown::force::ORACLE.with(|c| c.set(true));
            let want = whole(&r, &who, &base);
            pushdown::force::ORACLE.with(|c| c.set(false));
            let got = chain(&r, &who, &base, limit).unwrap();
            assert_eq!(
                got, want,
                "{rules}, query {k}: {base:?} in pages of {limit}"
            );
            // The same cursors through the evaluator, which asks the database for text order.
            pushdown::force::ORACLE.with(|c| c.set(true));
            let in_memory = chain(&r, &who, &base, limit).unwrap();
            pushdown::force::ORACLE.with(|c| c.set(false));
            assert_eq!(
                in_memory, want,
                "{rules}, query {k} in memory: {base:?} in pages of {limit}"
            );
        }
        // The pages were pushed, not answered in memory.
        pushdown::trace::LAST.with(|c| c.set(None));
        r.search(
            &who,
            vec![("order", order(&[("n", false)])), ("limit", Value::Int(3))],
        )
        .unwrap();
        assert_eq!(
            pushdown::trace::LAST.with(|c| c.get()),
            Some(pushdown::Strategy::Push),
            "{rules}"
        );
    }
}

#[test]
fn keyset_arms_mutant_is_caught() {
    let Some(r) = pg(200) else { return };
    let who = admin();
    r.d.query_pushdown().set_mode(Mode::On);
    let base = vec![("order", order(&[("n", false)]))];
    let want = whole(&r, &who, &base);
    assert_eq!(chain(&r, &who, &base, 7).unwrap(), want);
    mutants::set(Some(Mutant::KeysetInclusive));
    let got = chain(&r, &who, &base, 7);
    mutants::set(None);
    assert_ne!(
        got.unwrap(),
        want,
        "the inclusive tie arm repeats the last row of a page"
    );
}

// ---- caps and the switch -------------------------------------------------------------------

#[test]
fn offset_cap_names_after() {
    let r = memory(30);
    let who = admin();
    // Off: an offset of any size is as it was.
    let off = r
        .search(
            &who,
            vec![("limit", Value::Int(5)), ("offset", Value::Int(20_000))],
        )
        .unwrap();
    assert!(ids(&off).is_empty());
    r.d.query_pushdown().set_paging(true);
    assert!(
        r.search(
            &who,
            vec![("limit", Value::Int(5)), ("offset", Value::Int(10_000))]
        )
        .is_ok()
    );
    let e = r
        .search(
            &who,
            vec![("limit", Value::Int(5)), ("offset", Value::Int(10_001))],
        )
        .unwrap_err();
    assert!(
        e.starts_with("offset_too_large:") && e.contains("after"),
        "{e}"
    );
    let e = r
        .call(
            &who,
            "item",
            "list",
            m(vec![("offset", Value::Int(10_001))]),
        )
        .unwrap_err();
    assert!(e.starts_with("offset_too_large:"), "{e}");
}

#[test]
fn offset_with_after_refused() {
    let r = memory(30);
    let who = admin();
    let base = vec![("order", order(&[("n", false)])), ("limit", Value::Int(3))];
    let cursor = next(&r.search(&who, base.clone()).unwrap()).unwrap();
    for paging in [false, true] {
        r.d.query_pushdown().set_paging(paging);
        let mut i = base.clone();
        i.push(("after", Value::Text(cursor.clone())));
        i.push(("offset", Value::Int(2)));
        let e = r.search(&who, i).unwrap_err();
        assert!(e.contains("offset cannot be used with after"), "{e}");
        // `after` without `limit` is refused too.
        let e = r
            .search(
                &who,
                vec![
                    ("order", order(&[("n", false)])),
                    ("after", Value::Text(cursor.clone())),
                ],
            )
            .unwrap_err();
        assert!(e.starts_with("limit_required:"), "{e}");
    }
}

#[test]
fn unbounded_list_20000_ok_20001_refused() {
    let r = memory(20_000);
    let who = admin();
    let rows = |v: Result<Value, String>| match v.unwrap() {
        Value::List(l) => l.len(),
        other => panic!("{other:?}"),
    };
    r.d.query_pushdown().set_paging(true);
    assert_eq!(rows(r.call(&who, "item", "list", m(vec![]))), 20_000);
    r.store
        .backend
        .apply(&[Op::Insert {
            model: format!("{}_item", r.p),
            id: "zzz".into(),
            fields: Default::default(),
        }])
        .unwrap();
    let e = r.call(&who, "item", "list", m(vec![])).unwrap_err();
    assert!(
        e.starts_with("limit_required:") && e.contains("limit"),
        "{e}"
    );
    let e = r.search(&who, vec![]).unwrap_err();
    assert!(e.starts_with("limit_required:"), "{e}");
    // A limit is the way out, and an aggregate needs none.
    assert_eq!(
        rows(r.call(&who, "item", "list", m(vec![("limit", Value::Int(10))]))),
        10
    );
    // The cap is a setting: 0 is no cap.
    r.d.query_pushdown().set_candidate_cap(0);
    assert_eq!(rows(r.call(&who, "item", "list", m(vec![]))), 20_001);
    r.d.query_pushdown()
        .set_candidate_cap(pushdown::DEFAULT_CANDIDATE_CAP);
    // With the switch off nothing is refused.
    r.d.query_pushdown().set_paging(false);
    assert_eq!(rows(r.call(&who, "item", "list", m(vec![]))), 20_001);
}

#[test]
fn list_refuses_after_with_use_search() {
    let r = memory(10);
    let who = admin();
    for (k, v) in [
        ("after", t("x")),
        ("total", t("none")),
        ("updated_since", t("2026-01-01T00:00:00.000000Z")),
        ("include_deleted", Value::Bool(true)),
    ] {
        let e = r.call(&who, "item", "list", m(vec![(k, v)])).unwrap_err();
        assert!(e.starts_with("use_search:") && e.contains(k), "{k}: {e}");
        let c = errors::classify(&CallError::Handler(e));
        assert_eq!((c.status, c.code), (400, "use_search"));
    }
    // list stays a bare array.
    assert!(matches!(
        r.call(&who, "item", "list", m(vec![("limit", Value::Int(3))])).unwrap(),
        Value::List(l) if l.len() == 3
    ));
}

#[test]
fn default_order_unchanged_without_limit() {
    let r = memory(40);
    let who = admin();
    let insertion: Vec<String> = match r.call(&who, "item", "list", m(vec![])).unwrap() {
        Value::List(l) => l
            .iter()
            .map(|x| match field(x, "id") {
                Value::Text(s) => s.clone(),
                _ => panic!(),
            })
            .collect(),
        other => panic!("{other:?}"),
    };
    let mut by_id = insertion.clone();
    by_id.sort();
    assert_ne!(
        insertion, by_id,
        "the test data must not be inserted in id order"
    );
    for paging in [false, true] {
        r.d.query_pushdown().set_paging(paging);
        // No limit, offset or after: insertion order, as ever.
        let again = ids(&r.search(&who, vec![]).unwrap());
        assert_eq!(again, insertion, "paging {paging}");
        // A call that pages follows the id when the switch is on, and keeps insertion order off.
        let page = ids(&r.search(&who, vec![("limit", Value::Int(40))]).unwrap());
        assert_eq!(
            page,
            if paging {
                by_id.clone()
            } else {
                insertion.clone()
            },
            "paging {paging}"
        );
    }
}

#[test]
fn total_modes_and_estimate_flag() {
    let r = memory(30);
    let who = admin();
    let total = |mode: &str| {
        let v = r
            .search(&who, vec![("limit", Value::Int(5)), ("total", t(mode))])
            .unwrap();
        (
            field(&v, "total").clone(),
            field(&v, "total_is_estimate").clone(),
        )
    };
    assert_eq!(total("exact"), (Value::Int(30), Value::Null));
    assert_eq!(total("none"), (Value::Null, Value::Null));
    // In memory an estimate is exact.
    assert_eq!(total("estimate"), (Value::Int(30), Value::Null));
    let e = r
        .search(&who, vec![("total", t("approximately"))])
        .unwrap_err();
    assert!(e.contains("total must be"), "{e}");
    // The default is exact.
    let v = r.search(&who, vec![("limit", Value::Int(5))]).unwrap();
    assert_eq!(field(&v, "total"), &Value::Int(30));
}

#[test]
fn total_estimate_on_postgres() {
    let Some(r) = pg(120) else { return };
    let who = admin();
    r.d.query_pushdown().set_mode(Mode::On);
    r.d.query_pushdown().set_paging(true);
    let ask = |mode: &str| {
        r.search(&who, vec![("limit", Value::Int(5)), ("total", t(mode))])
            .unwrap()
    };
    // Below 50,000 the exact total is exact and says nothing about estimates.
    let v = ask("exact");
    assert_eq!(
        (field(&v, "total"), field(&v, "total_is_estimate")),
        (&Value::Int(120), &Value::Null)
    );
    assert_eq!(field(&ask("none"), "total"), &Value::Null);
    let v = ask("estimate");
    assert_eq!(field(&v, "total_is_estimate"), &Value::Bool(true));
    assert!(matches!(field(&v, "total"), Value::Int(_)));
    // Above it the planner's estimate answers, flagged.
    let more: Vec<Op> = (0..50_100)
        .map(|i| Op::Insert {
            model: format!("{}_item", r.p),
            id: format!("big{i:06}"),
            fields: [("n".to_string(), J::from(i % 7))].into_iter().collect(),
        })
        .collect();
    for chunk in more.chunks(2000) {
        r.store.backend.apply(chunk).unwrap();
    }
    let _ = r.store.backend.count(&format!("{}_item", r.p));
    let v = ask("exact");
    assert_eq!(field(&v, "total_is_estimate"), &Value::Bool(true), "{v:?}");
    match field(&v, "total") {
        Value::Int(n) => assert!(*n >= 50_001, "{n}"),
        other => panic!("{other:?}"),
    }
}

// ---- hidden rows ---------------------------------------------------------------------------

#[test]
fn hidden_rows_never_in_pages_or_next() {
    let r = memory(0);
    let store = &r.store;
    let ids_all = seed(store, &r.p, "note", 80, 11, &["ann", "bob", "cy"]);
    let who = user("ann");
    let all_ann: Vec<String> = {
        let mut v: Vec<String> = ids_all
            .iter()
            .filter(|id| {
                matches!(
                    store.backend.get(&format!("{}_note", r.p), id).unwrap().unwrap().get("owner"),
                    Some(J::String(o)) if o == "ann"
                )
            })
            .cloned()
            .collect();
        v.sort();
        v
    };
    assert!(!all_ann.is_empty() && all_ann.len() < 80);
    let mut got = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let mut i = vec![("order", order(&[("id", false)])), ("limit", Value::Int(4))];
        if let Some(a) = &after {
            i.push(("after", Value::Text(a.clone())));
        }
        let page = r.call(&who, "note", "search", m(i)).unwrap();
        // The total counts what ann can see, nothing else.
        assert_eq!(field(&page, "total"), &Value::Int(all_ann.len() as i64));
        got.extend(ids(&page));
        match next(&page) {
            Some(n) => {
                // A cursor made from ann's last row names a row of ann's.
                let ring = r.d.query_pushdown().cursor_ring();
                let plain = ring
                    .open(&format!("cursor:v1:{}_note:ann", r.p), &n)
                    .unwrap();
                let body: J = serde_json::from_slice(&plain).unwrap();
                assert!(all_ann.contains(&body["i"].as_str().unwrap().to_string()));
                after = Some(n);
            }
            None => break,
        }
    }
    assert_eq!(got, all_ann);
    // The administrator sees every row through the same pages.
    let all = chain_note(&r, &admin());
    assert_eq!(all.len(), 80);
}

fn chain_note(r: &Rig, who: &Principal) -> Vec<String> {
    let mut out = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let mut i = vec![("order", order(&[("n", false)])), ("limit", Value::Int(9))];
        if let Some(a) = &after {
            i.push(("after", Value::Text(a.clone())));
        }
        let page = r.call(who, "note", "search", m(i)).unwrap();
        out.extend(ids(&page));
        match next(&page) {
            Some(n) => after = Some(n),
            None => return out,
        }
    }
}

// ---- incremental reads ---------------------------------------------------------------------

#[test]
fn updated_since_refused_until_d75() {
    let r = memory(5);
    let who = admin();
    let e = r
        .search(
            &who,
            vec![("updated_since", t("2026-01-01T00:00:00.000000Z"))],
        )
        .unwrap_err();
    assert_eq!(
        e,
        "updated_since needs the system field updated_at, which this model does not have yet (D75)"
    );
    let e = r
        .search(&who, vec![("include_deleted", Value::Bool(true))])
        .unwrap_err();
    assert!(e.contains("include_deleted"), "{e}");
}

/// A tracked model (`ext.system_fields`) with `updated_at` values written by hand: the filter,
/// the fixed order and `next_since`.
#[test]
fn updated_since_on_a_tracked_model() {
    let p = format!("pg{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
    let def = ModelDef {
        name: intern(&format!("{p}_log")),
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![f("title")],
        commands: vec![],
        ext: Default::default(),
    }
    .with_system_fields();
    assert!(def.ext.system_fields);
    let module = Module {
        id: p.clone(),
        name: "Tracked".into(),
        models: vec![def],
        ..Module::default()
    };
    let store = Store::open("memory:").unwrap();
    let d = Arc::new(Dispatcher::new());
    d.register_crud(&module, &store);
    d.query_pushdown().set_sync_overlap_ms(1_000);
    let at = |s: &str| J::from(format!("2026-03-0{s}T10:00:00.000000Z"));
    let ops: Vec<Op> = [("c", "3"), ("a", "1"), ("b", "2"), ("d", "2"), ("e", "4")]
        .iter()
        .map(|(id, day)| Op::Insert {
            model: format!("{p}_log"),
            id: (*id).into(),
            fields: [
                ("title".to_string(), J::from(*id)),
                ("updated_at".to_string(), at(day)),
            ]
            .into_iter()
            .collect(),
        })
        .collect();
    store.backend.apply(&ops).unwrap();
    let who = admin();
    let call = |input: Vec<(&str, Value)>| {
        d.call(
            Surface::Rest,
            &who,
            &mut Vault::new(),
            &format!("{p}_log.search"),
            &m(input),
        )
        .map(|r| r.value)
        .map_err(|e| text_of(&e))
    };
    let since = Value::Text("2026-03-02T00:00:00.000000Z".into());
    // Changed at or after the instant, in the order (updated_at, id): a is too old.
    let v = call(vec![
        ("updated_since", since.clone()),
        ("limit", Value::Int(2)),
    ])
    .unwrap();
    assert_eq!(ids(&v), ["b", "d"]);
    let cursor = next(&v).expect("two more");
    assert!(
        matches!(field(&v, "next_since"), Value::Null),
        "only the last page says it"
    );
    let v = call(vec![
        ("updated_since", since.clone()),
        ("limit", Value::Int(2)),
        ("after", Value::Text(cursor)),
    ])
    .unwrap();
    assert_eq!(ids(&v), ["c", "e"]);
    assert_eq!(field(&v, "next"), &Value::Null);
    // The watermark is the clock at the first page minus the overlap, and it is an instant.
    let Value::Text(ns) = field(&v, "next_since") else {
        panic!("a last page carries next_since: {v:?}")
    };
    assert!(obop_storage::sysfields::parse_micros(ns).is_some(), "{ns}");
    // The order is fixed by the call.
    let e = call(vec![
        ("updated_since", since.clone()),
        ("order", order(&[("title", false)])),
    ])
    .unwrap_err();
    assert!(e.contains("fixes the order"), "{e}");
    let e = call(vec![("updated_since", t("yesterday"))]).unwrap_err();
    assert!(e.contains("must be an instant"), "{e}");
    // Tombstones are not built.
    let e = call(vec![
        ("updated_since", since),
        ("include_deleted", Value::Bool(true)),
    ])
    .unwrap_err();
    assert!(e.contains("include_deleted"), "{e}");
}

/// D78 Decision 9: `next_since` is read from the store's clock, the clock the stamps of
/// `updated_at` come from, never from the engine's. With the engine clock an hour ahead and an
/// hour behind (the overlap set to 0, so the answer is exact), a client that resumes from each
/// `next_since` gets every change once: none is lost and none comes back. On memory, SQLite and,
/// with `OBOP_TEST_POSTGRES_URL`, PostgreSQL, with the pushdown off and on.
#[test]
fn next_since_follows_the_store_clock_not_a_skewed_engine_clock() {
    let mut stores: Vec<(&str, Store, Option<obop_storage::testing::TestDb>)> = vec![
        ("memory", Store::open("memory:").unwrap(), None),
        ("sqlite", Store::open("sqlite::memory:").unwrap(), None),
    ];
    match obop_storage::testing::TestDb::new() {
        Some(db) => {
            let store = Store::open(db.url()).unwrap();
            stores.push(("postgresql", store, Some(db)));
        }
        None => eprintln!(
            "SKIPPED (not run): OBOP_TEST_POSTGRES_URL is not set, so the PostgreSQL leg of the \
             next_since clock test did not run"
        ),
    }
    for (kind, store, _db) in &stores {
        for skew in [3_600i64, -3_600] {
            for mode in [Mode::Off, Mode::On] {
                resume_round(kind, store, skew, mode);
            }
        }
    }
}

/// One client's reads of a tracked model, each from the `next_since` of the one before, around
/// writes the store stamps, with the engine clock `skew_s` seconds away from the host's.
fn resume_round(kind: &str, store: &Store, skew_s: i64, mode: Mode) {
    let p = format!("ns{}", &uuid::Uuid::now_v7().simple().to_string()[20..]);
    let model = format!("{p}_log");
    let def = ModelDef {
        name: intern(&model),
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![f("title")],
        commands: vec![],
        ext: Default::default(),
    }
    .with_system_fields();
    let module = Module {
        id: p.clone(),
        name: "Tracked".into(),
        models: vec![def],
        ..Module::default()
    };
    let d = Arc::new(Dispatcher::new());
    d.register_crud(&module, store);
    // The store stamps this model (nothing in core tracks a model yet, D75).
    store.backend.track(
        &model,
        obop_storage::Track {
            history: false,
            ..Default::default()
        },
    );
    d.query_pushdown().set_mode(mode);
    d.query_pushdown().set_sync_overlap_ms(0);
    let host_s = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    };
    d.set_clock(Arc::new(move || host_s() + skew_s));
    let who = admin();
    let call = |command: &str, input: Vec<(&str, Value)>| {
        d.call(
            Surface::Rest,
            &who,
            &mut Vault::new(),
            &format!("{model}.{command}"),
            &m(input),
        )
        .map(|r| r.value)
        .unwrap_or_else(|e| panic!("{kind}: {command}: {}", text_of(&e)))
    };
    let create = |title: &str| match field(&call("create", vec![("title", t(title))]), "id") {
        Value::Text(id) => id.clone(),
        other => panic!("{kind}: create answered no id: {other:?}"),
    };
    let label = format!("{kind}, engine clock {skew_s:+} s, pushdown {mode:?}");
    // Read from `since`: the ids of the changes, and the next watermark.
    let read = |since: &str| {
        let v = call("search", vec![("updated_since", t(since))]);
        let Value::Text(ns) = field(&v, "next_since") else {
            panic!("{label}: a last page carries next_since: {v:?}")
        };
        let mut got = ids(&v);
        got.sort();
        (got, ns.clone())
    };
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    let a = create("a");
    let (got, ns1) = read("2000-01-01T00:00:00.000000Z");
    assert_eq!(got, [a.as_str()], "{label}: the first read");
    let b = create("b");
    let (got, ns2) = read(&ns1);
    assert_eq!(
        got,
        [b.as_str()],
        "{label}: b is not lost and a does not come back"
    );
    call(
        "update",
        vec![("id", Value::Text(a.clone())), ("title", t("a2"))],
    );
    let c = create("c");
    let (got, ns3) = read(&ns2);
    assert_eq!(got, sorted(vec![a, c]), "{label}: the update of a and c");
    let (got, ns4) = read(&ns3);
    assert!(got.is_empty(), "{label}: nothing comes back: {got:?}");
    assert!(ns4 >= ns3, "{label}: the watermark does not go back");
    // Every watermark is on the store's clock: within minutes of the host, an hour away from
    // the engine.
    let host_us = host_s() * 1_000_000;
    for ns in [&ns1, &ns2, &ns3, &ns4] {
        let at = obop_storage::sysfields::parse_micros(ns).expect("an instant");
        assert!(
            (at - host_us).abs() < 600_000_000,
            "{label}: next_since {ns} is not on the store's clock"
        );
    }
}
