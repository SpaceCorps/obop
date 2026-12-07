//! The batched restore of records on PostgreSQL (`pg_import.rs`) against a real server. Each test
//! has databases of its own (`TestDb`) and returns early, saying so, when `OBOP_TEST_POSTGRES_URL`
//! is not set.
//!
//! The oracle is the old path: a restore with one record per statement (`ImportBatch { rows: 1 }`).
//! The differential test restores the same records with it and with several batch sizes into
//! separate databases and compares every table as text, the sequence numbers included.

use super::*;
use crate::pg::Pg;
use crate::pg_import::{ImportBatch, tests::WRITES};
use crate::pgpool::PgPoolConfig;
use crate::testing::TestDb;
use crate::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
use crate::typed_pg_tests::{everything, fields, insert, sample};
use serde_json::json;

fn store(db: &TestDb, rows: usize, bytes: usize) -> Arc<dyn Backend> {
    let pg = Pg::connect_with(db.url(), PgPoolConfig::one_shot())
        .expect("a PostgreSQL store")
        .with_import_batch(ImportBatch { rows, bytes });
    Tracked::new(Arc::new(pg))
}

fn client(db: &TestDb) -> postgres::Client {
    postgres::Client::connect(db.url(), postgres::NoTls).expect("a connection")
}

fn export(b: &dyn Backend) -> Vec<Row> {
    let mut rows = Vec::new();
    b.export(50, &mut |batch| {
        rows.extend_from_slice(batch);
        Ok(())
    })
    .unwrap();
    rows
}

/// Restore `rows` in file batches of `chunk` records.
fn restore(b: &dyn Backend, rows: &[Row], chunk: usize) -> Result<usize> {
    let mut parts: std::collections::VecDeque<Vec<Row>> =
        rows.chunks(chunk.max(1)).map(<[Row]>::to_vec).collect();
    b.import(true, &mut || Ok(parts.pop_front()))
}

/// Every table of the store as text, in the order of its sequence, with the state of the
/// sequences: what "byte for byte" compares.
fn dump(db: &TestDb, typed: &[&str]) -> Vec<String> {
    let mut c = client(db);
    let mut out = Vec::new();
    for r in c
        .query(
            "SELECT seq::text || '|' || model || '|' || id || '|' || data::text
               FROM obop_record ORDER BY seq",
            &[],
        )
        .unwrap()
    {
        out.push(r.get::<_, String>(0));
    }
    for t in typed {
        for r in c
            .query(
                &format!("SELECT x::text FROM \"{t}\" x ORDER BY x.obop_seq"),
                &[],
            )
            .unwrap()
        {
            out.push(format!("{t}|{}", r.get::<_, String>(0)));
        }
    }
    // The sequences: the one of the records, and the ones of the typed tables.
    let seqs: Vec<String> = c
        .query(
            "SELECT schemaname || '.' || sequencename FROM pg_sequences
              WHERE sequencename NOT LIKE 'obop_record_change%' ORDER BY 1",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    for s in seqs {
        let r = c
            .query_one(
                &format!("SELECT last_value::text || '/' || is_called::text FROM {s}"),
                &[],
            )
            .unwrap();
        out.push(format!("sequence {s} {}", r.get::<_, String>(0)));
    }
    for t in ["obop_kv", "obop_counter"] {
        let n: i64 = c
            .query_one(&format!("SELECT count(*) FROM {t}"), &[])
            .unwrap()
            .get(0);
        out.push(format!("{t} {n}"));
    }
    out
}

fn doc(model: &str, id: &str, v: J) -> Row {
    (model.to_string(), id.to_string(), fields(v))
}

/// A model with a generated column and a default that depends on which columns a record names,
/// next to `everything()`.
fn small_typed() -> TypedSpec {
    TypedSpec::new(
        "t_small",
        IdType::Text,
        IdDefault::None,
        vec![
            TypedField::new("name", PgType::Text),
            TypedField::new("n", PgType::Integer),
        ],
        vec![],
    )
    .unwrap()
}

/// A source database with documents and typed records made in an interleaved order, so that the
/// sequence numbers alternate between the document table and the typed tables, and the typed
/// records name different columns (so they are different statements).
fn source(count: usize) -> (TestDb, Vec<Row>) {
    let db = TestDb::new().expect("a database");
    let b = store(&db, 1, 1);
    b.layout_set(&everything(), "test").unwrap();
    b.layout_set(&small_typed(), "test").unwrap();
    for i in 0..count {
        let id = format!("{}", i + 1);
        match i % 5 {
            0 | 3 => insert(
                &*b,
                "t_all",
                &id,
                if i % 2 == 0 {
                    sample()
                } else {
                    json!({"code": format!("c{i}"), "qty": i, "amount": "1.50"})
                },
            )
            .unwrap(),
            1 => insert(
                &*b,
                "t_small",
                &format!("s{i}"),
                if i % 3 == 0 {
                    json!({"name": format!("n{i}")})
                } else {
                    json!({"name": format!("n{i}"), "n": i})
                },
            )
            .unwrap(),
            _ => b
                .apply_checked(&[Op::Insert {
                    model: if i % 2 == 0 { "party" } else { "note" }.into(),
                    id: format!("d{i}"),
                    fields: fields(json!({"name": format!("name {i}"), "n": i, "tags": ["a", "b"], "none": null})),
                }])
                .unwrap(),
        }
    }
    let rows = export(&*b);
    assert_eq!(rows.len(), count);
    (db, rows)
}

