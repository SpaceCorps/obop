//! The dates and instants of a typed model over PostgreSQL's whole range (D104 Decisions 2 and 3,
//! OR-47 (e)): 4714-11-24 BC to 5874897-12-31 for a `date`, to 294276-12-31 for an instant, and
//! `infinity` and `-infinity` in both.
//!
//! A typed model answers what PostgreSQL answers for every value PostgreSQL can store. Three
//! answers of every call are held against each other and against queries written by hand on the
//! table: the in-memory evaluator on a memory store, and on PostgreSQL both the statement (the
//! pushdown, D76) and the evaluator forced to answer (the oracle of the pushdown tests). The
//! tests that need a server run when `OBOP_TEST_POSTGRES_URL` is set.
//!
//! Named tests (D104, OR-47 (e)): `wide_dates_differential_on_the_edge_values`,
//! `wide_dates_differential_on_random_values`, `a_cursor_on_infinity_or_year_200000_resumes`,
//! `buckets_of_wide_dates_are_postgresqls_periods`, `a_value_out_of_range_is_refused`,
//! `non_typed_models_keep_the_years_0001_to_9999`, `computed_fields_and_rules_compare_wide_dates`,
//! `a_ref_filter_compares_the_wide_dates_of_a_typed_target`.

use crate::keyexpr_parity::Rng;
use crate::pushdown::{self, Mode, Strategy, TextRules};
use crate::{ADMIN_GROUP, CallError, Dispatcher, Principal, Store, Surface, Value, Vault};
use obop_registry::{FieldDef as F, FieldKind, ModelDef, Module, intern};
use obop_storage::Op;
use obop_storage::spec::CollName;
use obop_storage::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
use obop_types::DataClass;
use obop_values::wide;
use serde_json::Value as J;
use std::cell::RefCell;
use std::sync::Arc;

const U: &str = "wd.user";

fn f(name: &'static str) -> F {
    F::new(name, "d", DataClass::None, false, U)
}

fn t(s: &str) -> Value {
    Value::text(s)
}

