//! The index builder against a real PostgreSQL server (D78): poisoned rows, an INVALID leftover,
//! a role that does not own the table, two builders at once, and that the plan of a query written
//! with `keyexpr` names the index. Each test returns early, saying so, when
//! `OBOP_TEST_POSTGRES_URL` is not set.

use crate::index::{IndexSpec, SpecCol, SpecKind};
use crate::keyexpr::{self, Slot};
use crate::pg::Pg;
use crate::pgpool::PgPoolConfig;
use crate::testing::TestDb;
use crate::{Backend, Ddl, IndexOutcome};

fn pg(db: &TestDb) -> Pg {
    Pg::connect_options(db.url(), Some(PgPoolConfig::default()), Ddl::IfMissing).unwrap()
}

fn col(f: &str, slot: Slot, desc: bool) -> SpecCol {
    SpecCol {
        field: f.into(),
        slot,
        desc,
    }
}

fn btree(cols: Vec<SpecCol>) -> IndexSpec {
    IndexSpec {
        model: Some("order".into()),
        kind: SpecKind::Btree,
        cols,
        filter: vec![],
    }
}

/// `n` well-formed orders.
fn seed(db: &TestDb, n: i64) {
    db.connect()
        .batch_execute(&format!(
            "INSERT INTO obop_record (model, id, data) \
             SELECT 'order', 'o' || lpad(g::text, 8, '0'), jsonb_build_object(\
               'customer', 'c' || (g % 500), 'total', g, \
               'day', to_char(date '2020-01-01' + (g % 1000), 'YYYY-MM-DD'), \
               'done', (g % 100 = 0), \
               'title', 'Order number ' || g || ' for customer ' || (g % 500), \
               'shared', 'u' || (g % 300) || ',u' || ((g + 1) % 300)) \
             FROM generate_series(1, {n}) g"
        ))
        .unwrap();
}

/// Rows with a value of the wrong JSON type, a float, an overflow, a bad date, a long text and so
/// on, for every field the indexes read.
fn poison(db: &TestDb, tag: &str) {
    let bad = [
        "'customer', 12345",
        "'customer', null",
        "'customer', repeat('x', 2000)",
        "'total', 'abc'",
        "'total', 1.5",
        "'total', 99999999999999999999",
        "'total', -0.0",
        "'day', 'not-a-date'",
        "'day', '2021-02-30'",
        "'day', 20210101",
        "'when', '2021-13-45T25:61:61.000000Z'",
        "'when', 'tomorrow'",
        "'done', 'yes'",
        "'done', 1",
        "'price', 'abc'",
        "'price', '1e5'",
        "'price', '9' || repeat('9', 100)",
        "'price', 12.5",
        "'shared', 5",
        "'shared', ',,;;  '",
        "'shared', jsonb_build_array(1, 2)",
        "'title', jsonb_build_object('a', 1)",
    ];
    let mut c = db.connect();
    for (i, b) in bad.iter().enumerate() {
        c.batch_execute(&format!(
            "INSERT INTO obop_record (model, id, data) VALUES ('order', 'p{tag}{i:03}', \
             jsonb_build_object({b}))"
        ))
        .unwrap_or_else(|e| panic!("inserting {b} failed: {e}"));
    }
}

fn found(b: &Pg, name: &str) -> Option<crate::IndexFound> {
    b.index_inventory()
        .unwrap()
        .into_iter()
        .find(|f| f.name == name)
}

