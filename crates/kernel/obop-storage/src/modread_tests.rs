//! D99 Decision 18 (S5): a module's SQL reads the typed tables of its own models. The declaration is
//! checked without a server; the grants, the view, the isolation check and the swap run on the
//! server `OBOP_TEST_POSTGRES_URL` names (PostgreSQL 18 in CI), in a database of their own, and skip
//! without it.

use crate::modlink::{LinkDecl, Links};
use crate::modread::{OWN_PREFIX, SqlRead, view_name};
use crate::modsql::{
    ModuleSqlConfig, ModuleSqlPool, SqlSession, group_role_of, isolation_problems_reads, provision,
    provision_linked,
};
use crate::testing::TestDb;
use crate::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
use crate::{Backend, Fields, LinkSynced, SwapOptions};
use serde_json::{Value as J, json};
use std::sync::Arc;

// ---- declarations (no server) ---------------------------------------------------------------

fn decl(module: &str, reads: &[SqlRead]) -> LinkDecl {
    LinkDecl {
        module: module.to_string(),
        exports: Vec::new(),
        imports: Vec::new(),
        reads: reads.to_vec(),
    }
}

#[test]
fn a_read_names_a_model_and_its_columns_and_the_view_is_prefixed() {
    let r = SqlRead::new("a_item", &["id", "name"]).with_personal(&["email"]);
    assert_eq!(r.model(), "a_item");
    assert_eq!(r.view(), "_own_a_item");
    assert_eq!(view_name("x"), format!("{OWN_PREFIX}x"));
    assert_eq!(r.all_columns(), ["id", "name", "email"]);
    assert!(r.problems().is_empty(), "{:?}", r.problems());
    assert!(!Links::new(vec![decl("a", &[r])], vec![]).is_empty());
    assert!(Links::new(vec![decl("a", &[])], vec![]).is_empty());
}

#[test]
fn a_declaration_that_is_not_plain_is_named_without_a_server() {
    let long = "m".repeat(59);
    let long: &'static str = Box::leak(long.into_boxed_str());
    let links = Links::new(
        vec![decl(
            "a",
            &[
                SqlRead::new("Bad-Name", &["id"]),
                SqlRead::new(long, &["id"]),
                SqlRead::new("empty", &[]),
                SqlRead::new("cols", &["id", "id", "Name", "obop_seq"]),
                SqlRead::new("twice", &["id"]),
                SqlRead::new("twice", &["name"]),
                SqlRead::new("both", &["name"]).with_personal(&["name"]),
            ],
        )],
        vec![],
    );
    let p = links.problems().join("\n");
    for want in [
        "module a: the read of the model \"Bad-Name\": not a plain model name",
        "too long to read in SQL",
        "module a: the read of the model \"empty\": names no column",
        "the column \"id\" is named twice",
        "the column \"Name\" is not a plain name",
        "obop_seq is obop's own column",
        "the model \"twice\" is read twice",
        "the column \"name\" is named twice",
    ] {
        assert!(p.contains(want), "{want:?} is not in\n{p}");
    }
}

#[test]
fn the_plan_names_the_view_the_columns_and_what_the_check_lets_through() {
    let links = Links::new(
        vec![
            decl("a", &[SqlRead::new("a_item", &["id", "name"])]),
            decl("b", &[]),
        ],
        vec![],
    );
    let plan = links.plan("obop_login").unwrap();
    let a = &plan.modules[0];
    assert_eq!(a.reads.len(), 1);
    assert_eq!(a.reads[0].view, "_own_a_item");
    assert_eq!(a.reads[0].columns, ["id", "name"]);
    let allowed = plan.allowed_reads("obop_login__a");
    assert_eq!(allowed.len(), 1);
    assert_eq!(allowed[0].view_schema, "mod_a");
    assert_eq!(allowed[0].model, "a_item");
    assert!(plan.allowed_reads("obop_login__b").is_empty());
    assert_eq!(links.read_allowances_of("a"), allowed);
}

// ---- a world ----------------------------------------------------------------------------------

fn field(name: &str, ty: PgType) -> TypedField {
    TypedField::new(name, ty)
}

/// The typed table of a model: a text key and four columns, one of them personal in the tests'
/// eyes (`email`), one sensitive (`pay`).
fn spec(model: &str) -> TypedSpec {
    TypedSpec::new(
        model,
        IdType::Text,
        IdDefault::None,
        vec![
            field("name", PgType::Text),
            field("email", PgType::Text),
            field("pay", PgType::Integer),
            field("note", PgType::Text),
        ],
        vec![],
    )
    .expect("a valid spec")
}

