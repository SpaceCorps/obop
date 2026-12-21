//! The PostgreSQL side of the query pushdown (D76) against a real server: the collations and
//! their probe, `lower()` against Rust, the snapshot of a streaming query, data exceptions and
//! other server errors, and `find_in`. Each test has a database of its own (`TestDb`) and returns
//! early, saying so, when `OBOP_TEST_POSTGRES_URL` is not set. The differential test of the
//! emitted SQL against the in-memory evaluator is in `obop-commands` (`pushdown_tests`), which
//! owns the evaluator.

use crate::keyexpr::Slot;
use crate::pg_query::fault::FAULT;
use crate::spec::{
    CmpOp, Col, CollName, CollTag, CollationProbe, Ident, OrderCol, OrderKey, Pred, QuerySpec,
    TextAsk, Total, Val,
};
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
        database: None,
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

/// The collations of the database's text rules that this server has: `default`, `C`, ICU's
/// root and, where the image has the locale, libc `en_US.utf8`.
fn database_collations(c: &mut postgres::Client) -> Vec<CollName> {
    let mut out = vec![CollName::database_default(), CollName::new("C").unwrap()];
    for name in ["und-x-icu", "en_US.utf8"] {
        let quoted = format!("\"{name}\"");
        if c.query_opt("SELECT to_regcollation($1)::oid", &[&quoted])
            .ok()
            .flatten()
            .and_then(|r| r.get::<_, Option<u32>>(0))
            .is_some()
        {
            out.push(CollName::new(name).unwrap());
        }
    }
    out
}

#[test]
fn pg_database_collation_is_checked() {
    // The collation of the database's text rules must exist and be deterministic; a name that is
    // missing or a collation that calls different strings equal is a flag, not an error.
    let Some((db, b)) = store() else { return };
    let mut c = client(&db);
    let ask = |name: &str| {
        let mut p = probe(None);
        p.database = Some(CollName::new(name).unwrap());
        b.ensure_query_support(&p).unwrap().database
    };
    for coll in database_collations(&mut c) {
        let got = ask(coll.as_str());
        assert_eq!(got, Some((coll.clone(), true)), "{coll}");
        assert!(b.query_caps().follows(&coll), "remembered: {coll}");
    }
    assert_eq!(
        ask("no_such_collation_x7"),
        Some((CollName::new("no_such_collation_x7").unwrap(), false))
    );
    assert!(!b.query_caps().follows(&CollName::database_default()));
    if has_icu(&mut c) {
        c.batch_execute(
            "CREATE COLLATION obop_test_nd (provider = icu, locale = 'und-u-ks-level2', \
             deterministic = false)",
        )
        .unwrap();
        assert_eq!(
            ask("obop_test_nd"),
            Some((CollName::new("obop_test_nd").unwrap(), false))
        );
    }
}

/// Text that tests the rules: case, marks, ligatures, digits, punctuation, spaces, other
/// scripts, Han and emoji (the database decides, so nothing is left out).
fn hostile_texts() -> Vec<String> {
    let mut out = strings(&[
        "", " ", "a", "A", "á", "Á", "ä", "Ä", "å", "Å", "æ", "ß", "SS", "ss", "ẞ", "İ", "i", "I",
        "ı", "Σ", "σ", "ς", "ǅ", "ǆ", "ﬁ", "fi", "item 2", "item 10", "Item 1", "a b", "a-b", "ab",
        "a_b", "a%b", "100%", "x_y", "a\\b", "it's", "zebra", "Zebra", "дом", "ДОМ", "ω", "Ω",
        "中文", "日本", "😀", "a😀b", "\u{a0}", "o\u{308}", "ö", "Øre", "øre", "1.5", "10", "9",
    ]);
    let base = out.len();
    let mut r: u64 = 0x5eed;
    for _ in 0..200 {
        let mut s = String::new();
        for _ in 0..(r % 6) {
            r = r.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let pick = (r >> 33) as usize;
            s.push_str(&out[pick % base]);
        }
        r = r.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        out.push(s);
    }
    out
}

