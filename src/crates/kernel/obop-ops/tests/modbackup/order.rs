//! I-01: a backup writes every line of its stream in a fixed order, so a
//! database that was restored from a backup, with no write in between, backs up to the same
//! `content_sha256` as the backup it came from.
//!
//! The tests run on the PostgreSQL server `OBOP_TEST_POSTGRES_URL` names (17 and 18 are both run
//! by the lane that wrote them) and skip without it. Every table of the module is made so that the
//! order in which the database happens to return its rows differs from the order of its key.

use super::*;
use flate2::read::GzDecoder;
use obop_storage::blob::{Blobs, Catalog, NewBlob};
use std::io::{BufRead, BufReader};

const ORDER_TABLES: &str = "
CREATE TABLE {schema}.ledger (id bigint PRIMARY KEY, note text NOT NULL, qty integer);
CREATE TABLE {schema}.label (code text PRIMARY KEY, title text);
CREATE TABLE {schema}.pair (a integer, b text, c text, PRIMARY KEY (a, b));
CREATE TABLE {schema}.loose (a integer, b text);
CREATE TABLE {schema}.counted (id bigserial PRIMARY KEY, v text);
CREATE TABLE {schema}.ident (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, v text);
";

fn order_migrations() -> Vec<ModuleMigration> {
    vec![
        ModuleMigration::sql("tables", ORDER_TABLES)
            .tables(&["ledger", "label", "pair", "loose", "counted", "ident"]),
    ]
}

/// A source whose records and module tables are all written, changed and deleted so that the
/// order a scan returns is not the order of the key. `rows` is the size of the biggest table.
fn disordered(w: &World, rows: u32) -> Arc<dyn Backend> {
    let b = w.backend();
    // Records, written from the last to the first, some changed, some deleted.
    for i in (0..200).rev() {
        let f: Fields = serde_json::from_str(&format!("{{\"n\": {i}}}")).unwrap();
        b.insert("party", &format!("p{i:03}"), &f).unwrap();
    }
    for i in (0..200).step_by(3) {
        let f: Fields = serde_json::from_str(&format!("{{\"n\": {}}}", i + 1000)).unwrap();
        b.update("party", &format!("p{i:03}"), &f).unwrap();
    }
    for i in (0..200).step_by(7) {
        b.delete("party", &format!("p{i:03}")).unwrap();
    }
    let r = w
        .migrator(&b, &order_migrations())
        .run(false)
        .expect("the steps run");
    assert_eq!(r.module_applied.len(), 1, "{r:?}");
    let mut c = w.admin();
    c.batch_execute(&format!(
        "
        -- The biggest table is written from the last key to the first and then changed in the
        -- middle, so a scan returns neither the key order nor the order of the first write.
        INSERT INTO mod_notes.ledger (id, note, qty)
          SELECT g, 'note ' || g || repeat('x', 30), g % 97 FROM generate_series(1, {rows}) g ORDER BY g DESC;
        UPDATE mod_notes.ledger SET qty = qty + 1 WHERE id % 3 = 0;
        DELETE FROM mod_notes.ledger WHERE id % 11 = 0;
        INSERT INTO mod_notes.ledger (id, note, qty)
          SELECT g, 'again ' || g, 1 FROM generate_series(1, {rows}) g WHERE g % 11 = 0 AND g % 2 = 0;
        -- A text key, written in the order of its hash.
        INSERT INTO mod_notes.label (code, title)
          SELECT 'c' || g, 'title ' || g FROM generate_series(1, 900) g ORDER BY md5(g::text);
        UPDATE mod_notes.label SET title = title || '!' WHERE code LIKE 'c1%';
        -- A key of two columns.
        INSERT INTO mod_notes.pair (a, b, c)
          SELECT g % 40, 'b' || (g / 40), 'c' || g FROM generate_series(1, 2000) g ORDER BY md5(g::text);
        -- No key at all: the order is that of the text of the row.
        INSERT INTO mod_notes.loose (a, b)
          SELECT g % 50, 'b' || (g * 7 % 101) FROM generate_series(1, 1500) g ORDER BY md5(g::text);
        INSERT INTO mod_notes.loose (a, b) SELECT 7, 'same' FROM generate_series(1, 3);
        UPDATE mod_notes.loose SET b = b || 'u' WHERE a = 3;
        -- Sequences: one is called, one is not.
        INSERT INTO mod_notes.counted (v) SELECT 'v' || g FROM generate_series(1, 300) g ORDER BY md5(g::text);
        UPDATE mod_notes.counted SET v = v || 'u' WHERE id % 5 = 0;
        "
    ))
    .unwrap();
    b
}