fn fields(v: J) -> Fields {
    match v {
        J::Object(m) => m,
        _ => panic!("an object"),
    }
}

/// A scratch database with a module login role, the modules `ids` provisioned, a store on it (the
/// owner role) and a typed model per module.
struct World {
    db: Option<TestDb>,
    login: String,
    login_url: String,
    groups: Vec<String>,
    store: Arc<dyn Backend>,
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
        let owned: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        let groups = owned
            .iter()
            .map(|m| group_role_of(&login, m).unwrap())
            .collect();
        provision(db.url(), &login, &owned).unwrap();
        let store = crate::open(db.url()).expect("a PostgreSQL store");
        Some(World {
            login,
            login_url,
            groups,
            store,
            db: Some(db),
        })
    }

    fn db(&self) -> &TestDb {
        self.db.as_ref().unwrap()
    }

    fn admin(&self) -> postgres::Client {
        self.db().connect()
    }

    fn group(&self, module: &str) -> String {
        group_role_of(&self.login, module).unwrap()
    }

    /// The model `<module>_item` of `module`, in its own table, with two rows.
    fn typed(&self, module: &str) -> String {
        let model = format!("{module}_item");
        self.store.layout_set(&spec(&model), module).unwrap();
        // An empty model gets its table when it is declared; one that holds documents waits.
        if let Err(e) = self.store.layout_apply(&model, &SwapOptions::default()) {
            assert!(e.contains("in its own table already"), "{e}");
        }
        for (id, name, email, pay) in [
            ("1", "ann", "ann@example.test", 100),
            ("2", "bo", "bo@example.test", 200),
        ] {
            self.store
                .insert(
                    &model,
                    id,
                    &fields(json!({"name": name, "email": email, "pay": pay, "note": format!("{module}-{id}")})),
                )
                .unwrap();
        }
        model
    }

    fn sync(&self, links: &Links, strict: bool) -> Result<LinkSynced, String> {
        let plan = links.plan(&self.login)?;
        self.store
            .module_links_sync(&plan, strict)
            .map_err(|e| e.to_string())
    }

    fn open(&self, ids: &[&str], links: &Links) -> Result<ModuleSqlPool, String> {
        let modules: Vec<(String, SqlSession)> = ids
            .iter()
            .map(|m| (m.to_string(), SqlSession::new()))
            .collect();
        ModuleSqlPool::open_linked(&ModuleSqlConfig::new(&self.login_url), &modules, links)
    }

    /// Whether `group` may do `what` on a column of a relation, by the catalogue.
    fn column_right(&self, group: &str, table: &str, column: &str, what: &str) -> bool {
        self.admin()
            .query_one(
                "SELECT has_column_privilege($1, $2::text::regclass, $3, $4)",
                &[&group, &table, &column, &what],
            )
            .unwrap()
            .get(0)
    }

    fn table_right(&self, group: &str, table: &str, what: &str) -> bool {
        self.admin()
            .query_one(
                "SELECT has_table_privilege($1, $2::text::regclass, $3)",
                &[&group, &table, &what],
            )
            .unwrap()
            .get(0)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let admin = self.db.as_ref().map(|d| d.admin_url().to_string());
        self.db.take();
        if let Some(url) = admin
            && let Ok(mut c) = crate::tls::connect(&url)
        {
            for g in &self.groups {
                let _ = c.batch_execute(&format!("DROP ROLE IF EXISTS \"{g}\""));
            }
        }
    }
}

fn denied(r: Result<impl std::fmt::Debug, String>, what: &str) {
    match r {
        Ok(v) => panic!("{what} was allowed: {v:?}"),
        Err(e) => assert!(e.contains("SQLSTATE 42501"), "{what}: {e}"),
    }
}

