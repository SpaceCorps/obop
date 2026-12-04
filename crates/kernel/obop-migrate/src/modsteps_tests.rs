//! D99, S2: module-owned SQL migration steps. The tests that need a server run on the one
//! `OBOP_TEST_POSTGRES_URL` names (PostgreSQL 18 in CI), in a scratch database with login roles of
//! its own, and skip without it. The tests of the numbering, the lint messages and the checksum
//! need none.

use crate::modsteps::{ModuleMigration, ModuleSteps};
use crate::tests::{marking, mem, ring};
use crate::{EntryStatus, Migrator, RunOptions, ddl, ledger};
use obop_storage::modsql::{DatabaseLocale, SqlSession, group_role_of, provision};
use obop_storage::testing::TestDb;
use obop_storage::{Backend, Fields, Op};
use serde_json::Value as J;
use std::sync::Arc;
use std::time::Duration;

const CREATE: &str = "
CREATE TABLE {schema}.notice (
    id bigserial PRIMARY KEY,
    title text NOT NULL,
    body text
);
INSERT INTO {schema}.notice (title) VALUES ('first');
";

fn step1() -> ModuleMigration {
    ModuleMigration::sql("create the notice table", CREATE).tables(&["notice"])
}

fn step2() -> ModuleMigration {
    ModuleMigration::sql(
        "add a column",
        "ALTER TABLE {schema}.notice ADD COLUMN pinned boolean NOT NULL DEFAULT false;",
    )
    .tables(&["notice"])
}

fn steps(migrations: &[ModuleMigration]) -> Vec<ModuleSteps> {
    vec![ModuleSteps::new("notes", migrations).unwrap()]
}

// ---- no server --------------------------------------------------------------------------------

#[test]
fn steps_are_numbered_by_their_place_and_the_lint_names_the_step_and_the_line() {
    let s = ModuleSteps::new("notes", &[step1(), step2()]).unwrap();
    assert_eq!(s.schema, "mod_notes");
    assert_eq!(
        s.steps.iter().map(|x| x.version).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(s.latest(), 2);
    assert_eq!(
        s.steps[0].texts()[0].lines().next().unwrap(),
        "CREATE TABLE mod_notes.notice ("
    );
    assert_eq!(s.steps[1].ddl, ddl::Class::Instant);
    assert_eq!(s.steps[0].ddl, ddl::Class::Instant, "a new table and a row");

    let bad = ModuleMigration::sql(
        "grant it",
        "CREATE TABLE {schema}.a (id int);\nGRANT ALL ON {schema}.a TO PUBLIC;",
    );
    let e = ModuleSteps::new("notes", &[step1(), bad]).unwrap_err();
    assert!(
        e.contains("migration 0002 (grant it): line 2 [grant]"),
        "{e}"
    );
    let e = ModuleSteps::new("notes", &[ModuleMigration::sql("x", "SELECT 1")]).unwrap_err();
    assert!(e.contains("migration 0001 (x)"), "{e}");
    // A step that is not compatible with the previous release says so, as a core step must.
    let mut incompatible = step2();
    incompatible.compat_n_minus_1 = false;
    let e = ModuleSteps::new("notes", &[incompatible]).unwrap_err();
    assert!(e.contains("declare downtime"), "{e}");
    assert!(ModuleSteps::new("notes", &[step2().needs_downtime()]).is_ok());
    // Names the schema could not carry.
    for bad in ["", "Notes", "a__b", "1a", "a-b"] {
        assert!(ModuleSteps::new(bad, &[step1()]).is_err(), "{bad:?}");
    }
    let e = ModuleSteps::new("notes", &[step2().tables(&["a.b"])]).unwrap_err();
    assert!(e.contains("bare name"), "{e}");
}

#[test]
fn the_checksum_follows_the_statements_and_not_the_comments_or_the_layout() {
    let sum = |sql: &'static str| {
        ModuleSteps::new("notes", &[ModuleMigration::sql("s", sql)])
            .unwrap()
            .steps[0]
            .checksum()
    };
    let base = sum("CREATE TABLE {schema}.t (id int);");
    assert_eq!(
        base,
        sum("-- a new comment\n\n   CREATE TABLE {schema}.t (id int);   \n"),
        "comments, blank lines and indentation are not a change"
    );
    assert_ne!(base, sum("CREATE TABLE {schema}.t (id bigint);"));
    assert_ne!(base, sum("CREATE TABLE {schema}.u (id int);"));
    // The kind, the name, the class and the tables are part of the step.
    let t = |m: ModuleMigration| ModuleSteps::new("notes", &[m]).unwrap().steps[0].checksum();
    let sql = "CREATE TABLE {schema}.t (id int);";
    let b = t(ModuleMigration::sql("s", sql));
    assert_ne!(b, t(ModuleMigration::sql("renamed", sql)));
    assert_ne!(
        b,
        t(ModuleMigration::sql("s", sql).class(ledger::Class::Backfill))
    );
    assert_ne!(b, t(ModuleMigration::sql("s", sql).tables(&["t"])));
    assert_ne!(
        b,
        ModuleSteps::new("other", &[ModuleMigration::sql("s", sql)])
            .unwrap()
            .steps[0]
            .checksum(),
        "the same text in another module is another step"
    );
    assert_eq!(b.len(), 64);
}

#[test]
fn the_id_of_a_plan_without_module_steps_is_what_it_was() {
    // The text the digest was made of before module steps existed: a build with no module SQL
    // must keep the plans an operator stored with the version before.
    let digest = crate::plan::Plan::digest(2, 3, "0.2.2", &[], &[]);
    let old = ledger::sha256_hex(b"obop-plan/v1\nfrom=2\nto=3\ncore=0.2.2\n")[..16].to_string();
    assert_eq!(digest, old);
}

#[test]
fn module_steps_need_postgresql() {
    let b = mem();
    let m =
        Migrator::with_steps(b.clone(), ring(), Vec::new()).with_module_steps(steps(&[step1()]));
    let e = m.plan().unwrap_err();
    assert!(e.contains("need PostgreSQL"), "{e}");
    let e = m.run(false).unwrap_err();
    assert!(e.contains("PostgreSQL"), "{e}");
}

fn db_text(e: &postgres::Error) -> String {
    e.as_db_error()
        .map_or_else(|| e.to_string(), |d| d.message().to_string())
}

// ---- a server ---------------------------------------------------------------------------------

/// A scratch database, the module login role and the group role of `notes`.
struct World {
    db: Option<TestDb>,
    login: String,
    group: String,
    backend: Arc<dyn Backend>,
}

