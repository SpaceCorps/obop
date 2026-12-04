//! The aggregates of D105 against PostgreSQL: the `GROUP BY` statement (`Push`) and the PostgreSQL
//! mode of the in-memory evaluator (the forced oracle) must give the same answers over the hostile
//! data of the pushdown tests, for every principal and every collation the server has. The answers
//! are compared as value trees, of which the JSON is a function; the one allowance is the spelling
//! of a tie in a `min` or `max` of decimals (`tie_spelled`).
//!
//! Tests that need a server run when `OBOP_TEST_POSTGRES_URL` is set. The seeds and counts are
//! `OBOP_AGGREGATE_SEED` and `OBOP_AGGREGATE_PER_PRINCIPAL`.

use super::*;
use obop_storage::pg_sql::mutants as sql_mutants;

const ZONES: [&str; 8] = [
    "UTC",
    "Europe/Stockholm",
    "Europe/Berlin",
    "America/Los_Angeles",
    "Asia/Kolkata",
    "Pacific/Chatham",
    "Australia/Lord_Howe",
    "Etc/GMT+3",
];

fn bucket_of(r: &mut Rng) -> &'static str {
    r.pick(&["day", "week", "iso_week", "month", "quarter", "year"])
}

/// A generated aggregate over `item`: the keys and measures of D105 on every kind that takes them,
/// some of them computed (`Finish`), some invalid (the same error on both paths).
fn gen_aggregate(r: &mut Rng, ids: &Ids) -> Q {
    let mut input = BTreeMap::new();
    let mut supported = true;
    let mut filter = Vec::new();
    for _ in 0..r.below(3) {
        let (c, ok) = condition(r, "item", ids);
        supported &= ok;
        filter.push(c);
    }
    if !filter.is_empty() {
        input.insert("filter".into(), Value::List(filter));
    }
    let mut group_by: Vec<Value> = Vec::new();
    let mut used: Vec<&str> = Vec::new();
    for _ in 0..r.below(3) {
        let f = *r.pick(&[
            "st",
            "flag",
            "owner",
            "d",
            "at",
            "at",
            "title",
            "n",
            "amt",
            "dec",
            "dec",
            "project_id",
            "d",
            "twice",
        ]);
        if used.contains(&f) {
            continue;
        }
        used.push(f);
        if f == "twice" {
            supported = false;
        }
        group_by.push(match f {
            "d" => obj(vec![("field", t(f)), ("bucket", t(bucket_of(r)))]),
            "at" => {
                let mut v = vec![("field", t(f)), ("bucket", t(bucket_of(r)))];
                if r.chance(80) {
                    v.push(("zone", t(r.pick(&ZONES))));
                }
                obj(v)
            }
            _ => t(f),
        });
    }
    let mut measures = Vec::new();
    let mut names: Vec<String> = Vec::new();
    if r.chance(60) {
        measures.push(obj(vec![("op", t("count"))]));
    }
    for _ in 0..r.below(5) {
        let (op, field) = *r.pick(&[
            ("count", "title"),
            ("count", "n"),
            ("count", "d"),
            ("count", "at"),
            ("count", "dec"),
            ("count", "st"),
            ("count", "flag"),
            ("count", "project_id"),
            ("count", "body"),
            ("sum", "n"),
            ("sum", "amt"),
            ("sum", "dec"),
            ("sum", "dec"),
            ("avg", "n"),
            ("avg", "amt"),
            ("avg", "dec"),
            ("avg", "dec"),
            ("min", "n"),
            ("max", "amt"),
            ("min", "dec"),
            ("max", "dec"),
            ("min", "d"),
            ("max", "d"),
            ("min", "at"),
            ("max", "at"),
            ("min", "title"),
            ("max", "title"),
            ("min", "body"),
            ("max", "st"),
            ("min", "st"),
            ("sum", "twice"),
            ("max", "twice"),
            ("avg", "twice"),
            ("count", "twice"),
        ]);
        let name = format!("{op}:{field}");
        if names.contains(&name) {
            continue;
        }
        names.push(name);
        if field == "twice" {
            supported = false;
        }
        let mut m = vec![("op", t(op)), ("field", t(field))];
        if op == "avg" {
            if r.chance(60) {
                m.push(("scale", Value::Int(r.below(13) as i64)));
            }
            // With a scale or without one: `round` alone rounds to 0 places (Q181).
            if r.chance(50) {
                m.push(("round", t(r.pick(&["half_even", "half_up", "down"]))));
            }
        }
        measures.push(obj(m));
    }
    if group_by.is_empty() && measures.is_empty() {
        measures.push(obj(vec![("op", t("count"))]));
    }
    input.insert(
        "aggregate".into(),
        obj(vec![
            ("group_by", Value::List(group_by)),
            ("measures", Value::List(measures)),
        ]),
    );
    Q {
        model: "item",
        cmd: "search",
        input,
        supported,
    }
}

#[derive(Default, Debug)]
struct Counts {
    queries: usize,
    push: usize,
    finish: usize,
    supported: usize,
    supported_pushed: usize,
    errors: usize,
    groups: usize,
    failures: Vec<String>,
}

