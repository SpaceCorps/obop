//! The conversion of a model between the document layout and the typed layout (D104 Decision 9,
//! package Q6b) against a real PostgreSQL server: the plan lists what stops it without a value, the
//! swap is one transaction that a failure or a kill leaves as it was, the export after the swap and
//! after the way back is byte for byte the export before, the sequence and the insertion order are
//! kept, the writes of the model wait for the swap and the other models' do not, and a process that
//! was not the one that converted finds the new place before it writes. Each test has a database
//! of its own and returns early, saying so, when `OBOP_TEST_POSTGRES_URL` is not set.

use crate::testing::TestDb;
use crate::typed::{EnumDef, Gen, IdDefault, IdType, PgType, TypedField, TypedSpec};
use crate::{Backend, Fields, LayoutDirection, Op, OpenOptions, SwapOptions};
use serde_json::{Value as J, json};
use std::sync::Arc;

fn fields(v: J) -> Fields {
    match v {
        J::Object(m) => m,
        _ => panic!("an object"),
    }
}

fn store() -> Option<(TestDb, Arc<dyn Backend>)> {
    let db = TestDb::new()?;
    let b = crate::open(db.url()).expect("a PostgreSQL store");
    Some((db, b))
}

fn another(db: &TestDb) -> Arc<dyn Backend> {
    crate::open(db.url()).expect("a second process")
}

fn client(db: &TestDb) -> postgres::Client {
    postgres::Client::connect(db.url(), postgres::NoTls).expect("a connection")
}

macro_rules! need_db {
    () => {
        match store() {
            Some(s) => s,
            None => {
                eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
                return;
            }
        }
    };
}

fn field(name: &str, ty: PgType) -> TypedField {
    TypedField::new(name, ty)
}

/// A model with the column types that matter to a copy: text, integer, `numeric(12,2)`, an
/// unconstrained numeric, a date, an instant, a boolean, `jsonb`, a text array, an enum, a uuid and
/// a generated column, behind a `bigint` key that draws from a sequence.
fn spec(model: &str) -> TypedSpec {
    let mut code = field("code", PgType::Text);
    code.not_null = true;
    let mut doubled = field(
        "doubled",
        PgType::NumericPs {
            precision: 14,
            scale: 2,
        },
    );
    doubled.generated = Gen::parse("amount * 2");
    TypedSpec::new(
        model,
        IdType::BigInt,
        IdDefault::Sequence,
        vec![
            code,
            field("qty", PgType::Integer),
            field(
                "amount",
                PgType::NumericPs {
                    precision: 12,
                    scale: 2,
                },
            ),
            field("anyn", PgType::Numeric),
            field("day", PgType::Date),
            field("at", PgType::Timestamptz),
            field("flag", PgType::Boolean),
            field("meta", PgType::Jsonb),
            field("tags", PgType::TextArray),
            field("state", PgType::Enum("swap_status".into())),
            field("ref_id", PgType::Uuid),
            doubled,
        ],
        vec![EnumDef {
            name: "swap_status".into(),
            labels: vec!["open".into(), "paid".into(), "closed".into()],
        }],
    )
    .expect("a valid spec")
}

const REF: &str = "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11";

/// The document of the record `i`, as the typed layout writes it.
fn doc(i: usize) -> J {
    json!({
        "code": format!("c{i}"),
        "qty": i,
        "amount": "12.50",
        "anyn": "1.50",
        "day": "2026-01-15",
        "at": "2026-03-29T01:30:00.123456Z",
        "flag": i.is_multiple_of(2),
        "meta": {"a": [1, 2], "b": {"c": null}},
        "tags": ["x", "y z"],
        "state": "open",
        "ref_id": REF,
        "doubled": "25.00",
    })
}

/// `n` document records of `model` (the model is not declared yet), and one of another model.
fn seed(b: &dyn Backend, model: &str, n: usize) {
    for i in 1..=n {
        b.insert(model, &i.to_string(), &fields(doc(i))).unwrap();
    }
    // One more model's record, once (a second seed of the same database leaves it).
    let _ = b.insert("swap_other", "o1", &fields(json!({"note": "stays"})));
}

fn export_all(b: &dyn Backend) -> Vec<(String, String, Fields)> {
    let mut v = Vec::new();
    b.export(7, &mut |rows| {
        v.extend(rows.iter().cloned());
        Ok(())
    })
    .unwrap();
    v
}

fn table_exists(db: &TestDb, name: &str) -> bool {
    client(db)
        .query_one("SELECT to_regclass($1::text) IS NOT NULL", &[&name])
        .unwrap()
        .get(0)
}

fn doc_rows(db: &TestDb, model: &str) -> i64 {
    client(db)
        .query_one(
            "SELECT count(*) FROM obop_record WHERE model = $1",
            &[&model],
        )
        .unwrap()
        .get(0)
}

fn catalogue_rows(db: &TestDb) -> i64 {
    let mut c = client(db);
    let there: bool = c
        .query_one("SELECT to_regclass('obop_layout') IS NOT NULL", &[])
        .unwrap()
        .get(0);
    if !there {
        return 0;
    }
    c.query_one("SELECT count(*) FROM obop_layout", &[])
        .unwrap()
        .get(0)
}

fn enum_exists(db: &TestDb, name: &str) -> bool {
    client(db)
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM pg_type WHERE typname = $1::text AND typtype = 'e')",
            &[&name],
        )
        .unwrap()
        .get(0)
}

/// Every id and seq of the model's document rows, in seq order.
fn seqs(db: &TestDb, model: &str) -> Vec<(String, i64)> {
    client(db)
        .query(
            "SELECT id, seq FROM obop_record WHERE model = $1 ORDER BY seq",
            &[&model],
        )
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect()
}

fn pause_of(done: &crate::SwapDone) -> String {
    format!("held {} ms of {} ms", done.held_ms, done.total_ms)
}

