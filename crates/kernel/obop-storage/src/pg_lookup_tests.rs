//! The lookups by value of D76 package Q9 against a real PostgreSQL server: the specs of
//! `QuerySpec::text_in`, `text_unset`, `int_at_most` and `int_unset` answer what the whole-model read
//! answered, on hostile stored values, and the statement they become is served by an index on the
//! field: the plan of a model of 30,000 records, once the index of the field's slot exists, reads
//! the index and not the model.
//!
//! The index in these tests is made by hand, in the shape D78's builder makes for a declared
//! index (`(model, expr, id)`, the expression from `keyexpr::field_expr`), because this package
//! does not build indexes. The tests return early, saying so, when
//! `OBOP_TEST_POSTGRES_URL` is not set.

use crate::keyexpr::{self, Slot};
use crate::pg_query::boxed;
use crate::pg_sql::{self, DocLayout};
use crate::spec::QuerySpec;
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

fn store() -> Option<(TestDb, Arc<dyn Backend>)> {
    let db = TestDb::new()?;
    let b = crate::open(db.url()).expect("a PostgreSQL store");
    Some((db, b))
}

fn client(db: &TestDb) -> postgres::Client {
    postgres::Client::connect(db.url(), postgres::NoTls).expect("a connection")
}

fn insert_all(b: &Arc<dyn Backend>, model: &str, docs: Vec<J>) {
    let ops: Vec<Op> = docs
        .into_iter()
        .enumerate()
        .map(|(i, d)| Op::Insert {
            model: model.into(),
            id: format!("{model}-{i:06}"),
            fields: fields(d),
        })
        .collect();
    for chunk in ops.chunks(500) {
        b.apply(chunk).unwrap();
    }
}

fn strings(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| s.to_string()).collect()
}

/// Values a stored field can hold that are not what a lookup asks for, and some that are.
fn hostile(i: usize) -> J {
    match i % 14 {
        0 => json!("a"),
        1 => json!("A"),
        2 => json!("a "),
        3 => json!(""),
        4 => json!(null),
        5 => json!(5),
        6 => json!(5.0),
        7 => json!(["a"]),
        8 => json!({"a": 1}),
        9 => json!("b"),
        10 => json!("\u{e5}"),
        11 => json!("a\u{301}"),
        12 => json!(true),
        _ => json!("b"),
    }
}

#[test]
fn text_lookups_answer_what_the_whole_model_read_answered() {
    let Some((_db, b)) = store() else { return };
    let docs: Vec<J> = (0..420)
        .map(|i| {
            let state = ["new", "done", "paid", "cancelled", ""][i % 5];
            let mut d = json!({ "state": state });
            // One in fifteen has no such field at all.
            if i % 15 != 14 {
                d["code"] = hostile(i);
            }
            d
        })
        .collect();
    insert_all(&b, "probe", docs);
    insert_all(&b, "other", vec![json!({"code": "a", "state": "new"}); 30]);
    let all = b.list("probe").unwrap();

    for wanted in [
        strings(&["a"]),
        strings(&["a", "b"]),
        strings(&["A", "\u{e5}", "a\u{301}"]),
        strings(&[""]),
        strings(&["5"]),
        strings(&["a", "x\0y"]),
        strings(&["nothing"]),
    ] {
        for limit in [None, Some(0), Some(1), Some(7)] {
            let spec = QuerySpec::text_in("probe", "code", &wanted, limit).unwrap();
            let got = b.query(&spec).unwrap().expect("answered").rows;
            let mut want: Vec<(String, Fields)> = all
                .iter()
                .filter(|(_, f)| matches!(f.get("code"), Some(J::String(s)) if wanted.contains(s)))
                .cloned()
                .collect();
            if let Some(n) = limit {
                want.truncate(n as usize);
            }
            assert_eq!(got, want, "{wanted:?} {limit:?}");
        }
    }

    // The records that are not a non-empty text, with and without a state.
    let unset = |f: &Fields| !matches!(f.get("code"), Some(J::String(s)) if !s.is_empty());
    let states = strings(&["done", "paid"]);
    for state in [
        None,
        Some(("state", states.as_slice())),
        Some(("state", &[][..])),
    ] {
        let spec = QuerySpec::text_unset("probe", "code", state).unwrap();
        let got = b.query(&spec).unwrap().expect("answered").rows;
        let want: Vec<(String, Fields)> = all
            .iter()
            .filter(|(_, f)| {
                unset(f)
                    && state.is_none_or(
                        |(sf, ok)| matches!(f.get(sf), Some(J::String(s)) if ok.contains(s)),
                    )
            })
            .cloned()
            .collect();
        assert!(state.is_some() || !want.is_empty());
        assert_eq!(got, want, "{state:?}");
    }
}

