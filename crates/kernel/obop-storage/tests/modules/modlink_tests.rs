//! D99 Decision 17: reads between modules. The declarations are checked without a server; the grants,
//! the isolation check with imports and the catalogue checks run on the server
//! `OBOP_TEST_POSTGRES_URL` names (PostgreSQL 18 in CI), in a database of their own, and skip without
//! it.

use obop_storage::modlink::*;
use obop_storage::modsql::{
    ModuleSqlConfig, ModuleSqlPool, SqlSession, group_role_of, isolation_problems_with, provision,
    provision_linked,
};
use obop_storage::testing::TestDb;

// ---- declarations (no server) ---------------------------------------------------------------

fn decl(module: &str, exports: &[SqlExport], imports: &[SqlImport]) -> LinkDecl {
    LinkDecl {
        module: module.to_string(),
        exports: exports.to_vec(),
        imports: imports.to_vec(),
        reads: Vec::new(),
    }
}

#[test]
fn an_export_is_a_view_named_by_its_version_and_its_name() {
    let e = SqlExport::new("person", 1);
    assert_eq!(e.view(), "_v1_person");
    let i = SqlImport::new("people", "person", 12);
    assert_eq!(i.view(), "_v12_person");
    assert_eq!(i.qualified(), "mod_people._v12_person");
    assert_eq!(view_name(3, "x"), "_v3_x");
}

#[test]
fn declarations_that_hold_together_have_no_problem_and_a_cycle_is_not_one() {
    // A imports from B and B imports from A: two different views, so nothing is circular in the
    // data, and the grants do not depend on which module's steps ran first (Q247).
    let links = Links::new(
        vec![
            decl(
                "a",
                &[SqlExport::new("rows", 1)],
                &[SqlImport::new("b", "rows", 1)],
            ),
            decl(
                "b",
                &[SqlExport::new("rows", 1)],
                &[SqlImport::new("a", "rows", 1)],
            ),
        ],
        vec![],
    );
    assert_eq!(links.problems(), Vec::<String>::new());
    assert!(!links.is_empty());
    assert!(Links::default().is_empty());
    assert_eq!(links.exports_of("a"), ["_v1_rows"]);
    assert_eq!(
        links.imports_of("a"),
        [ViewRef {
            schema: "mod_b".into(),
            view: "_v1_rows".into()
        }]
    );
    assert_eq!(
        links.import_names("b"),
        [("mod_a".to_string(), "_v1_rows".to_string())]
    );
    let plan = links.plan("obop_login").unwrap();
    assert_eq!(plan.modules[0].group, "obop_login__a");
    assert_eq!(plan.allowed_imports("obop_login__a"), ["mod_b._v1_rows"]);
    assert_eq!(plan.allowed_imports("obop_login__b"), ["mod_a._v1_rows"]);
    assert!(plan.allowed_imports("obop_login__c").is_empty());
}

#[test]
fn every_way_a_declaration_can_be_wrong_is_named_with_the_module() {
    let links = Links::new(
        vec![
            decl(
                "a",
                &[
                    SqlExport::new("rows", 1),
                    SqlExport::new("rows", 1),
                    SqlExport::new("Bad", 1),
                    SqlExport::new("zero", 0),
                    SqlExport::new("huge", 1000),
                ],
                &[
                    SqlImport::new("a", "rows", 1),
                    SqlImport::new("b", "rows", 2),
                    SqlImport::new("b", "other", 1),
                    SqlImport::new("b", "rows", 1),
                    SqlImport::new("b", "rows", 1),
                    SqlImport::new("ghost", "rows", 1),
                    SqlImport::new("sleeper", "rows", 1),
                    SqlImport::new("b-x", "rows", 1),
                ],
            ),
            decl("b", &[SqlExport::new("rows", 1)], &[]),
        ],
        vec!["sleeper".into()],
    );
    let p = links.problems().join("\n");
    for want in [
        "module a: the export _v1_rows is declared twice",
        "module a: export Bad:",
        "module a: export zero: the major version 0",
        "module a: export huge: the major version 1000",
        "module a: imports mod_a._v1_rows, which is its own",
        "module a: imports mod_b._v2_rows, but module b does not export _v2_rows (it exports _v1_rows)",
        "module a: imports mod_b._v1_other, but module b does not export _v1_other",
        "module a: the import mod_b._v1_rows is declared twice",
        "module a: imports mod_ghost._v1_rows, but no module ghost of this build owns SQL",
        "module a: imports mod_sleeper._v1_rows, but module sleeper is optional and off",
        "module a: import mod_b-x._v1_rows:",
    ] {
        assert!(p.contains(want), "{want:?} is not in\n{p}");
    }
    // A module that exports nothing says so.
    let none = Links::new(
        vec![
            decl("a", &[], &[SqlImport::new("b", "rows", 1)]),
            decl("b", &[], &[]),
        ],
        vec![],
    );
    assert!(
        none.problems()[0].contains("it exports nothing"),
        "{none:?}"
    );
}

