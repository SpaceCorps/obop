//! D99, S1: the roles, the grants and the pool of module SQL. The tests that need a server run on
//! the one `OBOP_TEST_POSTGRES_URL` names (PostgreSQL 18 in CI) in a database of their own, with
//! login roles of their own, and skip without it. The four that reproduce the probe of a managed
//! server (DML on its own table, no CREATE TABLE, no `public`, no `SECURITY DEFINER`) are named
//! after what they show.

use obop_storage::modsql::*;
use obop_storage::testing::TestDb;
use obop_storage_modules::modsql::{db_text, session_problems};
use obop_storage_modules::test_support::session_statements;
use std::collections::BTreeMap;

fn lookup<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    let m: BTreeMap<&str, &str> = pairs.iter().copied().collect();
    move |k| m.get(k).map(|v| v.to_string())
}

// ---- configuration and names (no server) ----------------------------------------------------

#[test]
fn without_the_address_there_is_no_module_pool_and_the_numbers_are_checked() {
    assert_eq!(ModuleSqlConfig::from_lookup(&lookup(&[])).unwrap(), None);
    // A pool size or a time limit alone does not make a pool: the address does.
    assert_eq!(
        ModuleSqlConfig::from_lookup(&lookup(&[("OBOP_MODULE_DB_POOL_SIZE", "9")])).unwrap(),
        None
    );
    assert_eq!(
        ModuleSqlConfig::from_lookup(&lookup(&[("OBOP_MODULE_DATABASE_URL", "  ")])).unwrap(),
        None
    );
    let c = ModuleSqlConfig::from_lookup(&lookup(&[(
        "OBOP_MODULE_DATABASE_URL",
        "postgres://m:secret@h/db",
    )]))
    .unwrap()
    .unwrap();
    assert_eq!(
        (c.size, c.statement_timeout_ms, c.lock_timeout_ms),
        (4, 10_000, 2_000),
        "the defaults"
    );
    let c = ModuleSqlConfig::from_lookup(&lookup(&[
        ("OBOP_MODULE_DATABASE_URL", "postgres://m:secret@h/db"),
        ("OBOP_MODULE_DB_POOL_SIZE", "12"),
        ("OBOP_MODULE_DB_STATEMENT_TIMEOUT_MS", "3000"),
        ("OBOP_MODULE_DB_LOCK_TIMEOUT_MS", "500"),
    ]))
    .unwrap()
    .unwrap();
    assert_eq!(
        (c.size, c.statement_timeout_ms, c.lock_timeout_ms),
        (12, 3_000, 500)
    );
    for (var, bad) in [
        ("OBOP_MODULE_DB_POOL_SIZE", "0"),
        ("OBOP_MODULE_DB_POOL_SIZE", "65"),
        ("OBOP_MODULE_DB_POOL_SIZE", "many"),
        ("OBOP_MODULE_DB_STATEMENT_TIMEOUT_MS", "5"),
        ("OBOP_MODULE_DB_LOCK_TIMEOUT_MS", "99"),
    ] {
        let e = ModuleSqlConfig::from_lookup(&lookup(&[
            ("OBOP_MODULE_DATABASE_URL", "postgres://m:secret@h/db"),
            (var, bad),
        ]))
        .unwrap_err();
        assert!(e.contains(var), "{e}");
    }
    // A password put into the wrong variable is not echoed back.
    let e = ModuleSqlConfig::from_lookup(&lookup(&[
        ("OBOP_MODULE_DATABASE_URL", "postgres://m:secret@h/db"),
        ("OBOP_MODULE_DB_POOL_SIZE", "postgres://m:secret@h/db"),
    ]))
    .unwrap_err();
    assert!(!e.contains("secret"), "{e}");
}

#[test]
fn the_address_is_never_printed_by_debug() {
    let c = ModuleSqlConfig::new("postgres://modlogin:hunter2@db.internal/obop");
    let text = format!("{c:?}");
    assert!(
        !text.contains("hunter2") && !text.contains("modlogin"),
        "{text}"
    );
}

#[test]
fn names_that_could_not_be_quoted_safely_are_refused() {
    for ok in ["a", "acme_intranet", &"a".repeat(40)] {
        check_module_id(ok).unwrap();
    }
    for bad in [
        "",
        "1abc",
        "Abc",
        "a-b",
        "a b",
        "a\"b",
        "a;drop",
        "a__b",
        &"a".repeat(41),
    ] {
        assert!(check_module_id(bad).is_err(), "{bad:?}");
        assert!(group_role_of("obop_modsql", bad).is_err(), "{bad:?}");
    }
    for bad in [
        "",
        "Obop",
        "obop-m",
        "obop\"m",
        "_x",
        "1x",
        "a__b",
        "a_",
        &"a".repeat(61),
    ] {
        assert!(check_login_role(bad).is_err(), "{bad:?}");
        assert!(group_role_of(bad, "m").is_err(), "{bad:?}");
    }
    assert_eq!(schema_of("acme_intranet"), "mod_acme_intranet");
    assert_eq!(
        group_role_of("obop_prod_modsql", "acme_intranet").unwrap(),
        "obop_prod_modsql__acme_intranet"
    );
    // The two instances of one server get different groups for the same module.
    assert_ne!(
        group_role_of("obop_prod_modsql", "m").unwrap(),
        group_role_of("obop_stg_modsql", "m").unwrap()
    );
    // Two different pairs of login role and module id never make one group name: the name is
    // split on its first `__`, and neither part may hold one. Roles belong to the server, so a
    // shared name would be a shared group in two databases.
    assert!(check_login_role("a__b").is_err());
    assert!(check_module_id("b__c").is_err());
    assert!(group_role_of("a__b", "c").is_err());
    assert!(group_role_of("a", "b__c").is_err());
    assert_ne!(
        group_role_of("a_b", "c").unwrap(),
        group_role_of("a", "b_c").unwrap()
    );
    // A login role that fits alone but leaves no room for the longest module id.
    let long_login = "l".repeat(50);
    check_login_role(&long_login).unwrap();
    let e = group_role_of(&long_login, &"m".repeat(40)).unwrap_err();
    assert!(e.contains("shorter login role"), "{e}");
}

#[test]
fn the_statements_give_the_group_dml_on_its_own_schema_and_nothing_else() {
    let sql = provision_sql("obop_modsql", "notes", true).unwrap();
    assert_eq!(
        sql,
        [
            "CREATE ROLE \"obop_modsql__notes\" NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
            "CREATE SCHEMA IF NOT EXISTS \"mod_notes\"",
            "REVOKE ALL ON SCHEMA \"mod_notes\" FROM PUBLIC",
            "GRANT USAGE ON SCHEMA \"mod_notes\" TO \"obop_modsql__notes\"",
            "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA \"mod_notes\" TO \"obop_modsql__notes\"",
            "GRANT USAGE, SELECT, UPDATE ON ALL SEQUENCES IN SCHEMA \"mod_notes\" TO \"obop_modsql__notes\"",
            "ALTER DEFAULT PRIVILEGES IN SCHEMA \"mod_notes\" GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO \"obop_modsql__notes\"",
            "ALTER DEFAULT PRIVILEGES IN SCHEMA \"mod_notes\" GRANT USAGE, SELECT, UPDATE ON SEQUENCES TO \"obop_modsql__notes\"",
            "GRANT \"obop_modsql__notes\" TO \"obop_modsql\" WITH INHERIT FALSE, SET TRUE",
        ]
    );
    // A group that exists is not made again.
    assert_eq!(
        provision_sql("obop_modsql", "notes", false).unwrap().len(),
        sql.len() - 1
    );
    let all = sql.join("\n").to_uppercase();
    for never in [
        "CREATE ON",
        "ALL PRIVILEGES",
        "TRUNCATE",
        "REFERENCES",
        "TRIGGER",
        "SECURITY DEFINER",
        "PUBLIC.",
        "ON SCHEMA PUBLIC",
        "WITH GRANT OPTION",
        "WITH ADMIN",
    ] {
        assert!(!all.contains(never), "{never}");
    }
}

