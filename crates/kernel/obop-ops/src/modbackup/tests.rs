//! D99, S3a: the round trip of a module's tables through `obop backup` and `obop restore`. The tests
//! run on the PostgreSQL server `OBOP_TEST_POSTGRES_URL` names (PostgreSQL 18 in CI), each in
//! scratch databases of its own, and skip without it.

use super::*;
use crate::backup::{self, Keys, RestoreOptions};
use obop_keys::KeyRing;
use obop_migrate::{Migrator, ModuleMigration, ModuleSteps};
use obop_storage::modsql::{ModuleSqlConfig, ModuleSqlPool, SqlSession, provision};
use obop_storage::testing::TestDb;
use obop_storage::{Fields, TableClass};
use std::path::PathBuf;

mod order;

const T0: u64 = 1_800_000_000;

const TABLES: &str = "
CREATE TABLE {schema}.notice (
    id bigserial PRIMARY KEY,
    title text NOT NULL,
    body text,
    amount numeric(24,8),
    at timestamptz,
    blob bytea,
    tags text[],
    meta jsonb
);
CREATE TABLE {schema}.line (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    notice_id bigint NOT NULL REFERENCES {schema}.notice(id),
    qty integer
);
CREATE TABLE {schema}.totals (notice_id bigint, total numeric);
CREATE MATERIALIZED VIEW {schema}.summary AS SELECT count(*) AS n FROM {schema}.notice;
";

/// The steps of the module `notes`: a step that makes tables, one that seeds a row (a restore
/// must not replay it), a build of an index, a column and a refresh.
fn migrations() -> Vec<ModuleMigration> {
    vec![
        ModuleMigration::sql("tables", TABLES).tables(&["notice", "line", "totals"]),
        ModuleMigration::sql(
            "a seeded row",
            "INSERT INTO {schema}.notice (title) VALUES ('seeded by a step');",
        ),
        ModuleMigration::concurrent(
            "an index",
            "CREATE INDEX IF NOT EXISTS notice_title ON {schema}.notice (title);",
        ),
        ModuleMigration::sql(
            "a column",
            "ALTER TABLE {schema}.notice ADD COLUMN pinned boolean NOT NULL DEFAULT false;
             REFRESH MATERIALIZED VIEW {schema}.summary;",
        ),
    ]
}

fn defs(migrations: &[ModuleMigration]) -> Vec<ModuleDef> {
    vec![ModuleDef {
        steps: ModuleSteps::new("notes", migrations).unwrap(),
        classes: vec![("totals".into(), TableClass::Cache)],
    }]
}

struct World {
    db: Option<TestDb>,
    login: String,
    login_url: String,
    group: String,
}

impl World {
    fn new(provisioned: bool) -> Option<World> {
        let mut db = TestDb::new()?;
        let login_url = db
            .role(
                "modsql",
                "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
            )
            .unwrap();
        let login = db.role_name("modsql");
        let group = group_role_of(&login, "notes").unwrap();
        if provisioned {
            provision(db.url(), &login, &["notes".to_string()]).unwrap();
        }
        Some(World {
            db: Some(db),
            login,
            login_url,
            group,
        })
    }

    /// Another database on the same server with the same login role, provisioned or not.
    fn db(&self) -> &TestDb {
        self.db.as_ref().unwrap()
    }

    fn backend(&self) -> Arc<dyn Backend> {
        obop_storage::open(self.db().url()).unwrap()
    }

    fn admin(&self) -> postgres::Client {
        self.db().connect()
    }

    fn migrator(&self, b: &Arc<dyn Backend>, migrations: &[ModuleMigration]) -> Migrator {
        Migrator::with_steps(b.clone(), KeyRing::default(), Vec::new())
            .with_module_steps(vec![ModuleSteps::new("notes", migrations).unwrap()])
            .with_module_login(Some(self.login.clone()))
            .by("test")
    }

    fn backup_side(&self, migrations: &[ModuleMigration]) -> ModuleBackup {
        let pool = ModuleSqlPool::open(
            &ModuleSqlConfig::new(&self.login_url),
            &["notes".to_string()],
        )
        .unwrap();
        ModuleBackup::new(defs(migrations), Some(self.login.clone())).with_pool(pool)
    }

    fn restore_side(&self, migrations: &[ModuleMigration]) -> ModuleBackup {
        ModuleBackup::new(defs(migrations), Some(self.login.clone()))
    }

    fn count(&self, sql: &str) -> i64 {
        self.admin().query_one(sql, &[]).unwrap().get(0)
    }

