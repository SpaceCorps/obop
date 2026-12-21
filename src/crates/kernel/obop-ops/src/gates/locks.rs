//! What the `lock_time` check of a rehearsal measures on PostgreSQL (W63, H-18): how long the run
//! held a lock that other sessions of the database would have waited for.
//!
//! The check used to judge a table-locking step by the time of its whole transaction, as the
//! ledger records it. That time also holds the work the step does under no lock, its wait for a
//! pooled connection and the speed of the machine, so a loaded machine failed steps that block
//! nobody: a step whose locks are all on relations made in its own transaction holds them on
//! something no other session can see, however long it takes.
//!
//! On PostgreSQL the rehearsal now watches `pg_locks` from a connection of its own while the plan
//! runs. A lock counts when it is a granted relation lock in a mode that keeps writers out
//! (`ShareLock`, `ShareRowExclusiveLock`, `ExclusiveLock` or `AccessExclusiveLock`), held by
//! another session of the scratch database, on a relation that the watcher's own snapshot can see:
//! one that was committed before, so that other sessions could be waiting for it. A relation in
//! the server's catalogue, a TOAST table and a temporary table do not count. A lock is held from
//! the end of the first poll that sees it to the start of the last poll that sees it, at least:
//! the time is a lower bound, so a slow poll can only make it shorter and never fails a step that
//! held its lock for less than the limit. The polls are [`POLL`] apart.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The time between two polls of `pg_locks`.
pub(crate) const POLL: Duration = Duration::from_millis(10);

/// The relation locks that keep writers out, held by the other sessions of this database on a
/// relation this statement's snapshot can see, outside the server's own schemas.
const HELD: &str = "SELECT l.virtualtransaction, l.relation, l.mode, n.nspname || '.' || c.relname
      FROM pg_catalog.pg_locks l
      JOIN pg_catalog.pg_class c ON c.oid = l.relation
      JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
     WHERE l.locktype = 'relation'
       AND l.granted
       AND l.database = (SELECT d.oid FROM pg_catalog.pg_database d
                          WHERE d.datname = pg_catalog.current_database())
       AND l.pid <> pg_catalog.pg_backend_pid()
       AND l.mode IN ('ShareLock', 'ShareRowExclusiveLock', 'ExclusiveLock', 'AccessExclusiveLock')
       AND n.nspname <> 'pg_catalog'
       AND n.nspname <> 'information_schema'
       AND pg_catalog.left(n.nspname, 8) <> 'pg_toast'
       AND pg_catalog.left(n.nspname, 7) <> 'pg_temp'";

/// One lock that was held: on which relation, in which mode, and for how long at least.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hold {
    /// `schema.relation`.
    pub(crate) relation: String,
    pub(crate) mode: String,
    pub(crate) ms: u64,
}

/// A watcher of the locks of one database, from [`LockWatch::start`] to [`LockWatch::finish`].
pub(crate) struct LockWatch {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<Result<Vec<Hold>, String>>,
}

type Key = (String, u32, String);

impl LockWatch {
    /// Connect to the database at `url` and start polling. The first poll runs before this
    /// returns, so a watcher that cannot read the locks is an error here.
    pub(crate) fn start(url: &str) -> Result<LockWatch, String> {
        let mut c = obop_storage::tls::connect(url)?;
        c.batch_execute(
            "SET application_name = 'obop rehearsal lock watch'; SET statement_timeout = 5000",
        )
        .map_err(|e| e.to_string())?;
        let mut open: HashMap<Key, Seen> = HashMap::new();
        let mut done: Vec<Hold> = Vec::new();
        poll(&mut c, &mut open, &mut done)?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::Builder::new()
            .name("obop-rehearsal-locks".into())
            .spawn(move || -> Result<Vec<Hold>, String> {
                loop {
                    // Read the flag before the poll: the poll after the run has ended is the
                    // last one, and it sees every lock of the run released.
                    let last = flag.load(Ordering::SeqCst);
                    poll(&mut c, &mut open, &mut done)?;
                    if last {
                        break;
                    }
                    std::thread::sleep(POLL);
                }
                done.extend(open.into_iter().map(|(k, seen)| hold(k, seen)));
                Ok(done)
            })
            .map_err(|e| format!("cannot start the lock watcher: {e}"))?;
        Ok(LockWatch { stop, handle })
    }