fn reads_of(module: &str, model: &'static str, columns: &'static [&'static str]) -> Links {
    Links::new(vec![decl(module, &[SqlRead::new(model, columns)])], vec![])
}

// ---- the grants and the view ------------------------------------------------------------------

#[test]
fn the_module_role_reads_the_declared_columns_of_its_own_typed_model() {
    let Some(w) = World::new(&["a"]) else { return };
    let model = w.typed("a");
    assert_eq!(model, "a_item");
    let links = reads_of("a", "a_item", &["id", "name"]);
    // Before the sync the pool opens (the table may be made by the app that is starting) and the
    // role reads nothing of it.
    let a = w.open(&["a"], &links).unwrap_err();
    assert!(a.contains("the typed table is there and the view"), "{a}");
    let done = w.sync(&links, true).unwrap();
    assert!(
        done.granted.iter().any(|g| g.contains("select (id, name)")),
        "{done:?}"
    );
    let pool = w.open(&["a"], &links).unwrap();
    let h = pool.handle("a").unwrap();
    // By the stable name, with the search path of the module, and qualified.
    let rows = h
        .query("SELECT id, name FROM _own_a_item ORDER BY id", &[])
        .unwrap();
    let got: Vec<(String, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    assert_eq!(
        got,
        [
            ("1".to_string(), "ann".to_string()),
            ("2".to_string(), "bo".to_string())
        ]
    );
    let q = h
        .query("SELECT count(*)::int FROM mod_a._own_a_item", &[])
        .unwrap();
    assert_eq!(q[0].get::<_, i32>(0), 2);
    // And by the name of the table itself, the declared columns only.
    let t = h
        .query("SELECT name FROM public.a_item WHERE id = '2'", &[])
        .unwrap();
    assert_eq!(t[0].get::<_, String>(0), "bo");
    // A set-based statement: a table of the module's own joined with its model's rows.
    w.admin()
        .batch_execute(
            "CREATE TABLE mod_a.tag (item text PRIMARY KEY, tag text);
             INSERT INTO mod_a.tag VALUES ('1', 'x'), ('2', 'y');
             GRANT SELECT, INSERT, UPDATE, DELETE ON mod_a.tag TO \"__G__\""
                .replace("__G__", &w.group("a"))
                .as_str(),
        )
        .unwrap();
    let j = h
        .query(
            "SELECT i.name, t.tag FROM _own_a_item i JOIN tag t ON t.item = i.id ORDER BY i.id",
            &[],
        )
        .unwrap();
    assert_eq!(j.len(), 2);
    // A row that is deleted from the model is gone from the table, and so for SQL: a typed table
    // holds the live records only (a delete is a DELETE; the history is a table the role cannot
    // read).
    w.store.delete("a_item", "1").unwrap();
    let n = h.query("SELECT id FROM _own_a_item", &[]).unwrap();
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].get::<_, String>(0), "2");
}

#[test]
fn an_undeclared_column_is_refused_in_the_table_and_not_in_the_view() {
    let Some(w) = World::new(&["a"]) else { return };
    w.typed("a");
    let links = reads_of("a", "a_item", &["id", "name"]);
    w.sync(&links, true).unwrap();
    let pool = w.open(&["a"], &links).unwrap();
    let h = pool.handle("a").unwrap();
    for (col, table, view) in [
        (
            "email",
            "SELECT email FROM public.a_item",
            "SELECT email FROM _own_a_item",
        ),
        (
            "pay",
            "SELECT pay FROM public.a_item",
            "SELECT pay FROM _own_a_item",
        ),
        (
            "note",
            "SELECT note FROM public.a_item",
            "SELECT note FROM _own_a_item",
        ),
        (
            "obop_seq",
            "SELECT obop_seq FROM public.a_item",
            "SELECT obop_seq FROM _own_a_item",
        ),
    ] {
        denied(h.query(table, &[]), col);
        let e = h.query(view, &[]).unwrap_err();
        assert!(e.contains("SQLSTATE 42703"), "{col} in the view: {e}");
    }
    denied(h.query("SELECT * FROM public.a_item", &[]), "SELECT *");
    denied(
        h.query(
            "SELECT count(*) FROM public.a_item WHERE email IS NOT NULL",
            &[],
        ),
        "a column in a WHERE",
    );
    denied(
        h.query("SELECT id FROM public.a_item ORDER BY pay", &[]),
        "a column in an ORDER BY",
    );
    // `count(*)` over the declared columns is not a read of the others.
    assert!(h.query("SELECT count(*) FROM public.a_item", &[]).is_ok());
}

