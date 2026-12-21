//! D99 Decision 16, S7: the erase of a person's rows in a module's own tables. The declaration
//! checks need no server; the erase itself runs on the one `OBOP_TEST_POSTGRES_URL` names, in a
//! database of its own with the modules provisioned, and skips without it.

use obop_storage::moderase::*;
use obop_storage::modsql::{ModuleSqlConfig, ModuleSqlPool, group_role_of, provision};
use obop_storage::testing::TestDb;

// ---- the declaration and the subject (no server) --------------------------------------------

#[test]
fn a_declaration_that_holds_together_has_no_problem() {
    let ok = [
        PersonTable::delete_rows("person_role", &["person_key"]),
        PersonTable::hook_rows("history", &["person_key"], "keys replaced by a pseudonym"),
        PersonTable::delete_rows("pair", &["key_a", "key_b"]),
    ];
    assert_eq!(declaration_problems(&ok), Vec::<String>::new());
    assert_eq!(ok[0].rule_text(), "delete");
    assert_eq!(ok[1].rule_text(), "keys replaced by a pseudonym");
    assert_eq!(ok[2].columns(), ["key_a", "key_b"]);
}

#[test]
fn a_declaration_that_does_not_hold_together_says_what_is_wrong() {
    let none = declaration_problems(&[]);
    assert!(none[0].contains("declares no table"), "{none:?}");
    let bad = declaration_problems(&[
        PersonTable::delete_rows("Person", &["k"]),
        PersonTable::delete_rows("a\"b", &["k"]),
        PersonTable::delete_rows("t", &[]),
        PersonTable::delete_rows("t", &["k", "k"]),
        PersonTable::delete_rows("u", &["k;drop"]),
        PersonTable::hook_rows("v", &["k"], " "),
        PersonTable::hook_rows("w", &["k"], "two\nlines"),
    ])
    .join("\n");
    for want in [
        "\"Person\"",
        "a\\\"b",
        "names no key column",
        "declared twice",
        "listed twice",
        "k;drop",
        "person table v: the hook rule needs a short text",
        "person table w: the hook rule needs a short text",
    ] {
        assert!(bad.contains(want), "{want}: {bad}");
    }
}

#[test]
fn a_subject_is_a_short_text_without_control_characters() {
    check_subject("p-1").unwrap();
    check_subject(&"x".repeat(MAX_SUBJECT)).unwrap();
    for bad in ["", "a\0b", "a\nb"] {
        assert!(check_subject(bad).is_err(), "{bad:?}");
    }
    assert!(check_subject(&"x".repeat(MAX_SUBJECT + 1)).is_err());
}

// ---- a server -------------------------------------------------------------------------------

struct World {
    db: Option<TestDb>,
    login_url: String,
    groups: Vec<String>,
}

impl World {
    fn new(ids: &[&str]) -> Option<World> {
        let mut db = TestDb::new()?;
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
        provision(db.url(), &login, &ids).unwrap();
        Some(World {
            db: Some(db),
            login_url,
            groups,
        })
    }

    fn admin(&self) -> postgres::Client {
        self.db.as_ref().unwrap().connect()
    }

    fn pool(&self, ids: &[&str]) -> ModuleSqlPool {
        let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        ModuleSqlPool::open(&ModuleSqlConfig::new(&self.login_url), &ids).unwrap()
    }