/// `per` aggregates for every principal under the collation `coll`: the statement against the
/// PostgreSQL mode of the evaluator.
fn aggregate_differential(rig: &Rig, coll: &CollName, seed: u64, per: usize) -> Counts {
    rig.d
        .query_pushdown()
        .set_text_rules(TextRules::Database(coll.clone()));
    let mut c = Counts::default();
    let stored = stored_spellings(&rig.store, &format!("{}_item", rig.p), "dec");
    for (pi, (kind, who)) in principals().iter().enumerate() {
        let mut r = Rng(seed ^ ((pi as u64 + 1) * 0x9E37_79B9));
        for qi in 0..per {
            let q = gen_aggregate(&mut r, &rig.ids);
            let (want, ws) = call_db(rig, who, &q, true);
            let (got, strategy) = call_db(rig, who, &q, false);
            let got = tie_spelled(&want, got, &stored);
            c.queries += 1;
            assert!(
                ws.is_none() || ws == Some(Strategy::Oracle),
                "the forced call took {ws:?}"
            );
            match strategy {
                Some(Strategy::Push) => c.push += 1,
                Some(Strategy::Finish) => c.finish += 1,
                _ => {}
            }
            if q.supported && want.is_ok() {
                c.supported += 1;
                if strategy == Some(Strategy::Push) {
                    c.supported_pushed += 1;
                }
            }
            match &want {
                Err(_) => c.errors += 1,
                Ok(Value::Map(m)) => {
                    if let Some(Value::List(g)) = m.get("groups") {
                        c.groups += g.len();
                    }
                }
                Ok(_) => {}
            }
            if want != got && c.failures.len() < 5 {
                let mut small = q.clone();
                'shrink: loop {
                    for s in smaller(&small) {
                        if differs_db(rig, who, &s).is_some() {
                            small = s;
                            continue 'shrink;
                        }
                    }
                    break;
                }
                let (w2, g2) = differs_db(rig, who, &small).unwrap_or((want.clone(), got.clone()));
                c.failures.push(format!(
                    "collation {coll}, seed {seed}, principal {kind}, query {qi}: {:?}\n  shrunk to {:?}\n  in memory: {}\n  in SQL:    {}",
                    q.input,
                    small.input,
                    short(&w2),
                    short(&g2)
                ));
            }
        }
    }
    rig.d.query_pushdown().set_text_rules(TextRules::Obop);
    c
}

