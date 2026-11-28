//! The PostgreSQL side of the query pushdown (D76) against a real server: the collations and
//! their probe, `lower()` against Rust, the snapshot of a streaming query, data exceptions and
//! other server errors, and `find_in`. Each test has a database of its own (`TestDb`) and returns
//! early, saying so, when `OBOP_TEST_POSTGRES_URL` is not set. The differential test of the
//! emitted SQL against the in-memory evaluator is in `obop-commands` (`pushdown_tests`), which
//! owns the evaluator.

use crate::keyexpr::Slot;
use crate::pg_query::fault::FAULT;
use crate::spec::{CmpOp, Col, CollTag, CollationProbe, Ident, Pred, QuerySpec, Total, Val};
use crate::testing::TestDb;
use crate::{Backend, Fields, Op};
use serde_json::{Value as J, json};
use std::sync::Arc;

fn fields(v: J) -> Fields {
    match v {
        J::Object(m) => m,
        _ => panic!("an object"),
    }
}

fn ins(model: &str, id: &str, v: J) -> Op {
    Op::Insert {
        model: model.into(),
        id: id.into(),
        fields: fields(v),
    }
}

fn store() -> Option<(TestDb, Arc<dyn Backend>)> {
    let db = TestDb::new()?;
    let b = crate::open(db.url()).expect("a PostgreSQL store");
    Some((db, b))
}

fn client(db: &TestDb) -> postgres::Client {
    postgres::Client::connect(db.url(), postgres::NoTls).expect("a connection")
}

fn has_icu(c: &mut postgres::Client) -> bool {
    c.query_opt(
        "SELECT 1 FROM pg_collation WHERE collname = 'und-x-icu'",
        &[],
    )
    .ok()
    .flatten()
    .is_some()
}

fn strings(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| s.to_string()).collect()
}

/// An order every collation of the set agrees with and, for the languages whose letters it shows,
/// an order of their own; `wrong` gets an order no collation has.
fn probe(wrong: Option<CollTag>) -> CollationProbe {
    CollationProbe {
        expected: CollTag::ALL
            .iter()
            .map(|t| {
                let v = match t {
                    _ if Some(*t) == wrong => strings(&["b", "a"]),
                    CollTag::Sv | CollTag::Fi => {
                        strings(&["a", "B", "x2", "x10", "z", "å", "ä", "ö"])
                    }
                    CollTag::De => strings(&["a", "ä", "B", "x2", "x10", "z"]),
                    _ => strings(&["a", "B", "c", "x2", "x10"]),
                };
                (*t, v)
            })
            .collect(),
    }
}

#[test]
fn pg_collations_installed_and_probe_passes() {
    let Some((db, b)) = store() else { return };
    let mut c = client(&db);
    if !has_icu(&mut c) {
        eprintln!("skipped: the server has no ICU");
        return;
    }
    assert!(b.query_caps().pushdown);
    let caps = b.ensure_query_support(&probe(None)).unwrap();
    assert!(caps.pushdown && caps.lower, "{caps:?}");
    assert_eq!(caps.collations, CollTag::ALL.to_vec(), "{caps:?}");
    assert!(caps.collations_failed.is_empty(), "{caps:?}");
    assert_eq!(b.query_caps(), caps, "remembered");
    // Deterministic ICU collations of the managed set.
    let rows = c
        .query(
            "SELECT collname::text, collprovider::text, collisdeterministic FROM pg_collation \
             WHERE collname LIKE 'obop\\_l1\\_%' ORDER BY collname",
            &[],
        )
        .unwrap();
    let got: Vec<(String, String, bool)> = rows
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect();
    let mut want: Vec<(String, String, bool)> = CollTag::ALL
        .iter()
        .map(|t| (t.collation().to_string(), "i".to_string(), true))
        .collect();
    want.sort();
    assert_eq!(got, want);
    // A second check is idempotent, and a collation whose order the probe refutes is not used.
    let caps = b.ensure_query_support(&probe(Some(CollTag::Pl))).unwrap();
    assert!(!caps.collations.contains(&CollTag::Pl), "{caps:?}");
    assert_eq!(caps.collations_failed, vec![CollTag::Pl], "{caps:?}");
    assert_eq!(caps.collations.len(), CollTag::ALL.len() - 1);
}