// ---- a server -------------------------------------------------------------------------------

/// A scratch database with a module login role and the modules `ids` provisioned as the
/// administrator of the test server. The group roles belong to the server and not to the database,
/// so they are dropped here after the database is.
struct World {
    db: Option<TestDb>,
    login: String,
    login_url: String,
    groups: Vec<String>,
}

impl World {
    fn new(ids: &[&str]) -> Option<World> {
        Some(World::on(TestDb::new()?, ids))
    }

    /// As `new`, with the database made again from `template0` with these options of `CREATE
    /// DATABASE`: a locale cannot be changed afterwards.
    fn with_locale(options: &str, ids: &[&str]) -> Option<World> {
        World::with_encoding("UTF8", options, ids)
    }

    fn with_encoding(encoding: &str, options: &str, ids: &[&str]) -> Option<World> {
        let db = TestDb::new()?;
        let mut admin = obop_storage::tls::connect(db.admin_url()).unwrap();
        admin
            .batch_execute(&format!("DROP DATABASE {}", db.name()))
            .unwrap();
        admin
            .batch_execute(&format!(
                "CREATE DATABASE {} ENCODING '{encoding}' {options} TEMPLATE template0",
                db.name()
            ))
            .unwrap();
        Some(World::on(db, ids))
    }

    fn on(mut db: TestDb, ids: &[&str]) -> World {
        let login_url = db
            .role(
                "modsql",
                "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
            )
            .unwrap();
        let login = db.role_name("modsql");
        let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        let groups = ids
            .iter()
            .map(|m| group_role_of(&login, m).unwrap())
            .collect();
        let w = World {
            login,
            login_url,
            groups,
            db: Some(db),
        };
        let lines = provision(w.db().url(), &w.login, &ids).unwrap();
        assert_eq!(lines.len(), ids.len(), "{lines:?}");
        w
    }

    fn db(&self) -> &TestDb {
        self.db.as_ref().unwrap()
    }

    fn admin(&self) -> postgres::Client {
        self.db().connect()
    }

    fn cfg(&self) -> ModuleSqlConfig {
        ModuleSqlConfig::new(&self.login_url)
    }

    fn pool(&self, ids: &[&str]) -> ModuleSqlPool {
        let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        ModuleSqlPool::open(&self.cfg(), &ids).unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let admin = self.db.as_ref().map(|d| d.admin_url().to_string());
        // The database and the login role go first (TestDb), then the groups.
        self.db.take();
        if let Some(url) = admin
            && let Ok(mut c) = obop_storage::tls::connect(&url)
        {
            for g in &self.groups {
                let _ = c.batch_execute(&format!("DROP ROLE IF EXISTS \"{g}\""));
            }
        }
    }
}

fn expect_refused(r: Result<impl std::fmt::Debug, String>, what: &str) -> String {
    match r {
        Ok(v) => panic!("{what} was allowed: {v:?}"),
        Err(e) => {
            assert!(e.contains("SQLSTATE 42501"), "{what}: {e}");
            e
        }
    }
}

