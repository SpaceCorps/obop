//! The reconcile pass of the declared and automatic indexes (D78 Decision 5): make what the
//! registry wants exist, record each build in the migration ledger, and report or prune what it
//! no longer wants.
//!
//! * `reconcile` builds every wanted index that is missing or INVALID, one statement at a time
//!   (`Backend::index_build`), and runs `ANALYZE obop_record` once when it built something. Each
//!   build leaves a ledger row `index/{name}` with the module `storage`: `partial` before the
//!   statement and `applied` after it, so `drift()` and `verify`, which read only the `core/NNNN`
//!   rows, are not disturbed. A failure is a separate row `index/{name}/failed`, one per index:
//!   a failure with the same reason counts up `attempts` of that row instead of adding another.
//!   A build that was not attempted (`busy`, `needs_owner`, `needs_direct`, `unsupported`)
//!   leaves no row; the `partial` row written before it is taken away again.
//! * The worker runs the pass at start and every 30 s, only when `OBOP_INDEX_BUILD=on` (the
//!   default is `off`) and the store is PostgreSQL. A role that does not own the records table
//!   gets `needs_owner` and the worker stops asking; the operator runs the same command with the
//!   owner's address (`--owner-db`). An index that fails, or that this server cannot build
//!   (`unsupported`: no `pg_trgm`), is tried again after a wait that doubles from one pass to
//!   one hour; the other indexes are built meanwhile.
//! * `prune` drops the `obop_ix_` indexes that nothing wants. An orphan is reported by the
//!   storage indexes report and dropped only here, on an explicit command.

use obop_migrate::ledger::{self, Class, Ddl, Entry, Status};
use obop_storage::{
    Backend, DesiredIndex, Health, IndexOutcome, IndexReport, IndexSpec, Op, classify,
};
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
    /// This server cannot build these (a trigram index without `pg_trgm`), with the reason. The
    /// other indexes go on.
    pub unsupported: Vec<(String, String)>,
    /// Left for a later pass because of an earlier failure (the worker's wait).
    pub deferred: Vec<String>,
    /// The pass could not go on: `needs_owner`, `needs_direct`, or `unsupported` for the whole
    /// store (it is not PostgreSQL).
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
    reconcile_with(backend, desired, owner_db, by, &|_| true)
}

/// As [`reconcile`], but an index for which `due` says no is left for a later pass.
pub fn reconcile_with(
    backend: &dyn Backend,
    desired: &[DesiredIndex],
    owner_db: bool,
    by: &str,
    due: &dyn Fn(&str) -> bool,
) -> Result<Pass, String> {
    let mut pass = Pass::default();
    // Only PostgreSQL builds indexes. Say so before anything is written to the ledger.
    if backend.kind() != "postgres" {
        pass.stopped = Some(IndexOutcome::Unsupported(
            "indexes are built on PostgreSQL only".into(),
        ));
        return Ok(pass);
    }
    let found = backend.index_inventory()?;
    let report = classify(desired, &found);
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
        if !due(&r.name) {
            pass.deferred.push(r.name.clone());
            continue;
        }
        let id = ledger_id(&r.name);
        // The row before the statement says "building" if the process dies in the middle of it.
        // When nothing is attempted it is taken away again, unless an earlier pass wrote it.
        let had_row = matches!(backend.get(ledger::MODEL, &id), Ok(Some(_)));
        write(
            backend,
            &row(&d.spec, id.clone(), Status::Partial, 0, by, "building"),
        );
        let started = Instant::now();
        let not_attempted = || {
            if !had_row {
                let _ = backend.apply(&[Op::Delete {
                    model: ledger::MODEL.into(),
                    id: id.clone(),
                }]);
            }
        };
        match backend.index_build(&d.spec, owner_db) {
            Ok(IndexOutcome::Built) => {
                let ms = started.elapsed().as_millis() as u64;
                let e = row(&d.spec, id.clone(), Status::Applied, ms, by, "built");
                write(backend, &e);
                pass.built.push(r.name.clone());
            }
            Ok(IndexOutcome::AlreadyValid) => {
                let ms = started.elapsed().as_millis() as u64;
                let e = row(
                    &d.spec,
                    id.clone(),
                    Status::Applied,
                    ms,
                    by,
                    "already valid",
                );
                write(backend, &e);
                pass.valid += 1;
            }
            Ok(IndexOutcome::Busy) | Ok(IndexOutcome::Dropped) => {
                not_attempted();
                pass.busy.push(r.name.clone());
            }
            // This index cannot be built here; the others can.
            Ok(IndexOutcome::Unsupported(why)) => {
                not_attempted();
                pass.unsupported.push((r.name.clone(), why));
            }
            Ok(stop) => {
                // `needs_owner` or `needs_direct`: nothing was attempted, and it is the same for
                // every other index.
                not_attempted();
                pass.stopped = Some(stop);
                break;
            }
            Err(msg) => {
                let ms = started.elapsed().as_millis() as u64;
                let fid = format!("{id}/failed");
                let mut failed = row(&d.spec, fid.clone(), Status::Failed, ms, by, &msg);
                // The same reason again counts up the one row of this index.
                if let Ok(Some(old)) = backend.get(ledger::MODEL, &fid)
                    && Entry::from_fields(&fid, &old).is_some_and(|e| e.note == msg)
                {
                    failed.attempts = old
                        .get("attempts")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(1)
                        + 1;
                }
                write(backend, &failed);
                pass.failed.push((r.name.clone(), msg));
            }
        }
    }
    if !pass.built.is_empty() {
        pass.analyzed = backend.index_analyze(owner_db).is_ok();
    }
    Ok(pass)
}