#[test]
fn pg_lower_matches_rust_to_lowercase() {
    // `contains` is `lower(raw COLLATE "und-x-icu") LIKE pattern` against Rust's `to_lowercase`
    // of the needle. Over long-stable scripts (Latin, Greek, Cyrillic, Armenian) they agree
    // character by character and on the final sigma; D76 Decision 11 lists where the Unicode
    // versions of ICU and Rust differ (AD-3).
    let Some((db, _b)) = store() else { return };
    let mut c = client(&db);
    if !has_icu(&mut c) {
        eprintln!("skipped: the server has no ICU");
        return;
    }
    let mut samples: Vec<String> = [0x1u32..0x250, 0x370..0x400, 0x400..0x530, 0x531..0x590]
        .into_iter()
        .flatten()
        .filter_map(char::from_u32)
        .map(String::from)
        .collect();
    for s in [
        "ΟΔΟΣ",
        "ΣΑΣ ΣΑΣ",
        "Σ",
        "AΣ.",
        "İstanbul",
        "ẞ STRASSE",
        "ǅemal",
        "ΌΣΟΣ'",
    ] {
        samples.push(s.to_string());
    }
    let rows = c
        .query(
            "SELECT s, lower(s COLLATE \"und-x-icu\") FROM unnest($1::text[]) AS t(s)",
            &[&samples],
        )
        .unwrap();
    assert_eq!(rows.len(), samples.len());
    let differ: Vec<String> = rows
        .iter()
        .filter_map(|r| {
            let s: String = r.get(0);
            let l: String = r.get(1);
            (l != s.to_lowercase())
                .then(|| format!("{s:?}: server {l:?}, Rust {:?}", s.to_lowercase()))
        })
        .collect();
    assert!(differ.is_empty(), "{differ:?}");
}

fn all_of(model: &str) -> QuerySpec {
    QuerySpec::new(Ident::new(model).unwrap())
}

#[test]
fn pg_scan_query_is_one_snapshot() {
    // A streaming query reads in chunks of 500 through one portal of one repeatable-read
    // transaction: a write that commits while it runs is not seen, whatever chunk it lands in.
    let Some((_db, b)) = store() else { return };
    let ops: Vec<Op> = (0..1200)
        .map(|i| {
            ins(
                "snap",
                &format!("r{i:04}"),
                json!({"n": i, "keep": i % 3 != 0}),
            )
        })
        .collect();
    for chunk in ops.chunks(300) {
        b.apply(chunk).unwrap();
    }
    let mut spec = all_of("snap");
    spec.filter = Pred::Cmp {
        col: Col::Field {
            slot: Slot::Bool,
            field: Ident::new("keep").unwrap(),
        },
        op: CmpOp::Eq,
        val: Val::Bool(true),
    };
    let mut seen: Vec<(String, J)> = Vec::new();
    let answered = b
        .scan_query(&spec, &mut |id, f| {
            if seen.is_empty() {
                // While the first chunk is read: a new matching record, and a change to a record
                // of a later chunk.
                b.apply(&[
                    ins("snap", "r9999", json!({"n": 9999, "keep": true})),
                    Op::Put {
                        model: "snap".into(),
                        id: "r1100".into(),
                        fields: fields(json!({"n": -1, "keep": true})),
                    },
                ])
                .unwrap();
            }
            seen.push((id.to_string(), f["n"].clone()));
            Ok(true)
        })
        .unwrap();
    assert!(answered);
    assert_eq!(seen.len(), 800, "the records that matched when it began");
    assert!(seen.iter().all(|(id, _)| id != "r9999"));
    let r1100 = seen.iter().find(|(id, _)| id == "r1100").unwrap();
    assert_eq!(r1100.1, json!(1100), "the value as it was");
    let ids: Vec<&str> = seen.iter().map(|(id, _)| id.as_str()).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted, "in insertion order");
    // A visitor that stops early ends the scan.
    let mut n = 0;
    b.scan_query(&spec, &mut |_, _| {
        n += 1;
        Ok(n < 3)
    })
    .unwrap();
    assert_eq!(n, 3);
}