#[test]
fn the_statements_for_an_operator_are_guarded_by_the_view_existing() {
    let links = Links::new(
        vec![
            decl("a", &[SqlExport::new("rows", 1)], &[]),
            decl("b", &[], &[SqlImport::new("a", "rows", 1)]),
        ],
        vec![],
    );
    let sql = sync_sql_repeatable(&links.plan("obop_login").unwrap());
    assert_eq!(sql.len(), 1);
    assert!(sql[0].contains("to_regclass('\"mod_a\".\"_v1_rows\"') IS NOT NULL"));
    assert!(sql[0].contains("GRANT SELECT ON \"mod_a\".\"_v1_rows\" TO \"obop_login__b\""));
    assert!(!sql[0].contains("INSERT") && !sql[0].contains("ALL"));
}

// ---- a server -------------------------------------------------------------------------------

/// A scratch database with a module login role and the modules `ids` provisioned with `links`.
struct World {
    db: Option<TestDb>,
    login: String,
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
        let w = World {
            login,
            login_url,
            groups,
            db: Some(db),
        };
        provision(w.db().url(), &w.login, &ids).unwrap();
        Some(w)
    }

    fn db(&self) -> &TestDb {
        self.db.as_ref().unwrap()
    }

    fn admin(&self) -> postgres::Client {
        self.db().connect()
    }

    fn ids(&self, ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn group(&self, module: &str) -> String {
        group_role_of(&self.login, module).unwrap()
    }

    fn open(&self, ids: &[&str], links: &Links) -> Result<ModuleSqlPool, String> {
        let modules: Vec<(String, SqlSession)> = ids
            .iter()
            .map(|m| (m.to_string(), SqlSession::new()))
            .collect();
        ModuleSqlPool::open_linked(&ModuleSqlConfig::new(&self.login_url), &modules, links)
    }

    /// The two modules of most tests: `a` has a table `secret` and the view `_v1_rows` over it
    /// (it also has a table `other` and a view `_v1_wide` that are not exported); `b` has a
    /// table of its own.
    fn two(&self) -> Vec<String> {
        self.admin()
            .batch_execute(
                "CREATE TABLE mod_a.secret (id int PRIMARY KEY, name text, pay int);
                 INSERT INTO mod_a.secret VALUES (1, 'x', 100), (2, 'y', 200);
                 CREATE VIEW mod_a._v1_rows AS SELECT id, name FROM mod_a.secret;
                 CREATE VIEW mod_a._v1_wide AS SELECT id, name, pay FROM mod_a.secret;
                 CREATE TABLE mod_b.mine (id int PRIMARY KEY, note text);
                 INSERT INTO mod_b.mine VALUES (1, 'n1');",
            )
            .unwrap();
        self.ids(&["a", "b"])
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

fn b_reads_a() -> Links {
    Links::new(
        vec![
            decl("a", &[SqlExport::new("rows", 1)], &[]),
            decl("b", &[], &[SqlImport::new("a", "rows", 1)]),
        ],
        vec![],
    )
}

fn denied(r: Result<impl std::fmt::Debug, String>, what: &str) {
    match r {
        Ok(v) => panic!("{what} was allowed: {v:?}"),
        Err(e) => assert!(e.contains("SQLSTATE 42501"), "{what}: {e}"),
    }
}

#[test]
fn a_declared_import_is_readable_through_the_view_and_nothing_else_of_the_exporter_is() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    let ids = w.two();
    let links = b_reads_a();
    // Before the grant the pool is refused, and says what to run.
    let e = w.open(&["a", "b"], &links).unwrap_err();
    assert!(e.contains("is not granted to"), "{e}");
    assert!(e.contains("obop modules sql provision"), "{e}");
    let lines = provision_linked(w.db().url(), &w.login, &ids, Some(&links)).unwrap();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("select on mod_a._v1_rows to") && l.contains("__b")),
        "{lines:?}"
    );
    let pool = w.open(&["a", "b"], &links).unwrap();
    let b = pool.handle("b").unwrap();
    let rows = b
        .query("SELECT id, name FROM mod_a._v1_rows ORDER BY id", &[])
        .unwrap();
    let got: Vec<(i32, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    assert_eq!(got, [(1, "x".to_string()), (2, "y".to_string())]);
    // A join with the importer's own table works: that is the use.
    let joined = b
        .query(
            "SELECT m.note, r.name FROM mine m JOIN mod_a._v1_rows r ON r.id = m.id",
            &[],
        )
        .unwrap();
    assert_eq!(joined.len(), 1);
    // The table behind the view, a column the view does not have, another view of the exporter's
    // that was not declared: all refused by the database.
    denied(b.query("SELECT * FROM mod_a.secret", &[]), "the table");
    let e = b.query("SELECT pay FROM mod_a._v1_rows", &[]).unwrap_err();
    assert!(e.contains("SQLSTATE 42703"), "a column the view lacks: {e}");
    denied(
        b.query("SELECT * FROM mod_a._v1_wide", &[]),
        "a view that is not declared",
    );
    // The view is for reading: it is a simple view, which PostgreSQL would let be written, and the
    // group has SELECT only.
    denied(
        b.execute("INSERT INTO mod_a._v1_rows (id, name) VALUES (9, 'z')", &[]),
        "an INSERT",
    );
    denied(
        b.execute("UPDATE mod_a._v1_rows SET name = 'q'", &[]),
        "an UPDATE",
    );
    denied(b.execute("DELETE FROM mod_a._v1_rows", &[]), "a DELETE");
    // The exporter reads nothing of the importer's.
    let a = pool.handle("a").unwrap();
    denied(a.query("SELECT * FROM mod_b.mine", &[]), "the other way");
    // The grant is the exact one, on the catalogue's own account.
    let mut admin = w.admin();
    let g = w.group("b");
    let p: Vec<bool> = admin
        .query_one(
            "SELECT has_table_privilege($1, 'mod_a._v1_rows', 'SELECT'), \
                    has_table_privilege($1, 'mod_a._v1_rows', 'INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER'), \
                    has_table_privilege($1, 'mod_a.secret', 'SELECT'), \
                    has_schema_privilege($1, 'mod_a', 'CREATE')",
            &[&g],
        )
        .map(|r| (0..4).map(|i| r.get(i)).collect())
        .unwrap();
    assert_eq!(p, [true, false, false, false]);
}

