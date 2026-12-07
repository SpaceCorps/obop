//! D99 Decision 17: reads between modules, through the migrator. Two modules, `alpha` and `beta`,
//! that read each other's views (a cycle), the order of their steps, the check that an exporter still
//! provides its view at each step and at the end of a run, and the lint of what a step may name. The
//! tests that need a server run on the one `OBOP_TEST_POSTGRES_URL` names (PostgreSQL 18 in CI) and
//! skip without it.

use crate::modsteps::{ModuleMigration, ModuleSteps};
use crate::sqllint::{SqlKind, lint_linked};
use crate::tests::ring;
use crate::{Migrator, ledger};
use obop_storage::Backend;
use obop_storage::modlink::{LinkDecl, Links, SqlExport, SqlImport};
use obop_storage::modsql::{
    ModuleSqlConfig, ModuleSqlPool, SqlSession, group_role_of, provision, provision_linked,
};
use obop_storage::testing::TestDb;
use std::sync::Arc;

fn decl(module: &str, exports: &[SqlExport], imports: &[SqlImport]) -> LinkDecl {
    LinkDecl {
        module: module.to_string(),
        exports: exports.to_vec(),
        imports: imports.to_vec(),
        reads: Vec::new(),
    }
}

/// Alpha exports `rows` and `extra` and imports beta's `notes`; beta exports `notes` and imports
/// alpha's `rows`. Different views, so nothing is circular in the data.
fn cycle() -> Links {
    Links::new(
        vec![
            decl(
                "alpha",
                &[SqlExport::new("rows", 1), SqlExport::new("extra", 1)],
                &[SqlImport::new("beta", "notes", 1)],
            ),
            decl(
                "beta",
                &[SqlExport::new("notes", 1)],
                &[SqlImport::new("alpha", "rows", 1)],
            ),
        ],
        vec![],
    )
}

fn imports_of(links: &Links, module: &str) -> Vec<(String, String)> {
    links.import_names(module)
}

/// Alpha's first step. The function reads beta's view inside a PL/pgSQL body, which PostgreSQL does
/// not look at until it runs: it works whichever module's steps run first.
const ALPHA_1: &str = "
CREATE TABLE {schema}.secret (id int PRIMARY KEY, name text NOT NULL, pay int NOT NULL);
INSERT INTO {schema}.secret VALUES (1, 'x', 100), (2, 'y', 200);
CREATE VIEW {schema}._v1_rows AS SELECT id, name FROM {schema}.secret;
CREATE VIEW {schema}._v1_extra AS SELECT id FROM {schema}.secret;
CREATE FUNCTION {schema}.beta_notes() RETURNS bigint LANGUAGE plpgsql SET search_path = {schema}, pg_temp
AS $$ BEGIN RETURN (SELECT count(*) FROM mod_beta._v1_notes); END $$;
";

/// Beta's first step: a view of its own over alpha's view, which must exist when this runs (alpha
/// is before beta in the build).
const BETA_1: &str = "
CREATE TABLE {schema}.mine (id int PRIMARY KEY, note text NOT NULL);
INSERT INTO {schema}.mine VALUES (1, 'n1');
CREATE VIEW {schema}._v1_notes AS SELECT id, note FROM {schema}.mine;
CREATE VIEW {schema}.joined AS
  SELECT m.id, m.note, r.name FROM {schema}.mine m JOIN mod_alpha._v1_rows r ON r.id = m.id;
";

fn alpha(steps: &[ModuleMigration], links: &Links) -> ModuleSteps {
    ModuleSteps::new_linked("alpha", steps, &imports_of(links, "alpha")).unwrap()
}

fn beta(steps: &[ModuleMigration], links: &Links) -> ModuleSteps {
    ModuleSteps::new_linked("beta", steps, &imports_of(links, "beta")).unwrap()
}

// ---- the lint (no server) ---------------------------------------------------------------------

fn imp() -> Vec<(String, String)> {
    vec![("mod_beta".to_string(), "_v1_notes".to_string())]
}