/// The pseudo-lines of a plain backup, per table, in file order: `(model, row text)`.
fn module_lines(path: &std::path::Path) -> Vec<(String, String)> {
    let f = std::fs::File::open(path).unwrap();
    let mut out = Vec::new();
    for line in BufReader::new(GzDecoder::new(f)).lines() {
        let j: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
        let Some(m) = j["m"].as_str() else { continue };
        if m.starts_with("sql.") {
            let d = &j["d"];
            let text = match d["row"].as_str() {
                Some(r) => r.to_string(),
                None => d.to_string(),
            };
            out.push((m.to_string(), text));
        }
    }
    out
}

/// The first field of the text of a row (`(7,"a b",x)` gives `7`, `("a b",x)` gives `a b`).
fn first_field(row: &str) -> String {
    let inner = row.strip_prefix('(').unwrap();
    if let Some(rest) = inner.strip_prefix('"') {
        rest.split('"').next().unwrap().to_string()
    } else {
        inner.split([',', ')']).next().unwrap().to_string()
    }
}

fn rows_of<'a>(lines: &'a [(String, String)], table: &str) -> Vec<&'a str> {
    let model = format!("sql.mod_notes.{table}");
    lines
        .iter()
        .filter(|(m, _)| *m == model)
        .map(|(_, r)| r.as_str())
        .collect()
}

#[test]
fn module_rows_are_written_in_the_order_of_the_key_and_a_table_without_one_in_the_order_of_its_text()
 {
    let Some(w) = World::new(true) else { return };
    let src = disordered(&w, 3000);
    let dir = Dir::new();
    let mb = w.backup_side(&order_migrations());
    let c = backup_at(&src, &mb, &dir, T0);
    let lines = module_lines(&c.data_path);

    // A key of one number: ascending by value, not by the text of the number.
    let ids: Vec<i64> = rows_of(&lines, "ledger")
        .iter()
        .map(|r| first_field(r).parse().unwrap())
        .collect();
    assert!(ids.len() > 2500, "{}", ids.len());
    assert!(
        ids.windows(2).all(|p| p[0] < p[1]),
        "ledger is not in key order"
    );
    // A text key: the bytes of the key, not the order of the locale.
    let codes: Vec<String> = rows_of(&lines, "label")
        .iter()
        .map(|r| first_field(r))
        .collect();
    assert_eq!(codes.len(), 900);
    assert!(
        codes.windows(2).all(|p| p[0].as_bytes() < p[1].as_bytes()),
        "label is not in key order"
    );
    // A key of two columns.
    let pairs: Vec<(i64, String)> = rows_of(&lines, "pair")
        .iter()
        .map(|r| {
            let inner = r.strip_prefix('(').unwrap();
            let mut it = inner.splitn(3, ',');
            (
                it.next().unwrap().parse().unwrap(),
                it.next().unwrap().trim_matches('"').to_string(),
            )
        })
        .collect();
    assert_eq!(pairs.len(), 2000);
    assert!(
        pairs
            .windows(2)
            .all(|p| (p[0].0, p[0].1.as_bytes()) < (p[1].0, p[1].1.as_bytes())),
        "pair is not in key order"
    );
    // No key: the bytes of the row text.
    let loose = rows_of(&lines, "loose");
    assert_eq!(loose.len(), 1503);
    assert!(
        loose.windows(2).all(|p| p[0].as_bytes() <= p[1].as_bytes()),
        "loose is not in the order of its text"
    );
    let counted: Vec<i64> = rows_of(&lines, "counted")
        .iter()
        .map(|r| first_field(r).parse().unwrap())
        .collect();
    assert!(counted.windows(2).all(|p| p[0] < p[1]));
}