    fn facts(&self, table: &str) -> (i64, String) {
        let mut c = self.admin();
        c.batch_execute(
            "SET DateStyle = 'ISO, MDY'; SET IntervalStyle = 'postgres'; SET TimeZone = 'UTC'; \
             SET extra_float_digits = 3; SET bytea_output = 'hex'; SET lc_monetary = 'C'",
        )
        .unwrap();
        let r = c
            .query(
                &format!("SELECT md5(w.*::text) FROM ONLY mod_notes.{table} w"),
                &[],
            )
            .unwrap();
        // The digest of the backup, computed here in the test's own way: the row digests by
        // bucket (their first three hex digits), each bucket's sorted digests hashed, then the
        // bucket digests in bucket order.
        let mut buckets: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for row in &r {
            let h: String = row.get(0);
            buckets.entry(h[..3].to_string()).or_default().push(h);
        }
        let mut all = String::new();
        for (_, mut hs) in buckets {
            hs.sort();
            let b: String = c
                .query_one("SELECT md5($1::text)", &[&hs.concat()])
                .unwrap()
                .get(0);
            all.push_str(&b);
        }
        let digest: String = c.query_one("SELECT md5($1::text)", &[&all]).unwrap().get(0);
        (r.len() as i64, digest)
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

struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!(
            "obop-modbackup-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A source instance: records, the module's steps run, and rows written through the module role.
fn source(w: &World) -> Arc<dyn Backend> {
    let b = w.backend();
    for i in 0..30 {
        let f: Fields = serde_json::from_str(&format!("{{\"n\": {i}}}")).unwrap();
        b.insert("party", &format!("p{i}"), &f).unwrap();
    }
    let r = w.migrator(&b, &migrations()).run(false).unwrap();
    assert_eq!(r.module_applied.len(), 4, "{r:?}");
    let mut c = w.admin();
    c.batch_execute(
        "INSERT INTO mod_notes.notice (title, body, amount, at, blob, tags, meta)
         SELECT 'n' || g, E'a\\nb \"c\" ''d'' \\\\ ' || g, g * 1234567.12345678, '2024-03-10 01:02:03.456789+05', '\\x00ff'::bytea,
                ARRAY['x', 'y z', NULL], jsonb_build_object('g', g, 'f', g / 7.0)
         FROM generate_series(1, 2600) g;
         INSERT INTO mod_notes.line (notice_id, qty) SELECT 2 + g % 100, g FROM generate_series(1, 300) g;
         INSERT INTO mod_notes.totals SELECT id, id * 2 FROM mod_notes.notice WHERE id < 50;
         REFRESH MATERIALIZED VIEW mod_notes.summary",
    )
    .unwrap();
    b
}

fn latest() -> u64 {
    obop_migrate::steps().len() as u64
}

fn backup_of(
    src: &Arc<dyn Backend>,
    mb: Option<&ModuleBackup>,
    dir: &Dir,
) -> Result<backup::Created, String> {
    backup::create_at_with_modules(src, None, mb, 0, &dir.0, &Keys::none(), T0, &mut |_| {})
}

fn restore(
    dst: &Arc<dyn Backend>,
    mb: Option<&ModuleBackup>,
    file: &std::path::Path,
    force: bool,
) -> Result<backup::Restored, String> {
    backup::restore_with_modules(
        dst,
        None,
        mb,
        latest(),
        file,
        RestoreOptions {
            force,
            dry_run: false,
        },
        &Keys::none(),
        Vec::new(),
        &mut |_| {},
    )
}

#[test]
fn a_backup_with_module_rows_restores_into_an_empty_database_with_the_same_counts_and_digests() {
    let Some(w) = World::new(true) else { return };
    let src = source(&w);
    let dir = Dir::new();
    let mb = w.backup_side(&migrations());
    let c = backup_of(&src, Some(&mb), &dir).unwrap();
    // What the manifest says: the module, its step, the tables that are Authoritative (not the
    // Cache one), a count and a digest of each, and the sequences.
    let mm = c.manifest.modules.clone().unwrap();
    assert_eq!(mm.order, ["notes"]);
    assert_eq!(mm.versions.get("notes"), Some(&4));
    let names: Vec<&str> = mm.tables.iter().map(|t| t.table.as_str()).collect();
    assert_eq!(names, ["line", "notice"], "totals is Cache and is left out");
    assert_eq!(mm.left_out, ["mod_notes.totals"]);
    assert_eq!(mm.tables.iter().map(|t| t.rows).sum::<u64>(), 300 + 2601);
    assert_eq!(mm.sequences, 2);
    // The records are counted as they always were (the module rows are not records) and the file
    // verifies.
    assert_eq!(c.manifest.records as i64, src.total().unwrap() as i64);
    backup::verify_with(&c.data_path, &Keys::none()).unwrap();

    // A second database on the same server, provisioned and empty.
    let Some(w2) = World::new(true) else { return };
    // The login role and the group of the first world are used: the second database has its own
    // login and group, named after itself, so the restore side is built from it.
    let dst = w2.backend();
    let r = restore(
        &dst,
        Some(&w2.restore_side(&migrations())),
        &c.data_path,
        false,
    )
    .unwrap();
    assert_eq!(r.records, c.manifest.records);
    assert_eq!(r.modules.len(), 1);
    let m = &r.modules[0];
    assert_eq!((m.module.as_str(), m.version), ("notes", 4));
    assert_eq!(m.tables.len(), 2);
    assert_eq!(m.left_empty, ["mod_notes.totals (cache)"]);
    for t in ["notice", "line"] {
        assert_eq!(w2.facts(t), w.facts(t), "{t}");
    }
    // The seed row of step 2 is the backup's one row and not a second one.
    assert_eq!(
        w2.count("SELECT count(*) FROM mod_notes.notice WHERE title = 'seeded by a step'"),
        1
    );
    // A Cache table exists and is empty; a materialized view was refreshed from the rows.
    assert_eq!(w2.count("SELECT count(*) FROM mod_notes.totals"), 0);
    assert_eq!(w2.count("SELECT n FROM mod_notes.summary"), 2601);
    // The records came back: the ledger rows and the module's version say step 4, no drift, and the
    // build has nothing pending.
    let st = w2.migrator(&dst, &migrations()).module_status().unwrap();
    assert_eq!((st[0].stored, st[0].pending.len()), (4, 0));
    assert!(w2.migrator(&dst, &migrations()).verify().unwrap().ok());
    assert_eq!(dst.total().unwrap(), src.total().unwrap());
    // The index the steps made is there; the sequences continue from the source's.
    assert_eq!(
        w2.count("SELECT count(*) FROM pg_indexes WHERE schemaname = 'mod_notes' AND indexname = 'notice_title'"),
        1
    );
    let mut c2 = w2.admin();
    c2.batch_execute(&format!("SET ROLE \"{}\"", w2.group))
        .unwrap();
    let next: i64 = c2
        .query_one(
            "INSERT INTO mod_notes.notice (title) VALUES ('next') RETURNING id",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        next, 2602,
        "the sequence went on from the source's last value"
    );
}

#[test]
fn a_database_with_module_tables_is_not_backed_up_without_the_module_pool() {
    let Some(w) = World::new(true) else { return };
    let src = source(&w);
    let dir = Dir::new();
    let e = backup_of(&src, None, &dir).unwrap_err();
    assert!(e.contains("module_rows_not_backed_up"), "{e}");
    // A build that knows the modules but was given no pool is refused the same way.
    let e = backup_of(&src, Some(&w.restore_side(&migrations())), &dir).unwrap_err();
    assert!(e.contains("module_rows_not_backed_up"), "{e}");
    let left: Vec<_> = std::fs::read_dir(&dir.0).unwrap().flatten().collect();
    assert!(left.is_empty(), "no file is left behind: {left:?}");
}

#[test]
fn a_restore_refuses_before_it_writes_what_it_cannot_complete() {
    let Some(w) = World::new(true) else { return };
    let src = source(&w);
    let dir = Dir::new();
    let c = backup_of(&src, Some(&w.backup_side(&migrations())), &dir).unwrap();
    // No module steps given: the backup holds module SQL.
    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    let e = restore(&dst, None, &c.data_path, false).unwrap_err();
    assert!(e.contains("holds module SQL (notes)"), "{e}");
    assert_eq!(dst.total().unwrap(), 0, "nothing was written");
    // A build older than the backup's step.
    let e = restore(
        &dst,
        Some(&w2.restore_side(&migrations()[..2])),
        &c.data_path,
        false,
    )
    .unwrap_err();
    assert!(e.contains("newer than this build's step 2"), "{e}");
    assert_eq!(dst.total().unwrap(), 0);
    // A target whose module schema was never provisioned.
    let Some(w3) = World::new(false) else { return };
    let dst3 = w3.backend();
    let e = restore(
        &dst3,
        Some(&w3.restore_side(&migrations())),
        &c.data_path,
        false,
    )
    .unwrap_err();
    assert!(e.contains("obop modules sql provision"), "{e}");
    assert_eq!(dst3.total().unwrap(), 0);
    // A dry run checks all of it and writes nothing.
    let r = backup::restore_with_modules(
        &dst,
        None,
        Some(&w2.restore_side(&migrations())),
        latest(),
        &c.data_path,
        RestoreOptions {
            force: false,
            dry_run: true,
        },
        &Keys::none(),
        Vec::new(),
        &mut |_| {},
    )
    .unwrap();
    assert!(r.dry_run && r.modules.is_empty());
    assert_eq!(dst.total().unwrap(), 0);
    // The module login role is not named: grants and the isolation check could not run, so the
    // restore refuses before it writes (the same refusal `migrate run` makes).
    let no_role = ModuleBackup::new(defs(&migrations()), None);
    let e = restore(&dst, Some(&no_role), &c.data_path, false).unwrap_err();
    assert!(e.contains("OBOP_DB_MODULE_ROLE"), "{e}");
    assert_eq!(dst.total().unwrap(), 0, "nothing was written");
}

#[test]
fn a_target_that_holds_module_tables_needs_force_and_force_wipes_them() {
    let Some(w) = World::new(true) else { return };
    let src = source(&w);
    let dir = Dir::new();
    let c = backup_of(&src, Some(&w.backup_side(&migrations())), &dir).unwrap();
    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    let mb = w2.restore_side(&migrations());
    restore(&dst, Some(&mb), &c.data_path, false).unwrap();
    // Again, into what the first restore made.
    let e = restore(&dst, Some(&mb), &c.data_path, false).unwrap_err();
    assert!(e.contains("not empty"), "{e}");
    // Someone changed a row meanwhile; with --force the module's schema is wiped and the backup's
    // rows are what is there.
    w2.admin()
        .batch_execute(
            "DELETE FROM mod_notes.line; INSERT INTO mod_notes.notice (title) VALUES ('stray')",
        )
        .unwrap();
    let r = restore(&dst, Some(&mb), &c.data_path, true).unwrap();
    assert_eq!(r.target_records, src.total().unwrap());
    for t in ["notice", "line"] {
        assert_eq!(w2.facts(t), w.facts(t), "{t}");
    }
    assert_eq!(
        w2.count("SELECT count(*) FROM mod_notes.notice WHERE title = 'stray'"),
        0
    );
}

#[test]
fn a_step_that_is_not_the_one_the_backup_ran_stops_the_module_part_and_force_runs_it_again() {
    let Some(w) = World::new(true) else { return };
    let src = source(&w);
    let dir = Dir::new();
    let c = backup_of(&src, Some(&w.backup_side(&migrations())), &dir).unwrap();
    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    let mut other = migrations();
    other[3] = ModuleMigration::sql(
        "a column",
        "ALTER TABLE {schema}.notice ADD COLUMN pinned2 boolean;",
    );
    let e = restore(&dst, Some(&w2.restore_side(&other)), &c.data_path, false).unwrap_err();
    assert!(e.starts_with(MODULES_FAILED), "{e}");
    assert!(e.contains("not the step the backup ran"), "{e}");
    assert_eq!(
        crate::backup::error_code(&e),
        Some(MODULES_FAILED),
        "a stable code the command maps to an exit status"
    );
    // The records are in, as the message says.
    assert_eq!(dst.total().unwrap(), src.total().unwrap());
    // With the right build the same restore, with --force, completes.
    restore(
        &dst,
        Some(&w2.restore_side(&migrations())),
        &c.data_path,
        true,
    )
    .unwrap();
    assert_eq!(w2.facts("notice"), w.facts("notice"));
}

#[test]
fn a_rehearsal_style_restore_puts_the_records_back_and_leaves_the_modules_out() {
    let Some(w) = World::new(true) else { return };
    let src = source(&w);
    let dir = Dir::new();
    let c = backup_of(&src, Some(&w.backup_side(&migrations())), &dir).unwrap();
    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    let r = restore(
        &dst,
        Some(&ModuleBackup::records_only()),
        &c.data_path,
        false,
    )
    .unwrap();
    assert!(r.modules.is_empty());
    assert_eq!(dst.total().unwrap(), src.total().unwrap());
    assert_eq!(
        w2.count("SELECT count(*) FROM pg_tables WHERE schemaname = 'mod_notes'"),
        0
    );
}

#[test]
fn an_instance_without_module_sql_makes_the_backups_it_always_made() {
    let dir = Dir::new();
    let b = obop_storage::open("memory:").unwrap();
    b.insert("party", "p1", &Fields::new()).unwrap();
    let c = backup_of(&b, None, &dir).unwrap();
    assert!(c.manifest.modules.is_none());
    let text = std::fs::read_to_string(&c.manifest_path).unwrap();
    assert!(!text.contains("\"modules\""), "{text}");
    let dst = obop_storage::open("memory:").unwrap();
    let r = restore(&dst, None, &c.data_path, false).unwrap();
    assert!(r.modules.is_empty());
}

#[test]
fn a_drill_restores_the_module_tables_into_a_provisioned_scratch_database_and_empties_them_again() {
    let Some(w) = World::new(true) else { return };
    let src = source(&w);
    let dir = Dir::new();
    let c = backup_of(&src, Some(&w.backup_side(&migrations())), &dir).unwrap();
    let Some(scratch) = World::new(true) else {
        return;
    };
    let run = |modules: Option<ModuleBackup>| {
        crate::drill::run(&crate::drill::Options {
            backup: c.data_path.clone(),
            keys: Keys::none(),
            ring: KeyRing::default(),
            scratch: crate::drill::Scratch::Url {
                url: scratch.db().url().to_string(),
                keep: false,
            },
            avoid: None,
            plane: "main".into(),
            now: T0 + 60,
            migrate: true,
            modules,
        })
        .unwrap()
    };
    let r = run(Some(scratch.restore_side(&migrations())));
    let check = |r: &crate::drill::Report, name: &str| {
        r.record
            .checks
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("no check {name} in {}", r.render()))
            .clone()
    };
    assert!(r.passed(), "{}", r.render());
    let m = check(&r, "module_rows");
    assert!(m.ok, "{}", r.render());
    assert!(
        m.detail.contains("2 table(s) of 1 module(s), 2901 rows"),
        "{}",
        m.detail
    );
    assert!(
        check(&r, "restore").ok && check(&r, "content_digest").ok,
        "{}",
        r.render()
    );
    // The scratch database is empty again, module schema included: the same drill can run again.
    assert_eq!(
        scratch.count("SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'mod_notes' AND c.relkind IN ('r','p','v','m','S')"),
        0
    );
    let again = run(Some(scratch.restore_side(&migrations())));
    assert!(again.passed(), "{}", again.render());
    // Without the module steps the restore refuses, and the drill says so and fails.
    let r = run(None);
    assert!(!r.passed());
    assert!(
        check(&r, "restore").detail.contains("holds module SQL"),
        "{}",
        r.render()
    );
}

#[test]
fn a_rollback_by_backup_puts_the_module_rows_back_with_the_records() {
    let Some(w) = World::new(true) else { return };
    let src = source(&w);
    let dir = Dir::new();
    let mb = w.backup_side(&migrations());
    let c = backup_of(&src, Some(&mb), &dir).unwrap();
    let before = w.facts("notice");
    // The instance goes on: a record and module rows change.
    src.delete("party", "p1").unwrap();
    w.admin()
        .batch_execute("DELETE FROM mod_notes.line; DELETE FROM mod_notes.notice WHERE id < 100; INSERT INTO mod_notes.line (notice_id, qty) VALUES (200, 1)")
        .unwrap();
    assert_ne!(w.facts("notice"), before);
    let done = crate::gates::rollback(
        &src,
        None,
        Some(&w.restore_side(&migrations())),
        &KeyRing::default(),
        &c.data_path,
        &Keys::none(),
        "the module change was wrong",
        "operator",
        true,
        &crate::schedule::FakeClock::at(T0 + 120),
    )
    .unwrap();
    assert!(done.records > 0);
    assert_eq!(w.facts("notice"), before);
    assert!(src.get("party", "p1").unwrap().is_some());
    assert_eq!(
        w.count("SELECT count(*) FROM mod_notes.line WHERE qty = 1 AND notice_id = 200"),
        0
    );
}

fn backup_at(src: &Arc<dyn Backend>, mb: &ModuleBackup, dir: &Dir, at: u64) -> backup::Created {
    backup::create_at_with_modules(
        src,
        None,
        Some(mb),
        0,
        &dir.0,
        &Keys::none(),
        at,
        &mut |_| {},
    )
    .unwrap()
}

#[test]
fn a_restore_replays_the_modules_steps_one_to_k_and_no_further() {
    let Some(w) = World::new(true) else { return };
    let src = source(&w);
    let dir = Dir::new();
    let c = backup_of(&src, Some(&w.backup_side(&migrations())), &dir).unwrap();
    // The build that restores knows a fifth step, which the backup's instance never ran.
    let mut newer = migrations();
    newer.push(ModuleMigration::sql(
        "a later column",
        "ALTER TABLE {schema}.notice ADD COLUMN later text;",
    ));
    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    let r = restore(&dst, Some(&w2.restore_side(&newer)), &c.data_path, false).unwrap();
    assert_eq!(r.modules[0].version, 4);
    assert_eq!(
        w2.count("SELECT count(*) FROM information_schema.columns WHERE table_schema = 'mod_notes' AND table_name = 'notice' AND column_name = 'later'"),
        0,
        "step 5 was not replayed"
    );
    let st = w2.migrator(&dst, &newer).module_status().unwrap();
    assert_eq!((st[0].stored, st[0].latest), (4, 5));
    assert_eq!(
        st[0].pending.len(),
        1,
        "it is for `obop migrate run` to run"
    );
    assert_eq!(w2.facts("notice"), w.facts("notice"));
}

#[test]
fn the_digest_of_a_table_changes_when_one_row_changes_and_the_others_do_not() {
    let Some(w) = World::new(true) else { return };
    let src = source(&w);
    let dir = Dir::new();
    let mb = w.backup_side(&migrations());
    let a = backup_at(&src, &mb, &dir, T0);
    w.admin()
        .batch_execute("UPDATE mod_notes.notice SET body = body || '!' WHERE id = 1234")
        .unwrap();
    let b = backup_at(&src, &mb, &dir, T0 + 1);
    let digest = |c: &backup::Created, t: &str| {
        c.manifest
            .modules
            .as_ref()
            .unwrap()
            .tables
            .iter()
            .find(|x| x.table == t)
            .unwrap()
            .clone()
    };
    let (na, nb) = (digest(&a, "notice"), digest(&b, "notice"));
    assert_eq!(na.rows, nb.rows);
    assert_ne!(na.md5, nb.md5, "one changed row changes the digest");
    assert_eq!(digest(&a, "line"), digest(&b, "line"));
    // A restore of the first backup brings back the first digest.
    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    restore(
        &dst,
        Some(&w2.restore_side(&migrations())),
        &a.data_path,
        false,
    )
    .unwrap();
    assert_eq!(w2.facts("notice").1, na.md5);
}

fn drill_into(
    backup: &std::path::Path,
    scratch: crate::drill::Scratch,
    modules: Option<ModuleBackup>,
) -> crate::drill::Report {
    crate::drill::run(&crate::drill::Options {
        backup: backup.to_path_buf(),
        keys: Keys::none(),
        ring: KeyRing::default(),
        scratch,
        avoid: None,
        plane: "main".into(),
        now: T0 + 60,
        // The backups of these tests are at schema 0: the drill migrates the copy.
        migrate: true,
        modules,
    })
    .unwrap()
}

#[test]
fn a_drill_into_a_lent_database_whose_module_schema_holds_tables_refuses_and_leaves_them() {
    let Some(w) = World::new(true) else { return };
    let src = source(&w);
    let dir = Dir::new();
    let c = backup_of(&src, Some(&w.backup_side(&migrations())), &dir).unwrap();
    // The lent database has no record, and its module schema holds a table with rows that are
    // not the drill's.
    let Some(scratch) = World::new(true) else {
        return;
    };
    scratch
        .admin()
        .batch_execute(
            "CREATE TABLE mod_notes.note (id int); INSERT INTO mod_notes.note SELECT generate_series(1, 5)",
        )
        .unwrap();
    let r = drill_into(
        &c.data_path,
        crate::drill::Scratch::Url {
            url: scratch.db().url().to_string(),
            keep: false,
        },
        Some(scratch.restore_side(&migrations())),
    );
    assert!(!r.passed(), "{}", r.render());
    let restore = r
        .record
        .checks
        .iter()
        .find(|c| c.name == "restore")
        .unwrap();
    assert!(
        !restore.ok && restore.detail.contains("is not empty"),
        "{}",
        r.render()
    );
    // The refused drill did not touch them.
    assert_eq!(scratch.count("SELECT count(*) FROM mod_notes.note"), 5);
}

#[test]
fn a_drill_on_the_default_scratch_with_module_sql_in_the_build_passes_a_backup_without_module_rows()
{
    // No server needed: the instance is SQLite, the build has a module that owns SQL, and the
    // backup holds no module rows (a SQLite instance cannot have any).
    let dir = Dir::new();
    let b = obop_storage::open("memory:").unwrap();
    for i in 0..15 {
        b.insert("party", &format!("p{i}"), &Fields::new()).unwrap();
    }
    let c = backup_of(&b, None, &dir).unwrap();
    let modules = || Some(ModuleBackup::new(defs(&migrations()), None));
    let r = drill_into(&c.data_path, crate::drill::Scratch::TempSqlite, modules());
    assert!(r.passed(), "{}", r.render());
    assert!(
        !r.record.checks.iter().any(|c| c.name == "module_rows"),
        "{}",
        r.render()
    );
    // A restore of such a backup into SQLite with the module in the build is a plain restore.
    let dst = obop_storage::open("memory:").unwrap();
    let mb = ModuleBackup::new(defs(&migrations()), None);
    let got = restore(&dst, Some(&mb), &c.data_path, false).unwrap();
    assert!(got.modules.is_empty());
    assert_eq!(dst.total().unwrap(), 15);
    // With --force too (the module part asks nothing of a target that is not PostgreSQL).
    restore(&dst, Some(&mb), &c.data_path, true).unwrap();
    // A backup made by a build with the module, before any of its steps ran, names the module
    // and holds nothing of it: it drills and restores into SQLite too.
    let dir3 = Dir::new();
    let named_only = backup_of(&b, Some(&mb), &dir3).unwrap();
    let mm = named_only.manifest.modules.clone().unwrap();
    assert_eq!(mm.order, ["notes"]);
    assert!(mm.versions.is_empty() && mm.tables.is_empty() && mm.sequences == 0);
    let r = drill_into(
        &named_only.data_path,
        crate::drill::Scratch::TempSqlite,
        modules(),
    );
    assert!(r.passed(), "{}", r.render());
    let other = obop_storage::open("memory:").unwrap();
    restore(&other, None, &named_only.data_path, false).unwrap();
    assert_eq!(other.total().unwrap(), 15);
    // A backup that holds module rows does not go into SQLite, and says why, before it writes.
    let Some(w) = World::new(true) else { return };
    let src = source(&w);
    let dir2 = Dir::new();
    let c2 = backup_of(&src, Some(&w.backup_side(&migrations())), &dir2).unwrap();
    let sqlite = obop_storage::open("memory:").unwrap();
    let e = restore(&sqlite, Some(&mb), &c2.data_path, false).unwrap_err();
    assert!(e.contains("only be restored into PostgreSQL"), "{e}");
    assert_eq!(sqlite.total().unwrap(), 0, "nothing was written");
    let r = drill_into(&c2.data_path, crate::drill::Scratch::TempSqlite, modules());
    assert!(!r.passed(), "{}", r.render());
}

/// A backup as a build before S3a wrote it: no `modules` section and no module rows, although the
/// records say the module's steps have run. The module's schema is out of the way while the
/// backup is made, which is the only way this build leaves it out.
fn backup_without_a_modules_section(w: &World, src: &Arc<dyn Backend>, dir: &Dir) -> PathBuf {
    w.admin()
        .batch_execute("ALTER SCHEMA mod_notes RENAME TO parked")
        .unwrap();
    let c = backup_of(src, None, dir);
    w.admin()
        .batch_execute("ALTER SCHEMA parked RENAME TO mod_notes")
        .unwrap();
    let c = c.unwrap();
    assert!(c.manifest.modules.is_none());
    c.data_path
}

#[test]
fn a_backup_that_does_not_cover_a_module_leaves_its_tables_as_they_are_with_force_too() {
    let Some(w) = World::new(true) else { return };
    let src = source(&w);
    let dir = Dir::new();
    let file = backup_without_a_modules_section(&w, &src, &dir);
    let before = (w.facts("notice"), w.facts("line"));
    assert_eq!((before.0.0, before.1.0), (2601, 300));
    let left_alone = ModuleRestored {
        module: "notes".into(),
        version: 4,
        tables: Vec::new(),
        left_empty: Vec::new(),
        not_in_backup: true,
    };
    // Into the same database, which only --force replaces.
    let mb = w.restore_side(&migrations());
    let r = restore(&src, Some(&mb), &file, true).unwrap();
    assert_eq!(r.modules, std::slice::from_ref(&left_alone));
    assert_eq!((w.facts("notice"), w.facts("line")), before);
    // A rollback by such a backup is the same restore, and says what it did not put back.
    let done = crate::gates::rollback(
        &src,
        None,
        Some(&mb),
        &KeyRing::default(),
        &file,
        &Keys::none(),
        "back to the older build",
        "operator",
        true,
        &crate::schedule::FakeClock::at(T0 + 120),
    )
    .unwrap();
    assert_eq!(done.modules, std::slice::from_ref(&left_alone));
    assert_eq!((w.facts("notice"), w.facts("line")), before);
    // Into an empty provisioned database: the records go in, the schema stays empty and the
    // restore says so instead of making empty tables and calling them restored.
    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    let r = restore(&dst, Some(&w2.restore_side(&migrations())), &file, false).unwrap();
    assert_eq!(r.modules, [left_alone]);
    assert!(dst.module_tables("mod_notes").unwrap().is_empty());
}

#[test]
fn force_wipes_a_module_schema_that_holds_a_type_and_no_relation() {
    let Some(w) = World::new(true) else { return };
    let typed = vec![
        ModuleMigration::sql(
            "a type",
            "CREATE TYPE {schema}.mood AS ENUM ('calm', 'busy');",
        ),
        ModuleMigration::sql(
            "a table",
            "CREATE TABLE {schema}.m (id int PRIMARY KEY, v {schema}.mood);",
        ),
    ];
    let src = w.backend();
    w.migrator(&src, &typed).run(false).unwrap();
    w.admin()
        .batch_execute("INSERT INTO mod_notes.m VALUES (1, 'busy')")
        .unwrap();
    let dir = Dir::new();
    let c = backup_of(&src, Some(&w.backup_side(&typed)), &dir).unwrap();
    // What a restore that failed after the first step leaves: the type and no relation.
    let Some(w2) = World::new(true) else { return };
    w2.admin()
        .batch_execute("CREATE TYPE mod_notes.mood AS ENUM ('calm', 'busy')")
        .unwrap();
    let dst = w2.backend();
    let mb = w2.restore_side(&typed);
    let e = restore(&dst, Some(&mb), &c.data_path, false).unwrap_err();
    assert!(e.starts_with(MODULES_FAILED), "{e}");
    assert!(e.contains("already exists"), "{e}");
    // The command the message names completes it.
    restore(&dst, Some(&mb), &c.data_path, true).unwrap();
    assert_eq!(
        w2.count("SELECT count(*) FROM mod_notes.m WHERE id = 1 AND v = 'busy'"),
        1
    );
}

#[test]
fn a_column_named_like_a_row_alias_and_names_that_need_quotes_come_back() {
    let Some(w) = World::new(true) else { return };
    let odd = vec![ModuleMigration::sql(
        "odd names",
        "CREATE TABLE {schema}.\"Items\" (\"Id\" serial PRIMARY KEY, t text, w int, amount numeric);
         CREATE TABLE {schema}.\"Order \"\"lines\"\"\" (t int NOT NULL REFERENCES {schema}.\"Items\" (\"Id\"), note text);",
    )];
    let src = w.backend();
    w.migrator(&src, &odd).run(false).unwrap();
    w.admin()
        .batch_execute(
            "INSERT INTO mod_notes.\"Items\" (t, w, amount) VALUES ('same', 1, 1.50), ('same', 2, 2.25), (NULL, NULL, 3), (NULL, NULL, NULL);
             INSERT INTO mod_notes.\"Order \"\"lines\"\"\" VALUES (1, 'a'), (2, NULL)",
        )
        .unwrap();
    let rows = |w: &World, table: &str| -> String {
        w.admin()
            .query_one(
                &format!(
                    "SELECT string_agg(x.*::text, ';' ORDER BY x.*::text) FROM mod_notes.{table} x"
                ),
                &[],
            )
            .unwrap()
            .get(0)
    };
    let tables = ["\"Items\"", "\"Order \"\"lines\"\"\""];
    let dir = Dir::new();
    let c = backup_of(&src, Some(&w.backup_side(&odd)), &dir).unwrap();
    backup::verify_with(&c.data_path, &Keys::none()).unwrap();
    let mm = c.manifest.modules.clone().unwrap();
    assert_eq!(mm.tables.iter().map(|t| t.rows).sum::<u64>(), 6);
    assert_eq!(mm.sequences, 1);
    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    restore(&dst, Some(&w2.restore_side(&odd)), &c.data_path, false).unwrap();
    for t in tables {
        assert_eq!(rows(&w2, t), rows(&w, t), "{t}");
    }
    assert_eq!(
        w2.count("SELECT nextval('mod_notes.\"Items_Id_seq\"')"),
        5,
        "the sequence went on from the source's last value"
    );
}

#[test]
fn a_restore_replays_the_steps_under_the_session_of_their_module() {
    // A constant in a column default is read when the step runs, under the session's time zone:
    // 2020-01-01 00:00 in Tokyo is 1577804400 and in UTC 1577836800.
    let Some(w) = World::new(true) else { return };
    let m = vec![
        ModuleMigration::sql(
            "stamp",
            "CREATE TABLE {schema}.stamp (id int PRIMARY KEY, at timestamptz NOT NULL DEFAULT '2020-01-01 00:00:00'::timestamptz);",
        )
        .tables(&["stamp"]),
    ];
    let steps = |zone: &'static str| {
        ModuleSteps::new("notes", &m)
            .unwrap()
            .with_session(SqlSession::new().time_zone(zone))
    };
    let defs = |zone: &'static str| {
        vec![ModuleDef {
            steps: steps(zone),
            classes: Vec::new(),
        }]
    };
    let src = w.backend();
    Migrator::with_steps(src.clone(), KeyRing::default(), Vec::new())
        .with_module_steps(vec![steps("Asia/Tokyo")])
        .with_module_login(Some(w.login.clone()))
        .by("test")
        .run(false)
        .unwrap();
    let seen = |w: &World, id: i32| {
        w.count(&format!(
            "SELECT extract(epoch FROM at)::bigint FROM mod_notes.stamp WHERE id = {id}"
        ))
    };
    w.admin()
        .batch_execute("INSERT INTO mod_notes.stamp (id) VALUES (1)")
        .unwrap();
    assert_eq!(seen(&w, 1), 1_577_804_400, "the source ran under Tokyo");
    let pool =
        ModuleSqlPool::open(&ModuleSqlConfig::new(&w.login_url), &["notes".to_string()]).unwrap();
    let mb = ModuleBackup::new(defs("Asia/Tokyo"), Some(w.login.clone())).with_pool(pool);
    let dir = Dir::new();
    let c = backup_of(&src, Some(&mb), &dir).unwrap();

    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    let side = |zone: &'static str| ModuleBackup::new(defs(zone), Some(w2.login.clone()));
    // A zone the server does not list refuses before anything is written.
    let e = restore(&dst, Some(&side("Mars/Olympus")), &c.data_path, false).unwrap_err();
    assert!(e.contains("does not list"), "{e}");
    assert_eq!(dst.total().unwrap(), 0, "nothing was written");
    restore(&dst, Some(&side("Asia/Tokyo")), &c.data_path, false).unwrap();
    w2.admin()
        .batch_execute("INSERT INTO mod_notes.stamp (id) VALUES (2)")
        .unwrap();
    assert_eq!(seen(&w2, 1), 1_577_804_400, "the row is the backup's");
    assert_eq!(
        seen(&w2, 2),
        1_577_804_400,
        "the replayed step ran under the module's session"
    );
}