fn lint(sql: &str) -> Result<(), String> {
    lint_linked("alpha", &imp(), sql, SqlKind::Sql)
        .map(|_| ())
        .map_err(|p| {
            p.iter()
                .map(|x| format!("[{}] {}", x.rule, x.message))
                .collect::<Vec<_>>()
                .join(" | ")
        })
}

#[test]
fn a_step_may_read_a_declared_import_in_every_form_of_a_read() {
    for (what, sql) in [
        (
            "a view over it",
            "CREATE VIEW {schema}.v AS SELECT id FROM mod_beta._v1_notes;",
        ),
        (
            "a join",
            "CREATE VIEW {schema}.v AS SELECT t.id FROM {schema}.t t JOIN mod_beta._v1_notes n ON n.id = t.id;",
        ),
        (
            "a comma list and a column qualified with the view",
            "CREATE VIEW {schema}.v AS SELECT mod_beta._v1_notes.id FROM {schema}.t, mod_beta._v1_notes WHERE mod_beta._v1_notes.id = t.id;",
        ),
        (
            "a join condition on a qualified column",
            "CREATE VIEW {schema}.v AS SELECT t.id FROM {schema}.t t JOIN {schema}.u u ON mod_beta._v1_notes.id = u.id, mod_beta._v1_notes;",
        ),
        (
            "an insert from it",
            "INSERT INTO {schema}.t (id) SELECT id FROM mod_beta._v1_notes;",
        ),
        (
            "an update from it",
            "UPDATE {schema}.t SET n = 1 FROM mod_beta._v1_notes n WHERE n.id = {schema}.t.id;",
        ),
        (
            "a delete using it",
            "DELETE FROM {schema}.t USING mod_beta._v1_notes n WHERE n.id = {schema}.t.id;",
        ),
        (
            "a subquery of a delete",
            "DELETE FROM {schema}.t WHERE id IN (SELECT id FROM mod_beta._v1_notes);",
        ),
        (
            "a function body",
            "CREATE FUNCTION {schema}.f() RETURNS bigint LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN RETURN (SELECT count(*) FROM mod_beta._v1_notes); END $$;",
        ),
        (
            "a trigger function",
            "CREATE FUNCTION {schema}.f() RETURNS trigger LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN IF EXISTS (SELECT 1 FROM mod_beta._v1_notes n WHERE n.id = NEW.id) THEN RETURN NEW; END IF; RETURN NULL; END $$;",
        ),
    ] {
        if let Err(e) = lint(sql) {
            panic!("{what}: {e}");
        }
    }
}