#[test]
fn it_cannot_write_the_typed_table_or_the_view_and_cannot_grant_itself_more() {
    let Some(w) = World::new(&["a"]) else { return };
    w.typed("a");
    let links = reads_of("a", "a_item", &["id", "name"]);
    w.sync(&links, true).unwrap();
    let pool = w.open(&["a"], &links).unwrap();
    let h = pool.handle("a").unwrap();
    for stmt in [
        "INSERT INTO public.a_item (id, name) VALUES ('9', 'z')",
        "UPDATE public.a_item SET name = 'q'",
        "DELETE FROM public.a_item",
        "TRUNCATE public.a_item",
        "INSERT INTO _own_a_item (id, name) VALUES ('9', 'z')",
        "UPDATE _own_a_item SET name = 'q'",
        "DELETE FROM _own_a_item",
        "CREATE VIEW wide AS SELECT * FROM public.a_item",
        "CREATE TABLE copy AS SELECT id, name FROM public.a_item",
        "ALTER TABLE public.a_item ADD COLUMN x int",
        "DROP VIEW _own_a_item",
        "COMMENT ON VIEW _own_a_item IS 'x'",
    ] {
        denied(h.execute(stmt, &[]), stmt);
    }
    // A grant by the role itself is no grant (it holds no grant option), and a TRUNCATE of the view
    // is not a statement of a view; whatever the answer, the rights below are what decides.
    let _ = h.execute("GRANT SELECT ON public.a_item TO PUBLIC", &[]);
    let _ = h.execute("GRANT SELECT (email) ON public.a_item TO CURRENT_USER", &[]);
    let _ = h.execute("TRUNCATE _own_a_item", &[]);
    // Nothing changed.
    let n: i64 = w
        .admin()
        .query_one("SELECT count(*) FROM public.a_item", &[])
        .unwrap()
        .get(0);
    assert_eq!(n, 2);
    let g = w.group("a");
    for what in [
        "INSERT",
        "UPDATE",
        "DELETE",
        "TRUNCATE",
        "REFERENCES",
        "TRIGGER",
    ] {
        assert!(
            !w.table_right(&g, "public.a_item", what),
            "{what} on the table"
        );
        assert!(
            !w.table_right(&g, "mod_a._own_a_item", what),
            "{what} on the view"
        );
    }
    assert!(
        !w.table_right(&g, "public.a_item", "SELECT"),
        "no table-wide SELECT"
    );
    assert!(w.table_right(&g, "mod_a._own_a_item", "SELECT"));
    for col in ["id", "name"] {
        assert!(w.column_right(&g, "public.a_item", col, "SELECT"), "{col}");
        for what in ["INSERT", "UPDATE", "REFERENCES"] {
            assert!(
                !w.column_right(&g, "public.a_item", col, what),
                "{what} {col}"
            );
        }
    }
    for col in ["email", "pay", "note", "obop_seq"] {
        assert!(!w.column_right(&g, "public.a_item", col, "SELECT"), "{col}");
    }
}

#[test]
fn it_cannot_read_the_records_the_catalogue_the_history_or_another_modules_model() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    w.typed("a");
    w.typed("b");
    let links = Links::new(
        vec![
            decl("a", &[SqlRead::new("a_item", &["id", "name"])]),
            decl("b", &[SqlRead::new("b_item", &["id", "name"])]),
        ],
        vec![],
    );
    w.sync(&links, true).unwrap();
    let pool = w.open(&["a", "b"], &links).unwrap();
    let a = pool.handle("a").unwrap();
    let b = pool.handle("b").unwrap();
    for stmt in [
        "SELECT * FROM public.b_item",
        "SELECT id FROM public.b_item",
        "SELECT id FROM mod_b._own_b_item",
        "SELECT * FROM mod_b._own_b_item",
        "SELECT * FROM public.obop_record",
        "SELECT * FROM public.obop_layout",
        "SELECT * FROM public.obop_kv",
        "SELECT * FROM public.obop_counter",
    ] {
        denied(a.query(stmt, &[]), stmt);
    }
    denied(
        a.execute(
            "INSERT INTO public.obop_record (model, id, data) VALUES ('x', 'y', '{}')",
            &[],
        ),
        "a record",
    );
    for stmt in [
        "SELECT id FROM public.a_item",
        "SELECT id FROM mod_a._own_a_item",
        "SELECT * FROM public.obop_record",
    ] {
        denied(b.query(stmt, &[]), stmt);
    }
    // Each reads its own.
    assert_eq!(a.query("SELECT id FROM _own_a_item", &[]).unwrap().len(), 2);
    assert_eq!(b.query("SELECT id FROM _own_b_item", &[]).unwrap().len(), 2);
}