fn m(pairs: Vec<(&str, Value)>) -> Value {
    Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn admin() -> Principal {
    Principal::user("root", &[U, ADMIN_GROUP])
}

fn text_of(e: &CallError) -> String {
    match e {
        CallError::Handler(m) => m.clone(),
        other => format!("{other:?}"),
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
                other => panic!("a row without an id: {other:?}"),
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

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort_by_key(|i| i.parse::<i64>().unwrap_or(i64::MAX));
    v
}

/// The model `<p>_ev`: a label and one date and one instant. `typed`: in a table of its own, with
/// a `bigint` key from a sequence.
fn module(p: &str, typed: bool) -> Module {
    let mut model = ModelDef {
        name: intern(&format!("{p}_ev")),
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![
            f("label"),
            f("day").kind(FieldKind::Date),
            f("at").kind(FieldKind::Datetime),
        ],
        commands: vec![],
        ext: Default::default(),
    };
    if typed {
        let spec = TypedSpec::new(
            model.name,
            IdType::BigInt,
            IdDefault::Sequence,
            vec![
                TypedField::new("label", PgType::Text),
                TypedField::new("day", PgType::Date),
                TypedField::new("at", PgType::Timestamptz),
            ],
            vec![],
        )
        .unwrap();
        model.ext.typed = Some(obop_registry::TypedDecl(Arc::new(spec)));
    }
    Module {
        id: p.to_string(),
        name: "Wide dates".into(),
        models: vec![model],
        ..Module::default()
    }
}

struct Rig {
    d: Arc<Dispatcher>,
    p: String,
    store: Store,
    db: Option<obop_storage::testing::TestDb>,
}

impl Rig {
    fn new(store: Store, db: Option<obop_storage::testing::TestDb>, typed: bool) -> Rig {
        let p = format!("wd{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
        let d = Arc::new(Dispatcher::new());
        let m = module(&p, typed);
        let v = obop_registry::check_module(&m);
        assert!(v.is_empty(), "{v:?}");
        d.register_crud(&m, &store);
        d.query_pushdown().set_strict(true);
        d.query_pushdown().set_text_rules(TextRules::Obop);
        let on_pg = db.is_some();
        d.query_pushdown()
            .set_mode(if on_pg { Mode::On } else { Mode::Off });
        d.query_pushdown().set_paging(on_pg);
        Rig { d, p, store, db }
    }

    fn memory(typed: bool) -> Rig {
        Rig::new(Store::open("memory:").unwrap(), None, typed)
    }

    fn pg(typed: bool) -> Option<Rig> {
        let db = obop_storage::testing::TestDb::new()?;
        let store = Store::open(db.url()).unwrap();
        Some(Rig::new(store, Some(db), typed))
    }

    fn model(&self) -> String {
        format!("{}_ev", self.p)
    }

    fn call(&self, cmd: &str, input: Value) -> Result<Value, String> {
        self.d
            .call(
                Surface::Rest,
                &admin(),
                &mut Vault::new(),
                &format!("{}.{cmd}", self.model()),
                &input,
            )
            .map(|r| r.value)
            .map_err(|e| text_of(&e))
    }

    /// `create` through the generated command, so that the validators of the kinds run.
    fn create(&self, label: &str, day: Option<&str>, at: Option<&str>) -> Result<String, String> {
        let mut input = vec![("label", t(label))];
        if let Some(d) = day {
            input.push(("day", t(d)));
        }
        if let Some(a) = at {
            input.push(("at", t(a)));
        }
        match field(&self.call("create", m(input))?, "id") {
            Value::Text(s) => Ok(s.clone()),
            other => panic!("no id: {other:?}"),
        }
    }

    /// One `search`, optionally forced to the evaluator; the strategy it used.
    fn go(&self, input: &Value, forced: bool) -> (Result<Value, String>, Option<Strategy>) {
        pushdown::force::ORACLE.with(|c| c.set(forced));
        pushdown::trace::LAST.with(|c| c.set(None));
        let out = self.call("search", input.clone());
        pushdown::force::ORACLE.with(|c| c.set(false));
        (out, pushdown::trace::LAST.with(|c| c.get()))
    }

    /// The evaluator's answer (on memory the only one).
    fn evaluator(&self, input: &Value) -> Result<Value, String> {
        self.go(input, true).0
    }

    /// The statement's answer, which must have been the statement.
    fn statement(&self, input: &Value) -> Result<Value, String> {
        let (out, how) = self.go(input, false);
        assert_eq!(how, Some(Strategy::Push), "{input:?} answered {out:?}");
        out
    }

    fn agg_rules(&self) {
        // The aggregate of the database's rules is one statement (D105).
        self.d
            .query_pushdown()
            .set_text_rules(TextRules::Database(CollName::new("C").unwrap()));
    }
}

/// A table written by hand: the oracle, on the same database as the rig.
struct Oracle {
    client: RefCell<postgres::Client>,
    table: String,
}

impl Oracle {
    fn new(r: &Rig) -> Oracle {
        let mut client =
            postgres::Client::connect(r.db.as_ref().unwrap().url(), postgres::NoTls).unwrap();
        client.batch_execute("SET TIME ZONE 'UTC'").unwrap();
        Oracle {
            client: RefCell::new(client),
            table: format!("\"{}\"", r.model()),
        }
    }

    /// The ids of `SELECT id FROM table <tail>`, in the order the database gives them.
    fn ids(&self, tail: &str, params: &[&(dyn postgres::types::ToSql + Sync)]) -> Vec<String> {
        let sql = format!("SELECT id::text FROM {} {tail}", self.table);
        self.client
            .borrow_mut()
            .query(&sql, params)
            .unwrap_or_else(|e| panic!("{sql}: {e:?}"))
            .iter()
            .map(|r| r.get::<_, String>(0))
            .collect()
    }

    fn rows(
        &self,
        sql: &str,
        params: &[&(dyn postgres::types::ToSql + Sync)],
    ) -> Vec<postgres::Row> {
        let sql = sql.replace("{t}", &self.table);
        self.client
            .borrow_mut()
            .query(&sql, params)
            .unwrap_or_else(|e| panic!("{sql}: {e:?}"))
    }

    fn scalar_bool(&self, sql: &str, params: &[&(dyn postgres::types::ToSql + Sync)]) -> bool {
        self.rows(sql, params)[0].get::<_, bool>(0)
    }
}

// ---- the values -----------------------------------------------------------------------------

/// Dates: both ends of PostgreSQL's range and the infinities, the first day of year 1 and the day
/// before it (year 1 BC), a leap day, the last day of the old range and the first beyond it,
/// year 200000 and the last date.
const DAYS: [&str; 14] = [
    "-infinity",
    "4714-11-24 BC",
    "0044-03-15 BC",
    "0001-12-31 BC",
    "0001-01-01",
    "1969-12-31",
    "1970-01-01",
    "2024-02-29",
    "2026-03-29",
    "9999-12-31",
    "10000-01-01",
    "200000-07-01",
    "5874897-12-31",
    "infinity",
];

/// Instants: the same places, and the edges of daylight saving time in Europe/Stockholm
/// (2026-03-29T01:00:00Z and 2026-10-25T01:00:00Z), the last instant of the old range and the
/// first beyond it, year 200000 and the last instant.
const ATS: [&str; 23] = [
    "-infinity",
    "4714-11-24T00:00:00.000000Z BC",
    "0044-03-15T10:00:00.000000Z BC",
    "0001-12-31T23:59:59.999999Z BC",
    "0001-01-01T00:00:00.000000Z",
    "1969-12-31T23:59:59.999999Z",
    "1970-01-01T00:00:00.000000Z",
    "2024-02-29T12:00:00.000000Z",
    "2026-03-29T00:59:59.999999Z",
    "2026-03-29T01:00:00.000000Z",
    "2026-10-25T00:59:59.999999Z",
    "2026-10-25T01:00:00.000000Z",
    "9999-12-31T23:59:59.999999Z",
    "10000-01-01T00:00:00.000000Z",
    "200000-07-01T12:00:00.000000Z",
    "200000-01-01T12:00:00.000000Z",
    "5000-06-15T00:00:00.000000Z",
    "294276-12-31T23:59:59.999999Z",
    // Far-future instants within an hour of local midnight in a summer, in Europe/Stockholm
    // (22:30Z is 00:30 the next day) and America/Los_Angeles (07:30Z is 00:30). A zone that
    // forgot its daylight saving time this far out would put each of them on the day before.
    "5000-06-14T22:30:00.000000Z",
    "5000-06-14T07:30:00.000000Z",
    "200000-10-25T22:30:00.000000Z",
    "200000-06-14T07:30:00.000000Z",
    "infinity",
];

/// The edge rows: every instant with the date of the same index, then the dates left over with no
/// instant, and one row with neither (an empty value of both).
fn edge_rows() -> Vec<(String, Option<&'static str>, Option<&'static str>)> {
    let mut rows = Vec::new();
    for (i, at) in ATS.iter().enumerate() {
        rows.push((format!("r{i}"), DAYS.get(i).copied(), Some(*at)));
    }
    for (i, d) in DAYS.iter().enumerate().skip(ATS.len()) {
        rows.push((format!("d{i}"), Some(*d), None));
    }
    // A date for each instant's row and a date twice, so that ties are there.
    rows.push((
        "tie-a".into(),
        Some("2026-03-29"),
        Some("2026-03-29T01:00:00.000000Z"),
    ));
    rows.push((
        "tie-b".into(),
        Some("2026-03-29"),
        Some("2026-03-29T01:00:00.000000Z"),
    ));
    rows.push(("empty".into(), None, None));
    rows
}

fn seed_edges(r: &Rig) {
    for (label, day, at) in edge_rows() {
        r.create(&label, day, at)
            .unwrap_or_else(|e| panic!("{label}: {e}"));
    }
}

/// Every operand of a filter: the values themselves and the other spellings of the same ones.
fn day_operands() -> Vec<String> {
    let mut v: Vec<String> = DAYS.iter().map(|s| s.to_string()).collect();
    v.extend(
        [
            "Infinity",
            "-INFINITY",
            "+infinity",
            "0001-01-01",
            "2026-03-30",
            "1000-01-01 BC",
        ]
        .map(String::from),
    );
    v
}

fn at_operands() -> Vec<String> {
    let mut v: Vec<String> = ATS.iter().map(|s| s.to_string()).collect();
    v.extend(
        [
            "Infinity",
            "2026-03-29T03:00:00+02:00",
            "2026-03-29T03:30:00.5+02:00",
            "0044-03-15T11:00:00+01:00 BC",
            "10000-01-01T01:00:00+01:00",
            "200000-07-01T14:00:00+02:00",
            // The offset takes the instant past year 9999 or before year 1 (D72 alone refuses).
            "9999-12-31T23:00:00-05:00",
            "0001-01-01T00:00:00+01:00",
        ]
        .map(String::from),
    );
    v
}

fn filter(field: &str, op: &str, value: Value) -> Value {
    Value::List(vec![m(vec![
        ("field", t(field)),
        ("op", t(op)),
        ("value", value),
    ])])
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

/// `search`'s answer on every path that can give it: the evaluator on memory, the evaluator on
/// PostgreSQL and the statement. They must be one answer; its ids.
struct World {
    mem: Rig,
    pg: Option<(Rig, Oracle)>,
}

impl World {
    fn new() -> World {
        let mem = Rig::memory(true);
        seed_edges(&mem);
        let pg = Rig::pg(true).map(|r| {
            seed_edges(&r);
            let o = Oracle::new(&r);
            (r, o)
        });
        if pg.is_none() {
            eprintln!("OBOP_TEST_POSTGRES_URL is not set: the PostgreSQL half is skipped");
        }
        World { mem, pg }
    }

    /// As `all`, for a call the statement does not answer by itself (a `bucket` in a filter is
    /// checked in memory): the statement is allowed to be the candidates of one.
    fn all_loose(&self, input: &Value) -> Result<Vec<String>, String> {
        let want = self.mem.evaluator(input).map(|v| ids(&v));
        if let Some((r, _)) = &self.pg {
            assert_eq!(
                r.evaluator(input).map(|v| ids(&v)),
                want,
                "evaluator: {input:?}"
            );
            assert_eq!(
                r.go(input, false).0.map(|v| ids(&v)),
                want,
                "database: {input:?}"
            );
        }
        want
    }

    fn all(&self, input: &Value) -> Result<Vec<String>, String> {
        let want = self.mem.evaluator(input).map(|v| ids(&v));
        if let Some((r, _)) = &self.pg {
            let eval = r.evaluator(input).map(|v| ids(&v));
            let stmt = r.statement(input).map(|v| ids(&v));
            assert_eq!(
                eval, want,
                "evaluator on PostgreSQL against memory: {input:?}"
            );
            assert_eq!(stmt, want, "statement against evaluator: {input:?}");
        }
        want
    }
}

// ---- the tests ------------------------------------------------------------------------------

/// Insert, filter (equal, not equal, range, in, empty), sort and group by bucket over the edge
/// values, on the evaluator and the statement, against queries written by hand.
#[test]
fn wide_dates_differential_on_the_edge_values() {
    let w = World::new();
    // The values are what was written, in the canonical text, whatever the spelling.
    let row = |label: &str| {
        let rows = w
            .mem
            .evaluator(&m(vec![("filter", filter("label", "eq", t(label)))]))
            .unwrap();
        match field(&rows, "rows") {
            Value::List(l) => l[0].clone(),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(field(&row("r0"), "day"), &t("-infinity"));
    assert_eq!(
        field(&row("r2"), "at"),
        &t("0044-03-15T10:00:00.000000Z BC")
    );
    assert_eq!(field(&row("r16"), "at"), &t("5000-06-15T00:00:00.000000Z"));
    assert_eq!(field(&row("r14"), "day"), &Value::Null);
    // `Infinity` and an offset are written in the one form (OR-47 (e): PostgreSQL's text).
    let spelled = w
        .mem
        .create(
            "spelled",
            Some("Infinity"),
            Some("200000-07-01T14:00:00+02:00"),
        )
        .unwrap();
    let spelled = w.mem.call("get", m(vec![("id", t(&spelled))])).unwrap();
    assert_eq!(field(&spelled, "day"), &t("infinity"));
    assert_eq!(field(&spelled, "at"), &t("200000-07-01T12:00:00.000000Z"));
    if let Some((r, _)) = &w.pg {
        r.create(
            "spelled",
            Some("Infinity"),
            Some("200000-07-01T14:00:00+02:00"),
        )
        .unwrap();
    }
    let ops = [
        ("eq", "="),
        ("gt", ">"),
        ("gte", ">="),
        ("lt", "<"),
        ("lte", "<="),
    ];
    let mut checked = 0usize;
    for (fld, ty, operands) in [
        ("day", "date", day_operands()),
        ("at", "timestamptz", at_operands()),
    ] {
        for v in &operands {
            for (op, sql) in ops {
                let got = sorted(w.all(&m(vec![("filter", filter(fld, op, t(v)))])).unwrap());
                if let Some((_, o)) = &w.pg {
                    let want = o.ids(
                        &format!("WHERE {fld} {sql} $1::text::{ty} ORDER BY id::bigint"),
                        &[v],
                    );
                    assert_eq!(got, want, "{fld} {op} {v}");
                }
                checked += 1;
            }
            // `ne` keeps the empty ones (obop's "not equal to"), as `IS DISTINCT FROM` does.
            let got = sorted(
                w.all(&m(vec![("filter", filter(fld, "ne", t(v)))]))
                    .unwrap(),
            );
            if let Some((_, o)) = &w.pg {
                let want = o.ids(
                    &format!("WHERE {fld} IS DISTINCT FROM $1::text::{ty} ORDER BY id::bigint"),
                    &[v],
                );
                assert_eq!(got, want, "{fld} ne {v}");
            }
        }
        // `in`, with spellings that are one value.
        let list: Vec<String> = operands.iter().step_by(2).cloned().collect();
        let got = sorted(
            w.all(&m(vec![(
                "filter",
                filter(fld, "in", Value::List(list.iter().map(|s| t(s)).collect())),
            )]))
            .unwrap(),
        );
        if let Some((_, o)) = &w.pg {
            let want = o.ids(
                &format!("WHERE {fld} = ANY($1::text[]::{ty}[]) ORDER BY id::bigint"),
                &[&list],
            );
            assert_eq!(got, want, "{fld} in");
        }
        for (empty, sql) in [(true, "IS NULL"), (false, "IS NOT NULL")] {
            let got = sorted(
                w.all(&m(vec![(
                    "filter",
                    filter(fld, "is_null", Value::Bool(empty)),
                )]))
                .unwrap(),
            );
            if let Some((_, o)) = &w.pg {
                assert_eq!(
                    got,
                    o.ids(&format!("WHERE {fld} {sql} ORDER BY id::bigint"), &[]),
                    "{fld} {sql}"
                );
            }
        }
    }
    assert!(checked > 100);
    // Orders: the empty ones last in both directions, ties by the key as a number.
    for keys in [
        vec![("day", false)],
        vec![("day", true)],
        vec![("at", false)],
        vec![("at", true)],
        vec![("day", true), ("at", false)],
        vec![("at", true), ("day", true)],
    ] {
        let got = w.all(&m(vec![("order", order(&keys))])).unwrap();
        assert_eq!(got.len(), edge_rows().len() + 1);
        if let Some((_, o)) = &w.pg {
            let by: Vec<String> = keys
                .iter()
                .map(|(f, d)| format!("{f} {} NULLS LAST", if *d { "DESC" } else { "ASC" }))
                .collect();
            let want = o.ids(&format!("ORDER BY {}, id::bigint", by.join(", ")), &[]);
            assert_eq!(got, want, "order {keys:?}");
        }
    }
}

/// A filter with a `bucket` on a typed model's date names the period on the calendar: `eq` finds
/// the records of the period PostgreSQL's own functions put them in, a year beyond 9999 or before
/// 1 AD is in its place (`gt` of the year 9999 is year 10000 and later, `infinity` too), and a
/// label of a period that does not exist is refused.
#[test]
fn a_filter_with_a_bucket_names_the_period_on_the_calendar() {
    let w = World::new();
    for unit in UNITS {
        // The label of each row's date by PostgreSQL's functions, and the rows by label.
        let mut by_label: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        match &w.pg {
            Some((_, o)) => {
                let label = oracle_label(unit, "day");
                for r in o.rows(
                    &format!("SELECT id::text, {label} FROM {{t}} WHERE day IS NOT NULL"),
                    &[],
                ) {
                    by_label
                        .entry(r.get::<_, String>(1))
                        .or_default()
                        .push(r.get::<_, String>(0));
                }
            }
            None => {
                let b = obop_values::Bucket::parse(unit).unwrap();
                for (i, (_, day, _)) in edge_rows().iter().enumerate() {
                    if let Some(d) = day {
                        let k = wide::date_key(d).unwrap();
                        let l = wide::bucket_label(wide::bucket_of_days(k, b), b);
                        by_label.entry(l).or_default().push((i + 1).to_string());
                    }
                }
            }
        }
        for (label, want) in &by_label {
            let input = m(vec![(
                "filter",
                Value::List(vec![m(vec![
                    ("field", t("day")),
                    ("op", t("eq")),
                    ("bucket", t(unit)),
                    ("value", t(label)),
                ])]),
            )]);
            let got = sorted(
                w.all_loose(&input)
                    .unwrap_or_else(|e| panic!("{unit} {label}: {e}")),
            );
            assert_eq!(got, sorted(want.clone()), "{unit} {label}");
        }
    }
    let bucketed = |unit: &str, op: &str, value: &str| {
        let input = m(vec![(
            "filter",
            Value::List(vec![m(vec![
                ("field", t("day")),
                ("op", t(op)),
                ("bucket", t(unit)),
                ("value", t(value)),
            ])]),
        )]);
        w.all_loose(&input)
    };
    // Periods order as time: past the year 9999 and below the year 1 they are where time puts them.
    let by_day = |op: &str, day: &str| {
        sorted(
            w.all(&m(vec![("filter", filter("day", op, t(day)))]))
                .unwrap(),
        )
    };
    assert_eq!(
        sorted(bucketed("year", "gt", "9999").unwrap()),
        by_day("gte", "10000-01-01")
    );
    assert_eq!(
        sorted(bucketed("year", "lt", "0001").unwrap()),
        by_day("lt", "0001-01-01")
    );
    assert_eq!(
        sorted(bucketed("year", "lte", "0001 BC").unwrap()),
        by_day("lt", "0001-01-01")
    );
    assert_eq!(
        sorted(bucketed("month", "gte", "10000-01").unwrap()),
        by_day("gte", "10000-01-01")
    );
    assert_eq!(
        sorted(bucketed("year", "eq", "infinity").unwrap()),
        by_day("eq", "infinity")
    );
    // A label of a period that does not exist is refused, in the words of the old ones (the
    // model's name is in them, so the answer of one rig is looked at).
    for (unit, bad) in [
        ("iso_week", "2025-W53"),
        ("week", "2026-04-14"),
        ("quarter", "2026-Q5"),
        ("month", "2026-13"),
        ("day", "2026-02-30"),
        ("year", "26"),
    ] {
        let input = m(vec![(
            "filter",
            Value::List(vec![m(vec![
                ("field", t("day")),
                ("op", t("eq")),
                ("bucket", t(unit)),
                ("value", t(bad)),
            ])]),
        )]);
        let e = w.mem.evaluator(&input).unwrap_err();
        assert!(e.contains("label"), "{unit} {bad}: {e}");
        if let Some((r, _)) = &w.pg {
            assert!(r.evaluator(&input).unwrap_err().contains("label"));
        }
    }
}

/// A page that ends on an infinity or on a row in year 200000 resumes where it ended, whatever
/// the order and the size of the page, on every path.
#[test]
fn a_cursor_on_infinity_or_year_200000_resumes() {
    let w = World::new();
    let chain = |r: &Rig, forced: bool, base: &Value, limit: i64| -> Vec<String> {
        let mut out = Vec::new();
        let mut after: Option<String> = None;
        for _ in 0..1000 {
            let Value::Map(mut input) = base.clone() else {
                unreachable!()
            };
            input.insert("limit".into(), Value::Int(limit));
            input.insert("total".into(), t("none"));
            if let Some(a) = &after {
                input.insert("after".into(), Value::Text(a.clone()));
            }
            let input = Value::Map(input);
            let page = if forced {
                r.evaluator(&input).unwrap()
            } else {
                r.statement(&input).unwrap()
            };
            out.extend(ids(&page));
            match next(&page) {
                Some(n) => after = Some(n),
                None => return out,
            }
        }
        panic!("the pages do not end");
    };
    for keys in [
        vec![("day", false)],
        vec![("day", true)],
        vec![("at", false)],
        vec![("at", true)],
        vec![("at", true), ("day", false)],
    ] {
        let base = m(vec![("order", order(&keys))]);
        let all = w.all(&base).unwrap();
        for limit in [1, 2, 3, 7] {
            assert_eq!(
                chain(&w.mem, true, &base, limit),
                all,
                "memory {keys:?} by {limit}"
            );
            if let Some((r, _)) = &w.pg {
                assert_eq!(
                    chain(r, false, &base, limit),
                    all,
                    "statement {keys:?} by {limit}"
                );
                assert_eq!(
                    chain(r, true, &base, limit),
                    all,
                    "evaluator {keys:?} by {limit}"
                );
            }
        }
    }
    // A page that ends exactly on `infinity` (the last row with a date, descending the first) and
    // on year 200000 has a cursor that opens again.
    let base = m(vec![("order", order(&[("day", true)]))]);
    for (r, forced) in std::iter::once((&w.mem, true))
        .chain(w.pg.iter().flat_map(|(r, _)| [(r, true), (r, false)]))
    {
        let mut input = match base.clone() {
            Value::Map(m) => m,
            _ => unreachable!(),
        };
        input.insert("limit".into(), Value::Int(1));
        let first = if forced {
            r.evaluator(&Value::Map(input.clone())).unwrap()
        } else {
            r.statement(&Value::Map(input.clone())).unwrap()
        };
        let row = &ids(&first)[0];
        let at_infinity = r.call("get", m(vec![("id", t(row))])).unwrap();
        assert_eq!(
            field(&at_infinity, "day"),
            &t("infinity"),
            "the first descending row"
        );
        input.insert(
            "after".into(),
            Value::Text(next(&first).expect("more rows")),
        );
        let second = if forced {
            r.evaluator(&Value::Map(input.clone())).unwrap()
        } else {
            r.statement(&Value::Map(input.clone())).unwrap()
        };
        let row = &ids(&second)[0];
        let got = r.call("get", m(vec![("id", t(row))])).unwrap();
        assert_eq!(field(&got, "day"), &t("5874897-12-31"));
    }
}

/// The SQL of the period of a date `d` (a `date` expression): the label of the unit, as
/// `obop_values::wide::bucket_label` writes it, built by PostgreSQL's own functions.
fn oracle_label(unit: &str, d: &str) -> String {
    let pad = |x: &str| {
        format!("lpad({x}::bigint::text, greatest(4, char_length({x}::bigint::text)), '0')")
    };
    let year = pad(&format!("abs(extract(year FROM {d}))"));
    let era = format!("(CASE WHEN extract(year FROM {d}) < 0 THEN ' BC' ELSE '' END)");
    let monday = format!("({d} - (extract(isodow FROM {d})::int - 1))");
    let body = match unit {
        "day" => format!("{d}::text"),
        "week" => format!("{monday}::text"),
        "month" => {
            format!("{year} || '-' || lpad(extract(month FROM {d})::int::text, 2, '0') || {era}")
        }
        "quarter" => {
            format!("{year} || '-Q' || ((extract(month FROM {d})::int - 1) / 3 + 1)::text || {era}")
        }
        "year" => format!("{year} || {era}"),
        "iso_week" => format!(
            "{} || '-W' || lpad(extract(week FROM {monday})::int::text, 2, '0') || (CASE WHEN extract(isoyear FROM {monday}) < 0 THEN ' BC' ELSE '' END)",
            pad(&format!("abs(extract(isoyear FROM {monday}))"))
        ),
        other => panic!("{other}"),
    };
    format!("(CASE WHEN {d} IN ('infinity', '-infinity') THEN {d}::text ELSE {body} END)")
}

/// The groups of an aggregate: the label of each and the number of records, in the order given.
fn groups_of(v: &Value, key: &str) -> Vec<(Option<String>, i64)> {
    match field(v, "groups") {
        Value::List(g) => g
            .iter()
            .map(|g| {
                let label = match field(field(g, "key"), key) {
                    Value::Text(s) => Some(s.clone()),
                    Value::Null => None,
                    other => panic!("{other:?}"),
                };
                let n = match field(g, "count") {
                    Value::Int(n) => *n,
                    other => panic!("{other:?}"),
                };
                (label, n)
            })
            .collect(),
        other => panic!("{other:?}"),
    }
}

/// Where the instants of a bucket test begin and end: the first year of PostgreSQL's range and
/// the last day of it are left out where its own `date_trunc` raises.
const AT_FLOOR: &str = "4700-01-01T00:00:00Z BC";
const AT_CEIL: &str = "294276-12-30T00:00:00Z";

const UNITS: [&str; 6] = ["day", "week", "iso_week", "month", "quarter", "year"];

fn aggregate_of(field: &str, unit: &str, zone: Option<&str>, measures: Vec<Value>) -> Value {
    let mut key = vec![("field", t(field)), ("bucket", t(unit))];
    if let Some(z) = zone {
        key.push(("zone", t(z)));
    }
    m(vec![(
        "aggregate",
        m(vec![
            ("group_by", Value::List(vec![m(key)])),
            ("measures", Value::List(measures)),
        ]),
    )])
}

fn count_measure() -> Value {
    m(vec![("op", t("count"))])
}

/// A bucket (day, week, ISO week, month, quarter, year) of a date or an instant in a zone is
/// PostgreSQL's period, and `infinity` stays `infinity`: the evaluator, the statement and the
/// periods of PostgreSQL's own `date_trunc` give the same groups in the same order. `min` and
/// `max` are the extremes by value.
#[test]
fn buckets_of_wide_dates_are_postgresqls_periods() {
    let w = World::new();
    if let Some((r, _)) = &w.pg {
        r.agg_rules();
    }
    for unit in UNITS {
        // Dates: no zone. The oracle groups by the label and orders by the first day of a group.
        let input = aggregate_of("day", unit, None, vec![count_measure()]);
        let key = "day";
        let mem = groups_of(&w.mem.evaluator(&input).unwrap(), key);
        if let Some((r, o)) = &w.pg {
            let stmt = groups_of(&r.statement(&input).unwrap(), key);
            let eval = groups_of(&r.evaluator(&input).unwrap(), key);
            assert_eq!(stmt, eval, "day by {unit}: statement against evaluator");
            assert_eq!(mem, eval, "day by {unit}: memory against PostgreSQL");
            let label = oracle_label(unit, "day");
            let want: Vec<(Option<String>, i64)> = o
                .rows(
                    &format!(
                        "SELECT l, n FROM (SELECT {label} AS l, count(*)::int8 AS n, min(day) AS k FROM {{t}} GROUP BY l) g ORDER BY (l IS NULL), k"
                    ),
                    &[],
                )
                .iter()
                .map(|r| (r.get::<_, Option<String>>(0), r.get::<_, i64>(1)))
                .collect();
            assert_eq!(
                stmt, want,
                "day by {unit}: against PostgreSQL's own functions"
            );
        }
        // Instants in four zones. PostgreSQL's own `date_trunc` cannot cut an instant whose period
        // starts before the first instant (the year of 4714-11-24 BC), so the instants of the
        // first year are left to the next test; a row at the last instant has no bucket in a zone
        // east of UTC (PostgreSQL refuses it, see the test of the range), so it is left out there.
        for zone in [
            "UTC",
            "Europe/Stockholm",
            "Asia/Kolkata",
            "America/Los_Angeles",
        ] {
            let mut input = aggregate_of("at", unit, Some(zone), vec![count_measure()]);
            let top = zone != "UTC";
            let mut conds = vec![m(vec![
                ("field", t("at")),
                ("op", t("gte")),
                ("value", t(AT_FLOOR)),
            ])];
            if top {
                conds.push(m(vec![
                    ("field", t("at")),
                    ("op", t("lte")),
                    ("value", t(AT_CEIL)),
                ]));
            }
            if let Value::Map(mm) = &mut input {
                mm.insert("filter".into(), Value::List(conds));
            }
            let mem = groups_of(&w.mem.evaluator(&input).unwrap(), "at");
            if let Some((r, o)) = &w.pg {
                let stmt = groups_of(&r.statement(&input).unwrap(), "at");
                let eval = groups_of(&r.evaluator(&input).unwrap(), "at");
                assert_eq!(
                    stmt, eval,
                    "at by {unit} in {zone}: statement against evaluator"
                );
                assert_eq!(
                    mem, eval,
                    "at by {unit} in {zone}: memory against PostgreSQL"
                );
                let trunc = if unit == "iso_week" { "week" } else { unit };
                let start =
                    format!("(date_trunc('{trunc}', at, '{zone}') AT TIME ZONE '{zone}')::date");
                let form = match unit {
                    "day" | "week" => "day",
                    u => u,
                };
                let label = oracle_label(form, "s");
                let range = format!(
                    "WHERE at >= '{AT_FLOOR}'::timestamptz{}",
                    if top {
                        format!(" AND at <= '{AT_CEIL}'::timestamptz")
                    } else {
                        String::new()
                    }
                );
                let want: Vec<(Option<String>, i64)> = o
                    .rows(
                        &format!(
                            "SELECT l, n FROM (SELECT {label} AS l, count(*)::int8 AS n, min(s) AS k FROM (SELECT {start} AS s FROM {{t}} {range}) q GROUP BY l) g ORDER BY (l IS NULL), k"
                        ),
                        &[],
                    )
                    .iter()
                    .map(|r| (r.get::<_, Option<String>>(0), r.get::<_, i64>(1)))
                    .collect();
                assert_eq!(
                    stmt, want,
                    "at by {unit} in {zone}: against PostgreSQL's functions"
                );
            }
        }
    }
    // Every instant in UTC, the first year of the range and the last day included, against the date
    // PostgreSQL gives for it (no `date_trunc`, which cannot cut the first year).
    for unit in UNITS {
        let input = aggregate_of("at", unit, Some("UTC"), vec![count_measure()]);
        let mem = groups_of(&w.mem.evaluator(&input).unwrap(), "at");
        if let Some((r, o)) = &w.pg {
            let stmt = groups_of(&r.statement(&input).unwrap(), "at");
            assert_eq!(mem, stmt, "every instant by {unit} in UTC");
            let label = oracle_label(unit, "s");
            let want: Vec<(Option<String>, i64)> = o
                .rows(
                    &format!(
                        "SELECT l, n FROM (SELECT {label} AS l, count(*)::int8 AS n, min(s) AS k FROM (SELECT (at AT TIME ZONE 'UTC')::date AS s FROM {{t}}) q GROUP BY l) g ORDER BY (l IS NULL), k"
                    ),
                    &[],
                )
                .iter()
                .map(|r| (r.get::<_, Option<String>>(0), r.get::<_, i64>(1)))
                .collect();
            assert_eq!(
                stmt, want,
                "every instant by {unit} in UTC: against the date"
            );
        }
    }
    // The extremes by value, which the text does not give (year 10000 sorts below year 9999 as
    // text), under the database's rules.
    if let Some((r, o)) = &w.pg {
        for fld in ["day", "at"] {
            let input = m(vec![(
                "aggregate",
                m(vec![(
                    "measures",
                    Value::List(vec![
                        m(vec![("op", t("min")), ("field", t(fld))]),
                        m(vec![("op", t("max")), ("field", t(fld))]),
                        m(vec![("op", t("count")), ("field", t(fld))]),
                    ]),
                )]),
            )]);
            let stmt = r.statement(&input).unwrap();
            let eval = r.evaluator(&input).unwrap();
            assert_eq!(
                stmt, eval,
                "min and max of {fld}: statement against evaluator"
            );
            let g = match field(&stmt, "groups") {
                Value::List(g) => g[0].clone(),
                other => panic!("{other:?}"),
            };
            let min = match field(field(&g, "measures"), &format!("min:{fld}")) {
                Value::Text(s) => s.clone(),
                other => panic!("{other:?}"),
            };
            let max = match field(field(&g, "measures"), &format!("max:{fld}")) {
                Value::Text(s) => s.clone(),
                other => panic!("{other:?}"),
            };
            let ty = if fld == "day" { "date" } else { "timestamptz" };
            assert!(
                o.scalar_bool(
                    &format!("SELECT (SELECT min({fld}) FROM {{t}}) IS NOT DISTINCT FROM $1::text::{ty} AND (SELECT max({fld}) FROM {{t}}) IS NOT DISTINCT FROM $2::text::{ty}"),
                    &[&min, &max],
                ),
                "min {min} and max {max} of {fld}"
            );
            assert_eq!(min, "-infinity");
            assert_eq!(max, "infinity");
        }
    }
}

/// A value outside what PostgreSQL stores is refused in the words the plain kinds use, and so is
/// an instant that a zone cannot cut (PostgreSQL's own `timestamp out of range`).
#[test]
fn a_value_out_of_range_is_refused() {
    let r = Rig::memory(true);
    for bad in [
        "5874898-01-01",
        "4714-11-23 BC",
        "0000-01-01",
        "0000-01-01 BC",
        "10000-02-30",
        "2025-02-29",
        "2026-3-1",
        "2026-03-29T01:00:00Z",
        "99999999-01-01",
        "now",
        "epoch",
        "",
    ] {
        let e = r.create("x", Some(bad), None).unwrap_err();
        assert!(
            e.starts_with(&format!("{}.day must be ", r.model())),
            "{bad:?}: {e}"
        );
    }
    for bad in [
        "294277-01-01T00:00:00Z",
        "294276-12-31T23:59:59.999999-01:00",
        "4714-11-23T23:59:59Z BC",
        "4714-11-24T00:00:00+01:00 BC",
        "0000-01-01T00:00:00Z BC",
        "10000-02-30T00:00:00Z",
        "10000-01-01T00:00:00",
        "10000-01-01t00:00:00Z",
        "10000-01-01T24:00:00Z",
        "5874897-12-31",
        "1234567-01-01T00:00:00Z",
        "",
    ] {
        let e = r.create("x", None, Some(bad)).unwrap_err();
        assert!(
            e.starts_with(&format!("{}.at must be ", r.model())),
            "{bad:?}: {e}"
        );
    }
    // A JSON number is no date (the same words as for an instant).
    let e = r
        .call("create", m(vec![("day", Value::Int(5))]))
        .unwrap_err();
    assert!(e.contains("day must be "), "{e}");
    // The ends themselves, and the beyond-the-year-9999 forms, are accepted.
    for ok in [
        "5874897-12-31",
        "4714-11-24 BC",
        "infinity",
        "-Infinity",
        "10000-01-01",
    ] {
        r.create("x", Some(ok), None)
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
    }
    for ok in [
        "294276-12-31T23:59:59.999999Z",
        "294276-12-31T22:59:59.999999-01:00",
        "4714-11-24T00:00:00Z BC",
        "4714-11-24T01:00:00+01:00 BC",
        // A four-digit year that the offset moves past year 9999 or before year 1: PostgreSQL
        // takes both (10000-01-01 04:00:00+00 and 0001-12-31 23:00:00+00 BC).
        "9999-12-31T23:00:00-05:00",
        "0001-01-01T00:00:00+01:00",
        "+infinity",
    ] {
        r.create("x", None, Some(ok))
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
    }
    // A bucket of the instant at the end of the range in a zone east of UTC is refused, by the
    // evaluator and (on PostgreSQL) by the statement, as `AT TIME ZONE` refuses it.
    let input = aggregate_of("at", "day", Some("Europe/Stockholm"), vec![count_measure()]);
    let e = r.evaluator(&input).unwrap_err();
    assert!(e.contains("timestamp out of range"), "{e}");
    if let Some(p) = Rig::pg(true) {
        p.agg_rules();
        p.create("x", None, Some("294276-12-31T23:59:59.999999Z"))
            .unwrap();
        assert!(
            p.evaluator(&input)
                .unwrap_err()
                .contains("timestamp out of range")
        );
        // The statement fails in the database (SQLSTATE 22008, datetime field overflow), and
        // the query is strict, so there is no other answer.
        let (out, _) = p.go(&input, false);
        let e = out.unwrap_err();
        assert!(e.contains("22008") || e.contains("out of range"), "{e}");
        // The same instant in UTC has its bucket.
        let utc = aggregate_of("at", "year", Some("UTC"), vec![count_measure()]);
        assert_eq!(
            groups_of(&p.statement(&utc).unwrap(), "at"),
            vec![(Some("294276".into()), 1)]
        );
    }
}

/// A model that is not typed keeps the years 0001 to 9999 and the forms it always had: nothing of
/// the wide range is accepted, read or ordered there.
#[test]
fn non_typed_models_keep_the_years_0001_to_9999() {
    let r = Rig::memory(false);
    for (day, at) in [
        ("infinity", None),
        ("-infinity", None),
        ("10000-01-01", None),
        ("0044-03-15 BC", None),
        ("0000-01-01", None),
    ] {
        assert!(r.create("x", Some(day), at).is_err(), "{day}");
    }
    for at in [
        "infinity",
        "10000-01-01T00:00:00Z",
        "0044-03-15T10:00:00Z BC",
        "0000-01-01T00:00:00Z",
        "2026-03-29T01:30:00",
    ] {
        let e = r.create("x", None, Some(at)).unwrap_err();
        assert!(
            e.starts_with(&format!("{}.at must be ", r.model())),
            "{at}: {e}"
        );
    }
    // The old forms still mean what they meant.
    r.create("a", Some("2026-03-29"), Some("2026-03-29T03:30:00+02:00"))
        .unwrap();
    r.create("b", Some("9999-12-31"), Some("9999-12-31T23:59:59.999999Z"))
        .unwrap();
    r.create("c", Some("0001-01-01"), Some("0001-01-01T00:00:00Z"))
        .unwrap();
    // A filter operand of the wide forms is refused where it was.
    for (fld, v) in [
        ("day", "infinity"),
        ("day", "10000-01-01"),
        ("day", "0044-03-15 BC"),
        ("at", "infinity"),
        ("at", "10000-01-01T00:00:00Z"),
        ("at", "0044-03-15T10:00:00Z BC"),
    ] {
        let e = r
            .evaluator(&m(vec![("filter", filter(fld, "eq", t(v)))]))
            .unwrap_err();
        assert!(e.contains("value must be "), "{fld} {v}: {e}");
    }
    // A stored value of the wide forms, put there around the validators, counts as empty, as any
    // other value that is not a date of the old range always did.
    r.store
        .backend
        .apply(&[Op::Insert {
            model: r.model(),
            id: "zz".into(),
            fields: serde_json::from_value(serde_json::json!({
                "label": "wide", "day": "infinity", "at": "10000-01-01T00:00:00.000000Z"
            }))
            .unwrap(),
        }])
        .unwrap();
    for fld in ["day", "at"] {
        let empty = ids(&r
            .evaluator(&m(vec![(
                "filter",
                filter(fld, "is_null", Value::Bool(true)),
            )]))
            .unwrap());
        assert_eq!(empty, vec!["zz".to_string()], "{fld} counts as empty");
    }
    let g = r
        .evaluator(&aggregate_of("day", "year", None, vec![count_measure()]))
        .unwrap();
    assert_eq!(
        groups_of(&g, "day"),
        vec![
            (Some("0001".into()), 1),
            (Some("2026".into()), 1),
            (Some("9999".into()), 1),
            (None, 1),
        ]
    );
    // The keys of the old range are the numbers they were.
    use crate::query::{Key, stored_key};
    assert_eq!(
        stored_key(&FieldKind::Date, &J::from("2026-03-29")),
        Some(Key::Int(20_260_329))
    );
    assert_eq!(stored_key(&FieldKind::Date, &J::from("infinity")), None);
    assert_eq!(stored_key(&FieldKind::Date, &J::from("10000-01-01")), None);
}

/// The values of a model's random rows: dates and instants all over PostgreSQL's range, near its
/// ends and near the edges of the old one, and the infinities.
fn random_row(r: &mut Rng) -> (Option<String>, Option<String>) {
    let day = match r.below(12) {
        0 => None,
        1 => Some(wide::date_text(wide::POS_INF)),
        2 => Some(wide::date_text(wide::NEG_INF)),
        3 => Some(wide::date_text(
            i128::from(wide::min_days()) + r.below(400) as i128,
        )),
        4 => Some(wide::date_text(
            i128::from(wide::max_days()) - r.below(400) as i128,
        )),
        5 => {
            // Around the years 0001 and 9999 and 10000.
            let base = [-719_162i128, 2_932_896, 2_932_897][r.below(3)];
            Some(wide::date_text(base - 400 + r.below(800) as i128))
        }
        _ => {
            let span = (wide::max_days() - wide::min_days()) as u64 + 1;
            Some(wide::date_text(
                i128::from(wide::min_days()) + (r.next() % span) as i128,
            ))
        }
    };
    // From the floor of the bucket tests, and two days short of the last instant, so that every
    // zone's local time is inside PostgreSQL's range.
    let floor = wide::instant_key(
        AT_FLOOR
            .replace("T00:00:00Z BC", "T00:00:00.000000Z BC")
            .as_str(),
    )
    .unwrap();
    let (lo, hi) = (floor, wide::max_micros() - 2 * 86_400_000_000);
    let at = match r.below(12) {
        0 => None,
        1 => Some(wide::instant_text(wide::POS_INF)),
        2 => Some(wide::instant_text(wide::NEG_INF)),
        3 => Some(wide::instant_text(lo + r.below(1_000_000_000) as i128)),
        4 => Some(wide::instant_text(hi - r.below(1_000_000_000) as i128)),
        5 => {
            // Around the instants of the old range's ends and the daylight saving edges.
            let base = [
                -62_135_596_800_000_000i128,
                253_402_300_800_000_000,
                1_774_746_000_000_000,
            ][r.below(3)];
            Some(wide::instant_text(
                base - 50_000_000 + r.below(100_000_000) as i128,
            ))
        }
        _ => {
            let span = (hi - lo) as u128;
            let x = (u128::from(r.next()) << 64 | u128::from(r.next())) % span;
            Some(wide::instant_text(lo + x as i128))
        }
    };
    (day, at)
}

/// A few thousand values with a fixed seed (`OBOP_WIDE_DATES_SEED`, `OBOP_WIDE_DATES_ROWS`):
/// filters, orders, pages and buckets, on every path and against queries by hand.
#[test]
fn wide_dates_differential_on_random_values() {
    let seed: u64 = std::env::var("OBOP_WIDE_DATES_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0x5eed_d47e);
    let n: usize = std::env::var("OBOP_WIDE_DATES_ROWS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3000);
    let mem = Rig::memory(true);
    let pg = Rig::pg(true);
    let mut r = Rng(seed);
    let mut rows = Vec::new();
    for i in 0..n {
        let (day, at) = random_row(&mut r);
        let mut fields = serde_json::Map::new();
        fields.insert("label".into(), J::from(format!("v{i}")));
        if let Some(d) = &day {
            fields.insert("day".into(), J::from(d.as_str()));
        }
        if let Some(a) = &at {
            fields.insert("at".into(), J::from(a.as_str()));
        }
        rows.push((day, at, fields));
    }
    for rig in std::iter::once(&mem).chain(pg.iter()) {
        let ops: Vec<Op> = rows
            .iter()
            .enumerate()
            .map(|(i, (_, _, f))| Op::Insert {
                model: rig.model(),
                id: (i + 1).to_string(),
                fields: f.clone().into_iter().collect(),
            })
            .collect();
        for chunk in ops.chunks(500) {
            rig.store.backend.apply(chunk).unwrap();
        }
    }
    let oracle = pg.as_ref().map(Oracle::new);
    let all = |input: &Value| -> Vec<String> {
        let want = ids(&mem.evaluator(input).unwrap());
        if let Some(p) = &pg {
            assert_eq!(
                ids(&p.evaluator(input).unwrap()),
                want,
                "evaluator {input:?}"
            );
            assert_eq!(
                ids(&p.statement(input).unwrap()),
                want,
                "statement {input:?}"
            );
        }
        want
    };
    // Range filters with operands that are rows' own values and the spellings of the specials.
    for _ in 0..25 {
        let (day, at) = random_row(&mut r);
        for (fld, ty, v) in [("day", "date", day), ("at", "timestamptz", at)] {
            let Some(v) = v else { continue };
            for (op, sql) in [
                ("gt", ">"),
                ("gte", ">="),
                ("lt", "<"),
                ("lte", "<="),
                ("eq", "="),
            ] {
                let got = sorted(all(&m(vec![("filter", filter(fld, op, t(&v)))])));
                if let Some(o) = &oracle {
                    let want = o.ids(
                        &format!("WHERE {fld} {sql} $1::text::{ty} ORDER BY id::bigint"),
                        &[&v],
                    );
                    assert_eq!(got, want, "{fld} {op} {v}");
                }
            }
        }
    }
    // Orders, whole and in pages.
    for keys in [
        vec![("day", false)],
        vec![("day", true), ("at", false)],
        vec![("at", false)],
        vec![("at", true)],
    ] {
        let base = m(vec![("order", order(&keys))]);
        let whole = all(&base);
        if let Some(o) = &oracle {
            let by: Vec<String> = keys
                .iter()
                .map(|(f, d)| format!("{f} {} NULLS LAST", if *d { "DESC" } else { "ASC" }))
                .collect();
            assert_eq!(
                whole,
                o.ids(&format!("ORDER BY {}, id::bigint", by.join(", ")), &[]),
                "{keys:?}"
            );
        }
        for rig in
            std::iter::once((&mem, true)).chain(pg.iter().flat_map(|p| [(p, true), (p, false)]))
        {
            let (rig, forced) = rig;
            let mut got = Vec::new();
            let mut after: Option<String> = None;
            loop {
                let Value::Map(mut input) = base.clone() else {
                    unreachable!()
                };
                input.insert("limit".into(), Value::Int(211));
                input.insert("total".into(), t("none"));
                if let Some(a) = &after {
                    input.insert("after".into(), Value::Text(a.clone()));
                }
                let input = Value::Map(input);
                let page = if forced {
                    rig.evaluator(&input)
                } else {
                    rig.statement(&input)
                }
                .unwrap();
                got.extend(ids(&page));
                match next(&page) {
                    Some(c) => after = Some(c),
                    None => break,
                }
            }
            assert_eq!(got, whole, "pages of {keys:?}");
        }
    }
    // Buckets: the dates, and the instants in two zones.
    if let (Some(p), Some(o)) = (&pg, &oracle) {
        p.agg_rules();
        for unit in UNITS {
            let input = aggregate_of("day", unit, None, vec![count_measure()]);
            let got = groups_of(&p.statement(&input).unwrap(), "day");
            assert_eq!(
                got,
                groups_of(&p.evaluator(&input).unwrap(), "day"),
                "day by {unit}"
            );
            let label = oracle_label(unit, "day");
            let want: Vec<(Option<String>, i64)> = o
                .rows(
                    &format!("SELECT l, n FROM (SELECT {label} AS l, count(*)::int8 AS n, min(day) AS k FROM {{t}} GROUP BY l) g ORDER BY (l IS NULL), k"),
                    &[],
                )
                .iter()
                .map(|r| (r.get::<_, Option<String>>(0), r.get::<_, i64>(1)))
                .collect();
            assert_eq!(got, want, "day by {unit}");
            for zone in ["UTC", "Asia/Kolkata", "America/Los_Angeles"] {
                let input = aggregate_of("at", unit, Some(zone), vec![count_measure()]);
                let got = groups_of(&p.statement(&input).unwrap(), "at");
                assert_eq!(
                    got,
                    groups_of(&p.evaluator(&input).unwrap(), "at"),
                    "at by {unit} in {zone}"
                );
                let trunc = if unit == "iso_week" { "week" } else { unit };
                let start =
                    format!("(date_trunc('{trunc}', at, '{zone}') AT TIME ZONE '{zone}')::date");
                let form = if matches!(unit, "day" | "week") {
                    "day"
                } else {
                    unit
                };
                let label = oracle_label(form, "s");
                let want: Vec<(Option<String>, i64)> = o
                    .rows(
                        &format!("SELECT l, n FROM (SELECT {label} AS l, count(*)::int8 AS n, min(s) AS k FROM (SELECT {start} AS s FROM {{t}}) q GROUP BY l) g ORDER BY (l IS NULL), k"),
                        &[],
                    )
                    .iter()
                    .map(|r| (r.get::<_, Option<String>>(0), r.get::<_, i64>(1)))
                    .collect();
                assert_eq!(got, want, "at by {unit} in {zone}");
            }
        }
    }
    // The in-memory evaluator of obop's own rules (memory) gives the same groups as the
    // database's rules do, for the buckets both give.
    if let Some(p) = &pg {
        p.agg_rules();
        for unit in UNITS {
            let input = aggregate_of("at", unit, Some("Asia/Kolkata"), vec![count_measure()]);
            assert_eq!(
                groups_of(&mem.evaluator(&input).unwrap(), "at"),
                groups_of(&p.statement(&input).unwrap(), "at"),
                "memory against PostgreSQL, at by {unit}"
            );
        }
    }
}

// ---- computed fields and rules ----------------------------------------------------------------

/// A model with computed fields that read a date and an instant, a rule that two dates are in
/// order, and a no-overlap rule over a range of dates (a booking that has no end holds
/// `infinity`).
fn rules_module(p: &str) -> Module {
    let mut model = ModelDef {
        name: intern(&format!("{p}_span")),
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![
            f("room"),
            f("day").kind(FieldKind::Date),
            f("until").kind(FieldKind::Date),
            f("at").kind(FieldKind::Datetime),
            f("early")
                .kind(FieldKind::Bool)
                .computed("is_set(day) && day < \"2027-01-01\""),
            f("modern")
                .kind(FieldKind::Bool)
                .computed("is_set(at) && at > \"2026-01-01T00:00:00Z\""),
            f("end")
                .kind(FieldKind::Text)
                .computed("if(is_set(until), until, day)"),
            f("said")
                .kind(FieldKind::Text)
                .computed("concat(day, \" to \", until)"),
            f("stamp").kind(FieldKind::Datetime).computed("at"),
        ],
        commands: vec![],
        ext: Default::default(),
    }
    .rule(
        "end_after_start",
        "!is_set(day) || !is_set(until) || until >= day",
        "The end is before the start",
    )
    .with_no_overlap(obop_registry::model_rules::no_overlap(
        "no_clash",
        &["room".to_string()],
        "day",
        "until",
        None,
        &[],
        "The room is taken",
    ));
    let spec = TypedSpec::new(
        model.name,
        IdType::BigInt,
        IdDefault::Sequence,
        vec![
            TypedField::new("room", PgType::Text),
            TypedField::new("day", PgType::Date),
            TypedField::new("until", PgType::Date),
            TypedField::new("at", PgType::Timestamptz),
        ],
        vec![],
    )
    .unwrap();
    model.ext.typed = Some(obop_registry::TypedDecl(Arc::new(spec)));
    Module {
        id: p.to_string(),
        name: "Wide rules".into(),
        models: vec![model],
        ..Module::default()
    }
}

/// Computed fields, a rule over two fields and a no-overlap rule compare a typed model's dates by
/// their place on the calendar and not as text: the text of year 10000 is below that of year 9999,
/// the text of a year before 1 AD ends in ` BC`, and `infinity` is above every date.
#[test]
fn computed_fields_and_rules_compare_wide_dates() {
    let mut stores = vec![(Store::open("memory:").unwrap(), None)];
    if let Some(db) = obop_storage::testing::TestDb::new() {
        stores.push((Store::open(db.url()).unwrap(), Some(db)));
    } else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the PostgreSQL half is skipped");
    }
    for (store, _db) in stores {
        let p = format!("wr{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
        let module = rules_module(&p);
        let v = obop_registry::check_module(&module);
        assert!(v.is_empty(), "{v:?}");
        let d = Arc::new(Dispatcher::new());
        d.register_crud(&module, &store);
        let call = |cmd: &str, input: Value| {
            d.call(
                Surface::Rest,
                &admin(),
                &mut Vault::new(),
                &format!("{p}_span.{cmd}"),
                &input,
            )
            .map(|r| r.value)
            .map_err(|e| text_of(&e))
        };
        let make = |room: &str, day: &str, until: &str, at: Option<&str>| {
            let mut v = vec![("room", t(room)), ("day", t(day)), ("until", t(until))];
            if let Some(a) = at {
                v.push(("at", t(a)));
            }
            call("create", m(v))
        };
        let id_of = |v: &Value| match field(v, "id") {
            Value::Text(s) => s.clone(),
            other => panic!("{other:?}"),
        };
        // An end after the start, as dates, where the text order says the opposite.
        let a = make("r1", "9999-12-31", "10000-01-01", None).unwrap();
        let a = call("get", m(vec![("id", t(&id_of(&a)))])).unwrap();
        assert_eq!(field(&a, "early"), &Value::Bool(false));
        assert_eq!(field(&a, "modern"), &Value::Bool(false));
        assert_eq!(field(&a, "end"), &t("10000-01-01"));
        assert_eq!(field(&a, "said"), &t("9999-12-31 to 10000-01-01"));
        assert_eq!(field(&a, "stamp"), &Value::Null);
        // The reverse is refused by the rule, with its key.
        for (day, until) in [
            ("infinity", "10000-01-01"),
            ("10000-01-01", "9999-12-31"),
            ("0001-01-01", "0001-12-31 BC"),
            ("200000-07-01", "-infinity"),
        ] {
            let e = make("r9", day, until, None).unwrap_err();
            assert!(
                e.contains("The end is before the start"),
                "{day} {until}: {e}"
            );
        }
        // And the allowed ones, also at the ends.
        for (day, until) in [
            ("-infinity", "infinity"),
            ("4714-11-24 BC", "0001-12-31 BC"),
            ("0001-12-31 BC", "0001-01-01"),
            ("5874897-12-31", "infinity"),
            ("infinity", "infinity"),
        ] {
            make(&format!("free {day} {until}"), day, until, None)
                .unwrap_or_else(|e| panic!("{day} {until}: {e}"));
        }
        // The computed values, by value.
        for (day, early) in [
            ("-infinity", true),
            ("4714-11-24 BC", true),
            ("0044-03-15 BC", true),
            ("2026-12-31", true),
            ("2027-01-01", false),
            ("9999-12-31", false),
            ("10000-01-01", false),
            ("200000-07-01", false),
            ("infinity", false),
        ] {
            let r = make(&format!("c{day}"), day, "infinity", None).unwrap();
            let r = call("get", m(vec![("id", t(&id_of(&r)))])).unwrap();
            assert_eq!(field(&r, "early"), &Value::Bool(early), "early of {day}");
        }
        for (at, modern) in [
            ("-infinity", false),
            ("4714-11-24T00:00:00Z BC", false),
            ("2025-12-31T23:59:59Z", false),
            ("2026-01-01T00:00:01Z", true),
            ("9999-12-31T23:59:59Z", true),
            ("10000-01-01T00:00:00Z", true),
            ("294276-12-31T23:59:59Z", true),
            ("infinity", true),
        ] {
            let r = make(&format!("a{at}"), "2000-01-01", "infinity", Some(at)).unwrap();
            let r = call("get", m(vec![("id", t(&id_of(&r)))])).unwrap();
            assert_eq!(field(&r, "modern"), &Value::Bool(modern), "modern of {at}");
            let canonical = field(&r, "at").clone();
            assert_eq!(field(&r, "stamp"), &canonical, "stamp of {at}");
        }
        // The no-overlap rule: `[start, end)` against `[start, end)`, by value.
        let room = "booked";
        make(room, "9999-01-01", "9999-12-31", None).unwrap();
        make(room, "10000-01-01", "infinity", None).unwrap();
        make(room, "0044-03-15 BC", "0001-01-01", None).unwrap();
        for (day, until) in [
            ("200000-01-01", "200001-01-01"),
            ("9999-12-30", "10000-01-02"),
            ("0001-12-31 BC", "0001-01-02"),
            ("-infinity", "infinity"),
        ] {
            let e = make(room, day, until, None).unwrap_err();
            assert!(e.contains("The room is taken"), "{day} {until}: {e}");
        }
        // These meet at a point and clash with nothing.
        make(room, "9999-12-31", "10000-01-01", None).unwrap();
        make(room, "0001-01-01", "9999-01-01", None).unwrap();
        make(room, "4714-11-24 BC", "0044-03-15 BC", None).unwrap();
        // A filter on a computed field of a wide value.
        let found = call(
            "search",
            m(vec![("filter", filter("early", "eq", Value::Bool(true)))]),
        )
        .unwrap();
        assert!(!ids(&found).is_empty());
    }
}

/// A typed model on SQLite holds the same values and answers the same as memory does: filters,
/// orders, a page chain and the buckets of a zone (SQLite has no pushdown, so the evaluator is
/// the only path).
#[test]
fn a_typed_model_on_sqlite_answers_as_memory_does() {
    let path = std::env::temp_dir().join(format!("wd-{}.db", uuid::Uuid::now_v7().simple()));
    let lite = Rig::new(
        Store::open(&format!("sqlite://{}", path.display())).unwrap(),
        None,
        true,
    );
    let mem = Rig::memory(true);
    seed_edges(&lite);
    seed_edges(&mem);
    let same = |input: Value| {
        assert_eq!(
            lite.evaluator(&input).map(|v| ids(&v)),
            mem.evaluator(&input).map(|v| ids(&v)),
            "{input:?}"
        );
    };
    for v in day_operands() {
        for op in ["eq", "ne", "gt", "gte", "lt", "lte"] {
            same(m(vec![("filter", filter("day", op, t(&v)))]));
        }
    }
    for v in at_operands() {
        for op in ["eq", "ne", "gt", "gte", "lt", "lte"] {
            same(m(vec![("filter", filter("at", op, t(&v)))]));
        }
    }
    for keys in [
        vec![("day", true)],
        vec![("at", false)],
        vec![("at", true), ("day", false)],
    ] {
        same(m(vec![("order", order(&keys))]));
        same(m(vec![("order", order(&keys)), ("limit", Value::Int(4))]));
    }
    for unit in UNITS {
        let input = aggregate_of("at", unit, Some("Europe/Stockholm"), vec![count_measure()]);
        let filtered = {
            let Value::Map(mut mm) = input else {
                unreachable!()
            };
            mm.insert(
                "filter".into(),
                Value::List(vec![
                    m(vec![
                        ("field", t("at")),
                        ("op", t("gte")),
                        ("value", t(AT_FLOOR)),
                    ]),
                    m(vec![
                        ("field", t("at")),
                        ("op", t("lte")),
                        ("value", t(AT_CEIL)),
                    ]),
                ]),
            );
            Value::Map(mm)
        };
        assert_eq!(
            groups_of(&lite.evaluator(&filtered).unwrap(), "at"),
            groups_of(&mem.evaluator(&filtered).unwrap(), "at"),
            "by {unit}"
        );
    }
    drop(lite);
    let _ = std::fs::remove_file(&path);
}

/// A path that ends at a date or an instant of a typed model (`ev.day`, D105 Decision 6) reads it
/// by value: a filter and an order on it answer what a join written by hand answers.
#[test]
fn a_path_to_a_wide_date_reads_it_by_value() {
    let mut stores = vec![(Store::open("memory:").unwrap(), None)];
    if let Some(db) = obop_storage::testing::TestDb::new() {
        stores.push((Store::open(db.url()).unwrap(), Some(db)));
    } else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the PostgreSQL half is skipped");
    }
    let mut answers: Vec<Vec<Vec<String>>> = Vec::new();
    for (store, db) in stores {
        let p = format!("wp{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
        let mut module = module(&p, true);
        let ev = module.models[0].name;
        let mut note = ModelDef {
            name: intern(&format!("{p}_note")),
            description: "d",
            read_group: U,
            write_group: U,
            access: None,
            fields: vec![f("label"), f("ev").reference(ev)],
            commands: vec![],
            ext: Default::default(),
        };
        note.ext.typed = Some(obop_registry::TypedDecl(Arc::new(
            TypedSpec::new(
                note.name,
                IdType::BigInt,
                IdDefault::Sequence,
                vec![
                    TypedField::new("label", PgType::Text),
                    TypedField::new("ev", PgType::Text),
                ],
                vec![],
            )
            .unwrap(),
        )));
        module.models.push(note);
        let v = obop_registry::check_module(&module);
        assert!(v.is_empty(), "{v:?}");
        let d = Arc::new(Dispatcher::new());
        d.register_crud(&module, &store);
        d.query_pushdown().set_strict(true);
        pushdown::force::PATHS.with(|c| c.set(true));
        d.query_pushdown().set_text_rules(TextRules::Obop);
        d.query_pushdown()
            .set_mode(if db.is_some() { Mode::On } else { Mode::Off });
        let call = |model: &str, cmd: &str, input: Value, forced: bool| {
            pushdown::force::ORACLE.with(|c| c.set(forced));
            let out = d
                .call(
                    Surface::Rest,
                    &admin(),
                    &mut Vault::new(),
                    &format!("{p}_{model}.{cmd}"),
                    &input,
                )
                .map(|r| r.value)
                .map_err(|e| text_of(&e));
            pushdown::force::ORACLE.with(|c| c.set(false));
            out
        };
        let mut parents = Vec::new();
        for (label, day, at) in edge_rows() {
            let mut input = vec![("label", t(&label))];
            if let Some(x) = day {
                input.push(("day", t(x)));
            }
            if let Some(x) = at {
                input.push(("at", t(x)));
            }
            let row = call("ev", "create", m(input), false).unwrap();
            parents.push(match field(&row, "id") {
                Value::Text(s) => s.clone(),
                other => panic!("{other:?}"),
            });
        }
        // Two notes for every other event, and one for no event.
        for (i, id) in parents.iter().enumerate().step_by(2) {
            for k in 0..2 {
                call(
                    "note",
                    "create",
                    m(vec![("label", t(&format!("n{i}.{k}"))), ("ev", t(id))]),
                    false,
                )
                .unwrap();
            }
        }
        call("note", "create", m(vec![("label", t("orphan"))]), false).unwrap();
        let mut mine: Vec<Vec<String>> = Vec::new();
        let queries: Vec<Value> = vec![
            m(vec![("filter", filter("ev.day", "gt", t("9999-12-31")))]),
            m(vec![(
                "filter",
                filter("ev.day", "lte", t("0001-12-31 BC")),
            )]),
            m(vec![("filter", filter("ev.day", "eq", t("Infinity")))]),
            m(vec![(
                "filter",
                filter("ev.at", "gte", t("10000-01-01T00:00:00Z")),
            )]),
            m(vec![(
                "filter",
                filter("ev.at", "lt", t("0001-01-01T00:00:00Z")),
            )]),
            m(vec![("order", order(&[("ev.day", true)]))]),
            m(vec![("order", order(&[("ev.at", false)]))]),
        ];
        for q in &queries {
            let forced = call("note", "search", q.clone(), true).map(|v| ids(&v));
            if db.is_some() {
                let stmt = call("note", "search", q.clone(), false).map(|v| ids(&v));
                assert_eq!(stmt, forced, "statement against evaluator: {q:?}");
            }
            mine.push(forced.unwrap_or_else(|e| panic!("{q:?}: {e}")));
        }
        // The same answers as a join by hand.
        if let Some(db) = &db {
            let mut c = postgres::Client::connect(db.url(), postgres::NoTls).unwrap();
            c.batch_execute("SET TIME ZONE 'UTC'").unwrap();
            let by_hand = |tail: &str| -> Vec<String> {
                let sql = format!(
                    "SELECT n.id::text FROM \"{p}_note\" n JOIN \"{p}_ev\" e ON e.id::text = n.ev {tail}"
                );
                c.query(&sql, &[])
                    .unwrap_or_else(|e| panic!("{sql}: {e:?}"))
                    .iter()
                    .map(|r| r.get::<_, String>(0))
                    .collect()
            };
            let mut c2 = by_hand;
            assert_eq!(
                sorted(mine[0].clone()),
                c2("WHERE e.day > '9999-12-31'::date ORDER BY n.id::bigint")
            );
            assert_eq!(
                sorted(mine[1].clone()),
                c2("WHERE e.day <= '0001-12-31 BC'::date ORDER BY n.id::bigint")
            );
            assert_eq!(
                sorted(mine[2].clone()),
                c2("WHERE e.day = 'infinity'::date ORDER BY n.id::bigint")
            );
            assert_eq!(
                sorted(mine[3].clone()),
                c2("WHERE e.at >= '10000-01-01T00:00:00Z'::timestamptz ORDER BY n.id::bigint")
            );
            assert_eq!(
                sorted(mine[4].clone()),
                c2("WHERE e.at < '0001-01-01T00:00:00Z'::timestamptz ORDER BY n.id::bigint")
            );
        }
        answers.push(mine);
    }
    // Memory and PostgreSQL gave one answer.
    if answers.len() == 2 {
        assert_eq!(answers[0], answers[1]);
    }
}

// ---- a reference filter on a typed target -----------------------------------------------------

/// A typed `term` with an end date, and a plain `pick` that names one through a reference whose
/// filter wants the term not to have ended.
fn pick_module(p: &str) -> Module {
    let mut term = ModelDef {
        name: intern(&format!("{p}_term")),
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![f("label"), f("valid_to").kind(FieldKind::Date)],
        commands: vec![],
        ext: Default::default(),
    };
    let spec = TypedSpec::new(
        term.name,
        IdType::BigInt,
        IdDefault::Sequence,
        vec![
            TypedField::new("label", PgType::Text),
            TypedField::new("valid_to", PgType::Date),
        ],
        vec![],
    )
    .unwrap();
    term.ext.typed = Some(obop_registry::TypedDecl(Arc::new(spec)));
    let pick = ModelDef {
        name: intern(&format!("{p}_pick")),
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![
            f("term_id")
                .reference(&format!("{p}_term"))
                .ref_filter("valid_to >= today"),
        ],
        commands: vec![],
        ext: Default::default(),
    };
    Module {
        id: p.to_string(),
        name: "Wide picks".into(),
        models: vec![term, pick],
        ..Module::default()
    }
}

/// The reference filter of D95 is enforced, and on a typed target it compares dates by their place
/// on the calendar: an end date in year 10000 or `infinity` is not over, one in a BC year is, and
/// text order would say the opposite of the first and the third.
#[test]
fn a_ref_filter_compares_the_wide_dates_of_a_typed_target() {
    let mut stores = vec![(Store::open("memory:").unwrap(), None)];
    if let Some(db) = obop_storage::testing::TestDb::new() {
        stores.push((Store::open(db.url()).unwrap(), Some(db)));
    } else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the PostgreSQL half is skipped");
    }
    for (store, _db) in stores {
        let p = format!("wp{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
        let module = pick_module(&p);
        let v = obop_registry::check_module(&module);
        assert!(v.is_empty(), "{v:?}");
        let d = Arc::new(Dispatcher::new());
        d.register_crud(&module, &store);
        let call = |model: &str, cmd: &str, input: Value| {
            d.call(
                Surface::Rest,
                &admin(),
                &mut Vault::new(),
                &format!("{p}_{model}.{cmd}"),
                &input,
            )
            .map(|r| r.value)
            .map_err(|e| text_of(&e))
        };
        let term = |valid_to: &str| match field(
            &call("term", "create", m(vec![("valid_to", t(valid_to))])).unwrap(),
            "id",
        ) {
            Value::Text(s) => s.clone(),
            other => panic!("{other:?}"),
        };
        let pick = |id: &str| call("pick", "create", m(vec![("term_id", t(id))]));
        for (valid_to, allowed) in [
            ("10000-01-01", true),
            ("200000-07-01", true),
            ("5874897-12-31", true),
            ("infinity", true),
            ("9999-12-31", true),
            ("4714-11-24 BC", false),
            ("0044-03-15 BC", false),
            ("0001-01-01", false),
            ("-infinity", false),
        ] {
            let id = term(valid_to);
            match (pick(&id), allowed) {
                (Ok(_), true) => {}
                (Err(e), false) => assert!(e.contains("valid_to >= today"), "{valid_to}: {e}"),
                (got, _) => panic!("{valid_to}: allowed {allowed}, got {got:?}"),
            }
        }
    }
}