#[test]
fn layout_plan_lists_values_keys_forms_and_nulls_without_values() {
    let (db, b) = need_db!();
    seed(&*b, "swap_a", 3);
    // A value its kind cannot hold, a key the model does not declare, a decimal written with fewer
    // fractional digits than its scale (another form), an id the key cannot be, and a JSON null.
    let mut bad = doc(4);
    bad["amount"] = json!("SECRET-NOT-A-NUMBER");
    b.insert("swap_a", "4", &fields(bad)).unwrap();
    let mut extra = doc(5);
    extra["zzz"] = json!("SECRET-EXTRA");
    b.insert("swap_a", "5", &fields(extra)).unwrap();
    let mut form = doc(6);
    form["amount"] = json!("12.5");
    b.insert("swap_a", "6", &fields(form)).unwrap();
    b.insert("swap_a", "x7", &fields(doc(7))).unwrap();
    let mut nul = doc(8);
    nul["flag"] = J::Null;
    nul["qty"] = J::Null;
    b.insert("swap_a", "8", &fields(nul)).unwrap();
    b.layout_set(&spec("swap_a"), "test").unwrap();
    let plan = b.layout_plan("swap_a", LayoutDirection::Apply).unwrap();
    assert_eq!(plan.records, 8);
    assert!(!plan.clean());
    let has = |list: &[crate::LayoutFinding], id: &str, field: &str| {
        list.iter().any(|f| f.id == id && f.field == field)
    };
    assert!(has(&plan.refused, "4", "amount"), "{:?}", plan.refused);
    assert!(has(&plan.refused, "5", "zzz"), "{:?}", plan.refused);
    assert!(has(&plan.refused, "x7", "id"), "{:?}", plan.refused);
    assert!(
        has(&plan.other_form, "6", "amount"),
        "{:?}",
        plan.other_form
    );
    assert_eq!(plan.null_keys, 2);
    // Not a value anywhere in what the plan says.
    let text = format!("{plan:?}");
    assert!(
        !text.contains("SECRET-NOT-A-NUMBER") && !text.contains("SECRET-EXTRA"),
        "{text}"
    );
    // A real run refuses, and changes nothing.
    let e = b
        .layout_apply("swap_a", &SwapOptions::default())
        .unwrap_err();
    assert!(
        e.contains("refused") && e.contains("nothing was changed"),
        "{e}"
    );
    assert!(!e.contains("SECRET"), "{e}");
    assert_eq!(doc_rows(&db, "swap_a"), 8);
    assert!(!table_exists(&db, "swap_a"));
    assert_eq!(catalogue_rows(&db), 0);
    assert!(!enum_exists(&db, "swap_status"));
    // The way back of a model that is not in its table is not a plan.
    assert!(b.layout_plan("swap_a", LayoutDirection::Revert).is_err());
}

#[test]
fn layout_round_trip_export_is_identical() {
    let (db, b) = need_db!();
    seed(&*b, "swap_a", 25);
    b.layout_set(&spec("swap_a"), "test").unwrap();
    let before = export_all(&*b);
    let docs_before = b.list("swap_a").unwrap();
    assert_eq!(docs_before.len(), 25);
    let plan = b.layout_plan("swap_a", LayoutDirection::Apply).unwrap();
    assert!(plan.clean(), "{plan:?}");
    assert_eq!(plan.records, 25);
    let done = b.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    eprintln!("swap of 25 records: {}", pause_of(&done));
    assert_eq!(done.records, 25);
    assert!(table_exists(&db, "swap_a"));
    assert_eq!(doc_rows(&db, "swap_a"), 0);
    assert_eq!(doc_rows(&db, "swap_other"), 1);
    assert_eq!(catalogue_rows(&db), 1);
    // The same records, in the same order, as documents.
    assert_eq!(b.list("swap_a").unwrap(), docs_before);
    // The export after the swap is the export before, byte for byte.
    let after = export_all(&*b);
    assert_eq!(after, before);
    assert_eq!(
        serde_json::to_string(&after).unwrap(),
        serde_json::to_string(&before).unwrap()
    );
    // The table is what it is declared to be, and takes the next key past the largest one.
    assert_eq!(b.next_key("swap_a").unwrap().as_deref(), Some("26"));
    b.apply_checked(&[Op::Insert {
        model: "swap_a".into(),
        id: "26".into(),
        fields: fields(json!({"code": "new", "amount": "1.005", "state": "paid"})),
    }])
    .unwrap();
    let rec = b.get("swap_a", "26").unwrap().unwrap();
    assert_eq!(
        rec["amount"], "1.01",
        "the column rounds half away from zero"
    );
    assert_eq!(
        rec["doubled"], "2.02",
        "the database computes the generated column"
    );
    assert_eq!(doc_rows(&db, "swap_a"), 0, "a write goes to the table");
    b.apply_checked(&[Op::Delete {
        model: "swap_a".into(),
        id: "26".into(),
    }])
    .unwrap();
    // And back: documents again, the export again the same.
    let back = b.layout_revert("swap_a", &SwapOptions::default()).unwrap();
    eprintln!("way back of 25 records: {}", pause_of(&back));
    assert_eq!(back.records, 25);
    assert!(!table_exists(&db, "swap_a"));
    assert_eq!(catalogue_rows(&db), 0);
    assert_eq!(doc_rows(&db, "swap_a"), 25);
    assert_eq!(export_all(&*b), before);
    assert_eq!(b.list("swap_a").unwrap(), docs_before);
}