#[test]
fn a_step_may_not_write_or_make_or_change_an_import_or_name_one_it_did_not_declare() {
    for (what, sql, rule) in [
        (
            "an insert into it",
            "INSERT INTO mod_beta._v1_notes (id) VALUES (1);",
            "import-write",
        ),
        (
            "an update of it",
            "UPDATE mod_beta._v1_notes SET note = 'x';",
            "import-write",
        ),
        (
            "a delete from it",
            "DELETE FROM mod_beta._v1_notes;",
            "import-write",
        ),
        (
            "a delete from it inside a WITH",
            "WITH d AS (DELETE FROM mod_beta._v1_notes RETURNING id) INSERT INTO {schema}.t (id) SELECT id FROM d;",
            "import-write",
        ),
        (
            "a drop of it",
            "DROP VIEW mod_beta._v1_notes;",
            "import-write",
        ),
        (
            "a drop of it in a list",
            "DROP TABLE {schema}.t, mod_beta._v1_notes;",
            "import-write",
        ),
        (
            "an alter of it",
            "ALTER TABLE mod_beta._v1_notes ADD COLUMN x int;",
            "import-write",
        ),
        (
            "a trigger on it",
            "CREATE TRIGGER tr AFTER INSERT ON mod_beta._v1_notes FOR EACH ROW EXECUTE FUNCTION {schema}.f();",
            "import-write",
        ),
        (
            "an index on it",
            "CREATE INDEX i ON mod_beta._v1_notes (id);",
            "import-write",
        ),
        (
            "a foreign key to it",
            "CREATE TABLE {schema}.t (id int REFERENCES mod_beta._v1_notes (id));",
            "import-write",
        ),
        (
            "a table like it",
            "CREATE TABLE {schema}.t (LIKE mod_beta._v1_notes);",
            "import-write",
        ),
        (
            "a comment on it",
            "COMMENT ON VIEW mod_beta._v1_notes IS 'x';",
            "import-write",
        ),
        (
            "a view of beta that was not declared",
            "CREATE VIEW {schema}.v AS SELECT id FROM mod_beta._v1_other;",
            "outside-schema",
        ),
        (
            "a table of beta",
            "CREATE VIEW {schema}.v AS SELECT id FROM mod_beta.mine;",
            "outside-schema",
        ),
        (
            "the declared view at another version",
            "CREATE VIEW {schema}.v AS SELECT id FROM mod_beta._v2_notes;",
            "outside-schema",
        ),
        (
            "the declared name in a module that is not beta",
            "CREATE VIEW {schema}.v AS SELECT id FROM mod_gamma._v1_notes;",
            "outside-schema",
        ),
        (
            "public, which an import does not change",
            "CREATE VIEW {schema}.v AS SELECT id FROM public._v1_notes;",
            "outside-schema",
        ),
    ] {
        let e = lint(sql).expect_err(what);
        assert!(e.contains(&format!("[{rule}]")), "{what}: {e}");
    }
    // The message for a view that is not declared says how to declare it.
    let e = lint("CREATE VIEW {schema}.v AS SELECT id FROM mod_beta._v1_other;").unwrap_err();
    assert!(e.contains("sql_imports"), "{e}");
    // Without any declared import the same text is as it always was.
    let p = lint_linked(
        "alpha",
        &[],
        "CREATE VIEW {schema}.v AS SELECT id FROM mod_beta._v1_notes;",
        SqlKind::Sql,
    )
    .unwrap_err();
    assert!(p.iter().all(|x| x.rule == "outside-schema"), "{p:?}");
}

#[test]
fn a_step_that_names_an_import_is_noted_for_the_hint() {
    let links = cycle();
    let s = beta(&[ModuleMigration::sql("beta 1", BETA_1)], &links);
    assert_eq!(s.steps[0].reads, ["mod_alpha._v1_rows"]);
    let a = alpha(&[ModuleMigration::sql("alpha 1", ALPHA_1)], &links);
    assert_eq!(a.steps[0].reads, ["mod_beta._v1_notes"]);
}

// ---- a server ---------------------------------------------------------------------------------

struct World {
    db: Option<TestDb>,
    login: String,
    login_url: String,
    groups: Vec<String>,
    backend: Arc<dyn Backend>,
}

impl World {
    fn new() -> Option<World> {
        let mut db = TestDb::new()?;
        let login_url = db
            .role(
                "modsql",
                "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
            )
            .unwrap();
        let login = db.role_name("modsql");
        let ids = vec!["alpha".to_string(), "beta".to_string()];
        let groups = ids
            .iter()
            .map(|m| group_role_of(&login, m).unwrap())
            .collect();
        provision(db.url(), &login, &ids).unwrap();
        let backend = obop_storage::open(db.url()).unwrap();
        Some(World {
            db: Some(db),
            login,
            login_url,
            groups,
            backend,
        })
    }

    fn db(&self) -> &TestDb {
        self.db.as_ref().unwrap()
    }

    fn admin(&self) -> postgres::Client {
        self.db().connect()
    }

    fn count(&self, sql: &str) -> i64 {
        self.admin().query_one(sql, &[]).unwrap().get(0)
    }

    fn migrator(&self, modules: Vec<ModuleSteps>, links: &Links) -> Migrator {
        Migrator::with_steps(self.backend.clone(), ring(), Vec::new())
            .with_module_steps(modules)
            .with_module_links(links.clone())
            .with_module_login(Some(self.login.clone()))
            .by("test")
    }

