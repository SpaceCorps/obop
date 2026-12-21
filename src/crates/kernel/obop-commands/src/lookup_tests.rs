//! D76 package Q9: the lookups by value that read a whole model (the public site's `find_by`, the
//! token lookup of a receipt, the sequence backfill, the sweep of expired idempotency answers)
//! read only the records they want when `OBOP_QUERY_PUSHDOWN` is on, on a real PostgreSQL
//! server, and answer exactly what the whole-model read answers.
//!
//! The proof is a count. The store sits behind `Flaky`, which tallies every record the layers
//! above are handed (`Reads::rows_read`), by `list`, `scan`, `find`, `query`, `scan_query` or
//! `find_in`. With the switch off a lookup in a model of 3,000 records is handed 3,000. With it
//! on, it is handed the records that match: one, or a handful. The plan of the statement (that
//! the database reads an index and not the model) is proven in `obop-storage`
//! (`pg_lookup_tests`). The tests return early, saying so, when `OBOP_TEST_POSTGRES_URL` is not
//! set.

use crate::public::{
    Lookup, PublicApi, PublicRead, PublicReceipt, PublicSpec, PublicSubmit, Receipt,
};
use crate::pushdown::{self, Mode};
use crate::{Dispatcher, Principal, Store, Surface, Value, Vault};
use obop_registry::{CommandDef, FieldDef, ModelDef, Module, Reset, intern};
use obop_storage::Op;
use obop_storage::testing::{Flaky, Reads, TestDb};
use obop_types::DataClass;
use serde_json::{Value as J, json};
use std::sync::Arc;

const U: &str = "lk.user";
const SIZE: usize = 3_000;

fn f(name: &'static str) -> FieldDef {
    FieldDef::new(name, "d", DataClass::None, false, U)
}

fn model(name: &str, fields: Vec<FieldDef>, commands: Vec<CommandDef>) -> ModelDef {
    ModelDef {
        name: intern(name),
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields,
        commands,
        ext: Default::default(),
    }
}

/// A page with a slug, an order with a receipt token and its lines, a ticket with a number.
fn module(p: &str) -> Module {
    let n = |s: &str| format!("{p}_{s}");
    Module {
        id: p.into(),
        name: "L".into(),
        models: vec![
            model(
                &n("page"),
                vec![
                    f("title"),
                    f("slug"),
                    f("state").select(&["draft", "published", "archived"]),
                ],
                vec![],
            ),
            model(
                &n("order"),
                vec![
                    f("label"),
                    FieldDef::new("token", "d", DataClass::Secret, false, U),
                ],
                vec![],
            ),
            model(
                &n("line"),
                vec![f("name"), f("order_id").reference(intern(&n("order")))],
                vec![],
            ),
            model(
                &n("ticket"),
                vec![
                    f("number").sequence("T-{seq}", false, Reset::Never),
                    f("subject"),
                ],
                vec![],
            ),
        ],
        network_destinations: vec![],
        description: String::new(),
        translations: Default::default(),
        meta: Default::default(),
    }
}

fn specs(p: &str) -> Vec<PublicSpec> {
    let n = |s: &str| format!("{p}_{s}");
    vec![
        PublicSpec {
            model: n("page"),
            read: Some(PublicRead {
                published_field: "state".into(),
                published_value: Some("published".into()),
                gone_value: Some("archived".into()),
                fields: vec!["title".into(), "slug".into()],
                order_by: None,
                order_desc: false,
            }),
            ..Default::default()
        },
        PublicSpec {
            model: n("order"),
            submit: Some(PublicSubmit {
                fields: vec!["label".into()],
                rate_limit_per_hour: 100,
            }),
            receipt: Some(PublicReceipt {
                token_field: Some("token".into()),
                parent_field: None,
                fields: vec!["label".into()],
            }),
            ..Default::default()
        },
        PublicSpec {
            model: n("line"),
            receipt: Some(PublicReceipt {
                token_field: None,
                parent_field: Some("order_id".into()),
                fields: vec!["name".into()],
            }),
            ..Default::default()
        },
    ]
}

