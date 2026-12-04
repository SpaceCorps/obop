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