/// A target with the same typed models and some old records, which a restore replaces.
fn target(rows: usize, bytes: usize) -> (TestDb, Arc<dyn Backend>) {
    let db = TestDb::new().expect("a database");
    let b = store(&db, rows, bytes);
    b.layout_set(&everything(), "test").unwrap();
    b.layout_set(&small_typed(), "test").unwrap();
    for i in 0..5 {
        b.apply_checked(&[Op::Insert {
            model: "old".into(),
            id: format!("o{i}"),
            fields: fields(json!({"old": i})),
        }])
        .unwrap();
    }
    insert(&*b, "t_small", "old", json!({"name": "old"})).unwrap();
    (db, b)
}

#[test]
fn a_batched_restore_equals_the_one_record_restore_byte_for_byte() {
    if TestDb::new().is_none() {
        return;
    }
    let (_src, rows) = source(240);
    let typed = ["t_all", "t_small"];
    // The oracle: one statement per record.
    let (odb, oracle) = target(1, 1);
    assert_eq!(restore(&*oracle, &rows, 100).unwrap(), rows.len());
    let wanted = dump(&odb, &typed);
    assert!(wanted.len() > rows.len(), "{}", wanted.len());
    assert_eq!(
        export(&*oracle),
        rows,
        "the oracle restores what was exported"
    );
    // Batches of several sizes, a byte limit that cuts runs short, file batches that do not line
    // up with the runs, and the defaults.
    for (rows_per, bytes, chunk) in [
        (2, usize::MAX, 100),
        (3, usize::MAX, 7),
        (7, 200, 1000),
        (500, 600, 13),
        (1000, 1 << 30, 240),
        (
            ImportBatch::default().rows,
            ImportBatch::default().bytes,
            1000,
        ),
    ] {
        let (db, b) = target(rows_per, bytes);
        assert_eq!(
            restore(&*b, &rows, chunk).unwrap(),
            rows.len(),
            "rows {rows_per} bytes {bytes} chunk {chunk}"
        );
        let got = dump(&db, &typed);
        assert_eq!(
            got, wanted,
            "rows {rows_per} bytes {bytes} chunk {chunk}: the tables differ"
        );
        assert_eq!(export(&*b), rows);
    }
}

#[test]
fn what_a_batch_may_hold_is_bounded_by_records_and_by_bytes() {
    if TestDb::new().is_none() {
        return;
    }
    let rows: Vec<Row> = (0..40)
        .map(|i| {
            doc(
                "big",
                &format!("b{i:03}"),
                json!({"text": "x".repeat(1000)}),
            )
        })
        .collect();
    // By records: 40 records in statements of 8.
    let (_d, b) = target(8, usize::MAX);
    WRITES.with(|w| w.borrow_mut().clear());
    restore(&*b, &rows, 40).unwrap();
    let w = WRITES.with(|w| w.borrow().clone());
    assert_eq!(
        w.iter().map(|x| x.0).collect::<Vec<_>>(),
        vec![8; 5],
        "{w:?}"
    );
    // By bytes: 1,000 bytes of text each, a limit of 2,500: two to a statement.
    let (_d, b) = target(500, 2_500);
    WRITES.with(|w| w.borrow_mut().clear());
    restore(&*b, &rows, 40).unwrap();
    let w = WRITES.with(|w| w.borrow().clone());
    assert_eq!(w.len(), 20, "{w:?}");
    assert!(w.iter().all(|x| x.0 == 2 && x.1 <= 2_500 + 50), "{w:?}");
    // A record larger than the limit goes alone, whatever it is among.
    let mut mixed = rows[..3].to_vec();
    mixed.push(doc("big", "huge", json!({"text": "y".repeat(50_000)})));
    mixed.extend_from_slice(&rows[3..6]);
    let (db, b) = target(500, 2_500);
    WRITES.with(|w| w.borrow_mut().clear());
    restore(&*b, &mixed, 100).unwrap();
    let w = WRITES.with(|w| w.borrow().clone());
    assert!(w.iter().any(|x| x.0 == 1 && x.1 > 50_000), "{w:?}");
    assert_eq!(export(&*b), mixed);
    drop(db);
    // One record per statement is the old path: one statement each.
    let (_d, b) = target(1, 1);
    WRITES.with(|w| w.borrow_mut().clear());
    restore(&*b, &rows, 40).unwrap();
    assert!(
        WRITES.with(|w| w.borrow().is_empty()),
        "no run is queued with a batch of 1"
    );
}