struct Rig {
    d: Arc<Dispatcher>,
    store: Store,
    flaky: Arc<Flaky>,
    api: PublicApi,
    p: String,
    _db: TestDb,
}

impl Rig {
    fn model(&self, s: &str) -> String {
        format!("{}_{s}", self.p)
    }

    fn insert(&self, model: &str, docs: Vec<(String, J)>) {
        let model = self.model(model);
        let ops: Vec<Op> = docs
            .into_iter()
            .map(|(id, d)| Op::Insert {
                model: model.clone(),
                id,
                fields: match d {
                    J::Object(m) => m,
                    _ => panic!("an object"),
                },
            })
            .collect();
        for chunk in ops.chunks(500) {
            self.store.backend.apply(chunk).unwrap();
        }
    }

    fn mode(&self, m: Mode) {
        self.d.query_pushdown().set_mode(m);
    }

    /// What `f` is handed from the store, with the switch at `mode`.
    fn counted<T>(&self, mode: Mode, f: impl FnOnce() -> T) -> (T, Reads) {
        self.mode(mode);
        self.flaky.reset_reads();
        let out = f();
        let reads = self.flaky.reads();
        self.mode(Mode::Off);
        (out, reads)
    }
}

fn rig() -> Option<Rig> {
    let Some(db) = TestDb::new() else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the lookup test is skipped");
        return None;
    };
    let flaky = Flaky::new(obop_storage::open(db.url()).unwrap());
    let store = Store::over(obop_storage::guarded(flaky.clone()));
    let p = format!("lk{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
    let d = Arc::new(Dispatcher::new());
    let m = module(&p);
    let v = obop_registry::check_module(&m);
    assert!(v.is_empty(), "{v:?}");
    d.register_crud(&m, &store);
    d.register_public(&p, specs(&p)).unwrap();
    d.query_pushdown().set_strict(true);
    d.query_pushdown().set_mode(Mode::Off);
    let api = PublicApi::new(d.clone(), store.clone());
    Some(Rig {
        d,
        store,
        flaky,
        api,
        p,
        _db: db,
    })
}

fn who() -> Principal {
    Principal::user(&format!("u-{}", uuid::Uuid::now_v7().simple()), &[U])
}

// ---- the public site ------------------------------------------------------------------------