#[test]
fn the_module_role_may_use_dml_on_its_own_table_only() {
    let Some(w) = World::new(&["notes"]) else {
        return;
    };
    // The owner makes the table, as a migration step will (S2); the default privileges give the
    // group its DML.
    w.admin()
        .batch_execute("CREATE TABLE mod_notes.item (id serial PRIMARY KEY, body text NOT NULL);")
        .unwrap();
    let notes = w.pool(&["notes"]).handle("notes").unwrap();
    assert_eq!(
        notes
            .execute("INSERT INTO item (body) VALUES ($1)", &[&"first"])
            .unwrap(),
        1
    );
    notes
        .execute("INSERT INTO item (body) VALUES ($1)", &[&"second"])
        .unwrap();
    notes
        .execute(
            "UPDATE item SET body = $1 WHERE body = $2",
            &[&"2nd", &"second"],
        )
        .unwrap();
    let rows = notes
        .query("SELECT id, body FROM item ORDER BY id", &[])
        .unwrap();
    let got: Vec<(i32, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    assert_eq!(got, [(1, "first".to_string()), (2, "2nd".to_string())]);
    assert_eq!(
        notes
            .execute("DELETE FROM item WHERE id = $1", &[&1i32])
            .unwrap(),
        1
    );
    // Not TRUNCATE: a module that wants an empty table deletes its rows.
    expect_refused(notes.execute("TRUNCATE item", &[]), "TRUNCATE");
    // The statements ran as the group role, in the module's schema.
    let who = notes
        .query("SELECT current_user::text, current_schema()::text", &[])
        .unwrap();
    assert_eq!(who[0].get::<_, String>(0), notes.role());
    assert_eq!(who[0].get::<_, String>(1), "mod_notes");
    assert_eq!(notes.schema(), "mod_notes");
    // The table made after the grants was made by the owner, which the default privileges cover:
    // a table made later still carries them.
    w.admin()
        .batch_execute("CREATE TABLE mod_notes.later (n int)")
        .unwrap();
    notes
        .execute("INSERT INTO later (n) VALUES ($1)", &[&7i32])
        .unwrap();
}

#[test]
fn the_module_role_cannot_create_tables_in_its_schema_or_in_public() {
    let Some(w) = World::new(&["notes"]) else {
        return;
    };
    let notes = w.pool(&["notes"]).handle("notes").unwrap();
    for (what, sql) in [
        (
            "CREATE TABLE in its own schema",
            "CREATE TABLE mod_notes.made (x int)",
        ),
        (
            "CREATE TABLE by an unqualified name",
            "CREATE TABLE made (x int)",
        ),
        ("CREATE TABLE in public", "CREATE TABLE public.made (x int)"),
        ("CREATE SCHEMA", "CREATE SCHEMA made"),
        (
            "CREATE VIEW in public",
            "CREATE VIEW public.made AS SELECT 1",
        ),
    ] {
        let e = expect_refused(notes.execute(sql, &[]), what);
        assert!(e.contains("permission denied"), "{what}: {e}");
    }
    // And nothing was made.
    let n: i64 = w
        .admin()
        .query_one("SELECT count(*) FROM pg_class WHERE relname = 'made'", &[])
        .unwrap()
        .get(0);
    assert_eq!(n, 0);
}

#[test]
fn the_module_role_cannot_read_the_record_table_or_any_table_of_obop() {
    let Some(w) = World::new(&["notes"]) else {
        return;
    };
    // The records of an instance: obop's own tables, made by the owner in `public`.
    let records = obop_storage::open(w.db().url()).unwrap();
    let mut f = obop_storage::Fields::new();
    f.insert("name".into(), serde_json::json!("secret customer"));
    records.insert("party", "p1", &f).unwrap();
    records.kv_put("k", "v", None).unwrap();
    records.counter_add("c", 60_000, false).unwrap();
    let notes = w.pool(&["notes"]).handle("notes").unwrap();
    // By the unqualified name the module's search path does not even find the table.
    for sql in [
        "SELECT count(*) FROM obop_record",
        "SELECT count(*) FROM obop_kv",
        "SELECT count(*) FROM obop_counter",
    ] {
        let e = notes.query(sql, &[]).unwrap_err();
        assert!(e.contains("SQLSTATE 42P01"), "{sql}: {e}");
    }
    // By the schema the database refuses: the table is there and the role has no grant on it.
    for (table, sql) in [
        ("obop_record", "SELECT data FROM public.obop_record"),
        ("obop_record", "SELECT count(*) FROM public.obop_record"),
        ("obop_kv", "SELECT count(*) FROM public.obop_kv"),
        ("obop_counter", "SELECT count(*) FROM public.obop_counter"),
    ] {
        let e = expect_refused(notes.query(sql, &[]), sql);
        assert!(
            e.contains(&format!("permission denied for table {table}")),
            "{e}"
        );
    }
    for (what, sql) in [
        (
            "an insert into the record table",
            "INSERT INTO public.obop_record (model, id, data) VALUES ('party', 'x', '{}')",
        ),
        (
            "an update of the record table",
            "UPDATE public.obop_record SET model = model",
        ),
        ("a delete from it", "DELETE FROM public.obop_record"),
        ("a truncate of it", "TRUNCATE public.obop_record"),
        (
            "a write to the key-value table",
            "UPDATE public.obop_kv SET value = ''",
        ),
        (
            "a write to the counters",
            "UPDATE public.obop_counter SET n = 0",
        ),
    ] {
        expect_refused(notes.execute(sql, &[]), what);
    }
    // The records are untouched.
    assert_eq!(records.count("party").unwrap(), 1);
    // What the startup check says about the same roles is clean, so the refusals above are the
    // grants and not a wrong table name: the owner can read the table the module cannot.
    let mut admin = w.admin();
    let n: i64 = admin
        .query_one("SELECT count(*) FROM obop_record", &[])
        .unwrap()
        .get(0);
    assert_eq!(n, 1);
    let g = notes.role().to_string();
    let can: bool = admin
        .query_one(
            "SELECT has_table_privilege($1::text, 'public.obop_record', 'SELECT')",
            &[&g],
        )
        .unwrap()
        .get(0);
    assert!(!can);
}

#[test]
fn the_module_role_cannot_make_a_security_definer_function() {
    let Some(w) = World::new(&["notes"]) else {
        return;
    };
    let notes = w.pool(&["notes"]).handle("notes").unwrap();
    for (what, sql) in [
        (
            "in its own schema",
            "CREATE FUNCTION mod_notes.f() RETURNS int LANGUAGE sql SECURITY DEFINER AS 'SELECT 1'",
        ),
        (
            "by an unqualified name",
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql SECURITY DEFINER AS 'SELECT 1'",
        ),
        (
            "in public",
            "CREATE FUNCTION public.f() RETURNS int LANGUAGE sql SECURITY DEFINER AS 'SELECT 1'",
        ),
        (
            "an invoker function too",
            "CREATE FUNCTION mod_notes.g() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        ),
        (
            "a changed definition of a function of obop's",
            "CREATE OR REPLACE FUNCTION public.obop_history_guard() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'",
        ),
    ] {
        expect_refused(notes.execute(sql, &[]), what);
    }
    // The role cannot call a definer function of obop's either: those have EXECUTE revoked from
    // PUBLIC, and the check that opened the pool looked for any that it can run.
    let records = obop_storage::open(w.db().url()).unwrap();
    records.ensure_history_schema().unwrap();
    let mut admin = w.admin();
    let problems = isolation_problems(
        &mut admin,
        notes.role(),
        &[(notes.role().to_string(), notes.schema().to_string())],
        false,
    )
    .unwrap();
    assert!(problems.is_empty(), "{problems:?}");
    let definers: i64 = admin
        .query_one(
            "SELECT count(*) FROM pg_proc WHERE prosecdef AND proname LIKE 'obop_history%'",
            &[],
        )
        .unwrap()
        .get(0);
    assert!(
        definers >= 3,
        "the history functions are definers: {definers}"
    );
    expect_refused(
        notes.query(
            "SELECT public.obop_history_ensure_partition(CURRENT_DATE)",
            &[],
        ),
        "a definer function of obop's",
    );
}

#[test]
fn a_module_reaches_its_own_schema_and_not_another_modules() {
    let Some(w) = World::new(&["alpha", "beta"]) else {
        return;
    };
    w.admin()
        .batch_execute(
            "CREATE TABLE mod_alpha.t (v text); CREATE TABLE mod_beta.t (v text); \
             INSERT INTO mod_beta.t VALUES ('beta only');",
        )
        .unwrap();
    let pool = w.pool(&["alpha", "beta"]);
    let (alpha, beta) = (pool.handle("alpha").unwrap(), pool.handle("beta").unwrap());
    assert_ne!(alpha.role(), beta.role());
    // An unqualified name is the module's own table.
    alpha
        .execute("INSERT INTO t VALUES ($1)", &[&"alpha only"])
        .unwrap();
    let a = alpha.query("SELECT v FROM t", &[]).unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].get::<_, String>(0), "alpha only");
    // Another module's table is refused by its schema and by its tables.
    let e = expect_refused(alpha.query("SELECT v FROM mod_beta.t", &[]), "beta's table");
    assert!(e.contains("permission denied for schema mod_beta"), "{e}");
    expect_refused(
        beta.execute("DELETE FROM mod_alpha.t", &[]),
        "alpha's table from beta",
    );
    assert_eq!(
        beta.query("SELECT v FROM t", &[]).unwrap()[0].get::<_, String>(0),
        "beta only"
    );
    // A module that was not named when the pool was opened has no handle.
    assert!(pool.handle("gamma").is_none());
    // The search path of a call is the module's schema alone.
    let sp = alpha
        .query("SELECT current_setting('search_path')", &[])
        .unwrap();
    assert_eq!(sp[0].get::<_, String>(0), "mod_alpha, pg_temp");
}