#[test]
fn hostile_values_land_exactly_and_never_reach_the_statement_text() {
    if TestDb::new().is_none() {
        return;
    }
    let long = "z".repeat(1_500_000);
    let mut rows = vec![
        doc(
            "p'q\"r",
            "id'; DROP TABLE obop_record; --",
            json!({"a": "it's", "b": "say \"hi\"", "c": "back\\slash \\' \\\\", "d": "$1 $2 ${x} %s {}"}),
        ),
        doc(
            "party",
            "ctl",
            json!({"c": "\u{1}\u{2}\u{7}\u{8}\t\n\u{b}\u{c}\r\u{1b}\u{1f}\u{7f}", "e": ""}),
        ),
        doc("party", "long", json!({"long": long, "k": "v"})),
        doc(
            "party",
            "uni",
            json!({"u": "naïve café \u{1F600} \u{202E}rtl\u{200F} e\u{301} \u{2028}\u{2029} \u{FEFF} 日本語 \u{10FFFF}"}),
        ),
        doc(
            "party",
            "nulls",
            json!({"n": null, "arr": [null, 1, "x", {"deep": null}], "o": {"p": {"q": [[], {}]}}, "t": true, "f": 1.5e300, "big": 9007199254740993i64, "neg": -0.0}),
        ),
        doc("party", "ünï/cødé id ", json!({})),
        doc("party", "", json!({"empty_id": true})),
        doc("", "x", json!({"empty_model": true})),
    ];
    // The same ids, many times over, so that a run holds all of them.
    for i in 0..30 {
        rows.push(doc(
            "party",
            &format!("r{i}"),
            json!({"s": format!("'{i}'\"{i}\""), "n": i}),
        ));
    }
    let (odb, oracle) = target(1, 1);
    restore(&*oracle, &rows, 100).unwrap();
    let wanted = dump(&odb, &[]);
    let back_oracle = export(&*oracle);
    for (rows_per, bytes) in [(500, 4 << 20), (3, 1 << 20), (500, 100)] {
        let (db, b) = target(rows_per, bytes);
        restore(&*b, &rows, 10).unwrap();
        assert_eq!(dump(&db, &[]), wanted, "rows {rows_per} bytes {bytes}");
        assert_eq!(export(&*b), back_oracle);
        // Every record is what was given (PostgreSQL's jsonb keeps numbers and strings as given
        // within its own rules; the oracle goes through the same rules).
        let mut c = client(&db);
        let t: i64 = c
            .query_one("SELECT count(*) FROM obop_record", &[])
            .unwrap()
            .get(0);
        assert_eq!(t as usize, rows.len());
        let text_of = |c: &mut postgres::Client, id: &str| -> J {
            let t: String = c
                .query_one("SELECT data::text FROM obop_record WHERE id = $1", &[&id])
                .unwrap()
                .get(0);
            serde_json::from_str(&t).unwrap()
        };
        assert_eq!(
            text_of(&mut c, "id'; DROP TABLE obop_record; --")["d"],
            "$1 $2 ${x} %s {}"
        );
        assert_eq!(
            text_of(&mut c, "long")["long"].as_str().unwrap().len(),
            1_500_000
        );
    }
}

#[test]
fn an_empty_file_wipes_and_a_single_record_lands() {
    if TestDb::new().is_none() {
        return;
    }
    for (rows_per, bytes) in [(1, 1), (500, 4 << 20)] {
        let (db, b) = target(rows_per, bytes);
        // No batch at all: the old data goes, nothing comes (what restoring an empty backup does).
        assert_eq!(b.import(true, &mut || Ok(None)).unwrap(), 0);
        assert_eq!(b.total().unwrap(), 0);
        assert!(
            dump(&db, &["t_all", "t_small"])
                .iter()
                .all(|l| !l.contains("old"))
        );
        // An empty batch is not the end of the stream.
        let mut feed = vec![
            Some(vec![]),
            Some(vec![doc("party", "one", json!({"a": 1}))]),
            Some(vec![]),
        ]
        .into_iter();
        assert_eq!(
            b.import(true, &mut || Ok(feed.next().flatten())).unwrap(),
            1
        );
        // One record, one batch.
        let one = vec![doc("party", "one", json!({"a": 1}))];
        assert_eq!(restore(&*b, &one, 10).unwrap(), 1);
        assert_eq!(export(&*b), one);
        // One typed record.
        let (_s, rows) = source(5);
        let typed: Vec<Row> = rows
            .into_iter()
            .filter(|r| r.0.starts_with("t_"))
            .take(1)
            .collect();
        assert_eq!(typed.len(), 1);
        assert_eq!(restore(&*b, &typed, 10).unwrap(), 1);
        assert_eq!(export(&*b), typed);
    }
}