#[test]
fn find_by_reads_the_records_with_the_slug_and_no_others() {
    let Some(r) = rig() else { return };
    // The shadow counters are process-wide: take turns with the other tests that read them.
    let _turn = crate::pushdown_tests::COUNTERS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut docs: Vec<(String, J)> = (0..SIZE)
        .map(|i| {
            (
                format!("page-{i:05}"),
                json!({"title": format!("T{i}"), "slug": format!("s{i}"), "state": "published"}),
            )
        })
        .collect();
    // A slug that several records hold: a draft first, then a published page; an archived one;
    // a draft alone; and values that are near misses of a slug.
    docs.push(("dup-1".into(), json!({"slug": "dup", "state": "draft"})));
    docs.push((
        "dup-2".into(),
        json!({"slug": "dup", "state": "published", "title": "Two"}),
    ));
    docs.push((
        "dup-3".into(),
        json!({"slug": "dup", "state": "published", "title": "Three"}),
    ));
    docs.push(("old-1".into(), json!({"slug": "old", "state": "archived"})));
    docs.push(("old-2".into(), json!({"slug": "old", "state": "draft"})));
    docs.push((
        "only-draft".into(),
        json!({"slug": "draft-only", "state": "draft"}),
    ));
    docs.push(("odd-1".into(), json!({"slug": "S1", "state": "published"})));
    docs.push(("odd-2".into(), json!({"slug": "s1 ", "state": "published"})));
    docs.push(("odd-3".into(), json!({"slug": 5, "state": "published"})));
    docs.push(("odd-4".into(), json!({"slug": "", "state": "published"})));
    docs.push((
        "odd-5".into(),
        json!({"slug": "caf\u{e9}", "state": "published"}),
    ));
    docs.push((
        "odd-6".into(),
        json!({"slug": "cafe\u{301}", "state": "published"}),
    ));
    r.insert("page", docs);
    let page = r.model("page");
    let values = [
        "s0",
        "s1",
        "s2999",
        "dup",
        "old",
        "draft-only",
        "S1",
        "s1 ",
        "5",
        "",
        "caf\u{e9}",
        "cafe\u{301}",
        "missing",
        "s1\0",
        "DUP",
        "%",
        "_",
    ];
    let shadow_before = pushdown::metrics();
    for v in values {
        let (want, off) = r.counted(Mode::Off, || r.api.find_by(&page, "slug", v));
        let (got, on) = r.counted(Mode::On, || r.api.find_by(&page, "slug", v));
        let (shadow, _) = r.counted(Mode::Shadow, || r.api.find_by(&page, "slug", v));
        assert_eq!(want, got, "{v:?}");
        assert_eq!(want, shadow, "{v:?}");
        assert!(off.rows_read() >= SIZE as u64, "{v:?} {off:?}");
        assert_eq!(on.lists + on.scans + on.finds, 0, "{v:?} {on:?}");
        assert!(
            on.rows_read() <= 3,
            "{v:?} read {} records: {on:?}",
            on.rows_read()
        );
    }
    let shadow_after = pushdown::metrics();
    assert_eq!(
        shadow_after.shadow_different,
        shadow_before.shadow_different
    );
    assert_eq!(shadow_after.shadow_failed, shadow_before.shadow_failed);
    assert!(shadow_after.shadow_same > shadow_before.shadow_same);
    // The first published one of several, a draft before it, and what is gone.
    r.mode(Mode::On);
    assert!(
        matches!(r.api.find_by(&page, "slug", "dup"), Ok(Lookup::Found(rec)) if rec.id == "dup-2")
    );
    assert!(matches!(
        r.api.find_by(&page, "slug", "old"),
        Ok(Lookup::Gone)
    ));
    assert!(matches!(
        r.api.find_by(&page, "slug", "draft-only"),
        Ok(Lookup::NotFound)
    ));
    assert!(
        matches!(r.api.find_by(&page, "slug", "s1"), Ok(Lookup::Found(rec)) if rec.id == "page-00001")
    );
    // A field that is not public is still refused before anything is read.
    assert!(r.api.find_by(&page, "state", "published").is_err());
    r.mode(Mode::Off);
}

