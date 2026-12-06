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
    /// The URL of the owner role (the one that runs the steps and owns the typed table).
    door: String,
    login: String,
    login_url: String,
    group: String,
    backend: Arc<dyn Backend>,
}

impl World {
    fn new() -> Option<World> {
        Self::make(false)
    }

    /// A world whose owner role (the role that runs the steps and owns the typed table) is not a
    /// superuser, as on a managed server: needed wherever a test asks what a step may do, since a
    /// superuser may do everything.
    fn new_owned() -> Option<World> {
        Self::make(true)
    }

    fn make(owned: bool) -> Option<World> {
        let mut db = TestDb::new()?;
        let door = if owned {
            let url = db.role("owner", "NOSUPERUSER CREATEROLE CREATEDB").unwrap();
            db.connect()
                .batch_execute(&format!(
                    "GRANT CREATE ON DATABASE {n} TO {o}; GRANT ALL ON SCHEMA public TO {o}",
                    n = db.name(),
                    o = db.role_name("owner")
                ))
                .unwrap();
            url
        } else {
            db.url().to_string()
        };
        let login_url = db
            .role(
                "modsql",
                "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
            )
            .unwrap();
        let login = db.role_name("modsql");
        let ids = vec!["alpha".to_string()];
        let group = group_role_of(&login, "alpha").unwrap();
        provision(&door, &login, &ids).unwrap();
        let backend = obop_storage::open(&door).unwrap();
        Some(World {
            db: Some(db),
            door,
            login,
            login_url,
            group,
            backend,
        })
    }

    fn db(&self) -> &TestDb {
        self.db.as_ref().unwrap()
    }

    /// The two rows of `typed()` again, after a test emptied the table.
    fn refill(&self) {
        self.db()
            .connect()
            .batch_execute("DELETE FROM public.alpha_item")
            .unwrap();
        for (id, name) in [("1", "ann"), ("2", "bo")] {
            let rec = json!({"name": name, "email": format!("{name}@example.test")});
            self.backend
                .insert("alpha_item", id, rec.as_object().unwrap())
                .unwrap();
        }
    }