#[test]
fn a_bad_record_in_the_last_batch_rolls_everything_back() {
    if TestDb::new().is_none() {
        return;
    }
    // 1,200 good documents; the very last one repeats the key of the first (a duplicate is a
    // failure only the database sees, when the last statement runs).
    let mut rows: Vec<Row> = (0..1200)
        .map(|i| doc("party", &format!("p{i}"), json!({"n": i})))
        .collect();
    rows.push(doc("party", "p0", json!({"n": "again"})));
    for rows_per in [1, 500, 100_000] {
        assert_unchanged_after_failure_seqless(rows_per, &rows, 1000, "duplicate key");
    }
    // The same in a typed table, and the failure in the middle of a run.
    let (_s, good) = source(60);
    let mut typed: Vec<Row> = good;
    let dup = typed.iter().find(|r| r.0 == "t_small").cloned().unwrap();
    typed.push(dup);
    for rows_per in [1, 4, 500] {
        assert_unchanged_after_failure_seqless(rows_per, &typed, 25, "duplicate key");
    }
    // A value of the wrong type for its column fails the run that holds it, in the last batch.
    let mut bad = typed[..typed.len() - 1].to_vec();
    bad.push(doc(
        "t_small",
        "bad",
        json!({"name": "x", "n": "not a number"}),
    ));
    for rows_per in [1, 4, 500] {
        assert_unchanged_after_failure_seqless(rows_per, &bad, 25, "");
    }
    // A record that is not a field of the typed model.
    let mut other = typed[..typed.len() - 1].to_vec();
    other.push(doc("t_small", "bad2", json!({"nope": 1})));
    for rows_per in [1, 4, 500] {
        assert_unchanged_after_failure_seqless(rows_per, &other, 25, "is not a field");
    }
}

/// As `assert_unchanged_after_failure`, comparing the records and the typed tables but not the
/// state of the sequences (a rollback never hands a drawn number back, for either path).
fn assert_unchanged_after_failure_seqless(
    rows_per: usize,
    feed: &[Row],
    chunk: usize,
    wants: &str,
) {
    let (db, b) = target(rows_per, 4 << 20);
    let typed = ["t_all", "t_small"];
    let strip = |v: Vec<String>| -> Vec<String> {
        v.into_iter()
            .filter(|l| !l.starts_with("sequence "))
            .collect()
    };
    let before = strip(dump(&db, &typed));
    let rows_before = export(&*b);
    let e = restore(&*b, feed, chunk).unwrap_err();
    assert!(e.contains(wants), "rows {rows_per}: {e}");
    assert_eq!(strip(dump(&db, &typed)), before, "rows {rows_per}");
    assert_eq!(export(&*b), rows_before, "rows {rows_per}");
    // And the store still works: a restore of good records goes through.
    let good = vec![doc("party", "after", json!({"ok": true}))];
    assert_eq!(restore(&*b, &good, 10).unwrap(), 1);
    assert_eq!(export(&*b), good);
}

#[test]
fn a_typed_restore_checks_the_computed_columns_and_moves_the_sequences() {
    if TestDb::new().is_none() {
        return;
    }
    let (_s, rows) = source(100);
    for rows_per in [1, 6, 500] {
        let (db, b) = target(rows_per, 4 << 20);
        restore(&*b, &rows, 33).unwrap();
        // The computed columns are the database's own, and the sequences go on past the largest
        // key (as `reset_sequences` leaves them, for the old path too).
        let mut c = client(&db);
        let n: i64 = c
            .query_one(
                "SELECT count(*) FROM t_all WHERE total IS NOT NULL AND label IS NOT NULL",
                &[],
            )
            .unwrap()
            .get(0);
        assert!(n > 0);
        let next = b.next_key("t_all").unwrap().unwrap();
        let max: i64 = c
            .query_one("SELECT max(id) FROM t_all", &[])
            .unwrap()
            .get(0);
        assert_eq!(next, (max + 1).to_string(), "rows {rows_per}");
        // The record sequence draws after the restored ones.
        b.apply_checked(&[Op::Insert {
            model: "party".into(),
            id: "next".into(),
            fields: fields(json!({})),
        }])
        .unwrap();
        let top: i64 = c
            .query_one("SELECT max(seq) FROM obop_record", &[])
            .unwrap()
            .get(0);
        let mine: i64 = c
            .query_one("SELECT seq FROM obop_record WHERE id = 'next'", &[])
            .unwrap()
            .get(0);
        assert_eq!(top, mine, "rows {rows_per}");
    }
    // A backup that holds another value for a computed column refuses the restore, in the middle
    // of a run too, and leaves the old data.
    let mut tampered = rows.clone();
    let at = tampered
        .iter()
        .rposition(|r| r.0 == "t_all" && r.2.contains_key("label"))
        .unwrap();
    tampered[at].2.insert("label".into(), json!("FORGED-9"));
    for rows_per in [1, 5, 500] {
        assert_unchanged_after_failure_seqless(
            rows_per,
            &tampered,
            30,
            "is computed by the database",
        );
    }
}