fn token(i: usize) -> String {
    format!(
        "{i:08x}{:056x}",
        (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
    )
}

fn lines_of(rec: &Receipt) -> Vec<(String, Vec<String>)> {
    rec.children
        .iter()
        .map(|(m, rows)| (m.clone(), rows.iter().map(|x| x.id.clone()).collect()))
        .collect()
}

#[test]
fn a_receipt_reads_the_order_and_its_lines_and_no_others() {
    let Some(r) = rig() else { return };
    // The shadow counters are process-wide: take turns with the other tests that read them.
    let _turn = crate::pushdown_tests::COUNTERS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let orders: Vec<(String, J)> = (0..SIZE)
        .map(|i| {
            (
                format!("order-{i:05}"),
                json!({"label": format!("L{i}"), "token": token(i)}),
            )
        })
        .collect();
    r.insert("order", orders);
    let mut lines: Vec<(String, J)> = Vec::new();
    for i in 0..SIZE {
        for k in 0..3 {
            lines.push((
                format!("line-{i:05}-{k}"),
                json!({"name": format!("N{k}"), "order_id": format!("order-{i:05}")}),
            ));
        }
    }
    // A line that points at nothing, one that points at a number, and one without a parent.
    lines.push((
        "line-orphan".into(),
        json!({"name": "x", "order_id": "order-99999"}),
    ));
    lines.push(("line-number".into(), json!({"name": "x", "order_id": 5})));
    lines.push(("line-none".into(), json!({"name": "x"})));
    r.insert("line", lines);
    let order = r.model("order");
    let wrong = [
        token(7).to_uppercase(),
        format!("{} ", token(7)),
        token(SIZE + 1),
        "x".repeat(31),
        "x".repeat(129),
        String::new(),
        format!("{}\0", token(7)),
    ];
    let right = [token(0), token(1234), token(SIZE - 1)];
    let shadow_before = pushdown::metrics();
    for t in right.iter().chain(wrong.iter()) {
        let (want, off) = r.counted(Mode::Off, || r.api.receipt(&order, t).unwrap());
        let (got, on) = r.counted(Mode::On, || r.api.receipt(&order, t).unwrap());
        let (shadow, _) = r.counted(Mode::Shadow, || r.api.receipt(&order, t).unwrap());
        assert_eq!(want, got);
        assert_eq!(want, shadow);
        assert_eq!(on.lists + on.scans + on.finds, 0, "{on:?}");
        match &got {
            Some(rec) => {
                assert!(off.rows_read() >= (SIZE * 4) as u64, "{off:?}");
                assert_eq!(lines_of(rec)[0].1.len(), 3);
                // The order and its three lines: four records of 12,000.
                assert_eq!(on.rows_read(), 4, "{on:?}");
            }
            None => assert!(on.rows_read() == 0, "a wrong token reads nothing: {on:?}"),
        }
    }
    let shadow_after = pushdown::metrics();
    assert_eq!(
        shadow_after.shadow_different,
        shadow_before.shadow_different
    );
    assert_eq!(shadow_after.shadow_failed, shadow_before.shadow_failed);
    assert!(shadow_after.shadow_same > shadow_before.shadow_same);
    let (found, _) = r.counted(Mode::On, || r.api.receipt(&order, &right[1]).unwrap());
    let found = found.unwrap();
    assert_eq!(found.record.id, "order-01234");
    assert_eq!(
        lines_of(&found)[0].1,
        ["line-01234-0", "line-01234-1", "line-01234-2"]
    );
}

// ---- the sequence backfill ------------------------------------------------------------------

#[test]
fn the_backfill_reads_the_records_that_need_a_number_and_a_second_run_reads_none() {
    let Some(r) = rig() else { return };
    let ticket = r.model("ticket");
    let mut docs: Vec<(String, J)> = Vec::new();
    for i in 0..SIZE {
        docs.push((
            format!("t-{i:05}"),
            json!({"number": format!("T-{}", i + 1), "subject": "x"}),
        ));
    }
    // Twelve that need one, of every kind of "no number": missing, null, empty, a number, a list.
    for i in 0..12usize {
        let d = match i % 6 {
            0 => json!({"subject": "m"}),
            1 => json!({"subject": "n", "number": null}),
            2 => json!({"subject": "e", "number": ""}),
            3 => json!({"subject": "i", "number": 7 + i}),
            4 => json!({"subject": "l", "number": [format!("T-9{i}")]}),
            _ => json!({"subject": "o", "number": {"a": i}}),
        };
        docs.push((format!("u-{i:02}"), d));
    }
    r.insert("ticket", docs);
    // The counter continues after the numbers that exist.
    r.insert_raw(
        "sequence_counter",
        vec![(
            format!("{ticket}.number"),
            json!({"value": SIZE, "model": ticket, "field": "number"}),
        )],
    );
    // Off and On number the same records in the same order. Two databases would be needed to run
    // both from the same start, so the order is checked against the insertion order instead.
    let (done, on) = r.counted(Mode::On, || {
        r.d.backfill_sequences(&r.store, Some(&ticket), Some("number"))
            .unwrap()
    });
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].2, 12, "{done:?}");
    assert_eq!(on.lists + on.scans + on.finds, 0, "{on:?}");
    assert!(on.rows_read() <= 12 + 2, "{on:?}");
    // They are numbered one after the other in the order they were created.
    let numbered: Vec<String> = (0..12)
        .map(|i| {
            let rec = r
                .store
                .backend
                .get(&ticket, &format!("u-{i:02}"))
                .unwrap()
                .unwrap();
            rec["number"].as_str().unwrap().to_string()
        })
        .collect();
    let first: u64 = numbered[0].trim_start_matches("T-").parse().unwrap();
    let want: Vec<String> = (0..12).map(|i| format!("T-{}", first + i)).collect();
    assert_eq!(numbered, want);
    // A second run has nothing to do and reads nothing.
    let (again, on) = r.counted(Mode::On, || {
        r.d.backfill_sequences(&r.store, Some(&ticket), Some("number"))
            .unwrap()
    });
    assert_eq!(again[0].2, 0);
    assert_eq!(on.rows_read(), 0, "{on:?}");
    // With the switch off the same second run reads the whole model.
    let (again, off) = r.counted(Mode::Off, || {
        r.d.backfill_sequences(&r.store, Some(&ticket), Some("number"))
            .unwrap()
    });
    assert_eq!(again[0].2, 0);
    assert!(off.rows_read() >= SIZE as u64, "{off:?}");
}

