//! D99 Decision 18 (S5): the steps of a module and the view of its own typed model. The lint reads
//! `{schema}._own_<model>` as a read, and only a declared one; the migrator makes the view and the
//! grants before the module's steps run; a step that names a column the module did not declare
//! fails when it runs. The tests that need a server run on the one `OBOP_TEST_POSTGRES_URL` names
//! (PostgreSQL 18 in CI) and skip without it.

use crate::Migrator;
use crate::modsteps::{ModuleMigration, ModuleSteps};
use crate::sqllint::{SELF_SCHEMA, SqlKind, lint_linked};
use crate::tests::ring;
use obop_storage::modlink::{LinkDecl, Links};
use obop_storage::modread::SqlRead;
use obop_storage::modsql::{ModuleSqlConfig, ModuleSqlPool, SqlSession, group_role_of, provision};
use obop_storage::testing::TestDb;
use obop_storage::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
use obop_storage::{Backend, SwapOptions};
use serde_json::json;
use std::sync::Arc;

fn reads() -> Links {
    Links::new(
        vec![LinkDecl {
            module: "alpha".into(),
            exports: Vec::new(),
            imports: Vec::new(),
            reads: vec![SqlRead::new("alpha_item", &["id", "name"])],
        }],
        vec![],
    )
}

/// What `Build` hands the steps of a module that declared the read.
fn own() -> Vec<(String, String)> {
    vec![(SELF_SCHEMA.to_string(), "_own_alpha_item".to_string())]
}

fn lint(sql: &str) -> Result<(), String> {
    lint_linked("alpha", &own(), sql, SqlKind::Sql)
        .map(|_| ())
        .map_err(|p| {
            p.iter()
                .map(|x| format!("[{}] {}", x.rule, x.message))
                .collect::<Vec<_>>()
                .join(" | ")
        })
}

// ---- the lint (no server) ---------------------------------------------------------------------

#[test]
fn a_step_may_read_the_view_of_its_own_model_in_every_form_of_a_read() {
    for (what, sql) in [
        (
            "a view over it",
            "CREATE VIEW {schema}.v AS SELECT id, name FROM {schema}._own_alpha_item;",
        ),
        (
            "a view with a security_invoker option",
            "CREATE VIEW {schema}.v WITH (security_invoker = true) AS SELECT id FROM {schema}._own_alpha_item;",
        ),
        (
            "a join with a table of the module",
            "CREATE VIEW {schema}.v AS SELECT t.id, i.name FROM {schema}.t t JOIN {schema}._own_alpha_item i ON i.id = t.id;",
        ),
        (
            "a backfill from it",
            "INSERT INTO {schema}.t (id) SELECT id FROM {schema}._own_alpha_item;",
        ),
        (
            "a delete using it",
            "DELETE FROM {schema}.t USING {schema}._own_alpha_item i WHERE i.id = {schema}.t.id;",
        ),
        (
            "a function body",
            "CREATE FUNCTION {schema}.f() RETURNS bigint LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN RETURN (SELECT count(*) FROM {schema}._own_alpha_item); END $$;",
        ),
        (
            "a materialized view",
            "CREATE MATERIALIZED VIEW {schema}.m AS SELECT id FROM {schema}._own_alpha_item;",
        ),
    ] {
        assert_eq!(lint(sql), Ok(()), "{what}");
    }
}

#[test]
fn a_step_may_not_write_make_change_or_name_the_view_of_a_model_in_any_other_way() {
    for (what, sql) in [
        (
            "an insert",
            "INSERT INTO {schema}._own_alpha_item (id) VALUES ('x');",
        ),
        (
            "an update",
            "UPDATE {schema}._own_alpha_item SET name = 'x';",
        ),
        ("a delete", "DELETE FROM {schema}._own_alpha_item;"),
        ("a truncate", "TRUNCATE {schema}._own_alpha_item;"),
        ("a drop", "DROP VIEW {schema}._own_alpha_item;"),
        (
            "an alter",
            "ALTER VIEW {schema}._own_alpha_item RENAME TO x;",
        ),
        (
            "a comment",
            "COMMENT ON VIEW {schema}._own_alpha_item IS 'x';",
        ),
        (
            "a create of it",
            "CREATE VIEW {schema}._own_alpha_item AS SELECT 1 AS id;",
        ),
        (
            "a trigger on it",
            "CREATE TRIGGER t AFTER INSERT ON {schema}._own_alpha_item FOR EACH ROW EXECUTE FUNCTION {schema}.f();",
        ),
        (
            "an index on it",
            "CREATE INDEX i ON {schema}._own_alpha_item (id);",
        ),
        (
            "a foreign key to it",
            "CREATE TABLE {schema}.t (id text REFERENCES {schema}._own_alpha_item (id));",
        ),
        (
            "a copy of its shape",
            "CREATE TABLE {schema}.t (LIKE {schema}._own_alpha_item);",
        ),
    ] {
        let e = lint(sql).expect_err(what);
        assert!(
            e.contains("[import-write]") && e.contains("obop's read view of a typed model"),
            "{what}: {e}"
        );
    }
}