#[test]
fn layout_apply_keeps_seq_and_insertion_order() {
    let (db, b) = need_db!();
    // Ids that do not sort as they were inserted, with another model's rows between them.
    for (i, id) in ["10", "2", "33", "4"].iter().enumerate() {
        b.insert("swap_a", id, &fields(doc(i + 1))).unwrap();
        b.insert("swap_other", &format!("o{i}"), &fields(json!({"n": i})))
            .unwrap();
    }
    b.layout_set(&spec("swap_a"), "test").unwrap();
    let seqs_before = seqs(&db, "swap_a");
    let ids_before: Vec<String> = b.list("swap_a").unwrap().into_iter().map(|r| r.0).collect();
    assert_eq!(ids_before, ["10", "2", "33", "4"]);
    b.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    let after: Vec<(String, i64)> = client(&db)
        .query(
            "SELECT id::text, obop_seq FROM swap_a ORDER BY obop_seq",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    assert_eq!(after, seqs_before, "every record keeps its seq as obop_seq");
    let ids_after: Vec<String> = b.list("swap_a").unwrap().into_iter().map(|r| r.0).collect();
    assert_eq!(ids_after, ids_before);
    // A record made after the swap sorts after every converted one.
    b.apply_checked(&[Op::Insert {
        model: "swap_a".into(),
        id: "50".into(),
        fields: fields(json!({"code": "late"})),
    }])
    .unwrap();
    let last: Vec<String> = b.list("swap_a").unwrap().into_iter().map(|r| r.0).collect();
    assert_eq!(last.last().map(String::as_str), Some("50"));
    // The way back keeps the seq as well.
    b.apply_checked(&[Op::Delete {
        model: "swap_a".into(),
        id: "50".into(),
    }])
    .unwrap();
    b.layout_revert("swap_a", &SwapOptions::default()).unwrap();
    assert_eq!(seqs(&db, "swap_a"), seqs_before);
}

#[test]
fn layout_apply_makes_enum_types_and_drops_them_on_revert() {
    let (db, b) = need_db!();
    seed(&*b, "swap_a", 3);
    seed(&*b, "swap_b", 2);
    b.layout_set(&spec("swap_a"), "test").unwrap();
    b.layout_set(&spec("swap_b"), "test").unwrap();
    assert!(!enum_exists(&db, "swap_status"));
    b.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    assert!(enum_exists(&db, "swap_status"));
    // A second model uses the type that is there.
    b.layout_apply("swap_b", &SwapOptions::default()).unwrap();
    b.layout_revert("swap_a", &SwapOptions::default()).unwrap();
    assert!(
        enum_exists(&db, "swap_status"),
        "another table still uses the type"
    );
    b.layout_revert("swap_b", &SwapOptions::default()).unwrap();
    assert!(!enum_exists(&db, "swap_status"), "nothing uses it any more");
    assert_eq!(catalogue_rows(&db), 0);
}

#[test]
fn layout_apply_is_one_transaction_and_a_failure_leaves_documents() {
    let (db, b) = need_db!();
    // 2,500 records: the third batch of the copy is the one that fails.
    let n = 2500;
    for i in 1..=n {
        let mut d = doc(i);
        if i == 2300 {
            d["qty"] = json!("SECRET-QTY");
        }
        b.insert("swap_a", &i.to_string(), &fields(d)).unwrap();
    }
    b.layout_set(&spec("swap_a"), "test").unwrap();
    let before = export_all(&*b);
    let e = b
        .layout_apply("swap_a", &SwapOptions::default())
        .unwrap_err();
    assert!(e.contains("refused") && !e.contains("SECRET"), "{e}");
    assert_eq!(doc_rows(&db, "swap_a"), n as i64);
    assert!(!table_exists(&db, "swap_a"));
    assert!(
        !table_exists(&db, "swap_a_id_seq"),
        "the sequence is not left behind"
    );
    assert!(!enum_exists(&db, "swap_status"));
    assert_eq!(catalogue_rows(&db), 0);
    assert_eq!(export_all(&*b), before);
}

#[test]
fn a_failure_at_the_end_undoes_all_of_the_swap() {
    let (db, b) = need_db!();
    seed(&*b, "swap_a", 300);
    b.layout_set(&spec("swap_a"), "test").unwrap();
    // The ledger row of the swap exists already: the last statement fails, after the table was
    // made, the records copied and the document rows removed.
    client(&db)
        .execute(
            "INSERT INTO obop_record (model, id, data) VALUES ('obop_migration', 'layout/x', '{}')",
            &[],
        )
        .unwrap();
    let before = export_all(&*b);
    let e = b
        .layout_apply(
            "swap_a",
            &SwapOptions {
                ledger: Some(("obop_migration".into(), "layout/x".into(), Fields::new())),
                ..SwapOptions::default()
            },
        )
        .unwrap_err();
    assert!(!e.is_empty());
    assert!(!table_exists(&db, "swap_a"));
    assert!(!enum_exists(&db, "swap_status"));
    assert_eq!(doc_rows(&db, "swap_a"), 300);
    assert_eq!(catalogue_rows(&db), 0);
    assert_eq!(export_all(&*b), before);
    // The same swap with a free ledger id works, and writes its row in the same transaction.
    let done = b
        .layout_apply(
            "swap_a",
            &SwapOptions {
                ledger: Some((
                    "obop_migration".into(),
                    "layout/y".into(),
                    fields(json!({"note": "swap"})),
                )),
                ..SwapOptions::default()
            },
        )
        .unwrap();
    assert_eq!(done.records, 300);
    assert_eq!(doc_rows(&db, "obop_migration"), 2);
}

#[test]
fn a_kill_during_the_swap_leaves_documents() {
    let (db, b) = need_db!();
    let n: i32 = 40_000;
    {
        let mut c = client(&db);
        c.execute(
            "INSERT INTO obop_record (model, id, data)              SELECT 'swap_a', i::text, $1::jsonb FROM generate_series(1, $2::int) i",
            &[&doc(1), &n],
        )
        .unwrap();
    }
    b.layout_set(&spec("swap_a"), "test").unwrap();
    let before = export_all(&*b);
    let url = db.url().to_string();
    // Kill the session of the swap once it has made its table and is copying. A kill that misses
    // (the copy was too quick for the killer) is not a pass: the swap is undone and tried again,
    // and the test fails if no kill ever lands.
    let mut landed = false;
    for _attempt in 0..8 {
        let url = url.clone();
        let killer = std::thread::spawn(move || {
            let mut c = postgres::Client::connect(&url, postgres::NoTls).unwrap();
            for _ in 0..4000 {
                let rows = c
                    .query(
                        "SELECT pid FROM pg_stat_activity WHERE pid <> pg_backend_pid() AND datname = current_database() AND xact_start IS NOT NULL AND query LIKE 'INSERT INTO \"swap_a\"%'",
                        &[],
                    )
                    .unwrap();
                if let Some(r) = rows.first() {
                    let pid: i32 = r.get(0);
                    let _ = c.query("SELECT pg_terminate_backend($1)", &[&pid]);
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            false
        });
        let result = b.layout_apply("swap_a", &SwapOptions::default());
        let killed = killer.join().unwrap();
        if killed && result.is_err() {
            landed = true;
            break;
        }
        if result.is_ok() {
            // The swap finished before the kill: put the documents back and try again.
            b.layout_revert("swap_a", &SwapOptions::default()).unwrap();
        }
    }
    assert!(
        landed,
        "no kill landed in eight tries; the test proves nothing"
    );
    // The other session sees the documents exactly as they were, and no table.
    let again = another(&db);
    assert!(!table_exists(&db, "swap_a"));
    assert_eq!(doc_rows(&db, "swap_a"), n as i64);
    assert_eq!(catalogue_rows(&db), 0);
    assert!(!enum_exists(&db, "swap_status"));
    assert_eq!(export_all(&*again).len(), before.len());
    assert_eq!(export_all(&*again), before);
}

#[test]
fn a_model_with_document_rows_is_pending_and_a_new_one_under_ddl_never_is_too() {
    let (db, b) = need_db!();
    b.insert("swap_old", "1", &fields(doc(1))).unwrap();
    b.layout_set(&spec("swap_old"), "test").unwrap();
    // An empty model gets its table where the process may make one.
    b.layout_set(&spec("swap_new"), "test").unwrap();
    assert!(table_exists(&db, "swap_new"));
    assert!(!table_exists(&db, "swap_old"));
    // The records are where they were, and the model is listed as pending.
    assert!(b.get("swap_old", "1").unwrap().is_some());
    let rows = b.layout_status().unwrap();
    let state = |m: &str| rows.iter().find(|r| r.model == m).map(|r| r.typed);
    assert_eq!(state("swap_old"), Some(false));
    assert_eq!(state("swap_new"), Some(true));
    // A process that may not run DDL finds the table that is there, and holds the empty model it
    // would have made as pending (the owner runs the conversion).
    let never = crate::open_options(
        db.url(),
        &OpenOptions {
            pool: None,
            ddl: crate::Ddl::Never,
        },
    )
    .unwrap();
    never.layout_set(&spec("swap_new"), "test").unwrap();
    never.layout_set(&spec("swap_empty"), "test").unwrap();
    assert!(
        !table_exists(&db, "swap_empty"),
        "this process makes no table"
    );
    let rows = never.layout_status().unwrap();
    let state = |m: &str| rows.iter().find(|r| r.model == m).map(|r| r.typed);
    assert_eq!(state("swap_new"), Some(true));
    assert_eq!(state("swap_empty"), Some(false));
    // An empty model converts with nothing to copy, and then is in its table for every process.
    let done = never
        .layout_apply("swap_empty", &SwapOptions::default())
        .unwrap();
    assert_eq!(done.records, 0);
    assert!(table_exists(&db, "swap_empty"));
    // A declaration that changed since is a drift, as before.
    let mut other = spec("swap_new");
    other.fields.pop();
    let e = never.layout_set(&other, "test").unwrap_err();
    assert!(e.contains("layout_drift"), "{e}");
}

#[test]
fn a_model_that_waits_for_the_swap_is_checked_against_its_columns() {
    // D104 Q171 (the owner's ruling of 2026-12-02, OR-50): while a model waits for the swap, a
    // write is refused for what its column could not hold, naming the record and the field and
    // never the value, and what the write does not change is not checked again.
    let (db, b) = need_db!();
    seed(&*b, "swap_a", 2);
    b.layout_set(&spec("swap_a"), "test").unwrap();
    assert!(!table_exists(&db, "swap_a"), "the model is still documents");
    let refused = |op: Op| match b.apply_checked(&[op]) {
        Err(crate::ApplyError::Conflict { reason, .. }) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let secret = "a value that must not be echoed";
    let r = refused(Op::Insert {
        model: "swap_a".into(),
        id: "9".into(),
        fields: fields(json!({"code": "x", "qty": secret})),
    });
    assert!(r.contains("swap_a 9") && r.contains("qty"), "{r}");
    assert!(!r.contains(secret), "{r}");
    let r = refused(Op::Insert {
        model: "swap_a".into(),
        id: "9".into(),
        fields: fields(json!({"code": "x", "nope": 1})),
    });
    assert!(r.contains("nope") && r.contains("not a field"), "{r}");
    let r = refused(Op::Patch {
        model: "swap_a".into(),
        id: "1".into(),
        patch: fields(json!({"day": "2026-02-30"})),
        expect: Vec::new(),
    });
    assert!(r.contains("swap_a 1") && r.contains("day"), "{r}");
    // Nothing was written by a refused batch.
    assert_eq!(doc_rows(&db, "swap_a"), 2);
    assert!(b.get("swap_a", "9").unwrap().is_none());
    // A good write is stored as a document, and a value that the write leaves as it is is not
    // checked again. A value for the generated column is a claim that the plan compares.
    b.apply_checked(&[Op::Insert {
        model: "swap_a".into(),
        id: "3".into(),
        fields: fields(doc(3)),
    }])
    .unwrap();
    b.apply_checked(&[Op::Patch {
        model: "swap_a".into(),
        id: "1".into(),
        patch: fields(json!({"qty": 8})),
        expect: Vec::new(),
    }])
    .unwrap();
    assert_eq!(doc_rows(&db, "swap_a"), 3);
    assert_eq!(b.get("swap_a", "1").unwrap().unwrap()["qty"], 8);
    // A model that does not declare the layout is not checked at all.
    b.apply_checked(&[Op::Insert {
        model: "swap_free".into(),
        id: "1".into(),
        fields: fields(json!({"qty": "anything"})),
    }])
    .unwrap();
    // The records that passed the check convert.
    let plan = b.layout_plan("swap_a", LayoutDirection::Apply).unwrap();
    assert!(plan.clean(), "{plan:?}");
    let done = b.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    assert_eq!(done.records, 3);
}

#[test]
fn a_stale_process_reads_and_writes_the_new_place() {
    let (db, a) = need_db!();
    seed(&*a, "swap_a", 5);
    a.layout_set(&spec("swap_a"), "test").unwrap();
    // The second process loaded the same declaration, when the model was documents.
    let b = another(&db);
    b.layout_set(&spec("swap_a"), "test").unwrap();
    assert_eq!(b.list("swap_a").unwrap().len(), 5);
    a.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    // Its next write goes to the table, not to the document rows of the old place.
    b.apply_checked(&[Op::Insert {
        model: "swap_a".into(),
        id: "6".into(),
        fields: fields(json!({"code": "from the stale process"})),
    }])
    .unwrap();
    assert_eq!(doc_rows(&db, "swap_a"), 0, "no document row was written");
    assert_eq!(a.list("swap_a").unwrap().len(), 6);
    let rows = b.layout_status().unwrap();
    assert!(rows.iter().any(|r| r.model == "swap_a" && r.typed));
    // And back: the stale one writes the documents again, and reads what is there within a second.
    a.layout_revert("swap_a", &SwapOptions::default()).unwrap();
    b.apply_checked(&[Op::Put {
        model: "swap_a".into(),
        id: "6".into(),
        fields: fields(json!({"code": "again"})),
    }])
    .unwrap();
    assert_eq!(doc_rows(&db, "swap_a"), 6);
    assert!(!table_exists(&db, "swap_a"));
    // A read of a stale process: it sees the new place within a second.
    a.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1200));
    assert_eq!(b.list("swap_a").unwrap().len(), 6);
    assert_eq!(
        b.get("swap_a", "6").unwrap().unwrap()["code"],
        "again",
        "the value written in between was converted"
    );
}

#[test]
fn a_write_that_waited_for_the_swap_goes_to_the_table() {
    let (db, a) = need_db!();
    seed(&*a, "swap_a", 3);
    a.layout_set(&spec("swap_a"), "test").unwrap();
    // Every connection of the pool has asked, while the model was documents, whether it has a
    // table: that is what leaves a negative answer in the cache of a session.
    for i in 10..18 {
        a.apply_checked(&[Op::Put {
            model: "swap_a".into(),
            id: i.to_string(),
            fields: fields(doc(i)),
        }])
        .unwrap();
    }
    // Stand in for the swap in another session: the lock, the table, the catalogue row, the
    // document rows gone, and the commit after the write has queued on the lock.
    let mut c = client(&db);
    c.batch_execute("BEGIN").unwrap();
    c.execute(
        "SELECT pg_advisory_xact_lock($1, $2)",
        &[&0x6c79_i32, &crate::pg_swap::model_key("swap_a")],
    )
    .unwrap();
    let w = a.clone();
    let queued = std::thread::spawn(move || {
        w.apply_checked(&[Op::Put {
            model: "swap_a".into(),
            id: "100".into(),
            fields: fields(json!({"code": "waited", "qty": 100})),
        }])
    });
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(!queued.is_finished(), "the write waits on the lock");
    let present = crate::pg_swap::relation_present(&mut c, "obop_layout").unwrap();
    crate::pg_typed::make_table(&mut c, &spec("swap_a"), "test", present).unwrap();
    c.batch_execute("DELETE FROM obop_record WHERE model = 'swap_a'")
        .unwrap();
    c.batch_execute("COMMIT").unwrap();
    queued.join().unwrap().unwrap();
    assert_eq!(doc_rows(&db, "swap_a"), 0, "no document row was written");
    let n: i64 = client(&db)
        .query_one("SELECT count(*) FROM swap_a WHERE id = 100", &[])
        .unwrap()
        .get(0);
    assert_eq!(n, 1, "the write that waited went to the table");
}

#[test]
fn a_read_after_a_revert_in_a_stale_process_is_not_an_error() {
    let (db, a) = need_db!();
    seed(&*a, "swap_a", 5);
    a.layout_set(&spec("swap_a"), "test").unwrap();
    a.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    // The second process loads the typed model and has just looked.
    let b = another(&db);
    b.layout_set(&spec("swap_a"), "test").unwrap();
    assert_eq!(b.list("swap_a").unwrap().len(), 5);
    a.layout_revert("swap_a", &SwapOptions::default()).unwrap();
    // It still holds the model as typed and the table is gone: it looks again and answers.
    assert_eq!(b.list("swap_a").unwrap().len(), 5);
    assert_eq!(b.count("swap_a").unwrap(), 5);
    assert!(b.get("swap_a", "1").unwrap().is_some());
    assert!(!export_all(&*b).is_empty());
    // The same after the swap is made again: a stale process that holds documents is not hurt.
    a.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    a.layout_revert("swap_a", &SwapOptions::default()).unwrap();
    assert_eq!(b.count("swap_a").unwrap(), 5);
}

#[test]
fn a_delete_in_a_stale_process_looks_for_the_new_place_first() {
    let (db, a) = need_db!();
    seed(&*a, "swap_a", 3);
    a.layout_set(&spec("swap_a"), "test").unwrap();
    let b = another(&db);
    b.layout_set(&spec("swap_a"), "test").unwrap();
    assert_eq!(b.list("swap_a").unwrap().len(), 3);
    a.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    // A write that is not an `apply` routes on the registry of the process, which it refreshes at
    // most once a second (only `apply` takes the lock and asks every time).
    std::thread::sleep(std::time::Duration::from_millis(1200));
    assert!(b.delete("swap_a", "2").unwrap());
    assert_eq!(a.count("swap_a").unwrap(), 2);
    assert_eq!(doc_rows(&db, "swap_a"), 0);
}

#[test]
fn writes_wait_for_the_swap_and_other_models_do_not() {
    let (db, b) = need_db!();
    seed(&*b, "swap_a", 3);
    b.layout_set(&spec("swap_a"), "test").unwrap();
    // Stand in for the swap: hold the model's lock exclusively in another session.
    let mut c = client(&db);
    c.batch_execute("BEGIN").unwrap();
    c.execute(
        "SELECT pg_advisory_xact_lock($1, $2)",
        &[&0x6c79_i32, &crate::pg_swap::model_key("swap_a")],
    )
    .unwrap();
    let w = b.clone();
    let blocked = std::thread::spawn(move || {
        let t = std::time::Instant::now();
        w.apply_checked(&[Op::Put {
            model: "swap_a".into(),
            id: "1".into(),
            fields: fields(doc(1)),
        }])
        .unwrap();
        t.elapsed()
    });
    // A write of another model goes through at once.
    let t = std::time::Instant::now();
    b.apply_checked(&[Op::Put {
        model: "swap_other".into(),
        id: "o1".into(),
        fields: fields(json!({"note": "free"})),
    }])
    .unwrap();
    assert!(t.elapsed() < std::time::Duration::from_secs(2));
    std::thread::sleep(std::time::Duration::from_millis(600));
    assert!(
        !blocked.is_finished(),
        "the write of the model waits for the swap"
    );
    c.batch_execute("COMMIT").unwrap();
    let waited = blocked.join().unwrap();
    assert!(
        waited >= std::time::Duration::from_millis(500),
        "{waited:?}"
    );
}

#[test]
fn generated_values_that_differ_are_listed_and_refused() {
    let (db, b) = need_db!();
    seed(&*b, "swap_a", 2);
    let mut wrong = doc(3);
    wrong["doubled"] = json!("99.00");
    b.insert("swap_a", "3", &fields(wrong)).unwrap();
    b.layout_set(&spec("swap_a"), "test").unwrap();
    let plan = b.layout_plan("swap_a", LayoutDirection::Apply).unwrap();
    assert_eq!(plan.generated_differs.len(), 1, "{plan:?}");
    assert_eq!(plan.generated_differs[0].id, "3");
    assert_eq!(plan.generated_differs[0].field, "doubled");
    // The plan made nothing: the copy it ran was rolled back.
    assert!(!table_exists(&db, "swap_a"));
    assert!(!enum_exists(&db, "swap_status"));
    let e = b
        .layout_apply("swap_a", &SwapOptions::default())
        .unwrap_err();
    assert!(e.contains("doubled") && e.contains("computes"), "{e}");
    assert_eq!(doc_rows(&db, "swap_a"), 3);
    // Without the wrong claim it converts, and the database's value is the one the document holds.
    b.apply_checked(&[Op::Put {
        model: "swap_a".into(),
        id: "3".into(),
        fields: fields(doc(3)),
    }])
    .unwrap();
    let plan = b.layout_plan("swap_a", LayoutDirection::Apply).unwrap();
    assert!(plan.clean(), "{plan:?}");
    b.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    assert_eq!(b.get("swap_a", "3").unwrap().unwrap()["doubled"], "25.00");
}

#[test]
fn a_changed_declaration_or_a_taken_name_is_in_the_plan_not_in_the_swap() {
    let (db, b) = need_db!();
    seed(&*b, "swap_a", 2);
    b.layout_set(&spec("swap_a"), "test").unwrap();
    client(&db)
        .batch_execute("CREATE TABLE swap_a (x int)")
        .unwrap();
    let plan = b.layout_plan("swap_a", LayoutDirection::Apply).unwrap();
    assert!(
        plan.environment
            .iter()
            .any(|m| m.contains("a relation of that name already exists")),
        "{plan:?}"
    );
    assert!(!plan.clean());
    // The swap itself refuses too (the table is there), and nothing changes.
    let e = b
        .layout_apply("swap_a", &SwapOptions::default())
        .unwrap_err();
    assert!(e.contains("exists"), "{e}");
    assert_eq!(doc_rows(&db, "swap_a"), 2);
}

/// The write pause per 100,000 records (D104 Decision 9, Q91): `cargo test -p obop-storage
/// bench_layout_swap -- --ignored --nocapture` with `OBOP_TEST_POSTGRES_URL` set. Sizes come from
/// `OBOP_BENCH_SWAP_RECORDS` (default 100000); the numbers are printed, not asserted.
#[test]
#[ignore = "a bench: run it by name"]
fn bench_layout_swap() {
    let (db, b) = need_db!();
    let n: i64 = std::env::var("OBOP_BENCH_SWAP_RECORDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100_000);
    {
        let mut c = client(&db);
        c.execute(
            "INSERT INTO obop_record (model, id, data) \
             SELECT 'swap_a', i::text, jsonb_set($1::jsonb, '{code}', to_jsonb('c' || i)) \
             FROM generate_series(1, $2::bigint) i",
            &[&doc(1), &n],
        )
        .unwrap();
        c.batch_execute("ANALYZE obop_record").unwrap();
    }
    b.layout_set(&spec("swap_a"), "test").unwrap();
    let t = std::time::Instant::now();
    let plan = b.layout_plan("swap_a", LayoutDirection::Apply).unwrap();
    let plan_ms = t.elapsed().as_millis();
    assert!(plan.clean(), "{:?}", plan.refused.first());
    let before = {
        let t = std::time::Instant::now();
        let v = export_all(&*b);
        eprintln!("export of {n} records: {} ms", t.elapsed().as_millis());
        v
    };
    let done = b.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    let after = export_all(&*b);
    assert_eq!(
        after, before,
        "the export after the swap is the export before"
    );
    let back = b.layout_revert("swap_a", &SwapOptions::default()).unwrap();
    assert_eq!(export_all(&*b), before, "and after the way back");
    let per = |ms: u64| ms as f64 * 100_000.0 / n as f64;
    eprintln!(
        "BENCH layout swap: {n} records, plan {plan_ms} ms (read only); apply: writes paused {} ms ({:.0} ms per 100,000), {} ms in all; revert: paused {} ms ({:.0} ms per 100,000), {} ms in all",
        done.held_ms,
        per(done.held_ms),
        done.total_ms,
        back.held_ms,
        per(back.held_ms),
        back.total_ms
    );
}

#[test]
fn a_json_null_of_a_json_field_is_kept_by_the_swap_and_the_way_back() {
    // D104 Decision 2 as amended 2026-12-02 (OR-47): in a `json` field a JSON null is a value of
    // its own, apart from an absent key. The swap keeps it, and so does the way back.
    let (db, b) = need_db!();
    seed(&*b, "swap_a", 3);
    let mut nul = doc(2);
    nul["meta"] = J::Null;
    b.apply_checked(&[Op::Put {
        model: "swap_a".into(),
        id: "2".into(),
        fields: fields(nul),
    }])
    .unwrap();
    let mut absent = doc(3);
    absent.as_object_mut().unwrap().remove("meta");
    b.apply_checked(&[Op::Put {
        model: "swap_a".into(),
        id: "3".into(),
        fields: fields(absent),
    }])
    .unwrap();
    b.layout_set(&spec("swap_a"), "test").unwrap();
    let before = export_all(&*b);
    let plan = b.layout_plan("swap_a", LayoutDirection::Apply).unwrap();
    assert!(plan.clean(), "{plan:?}");
    assert_eq!(plan.null_keys, 0, "a JSON null of a json field is not lost");
    b.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    // The column holds `'null'` for record 2 and SQL NULL for record 3.
    let rows = client(&db)
        .query(
            "SELECT id::text, meta IS NULL, meta = 'null'::jsonb FROM swap_a ORDER BY id",
            &[],
        )
        .unwrap();
    let got: Vec<(String, bool, Option<bool>)> = rows
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect();
    assert_eq!(got[1], ("2".to_string(), false, Some(true)), "{got:?}");
    assert_eq!(got[2], ("3".to_string(), true, None), "{got:?}");
    assert_eq!(b.get("swap_a", "2").unwrap().unwrap()["meta"], J::Null);
    assert!(!b.get("swap_a", "3").unwrap().unwrap().contains_key("meta"));
    assert_eq!(export_all(&*b), before, "the export after the swap");
    b.layout_revert("swap_a", &SwapOptions::default()).unwrap();
    assert_eq!(export_all(&*b), before, "and after the way back");
}

/// OR-47 (a) and the owner's ruling of 2026-12-04: a JSON null is a value of a `json` field, so a
/// column that is NOT NULL (a required field) holds it as `'null'`. The swap converts a model whose
/// required `json` field holds a JSON null on some records and a value on the rest, the export and
/// its hash are the same after the swap and after the way back, and the plan still refuses a
/// record that has no key at all (SQL NULL), and a null of a field of another kind.
#[test]
fn a_required_json_field_holding_a_json_null_converts_and_round_trips_with_equal_digests() {
    use sha2::{Digest, Sha256};
    let (db, b) = need_db!();
    let spec = || {
        let mut code = field("code", PgType::Text);
        code.not_null = true;
        let mut meta = field("meta", PgType::Jsonb);
        meta.not_null = true;
        TypedSpec::new(
            "swap_req",
            IdType::BigInt,
            IdDefault::Sequence,
            vec![code, meta, field("loose", PgType::Jsonb)],
            vec![],
        )
        .unwrap()
    };
    let metas = [
        J::Null,
        json!({"a": [1, null], "b": {"c": null}}),
        J::Null,
        json!(0),
        json!("x"),
        json!([]),
        J::Null,
    ];
    for (i, meta) in metas.iter().enumerate() {
        let mut d = json!({"code": format!("c{i}"), "meta": meta});
        if i == 0 {
            d["loose"] = J::Null;
        }
        if i == 1 {
            d["loose"] = json!({"k": null});
        }
        b.insert("swap_req", &(i + 1).to_string(), &fields(d))
            .unwrap();
    }
    let hash = |rows: &[(String, String, Fields)]| -> String {
        let mut h = Sha256::new();
        for (m, id, f) in rows.iter().filter(|(m, _, _)| m == "swap_req") {
            h.update(
                format!(
                    "{m}	{id}	{}
",
                    J::Object(f.clone())
                )
                .as_bytes(),
            );
        }
        h.finalize().iter().map(|x| format!("{x:02x}")).collect()
    };
    let before = export_all(&*b);
    let want = hash(&before);
    assert_eq!(
        before
            .iter()
            .filter(|(m, _, f)| m == "swap_req" && f["meta"].is_null())
            .count(),
        3
    );
    b.layout_set(&spec(), "test").unwrap();
    let plan = b.layout_plan("swap_req", LayoutDirection::Apply).unwrap();
    assert!(plan.clean(), "{plan:?}");
    assert_eq!(plan.null_keys, 0, "{plan:?}");
    // The rehearsal of the swap is the same copy and the same comparison, and it succeeds.
    let done = b.layout_apply("swap_req", &SwapOptions::default()).unwrap();
    assert_eq!(done.records, 7);
    assert_eq!(
        hash(&export_all(&*b)),
        want,
        "the export hash after the swap"
    );
    assert_eq!(export_all(&*b), before);
    let r = client(&db)
        .query_one(
            "SELECT count(*) FILTER (WHERE meta = 'null'::jsonb), count(*) FILTER (WHERE meta IS NULL),                     count(*) FILTER (WHERE loose = 'null'::jsonb), count(*) FILTER (WHERE loose IS NULL)              FROM swap_req",
            &[],
        )
        .unwrap();
    let got: Vec<i64> = (0..4).map(|i| r.get(i)).collect();
    assert_eq!(
        got,
        vec![3, 0, 1, 5],
        "'null' in meta (never SQL NULL), loose apart from absent"
    );
    b.layout_revert("swap_req", &SwapOptions::default())
        .unwrap();
    assert_eq!(hash(&export_all(&*b)), want, "and after the way back");
    assert_eq!(export_all(&*b), before);
    // A record with no `meta` key is still refused as required, never its value, and so is one
    // whose key holds a null in a text field (the one empty value of every other kind).
    b.insert("swap_req", "8", &fields(json!({"code": "no meta"})))
        .unwrap();
    b.insert(
        "swap_req",
        "9",
        &fields(json!({"code": null, "meta": null})),
    )
    .unwrap();
    let plan = b.layout_plan("swap_req", LayoutDirection::Apply).unwrap();
    let mut refused: Vec<(String, String)> = plan
        .refused
        .iter()
        .map(|x| (x.id.clone(), x.field.clone()))
        .collect();
    refused.sort();
    assert_eq!(
        refused,
        vec![
            ("8".to_string(), "meta".to_string()),
            ("9".to_string(), "code".to_string())
        ],
        "{plan:?}"
    );
    assert_eq!(
        plan.null_keys, 1,
        "the null of the text field is counted and gone: {plan:?}"
    );
}

#[test]
fn an_undeclared_key_of_a_waiting_model_can_be_left_or_dropped_but_not_set() {
    // Q171: a record that holds a key the model does not declare stays repairable. A write that
    // leaves the key alone, or drops it (a package migration's drop_field writes a null), is not
    // refused; a new value for an undeclared key is.
    let (_db, b) = need_db!();
    seed(&*b, "swap_a", 2);
    let mut extra = doc(3);
    extra["zzz"] = json!("legacy");
    b.insert("swap_a", "3", &fields(extra)).unwrap();
    b.layout_set(&spec("swap_a"), "test").unwrap();
    let plan = b.layout_plan("swap_a", LayoutDirection::Apply).unwrap();
    assert!(plan.refused.iter().any(|f| f.id == "3" && f.field == "zzz"));
    b.apply_checked(&[Op::Patch {
        model: "swap_a".into(),
        id: "3".into(),
        patch: fields(json!({"qty": 5})),
        expect: Vec::new(),
    }])
    .expect("a write that leaves the key alone");
    match b.apply_checked(&[Op::Patch {
        model: "swap_a".into(),
        id: "1".into(),
        patch: fields(json!({"zzz": "new"})),
        expect: Vec::new(),
    }]) {
        Err(crate::ApplyError::Conflict { reason, .. }) => {
            assert!(
                reason.contains("zzz") && reason.contains("not a field"),
                "{reason}"
            );
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    b.apply_checked(&[Op::Patch {
        model: "swap_a".into(),
        id: "3".into(),
        patch: fields(json!({"zzz": null})),
        expect: Vec::new(),
    }])
    .expect("drop_field writes a null");
    let plan = b.layout_plan("swap_a", LayoutDirection::Apply).unwrap();
    assert!(plan.clean(), "the repaired record converts: {plan:?}");
    assert_eq!(
        plan.null_keys, 1,
        "the dropped key is a null, counted and gone"
    );
}

#[test]
fn an_export_just_after_a_swap_in_another_process_leaves_no_model_out() {
    // The second process looked at the catalogue less than a second ago, so its registry is
    // stale. Its export, its count and its next read must still see the model, in either place.
    let (db, a) = need_db!();
    seed(&*a, "swap_a", 5);
    a.layout_set(&spec("swap_a"), "test").unwrap();
    let b = another(&db);
    b.layout_set(&spec("swap_a"), "test").unwrap();
    assert_eq!(b.list("swap_a").unwrap().len(), 5);
    let rows_of = |x: &dyn Backend| {
        export_all(x)
            .iter()
            .filter(|(m, _, _)| m == "swap_a")
            .count()
    };
    a.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    assert_eq!(rows_of(&*b), 5, "after the swap, in the same second");
    assert_eq!(b.total().unwrap(), 6);
    a.layout_revert("swap_a", &SwapOptions::default()).unwrap();
    assert_eq!(rows_of(&*b), 5, "after the way back, in the same second");
    assert_eq!(b.total().unwrap(), 6);
    a.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    let mut seen = 0;
    b.export_all(7, None, &mut |rows| {
        seen += rows.iter().filter(|(m, _, _)| m == "swap_a").count();
        Ok(())
    })
    .unwrap();
    assert_eq!(seen, 5, "export_all too");
}

/// The dates and instants PostgreSQL stores beyond the years 0001 to 9999, and `infinity`, go into
/// the table and back (D104 Decision 9, OR-47 (e)): the export after the conversion and after the
/// way back is the export before, byte for byte and by its hash, for every edge of the ranges.
#[test]
fn layout_round_trip_keeps_dates_and_instants_beyond_the_years_0001_to_9999() {
    use sha2::{Digest, Sha256};
    let (db, b) = need_db!();
    let days = [
        "-infinity",
        "4714-11-24 BC",
        "0044-03-15 BC",
        "0001-12-31 BC",
        "0001-01-01",
        "2024-02-29",
        "9999-12-31",
        "10000-01-01",
        "200000-07-01",
        "5874897-12-31",
        "infinity",
    ];
    let ats = [
        "-infinity",
        "4714-11-24T00:00:00.000000Z BC",
        "0044-03-15T10:00:00.000000Z BC",
        "0001-12-31T23:59:59.999999Z BC",
        "0001-01-01T00:00:00.000000Z",
        "2026-03-29T01:00:00.000000Z",
        "9999-12-31T23:59:59.999999Z",
        "10000-01-01T00:00:00.000000Z",
        "200000-07-01T12:00:00.000000Z",
        "294276-12-31T23:59:59.999999Z",
        "infinity",
    ];
    for (i, (d, a)) in days.iter().zip(ats).enumerate() {
        let mut v = doc(i + 1);
        v["day"] = json!(d);
        v["at"] = json!(a);
        b.insert("swap_a", &(i + 1).to_string(), &fields(v))
            .unwrap();
    }
    b.layout_set(&spec("swap_a"), "test").unwrap();
    let digest = |rows: &[(String, String, Fields)]| {
        let text = serde_json::to_string(rows).unwrap();
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let before = export_all(&*b);
    let plan = b.layout_plan("swap_a", LayoutDirection::Apply).unwrap();
    assert!(plan.clean(), "{plan:?}");
    assert_eq!(plan.records, days.len() as u64);
    b.layout_apply("swap_a", &SwapOptions::default()).unwrap();
    assert!(table_exists(&db, "swap_a"));
    assert_eq!(doc_rows(&db, "swap_a"), 0);
    let after = export_all(&*b);
    assert_eq!(after, before);
    assert_eq!(digest(&after), digest(&before), "the same hash");
    // The table holds them as PostgreSQL's own types do.
    let mut c = client(&db);
    let rows = c
        .query(
            "SELECT day::text, at::text, day = 'infinity'::date, at = '-infinity'::timestamptz FROM swap_a ORDER BY obop_seq",
            &[],
        )
        .unwrap();
    assert_eq!(rows[0].get::<_, String>(0), "-infinity");
    assert_eq!(rows[1].get::<_, String>(0), "4714-11-24 BC");
    assert_eq!(rows[9].get::<_, String>(0), "5874897-12-31");
    assert!(rows[10].get::<_, bool>(2));
    assert!(rows[0].get::<_, bool>(3));
    // A write through the table and the way back.
    b.apply_checked(&[Op::Insert {
        model: "swap_a".into(),
        id: "50".into(),
        fields: fields({
            let mut v = doc(50);
            // The database computes this one.
            v.as_object_mut().unwrap().remove("doubled");
            v["day"] = json!("-infinity");
            v["at"] = json!("infinity");
            v
        }),
    }])
    .unwrap();
    b.apply_checked(&[Op::Delete {
        model: "swap_a".into(),
        id: "50".into(),
    }])
    .unwrap();
    let back = b.layout_revert("swap_a", &SwapOptions::default()).unwrap();
    assert_eq!(back.records, days.len() as u64);
    assert!(!table_exists(&db, "swap_a"));
    assert_eq!(doc_rows(&db, "swap_a"), days.len() as i64);
    let again = export_all(&*b);
    assert_eq!(again, before);
    assert_eq!(
        digest(&again),
        digest(&before),
        "the same hash after the way back"
    );
}