#[test]
fn the_pool_has_its_own_size_login_and_application_name() {
    let Some(w) = World::new(&["notes"]) else {
        return;
    };
    let mut cfg = w.cfg();
    cfg.size = 2;
    let pool = ModuleSqlPool::open(&cfg, &["notes".to_string()]).unwrap();
    assert_eq!(pool.login_role(), w.login);
    let notes = pool.handle("notes").unwrap();
    // Many callers at once, two connections at most.
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                for _ in 0..5 {
                    let r = notes.query("SELECT pg_sleep(0.01), 1", &[]);
                    // A busy pool says so, as the main pool does; none of these may be anything else.
                    if let Err(e) = r {
                        assert!(e.contains("in use") || e.contains("waiting"), "{e}");
                    }
                }
            });
        }
    });
    let mut admin = w.admin();
    let seen: Vec<(String, i64)> = admin
        .query(
            "SELECT usename::text, count(*) FROM pg_stat_activity \
             WHERE application_name = 'obop-module' AND datname = current_database() \
             GROUP BY usename",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(
        seen[0].0, w.login,
        "the pool logs in as the module login role"
    );
    assert!(
        (1..=2).contains(&seen[0].1),
        "at most the configured size: {seen:?}"
    );
    // The login is not the role of the test server's administrator.
    assert_ne!(
        w.login,
        admin
            .query_one("SELECT current_user::text", &[])
            .unwrap()
            .get::<_, String>(0)
    );
}

#[test]
fn a_statement_runs_into_the_time_limit_of_the_module_pool() {
    let Some(w) = World::new(&["notes"]) else {
        return;
    };
    let mut cfg = w.cfg();
    cfg.statement_timeout_ms = 200;
    let pool = ModuleSqlPool::open(&cfg, &["notes".to_string()]).unwrap();
    let notes = pool.handle("notes").unwrap();
    let e = notes.query("SELECT pg_sleep(5)", &[]).unwrap_err();
    assert!(e.contains("time limit"), "{e}");
    // The connection is fine afterwards and the limit did not leak into anything else.
    assert_eq!(
        notes.query("SELECT 1::int", &[]).unwrap()[0].get::<_, i32>(0),
        1
    );
}

#[test]
fn a_failed_statement_rolls_back_and_leaves_the_connection_usable() {
    let Some(w) = World::new(&["notes"]) else {
        return;
    };
    w.admin()
        .batch_execute("CREATE TABLE mod_notes.u (k int PRIMARY KEY)")
        .unwrap();
    let mut cfg = w.cfg();
    cfg.size = 1;
    let pool = ModuleSqlPool::open(&cfg, &["notes".to_string()]).unwrap();
    let notes = pool.handle("notes").unwrap();
    notes
        .execute("INSERT INTO u VALUES ($1)", &[&1i32])
        .unwrap();
    let e = notes
        .execute("INSERT INTO u VALUES ($1)", &[&1i32])
        .unwrap_err();
    assert!(e.contains("23505"), "{e}");
    // The one connection of the pool serves the next call, still as the group, still in the schema.
    let who = notes
        .query("SELECT current_user::text, count(*) FROM u GROUP BY 1", &[])
        .unwrap();
    assert_eq!(who[0].get::<_, String>(0), notes.role());
    assert_eq!(who[0].get::<_, i64>(1), 1);
}

// ---- provisioning ---------------------------------------------------------------------------

#[test]
fn provisioning_can_be_run_again_and_says_what_it_kept() {
    let Some(w) = World::new(&["notes"]) else {
        return;
    };
    let again = provision(w.db().url(), &w.login, &["notes".to_string()]).unwrap();
    assert_eq!(again.len(), 1);
    assert!(
        again[0].contains("kept") && again[0].contains("schema kept"),
        "{again:?}"
    );
    // A module added later joins; the first one is untouched.
    let more = provision(
        w.db().url(),
        &w.login,
        &["notes".to_string(), "extra".to_string()],
    )
    .unwrap();
    assert!(more[1].contains("made"), "{more:?}");
    // Its group is dropped with the others.
    let mut w = w;
    w.groups.push(group_role_of(&w.login, "extra").unwrap());
    let pool = w.pool(&["notes", "extra"]);
    assert!(pool.handle("extra").is_some());
}

#[test]
fn provisioning_that_would_leave_a_hole_changes_nothing() {
    let Some(mut db) = TestDb::new() else {
        return;
    };
    let mut cleanup: Vec<String> = Vec::new();
    // A login role that can create databases (and so, in a managed server, much else).
    let strong_url = db
        .role("strong", "NOSUPERUSER CREATEDB NOCREATEROLE")
        .unwrap();
    let strong = db.role_name("strong");
    let e = provision(db.url(), &strong, &["notes".to_string()]).unwrap_err();
    assert!(
        e.contains("nothing was changed") && e.contains("may create databases"),
        "{e}"
    );
    let g = group_role_of(&strong, "notes").unwrap();
    cleanup.push(g.clone());
    let mut c = db.connect();
    let left: i64 = c
        .query_one(
            "SELECT (SELECT count(*) FROM pg_roles WHERE rolname = $1::text) \
                  + (SELECT count(*) FROM pg_namespace WHERE nspname = 'mod_notes')",
            &[&g],
        )
        .unwrap()
        .get(0);
    assert_eq!(left, 0, "the group role and the schema were rolled back");
    drop(strong_url);
    // A login role that does not exist.
    let e = provision(db.url(), "no_such_login", &["notes".to_string()]).unwrap_err();
    assert!(
        e.contains("does not exist") && e.contains("CREATE ROLE"),
        "{e}"
    );
    // A login role that is the role that runs the command.
    let admin_name: String = c
        .query_one("SELECT current_user::text", &[])
        .unwrap()
        .get(0);
    if check_login_role(&admin_name).is_ok() {
        let e = provision(db.url(), &admin_name, &["notes".to_string()]).unwrap_err();
        assert!(e.contains("of its own"), "{e}");
    }
    // A login role that is a member of the serving role of the records.
    c.batch_execute("CREATE ROLE modsql_test_serving_probe NOLOGIN")
        .unwrap();
    cleanup.push("modsql_test_serving_probe".into());
    let member_url = db.role("member", "NOSUPERUSER").unwrap();
    let member = db.role_name("member");
    c.batch_execute(&format!("GRANT modsql_test_serving_probe TO {member}"))
        .unwrap();
    let e = provision(db.url(), &member, &["notes".to_string()]).unwrap_err();
    assert!(
        e.contains("is a member of modsql_test_serving_probe"),
        "{e}"
    );
    drop(member_url);
    drop(c);
    drop(db);
    if let Ok(url) = std::env::var("OBOP_TEST_POSTGRES_URL")
        && let Ok(mut c) = obop_storage::tls::connect(&url)
    {
        for g in cleanup {
            let _ = c.batch_execute(&format!("DROP ROLE IF EXISTS \"{g}\""));
        }
    }
}