/// How long the worker leaves an index alone after it failed or could not be built: one pass
/// longer for every failure in a row, doubling, up to an hour.
pub fn wait_after(fails: u32) -> Duration {
    let secs = PASS_EVERY
        .as_secs()
        .saturating_mul(1u64 << fails.min(7))
        .min(3_600);
    Duration::from_secs(secs)
}

/// The worker's memory of indexes that failed: when each may be tried again.
#[derive(Default)]
pub struct Backoff {
    until: std::collections::HashMap<String, (u32, Instant)>,
}

impl Backoff {
    /// Whether `name` may be tried now.
    pub fn due(&self, name: &str) -> bool {
        self.until
            .get(name)
            .is_none_or(|(_, t)| Instant::now() >= *t)
    }

    /// Take a pass into account: the indexes that failed or were unsupported wait longer, the
    /// ones that were built are forgotten.
    pub fn note(&mut self, pass: &Pass) {
        let bad = pass
            .failed
            .iter()
            .map(|(n, _)| n)
            .chain(pass.unsupported.iter().map(|(n, _)| n));
        for n in bad {
            let fails = self.until.get(n).map_or(0, |(f, _)| *f) + 1;
            self.until
                .insert(n.clone(), (fails, Instant::now() + wait_after(fails)));
        }
        for n in &pass.built {
            self.until.remove(n);
        }
    }

    /// How many indexes are waiting.
    pub fn waiting(&self) -> usize {
        self.until.len()
    }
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
/// build (`needs_owner`, `needs_direct`: asking again changes nothing) or the store is not
/// PostgreSQL. An index that fails is left alone for a while ([`Backoff`]) and the others go on.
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
            let mut backoff = Backoff::default();
            loop {
                match reconcile_with(&*backend, &wanted(), false, "server", &|n| backoff.due(n)) {
                    Ok(p) => {
                        for (name, why) in &p.failed {
                            eprintln!("index {name}: {why}");
                        }
                        for (name, why) in &p.unsupported {
                            eprintln!("index {name} cannot be built here: {why}");
                        }
                        backoff.note(&p);
                        match &p.stopped {
                            Some(IndexOutcome::NeedsOwner) => {
                                eprintln!(
                                    "index build stopped: this role does not own the records table; run `obop storage index build --owner-db` with OBOP_DATABASE_OWNER_URL set"
                                );
                                return;
                            }
                            Some(IndexOutcome::NeedsDirect) => {
                                eprintln!(
                                    "index build stopped: a pooler in transaction mode cannot run a concurrent build; set OBOP_LOCK_DATABASE_URL to a direct address"
                                );
                                return;
                            }
                            Some(other) => {
                                eprintln!("index build stopped ({other:?})");
                                return;
                            }
                            None => {}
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
            .find(|r| r.id == format!("{id}/failed"))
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
    fn a_store_that_is_not_postgresql_builds_nothing_and_writes_no_ledger_row() {
        let b = obop_storage::open("memory:").unwrap();
        let p = reconcile(&*b, &[want(customer())], false, "operator").unwrap();
        assert!(
            matches!(p.stopped, Some(IndexOutcome::Unsupported(_))),
            "{p:?}"
        );
        assert!(p.built.is_empty() && p.failed.is_empty());
        assert!(
            ledger::read_all(&*b).unwrap().is_empty(),
            "no `building` row for an index nobody builds"
        );
    }

    #[test]
    fn a_failing_index_waits_longer_each_time_and_a_built_one_is_forgotten() {
        assert_eq!(wait_after(1), Duration::from_secs(60));
        assert_eq!(wait_after(2), Duration::from_secs(120));
        assert_eq!(wait_after(50), Duration::from_secs(3_600));
        let mut b = Backoff::default();
        assert!(b.due("obop_ix_a"));
        let bad = Pass {
            failed: vec![("obop_ix_a".into(), "x".into())],
            unsupported: vec![("obop_ix_b".into(), "no pg_trgm".into())],
            ..Pass::default()
        };
        b.note(&bad);
        assert!(!b.due("obop_ix_a") && !b.due("obop_ix_b") && b.due("obop_ix_c"));
        assert_eq!(b.waiting(), 2);
        b.note(&Pass {
            built: vec!["obop_ix_a".into()],
            ..Pass::default()
        });
        assert!(b.due("obop_ix_a") && !b.due("obop_ix_b"));
    }

    #[test]
    fn the_same_failure_counts_up_one_ledger_row_and_a_deferred_index_is_not_tried() {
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
        for _ in 0..3 {
            let p = reconcile(&*b, &want_it, false, "server").unwrap();
            assert_eq!(p.failed.len(), 1, "{p:?}");
        }
        let id = format!("{}/failed", ledger_id(&spec.name()));
        let rows: Vec<_> = ledger::read_all(&*b)
            .unwrap()
            .into_iter()
            .filter(|r| r.module == "storage")
            .collect();
        // One `partial` row and one `failed` row, however often it failed.
        assert_eq!(rows.len(), 2, "{rows:?}");
        let failed = rows.iter().find(|r| r.id == id).unwrap();
        assert_eq!(failed.attempts, 3);
        // An index that waits is not attempted: nothing runs and nothing is written.
        let p = reconcile_with(&*b, &want_it, false, "server", &|_| false).unwrap();
        assert_eq!(p.deferred, [spec.name()]);
        assert!(p.failed.is_empty());
        let again = ledger::read_all(&*b).unwrap();
        assert_eq!(again.iter().filter(|r| r.module == "storage").count(), 2);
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