#[test]
fn a_view_of_a_model_that_was_not_declared_is_refused_and_so_is_the_table_of_obop() {
    // Another model's view, with the prefix that is reserved for obop's views.
    let e = lint("CREATE VIEW {schema}.v AS SELECT id FROM {schema}._own_other;").unwrap_err();
    assert!(
        e.contains("[outside-schema]")
            && e.contains("is not a declared read of this module")
            && e.contains("NativeModule::sql_reads"),
        "{e}"
    );
    // Without the declaration (no entry), the declared model's view is refused too.
    let r = lint_linked(
        "alpha",
        &[],
        "CREATE VIEW {schema}.v AS SELECT id FROM {schema}._own_alpha_item;",
        SqlKind::Sql,
    );
    assert!(r.is_err());
    // The table itself is outside the module's schema, whatever its name.
    for sql in [
        "CREATE VIEW {schema}.v AS SELECT id FROM public.alpha_item;",
        "CREATE VIEW {schema}.v AS SELECT id FROM alpha_item_schema.alpha_item;",
    ] {
        let e = lint(sql).unwrap_err();
        assert!(e.contains("[outside-schema]"), "{sql}: {e}");
    }
    // A column is not read by the lint: a column that was not declared passes it and fails when
    // the step runs (see the test on a server below).
    assert_eq!(
        lint("CREATE VIEW {schema}.v AS SELECT email FROM {schema}._own_alpha_item;"),
        Ok(())
    );
}

// ---- a server ---------------------------------------------------------------------------------

struct World {
    db: Option<TestDb>,
    login: String,
    login_url: String,
    group: String,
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
        let ids = vec!["alpha".to_string()];
        let group = group_role_of(&login, "alpha").unwrap();
        provision(db.url(), &login, &ids).unwrap();
        let backend = obop_storage::open(db.url()).unwrap();
        Some(World {
            db: Some(db),
            login,
            login_url,
            group,
            backend,
        })
    }

    fn db(&self) -> &TestDb {
        self.db.as_ref().unwrap()
    }

    /// The model `alpha_item` of the module `alpha`, in its table, with two rows.
    fn typed(&self) {
        let spec = TypedSpec::new(
            "alpha_item",
            IdType::Text,
            IdDefault::None,
            ["name", "email"]
                .iter()
                .map(|n| TypedField::new(n, PgType::Text))
                .collect(),
            vec![],
        )
        .unwrap();
        self.backend.layout_set(&spec, "alpha").unwrap();
        if let Err(e) = self
            .backend
            .layout_apply("alpha_item", &SwapOptions::default())
        {
            assert!(e.contains("in its own table already"), "{e}");
        }
        for (id, name) in [("1", "ann"), ("2", "bo")] {
            let rec = json!({"name": name, "email": format!("{name}@example.test")});
            self.backend
                .insert("alpha_item", id, rec.as_object().unwrap())
                .unwrap();
        }
    }

    fn migrator(&self, steps: &[ModuleMigration]) -> Migrator {
        let links = reads();
        let alpha = ModuleSteps::new_linked("alpha", steps, &own()).unwrap();
        Migrator::with_steps(self.backend.clone(), ring(), Vec::new())
            .with_module_steps(vec![alpha])
            .with_module_links(links)
            .with_module_login(Some(self.login.clone()))
            .by("test")
    }

    fn pool(&self) -> Result<ModuleSqlPool, String> {
        ModuleSqlPool::open_linked(
            &ModuleSqlConfig::new(&self.login_url),
            &[("alpha".to_string(), SqlSession::new())],
            &reads(),
        )
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let admin = self.db.as_ref().map(|d| d.admin_url().to_string());
        self.db.take();
        if let Some(url) = admin
            && let Ok(mut c) = postgres::Client::connect(&url, postgres::NoTls)
        {
            let _ = c.batch_execute(&format!("DROP ROLE IF EXISTS \"{}\"", self.group));
        }
    }
}