#[test]
fn two_modules_with_the_same_field_names_do_not_see_each_other() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    w.typed("a");
    w.typed("b");
    // The same column names in both models, both declared read.
    let links = Links::new(
        vec![
            decl("a", &[SqlRead::new("a_item", &["id", "name", "note"])]),
            decl("b", &[SqlRead::new("b_item", &["id", "name", "note"])]),
        ],
        vec![],
    );
    w.sync(&links, true).unwrap();
    let pool = w.open(&["a", "b"], &links).unwrap();
    // Module a sees `a-1` and `a-2` through its view, and the other module's view by no name.
    let a = pool.handle("a").unwrap();
    let got: Vec<String> = a
        .query("SELECT note FROM _own_a_item ORDER BY id", &[])
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(got, ["a-1", "a-2"]);
    let b = pool.handle("b").unwrap();
    let got: Vec<String> = b
        .query("SELECT note FROM _own_b_item ORDER BY id", &[])
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(got, ["b-1", "b-2"]);
    // b's search path does not hold a's view, and its group holds nothing of it.
    let e = b.query("SELECT note FROM _own_a_item", &[]).unwrap_err();
    assert!(e.contains("SQLSTATE 42P01"), "{e}");
    denied(
        b.query("SELECT note FROM mod_a._own_a_item", &[]),
        "a's view",
    );
    denied(
        a.query("SELECT note FROM mod_b._own_b_item", &[]),
        "b's view",
    );
    denied(a.query("SELECT note FROM public.b_item", &[]), "b's table");
}

#[test]
fn a_module_cannot_declare_the_model_of_another_module() {
    let Some(w) = World::new(&["a", "b"]) else {
        return;
    };
    w.typed("a");
    // `b` declares a read of the model `a` owns: refused by the database side too (the registry
    // refuses it when the app is made).
    let links = reads_of("b", "a_item", &["id"]);
    let e = w.sync(&links, true).unwrap_err();
    assert!(
        e.contains("belongs to the module a, and a module reads its own models only"),
        "{e}"
    );
    let g = w.group("b");
    assert!(!w.table_right(&g, "public.a_item", "SELECT"));
    assert!(!w.column_right(&g, "public.a_item", "id", "SELECT"));
}

// ---- the declaration changes ------------------------------------------------------------------

#[test]
fn the_grants_follow_the_declaration_when_a_column_is_added_and_removed() {
    let Some(w) = World::new(&["a"]) else { return };
    w.typed("a");
    let g = w.group("a");
    let view_cols = |w: &World| -> Vec<String> {
        w.admin()
            .query(
                "SELECT attname::text FROM pg_attribute WHERE attrelid = 'mod_a._own_a_item'::regclass AND attnum > 0 AND NOT attisdropped ORDER BY attnum",
                &[],
            )
            .unwrap()
            .iter()
            .map(|r| r.get(0))
            .collect()
    };
    w.sync(&reads_of("a", "a_item", &["id", "name"]), true)
        .unwrap();
    assert!(!w.column_right(&g, "public.a_item", "note", "SELECT"));
    assert_eq!(view_cols(&w), ["id", "name"]);
    // A column added: granted, and the view is replaced with the column last.
    let done = w
        .sync(&reads_of("a", "a_item", &["id", "name", "note"]), true)
        .unwrap();
    assert!(done.granted.iter().any(|g| g.contains("note")), "{done:?}");
    assert!(w.column_right(&g, "public.a_item", "note", "SELECT"));
    assert_eq!(view_cols(&w), ["id", "name", "note"]);
    // A second sync of the same declaration changes nothing.
    let again = w
        .sync(&reads_of("a", "a_item", &["id", "name", "note"]), true)
        .unwrap();
    assert_eq!(again, LinkSynced::default(), "{again:?}");
    // A column removed: revoked, and the view loses it.
    let done = w
        .sync(&reads_of("a", "a_item", &["id", "name"]), true)
        .unwrap();
    assert!(
        done.revoked
            .iter()
            .any(|r| r.contains("beyond the declared columns")),
        "{done:?}"
    );
    assert!(!w.column_right(&g, "public.a_item", "note", "SELECT"));
    assert_eq!(view_cols(&w), ["id", "name"]);
    // The model taken out of the declaration: the grants and the view go.
    let done = w
        .sync(&Links::new(vec![decl("a", &[])], vec![]), true)
        .unwrap();
    assert!(
        done.revoked
            .iter()
            .any(|r| r.contains("a_item") || r.contains("_own_a_item")),
        "{done:?}"
    );
    assert!(!w.column_right(&g, "public.a_item", "id", "SELECT"));
    let there: bool = w
        .admin()
        .query_one("SELECT to_regclass('mod_a._own_a_item') IS NOT NULL", &[])
        .unwrap()
        .get(0);
    assert!(!there, "the view is dropped");
    // A table that is not declared and was granted by hand is taken back too.
    w.admin()
        .batch_execute(&format!("GRANT SELECT (email) ON public.a_item TO \"{g}\""))
        .unwrap();
    let done = w
        .sync(&Links::new(vec![decl("a", &[])], vec![]), true)
        .unwrap();
    assert!(!done.revoked.is_empty(), "{done:?}");
    assert!(!w.column_right(&g, "public.a_item", "email", "SELECT"));
}