#[test]
fn the_default_batch_restores_a_large_mixed_file_in_the_order_of_its_records() {
    if TestDb::new().is_none() {
        return;
    }
    // 3,000 records of mixed sizes in file batches of 1,000, as the backup reads them: the order
    // of the records is the order of the sequence, and the sealed checksum of a backup is over
    // that order.
    let rows: Vec<Row> = (0..3000)
        .map(|i| {
            let text = "t".repeat(if i % 7 == 0 {
                2_000 + (i * 13) % 18_000
            } else {
                40
            });
            doc(
                if i % 3 == 0 { "alpha" } else { "beta" },
                &format!("{i:05}"),
                json!({"i": i, "text": text}),
            )
        })
        .collect();
    let (db, b) = target(ImportBatch::default().rows, ImportBatch::default().bytes);
    assert_eq!(restore(&*b, &rows, 1000).unwrap(), 3000);
    assert_eq!(export(&*b), rows);
    let mut c = client(&db);
    let texts: Vec<String> = c
        .query("SELECT data::text FROM obop_record ORDER BY seq", &[])
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    let ordered = texts
        .iter()
        .enumerate()
        .all(|(n, t)| serde_json::from_str::<J>(t).unwrap()["i"] == json!(n));
    assert!(ordered);
}

// ---- sparse typed records and the naming of a refused record ----------------------------------------

/// Twelve nullable columns without a default (two of them `json`), and one with a default: the
/// shape of a typed table whose records leave out the columns that are NULL.
fn sparse_typed(with_default: bool) -> TypedSpec {
    let mut qty = TypedField::new("qty", PgType::Integer);
    qty.default = Some(crate::typed::DefaultForm::Literal(json!(1)));
    TypedSpec::new(
        "t_sparse",
        IdType::Text,
        IdDefault::None,
        vec![
            TypedField::new("a_text", PgType::Text),
            TypedField::new("b_int", PgType::Integer),
            TypedField::new("c_big", PgType::BigInt),
            TypedField::new("d_small", PgType::SmallInt),
            TypedField::new("e_bool", PgType::Boolean),
            TypedField::new("f_date", PgType::Date),
            TypedField::new("g_json", PgType::Jsonb),
            TypedField::new("h_json", PgType::Jsonb),
            TypedField::new("i_uuid", PgType::Uuid),
            TypedField::new("j_when", PgType::Timestamptz),
            TypedField::new(
                "k_num",
                PgType::NumericPs {
                    precision: 12,
                    scale: 2,
                },
            ),
            TypedField::new("l_text", PgType::Text),
        ]
        .into_iter()
        .chain(with_default.then_some(qty))
        .collect(),
        vec![],
    )
    .unwrap()
}

/// A sparse typed file: each column is left out of a record on a pseudo-random pattern, a `json`
/// column is sometimes an explicit JSON null (which is a value) and sometimes absent (which is
/// NULL), and the column with a default is sometimes given.
fn sparse_rows(count: usize, null_in_ten: u64) -> Vec<Row> {
    let db = TestDb::new().expect("a database");
    let b = store(&db, 1, 1);
    b.layout_set(&sparse_typed(true), "test").unwrap();
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut roll = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % 10
    };
    for i in 0..count {
        let all = json!({
            "a_text": format!("t{i}"),
            "b_int": i,
            "c_big": 5_000_000_000_i64 + i as i64,
            "d_small": i % 300,
            "e_bool": i % 2 == 0,
            "f_date": "2024-02-29",
            "g_json": {"i": i, "tags": ["x", "y"]},
            "h_json": null,
            "i_uuid": "123e4567-e89b-12d3-a456-426614174000",
            "j_when": "2024-05-06T07:08:09.000000Z",
            "k_num": "12.50",
            "l_text": "quote ' and \\ and \u{e9}",
            "qty": 7,
        });
        let mut obj = all.as_object().unwrap().clone();
        obj.retain(|_, _| roll() >= null_in_ten);
        insert(&*b, "t_sparse", &format!("r{i:05}"), J::Object(obj)).unwrap();
    }
    export(&*b)
}

fn sparse_target(rows: usize, bytes: usize) -> (TestDb, Arc<dyn Backend>) {
    let db = TestDb::new().expect("a database");
    let b = store(&db, rows, bytes);
    b.layout_set(&sparse_typed(true), "test").unwrap();
    (db, b)
}