const STEP_1: &str = "
CREATE TABLE {schema}.tag (item text PRIMARY KEY, tag text NOT NULL);
CREATE VIEW {schema}.report AS SELECT i.id, i.name, t.tag FROM {schema}._own_alpha_item i LEFT JOIN {schema}.tag t ON t.item = i.id;
CREATE FUNCTION {schema}.names() RETURNS bigint LANGUAGE sql STABLE SET search_path = {schema}, pg_temp
AS $$ SELECT count(name) FROM {schema}._own_alpha_item $$;
INSERT INTO {schema}.tag SELECT id, 'seed' FROM {schema}._own_alpha_item;
";

#[test]
fn a_step_with_a_view_a_function_and_a_backfill_over_the_typed_table_runs() {
    let Some(w) = World::new() else { return };
    w.typed();
    let m = w.migrator(&[ModuleMigration::sql("alpha 1", STEP_1)]);
    // The step needs the view to be there when it runs: the migrator makes it before any step.
    let r = m.run(false).unwrap();
    assert_eq!(r.module_applied.len(), 1, "{:?}", r.module_applied);
    let said = r.module_links.join("\n");
    assert!(said.contains("_own_alpha_item"), "{said}");
    // The module's role reads what the step made, and the table of its model by the view only
    // for the columns declared.
    let pool = w.pool().unwrap();
    let h = pool.handle("alpha").unwrap();
    let rows = h
        .query("SELECT name, tag FROM report ORDER BY id", &[])
        .unwrap();
    let got: Vec<(String, Option<String>)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    assert_eq!(
        got,
        [
            ("ann".to_string(), Some("seed".to_string())),
            ("bo".to_string(), Some("seed".to_string()))
        ]
    );
    let n: i64 = h.query("SELECT names()", &[]).unwrap()[0].get(0);
    assert_eq!(n, 2);
    // The report is a view the owner made: it runs with the owner's rights, over a view that has
    // the declared columns only, so there is no column of the table that it could show.
    let e = h.query("SELECT email FROM report", &[]).unwrap_err();
    assert!(e.contains("SQLSTATE 42703"), "{e}");
    // A run again changes nothing.
    let again = m.run(false).unwrap();
    assert!(
        again.module_applied.is_empty() && again.module_links.is_empty(),
        "{again:?}"
    );
}

#[test]
fn a_step_that_reads_an_undeclared_column_passes_the_lint_and_fails_when_it_runs_and_keeps_nothing()
{
    let Some(w) = World::new() else { return };
    w.typed();
    let bad = ModuleMigration::sql(
        "alpha reads email",
        "CREATE TABLE {schema}.t (id int);\nCREATE VIEW {schema}.leak AS SELECT email FROM {schema}._own_alpha_item;",
    );
    let m = w.migrator(&[bad]);
    assert!(
        m.module_problems().unwrap().is_empty(),
        "the lint does not read columns"
    );
    let e = m.run(false).unwrap_err();
    assert!(
        e.contains("module alpha sql step 0001")
            && e.contains("SQLSTATE 42703")
            && e.contains("nothing of this step was kept"),
        "{e}"
    );
    let n: i64 = w
        .db()
        .connect()
        .query_one("SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'mod_alpha' AND c.relname IN ('t', 'leak')", &[])
        .unwrap()
        .get(0);
    assert_eq!(n, 0);
}

#[test]
fn a_step_over_a_model_that_has_no_table_says_what_to_run() {
    let Some(w) = World::new() else { return };
    // The model holds documents: there is no table, no view and no grant, and the run says so.
    let m = w.migrator(&[ModuleMigration::sql("alpha 1", STEP_1)]);
    let e = m.run(false).unwrap_err();
    assert!(
        e.contains("module alpha sql step 0001")
            && e.contains("the view of a typed model of this module")
            && e.contains("obop storage layout apply MODEL"),
        "{e}"
    );
    // The table is made, and the same run goes through.
    w.typed();
    m.run(false).unwrap();
}

#[test]
fn a_step_that_creates_a_table_of_the_reserved_prefix_is_refused_by_the_lint() {
    let Some(w) = World::new() else { return };
    w.typed();
    // `{schema}._own_alpha_item` as a table of the module's own: the lint refuses the name where
    // it is declared as a read.
    let e = ModuleSteps::new_linked(
        "alpha",
        &[ModuleMigration::sql(
            "alpha 1",
            "CREATE TABLE {schema}._own_alpha_item (id text);",
        )],
        &own(),
    )
    .unwrap_err();
    assert!(e.contains("import-write"), "{e}");
}