#[test]
fn without_the_declaration_nothing_crosses_even_when_the_view_exists() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    w.two();
    let none = Links::new(
        vec![
            decl("a", &[SqlExport::new("rows", 1)], &[]),
            decl("b", &[], &[]),
        ],
        vec![],
    );
    provision_linked(w.db().url(), &w.login, &w.ids(&["a", "b"]), Some(&none)).unwrap();
    let pool = w.open(&["a", "b"], &none).unwrap();
    denied(
        pool.handle("b")
            .unwrap()
            .query("SELECT * FROM mod_a._v1_rows", &[]),
        "an undeclared import",
    );
    // Declaring an export that nobody imports grants nothing to anybody.
    let mut admin = w.admin();
    let any: bool = admin
        .query_one(
            "SELECT has_table_privilege($1, 'mod_a._v1_rows', 'SELECT')",
            &[&w.group("b")],
        )
        .unwrap()
        .get(0);
    assert!(!any);
}

#[test]
fn a_grant_that_was_not_declared_is_refused_at_open_and_revoked_by_the_provision() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    let ids = w.two();
    let none = Links::new(
        vec![
            decl("a", &[SqlExport::new("rows", 1)], &[]),
            decl("b", &[], &[]),
        ],
        vec![],
    );
    let links = b_reads_a();
    let b = w.group("b");
    // By hand: the table, a view that was not declared, a write on the declared view.
    for (what, grant) in [
        ("the table", "GRANT SELECT ON mod_a.secret TO"),
        ("a view not declared", "GRANT SELECT ON mod_a._v1_wide TO"),
        (
            "a column of the table",
            "GRANT SELECT (id) ON mod_a.secret TO",
        ),
    ] {
        let mut admin = w.admin();
        admin
            .batch_execute(&format!(
                "GRANT USAGE ON SCHEMA mod_a TO \"{b}\"; {grant} \"{b}\""
            ))
            .unwrap();
        let e = w.open(&["a", "b"], &none).unwrap_err();
        assert!(e.contains("outside its own schema"), "{what}: {e}");
        // The provision takes it back.
        let lines = provision_linked(w.db().url(), &w.login, &ids, Some(&none)).unwrap();
        assert!(
            lines.iter().any(|l| l.contains("revoked")),
            "{what}: {lines:?}"
        );
        w.open(&["a", "b"], &none)
            .unwrap_or_else(|e| panic!("{what}: {e}"));
    }
    // Write rights on the declared view itself are not an import.
    provision_linked(w.db().url(), &w.login, &ids, Some(&links)).unwrap();
    w.open(&["a", "b"], &links).unwrap();
    for right in [
        "INSERT",
        "UPDATE",
        "DELETE",
        "TRUNCATE",
        "REFERENCES",
        "TRIGGER",
    ] {
        let mut admin = w.admin();
        admin
            .batch_execute(&format!("GRANT {right} ON mod_a._v1_rows TO \"{b}\""))
            .unwrap();
        let e = w.open(&["a", "b"], &links).unwrap_err();
        assert!(e.contains("mod_a._v1_rows"), "{right}: {e}");
        provision_linked(w.db().url(), &w.login, &ids, Some(&links)).unwrap();
        w.open(&["a", "b"], &links).unwrap();
    }
    let mut admin = w.admin();
    admin
        .batch_execute(&format!("GRANT UPDATE (name) ON mod_a._v1_rows TO \"{b}\""))
        .unwrap();
    assert!(w.open(&["a", "b"], &links).is_err(), "a column right");
}