// ---- the idempotency sweep ------------------------------------------------------------------

fn answer(expires_at: J) -> J {
    json!({"fingerprint": "f", "result": "{}", "expires_at": expires_at})
}

#[test]
fn the_sweep_of_idempotency_answers_reads_the_expired_ones_and_no_others() {
    let Some(r) = rig() else { return };
    let table = crate::engine::bulk::IDEMPOTENCY_TABLE;
    let now = r.d_now();
    let live = (now as u64) + 100_000;
    let docs = |tag: &str| -> Vec<(String, J)> {
        let mut d: Vec<(String, J)> = (0..SIZE)
            .map(|i| (format!("{tag}-live-{i:05}"), answer(json!(live + i as u64))))
            .collect();
        // Expired, and every other kind of expiry the sweep must judge as the code always did.
        for i in 0..10 {
            d.push((format!("{tag}-old-{i}"), answer(json!(1_000 + i))));
        }
        d.push((format!("{tag}-fraction"), answer(json!(100.5))));
        d.push((format!("{tag}-float"), answer(json!(100.0))));
        d.push((format!("{tag}-text"), answer(json!("100"))));
        d.push((format!("{tag}-null"), answer(json!(null))));
        d.push((format!("{tag}-negative"), answer(json!(-5))));
        d.push((
            format!("{tag}-missing"),
            json!({"fingerprint": "f", "result": "{}"}),
        ));
        d.push((format!("{tag}-huge"), answer(json!(u64::MAX))));
        d.push((format!("{tag}-int-max"), answer(json!(i64::MAX))));
        d
    };
    let expired_ids = |tag: &str| -> Vec<String> {
        let mut v: Vec<String> = (0..10).map(|i| format!("{tag}-old-{i}")).collect();
        for k in ["fraction", "float", "text", "null", "negative", "missing"] {
            v.push(format!("{tag}-{k}"));
        }
        v
    };
    let kept_ids = |tag: &str| -> Vec<String> {
        vec![
            format!("{tag}-huge"),
            format!("{tag}-int-max"),
            format!("{tag}-live-00000"),
        ]
    };
    let sweep = |r: &Rig, mode: Mode, tag: &str| -> Reads {
        r.insert_raw(table, docs(tag));
        // The sweep runs once in ten minutes: let it run on the next bulk call.
        r.store.backend.counter_reset("bulk.purge").unwrap();
        let (_, reads) = r.counted(mode, || {
            let out = r.d.call(
                Surface::Rest,
                &who(),
                &mut Vault::new(),
                &format!("{}.bulk_create", r.model("ticket")),
                &Value::Map(
                    [(
                        "rows".to_string(),
                        Value::List(vec![Value::Map(
                            [("subject".to_string(), Value::text(tag))]
                                .into_iter()
                                .collect(),
                        )]),
                    )]
                    .into_iter()
                    .collect(),
                ),
            );
            out.unwrap()
        });
        reads
    };
    // With the switch off the sweep reads every answer of the table, as it always did.
    let off = sweep(&r, Mode::Off, "a");
    assert!(off.list_rows >= SIZE as u64, "{off:?}");
    for id in expired_ids("a") {
        assert!(
            r.store.backend.get(table, &id).unwrap().is_none(),
            "{id} stays"
        );
    }
    for id in kept_ids("a") {
        assert!(
            r.store.backend.get(table, &id).unwrap().is_some(),
            "{id} went"
        );
    }
    // With it on, the same records go, and the sweep is handed the expired answers and the few
    // that only look expired to the database, not the 3,000 that are live.
    let on = sweep(&r, Mode::On, "b");
    assert_eq!(on.lists + on.scans + on.finds, 0, "{on:?}");
    assert!(
        on.rows_read() <= 16 + 2 + 3,
        "the sweep read {} records: {on:?}",
        on.rows_read()
    );
    for id in expired_ids("b") {
        assert!(
            r.store.backend.get(table, &id).unwrap().is_none(),
            "{id} stays"
        );
    }
    for id in kept_ids("b") {
        assert!(
            r.store.backend.get(table, &id).unwrap().is_some(),
            "{id} went"
        );
    }
    assert_eq!(
        r.store.backend.count(table).unwrap(),
        2 * (SIZE + 2),
        "the live answers of both are kept, and a bulk call without a key stores none"
    );
}