// ---- reads between modules (D99 Decision 17) --------------------------------------------------

const ALPHA_STEP: &str = "
CREATE TABLE {schema}.secret (id int PRIMARY KEY, name text NOT NULL, pay int NOT NULL);
INSERT INTO {schema}.secret VALUES (1, 'x', 100), (2, 'y', 200);
CREATE VIEW {schema}._v1_rows AS SELECT id, name FROM {schema}.secret;
";

const BETA_STEP: &str = "
CREATE TABLE {schema}.mine (id int PRIMARY KEY, note text NOT NULL);
INSERT INTO {schema}.mine VALUES (1, 'n1');
CREATE VIEW {schema}._v1_notes AS SELECT id, note FROM {schema}.mine;
CREATE VIEW {schema}.joined AS
  SELECT m.id, m.note, r.name FROM {schema}.mine m JOIN mod_alpha._v1_rows r ON r.id = m.id;
";

fn cycle() -> obop_storage::modlink::Links {
    use obop_storage::modlink::{LinkDecl, Links, SqlExport, SqlImport};
    Links::new(
        vec![
            LinkDecl {
                module: "alpha".into(),
                exports: vec![SqlExport::new("rows", 1)],
                imports: vec![SqlImport::new("beta", "notes", 1)],
                reads: Vec::new(),
            },
            LinkDecl {
                module: "beta".into(),
                exports: vec![SqlExport::new("notes", 1)],
                imports: vec![SqlImport::new("alpha", "rows", 1)],
                reads: Vec::new(),
            },
        ],
        vec![],
    )
}