    /// How many rows a table holds (as the owner, so it sees everything).
    fn count(&self, table: &str) -> i64 {
        self.admin()
            .query_one(&format!("SELECT count(*) FROM {table}"), &[])
            .unwrap()
            .get(0)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let admin = self.db.as_ref().map(|d| d.admin_url().to_string());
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

/// Two modules with person-keyed tables: `people` (a text key, a history that is anonymised in
/// place) and `sales` (a pair of keys, a uuid key, an integer key), and rows of two people, p1
/// and p2.
fn two_modules() -> Option<World> {
    let w = World::new(&["people", "sales"])?;
    let u1 = "11111111-1111-1111-1111-111111111111";
    let u2 = "22222222-2222-2222-2222-222222222222";
    w.admin()
        .batch_execute(&format!(
            "CREATE TABLE mod_people.person_role (id serial PRIMARY KEY, person_key text NOT NULL, role text NOT NULL);
             CREATE TABLE mod_people.history (id serial PRIMARY KEY, person_key text, note text);
             CREATE TABLE mod_people.unrelated (id serial PRIMARY KEY, note text);
             CREATE TABLE mod_sales.pair (id serial PRIMARY KEY, key_a varchar(20), key_b varchar(20));
             CREATE TABLE mod_sales.by_uuid (id serial PRIMARY KEY, who uuid NOT NULL);
             CREATE TABLE mod_sales.by_number (id serial PRIMARY KEY, who bigint NOT NULL);
             INSERT INTO mod_people.person_role (person_key, role) VALUES ('p1','chair'),('p1','member'),('p2','member');
             INSERT INTO mod_people.history (person_key, note) VALUES ('p1','joined'),('p1','left'),('p2','joined');
             INSERT INTO mod_people.unrelated (note) VALUES ('keep');
             INSERT INTO mod_sales.pair (key_a, key_b) VALUES ('p1','p2'),('p2','p1'),('p2','p3'),('p3','p3');
             INSERT INTO mod_sales.by_uuid (who) VALUES ('{u1}'),('{u1}'),('{u2}');
             INSERT INTO mod_sales.by_number (who) VALUES (7),(7),(8);"
        ))
        .unwrap();
    Some(w)
}

fn people_tables() -> Vec<PersonTable> {
    vec![
        PersonTable::delete_rows("person_role", &["person_key"]),
        PersonTable::hook_rows("history", &["person_key"], "anonymise in place"),
    ]
}

fn sales_tables() -> Vec<PersonTable> {
    vec![
        PersonTable::delete_rows("pair", &["key_a", "key_b"]),
        PersonTable::delete_rows("by_uuid", &["who"]),
        PersonTable::delete_rows("by_number", &["who"]),
    ]
}

/// The module code of the test: it anonymises `history` in place (the rule of an append-only
/// table), counting in a dry run, and refuses a table it does not know.
fn anonymise(tx: &mut EraseTx<'_>, table: &str) -> Result<u64, String> {
    if table != "history" {
        return Err(format!("no rule for {table}"));
    }
    if tx.dry_run() {
        let who = tx.subject().to_string();
        let r = tx.query(
            "SELECT count(*)::bigint FROM history WHERE person_key = $1",
            &[&who],
        )?;
        return Ok(r[0].get::<_, i64>(0) as u64);
    }
    let who = tx.subject().to_string();
    tx.execute(
        "UPDATE history SET person_key = 'erased', note = NULL WHERE person_key = $1",
        &[&who],
    )
}

fn nothing(_: &mut EraseTx<'_>, table: &str) -> Result<u64, String> {
    Err(format!("{table}: no hook"))
}

fn rows_of(r: &EraseReport) -> Vec<(String, String, u64)> {
    r.lines
        .iter()
        .map(|l| (l.module.clone(), l.table.clone(), l.rows))
        .collect()
}

#[test]
fn an_erase_removes_the_rows_of_one_person_in_every_declared_table_of_every_module() {
    let Some(w) = two_modules() else {
        return;
    };
    let pool = w.pool(&["people", "sales"]);
    let (pt, st) = (people_tables(), sales_tables());
    let plan = [
        ErasePlan {
            module: "people",
            tables: &pt,
            hook: &anonymise,
        },
        ErasePlan {
            module: "sales",
            tables: &st,
            hook: &nothing,
        },
    ];
    let r = pool.erase(&plan, "p1", false).unwrap();
    assert!(!r.dry_run);
    // Counts only, with the rule applied; the uuid and the number key of this subject match nothing.
    assert_eq!(
        rows_of(&r),
        [
            ("people".into(), "person_role".into(), 2),
            ("people".into(), "history".into(), 2),
            ("sales".into(), "pair".into(), 2),
            ("sales".into(), "by_uuid".into(), 0),
            ("sales".into(), "by_number".into(), 0),
        ]
    );
    assert_eq!(r.rows(), 6);
    assert_eq!(r.modules(), ["people", "sales"]);
    assert_eq!(r.lines[1].rule, "anonymise in place");
    assert_eq!(r.lines[0].rule, "delete");
    // The rows of the person are gone, the rows of the others and the undeclared table are not.
    assert_eq!(w.count("mod_people.person_role"), 1);
    assert_eq!(w.count("mod_people.unrelated"), 1);
    assert_eq!(w.count("mod_sales.pair"), 2);
    assert_eq!(
        w.count("mod_people.history"),
        3,
        "history is kept, in place"
    );
    assert_eq!(
        w.admin()
            .query_one(
                "SELECT count(*) FROM mod_people.history WHERE person_key = 'p1'",
                &[]
            )
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    // An erase can be run again: nothing is left, and that is a report of zeros, not an error.
    let again = pool.erase(&plan, "p1", false).unwrap();
    assert_eq!(again.rows(), 0, "{again:?}");
}

#[test]
fn a_uuid_key_and_an_integer_key_are_compared_as_their_own_type() {
    let Some(w) = two_modules() else {
        return;
    };
    let pool = w.pool(&["people", "sales"]);
    let st = sales_tables();
    let plan = [ErasePlan {
        module: "sales",
        tables: &st,
        hook: &nothing,
    }];
    let u = pool
        .erase(&plan, "11111111-1111-1111-1111-111111111111", false)
        .unwrap();
    assert_eq!(
        rows_of(&u),
        [
            ("sales".into(), "pair".into(), 0),
            ("sales".into(), "by_uuid".into(), 2),
            ("sales".into(), "by_number".into(), 0),
        ]
    );
    let n = pool.erase(&plan, "7", false).unwrap();
    assert_eq!(n.rows(), 2, "{n:?}");
    assert_eq!(w.count("mod_sales.by_uuid"), 1);
    assert_eq!(w.count("mod_sales.by_number"), 1);
    // A text that cannot be a uuid or a number matches no row of those tables and says nothing
    // about itself: the server is never asked, so no error text can carry it.
    let t = pool.erase(&plan, "not-a-uuid-or-number", false).unwrap();
    assert_eq!(t.rows(), 0, "{t:?}");
}

#[test]
fn the_server_decides_which_spellings_of_a_uuid_or_a_number_are_the_subject() {
    let Some(w) = two_modules() else {
        return;
    };
    let pool = w.pool(&["people", "sales"]);
    let st = sales_tables();
    let plan = [ErasePlan {
        module: "sales",
        tables: &st,
        hook: &nothing,
    }];
    let count = |subject: &str| {
        let r = pool.erase(&plan, subject, true).unwrap();
        let by = |t: &str| r.lines.iter().find(|l| l.table == t).unwrap().rows;
        (by("by_uuid"), by("by_number"))
    };
    // PostgreSQL reads these as the uuid and as 7: so do the rows.
    for u in [
        "11111111111111111111111111111111",
        "{11111111-1111-1111-1111-111111111111}",
        "11111111-1111-1111-1111-111111111111",
    ] {
        assert_eq!(count(u).0, 2, "{u}");
    }
    for n in ["7", " 7", "7 ", "+7", " +7 "] {
        assert_eq!(count(n).1, 2, "{n:?}");
    }
    // What it does not read as that type is no row's key.
    for bad in ["1111", "7x", "99999999999999999999", "7.0"] {
        assert_eq!(count(bad), (0, 0), "{bad:?}");
    }
    // A real erase in one of the spellings deletes the rows.
    let e = pool
        .erase(&plan, "{11111111-1111-1111-1111-111111111111}", false)
        .unwrap();
    assert_eq!(e.rows(), 2, "{e:?}");
    assert_eq!(w.count("mod_sales.by_uuid"), 1);
}

#[test]
fn a_dry_run_counts_what_an_erase_would_touch_and_changes_nothing() {
    let Some(w) = two_modules() else {
        return;
    };
    let pool = w.pool(&["people", "sales"]);
    let (pt, st) = (people_tables(), sales_tables());
    let plan = [
        ErasePlan {
            module: "people",
            tables: &pt,
            hook: &anonymise,
        },
        ErasePlan {
            module: "sales",
            tables: &st,
            hook: &nothing,
        },
    ];
    let before: Vec<i64> = [
        "mod_people.person_role",
        "mod_people.history",
        "mod_sales.pair",
    ]
    .iter()
    .map(|t| w.count(t))
    .collect();
    let dry = pool.erase(&plan, "p2", true).unwrap();
    assert!(dry.dry_run);
    let real_after = rows_of(&dry);
    let after: Vec<i64> = [
        "mod_people.person_role",
        "mod_people.history",
        "mod_sales.pair",
    ]
    .iter()
    .map(|t| w.count(t))
    .collect();
    assert_eq!(before, after, "a dry run changed a table");
    assert_eq!(
        w.admin()
            .query_one(
                "SELECT count(*) FROM mod_people.history WHERE person_key = 'p2'",
                &[]
            )
            .unwrap()
            .get::<_, i64>(0),
        1
    );
    // The same counts an erase then reports.
    let real = pool.erase(&plan, "p2", false).unwrap();
    assert_eq!(rows_of(&real), real_after);
    assert!(real.rows() > 0);
}

#[test]
fn a_dry_run_is_read_only_even_when_the_modules_code_writes() {
    let Some(w) = two_modules() else {
        return;
    };
    let pool = w.pool(&["people", "sales"]);
    let pt = people_tables();
    // A hook that ignores `dry_run` and writes.
    let careless = |tx: &mut EraseTx<'_>, _t: &str| {
        let who = tx.subject().to_string();
        tx.execute(
            "UPDATE history SET note = 'changed' WHERE person_key = $1",
            &[&who],
        )
    };
    let plan = [ErasePlan {
        module: "people",
        tables: &pt,
        hook: &careless,
    }];
    let e = pool.erase(&plan, "p1", true).unwrap_err();
    assert_eq!(e.module.as_deref(), Some("people"));
    assert_eq!(e.table.as_deref(), Some("history"));
    assert!(e.text.contains("read-only"), "{e}");
    assert_eq!(
        w.admin()
            .query_one(
                "SELECT count(*) FROM mod_people.history WHERE note = 'changed'",
                &[]
            )
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    assert_eq!(
        w.count("mod_people.person_role"),
        3,
        "the delete rule that ran first was rolled back too"
    );
}

#[test]
fn a_module_cannot_end_or_reset_the_transaction_and_the_erase_is_rolled_back() {
    let Some(w) = two_modules() else {
        return;
    };
    let pool = w.pool(&["people", "sales"]);
    let pt = people_tables();
    for stmt in [
        "COMMIT",
        "  commit",
        "/* x */ ROLLBACK",
        "-- c\nEND",
        "SAVEPOINT a",
        "SET TRANSACTION READ WRITE",
        "RESET ROLE",
    ] {
        let hook = move |tx: &mut EraseTx<'_>, _t: &str| tx.execute(stmt, &[]);
        let plan = [ErasePlan {
            module: "people",
            tables: &pt,
            hook: &hook,
        }];
        for dry in [false, true] {
            let e = pool.erase(&plan, "p1", dry).unwrap_err();
            assert_eq!(e.table.as_deref(), Some("history"), "{stmt}: {e}");
            assert!(e.text.contains("does not allow"), "{stmt}: {e}");
        }
        assert_eq!(
            w.count("mod_people.person_role"),
            3,
            "{stmt}: the delete rule that ran first was rolled back"
        );
    }
    // Ordinary statements, and words that only begin like those, are not refused.
    for stmt in ["SELECT 1", "-- COMMIT\nSELECT 1", "SELECT 'commit'"] {
        let hook = move |tx: &mut EraseTx<'_>, _t: &str| tx.query(stmt, &[]).map(|_| 0);
        let plan = [ErasePlan {
            module: "people",
            tables: &pt,
            hook: &hook,
        }];
        pool.erase(&plan, "p1", true).unwrap();
    }
}

#[test]
fn a_hook_that_fails_rolls_back_the_whole_erase_in_every_module() {
    let Some(w) = two_modules() else {
        return;
    };
    let pool = w.pool(&["people", "sales"]);
    let (pt, st) = (people_tables(), sales_tables());
    // The first module's tables are erased, then the second module's code fails.
    let failing_sales = vec![
        PersonTable::delete_rows("pair", &["key_a", "key_b"]),
        PersonTable::hook_rows("by_number", &["who"], "fails"),
    ];
    let boom =
        |_: &mut EraseTx<'_>, t: &str| -> Result<u64, String> { Err(format!("{t} refused")) };
    let plan = [
        ErasePlan {
            module: "people",
            tables: &pt,
            hook: &anonymise,
        },
        ErasePlan {
            module: "sales",
            tables: &failing_sales,
            hook: &boom,
        },
    ];
    let e = pool.erase(&plan, "p1", false).unwrap_err();
    assert_eq!(
        e.to_string(),
        "module sales, table by_number: by_number refused"
    );
    // Nothing of either module changed: the first module's deletes and anonymising are undone,
    // and so is the second module's own delete that ran before the failure.
    assert_eq!(w.count("mod_people.person_role"), 3);
    assert_eq!(w.count("mod_sales.pair"), 4);
    assert_eq!(
        w.admin()
            .query_one(
                "SELECT count(*) FROM mod_people.history WHERE person_key = 'p1'",
                &[]
            )
            .unwrap()
            .get::<_, i64>(0),
        2
    );
    // The same plan with a working hook then runs on the connection the failure left behind.
    let ok = [
        ErasePlan {
            module: "people",
            tables: &pt,
            hook: &anonymise,
        },
        ErasePlan {
            module: "sales",
            tables: &st,
            hook: &nothing,
        },
    ];
    assert_eq!(pool.erase(&ok, "p1", false).unwrap().rows(), 6);
}

#[test]
fn a_failed_statement_fails_the_erase_even_when_the_code_swallows_the_error() {
    let Some(w) = two_modules() else {
        return;
    };
    let pool = w.pool(&["people", "sales"]);
    let pt = people_tables();
    let swallows = |tx: &mut EraseTx<'_>, _t: &str| -> Result<u64, String> {
        // A statement the database refuses, and a hook that carries on as if nothing happened.
        let _ = tx.execute("UPDATE history SET no_such_column = 1", &[]);
        Ok(0)
    };
    let plan = [ErasePlan {
        module: "people",
        tables: &pt,
        hook: &swallows,
    }];
    let e = pool.erase(&plan, "p1", false).unwrap_err();
    assert!(e.text.contains("the erase is rolled back"), "{e}");
    assert_eq!(w.count("mod_people.person_role"), 3);
}

#[test]
fn a_hook_that_panics_rolls_back_and_leaves_the_pool_usable() {
    let Some(w) = two_modules() else {
        return;
    };
    let pool = w.pool(&["people", "sales"]);
    let pt = people_tables();
    let panics = |_: &mut EraseTx<'_>, _t: &str| -> Result<u64, String> { panic!("a bug") };
    let plan = [ErasePlan {
        module: "people",
        tables: &pt,
        hook: &panics,
    }];
    let e = pool.erase(&plan, "p1", false).unwrap_err();
    assert!(e.text.contains("panicked"), "{e}");
    assert_eq!(w.count("mod_people.person_role"), 3);
    let ok = [ErasePlan {
        module: "people",
        tables: &pt,
        hook: &anonymise,
    }];
    assert_eq!(pool.erase(&ok, "p1", false).unwrap().rows(), 4);
}

#[test]
fn a_module_code_reaches_its_own_schema_only() {
    let Some(w) = two_modules() else {
        return;
    };
    let pool = w.pool(&["people", "sales"]);
    let pt = people_tables();
    let nosy = |tx: &mut EraseTx<'_>, _t: &str| tx.execute("DELETE FROM mod_sales.pair", &[]);
    let plan = [ErasePlan {
        module: "people",
        tables: &pt,
        hook: &nosy,
    }];
    let e = pool.erase(&plan, "p1", false).unwrap_err();
    assert!(e.text.contains("SQLSTATE 42501"), "{e}");
    assert_eq!(w.count("mod_sales.pair"), 4);
    assert_eq!(w.count("mod_people.person_role"), 3);
}

#[test]
fn a_declaration_that_the_database_does_not_match_is_refused_before_a_row_is_touched() {
    let Some(w) = two_modules() else {
        return;
    };
    let pool = w.pool(&["people", "sales"]);
    for (tables, want) in [
        (
            vec![
                PersonTable::delete_rows("person_role", &["person_key"]),
                PersonTable::delete_rows("gone", &["person_key"]),
            ],
            "has no such table",
        ),
        (
            vec![
                PersonTable::delete_rows("person_role", &["person_key"]),
                PersonTable::delete_rows("history", &["nobody"]),
            ],
            "the key column nobody does not exist",
        ),
        (
            vec![
                PersonTable::delete_rows("person_role", &["person_key"]),
                PersonTable::delete_rows("history", &["id", "person_key"]),
            ],
            "different kinds",
        ),
    ] {
        let plan = [ErasePlan {
            module: "people",
            tables: &tables,
            hook: &nothing,
        }];
        // A dry run refuses it too, so the operator finds out before the real run.
        for dry in [true, false] {
            let e = pool.erase(&plan, "p1", dry).unwrap_err();
            assert!(e.text.contains(want), "{want}: {e}");
            assert_eq!(e.module.as_deref(), Some("people"));
        }
        assert_eq!(w.count("mod_people.person_role"), 3, "{want}");
    }
    // A column of a type a delete rule does not compare needs a hook.
    w.admin()
        .batch_execute("CREATE TABLE mod_people.stamped (at timestamptz)")
        .unwrap();
    let t = [PersonTable::delete_rows("stamped", &["at"])];
    let plan = [ErasePlan {
        module: "people",
        tables: &t,
        hook: &nothing,
    }];
    let e = pool.erase(&plan, "p1", false).unwrap_err();
    assert!(e.text.contains("with a hook rule"), "{e}");
}

#[test]
fn a_module_the_pool_was_not_opened_for_is_refused_and_a_bad_subject_never_reaches_the_server() {
    let Some(w) = two_modules() else {
        return;
    };
    let pool = w.pool(&["people", "sales"]);
    let st = sales_tables();
    let plan = [ErasePlan {
        module: "ghost",
        tables: &st,
        hook: &nothing,
    }];
    let e = pool.erase(&plan, "p1", false).unwrap_err();
    assert_eq!(e.module.as_deref(), Some("ghost"));
    assert!(e.text.contains("not one the module pool"), "{e}");
    let e = pool.erase(&[], "", false).unwrap_err();
    assert!(e.text.contains("subject is empty"), "{e}");
}
