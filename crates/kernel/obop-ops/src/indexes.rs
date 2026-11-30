//! The reconcile pass of the declared and automatic indexes (D78 Decision 5): make what the
//! registry wants exist, record each build in the migration ledger, and report or prune what it
//! no longer wants.
//!
//! * `reconcile` builds every wanted index that is missing or INVALID, one statement at a time
//!   (`Backend::index_build`), and runs `ANALYZE obop_record` once when it built something. Each
//!   build leaves a ledger row `index/{name}` with the module `storage`: `partial` before the
//!   statement and `applied` after it, so `drift()` and `verify`, which read only the `core/NNNN`
//!   rows, are not disturbed. A failure is a separate row `index/{name}/failed-{ms}`.
//! * The worker runs the pass at start and every 30 s, only when `OBOP_INDEX_BUILD=on` (the
//!   default is `off`) and the store is PostgreSQL. A role that does not own the records table
//!   gets `needs_owner` and the worker stops asking; the operator runs the same command with the
//!   owner's address (`--owner-db`).
//! * `prune` drops the `obop_ix_` indexes that nothing wants. An orphan is reported by the
//!   storage indexes report and dropped only here, on an explicit command.

use obop_migrate::ledger::{self, Class, Ddl, Entry, Status};
use obop_storage::{Backend, DesiredIndex, Health, IndexOutcome, IndexReport, IndexSpec, classify};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often the worker looks.
pub const PASS_EVERY: Duration = Duration::from_secs(30);

/// The value of `OBOP_INDEX_BUILD`: `off` (also unset or empty) or `on`; anything else is an
/// error that names the variable.
pub fn build_enabled_from(v: Option<&str>) -> Result<bool, String> {
    match v.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") | Some("off") => Ok(false),
        Some("on") => Ok(true),
        Some(_) => Err("OBOP_INDEX_BUILD must be on or off".into()),
    }
}

/// What one pass did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Pass {
    /// Indexes built in this pass.
    pub built: Vec<String>,
    /// Indexes that were valid already.
    pub valid: usize,
    /// Skipped because another process is building (or holds the lock).
    pub busy: Vec<String>,
    /// Failed, with the message (never the server's text).
    pub failed: Vec<(String, String)>,
    /// The pass could not go on: `needs_owner`, `needs_direct` or `unsupported`.
    pub stopped: Option<IndexOutcome>,
    /// `ANALYZE obop_record` ran.
    pub analyzed: bool,
}

fn row(spec: &IndexSpec, id: String, status: Status, ms: u64, by: &str, note: &str) -> Entry {
    Entry {
        id,
        module: "storage".into(),
        kind: "sql".into(),
        step: spec.name(),
        version: None,
        name: format!("index {}", spec.describe()),
        class: Class::Expand,
        ddl: Ddl::Concurrent,
        checksum: ledger::sha256_hex(spec.canonical().as_bytes()),
        status,
        at: ledger::now_secs(),
        duration_ms: ms,
        by: by.into(),
        role: "application".into(),
        app_version: obop_types::CORE_VERSION.into(),
        backup_id: None,
        restore_point: None,
        note: note.into(),
        attempts: 1,
    }
}

/// The ledger id of a build.
pub fn ledger_id(name: &str) -> String {
    format!("index/{name}")
}

fn write(backend: &dyn Backend, e: &Entry) {
    // The ledger is a record of what ran; a failure to write it must not undo or hide a build.
    if let Err(err) = backend.apply(&[e.put()]) {
        eprintln!("index ledger row {} was not written: {err}", e.id);
    }
}

/// One pass: build what is missing or invalid. `by` is `server` (the worker) or `operator`.
pub fn reconcile(
    backend: &dyn Backend,
    desired: &[DesiredIndex],
    owner_db: bool,
    by: &str,
) -> Result<Pass, String> {
    let found = backend.index_inventory()?;
    let report = classify(desired, &found);
    let mut pass = Pass::default();
    for r in &report.rows {
        let Some(d) = desired.iter().find(|d| d.spec.name() == r.name) else {
            continue;
        };
        match r.health {
            Health::Valid => {
                pass.valid += 1;
                continue;
            }
            Health::Building => {
                pass.busy.push(r.name.clone());
                continue;
            }
            Health::Missing | Health::Invalid => {}
        }
        let id = ledger_id(&r.name);
        write(
            backend,
            &row(&d.spec, id.clone(), Status::Partial, 0, by, "building"),
        );
        let started = Instant::now();
        match backend.index_build(&d.spec, owner_db) {
            Ok(IndexOutcome::Built) => {
                let ms = started.elapsed().as_millis() as u64;
                write(backend, &row(&d.spec, id, Status::Applied, ms, by, "built"));
                pass.built.push(r.name.clone());
            }
            Ok(IndexOutcome::AlreadyValid) => {
                let ms = started.elapsed().as_millis() as u64;
                write(
                    backend,
                    &row(&d.spec, id, Status::Applied, ms, by, "already valid"),
                );
                pass.valid += 1;
            }
            Ok(IndexOutcome::Busy) | Ok(IndexOutcome::Dropped) => pass.busy.push(r.name.clone()),
            Ok(stop) => {
                // Nothing was attempted (`needs_owner`, `needs_direct`, `unsupported`).
                pass.stopped = Some(stop);
                break;
            }
            Err(msg) => {
                let ms = started.elapsed().as_millis() as u64;
                let fid = format!("{id}/failed-{}", ledger::now_ms());
                write(backend, &row(&d.spec, fid, Status::Failed, ms, by, &msg));
                pass.failed.push((r.name.clone(), msg));
            }
        }
    }
    if !pass.built.is_empty() {
        pass.analyzed = backend.index_analyze(owner_db).is_ok();
    }
    Ok(pass)
}