fn two_defs() -> Vec<ModuleDef> {
    let links = cycle();
    let a = [ModuleMigration::sql("alpha", ALPHA_STEP)];
    let b = [ModuleMigration::sql("beta", BETA_STEP)];
    vec![
        ModuleDef {
            steps: ModuleSteps::new_linked("alpha", &a, &links.import_names("alpha")).unwrap(),
            classes: vec![],
        },
        ModuleDef {
            steps: ModuleSteps::new_linked("beta", &b, &links.import_names("beta")).unwrap(),
            classes: vec![],
        },
    ]
}

struct Two {
    db: Option<TestDb>,
    login: String,
    login_url: String,
    groups: Vec<String>,
}

impl Two {
    fn new() -> Option<Two> {
        let mut db = TestDb::new()?;
        let login_url = db
            .role(
                "modsql",
                "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
            )
            .unwrap();
        let login = db.role_name("modsql");
        let ids = vec!["alpha".to_string(), "beta".to_string()];
        provision(db.url(), &login, &ids).unwrap();
        let groups = ids
            .iter()
            .map(|m| group_role_of(&login, m).unwrap())
            .collect();
        Some(Two {
            db: Some(db),
            login,
            login_url,
            groups,
        })
    }

    fn db(&self) -> &TestDb {
        self.db.as_ref().unwrap()
    }

