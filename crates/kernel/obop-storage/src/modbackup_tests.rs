//! D99, S3a: module rows in a backup, at the storage layer. The tests need a server (the one
//! `OBOP_TEST_POSTGRES_URL` names, PostgreSQL 18 in CI) and skip without it. They prove what the
//! decision record asks of S3a: the rows are read at the snapshot of the records and only with the
//! module's own role, two roles and one snapshot and a writer that commits in between, and the
//! rows come back with their own types.

use crate::modbackup::*;
use crate::modsql::{ModuleSqlConfig, ModuleSqlPool, group_role_of, provision};
use crate::testing::TestDb;
use crate::{Backend, Ddl, Fields, OpenOptions};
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
        doubled numeric GENERATED ALWAYS AS (price * 2) STORED
    )",
    "CREATE FUNCTION mod_notes.audit_fn() RETURNS trigger LANGUAGE plpgsql
        SET search_path = mod_notes, pg_temp AS $$ BEGIN INSERT INTO audit (item_id) VALUES (NEW.id); RETURN NEW; END $$",
    "CREATE TRIGGER items_audit AFTER INSERT ON mod_notes.items FOR EACH ROW EXECUTE FUNCTION mod_notes.audit_fn()",
    "CREATE TABLE mod_notes.lines (id serial PRIMARY KEY, item_id bigint NOT NULL REFERENCES mod_notes.items(id), qty int)",
    "CREATE TABLE mod_notes.empty_one (id int)",
];

const ROWS: &str = "
INSERT INTO mod_notes.items (parent_id, name, price, pct, at, day, span, raw, tags, meta, ratio, mood, uid, flag)
VALUES
 (NULL, 'plain', 12345678901234567890.1234567890, 99.5, '2024-02-29 23:59:59.123456+02', '2024-02-29', '1 year 2 mons 3 days 04:05:06.789', '\\x00ff10', ARRAY['a','b c','d,e','\"q\"',NULL,'{x}',''], '{\"k\": [1, 2.50, null, {\"z\": \"\\u00e5\"}], \"n\": 1e400}', 0.30000000000000004, 'it''s odd', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', true),
 (1, E'line1\\nline2\\ttab \\\\ back ''quote'' \"dq\" \u{e5}\u{e4}\u{f6} \u{1f600}', -0.0000000001, 0, 'infinity', '-infinity', '-3 days', '\\x', '{}', 'null', -0.0, 'calm', NULL, false),
 (NULL, '', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 'NaN', NULL, NULL, NULL);
UPDATE mod_notes.items SET parent_id = 3 WHERE id = 1;
INSERT INTO mod_notes.lines (item_id, qty) SELECT 1 + (g % 3), g FROM generate_series(1, 2500) g;
";

/// What the test needs: a scratch database with a module login, the module `notes` provisioned and
/// its tables made (as the administrator of the test server, who stands for the owner role).
struct World {
    db: Option<TestDb>,
    login: String,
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
            login,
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
             SET extra_float_digits = 3; SET bytea_output = 'hex'",
        )
        .unwrap();
        let r = c
            .query_one(
                &format!(
                    "SELECT count(*), coalesce(md5(string_agg(md5(t::text), '' ORDER BY md5(t::text) COLLATE \"C\")), md5('')) FROM ONLY mod_notes.{table} t"
                ),
                &[],
            )
            .unwrap();
        (r.get(0), r.get(1))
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
            && let Ok(mut c) = crate::tls::connect(&url)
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
    crate::open(w.db().url()).unwrap()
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
    let b = crate::tracked::Tracked::new(crate::open("memory:").unwrap());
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
    let mut as_main = crate::tls::connect(&main_url).unwrap();
    let e = as_main
        .query("SELECT 1 FROM mod_notes.items LIMIT 1", &[])
        .unwrap_err();
    assert_eq!(e.code().map(|c| c.code()), Some("42501"), "{e}");
    let main = crate::open_options(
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
    // each item it saw, and must not run.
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
    b.module_wipe("mod_notes").unwrap();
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
    assert!(b.module_wipe("public").is_err(), "only a module schema");
}