    /// Stop polling and give back every lock that was seen, the longest first.
    pub(crate) fn finish(self) -> Result<Vec<Hold>, String> {
        self.stop.store(true, Ordering::SeqCst);
        let mut held = self
            .handle
            .join()
            .map_err(|_| "the lock watcher stopped with a panic".to_string())??;
        held.sort_by(|a, b| b.ms.cmp(&a.ms).then_with(|| a.relation.cmp(&b.relation)));
        Ok(held)
    }
}

/// The relation's name, and when the lock was first and last seen.
type Seen = (String, Instant, Instant);

fn hold((_, _, mode): Key, (relation, from, to): Seen) -> Hold {
    Hold {
        relation,
        mode,
        ms: to.saturating_duration_since(from).as_millis() as u64,
    }
}

/// One poll: a lock seen for the first time opens at the end of this poll, a lock seen again moves
/// its last sighting to the start of this poll, and a lock no longer seen is done.
fn poll(
    c: &mut postgres::Client,
    open: &mut HashMap<Key, Seen>,
    done: &mut Vec<Hold>,
) -> Result<(), String> {
    let started = Instant::now();
    let rows = c
        .query(HELD, &[])
        .map_err(|e| format!("cannot read pg_locks: {e}"))?;
    let ended = Instant::now();
    let mut seen: Vec<Key> = Vec::with_capacity(rows.len());
    for r in rows {
        let vxid: Option<String> = r.get(0);
        let oid: u32 = r.get(1);
        let mode: String = r.get(2);
        let name: String = r.get(3);
        let key = (vxid.unwrap_or_default(), oid, mode);
        open.entry(key.clone())
            .and_modify(|e| e.2 = started)
            .or_insert((name, ended, ended));
        seen.push(key);
    }
    let gone: Vec<Key> = open.keys().filter(|k| !seen.contains(k)).cloned().collect();
    for k in gone {
        if let Some(seen) = open.remove(&k) {
            done.push(hold(k, seen));
        }
    }
    Ok(())
}

/// The detail of the `lock_time` check from what the watcher saw, and whether it passes.
pub(crate) fn verdict(held: &[Hold], limit_ms: u64, longest_tx_ms: u64) -> (bool, String) {
    let longest = held.first().map_or(0, |h| h.ms);
    let over: Vec<String> = held
        .iter()
        .filter(|h| h.ms > limit_ms)
        .take(10)
        .map(|h| format!("{} was held on {} for {} ms", h.mode, h.relation, h.ms))
        .collect();
    if over.is_empty() {
        (
            true,
            format!(
                "no lock that keeps writers out was held on an existing relation for longer than {limit_ms} ms (longest such lock {longest} ms; longest transaction {longest_tx_ms} ms)"
            ),
        )
    } else {
        let more = held.iter().filter(|h| h.ms > limit_ms).count() - over.len();
        (
            false,
            format!(
                "{}{}; a lock that keeps writers out may be held for at most {limit_ms} ms",
                over.join("; "),
                if more > 0 {
                    format!(" (and {more} more)")
                } else {
                    String::new()
                }
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_verdict_names_each_lock_over_the_limit_and_passes_without_one() {
        let h = |r: &str, m: &str, ms| Hold {
            relation: r.into(),
            mode: m.into(),
            ms,
        };
        let (ok, d) = verdict(&[h("mod_a.t", "ShareLock", 900)], 1000, 1500);
        assert!(ok, "{d}");
        assert!(
            d.contains("longest such lock 900 ms") && d.contains("1500 ms"),
            "{d}"
        );
        let (ok, d) = verdict(&[], 1000, 0);
        assert!(ok && d.contains("longest such lock 0 ms"), "{d}");
        let (ok, d) = verdict(
            &[
                h("mod_a.t", "AccessExclusiveLock", 2500),
                h("mod_a.t_pkey", "AccessExclusiveLock", 1001),
                h("mod_a.u", "ShareLock", 1000),
            ],
            1000,
            2600,
        );
        assert!(!ok);
        assert_eq!(
            d,
            "AccessExclusiveLock was held on mod_a.t for 2500 ms; AccessExclusiveLock was held on mod_a.t_pkey for 1001 ms; a lock that keeps writers out may be held for at most 1000 ms"
        );
    }
}
