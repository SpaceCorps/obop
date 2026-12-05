//! D99, S1: a native module that owns SQL, through a real build and a real PostgreSQL database
//! (the one `OBOP_TEST_POSTGRES_URL` names; these tests skip without it). A customer's crate in
//! miniature: an integration test is a separate crate that links the library, and the modules here
//! are written against `obop-native` and the registry only.
//!
//! What the refusals of a SQLite or memory database say, and `modules check` of such a module,
//! are in `native_build.rs`, which starts a real binary.

use obop::app::App;
use obop::{Build, BuildError, ModuleSqlConfig};
use obop_commands::Store;
use obop_native::{
    Ctx, DatabaseLocale, ModuleSql, NATIVE_API_VERSION, NativeModule, SqlExport, SqlImport,
    SqlSession,
};
use obop_registry::{FieldDef, ModelDef, Module, ModuleMeta};
use obop_storage::modsql::{group_role_of, provision};
use obop_storage::testing::{TempPath, TestDb};
use obop_types::DataClass;
use std::sync::{Arc, Mutex};

/// What a module was handed, by `register` and by `seed_demo`.
type Seen = Arc<Mutex<Vec<(&'static str, Option<ModuleSql>)>>>;

struct SqlModule {
    id: &'static str,
    noun: &'static str,
    sql: bool,
    session: SqlSession,
    exports: Vec<SqlExport>,
    imports: Vec<SqlImport>,
    seen: Seen,
}

impl SqlModule {
    fn new(id: &'static str, noun: &'static str, sql: bool, seen: &Seen) -> Self {
        Self {
            id,
            noun,
            sql,
            session: SqlSession::new(),
            exports: Vec::new(),
            imports: Vec::new(),
            seen: seen.clone(),
        }
    }

    fn exports(mut self, e: &[SqlExport]) -> Self {
        self.exports = e.to_vec();
        self
    }

    fn imports(mut self, i: &[SqlImport]) -> Self {
        self.imports = i.to_vec();
        self
    }

    fn session(mut self, session: SqlSession) -> Self {
        self.session = session;
        self
    }
}

impl NativeModule for SqlModule {
    fn native_api(&self) -> u32 {
        NATIVE_API_VERSION
    }
    fn declares_sql(&self) -> bool {
        self.sql
    }
    fn sql_session(&self) -> SqlSession {
        self.session
    }
    fn sql_exports(&self) -> Vec<SqlExport> {
        self.exports.clone()
    }
    fn sql_imports(&self) -> Vec<SqlImport> {
        self.imports.clone()
    }
    fn module(&self) -> Module {
        let group: &'static str = Box::leak(format!("{}.user", self.id).into_boxed_str());
        Module {
            id: self.id.into(),
            name: self.id.into(),
            description: "A module of a test build".into(),
            models: vec![ModelDef {
                name: self.noun,
                description: "A row of the test module",
                read_group: group,
                write_group: group,
                access: None,
                fields: vec![FieldDef::new(
                    "title",
                    "The title",
                    DataClass::None,
                    false,
                    group,
                )],
                commands: vec![],
                ext: Default::default(),
            }],
            meta: ModuleMeta::customer(
                "Example Customer AB",
                "LicenseRef-Example-Customer",
                "A module of a test build",
            )
            .with_version("0.1.0"),
            ..Module::default()
        }
    }
    fn register(&self, ctx: &Ctx) {
        ctx.dispatcher.register_crud(&self.module(), &ctx.store);
        self.seen
            .lock()
            .unwrap()
            .push(("register", ctx.sql.clone()));
    }
    fn seed_demo(&self, ctx: &Ctx) {
        self.seen.lock().unwrap().push(("seed", ctx.sql.clone()));
    }
}

fn refused(r: Result<App, BuildError>) -> String {
    match r {
        Ok(_) => panic!("the build was not refused"),
        Err(e) => e.to_string(),
    }
}

/// A scratch database with the login role that module SQL uses.
struct Pg {
    db: TestDb,
    login: String,
    login_url: String,
    groups: Vec<String>,
}

impl Pg {
    fn new() -> Option<Pg> {
        if std::env::var("OBOP_MODULE_DATABASE_URL").is_ok() {
            eprintln!("skipped: OBOP_MODULE_DATABASE_URL is set in this environment");
            return None;
        }
        let mut db = TestDb::new()?;
        let login_url = db
            .role(
                "modsql",
                "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
            )
            .unwrap();
        let login = db.role_name("modsql");
        Some(Pg {
            db,
            login,
            login_url,
            groups: Vec::new(),
        })
    }

    fn provision(&mut self, ids: &[&str]) {
        let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        provision(self.db.url(), &self.login, &ids).unwrap();
        for id in ids {
            self.groups.push(group_role_of(&self.login, &id).unwrap());
        }
    }

    fn cfg(&self) -> ModuleSqlConfig {
        ModuleSqlConfig::new(&self.login_url)
    }
}

impl Drop for Pg {
    fn drop(&mut self) {
        // The groups belong to the server, not to the database; the database goes first.
        if let Ok(mut admin) = obop_storage::tls::connect(self.db.admin_url()) {
            let _ = admin.batch_execute(&format!(
                "DROP DATABASE IF EXISTS {} WITH (FORCE)",
                self.db.name()
            ));
            for g in &self.groups {
                let _ = admin.batch_execute(&format!("DROP ROLE IF EXISTS \"{g}\""));
            }
        }
    }
}

#[test]
fn a_module_that_declares_sql_is_refused_on_memory_and_on_sqlite() {
    let seen = Seen::default();
    let build = Build::stock().module(SqlModule::new("sqlmod", "sqlmod_row", true, &seen));
    let e = refused(App::with_build(Store::new(), &build));
    assert!(
        e.starts_with("module sqlmod: declares SQL of its own")
            && e.contains("needs PostgreSQL (D99)")
            && e.contains("database is memory"),
        "{e}"
    );
    let path = TempPath::new("obop-module-sql");
    let e = refused(App::with_build(Store::open(&path.url()).unwrap(), &build));
    assert!(e.contains("database is sqlite"), "{e}");
    // Nothing was registered: the module's `register` never ran.
    assert!(seen.lock().unwrap().is_empty());
    // A module that declares no SQL is not refused, on either.
    let plain = Build::stock().module(SqlModule::new("plainmod", "plainmod_row", false, &seen));
    App::with_build(Store::new(), &plain).ok().unwrap();
    // And the settings in code do not change the refusal. A customer's binary gives them through
    // `obop::ModuleSqlConfig` alone, and changes a field after `new` (the struct is
    // non-exhaustive, so a literal is not the way).
    let mut cfg = ModuleSqlConfig::new("postgres://x:y@localhost/z");
    cfg.size = 2;
    let build = build.module_sql(cfg);
    let e = refused(App::with_build(Store::new(), &build));
    assert!(e.contains("needs PostgreSQL"), "{e}");
}

#[test]
fn a_module_that_declares_sql_is_refused_without_the_module_login() {
    let Some(pg) = Pg::new() else {
        return;
    };
    let seen = Seen::default();
    let build = Build::stock().module(SqlModule::new("sqlmod", "sqlmod_row", true, &seen));
    let store = Store::open(pg.db.url()).unwrap();
    let e = refused(App::with_build(store, &build));
    assert!(
        e.starts_with("module sqlmod:") && e.contains("OBOP_MODULE_DATABASE_URL is not set"),
        "{e}"
    );
    // A build that owns no SQL on the same database does not read the variable at all.
    let plain = Build::stock().module(SqlModule::new("plainmod", "plainmod_row", false, &seen));
    App::with_build(Store::open(pg.db.url()).unwrap(), &plain)
        .ok()
        .unwrap();
}

#[test]
fn a_module_that_declares_sql_is_refused_when_its_roles_were_not_provisioned() {
    let Some(pg) = Pg::new() else {
        return;
    };
    let seen = Seen::default();
    let build = Build::stock()
        .module(SqlModule::new("sqlmod", "sqlmod_row", true, &seen))
        .module_sql(pg.cfg());
    let e = refused(App::with_build(Store::open(pg.db.url()).unwrap(), &build));
    assert!(
        e.starts_with("module sqlmod:")
            && e.contains("missing or not granted")
            && e.contains("obop modules sql provision"),
        "{e}"
    );
    // The refusal came before the module was registered.
    assert!(seen.lock().unwrap().is_empty());
    // The login of the serving role (the test administrator, a superuser) is refused too, with
    // the reason, and the address is not in the message.
    let build = Build::stock()
        .module(SqlModule::new("sqlmod", "sqlmod_row", true, &seen))
        .module_sql(ModuleSqlConfig::new(pg.db.url()));
    let e = refused(App::with_build(Store::open(pg.db.url()).unwrap(), &build));
    assert!(
        e.contains("is a superuser") || e.contains("may create"),
        "{e}"
    );
    assert!(!e.contains(pg.db.url()), "the address is not printed");
}

#[test]
fn each_module_that_declares_sql_gets_its_own_handle_and_no_other_module_gets_one() {
    let Some(mut pg) = Pg::new() else {
        return;
    };
    pg.provision(&["alpha", "beta"]);
    let seen = Seen::default();
    let build = Build::stock()
        .module(SqlModule::new("alpha", "alpha_row", true, &seen))
        .module(SqlModule::new("beta", "beta_row", true, &seen))
        .module(SqlModule::new("gamma", "gamma_row", false, &seen))
        .module_sql(pg.cfg());
    let app = App::with_build(Store::open(pg.db.url()).unwrap(), &build).unwrap();
    let handles = |when: &str| -> Vec<Option<String>> {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|(w, _)| *w == when)
            .map(|(_, h)| h.as_ref().map(|h| h.schema().to_string()))
            .collect()
    };
    assert_eq!(
        handles("register"),
        [
            Some("mod_alpha".to_string()),
            Some("mod_beta".to_string()),
            None
        ]
    );
    // The demo data is written with the same contexts.
    app.seed_demo();
    assert_eq!(
        handles("seed"),
        [
            Some("mod_alpha".to_string()),
            Some("mod_beta".to_string()),
            None
        ]
    );
    // The handle runs as the module's own group role, in its schema, on the pool's own login.
    let alpha = seen.lock().unwrap()[0].1.clone().unwrap();
    pg.db
        .connect()
        .batch_execute("CREATE TABLE mod_alpha.t (n int); CREATE TABLE mod_beta.t (n int)")
        .unwrap();
    alpha
        .execute("INSERT INTO t (n) VALUES ($1)", &[&41i32])
        .unwrap();
    let rows = alpha
        .query("SELECT n, current_user::text FROM t", &[])
        .unwrap();
    assert_eq!(rows[0].get::<_, i32>(0), 41);
    assert_eq!(rows[0].get::<_, String>(1), alpha.role());
    assert_eq!(alpha.role(), group_role_of(&pg.login, "alpha").unwrap());
    // And it does not reach the other module's table, nor the records.
    let e = alpha.query("SELECT n FROM mod_beta.t", &[]).unwrap_err();
    assert!(e.contains("SQLSTATE 42501"), "{e}");
    let e = alpha
        .query("SELECT count(*) FROM public.obop_record", &[])
        .unwrap_err();
    assert!(e.contains("SQLSTATE 42501"), "{e}");
    // The app's own store still works as before: the records are there.
    assert!(app.store.count("party") > 0);
    drop(app);
}

