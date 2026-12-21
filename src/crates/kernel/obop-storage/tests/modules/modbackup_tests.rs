//! D99, S3a: module rows in a backup, at the storage layer. The tests need a server (the one
//! `OBOP_TEST_POSTGRES_URL` names, PostgreSQL 18 in CI) and skip without it. They prove what the
//! decision record asks of S3a: the rows are read at the snapshot of the records and only with the
//! module's own role, two roles and one snapshot and a writer that commits in between, and the
//! rows come back with their own types.

use obop_storage::modbackup::*;
use obop_storage::modsql::{ModuleSqlConfig, ModuleSqlPool, group_role_of, provision};
use obop_storage::testing::TestDb;
use obop_storage::{Backend, Ddl, Fields, OpenOptions};
use obop_storage_modules::modbackup::{RowOrder, facts_sql, row_order_of, rows_sql};
use std::sync::Arc;

/// A schema with the column types the owner's ruling is about (exact types and values), a
/// foreign key that points at the table itself, a trigger that would write what a row already says,
/// a sequence and a generated column.
const DDL: &[&str] = &[
    "CREATE TYPE mod_notes.mood AS ENUM ('calm', 'it''s odd', 'angry')",
    "CREATE DOMAIN mod_notes.pct AS numeric(5,2) CHECK (VALUE BETWEEN 0 AND 100)",
    "CREATE TABLE mod_notes.audit (n bigserial PRIMARY KEY, item_id bigint)",
    "CREATE TABLE mod_notes.items (
        id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
        parent_id bigint REFERENCES mod_notes.items(id),
        name text NOT NULL,
        price numeric(30,10),
        pct mod_notes.pct,
        at timestamptz,
        day date,
        span interval,
        raw bytea,
        tags text[],
        meta jsonb,
        ratio float8,
        mood mod_notes.mood,
        uid uuid,
        flag boolean,
        cash money,
        doc xml,
        doubled numeric GENERATED ALWAYS AS (price * 2) STORED
    )",
    "CREATE FUNCTION mod_notes.audit_fn() RETURNS trigger LANGUAGE plpgsql
        SET search_path = mod_notes, pg_temp AS $$ BEGIN INSERT INTO audit (item_id) VALUES (NEW.id); RETURN NEW; END $$",
    "CREATE TRIGGER items_audit AFTER INSERT ON mod_notes.items FOR EACH ROW EXECUTE FUNCTION mod_notes.audit_fn()",
    "CREATE TABLE mod_notes.lines (id serial PRIMARY KEY, item_id bigint NOT NULL REFERENCES mod_notes.items(id), qty int)",
    "CREATE TABLE mod_notes.empty_one (id int)",
];