    fn pool(&self, links: &Links) -> Result<ModuleSqlPool, String> {
        let modules: Vec<(String, SqlSession)> = ["alpha", "beta"]
            .iter()
            .map(|m| (m.to_string(), SqlSession::new()))
            .collect();
        ModuleSqlPool::open_linked(&ModuleSqlConfig::new(&self.login_url), &modules, links)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let admin = self.db.as_ref().map(|d| d.admin_url().to_string());
        self.db.take();
        if let Some(url) = admin
            && let Ok(mut c) = postgres::Client::connect(&url, postgres::NoTls)
        {
            for g in &self.groups {
                let _ = c.batch_execute(&format!("DROP ROLE IF EXISTS \"{g}\""));
            }
        }
    }
}

fn denied<T: std::fmt::Debug>(r: Result<T, String>, what: &str) {
    match r {
        Ok(v) => panic!("{what} was allowed: {v:?}"),
        Err(e) => assert!(e.contains("SQLSTATE 42501"), "{what}: {e}"),
    }
}

#[test]
fn two_modules_that_read_each_other_migrate_and_each_reads_only_the_views_of_the_other() {
    let Some(w) = World::new() else { return };
    let links = cycle();
    let m = w.migrator(
        vec![
            alpha(&[ModuleMigration::sql("alpha 1", ALPHA_1)], &links),
            beta(&[ModuleMigration::sql("beta 1", BETA_1)], &links),
        ],
        &links,
    );
    // Before the run: the declarations are checked, and nothing is in the database.
    assert!(m.module_problems().unwrap().is_empty());
    let r = m.run(false).unwrap();
    assert_eq!(
        r.module_applied
            .iter()
            .map(|x| (x.0.as_str(), x.1))
            .collect::<Vec<_>>(),
        [("alpha", 1), ("beta", 1)]
    );
    // The run granted each importer its view and nothing else, and says so.
    let said = r.module_links.join("\n");
    assert!(
        said.contains("mod_beta._v1_notes") && said.contains("__alpha"),
        "{said}"
    );
    assert!(
        said.contains("mod_alpha._v1_rows") && said.contains("__beta"),
        "{said}"
    );
    // The pool opens only if every declared export and import is as it must be.
    let pool = w.pool(&links).unwrap();
    let (a, b) = (pool.handle("alpha").unwrap(), pool.handle("beta").unwrap());
    assert_eq!(
        b.query("SELECT name FROM mod_alpha._v1_rows ORDER BY id", &[])
            .unwrap()
            .len(),
        2
    );
    // Alpha's function reads beta's view at run time as alpha's role.
    let n: i64 = a
        .query("SELECT beta_notes()", &[])
        .unwrap()
        .first()
        .unwrap()
        .get(0);
    assert_eq!(n, 1);
    // Beta's own view over alpha's view is readable by beta's role: it runs as the owner, so what
    // it reads is the view's owner's right and the importer's SELECT on the view is all it needs
    // for its own queries.
    assert_eq!(b.query("SELECT name FROM joined", &[]).unwrap().len(), 1);
    // The tables are not readable across, nor the view that was not declared.
    denied(
        b.query("SELECT * FROM mod_alpha.secret", &[]),
        "alpha's table",
    );
    denied(
        b.query("SELECT * FROM mod_alpha._v1_extra", &[]),
        "alpha's view that beta did not import",
    );
    denied(a.query("SELECT * FROM mod_beta.mine", &[]), "beta's table");
    denied(
        b.execute("DELETE FROM mod_alpha._v1_rows", &[]),
        "a write through the view",
    );
    // A run again changes nothing and grants nothing new, and says nothing.
    let again = m.run(false).unwrap();
    assert!(again.module_applied.is_empty());
    assert!(
        again.module_links.is_empty(),
        "the grants were there: nothing changed, nothing to log: {:?}",
        again.module_links
    );
    assert_eq!(
        w.count("SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'mod_alpha' AND c.relname = '_v1_rows' AND c.relkind = 'v'"),
        1
    );
}