/// A bulk call that lets the sweep run once, and what the store was handed during it.
fn run_sweep(r: &Rig, mode: Mode) -> Reads {
    r.store.backend.counter_reset("bulk.purge").unwrap();
    let (_, reads) = r.counted(mode, || {
        r.d.call(
            Surface::Rest,
            &who(),
            &mut Vault::new(),
            &format!("{}.bulk_create", r.model("ticket")),
            &Value::Map(
                [(
                    "rows".to_string(),
                    Value::List(vec![Value::Map(
                        [("subject".to_string(), Value::text("sweep"))]
                            .into_iter()
                            .collect(),
                    )]),
                )]
                .into_iter()
                .collect(),
            ),
        )
        .unwrap()
    });
    reads
}

#[test]
fn a_backlog_of_expired_answers_is_one_whole_model_read_off_and_paged_on() {
    let Some(r) = rig() else { return };
    // The shadow counters are process-wide: take turns with the other tests that read them.
    let _turn = crate::pushdown_tests::COUNTERS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let table = crate::engine::bulk::IDEMPOTENCY_TABLE;
    let now = r.d_now();
    let live = (now as u64) + 100_000;
    // More expired answers than one page of the sweep (500), so a second pass is needed when the
    // database answers a page at a time.
    const BACKLOG: usize = 1_300;
    let docs = |tag: &str| -> Vec<(String, J)> {
        let mut d: Vec<(String, J)> = (0..SIZE)
            .map(|i| (format!("{tag}-live-{i:05}"), answer(json!(live + i as u64))))
            .collect();
        d.extend((0..BACKLOG).map(|i| (format!("{tag}-old-{i:05}"), answer(json!(1_000 + i)))));
        d
    };
    let check = |tag: &str| {
        for i in 0..BACKLOG {
            let id = format!("{tag}-old-{i:05}");
            assert!(r.store.backend.get(table, &id).unwrap().is_none(), "{id}");
        }
        assert!(
            r.store
                .backend
                .get(table, &format!("{tag}-live-00000"))
                .unwrap()
                .is_some()
        );
    };
    // Off: the whole-model read of before, once, however long the backlog is.
    r.insert_raw(table, docs("a"));
    let off = run_sweep(&r, Mode::Off);
    assert_eq!(
        off.lists, 1,
        "one read of the model, not one per page: {off:?}"
    );
    check("a");
    // On: every expired answer goes, in pages, and no pass reads the model.
    r.insert_raw(table, docs("b"));
    let on = run_sweep(&r, Mode::On);
    assert_eq!(on.lists + on.scans + on.finds, 0, "{on:?}");
    assert!(
        on.rows_read() <= (BACKLOG + 6) as u64,
        "the sweep read {} records: {on:?}",
        on.rows_read()
    );
    check("b");
    // Shadow: the whole-model read answers, once, and the database's candidates agree with it.
    r.insert_raw(table, docs("c"));
    let before = pushdown::metrics();
    let shadow = run_sweep(&r, Mode::Shadow);
    let after = pushdown::metrics();
    assert_eq!(shadow.lists, 1, "{shadow:?}");
    assert_eq!(after.shadow_different, before.shadow_different);
    assert_eq!(after.shadow_failed, before.shadow_failed);
    assert!(after.shadow_same > before.shadow_same);
    check("c");
}