#[test]
fn a_owner_that_is_not_a_superuser_can_provision_as_on_a_managed_server() {
    let Some(mut db) = TestDb::new() else {
        return;
    };
    // a managed server's administrator: CREATEROLE and CREATEDB, not a superuser (the probe of 2026-11-28).
    let owner_url = db.role("owner", "NOSUPERUSER CREATEROLE CREATEDB").unwrap();
    let owner = db.role_name("owner");
    let login_url = db
        .role(
            "modsql",
            "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
        )
        .unwrap();
    let login = db.role_name("modsql");
    db.connect()
        .batch_execute(&format!(
            "GRANT CREATE ON DATABASE {} TO {owner}",
            db.name()
        ))
        .unwrap();
    let lines = provision(&owner_url, &login, &["notes".to_string()]).unwrap();
    assert_eq!(lines.len(), 1);
    let group = group_role_of(&login, "notes").unwrap();
    // The owner makes the table, the module uses it.
    obop_storage::tls::connect(&owner_url)
        .unwrap()
        .batch_execute("CREATE TABLE mod_notes.item (body text)")
        .unwrap();
    let pool =
        ModuleSqlPool::open(&ModuleSqlConfig::new(&login_url), &["notes".to_string()]).unwrap();
    let notes = pool.handle("notes").unwrap();
    notes
        .execute("INSERT INTO item (body) VALUES ($1)", &[&"x"])
        .unwrap();
    expect_refused(
        notes.execute("CREATE TABLE made (x int)", &[]),
        "CREATE TABLE",
    );
    let owner_name = owner.clone();
    drop(pool);
    drop(notes);
    let Ok(admin) = std::env::var("OBOP_TEST_POSTGRES_URL") else {
        return;
    };
    drop(db);
    let mut c = obop_storage::tls::connect(&admin).unwrap();
    // The database is gone with the test's value; the roles that provisioning made are not.
    let _ = c.batch_execute(&format!("DROP ROLE IF EXISTS \"{group}\""));
    let _ = c.batch_execute(&format!("DROP ROLE IF EXISTS {owner_name}"));
}

// ---- the check ------------------------------------------------------------------------------

#[test]
fn the_check_finds_each_way_a_module_role_could_reach_more() {
    let Some(w) = World::new(&["notes"]) else {
        return;
    };
    obop_storage::open(w.db().url())
        .unwrap()
        .ensure_history_schema()
        .unwrap();
    let mut admin = w.admin();
    let group = w.groups[0].clone();
    let pairs = vec![(group.clone(), "mod_notes".to_string())];
    let problems = |admin: &mut postgres::Client| -> String {
        let mut p = isolation_problems(admin, &w.login, &pairs, true).unwrap();
        p.extend(isolation_problems(admin, &group, &pairs, false).unwrap());
        p.join(" | ")
    };
    assert_eq!(problems(&mut admin), "", "as provisioned it is clean");

    // Each hole is made, found by name, and closed again.
    let holes: Vec<(&str, String, &str)> = vec![
        (
            "a grant on the record table",
            format!("GRANT SELECT ON public.obop_record TO \"{group}\""),
            "public.obop_record",
        ),
        (
            "a grant on obop's sequences",
            format!("GRANT USAGE ON SEQUENCE public.obop_record_change_seq TO \"{group}\""),
            "public.obop_record_change_seq",
        ),
        (
            "CREATE on the database",
            format!("GRANT CREATE ON DATABASE {} TO \"{group}\"", w.db().name()),
            "may create schemas in the database",
        ),
        (
            "CREATE on its own schema",
            format!("GRANT CREATE ON SCHEMA mod_notes TO \"{group}\""),
            "may create objects in the schema(s) mod_notes",
        ),
        (
            "CREATE on public given to everybody (a database that came from PostgreSQL 14)",
            "GRANT CREATE ON SCHEMA public TO PUBLIC".to_string(),
            "may create objects in the schema(s) public",
        ),
        (
            "a grant on one column of the record table (a table check alone does not see it)",
            format!("GRANT SELECT (data) ON public.obop_record TO \"{group}\""),
            "public.obop_record",
        ),
        (
            "a table of obop's readable by everybody",
            "GRANT SELECT ON public.obop_kv TO PUBLIC".to_string(),
            "public.obop_kv",
        ),
        (
            "a definer function everybody may run",
            "CREATE FUNCTION public.test_definer() RETURNS int LANGUAGE sql SECURITY DEFINER AS 'SELECT 1'".to_string(),
            "SECURITY DEFINER function(s) public.test_definer",
        ),
        (
            "membership of another role",
            format!("CREATE ROLE modsql_test_other NOLOGIN; GRANT modsql_test_other TO {}", w.login),
            "is a member of modsql_test_other",
        ),
        (
            "a group that can log in",
            format!("ALTER ROLE \"{group}\" LOGIN"),
            "can log in",
        ),
    ];
    let closes = [
        format!("REVOKE SELECT ON public.obop_record FROM \"{group}\""),
        format!("REVOKE USAGE ON SEQUENCE public.obop_record_change_seq FROM \"{group}\""),
        format!(
            "REVOKE CREATE ON DATABASE {} FROM \"{group}\"",
            w.db().name()
        ),
        format!("REVOKE CREATE ON SCHEMA mod_notes FROM \"{group}\""),
        "REVOKE CREATE ON SCHEMA public FROM PUBLIC".to_string(),
        format!("REVOKE SELECT (data) ON public.obop_record FROM \"{group}\""),
        "REVOKE SELECT ON public.obop_kv FROM PUBLIC".to_string(),
        "DROP FUNCTION public.test_definer()".to_string(),
        format!(
            "REVOKE modsql_test_other FROM {}; DROP ROLE modsql_test_other",
            w.login
        ),
        format!("ALTER ROLE \"{group}\" NOLOGIN"),
    ];
    // The test database is PostgreSQL 15 or later, where PUBLIC has no CREATE on `public` by
    // default; if it has, the clean state above could not have been reached.
    for ((what, open, expect), close) in holes.iter().zip(&closes) {
        admin.batch_execute(open).unwrap();
        let found = problems(&mut admin);
        assert!(found.contains(expect), "{what}: not found in {found:?}");
        // The pool refuses to open on it, and says what to do about it.
        let e = ModuleSqlPool::open(&w.cfg(), &["notes".to_string()]).unwrap_err();
        assert!(
            e.contains(expect) && e.contains("modules sql provision"),
            "{what}: {e}"
        );
        admin.batch_execute(close).unwrap();
        assert_eq!(problems(&mut admin), "", "{what}: closed again");
    }
    // The login role itself with a privilege of its own is a problem too: it holds none.
    admin
        .batch_execute(&format!(
            "GRANT SELECT ON public.obop_record TO {}",
            w.login
        ))
        .unwrap();
    let found = problems(&mut admin);
    assert!(found.contains("public.obop_record"), "{found}");
    admin
        .batch_execute(&format!(
            "REVOKE SELECT ON public.obop_record FROM {}",
            w.login
        ))
        .unwrap();
    // A login role that is a superuser or may create roles.
    for (attr, undo, said) in [
        ("SUPERUSER", "NOSUPERUSER", "is a superuser"),
        ("CREATEROLE", "NOCREATEROLE", "may create roles"),
        ("BYPASSRLS", "NOBYPASSRLS", "bypasses row security"),
        ("REPLICATION", "NOREPLICATION", "may start replication"),
    ] {
        admin
            .batch_execute(&format!("ALTER ROLE {} {attr}", w.login))
            .unwrap();
        let found = problems(&mut admin);
        assert!(found.contains(said), "{attr}: {found}");
        admin
            .batch_execute(&format!("ALTER ROLE {} {undo}", w.login))
            .unwrap();
    }
    assert_eq!(problems(&mut admin), "");
}