#[test]
fn a_step_that_reads_a_view_before_its_module_has_made_it_says_what_to_do_and_keeps_nothing() {
    let Some(w) = World::new() else { return };
    let links = cycle();
    // Alpha first, and its step makes a view over beta's view: beta's steps have not run.
    let early = ModuleMigration::sql(
        "alpha reads early",
        "CREATE TABLE {schema}.t (id int);\nCREATE VIEW {schema}._v1_rows AS SELECT id FROM {schema}.t;\nCREATE VIEW {schema}._v1_extra AS SELECT id FROM {schema}.t;\nCREATE VIEW {schema}.early AS SELECT id FROM mod_beta._v1_notes;",
    );
    let m = w.migrator(
        vec![
            alpha(&[early], &links),
            beta(&[ModuleMigration::sql("beta 1", BETA_1)], &links),
        ],
        &links,
    );
    let e = m.run(false).unwrap_err();
    assert!(e.contains("module alpha sql step 0001"), "{e}");
    assert!(e.contains("mod_beta._v1_notes"), "{e}");
    assert!(
        e.contains("put that module before this one in the build"),
        "the hint: {e}"
    );
    assert!(e.contains("nothing of this step was kept"), "{e}");
    assert_eq!(
        w.count("SELECT count(*) FROM pg_namespace n JOIN pg_class c ON c.relnamespace = n.oid WHERE n.nspname = 'mod_alpha'"),
        0
    );
    // With beta first, the same alpha step runs: the order of the build is the order of the steps.
    let early = ModuleMigration::sql(
        "alpha reads early",
        "CREATE TABLE {schema}.t (id int);\nCREATE VIEW {schema}._v1_rows AS SELECT id FROM {schema}.t;\nCREATE VIEW {schema}._v1_extra AS SELECT id FROM {schema}.t;\nCREATE VIEW {schema}.early AS SELECT id FROM mod_beta._v1_notes;",
    );
    let beta_alone = ModuleMigration::sql(
        "beta 1",
        "CREATE TABLE {schema}.mine (id int PRIMARY KEY, note text NOT NULL);\nCREATE VIEW {schema}._v1_notes AS SELECT id, note FROM {schema}.mine;",
    );
    let m = w.migrator(
        vec![beta(&[beta_alone], &links), alpha(&[early], &links)],
        &links,
    );
    let r = m.run(false).unwrap();
    assert_eq!(
        r.module_applied
            .iter()
            .map(|x| x.0.as_str())
            .collect::<Vec<_>>(),
        ["beta", "alpha"]
    );
    w.pool(&links).unwrap();
}

#[test]
fn a_step_may_not_take_an_export_away_and_the_last_step_may_not_leave_one_out() {
    let Some(w) = World::new() else { return };
    let links = cycle();
    let drop_extra = ModuleMigration::sql("drop the extra view", "DROP VIEW {schema}._v1_extra;");
    let m = w.migrator(
        vec![
            alpha(
                &[ModuleMigration::sql("alpha 1", ALPHA_1), drop_extra],
                &links,
            ),
            beta(&[ModuleMigration::sql("beta 1", BETA_1)], &links),
        ],
        &links,
    );
    let e = m.run(false).unwrap_err();
    assert!(e.contains("module alpha sql step 0002"), "{e}");
    assert!(
        e.contains("no longer provides its export _v1_extra") && e.contains("the step removed it"),
        "{e}"
    );
    // Step 2 was not kept; the module stays at step 1 and the view is there.
    assert_eq!(m.module_stored("alpha").unwrap(), 1);
    assert_eq!(
        w.count("SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'mod_alpha' AND c.relname = '_v1_extra'"),
        1
    );
    // A module that declares an export and has no step that makes it: its last step is refused.
    let w2 = World::new().unwrap();
    let ghost = Links::new(
        vec![decl("alpha", &[SqlExport::new("ghost", 1)], &[])],
        vec![],
    );
    let m = w2.migrator(
        vec![alpha(
            &[ModuleMigration::sql(
                "a table",
                "CREATE TABLE {schema}.t (id int);",
            )],
            &ghost,
        )],
        &ghost,
    );
    let e = m.run(false).unwrap_err();
    assert!(
        e.contains("no longer provides its export _v1_ghost")
            && e.contains("no step has made the view"),
        "{e}"
    );
    assert_eq!(m.module_stored("alpha").unwrap(), 0);
}