#[test]
fn poisoned_rows_never_break_insert_or_build() {
    let Some(db) = TestDb::new() else { return };
    let b = pg(&db);
    seed(&db, 200);
    poison(&db, "a");
    let specs = vec![
        btree(vec![col("customer", Slot::Str, false)]),
        btree(vec![col("total", Slot::Int, true)]),
        btree(vec![
            col("day", Slot::Date, false),
            col("total", Slot::Int, false),
        ]),
        btree(vec![col("when", Slot::Instant, false)]),
        btree(vec![col("done", Slot::Bool, false)]),
        btree(vec![col("price", Slot::Dec, false)]),
        IndexSpec {
            kind: SpecKind::Members,
            cols: vec![col("shared", Slot::Members, false)],
            ..btree(vec![])
        },
        IndexSpec::system(),
    ];
    for s in &specs {
        assert_eq!(
            b.index_build(s, false).unwrap(),
            IndexOutcome::Built,
            "{}",
            s.describe()
        );
        assert!(found(&b, &s.name()).unwrap().valid);
    }
    // With every index in place, the same hostile values are written again: no INSERT throws.
    poison(&db, "b");
    let n: i64 = db
        .connect()
        .query_one(
            "SELECT count(*) FROM obop_record WHERE model = 'order'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(n, 200 + 2 * 22);
    // Building the same index again changes nothing.
    assert_eq!(
        b.index_build(&specs[0], false).unwrap(),
        IndexOutcome::AlreadyValid
    );
}

#[test]
fn if_not_exists_does_not_hide_invalid() {
    let Some(db) = TestDb::new() else { return };
    let b = pg(&db);
    seed(&db, 1000);
    let spec = btree(vec![col("customer", Slot::Str, false)]);
    let name = spec.name();
    // A concurrent unique build over duplicates fails and leaves an INVALID index of that name.
    let r = db.connect().batch_execute(&format!(
        "CREATE UNIQUE INDEX CONCURRENTLY {name} ON obop_record ((data ->> 'customer')) \
         WHERE model = 'order'"
    ));
    assert!(r.is_err(), "the unique build must fail on duplicates");
    let before = found(&b, &name).expect("the failed build left an index behind");
    assert!(!before.valid && !before.building, "{before:?}");
    // IF NOT EXISTS alone would skip it and report success. The builder drops it and builds.
    assert_eq!(b.index_build(&spec, false).unwrap(), IndexOutcome::Built);
    let after = found(&b, &name).unwrap();
    assert!(after.valid);
    assert!(!after.definition.contains("UNIQUE"), "{}", after.definition);
}

#[test]
fn a_failed_build_leaves_no_invalid_index_and_no_server_text() {
    let Some(db) = TestDb::new() else { return };
    let b = pg(&db);
    seed(&db, 50);
    // A value too long for a btree row (above 2,704 bytes): the build fails.
    db.connect()
        .batch_execute(
            "INSERT INTO obop_record (model, id, data) VALUES \
             ('order', 'long', jsonb_build_object('customer', (SELECT string_agg(md5(g::text), '') FROM generate_series(1, 400) g)))",
        )
        .unwrap();
    let spec = btree(vec![col("customer", Slot::Str, false)]);
    let e = b.index_build(&spec, false).unwrap_err();
    assert!(
        e.contains("SQLSTATE 54000") && e.contains(&spec.name()),
        "{e}"
    );
    assert!(e.contains("order"), "the message names the model: {e}");
    assert!(
        !e.contains("md5") && !e.contains("exceeds"),
        "no server text in the message: {e}"
    );
    assert!(
        found(&b, &spec.name()).is_none(),
        "the invalid leftover was dropped"
    );
}

#[test]
fn needs_owner_when_not_table_owner() {
    let Some(mut db) = TestDb::new() else { return };
    let _owner = pg(&db);
    let url = db.role("app", "NOSUPERUSER").unwrap();
    let role = db.role_name("app");
    db.connect()
        .batch_execute(&format!(
            "GRANT ALL ON ALL TABLES IN SCHEMA public TO {role}"
        ))
        .unwrap();
    seed(&db, 20);
    let app = Pg::connect_options(&url, Some(PgPoolConfig::default()), Ddl::Never).unwrap();
    let spec = btree(vec![col("customer", Slot::Str, false)]);
    assert_eq!(
        app.index_build(&spec, false).unwrap(),
        IndexOutcome::NeedsOwner
    );
    assert_eq!(
        app.index_drop("obop_ix_order_0000000000000000", false)
            .unwrap(),
        IndexOutcome::NeedsOwner
    );
    assert!(found(&app, &spec.name()).is_none(), "nothing was attempted");
    // The inventory is a read and works for the application role.
    assert!(
        app.index_inventory()
            .unwrap()
            .iter()
            .any(|f| f.name == "obop_record_pkey")
    );
    // `--owner-db` without the owner's address is an error that says what to set.
    if std::env::var_os("OBOP_DATABASE_OWNER_URL").is_none() {
        let e = app.index_build(&spec, true).unwrap_err();
        assert!(e.contains("OBOP_DATABASE_OWNER_URL"), "{e}");
    }
}

#[test]
fn two_builders_race() {
    let Some(db) = TestDb::new() else { return };
    let (a, b) = (pg(&db), pg(&db));
    seed(&db, 60_000);
    let spec = btree(vec![
        col("customer", Slot::Str, false),
        col("total", Slot::Int, true),
    ]);
    let barrier = std::sync::Barrier::new(2);
    let (ra, rb) = std::thread::scope(|s| {
        let ha = s.spawn(|| {
            barrier.wait();
            a.index_build(&spec, false)
        });
        let hb = s.spawn(|| {
            barrier.wait();
            b.index_build(&spec, false)
        });
        (ha.join().unwrap(), hb.join().unwrap())
    });
    let (ra, rb) = (ra.unwrap(), rb.unwrap());
    let built = [&ra, &rb]
        .iter()
        .filter(|r| ***r == IndexOutcome::Built)
        .count();
    assert_eq!(built, 1, "exactly one builder builds: {ra:?} and {rb:?}");
    for r in [&ra, &rb] {
        assert!(
            matches!(
                r,
                IndexOutcome::Built | IndexOutcome::Busy | IndexOutcome::AlreadyValid
            ),
            "{r:?}"
        );
    }
    let all: Vec<_> = a
        .index_inventory()
        .unwrap()
        .into_iter()
        .filter(|f| f.name == spec.name())
        .collect();
    assert_eq!(all.len(), 1);
    assert!(all[0].valid);
    // Another statement is attempted again, and finds it valid.
    assert_eq!(
        a.index_build(&spec, false).unwrap(),
        IndexOutcome::AlreadyValid
    );
}

fn plan(c: &mut postgres::Client, sql: &str) -> String {
    c.query(&format!("EXPLAIN {sql}"), &[])
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .iter()
        .map(|r| r.get::<_, String>(0))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn explain_matchable() {
    let Some(db) = TestDb::new() else { return };
    let b = pg(&db);
    seed(&db, 30_000);
    let mut c = db.connect();
    let trgm = c
        .batch_execute("CREATE EXTENSION IF NOT EXISTS pg_trgm")
        .is_ok();
    let e = |slot, f| keyexpr::field_expr(slot, f, None).unwrap();
    let id = keyexpr::id_expr(None).unwrap();

    let customer = btree(vec![col("customer", Slot::Str, false)]);
    let totals = btree(vec![col("total", Slot::Int, true)]);
    let days = btree(vec![col("day", Slot::Date, false)]);
    let done = btree(vec![col("done", Slot::Bool, false)]);
    let members = IndexSpec {
        kind: SpecKind::Members,
        cols: vec![col("shared", Slot::Members, false)],
        ..btree(vec![])
    };
    let titles = IndexSpec {
        kind: SpecKind::Trigram,
        cols: vec![col("title", Slot::Lower, false)],
        ..btree(vec![])
    };
    let system = IndexSpec::system();
    let mut specs = vec![&customer, &totals, &days, &done, &members, &system];
    if trgm {
        specs.push(&titles);
    }
    for s in &specs {
        assert_eq!(b.index_build(s, false).unwrap(), IndexOutcome::Built);
    }
    b.index_analyze(false).unwrap();
    // Only matchability is asked: the sequential scan is switched off, so a plan that does not
    // name the index is a query the index cannot serve.
    c.batch_execute("SET enable_seqscan = off").unwrap();
    let cases: Vec<(String, String, &IndexSpec)> = vec![
        (
            "equality on a text field".into(),
            format!(
                "SELECT id FROM obop_record WHERE model = 'order' AND {} = 'c7'",
                e(Slot::Str, "customer")
            ),
            &customer,
        ),
        (
            "the newest by a number, descending".into(),
            format!(
                "SELECT id FROM obop_record WHERE model = 'order' ORDER BY {} DESC, {id} LIMIT 10",
                e(Slot::Int, "total")
            ),
            &totals,
        ),
        (
            "a range of dates".into(),
            format!(
                "SELECT id FROM obop_record WHERE model = 'order' AND {d} >= '2020-03-01' AND {d} < '2020-03-03'",
                d = e(Slot::Date, "day")
            ),
            &days,
        ),
        (
            "a boolean that is rarely true".into(),
            format!(
                "SELECT id FROM obop_record WHERE model = 'order' AND {} = true",
                e(Slot::Bool, "done")
            ),
            &done,
        ),
        (
            "a member of a list".into(),
            format!(
                "SELECT id FROM obop_record WHERE model = 'order' AND {} @> ARRAY['u7']::text[]",
                e(Slot::Members, "shared")
            ),
            &members,
        ),
    ];
    for (what, sql, spec) in &cases {
        let p = plan(&mut c, sql);
        assert!(
            p.contains(&spec.name()),
            "{what}: the plan does not name {}:\n{p}",
            spec.name()
        );
    }
    if trgm {
        let p = plan(
            &mut c,
            &format!(
                "SELECT id FROM obop_record WHERE model = 'order' AND {} LIKE '%number 777 for%'",
                e(Slot::Lower, "title")
            ),
        );
        assert!(p.contains(&titles.name()), "contains: {p}");
    }
    // The order by id of the whole table is served by the system index, unless the database's
    // own collation is the byte order, where the primary key serves it too.
    let collate: String = c
        .query_one(
            "SELECT datcollate FROM pg_database WHERE datname = current_database()",
            &[],
        )
        .unwrap()
        .get(0);
    if collate != "C" && collate != "POSIX" {
        let p = plan(
            &mut c,
            &format!("SELECT id FROM obop_record WHERE model = 'order' ORDER BY {id} LIMIT 10"),
        );
        assert!(p.contains(&system.name()), "system index: {p}");
    }

    // The twin that proves the test can fail: the same query with the collation left off the
    // expression is not the text of the index, and the plan does not name it.
    let p = plan(
        &mut c,
        &format!(
            "SELECT id FROM obop_record WHERE model = 'order' AND {} = 'c7'",
            e(Slot::Raw, "customer")
        ),
    );
    assert!(
        !p.contains(&customer.name()),
        "explain_mutation_missing_collate_fails: the plan names the index although the text differs:\n{p}"
    );
}

#[test]
fn the_owner_address_is_used_only_with_owner_db() {
    let Some(db) = TestDb::new() else { return };
    let p = pg(&db);
    let owner = Some("postgres://owner@example.invalid/db".to_string());
    // A server with the variable in its environment still builds as its own role.
    let own = p.ddl_url_from(owner.clone(), false).unwrap().unwrap();
    assert!(!own.contains("owner@example.invalid"), "{own}");
    // The operator's `--owner-db` uses it, and demands it.
    assert_eq!(
        p.ddl_url_from(owner, true).unwrap().as_deref(),
        Some("postgres://owner@example.invalid/db")
    );
    let e = p.ddl_url_from(None, true).unwrap_err();
    assert!(e.contains("OBOP_DATABASE_OWNER_URL"), "{e}");
}

#[test]
fn three_values_at_the_limit_break_a_composite_row_which_the_api_refuses_first() {
    // The reason for the 2,000 byte budget of one index row (D78 Q126): three text values of
    // 1,000 bytes make a btree row above 2,704 bytes, and the INSERT fails with a database error.
    let Some(db) = TestDb::new() else { return };
    let mut c = db.connect();
    c.batch_execute(
        "CREATE INDEX lane_ix3 ON obop_record ((CASE WHEN jsonb_typeof(data -> 'a') = 'string' THEN data ->> 'a' END COLLATE \"C\"),          (CASE WHEN jsonb_typeof(data -> 'b') = 'string' THEN data ->> 'b' END COLLATE \"C\"),          (CASE WHEN jsonb_typeof(data -> 'c') = 'string' THEN data ->> 'c' END COLLATE \"C\"))          WHERE model = 'ix3'",
    )
    .unwrap();
    let insert = |c: &mut postgres::Client, n: usize| {
        c.execute(
            "INSERT INTO obop_record (model, id, data) VALUES ('ix3', $1,              jsonb_build_object('a', (SELECT string_agg(md5(g::text), '') FROM generate_series(1, $2) g),                                 'b', (SELECT string_agg(md5((g+1000)::text), '') FROM generate_series(1, $2) g),                                 'c', (SELECT string_agg(md5((g+2000)::text), '') FROM generate_series(1, $2) g)))",
            &[&format!("r{n}"), &(n as i32)],
        )
    };
    // 3 x 992 bytes = 2,976: refused by the database.
    assert!(insert(&mut c, 31).is_err());
    // 3 x 640 = 1,920 bytes, inside the budget of 2,000: accepted.
    assert!(insert(&mut c, 20).is_ok());
}