    fn can_read(&self, group: &str, relation: &str) -> bool {
        self.db()
            .connect()
            .query_one(
                "SELECT has_table_privilege($1, $2::text::regclass, 'SELECT')",
                &[&group, &relation],
            )
            .unwrap()
            .get(0)
    }
}

impl Drop for Two {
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

#[test]
fn a_restore_of_two_modules_that_read_each_other_makes_the_grants_between_them_again() {
    let Some(w) = Two::new() else { return };
    let src: Arc<dyn Backend> = obop_storage::open(w.db().url()).unwrap();
    let links = cycle();
    let migrator = |b: &Arc<dyn Backend>, w: &Two| {
        Migrator::with_steps(b.clone(), KeyRing::default(), Vec::new())
            .with_module_steps(
                two_defs()
                    .into_iter()
                    .map(|d| d.steps)
                    .collect::<Vec<ModuleSteps>>(),
            )
            .with_module_links(cycle())
            .with_module_login(Some(w.login.clone()))
            .by("test")
    };
    let r = migrator(&src, &w).run(false).unwrap();
    assert_eq!(r.module_applied.len(), 2, "{r:?}");
    assert!(
        w.can_read(&w.groups[1], "mod_alpha._v1_rows"),
        "the run granted it"
    );
    // Back up with the pool of the modules, as `obop backup` opens it.
    let pool = ModuleSqlPool::open_linked(
        &ModuleSqlConfig::new(&w.login_url),
        &[
            ("alpha".to_string(), SqlSession::new()),
            ("beta".to_string(), SqlSession::new()),
        ],
        &links,
    )
    .unwrap();
    let dir = Dir::new();
    let mb = ModuleBackup::new(two_defs(), Some(w.login.clone()))
        .with_links(links.clone())
        .with_pool(pool);
    let c = backup_of(&src, Some(&mb), &dir).unwrap();
    let mm = c.manifest.modules.clone().unwrap();
    assert_eq!(mm.order, ["alpha", "beta"]);
    // The backup holds the tables; a view is not a table, and no grant is in it.
    assert_eq!(
        mm.tables
            .iter()
            .map(|t| t.table.as_str())
            .collect::<Vec<_>>(),
        ["secret", "mine"]
    );

    // An empty database on the same server, provisioned.
    let Some(w2) = Two::new() else { return };
    let dst: Arc<dyn Backend> = obop_storage::open(w2.db().url()).unwrap();
    let restore_side =
        ModuleBackup::new(two_defs(), Some(w2.login.clone())).with_links(links.clone());
    let r = restore(&dst, Some(&restore_side), &c.data_path, false).unwrap();
    assert_eq!(r.modules.len(), 2);
    // The views were made by the steps, and the grants were made at the end of the restore.
    assert!(
        w2.can_read(&w2.groups[1], "mod_alpha._v1_rows"),
        "beta reads alpha's view"
    );
    assert!(
        w2.can_read(&w2.groups[0], "mod_beta._v1_notes"),
        "alpha reads beta's view"
    );
    assert!(
        !w2.can_read(&w2.groups[1], "mod_alpha.secret"),
        "never the table"
    );
    // And the whole of it is what a start would accept.
    ModuleSqlPool::open_linked(
        &ModuleSqlConfig::new(&w2.login_url),
        &[
            ("alpha".to_string(), SqlSession::new()),
            ("beta".to_string(), SqlSession::new()),
        ],
        &links,
    )
    .unwrap();
    let joined: i64 = w2
        .db()
        .connect()
        .query_one("SELECT count(*) FROM mod_beta.joined", &[])
        .unwrap()
        .get(0);
    assert_eq!(joined, 1);
    // The same backup again over the populated target, with --force: both covered modules are
    // wiped first (beta's view over alpha goes with the wipe of alpha) and replayed in order, so
    // the view and the grants are back.
    let r = restore(&dst, Some(&restore_side), &c.data_path, true).unwrap();
    assert_eq!(r.modules.len(), 2);
    let joined: i64 = w2
        .db()
        .connect()
        .query_one("SELECT count(*) FROM mod_beta.joined", &[])
        .unwrap()
        .get(0);
    assert_eq!(joined, 1);
    assert!(w2.can_read(&w2.groups[1], "mod_alpha._v1_rows"));
    assert!(w2.can_read(&w2.groups[0], "mod_beta._v1_notes"));
    // A wipe of alpha alone (a module of another build reads it) is refused and drops nothing.
    let e = dst.module_wipe("mod_alpha", &[]).unwrap_err().to_string();
    assert!(e.contains("mod_beta.joined"), "{e}");
}

// ---- D99 Decision 18 (S5): a module that reads the typed table of its own model ----------------

const ITEM_STEP: &str = "
CREATE TABLE {schema}.tag (item text PRIMARY KEY, tag text NOT NULL);
INSERT INTO {schema}.tag VALUES ('1', 'one');
CREATE VIEW {schema}.report AS
  SELECT i.id, i.name, t.tag FROM {schema}._own_alpha_item i LEFT JOIN {schema}.tag t ON t.item = i.id;
";

fn item_reads() -> obop_storage::modlink::Links {
    use obop_storage::modlink::{LinkDecl, Links};
    Links::new(
        vec![LinkDecl {
            module: "alpha".into(),
            exports: Vec::new(),
            imports: Vec::new(),
            reads: vec![obop_storage::modread::SqlRead::new(
                "alpha_item",
                &["id", "name"],
            )],
        }],
        vec![],
    )
}

fn item_defs() -> Vec<ModuleDef> {
    let steps = [ModuleMigration::sql("alpha", ITEM_STEP)];
    vec![ModuleDef {
        steps: ModuleSteps::new_linked(
            "alpha",
            &steps,
            &[(
                obop_migrate::SELF_SCHEMA.to_string(),
                "_own_alpha_item".to_string(),
            )],
        )
        .unwrap(),
        classes: vec![],
    }]
}

fn item_model(b: &Arc<dyn Backend>) {
    use obop_storage::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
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
    b.layout_set(&spec, "alpha").unwrap();
}

/// Whether the owner role or PUBLIC holds a write right on the view, by its own access list (the
/// guard of D99 Decision 18 under the lint: the owner role runs the steps and holds none).
/// The rules of the view (D99 Decision 18, the second guard: a role that holds every right is
/// refused a write by them), by name.
fn rules_of(w: &Two, view: &str) -> Vec<String> {
    w.db()
        .connect()
        .query(
            "SELECT rulename::text FROM pg_rewrite WHERE ev_class = $1::text::regclass AND rulename <> '_RETURN' ORDER BY 1",
            &[&view],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect()
}

const THE_THREE_RULES: [&str; 3] = [
    "obop_own_no_delete",
    "obop_own_no_insert",
    "obop_own_no_update",
];

fn view_is_writable(w: &Two, view: &str) -> bool {
    w.db()
        .connect()
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM pg_class c, aclexplode(coalesce(c.relacl, acldefault('r', c.relowner))) a WHERE c.oid = $1::text::regclass AND a.grantee IN (c.relowner, 0) AND a.privilege_type IN ('INSERT', 'UPDATE', 'DELETE', 'TRUNCATE', 'REFERENCES', 'TRIGGER'))",
            &[&view],
        )
        .unwrap()
        .get(0)
}