#[test]
fn a_step_that_drops_an_export_with_cascade_does_not_take_the_importers_views_with_it() {
    let Some(w) = World::new() else { return };
    let links = cycle();
    let alpha_1 = ModuleMigration::sql("alpha 1", ALPHA_1);
    let beta_1 = ModuleMigration::sql("beta 1", BETA_1);
    w.migrator(
        vec![alpha(&[alpha_1], &links), beta(&[beta_1], &links)],
        &links,
    )
    .run(false)
    .unwrap();
    let joined = "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'mod_beta' AND c.relname = 'joined'";
    assert_eq!(w.count(joined), 1);
    // Release 2 of alpha makes the export again with DROP ... CASCADE, which would drop beta's
    // view over it: the step is refused, and beta keeps its view.
    let remake = ModuleMigration::sql(
        "remake rows",
        "DROP VIEW {schema}._v1_rows CASCADE;
CREATE VIEW {schema}._v1_rows AS SELECT id, name FROM {schema}.secret;",
    );
    let m = w.migrator(
        vec![alpha(&[alpha_1, remake], &links), beta(&[beta_1], &links)],
        &links,
    );
    let e = m.run(false).unwrap_err();
    assert!(e.contains("module alpha sql step 0002"), "{e}");
    assert!(
        e.contains("the step dropped mod_beta.joined of another module"),
        "{e}"
    );
    assert_eq!(m.module_stored("alpha").unwrap(), 1);
    assert_eq!(w.count(joined), 1, "the importer's view is still there");
    // The same step without CASCADE is refused by PostgreSQL itself.
    let plain = ModuleMigration::sql(
        "remake rows plain",
        "DROP VIEW {schema}._v1_rows;
CREATE VIEW {schema}._v1_rows AS SELECT id, name FROM {schema}.secret;",
    );
    let m = w.migrator(
        vec![alpha(&[alpha_1, plain], &links), beta(&[beta_1], &links)],
        &links,
    );
    let e = m.run(false).unwrap_err();
    assert!(e.contains("depend"), "{e}");
    assert_eq!(w.count(joined), 1);
}

#[test]
fn a_declaration_that_does_not_hold_stops_a_run_before_it_writes_anything() {
    let Some(w) = World::new() else { return };
    let bad = Links::new(
        vec![
            decl("alpha", &[], &[SqlImport::new("beta", "notes", 2)]),
            decl("beta", &[SqlExport::new("notes", 1)], &[]),
        ],
        vec![],
    );
    let m = w.migrator(
        vec![alpha(
            &[ModuleMigration::sql(
                "alpha 1",
                "CREATE TABLE {schema}.t (id int);",
            )],
            &bad,
        )],
        &bad,
    );
    let e = m.run(false).unwrap_err();
    assert!(
        e.contains(
            "module alpha: imports mod_beta._v2_notes, but module beta does not export _v2_notes"
        ) && e.contains("(no step was run)"),
        "{e}"
    );
    assert_eq!(m.module_stored("alpha").unwrap(), 0);
    assert!(ledger::read_all(&*w.backend).unwrap().is_empty());
}