#[test]
fn a_sparse_typed_restore_is_few_statements_and_equals_the_one_record_restore() {
    if TestDb::new().is_none() {
        return;
    }
    for null_in_ten in [1, 3, 6] {
        let rows = sparse_rows(450, null_in_ten);
        assert_eq!(rows.len(), 450);
        let (odb, oracle) = sparse_target(1, 1);
        assert_eq!(restore(&*oracle, &rows, 100).unwrap(), rows.len());
        let wanted = dump(&odb, &["t_sparse"]);
        assert_eq!(export(&*oracle), rows);
        for (rows_per, chunk) in [(500, 1000), (64, 50), (7, 11)] {
            let (db, b) = sparse_target(rows_per, 4 << 20);
            WRITES.with(|w| w.borrow_mut().clear());
            assert_eq!(restore(&*b, &rows, chunk).unwrap(), rows.len());
            assert_eq!(
                dump(&db, &["t_sparse"]),
                wanted,
                "nulls {null_in_ten}/10 rows {rows_per}: the table differs"
            );
            assert_eq!(export(&*b), rows);
            let w = WRITES.with(|w| w.borrow().clone());
            assert_eq!(w.iter().map(|x| x.0).sum::<usize>(), 450);
            // The number of statements stays near the number of batches, not the number of
            // changes of the 13 columns. Before, every change of any column was a new statement,
            // and until W63 (H-16) a change of `qty`, the column with a default, still was; a
            // restore now names it given or not, so the changes of `qty` are only a margin here.
            let changes = rows
                .windows(2)
                .filter(|p| p[0].2.contains_key("qty") != p[1].2.contains_key("qty"))
                .count();
            assert!(
                w.len() <= 450usize.div_ceil(rows_per) + changes + 1,
                "nulls {null_in_ten}/10 rows {rows_per}: {} statements, {changes} changes of qty",
                w.len()
            );
        }
    }
}

#[test]
fn a_sparse_typed_file_of_plain_columns_is_one_statement_per_batch() {
    if TestDb::new().is_none() {
        return;
    }
    // The same table without the column that has a default: no pattern of NULLs splits a run.
    let db = TestDb::new().expect("a database");
    let b = store(&db, 1, 1);
    let spec = sparse_typed(false);
    b.layout_set(&spec, "test").unwrap();
    let mut x: u64 = 12345;
    for i in 0..300 {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let mut obj = serde_json::Map::new();
        for (k, name) in ["a_text", "b_int", "c_big", "d_small", "e_bool", "k_num"]
            .iter()
            .enumerate()
        {
            if (x >> (20 + k)) & 1 == 1 {
                let v = match *name {
                    "a_text" => json!("x"),
                    "e_bool" => json!(true),
                    "k_num" => json!("1.25"),
                    _ => json!(i),
                };
                obj.insert((*name).into(), v);
            }
        }
        insert(&*b, "t_sparse", &format!("r{i:04}"), J::Object(obj)).unwrap();
    }
    let rows = export(&*b);
    let shapes: std::collections::HashSet<Vec<&String>> =
        rows.iter().map(|r| r.2.keys().collect()).collect();
    assert!(
        shapes.len() > 8,
        "the file has many null patterns: {}",
        shapes.len()
    );
    let tdb = TestDb::new().expect("a database");
    let t = store(&tdb, 500, 4 << 20);
    t.layout_set(&spec, "test").unwrap();
    WRITES.with(|w| w.borrow_mut().clear());
    assert_eq!(restore(&*t, &rows, 40).unwrap(), 300);
    let w = WRITES.with(|w| w.borrow().clone());
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(export(&*t), rows);
}

#[test]
fn a_refused_record_in_a_run_is_named() {
    if TestDb::new().is_none() {
        return;
    }
    // A NUL character is something only the database refuses (jsonb takes no \u0000).
    let mut docs: Vec<Row> = (0..40)
        .map(|i| doc("party", &format!("p{i:02}"), json!({"n": i})))
        .collect();
    docs[17] = doc("party", "p17", json!({"n": "a\u{0}b"}));
    let mut typed: Vec<Row> = (0..40)
        .map(|i| doc("t_small", &format!("s{i:02}"), json!({"name": "x", "n": i})))
        .collect();
    typed[23] = doc("t_small", "s23", json!({"name": "a\u{0}b", "n": 1}));
    // A duplicate inside one run.
    let mut dup: Vec<Row> = (0..40)
        .map(|i| doc("party", &format!("p{i:02}"), json!({"n": i})))
        .collect();
    dup[31] = doc("party", "p05", json!({"n": 1}));
    for (feed, want) in [
        (&docs, "party p17: "),
        (&typed, "t_small s23: "),
        (&dup, "party p05: "),
    ] {
        for rows_per in [1, 7, 500] {
            let (db, b) = target(rows_per, 4 << 20);
            let before = dump(&db, &["t_all", "t_small"]);
            let e = restore(&*b, feed, 40).unwrap_err();
            if rows_per == 1 {
                // The old path: the message is the database's own.
                assert!(!e.is_empty());
            } else {
                assert!(e.contains(want), "rows {rows_per}: {e}");
            }
            let strip = |v: Vec<String>| -> Vec<String> {
                v.into_iter()
                    .filter(|l| !l.starts_with("sequence "))
                    .collect()
            };
            assert_eq!(strip(dump(&db, &["t_all", "t_small"])), strip(before));
        }
    }
}