#[test]
fn aggregate_differential_on_postgresql() {
    let seed = env_num("OBOP_AGGREGATE_SEED", 0x0D10_5001);
    let Some(rig) = pg_rig(seed) else { return };
    let per = env_num("OBOP_AGGREGATE_PER_PRINCIPAL", 150) as usize;
    let colls = database_collations(&rig);
    assert!(
        colls.iter().any(|c| c.as_str() == "default") && colls.iter().any(|c| c.as_str() == "C"),
        "{colls:?}"
    );
    let mut failures = Vec::new();
    let mut pushed = 0;
    let mut supported = 0;
    for coll in &colls {
        let started = std::time::Instant::now();
        let c = aggregate_differential(&rig, coll, seed, per);
        eprintln!(
            "aggregate_differential_on_postgresql: collation {coll}, seed {seed}, {} queries ({per} per principal) in {:.1} s: push {}, finish {}; {} errors (equal on both paths), {} groups compared; {} differences",
            c.queries,
            started.elapsed().as_secs_f64(),
            c.push,
            c.finish,
            c.errors,
            c.groups,
            c.failures.len()
        );
        assert!(c.groups > 0, "{coll}: {c:?}");
        pushed += c.supported_pushed;
        supported += c.supported;
        failures.extend(c.failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    // An all-fallback run must not pass: nearly every aggregate that lowers is one statement.
    let share = pushed as f64 / supported.max(1) as f64;
    eprintln!(
        "aggregate_differential_on_postgresql: {pushed} of {supported} supported aggregates pushed ({:.1} percent)",
        share * 100.0
    );
    assert!(supported > 300, "{supported}");
    assert!(share >= 0.95, "{pushed} of {supported}");
}

/// Every deliberate mistake of the aggregate statement, switched on for the pushed call only, is
/// found by a difference from the evaluator.
#[test]
fn aggregate_mutants_are_caught() {
    let seed = env_num("OBOP_AGGREGATE_SEED", 0x0D10_5002);
    let Some(rig) = pg_rig(seed) else { return };
    let who = principals();
    let colls = database_collations(&rig);
    let coll = colls
        .iter()
        .find(|c| c.as_str() == "default")
        .cloned()
        .expect("the default collation");
    rig.d
        .query_pushdown()
        .set_text_rules(TextRules::Database(coll));
    let mut missed = Vec::new();
    let mut report = Vec::new();
    // A tie's other spelling is no difference, so it must not count as a caught mutant.
    let stored = stored_spellings(&rig.store, &format!("{}_item", rig.p), "dec");
    for m in Mutant::AGGREGATE {
        let mut r = Rng(seed);
        let mut caught = None;
        for k in 0..3000 {
            let q = gen_aggregate(&mut r, &rig.ids);
            let p = &who[k % who.len()].1;
            let (want, _) = call_db(&rig, p, &q, true);
            sql_mutants::set(Some(m));
            let (got, _) = call_db(&rig, p, &q, false);
            sql_mutants::set(None);
            let got = tie_spelled(&want, got, &stored);
            if want != got {
                caught = Some(k);
                break;
            }
        }
        match caught {
            Some(k) => report.push(format!("{m:?} after {} queries", k + 1)),
            None => missed.push(format!("{m:?}")),
        }
    }
    rig.d.query_pushdown().set_text_rules(TextRules::Obop);
    eprintln!("aggregate_mutants_are_caught: {}", report.join(", "));
    assert!(
        missed.is_empty(),
        "not caught within 3,000 queries: {missed:?}"
    );
}

/// The one allowance of the differential: two stored spellings of one number. A scale that no
/// record has, another number and every other measure stay differences.
#[test]
fn only_a_stored_tie_may_differ_in_spelling() {
    let answer = |name: &str, x: &str| -> Answer {
        Ok(obj(vec![(
            "groups",
            Value::List(vec![obj(vec![("measures", obj(vec![(name, t(x))]))])]),
        )]))
    };
    let stored: BTreeSet<String> = ["1.5", "1.50", "-3.25", "100"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let same = |name: &str, want: &str, got: &str| {
        tie_spelled(&answer(name, want), answer(name, got), &stored) == answer(name, want)
    };
    assert!(same("min:dec", "1.5", "1.50"));
    assert!(same("max:dec", "1.50", "1.5"));
    assert!(!same("min:dec", "-3.25", "-3.2500"), "a scale of its own");
    assert!(!same("max:dec", "100", "1"), "another number");
    assert!(!same("sum:dec", "1.5", "1.50"), "only min and max");
}

// ---- hand-made data ----------------------------------------------------------------------

/// One model with the kinds an aggregate takes, on its own scratch database, and rows written
/// as they are (a wrong type stays wrong).
struct Small {
    d: Arc<Dispatcher>,
    p: String,
    store: Store,
    _db: obop_storage::testing::TestDb,
}

fn small_rig() -> Option<Small> {
    small_rig_in(false)
}

/// The model of `small_rig`, in its own table when `typed` (D104): the same kinds as the real
/// columns of the typed layout (the select as text), so the aggregate statement reads the columns
/// and not the document.
fn small_rig_in(typed: bool) -> Option<Small> {
    let db = obop_storage::testing::TestDb::new()?;
    let store = Store::open(db.url()).unwrap();
    let p = format!("ag{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
    let m = Module {
        id: p.clone(),
        name: "Aggregates".into(),
        models: vec![model(
            &p,
            "row",
            U,
            vec![
                f("name"),
                f("owner"),
                f("n").kind(FieldKind::Number),
                f("amt").kind(FieldKind::Money),
                f("dec").kind(FieldKind::Decimal {
                    precision: 30,
                    scale: 4,
                    round: None,
                }),
                f("at").kind(FieldKind::Datetime),
                f("day").kind(FieldKind::Date),
                f("st").select(&OPTS),
            ],
            Access {
                own: Some("owner"),
                ..Access::default()
            },
        )],
        ..Module::default()
    };
    let mut m = m;
    if typed {
        use obop_storage::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
        let name = m.models[0].name;
        let col = |n: &str, ty: PgType| TypedField::new(n, ty);
        let spec = TypedSpec::new(
            name,
            IdType::Text,
            IdDefault::None,
            vec![
                col("name", PgType::Text),
                col("owner", PgType::Text),
                col("n", PgType::BigInt),
                col("amt", PgType::BigInt),
                col(
                    "dec",
                    PgType::NumericPs {
                        precision: 30,
                        scale: 4,
                    },
                ),
                col("at", PgType::Timestamptz),
                col("day", PgType::Date),
                col("st", PgType::Text),
            ],
            vec![],
        )
        .unwrap();
        m.models[0].ext.typed = Some(obop_registry::TypedDecl(Arc::new(spec)));
    }
    let v = obop_registry::check_module(&m);
    assert!(v.is_empty(), "{v:?}");
    let d = Arc::new(Dispatcher::new());
    d.register_crud(&m, &store);
    d.query_pushdown().set_strict(true);
    d.query_pushdown().set_mode(Mode::On);
    d.query_pushdown()
        .set_text_rules(TextRules::Database(CollName::new("C").unwrap()));
    Some(Small {
        d,
        p,
        store,
        _db: db,
    })
}

type Rows = Vec<J>;

impl Small {
    fn insert(&self, rows: &[J]) {
        let ops: Vec<Op> = rows
            .iter()
            .enumerate()
            .map(|(i, fields)| Op::Insert {
                model: format!("{}_row", self.p),
                id: format!("r{i:05}"),
                fields: match fields {
                    J::Object(m) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                    _ => Default::default(),
                },
            })
            .collect();
        for chunk in ops.chunks(500) {
            self.store.backend.apply(chunk).unwrap();
        }
    }

    /// One call, optionally forced to the evaluator.
    fn go(&self, aggregate: &Value, forced: bool) -> (Answer, Option<Strategy>) {
        let who = Principal::user("root", &[U, ADMIN_GROUP]);
        pushdown::force::ORACLE.with(|c| c.set(forced));
        pushdown::trace::LAST.with(|c| c.set(None));
        // A "filter" inside the aggregate map is the search's own filter.
        let mut input = vec![("aggregate", aggregate.clone())];
        if let Value::Map(m) = aggregate
            && let Some(f) = m.get("filter")
        {
            let mut rest = m.clone();
            rest.remove("filter");
            input = vec![("aggregate", Value::Map(rest)), ("filter", f.clone())];
        }
        let out = self
            .d
            .call(
                Surface::Rest,
                &who,
                &mut Vault::new(),
                &format!("{}_row.search", self.p),
                &obj(input),
            )
            .map(|r| r.value)
            .map_err(|e| format!("{e:?}"));
        pushdown::force::ORACLE.with(|c| c.set(false));
        (out, pushdown::trace::LAST.with(|c| c.get()))
    }

    /// The `search` of `aggregate` under the database's rules (collation `C`): through the
    /// statement, and through the evaluator that follows the same rules; both must be one answer.
    fn run(&self, aggregate: Value) -> Answer {
        self.d.query_pushdown().set_mode(Mode::On);
        self.d
            .query_pushdown()
            .set_text_rules(TextRules::Database(CollName::new("C").unwrap()));
        let (pushed, strategy) = self.go(&aggregate, false);
        assert_eq!(
            strategy,
            Some(Strategy::Push),
            "{aggregate:?} answered {pushed:?}"
        );
        let (oracle, _) = self.go(&aggregate, true);
        // Of a tie in a `min` or `max` of decimals either stored spelling is the answer (Q180).
        let stored = stored_spellings(&self.store, &format!("{}_row", self.p), "dec");
        assert_eq!(
            tie_spelled(&oracle, pushed.clone(), &stored),
            oracle,
            "the statement and the evaluator differ: {aggregate:?}"
        );
        pushed
    }

    /// The same call under obop's own rules, with the switch `mode`.
    fn run_own(&self, aggregate: Value, mode: Mode) -> Answer {
        self.d.query_pushdown().set_text_rules(TextRules::Obop);
        self.d.query_pushdown().set_mode(mode);
        let (out, _) = self.go(&aggregate, false);
        self.d.query_pushdown().set_mode(Mode::On);
        out
    }

    fn groups(&self, aggregate: Value) -> Vec<Value> {
        match self.run(aggregate) {
            Ok(Value::Map(m)) => match m.get("groups") {
                Some(Value::List(g)) => g.clone(),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
    }
}

fn agg(group_by: Vec<Value>, measures: Vec<Value>) -> Value {
    obj(vec![
        ("group_by", Value::List(group_by)),
        ("measures", Value::List(measures)),
    ])
}

fn measure(op: &str, field: &str) -> Value {
    obj(vec![("op", t(op)), ("field", t(field))])
}

fn avg(field: &str, scale: Option<i64>, round: Option<&str>) -> Value {
    let mut v = vec![("op", t("avg")), ("field", t(field))];
    if let Some(s) = scale {
        v.push(("scale", Value::Int(s)));
    }
    if let Some(r) = round {
        v.push(("round", t(r)));
    }
    obj(v)
}

fn bucketed(field: &str, bucket: &str, zone: Option<&str>) -> Value {
    let mut e = vec![("field", t(field)), ("bucket", t(bucket))];
    if let Some(z) = zone {
        e.push(("zone", t(z)));
    }
    obj(e)
}

fn measure_of(g: &Value, name: &str) -> Value {
    let Value::Map(g) = g else { panic!("{g:?}") };
    let Some(Value::Map(ms)) = g.get("measures") else {
        panic!("{g:?}")
    };
    ms.get(name)
        .cloned()
        .unwrap_or_else(|| panic!("{name} in {ms:?}"))
}

fn key_of(g: &Value, field: &str) -> Value {
    let Value::Map(g) = g else { panic!("{g:?}") };
    let Some(Value::Map(k)) = g.get("key") else {
        panic!("{g:?}")
    };
    k.get(field)
        .cloned()
        .unwrap_or_else(|| panic!("{field} in {k:?}"))
}

fn count_of(g: &Value) -> i64 {
    let Value::Map(g) = g else { panic!("{g:?}") };
    match g.get("count") {
        Some(Value::Int(n)) => *n,
        other => panic!("{other:?}"),
    }
}

fn with_rows(rows: Rows) -> Small {
    let s = small_rig().expect("a server");
    s.insert(&rows);
    s
}

/// An aggregate of a typed model (D104, D105): the statement reads the model's own table, and its
/// answer is the evaluator's, for keys and measures of every kind that takes them (`run` checks the
/// strategy and the equality). The model has a row rule (`own`), which compiles onto the columns
/// as well.
#[test]
fn a_typed_models_aggregate_is_the_statement_and_the_evaluator() {
    let Some(s) = small_rig_in(true) else {
        return;
    };
    s.insert(&[
        serde_json::json!({"name": "b", "owner": "root", "n": 3, "amt": 100, "dec": "1.5000",
            "at": "2026-03-31T22:30:00.000000Z", "day": "2026-03-31", "st": "open"}),
        serde_json::json!({"name": "a", "owner": "root", "n": 4, "amt": 250, "dec": "2.2500",
            "at": "2026-04-01T00:00:00.000000Z", "day": "2026-04-01", "st": "done"}),
        serde_json::json!({"name": "a", "owner": "root", "n": 5, "amt": 1, "dec": "0.1000",
            "at": "2026-04-02T12:00:00.000000Z", "day": "2026-04-15", "st": "done"}),
        serde_json::json!({"name": "c", "owner": "other", "n": 99, "dec": "9.0000",
            "at": "2026-04-02T12:00:00.000000Z", "day": "2026-04-16", "st": "open"}),
        serde_json::json!({"name": "a", "owner": "root"}),
    ]);
    let g = s.groups(agg(
        vec![t("name")],
        vec![
            obj(vec![("op", t("count"))]),
            measure("sum", "n"),
            measure("sum", "amt"),
            measure("min", "dec"),
            measure("max", "dec"),
            measure("sum", "dec"),
            avg("dec", Some(2), Some("half_up")),
            measure("min", "day"),
        ],
    ));
    // Whether the caller sees the row of the other owner is the row rule's business and the same
    // on both paths (`run` compares them); the groups of `a` and `b` are the caller's own rows.
    let of = |name: &str| {
        g.iter()
            .find(|x| key_of(x, "name") == t(name))
            .unwrap_or_else(|| panic!("{name} in {g:?}"))
    };
    let a = of("a");
    assert_eq!(count_of(a), 3);
    assert_eq!(measure_of(a, "sum:n"), Value::Int(9));
    assert_eq!(measure_of(a, "sum:amt"), Value::Int(251));
    assert_eq!(measure_of(a, "min:dec"), t("0.1000"));
    assert_eq!(measure_of(a, "max:dec"), t("2.2500"));
    assert_eq!(measure_of(a, "sum:dec"), t("2.3500"));
    assert_eq!(measure_of(a, "avg:dec"), t("1.18"));
    assert_eq!(measure_of(a, "min:day"), t("2026-04-01"));
    assert_eq!(count_of(of("b")), 1);
    // Date and instant buckets read the date and timestamptz columns.
    let months = s.groups(agg(
        vec![
            bucketed("day", "month", None),
            bucketed("at", "month", Some("Europe/Stockholm")),
        ],
        vec![
            obj(vec![("op", t("count"))]),
            measure("max", "n"),
            measure("max", "at"),
        ],
    ));
    let march = months
        .iter()
        .find(|x| key_of(x, "day") == t("2026-03"))
        .unwrap_or_else(|| panic!("{months:?}"));
    assert_eq!(
        key_of(march, "at"),
        t("2026-04"),
        "22:30Z is 00:30 in Stockholm"
    );
    // A filter on a typed column and a select key.
    let by_state = s.groups(obj(vec![
        (
            "filter",
            Value::List(vec![obj(vec![
                ("field", t("day")),
                ("op", t("gte")),
                ("value", t("2026-04-01")),
            ])]),
        ),
        ("group_by", Value::List(vec![t("st")])),
        ("measures", Value::List(vec![measure("sum", "n")])),
    ]));
    let b = by_state
        .iter()
        .find(|x| key_of(x, "st") == t("done"))
        .unwrap_or_else(|| panic!("{by_state:?}"));
    assert_eq!(measure_of(b, "sum:n"), Value::Int(9));
    // The smallest date and the largest instant of a group are the text the document holds (the
    // columns are a `date` and a `timestamptz`).
    let extremes = s.groups(agg(
        vec![t("st")],
        vec![measure("max", "at"), measure("min", "day")],
    ));
    let done = extremes
        .iter()
        .find(|x| key_of(x, "st") == t("done"))
        .unwrap_or_else(|| panic!("{extremes:?}"));
    assert_eq!(measure_of(done, "max:at"), t("2026-04-02T12:00:00.000000Z"));
    assert_eq!(measure_of(done, "min:day"), t("2026-04-01"));
}

#[test]
fn avg_scale_is_postgresql_division() {
    if small_rig().is_none() {
        return;
    }
    let tests: [(&[i64], &str); 5] = [
        (&[1, 2], "1.5000000000000000"),
        (&[100000, 200001], "150000.500000000000"),
        (&[1, 1, 2], "1.3333333333333333"),
        (&[0, 0, 0, 0], "0.00000000000000000000"),
        (&[2, 0, 0], "0.66666666666666666667"),
    ];
    for (values, want) in tests {
        let s = with_rows(
            values
                .iter()
                .map(|v| serde_json::json!({ "n": v }))
                .collect(),
        );
        let g = s.groups(agg(vec![], vec![avg("n", None, None)]));
        assert_eq!(g.len(), 1);
        assert_eq!(measure_of(&g[0], "avg:n"), t(want), "{values:?}");
    }
    // Decimals: the input's scale wins when it is larger than 16 digits.
    let s = with_rows(vec![
        serde_json::json!({"dec": "0.001"}),
        serde_json::json!({"dec": "0.002"}),
    ]);
    let g = s.groups(agg(vec![], vec![avg("dec", None, None)]));
    assert_eq!(measure_of(&g[0], "avg:dec"), t("0.00150000000000000000"));
}

#[test]
fn avg_with_scale_rounds_as_postgresql() {
    if small_rig().is_none() {
        return;
    }
    // 0.125, 0.126 and 0.1: the average is 0.117 (exactly 0.35100000000000000000 / 3).
    let s = with_rows(vec![
        serde_json::json!({"dec": "0.125"}),
        serde_json::json!({"dec": "0.126"}),
        serde_json::json!({"dec": "0.1"}),
    ]);
    let at = |scale: i64, round: &str| {
        let g = s.groups(agg(vec![], vec![avg("dec", Some(scale), Some(round))]));
        measure_of(&g[0], "avg:dec")
    };
    assert_eq!(at(2, "half_up"), t("0.12"));
    assert_eq!(at(1, "down"), t("0.1"));
    assert_eq!(at(3, "half_up"), t("0.117"));
    assert_eq!(at(3, "half_even"), t("0.117"));
    // Ties: 1 and 2 average 1.5; 2 and 3 average 2.5.
    for (a, b, wants) in [
        (1, 2, [("half_up", "2"), ("down", "1"), ("half_even", "2")]),
        (2, 3, [("half_up", "3"), ("down", "2"), ("half_even", "2")]),
    ] {
        let s = with_rows(vec![
            serde_json::json!({"n": a}),
            serde_json::json!({"n": b}),
        ]);
        for (round, want) in wants {
            let g = s.groups(agg(vec![], vec![avg("n", Some(0), Some(round))]));
            assert_eq!(measure_of(&g[0], "avg:n"), t(want), "{a} {b} {round}");
        }
    }
}

#[test]
fn sum_beyond_64_bits_is_exact() {
    if small_rig().is_none() {
        return;
    }
    let s = with_rows(vec![
        serde_json::json!({"n": i64::MAX, "dec": "1.50"}),
        serde_json::json!({"n": i64::MAX, "dec": "1"}),
        serde_json::json!({"n": i64::MIN}),
    ]);
    let g = s.groups(agg(
        vec![],
        vec![
            measure("sum", "n"),
            measure("sum", "dec"),
            measure("min", "n"),
            measure("max", "n"),
            measure("count", "dec"),
        ],
    ));
    // The sum of the first two alone does not fit 64 bits; with the third it does.
    assert_eq!(measure_of(&g[0], "sum:n"), Value::Int(i64::MAX - 1));
    assert_eq!(measure_of(&g[0], "sum:dec"), t("2.50"));
    assert_eq!(measure_of(&g[0], "min:n"), Value::Int(i64::MIN));
    assert_eq!(measure_of(&g[0], "max:n"), Value::Int(i64::MAX));
    assert_eq!(measure_of(&g[0], "count:dec"), Value::Int(2));
    let s = with_rows(vec![
        serde_json::json!({"n": i64::MAX}),
        serde_json::json!({"n": i64::MAX}),
    ]);
    let g = s.groups(agg(vec![], vec![measure("sum", "n")]));
    assert_eq!(
        measure_of(&g[0], "sum:n"),
        Value::Num("18446744073709551614".into())
    );
    // Beyond the unsigned 64-bit range too: the wire form keeps every digit (a string, because
    // no JSON number of the readers in use does).
    let s = with_rows(vec![
        serde_json::json!({"n": i64::MAX}),
        serde_json::json!({"n": i64::MAX}),
        serde_json::json!({"n": i64::MAX}),
    ]);
    let g = s.groups(agg(vec![], vec![measure("sum", "n")]));
    assert_eq!(
        measure_of(&g[0], "sum:n").to_json(),
        serde_json::json!("27670116110564327421")
    );
}

#[test]
fn sum_of_empty_values_is_null_under_database_rules() {
    if small_rig().is_none() {
        return;
    }
    let s = with_rows(vec![
        serde_json::json!({"name": "a"}),
        serde_json::json!({"name": "a", "n": "not a number"}),
    ]);
    // At most 8 measures a call: the ones that are `null` over no value, in two calls.
    let nulls = [
        vec![
            measure("sum", "n"),
            measure("min", "n"),
            measure("max", "dec"),
            avg("n", None, None),
        ],
        vec![
            measure("max", "day"),
            measure("min", "at"),
            measure("max", "st"),
            measure("sum", "dec"),
        ],
    ];
    for measures in nulls {
        let names: Vec<String> = measures
            .iter()
            .map(|m| match m {
                Value::Map(m) => format!(
                    "{}:{}",
                    m.get("op").map_or("", |v| match v {
                        Value::Text(t) => t,
                        _ => "",
                    }),
                    m.get("field").map_or("", |v| match v {
                        Value::Text(t) => t,
                        _ => "",
                    })
                ),
                _ => String::new(),
            })
            .collect();
        let g = s.groups(agg(vec![t("name")], measures));
        assert_eq!(g.len(), 1);
        assert_eq!(count_of(&g[0]), 2);
        for name in names {
            assert_eq!(measure_of(&g[0], &name), Value::Null, "{name}");
        }
    }
    let g = s.groups(agg(
        vec![t("name")],
        vec![measure("count", "n"), measure("min", "name")],
    ));
    assert_eq!(measure_of(&g[0], "count:n"), Value::Int(0));
    assert_eq!(measure_of(&g[0], "min:name"), t("a"));
    // Under obop's own rules, a sum of nothing is 0 and the new forms are refused with the error
    // they always had.
    let own = s
        .run_own(agg(vec![t("name")], vec![measure("sum", "n")]), Mode::On)
        .unwrap();
    let Value::Map(own) = own else { panic!() };
    let Some(Value::List(gs)) = own.get("groups") else {
        panic!()
    };
    assert_eq!(measure_of(&gs[0], "sum:n"), Value::Int(0));
    for bad in [avg("n", None, None), measure("min", "name")] {
        for mode in [Mode::Off, Mode::On] {
            let e = s.run_own(agg(vec![], vec![bad.clone()]), mode).unwrap_err();
            assert!(
                e.contains("only decimal fields") || e.contains("number, money and decimal"),
                "{e}"
            );
        }
    }
}

#[test]
fn numeric_key_is_written_at_the_largest_scale() {
    if small_rig().is_none() {
        return;
    }
    let s = with_rows(vec![
        serde_json::json!({"dec": "1.5"}),
        serde_json::json!({"dec": "1.50"}),
        serde_json::json!({"dec": "1.500"}),
        serde_json::json!({"dec": "2"}),
        serde_json::json!({"dec": "1.5000"}),
    ]);
    let g = s.groups(agg(vec![t("dec")], vec![measure("count", "dec")]));
    assert_eq!(g.len(), 2);
    assert_eq!(key_of(&g[0], "dec"), t("1.5000"));
    assert_eq!(count_of(&g[0]), 4);
    assert_eq!(measure_of(&g[0], "count:dec"), Value::Int(4));
    assert_eq!(key_of(&g[1], "dec"), t("2"));
}

/// Q180 (D105, OR-48): `min` and `max` of decimals are PostgreSQL's plain ones, so each answer
/// keeps its own value's scale; the largest scale among equal values is not asked for.
#[test]
fn min_and_max_of_decimals_keep_their_own_scale() {
    if small_rig().is_none() {
        return;
    }
    let s = with_rows(vec![
        serde_json::json!({"name": "a", "dec": "1.5"}),
        serde_json::json!({"name": "a", "dec": "2.25"}),
        serde_json::json!({"name": "a", "dec": "10"}),
        serde_json::json!({"name": "b", "dec": "0.0"}),
        serde_json::json!({"name": "b", "dec": "-3.125"}),
    ]);
    let g = s.groups(agg(
        vec![t("name")],
        vec![measure("min", "dec"), measure("max", "dec")],
    ));
    assert_eq!(g.len(), 2);
    assert_eq!(measure_of(&g[0], "min:dec"), t("1.5"));
    assert_eq!(measure_of(&g[0], "max:dec"), t("10"));
    assert_eq!(measure_of(&g[1], "min:dec"), t("-3.125"));
    assert_eq!(measure_of(&g[1], "max:dec"), t("0.0"));
    // Equal values in two spellings: the answer is that value, in one of its spellings.
    let s = with_rows(vec![
        serde_json::json!({"dec": "1.5"}),
        serde_json::json!({"dec": "1.50"}),
        serde_json::json!({"dec": "1.500"}),
    ]);
    let g = s.groups(agg(
        vec![],
        vec![measure("min", "dec"), measure("max", "dec")],
    ));
    for name in ["min:dec", "max:dec"] {
        let Value::Text(x) = measure_of(&g[0], name) else {
            panic!("{name}: not a string")
        };
        assert!(
            ["1.5", "1.50", "1.500"].contains(&x.as_str()),
            "{name}: {x}"
        );
    }
}

/// Q181 (D105, OR-48): a `round` with no `scale` rounds to 0 places, as PostgreSQL's `round(x)`;
/// with neither, `avg` is PostgreSQL's own quotient. Under obop's own rules the call is today's.
#[test]
fn round_without_scale_rounds_to_zero_places() {
    if small_rig().is_none() {
        return;
    }
    // 2 and 3 average 2.5; 1.2 and 1.4 average 1.3.
    let s = with_rows(vec![
        serde_json::json!({"n": 2, "dec": "2"}),
        serde_json::json!({"n": 3, "dec": "3"}),
    ]);
    for (round, want) in [("half_up", "3"), ("down", "2"), ("half_even", "2")] {
        let g = s.groups(agg(vec![], vec![avg("dec", None, Some(round))]));
        assert_eq!(measure_of(&g[0], "avg:dec"), t(want), "{round}");
        let g = s.groups(agg(vec![], vec![avg("n", None, Some(round))]));
        assert_eq!(measure_of(&g[0], "avg:n"), t(want), "{round} on a number");
    }
    let g = s.groups(agg(vec![], vec![avg("dec", None, None)]));
    assert_eq!(measure_of(&g[0], "avg:dec"), t("2.5000000000000000"));
    let s = with_rows(vec![
        serde_json::json!({"dec": "1.2"}),
        serde_json::json!({"dec": "1.4"}),
    ]);
    let g = s.groups(agg(vec![], vec![avg("dec", None, Some("half_up"))]));
    assert_eq!(measure_of(&g[0], "avg:dec"), t("1"));
    // Under obop's own rules, `round` alone rounds at the field's scale, as it always did.
    let g = s
        .run_own(
            agg(vec![], vec![avg("dec", None, Some("half_up"))]),
            Mode::On,
        )
        .unwrap();
    let Value::Map(m) = g else { panic!() };
    let Some(Value::List(groups)) = m.get("groups") else {
        panic!()
    };
    assert_eq!(measure_of(&groups[0], "avg:dec"), t("1.3000"));
}

/// Q185 (D105 Decision 4 (c), OR-48): under the database's rules a platform zone that
/// `pg_timezone_names` does not list stops the start, naming the zone; nothing is asked with the
/// switch off or in shadow, or under obop's text rules.
#[test]
fn unknown_platform_zone_refuses_start() {
    let Some(s) = small_rig() else { return };
    let backend = s.store.backend();
    let settings = s.d.query_pushdown();
    settings.set_mode(Mode::On);
    settings.set_text_rules(TextRules::Database(CollName::new("C").unwrap()));
    for known in ["UTC", "Europe/Stockholm", "Asia/Kolkata", "Pacific/Chatham"] {
        settings
            .check_platform_zone(backend.as_ref(), known)
            .unwrap_or_else(|e| panic!("{known}: {e}"));
    }
    let e = settings
        .check_platform_zone(backend.as_ref(), "Test/Nowhere")
        .expect_err("a zone the database does not list");
    assert!(e.contains("OBOP_ZONE") && e.contains("Test/Nowhere"), "{e}");
    for mode in [Mode::Off, Mode::Shadow] {
        settings.set_mode(mode);
        assert_eq!(
            settings.check_platform_zone(backend.as_ref(), "Test/Nowhere"),
            Ok(()),
            "{mode:?}"
        );
    }
    settings.set_mode(Mode::On);
    settings.set_text_rules(TextRules::Obop);
    assert_eq!(
        settings.check_platform_zone(backend.as_ref(), "Test/Nowhere"),
        Ok(())
    );
}

#[test]
fn quarter_and_iso_week_labels() {
    if small_rig().is_none() {
        return;
    }
    let s = with_rows(vec![
        serde_json::json!({"day": "2026-05-17", "at": "2026-05-17T12:00:00.000000Z"}),
        serde_json::json!({"day": "2027-01-01", "at": "2027-01-01T12:00:00.000000Z"}),
        serde_json::json!({"day": "2026-12-31", "at": "2026-12-31T23:30:00.000000Z"}),
        serde_json::json!({"day": "2026-01-01", "at": "2025-12-31T23:30:00.000000Z"}),
    ]);
    let keys = |bucket: &str, field: &str, zone: Option<&str>| -> Vec<String> {
        s.groups(agg(vec![bucketed(field, bucket, zone)], vec![]))
            .iter()
            .map(|g| match key_of(g, field) {
                Value::Text(x) => x,
                other => format!("{other:?}"),
            })
            .collect()
    };
    assert_eq!(
        keys("quarter", "day", None),
        ["2026-Q1", "2026-Q2", "2026-Q4", "2027-Q1"]
    );
    assert_eq!(
        keys("iso_week", "day", None),
        ["2026-W01", "2026-W20", "2026-W53"]
    );
    assert_eq!(
        keys("week", "day", None),
        ["2025-12-29", "2026-05-11", "2026-12-28"]
    );
    // The same instants in Stockholm and Tokyo: the half hour before midnight of 2025 is
    // already 2026 in both.
    assert_eq!(
        keys("quarter", "at", Some("Europe/Stockholm")),
        ["2026-Q1", "2026-Q2", "2027-Q1"]
    );
    assert_eq!(keys("year", "at", Some("Asia/Tokyo")), ["2026", "2027"]);
    assert_eq!(keys("year", "at", Some("UTC")), ["2025", "2026", "2027"]);
}

#[test]
fn datetime_buckets_follow_the_zone_across_daylight_saving() {
    if small_rig().is_none() {
        return;
    }
    // Stockholm: summer time begins 2026-03-29 (the day is 23 hours: its midnight is
    // 2026-03-28T23:00Z and the next 2026-03-29T22:00Z) and ends 2026-10-25 (25 hours: its
    // midnight is 2026-10-24T22:00Z and the next 2026-10-25T23:00Z).
    let rows = [
        "2026-03-28T22:59:59.999999Z",
        "2026-03-28T23:00:00.000000Z",
        "2026-03-29T21:59:59.999999Z",
        "2026-03-29T22:00:00.000000Z",
        "2026-10-24T21:59:59.999999Z",
        "2026-10-24T22:00:00.000000Z",
        "2026-10-25T22:59:59.999999Z",
        "2026-10-25T23:00:00.000000Z",
    ];
    let s = with_rows(
        rows.iter()
            .map(|r| serde_json::json!({ "at": r }))
            .collect(),
    );
    let g = s.groups(agg(
        vec![bucketed("at", "day", Some("Europe/Stockholm"))],
        vec![],
    ));
    let days: Vec<(Value, i64)> = g.iter().map(|g| (key_of(g, "at"), count_of(g))).collect();
    assert_eq!(
        days,
        [
            (t("2026-03-28"), 1),
            (t("2026-03-29"), 2),
            (t("2026-03-30"), 1),
            (t("2026-10-24"), 1),
            (t("2026-10-25"), 2),
            (t("2026-10-26"), 1),
        ]
    );
    // The month of 2026-03-31T22:30Z in Stockholm is April.
    let s = with_rows(vec![
        serde_json::json!({"at": "2026-03-31T22:30:00.000000Z"}),
    ]);
    let g = s.groups(agg(
        vec![bucketed("at", "month", Some("Europe/Stockholm"))],
        vec![],
    ));
    assert_eq!(key_of(&g[0], "at"), t("2026-04"));
}

#[test]
fn posix_zone_names_never_reach_the_database() {
    let Some(s) = small_rig() else { return };
    s.insert(&[serde_json::json!({"at": "2026-01-01T01:00:00.000000Z"})]);
    // PostgreSQL reads `UTC+3` as three hours west of UTC; obop's list does not have it.
    for zone in ["UTC+3", "UTC-3", "EST5EDT4", "<+03>-3", "Nowhere/Land", ""] {
        let a = agg(vec![bucketed("at", "day", Some(zone))], vec![]);
        for mode in [Mode::Off, Mode::On] {
            let r = s.run_own(a.clone(), mode);
            assert!(r.is_err(), "{zone:?}: {r:?}");
        }
        s.d.query_pushdown().set_mode(Mode::On);
        s.d.query_pushdown()
            .set_text_rules(TextRules::Database(CollName::new("C").unwrap()));
        let (r, _) = s.go(&a, false);
        assert!(r.is_err(), "{zone:?}: {r:?}");
    }
}

#[test]
fn a_zone_the_database_does_not_know_is_refused_by_name() {
    let Some(s) = small_rig() else { return };
    let spec = obop_storage::AggSpec::new(
        obop_storage::QuerySpec::new(obop_storage::spec::Ident::new("x_row").unwrap()),
        vec![obop_storage::spec::AggKey::InstantBucket {
            field: obop_storage::spec::Ident::new("at").unwrap(),
            unit: obop_storage::spec::BucketUnit::Day,
            zone: "Mars/Olympus_Mons".into(),
        }],
        vec![],
    );
    let e = s.store.backend.aggregate_query(&spec).unwrap_err();
    assert!(
        e.contains("Mars/Olympus_Mons") && e.contains("not known"),
        "{e}"
    );
}

#[test]
fn more_than_10000_groups_is_an_error_on_every_strategy() {
    let Some(s) = small_rig() else { return };
    let rows: Rows = (0..10_001)
        .map(|i| serde_json::json!({ "name": format!("g{i:05}") }))
        .collect();
    s.insert(&rows);
    let a = agg(vec![t("name")], vec![]);
    s.d.query_pushdown().set_mode(Mode::On);
    s.d.query_pushdown()
        .set_text_rules(TextRules::Database(CollName::new("C").unwrap()));
    for forced in [false, true] {
        let (r, _) = s.go(&a, forced);
        assert!(
            matches!(&r, Err(m) if m.contains("10000 groups")),
            "forced {forced}: {r:?}"
        );
    }
    // Exactly 10,000 is allowed, and the total agrees with the groups.
    let s2 = small_rig().unwrap();
    let rows: Rows = (0..10_000)
        .map(|i| serde_json::json!({ "name": format!("g{i:05}") }))
        .collect();
    s2.insert(&rows);
    let Ok(Value::Map(m)) = s2.run(a) else {
        panic!("10,000 groups are allowed")
    };
    assert_eq!(m.get("total"), Some(&Value::Int(10_000)));
}

#[test]
fn total_agrees_with_the_groups_and_an_empty_model_has_no_group() {
    let Some(s) = small_rig() else { return };
    let none = s.run(agg(vec![], vec![measure("sum", "n")])).unwrap();
    let Value::Map(m) = none else { panic!() };
    assert_eq!(m.get("groups"), Some(&Value::List(vec![])));
    assert_eq!(m.get("total"), Some(&Value::Int(0)));
    s.insert(&[
        serde_json::json!({"name": "a", "n": 1}),
        serde_json::json!({"name": "a", "n": 2}),
        serde_json::json!({"name": "b", "n": 4}),
        serde_json::json!({"n": 8}),
    ]);
    let Ok(Value::Map(m)) = s.run(agg(vec![t("name")], vec![measure("sum", "n")])) else {
        panic!()
    };
    assert_eq!(m.get("total"), Some(&Value::Int(4)));
    let Some(Value::List(gs)) = m.get("groups") else {
        panic!()
    };
    let counts: Vec<i64> = gs.iter().map(count_of).collect();
    assert_eq!(counts, [2, 1, 1]);
    assert_eq!(
        key_of(&gs[2], "name"),
        Value::Null,
        "the empty group is last"
    );
    assert_eq!(measure_of(&gs[2], "sum:n"), Value::Int(8));
}

#[test]
fn obop_rules_aggregate_unchanged() {
    let Some(s) = small_rig() else { return };
    s.insert(&[
        serde_json::json!({"name": "a", "n": 1, "dec": "1.5", "day": "2026-02-10"}),
        serde_json::json!({"name": "a", "n": 2, "dec": "2.25", "day": "2026-05-01"}),
        serde_json::json!({"name": "a", "n": 4, "day": "2026-05-20"}),
    ]);
    let a = agg(
        vec![t("name")],
        vec![
            measure("sum", "n"),
            measure("sum", "dec"),
            avg("dec", Some(1), None),
        ],
    );
    // With the switch off, and on under obop's own text rules, the answer is today's: a decimal
    // sum at the field's scale, an average rounded half to even at its own.
    let off = s.run_own(a.clone(), Mode::Off).unwrap();
    let on = s.run_own(a, Mode::On).unwrap();
    assert_eq!(off, on);
    let Value::Map(m) = off else { panic!() };
    let Some(Value::List(gs)) = m.get("groups") else {
        panic!()
    };
    assert_eq!(measure_of(&gs[0], "sum:n"), Value::Int(7));
    assert_eq!(measure_of(&gs[0], "sum:dec"), t("3.7500"));
    assert_eq!(measure_of(&gs[0], "avg:dec"), t("1.9"));
    // The quarter bucket and the count of a field exist under obop's rules too, and the switch
    // does not change them.
    let q = agg(
        vec![bucketed("day", "quarter", None)],
        vec![measure("count", "dec"), measure("sum", "n")],
    );
    let off = s.run_own(q.clone(), Mode::Off).unwrap();
    assert_eq!(off, s.run_own(q, Mode::On).unwrap());
    let Value::Map(m) = off else { panic!() };
    let Some(Value::List(gs)) = m.get("groups") else {
        panic!()
    };
    assert_eq!(gs.len(), 2, "{gs:?}");
    assert_eq!(key_of(&gs[0], "day"), t("2026-Q1"));
    assert_eq!(measure_of(&gs[0], "count:dec"), Value::Int(1));
    assert_eq!(key_of(&gs[1], "day"), t("2026-Q2"));
    assert_eq!(measure_of(&gs[1], "count:dec"), Value::Int(1));
    assert_eq!(measure_of(&gs[1], "sum:n"), Value::Int(6));
}