#[test]
fn pg_text_answers_follow_the_collation() {
    // The answers that an evaluation in memory takes from the database are the database's own:
    // the rank order is the order of `ORDER BY ... COLLATE`, equal ranks only for equal strings,
    // `contains` is `ILIKE`, and under "C" the rank order is byte order.
    let Some((db, b)) = store() else { return };
    let mut c = client(&db);
    let texts = hostile_texts();
    let needles = strings(&[
        "a", "A", "ss", "SS", "ß", "i", "İ", "σ", "Σ", "%", "_", "\\", "дом", "",
    ]);
    for coll in database_collations(&mut c) {
        let ask = TextAsk {
            coll: Some(coll.clone()),
            rank: texts.clone(),
            contains: needles.iter().map(|n| (n.clone(), texts.clone())).collect(),
        };
        let got = b.text_answers(&ask).unwrap().unwrap();
        assert_eq!(got.rank.len(), texts.len());
        for (i, a) in texts.iter().enumerate() {
            for (j, x) in texts.iter().enumerate() {
                assert_eq!(got.rank[i] == got.rank[j], a == x, "{coll}: {a:?} {x:?}");
            }
        }
        let mut by_rank: Vec<(u64, &String)> = got.rank.iter().copied().zip(&texts).collect();
        by_rank.sort();
        by_rank.dedup();
        let sql = format!(
            "SELECT DISTINCT v, v COLLATE {0} FROM unnest($1::text[]) AS u(v) ORDER BY v COLLATE {0}",
            coll.sql()
        );
        let want: Vec<String> = c
            .query(&sql, &[&texts])
            .unwrap()
            .iter()
            .map(|r| r.get::<_, String>(0))
            .collect();
        let have: Vec<String> = by_rank.iter().map(|(_, s)| (*s).clone()).collect();
        assert_eq!(have, want, "{coll}");
        if coll.as_str() == "C" {
            let mut bytes = want.clone();
            bytes.sort();
            assert_eq!(want, bytes, "C is byte order");
        }
        for ((needle, _), answers) in ask.contains.iter().zip(&got.contains) {
            let sql = format!(
                "SELECT (v COLLATE {}) ILIKE $2::text FROM unnest($1::text[]) WITH ORDINALITY AS u(v, o) ORDER BY o",
                coll.sql()
            );
            let pattern = crate::keyexpr::like_pattern(needle);
            let want: Vec<bool> = c
                .query(&sql, &[&texts, &pattern])
                .unwrap()
                .iter()
                .map(|r| r.get::<_, bool>(0))
                .collect();
            assert_eq!(answers, &want, "{coll} {needle:?}");
            // The escapes hold: `%` and `_` are characters, not wildcards.
            if needle == "%" || needle == "_" || needle == "\\" {
                for (t, a) in texts.iter().zip(answers) {
                    assert_eq!(
                        *a,
                        t.contains(needle.as_str()),
                        "{coll} {needle:?} in {t:?}"
                    );
                }
            }
        }
    }
    let nul = TextAsk {
        coll: Some(CollName::database_default()),
        rank: strings(&["a\0b"]),
        contains: vec![],
    };
    assert!(b.text_answers(&nul).is_err());
    for other in ["memory:", "sqlite::memory:"] {
        let m = crate::open(other).unwrap();
        assert_eq!(
            m.text_answers(&TextAsk::default()).unwrap(),
            None,
            "{other}"
        );
    }
}