#[test]
fn an_export_that_the_exporter_retires_while_an_importer_declares_it_is_refused_at_start() {
    let Some(w) = World::new() else { return };
    let links = cycle();
    let m = w.migrator(
        vec![
            alpha(&[ModuleMigration::sql("alpha 1", ALPHA_1)], &links),
            beta(&[ModuleMigration::sql("beta 1", BETA_1)], &links),
        ],
        &links,
    );
    m.run(false).unwrap();
    // The next release of alpha no longer exports `rows`, and beta still imports it.
    let retired = Links::new(
        vec![
            decl("alpha", &[SqlExport::new("extra", 1)], &[]),
            decl(
                "beta",
                &[SqlExport::new("notes", 1)],
                &[SqlImport::new("alpha", "rows", 1)],
            ),
        ],
        vec![],
    );
    let e = w.pool(&retired).unwrap_err();
    assert!(
        e.contains(
            "module beta: imports mod_alpha._v1_rows, but module alpha does not export _v1_rows"
        ),
        "{e}"
    );
    // When beta has dropped the import as well, the provision takes the grant and the use of the
    // schema back, and the pool opens.
    let both = Links::new(
        vec![
            decl("alpha", &[SqlExport::new("extra", 1)], &[]),
            decl("beta", &[SqlExport::new("notes", 1)], &[]),
        ],
        vec![],
    );
    let ids = vec!["alpha".to_string(), "beta".to_string()];
    assert!(w.pool(&both).is_err(), "the old grant is still there");
    let lines = provision_linked(w.db().url(), &w.login, &ids, Some(&both)).unwrap();
    assert!(lines.iter().any(|l| l.contains("revoked")), "{lines:?}");
    w.pool(&both).unwrap();
}

#[test]
fn an_up_to_date_database_gets_the_grants_the_declarations_say_and_loses_the_ones_they_no_longer_say()
 {
    let Some(w) = World::new() else { return };
    // Release 1: alpha exports `rows`, nothing is imported.
    let one = Links::new(
        vec![
            decl("alpha", &[SqlExport::new("rows", 1)], &[]),
            decl("beta", &[], &[]),
        ],
        vec![],
    );
    let alpha_1 = ModuleMigration::sql(
        "alpha 1",
        "CREATE TABLE {schema}.secret (id int PRIMARY KEY, name text);\nCREATE VIEW {schema}._v1_rows AS SELECT id, name FROM {schema}.secret;",
    );
    let beta_1 = ModuleMigration::sql("beta 1", "CREATE TABLE {schema}.mine (id int);");
    let m1 = w.migrator(vec![alpha(&[alpha_1], &one), beta(&[beta_1], &one)], &one);
    m1.run(false).unwrap();
    // Release 2: beta imports `rows`. No step is pending in either module: the run is only the
    // grant, and it is made.
    let two = Links::new(
        vec![
            decl("alpha", &[SqlExport::new("rows", 1)], &[]),
            decl("beta", &[], &[SqlImport::new("alpha", "rows", 1)]),
        ],
        vec![],
    );
    let m2 = w.migrator(vec![alpha(&[alpha_1], &two), beta(&[beta_1], &two)], &two);
    assert!(w.pool(&two).is_err(), "not granted yet");
    let lines = m2.sync_module_links().unwrap();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("select on mod_alpha._v1_rows")),
        "{lines:?}"
    );
    let pool = w.pool(&two).unwrap();
    assert!(
        pool.handle("beta")
            .unwrap()
            .query("SELECT id FROM mod_alpha._v1_rows", &[])
            .unwrap()
            .is_empty()
    );
    // The same again: nothing changes, and nothing is reported (so nothing is logged).
    let again = m2.sync_module_links().unwrap();
    assert!(
        again.is_empty(),
        "a grant that was there is not a change: {again:?}"
    );
    // Release 3 drops the import: the grant goes, and the use of the schema with it.
    let gone = m1.sync_module_links().unwrap();
    assert!(
        gone.iter()
            .any(|l| l.starts_with("revoked mod_alpha._v1_rows from"))
            && gone
                .iter()
                .any(|l| l.contains("revoked usage of mod_alpha")),
        "{gone:?}"
    );
    denied(
        w.pool(&one)
            .unwrap()
            .handle("beta")
            .unwrap()
            .query("SELECT id FROM mod_alpha._v1_rows", &[]),
        "the import taken out",
    );
    // A build that declares an import its exporter does not offer is refused before anything.
    let bad = Links::new(
        vec![
            decl("alpha", &[], &[]),
            decl("beta", &[], &[SqlImport::new("alpha", "rows", 1)]),
        ],
        vec![],
    );
    let m3 = w.migrator(vec![alpha(&[alpha_1], &bad), beta(&[beta_1], &bad)], &bad);
    let e = m3.sync_module_links().unwrap_err();
    assert!(e.contains("does not export _v1_rows"), "{e}");
}