#[test]
fn an_object_of_the_module_that_reads_the_view_stops_a_change_that_would_leave_it_dangling() {
    let Some(w) = World::new(&["a"]) else { return };
    w.typed("a");
    w.sync(&reads_of("a", "a_item", &["id", "name"]), true)
        .unwrap();
    w.admin()
        .batch_execute("CREATE VIEW mod_a.report AS SELECT name FROM mod_a._own_a_item")
        .unwrap();
    // The column the report uses cannot be taken out of the declaration, and nothing changed.
    let e = w.sync(&reads_of("a", "a_item", &["id"]), true).unwrap_err();
    assert!(
        e.contains("cannot be changed") && e.contains("migration step"),
        "{e}"
    );
    let g = w.group("a");
    assert!(
        w.column_right(&g, "public.a_item", "name", "SELECT"),
        "rolled back"
    );
    // The whole read cannot go while the report stands.
    let e = w
        .sync(&Links::new(vec![decl("a", &[])], vec![]), true)
        .unwrap_err();
    assert!(
        e.contains("not declared any more and cannot be dropped"),
        "{e}"
    );
    assert!(
        w.column_right(&g, "public.a_item", "name", "SELECT"),
        "rolled back"
    );
    // A column added at the end does not touch the report.
    w.sync(&reads_of("a", "a_item", &["id", "name", "note"]), true)
        .unwrap();
    let pool = w
        .open(&["a"], &reads_of("a", "a_item", &["id", "name", "note"]))
        .unwrap();
    let n = pool
        .handle("a")
        .unwrap()
        .query("SELECT name FROM report", &[])
        .unwrap();
    assert_eq!(n.len(), 2);
}

#[test]
fn a_column_added_to_the_table_later_is_not_readable_until_a_person_declares_it() {
    let Some(w) = World::new(&["a"]) else { return };
    w.typed("a");
    let links = reads_of("a", "a_item", &["id", "name"]);
    w.sync(&links, true).unwrap();
    // A package update adds a field: an `ADD COLUMN` by the owner. The default privileges of the
    // database do not give a column to a role.
    w.admin()
        .batch_execute("ALTER TABLE public.a_item ADD COLUMN later text")
        .unwrap();
    let g = w.group("a");
    assert!(!w.column_right(&g, "public.a_item", "later", "SELECT"));
    w.sync(&links, true).unwrap();
    assert!(!w.column_right(&g, "public.a_item", "later", "SELECT"));
    let pool = w.open(&["a"], &links).unwrap();
    let h = pool.handle("a").unwrap();
    denied(
        h.query("SELECT later FROM public.a_item", &[]),
        "the new column",
    );
    // Declared, it is granted.
    let links2 = reads_of("a", "a_item", &["id", "name", "later"]);
    w.sync(&links2, true).unwrap();
    assert!(w.column_right(&g, "public.a_item", "later", "SELECT"));
}

#[test]
fn a_renamed_column_makes_the_sync_refuse_and_the_start_name_it() {
    let Some(w) = World::new(&["a"]) else { return };
    w.typed("a");
    let links = reads_of("a", "a_item", &["id", "name"]);
    w.sync(&links, true).unwrap();
    w.admin()
        .batch_execute("ALTER TABLE public.a_item RENAME COLUMN name TO full_name")
        .unwrap();
    // The sync names the column the table no longer has, and the grant of the table is as it was.
    let e = w.sync(&links, true).unwrap_err();
    assert!(
        e.contains("has no column name") && e.contains("breaking change"),
        "{e}"
    );
    // The start refuses: the grant followed the column to its new name, which is not declared.
    let e = w.open(&["a"], &links).unwrap_err();
    assert!(e.contains("public.a_item"), "{e}");
}

// ---- the isolation check and the start --------------------------------------------------------