#[test]
fn the_pool_settings_come_from_the_environment_names_and_not_from_the_main_pool() {
    // The names an operator uses are the ones D99 fixes; the main pool's variables do not move
    // the module pool.
    let get = |k: &str| match k {
        "OBOP_MODULE_DATABASE_URL" => Some("postgres://m:p@h/db".to_string()),
        "OBOP_DB_POOL_SIZE" => Some("33".to_string()),
        "OBOP_MODULE_DB_POOL_SIZE" => Some("3".to_string()),
        _ => None,
    };
    let c = ModuleSqlConfig::from_lookup(&get).unwrap().unwrap();
    assert_eq!(c.size, 3);
}

#[test]
fn session_settings_that_cannot_hold_are_refused_without_a_database() {
    let seen = Seen::default();
    let stockholm = SqlSession::new().time_zone("Europe/Stockholm");
    let build = Build::stock()
        .module(SqlModule::new("plainmod", "plainmod_row", false, &seen).session(stockholm));
    let e = refused(App::with_build(Store::new(), &build));
    assert!(
        e.starts_with("module plainmod: declares session settings")
            && e.contains("declares_sql() is false"),
        "{e}"
    );
    let build = Build::stock().module(
        SqlModule::new("sqlmod", "sqlmod_row", true, &seen)
            .session(SqlSession::new().date_style("ISO")),
    );
    let e = refused(App::with_build(Store::new(), &build));
    assert!(
        e.starts_with("module sqlmod: sql_session: the date style \"ISO\""),
        "{e}"
    );
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn a_module_gets_its_declared_session_and_a_database_of_another_locale_refuses_it_by_name() {
    let Some(mut pg) = Pg::new() else {
        return;
    };
    pg.provision(&["alpha", "beta"]);
    let r = pg
        .db
        .connect()
        .query_one(
            "SELECT datlocprovider::text, datcollate::text, datctype::text FROM pg_database \
             WHERE datname = current_database()",
            &[],
        )
        .unwrap();
    let provider: String = r.get(0);
    assert_eq!(provider, "c", "the test server's databases are libc");
    let collate: &'static str = Box::leak(r.get::<_, String>(1).into_boxed_str());
    let ctype: &'static str = Box::leak(r.get::<_, String>(2).into_boxed_str());
    let here = DatabaseLocale::libc(collate).ctype(ctype);
    let seen = Seen::default();
    let build = |locale: DatabaseLocale| {
        Build::stock()
            .module(
                SqlModule::new("alpha", "alpha_row", true, &seen).session(
                    SqlSession::new()
                        .time_zone("Europe/Stockholm")
                        .database_locale(here),
                ),
            )
            .module(
                SqlModule::new("beta", "beta_row", true, &seen)
                    .session(SqlSession::new().database_locale(locale)),
            )
            .module_sql(pg.cfg())
    };
    let e = refused(App::with_build(
        Store::open(pg.db.url()).unwrap(),
        &build(DatabaseLocale::libc("tlh_QO.utf8")),
    ));
    assert!(
        e.contains("module beta: declares a database of the locale")
            && e.contains("tlh_QO.utf8")
            && !e.contains("module alpha: declares"),
        "{e}"
    );
    assert!(seen.lock().unwrap().is_empty(), "nothing was registered");
    let app = App::with_build(Store::open(pg.db.url()).unwrap(), &build(here)).unwrap();
    let zones: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|(_, h)| {
            h.as_ref()
                .unwrap()
                .query("SELECT current_setting('TimeZone')", &[])
                .unwrap()[0]
                .get(0)
        })
        .collect();
    assert_eq!(zones, ["Europe/Stockholm", "UTC"]);
    drop(app);
}