/// The facts of the module part of a manifest, to compare two backups.
fn module_facts(c: &backup::Created) -> Vec<(String, u64, String)> {
    c.manifest
        .modules
        .as_ref()
        .unwrap()
        .tables
        .iter()
        .map(|t| (t.table.clone(), t.rows, t.md5.clone()))
        .collect()
}

#[test]
fn a_restored_database_backs_up_to_the_content_digest_of_the_backup_it_came_from() {
    let Some(w) = World::new(true) else { return };
    let src = disordered(&w, 3000);
    let migs = order_migrations();
    let (d1, d2, d3) = (Dir::new(), Dir::new(), Dir::new());
    let b1 = backup_at(&src, &w.backup_side(&migs), &d1, T0);
    let again = backup_at(&src, &w.backup_side(&migs), &d3, T0 + 1);
    assert_eq!(
        again.manifest.content_sha256, b1.manifest.content_sha256,
        "two backups of one state are the same"
    );
    backup::verify_with(&b1.data_path, &Keys::none()).unwrap();

    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    restore(&dst, Some(&w2.restore_side(&migs)), &b1.data_path, false).unwrap();
    // The data are the same: the table digests do not depend on any order.
    for t in ["ledger", "label", "pair", "loose", "counted", "ident"] {
        assert_eq!(w2.facts(t), w.facts(t), "{t}");
    }
    let b2 = backup_at(&dst, &w2.backup_side(&migs), &d2, T0);
    backup::verify_with(&b2.data_path, &Keys::none()).unwrap();

    assert_eq!(b2.manifest.records, b1.manifest.records);
    assert_eq!(b2.manifest.records_sha256, b1.manifest.records_sha256);
    assert_eq!(module_facts(&b2), module_facts(&b1));
    assert_eq!(
        b2.manifest.modules.as_ref().unwrap().sequences,
        b1.manifest.modules.as_ref().unwrap().sequences
    );
    // The line streams, line by line, so a difference names its table.
    assert_eq!(module_lines(&b2.data_path), module_lines(&b1.data_path));
    assert_eq!(
        b2.manifest.content_sha256, b1.manifest.content_sha256,
        "a restored database backs up to the content digest of its source"
    );
}

#[test]
fn a_restore_of_a_restore_keeps_the_content_digest() {
    let Some(w) = World::new(true) else { return };
    let src = disordered(&w, 1200);
    let migs = order_migrations();
    let (d1, d2, d3) = (Dir::new(), Dir::new(), Dir::new());
    let b1 = backup_at(&src, &w.backup_side(&migs), &d1, T0);
    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    restore(&dst, Some(&w2.restore_side(&migs)), &b1.data_path, false).unwrap();
    let b2 = backup_at(&dst, &w2.backup_side(&migs), &d2, T0);
    let Some(w3) = World::new(true) else { return };
    let dst3 = w3.backend();
    restore(&dst3, Some(&w3.restore_side(&migs)), &b2.data_path, false).unwrap();
    let b3 = backup_at(&dst3, &w3.backup_side(&migs), &d3, T0);
    assert_eq!(b2.manifest.content_sha256, b1.manifest.content_sha256);
    assert_eq!(b3.manifest.content_sha256, b1.manifest.content_sha256);
}