#[test]
fn the_isolation_check_lets_the_declared_columns_through_and_names_a_column_more() {
    let Some(w) = World::new(&["a"]) else { return };
    w.typed("a");
    let links = reads_of("a", "a_item", &["id", "name"]);
    w.sync(&links, true).unwrap();
    let plan = links.plan(&w.login).unwrap();
    let g = w.group("a");
    let pairs = vec![(g.clone(), "mod_a".to_string())];
    let mut admin = w.admin();
    let check = |admin: &mut postgres::Client, allow: bool| {
        isolation_problems_reads(
            admin,
            &g,
            &pairs,
            false,
            &[],
            &if allow {
                plan.allowed_reads(&g)
            } else {
                vec![]
            },
        )
        .unwrap()
    };
    assert!(check(&mut admin, true).is_empty());
    // Without the allowance the same grants are a finding: the table is outside the schema.
    let p = check(&mut admin, false).join("; ");
    assert!(p.contains("public.a_item"), "{p}");
    // One column more, a write on a column, the table as a whole: each is a finding that names the
    // table even with the allowance.
    for (grant, undo) in [
        (
            "GRANT SELECT (email) ON public.a_item TO",
            "REVOKE ALL ON public.a_item FROM",
        ),
        (
            "GRANT UPDATE (name) ON public.a_item TO",
            "REVOKE ALL ON public.a_item FROM",
        ),
        (
            "GRANT INSERT (name) ON public.a_item TO",
            "REVOKE ALL ON public.a_item FROM",
        ),
        (
            "GRANT REFERENCES (id) ON public.a_item TO",
            "REVOKE ALL ON public.a_item FROM",
        ),
        (
            "GRANT SELECT ON public.a_item TO",
            "REVOKE ALL ON public.a_item FROM",
        ),
        (
            "GRANT TRUNCATE ON public.a_item TO",
            "REVOKE ALL ON public.a_item FROM",
        ),
        (
            "GRANT TRIGGER ON public.a_item TO",
            "REVOKE ALL ON public.a_item FROM",
        ),
        (
            "GRANT DELETE ON public.a_item TO",
            "REVOKE ALL ON public.a_item FROM",
        ),
    ] {
        admin.batch_execute(&format!("{grant} \"{g}\"")).unwrap();
        let p = check(&mut admin, true).join("; ");
        assert!(p.contains("public.a_item"), "{grant}: {p}");
        // The pool refuses to start on it, and says to provision.
        let e = w.open(&["a"], &links).unwrap_err();
        assert!(e.contains("public.a_item"), "{grant}: {e}");
        // The sync takes it back.
        w.sync(&links, true).unwrap();
        assert!(check(&mut admin, true).is_empty(), "{grant} is taken back");
        admin.batch_execute(&format!("{undo} \"{g}\"")).ok();
        w.sync(&links, true).unwrap();
    }
    // The allowance names a table that obop's view reads through: another table of the same name
    // that the view does not read is no match.
    admin
        .batch_execute(&format!(
            "CREATE SCHEMA other; CREATE TABLE other.a_item (id text, name text); GRANT USAGE ON SCHEMA other TO \"{g}\"; GRANT SELECT (id, name) ON other.a_item TO \"{g}\""
        ))
        .unwrap();
    let p = check(&mut admin, true).join("; ");
    assert!(p.contains("other.a_item"), "{p}");
}

#[test]
fn the_start_opens_with_the_read_and_a_write_on_the_view_is_named() {
    let Some(w) = World::new(&["a"]) else { return };
    // No typed table yet: the app that makes it must be able to start.
    let links = reads_of("a", "a_item", &["id", "name"]);
    w.open(&["a"], &links).unwrap();
    let done = w.sync(&links, false).unwrap();
    assert_eq!(done.waiting.len(), 1, "{done:?}");
    assert!(
        done.waiting[0].contains("obop storage layout apply a_item"),
        "{done:?}"
    );
    // The table is made: the view and the grants are not, and the start says so.
    w.typed("a");
    let e = w.open(&["a"], &links).unwrap_err();
    assert!(e.contains("migrate run"), "{e}");
    w.sync(&links, true).unwrap();
    w.open(&["a"], &links).unwrap();
    // The executor of a step grants the group its DML on every table and view of its schema, which
    // reaches the view; the sync that ends the run takes it back, and the start names it before.
    let g = w.group("a");
    w.admin()
        .batch_execute(&format!(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA mod_a TO \"{g}\""
        ))
        .unwrap();
    let e = w.open(&["a"], &links).unwrap_err();
    assert!(e.contains("more than SELECT on mod_a._own_a_item"), "{e}");
    let done = w.sync(&links, true).unwrap();
    assert!(
        done.revoked
            .iter()
            .any(|r| r.contains("rights beyond select")),
        "{done:?}"
    );
    w.open(&["a"], &links).unwrap();
    // The view as it is: a security_invoker view that carries obop's marker.
    let r = w
        .admin()
        .query_one(
            "SELECT reloptions::text[], obj_description('mod_a._own_a_item'::regclass, 'pg_class') FROM pg_class WHERE oid = 'mod_a._own_a_item'::regclass",
            &[],
        )
        .unwrap();
    let opts: Vec<String> = r.get(0);
    assert!(
        opts.iter().any(|o| o == "security_invoker=true"),
        "{opts:?}"
    );
    let marker: String = r.get(1);
    assert_eq!(marker, "obop: read view of the model a_item");
}