#[test]
fn a_pool_for_a_database_that_was_not_provisioned_says_how_to_do_it() {
    let Some(mut db) = TestDb::new() else {
        return;
    };
    let url = db
        .role(
            "modsql",
            "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
        )
        .unwrap();
    let e = ModuleSqlPool::open(&ModuleSqlConfig::new(&url), &["notes".to_string()]).unwrap_err();
    assert!(
        e.contains("module notes")
            && e.contains("missing or not granted")
            && e.contains("modules sql provision"),
        "{e}"
    );
    // The login of the owner (the administrator of the test server) is refused outright.
    let e = ModuleSqlPool::open(
        &ModuleSqlConfig::new(db.admin_url()),
        &["notes".to_string()],
    )
    .unwrap_err();
    assert!(
        e.contains("is a superuser") || e.contains("may create"),
        "{e}"
    );
    // An address that cannot be reached is an error that does not print the address.
    let e = ModuleSqlPool::open(
        &ModuleSqlConfig::new("postgres://nobody:hunter2@127.0.0.1:1/none"),
        &["notes".to_string()],
    )
    .unwrap_err();
    assert!(e.starts_with("OBOP_MODULE_DATABASE_URL:"), "{e}");
    assert!(!e.contains("hunter2"), "{e}");
    let _ = &mut db;
}

#[test]
fn another_role_of_the_database_cannot_use_a_module_schema() {
    let Some(mut w) = World::new(&["notes"]) else {
        return;
    };
    w.admin()
        .batch_execute(
            "CREATE TABLE mod_notes.item (body text); INSERT INTO mod_notes.item VALUES ('x')",
        )
        .unwrap();
    // A role that is not the module's: the serving role of the records is one. The schema has no
    // privilege for PUBLIC, so nothing but the owner and the module's group can use it.
    let other_url = w.db.as_mut().unwrap().role("other", "NOSUPERUSER").unwrap();
    let mut other = obop_storage::tls::connect(&other_url).unwrap();
    let e = other
        .query("SELECT body FROM mod_notes.item", &[])
        .unwrap_err();
    assert!(
        e.to_string().contains("db error") && e.as_db_error().unwrap().code().code() == "42501",
        "{e:?}"
    );
    // Nor can it become the module's group.
    let e = other
        .batch_execute(&format!("SET ROLE \"{}\"", w.groups[0]))
        .unwrap_err();
    assert_eq!(e.as_db_error().unwrap().code().code(), "42501", "{e:?}");
}

#[test]
fn the_group_of_a_module_taken_out_of_the_build_stops_the_pool_until_it_is_removed() {
    let Some(mut w) = World::new(&["notes"]) else {
        return;
    };
    let old = format!("{}__old", w.login);
    w.groups.push(old.clone());
    let mut admin = w.admin();
    // The module "old" was in an earlier build; its group is still held by the login role.
    admin
        .batch_execute(&format!(
            "CREATE ROLE \"{old}\" NOLOGIN; GRANT \"{old}\" TO \"{}\" WITH INHERIT FALSE, SET TRUE",
            w.login
        ))
        .unwrap();
    let e = ModuleSqlPool::open(&w.cfg(), &["notes".to_string()]).unwrap_err();
    assert!(
        e.contains(&old) && e.contains("Taking a module out"),
        "the refusal names the group and the page that says what to do: {e}"
    );
    // The steps of docs/DEPLOY.md, "Taking a module out".
    admin
        .batch_execute(&format!(
            "REVOKE \"{old}\" FROM \"{}\"; DROP OWNED BY \"{old}\"; DROP ROLE \"{old}\"",
            w.login
        ))
        .unwrap();
    w.pool(&["notes"]);
}

#[test]
fn the_script_for_an_operator_who_runs_it_by_hand_can_be_run_again() {
    let Some(mut w) = World::new(&["notes"]) else {
        return;
    };
    let extra = group_role_of(&w.login, "extra").unwrap();
    w.groups.push(extra);
    let script = {
        let mut s = vec!["BEGIN".to_string()];
        for id in ["notes", "extra"] {
            s.extend(provision_sql_repeatable(&w.login, id).unwrap());
        }
        s.push("COMMIT".to_string());
        s.join(";\n")
    };
    let mut admin = w.admin();
    // The first run makes the group of "extra" and keeps the one of "notes"; the second keeps both.
    for run in 1..=2 {
        admin
            .batch_execute(&script)
            .unwrap_or_else(|e| panic!("run {run}: {}", db_text(&e)));
    }
    let pairs: Vec<(String, String)> = ["notes", "extra"]
        .iter()
        .map(|m| (group_role_of(&w.login, m).unwrap(), schema_of(m)))
        .collect();
    let mut problems = isolation_problems(&mut admin, &w.login, &pairs, true).unwrap();
    for (g, _) in &pairs {
        problems.extend(isolation_problems(&mut admin, g, &pairs, false).unwrap());
    }
    assert!(problems.is_empty(), "{problems:?}");
    w.pool(&["notes", "extra"]);
}

#[test]
fn a_module_write_keeps_the_rule_of_the_request_guard() {
    use obop_storage::fault::{self, Fault, Outcome};
    let Some(w) = World::new(&["notes"]) else {
        return;
    };
    w.admin()
        .batch_execute("CREATE TABLE mod_notes.item (body text NOT NULL)")
        .unwrap();
    let notes = w.pool(&["notes"]).handle("notes").unwrap();
    let count = |notes: &ModuleSql| -> i64 {
        notes.query("SELECT count(*) FROM item", &[]).unwrap()[0].get(0)
    };
    fault::begin_request(Outcome::default());
    assert_eq!(
        notes
            .execute("INSERT INTO item (body) VALUES ($1)", &[&"a"])
            .unwrap(),
        1
    );
    assert!(
        fault::state().wrote,
        "a change that committed is reported to the request"
    );
    // The request now hits a storage fault elsewhere: the next change is refused and sends nothing.
    fault::note(Fault::Busy);
    let e = notes
        .execute("INSERT INTO item (body) VALUES ($1)", &[&"b"])
        .unwrap_err();
    assert_eq!(Fault::of_message(&e), Some(Fault::Busy), "{e}");
    // A read still answers, and shows that the refused row was never sent.
    assert_eq!(count(&notes), 1);
    fault::end_request();
    // Outside a request scope nothing is refused.
    assert_eq!(
        notes
            .execute("INSERT INTO item (body) VALUES ($1)", &[&"c"])
            .unwrap(),
        1
    );
}

// ---- the session of a module (D99 Decision 5) -----------------------------------------------

/// Settings that change what a statement returns or means, as unlike a module's as they can be,
/// put on the database and on the login role.
fn hostile_settings(w: &World) {
    let db = w.db().name().to_string();
    let mut admin = w.admin();
    for (name, value) in [
        ("TimeZone", "'Asia/Kolkata'"),
        ("DateStyle", "'German, DMY'"),
        ("IntervalStyle", "'iso_8601'"),
        ("extra_float_digits", "-10"),
        ("bytea_output", "'escape'"),
        ("standard_conforming_strings", "off"),
    ] {
        admin
            .batch_execute(&format!("ALTER DATABASE {db} SET {name} = {value}"))
            .unwrap();
    }
    admin
        .batch_execute(&format!(
            "ALTER ROLE {} SET TimeZone = 'America/New_York'",
            w.login
        ))
        .unwrap();
}