// ---- reads between modules (D99 Decision 17) --------------------------------------------------

#[test]
fn declarations_between_modules_that_do_not_hold_are_refused_by_name_without_a_database() {
    let seen = Seen::default();
    let exporter = |imports: &[SqlImport]| {
        Build::stock()
            .module(
                SqlModule::new("alpha", "alpha_row", true, &seen)
                    .exports(&[SqlExport::new("rows", 1)]),
            )
            .module(SqlModule::new("beta", "beta_row", true, &seen).imports(imports))
    };
    // The exporter does not export that version.
    let e = refused(App::with_build(
        Store::new(),
        &exporter(&[SqlImport::new("alpha", "rows", 2)]),
    ));
    assert!(
        e.contains(
            "module beta: imports mod_alpha._v2_rows, but module alpha does not export _v2_rows"
        ),
        "{e}"
    );
    // A module that is not in the build, and a module that owns no SQL.
    let e = refused(App::with_build(
        Store::new(),
        &exporter(&[SqlImport::new("nobody", "rows", 1)]),
    ));
    assert!(e.contains("no module nobody of this build owns SQL"), "{e}");
    let plain = Build::stock()
        .module(SqlModule::new("plainmod", "plainmod_row", false, &seen))
        .module(
            SqlModule::new("beta", "beta_row", true, &seen)
                .imports(&[SqlImport::new("plainmod", "rows", 1)]),
        );
    let e = refused(App::with_build(Store::new(), &plain));
    assert!(
        e.contains("no module plainmod of this build owns SQL"),
        "{e}"
    );
    // A module that exports or imports and does not own SQL says so itself.
    let e = refused(App::with_build(
        Store::new(),
        &Build::stock().module(
            SqlModule::new("plainmod", "plainmod_row", false, &seen)
                .exports(&[SqlExport::new("rows", 1)]),
        ),
    ));
    assert!(
        e.starts_with("module plainmod: declares SQL exports, imports or reads")
            && e.contains("declares_sql() is false"),
        "{e}"
    );
    // Nothing was registered by any of these.
    assert!(seen.lock().unwrap().is_empty());
    // A cycle is not refused by the declarations: the next test starts an app on one.
    let both = Build::stock()
        .module(
            SqlModule::new("alpha", "alpha_row", true, &seen)
                .exports(&[SqlExport::new("rows", 1)])
                .imports(&[SqlImport::new("beta", "notes", 1)]),
        )
        .module(
            SqlModule::new("beta", "beta_row", true, &seen)
                .exports(&[SqlExport::new("notes", 1)])
                .imports(&[SqlImport::new("alpha", "rows", 1)]),
        );
    let e = refused(App::with_build(Store::new(), &both));
    assert!(
        e.contains("needs PostgreSQL"),
        "the declarations passed and the database kind is what stopped it: {e}"
    );
}