impl Rig {
    fn insert_raw(&self, model: &str, docs: Vec<(String, J)>) {
        let ops: Vec<Op> = docs
            .into_iter()
            .map(|(id, d)| Op::Insert {
                model: model.into(),
                id,
                fields: match d {
                    J::Object(m) => m,
                    _ => panic!("an object"),
                },
            })
            .collect();
        for chunk in ops.chunks(500) {
            self.store.backend.apply(chunk).unwrap();
        }
    }

    fn d_now(&self) -> i64 {
        (self.d.clock.0.read().unwrap())()
    }
}

#[test]
fn the_switch_off_is_the_whole_model_read_and_on_is_counted() {
    let Some(r) = rig() else { return };
    let page = r.model("page");
    r.insert(
        "page",
        (0..50)
            .map(|i| {
                (
                    format!("p{i}"),
                    json!({"slug": format!("s{i}"), "state": "published"}),
                )
            })
            .collect(),
    );
    let (_, off) = r.counted(Mode::Off, || r.api.find_by(&page, "slug", "s3"));
    assert!(off.list_rows >= 50);
    // With the switch off the lookup is handed the whole model, which a pushed-down lookup is
    // not. The process-wide count of pushed-down lookups cannot say that this one counted none:
    // the other tests of this file push theirs at the same time, and one of them landing between
    // two reads here made this test fail once in a while on the CI server.
    assert!(
        off.rows_read() >= 50,
        "off read {} records",
        off.rows_read()
    );
    let mid = pushdown::metrics();
    let (_, on) = r.counted(Mode::On, || r.api.find_by(&page, "slug", "s3"));
    assert_eq!(on.rows_read(), 1);
    let after = pushdown::metrics();
    assert!(after.lookup_push > mid.lookup_push, "{mid:?} {after:?}");
}

// A hostile value never reaches the statement text: the lookup is a parameter.
#[test]
fn a_value_that_looks_like_sql_is_a_value() {
    let Some(r) = rig() else { return };
    let page = r.model("page");
    r.insert(
        "page",
        vec![
            (
                "a".into(),
                json!({"slug": "x' OR '1'='1", "state": "published"}),
            ),
            ("b".into(), json!({"slug": "other", "state": "published"})),
        ],
    );
    r.mode(Mode::On);
    for v in [
        "x' OR '1'='1",
        "' OR 1=1 --",
        "x\"; DROP TABLE obop_record; --",
        "other' --",
    ] {
        let found = r.api.find_by(&page, "slug", v).unwrap();
        match v {
            "x' OR '1'='1" => assert!(matches!(found, Lookup::Found(ref p) if p.id == "a")),
            _ => assert_eq!(found, Lookup::NotFound, "{v}"),
        }
    }
    assert_eq!(r.store.backend.count(&page).unwrap(), 2);
    r.mode(Mode::Off);
}