#[test]
fn pg_database_rules_query_matches_text_answers() {
    // Two ways to the same rules: a pushed query (the collation in SQL) and the answers an
    // evaluation in memory asks for (`text_answers`), on the same records, must agree on the
    // rows and their order, for ranges, `contains` and both directions.
    let Some((db, b)) = store() else { return };
    let mut c = client(&db);
    let texts = hostile_texts();
    let mut ops: Vec<Op> = texts
        .iter()
        .enumerate()
        .map(|(i, t)| ins("txt", &format!("r{i:04}"), json!({ "t": t })))
        .collect();
    ops.push(ins("txt", "n1", json!({ "t": 5 })));
    ops.push(ins("txt", "n2", json!({})));
    b.apply(&ops).unwrap();
    let ids: Vec<String> = (0..texts.len()).map(|i| format!("r{i:04}")).collect();
    let t = Ident::new("t").unwrap();
    for coll in database_collations(&mut c) {
        let col = Col::Text {
            field: t.clone(),
            coll: coll.clone(),
        };
        let bounds = strings(&["M", "a", "item 2", "ß", "дом", "中"]);
        let needles = strings(&["a", "SS", "İ", "%", "Σ"]);
        let mut ask_rank = texts.clone();
        ask_rank.extend(bounds.iter().cloned());
        let answers = b
            .text_answers(&TextAsk {
                coll: Some(coll.clone()),
                rank: ask_rank.clone(),
                contains: needles.iter().map(|n| (n.clone(), texts.clone())).collect(),
            })
            .unwrap()
            .unwrap();
        let rank = |s: &str| answers.rank[ask_rank.iter().position(|x| x == s).unwrap()];
        let run = |filter: Pred, desc: bool| -> Vec<String> {
            let mut spec = all_of("txt");
            spec.filter = filter;
            spec.order = vec![OrderKey {
                col: OrderCol::Col(col.clone()),
                desc,
                nulls_first: desc,
            }];
            spec.strict = true;
            b.query(&spec)
                .unwrap()
                .unwrap()
                .rows
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        };
        // Order: empty values where PostgreSQL puts NULLs (last ascending, first descending),
        // ties at the id.
        for desc in [false, true] {
            let mut want: Vec<(u64, String)> = texts
                .iter()
                .zip(&ids)
                .map(|(s, id)| (rank(s), id.clone()))
                .collect();
            want.sort_by(|a, x| {
                let o = a.0.cmp(&x.0);
                (if desc { o.reverse() } else { o }).then_with(|| a.1.cmp(&x.1))
            });
            let mut want: Vec<String> = want.into_iter().map(|(_, id)| id).collect();
            let empty = ["n1".to_string(), "n2".to_string()];
            if desc {
                want.splice(0..0, empty);
            } else {
                want.extend(empty);
            }
            assert_eq!(run(Pred::True, desc), want, "{coll} order desc={desc}");
        }
        for bound in &bounds {
            for (op, keep) in [
                (CmpOp::Gt, std::cmp::Ordering::Greater),
                (CmpOp::Lt, std::cmp::Ordering::Less),
            ] {
                let got = run(
                    Pred::Cmp {
                        col: col.clone(),
                        op,
                        val: Val::Text(bound.clone()),
                    },
                    false,
                );
                let mut want: Vec<(u64, String)> = texts
                    .iter()
                    .zip(&ids)
                    .filter(|(s, _)| rank(s).cmp(&rank(bound)) == keep)
                    .map(|(s, id)| (rank(s), id.clone()))
                    .collect();
                want.sort();
                let want: Vec<String> = want.into_iter().map(|(_, id)| id).collect();
                assert_eq!(got, want, "{coll} {op:?} {bound:?}");
            }
        }
        for (k, needle) in needles.iter().enumerate() {
            let got = run(
                Pred::ILike {
                    field: t.clone(),
                    needle: needle.clone(),
                    coll: coll.clone(),
                },
                false,
            );
            let mut want: Vec<(u64, String)> = texts
                .iter()
                .zip(&ids)
                .zip(&answers.contains[k])
                .filter(|(_, hit)| **hit)
                .map(|((s, id), _)| (rank(s), id.clone()))
                .collect();
            want.sort();
            let want: Vec<String> = want.into_iter().map(|(_, id)| id).collect();
            assert_eq!(got, want, "{coll} contains {needle:?}");
        }
    }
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

/// The key `NaN`, `Infinity` and `-Infinity` of a numeric column stays as it is (D105
/// Decision 4 (a), amended 2026-12-02): they have no scale, so `round(k, max(scale(k)))` alone
/// would write `null`. The document layout cannot hold them (its decimal slot refuses them),
/// so the key expression of the statement is run here over a table of numerics.
#[test]
fn nan_and_infinities_are_group_keys_unrounded() {
    use crate::spec::{AggKey, AggSpec};
    use obop_storage_query::pg_sql::{DocLayout, emit_aggregate};
    let s = AggSpec::new(
        QuerySpec::new(Ident::new("t_thing").unwrap()),
        vec![AggKey::Col(Col::Field {
            slot: Slot::Dec,
            field: Ident::new("price").unwrap(),
        })],
        vec![],
    );
    let sql = emit_aggregate(&s, &DocLayout).unwrap().stmt.sql;
    let key = sql
        .strip_prefix("SELECT ")
        .and_then(|r| r.split_once(", count(*)"))
        .map(|(k, _)| k.to_string())
        .unwrap();
    let Some(db) = crate::testing::TestDb::new() else {
        return;
    };
    let q = format!(
        "SELECT {key}, count(*) FROM (SELECT v::numeric AS k1 FROM unnest(ARRAY['NaN',              'Infinity', '-Infinity', '1.5', '1.50', '2', 'NaN']) AS v) s GROUP BY k1              ORDER BY k1 ASC NULLS LAST"
    );
    let rows = db.connect().query(&q, &[]).unwrap();
    let got: Vec<(String, i64)> = rows
        .iter()
        .map(|r| (r.get::<_, String>(0), r.get::<_, i64>(1)))
        .collect();
    let want = [
        ("-Infinity", 1),
        ("1.50", 2),
        ("2", 1),
        ("Infinity", 1),
        ("NaN", 2),
    ];
    let want: Vec<(String, i64)> = want.iter().map(|(k, n)| (k.to_string(), *n)).collect();
    assert_eq!(got, want, "{q}");
}