// ---- a NULL in a column that has a default ------------------------------------------------------------------

/// A model whose nullable columns have defaults: `qty integer DEFAULT 1`, `doc jsonb DEFAULT
/// '{"d": 1}'`, next to a `NOT NULL` column with a default and a plain one.
fn defaulted_typed() -> TypedSpec {
    let mut qty = TypedField::new("qty", PgType::Integer);
    qty.default = Some(crate::typed::DefaultForm::Literal(json!(1)));
    let mut d = TypedField::new("doc", PgType::Jsonb);
    d.default = Some(crate::typed::DefaultForm::Literal(json!({"d": 1})));
    let mut kind = TypedField::new("kind", PgType::Text);
    kind.default = Some(crate::typed::DefaultForm::Literal(json!("x")));
    kind.not_null = true;
    TypedSpec::new(
        "t_defaulted",
        IdType::Text,
        IdDefault::None,
        vec![qty, d, kind, TypedField::new("note", PgType::Text)],
        vec![],
    )
    .unwrap()
}

/// The rows of the table as PostgreSQL prints them, column by column, in the order of the key.
fn defaulted_rows(db: &TestDb) -> Vec<String> {
    client(db)
        .query(
            "SELECT id || '|' || coalesce(qty::text, 'NULL') || '|' ||
                    coalesce(doc::text, 'NULL') || '|' || kind || '|' || coalesce(note, 'NULL')
               FROM t_defaulted ORDER BY id",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect()
}

/// H-16 (W63): a backup leaves a NULL column out of the record, and a restore used to name a column
/// that has a default only when the record gave it, so a NULL came back as the default (`qty`
/// NULL as 1, a `jsonb` SQL NULL as `{"d": 1}`). A restore gives back exactly what the table held,
/// on the path of one record per statement and on the batched path with records of mixed shapes;
/// a JSON null in a `jsonb` column stays a JSON null; a create that leaves the column out still
/// gets the default.
#[test]
fn a_restore_gives_back_a_null_in_a_column_that_has_a_default() {
    if TestDb::new().is_none() {
        return;
    }
    let src = TestDb::new().expect("a database");
    let b = store(&src, 1, 1);
    b.layout_set(&defaulted_typed(), "test").unwrap();
    // Interleaved, so that a batch holds records that give and leave out each column. A create
    // that leaves a column out gets its default, so a NULL is written by a put, which makes a
    // column it leaves out NULL.
    for i in 0..30 {
        let id = format!("r{i:02}");
        let (v, put) = match i % 6 {
            0 => (
                json!({"note": "qty null"}),
                Some(json!({"kind": "x", "note": "qty null", "doc": {"d": 1}})),
            ),
            1 => (json!({"qty": 5, "doc": {"a": i}}), None),
            2 => (json!({}), None),
            3 => (
                json!({"doc": null}),
                Some(json!({"kind": "x", "doc": null})),
            ),
            4 => (json!({"doc": null, "kind": "y"}), None),
            _ => (
                json!({"qty": 7, "note": "doc becomes SQL NULL"}),
                Some(json!({"qty": 7, "kind": "z"})),
            ),
        };
        insert(&*b, "t_defaulted", &id, v).unwrap();
        if let Some(p) = put {
            b.apply_checked(&[Op::Put {
                model: "t_defaulted".into(),
                id: id.clone(),
                fields: fields(p),
            }])
            .unwrap();
        }
    }
    let wanted = defaulted_rows(&src);
    // The source holds each case the restore must keep apart.
    for case in [
        "r00|NULL|{\"d\": 1}|x|qty null",
        "r01|5|{\"a\": 1}|x|NULL",
        "r02|1|{\"d\": 1}|x|NULL",
        "r03|NULL|null|x|NULL",
        "r04|1|null|y|NULL",
        "r05|7|NULL|z|NULL",
    ] {
        assert!(wanted.iter().any(|w| w == case), "{case} in {wanted:#?}");
    }
    let rows = export(&*b);
    assert_eq!(rows.len(), 30);
    for (rows_per, chunk) in [(1, 100), (500, 100), (4, 7)] {
        let db = TestDb::new().expect("a database");
        let t = store(&db, rows_per, 4 << 20);
        t.layout_set(&defaulted_typed(), "test").unwrap();
        assert_eq!(restore(&*t, &rows, chunk).unwrap(), 30);
        assert_eq!(
            defaulted_rows(&db),
            wanted,
            "{rows_per} record(s) per statement: the restored table differs from the source"
        );
        assert_eq!(
            export(&*t),
            rows,
            "{rows_per}: the export of the restored table"
        );
        // A create that leaves the columns out still gets their defaults.
        insert(&*t, "t_defaulted", "new", json!({"note": "made after"})).unwrap();
        assert!(
            defaulted_rows(&db)
                .iter()
                .any(|r| r == "new|1|{\"d\": 1}|x|made after"),
            "{rows_per}: {:#?}",
            defaulted_rows(&db)
        );
    }
}

/// H-16 (W63), without a server: which columns a restore names. A restore names every column
/// that is not computed and has no identity, given or not (absent means NULL), except a `NOT
/// NULL` column with a default, which a backup of a typed table always gives; a create names only
/// what it is given (absent means the default).
#[test]
fn a_restore_names_a_nullable_column_with_a_default_that_the_record_leaves_out() {
    let spec = defaulted_typed();
    let given = fields(json!({"note": "n"}));
    let cols = |restoring: bool, list_plain: bool| -> Vec<String> {
        crate::pg_typed::shape(&spec, "a", &given, restoring, list_plain)
            .unwrap()
            .cols
    };
    for list_plain in [false, true] {
        let c = cols(true, list_plain);
        assert!(
            c.contains(&"qty".to_string()) && c.contains(&"doc".to_string()),
            "a restore (list_plain {list_plain}) names qty and doc: {c:?}"
        );
        assert!(
            !c.contains(&"kind".to_string()),
            "a NOT NULL column with a default that the record leaves out keeps its default: {c:?}"
        );
    }
    assert_eq!(
        cols(false, false),
        ["id", "note"],
        "a create names what it is given"
    );
}

// ---- a rate, not a test ----------------------------------------------------------------------------------

/// Not a test: the rate of a restore into a database that is a few milliseconds away, one record per
/// statement (the old path) against the default batches, for typed records only, documents only, and
/// the worst case for batching, records that alternate between the two layouts.
///
/// `OBOP_TEST_POSTGRES_URL` names the server; `OBOP_TEST_POSTGRES_VIA` is the `host:port` of a delay
/// proxy in front of the same server (the restore goes through it, the databases are made without it);
/// `OBOP_BENCH_RECORDS` is the number of records per case (default 10000).
///
/// ```text
/// OBOP_TEST_POSTGRES_URL=postgres://u@127.0.0.1:5433/postgres OBOP_TEST_POSTGRES_VIA=127.0.0.1:6433 \
///   cargo test -p obop-storage typed_restore_rate -- --ignored --nocapture
/// ```
#[test]
#[ignore = "a measurement: needs a delay proxy, see the comment"]
fn typed_restore_rate() {
    let (Ok(base), Ok(via)) = (
        std::env::var("OBOP_TEST_POSTGRES_URL"),
        std::env::var("OBOP_TEST_POSTGRES_VIA"),
    ) else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL and OBOP_TEST_POSTGRES_VIA");
        return;
    };
    let n: usize = std::env::var("OBOP_BENCH_RECORDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000);
    let authority = |u: &str| -> String {
        let rest = u.split_once("://").unwrap().1;
        let host = rest.split('/').next().unwrap();
        host.rsplit('@').next().unwrap().to_string()
    };
    let typed_row = |i: usize| -> Row {
        doc(
            "t_small",
            &format!("s{i}"),
            json!({"name": format!("name {i} {}", "x".repeat(60)), "n": i}),
        )
    };
    let doc_row = |i: usize| -> Row {
        doc(
            "party",
            &format!("d{i}"),
            json!({"name": format!("name {i}"), "text": "y".repeat(400), "n": i}),
        )
    };
    type Make = Box<dyn Fn(usize) -> Row>;
    let cases: [(&str, Make); 3] = [
        ("typed only", Box::new(typed_row)),
        ("documents only", Box::new(doc_row)),
        (
            "alternating typed and document",
            Box::new(move |i| if i % 2 == 0 { typed_row(i) } else { doc_row(i) }),
        ),
    ];
    for (name, make) in &cases {
        let rows: Vec<Row> = (0..n).map(make).collect();
        for (label, batch_rows) in [("one record per statement", 1), ("default batches", 500)] {
            let db = TestDb::new().expect("a database");
            // The schema and the typed table are made without the delay.
            let direct = store(&db, batch_rows, 4 << 20);
            direct.layout_set(&small_typed(), "test").unwrap();
            drop(direct);
            let url = db.url().replacen(&authority(&base), &via, 1);
            let pg = Pg::connect_with(&url, PgPoolConfig::one_shot())
                .expect("a store through the proxy")
                .with_import_batch(ImportBatch {
                    rows: batch_rows,
                    bytes: 4 << 20,
                });
            let b = Tracked::new(Arc::new(pg));
            b.layout_set(&small_typed(), "test").unwrap();
            let t0 = std::time::Instant::now();
            assert_eq!(restore(&*b, &rows, 1000).unwrap(), n);
            let s = t0.elapsed().as_secs_f64();
            eprintln!(
                "RATE {name}: {label}: {n} records in {s:.1} s = {:.3} ms per record",
                1000.0 * s / n as f64
            );
        }
    }
}