/// A copy of a plain backup written the way a build before the order was fixed could have written
/// it: the module rows of every table in another order (here reversed). The data file, the end
/// line and the manifest are made again, so the pair is a valid backup that differs from the
/// original only in the order of those lines (and so in `content_sha256` and the file digest).
fn written_in_another_order(from: &backup::Created, dir: &std::path::Path) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let f = std::fs::File::open(&from.data_path).unwrap();
    let lines: Vec<String> = BufReader::new(GzDecoder::new(f))
        .lines()
        .map(|l| l.unwrap())
        .collect();
    let is_row = |l: &String| l.contains("\"m\":\"sql.mod_notes.") && !l.contains("$seq");
    let at = lines.iter().position(is_row).unwrap();
    let mut rows: Vec<String> = lines.iter().filter(|l| is_row(l)).cloned().collect();
    rows.reverse();
    let mut body: Vec<String> = lines
        .iter()
        .filter(|l| !is_row(l))
        .skip(1)
        .cloned()
        .collect();
    // `at` counts the header; the rows go back to where the first of them was.
    for (i, r) in rows.into_iter().enumerate() {
        body.insert(at - 1 + i, r);
    }
    let end = body.pop().unwrap();
    let mut content = Sha256::new();
    for l in &body {
        content.update(format!("{l}\n").as_bytes());
    }
    let content = content
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let mut end: serde_json::Value = serde_json::from_str(&end).unwrap();
    end["content_sha256"] = content.clone().into();
    let data = dir.join("old-order.jsonl.gz");
    let mut gz = flate2::write::GzEncoder::new(
        std::fs::File::create(&data).unwrap(),
        flate2::Compression::fast(),
    );
    writeln!(gz, "{}", lines[0]).unwrap();
    for l in &body {
        writeln!(gz, "{l}").unwrap();
    }
    writeln!(gz, "{end}").unwrap();
    gz.finish().unwrap();
    let bytes = std::fs::read(&data).unwrap();
    let mut m: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&from.manifest_path).unwrap()).unwrap();
    m["data_file"] = "old-order.jsonl.gz".into();
    m["data_sha256"] = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        .into();
    m["data_bytes"] = bytes.len().into();
    m["content_sha256"] = content.into();
    std::fs::write(
        dir.join("old-order.jsonl.gz.manifest.json"),
        serde_json::to_string_pretty(&m).unwrap(),
    )
    .unwrap();
    data
}

#[test]
fn a_backup_written_in_another_order_still_verifies_and_restores_into_a_database_that_backs_up_in_the_fixed_order()
 {
    let Some(w) = World::new(true) else { return };
    let src = disordered(&w, 800);
    let migs = order_migrations();
    let (d1, d2) = (Dir::new(), Dir::new());
    let b1 = backup_at(&src, &w.backup_side(&migs), &d1, T0);
    let old = written_in_another_order(&b1, &d1.0);
    let v = backup::verify_with(&old, &Keys::none()).unwrap();
    assert_ne!(
        v.manifest.content_sha256, b1.manifest.content_sha256,
        "the copy is in another order"
    );
    assert_eq!(v.manifest.records_sha256, b1.manifest.records_sha256);

    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    restore(&dst, Some(&w2.restore_side(&migs)), &old, false).unwrap();
    for t in ["ledger", "label", "pair", "loose", "counted", "ident"] {
        assert_eq!(w2.facts(t), w.facts(t), "{t}");
    }
    // What the restored database writes is the fixed order, whatever order the old file had.
    let b2 = backup_at(&dst, &w2.backup_side(&migs), &d2, T0);
    assert_eq!(b2.manifest.records_sha256, b1.manifest.records_sha256);
    assert_eq!(module_facts(&b2), module_facts(&b1));
    assert_eq!(b2.manifest.content_sha256, b1.manifest.content_sha256);
}