#[test]
fn a_sealed_backup_restores_the_read_of_a_typed_model_before_the_steps_that_use_it() {
    let Some(w) = Two::new() else { return };
    let src: Arc<dyn Backend> = obop_storage::open(w.db().url()).unwrap();
    item_model(&src);
    for (id, name) in [("1", "ann"), ("2", "bo")] {
        let rec = serde_json::json!({"name": name, "email": format!("{name}@example.test")});
        src.insert("alpha_item", id, rec.as_object().unwrap())
            .unwrap();
    }
    let links = item_reads();
    let migrator = |b: &Arc<dyn Backend>, w: &Two| {
        Migrator::with_steps(b.clone(), KeyRing::default(), Vec::new())
            .with_module_steps(item_defs().into_iter().map(|d| d.steps).collect())
            .with_module_links(item_reads())
            .with_module_login(Some(w.login.clone()))
            .by("test")
    };
    let r = migrator(&src, &w).run(false).unwrap();
    assert_eq!(r.module_applied.len(), 1, "{r:?}");
    assert!(w.can_read(&w.groups[0], "mod_alpha._own_alpha_item"));
    let pool = ModuleSqlPool::open_linked(
        &ModuleSqlConfig::new(&w.login_url),
        &[
            ("alpha".to_string(), SqlSession::new()),
            ("beta".to_string(), SqlSession::new()),
        ],
        &links,
    )
    .unwrap();
    let dir = Dir::new();
    let mb = ModuleBackup::new(item_defs(), Some(w.login.clone()))
        .with_links(links.clone())
        .with_pool(pool);
    // Sealed with a key of the test's own: the format of a backup that leaves the machine.
    let keys =
        Keys::from_ring(KeyRing::from_secrets("a throw-away key for this test only", &[]).unwrap());
    let c =
        backup::create_at_with_modules(&src, None, Some(&mb), 0, &dir.0, &keys, T0, &mut |_| {})
            .unwrap();
    assert!(c.manifest.sealed(), "the backup is sealed");
    let restore = |dst: &Arc<dyn Backend>, mb: &ModuleBackup, force: bool| {
        backup::restore_with_modules(
            dst,
            None,
            Some(mb),
            latest(),
            &c.data_path,
            RestoreOptions {
                force,
                dry_run: false,
            },
            &keys,
            Vec::new(),
            &mut |_| {},
        )
    };
    // The backup holds the module's table and the records of the model as documents; the view and
    // the grants are not in it.
    let mm = c.manifest.modules.clone().unwrap();
    assert_eq!(
        mm.tables
            .iter()
            .map(|t| t.table.as_str())
            .collect::<Vec<_>>(),
        ["tag"]
    );

    // An empty database, provisioned, whose process has declared the model (the install makes the
    // empty table): the restore puts the records into it, makes the read and replays the step.
    let Some(w2) = Two::new() else { return };
    let dst: Arc<dyn Backend> = obop_storage::open(w2.db().url()).unwrap();
    item_model(&dst);
    let side = ModuleBackup::new(item_defs(), Some(w2.login.clone())).with_links(links.clone());
    let r = restore(&dst, &side, false).unwrap();
    assert_eq!(r.modules.len(), 1);
    assert!(
        w2.can_read(&w2.groups[0], "mod_alpha._own_alpha_item"),
        "the view and its grant are back"
    );
    assert!(
        !view_is_writable(&w2, "mod_alpha._own_alpha_item"),
        "the owner role holds no write right on the restored view"
    );
    assert_eq!(
        rules_of(&w2, "mod_alpha._own_alpha_item"),
        THE_THREE_RULES,
        "the rules that stop a write are on the restored view"
    );
    // The owner role of this world is a superuser: a write through the view is refused by a rule.
    let e = w2
        .db()
        .connect()
        .batch_execute("DELETE FROM mod_alpha._own_alpha_item")
        .unwrap_err();
    assert!(
        e.to_string().contains("read only") || format!("{e:?}").contains("read only"),
        "{e:?}"
    );
    let report: i64 = w2
        .db()
        .connect()
        .query_one("SELECT count(*) FROM mod_alpha.report", &[])
        .unwrap()
        .get(0);
    assert_eq!(report, 2, "the step that reads the view ran");
    let cols: Vec<String> = w2
        .db()
        .connect()
        .query(
            "SELECT attname::text FROM pg_attribute WHERE attrelid = 'public.alpha_item'::regclass AND attnum > 0 AND NOT attisdropped AND has_column_privilege($1, attrelid, attnum, 'SELECT') ORDER BY attnum",
            &[&w2.groups[0]],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(cols, ["id", "name"], "exactly the declared columns");
    // Whole of it is what a start accepts, and the module reads the restored rows.
    let pool = ModuleSqlPool::open_linked(
        &ModuleSqlConfig::new(&w2.login_url),
        &[
            ("alpha".to_string(), SqlSession::new()),
            ("beta".to_string(), SqlSession::new()),
        ],
        &links,
    )
    .unwrap();
    let rows = pool
        .handle("alpha")
        .unwrap()
        .query("SELECT name FROM _own_alpha_item ORDER BY id", &[])
        .unwrap();
    let got: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
    assert_eq!(got, ["ann", "bo"]);
    // The same backup again over the populated target, with --force: the module's schema is wiped
    // (the view goes with it) and made again before its step is replayed.
    restore(&dst, &side, true).unwrap();
    assert!(w2.can_read(&w2.groups[0], "mod_alpha._own_alpha_item"));
    assert!(!view_is_writable(&w2, "mod_alpha._own_alpha_item"));
    assert_eq!(
        rules_of(&w2, "mod_alpha._own_alpha_item"),
        THE_THREE_RULES,
        "the rules are made again by a forced restore"
    );
    let report: i64 = w2
        .db()
        .connect()
        .query_one("SELECT count(*) FROM mod_alpha.report", &[])
        .unwrap()
        .get(0);
    assert_eq!(report, 2);
}

/// A restore into a database where the model that a step reads has no table fails at the step that
/// reads its view, and `--force` fails the same way: the message says what to do first (round 4;
/// no server is needed here).
#[test]
fn a_restore_that_fails_because_a_model_has_no_table_says_so_and_not_only_force() {
    let hint = format!(
        "module alpha sql step 0001 (x) failed: relation \"mod_alpha._own_alpha_item\" does not exist (SQLSTATE 42P01); the step reads {{schema}}._own_alpha_item, the view of a typed model of this module: it exists only when the model has its own table (`{}` makes it)",
        obop_migrate::modsteps::LAYOUT_APPLY_COMMAND
    );
    let e = failed("alpha", &hint, 12);
    assert!(e.starts_with("restore_modules_failed: the 12 records are restored"));
    assert!(e.contains("has no table in this database"), "{e}");
    assert!(e.contains("obop storage layout apply MODEL"), "{e}");
    // Any other failure keeps the old advice.
    let e = failed("alpha", "a statement failed", 3);
    assert!(
        e.contains("run the same command again with --force, which wipes the module's schema"),
        "{e}"
    );
    assert!(!e.contains("has no table"), "{e}");
}

/// A real restore into a database where the model that a step reads has no table: the replay of
/// the step fails with a missing relation, the replay adds the migrator's hint, and the message
/// of the restore names the command to run first. `--force` fails the same way, which the message
/// says (round 5: the first fix keyed on a text that the replay never produced).
#[test]
fn a_restore_into_a_database_where_the_model_has_no_table_names_the_command_to_run_first() {
    let Some(w) = Two::new() else { return };
    let src: Arc<dyn Backend> = obop_storage::open(w.db().url()).unwrap();
    item_model(&src);
    for (id, name) in [("1", "ann"), ("2", "bo")] {
        let rec = serde_json::json!({"name": name, "email": format!("{name}@example.test")});
        src.insert("alpha_item", id, rec.as_object().unwrap())
            .unwrap();
    }
    let links = item_reads();
    let migrator = Migrator::with_steps(src.clone(), KeyRing::default(), Vec::new())
        .with_module_steps(item_defs().into_iter().map(|d| d.steps).collect())
        .with_module_links(item_reads())
        .with_module_login(Some(w.login.clone()))
        .by("test");
    migrator.run(false).unwrap();
    let pool = ModuleSqlPool::open_linked(
        &ModuleSqlConfig::new(&w.login_url),
        &[
            ("alpha".to_string(), SqlSession::new()),
            ("beta".to_string(), SqlSession::new()),
        ],
        &links,
    )
    .unwrap();
    let dir = Dir::new();
    let mb = ModuleBackup::new(item_defs(), Some(w.login.clone()))
        .with_links(links.clone())
        .with_pool(pool);
    let keys =
        Keys::from_ring(KeyRing::from_secrets("a throw-away key for this test only", &[]).unwrap());
    let c =
        backup::create_at_with_modules(&src, None, Some(&mb), 0, &dir.0, &keys, T0, &mut |_| {})
            .unwrap();
    // The target has not declared the model: no table for it, so no view to read.
    let Some(w2) = Two::new() else { return };
    let dst: Arc<dyn Backend> = obop_storage::open(w2.db().url()).unwrap();
    let side = ModuleBackup::new(item_defs(), Some(w2.login.clone())).with_links(links.clone());
    for force in [false, true] {
        let e = match backup::restore_with_modules(
            &dst,
            None,
            Some(&side),
            latest(),
            &c.data_path,
            RestoreOptions {
                force,
                dry_run: false,
            },
            &keys,
            Vec::new(),
            &mut |_| {},
        ) {
            Ok(_) => panic!("force={force}: the restore went through without the table"),
            Err(e) => e,
        };
        let e = e.to_string();
        assert!(
            e.contains("has no table in this database")
                && e.contains(obop_migrate::modsteps::LAYOUT_APPLY_COMMAND),
            "force={force}: {e}"
        );
    }
}