#[test]
fn an_app_starts_on_two_modules_that_read_each_other_only_with_the_grants_and_the_views() {
    let Some(mut pg) = Pg::new() else {
        return;
    };
    pg.provision(&["alpha", "beta"]);
    let seen = Seen::default();
    let build = Build::stock()
        .module(
            SqlModule::new("alpha", "alpha_row", true, &seen)
                .exports(&[SqlExport::new("rows", 1)])
                .imports(&[SqlImport::new("beta", "notes", 1)]),
        )
        .module(
            SqlModule::new("beta", "beta_row", true, &seen)
                .exports(&[SqlExport::new("notes", 1)])
                .imports(&[SqlImport::new("alpha", "rows", 1)]),
        )
        .module_sql(pg.cfg());
    // The exporters have not made their views: the start says which.
    let e = refused(App::with_build(Store::open(pg.db.url()).unwrap(), &build));
    assert!(
        e.contains("the export mod_alpha._v1_rows does not exist")
            && e.contains("the export mod_beta._v1_notes does not exist"),
        "{e}"
    );
    assert!(seen.lock().unwrap().is_empty(), "nothing was registered");
    pg.db
        .connect()
        .batch_execute(
            "CREATE TABLE mod_alpha.secret (id int, name text, pay int);
             INSERT INTO mod_alpha.secret VALUES (1, 'x', 100);
             CREATE VIEW mod_alpha._v1_rows AS SELECT id, name FROM mod_alpha.secret;
             CREATE TABLE mod_beta.mine (id int, note text);
             INSERT INTO mod_beta.mine VALUES (1, 'n');
             CREATE VIEW mod_beta._v1_notes AS SELECT id, note FROM mod_beta.mine;",
        )
        .unwrap();
    // The views are there and the grants are not: refused, with what to run.
    let e = refused(App::with_build(Store::open(pg.db.url()).unwrap(), &build));
    assert!(
        e.contains("is not granted to") && e.contains("obop modules sql provision"),
        "{e}"
    );
    // The provision of the build's own links makes them.
    let ids: Vec<String> = vec!["alpha".into(), "beta".into()];
    let links = obop_storage::modlink::Links::new(
        vec![
            obop_storage::modlink::LinkDecl {
                module: "alpha".into(),
                exports: vec![SqlExport::new("rows", 1)],
                imports: vec![SqlImport::new("beta", "notes", 1)],
                reads: Vec::new(),
            },
            obop_storage::modlink::LinkDecl {
                module: "beta".into(),
                exports: vec![SqlExport::new("notes", 1)],
                imports: vec![SqlImport::new("alpha", "rows", 1)],
                reads: Vec::new(),
            },
        ],
        vec![],
    );
    obop_storage::modsql::provision_linked(pg.db.url(), &pg.login, &ids, Some(&links)).unwrap();
    let app = App::with_build(Store::open(pg.db.url()).unwrap(), &build).unwrap();
    let handles: Vec<ModuleSql> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|(w, _)| *w == "register")
        .map(|(_, h)| h.clone().unwrap())
        .collect();
    let (alpha, beta) = (&handles[0], &handles[1]);
    assert_eq!(
        beta.query("SELECT name FROM mod_alpha._v1_rows", &[])
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        alpha
            .query("SELECT note FROM mod_beta._v1_notes", &[])
            .unwrap()
            .len(),
        1
    );
    for (who, sql) in [
        (beta, "SELECT * FROM mod_alpha.secret"),
        (alpha, "SELECT * FROM mod_beta.mine"),
    ] {
        let e = who.query(sql, &[]).unwrap_err();
        assert!(e.contains("SQLSTATE 42501"), "{sql}: {e}");
    }
    drop(app);
    // The same database, a build that no longer declares the import: the grant that is left is
    // refused at start and a provision takes it back.
    let narrower = Build::stock()
        .module(
            SqlModule::new("alpha", "alpha_row", true, &Seen::default())
                .exports(&[SqlExport::new("rows", 1)]),
        )
        .module(SqlModule::new("beta", "beta_row", true, &Seen::default()))
        .module_sql(pg.cfg());
    let e = refused(App::with_build(
        Store::open(pg.db.url()).unwrap(),
        &narrower,
    ));
    assert!(e.contains("outside its own schema"), "{e}");
}