impl World {
    fn new(provisioned: bool) -> Option<World> {
        let mut db = TestDb::new()?;
        db.role(
            "modsql",
            "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
        )
        .unwrap();
        let login = db.role_name("modsql");
        let group = group_role_of(&login, "notes").unwrap();
        if provisioned {
            provision(db.url(), &login, &["notes".to_string()]).unwrap();
        }
        let backend = obop_storage::open(db.url()).unwrap();
        Some(World {
            db: Some(db),
            login,
            group,
            backend,
        })
    }

    fn db(&self) -> &TestDb {
        self.db.as_ref().unwrap()
    }

    fn migrator(&self, migrations: &[ModuleMigration]) -> Migrator {
        Migrator::with_steps(self.backend.clone(), ring(), Vec::new())
            .with_module_steps(steps(migrations))
            .with_module_login(Some(self.login.clone()))
            .by("test")
    }

    fn admin(&self) -> postgres::Client {
        self.db().connect()
    }

    fn count(&self, sql: &str) -> i64 {
        self.admin().query_one(sql, &[]).unwrap().get(0)
    }

    fn rows(&self) -> Vec<crate::Entry> {
        ledger::read_all(&*self.backend)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "sql")
            .collect()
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

#[test]
fn a_step_commits_with_its_ledger_row_and_the_modules_version() {
    let Some(w) = World::new(true) else { return };
    let m = w.migrator(&[step1(), step2()]);
    let before = m.module_status().unwrap();
    assert_eq!(
        (before[0].stored, before[0].latest, before[0].pending.len()),
        (0, 2, 2)
    );
    let r = m.run(false).unwrap();
    assert_eq!(
        r.module_applied.iter().map(|x| x.1).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(w.count("SELECT count(*) FROM mod_notes.notice"), 1);
    assert_eq!(
        w.count("SELECT count(*) FROM information_schema.columns WHERE table_schema = 'mod_notes' AND column_name = 'pinned'"),
        1
    );
    // The ledger row of each step, in the module's own dimension.
    let rows = w.rows();
    assert_eq!(
        rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["sql/notes/0001", "sql/notes/0002"]
    );
    let first = &rows[0];
    assert_eq!(
        (
            first.module.as_str(),
            first.kind.as_str(),
            first.step.as_str(),
            first.version
        ),
        ("notes", "sql", "0001", Some(1))
    );
    assert_eq!(first.status, EntryStatus::Applied);
    assert_eq!(first.by, "test");
    assert_eq!(first.checksum, m.module_steps()[0].steps[0].checksum());
    assert!(
        !first.role.is_empty() && first.role != "application",
        "the role that ran it: {}",
        first.role
    );
    // The module's version is one record, and the core's is untouched.
    let v = w.backend.get("obop_meta", "sql-notes").unwrap().unwrap();
    assert_eq!(v["version"], J::from(2));
    assert!(w.backend.get("obop_meta", "schema").unwrap().is_none());
    // Up to date, and a second run does nothing.
    assert!(m.module_status().unwrap()[0].pending.is_empty());
    assert!(m.run(false).unwrap().module_applied.is_empty());
    assert_eq!(w.rows().len(), 2);
    assert!(m.verify().unwrap().ok(), "{:?}", m.verify().unwrap());
    // The group role of the module can use what the owner role made, and nothing else of it.
    let mut c = w.admin();
    c.batch_execute(&format!("SET ROLE \"{}\"", w.group))
        .unwrap();
    c.batch_execute("INSERT INTO mod_notes.notice (title) VALUES ('second')")
        .unwrap();
    assert_eq!(
        c.query_one("SELECT count(*) FROM mod_notes.notice", &[])
            .unwrap()
            .get::<_, i64>(0),
        2
    );
    let e = c
        .batch_execute("CREATE TABLE mod_notes.nope (id int)")
        .unwrap_err();
    assert!(db_text(&e).contains("permission denied"), "{}", db_text(&e));
}

#[test]
fn a_failing_step_keeps_nothing_and_leaves_a_failed_row() {
    let Some(w) = World::new(true) else { return };
    w.migrator(&[step1()]).run(false).unwrap();
    let bad = ModuleMigration::sql(
        "half done",
        "CREATE TABLE {schema}.half (id int);\nINSERT INTO {schema}.missing VALUES (1);",
    );
    let m = w.migrator(&[step1(), bad]);
    let e = m.run(false).unwrap_err();
    assert!(
        e.contains("module notes sql step 0002") && e.contains("nothing of this step was kept"),
        "{e}"
    );
    assert_eq!(
        w.count(
            "SELECT count(*) FROM pg_tables WHERE schemaname = 'mod_notes' AND tablename = 'half'"
        ),
        0,
        "the first statement of the step was rolled back"
    );
    let rows = w.rows();
    assert!(
        rows.iter()
            .any(|r| r.id == "sql/notes/0001" && r.status == EntryStatus::Applied)
    );
    assert!(!rows.iter().any(|r| r.id == "sql/notes/0002"));
    let failed: Vec<_> = rows
        .iter()
        .filter(|r| r.status == EntryStatus::Failed)
        .collect();
    assert_eq!(failed.len(), 1);
    assert!(
        failed[0].id.starts_with("sql/notes/0002/failed-"),
        "{}",
        failed[0].id
    );
    assert_eq!(m.module_status().unwrap()[0].stored, 1);
    // The same failure again is the same row, counted.
    assert!(m.run(false).is_err());
    let failed: Vec<_> = w
        .rows()
        .into_iter()
        .filter(|r| r.status == EntryStatus::Failed)
        .collect();
    assert_eq!((failed.len(), failed[0].attempts), (1, 2));
}

#[test]
fn drift_stops_serve_and_verify_names_it_but_a_comment_does_not() {
    let Some(w) = World::new(true) else { return };
    w.migrator(&[step1(), step2()]).run(false).unwrap();
    // A comment is not a change.
    let commented = ModuleMigration::sql(
        "create the notice table",
        Box::leak(
            format!(
                "-- a comment that was added later

{CREATE}"
            )
            .into_boxed_str(),
        ),
    )
    .tables(&["notice"]);
    assert!(
        w.migrator(&[commented, step2()])
            .check_for_serve(false, "x")
            .unwrap()
            .is_empty()
    );
    // A changed statement is drift.
    let edited = ModuleMigration::sql(
        "create the notice table",
        "CREATE TABLE {schema}.notice (id bigserial PRIMARY KEY, title text NOT NULL, body text, extra int);",
    )
    .tables(&["notice"]);
    let m = w.migrator(&[edited, step2()]);
    let e = m.check_for_serve(true, "x").unwrap_err();
    assert!(
        e.contains("step 1 of module notes") && e.contains("was changed after it ran"),
        "{e}"
    );
    let v = m.verify().unwrap();
    assert!(!v.ok());
    assert!(
        v.problems.iter().any(|p| p.contains("of module notes")),
        "{:?}",
        v.problems
    );
    let e = m.run(false).unwrap_err();
    assert!(e.contains("was changed after it ran"), "{e}");
    // The unchanged build serves.
    assert!(
        w.migrator(&[step1(), step2()])
            .check_for_serve(false, "x")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_module_that_is_ahead_of_the_build_is_refused_everywhere() {
    let Some(w) = World::new(true) else { return };
    w.migrator(&[step1(), step2()]).run(false).unwrap();
    let older = w.migrator(&[step1()]);
    let e = older.check_for_serve(true, "x").unwrap_err();
    assert!(
        e.contains("module notes is at sql step 2") && e.contains("newer than this build (1)"),
        "{e}"
    );
    assert!(
        older
            .run(false)
            .unwrap_err()
            .contains("newer than this build")
    );
    assert!(older.plan().unwrap_err().contains("newer than this build"));
    assert!(!older.verify().unwrap().ok());
}

#[test]
fn a_server_never_runs_module_steps_not_even_with_auto_migrate() {
    let Some(w) = World::new(true) else { return };
    let m = w.migrator(&[step1()]);
    for auto in [false, true] {
        let e = m
            .check_for_serve_with(auto, "x", &RunOptions::default())
            .unwrap_err();
        assert!(
            e.contains("`obop serve` never runs them") && e.contains("obop migrate run"),
            "{e}"
        );
    }
    assert_eq!(w.rows().len(), 0, "nothing was written");
    assert_eq!(
        w.count("SELECT count(*) FROM pg_tables WHERE schemaname = 'mod_notes'"),
        0
    );
    m.run(false).unwrap();
    assert!(m.check_for_serve(false, "x").unwrap().is_empty());
}

#[test]
fn the_plan_counts_sql_tables_and_a_long_lock_on_a_big_table_needs_a_window() {
    let Some(w) = World::new(true) else { return };
    w.migrator(&[step1()]).run(false).unwrap();
    w.admin()
        .batch_execute(
            "INSERT INTO mod_notes.notice (title) SELECT 'n' || g FROM generate_series(1, 30) g",
        )
        .unwrap();
    let lock = ModuleMigration::sql(
        "make title unique",
        "CREATE UNIQUE INDEX notice_title_uq ON {schema}.notice (title);",
    )
    .tables(&["notice", "not_yet"]);
    let m = w.migrator(&[step1(), lock]).with_window_rows(10);
    let plan = m.plan().unwrap();
    assert_eq!(plan.module_steps.len(), 1);
    let s = &plan.module_steps[0];
    assert_eq!(
        (s.module.as_str(), s.version, s.kind.as_str()),
        ("notes", 2, "sql")
    );
    assert_eq!(s.ddl, ddl::Class::Blocking);
    assert_eq!(
        s.sql_tables,
        [("notice".to_string(), 31), ("not_yet".to_string(), 0)]
    );
    assert!(s.needs_window && plan.needs_window());
    assert!(
        plan.describe().contains("module notes sql step 0002"),
        "{}",
        plan.describe()
    );
    assert!(plan.describe().contains("NEEDS --window"));
    // It is kept, and found again by the id.
    m.store_plan(&plan).unwrap();
    assert_eq!(m.stored_plan(&plan.id).unwrap().unwrap(), {
        let mut p = plan.clone();
        p.created_at = m.stored_plan(&plan.id).unwrap().unwrap().created_at;
        p
    });
    // The run refuses without the window and goes with it.
    let e = m.run(false).unwrap_err();
    assert!(
        e.contains("module notes sql step 0002") && e.contains("--window"),
        "{e}"
    );
    assert_eq!(m.module_status().unwrap()[0].stored, 1);
    m.run_with(&RunOptions {
        window: true,
        ..RunOptions::default()
    })
    .unwrap();
    assert_eq!(m.module_status().unwrap()[0].stored, 2);
    // A table that is small is not a reason for a window.
    let small = w.migrator(&[step1(), step2()]).with_window_rows(1_000_000);
    assert!(!small.plan().unwrap().needs_window());
}

#[test]
fn a_dry_run_says_what_would_run_and_writes_nothing() {
    let Some(w) = World::new(true) else { return };
    let m = w.migrator(&[step1()]);
    let r = m.run(true).unwrap();
    assert_eq!(r.module_applied.len(), 1);
    assert!(
        r.module_applied[0].3.contains("would run 2 statement(s)"),
        "{:?}",
        r.module_applied
    );
    assert_eq!(w.rows().len(), 0);
    assert_eq!(
        w.count("SELECT count(*) FROM pg_tables WHERE schemaname = 'mod_notes'"),
        0
    );
}

#[test]
fn a_module_that_was_not_provisioned_is_refused_before_any_step_runs() {
    let Some(w) = World::new(false) else { return };
    let mut core = marking();
    core.truncate(1);
    let m = Migrator::with_steps(w.backend.clone(), ring(), core)
        .with_module_steps(steps(&[step1()]))
        .with_module_login(Some(w.login.clone()));
    let e = m.run(false).unwrap_err();
    assert!(
        e.contains("the schema mod_notes does not exist")
            && e.contains("obop modules sql provision"),
        "{e}"
    );
    assert!(
        w.backend.get("log", "one").unwrap().is_none(),
        "the core step did not run either: the refusal comes first"
    );
    // The schema exists but the group was never made for this login: also refused.
    w.admin().batch_execute("CREATE SCHEMA mod_notes").unwrap();
    let e = m.run(false).unwrap_err();
    assert!(
        e.contains(&format!("the group role {} does not exist", w.group)),
        "{e}"
    );
    assert_eq!(m.module_problems().unwrap().len(), 1);
}

#[test]
fn a_run_without_the_module_login_role_is_refused_before_any_step_runs() {
    let Some(w) = World::new(true) else { return };
    let mut core = marking();
    core.truncate(1);
    // The schema and the group exist, but the run was not told the login role: it would make
    // tables that the module role has no grants on, and check nothing about its reach.
    let m = Migrator::with_steps(w.backend.clone(), ring(), core)
        .with_module_steps(steps(&[step1()]))
        .by("test");
    let e = m.run(false).unwrap_err();
    assert!(e.contains("OBOP_DB_MODULE_ROLE is not set"), "{e}");
    assert_eq!(m.module_problems().unwrap().len(), 1);
    assert!(
        w.backend.get("log", "one").unwrap().is_none(),
        "the core step did not run either: the refusal comes first"
    );
    assert_eq!(w.rows().len(), 0);
    assert_eq!(
        w.count("SELECT count(*) FROM pg_tables WHERE schemaname = 'mod_notes'"),
        0
    );
}

#[test]
fn core_steps_run_first_and_then_the_modules_in_one_run() {
    let Some(w) = World::new(true) else { return };
    let mut core = marking();
    core.truncate(2);
    let m = Migrator::with_steps(w.backend.clone(), ring(), core)
        .with_module_steps(steps(&[step1()]))
        .with_module_login(Some(w.login.clone()))
        .by("test");
    let pending = Arc::new(std::sync::Mutex::new(None));
    let seen = pending.clone();
    let r = m
        .run_with(&RunOptions {
            before: Some(Arc::new(move |p| {
                *seen.lock().unwrap() = Some((p.steps.len(), p.module_steps.clone()));
                Ok(Some("backup-1".into()))
            })),
            ..RunOptions::default()
        })
        .unwrap();
    assert_eq!((r.applied.len(), r.module_applied.len()), (2, 1));
    // The hook that takes the backup is told about the module steps too, and the backup's id is
    // in the module's ledger row as it is in the core's.
    let got = pending.lock().unwrap().clone().unwrap();
    assert_eq!(got.0, 2);
    assert_eq!(got.1, [("notes".to_string(), 1, "create the notice table")]);
    assert_eq!(w.rows()[0].backup_id.as_deref(), Some("backup-1"));
    // A database that only module steps are pending in still takes the backup.
    let w2 = World::new(true).unwrap();
    let m2 = w2.migrator(&[step1()]);
    let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let c = called.clone();
    m2.run_with(&RunOptions {
        before: Some(Arc::new(move |_| {
            c.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(None)
        })),
        ..RunOptions::default()
    })
    .unwrap();
    assert!(called.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn a_concurrent_build_resumes_after_it_stopped_midway() {
    let Some(w) = World::new(true) else { return };
    w.migrator(&[step1()]).run(false).unwrap();
    // Two rows with one title: a unique index cannot be built, and PostgreSQL leaves the
    // half-built index behind, marked invalid, exactly as it does when the process is killed.
    w.admin()
        .batch_execute("INSERT INTO mod_notes.notice (title) VALUES ('first')")
        .unwrap();
    let build = ModuleMigration::concurrent(
        "unique titles",
        "CREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS notice_title_uq ON {schema}.notice (title);\nANALYZE {schema}.notice;",
    )
    .tables(&["notice"]);
    let m = w.migrator(&[step1(), build]);
    let e = m.run(false).unwrap_err();
    assert!(
        e.contains("sql step 0002") && e.contains("run the migration again to resume"),
        "{e}"
    );
    let rows = w.rows();
    let own = rows.iter().find(|r| r.id == "sql/notes/0002").unwrap();
    assert_eq!(
        own.status,
        EntryStatus::Partial,
        "written before the first statement"
    );
    assert_eq!(
        m.module_status().unwrap()[0].stored,
        1,
        "the version did not move"
    );
    assert_eq!(
        w.count("SELECT count(*) FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid WHERE c.relname = 'notice_title_uq' AND NOT i.indisvalid"),
        1,
        "the failed build left an invalid index"
    );
    let v = m.verify().unwrap();
    assert!(
        v.ok()
            && v.notes
                .iter()
                .any(|n| n.contains("was interrupted; the next run resumes it")),
        "{v:?}"
    );
    // The cause is mended, and the same run goes on from the first statement of the step.
    w.admin()
        .batch_execute("DELETE FROM mod_notes.notice WHERE id > 1")
        .unwrap();
    m.run(false).unwrap();
    assert_eq!(
        w.count("SELECT count(*) FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid WHERE c.relname = 'notice_title_uq' AND i.indisvalid"),
        1
    );
    assert_eq!(w.count("SELECT count(*) FROM pg_index WHERE NOT indisvalid AND indrelid = 'mod_notes.notice'::regclass"), 0);
    let own = w
        .rows()
        .into_iter()
        .find(|r| r.id == "sql/notes/0002")
        .unwrap();
    assert_eq!(own.status, EntryStatus::Applied);
    assert_eq!(m.module_status().unwrap()[0].stored, 2);
    assert!(m.verify().unwrap().ok());
    // The group role may use the index's table as before: the grants ran at the end of the step.
    let mut c = w.admin();
    c.batch_execute(&format!("SET ROLE \"{}\"", w.group))
        .unwrap();
    c.batch_execute("SELECT * FROM mod_notes.notice").unwrap();
}

#[test]
fn a_step_that_a_killed_process_left_partial_is_run_again_from_its_start() {
    let Some(w) = World::new(true) else { return };
    let backfill = ModuleMigration::concurrent(
        "two parts",
        "ALTER TABLE {schema}.notice ADD COLUMN IF NOT EXISTS rank int;\nUPDATE {schema}.notice SET rank = 1 WHERE rank IS NULL;",
    );
    let m = w.migrator(&[step1(), backfill]);
    // The state a kill leaves: step 1 done, step 2 recorded as started, its first statement done.
    w.migrator(&[step1()]).run(false).unwrap();
    let first = m.module_steps()[0].steps[1].clone();
    let mut row = w.rows().remove(0);
    row.id = ledger::sql_id("notes", 2);
    row.step = "0002".into();
    row.version = Some(2);
    row.name = first.name.into();
    row.checksum = first.checksum();
    row.status = EntryStatus::Partial;
    w.backend.apply(&[row.put()]).unwrap();
    w.admin()
        .batch_execute("ALTER TABLE mod_notes.notice ADD COLUMN rank int")
        .unwrap();
    assert_eq!(m.module_status().unwrap()[0].stored, 1);
    let r = m.run(false).unwrap();
    assert_eq!(r.module_applied.len(), 1);
    assert_eq!(
        w.count("SELECT count(*) FROM mod_notes.notice WHERE rank = 1"),
        1
    );
    assert_eq!(
        w.rows().iter().filter(|r| r.id == "sql/notes/0002").count(),
        1,
        "one row for the step, now applied"
    );
    assert_eq!(
        w.rows()
            .iter()
            .find(|r| r.id == "sql/notes/0002")
            .unwrap()
            .status,
        EntryStatus::Applied
    );
}

#[test]
fn a_statement_that_waits_for_a_lock_is_tried_again_and_then_given_up() {
    let Some(w) = World::new(true) else { return };
    w.migrator(&[step1()]).run(false).unwrap();
    let policy = ddl::Policy {
        lock_timeout: Duration::from_millis(150),
        statement_timeout: Duration::from_secs(30),
        max_retries: 20,
        base_backoff: Duration::from_millis(50),
        max_backoff: Duration::from_millis(200),
    };
    let m = w.migrator(&[step1(), step2()]).with_ddl_policy(policy);
    // Another session holds the table for a moment: the step waits, times out, waits again.
    let mut holder = w.admin();
    holder
        .batch_execute("BEGIN; LOCK TABLE mod_notes.notice IN ACCESS EXCLUSIVE MODE")
        .unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        holder.batch_execute("COMMIT").unwrap();
    });
    let started = std::time::Instant::now();
    m.run(false).unwrap();
    release.join().unwrap();
    assert!(
        started.elapsed() >= Duration::from_millis(600),
        "it waited for the lock"
    );
    assert_eq!(m.module_status().unwrap()[0].stored, 2);
    // A table that stays locked: the step is given up, with the lock named, and nothing is kept.
    let mut holder = w.admin();
    holder
        .batch_execute("BEGIN; LOCK TABLE mod_notes.notice IN ACCESS EXCLUSIVE MODE")
        .unwrap();
    let again = ModuleMigration::sql(
        "another column",
        "ALTER TABLE {schema}.notice ADD COLUMN other int;",
    );
    let m = w
        .migrator(&[step1(), step2(), again])
        .with_ddl_policy(ddl::Policy {
            max_retries: 2,
            ..policy
        });
    let e = m.run(false).unwrap_err();
    assert!(e.contains("lock timeout"), "{e}");
    holder.batch_execute("ROLLBACK").unwrap();
    assert_eq!(m.module_status().unwrap()[0].stored, 2);
}

#[test]
fn the_serving_role_cannot_create_in_or_read_the_module_schema() {
    let Some(mut w) = World::new(true) else {
        return;
    };
    w.migrator(&[step1()]).run(false).unwrap();
    let serving_url =
        w.db.as_mut()
            .unwrap()
            .role("serving", "NOSUPERUSER NOCREATEDB NOCREATEROLE")
            .unwrap();
    let mut c = postgres::Client::connect(&serving_url, postgres::NoTls).unwrap();
    let e = c
        .batch_execute("CREATE TABLE mod_notes.x (id int)")
        .unwrap_err();
    assert!(db_text(&e).contains("permission denied"), "{}", db_text(&e));
    let e = c
        .batch_execute("SELECT * FROM mod_notes.notice")
        .unwrap_err();
    assert!(db_text(&e).contains("permission denied"), "{}", db_text(&e));
}

#[test]
fn a_rehearsal_makes_the_schema_and_replays_the_steps_the_copy_says_have_run() {
    let Some(w) = World::new(false) else { return };
    // The copy holds the records of a database whose module is at step 1 and none of its tables.
    let mut f = Fields::new();
    f.insert("version".into(), J::from(1));
    w.backend
        .apply(&[Op::Put {
            model: "obop_meta".into(),
            id: "sql-notes".into(),
            fields: f,
        }])
        .unwrap();
    let m = Migrator::with_steps(w.backend.clone(), ring(), Vec::new())
        .with_module_steps(steps(&[step1(), step2()]))
        .by("rehearsal");
    let plan = m.plan().unwrap();
    assert_eq!(plan.module_steps.len(), 1, "only step 2 is pending");
    let r = m
        .run_with(&RunOptions {
            window: true,
            rehearsal: true,
            ..RunOptions::default()
        })
        .unwrap();
    assert_eq!(r.module_applied.len(), 1);
    assert_eq!(
        w.count("SELECT count(*) FROM information_schema.columns WHERE table_schema = 'mod_notes' AND table_name = 'notice' AND column_name = 'pinned'"),
        1,
        "step 1 was replayed, then step 2 ran"
    );
    assert_eq!(w.count("SELECT count(*) FROM mod_notes.notice"), 1);
    let rows = w.rows();
    assert_eq!(
        rows.len(),
        1,
        "a replayed step leaves no ledger row of its own"
    );
    assert_eq!(rows[0].id, "sql/notes/0002");
    assert_eq!(rows[0].by, "rehearsal");
    assert_eq!(m.module_status().unwrap()[0].stored, 2);
}

#[test]
fn the_time_of_a_sql_step_is_in_its_ledger_row() {
    let Some(w) = World::new(true) else { return };
    // A step that takes a measurable time: a table of a few hundred thousand rows.
    let slow = ModuleMigration::sql(
        "fill a table",
        "CREATE TABLE {schema}.big (id int, v text);
         INSERT INTO {schema}.big SELECT g, md5(g::text) FROM generate_series(1, 600000) g;",
    )
    .tables(&["big"]);
    let m = w.migrator(&[slow]);
    m.run(false).unwrap();
    let rows = w.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, EntryStatus::Applied);
    assert!(
        rows[0].duration_ms >= 20,
        "the step took time, the row says {} ms",
        rows[0].duration_ms
    );
    // The row is whole: the time was written to the row of the step and added no second one.
    assert_eq!(rows[0].id, "sql/notes/0001");
    assert_eq!(m.module_status().unwrap()[0].stored, 1);
}

#[test]
fn a_second_rehearsal_in_the_same_scratch_database_works_and_the_schema_is_dropped_after() {
    let Some(w) = World::new(false) else { return };
    let opts = RunOptions {
        window: true,
        rehearsal: true,
        ..RunOptions::default()
    };
    let m = Migrator::with_steps(w.backend.clone(), ring(), Vec::new())
        .with_module_steps(steps(&[step1(), step2()]))
        .by("rehearsal");
    assert_eq!(m.run_with(&opts).unwrap().module_applied.len(), 2);
    // What the scratch database does when it is given back: the records go.
    let schemas = "SELECT count(*) FROM pg_namespace WHERE nspname = 'mod_notes'";
    assert_eq!(w.count(schemas), 1);
    m.drop_rehearsal_schemas().unwrap();
    assert_eq!(w.count(schemas), 0, "nothing of the module is left");
    w.backend.import(true, &mut || Ok(None)).unwrap();
    // A second rehearsal, also when the first did not clean up (it was killed).
    assert_eq!(m.run_with(&opts).unwrap().module_applied.len(), 2);
    w.backend.import(true, &mut || Ok(None)).unwrap();
    let again = m.run_with(&opts).unwrap();
    assert_eq!(
        again.module_applied.len(),
        2,
        "the schema the last one left is replaced"
    );
}

/// What a step reads of its session: the zone, how it reads a date written as numbers, the
/// instant it takes a time without a zone for, the text of an interval, a float and a `bytea`, and
/// how it reads a backslash in a literal.
const SESSION_STEP: &str = "
CREATE TABLE {schema}.seen (n int PRIMARY KEY, v text NOT NULL);
INSERT INTO {schema}.seen (n, v) VALUES (1, current_setting('TimeZone') || ' '
    || to_char('03/04/2026'::date, 'YYYY-MM-DD') || ' '
    || to_char('2026-03-04 00:00'::timestamptz AT TIME ZONE 'UTC', 'HH24:MI') || ' | '
    || '1 day 02:00'::interval::text || ' | '
    || (0.1::float8 + 0.2::float8)::text || ' | '
    || decode('4142', 'hex')::text || ' | '
    || current_setting('standard_conforming_strings'));
";

const SESSION_BACKFILL: &str = "
INSERT INTO {schema}.seen (n, v)
SELECT 2, current_setting('TimeZone') || ' '
    || to_char('03/04/2026'::date, 'YYYY-MM-DD') || ' '
    || to_char('2026-03-04 00:00'::timestamptz AT TIME ZONE 'UTC', 'HH24:MI') || ' | '
    || '1 day 02:00'::interval::text || ' | '
    || (0.1::float8 + 0.2::float8)::text || ' | '
    || decode('4142', 'hex')::text || ' | '
    || current_setting('standard_conforming_strings')
WHERE NOT EXISTS (SELECT 1 FROM {schema}.seen WHERE n = 2);
";

/// The settings of Decision 5, each as unlike a module's as it can be, to put on a database.
const HOSTILE: [(&str, &str); 6] = [
    ("TimeZone", "'Asia/Kolkata'"),
    ("DateStyle", "'German, DMY'"),
    ("IntervalStyle", "'iso_8601'"),
    ("extra_float_digits", "-10"),
    ("bytea_output", "'escape'"),
    ("standard_conforming_strings", "off"),
];

/// What a connection of the store says of the same settings, written by a trigger on every record
/// the store writes, with the server process that served the write.
const WATCH_THE_STORE: &str = "
CREATE TABLE public.store_session (pid int, v text);
CREATE FUNCTION public.note_store_session() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO public.store_session VALUES (pg_backend_pid(), concat_ws(' | ',
        current_setting('TimeZone'), current_setting('DateStyle'),
        current_setting('IntervalStyle'), current_setting('extra_float_digits'),
        current_setting('bytea_output'), current_setting('standard_conforming_strings')));
    RETURN NEW;
END $$;
CREATE TRIGGER note_store_session AFTER INSERT OR UPDATE ON obop_record
    FOR EACH ROW EXECUTE FUNCTION public.note_store_session();
";

const AS_THE_DATABASE_SAYS: &str = "Asia/Kolkata | German, DMY | iso_8601 | -10 | escape | off";

#[test]
fn a_step_of_either_kind_runs_under_the_session_of_its_module() {
    for (session, expected) in [
        (SqlSession::new(), "UTC 2026-03-04 00:00"),
        (
            SqlSession::new()
                .time_zone("Europe/Stockholm")
                .date_style("SQL, DMY"),
            "Europe/Stockholm 2026-04-03 23:00",
        ),
    ] {
        let expected = format!("{expected} | 1 day 02:00:00 | 0.30000000000000004 | \\x4142 | on");
        let Some(w) = World::new(true) else { return };
        for (name, value) in HOSTILE {
            w.admin()
                .batch_execute(&format!(
                    "ALTER DATABASE {} SET {name} = {value}",
                    w.db().name()
                ))
                .unwrap();
        }
        let modules = vec![
            ModuleSteps::new(
                "notes",
                &[
                    ModuleMigration::sql("see the session", SESSION_STEP).tables(&["seen"]),
                    ModuleMigration::concurrent("see it again", SESSION_BACKFILL),
                ],
            )
            .unwrap()
            .with_session(session),
        ];
        // The connections of the store were opened before the database was changed or after it:
        // open the store again, so that they start with the database's settings.
        let backend = obop_storage::open(w.db().url()).unwrap();
        w.admin().batch_execute(WATCH_THE_STORE).unwrap();
        let m = Migrator::with_steps(backend.clone(), ring(), Vec::new())
            .with_module_steps(modules)
            .with_module_login(Some(w.login.clone()))
            .by("test");
        assert_eq!(m.run(false).unwrap().module_applied.len(), 2);
        let rows = w
            .admin()
            .query("SELECT v FROM mod_notes.seen ORDER BY n", &[])
            .unwrap();
        let got: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
        assert_eq!(got, [expected.clone(), expected]);
        assert!(m.verify().unwrap().ok(), "{:?}", m.verify().unwrap());
        // The settings ended with the step. The records of the run were written inside and after
        // the step's transaction by the same connections of the store; what they write from now
        // on, they write as the database says.
        let mut admin = w.admin();
        let during: Vec<i32> = admin
            .query("SELECT DISTINCT pid FROM public.store_session", &[])
            .unwrap()
            .iter()
            .map(|r| r.get(0))
            .collect();
        admin
            .batch_execute("TRUNCATE public.store_session")
            .unwrap();
        for i in 0..8 {
            backend
                .apply(&[Op::Put {
                    model: "probe.after".into(),
                    id: format!("{i}"),
                    fields: Fields::new(),
                }])
                .unwrap();
        }
        let after: Vec<(i32, String)> = admin
            .query("SELECT pid, v FROM public.store_session", &[])
            .unwrap()
            .iter()
            .map(|r| (r.get(0), r.get(1)))
            .collect();
        assert_eq!(after.len(), 8);
        assert!(
            after.iter().any(|(pid, _)| during.contains(pid)),
            "none of the connections of the run was used again"
        );
        for (_, v) in &after {
            assert_eq!(v, AS_THE_DATABASE_SAYS);
        }
    }
}

#[test]
fn a_time_zone_the_server_does_not_list_runs_no_step() {
    let Some(w) = World::new(true) else { return };
    // PostgreSQL reads the first two as POSIX rules without a word.
    for zone in ["UTC+2", "XYZ3", "Europe/Atlantis"] {
        let modules = vec![
            ModuleSteps::new(
                "notes",
                &[
                    ModuleMigration::sql("see the session", SESSION_STEP).tables(&["seen"]),
                    ModuleMigration::concurrent("see it again", SESSION_BACKFILL),
                ],
            )
            .unwrap()
            .with_session(SqlSession::new().time_zone(zone)),
        ];
        let m = Migrator::with_steps(w.backend.clone(), ring(), Vec::new())
            .with_module_steps(modules)
            .with_module_login(Some(w.login.clone()))
            .by("test");
        let problems = m.module_problems().unwrap();
        assert!(
            problems.len() == 1
                && problems[0].starts_with("module notes: declares the time zone")
                && problems[0].contains(zone)
                && problems[0].contains("pg_timezone_names"),
            "{problems:?}"
        );
        for rehearsal in [false, true] {
            let e = m
                .run_with(&RunOptions {
                    rehearsal,
                    ..RunOptions::default()
                })
                .unwrap_err();
            assert_eq!(
                e,
                format!("{} (no step was run)", problems[0]),
                "rehearsal {rehearsal}"
            );
        }
        assert!(w.rows().is_empty(), "no ledger row");
        assert_eq!(m.module_stored("notes").unwrap(), 0);
        assert_eq!(
            w.count("SELECT count(*) FROM pg_tables WHERE schemaname = 'mod_notes'"),
            0
        );
    }
}

/// What the lanes of a customer write (D99 Decision 11, amended): a partitioned table with a
/// default partition and a stored generated column, an append-only guard that a transaction-local
/// setting of the module lifts, a function that counts the rows it deleted with `GET DIAGNOSTICS`
/// and carries a function-level `SET timezone`, and a function that reads a caught error with
/// `GET STACKED DIAGNOSTICS`.
const FORMS_STEP: &str = "
CREATE TABLE {schema}.obs (
    id bigserial,
    observed_on date NOT NULL DEFAULT ((now() AT TIME ZONE 'UTC')::date),
    note text NOT NULL,
    note_len int GENERATED ALWAYS AS (length(note)) STORED,
    PRIMARY KEY (id, observed_on)
) PARTITION BY RANGE (observed_on);
CREATE TABLE {schema}.obs_2026 PARTITION OF {schema}.obs
    FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
CREATE TABLE {schema}.obs_other PARTITION OF {schema}.obs DEFAULT;
CREATE FUNCTION {schema}.obs_guard() RETURNS trigger
    LANGUAGE plpgsql SET search_path = {schema}, pg_temp
AS $$
BEGIN
    IF current_setting('mod_notes.retention', true) = 'on' THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'obs is append only';
END
$$;
CREATE TRIGGER obs_guard BEFORE DELETE ON {schema}.obs
    FOR EACH ROW EXECUTE FUNCTION {schema}.obs_guard();
CREATE FUNCTION {schema}.retain(days int) RETURNS bigint
    LANGUAGE plpgsql SET search_path = {schema}, pg_temp SET timezone = 'Europe/Stockholm'
AS $$
DECLARE n bigint;
BEGIN
    PERFORM set_config('mod_notes.retention', 'on', true);
    DELETE FROM {schema}.obs WHERE observed_on < current_date - days;
    GET DIAGNOSTICS n = ROW_COUNT;
    PERFORM set_config('mod_notes.retention', 'off', true);
    RETURN n;
END
$$;
CREATE FUNCTION {schema}.lift() RETURNS void
    LANGUAGE plpgsql SET search_path = {schema}, pg_temp
AS $$
BEGIN
    PERFORM set_config('mod_notes.retention', 'on', true);
END
$$;
CREATE FUNCTION {schema}.try_delete(p bigint) RETURNS text
    LANGUAGE plpgsql SET search_path = {schema}, pg_temp
AS $$
DECLARE msg text; ctx text;
BEGIN
    DELETE FROM {schema}.obs WHERE id = p;
    RETURN 'deleted';
EXCEPTION WHEN OTHERS THEN
    GET STACKED DIAGNOSTICS msg = MESSAGE_TEXT, ctx = PG_EXCEPTION_CONTEXT;
    RETURN msg || ' / ' || (length(ctx) > 0)::text;
END
$$;
";

#[test]
fn partitions_generated_columns_a_local_setting_and_diagnostics_run_as_the_lint_passed_them() {
    let Some(w) = World::new(true) else { return };
    let migrations = [ModuleMigration::sql("the forms", FORMS_STEP).tables(&["obs"])];
    let m = w.migrator(&migrations);
    assert_eq!(m.run(false).unwrap().module_applied.len(), 1);
    assert!(m.verify().unwrap().ok(), "{:?}", m.verify().unwrap());
    let mut c = w.admin();
    c.batch_execute(&format!("SET ROLE \"{}\"", w.group))
        .unwrap();
    c.batch_execute(
        "INSERT INTO mod_notes.obs (observed_on, note) VALUES
            ('2026-03-01', 'in the year'), (current_date - 10, 'old'), ('2090-01-01', 'far away')",
    )
    .unwrap();
    // The stored generated column, and the rows in the partitions they belong to.
    let rows = c
        .query(
            "SELECT note, note_len, tableoid::regclass::text FROM mod_notes.obs ORDER BY id",
            &[],
        )
        .unwrap();
    let got: Vec<(String, i32, String)> = rows
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect();
    assert_eq!(
        got[0],
        ("in the year".into(), 11, "mod_notes.obs_2026".into())
    );
    assert_eq!(got[2], ("far away".into(), 8, "mod_notes.obs_other".into()));
    // A plain delete meets the guard, and `GET STACKED DIAGNOSTICS` reads the error it raised.
    let e = c
        .batch_execute("DELETE FROM mod_notes.obs WHERE note = 'old'")
        .unwrap_err();
    assert_eq!(db_text(&e), "obs is append only");
    let said: String = c
        .query_one("SELECT mod_notes.try_delete(1)", &[])
        .unwrap()
        .get(0);
    assert_eq!(said, "obs is append only / true");
    // `lift()` sets the setting and returns, and the statement is its own transaction: the
    // next statement on the same connection finds the setting gone. (A session-scoped setting,
    // `false` in `set_config`, would still say `on` here; the lint refuses that.)
    c.batch_execute("SELECT mod_notes.lift()").unwrap();
    let lifted: Option<String> = c
        .query_one("SELECT current_setting('mod_notes.retention', true)", &[])
        .unwrap()
        .get(0);
    assert!(
        lifted.as_ref().is_none_or(|f| f.is_empty()),
        "a setting set with true ends with its transaction: {lifted:?}"
    );
    let mut tx = c.transaction().unwrap();
    tx.batch_execute("SELECT mod_notes.lift()").unwrap();
    let inside: Option<String> = tx
        .query_one("SELECT current_setting('mod_notes.retention', true)", &[])
        .unwrap()
        .get(0);
    assert_eq!(
        inside.as_deref(),
        Some("on"),
        "it holds inside the transaction"
    );
    tx.commit().unwrap();
    // The function sets the module's setting for its own transaction, counts with `GET
    // DIAGNOSTICS`, and the setting is gone with the transaction.
    let n: i64 = c
        .query_one("SELECT mod_notes.retain(5)", &[])
        .unwrap()
        .get(0);
    assert_eq!(n, 2, "the two rows that are more than five days old");
    let left: i64 = c
        .query_one("SELECT count(*) FROM mod_notes.obs", &[])
        .unwrap()
        .get(0);
    assert_eq!(left, 1, "the row of 2090 stays");
    let flag: Option<String> = c
        .query_one("SELECT current_setting('mod_notes.retention', true)", &[])
        .unwrap()
        .get(0);
    assert!(
        flag.as_ref().is_none_or(|f| f != "on"),
        "the setting must not outlive the call: {flag:?}"
    );
    // The function-level time zone is part of the function and does not change the session's.
    let config: Vec<String> = c
        .query_one(
            "SELECT proconfig FROM pg_proc WHERE proname = 'retain' AND pronamespace = 'mod_notes'::regnamespace",
            &[],
        )
        .unwrap()
        .get(0);
    assert!(
        config.iter().any(|x| x == "TimeZone=Europe/Stockholm"),
        "{config:?}"
    );
    let zone: String = c.query_one("SHOW timezone", &[]).unwrap().get(0);
    assert_ne!(zone, "Europe/Stockholm");
}

#[test]
fn a_rehearsal_runs_the_steps_of_either_kind_under_the_session_of_its_module() {
    let Some(w) = World::new(false) else { return };
    for (name, value) in HOSTILE {
        w.admin()
            .batch_execute(&format!(
                "ALTER DATABASE {} SET {name} = {value}",
                w.db().name()
            ))
            .unwrap();
    }
    let modules = vec![
        ModuleSteps::new(
            "notes",
            &[
                ModuleMigration::sql("see the session", SESSION_STEP).tables(&["seen"]),
                ModuleMigration::concurrent("see it again", SESSION_BACKFILL),
            ],
        )
        .unwrap()
        .with_session(
            SqlSession::new()
                .time_zone("Europe/Stockholm")
                .date_style("SQL, DMY"),
        ),
    ];
    let m = Migrator::with_steps(w.backend.clone(), ring(), Vec::new())
        .with_module_steps(modules)
        .by("rehearsal");
    let r = m
        .run_with(&RunOptions {
            window: true,
            rehearsal: true,
            ..RunOptions::default()
        })
        .unwrap();
    assert_eq!(r.module_applied.len(), 2);
    let expected =
        "Europe/Stockholm 2026-04-03 23:00 | 1 day 02:00:00 | 0.30000000000000004 | \\x4142 | on";
    let rows = w
        .admin()
        .query("SELECT v FROM mod_notes.seen ORDER BY n", &[])
        .unwrap();
    let got: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
    assert_eq!(got, [expected, expected]);
}

/// The locale this test server made the scratch database with, as a module declares it.
fn locale_of(w: &World) -> DatabaseLocale {
    let r = w
        .admin()
        .query_one(
            "SELECT datlocprovider::text, datcollate::text, datctype::text FROM pg_database              WHERE datname = current_database()",
            &[],
        )
        .unwrap();
    let provider: String = r.get(0);
    assert_eq!(provider, "c", "the test server's databases are libc");
    let collate: &'static str = Box::leak(r.get::<_, String>(1).into_boxed_str());
    let ctype: &'static str = Box::leak(r.get::<_, String>(2).into_boxed_str());
    DatabaseLocale::libc(collate).ctype(ctype)
}

#[test]
fn a_database_of_another_locale_runs_no_step_and_the_declared_one_runs_them() {
    let Some(w) = World::new(true) else { return };
    let here = locale_of(&w);
    let migrations = [
        ModuleMigration::sql("see the session", SESSION_STEP).tables(&["seen"]),
        ModuleMigration::concurrent("see it again", SESSION_BACKFILL),
    ];
    let with = |locale: DatabaseLocale| {
        Migrator::with_steps(w.backend.clone(), ring(), Vec::new())
            .with_module_steps(vec![
                ModuleSteps::new("notes", &migrations)
                    .unwrap()
                    .with_session(SqlSession::new().database_locale(locale)),
            ])
            .with_module_login(Some(w.login.clone()))
            .by("test")
    };
    // Another locale, and the same locale in another encoding: each is refused by the module's
    // name, by the plan's gate and by a run, before any step, schema object or ledger row.
    for wanted in [DatabaseLocale::libc("tlh_QO.utf8"), here.encoding("LATIN1")] {
        let m = with(wanted);
        let problems = m.module_problems().unwrap();
        assert!(
            problems.len() == 1
                && problems[0].starts_with("module notes: declares a database of the locale")
                && problems[0].contains("this database was created with ("),
            "{problems:?}"
        );
        for rehearsal in [false, true] {
            let e = m
                .run_with(&RunOptions {
                    rehearsal,
                    ..RunOptions::default()
                })
                .unwrap_err();
            assert_eq!(
                e,
                format!("{} (no step was run)", problems[0]),
                "rehearsal {rehearsal}"
            );
        }
        assert!(w.rows().is_empty(), "no ledger row");
        assert_eq!(m.module_stored("notes").unwrap(), 0);
        assert_eq!(
            w.count("SELECT count(*) FROM pg_tables WHERE schemaname = 'mod_notes'"),
            0
        );
    }
    // The database's own locale, and a module that declares none: nothing in the way.
    let m = with(here);
    assert_eq!(m.module_problems().unwrap(), Vec::<String>::new());
    assert_eq!(m.run(false).unwrap().module_applied.len(), 2);
}