/// Everything the settings decide, as one row of text: the zone, an instant, a date, an
/// interval, a float, a `bytea`, a backslash in a literal and a date written as numbers.
const SEEN: &str = r"SELECT current_setting('TimeZone'),
    ('2026-03-04 05:06:07+00'::timestamptz)::text,
    ('2026-03-04'::date)::text,
    ('1 day 02:00:00'::interval)::text,
    (0.1::float8 + 0.2::float8)::text,
    decode('41', 'hex')::text,
    length('a\nb')::text,
    to_char('03/04/2026'::date, 'YYYY-MM-DD')";

fn seen(sql: &ModuleSql) -> Vec<String> {
    let rows = sql.query(SEEN, &[]).unwrap();
    (0..8).map(|i| rows[0].get(i)).collect()
}

fn pid(sql: &ModuleSql) -> Result<i32, String> {
    Ok(sql.query("SELECT pg_backend_pid()", &[])?[0].get(0))
}

const AS_UTC: [&str; 8] = [
    "UTC",
    "2026-03-04 05:06:07+00",
    "2026-03-04",
    "1 day 02:00:00",
    "0.30000000000000004",
    r"\x41",
    "4",
    "2026-03-04",
];

const AS_STOCKHOLM: [&str; 8] = [
    "Europe/Stockholm",
    "04/03/2026 06:06:07 CET",
    "04/03/2026",
    "1 day 02:00:00",
    "0.30000000000000004",
    r"\x41",
    "4",
    "2026-04-03",
];

fn stockholm() -> SqlSession {
    SqlSession::new()
        .time_zone("Europe/Stockholm")
        .date_style("SQL, DMY")
}

#[test]
fn every_call_runs_under_the_session_of_its_module_whatever_the_database_and_the_role_say() {
    let Some(w) = World::new(&["alpha", "beta"]) else {
        return;
    };
    hostile_settings(&w);
    // The control: the login itself, without the pool, reads otherwise.
    let mut plain = obop_storage::tls::connect(&w.login_url).unwrap();
    let r = plain
        .query_one(
            "SELECT current_setting('TimeZone'), current_setting('DateStyle'), \
                    current_setting('extra_float_digits')",
            &[],
        )
        .unwrap();
    assert_eq!(
        (r.get::<_, String>(0), r.get::<_, String>(1), r.get(2)),
        (
            "America/New_York".to_string(),
            "German, DMY".to_string(),
            "-10".to_string()
        )
    );
    let mut cfg = w.cfg();
    cfg.size = 1;
    let pool = ModuleSqlPool::open_with(
        &cfg,
        &[
            ("alpha".to_string(), SqlSession::new()),
            ("beta".to_string(), stockholm()),
        ],
    )
    .unwrap();
    let alpha = pool.handle("alpha").unwrap();
    let beta = pool.handle("beta").unwrap();
    // One connection serves both: what one module set does not reach the other.
    for _ in 0..2 {
        assert_eq!(seen(&alpha), AS_UTC);
        assert_eq!(seen(&beta), AS_STOCKHOLM);
    }
    assert_eq!(pid(&alpha).unwrap(), pid(&beta).unwrap());
    // A statement with parameters, and one that changes rows, run under them too.
    w.admin()
        .batch_execute("CREATE TABLE mod_beta.t (at timestamptz, said text)")
        .unwrap();
    beta.execute(
        "INSERT INTO t VALUES (($1::text)::timestamptz, current_setting('TimeZone'))",
        &[&"05/06/2026 00:00"],
    )
    .unwrap();
    let r = w
        .admin()
        .query_one(
            "SELECT to_char(at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI'), said FROM mod_beta.t",
            &[],
        )
        .unwrap();
    assert_eq!(r.get::<_, String>(0), "2026-06-04 22:00");
    assert_eq!(r.get::<_, String>(1), "Europe/Stockholm");
    // `open` gives every module the default session.
    let pool = ModuleSqlPool::open(&cfg, &["alpha".to_string(), "beta".to_string()]).unwrap();
    assert_eq!(seen(&pool.handle("beta").unwrap()), AS_UTC);
}