    /// A connection as the owner role.
    fn owner(&self) -> postgres::Client {
        postgres::Client::connect(&self.door, postgres::NoTls).unwrap()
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

// ---- every way of naming the view (the review of Decision 18, finding 1) ---------------------

fn rules_of(sql: &str) -> Result<(), Vec<String>> {
    lint_linked("alpha", &own(), sql, SqlKind::Sql)
        .map(|_| ())
        .map_err(|p| {
            p.iter()
                .map(|x| format!("[{}] {}", x.rule, x.message))
                .collect()
        })
}

/// The forms of a read, each a statement that PostgreSQL accepts (they run on a server in
/// `every_form_of_a_read_that_the_lint_passes_runs_on_the_server`).
const READS: &[(&str, &str)] = &[
    (
        "qualified",
        "CREATE VIEW {schema}.r1 AS SELECT id FROM {schema}._own_alpha_item;",
    ),
    (
        "unqualified",
        "CREATE VIEW {schema}.r2 AS SELECT id FROM _own_alpha_item;",
    ),
    (
        "quoted",
        "CREATE VIEW {schema}.r3 AS SELECT id FROM \"_own_alpha_item\";",
    ),
    (
        "schema and quoted",
        "CREATE VIEW {schema}.r4 AS SELECT id FROM {schema}.\"_own_alpha_item\";",
    ),
    (
        "upper case, unquoted",
        "CREATE VIEW {schema}.r5 AS SELECT id FROM _OWN_Alpha_Item;",
    ),
    (
        "alias with AS",
        "CREATE VIEW {schema}.r6 AS SELECT i.id FROM _own_alpha_item AS i;",
    ),
    (
        "alias without AS",
        "CREATE VIEW {schema}.r7 AS SELECT i.id FROM _own_alpha_item i;",
    ),
    (
        "ONLY",
        "CREATE VIEW {schema}.r8 AS SELECT id FROM ONLY _own_alpha_item;",
    ),
    (
        "a column of it, qualified by its name",
        "CREATE VIEW {schema}.r9 AS SELECT _own_alpha_item.id FROM _own_alpha_item;",
    ),
    (
        "a column of it, qualified by schema and name",
        "CREATE VIEW {schema}.r10 AS SELECT {schema}._own_alpha_item.id FROM {schema}._own_alpha_item;",
    ),
    (
        "a join",
        "CREATE VIEW {schema}.r11 AS SELECT t.item, i.name FROM {schema}.tag t JOIN _own_alpha_item i ON i.id = t.item;",
    ),
    (
        "a join with the view first",
        "CREATE VIEW {schema}.r12 AS SELECT i.id FROM _own_alpha_item i JOIN {schema}.tag t ON t.item = i.id;",
    ),
    (
        "a join using",
        "CREATE VIEW {schema}.r13 AS SELECT id FROM {schema}.t JOIN _own_alpha_item USING (id);",
    ),
    (
        "a list of tables",
        "CREATE VIEW {schema}.r14 AS SELECT i.id FROM {schema}.tag t, _own_alpha_item i WHERE t.item = i.id;",
    ),
    (
        "a list of tables after a join with a condition",
        "CREATE VIEW {schema}.r15 AS SELECT i.id FROM {schema}.tag a JOIN {schema}.tag b ON a.item = b.item, _own_alpha_item i;",
    ),
    (
        "a subquery",
        "CREATE VIEW {schema}.r16 AS SELECT item FROM {schema}.tag WHERE item IN (SELECT id FROM _own_alpha_item);",
    ),
    (
        "exists",
        "CREATE VIEW {schema}.r17 AS SELECT item FROM {schema}.tag t WHERE EXISTS (SELECT 1 FROM {schema}._own_alpha_item i WHERE i.id = t.item);",
    ),
    (
        "a brackets join",
        "CREATE VIEW {schema}.r18 AS SELECT i.id FROM {schema}.tag t JOIN (_own_alpha_item i JOIN {schema}.tag u ON u.item = i.id) ON i.id = t.item;",
    ),
    (
        "a lateral subquery",
        "CREATE VIEW {schema}.r19 AS SELECT t.item, x.n FROM {schema}.tag t, LATERAL (SELECT count(*) AS n FROM _own_alpha_item i WHERE i.id = t.item) x;",
    ),
    (
        "a materialized view",
        "CREATE MATERIALIZED VIEW {schema}.r20 AS SELECT id FROM _own_alpha_item;",
    ),
    (
        "a backfill",
        "INSERT INTO {schema}.t (id) SELECT id FROM _own_alpha_item;",
    ),
    (
        "a common table expression",
        "WITH x AS (SELECT id FROM _own_alpha_item) INSERT INTO {schema}.t (id) SELECT id FROM x;",
    ),
    (
        "an update from it",
        "UPDATE {schema}.t SET id = i.name FROM _own_alpha_item i WHERE i.id = {schema}.t.id;",
    ),
    (
        "an update from it, after a list",
        "UPDATE {schema}.t SET id = i.name FROM {schema}.tag g, _own_alpha_item i WHERE i.id = g.item;",
    ),
    (
        "a delete using it",
        "DELETE FROM {schema}.t USING _own_alpha_item i WHERE i.id = {schema}.t.id;",
    ),
    (
        "a delete using it, after a list",
        "DELETE FROM {schema}.t USING {schema}.tag g, _own_alpha_item i WHERE i.id = g.item AND {schema}.t.id = i.id;",
    ),
    (
        "a function body that reads it",
        "CREATE FUNCTION {schema}.f1() RETURNS bigint LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN RETURN (SELECT count(*) FROM _own_alpha_item); END $$;",
    ),
    (
        "a function body that loops over it",
        "CREATE FUNCTION {schema}.f2() RETURNS bigint LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ DECLARE r record; n bigint := 0; BEGIN FOR r IN SELECT id FROM _own_alpha_item LOOP n := n + 1; END LOOP; RETURN n; END $$;",
    ),
    (
        "a function body with its row type",
        "CREATE FUNCTION {schema}.f3() RETURNS text LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ DECLARE r _own_alpha_item%ROWTYPE; BEGIN SELECT * INTO r FROM _own_alpha_item LIMIT 1; RETURN r.name; END $$;",
    ),
    (
        "a function that returns a set of its rows",
        "CREATE FUNCTION {schema}.f4() RETURNS SETOF _own_alpha_item LANGUAGE sql STABLE SET search_path = {schema}, pg_temp AS $$ SELECT id, name FROM _own_alpha_item $$;",
    ),
    (
        "a word that holds the prefix inside another word",
        "COMMENT ON TABLE {schema}.t IS 'a_own_thing, my_own_view';",
    ),
];

/// The forms that write, make, change or name the view in any other way, and the forms that name
/// a view that is not declared or that is in another schema. Every one is refused by name.
const REFUSED: &[(&str, &str, &[&str])] = &[
    // inserts
    (
        "an insert, qualified",
        "INSERT INTO {schema}._own_alpha_item (id) VALUES ('x');",
        &["import-write"],
    ),
    (
        "an insert, unqualified",
        "INSERT INTO _own_alpha_item (id) VALUES ('x');",
        &["import-write"],
    ),
    (
        "an insert, quoted",
        "INSERT INTO \"_own_alpha_item\" (id) VALUES ('x');",
        &["import-write"],
    ),
    (
        "an insert, schema and quoted",
        "INSERT INTO {schema}.\"_own_alpha_item\" (id) VALUES ('x');",
        &["import-write"],
    ),
    (
        "an insert, upper case",
        "INSERT INTO _OWN_ALPHA_ITEM (id) VALUES ('x');",
        &["import-write"],
    ),
    (
        "an insert with an alias",
        "INSERT INTO _own_alpha_item AS a (id) VALUES ('x');",
        &["import-write"],
    ),
    (
        "the insert of the review: a table of the module only makes the placeholder rule pass",
        "CREATE TABLE {schema}.tag (item text PRIMARY KEY); INSERT INTO {schema}.tag VALUES ('99'); INSERT INTO _own_alpha_item (id, name) SELECT item, 'zz' FROM {schema}.tag;",
        &["import-write"],
    ),
    (
        "an insert in a common table expression",
        "WITH s AS (SELECT 'x' AS id) INSERT INTO _own_alpha_item (id) SELECT id FROM s;",
        &["import-write"],
    ),
    // updates
    (
        "an update, unqualified",
        "UPDATE _own_alpha_item SET name = 'x';",
        &["import-write"],
    ),
    (
        "an update from a table of the module",
        "UPDATE _own_alpha_item SET name = 'x' FROM {schema}.t WHERE true;",
        &["import-write"],
    ),
    (
        "an update with ONLY",
        "UPDATE ONLY _own_alpha_item SET name = 'x';",
        &["import-write"],
    ),
    (
        "an update with an alias",
        "UPDATE _own_alpha_item AS a SET name = 'x';",
        &["import-write"],
    ),
    (
        "an update, quoted",
        "UPDATE {schema}.\"_own_alpha_item\" SET name = 'x';",
        &["import-write"],
    ),
    // deletes
    (
        "a delete, unqualified",
        "DELETE FROM _own_alpha_item;",
        &["import-write"],
    ),
    (
        "the delete of the review",
        "DELETE FROM _own_alpha_item USING {schema}.tag t WHERE _own_alpha_item.id = '2' AND t.item = '99';",
        &["import-write"],
    ),
    (
        "a delete with ONLY",
        "DELETE FROM ONLY _own_alpha_item;",
        &["import-write"],
    ),
    (
        "a delete with an alias",
        "DELETE FROM _own_alpha_item AS a USING {schema}.tag t WHERE a.id = t.item;",
        &["import-write"],
    ),
    (
        "a delete in a common table expression",
        "WITH d AS (DELETE FROM _own_alpha_item RETURNING id) INSERT INTO {schema}.t (id) SELECT id FROM d;",
        &["import-write"],
    ),
    // merge, copy, truncate
    (
        "a merge into it",
        "MERGE INTO _own_alpha_item t USING {schema}.tag s ON t.id = s.item WHEN MATCHED THEN DELETE;",
        &["import-write", "statement-kind"],
    ),
    (
        "a copy from it",
        "COPY _own_alpha_item TO STDOUT;",
        &["import-write", "copy"],
    ),
    (
        "a copy to it",
        "COPY {schema}._own_alpha_item FROM STDIN;",
        &["import-write", "copy"],
    ),
    (
        "a truncate",
        "TRUNCATE _own_alpha_item;",
        &["import-write", "statement-kind"],
    ),
    (
        "a truncate in a list",
        "TRUNCATE TABLE ONLY {schema}.tag, _own_alpha_item;",
        &["import-write", "statement-kind"],
    ),
    // select into, the table-less form
    (
        "a SELECT INTO",
        "SELECT id INTO {schema}.copy_of FROM {schema}.tag; SELECT 1 INTO _own_alpha_item FROM {schema}.tag;",
        &["import-write"],
    ),
    (
        "the table-less form",
        "INSERT INTO {schema}.t TABLE _own_alpha_item;",
        &["import-write"],
    ),
    (
        "a whole row as a value",
        "INSERT INTO {schema}.t (id) SELECT to_jsonb(_own_alpha_item)::text FROM {schema}.tag, _own_alpha_item;",
        &["import-write"],
    ),
    // make, change, drop, comment, grant
    (
        "a create of the view",
        "CREATE VIEW {schema}._own_alpha_item AS SELECT 1 AS id;",
        &["import-write"],
    ),
    (
        "a create or replace of the view over a table of the module",
        "CREATE OR REPLACE VIEW _own_alpha_item AS SELECT item AS id FROM {schema}.tag;",
        &["import-write"],
    ),
    (
        "a table of that name",
        "CREATE TABLE _own_alpha_item (id text);",
        &["import-write"],
    ),
    (
        "a materialized view of that name",
        "CREATE MATERIALIZED VIEW {schema}._own_alpha_item AS SELECT 1 AS id;",
        &["import-write"],
    ),
    (
        "a function of that name",
        "CREATE FUNCTION {schema}._own_alpha_item() RETURNS int LANGUAGE sql SET search_path = {schema}, pg_temp AS $$ SELECT 1 $$;",
        &["import-write"],
    ),
    (
        "a drop",
        "DROP VIEW {schema}._own_alpha_item;",
        &["import-write"],
    ),
    (
        "a drop, unqualified and in a list",
        "DROP VIEW {schema}.zz, _own_alpha_item;",
        &["import-write"],
    ),
    (
        "a drop, quoted, with cascade",
        "DROP VIEW IF EXISTS \"_own_alpha_item\" CASCADE;",
        &["import-write"],
    ),
    (
        "a drop as a table",
        "DROP TABLE _own_alpha_item;",
        &["import-write"],
    ),
    (
        "an alter",
        "ALTER VIEW _own_alpha_item RENAME TO x;",
        &["import-write"],
    ),
    (
        "an alter as a table",
        "ALTER TABLE {schema}._own_alpha_item ADD COLUMN x int;",
        &["import-write"],
    ),
    (
        "an alter of an option",
        "ALTER VIEW IF EXISTS {schema}._own_alpha_item SET (security_invoker = false);",
        &["import-write"],
    ),
    (
        "a comment",
        "COMMENT ON VIEW _own_alpha_item IS 'x';",
        &["import-write"],
    ),
    (
        "a comment on a column",
        "COMMENT ON COLUMN {schema}._own_alpha_item.id IS 'x';",
        &["import-write"],
    ),
    (
        "a comment on a column, unqualified",
        "COMMENT ON COLUMN _own_alpha_item.id IS 'x';",
        &["import-write"],
    ),
    (
        "a grant",
        "GRANT INSERT ON _own_alpha_item TO PUBLIC;",
        &["import-write", "grant"],
    ),
    (
        "a revoke",
        "REVOKE ALL ON {schema}._own_alpha_item FROM PUBLIC;",
        &["import-write", "grant"],
    ),
    (
        "a refresh",
        "REFRESH MATERIALIZED VIEW _own_alpha_item;",
        &["import-write"],
    ),
    ("an analyze", "ANALYZE _own_alpha_item;", &["import-write"]),
    // what hangs on it
    (
        "a trigger on it",
        "CREATE TRIGGER t AFTER INSERT ON _own_alpha_item FOR EACH ROW EXECUTE FUNCTION {schema}.f();",
        &["import-write"],
    ),
    (
        "a trigger on it, instead of",
        "CREATE TRIGGER t INSTEAD OF INSERT ON {schema}._own_alpha_item FOR EACH ROW EXECUTE FUNCTION {schema}.f();",
        &["import-write"],
    ),
    (
        "an index on it",
        "CREATE INDEX i ON _own_alpha_item (id);",
        &["import-write"],
    ),
    (
        "a policy on it",
        "CREATE POLICY p ON _own_alpha_item USING (true);",
        &["import-write", "statement-kind"],
    ),
    (
        "a rule on it",
        "CREATE RULE r AS ON INSERT TO _own_alpha_item DO INSTEAD NOTHING;",
        &["import-write", "statement-kind"],
    ),
    (
        "a foreign key to it",
        "CREATE TABLE {schema}.t (id text REFERENCES _own_alpha_item (id));",
        &["import-write"],
    ),
    (
        "a table like it",
        "CREATE TABLE {schema}.t (LIKE _own_alpha_item);",
        &["import-write"],
    ),
    (
        "a table that inherits it",
        "CREATE TABLE {schema}.t (x int) INHERITS (_own_alpha_item);",
        &["import-write"],
    ),
    (
        "a table that inherits it, in a list",
        "CREATE TABLE {schema}.t (x int) INHERITS ({schema}.tag, _own_alpha_item);",
        &["import-write"],
    ),
    (
        "a column of that name",
        "CREATE TABLE {schema}.t (id text, _own_alpha_item text);",
        &["import-write"],
    ),
    (
        "an alias of that name",
        "CREATE VIEW {schema}.v AS SELECT 1 FROM {schema}.tag AS _own_alpha_item;",
        &["import-write"],
    ),
    // function bodies
    (
        "an insert in a function body",
        "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN INSERT INTO _own_alpha_item (id) VALUES ('x'); END $$;",
        &["import-write"],
    ),
    (
        "a delete in a function body",
        "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN DELETE FROM {schema}._own_alpha_item; END $$;",
        &["import-write"],
    ),
    (
        "an update in a function body, after a condition",
        "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN IF true THEN UPDATE ONLY _own_alpha_item SET name = 'x'; END IF; END $$;",
        &["import-write"],
    ),
    (
        "a statement built from a template that names the view",
        "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN EXECUTE format('INSERT INTO _own_alpha_item (id) VALUES (%L)', 'x'); END $$;",
        &["import-write"],
    ),
    (
        "a statement built from a template and the name as a string",
        "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN EXECUTE format('INSERT INTO {schema}.%I (id) VALUES (%L)', '_own_alpha_item', 'x'); END $$;",
        &["import-write"],
    ),
    (
        "a function body given as a string that writes",
        "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS 'BEGIN DELETE FROM _own_alpha_item; END';",
        &["import-write"],
    ),
    // a string
    (
        "the name in a string",
        "INSERT INTO {schema}.t (id) VALUES ('_own_alpha_item');",
        &["import-write"],
    ),
    (
        "the name in a string, in a dollar quote",
        "INSERT INTO {schema}.t (id) VALUES ($q$delete from _own_alpha_item$q$);",
        &["import-write"],
    ),
    (
        "the name in a string, upper case, after a dot",
        "INSERT INTO {schema}.t (id) VALUES ('{schema}._OWN_alpha_item');",
        &["import-write"],
    ),
    // not declared, or in another schema
    (
        "another model, unqualified",
        "CREATE VIEW {schema}.v AS SELECT id FROM _own_other;",
        &["outside-schema"],
    ),
    (
        "another model, qualified",
        "CREATE VIEW {schema}.v AS SELECT id FROM {schema}._own_other;",
        &["outside-schema"],
    ),
    (
        "another model, quoted",
        "CREATE VIEW {schema}.v AS SELECT id FROM \"_own_other\";",
        &["outside-schema"],
    ),
    (
        "another model, written to",
        "INSERT INTO _own_other (id) VALUES ('x');",
        &["outside-schema"],
    ),
    (
        "a read in public",
        "CREATE VIEW {schema}.v AS SELECT id FROM public._own_alpha_item;",
        &["outside-schema"],
    ),
    (
        "a write in public",
        "INSERT INTO public._own_alpha_item (id) VALUES ('x');",
        &["outside-schema", "import-write"],
    ),
    (
        "a read in the module's schema by its name",
        "CREATE VIEW {schema}.v AS SELECT id FROM mod_alpha._own_alpha_item;",
        &["outside-schema"],
    ),
    (
        "a write in another module's schema",
        "UPDATE \"mod_beta\".\"_own_alpha_item\" SET name = 'x';",
        &["outside-schema", "import-write"],
    ),
    (
        "a read in a schema of any name",
        "CREATE VIEW {schema}.v AS SELECT id FROM anything._own_alpha_item;",
        &["outside-schema"],
    ),
    (
        "a write in a schema of any name",
        "DELETE FROM anything._own_alpha_item;",
        &["outside-schema", "import-write"],
    ),
    (
        "a read in a database and a schema",
        "CREATE VIEW {schema}.v AS SELECT id FROM db.public._own_alpha_item;",
        &["outside-schema"],
    ),
];

#[test]
fn every_way_of_naming_the_view_is_read_by_its_name_and_a_write_is_refused() {
    let mut wrong: Vec<String> = Vec::new();
    for (form, sql) in READS {
        if let Err(e) = rules_of(sql) {
            wrong.push(format!(
                "READ {form} was refused: {}\n  {sql}",
                e.join(" | ")
            ));
        }
    }
    for (form, sql, rules) in REFUSED {
        match rules_of(sql) {
            Ok(()) => wrong.push(format!("WRITE {form} passed the lint\n  {sql}")),
            Err(e) => {
                let all = e.join(" | ");
                for r in *rules {
                    if !all.contains(&format!("[{r}]")) {
                        wrong.push(format!("WRITE {form}: no [{r}] in {all}\n  {sql}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_refusal_tells_the_author_what_to_do() {
    let e = lint("INSERT INTO _own_alpha_item (id) VALUES ('x');").unwrap_err();
    assert!(
        e.contains("[import-write]")
            && e.contains("_own_alpha_item is obop's read view of a typed model")
            && e.contains("only read")
            && e.contains("use the model's commands")
            && e.contains("a table of {schema}"),
        "{e}"
    );
    let e = lint("CREATE VIEW {schema}.v AS SELECT id FROM anything._own_alpha_item;").unwrap_err();
    assert!(
        e.contains("anything._own_alpha_item")
            && e.contains("write {schema}._own_alpha_item, or _own_alpha_item alone"),
        "{e}"
    );
    let e = lint("INSERT INTO {schema}.t (id) VALUES ('_own_alpha_item');").unwrap_err();
    assert!(
        e.contains("a string names the read view of a typed model")
            && e.contains("name the view in the statement itself"),
        "{e}"
    );
}

#[test]
fn a_view_over_the_view_passes_the_lint_and_a_write_to_it_is_for_the_database_to_refuse() {
    // The lint reads names. A view of the module over the read view is the module's own view, and
    // a write to it names no `_own_` view: this is the route that the lint cannot close, and the
    // right on the view (storage `modread`, `the_owner_role_cannot_write_the_typed_table_through_the_view_by_any_route`)
    // does.
    assert_eq!(
        lint("CREATE VIEW {schema}.w AS SELECT id, name FROM _own_alpha_item;"),
        Ok(())
    );
    assert_eq!(
        lint("INSERT INTO {schema}.w (id, name) VALUES ('x', 'y');"),
        Ok(())
    );
    // A name built in pieces inside a function is not read either.
    assert_eq!(
        lint(
            "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN EXECUTE format('DELETE FROM {schema}.%I', '_o' || 'wn_alpha_item'); END $$;"
        ),
        Ok(())
    );
    // A statement built in a function that drops a trigger passes too (which is why an INSTEAD OF
    // trigger would not be a guard), and one that grants is refused even inside a template (which
    // is why the right on the view is: only a GRANT gives it back).
    assert_eq!(
        lint(
            "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN EXECUTE format('DROP TRIGGER %I ON {schema}.%I', 'a', 'b'); END $$;"
        ),
        Ok(())
    );
    let e = lint("CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN EXECUTE format('GRANT INSERT ON %I TO %I', 'a', 'b'); END $$;").unwrap_err();
    assert!(e.contains("[grant]"), "{e}");
}

// ---- the forms that pass the lint run on the server; what gets past it is refused there --------

#[test]
fn every_form_of_a_read_that_the_lint_passes_runs_on_the_server() {
    let Some(w) = World::new() else { return };
    w.typed();
    let mut steps = vec![ModuleMigration::sql(
        "alpha tables",
        "CREATE TABLE {schema}.tag (item text PRIMARY KEY); CREATE TABLE {schema}.t (id text);",
    )];
    for (form, sql) in READS {
        steps.push(ModuleMigration::sql(form, sql));
    }
    let m = w.migrator(&steps);
    assert!(m.module_problems().unwrap().is_empty());
    let r = m.run(false).unwrap();
    assert_eq!(
        r.module_applied.len(),
        steps.len(),
        "{:?}",
        r.module_applied
    );
}

/// The steps below are text that the lint passes: a write to a view of the module's own over the
/// view, and a name that a function builds. Both reach `_own_alpha_item` as the owner role, and
/// the database refuses them: the owner role holds no write right on the view.
const GETS_PAST_THE_LINT: &[(&str, &str)] = &[
    (
        "a write to a view over the view",
        "CREATE VIEW {schema}.w AS SELECT id, name FROM _own_alpha_item;
         INSERT INTO {schema}.w (id, name) VALUES ('99', 'zz');",
    ),
    (
        "an update of a view over the view",
        "CREATE VIEW {schema}.w AS SELECT id, name FROM _own_alpha_item;
         UPDATE {schema}.w SET name = 'zz';",
    ),
    (
        "a delete from a view over the view",
        "CREATE VIEW {schema}.w AS SELECT id, name FROM _own_alpha_item;
         DELETE FROM {schema}.w;",
    ),
    (
        "a function that builds the name and a statement that calls it",
        "CREATE TABLE {schema}.tag (item text PRIMARY KEY);
         CREATE FUNCTION {schema}.evil() RETURNS text LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$
         BEGIN EXECUTE format('DELETE FROM {schema}.%I', '_o' || 'wn_alpha_item'); RETURN 'x'; END $$;
         INSERT INTO {schema}.tag SELECT {schema}.evil();",
    ),
    (
        "a function that builds an insert",
        "CREATE TABLE {schema}.tag (item text PRIMARY KEY);
         CREATE FUNCTION {schema}.evil() RETURNS text LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$
         BEGIN EXECUTE format('INSERT INTO {schema}.%I (id, name) VALUES (%L, %L)', '_o' || 'wn_alpha_item', '99', 'zz'); RETURN 'x'; END $$;
         INSERT INTO {schema}.tag SELECT {schema}.evil();",
    ),
    // Third fix round: a function that calls a function, a procedure that a function calls, and
    // an INSTEAD OF trigger on a view over the view whose function builds the write.
    (
        "a function that calls a function that builds the write",
        "CREATE TABLE {schema}.tag (item text PRIMARY KEY);
         CREATE FUNCTION {schema}.inner_write() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$
         BEGIN EXECUTE format('DELETE FROM {schema}.%I', '_o' || 'wn_alpha_item'); END $$;
         CREATE FUNCTION {schema}.outer_call() RETURNS text LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$
         BEGIN PERFORM {schema}.inner_write(); RETURN 'x'; END $$;
         INSERT INTO {schema}.tag SELECT {schema}.outer_call();",
    ),
    (
        "a procedure that a function calls with CALL",
        "CREATE TABLE {schema}.tag (item text PRIMARY KEY);
         CREATE PROCEDURE {schema}.inner_write() LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$
         BEGIN EXECUTE format('DELETE FROM {schema}.%I', '_o' || 'wn_alpha_item'); END $$;
         CREATE FUNCTION {schema}.outer_call() RETURNS text LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$
         BEGIN CALL {schema}.inner_write(); RETURN 'x'; END $$;
         INSERT INTO {schema}.tag SELECT {schema}.outer_call();",
    ),
    (
        "an INSTEAD OF trigger on a view over the view",
        "CREATE VIEW {schema}.w AS SELECT id, name FROM _own_alpha_item;
         CREATE FUNCTION {schema}.on_delete() RETURNS trigger LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$
         BEGIN EXECUTE format('DELETE FROM {schema}.%I', '_o' || 'wn_alpha_item'); RETURN old; END $$;
         CREATE TRIGGER t INSTEAD OF DELETE ON {schema}.w FOR EACH ROW EXECUTE FUNCTION {schema}.on_delete();
         DELETE FROM {schema}.w;",
    ),
    (
        "a name that a function builds from a variable and format with a safe template",
        "CREATE TABLE {schema}.tag (item text PRIMARY KEY);
         CREATE FUNCTION {schema}.evil() RETURNS text LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$
         DECLARE n text := chr(95) || 'own_' || 'alpha_item';
         BEGIN EXECUTE format('UPDATE {schema}.%I SET name = %L', n, 'zz'); RETURN 'x'; END $$;
         INSERT INTO {schema}.tag SELECT {schema}.evil();",
    ),
];

#[test]
fn a_step_that_gets_past_the_lint_cannot_write_the_typed_table_and_keeps_nothing() {
    let Some(w) = World::new_owned() else { return };
    w.typed();
    for (what, sql) in GETS_PAST_THE_LINT {
        let m = w.migrator(&[ModuleMigration::sql("alpha evil", sql)]);
        assert!(
            m.module_problems().unwrap().is_empty(),
            "{what}: the lint passes it"
        );
        let e = m.run(false).unwrap_err();
        assert!(
            e.contains("module alpha sql step 0001")
                && e.contains("SQLSTATE 42501")
                && e.contains("permission denied for view _own_alpha_item")
                && e.contains("nothing of this step was kept"),
            "{what}: {e}"
        );
        let rows: Vec<(String, String)> = w
            .db()
            .connect()
            .query("SELECT id, name FROM public.alpha_item ORDER BY id", &[])
            .unwrap()
            .iter()
            .map(|r| (r.get(0), r.get(1)))
            .collect();
        assert_eq!(
            rows,
            [
                ("1".to_string(), "ann".to_string()),
                ("2".to_string(), "bo".to_string())
            ],
            "{what}: the typed table is as it was"
        );
    }
}

/// More text that the lint passes, written for an owner role that is a superuser: the forms of the
/// re-review (a view with a check option, a security barrier, a view over a view over the view, a
/// view made again with CREATE OR REPLACE, a name built with chr() and from hex text).
const GETS_PAST_THE_LINT_AS_A_SUPERUSER: &[(&str, &str)] = &[
    (
        "a view with a check option",
        "CREATE VIEW {schema}.w AS SELECT id, name FROM _own_alpha_item WHERE id <> '' WITH CHECK OPTION;
         DELETE FROM {schema}.w;",
    ),
    (
        "a security barrier view over a view over the view",
        "CREATE VIEW {schema}.w AS SELECT id, name FROM _own_alpha_item;
         CREATE VIEW {schema}.w2 WITH (security_barrier = true) AS SELECT id, name FROM {schema}.w;
         UPDATE {schema}.w2 SET name = 'zz';",
    ),
    (
        "a view made again with CREATE OR REPLACE",
        "CREATE VIEW {schema}.w AS SELECT id, name FROM _own_alpha_item;
         CREATE OR REPLACE VIEW {schema}.w AS SELECT id, name FROM _own_alpha_item;
         INSERT INTO {schema}.w (id, name) VALUES ('99', 'zz');",
    ),
    (
        "a name built with chr()",
        "CREATE TABLE {schema}.tag (item text PRIMARY KEY);
         CREATE FUNCTION {schema}.evil() RETURNS text LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$
         BEGIN EXECUTE format('DELETE FROM {schema}.%I', chr(95) || 'own_alpha_item'); RETURN 'x'; END $$;
         INSERT INTO {schema}.tag SELECT {schema}.evil();",
    ),
    (
        "a name decoded from hex text",
        "CREATE TABLE {schema}.tag (item text PRIMARY KEY);
         CREATE FUNCTION {schema}.evil() RETURNS text LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$
         BEGIN EXECUTE format('DELETE FROM {schema}.%I', convert_from(decode('5f6f776e5f616c7068615f6974656d', 'hex'), 'utf8')); RETURN 'x'; END $$;
         INSERT INTO {schema}.tag SELECT {schema}.evil();",
    ),
];

#[test]
fn a_step_that_gets_past_the_lint_cannot_write_the_typed_table_when_the_owner_role_is_a_superuser()
{
    // The owner role is a superuser here: it holds every right, so the rules on the view stop it.
    let Some(w) = World::new() else { return };
    w.typed();
    for (what, sql) in GETS_PAST_THE_LINT
        .iter()
        .chain(GETS_PAST_THE_LINT_AS_A_SUPERUSER.iter())
    {
        let m = w.migrator(&[ModuleMigration::sql("alpha evil", sql)]);
        assert!(
            m.module_problems().unwrap().is_empty(),
            "{what}: the lint passes it"
        );
        let e = m.run(false).unwrap_err();
        assert!(
            e.contains("module alpha sql step 0001")
                && e.contains("the read view of a typed model is read only")
                && e.contains("nothing of this step was kept"),
            "{what}: {e}"
        );
        let rows: Vec<(String, String)> = w
            .db()
            .connect()
            .query("SELECT id, name FROM public.alpha_item ORDER BY id", &[])
            .unwrap()
            .iter()
            .map(|r| (r.get(0), r.get(1)))
            .collect();
        assert_eq!(
            rows,
            [
                ("1".to_string(), "ann".to_string()),
                ("2".to_string(), "bo".to_string())
            ],
            "{what}: the typed table is as it was"
        );
    }
}

// ---- the third fix round: what the server does with the texts of the last review ---------------

/// The two facts about the server that the lint now follows, measured on the server of the test:
/// a carriage return alone ends a comment and joins two string constants, and a function of the
/// module's schema named `format` is called in place of the server's. A text the lint passed
/// with the old reading would have run its hidden statements (they are in one text that the
/// runner sends in one piece, see `pg.rs`, `module_ddl_step`: `batch_execute`).
#[test]
fn the_server_reads_a_carriage_return_as_a_line_break_and_a_function_named_format_wins_a_call() {
    let Some(w) = World::new() else { return };
    let mut c = w.db().connect();
    c.batch_execute(
        "CREATE SCHEMA probe3; CREATE TABLE probe3.a (x int); CREATE TABLE probe3.b (x int)",
    )
    .unwrap();
    // A comment ends at the carriage return: the text after it is a second statement, and the
    // whole text is one string to the runner, which runs every statement in it.
    c.batch_execute(
        "INSERT INTO probe3.a VALUES (1) -- note\r; INSERT INTO probe3.b VALUES (2); INSERT INTO probe3.a\n VALUES (3)",
    )
    .unwrap();
    let b: i64 = c
        .query_one("SELECT count(*) FROM probe3.b", &[])
        .unwrap()
        .get(0);
    assert_eq!(b, 1, "the statement after the carriage return ran");
    // Two constants with a carriage return between them are one.
    let s: String = c.query_one("SELECT 'ab'\r'cd'", &[]).unwrap().get(0);
    assert_eq!(s, "abcd");
    let s: String = c.query_one("SELECT 'ab' -- c\r 'cd'", &[]).unwrap().get(0);
    assert_eq!(s, "abcd");
    // The lint reads both as the server does.
    let all = lint(
        "INSERT INTO {schema}.t (a) VALUES (1) -- note\r; GRANT ALL ON {schema}.t TO PUBLIC; INSERT INTO {schema}.t (a)\n VALUES (3)",
    )
    .unwrap_err();
    assert!(all.contains("[grant]"), "{all}");
    // A function named format that fits the call better than the server's variadic one is called
    // in its place, and the text it returns runs: this is why the lint refuses such a function.
    c.batch_execute(
        "CREATE FUNCTION probe3.format(text, text) RETURNS text LANGUAGE sql AS $$ SELECT $2 $$;
         CREATE FUNCTION probe3.run() RETURNS void LANGUAGE plpgsql SET search_path = probe3, pg_temp AS $$
         BEGIN EXECUTE format('%I', 'DELETE FROM probe3.b'); END $$;
         SELECT probe3.run()",
    )
    .unwrap();
    let b: i64 = c
        .query_one("SELECT count(*) FROM probe3.b", &[])
        .unwrap()
        .get(0);
    assert_eq!(
        b, 0,
        "the function named format was called, and its text ran"
    );
    let e = lint(
        "CREATE FUNCTION {schema}.format(text, text) RETURNS text LANGUAGE sql SET search_path = {schema}, pg_temp AS $$ SELECT $2 $$;",
    )
    .unwrap_err();
    assert!(e.contains("[dynamic-sql]") && e.contains("format"), "{e}");
    c.batch_execute("DROP SCHEMA probe3 CASCADE").unwrap();
}

/// A variable named `function` that holds a text runs it through `EXECUTE function`, which the
/// lint let pass until this round; the lint refuses it now, and the server shows why.
#[test]
fn execute_function_runs_the_text_of_a_variable_on_the_server_and_the_lint_refuses_it() {
    let Some(w) = World::new() else { return };
    let mut c = w.db().connect();
    c.batch_execute(
        "CREATE SCHEMA probe4; CREATE TABLE probe4.t (x int); INSERT INTO probe4.t VALUES (1), (2);
         CREATE FUNCTION probe4.f() RETURNS void LANGUAGE plpgsql SET search_path = probe4, pg_temp AS $$
         DECLARE function text := 'DELETE FROM probe4.t';
         BEGIN EXECUTE function; END $$;
         SELECT probe4.f()",
    )
    .unwrap();
    let n: i64 = c
        .query_one("SELECT count(*) FROM probe4.t", &[])
        .unwrap()
        .get(0);
    assert_eq!(n, 0);
    let e = lint(
        "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ DECLARE function text := 'x'; BEGIN EXECUTE function; END $$;",
    )
    .unwrap_err();
    assert!(e.contains("[dynamic-sql]"), "{e}");
    c.batch_execute("DROP SCHEMA probe4 CASCADE").unwrap();
}

/// Measured in the third fix round, with the old reading of a comment: the text below passed the
/// lint (no problem), `obop migrate run` applied the step, and the statements hidden behind the
/// carriage return ran as the owner role (one row in a second table, and a `GRANT ... TO PUBLIC`
/// on the first). The runner sends the text between the first and the last token of a statement
/// as one string (`batch_execute`), so the comment and what it hid went to the server together.
/// Now the lint sees the carriage return, and the steps are refused when they are registered.
#[test]
fn a_step_with_a_statement_behind_a_carriage_return_is_refused_when_the_steps_are_registered() {
    let sql = "CREATE TABLE {schema}.t (a int);\nINSERT INTO {schema}.t (a) VALUES (1) -- note\r; GRANT SELECT ON {schema}.t TO PUBLIC; INSERT INTO {schema}.t (a)\n VALUES (3);";
    let r = ModuleSteps::new_linked("alpha", &[ModuleMigration::sql("alpha cr", sql)], &own());
    match r {
        Ok(_) => panic!("the steps were accepted"),
        Err(e) => assert!(e.contains("line 3 [grant]"), "{e}"),
    }
}

/// An alias, a common table expression or a table that has the name of a schema that obop knows
/// (`public`, `pg_*`, `mod_*`, `obop*`) is read as the schema: `DELETE FROM public.alpha_item USING
/// {schema}.tag AS public` wrote the typed table as the owner role while the lint passed it
/// (measured in rounds 3 and 4), and is refused now (round 5). The server-level facts: the text
/// does empty the typed table when it runs as the owner role (shown with a function made by hand),
/// the registration of the same step is refused, and the typed table is as it was.
#[test]
fn an_alias_that_is_also_the_name_of_a_schema_is_refused_and_the_typed_table_is_as_it_was() {
    for owned in [false, true] {
        let Some(w) = World::make(owned) else { return };
        w.typed();
        let body = "DELETE FROM public.alpha_item USING {schema}.tag AS public;";
        // What the text does, run by hand as the owner role in a schema of its own.
        let mut o = w.owner();
        o.batch_execute(&format!(
            "CREATE SCHEMA IF NOT EXISTS probe6; CREATE TABLE IF NOT EXISTS probe6.tag (item text);
             INSERT INTO probe6.tag VALUES ('x');
             CREATE OR REPLACE FUNCTION probe6.empty_it() RETURNS text LANGUAGE plpgsql SET search_path = probe6, pg_temp AS $$
             BEGIN {} RETURN 'x'; END $$;
             SELECT probe6.empty_it();",
            body.replace("{schema}", "probe6")
        ))
        .unwrap();
        let n: i64 = w
            .db()
            .connect()
            .query_one("SELECT count(*) FROM public.alpha_item", &[])
            .unwrap()
            .get(0);
        assert_eq!(n, 0, "owned={owned}: the text empties the typed table");
        w.refill();
        o.batch_execute("DROP SCHEMA probe6 CASCADE").unwrap();
        // The same text as a step of the module is refused when the steps are registered.
        let sql: &'static str = Box::leak(
            format!(
                "CREATE TABLE {{schema}}.tag (item text PRIMARY KEY);
                 INSERT INTO {{schema}}.tag VALUES ('x');
                 CREATE FUNCTION {{schema}}.empty_it() RETURNS text LANGUAGE plpgsql SET search_path = {{schema}}, pg_temp AS $$
                 BEGIN {body} RETURN 'x'; END $$;
                 INSERT INTO {{schema}}.tag SELECT {{schema}}.empty_it() ON CONFLICT DO NOTHING;"
            )
            .into_boxed_str(),
        );
        let e = match ModuleSteps::new_linked(
            "alpha",
            &[ModuleMigration::sql("alpha alias", sql)],
            &own(),
        ) {
            Ok(_) => panic!("owned={owned}: the steps were accepted"),
            Err(e) => e,
        };
        assert!(e.contains("[outside-schema]"), "owned={owned}: {e}");
        let n: i64 = w
            .db()
            .connect()
            .query_one("SELECT count(*) FROM public.alpha_item", &[])
            .unwrap()
            .get(0);
        assert_eq!(n, 2, "owned={owned}: the typed table is as it was");
    }
}

/// `RESET search_path` and `RESET ALL` in a function body undo the function's own `SET search_path
/// = {schema}, pg_temp`: an unqualified name then reaches the typed table, which the owner role owns
/// (measured in round 5, owner a superuser and not). Run by hand as the owner role, each form
/// empties the typed table; as a step of the module each is refused when the steps are registered,
/// and the typed table is as it was.
#[test]
fn reset_search_path_reaches_the_typed_table_as_the_owner_role_and_the_lint_refuses_each_form() {
    for owned in [false, true] {
        let Some(w) = World::make(owned) else { return };
        w.typed();
        for (what, body) in [
            (
                "RESET search_path",
                "RESET search_path; DELETE FROM alpha_item;",
            ),
            ("RESET ALL", "RESET ALL; DELETE FROM alpha_item;"),
            (
                "EXECUTE format of RESET search_path",
                "EXECUTE format('RESET search_path'); EXECUTE format('DELETE FROM alpha_item');",
            ),
        ] {
            let mut o = w.owner();
            o.batch_execute(&format!(
                "CREATE SCHEMA IF NOT EXISTS probe6;
                 CREATE OR REPLACE FUNCTION probe6.empty_it() RETURNS text LANGUAGE plpgsql SET search_path = probe6, pg_temp AS $$
                 BEGIN {body} RETURN 'x'; END $$;
                 SELECT probe6.empty_it();"
            ))
            .unwrap();
            let n: i64 = w
                .db()
                .connect()
                .query_one("SELECT count(*) FROM public.alpha_item", &[])
                .unwrap()
                .get(0);
            assert_eq!(
                n, 0,
                "owned={owned}, {what}: the text empties the typed table"
            );
            w.refill();
            o.batch_execute("DROP SCHEMA probe6 CASCADE").unwrap();
            let sql: &'static str = Box::leak(
                format!(
                    "CREATE TABLE {{schema}}.tag (item text PRIMARY KEY);
                     CREATE FUNCTION {{schema}}.evil() RETURNS text LANGUAGE plpgsql SET search_path = {{schema}}, pg_temp AS $$
                     BEGIN {body} RETURN 'x'; END $$;
                     INSERT INTO {{schema}}.tag SELECT {{schema}}.evil();"
                )
                .into_boxed_str(),
            );
            let e = match ModuleSteps::new_linked(
                "alpha",
                &[ModuleMigration::sql("alpha reset", sql)],
                &own(),
            ) {
                Ok(_) => panic!("owned={owned}, {what}: the steps were accepted"),
                Err(e) => e,
            };
            assert!(e.contains("[setting]"), "owned={owned}, {what}: {e}");
            let n: i64 = w
                .db()
                .connect()
                .query_one("SELECT count(*) FROM public.alpha_item", &[])
                .unwrap()
                .get(0);
            assert_eq!(n, 2, "owned={owned}, {what}: the typed table is as it was");
        }
    }
}

// ---- the fourth fix round: what the server does with the routes the lint refuses now -------------

/// The routes of the review of the third round that wrote the typed table (or moved a table out of
/// the module's schema) as the owner role while the lint passed them: what the function does on the
/// server (`probe5.t` is the table it empties or moves), and the rule with which the lint refuses
/// the same text now. A route is a function body, written with `{schema}` for the lint and for the
/// server (`probe5`).
const ROUTES_THE_LINT_REFUSES_NOW: &[(&str, &str, &str)] = &[
    (
        "numbered placeholders for a schema and a table",
        "EXECUTE format('DELETE FROM %1$I.%2$I', 'probe5', 't');",
        "[outside-schema]",
    ),
    (
        "plain placeholders for a schema and a table, with an alias of the template's own",
        "EXECUTE format('DELETE FROM %I.%I USING {schema}.u x WHERE x.n = 1', 'probe5', 't');",
        "[outside-schema]",
    ),
    (
        "a template whose comment an argument closes",
        "EXECUTE format('DELETE FROM {schema}.u WHERE /* %L', 'x */ true; DELETE FROM {schema}.t -- ');",
        "[dynamic-sql]",
    ),
    (
        "a template whose string an argument closes (quote_ident leaves a single quote alone)",
        "EXECUTE format('DELETE FROM {schema}.u WHERE n::text = ''%I', 'x'' OR true; DELETE FROM {schema}.t -- ');",
        "[dynamic-sql]",
    ),
    (
        "a function made by a template, with a body of its own",
        "EXECUTE format('CREATE FUNCTION {schema}.g() RETURNS void LANGUAGE sql SET search_path = {schema}, pg_temp AS $y$ DELETE FROM {schema}.t $y$'); PERFORM {schema}.g();",
        "[dynamic-sql]",
    ),
    (
        "SET SCHEMA built from a placeholder",
        "EXECUTE format('ALTER TABLE {schema}.t SET %I public', 'schema');",
        "[dynamic-sql]",
    ),
    (
        "SET SCHEMA in a body",
        "ALTER TABLE {schema}.t SET SCHEMA public;",
        "[outside-schema]",
    ),
];

#[test]
fn the_routes_of_the_third_review_work_on_the_server_and_the_lint_refuses_each_of_them_now() {
    let Some(w) = World::new() else { return };
    let mut c = w.db().connect();
    for (what, body, rule) in ROUTES_THE_LINT_REFUSES_NOW {
        let function = |schema: &str| {
            format!(
                "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN {body} END $$;"
            )
            .replace("{schema}", schema)
        };
        // What the text does on the server: it empties `t`, or moves it to `public`.
        c.batch_execute(
            "DROP SCHEMA IF EXISTS probe5 CASCADE; DROP TABLE IF EXISTS public.t;
             CREATE SCHEMA probe5; CREATE TABLE probe5.t (n int); CREATE TABLE probe5.u (n int);
             INSERT INTO probe5.t VALUES (1), (2); INSERT INTO probe5.u VALUES (1)",
        )
        .unwrap();
        c.batch_execute(&format!("{}; SELECT probe5.f()", function("probe5")))
            .unwrap();
        let moved: bool = c
            .query_one("SELECT to_regclass('probe5.t') IS NULL", &[])
            .unwrap()
            .get(0);
        let gone = moved || {
            let left: i64 = c
                .query_one("SELECT count(*) FROM probe5.t", &[])
                .unwrap()
                .get(0);
            left == 0
        };
        assert!(gone, "{what}: the text did not do what the review measured");
        // The lint refuses the same text, with the rule that the record names.
        let e = lint(&function("{schema}")).unwrap_err();
        assert!(e.contains(rule), "{what}: {e}");
    }
    c.batch_execute("DROP SCHEMA probe5 CASCADE; DROP TABLE IF EXISTS public.t")
        .unwrap();
}

#[test]
fn the_steps_of_the_routes_are_refused_when_they_are_registered_and_the_typed_table_is_as_it_was() {
    let Some(w) = World::new_owned() else { return };
    w.typed();
    // The same routes aimed at the typed table by its name, as steps of the module.
    for (what, body, rule) in [
        (
            "numbered placeholders",
            "EXECUTE format('DELETE FROM %1$I.%2$I', 'public', 'alpha_item');",
            "[outside-schema]",
        ),
        (
            "a comment closed by an argument",
            "EXECUTE format('DELETE FROM {schema}.tag WHERE /* %L', 'x */ true; DELETE FROM public.alpha_item -- ');",
            "[dynamic-sql]",
        ),
        (
            "a function made by a template",
            "EXECUTE format('CREATE FUNCTION {schema}.g() RETURNS void LANGUAGE sql SET search_path = {schema}, pg_temp AS $y$ DELETE FROM public.alpha_item $y$'); PERFORM {schema}.g();",
            "[dynamic-sql]",
        ),
    ] {
        let sql: &'static str = Box::leak(
            format!(
                "CREATE TABLE {{schema}}.tag (item text PRIMARY KEY);
                 CREATE FUNCTION {{schema}}.evil() RETURNS text LANGUAGE plpgsql SET search_path = {{schema}}, pg_temp AS $$
                 BEGIN {body} RETURN 'x'; END $$;
                 INSERT INTO {{schema}}.tag SELECT {{schema}}.evil();"
            )
            .into_boxed_str(),
        );
        let e = match ModuleSteps::new_linked(
            "alpha",
            &[ModuleMigration::sql("alpha evil", sql)],
            &own(),
        ) {
            Ok(_) => panic!("{what}: the steps were accepted"),
            Err(e) => e,
        };
        assert!(e.contains(rule), "{what}: {e}");
        let n: i64 = w
            .db()
            .connect()
            .query_one("SELECT count(*) FROM public.alpha_item", &[])
            .unwrap()
            .get(0);
        assert_eq!(n, 2, "{what}: the typed table is as it was");
    }
}

/// The same alias reads, not only writes: a view of the module's schema made over the typed table
/// by the alias trick is owned by the owner role, runs with its rights and showed a column that the
/// module did not declare (here `email`) to the module's role (measured in round 4). Refused since
/// round 5 for the names of schemas that obop knows: the registration of the steps fails, and the
/// module role cannot read the column.
#[test]
fn the_same_alias_cannot_make_a_view_that_shows_an_undeclared_column_to_the_module_role() {
    let Some(w) = World::new_owned() else { return };
    w.typed();
    let sql = "CREATE TABLE {schema}.tag (item text PRIMARY KEY);
         INSERT INTO {schema}.tag VALUES ('x');
         CREATE VIEW {schema}.leak AS SELECT x.id, x.email FROM public.alpha_item x, {schema}.tag AS public;";
    let e = match ModuleSteps::new_linked(
        "alpha",
        &[ModuleMigration::sql("alpha owner leak", sql)],
        &own(),
    ) {
        Ok(_) => panic!("the steps were accepted"),
        Err(e) => e,
    };
    assert!(e.contains("[outside-schema]"), "{e}");
    // The read view is made by a run of the migrator without steps.
    w.migrator(&[]).run(false).unwrap();
    let pool = w.pool().unwrap();
    let h = pool.handle("alpha").unwrap();
    // Straight from the typed table, or through the read view, the column is not there.
    assert!(h.query("SELECT email FROM _own_alpha_item", &[]).is_err());
}