#[test]
fn taking_an_import_out_takes_the_grant_and_the_schema_use_back() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    let ids = w.two();
    provision_linked(w.db().url(), &w.login, &ids, Some(&b_reads_a())).unwrap();
    let none = Links::new(
        vec![
            decl("a", &[SqlExport::new("rows", 1)], &[]),
            decl("b", &[], &[]),
        ],
        vec![],
    );
    // The importer dropped the declaration: the old grant now fails the open ...
    let e = w.open(&["a", "b"], &none).unwrap_err();
    assert!(e.contains("mod_a._v1_rows"), "{e}");
    // ... and a provision takes it back, with the use of the schema.
    let lines = provision_linked(w.db().url(), &w.login, &ids, Some(&none)).unwrap();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("revoked mod_a._v1_rows from")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("revoked usage of mod_a from")),
        "{lines:?}"
    );
    w.open(&["a", "b"], &none).unwrap();
    // A provision that is given no `links` knows no import: it changes no grant between modules,
    // and its check refuses to call the result isolated while one is there.
    provision_linked(w.db().url(), &w.login, &ids, Some(&b_reads_a())).unwrap();
    let e = provision(w.db().url(), &w.login, &ids).unwrap_err();
    assert!(e.contains("mod_a._v1_rows"), "{e}");
    w.open(&["a", "b"], &b_reads_a()).unwrap();
}

#[test]
fn a_missing_or_wrong_export_or_import_is_refused_by_name() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    let ids = w.ids(&["a", "b"]);
    let links = b_reads_a();
    // Nothing is made yet: the exporter has not made its view.
    let e = w.open(&["a", "b"], &links).unwrap_err();
    assert!(
        e.contains("the export mod_a._v1_rows does not exist"),
        "{e}"
    );
    assert!(
        e.contains("the import mod_a._v1_rows does not exist"),
        "{e}"
    );
    // A provision before the view is there is fine: it says what waits.
    let lines = provision_linked(w.db().url(), &w.login, &ids, Some(&links)).unwrap();
    assert!(
        lines.iter().any(|l| l.contains("is not there yet")),
        "{lines:?}"
    );
    // A table with the export's name is not an export.
    w.admin()
        .batch_execute("CREATE TABLE mod_a._v1_rows (id int)")
        .unwrap();
    let e = w.open(&["a", "b"], &links).unwrap_err();
    assert!(e.contains("is not a view"), "{e}");
}