#[test]
fn pg_class22_falls_back_unless_strict() {
    // A data exception (SQLSTATE class 22) is `Ok(None)` and the caller runs the oracle, unless
    // the query is strict. Any other server error is "query failed" with its SQLSTATE, never the
    // server's message, which can quote data.
    let Some((_db, b)) = store() else { return };
    b.apply(&[ins("m", "a", json!({"n": 1}))]).unwrap();
    let divide =
        "SELECT (1 / (g - 1))::text AS id, '{}'::jsonb AS data FROM generate_series(1, 1) AS g";
    let mut spec = all_of("m");
    spec.total = Total::Skip;
    let before = crate::pg_query_data_exceptions();
    FAULT.with(|f| f.set(Some(divide)));
    let lenient = b.query(&spec);
    let lenient_scan = b.scan_query(&spec, &mut |_, _| Ok(true));
    spec.strict = true;
    let strict = b.query(&spec);
    let strict_scan = b.scan_query(&spec, &mut |_, _| Ok(true));
    FAULT.with(|f| f.set(Some("SELECT secret_column_x7 FROM secret_table_x7")));
    let other = b.query(&spec);
    FAULT.with(|f| f.set(None));
    assert_eq!(lenient.unwrap(), None);
    assert!(!lenient_scan.unwrap(), "not answered");
    let e = strict.unwrap_err();
    assert!(e.contains("data exception (SQLSTATE 22012)"), "{e}");
    let e = strict_scan.unwrap_err();
    assert!(e.contains("22012"), "{e}");
    assert!(crate::pg_query_data_exceptions() >= before + 4);
    let e = other.unwrap_err();
    assert!(e.contains("query failed (SQLSTATE 42P01)"), "{e}");
    assert!(
        !e.contains("secret"),
        "the server's message is not returned: {e}"
    );
    // Without a fault the same spec is answered.
    let page = b.query(&spec).unwrap().unwrap();
    assert_eq!(page.rows.len(), 1);
}

/// Records whose `code` is a string, a near miss, missing or of another type.
fn codes() -> Vec<Op> {
    let vals = [
        json!({"code": "a"}),
        json!({"code": "A"}),
        json!({"code": "a "}),
        json!({"code": ""}),
        json!({"code": "ö"}),
        json!({"code": "o\u{308}"}),
        json!({"code": 1}),
        json!({"code": "1"}),
        json!({"code": null}),
        json!({"other": "a"}),
        json!({"code": ["a"]}),
        json!({"code": "a"}),
        json!({"code": "100%"}),
        json!({"code": "x_y"}),
        json!({"code": "it's"}),
    ];
    vals.into_iter()
        .enumerate()
        .map(|(i, v)| ins("coded", &format!("c{i:02}"), v))
        .collect()
}

fn lookups() -> Vec<(Vec<String>, usize)> {
    let s = |xs: &[&str]| strings(xs);
    vec![
        (s(&["a"]), 10),
        (s(&["a"]), 1),
        (s(&["a", "A", "ö"]), 10),
        (s(&[""]), 10),
        (s(&["1"]), 10),
        (s(&["%", "_", "100%", "x_y", "it's"]), 10),
        (s(&["a\0b", "a"]), 10),
        (s(&[]), 10),
        (s(&["a"]), 0),
        (s(&["missing"]), 10),
    ]
}

#[test]
fn pg_find_in_matches_find() {
    // One statement on PostgreSQL, the list of the default implementation everywhere else: the
    // same records, in insertion order, with the limit.
    let Some((_db, b)) = store() else { return };
    b.apply(&codes()).unwrap();
    for (values, limit) in lookups() {
        let got = b.find_in("coded", "code", &values, limit).unwrap();
        let want = crate::find_in_by_list(&*b, "coded", "code", &values, limit).unwrap();
        assert_eq!(got, want, "{values:?} {limit}");
    }
    // A name that is not an identifier is not sent to the database.
    let want = crate::find_in_by_list(&*b, "coded", "co'de", &strings(&["a"]), 10).unwrap();
    assert_eq!(
        b.find_in("coded", "co'de", &strings(&["a"]), 10).unwrap(),
        want
    );
}

#[test]
fn shared_contract_find_in() {
    // All three backends give the same answer.
    let mut backends: Vec<(String, Arc<dyn Backend>)> = vec![
        ("memory".into(), crate::open("memory:").unwrap()),
        ("sqlite".into(), crate::open("sqlite::memory:").unwrap()),
    ];
    let db = TestDb::new();
    if let Some(db) = &db {
        backends.push(("postgres".into(), crate::open(db.url()).unwrap()));
    }
    type Answers = Vec<Vec<(String, Fields)>>;
    let mut answers: Vec<(String, Answers)> = Vec::new();
    for (name, b) in &backends {
        b.apply(&codes()).unwrap();
        answers.push((
            name.clone(),
            lookups()
                .into_iter()
                .map(|(v, l)| b.find_in("coded", "code", &v, l).unwrap())
                .collect(),
        ));
    }
    let (first, want) = &answers[0];
    for (name, got) in &answers[1..] {
        assert_eq!(got, want, "{name} against {first}");
    }
    assert_eq!(want[0].len(), 2, "both records whose code is exactly \"a\"");
}