#[test]
fn the_session_settings_hold_after_a_statement_changed_them_and_after_a_reconnect() {
    let Some(w) = World::new(&["notes"]) else {
        return;
    };
    hostile_settings(&w);
    let mut cfg = w.cfg();
    cfg.size = 1;
    let pool = ModuleSqlPool::open_with(&cfg, &[("notes".to_string(), stockholm())]).unwrap();
    let notes = pool.handle("notes").unwrap();
    assert_eq!(seen(&notes), AS_STOCKHOLM);
    // A statement of the module that changes the session of the connection it ran on.
    let first = pid(&notes).unwrap();
    notes.execute("SET TimeZone = 'Asia/Tokyo'", &[]).unwrap();
    notes.execute("SET DateStyle = 'ISO, YMD'", &[]).unwrap();
    assert_eq!(pid(&notes).unwrap(), first, "the same connection");
    assert_eq!(seen(&notes), AS_STOCKHOLM);
    // The server ends the connection; the pool opens another one.
    let killed: bool = w
        .admin()
        .query_one("SELECT pg_terminate_backend($1, 5000)", &[&first])
        .unwrap()
        .get(0);
    assert!(killed);
    let deadline = std::time::Instant::now() + obop_storage::testing::time_budget(30);
    let second = loop {
        match pid(&notes) {
            Ok(p) => break p,
            Err(e) => assert!(std::time::Instant::now() < deadline, "{e}"),
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    assert_ne!(second, first, "a new connection");
    assert_eq!(seen(&notes), AS_STOCKHOLM);
}

const LIBC_C: &str = "LOCALE_PROVIDER libc LC_COLLATE 'C' LC_CTYPE 'C'";

fn one(id: &str, locale: DatabaseLocale) -> (String, SqlSession) {
    (id.to_string(), SqlSession::new().database_locale(locale))
}

#[test]
fn a_database_of_another_locale_refuses_the_pool_and_names_the_module() {
    let Some(w) = World::with_locale(LIBC_C, &["notes", "other"]) else {
        return;
    };
    let other = ("other".to_string(), SqlSession::new());
    // What the database was created with opens the pool, and the order is the database's own.
    let pool = ModuleSqlPool::open_with(
        &w.cfg(),
        &[one("notes", DatabaseLocale::libc("C")), other.clone()],
    )
    .unwrap();
    let rows = pool
        .handle("notes")
        .unwrap()
        .query(
            "SELECT string_agg(v, ',' ORDER BY v) FROM (VALUES ('b'), ('a'), ('B')) t(v)",
            &[],
        )
        .unwrap();
    assert_eq!(rows[0].get::<_, String>(0), "B,a,b", "the order of C");
    for (wanted, shown) in [
        (
            DatabaseLocale::libc("en_US.utf8"),
            "(provider libc, collate en_US.utf8, ctype en_US.utf8, encoding UTF8)",
        ),
        (
            DatabaseLocale::libc("C").ctype("en_US.utf8"),
            "(provider libc, collate C, ctype en_US.utf8, encoding UTF8)",
        ),
        (
            DatabaseLocale::icu("sv-SE", "C"),
            "(provider icu, locale sv-SE, collate C, ctype C, encoding UTF8)",
        ),
        (
            DatabaseLocale::builtin("C.UTF-8", "C"),
            "(provider builtin, locale C.UTF-8, collate C, ctype C, encoding UTF8)",
        ),
    ] {
        let e =
            ModuleSqlPool::open_with(&w.cfg(), &[one("notes", wanted), other.clone()]).unwrap_err();
        assert!(
            e.starts_with("module notes: declares a database of the locale")
                && e.contains(shown)
                && e.contains(
                    "this database was created with (provider libc, collate C, ctype C, encoding UTF8)"
                )
                && !e.contains("module other"),
            "{e}"
        );
    }
    // Two modules that want other databases are both named.
    let e = ModuleSqlPool::open_with(
        &w.cfg(),
        &[
            one("notes", DatabaseLocale::libc("en_US.utf8")),
            one("other", DatabaseLocale::libc("sv_SE.utf8")),
        ],
    )
    .unwrap_err();
    assert!(
        e.contains("module notes:") && e.contains("module other:"),
        "{e}"
    );
}

#[test]
fn a_declared_locale_of_each_provider_opens_the_database_that_has_it() {
    // The codeset as another server writes it is the same locale.
    if let Some(w) = World::with_locale(
        "LOCALE_PROVIDER libc LC_COLLATE 'en_US.UTF-8' LC_CTYPE 'en_US.UTF-8'",
        &["notes"],
    ) {
        ModuleSqlPool::open_with(
            &w.cfg(),
            &[one("notes", DatabaseLocale::libc("en_US.utf8"))],
        )
        .unwrap();
    }
    if let Some(w) = World::with_locale(
        "LOCALE_PROVIDER icu ICU_LOCALE 'sv-SE' LC_COLLATE 'C' LC_CTYPE 'C'",
        &["notes"],
    ) {
        ModuleSqlPool::open_with(&w.cfg(), &[one("notes", DatabaseLocale::icu("sv-SE", "C"))])
            .unwrap();
        for wanted in [DatabaseLocale::icu("de-DE", "C"), DatabaseLocale::libc("C")] {
            let e = ModuleSqlPool::open_with(&w.cfg(), &[one("notes", wanted)]).unwrap_err();
            assert!(
                e.contains("(provider icu, locale sv-SE, collate C, ctype C, encoding UTF8)"),
                "{e}"
            );
        }
    }
    if let Some(w) = World::with_locale(
        "LOCALE_PROVIDER icu ICU_LOCALE 'sv-SE' ICU_RULES '&a < g' LC_COLLATE 'C' LC_CTYPE 'C'",
        &["notes"],
    ) {
        let e =
            ModuleSqlPool::open_with(&w.cfg(), &[one("notes", DatabaseLocale::icu("sv-SE", "C"))])
                .unwrap_err();
        assert!(e.contains("with ICU rules of its own"), "{e}");
    }
    if let Some(w) = World::with_locale(
        "LOCALE_PROVIDER builtin BUILTIN_LOCALE 'C.UTF-8' LC_COLLATE 'C' LC_CTYPE 'C'",
        &["notes"],
    ) {
        ModuleSqlPool::open_with(
            &w.cfg(),
            &[one("notes", DatabaseLocale::builtin("C.UTF-8", "C"))],
        )
        .unwrap();
    }
}

#[test]
fn a_database_of_the_same_locale_in_another_encoding_refuses_the_pool() {
    let Some(w) = World::with_encoding("SQL_ASCII", LIBC_C, &["notes"]) else {
        return;
    };
    let e =
        ModuleSqlPool::open_with(&w.cfg(), &[one("notes", DatabaseLocale::libc("C"))]).unwrap_err();
    assert!(
        e.starts_with("module notes: declares a database of the locale")
            && e.contains("(provider libc, collate C, ctype C, encoding UTF8)")
            && e.contains(
                "this database was created with (provider libc, collate C, ctype C, encoding SQL_ASCII)"
            ),
        "{e}"
    );
    // A module that says it wants that encoding opens it, and counts bytes there.
    let pool = ModuleSqlPool::open_with(
        &w.cfg(),
        &[one(
            "notes",
            DatabaseLocale::libc("C").encoding("SQL_ASCII"),
        )],
    )
    .unwrap();
    let rows = pool
        .handle("notes")
        .unwrap()
        .query("SELECT length($1::text)", &[&"\u{e5}"])
        .unwrap();
    assert_eq!(
        rows[0].get::<_, i32>(0),
        2,
        "the difference the check is for"
    );
}

#[test]
fn a_time_zone_the_server_does_not_list_refuses_the_pool_and_names_the_module() {
    let Some(w) = World::new(&["notes"]) else {
        return;
    };
    // PostgreSQL would take the second as a POSIX rule without a word.
    for zone in ["Europe/Atlantis", "XYZ3"] {
        let e = ModuleSqlPool::open_with(
            &w.cfg(),
            &[("notes".to_string(), SqlSession::new().time_zone(zone))],
        )
        .unwrap_err();
        assert!(
            e.starts_with("module notes: declares the time zone")
                && e.contains(zone)
                && e.contains("pg_timezone_names"),
            "{e}"
        );
    }
}

#[test]
fn a_setting_the_server_refuses_is_named_with_the_module_and_leaves_the_connection_usable() {
    let Some(w) = World::new(&["notes"]) else {
        return;
    };
    // The statements of a session are written from names that were checked, and the server
    // listed the zone: a refusal at this point is not expected, so the branch is asked with a
    // setting no server accepts, as the login role of the pool and on a connection of its own.
    let mut c = obop_storage::tls::connect(&w.login_url).unwrap();
    let group = group_role_of(&w.login, "notes").unwrap();
    let lines = session_problems(
        &mut c,
        "notes",
        &group,
        &SqlSession::new(),
        "SET LOCAL TimeZone = 'Nowhere/Land'",
    )
    .unwrap();
    assert!(
        lines.len() == 1
            && lines[0]
                .starts_with("module notes: the database server refuses its session settings: ")
            && lines[0].contains("TimeZone"),
        "{lines:?}"
    );
    // The transaction the refusal broke was ended: the connection runs the next statement, and
    // the settings the pool writes itself are not refused.
    let ok = session_problems(
        &mut c,
        "notes",
        &group,
        &SqlSession::new(),
        &session_statements(&SqlSession::new()).unwrap(),
    )
    .unwrap();
    assert!(ok.is_empty(), "{ok:?}");
    assert_eq!(c.query_one("SELECT 1", &[]).unwrap().get::<_, i32>(0), 1);
}

#[test]
fn a_session_that_is_not_well_formed_is_refused_before_anything_is_connected() {
    let cfg = ModuleSqlConfig::new("postgres://nobody:hunter2@127.0.0.1:1/none");
    let e = ModuleSqlPool::open_with(
        &cfg,
        &[(
            "notes".to_string(),
            SqlSession::new().time_zone("UTC'; RESET ROLE; --"),
        )],
    )
    .unwrap_err();
    assert!(e.starts_with("module notes: the time zone"), "{e}");
}