#[test]
fn the_expiry_lookup_never_misses_an_expired_answer() {
    let Some((_db, b)) = store() else { return };
    let docs: Vec<J> = (0..300)
        .map(|i| match i % 10 {
            0 => json!({"expires_at": 100}),
            1 => json!({"expires_at": 1_000_000}),
            2 => json!({"expires_at": 100.5}),
            3 => json!({"expires_at": "100"}),
            4 => json!({}),
            5 => json!({"expires_at": null}),
            6 => json!({"expires_at": -5}),
            7 => json!({"expires_at": 100.0}),
            8 => json!({"expires_at": 9_223_372_036_854_775_807u64}),
            _ => json!({"expires_at": u64::MAX}),
        })
        .collect();
    insert_all(&b, "answers", docs);
    let all = b.list("answers").unwrap();
    let now: i64 = 5_000;
    // What the sweep deletes: an expiry that is a whole number at most now, or that is no
    // unsigned whole number at all (counted as 0).
    let expired = |f: &Fields| f.get("expires_at").and_then(J::as_u64).unwrap_or(0) <= now as u64;
    let want: Vec<&str> = all
        .iter()
        .filter(|(_, f)| expired(f))
        .map(|(id, _)| id.as_str())
        .collect();
    assert!(want.len() > 100);
    let at_most = QuerySpec::int_at_most("answers", "expires_at", now, None).unwrap();
    let unset = QuerySpec::int_unset("answers", "expires_at", None).unwrap();
    let first = b.query(&at_most).unwrap().expect("answered").rows;
    let second = b.query(&unset).unwrap().expect("answered").rows;
    let mut got: Vec<(String, Fields)> = first.clone();
    got.extend(second.clone());
    let got_ids: Vec<&str> = got.iter().map(|(id, _)| id.as_str()).collect();
    // No record is in both.
    let mut distinct = got_ids.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), got_ids.len(), "a record is in both answers");
    for id in &want {
        assert!(
            got_ids.contains(id),
            "an expired answer was not asked for: {id}"
        );
    }
    // Every extra candidate is one the caller's own check refuses.
    let extra: Vec<_> = got.iter().filter(|(_, f)| !expired(f)).collect();
    assert!(
        !extra.is_empty(),
        "the test needs a candidate that is not expired"
    );
    // The whole numbers come smallest first, the id ends the order, and a page is a prefix.
    let keys: Vec<i64> = first
        .iter()
        .map(|(_, f)| {
            f["expires_at"]
                .as_i64()
                .expect("a whole number at most the bound")
        })
        .collect();
    assert!(keys.windows(2).all(|w| w[0] <= w[1]), "{keys:?}");
    assert!(keys.iter().all(|k| *k <= now));
    let page = QuerySpec::int_at_most("answers", "expires_at", now, Some(11)).unwrap();
    let rows = b.query(&page).unwrap().expect("answered").rows;
    assert_eq!(rows, first[..11].to_vec());
    // The unset ones come in insertion order.
    let page = QuerySpec::int_unset("answers", "expires_at", Some(7)).unwrap();
    let rows = b.query(&page).unwrap().expect("answered").rows;
    assert_eq!(rows, second[..7].to_vec());
}

// ---- the plan -------------------------------------------------------------------------------

/// The plan of the statement of `spec`, as the server's JSON, for the statement run with its own
/// parameters.
fn plan(db: &TestDb, spec: &QuerySpec) -> J {
    let emitted = pg_sql::emit(spec, &DocLayout).unwrap();
    let params = boxed(&emitted.rows.params);
    let refs: Vec<&(dyn postgres::types::ToSql + Sync)> =
        params.iter().map(|b| b.as_ref()).collect();
    let mut c = client(db);
    c.batch_execute("SET plan_cache_mode = force_custom_plan")
        .unwrap();
    let rows = c
        .query(
            &format!("EXPLAIN (FORMAT JSON) {}", emitted.rows.sql),
            &refs,
        )
        .unwrap();
    rows[0].get::<_, J>(0)
}

/// Every node of a plan, depth first.
fn nodes<'a>(p: &'a J, out: &mut Vec<&'a J>) {
    out.push(p);
    if let Some(kids) = p.get("Plans").and_then(J::as_array) {
        for k in kids {
            nodes(k, out);
        }
    }
}

fn index_names(p: &J) -> Vec<String> {
    let mut all = Vec::new();
    nodes(&p[0]["Plan"], &mut all);
    all.iter()
        .filter_map(|n| n.get("Index Name").and_then(J::as_str).map(String::from))
        .collect()
}

fn reads_the_model(p: &J) -> bool {
    let mut all = Vec::new();
    nodes(&p[0]["Plan"], &mut all);
    all.iter().any(|n| n["Node Type"] == "Seq Scan")
        || index_names(p).iter().any(|n| n == "obop_record_seq")
}

/// A 30,000-record model of one kind and 30,000 of noise, so that a plan that reads the model
/// reads 60,000 rows of the table and one that reads an index reads a handful.
const SIZE: usize = 30_000;

fn analyse(db: &TestDb) {
    client(db).batch_execute("ANALYZE obop_record").unwrap();
}

fn index_on(db: &TestDb, name: &str, model: &str, slot: Slot, field: &str) {
    // The shape of a declared index of D78 (`index = true`): `(model, expr, id)`.
    let expr = keyexpr::field_expr(slot, field, None).unwrap();
    let id = keyexpr::id_expr(None).unwrap();
    let _ = model;
    client(db)
        .batch_execute(&format!(
            "CREATE INDEX {name} ON obop_record (model, {expr}, {id})"
        ))
        .unwrap();
}