// ---- D99 Decision 18 (S5): a module's SQL reads the typed tables of its own models -------------

/// A module with one model, in its own typed table or not, with a plain field, a personal one and a
/// secret one, and the reads it declares.
struct ReadModule {
    id: &'static str,
    noun: &'static str,
    sql: bool,
    typed: bool,
    reads: Vec<obop_native::SqlRead>,
    seen: Seen,
}

impl ReadModule {
    fn new(id: &'static str, noun: &'static str, seen: &Seen) -> Self {
        Self {
            id,
            noun,
            sql: true,
            typed: true,
            reads: Vec::new(),
            seen: seen.clone(),
        }
    }

    fn reads(mut self, r: &[obop_native::SqlRead]) -> Self {
        self.reads = r.to_vec();
        self
    }

    fn document(mut self) -> Self {
        self.typed = false;
        self
    }

    fn no_sql(mut self) -> Self {
        self.sql = false;
        self
    }
}

impl NativeModule for ReadModule {
    fn native_api(&self) -> u32 {
        NATIVE_API_VERSION
    }
    fn declares_sql(&self) -> bool {
        self.sql
    }
    fn sql_reads(&self) -> Vec<obop_native::SqlRead> {
        self.reads.clone()
    }
    fn module(&self) -> Module {
        // The layout is declared with the names of the native API only, as a customer's crate does.
        use obop_native::{IdDefault, IdType, PgType, TypedField, TypedSpec};
        let group: &'static str = Box::leak(format!("{}.user", self.id).into_boxed_str());
        let mut model = ModelDef {
            name: self.noun,
            description: "A row of the test module",
            read_group: group,
            write_group: group,
            access: None,
            fields: vec![
                FieldDef::new("title", "The title", DataClass::None, false, group),
                FieldDef::new("email", "An address", DataClass::Internal, true, group),
                FieldDef::new("token", "A secret", DataClass::Secret, false, group),
            ],
            commands: vec![],
            ext: Default::default(),
        };
        if self.typed {
            let spec = TypedSpec::new(
                self.noun,
                IdType::Text,
                IdDefault::None,
                ["title", "email", "token"]
                    .iter()
                    .map(|n| TypedField::new(n, PgType::Text))
                    .collect(),
                vec![],
            )
            .unwrap();
            model = model.with_typed(spec);
        }
        Module {
            id: self.id.into(),
            name: self.id.into(),
            description: "A module of a test build".into(),
            models: vec![model],
            meta: ModuleMeta::customer(
                "Example Customer AB",
                "LicenseRef-Example-Customer",
                "A module of a test build",
            )
            .with_version("0.1.0"),
            ..Module::default()
        }
    }
    fn register(&self, ctx: &Ctx) {
        ctx.dispatcher.register_crud(&self.module(), &ctx.store);
        self.seen
            .lock()
            .unwrap()
            .push(("register", ctx.sql.clone()));
    }
}