#[test]
fn a_relation_of_the_same_name_that_is_not_obops_is_never_touched() {
    let Some(w) = World::new(&["a"]) else { return };
    w.typed("a");
    w.admin()
        .batch_execute(
            "CREATE TABLE mod_a._own_a_item (x int); INSERT INTO mod_a._own_a_item VALUES (1)",
        )
        .unwrap();
    let e = w.sync(&reads_of("a", "a_item", &["id"]), true).unwrap_err();
    assert!(e.contains("is not the read view that obop makes"), "{e}");
    let n: i64 = w
        .admin()
        .query_one("SELECT count(*) FROM mod_a._own_a_item", &[])
        .unwrap()
        .get(0);
    assert_eq!(n, 1);
    // A table of that prefix is not dropped when no read is declared either.
    w.sync(&Links::new(vec![decl("a", &[])], vec![]), true)
        .unwrap();
    let n: i64 = w
        .admin()
        .query_one("SELECT count(*) FROM mod_a._own_a_item", &[])
        .unwrap()
        .get(0);
    assert_eq!(n, 1);
}

#[test]
fn provision_makes_the_read_when_the_table_is_there_and_says_so_when_it_is_not() {
    let Some(w) = World::new(&["a"]) else { return };
    let links = reads_of("a", "a_item", &["id", "name"]);
    let ids = vec!["a".to_string()];
    let lines = provision_linked(w.db().url(), &w.login, &ids, Some(&links)).unwrap();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("not on the typed layout yet")),
        "{lines:?}"
    );
    w.typed("a");
    let lines = provision_linked(w.db().url(), &w.login, &ids, Some(&links)).unwrap();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("select (id, name) on public.a_item")),
        "{lines:?}"
    );
    w.open(&["a"], &links).unwrap();
    // Provisioning again grants the group its DML on the schema again, and the view is put right.
    let lines = provision_linked(w.db().url(), &w.login, &ids, Some(&links)).unwrap();
    assert!(
        lines.iter().all(|l| !l.contains("link: select")),
        "{lines:?}"
    );
    w.open(&["a"], &links).unwrap();
}

// ---- the swap ---------------------------------------------------------------------------------

#[test]
fn a_swap_back_to_documents_is_refused_while_a_read_stands_and_the_read_comes_back_with_the_table()
{
    let Some(w) = World::new(&["a"]) else { return };
    w.typed("a");
    let links = reads_of("a", "a_item", &["id", "name"]);
    w.sync(&links, true).unwrap();
    // The way back would drop the table: refused, naming the view, with nothing changed.
    let e = w
        .store
        .layout_revert("a_item", &SwapOptions::default())
        .unwrap_err();
    assert!(
        e.contains("the table is read by mod_a._own_a_item") && e.contains("nothing was changed"),
        "{e}"
    );
    let n: i64 = w
        .admin()
        .query_one("SELECT count(*) FROM public.a_item", &[])
        .unwrap()
        .get(0);
    assert_eq!(n, 2);
    let docs: i64 = w
        .admin()
        .query_one(
            "SELECT count(*) FROM obop_record WHERE model = 'a_item'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(docs, 0);
    // The read is taken out of the module, the sync drops the view and the grants, and the way
    // back runs.
    w.sync(&Links::new(vec![decl("a", &[])], vec![]), true)
        .unwrap();
    w.store
        .layout_revert("a_item", &SwapOptions::default())
        .unwrap();
    assert!(!w.column_right(&w.group("a"), "obop_record", "id", "SELECT"));
    // A module that declares the read of a model that holds documents waits, and starts.
    let done = w.sync(&links, false).unwrap();
    assert_eq!(done.waiting.len(), 1, "{done:?}");
    w.open(&["a"], &links).unwrap();
    // The table is made again (the swap runs as the owner), and the next sync makes the read
    // again: the grants are re-applied, the view is new, and the rows are the same.
    w.store
        .layout_apply("a_item", &SwapOptions::default())
        .unwrap();
    w.sync(&links, true).unwrap();
    let pool = w.open(&["a"], &links).unwrap();
    let rows = pool
        .handle("a")
        .unwrap()
        .query("SELECT name FROM _own_a_item ORDER BY id", &[])
        .unwrap();
    let got: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
    assert_eq!(got, ["ann", "bo"]);
    let g = w.group("a");
    assert!(w.column_right(&g, "public.a_item", "name", "SELECT"));
    assert!(!w.column_right(&g, "public.a_item", "email", "SELECT"));
}