#[test]
fn a_lookup_by_text_is_served_by_the_index_of_the_field() {
    let Some((db, b)) = store() else { return };
    let docs: Vec<J> = (0..SIZE)
        .map(|i| json!({"slug": format!("page-{i}"), "state": "published"}))
        .collect();
    insert_all(&b, "page", docs);
    insert_all(
        &b,
        "noise",
        (0..SIZE)
            .map(|i| json!({"slug": format!("page-{i}")}))
            .collect(),
    );
    analyse(&db);
    let spec = QuerySpec::text_in("page", "slug", &strings(&["page-777"]), None).unwrap();
    let before = plan(&db, &spec);
    assert!(
        reads_the_model(&before),
        "without an index the model is read: {before}"
    );
    index_on(&db, "obop_test_page_slug", "page", Slot::Str, "slug");
    analyse(&db);
    let after = plan(&db, &spec);
    assert_eq!(
        index_names(&after),
        vec!["obop_test_page_slug".to_string()],
        "one index scan and nothing else: {after}"
    );
    assert!(!reads_the_model(&after), "{after}");
    let rows = b.query(&spec).unwrap().unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1.get("slug"), Some(&json!("page-777")));
}

#[test]
fn a_lookup_of_unnumbered_records_is_served_by_the_index_of_the_field() {
    let Some((db, b)) = store() else { return };
    let docs: Vec<J> = (0..SIZE)
        .map(|i| {
            if i % 3000 == 7 {
                json!({"state": "done"})
            } else {
                json!({"number": format!("N-{i}"), "state": "done"})
            }
        })
        .collect();
    insert_all(&b, "invoice", docs);
    insert_all(
        &b,
        "noise",
        (0..SIZE)
            .map(|i| json!({"number": format!("N-{i}")}))
            .collect(),
    );
    analyse(&db);
    let states = strings(&["done"]);
    let spec = QuerySpec::text_unset("invoice", "number", Some(("state", &states))).unwrap();
    index_on(
        &db,
        "obop_test_invoice_number",
        "invoice",
        Slot::Str,
        "number",
    );
    analyse(&db);
    let p = plan(&db, &spec);
    assert!(
        index_names(&p).contains(&"obop_test_invoice_number".to_string()),
        "the index of the field is read: {p}"
    );
    assert!(!reads_the_model(&p), "{p}");
    let rows = b.query(&spec).unwrap().unwrap().rows;
    assert_eq!(rows.len(), 10);
}

#[test]
fn a_lookup_of_expired_answers_is_served_by_the_index_of_the_field() {
    let Some((db, b)) = store() else { return };
    let docs: Vec<J> = (0..SIZE)
        .map(|i| {
            if i % 3000 == 5 {
                json!({"expires_at": 10})
            } else {
                json!({"expires_at": 1_000_000 + i})
            }
        })
        .collect();
    insert_all(&b, "answers", docs);
    insert_all(
        &b,
        "noise",
        (0..SIZE).map(|i| json!({"expires_at": 10 + i})).collect(),
    );
    analyse(&db);
    let spec = QuerySpec::int_at_most("answers", "expires_at", 5_000, Some(500)).unwrap();
    index_on(
        &db,
        "obop_test_answers_expiry",
        "answers",
        Slot::Int,
        "expires_at",
    );
    analyse(&db);
    let p = plan(&db, &spec);
    assert!(
        index_names(&p).contains(&"obop_test_answers_expiry".to_string()),
        "the index of the field is read: {p}"
    );
    assert!(!reads_the_model(&p), "{p}");
    let rows = b.query(&spec).unwrap().unwrap().rows;
    assert_eq!(rows.len(), 10);
}

#[test]
fn a_lookup_of_answers_without_an_expiry_is_served_by_the_index_of_the_field() {
    let Some((db, b)) = store() else { return };
    let docs: Vec<J> = (0..SIZE)
        .map(|i| {
            if i % 3000 == 5 {
                json!({"result": "{}"})
            } else {
                json!({"expires_at": 1_000_000 + i})
            }
        })
        .collect();
    insert_all(&b, "answers", docs);
    insert_all(
        &b,
        "noise",
        (0..SIZE).map(|i| json!({"expires_at": 10 + i})).collect(),
    );
    analyse(&db);
    let spec = QuerySpec::int_unset("answers", "expires_at", Some(500)).unwrap();
    index_on(
        &db,
        "obop_test_answers_expiry",
        "answers",
        Slot::Int,
        "expires_at",
    );
    analyse(&db);
    let p = plan(&db, &spec);
    assert!(
        index_names(&p).contains(&"obop_test_answers_expiry".to_string()),
        "the index of the field is read: {p}"
    );
    assert!(!reads_the_model(&p), "{p}");
    let rows = b.query(&spec).unwrap().unwrap().rows;
    assert_eq!(rows.len(), 10);
}