#[test]
fn reads_that_do_not_hold_are_refused_by_module_and_model_without_a_database() {
    use obop_native::SqlRead;
    let seen = Seen::default();
    let one = |m: ReadModule| refused(App::with_build(Store::new(), &Build::stock().module(m)));
    // A model on the document layout has no table with columns.
    let e = one(ReadModule::new("alpha", "alpha_row", &seen)
        .document()
        .reads(&[SqlRead::new("alpha_row", &["id", "title"])]));
    assert!(
        e.contains(
            "module alpha: the read of the model \"alpha_row\": the model is on the document layout"
        ),
        "{e}"
    );
    // A secret column is never readable, whatever the lists say.
    let e = one(ReadModule::new("alpha", "alpha_row", &seen)
        .reads(&[SqlRead::new("alpha_row", &["id", "token"])]));
    assert!(
        e.contains("module alpha: the read of the model \"alpha_row\": \"token\" is of the data class secret"),
        "{e}"
    );
    let e = one(
        ReadModule::new("alpha", "alpha_row", &seen)
            .reads(&[SqlRead::new("alpha_row", &["id"]).with_personal(&["token"])]),
    );
    assert!(e.contains("\"token\" is of the data class secret"), "{e}");
    // A personal column must be named as personal, and only a personal one.
    let e = one(ReadModule::new("alpha", "alpha_row", &seen)
        .reads(&[SqlRead::new("alpha_row", &["id", "email"])]));
    assert!(
        e.contains("\"email\" is personal or sensitive data") && e.contains("with_personal"),
        "{e}"
    );
    let e = one(
        ReadModule::new("alpha", "alpha_row", &seen)
            .reads(&[SqlRead::new("alpha_row", &["id"]).with_personal(&["title"])]),
    );
    assert!(
        e.contains("\"title\" is not personal, sensitive or in a field group of its own"),
        "{e}"
    );
    // A model that is not the module's own, and a column that is not one.
    let e =
        one(ReadModule::new("alpha", "alpha_row", &seen)
            .reads(&[SqlRead::new("beta_row", &["id"])]));
    assert!(
        e.contains("\"beta_row\" is not a model of this module"),
        "{e}"
    );
    let e = one(ReadModule::new("alpha", "alpha_row", &seen)
        .reads(&[SqlRead::new("alpha_row", &["id", "nope"])]));
    assert!(
        e.contains("\"nope\" is not a column of the model's table"),
        "{e}"
    );
    // A module that reads and does not own SQL says so.
    let e = one(ReadModule::new("alpha", "alpha_row", &seen)
        .no_sql()
        .reads(&[SqlRead::new("alpha_row", &["id"])]));
    assert!(
        e.starts_with("module alpha: declares SQL exports, imports or reads")
            && e.contains("declares_sql() is false"),
        "{e}"
    );
    assert!(seen.lock().unwrap().is_empty(), "nothing was registered");
    // A declaration that holds passes, and the database kind is what stops it.
    let e = one(
        ReadModule::new("alpha", "alpha_row", &seen).reads(&[SqlRead::new(
            "alpha_row",
            &["id", "title"],
        )
        .with_personal(&["email"])]),
    );
    assert!(e.contains("needs PostgreSQL"), "{e}");
}