/// The copy a rehearsal starts from: its records say which step each module is at, and it holds
/// no module tables (a rehearsal restores the records of a backup only).
fn at_step(w: &World, module: &str, version: u32) {
    let mut f = obop_storage::Fields::new();
    f.insert("version".into(), serde_json::Value::from(version));
    w.backend
        .apply(&[obop_storage::Op::Put {
            model: crate::META_MODEL.into(),
            id: format!("sql-{module}"),
            fields: f,
        }])
        .unwrap();
}

/// I-02 of the module SQL lifecycle. A rehearsal makes the schema of every module before any step
/// runs, and drops what an earlier rehearsal left only once: the steps that the copy says have run
/// are replayed for every module, in the order of the build, also for a module that has no step to
/// run, and the steps of one module do not take away what an earlier module made. Before the fix
/// the schemas were dropped once per module with pending steps, so beta's step, which makes a
/// view over alpha's export when it runs, found no `mod_alpha`, and only the last module was
/// proved.
#[test]
fn a_rehearsal_keeps_every_modules_schema_so_a_step_may_read_an_export_made_by_an_earlier_module() {
    let Some(w) = World::new() else { return };
    let links = cycle();
    let opts = crate::RunOptions {
        window: true,
        rehearsal: true,
        ..crate::RunOptions::default()
    };
    let alpha_2 = ModuleMigration::sql(
        "alpha 2",
        "ALTER TABLE {schema}.secret ADD COLUMN since date;",
    )
    .tables(&["secret"]);
    // Alpha has run its first step and has nothing left; beta is new.
    at_step(&w, "alpha", 1);
    let m = w.migrator(
        vec![
            alpha(&[ModuleMigration::sql("alpha 1", ALPHA_1)], &links),
            beta(&[ModuleMigration::sql("beta 1", BETA_1)], &links),
        ],
        &links,
    );
    let r = m.run_with(&opts).unwrap();
    assert_eq!(
        r.module_applied
            .iter()
            .map(|x| (x.0.as_str(), x.1))
            .collect::<Vec<_>>(),
        [("beta", 1)]
    );
    assert_eq!(w.count("SELECT count(*) FROM mod_beta.joined"), 1);
    assert_eq!(w.count("SELECT count(*) FROM mod_alpha.secret"), 2);
    m.drop_rehearsal_schemas().unwrap();
    assert_eq!(
        w.count("SELECT count(*) FROM pg_namespace WHERE nspname IN ('mod_alpha', 'mod_beta')"),
        0,
        "nothing of the modules is left"
    );
    // Alpha has a step to run as well: both modules are proved, in the order of the build, and
    // beta's step still finds alpha's export.
    w.backend.import(true, &mut || Ok(None)).unwrap();
    at_step(&w, "alpha", 1);
    let m = w.migrator(
        vec![
            alpha(
                &[ModuleMigration::sql("alpha 1", ALPHA_1), alpha_2.clone()],
                &links,
            ),
            beta(&[ModuleMigration::sql("beta 1", BETA_1)], &links),
        ],
        &links,
    );
    let r = m.run_with(&opts).unwrap();
    assert_eq!(
        r.module_applied
            .iter()
            .map(|x| (x.0.as_str(), x.1))
            .collect::<Vec<_>>(),
        [("alpha", 2), ("beta", 1)]
    );
    assert_eq!(
        w.count("SELECT count(*) FROM information_schema.columns WHERE table_schema = 'mod_alpha' AND table_name = 'secret' AND column_name = 'since'"),
        1,
        "alpha's step 2 is still there after beta's step ran"
    );
    assert_eq!(w.count("SELECT count(*) FROM mod_beta.joined"), 1);
    m.drop_rehearsal_schemas().unwrap();
}