#[test]
fn an_export_must_be_a_plain_view_that_reads_its_own_schema_only() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    let mut admin = w.admin();
    admin
        .batch_execute(
            "CREATE TABLE public.elsewhere (id int);
             CREATE TABLE mod_b.theirs (id int);
             CREATE TABLE mod_a.mine (id int);
             CREATE VIEW mod_a._v1_ok AS SELECT id FROM mod_a.mine;
             CREATE VIEW mod_a._v1_public AS SELECT id FROM public.elsewhere;
             CREATE VIEW mod_a._v1_other AS SELECT id FROM mod_b.theirs;
             CREATE VIEW mod_a._v1_nested AS SELECT id FROM mod_a._v1_ok;
             CREATE VIEW mod_a._v1_invoker WITH (security_invoker = true) AS SELECT id FROM mod_a.mine;
             CREATE VIEW mod_a._v1_func AS SELECT id FROM mod_a.mine WHERE pg_backend_pid() > 0;
             CREATE FUNCTION public.obop_probe_fn() RETURNS int LANGUAGE sql AS 'SELECT 1';
             CREATE VIEW mod_a._v1_xfunc AS SELECT id FROM mod_a.mine WHERE public.obop_probe_fn() > 0;
             CREATE MATERIALIZED VIEW mod_a._v1_mat AS SELECT id FROM mod_a.mine;
             CREATE VIEW mod_a.helper AS SELECT id FROM mod_b.theirs;
             CREATE VIEW mod_a._v1_helper AS SELECT id FROM mod_a.helper;
             CREATE VIEW mod_a.helper2 AS SELECT id FROM mod_a.helper;
             CREATE VIEW mod_a._v1_deep AS SELECT id FROM mod_a.helper2;",
        )
        .unwrap();
    let check = |v: &str| export_problems(&mut w.admin(), "a", "mod_a", v).unwrap();
    assert_eq!(check("_v1_ok"), Vec::<String>::new());
    assert_eq!(check("_v1_nested"), Vec::<String>::new(), "its own view");
    assert_eq!(
        check("_v1_func"),
        Vec::<String>::new(),
        "a function of pg_catalog"
    );
    for (v, want) in [
        ("_v1_public", "public.elsewhere"),
        ("_v1_other", "mod_b.theirs"),
        ("_v1_invoker", "security_invoker"),
        ("_v1_xfunc", "public.obop_probe_fn"),
        ("_v1_mat", "not a view"),
        // A helper view of the exporter's own over an import is a read of the import, however
        // many own views lie between.
        ("_v1_helper", "mod_b.theirs"),
        ("_v1_deep", "mod_b.theirs"),
        ("_v1_gone", "does not exist"),
    ] {
        let p = check(v).join("; ");
        assert!(p.contains(want), "{v}: {p}");
    }
}

#[test]
fn the_isolation_check_lets_exactly_the_declared_views_through() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    w.two();
    let links = b_reads_a();
    provision_linked(w.db().url(), &w.login, &w.ids(&["a", "b"]), Some(&links)).unwrap();
    let pairs = [
        (w.group("a"), "mod_a".to_string()),
        (w.group("b"), "mod_b".to_string()),
    ];
    let mut admin = w.admin();
    let b = w.group("b");
    // With the import named, the group is clean; without it, the view is a finding.
    assert!(
        isolation_problems_with(&mut admin, &b, &pairs, false, &["mod_a._v1_rows".into()])
            .unwrap()
            .is_empty()
    );
    let p = isolation_problems_with(&mut admin, &b, &pairs, false, &[]).unwrap();
    assert!(p.iter().any(|l| l.contains("mod_a._v1_rows")), "{p:?}");
    // Naming one view does not let another through, and a table is never an import.
    let p =
        isolation_problems_with(&mut admin, &b, &pairs, false, &["mod_a._v1_wide".into()]).unwrap();
    assert!(p.iter().any(|l| l.contains("mod_a._v1_rows")), "{p:?}");
    admin
        .batch_execute(&format!("GRANT SELECT ON mod_a.secret TO \"{b}\""))
        .unwrap();
    let p = isolation_problems_with(
        &mut admin,
        &b,
        &pairs,
        false,
        &["mod_a._v1_rows".into(), "mod_a.secret".into()],
    )
    .unwrap();
    assert!(p.iter().any(|l| l.contains("mod_a.secret")), "{p:?}");
}