#[test]
fn an_app_reads_its_own_typed_model_once_the_view_and_the_grants_are_made() {
    use obop_native::SqlRead;
    let Some(mut pg) = Pg::new() else {
        return;
    };
    pg.provision(&["alpha"]);
    let seen = Seen::default();
    let build = Build::stock()
        .module(
            ReadModule::new("alpha", "alpha_row", &seen).reads(&[SqlRead::new(
                "alpha_row",
                &["id", "title"],
            )
            .with_personal(&["email"])]),
        )
        .module_sql(pg.cfg());
    // No table yet: the app starts, and makes the table.
    let app = App::with_build(Store::open(pg.db.url()).unwrap(), &build).unwrap();
    drop(app);
    // The table is there and the view is not: the next start says what to run.
    let e = refused(App::with_build(Store::open(pg.db.url()).unwrap(), &build));
    assert!(
        e.contains("the typed table is there and the view mod_alpha._own_alpha_row is not")
            && e.contains("obop migrate run"),
        "{e}"
    );
    // The provision of the build's own declarations makes the grants and the view.
    let ids: Vec<String> = vec!["alpha".into()];
    let links = obop_storage::modlink::Links::new(
        vec![obop_storage::modlink::LinkDecl {
            module: "alpha".into(),
            exports: Vec::new(),
            imports: Vec::new(),
            reads: vec![SqlRead::new("alpha_row", &["id", "title"]).with_personal(&["email"])],
        }],
        vec![],
    );
    let lines =
        obop_storage::modsql::provision_linked(pg.db.url(), &pg.login, &ids, Some(&links)).unwrap();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("select (id, title, email) on public.alpha_row to")),
        "{lines:?}"
    );
    let store = Store::open(pg.db.url()).unwrap();
    let app = App::with_build(store.clone(), &build).unwrap();
    let handle = seen
        .lock()
        .unwrap()
        .iter()
        .rfind(|(w, _)| *w == "register")
        .and_then(|(_, h)| h.clone())
        .unwrap();
    let mut rec = serde_json::Map::new();
    rec.insert("title".into(), "t1".into());
    rec.insert("email".into(), "a@example.test".into());
    rec.insert("token".into(), "TOKEN-1".into());
    store.backend().insert("alpha_row", "r1", &rec).unwrap();
    let rows = handle
        .query("SELECT id, title, email FROM _own_alpha_row", &[])
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<_, String>(1), "t1");
    // The secret column is in the table and not in the module's reach, by name or by `*`.
    for sql in [
        "SELECT token FROM public.alpha_row",
        "SELECT * FROM public.alpha_row",
    ] {
        let e = handle.query(sql, &[]).unwrap_err();
        assert!(e.contains("SQLSTATE 42501"), "{sql}: {e}");
    }
    let e = handle
        .query("SELECT token FROM _own_alpha_row", &[])
        .unwrap_err();
    assert!(e.contains("SQLSTATE 42703"), "{e}");
    drop(app);
    // A build that declares one column fewer than the group holds is refused at start, naming the
    // table: a grant that is left over is a hole, and `obop migrate run` takes it back.
    let narrower = Build::stock()
        .module(
            ReadModule::new("alpha", "alpha_row", &Seen::default())
                .reads(&[SqlRead::new("alpha_row", &["id", "title"])]),
        )
        .module_sql(pg.cfg());
    let e = refused(App::with_build(
        Store::open(pg.db.url()).unwrap(),
        &narrower,
    ));
    assert!(
        e.contains("public.alpha_row, outside its own schema"),
        "{e}"
    );
}