#[test]
fn the_order_of_every_other_source_survives_a_restore_too() {
    // Records (written backwards, changed, deleted), the change history, and uploaded files.
    let Some(w) = World::new(true) else { return };
    let src = disordered(&w, 200);
    let migs = order_migrations();
    let blobs = Catalog::memory(src.clone());
    for i in (0..12u32).rev() {
        let bytes: Vec<u8> = (0..400u32)
            .map(|k| ((k * 7 + i * 13) % 251) as u8)
            .collect();
        blobs
            .put(
                &bytes,
                NewBlob {
                    content_type: "image/png".into(),
                    uploader: format!("u{i}"),
                    ..NewBlob::default()
                },
            )
            .unwrap();
    }
    let (d1, d2) = (Dir::new(), Dir::new());
    let mb = w.backup_side(&migs);
    let b1 = backup::create_at_with_modules(
        &src,
        Some(&blobs),
        Some(&mb),
        0,
        &d1.0,
        &Keys::none(),
        T0,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(b1.manifest.blobs, 12);
    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    let fresh = Catalog::memory(dst.clone());
    backup::restore_with_modules(
        &dst,
        Some(&fresh),
        Some(&w2.restore_side(&migs)),
        latest(),
        &b1.data_path,
        RestoreOptions {
            force: false,
            dry_run: false,
        },
        &Keys::none(),
        Vec::new(),
        &mut |_| {},
    )
    .unwrap();
    let mb2 = w2.backup_side(&migs);
    let b2 = backup::create_at_with_modules(
        &dst,
        Some(&fresh),
        Some(&mb2),
        0,
        &d2.0,
        &Keys::none(),
        T0,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(b2.manifest.blobs, 12);
    assert_eq!(b2.manifest.records_sha256, b1.manifest.records_sha256);
    assert_eq!(b2.manifest.content_sha256, b1.manifest.content_sha256);
}

/// How many rows of the table `ledger` make it big enough for PostgreSQL to read it with
/// synchronised scans (a table over a quarter of `shared_buffers`), and `None` where the server
/// is set so large that a test would need hundreds of megabytes.
fn rows_for_synchronised_scans(w: &World) -> Option<u32> {
    let bytes: i64 = w
        .admin()
        .query_one(
            "SELECT pg_size_bytes(current_setting('shared_buffers'))",
            &[],
        )
        .unwrap()
        .get(0);
    // A row of the table is about 100 bytes with its header; a third more than the threshold.
    let need = bytes / 4 * 4 / 3;
    (need <= 160 * 1024 * 1024).then_some((need / 100) as u32)
}

/// A reader that stops early (a `LIMIT`, a probe, an interrupted query) leaves the position it
/// reached as the hint where the next scan of a big table starts, so a scan without an order
/// returns the rows from there and wraps round: the order of the same rows moves with no write.
fn stop_a_scan_half_way(w: &World, rows: u32) {
    let mut c = w.admin();
    c.batch_execute("SET max_parallel_workers_per_gather = 0; SET synchronize_seqscans = on")
        .unwrap();
    c.query(
        &format!("SELECT 1 FROM mod_notes.ledger OFFSET {} LIMIT 1", rows / 2),
        &[],
    )
    .unwrap();
}

#[test]
fn a_scan_that_stops_early_does_not_change_the_order_of_a_backup_of_the_same_rows() {
    let Some(w) = World::new(true) else { return };
    let Some(rows) = rows_for_synchronised_scans(&w) else {
        eprintln!("skipped: shared_buffers is too large for a table that synchronised scans read");
        return;
    };
    let src = disordered(&w, rows);
    let migs = order_migrations();
    let (d1, d2, d3) = (Dir::new(), Dir::new(), Dir::new());
    let b1 = backup_at(&src, &w.backup_side(&migs), &d1, T0);
    // The same state, after another session read half of the table and stopped.
    stop_a_scan_half_way(&w, rows);
    let b2 = backup_at(&src, &w.backup_side(&migs), &d2, T0);
    assert_eq!(module_facts(&b2), module_facts(&b1));
    assert_eq!(
        b2.manifest.content_sha256, b1.manifest.content_sha256,
        "a reader that stopped early changed the order of a backup of the same rows"
    );

    // The same after a restore: the restored table is read, and a reader stops half way in it.
    let Some(w2) = World::new(true) else { return };
    let dst = w2.backend();
    restore(&dst, Some(&w2.restore_side(&migs)), &b1.data_path, false).unwrap();
    stop_a_scan_half_way(&w2, rows);
    let b3 = backup_at(&dst, &w2.backup_side(&migs), &d3, T0);
    assert_eq!(
        b3.manifest.content_sha256, b1.manifest.content_sha256,
        "a restored database backs up to the content digest of its source"
    );
}