#[test]
fn a_cycle_works_each_reads_the_other_through_a_different_view() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    w.two();
    w.admin()
        .batch_execute("CREATE VIEW mod_b._v1_notes AS SELECT id, note FROM mod_b.mine")
        .unwrap();
    let links = Links::new(
        vec![
            decl(
                "a",
                &[SqlExport::new("rows", 1)],
                &[SqlImport::new("b", "notes", 1)],
            ),
            decl(
                "b",
                &[SqlExport::new("notes", 1)],
                &[SqlImport::new("a", "rows", 1)],
            ),
        ],
        vec![],
    );
    assert!(links.problems().is_empty());
    provision_linked(w.db().url(), &w.login, &w.ids(&["a", "b"]), Some(&links)).unwrap();
    let pool = w.open(&["a", "b"], &links).unwrap();
    let a = pool.handle("a").unwrap();
    let b = pool.handle("b").unwrap();
    assert_eq!(
        a.query("SELECT note FROM mod_b._v1_notes", &[])
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        b.query("SELECT name FROM mod_a._v1_rows", &[])
            .unwrap()
            .len(),
        2
    );
    denied(
        a.query("SELECT * FROM mod_b.mine", &[]),
        "a reads b's table",
    );
    denied(
        b.query("SELECT * FROM mod_a.secret", &[]),
        "b reads a's table",
    );
}

#[test]
fn a_sync_that_finds_a_problem_keeps_nothing() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    w.two();
    // An export that reads outside its schema: the sync is refused whole, and the import of the
    // other module is not granted.
    w.admin()
        .batch_execute(
            "CREATE TABLE public.elsewhere (id int);
             CREATE VIEW mod_a._v2_bad AS SELECT id FROM public.elsewhere;",
        )
        .unwrap();
    let links = Links::new(
        vec![
            decl(
                "a",
                &[SqlExport::new("rows", 1), SqlExport::new("bad", 2)],
                &[],
            ),
            decl("b", &[], &[SqlImport::new("a", "rows", 1)]),
        ],
        vec![],
    );
    let e =
        provision_linked(w.db().url(), &w.login, &w.ids(&["a", "b"]), Some(&links)).unwrap_err();
    assert!(e.contains("public.elsewhere"), "{e}");
    let granted: bool = w
        .admin()
        .query_one(
            "SELECT has_table_privilege($1, 'mod_a._v1_rows', 'SELECT')",
            &[&w.group("b")],
        )
        .unwrap()
        .get(0);
    assert!(!granted, "nothing of the failed provision was kept");
}

#[test]
fn a_wipe_that_would_drop_a_view_of_another_module_is_refused_unless_that_module_is_wiped_too() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    w.two();
    w.admin()
        .batch_execute("CREATE VIEW mod_b.joined AS SELECT id, name FROM mod_a._v1_rows")
        .unwrap();
    let b = obop_storage::open(w.db().url()).unwrap();
    // The readers of mod_a outside it, by name.
    let readers = dependents_outside(&mut w.admin(), "mod_a").unwrap();
    assert_eq!(
        readers.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(),
        ["mod_b.joined"]
    );
    assert!(
        dependents_outside(&mut w.admin(), "mod_b")
            .unwrap()
            .is_empty()
    );
    // Refused, and nothing was dropped.
    let e = b.module_wipe("mod_a", &[]).unwrap_err().to_string();
    assert!(
        e.contains("mod_b.joined") && e.contains("not part of this wipe"),
        "{e}"
    );
    assert!(e.contains("mod_a"), "{e}");
    assert!(!b.module_tables("mod_a").unwrap().is_empty());
    // Another module's name in the list does not let it through.
    assert!(b.module_wipe("mod_a", &["mod_c".to_string()]).is_err());
    // With the reader's module in the list, the wipe goes ahead and takes the view with it.
    b.module_wipe("mod_a", &["mod_b".to_string()]).unwrap();
    assert!(b.module_tables("mod_a").unwrap().is_empty());
    let gone = dependents_gone(&mut w.admin(), &readers).unwrap();
    assert_eq!(gone, ["mod_b.joined"]);
}