const ROWS: &str = "
INSERT INTO mod_notes.items (parent_id, name, price, pct, at, day, span, raw, tags, meta, ratio, mood, uid, flag, cash, doc)
VALUES
 (NULL, 'plain', 12345678901234567890.1234567890, 99.5, '2024-02-29 23:59:59.123456+02', '2024-02-29', '1 year 2 mons 3 days 04:05:06.789', '\\x00ff10', ARRAY['a','b c','d,e','\"q\"',NULL,'{x}',''], '{\"k\": [1, 2.50, null, {\"z\": \"\\u00e5\"}], \"n\": 1e400}', 0.30000000000000004, 'it''s odd', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', true, 1234567.89, '<a b=\"1\">x &amp; y</a>'),
 (1, E'line1\\nline2\\ttab \\\\ back ''quote'' \"dq\" \u{e5}\u{e4}\u{f6} \u{1f600}', -0.0000000001, 0, 'infinity', '-infinity', '-3 days', '\\x', '{}', 'null', -0.0, 'calm', NULL, false, -0.01, 'content, <b/> not a document'),
 (NULL, '', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 'NaN', NULL, NULL, NULL, NULL, NULL);
UPDATE mod_notes.items SET parent_id = 3 WHERE id = 1;
INSERT INTO mod_notes.lines (item_id, qty) SELECT 1 + (g % 3), g FROM generate_series(1, 2500) g;
";

/// What the test needs: a scratch database with a module login, the module `notes` provisioned and
/// its tables made (as the administrator of the test server, who stands for the owner role).
struct World {
    db: Option<TestDb>,
    login_url: String,
    group: String,
}

impl World {
    fn new(with_tables: bool, with_rows: bool) -> Option<World> {
        let mut db = TestDb::new()?;
        let login_url = db
            .role(
                "modsql",
                "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
            )
            .unwrap();
        let login = db.role_name("modsql");
        let group = group_role_of(&login, "notes").unwrap();
        provision(db.url(), &login, &["notes".to_string()]).unwrap();
        let w = World {
            db: Some(db),
            login_url,
            group,
        };
        if with_tables {
            w.make_tables();
            if with_rows {
                w.admin().batch_execute(ROWS).unwrap();
            }
        }
        Some(w)
    }

    fn db(&self) -> &TestDb {
        self.db.as_ref().unwrap()
    }

    fn admin(&self) -> postgres::Client {
        self.db().connect()
    }

    /// The tables, as a migration step makes them (the owner's DDL and then the grants).
    fn make_tables(&self) {
        let mut c = self.admin();
        for s in DDL {
            c.batch_execute(s).unwrap();
        }
        c.batch_execute(&format!(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA mod_notes TO \"{g}\";
             GRANT USAGE, SELECT, UPDATE ON ALL SEQUENCES IN SCHEMA mod_notes TO \"{g}\"",
            g = self.group
        ))
        .unwrap();
    }

    fn pool(&self) -> ModuleSqlPool {
        ModuleSqlPool::open(
            &ModuleSqlConfig::new(&self.login_url),
            &["notes".to_string()],
        )
        .unwrap()
    }

    fn export_spec(&self, skip: &[&str]) -> ModuleExport {
        ModuleExport {
            pool: self.pool(),
            modules: vec![ModuleExportSpec {
                module: "notes".into(),
                skip: skip.iter().map(|s| s.to_string()).collect(),
            }],
        }
    }

    /// Count and digest of a table, read as the administrator under the settings of the backup,
    /// by a statement of the test's own (not the code under test).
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

    fn sequences(&self) -> Vec<(String, i64, bool)> {
        let mut c = self.admin();
        let names: Vec<String> = c
            .query(
                "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'mod_notes' AND c.relkind = 'S' ORDER BY 1",
                &[],
            )
            .unwrap()
            .iter()
            .map(|r| r.get(0))
            .collect();
        names
            .into_iter()
            .map(|n| {
                let r = c
                    .query_one(
                        &format!("SELECT last_value, is_called FROM mod_notes.\"{n}\""),
                        &[],
                    )
                    .unwrap();
                (n, r.get(0), r.get(1))
            })
            .collect()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let admin = self.db.as_ref().map(|d| d.admin_url().to_string());
        self.db.take();
        if let Some(url) = admin
            && let Ok(mut c) = obop_storage::tls::connect(&url)
        {
            let _ = c.batch_execute(&format!("DROP ROLE IF EXISTS \"{}\"", self.group));
        }
    }
}

/// The chunks a restore would read, from the pseudo-rows an export wrote.
fn chunks_of(rows: &[(String, String, Fields)]) -> Vec<Chunk> {
    let mut out: Vec<Chunk> = Vec::new();
    for (m, i, d) in rows {
        let Some((_, table)) = split_pseudo(m) else {
            continue;
        };
        if table == SEQUENCE {
            out.push(Chunk::Sequence {
                name: i.clone(),
                last: d["last"].as_i64().unwrap(),
                called: d["called"].as_bool().unwrap(),
            });
            continue;
        }
        let text = d["row"].as_str().unwrap().to_string();
        match out.last_mut() {
            Some(Chunk::Rows { table: t, rows }) if t == table && rows.len() < 700 => {
                rows.push(text)
            }
            _ => out.push(Chunk::Rows {
                table: table.to_string(),
                rows: vec![text],
            }),
        }
    }
    out
}

fn main_backend(w: &World) -> Arc<dyn Backend> {
    obop_storage::open(w.db().url()).unwrap()
}

#[test]
fn the_pseudo_row_names_are_not_record_names() {
    assert_eq!(pseudo_model("mod_notes", "items"), "sql.mod_notes.items");
    assert!(is_pseudo("sql.mod_notes.items") && !is_pseudo("record_change"));
    assert_eq!(
        split_pseudo("sql.mod_notes.$seq"),
        Some(("mod_notes", SEQUENCE))
    );
    assert_eq!(split_pseudo("note"), None);
    // The store refuses to write one as a record, as it refuses `record_change`.
    let b = obop_storage::tracked::Tracked::new(obop_storage::open("memory:").unwrap());
    let e = b
        .insert("sql.mod_notes.items", "1", &Fields::new())
        .unwrap_err();
    assert!(e.contains("reserved model name"), "{e}");
}

#[test]
fn a_backup_of_a_database_with_module_tables_is_refused_without_the_module_pool() {
    let Some(w) = World::new(true, true) else {
        return;
    };
    let b = main_backend(&w);
    let e = b.export_all(10, None, &mut |_| Ok(())).unwrap_err();
    assert!(e.contains("module_rows_not_backed_up"), "{e}");
    assert!(e.contains("mod_notes"), "{e}");
    // A database that holds no module table is exported as it always was.
    let Some(plain) = World::new(false, false) else {
        return;
    };
    let b = main_backend(&plain);
    let out = b.export_all(10, None, &mut |_| Ok(())).unwrap();
    assert_eq!(out, ModuleExported::default());
}

#[test]
fn the_rows_are_read_at_the_snapshot_of_the_records_and_with_the_module_role_only() {
    let Some(mut w) = World::new(true, true) else {
        return;
    };
    // The records are read by a role that has no privilege on any module table: the rows of the
    // module cannot have come through it.
    let main_url = w.db.as_mut().unwrap().role("main", "NOSUPERUSER").unwrap();
    let owner = main_backend(&w);
    owner
        .insert(
            "note",
            "early",
            &Fields::from_iter([("t".into(), "x".into())]),
        )
        .unwrap();
    {
        let mut c = w.admin();
        c.batch_execute(&format!(
            "GRANT USAGE ON SCHEMA public TO \"{r}\"; GRANT ALL ON ALL TABLES IN SCHEMA public TO \"{r}\"; \
             GRANT ALL ON ALL SEQUENCES IN SCHEMA public TO \"{r}\"",
            r = w.db().role_name("main")
        ))
        .unwrap();
    }
    let mut as_main = obop_storage::tls::connect(&main_url).unwrap();
    let e = as_main
        .query("SELECT 1 FROM mod_notes.items LIMIT 1", &[])
        .unwrap_err();
    assert_eq!(e.code().map(|c| c.code()), Some("42501"), "{e}");
    let main = obop_storage::open_options(
        &main_url,
        &OpenOptions {
            pool: None,
            ddl: Ddl::Never,
        },
    )
    .unwrap();

    let spec = w.export_spec(&[]);
    let before_items = w.facts("items");
    let before_lines = w.facts("lines");
    let module = w.pool().handle("notes").unwrap();
    let mut all: Vec<(String, String, Fields)> = Vec::new();
    let mut first = true;
    let out = main
        .export_all(500, Some(&spec), &mut |rows| {
            if first {
                first = false;
                // The snapshot is taken. A writer commits now, in the records and in the module's
                // table: neither must be in the backup.
                owner
                    .insert(
                        "note",
                        "late",
                        &Fields::from_iter([("t".into(), "y".into())]),
                    )
                    .unwrap();
                module
                    .execute("INSERT INTO lines (item_id, qty) VALUES (1, 99999)", &[])
                    .unwrap();
            }
            all.extend(rows.iter().cloned());
            Ok(())
        })
        .unwrap();
    assert!(all.iter().any(|(m, i, _)| m == "note" && i == "early"));
    assert!(
        !all.iter().any(|(m, i, _)| m == "note" && i == "late"),
        "a record committed after the snapshot is not in it"
    );
    let n = |t: &str| {
        all.iter()
            .filter(|(m, _, _)| *m == pseudo_model("mod_notes", t))
            .count() as i64
    };
    assert_eq!(n("items"), 3);
    assert_eq!(
        n("lines"),
        2500,
        "the module row committed after the snapshot is not in it"
    );
    assert_eq!(
        w.facts("lines").0,
        2501,
        "it is in the database, so the snapshot is what kept it out"
    );
    // The facts are the ones of the snapshot, and equal what the test computes on its own for
    // the tables that were not written.
    let f = |t: &str| out.tables.iter().find(|x| x.table == t).unwrap().clone();
    assert_eq!((f("items").rows as i64, f("items").md5), before_items);
    assert_eq!((f("lines").rows as i64, f("lines").md5), before_lines);
    assert_eq!(f("empty_one").rows, 0);
    assert!(out.sequences >= 3, "{out:?}");
    // The pseudo-rows come after the records.
    let first_pseudo = all.iter().position(|(m, _, _)| is_pseudo(m)).unwrap();
    assert!(all[first_pseudo..].iter().all(|(m, _, _)| is_pseudo(m)));
}

#[test]
fn tables_a_module_declares_derived_or_cache_are_left_out_and_named() {
    let Some(w) = World::new(true, true) else {
        return;
    };
    let spec = w.export_spec(&["lines", "audit"]);
    let mut seen = std::collections::BTreeSet::new();
    let out = main_backend(&w)
        .export_all(100, Some(&spec), &mut |rows| {
            for (m, _, _) in rows {
                seen.insert(m.clone());
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(out.left_out, ["mod_notes.audit", "mod_notes.lines"]);
    assert!(!seen.contains("sql.mod_notes.lines") && seen.contains("sql.mod_notes.items"));
}

/// A table of the module's schema whose comment starts with the text that obop puts on a read view
/// is not left out of a backup: only a view named `_own_...` with that comment is (round 5: the
/// filter looked at the comment alone, and the lint lets a step write that comment on a table).
#[test]
fn a_table_with_the_comment_of_a_read_view_is_still_exported() {
    let Some(w) = World::new(true, true) else {
        return;
    };
    w.admin()
        .batch_execute(&format!(
            "CREATE TABLE mod_notes.marked (id int); INSERT INTO mod_notes.marked VALUES (1), (2);
             COMMENT ON TABLE mod_notes.marked IS 'obop: read view of the model x';
             GRANT SELECT, INSERT, UPDATE, DELETE ON mod_notes.marked TO \"{}\"",
            w.group
        ))
        .unwrap();
    let spec = w.export_spec(&[]);
    let mut seen = std::collections::BTreeSet::new();
    main_backend(&w)
        .export_all(100, Some(&spec), &mut |rows| {
            for (m, _, _) in rows {
                seen.insert(m.clone());
            }
            Ok(())
        })
        .unwrap();
    assert!(
        seen.contains("sql.mod_notes.marked"),
        "the table with the comment is exported: {seen:?}"
    );
}

#[test]
fn rows_come_back_with_their_own_types_and_the_digest_of_each_table_is_the_same() {
    let Some(src) = World::new(true, true) else {
        return;
    };
    let Some(dst) = World::new(true, false) else {
        return;
    };
    // The source rows go out through the export.
    let spec = src.export_spec(&["audit"]);
    let mut rows = Vec::new();
    let out = main_backend(&src)
        .export_all(300, Some(&spec), &mut |r| {
            rows.extend(r.iter().cloned());
            Ok(())
        })
        .unwrap();
    // The destination has the same tables and no row; the trigger would write one audit row for
    // each item it saw, and must not run. Its database reads an `xml` value as a document only, so
    // the row whose `xml` is content goes in only because the load sets its own `xmloption`.
    dst.admin()
        .batch_execute(&format!(
            "ALTER DATABASE \"{}\" SET xmloption = document",
            dst.db().name()
        ))
        .unwrap();
    let backend = main_backend(&dst);
    let job = ModuleLoad {
        schema: "mod_notes".into(),
        expect: out.tables.clone(),
    };
    let mut queue: std::collections::VecDeque<Chunk> = chunks_of(&rows).into();
    let got = backend
        .module_load(&job, &mut || Ok(queue.pop_front()))
        .unwrap();
    assert_eq!(got, out.tables);
    for t in ["items", "lines", "empty_one"] {
        assert_eq!(dst.facts(t), src.facts(t), "{t}");
    }
    assert_eq!(
        dst.facts("audit").0,
        0,
        "no trigger ran while the rows went in"
    );
    // The identity column and the serial were set where the source was: the next value is the
    // source's next, not 1.
    let ds = dst.sequences();
    let ss = src.sequences();
    for (n, _, _) in &ss {
        let (_, l, c) = ds.iter().find(|(m, _, _)| m == n).unwrap();
        let (_, sl, sc) = ss.iter().find(|(m, _, _)| m == n).unwrap();
        if n.starts_with("lines") || n.starts_with("items") {
            assert_eq!((l, c), (sl, sc), "{n}");
        }
    }
    // The trigger still works for a row written afterwards.
    dst.admin()
        .batch_execute("INSERT INTO mod_notes.items (name) VALUES ('after')")
        .unwrap();
    assert_eq!(dst.facts("audit").0, 1);
    // The foreign key that was not deferrable is not deferrable again.
    let deferrable: bool = dst
        .admin()
        .query_one(
            "SELECT bool_or(condeferrable) FROM pg_constraint WHERE contype = 'f' AND connamespace = 'mod_notes'::regnamespace",
            &[],
        )
        .unwrap()
        .get(0);
    assert!(!deferrable);
    // The extreme values are what they were.
    let r = dst
        .admin()
        .query_one(
            "SELECT price::text, at::text, day::text, tags::text, meta::text FROM mod_notes.items WHERE id = 1",
            &[],
        )
        .unwrap();
    assert_eq!(r.get::<_, String>(0), "12345678901234567890.1234567890");
    let mut a = dst.admin();
    a.batch_execute("SET lc_monetary = 'C'").unwrap();
    let m = a
        .query_one(
            "SELECT cash::numeric::text, doc::text FROM mod_notes.items WHERE id = 2",
            &[],
        )
        .unwrap();
    assert_eq!(m.get::<_, String>(0), "-0.01");
    assert_eq!(m.get::<_, String>(1), "content, <b/> not a document");
    assert_eq!(r.get::<_, String>(1), "2024-02-29 21:59:59.123456+00");
    assert!(r.get::<_, String>(3).contains("{x}"));
}

#[test]
fn a_digest_that_differs_rolls_every_row_of_the_module_back() {
    let Some(src) = World::new(true, true) else {
        return;
    };
    let Some(dst) = World::new(true, false) else {
        return;
    };
    let mut rows = Vec::new();
    let mut out = main_backend(&src)
        .export_all(300, Some(&src.export_spec(&["audit"])), &mut |r| {
            rows.extend(r.iter().cloned());
            Ok(())
        })
        .unwrap();
    let items = out.tables.iter_mut().find(|t| t.table == "items").unwrap();
    items.md5 = "0".repeat(32);
    let job = ModuleLoad {
        schema: "mod_notes".into(),
        expect: out.tables.clone(),
    };
    let mut queue: std::collections::VecDeque<Chunk> = chunks_of(&rows).into();
    let e = main_backend(&dst)
        .module_load(&job, &mut || Ok(queue.pop_front()))
        .unwrap_err();
    assert!(e.contains("digest"), "{e}");
    assert_eq!(dst.facts("items").0, 0, "nothing of the module was kept");
    assert_eq!(dst.facts("lines").0, 0);
    // A table that the schema does not have is refused too.
    let mut queue: std::collections::VecDeque<Chunk> = vec![Chunk::Rows {
        table: "nope".into(),
        rows: vec!["(1)".into()],
    }]
    .into();
    let job = ModuleLoad {
        schema: "mod_notes".into(),
        expect: Vec::new(),
    };
    let e = main_backend(&dst)
        .module_load(&job, &mut || Ok(queue.pop_front()))
        .unwrap_err();
    assert!(e.contains("no such table"), "{e}");
}

#[test]
fn a_wipe_empties_the_schema_and_keeps_it_and_its_grants() {
    let Some(w) = World::new(true, true) else {
        return;
    };
    let b = main_backend(&w);
    let held = b.module_tables("mod_notes").unwrap();
    assert!(held.iter().any(|t| t.name == "items" && t.kind == 'r'));
    assert!(held.iter().any(|t| t.kind == 'S'));
    b.module_wipe("mod_notes", &[]).unwrap();
    assert!(b.module_tables("mod_notes").unwrap().is_empty());
    let mut c = w.admin();
    let usage: bool = c
        .query_one(
            "SELECT has_schema_privilege($1::text, 'mod_notes', 'USAGE')",
            &[&w.group],
        )
        .unwrap()
        .get(0);
    assert!(usage, "the group keeps its use of the schema");
    // No type or function is left either: the same DDL runs again.
    w.make_tables();
    assert_eq!(w.facts("items").0, 0);
    assert!(
        b.module_wipe("public", &[]).is_err(),
        "only a module schema"
    );
}

#[test]
fn a_backup_with_the_module_pool_refuses_a_module_schema_that_no_module_of_the_build_owns() {
    let Some(w) = World::new(true, true) else {
        return;
    };
    // A schema of a module that is no longer in the build, with a table and rows.
    w.admin()
        .batch_execute(
            "CREATE SCHEMA mod_other; CREATE TABLE mod_other.ledger (id int); \
             INSERT INTO mod_other.ledger SELECT generate_series(1, 7)",
        )
        .unwrap();
    let spec = w.export_spec(&[]);
    let mut written = 0usize;
    let e = main_backend(&w)
        .export_all(10, Some(&spec), &mut |r| {
            written += r.len();
            Ok(())
        })
        .unwrap_err();
    assert!(e.contains("module_rows_not_backed_up"), "{e}");
    assert!(e.contains("mod_other") && !e.contains("mod_notes"), "{e}");
    // Without the pool both schemas are named.
    let e = main_backend(&w)
        .export_all(10, None, &mut |_| Ok(()))
        .unwrap_err();
    assert!(e.contains("mod_notes") && e.contains("mod_other"), "{e}");
    // A `mod_*` schema that holds no table (only a view, or nothing) is not refused.
    w.admin()
        .batch_execute("DROP TABLE mod_other.ledger; CREATE VIEW mod_other.v AS SELECT 1 AS one")
        .unwrap();
    main_backend(&w)
        .export_all(10, Some(&spec), &mut |_| Ok(()))
        .unwrap();
}

#[test]
fn the_snapshot_holder_outlives_a_module_read_longer_than_its_idle_limit() {
    let Some(w) = World::new(true, true) else {
        return;
    };
    // The main pool ends a transaction idle for a second. The module connection waits three
    // seconds for a lock before it can count a table, so the main transaction is idle for longer
    // than its limit while it holds the snapshot.
    let main = obop_storage::open_options(
        w.db().url(),
        &OpenOptions {
            pool: Some(obop_storage::PgPoolConfig {
                idle_in_tx_ms: Some(1000),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .unwrap();
    let mut cfg = ModuleSqlConfig::new(&w.login_url);
    cfg.lock_timeout_ms = 20_000;
    let spec = ModuleExport {
        pool: ModuleSqlPool::open(&cfg, &["notes".to_string()]).unwrap(),
        modules: vec![ModuleExportSpec {
            module: "notes".into(),
            skip: Vec::new(),
        }],
    };
    let (locked, wait) = std::sync::mpsc::channel();
    let mut holder = w.admin();
    let t = std::thread::spawn(move || {
        let mut tx = holder.transaction().unwrap();
        tx.batch_execute("LOCK TABLE mod_notes.lines IN ACCESS EXCLUSIVE MODE")
            .unwrap();
        locked.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3000));
        tx.commit().unwrap();
    });
    wait.recv().unwrap();
    let started = std::time::Instant::now();
    let out = main.export_all(500, Some(&spec), &mut |_| Ok(())).unwrap();
    t.join().unwrap();
    assert!(
        started.elapsed() >= std::time::Duration::from_millis(2500),
        "the read waited for the lock"
    );
    let lines = out.tables.iter().find(|x| x.table == "lines").unwrap();
    assert_eq!(lines.rows, 2500);
    assert_eq!((lines.rows as i64, lines.md5.clone()), w.facts("lines"));
}

#[test]
fn the_digest_statement_groups_row_digests_into_buckets() {
    // The statement groups the row digests into buckets by their first three hex digits, so no
    // text it builds holds more than a bucket's share (PostgreSQL stops a text at 1 GB, about 33
    // million row digests). Read from the statement itself; the digest's value is checked against
    // the test's own computation in the other tests.
    let sql = facts_sql("mod_notes", "items", 'r');
    assert!(sql.contains("GROUP BY"), "{sql}");
    assert!(sql.contains("left(h, 3)"), "{sql}");
    assert!(sql.contains("FROM ONLY \"mod_notes\".\"items\""), "{sql}");
    assert!(facts_sql("mod_notes", "p", 'p').contains("FROM \"mod_notes\".\"p\""));
}

#[test]
fn rows_are_read_in_the_order_of_the_key_or_of_the_row_text() {
    // Read from the statement itself; the order of real rows is checked in the test below and in
    // the backup tests of `obop-ops` (`modbackup::tests::order`).
    let key = RowOrder::Key(vec![("\"id\"".into(), false), ("\"code\"".into(), true)]);
    let sql = rows_sql("mod_notes", "items", 'r', &key);
    assert_eq!(
        sql,
        "SELECT w.*::text FROM ONLY \"mod_notes\".\"items\" w ORDER BY w.\"id\", w.\"code\" COLLATE \"C\""
    );
    let text = rows_sql("mod_notes", "items", 'p', &RowOrder::Text);
    assert!(text.contains("FROM \"mod_notes\".\"items\" w"), "{text}");
    assert!(text.ends_with("ORDER BY t COLLATE \"C\""), "{text}");
}

#[test]
fn a_table_is_ordered_by_its_primary_key_without_the_locale_of_the_database() {
    let Some(db) = TestDb::new() else { return };
    let mut c = db.connect();
    c.batch_execute(
        "CREATE SCHEMA mod_ord;
         CREATE TYPE mod_ord.mood AS ENUM ('calm', 'angry');
         CREATE DOMAIN mod_ord.small AS integer;
         CREATE TABLE mod_ord.by_number (id bigint PRIMARY KEY, v text);
         CREATE TABLE mod_ord.by_text (code text PRIMARY KEY, v text);
         CREATE TABLE mod_ord.by_c_text (code text COLLATE \"C\" PRIMARY KEY, v text);
         CREATE TABLE mod_ord.by_two (a integer, \"B b\" varchar(10), v text, PRIMARY KEY (\"B b\", a));
         CREATE TABLE mod_ord.by_enum (m mod_ord.mood PRIMARY KEY);
         CREATE TABLE mod_ord.by_uuid (u uuid PRIMARY KEY);
         CREATE TABLE mod_ord.by_domain (d mod_ord.small PRIMARY KEY);
         CREATE TABLE mod_ord.by_array (t text[] PRIMARY KEY);
         CREATE TABLE mod_ord.by_include (id integer, j json, PRIMARY KEY (id) INCLUDE (j));
         CREATE TABLE mod_ord.no_key (a integer, v text);
         CREATE TABLE mod_ord.unique_only (a integer UNIQUE NOT NULL, v text);",
    )
    .unwrap();
    let mut order = |t: &str| {
        row_order_of(&mut c, "mod_ord", t)
            .ok()
            .expect("the order of the table")
    };
    assert_eq!(
        order("by_number"),
        RowOrder::Key(vec![("id".into(), false)])
    );
    assert_eq!(order("by_text"), RowOrder::Key(vec![("code".into(), true)]));
    assert_eq!(
        order("by_c_text"),
        RowOrder::Key(vec![("code".into(), false)])
    );
    assert_eq!(
        order("by_two"),
        RowOrder::Key(vec![("\"B b\"".into(), true), ("a".into(), false)])
    );
    assert_eq!(order("by_enum"), RowOrder::Key(vec![("m".into(), false)]));
    assert_eq!(order("by_uuid"), RowOrder::Key(vec![("u".into(), false)]));
    assert_eq!(order("by_array"), RowOrder::Key(vec![("t".into(), true)]));
    // An INCLUDE column is not part of the key: a type with no ordering (json) there is no problem.
    assert_eq!(
        order("by_include"),
        RowOrder::Key(vec![("id".into(), false)])
    );
    // A domain over a type without a collation is not taken as it is: the text of the row.
    assert_eq!(order("by_domain"), RowOrder::Text);
    // A unique index that is not the primary key does not count.
    assert_eq!(order("no_key"), RowOrder::Text);
    assert_eq!(order("unique_only"), RowOrder::Text);
    // The statement of the INCLUDE table runs.
    let sql = rows_sql("mod_ord", "by_include", 'r', &order("by_include"));
    c.batch_execute("INSERT INTO mod_ord.by_include VALUES (2, '{}'), (1, '[]')")
        .unwrap();
    assert_eq!(c.query(&sql, &[]).unwrap().len(), 2);
}

#[test]
fn a_text_key_comes_in_byte_order_whatever_the_collation_of_the_database() {
    let Some(db) = TestDb::new() else { return };
    let mut c = db.connect();
    c.batch_execute(
        "CREATE SCHEMA mod_ord;
         CREATE TABLE mod_ord.k (code text PRIMARY KEY, v integer);
         CREATE TABLE mod_ord.t (a text, b integer);
         INSERT INTO mod_ord.k VALUES ('b', 1), ('B', 2), ('a', 3), ('C', 4), ('_x', 5), ('Z', 6), ('é', 7), ('e', 8);
         INSERT INTO mod_ord.t VALUES ('b', 1), ('B', 2), ('a', 3), ('C', 4), ('_x', 5), ('Z', 6), ('é', 7), ('e', 8), ('e', 8);",
    )
    .unwrap();
    for (table, expect_key) in [("k", true), ("t", false)] {
        let order = row_order_of(&mut c, "mod_ord", table)
            .ok()
            .expect("the order of the table");
        assert_eq!(matches!(order, RowOrder::Key(_)), expect_key, "{table}");
        let sql = rows_sql("mod_ord", table, 'r', &order);
        let got: Vec<String> = c
            .query(&sql, &[])
            .unwrap()
            .iter()
            .map(|r| r.get(0))
            .collect();
        let mut want = got.clone();
        want.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        assert_eq!(got, want, "{table}: {got:?}");
        assert_eq!(got.len(), if expect_key { 8 } else { 9 });
    }
}
