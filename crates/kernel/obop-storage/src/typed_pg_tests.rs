//! The typed layout (D104) against a real PostgreSQL server: every column type lands the value
//! exactly, the forms of `numeric`, `numeric(p, s)` and `uuid` that obop accepts and prints are
//! the database's own (a corpus run through the server), and memory, SQLite and PostgreSQL give a
//! typed model the same records under the same writes. Each test has a database of its own and
//! returns early, saying so, when `OBOP_TEST_POSTGRES_URL` is not set.

use crate::testing::TestDb;
use crate::typed::{
    DefaultForm, EnumDef, Gen, IdDefault, IdType, Identity, PgType, TypedField, TypedSpec,
};
use crate::typed_num::{Num, uuid_canonical};
use crate::{ApplyError, Backend, Fields, Op};
use serde_json::{Value as J, json};
use std::sync::Arc;

pub(crate) fn fields(v: J) -> Fields {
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

fn field(name: &str, ty: PgType) -> TypedField {
    TypedField::new(name, ty)
}

/// A model with every column type of D104 Decision 3, a `bigserial` key, an identity column, a
/// default of each closed form and two generated columns.
pub(crate) fn everything() -> TypedSpec {
    let mut code = field("code", PgType::Text);
    code.collation = Some("C".into());
    code.not_null = true;
    let mut line = field("line", PgType::Integer);
    line.identity = Some(Identity::ByDefault);
    let mut made = field("made_at", PgType::Timestamptz);
    made.default = Some(DefaultForm::Now);
    made.not_null = true;
    let mut on = field("made_on", PgType::Date);
    on.default = Some(DefaultForm::CurrentDate);
    let mut who = field("who", PgType::Uuid);
    who.default = Some(DefaultForm::RandomUuid);
    let mut qty = field("qty", PgType::Integer);
    qty.default = Some(DefaultForm::Literal(json!(1)));
    let mut total = field(
        "total",
        PgType::NumericPs {
            precision: 14,
            scale: 2,
        },
    );
    total.generated = Gen::parse("amount * 2");
    let mut label = field("label", PgType::Text);
    label.generated = Gen::parse("upper(code) || '-' || qty::text");
    TypedSpec::new(
        "t_all",
        IdType::BigInt,
        IdDefault::Sequence,
        vec![
            code,
            field("n_small", PgType::SmallInt),
            qty,
            field("n_big", PgType::BigInt),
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
            field("state", PgType::Enum("t_status".into())),
            field("ref_id", PgType::Uuid),
            line,
            made,
            on,
            who,
            total,
            label,
        ],
        vec![EnumDef {
            name: "t_status".into(),
            labels: vec!["open".into(), "paid".into(), "Zeta".into(), "closed".into()],
        }],
    )
    .expect("a valid spec")
}

pub(crate) fn insert(b: &dyn Backend, model: &str, id: &str, v: J) -> Result<(), ApplyError> {
    b.apply_checked(&[Op::Insert {
        model: model.into(),
        id: id.into(),
        fields: fields(v),
    }])
}

fn merge(b: &dyn Backend, model: &str, id: &str, v: J) -> Result<(), ApplyError> {
    b.apply_checked(&[Op::Merge {
        model: model.into(),
        id: id.into(),
        patch: fields(v),
    }])
}

const REF: &str = "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11";

pub(crate) fn sample() -> J {
    json!({
        "code": "ab",
        "n_small": -32768,
        "n_big": 9223372036854775807i64,
        "amount": "1234567.895",
        "anyn": " 1.50e1 ",
        "day": "2026-02-28",
        "at": "2026-03-29T01:30:00.123456Z",
        "flag": true,
        "meta": {"b": [1, 2, {"c": null}], "a": "x"},
        "tags": ["x", "y z", ""],
        "state": "Zeta",
        "ref_id": REF.to_uppercase(),
    })
}

#[test]
fn every_column_type_lands_exactly() {
    let Some((db, b)) = store() else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    let spec = everything();
    b.layout_set(&spec, "test").unwrap();
    // The key draws from its sequence.
    let id = b.next_key("t_all").unwrap().unwrap();
    assert_eq!(id, "1");
    insert(&*b, "t_all", &id, sample()).unwrap();
    let rec = b.get("t_all", "1").unwrap().unwrap();
    // Each value as its column holds it.
    assert_eq!(rec["code"], "ab");
    assert_eq!(rec["n_small"], -32768);
    assert_eq!(rec["n_big"], 9223372036854775807i64);
    assert_eq!(
        rec["amount"], "1234567.90",
        "rounded half away from zero to numeric(12,2)"
    );
    assert_eq!(rec["anyn"], "15.0", "numeric keeps its own scale");
    assert_eq!(rec["day"], "2026-02-28");
    assert_eq!(rec["at"], "2026-03-29T01:30:00.123456Z");
    assert_eq!(rec["flag"], true);
    assert_eq!(rec["meta"], json!({"b": [1, 2, {"c": null}], "a": "x"}));
    assert_eq!(rec["tags"], json!(["x", "y z", ""]));
    assert_eq!(rec["state"], "Zeta");
    assert_eq!(
        rec["ref_id"], REF,
        "a uuid is printed as PostgreSQL prints it"
    );
    // Computed by the database: the generated columns, the defaults and the identity.
    assert_eq!(rec["total"], "2469135.80");
    assert_eq!(rec["label"], "AB-1");
    assert_eq!(rec["qty"], 1);
    assert_eq!(rec["line"], 1);
    let made = rec["made_at"].as_str().unwrap();
    assert!(made.ends_with('Z') && made.len() == 27, "{made}");
    assert_eq!(rec["made_on"].as_str().unwrap().len(), 10);
    let who = rec["who"].as_str().unwrap();
    assert_eq!(uuid_canonical(who).as_deref(), Some(who));
    assert_eq!(&who[14..15], "4", "a version 4 uuid");
    // The columns are the source's own types.
    let mut c = client(&db);
    let rows = c
        .query(
            "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), a.attgenerated::text, \
             a.attidentity::text FROM pg_attribute a WHERE a.attrelid = 't_all'::regclass \
             AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
            &[],
        )
        .unwrap();
    let cols: Vec<(String, String, String, String)> = rows
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
        .collect();
    let ty = |n: &str| {
        cols.iter()
            .find(|c| c.0 == n)
            .unwrap_or_else(|| panic!("{n}"))
            .clone()
    };
    assert_eq!(ty("id").1, "bigint");
    assert_eq!(ty("n_small").1, "smallint");
    assert_eq!(ty("qty").1, "integer");
    assert_eq!(ty("amount").1, "numeric(12,2)");
    assert_eq!(ty("anyn").1, "numeric");
    assert_eq!(ty("day").1, "date");
    assert_eq!(ty("at").1, "timestamp with time zone");
    assert_eq!(ty("flag").1, "boolean");
    assert_eq!(ty("meta").1, "jsonb");
    assert_eq!(ty("tags").1, "text[]");
    assert_eq!(ty("state").1, "t_status");
    assert_eq!(ty("ref_id").1, "uuid");
    assert_eq!(ty("total").2, "s", "a stored generated column");
    assert_eq!(ty("line").3, "d", "a GENERATED BY DEFAULT identity");
    assert_eq!(ty("obop_seq").1, "bigint");
    // The key's default is a sequence the column owns.
    let owned: i64 = c
        .query_one(
            "SELECT count(*) FROM pg_depend d JOIN pg_class s ON s.oid = d.objid AND s.relkind = 'S' \
             WHERE d.refobjid = 't_all'::regclass AND d.deptype = 'a'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(owned, 1);
    // The collation of the text column.
    let coll: String = c
        .query_one(
            "SELECT c.collname::text FROM pg_attribute a JOIN pg_collation c ON c.oid = a.attcollation \
             WHERE a.attrelid = 't_all'::regclass AND a.attname = 'code'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(coll, "C");
    // The enum orders as declared: Zeta sorts before closed, as the labels say, not alphabetically.
    insert(&*b, "t_all", "2", json!({"code": "b", "state": "open"})).unwrap();
    insert(&*b, "t_all", "3", json!({"code": "c", "state": "closed"})).unwrap();
    let order: Vec<String> = c
        .query("SELECT id::text FROM t_all ORDER BY state, id", &[])
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(order, ["2", "1", "3"], "open < Zeta < closed");
    // The sequence drew 1, and the next key is 2 more than that (the ids 2 and 3 were given).
    assert_eq!(b.next_key("t_all").unwrap().unwrap(), "2");
    // The same key written twice is refused as it always was, and nothing changes.
    assert!(insert(&*b, "t_all", "2", json!({"code": "dup"})).is_err());
    assert_eq!(b.count("t_all").unwrap(), 3);
    // The record is not in the document table.
    let docs: i64 = c
        .query_one(
            "SELECT count(*) FROM obop_record WHERE model = 't_all'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(docs, 0);
    // An update recomputes what the database computes, and keeps the rest.
    merge(&*b, "t_all", "1", json!({"code": "zz", "amount": "2.5"})).unwrap();
    let rec = b.get("t_all", "1").unwrap().unwrap();
    assert_eq!(rec["label"], "ZZ-1");
    assert_eq!(rec["total"], "5.00");
    assert_eq!(rec["amount"], "2.50");
    assert_eq!(rec["tags"], json!(["x", "y z", ""]));
}

#[test]
fn a_write_the_contract_refuses_changes_nothing() {
    let Some((_db, b)) = store() else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    b.layout_set(&everything(), "test").unwrap();
    insert(&*b, "t_all", "1", sample()).unwrap();
    for (what, v) in [
        (
            "a key outside the closed set",
            json!({"code": "x", "nope": 1}),
        ),
        ("a number in a text field", json!({"code": 5})),
        (
            "a float in a smallint",
            json!({"code": "x", "n_small": 1.5}),
        ),
        (
            "a smallint out of range",
            json!({"code": "x", "n_small": 40000}),
        ),
        (
            "an integer out of range",
            json!({"code": "x", "qty": 3_000_000_000i64}),
        ),
        (
            "a decimal that overflows",
            json!({"code": "x", "amount": "10000000000.00"}),
        ),
        ("a bad date", json!({"code": "x", "day": "2026-02-30"})),
        (
            "a date in another form",
            json!({"code": "x", "day": "2026-2-3"}),
        ),
        (
            "an instant in another form",
            json!({"code": "x", "at": "2026-03-29T01:30:00Z"}),
        ),
        (
            "a label that is not one",
            json!({"code": "x", "state": "nope"}),
        ),
        ("a bad uuid", json!({"code": "x", "ref_id": "nope"})),
        (
            "a list with a number",
            json!({"code": "x", "tags": ["a", 1]}),
        ),
        ("a generated field", json!({"code": "x", "label": "y"})),
        ("a NOT NULL field left out", json!({"n_small": 1})),
        ("a NUL in a text", json!({"code": "a\u{0}b"})),
    ] {
        let e = insert(&*b, "t_all", "9", v).unwrap_err();
        let text = e.to_string();
        assert!(text.contains("t_all 9"), "{what}: {text}");
        assert!(b.get("t_all", "9").unwrap().is_none(), "{what}");
    }
    // A refused step undoes the whole batch.
    let r = b.apply_checked(&[
        Op::Insert {
            model: "t_all".into(),
            id: "7".into(),
            fields: fields(json!({"code": "ok"})),
        },
        Op::Insert {
            model: "t_all".into(),
            id: "8".into(),
            fields: fields(json!({"code": "bad", "n_small": "x"})),
        },
    ]);
    assert!(r.is_err());
    assert!(
        b.get("t_all", "7").unwrap().is_none(),
        "the first step was undone"
    );
    // The message names the model, the record and the field and never the value.
    let e = insert(
        &*b,
        "t_all",
        "9",
        json!({"code": "x", "amount": "99999999999.99"}),
    )
    .unwrap_err();
    assert!(!e.to_string().contains("99999999999"), "{e}");
}

#[test]
fn the_forms_of_numeric_are_the_databases() {
    let Some((db, _b)) = store() else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    let mut c = client(&db);
    let corpus = [
        "0",
        "-0",
        "-0.0",
        "1",
        "1.50",
        "1.5",
        " 007.10 ",
        "\t1\n",
        "+5",
        "-5",
        ".5",
        "5.",
        "-.5e1",
        "1e2",
        "1E2",
        "1.50e1",
        "1.5e-3",
        "12.5e-1",
        "1e-5",
        "0.000",
        "00.00100",
        "1_000",
        "1_000.000_1",
        "1__0",
        "_1",
        "1_",
        "1_e2",
        "0x1F",
        "0X1f",
        "-0x1F",
        "0x_1F",
        "0x1_F",
        "0x",
        "0o17",
        "0b101",
        "0b102",
        "0b1_01",
        "NaN",
        "nan",
        "-NaN",
        "Infinity",
        "-infinity",
        "+Inf",
        "inf",
        "-inf",
        "infinit",
        "",
        " ",
        ".",
        "e5",
        "1e",
        "1e+",
        "1e+5",
        "1e-",
        "1.2.3",
        "1,5",
        "1 5",
        "١٢",
        "1e1000",
        "1e-1000",
        "0e5",
        "0.0e-5",
        "123456789012345678901234567890.123456789e2",
        "99999999999999999999999999999999999999999",
        "0.1e1_0",
        "1e1_0",
        "- 1",
        "--1",
        "+-1",
        "1+",
        "0x1.5",
        "1.5e",
    ];
    for s in corpus {
        let db_says: Option<String> = match c.query_opt("SELECT ($1::text)::numeric::text", &[&s]) {
            Ok(row) => row.map(|r| r.get(0)),
            Err(_) => None,
        };
        let ours = Num::parse(s).map(|n| n.print());
        assert_eq!(ours, db_says, "numeric input {s:?}");
    }
    // The rounding to numeric(p, s), the ties and the overflows.
    for s in [
        "1.005",
        "-1.005",
        "0.995",
        "0.994999",
        "999.995",
        "99999.995",
        "0.5",
        "-0.5",
        "2.5",
        "1e-3",
        "123456.789",
        "0.001",
        "-0.001",
        "99999999.995",
        "NaN",
        "Infinity",
        "0",
        "7",
    ] {
        for (p, sc) in [(8usize, 2usize), (5, 2), (3, 3), (10, 0), (4, 4)] {
            let q = format!("SELECT ($1::text)::numeric({p},{sc})::text");
            let db_says: Option<String> = c.query_opt(&q, &[&s]).ok().flatten().map(|r| r.get(0));
            let ours = Num::parse(s).and_then(|n| n.fit(p, sc)).map(|n| n.print());
            // NaN and infinity are numeric(p, s) values in PostgreSQL; obop refuses them for a
            // decimal field and the test says so.
            if matches!(s, "NaN" | "Infinity") {
                assert!(ours.is_none());
                continue;
            }
            assert_eq!(ours, db_says, "numeric({p},{sc}) of {s:?}");
        }
    }
    // The order and the equality.
    let ords = [
        "NaN",
        "Infinity",
        "-Infinity",
        "1.50",
        "1.5",
        "-0.0",
        "0",
        "10",
        "9.99",
        "-2",
        "1e1",
    ];
    for a in ords {
        for b in ords {
            let q = "SELECT CASE WHEN ($1::text)::numeric < ($2::text)::numeric THEN -1 \
                     WHEN ($1::text)::numeric = ($2::text)::numeric THEN 0 ELSE 1 END";
            let want: i32 = c.query_one(q, &[&a, &b]).unwrap().get(0);
            let got = Num::parse(a).unwrap().compare(&Num::parse(b).unwrap()) as i32;
            assert_eq!(got, want, "{a} against {b}");
        }
    }
    // Arithmetic: sums and products with PostgreSQL's scales.
    for (a, b) in [
        ("1.5", "2.25"),
        ("1.50", "-2.5"),
        ("0", "0.00"),
        ("99.9", "0.1"),
        ("-1.5", "1.5"),
    ] {
        for (op, f) in [("+", 0), ("-", 1), ("*", 2)] {
            let q = format!("SELECT (($1::text)::numeric {op} ($2::text)::numeric)::text");
            let want: String = c.query_one(&q, &[&a, &b]).unwrap().get(0);
            let (x, y) = (Num::parse(a).unwrap(), Num::parse(b).unwrap());
            let got = match f {
                0 => x.add(&y, false),
                1 => x.add(&y, true),
                _ => x.mul(&y),
            }
            .unwrap()
            .print();
            assert_eq!(got, want, "{a} {op} {b}");
        }
    }
    // round(x, n).
    for (a, n) in [
        ("2.345", 2),
        ("-2.345", 2),
        ("1250", -2),
        ("1249.99", -2),
        ("0.5", 0),
        ("-0.5", 0),
        ("99.5", 0),
        ("5", -1),
    ] {
        let want: String = c
            .query_one(
                "SELECT round(($1::text)::numeric, $2::int)::text",
                &[&a, &n],
            )
            .unwrap()
            .get(0);
        assert_eq!(
            Num::parse(a).unwrap().round(n).unwrap().print(),
            want,
            "round({a}, {n})"
        );
    }
}

#[test]
fn the_forms_of_uuid_are_the_databases() {
    let Some((db, _b)) = store() else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    let mut c = client(&db);
    for s in [
        "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11",
        "A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11",
        "a0eebc999c0b4ef8bb6d6bb9bd380a11",
        "{a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11}",
        "{a0eebc99-9c0b4ef8-bb6d6bb9-bd380a11}",
        "a0ee-bc99-9c0b-4ef8-bb6d-6bb9-bd38-0a11",
        "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a1",
        "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a111",
        "-a0eebc999c0b4ef8bb6d6bb9bd380a11",
        "a0eebc999c0b4ef8bb6d6bb9bd380a11-",
        "a0e-ebc999c0b4ef8bb6d6bb9bd380a11",
        "{a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11",
        "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11}",
        " a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11",
        "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11 ",
        "g0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11",
        "a0eebc99--9c0b-4ef8-bb6d-6bb9bd380a11",
        "{}",
        "",
    ] {
        let db_says: Option<String> = c
            .query_opt("SELECT ($1::text)::uuid::text", &[&s])
            .ok()
            .flatten()
            .map(|r| r.get(0));
        assert_eq!(uuid_canonical(s), db_says, "uuid input {s:?}");
    }
}

/// The same script on memory, SQLite and PostgreSQL gives the same records.
#[test]
fn every_backend_keeps_the_same_contract() {
    let Some((_db, pg)) = store() else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    let mem = crate::open("memory:").unwrap();
    let lite = crate::open("sqlite::memory:").unwrap();
    // The expressions of the model that obop computes itself: the sum and the label.
    let mut spec = everything();
    // An identity column that is not the key is drawn by PostgreSQL only: obop does not count for
    // it on memory and SQLite (the key's own sequence is `next_key`).
    spec.fields.retain(|f| f.identity.is_none());
    for f in spec.fields.iter_mut() {
        // A default that depends on the clock or on chance differs between runs: leave them out of
        // the comparison by not defaulting them here.
        if matches!(
            f.default,
            Some(DefaultForm::Now | DefaultForm::CurrentDate | DefaultForm::RandomUuid)
        ) {
            f.default = None;
            f.not_null = false;
        }
    }
    let spec = TypedSpec::new(
        &spec.model,
        spec.id_type,
        spec.id_default,
        spec.fields,
        spec.enums,
    )
    .unwrap();
    for b in [&mem, &lite, &pg] {
        b.layout_set(&spec, "test").unwrap();
    }
    let script: Vec<(&str, &str, J)> = vec![
        ("insert", "1", sample()),
        (
            "insert",
            "2",
            json!({"code": "b", "amount": "-0.005", "anyn": "-0.0", "state": "open"}),
        ),
        (
            "insert",
            "3",
            json!({"code": "c", "n_small": 7, "tags": [], "meta": [1, "x"]}),
        ),
        ("merge", "1", json!({"amount": "9.994", "flag": null})),
        ("merge", "2", json!({"code": "bb"})),
        (
            "insert",
            "4",
            json!({"code": "d", "ref_id": "{a0eebc99-9c0b4ef8-bb6d6bb9-bd380a11}"}),
        ),
        // Refused on every backend, and changes nothing.
        ("insert", "5", json!({"code": 1})),
        ("merge", "1", json!({"label": "x"})),
        ("insert", "6", json!({"code": "x", "state": "nope"})),
        ("merge", "3", json!({"day": "2026-13-01"})),
    ];
    let mut outcomes: Vec<Vec<bool>> = vec![Vec::new(); 3];
    for (kind, id, v) in &script {
        for (i, b) in [&mem, &lite, &pg].iter().enumerate() {
            let r = if *kind == "insert" {
                insert(&***b, "t_all", id, v.clone())
            } else {
                merge(&***b, "t_all", id, v.clone())
            };
            outcomes[i].push(r.is_ok());
        }
    }
    assert_eq!(
        outcomes[0], outcomes[1],
        "memory and SQLite agree on what is refused"
    );
    assert_eq!(
        outcomes[0], outcomes[2],
        "memory and PostgreSQL agree on what is refused"
    );
    assert_eq!(outcomes[0].iter().filter(|ok| !**ok).count(), 4);
    let key = |b: &Arc<dyn Backend>| -> Vec<(String, Fields)> {
        let mut rows = b.list("t_all").unwrap();
        rows.sort_by(|a, c| a.0.cmp(&c.0));
        rows
    };
    let (m, l, p) = (key(&mem), key(&lite), key(&pg));
    assert_eq!(m.len(), 4);
    assert_eq!(m, l, "memory and SQLite hold the same records");
    assert_eq!(m, p, "memory and PostgreSQL hold the same records");
    // A key that draws its own: memory and SQLite give one more than the largest key there is, and
    // PostgreSQL the next value of the sequence (a given id does not move it).
    assert_eq!(mem.next_key("t_all").unwrap().unwrap(), "5");
    assert_eq!(lite.next_key("t_all").unwrap().unwrap(), "5");
    assert_eq!(pg.next_key("t_all").unwrap().unwrap(), "1");
}

#[test]
fn a_uuid_key_and_the_ids_of_every_type() {
    let Some((db, b)) = store() else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    let uuid_model = TypedSpec::new(
        "t_uuid",
        IdType::Uuid,
        IdDefault::Uuid,
        vec![field("name", PgType::Text)],
        vec![],
    )
    .unwrap();
    let ident_model = TypedSpec::new(
        "t_ident",
        IdType::Integer,
        IdDefault::Identity,
        vec![field("name", PgType::Text)],
        vec![],
    )
    .unwrap();
    let small = TypedSpec::new(
        "t_small",
        IdType::SmallInt,
        IdDefault::IdentityByDefault,
        vec![field("name", PgType::Text)],
        vec![],
    )
    .unwrap();
    let plain = TypedSpec::new(
        "t_text",
        IdType::Text,
        IdDefault::None,
        vec![field("name", PgType::Text)],
        vec![],
    )
    .unwrap();
    for s in [&uuid_model, &ident_model, &small, &plain] {
        b.layout_set(s, "test").unwrap();
    }
    // Uuid ids are accepted in the database's forms and read in one.
    let id = b.next_key("t_uuid").unwrap().unwrap();
    assert_eq!(uuid_canonical(&id).as_deref(), Some(id.as_str()));
    insert(&*b, "t_uuid", &id.to_uppercase(), json!({"name": "a"})).unwrap();
    assert!(b.get("t_uuid", &id).unwrap().is_some());
    assert!(b.get("t_uuid", &id.to_uppercase()).unwrap().is_some());
    assert!(insert(&*b, "t_uuid", "not-a-uuid", json!({"name": "a"})).is_err());
    assert!(b.get("t_uuid", "not-a-uuid").unwrap().is_none());
    // An identity key: the database draws, and the id is text in the answer.
    for want in ["1", "2", "3"] {
        let id = b.next_key("t_ident").unwrap().unwrap();
        assert_eq!(id, want);
        insert(&*b, "t_ident", &id, json!({"name": "n"})).unwrap();
    }
    assert!(
        b.get("t_ident", " +2 ").unwrap().is_some(),
        "an integer id in PostgreSQL's input forms"
    );
    assert!(insert(&*b, "t_small", "40000", json!({})).is_err());
    insert(&*b, "t_small", "100", json!({})).unwrap();
    // The sequence of a restored table goes past its largest key: export, wipe, import.
    let mut rows: Vec<crate::Row> = Vec::new();
    b.export(100, &mut |batch| {
        rows.extend(batch.iter().cloned());
        Ok(())
    })
    .unwrap();
    assert!(rows.iter().any(|(m, _, _)| m == "t_ident"));
    let mut once = Some(rows.clone());
    let n = b.import(true, &mut || Ok(once.take())).unwrap();
    assert_eq!(n, rows.len());
    assert_eq!(b.count("t_ident").unwrap(), 3);
    assert_eq!(
        b.next_key("t_ident").unwrap().unwrap(),
        "4",
        "past the largest key"
    );
    // The export lists the records in the order they were made, whatever table they are in.
    let mut again: Vec<crate::Row> = Vec::new();
    b.export(2, &mut |batch| {
        again.extend(batch.iter().cloned());
        Ok(())
    })
    .unwrap();
    assert_eq!(rows, again);
    // And the typed rows are not documents.
    let mut c = client(&db);
    let docs: i64 = c
        .query_one(
            "SELECT count(*) FROM obop_record WHERE model LIKE 't\\_%'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(docs, 0);
    assert!(b.total().unwrap() >= 5);
    // The catalogue lists the model once, and a second start of the same declaration is a no-op,
    // while a model with another declaration is refused as drift.
    b.layout_set(&plain, "test").unwrap();
    let other = TypedSpec::new(
        "t_text",
        IdType::Text,
        IdDefault::None,
        vec![field("other", PgType::Text)],
        vec![],
    )
    .unwrap();
    let again = crate::open(db.url()).unwrap();
    assert!(
        again
            .layout_set(&other, "test")
            .unwrap_err()
            .contains("layout_drift")
    );
    again.layout_set(&plain, "test").unwrap();
}

#[test]
fn a_model_with_document_rows_is_pending_and_keeps_its_documents() {
    let Some((db, b)) = store() else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    b.insert("t_old", "a", &fields(json!({"name": "x"})))
        .unwrap();
    let spec = TypedSpec::new(
        "t_old",
        IdType::Text,
        IdDefault::None,
        vec![field("name", PgType::Text)],
        vec![],
    )
    .unwrap();
    // The conversion is package Q6b: here the model is only declared, and stays as it was.
    b.layout_set(&spec, "test").unwrap();
    assert!(b.get("t_old", "a").unwrap().is_some());
    let mut c = client(&db);
    let made: bool = c
        .query_one("SELECT to_regclass('t_old') IS NOT NULL", &[])
        .unwrap()
        .get(0);
    assert!(!made, "no table is made for a model that holds documents");
    let rows = b.layout_status().unwrap();
    assert!(rows.iter().any(|r| r.model == "t_old" && !r.typed));
}

#[test]
fn a_declared_collation_must_exist_and_be_deterministic() {
    let Some((db, b)) = store() else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    let one = |model: &str, coll: &str| {
        let mut name = field("name", PgType::Text);
        name.collation = Some(coll.into());
        TypedSpec::new(model, IdType::Text, IdDefault::None, vec![name], vec![]).unwrap()
    };
    // One that is not in the database is refused, naming model and field, and makes no table.
    let e = b
        .layout_set(&one("t_coll_a", "no_such_collation"), "test")
        .unwrap_err();
    assert!(
        e.contains("t_coll_a.name") && e.contains("does not exist"),
        "{e}"
    );
    let mut c = client(&db);
    let made: bool = c
        .query_one("SELECT to_regclass('t_coll_a') IS NOT NULL", &[])
        .unwrap()
        .get(0);
    assert!(!made, "a refused declaration leaves no table");
    // A nondeterministic one calls different strings equal: refused.
    c.batch_execute(
        "CREATE COLLATION t_ci (provider = icu, locale = 'und-u-ks-level2', deterministic = false)",
    )
    .unwrap();
    let e = b.layout_set(&one("t_coll_b", "t_ci"), "test").unwrap_err();
    assert!(e.contains("not deterministic"), "{e}");
    // A deterministic collation is made, and text orders in it.
    b.layout_set(&one("t_coll_c", "C"), "test").unwrap();
    for (i, w) in ["b", "B", "a", "A"].iter().enumerate() {
        insert(&*b, "t_coll_c", &format!("k{i}"), json!({"name": w})).unwrap();
    }
    let order: Vec<String> = c
        .query("SELECT name FROM t_coll_c ORDER BY name", &[])
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(order, ["A", "B", "a", "b"]);
}

/// The three backends with `spec` declared on each.
fn every_backend(spec: &TypedSpec) -> Option<(TestDb, Vec<Arc<dyn Backend>>)> {
    let (db, pg) = store()?;
    let mem = crate::open("memory:").unwrap();
    let lite = crate::open("sqlite::memory:").unwrap();
    let all = vec![mem, lite, pg];
    for b in &all {
        b.layout_set(spec, "test").unwrap();
    }
    Some((db, all))
}

/// D104 Decision 2, amended 2026-12-02 (OR-47, point a): in a `jsonb` field a JSON null is a value
/// (`'null'`) and an absent key is SQL NULL, and the two stay apart in every answer; in a field of
/// any other kind they are one value and a typed model stores no null there.
#[test]
fn json_null_and_an_absent_key_stay_apart_in_a_json_field_and_are_one_value_in_other_kinds() {
    let mut meta = field("meta", PgType::Jsonb);
    meta.not_null = true;
    let spec = TypedSpec::new(
        "t_jn",
        IdType::Text,
        IdDefault::None,
        vec![
            field("code", PgType::Text),
            meta,
            field("loose", PgType::Jsonb),
            field("note", PgType::Text),
        ],
        vec![],
    )
    .unwrap();
    let Some((db, all)) = every_backend(&spec) else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    for b in &all {
        let kind = b.kind();
        insert(
            &**b,
            "t_jn",
            "1",
            json!({"code": "a", "meta": null, "loose": null, "note": null}),
        )
        .unwrap();
        insert(&**b, "t_jn", "2", json!({"code": "b", "meta": {"k": null}})).unwrap();
        // 'null' satisfies NOT NULL; a missing `meta` does not.
        assert!(
            insert(&**b, "t_jn", "3", json!({"code": "c"})).is_err(),
            "{kind}"
        );
        let one = b.get("t_jn", "1").unwrap().unwrap();
        assert_eq!(
            one.get("meta"),
            Some(&J::Null),
            "{kind}: a JSON null is kept"
        );
        assert_eq!(one.get("loose"), Some(&J::Null), "{kind}");
        assert!(!one.contains_key("note"), "{kind}: no null in a text field");
        let two = b.get("t_jn", "2").unwrap().unwrap();
        assert!(
            !two.contains_key("loose"),
            "{kind}: an absent key stays absent"
        );
        assert_eq!(
            two["meta"],
            json!({"k": null}),
            "{kind}: a null inside a value stays"
        );
        // An update: a null sets the value, a key left out leaves it.
        merge(&**b, "t_jn", "2", json!({"loose": null, "note": null})).unwrap();
        let two = b.get("t_jn", "2").unwrap().unwrap();
        assert_eq!(two.get("loose"), Some(&J::Null), "{kind}");
        assert!(!two.contains_key("note"), "{kind}");
        merge(&**b, "t_jn", "2", json!({"code": "bb"})).unwrap();
        assert_eq!(
            b.get("t_jn", "2").unwrap().unwrap().get("loose"),
            Some(&J::Null),
            "{kind}: a write that leaves the key out keeps the null"
        );
        merge(&**b, "t_jn", "2", json!({"loose": {"a": 1}})).unwrap();
        merge(&**b, "t_jn", "2", json!({"loose": null})).unwrap();
        assert_eq!(
            b.get("t_jn", "2").unwrap().unwrap().get("loose"),
            Some(&J::Null),
            "{kind}"
        );
        // The list answers the same.
        let listed = b.list("t_jn").unwrap();
        assert_eq!(listed.len(), 2, "{kind}");
        assert!(
            listed.iter().all(|(_, f)| f.get("meta").is_some()),
            "{kind}"
        );
        assert!(
            listed.iter().all(|(_, f)| !f.contains_key("note")),
            "{kind}"
        );
    }
    // On PostgreSQL the column holds the jsonb value 'null', not SQL NULL.
    let mut c = client(&db);
    let r = c
        .query_one(
            "SELECT meta::text, meta IS NULL, loose::text, loose IS NULL FROM t_jn WHERE id = '1'",
            &[],
        )
        .unwrap();
    assert_eq!(r.get::<_, String>(0), "null");
    assert!(!r.get::<_, bool>(1));
    assert_eq!(r.get::<_, String>(2), "null");
    assert!(!r.get::<_, bool>(3));
}

/// D104 Decision 2, amended 2026-12-02 (OR-47, point b): a `text[]` holds NULL elements, each in
/// its place, on every backend as PostgreSQL does.
#[test]
fn text_lists_keep_their_order_and_their_null_elements() {
    let spec = TypedSpec::new(
        "t_tl",
        IdType::Text,
        IdDefault::None,
        vec![field("tags", PgType::TextArray)],
        vec![],
    )
    .unwrap();
    let Some((db, all)) = every_backend(&spec) else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    let cases = [
        json!(["b", null, "a"]),
        json!([null]),
        json!([null, null]),
        json!([]),
        json!(["", "NULL", "null", "a,b", "{x}", "\"q\"", "\\"]),
    ];
    for (i, v) in cases.iter().enumerate() {
        for b in &all {
            insert(&**b, "t_tl", &i.to_string(), json!({ "tags": v })).unwrap();
            let got = b.get("t_tl", &i.to_string()).unwrap().unwrap();
            assert_eq!(&got["tags"], v, "{}: {v}", b.kind());
        }
    }
    for b in &all {
        // A number, a nested list and a NUL are still refused.
        for bad in [
            json!([1]),
            json!([["a"]]),
            json!([{"a": 1}]),
            json!(["a\u{0}b"]),
        ] {
            assert!(
                insert(&**b, "t_tl", "x", json!({ "tags": bad })).is_err(),
                "{}",
                b.kind()
            );
        }
    }
    let mut c = client(&db);
    let r = c
        .query_one("SELECT tags::text FROM t_tl WHERE id = '0'", &[])
        .unwrap();
    assert_eq!(r.get::<_, String>(0), "{b,NULL,a}");
    let n: i64 = c
        .query_one(
            "SELECT count(*) FROM t_tl WHERE tags = ARRAY[NULL]::text[]",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(n, 1, "an array of one NULL element is not an empty array");
}

/// D104 Decisions 2 and 3, amended 2026-12-02 (OR-47, point e): a date and an instant are held as
/// PostgreSQL holds them, over the whole range of the type and as `infinity` and `-infinity`, in
/// the text PostgreSQL's own forms give, and the ends of the ranges are the database's.
#[test]
fn dates_and_instants_outside_0001_to_9999_and_infinity_equal_postgresql() {
    let spec = TypedSpec::new(
        "t_time",
        IdType::Text,
        IdDefault::None,
        vec![field("day", PgType::Date), field("at", PgType::Timestamptz)],
        vec![],
    )
    .unwrap();
    let Some((db, all)) = every_backend(&spec) else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    let reads = |sql: &str, text: &str| -> bool {
        let mut c = client(&db);
        c.query_opt(sql, &[&text]).is_ok()
    };
    let dates = [
        "2026-03-29",
        "0001-01-01",
        "9999-12-31",
        "10000-01-01",
        "99996-02-29",
        "5874897-12-31",
        "0001-01-01 BC",
        "0044-03-15 BC",
        "0005-02-29 BC",
        "4713-01-01 BC",
        "4714-11-24 BC",
        "infinity",
        "-infinity",
    ];
    let bad_dates = [
        "5874898-01-01",
        "4714-11-23 BC",
        "4714-01-01 BC",
        "0000-01-01",
        "0000-01-01 BC",
        "2026-02-30",
        "0004-02-29 BC",
        "0003-02-29 BC",
        "99998-02-29",
        "2026-03-29 BC ",
        "+infinity",
        "Infinity",
        "epoch",
    ];
    for d in dates {
        assert!(
            reads("SELECT (($1::text)::date)::text", d),
            "PostgreSQL reads {d}"
        );
        assert!(crate::typed_time::date_key(d).is_some(), "{d} is a date");
        for b in &all {
            let id = format!("d {d}");
            insert(&**b, "t_time", &id, json!({ "day": d })).unwrap();
            let got = b.get("t_time", &id).unwrap().unwrap();
            assert_eq!(
                got["day"],
                d,
                "{}: the text the database writes is the text obop keeps",
                b.kind()
            );
        }
    }
    for d in bad_dates {
        assert!(crate::typed_time::date_key(d).is_none(), "{d}");
        for b in &all {
            assert!(
                insert(&**b, "t_time", "bad", json!({ "day": d })).is_err(),
                "{} refuses {d}",
                b.kind()
            );
        }
    }
    // What PostgreSQL itself refuses at the ends of the range.
    for edge in ["5874898-01-01", "4714-11-23 BC", "0000-01-01"] {
        assert!(
            !reads("SELECT (($1::text)::date)::text", edge),
            "PostgreSQL refuses {edge}"
        );
    }
    let instants = [
        "2026-03-29T01:30:00.123456Z",
        "0001-01-01T00:00:00.000000Z",
        "9999-12-31T23:59:59.999999Z",
        "10000-01-01T00:00:00.000000Z",
        "294276-12-31T23:59:59.999999Z",
        "0044-03-15T10:00:00.000000Z BC",
        "0001-12-31T23:59:59.999999Z BC",
        "4714-11-24T00:00:00.000000Z BC",
        "infinity",
        "-infinity",
    ];
    let bad_instants = [
        "294277-01-01T00:00:00.000000Z",
        "5874897-12-31T00:00:00.000000Z",
        "4714-11-23T23:59:59.999999Z BC",
        "2026-03-29T01:30:00Z",
        "2026-03-29T01:30:00.000000+01:00",
        "2026-03-29T24:00:00.000000Z",
        "Infinity",
    ];
    for t in instants {
        assert!(
            reads("SELECT (($1::text)::timestamptz)::text", t),
            "PostgreSQL reads {t}"
        );
        assert!(
            crate::typed_time::instant_key(t).is_some(),
            "{t} is an instant"
        );
        for b in &all {
            let id = format!("t {t}");
            insert(&**b, "t_time", &id, json!({ "at": t })).unwrap();
            let got = b.get("t_time", &id).unwrap().unwrap();
            assert_eq!(got["at"], t, "{}", b.kind());
        }
    }
    for t in bad_instants {
        assert!(crate::typed_time::instant_key(t).is_none(), "{t}");
        for b in &all {
            assert!(
                insert(&**b, "t_time", "bad", json!({ "at": t })).is_err(),
                "{} refuses {t}",
                b.kind()
            );
        }
    }
    for edge in [
        "294277-01-01T00:00:00.000000Z",
        "4714-11-23T23:59:59.999999Z BC",
    ] {
        assert!(
            !reads("SELECT (($1::text)::timestamptz)::text", edge),
            "PostgreSQL refuses {edge}"
        );
    }
    // The order of the column is the order of the keys of obop, `-infinity` first and `infinity`
    // last.
    let mut c = client(&db);
    let mut by_key: Vec<&str> = dates.to_vec();
    by_key.sort_by_key(|d| crate::typed_time::date_key(d).unwrap());
    let by_key: Vec<String> = by_key.iter().map(|d| format!("d {d}")).collect();
    let in_db: Vec<String> = c
        .query(
            "SELECT id FROM t_time WHERE day IS NOT NULL ORDER BY day",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(in_db, by_key);
    let mut by_key: Vec<&str> = instants.to_vec();
    by_key.sort_by_key(|t| crate::typed_time::instant_key(t).unwrap());
    let by_key: Vec<String> = by_key.iter().map(|t| format!("t {t}")).collect();
    let in_db: Vec<String> = c
        .query(
            "SELECT id FROM t_time WHERE at IS NOT NULL ORDER BY at",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(in_db, by_key);
}

/// D104 Q175 (the owner's ruling of 2026-12-02, section 6): on SQLite the counter of a drawn key is
/// kept in the file, so a restart never gives a number out again, as a PostgreSQL sequence does
/// not. Before, a delete of the largest id followed by a restart gave that id again.
#[test]
fn a_drawn_key_is_not_drawn_again_after_a_restart_on_sqlite() {
    let spec = TypedSpec::new(
        "t_seq",
        IdType::BigInt,
        IdDefault::Sequence,
        vec![field("name", PgType::Text)],
        vec![],
    )
    .unwrap();
    let dir = crate::testing::TempPath::dir("obop-typed-seq");
    let url = format!("sqlite://{}", dir.path().join("seq.db").display());
    {
        let b = crate::open(&url).unwrap();
        b.layout_set(&spec, "test").unwrap();
        for want in ["1", "2", "3"] {
            let id = b.next_key("t_seq").unwrap().unwrap();
            assert_eq!(id, want);
            insert(&*b, "t_seq", &id, json!({"name": id})).unwrap();
        }
        // The largest id is deleted, and a drawn id that was never used leaves a gap, as it does
        // in PostgreSQL.
        b.apply_checked(&[Op::Delete {
            model: "t_seq".into(),
            id: "3".into(),
        }])
        .unwrap();
        assert_eq!(b.next_key("t_seq").unwrap().unwrap(), "4");
    }
    let b = crate::open(&url).unwrap();
    b.layout_set(&spec, "test").unwrap();
    assert_eq!(
        b.next_key("t_seq").unwrap().unwrap(),
        "5",
        "after a restart the counter goes on from the last number drawn"
    );
    // A model that draws nothing has no counter.
    let plain = TypedSpec::new(
        "t_plain",
        IdType::Text,
        IdDefault::None,
        vec![field("name", PgType::Text)],
        vec![],
    )
    .unwrap();
    b.layout_set(&plain, "test").unwrap();
    assert_eq!(b.next_key("t_plain").unwrap(), None);
}