/// D99 module SQL lifecycle, item 3. A backup before `obop migrate run` opens the pool while the
/// step that makes an export is still pending: the export of a module named pending may not exist
/// yet, and neither may the import of it; one that exists is checked in full. A module that is not
/// pending (it is at its last step) keeps the strict check, also when the importer is pending.
#[test]
fn a_pending_module_may_wait_for_its_export_and_a_module_at_its_last_step_may_not() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    let ids = w.ids(&["a", "b"]);
    let links = b_reads_a();
    provision_linked(w.db().url(), &w.login, &ids, Some(&links)).unwrap();
    let e = w.open(&["a", "b"], &links).unwrap_err();
    assert!(
        e.contains("the export mod_a._v1_rows does not exist"),
        "{e}"
    );
    // The exporter's step is pending: the export and the import wait.
    w.open(&["a", "b"], &links.clone().with_pending(vec!["a".into()]))
        .unwrap();
    assert_eq!(
        links.clone().with_pending(vec!["a".into()]).pending(),
        ["a"]
    );
    // Only the importer is pending: the exporter is at its last step and its view is gone.
    let e = w
        .open(&["a", "b"], &links.clone().with_pending(vec!["b".into()]))
        .unwrap_err();
    assert!(
        e.contains("the export mod_a._v1_rows does not exist"),
        "{e}"
    );
    // What exists is checked in full, pending or not: a table with the export's name.
    w.admin()
        .batch_execute("CREATE TABLE mod_a._v1_rows (id int)")
        .unwrap();
    let e = w
        .open(&["a", "b"], &links.clone().with_pending(vec!["a".into()]))
        .unwrap_err();
    assert!(e.contains("is not a view"), "{e}");
}

/// D99 module SQL lifecycle, item 2. `provision` makes the group of a module of the build that is
/// off (D98 C3). The pool of the modules that are on opens while the login is a member of it, and
/// the group is checked as every group is: a right outside its own schema is refused, by name. A
/// group of a module that is not in the build at all still stops the pool.
#[test]
fn the_group_of_a_module_that_is_off_is_checked_and_does_not_stop_the_pool() {
    let Some(mut w) = World::new(&["a", "c"]) else {
        return;
    };
    let on = Links::new(vec![decl("a", &[], &[])], vec![]);
    let with_c_off = Links::new(vec![decl("a", &[], &[])], vec!["c".into()]);
    assert_eq!(with_c_off.off(), ["c"]);
    let c = w.group("c");
    // Not known to be off: a group the login could become.
    let e = w.open(&["a"], &on).unwrap_err();
    assert!(e.contains(&format!("is a member of {c}")), "{e}");
    w.open(&["a"], &with_c_off).unwrap();
    // The off module's group reaches its own schema only.
    w.admin()
        .batch_execute(&format!(
            "CREATE TABLE mod_a.t (id int); GRANT USAGE ON SCHEMA mod_a TO \"{c}\"; GRANT SELECT ON mod_a.t TO \"{c}\";"
        ))
        .unwrap();
    let e = w.open(&["a"], &with_c_off).unwrap_err();
    assert!(
        e.contains(&format!("the role {c} has privileges on mod_a.t")),
        "{e}"
    );
    w.admin()
        .batch_execute(&format!(
            "REVOKE ALL ON mod_a.t FROM \"{c}\"; REVOKE ALL ON SCHEMA mod_a FROM \"{c}\";"
        ))
        .unwrap();
    w.open(&["a"], &with_c_off).unwrap();
    // A group of a module that is not in the build.
    let gone = w.group("gone");
    w.groups.push(gone.clone());
    w.admin()
        .batch_execute(&format!(
            "CREATE ROLE \"{gone}\" NOLOGIN; GRANT \"{gone}\" TO \"{}\" WITH INHERIT FALSE, SET TRUE",
            w.login
        ))
        .unwrap();
    let e = w.open(&["a"], &with_c_off).unwrap_err();
    assert!(e.contains(&format!("is a member of {gone}")), "{e}");
    assert!(!e.contains(&format!("is a member of {c}")), "{e}");
}