/// What the registry wants beside what the database holds.
pub fn report(backend: &dyn Backend, desired: &[DesiredIndex]) -> Result<IndexReport, String> {
    Ok(classify(desired, &backend.index_inventory()?))
}

/// Drop the orphans (`obop_ix_` indexes nothing wants). `dry_run` lists them only.
pub fn prune(
    backend: &dyn Backend,
    desired: &[DesiredIndex],
    owner_db: bool,
    dry_run: bool,
) -> Result<Vec<(String, Option<IndexOutcome>)>, String> {
    let rep = report(backend, desired)?;
    let mut out = Vec::new();
    for o in rep.orphans {
        if dry_run {
            out.push((o.name, None));
            continue;
        }
        let outcome = backend.index_drop(&o.name, owner_db)?;
        out.push((o.name, Some(outcome)));
    }
    Ok(out)
}

/// Run the pass at start and every [`PASS_EVERY`] on a thread of its own. `wanted` is asked
/// every time, so a module installed later is picked up. The thread ends when the role cannot
/// build (`needs_owner`, `needs_direct`, `unsupported`: asking again changes nothing) or the
/// store is not PostgreSQL.
pub fn spawn_worker(
    backend: Arc<dyn Backend>,
    wanted: Arc<dyn Fn() -> Vec<DesiredIndex> + Send + Sync>,
) -> Option<std::thread::JoinHandle<()>> {
    if backend.kind() != "postgres" {
        return None;
    }
    std::thread::Builder::new()
        .name("obop-index-build".into())
        .spawn(move || {
            loop {
                match reconcile(&*backend, &wanted(), false, "server") {
                    Ok(p) => {
                        for (name, why) in &p.failed {
                            eprintln!("index {name}: {why}");
                        }
                        if let Some(stop) = &p.stopped {
                            eprintln!(
                                "index build stopped ({stop:?}): the build needs the owner's address (OBOP_DATABASE_OWNER_URL), run it with --owner-db"
                            );
                            return;
                        }
                    }
                    Err(e) => eprintln!("index pass failed: {e}"),
                }
                std::thread::sleep(PASS_EVERY);
            }
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    use obop_storage::keyexpr::Slot;
    use obop_storage::testing::TestDb;
    use obop_storage::{Origin, SpecCol, SpecKind};

    fn want(spec: IndexSpec) -> DesiredIndex {
        DesiredIndex {
            spec,
            origin: Origin::Declared,
            protected: false,
        }
    }

    fn customer() -> IndexSpec {
        IndexSpec {
            model: Some("order".into()),
            kind: SpecKind::Btree,
            cols: vec![SpecCol {
                field: "customer".into(),
                slot: Slot::Str,
                desc: false,
            }],
            filter: vec![],
        }
    }

    fn seed(db: &TestDb) {
        db.connect()
            .batch_execute(
                "INSERT INTO obop_record (model, id, data) SELECT 'order', 'o' || g,                  jsonb_build_object('customer', 'c' || (g % 20)) FROM generate_series(1, 300) g",
            )
            .unwrap();
    }

    #[test]
    fn ledger_rows_partial_then_applied() {
        let Some(db) = TestDb::new() else { return };
        let b = obop_storage::open(db.url()).unwrap();
        seed(&db);
        db.connect()
            .batch_execute(
                "INSERT INTO obop_record (model, id, data) VALUES ('order', 'long',                  jsonb_build_object('customer', (SELECT string_agg(md5(g::text), '')                  FROM generate_series(1, 400) g)))",
            )
            .unwrap();
        let spec = customer();
        let want_it = [want(spec.clone())];
        // A build that fails leaves the row at `partial` and a separate row `failed`.
        let p = reconcile(&*b, &want_it, false, "operator").unwrap();
        assert_eq!(p.failed.len(), 1, "{p:?}");
        assert!(p.built.is_empty() && !p.analyzed);
        let id = ledger_id(&spec.name());
        let rows = ledger::read_all(&*b).unwrap();
        let mine: Vec<_> = rows.iter().filter(|r| r.module == "storage").collect();
        assert_eq!(mine.len(), 2, "{mine:?}");
        let partial = mine.iter().find(|r| r.id == id).unwrap();
        assert_eq!(partial.status, Status::Partial);
        let failed = mine
            .iter()
            .find(|r| r.id.starts_with(&format!("{id}/failed-")))
            .unwrap();
        assert_eq!(failed.status, Status::Failed);
        assert!(failed.note.contains("SQLSTATE 54000"), "{}", failed.note);
        // The value is mended: the next pass builds it, and the same row is now `applied`.
        db.connect()
            .execute("DELETE FROM obop_record WHERE id = 'long'", &[])
            .unwrap();
        let p = reconcile(&*b, &want_it, false, "operator").unwrap();
        assert_eq!(p.built, [spec.name()], "{p:?}");
        assert!(p.analyzed);
        let rows = ledger::read_all(&*b).unwrap();
        let applied = rows.iter().find(|r| r.id == id).unwrap();
        assert_eq!(applied.status, Status::Applied);
        assert_eq!(applied.module, "storage");
        assert_eq!(
            applied.checksum,
            ledger::sha256_hex(spec.canonical().as_bytes())
        );
        // Nothing of the core ledger was touched, and a third pass has nothing to do.
        let core = |v: &[Entry]| v.iter().filter(|r| r.module == "core").count();
        let p = reconcile(&*b, &want_it, false, "operator").unwrap();
        assert_eq!((p.built.len(), p.valid, p.failed.len()), (0, 1, 0));
        let again = ledger::read_all(&*b).unwrap();
        assert_eq!(core(&again), core(&rows));
        assert_eq!(again.len(), rows.len());
    }

    #[test]
    fn orphan_is_reported_not_dropped_until_prune() {
        let Some(db) = TestDb::new() else { return };
        let b = obop_storage::open(db.url()).unwrap();
        seed(&db);
        let spec = customer();
        let p = reconcile(&*b, &[want(spec.clone())], false, "operator").unwrap();
        assert_eq!(p.built.len(), 1);
        // A hand-made index and a unique rule's index are not the builder's to drop.
        db.connect()
            .batch_execute(
                "CREATE INDEX my_hand_made ON obop_record ((data ->> 'x'));                  CREATE UNIQUE INDEX obop_uq_t_code ON obop_record ((data ->> 'code')) WHERE model = 't'",
            )
            .unwrap();
        // The model no longer wants the index: it is an orphan, reported and still there.
        let rep = report(&*b, &[]).unwrap();
        assert_eq!(rep.orphans.len(), 1);
        assert_eq!(rep.orphans[0].name, spec.name());
        assert_eq!(
            rep.unmanaged
                .iter()
                .map(|u| u.name.as_str())
                .collect::<Vec<_>>(),
            ["my_hand_made"]
        );
        let dry = prune(&*b, &[], false, true).unwrap();
        assert_eq!(dry, [(spec.name(), None)]);
        assert!(
            b.index_inventory()
                .unwrap()
                .iter()
                .any(|f| f.name == spec.name()),
            "a dry run drops nothing"
        );
        // The pass that builds never drops it either.
        reconcile(&*b, &[], false, "server").unwrap();
        assert!(
            b.index_inventory()
                .unwrap()
                .iter()
                .any(|f| f.name == spec.name())
        );
        // Only the prune does, and only the orphan.
        let done = prune(&*b, &[], false, false).unwrap();
        assert_eq!(done, [(spec.name(), Some(IndexOutcome::Dropped))]);
        let names: Vec<String> = b
            .index_inventory()
            .unwrap()
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert!(!names.contains(&spec.name()));
        assert!(names.contains(&"my_hand_made".to_string()));
        assert!(names.contains(&"obop_uq_t_code".to_string()));
    }

    #[test]
    fn the_switch_is_off_unless_it_says_on() {
        assert!(!build_enabled_from(None).unwrap());
        assert!(!build_enabled_from(Some("")).unwrap());
        assert!(!build_enabled_from(Some("off")).unwrap());
        assert!(build_enabled_from(Some("ON")).unwrap());
        assert!(
            build_enabled_from(Some("yes"))
                .unwrap_err()
                .contains("OBOP_INDEX_BUILD")
        );
    }
}