// ---- what opening the pool costs (D108) --------------------------------------------------------

/// Four modules, each with a table and two exported views, and the imports between them: `b`
/// reads two views of `a`, `c` four, `d` six. Provisioned and made, so that the pool opens.
fn four_that_read_each_other(w: &World) -> (Vec<String>, Links) {
    let ids = w.ids(&["a", "b", "c", "d"]);
    let mut admin = w.admin();
    for m in ["a", "b", "c", "d"] {
        admin
            .batch_execute(&format!(
                "CREATE TABLE mod_{m}.t (id int PRIMARY KEY, v text);
                 CREATE VIEW mod_{m}._v1_x AS SELECT id FROM mod_{m}.t;
                 CREATE VIEW mod_{m}._v1_y AS SELECT id, v FROM mod_{m}.t;"
            ))
            .unwrap();
    }
    let both = [SqlExport::new("x", 1), SqlExport::new("y", 1)];
    let from = |m: &'static str| [SqlImport::new(m, "x", 1), SqlImport::new(m, "y", 1)];
    let links = Links::new(
        vec![
            decl("a", &both, &[]),
            decl("b", &both, &from("a")),
            decl("c", &both, &[from("a"), from("b")].concat()),
            decl("d", &both, &[from("a"), from("b"), from("c")].concat()),
        ],
        vec![],
    );
    provision_linked(w.db().url(), &w.login, &ids, Some(&links)).unwrap();
    (ids, links)
}

#[test]
fn opening_the_pool_is_one_round_trip_for_each_statement_and_none_for_each_import() {
    let Some(w) = World::new(&["a", "b", "c", "d"]) else {
        return;
    };
    let (_, links) = four_that_read_each_other(&w);
    // Through a proxy that counts how often the client waits for the server over statements (a
    // Sync or a simple Query it waits for: the Close and Sync of a dropped statement is not
    // waited for and is not counted), and which statements it prepares under a name (each of
    // those is a wait of its own before the statement runs).
    let (_, upstream) = crate::start_tests::through(&w.login_url, "x");
    let watch = crate::start_tests::watch(upstream);
    let (url, _) = crate::start_tests::through(&w.login_url, &watch.addr);
    let modules: Vec<(String, SqlSession)> = ["a", "b", "c", "d"]
        .iter()
        .map(|m| (m.to_string(), SqlSession::new()))
        .collect();
    let pool = ModuleSqlPool::open_linked(&ModuleSqlConfig::new(&url), &modules, &links).unwrap();
    let (waits, named) = (watch.waits(), watch.named());
    eprintln!(
        "opening a pool of four modules: {waits} waits for the server over statements ({} Sync and Query messages, {} waits of making the connection), {} statements prepared under a name",
        watch.messages(),
        watch.handshake(),
        named.len()
    );
    assert!(
        named.is_empty(),
        "the checks of the pool prepare no statement under a name: {named:#?}"
    );
    // The waits of the open: the principals (the login role and the four groups: a handful of
    // statements each), the modules (their usage, their session, their exports) and nothing for
    // an import of its own: twelve imports and eight exports are checked in the same number of
    // statements as one of each per module. The open takes 67 waits on this world (PostgreSQL
    // 18, measured with the counter of `start_tests`: a Sync or a simple Query the client waits
    // for, not the Close and Sync of a dropped statement; the three waits of making the
    // connection are counted apart). Before the change it took 192 (284 Sync and Query messages,
    // 92 of which were the Close and Sync of a statement prepared under a name, which nobody
    // waits for). The bound is over statements (the connection's own three waits are counted
    // apart: 195 in all before the change, 70 after). It is three above 67, so that each of
    // these goes over it: one more statement for each of the eight exports (75), one for each of
    // the twelve imports (79), or each statement prepared before it runs (the check above, and
    // 192 over statements before the change).
    assert!(
        waits <= 70,
        "opening a pool of four modules waited {waits} times for the server"
    );
    // And the pool that was opened through the proxy works.
    assert_eq!(
        pool.handle("d")
            .unwrap()
            .query("SELECT count(*)::int FROM mod_a._v1_x", &[])
            .unwrap()
            .len(),
        1
    );
}
