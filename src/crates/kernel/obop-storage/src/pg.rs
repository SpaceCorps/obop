//! The PostgreSQL backend: every deployment (D44). Many server processes may share one
//! database. Statements run on connections from a pool (D74, `pool.rs` and `pgpool.rs`): no
//! process-wide lock, a long read holds one connection and nothing else; cross-process locks are
//! session advisory locks on connections of a pool of their own.

use super::*;
use crate::pg_hist;
use crate::pgpool::{
    Class, MAX_REPEATS, PErr, PR, PgManager, PgPool, PgPoolConfig, Pooler, Session, describe,
    is_retryable_text, repeat_pause, tune,
};
use crate::pool::{Pool, Pooled};
use crate::tls::PgConnector;
use postgres::Client;
use std::cell::RefCell;
use std::sync::Weak;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub(crate) struct Pg {
    /// Tells this backend's lock connections from another backend's on the same thread (tests
    /// open two backends on one database to stand in for two server processes).
    id: u64,
    pub(crate) main: PgPool,
    /// Connections that hold advisory locks (a lock lives as long as its session).
    pub(crate) lock_pool: Pool<PgManager>,
    locks: Arc<LocalLocks>,
    /// Atomic batches of this process wait here before they lease a connection: a batch that
    /// names many records (a bulk write) holds almost every stripe, so the others would each park
    /// a pooled connection at the advisory locks and the pool, then reads too, would run dry
    /// (D74). Large batches take it exclusively, small ones share it.
    batches: std::sync::RwLock<()>,
    /// What this process knows of the change history (D75): whether it is installed, the months
    /// it has made partitions for, the clock tests set.
    pub(crate) hist: pg_hist::State,
    /// What this process knows of the query pushdown of its database (D76).
    pub(crate) query: crate::pg_query::State,
    /// The typed models of this process (D104): each has a table of its own.
    pub(crate) typed: crate::typed::Registry,
    /// When a read last looked whether a typed model moved (D104 Decision 7).
    pub(crate) layout_probe: std::sync::Mutex<Option<std::time::Instant>>,
    /// How a module migration statement gets a connection of its own (D99, S2).
    migrate_connector: PgConnector,
    /// The runtime address and the pool settings, for the DDL session of the index builder
    /// (`pg_index.rs`), which opens a connection of its own. Never printed.
    pub(crate) url: String,
    pub(crate) cfg: Arc<PgPoolConfig>,
    /// The statement size of a restore when a test sets it; otherwise the environment decides
    /// (`pg_import.rs`).
    pub(crate) import_batch: Option<crate::pg_import::ImportBatch>,
}

/// What a module SQL step runs inside the transaction of a batch, before its record writes.
type PreStep<'a> = &'a dyn Fn(&mut Client) -> std::result::Result<(), String>;

/// A batch that locks more stripes than this is a bulk write.
const BULK_STRIPES: usize = 32;

/// The database's clock in milliseconds, so processes with different clocks agree on expiry.
const NOW: &str = "(extract(epoch from clock_timestamp()) * 1000)::bigint";

/// `Backend::clock_micros` (D78 Decision 9, Q225): the start of the statement's transaction on
/// the database's clock, in microseconds, the unit and the clock of the stamps (`pg_hist.rs`
/// stamps with `clock_timestamp()` after the row lock). As built, the read is its own
/// autocommit statement on a pooled connection, run before the page's statement, so
/// `transaction_timestamp()`, `statement_timestamp()` and `clock_timestamp()` differ here by
/// microseconds and all of them are earlier than the page's snapshot. `transaction_timestamp()`
/// is the default that stays safe if a caller ever reads the clock inside a longer transaction:
/// it is fixed before any statement of that transaction runs. A change that a later read does
/// not see cannot carry a stamp before it unless the change's own transaction was still open
/// (the overlap, `OBOP_SYNC_OVERLAP_MS`, covers that). `extract` answers `numeric`, so no
/// microsecond is lost.
const DB_CLOCK_MICROS: &str =
    "SELECT (extract(epoch FROM transaction_timestamp()) * 1000000)::bigint";

/// Rows fetched from the server at a time by a streaming scan.
const SCAN_CHUNK: i32 = 500;

pub(crate) fn e(err: postgres::Error) -> String {
    describe(&err)
}

/// A pooled error as the text of a `TxView` call.
pub(crate) fn e_of(err: crate::pgpool::PErr) -> String {
    match err {
        crate::pgpool::PErr::Pg(x) | crate::pgpool::PErr::Setup(x) => describe(&x),
        crate::pgpool::PErr::Msg(m) => m,
    }
}

fn typed_write_refused(model: &str) -> String {
    format!(
        "{model} is a typed model: it is written through apply, which keeps the contract of its columns (D104)"
    )
}

/// What identifies the server a connection reached: the database and when its server started.
fn identity(c: &mut Client) -> Result<String> {
    // The simple protocol: one round trip, no named statement that a pooler in transaction mode
    // could send to another server connection.
    let rows = c
        .simple_query(
            "SELECT current_database()::text || ' @ ' || pg_postmaster_start_time()::text",
        )
        .map_err(e)?;
    rows.iter()
        .find_map(|m| match m {
            postgres::SimpleQueryMessage::Row(r) => r.get(0).map(str::to_string),
            _ => None,
        })
        .ok_or_else(|| "the database did not say which database it is".to_string())
}

impl Pg {
    /// The statement that reads every record of an export, paged by `seq`: the document table, or
    /// the union of it and each typed table (D104).
    fn export_sql(&self) -> String {
        if self.typed.is_empty() {
            "SELECT seq, model, id, data FROM obop_record WHERE seq > $1
             ORDER BY seq LIMIT $2"
                .to_string()
        } else {
            crate::pg_typed::export_sql(&self.typed.all())
        }
    }

    /// As `connect_options` with the schema created when missing: what the tests of the pool
    /// connect with.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn connect_with(url: &str, cfg: PgPoolConfig) -> Result<Self> {
        Self::connect_options(url, Some(cfg), Ddl::IfMissing)
    }

    /// As `connect_with`, with the statement size of a restore given instead of read from the
    /// environment (`pg_import.rs`).
    #[cfg(test)]
    pub(crate) fn with_import_batch(mut self, batch: crate::pg_import::ImportBatch) -> Self {
        self.import_batch = Some(batch);
        self
    }

    /// As `connect_with`, with stamps that read `clock` instead of the database's (the statements
    /// that lock a record and read the clock still run).
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn with_clock(mut self, clock: crate::sysfields::Clock) -> Self {
        self.hist = self.hist.with_clock(clock);
        self
    }

    /// Connect with the pool settings given (`None`: read `OBOP_DB_*`) and say whether the schema
    /// may be created.
    pub(crate) fn connect_options(url: &str, cfg: Option<PgPoolConfig>, ddl: Ddl) -> Result<Self> {
        let cfg = match cfg {
            Some(c) => c,
            None => PgPoolConfig::from_env()?,
        };
        static IDS: AtomicU64 = AtomicU64::new(1);
        // Behind a pooler in transaction mode the locks need a direct address of their own
        // (D74); an address that is the pooler's own would take them through it.
        if cfg.pooler == Pooler::Transaction {
            match cfg.lock_url.as_deref() {
                None => return Err(crate::pgpool::NEEDS_LOCK_URL.into()),
                Some(l) if l == url.trim() => {
                    return Err(
                        "OBOP_LOCK_DATABASE_URL is the same address as the database URL; \
                                with OBOP_DB_POOLER=transaction it must be a direct address of \
                                the database, not the pooler's"
                            .into(),
                    );
                }
                Some(_) => {}
            }
        }
        let cfg = Arc::new(cfg);
        let connector = PgConnector::new(url)?;
        let mut client = tune(connector.clone(), "obop-main", &cfg).connect()?;
        // Several processes may start at once; schema creation is serialised so they do not
        // trip over each other creating the same objects. The schema is the parts of `schema`:
        // what is missing is created under `Ddl::IfMissing`, and `Ddl::Never` only checks.
        //
        // The history is not made at start (`schema::parts` is the record store only): a
        // database installed before it opens as it did, whatever the role. It is made when a
        // model that keeps history first writes; where it cannot be made, that write is refused
        // (see `pg_hist`). Whether it is there is asked in the same transaction: behind a pooler
        // in transaction mode a statement that is prepared outside one may be run on another
        // server connection (`start_tests` watches the wire).
        let history_ready = schema::with_lock(&mut client, |c| {
            schema::ensure(c, ddl)?;
            (pg_hist::PART.check)(c)
        })?;

        // Advisory locks need a session that lasts: behind a pooler in transaction mode they go
        // to a direct address. That address must reach the same server and database.
        let lock_pool = match &cfg.lock_url {
            None => Pool::new(
                PgManager::new(tune(connector.clone(), "obop-lock", &cfg), None),
                crate::pgpool::lock_settings(&cfg),
            ),
            Some(lock_url) => {
                let lock_connector = tune(
                    PgConnector::new(lock_url)
                        .map_err(|e| format!("OBOP_LOCK_DATABASE_URL: {e}"))?,
                    "obop-lock",
                    &cfg,
                );
                let mut direct = lock_connector
                    .connect()
                    .map_err(|e| format!("OBOP_LOCK_DATABASE_URL: {e}"))?;
                if identity(&mut client)? != identity(&mut direct)? {
                    return Err(
                        "OBOP_LOCK_DATABASE_URL reaches another database or server than \
                                the database URL; advisory locks only exclude each other when \
                                both addresses reach the same database"
                            .into(),
                    );
                }
                let pool = Pool::new(
                    PgManager::new(lock_connector, None),
                    crate::pgpool::lock_settings(&cfg),
                );
                pool.seed(Session::new(direct));
                pool
            }
        };
        let migrate_connector = tune(connector.clone(), "obop-migrate", &cfg);
        let main = PgPool::new("main", connector, cfg.size, &cfg);
        main.seed(client);
        Ok(Self {
            id: IDS.fetch_add(1, Ordering::Relaxed),
            main,
            lock_pool,
            locks: Arc::default(),
            batches: std::sync::RwLock::new(()),
            hist: pg_hist::State::new(ddl, history_ready),
            query: crate::pg_query::State::new(ddl),
            typed: crate::typed::Registry::default(),
            layout_probe: std::sync::Mutex::new(None),
            migrate_connector,
            url: url.to_string(),
            cfg: cfg.clone(),
            import_batch: None,
        })
    }

    /// The batch of `apply_tracked`, with `pre` run in the same transaction after the batch locks
    /// are taken and before the first record write (module SQL migration steps, D99 S2: the
    /// statements and the ledger row commit together or not at all). A failure of `pre` rolls the
    /// whole transaction back and is reported as a storage error.
    pub(crate) fn apply_tracked_pre(
        &self,
        ctx: &WriteCtx,
        ops: &[Op],
        tracking: &Tracking,
        pre: Option<PreStep<'_>>,
    ) -> std::result::Result<(), ApplyError> {
        struct P<'a> {
            c: &'a mut Client,
            h: pg_hist::Tx<'a>,
            typed: &'a crate::typed::Registry,
        }
        impl TxView for P<'_> {
            fn typed(&self, model: &str) -> Option<Arc<crate::typed::TypedSpec>> {
                self.typed.get(model)
            }
            fn waiting(&self, model: &str) -> Option<Arc<crate::typed::TypedSpec>> {
                self.typed.pending(model).map(|p| p.spec)
            }
            fn side(&self) -> crate::typed::Side {
                crate::typed::Side::Database
            }
            fn tx_get(&mut self, model: &str, id: &str) -> Result<Option<Fields>> {
                if let Some(spec) = self.typed.get(model) {
                    return crate::pg_typed::get(self.c, &spec, id, true).map_err(e_of);
                }
                // Row lock: another process applying a batch to the same record waits here.
                let row = self
                    .c
                    .query_opt(
                        "SELECT data FROM obop_record WHERE model = $1 AND id = $2 FOR UPDATE",
                        &[&model, &id],
                    )
                    .map_err(e)?;
                row.map(|r| pg_fields(r.get::<_, J>(0))).transpose()
            }
            fn tx_insert(&mut self, model: &str, id: &str, fields: &Fields) -> Result<()> {
                if let Some(spec) = self.typed.get(model) {
                    return crate::pg_typed::insert(self.c, &spec, id, fields, false).map_err(e_of);
                }
                let data = J::Object(fields.clone());
                self.c
                    .execute(
                        "INSERT INTO obop_record (model, id, data) VALUES ($1, $2, $3)",
                        &[&model, &id, &data],
                    )
                    .map(|_| ())
                    .map_err(e)
            }
            fn tx_put(&mut self, model: &str, id: &str, fields: &Fields) -> Result<()> {
                if let Some(spec) = self.typed.get(model) {
                    return crate::pg_typed::put(self.c, &spec, id, fields)
                        .map(|_| ())
                        .map_err(e_of);
                }
                let data = J::Object(fields.clone());
                self.c
                    .execute(
                        "UPDATE obop_record SET data = $3 WHERE model = $1 AND id = $2",
                        &[&model, &id, &data],
                    )
                    .map(|_| ())
                    .map_err(e)
            }
            fn tx_delete(&mut self, model: &str, id: &str) -> Result<()> {
                if let Some(spec) = self.typed.get(model) {
                    return crate::pg_typed::delete(self.c, &spec, id)
                        .map(|_| ())
                        .map_err(e_of);
                }
                self.c
                    .execute(
                        "DELETE FROM obop_record WHERE model = $1 AND id = $2",
                        &[&model, &id],
                    )
                    .map(|_| ())
                    .map_err(e)
            }
            fn tx_context(&mut self, json: &str) -> Result<()> {
                // Local to this transaction: gone at COMMIT or ROLLBACK, so a pooled connection
                // never carries one write's tickets to the next.
                self.c
                    .query_one("SELECT set_config('obop.ctx', $1, true)", &[&json])
                    .map(|_| ())
                    .map_err(e)
            }
            fn tx_get_clock(&mut self, model: &str, id: &str) -> Result<Option<Fields>> {
                if let Some(spec) = self.typed.get(model) {
                    // After a layout swap there is no document row to lock.
                    // Never let a layout without stamp columns discard them.
                    if let Some(key) = crate::sysfields::SYSTEM_KEYS
                        .iter()
                        .find(|key| spec.field(key).is_none())
                    {
                        return Err(format!("{model}: tracked layout lacks {key}"));
                    }
                    let row = crate::pg_typed::get(self.c, &spec, id, true).map_err(e_of)?;
                    self.h.after_typed_lock();
                    return Ok(row);
                }
                self.h.get_clock(self.c, model, id)
            }
            fn tx_now(&mut self) -> Result<i64> {
                self.h.now(self.c)
            }
            fn tx_history(&mut self, rows: &[ChangeRow]) -> Result<()> {
                self.h.history(self.c, rows)
            }
            fn tx_scrub(
                &mut self,
                model: &str,
                id: &str,
                keep: &[String],
                actor: &str,
                via: &Fields,
                row_version: i64,
                at: i64,
            ) -> Result<u64> {
                self.h
                    .scrub(self.c, model, id, keep, actor, via, row_version, at)
            }
        }
        if pg_hist::State::wants(ops, tracking) {
            self.hist.before_batch(&self.main);
        }
        // Two batches that touch the same records must not hold them in opposite order (they
        // would deadlock), and two that create the same record must not both think it is
        // missing: every batch first takes a transaction-level advisory lock for each stripe its
        // records fall on (at most `BATCH_LOCK_STRIPES`, whatever the size of the batch), in one
        // statement and in ascending order. Nothing else takes these locks, so overlapping
        // batches simply queue; should the server still find a deadlock (a plain write or a bulk
        // statement of another process), the batch was rolled back whole and is run again.
        let keys = batch_lock_keys(ops);
        let declared: Vec<&str> = if self.typed.any_declared() {
            let mut v: Vec<&str> = ops
                .iter()
                .map(|o| op_target(o).0)
                .filter(|m| self.typed.get(m).is_some() || self.typed.pending(m).is_some())
                .collect();
            v.sort_unstable();
            v.dedup();
            v
        } else {
            Vec::new()
        };
        // Wait for a turn without a connection (see `Pg::batches`). Neither guard is held across
        // anything that waits for another batch of this process.
        let _turn = if keys.len() > BULK_STRIPES {
            (
                None,
                Some(self.batches.write().unwrap_or_else(|e| e.into_inner())),
            )
        } else {
            (
                Some(self.batches.read().unwrap_or_else(|e| e.into_inner())),
                None,
            )
        };
        let mut attempt = 0;
        loop {
            // A refused batch is a value, not an error of the connection: roll back, report it.
            let outcome = self.main.tx_decide(Class::Batch, false, |c| {
                // A model that declares the typed layout may be converted while this batch is
                // waiting: take its lock shared (a swap holds it exclusively), then look where the
                // model is now (D104 Decision 7).
                if !declared.is_empty() {
                    crate::pg_swap::lock_models(c, &declared)?;
                    self.refresh_layouts(c).map_err(PErr::Msg)?;
                }
                lock_batch(c, &keys)?;
                // For the tests: what the server really holds for this batch, asked inside the
                // real path, so a change that goes back to one lock per record cannot hide.
                #[cfg(test)]
                {
                    let n: i64 = c
                        .query_one(
                            "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' \
                             AND pid = pg_backend_pid()",
                            &[],
                        )?
                        .get(0);
                    BATCH_LOCKS_HELD.with(|h| h.set(n));
                }
                if let Some(pre) = pre
                    && let Err(m) = pre(c)
                {
                    return Ok((Err(ApplyError::Storage(m)), false));
                }
                let r = run_ops(
                    &mut P {
                        c,
                        h: pg_hist::Tx::new(&self.hist),
                        typed: &self.typed,
                    },
                    ops,
                    ctx,
                    tracking,
                );
                let commit = r.is_ok();
                Ok((r, commit))
            });
            match outcome {
                Ok(Err(ApplyError::Storage(m)))
                    if attempt < MAX_REPEATS && is_retryable_text(&m) => {}
                Err(m) if attempt < MAX_REPEATS && is_retryable_text(&m) => {}
                Ok(r) => return r,
                Err(m) => return Err(ApplyError::Storage(m)),
            }
            attempt += 1;
            repeat_pause(attempt);
        }
    }

    /// The session that holds this thread's locks: a lock taken while the thread already holds
    /// another (the agent's vault lock, then the write lock, then an MCP session lock) goes on the
    /// same connection, so a thread that holds a lock never waits for a second connection and
    /// the small lock pool cannot deadlock on callers that each hold one and want another.
    fn lock_session(&self) -> Result<Arc<LockSession>> {
        let mine = SESSIONS.with(|v| {
            let mut v = v.borrow_mut();
            v.retain(|(_, w)| w.strong_count() > 0);
            v.iter()
                .filter(|(id, _)| *id == self.id)
                .filter_map(|(_, w)| w.upgrade())
                .find(|s| !s.poisoned.load(Ordering::Relaxed))
        });
        if let Some(s) = mine {
            return Ok(s);
        }
        let pooled = self.lock_pool.get(false).map_err(|e| e.message())?;
        let s = Arc::new(LockSession {
            conn: Mutex::new(pooled),
            poisoned: AtomicBool::new(false),
        });
        SESSIONS.with(|v| v.borrow_mut().push((self.id, Arc::downgrade(&s))));
        Ok(s)
    }
}

thread_local! {
    static SESSIONS: RefCell<Vec<(u64, Weak<LockSession>)>> = const { RefCell::new(Vec::new()) };
}

/// A lock connection, shared by the locks one thread holds. It goes back to the pool when the
/// last of them is released, unless a lock call failed on it: then the session is closed, which
/// makes the server release whatever it still held.
struct LockSession {
    conn: Mutex<Pooled<PgManager>>,
    poisoned: AtomicBool,
}

impl LockSession {
    fn ask(&self, sql: &str, key: &str) -> Result<bool> {
        let mut g = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        match g.client.query_one(sql, &[&key]) {
            Ok(r) => Ok(r.get(0)),
            Err(err) => {
                self.poisoned.store(true, Ordering::Relaxed);
                Err(describe(&err))
            }
        }
    }
}

impl Drop for LockSession {
    fn drop(&mut self) {
        if self.poisoned.load(Ordering::Relaxed) {
            self.conn
                .get_mut()
                .unwrap_or_else(|e| e.into_inner())
                .discard();
        }
    }
}

/// The first integer of the two-integer advisory keys that order batches. The one-integer keys
/// of `Backend::lock` are a separate key space, so the two never meet.
const BATCH_LOCK_NAMESPACE: i32 = 0x6f62;

/// The record an op works on.
fn op_target(op: &Op) -> (&str, &str) {
    match op {
        Op::Insert { model, id, .. }
        | Op::Put { model, id, .. }
        | Op::Merge { model, id, .. }
        | Op::Delete { model, id }
        | Op::Add { model, id, .. }
        | Op::Patch { model, id, .. }
        | Op::EraseHistory { model, id } => (model, id),
    }
}

/// How many advisory locks one batch takes at most. The records a batch names are hashed onto this
/// many stripes, and the batch locks the distinct stripes in ascending order. A lock held by a
/// transaction takes a slot of the server's shared lock table (`max_locks_per_transaction` times
/// `max_connections`, 6,400 with the defaults); one lock per record would let a handful of
/// 1,000-row batches that run together (a bulk import) fill it up, and the server then refuses
/// every statement that needs a lock with "out of shared memory". With the stripes a batch holds
/// at most this many (and a few records, a few locks), whatever its size.
///
/// Two batches whose records fall on one stripe queue behind each other, which costs a moment and
/// is never wrong; the ordering that keeps batches from deadlocking is the same total order as
/// before (ascending stripe). A batch of a thousand records lands on nearly every stripe, so while
/// it runs the other batches of the database wait for it: a bulk write is one short transaction.
pub(crate) const BATCH_LOCK_STRIPES: u32 = 128;

/// The stripe of a record: a 32-bit FNV-1a hash of its identity, modulo the number of stripes.
fn batch_key((model, id): (&str, &str)) -> i32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in model.bytes().chain(std::iter::once(0xff)).chain(id.bytes()) {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    (h % BATCH_LOCK_STRIPES) as i32
}

/// The advisory lock keys of a batch: the distinct stripes of its records, ascending, at most
/// [`BATCH_LOCK_STRIPES`] of them.
pub(crate) fn batch_lock_keys(ops: &[Op]) -> Vec<i32> {
    let mut keys: Vec<i32> = ops.iter().map(|o| batch_key(op_target(o))).collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

#[cfg(test)]
thread_local! {
    /// The advisory locks the server held for the last batch this thread applied (tests only).
    pub(crate) static BATCH_LOCKS_HELD: std::cell::Cell<i64> = const { std::cell::Cell::new(-1) };
}

/// Take the transaction-level advisory locks of a batch (see [`batch_lock_keys`]) in one
/// statement, ascending. They are released when the transaction ends.
pub(crate) fn lock_batch(c: &mut Client, keys: &[i32]) -> PR<()> {
    if !keys.is_empty() {
        c.execute(
            "SELECT pg_advisory_xact_lock($1, k)
             FROM (SELECT k FROM unnest($2::int4[]) AS t(k) ORDER BY k) s",
            &[&BATCH_LOCK_NAMESPACE, &keys],
        )?;
    }
    Ok(())
}

pub(crate) fn pg_fields(v: J) -> Result<Fields> {
    match v {
        J::Object(m) => Ok(m),
        _ => Err("stored record is not an object".into()),
    }
}

struct PgGuard {
    session: Arc<LockSession>,
    key: String,
    _local: LocalGuard,
}

impl Drop for PgGuard {
    fn drop(&mut self) {
        // A session that could not unlock is closed (see `LockSession`).
        let _ = self.session.ask(
            "SELECT pg_advisory_unlock(hashtextextended($1, 0))",
            &self.key,
        );
    }
}

fn ttl(ttl_ms: Option<u64>) -> i64 {
    ttl_ms.map_or(0, |t| t.max(1) as i64)
}

fn rows_with_id(rows: Vec<postgres::Row>) -> PR<Vec<(String, Fields)>> {
    rows.into_iter()
        .map(|r| Ok((r.get::<_, String>(0), pg_fields(r.get::<_, J>(1))?)))
        .collect()
}

/// The columns of the unique index of a D57 rule, one per field, in the order of `fields`. The one
/// place both the index and the lookup that must use it take them from, so they cannot drift.
fn unique_columns(fields: &[&str]) -> Result<Vec<String>> {
    if fields.is_empty() {
        return Err("a unique rule needs at least one field".to_string());
    }
    fields
        .iter()
        .enumerate()
        .map(|(i, f)| crate::keyexpr::unique_column(i, f))
        .collect()
}

/// The statement that makes the unique index of `fields` on `model`. Its text is what deployed
/// databases were given by every version since D57 (pinned by the test `the_unique_index_is_what_deployed_databases_hold`).
pub(crate) fn unique_index_sql(name: &str, model: &str, fields: &[&str]) -> Result<String> {
    let model = ident(model)?;
    Ok(format!(
        "CREATE UNIQUE INDEX IF NOT EXISTS {name} ON obop_record ({}) WHERE model = '{model}'",
        unique_columns(fields)?.join(", ")
    ))
}

/// The statement of [`Backend::find_unique`]: the same columns, each compared with a bound text,
/// and the same `model = '...'` as the partial index, so the planner can use the index. The model
/// is a validated literal, never a parameter: a parameter would not prove the index's predicate.
pub(crate) fn unique_lookup_sql(model: &str, fields: &[&str]) -> Result<String> {
    let model = ident(model)?;
    let tests: Vec<String> = unique_columns(fields)?
        .iter()
        .enumerate()
        .map(|(i, column)| format!("{column} = ${}", i + 1))
        .collect();
    Ok(format!(
        "SELECT id, data FROM obop_record WHERE model = '{model}' AND {} ORDER BY seq",
        tests.join(" AND ")
    ))
}

/// The statement of [`Backend::find_unique_many`] (K36): each column of the rule's index compared
/// with `= ANY` of a bound array of texts, so the index answers all the keys in one statement. The
/// answer holds every record of the cross product of the arrays; the caller keeps the records that
/// match one of its keys.
pub(crate) fn unique_lookup_many_sql(model: &str, fields: &[&str]) -> Result<String> {
    let model = ident(model)?;
    let tests: Vec<String> = unique_columns(fields)?
        .iter()
        .enumerate()
        .map(|(i, column)| format!("{column} = ANY(${}::text[])", i + 1))
        .collect();
    Ok(format!(
        "SELECT id, data FROM obop_record WHERE model = '{model}' AND {} ORDER BY seq",
        tests.join(" AND ")
    ))
}

/// The key of a record under `fields` as [`unique_matches`] reads it (a missing or null later field
/// is the empty text), written as one text; `None` without a first value.
fn unique_key_of(rec: &Fields, fields: &[&str]) -> Option<String> {
    let (first, rest) = fields.split_first()?;
    let mut values = vec![rec.get(*first).filter(|v| !v.is_null())?.clone()];
    values.extend(rest.iter().map(|f| match rec.get(*f) {
        None | Some(J::Null) => J::from(""),
        Some(v) => v.clone(),
    }));
    Some(J::Array(values).to_string())
}

/// The text the index column holds for each value, as the bound texts of the lookup; `None` when a
/// value has no exact text (a fraction, a list, an object, a NUL, or an empty first value, which
/// the index treats as no value at all), and the caller then reads with `find` instead.
fn unique_texts(values: &[J]) -> Option<Vec<String>> {
    if matches!(values.first(), Some(J::String(s)) if s.is_empty()) {
        return None;
    }
    values
        .iter()
        .map(|v| match v {
            J::String(s) if !s.contains('\0') => Some(s.clone()),
            J::Number(n) if n.is_i64() || n.is_u64() => Some(n.to_string()),
            J::Bool(b) => Some(b.to_string()),
            _ => None,
        })
        .collect()
}

impl Backend for Pg {
    fn insert(&self, model: &str, id: &str, fields: &Fields) -> Result<()> {
        self.fresh();
        if self.typed.get(model).is_some() {
            return Err(typed_write_refused(model));
        }
        let data = J::Object(fields.clone());
        self.main.run(Class::Point, |c| {
            c.execute(
                "INSERT INTO obop_record (model, id, data) VALUES ($1, $2, $3)",
                &[&model, &id, &data],
            )?;
            Ok(())
        })
    }
    fn get(&self, model: &str, id: &str) -> Result<Option<Fields>> {
        self.fresh();
        self.moved(|| {
            if let Some(spec) = self.typed.get(model) {
                return self
                    .main
                    .read(Class::Point, |c| crate::pg_typed::get(c, &spec, id, false));
            }
            self.main.read(Class::Point, |c| {
                // One round trip, not two (`crate::trip`, D108).
                let row = c.query_typed_opt(
                    "SELECT data FROM obop_record WHERE model = $1 AND id = $2",
                    &[crate::trip::text(&model), crate::trip::text(&id)],
                )?;
                Ok(row.map(|r| pg_fields(r.get::<_, J>(0))).transpose()?)
            })
        })
    }
    fn list(&self, model: &str) -> Result<Vec<(String, Fields)>> {
        self.fresh();
        self.moved(|| {
            if let Some(spec) = self.typed.get(model) {
                return self
                    .main
                    .read(Class::List, |c| crate::pg_typed::list(c, &spec));
            }
            self.main.read(Class::List, |c| {
                let rows = c.query_typed(
                    "SELECT id, data FROM obop_record WHERE model = $1 ORDER BY seq",
                    &[crate::trip::text(&model)],
                )?;
                rows_with_id(rows)
            })
        })
    }
    fn update(&self, model: &str, id: &str, patch: &Fields) -> Result<bool> {
        self.fresh();
        if self.typed.get(model).is_some() {
            return Err(typed_write_refused(model));
        }
        let patch = J::Object(patch.clone());
        self.main.run(Class::Point, |c| {
            let n = c.execute(
                "UPDATE obop_record SET data = data || $3 WHERE model = $1 AND id = $2",
                &[&model, &id, &patch],
            )?;
            Ok(n > 0)
        })
    }
    fn count(&self, model: &str) -> Result<usize> {
        self.fresh();
        self.moved(|| {
            if let Some(spec) = self.typed.get(model) {
                return self
                    .main
                    .read(Class::List, |c| crate::pg_typed::count(c, &spec));
            }
            self.main.read(Class::List, |c| {
                let r = c.query_one(
                    "SELECT COUNT(*) FROM obop_record WHERE model = $1",
                    &[&model],
                )?;
                Ok(r.get::<_, i64>(0) as usize)
            })
        })
    }
    fn delete(&self, model: &str, id: &str) -> Result<bool> {
        self.fresh();
        self.moved(|| {
            if let Some(spec) = self.typed.get(model) {
                return self.main.run(Class::Point, |c| {
                    Ok(crate::pg_typed::delete(c, &spec, id)? > 0)
                });
            }
            self.main.run(Class::Point, |c| {
                let n = c.execute(
                    "DELETE FROM obop_record WHERE model = $1 AND id = $2",
                    &[&model, &id],
                )?;
                Ok(n > 0)
            })
        })
    }
    fn insert_many(&self, rows: &[(String, String, Fields)]) -> Result<()> {
        self.fresh();
        if let Some((m, _, _)) = rows.iter().find(|(m, _, _)| self.typed.get(m).is_some()) {
            return Err(typed_write_refused(m));
        }
        self.main.tx_retry(Class::Batch, |c| {
            for (model, id, fields) in rows {
                let data = J::Object(fields.clone());
                c.execute(
                    "INSERT INTO obop_record (model, id, data) VALUES ($1, $2, $3)",
                    &[model, id, &data],
                )?;
            }
            Ok(())
        })
    }
    fn scan(
        &self,
        model: &str,
        visit: &mut dyn FnMut(&str, &Fields) -> Result<bool>,
    ) -> Result<()> {
        self.fresh();
        // One repeatable-read, read-only transaction on one pooled connection: the whole scan
        // sees one snapshot, writers are not blocked, and other requests use other connections.
        // Rows come in chunks through a portal, so memory is bounded by a chunk and the time
        // limit applies to each fetch, not to however long `visit` takes.
        self.moved(|| {
            let typed = self.typed.get(model);
            self.main.snapshot(Class::Aggregate, |tx| {
                let stmt = match &typed {
                    Some(spec) => tx.prepare(&crate::pg_typed::scan_sql(spec))?,
                    None => tx.prepare(
                        "SELECT id, data FROM obop_record WHERE model = $1 ORDER BY seq",
                    )?,
                };
                let portal = if typed.is_some() {
                    tx.bind(&stmt, &[])?
                } else {
                    tx.bind(&stmt, &[&model])?
                };
                loop {
                    let rows = tx.query_portal(&portal, SCAN_CHUNK)?;
                    let n = rows.len();
                    for r in rows {
                        let id: String = r.get(0);
                        if !visit(&id, &pg_fields(r.get::<_, J>(1))?)? {
                            return Ok(());
                        }
                    }
                    if n < SCAN_CHUNK as usize {
                        return Ok(());
                    }
                }
            })
        })
    }
    fn apply(&self, ops: &[Op]) -> Result<()> {
        self.apply_checked(ops).map_err(|e| e.to_string())
    }
    fn apply_checked(&self, ops: &[Op]) -> std::result::Result<(), ApplyError> {
        self.apply_tracked(ctx::system_ctx(), ops, Tracking::empty())
    }
    fn apply_tracked(
        &self,
        ctx: &WriteCtx,
        ops: &[Op],
        tracking: &Tracking,
    ) -> std::result::Result<(), ApplyError> {
        self.apply_tracked_pre(ctx, ops, tracking, None)
    }
    fn module_ddl_step(
        &self,
        schema: &str,
        statements: &[String],
        ops: &[Op],
        limits: &DdlLimits,
        role: Option<&crate::ModuleRole>,
    ) -> Result<()> {
        let settings = module_backend::ddl_settings(limits, schema, true)?;
        let grants = match role {
            Some(r) => obop_storage_modules::modsql::grants_after_step(schema, &r.group)?,
            None => Vec::new(),
        };
        let pre = |c: &mut Client| -> std::result::Result<(), String> {
            // The records are written after the statements, in this transaction, by statements
            // that name `obop_record` without a schema: the search path goes back to what it was
            // before the module's statements and the grants have run.
            let before: String = c
                .query_one("SELECT current_setting('search_path')", &[])
                .map_err(e)?
                .get(0);
            c.batch_execute(&settings).map_err(e)?;
            // The exports that are there before the step: it may not take one away.
            let mut had = Vec::new();
            if let Some(r) = role {
                for v in &r.exports {
                    let there: bool = c
                        .query_one(
                            "SELECT EXISTS (SELECT 1 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace                               WHERE n.nspname = $1::text AND c.relname = $2::text)",
                            &[&schema, v],
                        )
                        .map_err(e)?
                        .get(0);
                    if there {
                        had.push(v.clone());
                    }
                }
            }
            // The views of other modules that read this module (Decision 17): a step that drops
            // what they read with CASCADE would take them with it, and their own step would never
            // run again.
            let readers = if role.is_some() {
                crate::modlink::dependents_outside(c, schema)?
            } else {
                Vec::new()
            };
            for s in statements.iter().chain(grants.iter()) {
                c.batch_execute(s).map_err(e)?;
            }
            c.execute("SELECT set_config('search_path', $1, true)", &[&before])
                .map_err(e)?;
            // The step is in this transaction and is not kept if it left the module's role able
            // to reach more than its own schema.
            if let Some(r) = role {
                let module = schema.strip_prefix("mod_").unwrap_or(schema);
                let mut problems = crate::modsql::isolation_problems_reads(
                    c,
                    &r.group,
                    &[(r.group.clone(), schema.to_string())],
                    false,
                    &r.imports,
                    &r.reads,
                )?;
                // Decision 17: no view of another module that read this one was dropped with it.
                let gone = crate::modlink::dependents_gone(c, &readers)?;
                if !gone.is_empty() {
                    problems.push(format!(
                        "the step dropped {} of another module, which read this module's objects (a DROP ... CASCADE reaches the importers of an export): drop the importer's view in the importer's own step, and retire an export after its importers have dropped the import",
                        gone.join(", ")
                    ));
                }
                // Decision 17: what the module exports is still there, and is what it says.
                for v in &r.exports {
                    let exists: bool = c
                        .query_one(
                            "SELECT EXISTS (SELECT 1 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace                               WHERE n.nspname = $1::text AND c.relname = $2::text)",
                            &[&schema, v],
                        )
                        .map_err(e)?
                        .get(0);
                    if exists {
                        problems.extend(crate::modlink::export_problems(c, module, schema, v)?);
                    } else if had.contains(v) || r.last_step {
                        problems.push(format!(
                            "module {module} no longer provides its export {v}{}",
                            if had.contains(v) {
                                ": the step removed it, and a module that imports it still declares it (retire an export in a later release, after its importers have dropped the import)"
                            } else {
                                ": it declares the export, and no step has made the view"
                            }
                        ));
                    }
                }
                if !problems.is_empty() {
                    return Err(format!(
                        "the step was not kept, because it would leave the module's role able to reach more than its schema and its declared imports, or the module without an export it declares: {}",
                        problems.join("; ")
                    ));
                }
            }
            Ok(())
        };
        self.apply_tracked_pre(ctx::system_ctx(), ops, Tracking::empty(), Some(&pre))
            .map_err(|x| x.to_string())
    }
    fn module_links_sync(&self, plan: &crate::LinkPlan, strict: bool) -> Result<crate::LinkSynced> {
        // One transaction on the connection the migrator runs on (the owner role), so a group's
        // grants change together or not at all.
        self.main.run(Class::Batch, |c| {
            let mut tx = c.transaction()?;
            let done = crate::modlink::sync(&mut tx, plan, strict).map_err(PErr::from)?;
            tx.commit()?;
            Ok(done)
        })
    }
    fn module_links_check(&self, plan: &crate::LinkPlan, strict: bool) -> Result<Vec<String>> {
        self.main.read(Class::List, |c| {
            crate::modlink::check(c, plan, strict).map_err(PErr::from)
        })
    }
    fn module_ddl_statement(
        &self,
        schema: &str,
        statement: &str,
        limits: &DdlLimits,
    ) -> Result<()> {
        // A connection of its own, so that no limit or search path set for this statement can
        // outlive it on a pooled one, and in no transaction block, so that `CREATE INDEX
        // CONCURRENTLY` may run. Each `batch_execute` below is one statement: the simple protocol
        // puts several statements of one call into one implicit transaction.
        let settings = module_backend::ddl_settings(limits, schema, false)?;
        let mut c = self.migrate_connector.connect()?;
        for part in settings.split("; ") {
            c.batch_execute(part).map_err(e)?;
        }
        c.batch_execute(statement).map_err(e)
    }
    fn module_unlisted_time_zone(
        &self,
        session: &crate::modsql::SqlSession,
    ) -> Result<Option<&'static str>> {
        let zone = module_backend::zone(session);
        if zone == "UTC" {
            return Ok(None);
        }
        self.main.read(Class::List, |c| {
            Ok((!obop_storage_modules::modsql::time_zone_listed(c, zone)?).then_some(zone))
        })
    }
    fn module_locale_problem(
        &self,
        module: &str,
        session: &crate::modsql::SqlSession,
    ) -> Result<Option<String>> {
        if !module_backend::has_locale(session) {
            return Ok(None);
        }
        self.main.read(Class::List, |c| {
            obop_storage_modules::modsql::locale_problem(c, module, session).map_err(Into::into)
        })
    }
    fn module_schema_facts(
        &self,
        schema: &str,
        tables: &[String],
        group_role: Option<&str>,
    ) -> Result<SchemaFacts> {
        obop_storage_modules::modddl::check_schema(schema)?;
        let tables = tables.to_vec();
        self.main.read(Class::List, |c| {
            let mut f = SchemaFacts {
                current_user: c.query_one("SELECT current_user::text", &[])?.get(0),
                ..SchemaFacts::default()
            };
            f.exists = c
                .query_one(
                    "SELECT EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = $1)",
                    &[&schema],
                )?
                .get(0);
            if let Some(g) = group_role {
                f.group_exists = Some(
                    c.query_one(
                        "SELECT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = $1)",
                        &[&g],
                    )?
                    .get(0),
                );
            }
            if f.exists {
                for t in &tables {
                    let there: bool = c
                        .query_one(
                            "SELECT to_regclass(quote_ident($1) || '.' || quote_ident($2)) IS NOT NULL",
                            &[&schema, t],
                        )?
                        .get(0);
                    if there {
                        // The names are quoted by the server (`quote_ident`) in the text of
                        // the count; the table is one the plan names, not a user's input.
                        let q: String = c
                            .query_one(
                                "SELECT quote_ident($1) || '.' || quote_ident($2)",
                                &[&schema, t],
                            )?
                            .get(0);
                        let n: i64 = c
                            .query_one(&format!("SELECT count(*) FROM {q}"), &[])?
                            .get(0);
                        f.tables.push((t.clone(), n as u64));
                    }
                }
                f.invalid_indexes = c
                    .query(
                        "SELECT ic.relname::text FROM pg_index i                          JOIN pg_class ic ON ic.oid = i.indexrelid                          JOIN pg_namespace n ON n.oid = ic.relnamespace                          WHERE n.nspname = $1 AND NOT i.indisvalid ORDER BY 1",
                        &[&schema],
                    )?
                    .iter()
                    .map(|r| r.get::<_, String>(0))
                    .collect();
            }
            Ok(f)
        })
    }
    fn history(&self, q: &HistoryQuery) -> Result<Vec<ChangeRow>> {
        pg_hist::history(&self.main, q)
    }
    fn changes(&self, q: &ChangeQuery) -> Result<ChangePage> {
        pg_hist::changes(self, q)
    }
    fn ensure_history_schema(&self) -> Result<()> {
        self.hist.ensure_schema(&self.main)
    }
    fn history_stats(&self) -> Result<HistoryStats> {
        pg_hist::stats(self)
    }
    fn history_lag_ms(&self) -> Result<Option<i64>> {
        pg_hist::lag_ms(self)
    }
    fn history_ensure_partition(&self, month: &str) -> Result<PartitionEnsured> {
        pg_hist::ensure_partition(self, month)
    }
    fn history_drop_partition(&self, month: &str, min_age_days: u32) -> Result<u64> {
        pg_hist::drop_partition(self, month, min_age_days)
    }
    fn backfill_sysfields(
        &self,
        models: &[String],
        fallback_at: &str,
        batch: usize,
    ) -> Result<Backfilled> {
        pg_hist::backfill(&self.main, models, fallback_at, batch)
    }
    fn find(&self, model: &str, field: &str, value: &J) -> Result<Vec<(String, Fields)>> {
        self.fresh();
        self.moved(|| {
            if let Some(spec) = self.typed.get(model) {
                // A typed table has no index on a field yet (D104 package T6): the rows are read
                // and compared as documents, which is what the default of `Backend::find` does.
                let rows = self
                    .main
                    .read(Class::List, |c| crate::pg_typed::list(c, &spec))?;
                return Ok(rows
                    .into_iter()
                    .filter(|(_, f)| f.get(field) == Some(value))
                    .collect());
            }
            self.main.read(Class::List, |c| {
                let rows = c.query(
                    "SELECT id, data FROM obop_record WHERE model = $1 AND data -> $2::text = $3 ORDER BY seq",
                    &[&model, &field, value],
                )?;
                rows_with_id(rows)
            })
        })
    }
    fn query_caps(&self) -> QueryCaps {
        self.query.caps()
    }
    fn ensure_query_support(&self, probe: &CollationProbe) -> Result<QueryCaps> {
        crate::pg_query::ensure(self, probe)
    }
    fn query(&self, spec: &QuerySpec) -> Result<Option<Page>> {
        self.fresh();
        self.moved(|| crate::pg_query::query(self, spec))
    }
    fn unknown_time_zones(&self, names: &[String]) -> Result<Option<Vec<String>>> {
        crate::pg_query::unknown_time_zones(self, names).map(Some)
    }
    fn aggregate_query(&self, spec: &crate::spec::AggSpec) -> Result<Option<crate::spec::AggPage>> {
        crate::pg_query::aggregate_query(self, spec)
    }
    fn text_answers(&self, ask: &crate::TextAsk) -> Result<Option<crate::TextAnswer>> {
        crate::pg_query::text_answers(self, ask)
    }
    fn scan_query(
        &self,
        spec: &QuerySpec,
        visit: &mut dyn FnMut(&str, &Fields) -> Result<bool>,
    ) -> Result<bool> {
        self.fresh();
        self.moved(|| crate::pg_query::scan_query(self, spec, &mut *visit))
    }
    fn find_in(
        &self,
        model: &str,
        field: &str,
        values: &[String],
        limit: usize,
    ) -> Result<Vec<(String, Fields)>> {
        self.fresh();
        self.moved(
            || match crate::pg_query::find_in(self, model, field, values, limit)? {
                Some(rows) => Ok(rows),
                None => crate::find_in_by_list(self, model, field, values, limit),
            },
        )
    }
    fn find_unique(
        &self,
        model: &str,
        fields: &[&str],
        values: &[J],
    ) -> Result<Vec<(String, Fields)>> {
        self.fresh();
        unique_head(fields, values)?;
        if self.typed.get(model).is_some() {
            // A typed table has no D57 index yet (D104 package T6): the first field is read by
            // `find` and the rest compared as `unique_matches` says.
            let (field, value) = unique_head(fields, values)?;
            return Ok(self
                .find(model, field, value)?
                .into_iter()
                .filter(|(_, rec)| unique_matches(rec, fields, values))
                .collect());
        }
        // The lookup is the index text applied to the bound texts of the values. A value that has
        // no exact text (a float, a list), or a name the index cannot carry, goes the way of the
        // default: read by `find` and filtered, the same answer.
        let keyed = match (unique_lookup_sql(model, fields), unique_texts(values)) {
            (Ok(sql), Some(texts)) => Some((sql, texts)),
            _ => None,
        };
        let Some((sql, texts)) = keyed else {
            #[cfg(any(test, feature = "test-support"))]
            crate::testing::note_fallback();
            let (field, value) = unique_head(fields, values)?;
            return Ok(self
                .find(model, field, value)?
                .into_iter()
                .filter(|(_, rec)| unique_matches(rec, fields, values))
                .collect());
        };
        let rows = self.main.read(Class::List, |c| {
            let params: Vec<&(dyn postgres::types::ToSql + Sync)> =
                texts.iter().map(|t| t as _).collect();
            rows_with_id(c.query(&sql, &params)?)
        })?;
        #[cfg(any(test, feature = "test-support"))]
        crate::testing::note_keyed(&sql, 0);
        Ok(rows
            .into_iter()
            .filter(|(_, rec)| unique_matches(rec, fields, values))
            .collect())
    }
    fn find_unique_many(
        &self,
        model: &str,
        fields: &[&str],
        keys: &[Vec<J>],
    ) -> Result<Vec<(String, Fields)>> {
        self.fresh();
        if self.typed.get(model).is_some() {
            let mut out: Vec<(String, Fields)> = Vec::new();
            for values in keys {
                for (id, rec) in self.find_unique(model, fields, values)? {
                    if !out.iter().any(|(i, _)| *i == id) {
                        out.push((id, rec));
                    }
                }
            }
            return Ok(out);
        }
        let sql = unique_lookup_many_sql(model, fields).ok();
        // The keys the statement can carry, as their texts per column and their own key text;
        // the others are asked one by one, as `find_unique` asks them.
        let mut columns: Vec<Vec<String>> = vec![Vec::new(); fields.len()];
        let mut wanted = std::collections::HashSet::new();
        let mut alone: Vec<&Vec<J>> = Vec::new();
        for values in keys {
            unique_head(fields, values)?;
            match (&sql, unique_texts(values)) {
                (Some(_), Some(texts)) => {
                    for (col, t) in columns.iter_mut().zip(texts) {
                        col.push(t);
                    }
                    wanted.insert(J::Array(values.clone()).to_string());
                }
                _ => alone.push(values),
            }
        }
        for col in &mut columns {
            col.sort_unstable();
            col.dedup();
        }
        let mut out: Vec<(String, Fields)> = Vec::new();
        if let (Some(sql), false) = (&sql, wanted.is_empty()) {
            let rows = self.main.read(Class::List, |c| {
                let params: Vec<&(dyn postgres::types::ToSql + Sync)> =
                    columns.iter().map(|t| t as _).collect();
                rows_with_id(c.query(sql, &params)?)
            })?;
            #[cfg(any(test, feature = "test-support"))]
            crate::testing::note_keyed(sql, 0);
            out.extend(rows.into_iter().filter(|(_, rec)| {
                unique_key_of(rec, fields).is_some_and(|k| wanted.contains(&k))
            }));
        }
        for values in alone {
            for (id, rec) in self.find_unique(model, fields, values)? {
                if !out.iter().any(|(i, _)| *i == id) {
                    out.push((id, rec));
                }
            }
        }
        Ok(out)
    }
    fn ensure_unique(&self, name: &str, model: &str, fields: &[&str]) -> Result<()> {
        if self.typed.get(model).is_some() {
            // The unique index of a typed table is package T6 of D104; the command layer checks
            // the rule on every write.
            return Ok(());
        }
        let sql = unique_index_sql(ident(name)?, model, fields)?;
        self.main.run(Class::Batch, |c| {
            c.batch_execute(&sql)?;
            Ok(())
        })
    }
    fn unique_indexes(&self) -> Result<Vec<String>> {
        self.main.read(Class::List, |c| {
            Ok(c.query_typed(
                "SELECT indexname::text FROM pg_indexes WHERE schemaname = current_schema() \
                 AND tablename = 'obop_record' AND indexname LIKE 'obop\\_uq\\_%' \
                 ORDER BY indexname",
                &[],
            )?
            .iter()
            .map(|r| r.get::<_, String>(0))
            .collect())
        })
    }
    fn drop_unique_index(&self, name: &str) -> Result<()> {
        let name = crate::unique_index_ident(name)?;
        let sql = format!("DROP INDEX IF EXISTS {name}");
        self.main.run(Class::Batch, |c| {
            c.batch_execute(&sql)?;
            Ok(())
        })
    }
    fn layout_set(&self, spec: &crate::typed::TypedSpec, module: &str) -> Result<()> {
        if self.typed.get(&spec.model).is_some_and(|s| *s == *spec)
            || self
                .typed
                .pending(&spec.model)
                .is_some_and(|p| *p.spec == *spec)
        {
            return Ok(());
        }
        let make = self.hist.ddl() == Ddl::IfMissing;
        // Under the schema lock, in one transaction: the enum types, the table, its indexes and
        // its row of the catalogue come together or not at all. A model that holds documents, or
        // that this process may not make a table for, is pending (D104 Decision 9).
        let placed = self.main.tx_decide(Class::Batch, false, |c| {
            schema::take_lock(c)?;
            let placed = crate::pg_typed::ensure_table(c, spec, module, make)?;
            Ok((placed, true))
        })?;
        self.typed.note_module(&spec.model, module);
        match placed {
            crate::pg_typed::Placement::Typed => self.typed.set(spec.clone()),
            crate::pg_typed::Placement::Pending => {
                self.typed.set_pending(Arc::new(spec.clone()), module);
            }
        }
        Ok(())
    }
    fn layout_status(&self) -> Result<Vec<LayoutRow>> {
        self.layout_rows()
    }
    fn layout_plan(&self, model: &str, direction: LayoutDirection) -> Result<LayoutPlan> {
        crate::pg_swap::plan(self, model, direction)
    }
    fn layout_apply(&self, model: &str, opts: &SwapOptions) -> Result<SwapDone> {
        crate::pg_swap::apply(self, model, opts)
    }
    fn layout_revert(&self, model: &str, opts: &SwapOptions) -> Result<SwapDone> {
        crate::pg_swap::revert(self, model, opts)
    }
    fn next_key(&self, model: &str) -> Result<Option<String>> {
        let Some(spec) = self.typed.get(model) else {
            return Ok(None);
        };
        self.main
            .run(Class::Point, |c| crate::pg_typed::next_key(c, &spec))
    }
    fn index_inventory(&self) -> Result<Vec<IndexFound>> {
        self.indexes_found()
    }
    fn index_build(&self, spec: &IndexSpec, owner_db: bool) -> Result<IndexOutcome> {
        self.build_index(spec, owner_db)
    }
    fn index_drop(&self, name: &str, owner_db: bool) -> Result<IndexOutcome> {
        self.drop_index(name, owner_db)
    }
    fn index_analyze(&self, owner_db: bool) -> Result<()> {
        self.analyze_records(owner_db)
    }
    fn kind(&self) -> &'static str {
        "postgres"
    }

    fn clock_micros(&self) -> Result<i64> {
        if let Some(t) = self.hist.test_tick() {
            return Ok(t);
        }
        self.main.read(Class::Point, |c| {
            let r = c.query_one(DB_CLOCK_MICROS, &[])?;
            Ok(r.get::<_, i64>(0))
        })
    }

    fn lock(&self, key: &str) -> Result<LockGuard> {
        let local = self.locks.take(key)?;
        let session = self.lock_session()?;
        let deadline = std::time::Instant::now() + crate::lock_wait(key)?;
        loop {
            if session.ask("SELECT pg_try_advisory_lock(hashtextextended($1, 0))", key)? {
                return Ok(Box::new(PgGuard {
                    session,
                    key: key.to_string(),
                    _local: local,
                }));
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!("timed out waiting for lock {key}"));
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn counter_add(&self, key: &str, ttl_ms: u64, extend: bool) -> Result<u64> {
        let sql = format!(
            "INSERT INTO obop_counter (key, n, expires_ms)
             VALUES ($1, 1, CASE WHEN $2::bigint = 0 THEN 0 ELSE {NOW} + $2::bigint END)
             ON CONFLICT (key) DO UPDATE SET
                 n = CASE WHEN obop_counter.expires_ms <> 0 AND obop_counter.expires_ms <= {NOW}
                          THEN 1 ELSE obop_counter.n + 1 END,
                 expires_ms = CASE
                     WHEN obop_counter.expires_ms <> 0 AND obop_counter.expires_ms <= {NOW}
                          THEN EXCLUDED.expires_ms
                     WHEN $3::boolean THEN EXCLUDED.expires_ms
                     ELSE obop_counter.expires_ms END
             RETURNING n"
        );
        let ttl_ms = ttl_ms as i64;
        self.main.run(Class::Point, |c| {
            let r = c.query_one(&sql, &[&key, &ttl_ms, &extend])?;
            Ok(r.get::<_, i64>(0) as u64)
        })
    }
    fn counter_get(&self, key: &str) -> Result<u64> {
        let sql = format!(
            "SELECT n FROM obop_counter WHERE key = $1 AND (expires_ms = 0 OR expires_ms > {NOW})"
        );
        self.main.read(Class::Point, |c| {
            let r = c.query_opt(&sql, &[&key])?;
            Ok(r.map_or(0, |r| r.get::<_, i64>(0) as u64))
        })
    }
    fn counter_ttl_ms(&self, key: &str) -> Result<Option<u64>> {
        let sql = format!(
            "SELECT expires_ms - {NOW} FROM obop_counter WHERE key = $1 AND expires_ms > {NOW}"
        );
        self.main.read(Class::Point, |c| {
            let r = c.query_opt(&sql, &[&key])?;
            Ok(r.map(|r| r.get::<_, i64>(0).max(0) as u64))
        })
    }
    fn counter_reset(&self, key: &str) -> Result<()> {
        self.main.run(Class::Point, |c| {
            c.execute("DELETE FROM obop_counter WHERE key = $1", &[&key])?;
            Ok(())
        })
    }

    fn kv_put(&self, key: &str, value: &str, ttl_ms: Option<u64>) -> Result<()> {
        let sql = format!(
            "INSERT INTO obop_kv (key, value, expires_ms)
             VALUES ($1, $2, CASE WHEN $3::bigint = 0 THEN 0 ELSE {NOW} + $3::bigint END)
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value,
                                             expires_ms = EXCLUDED.expires_ms"
        );
        self.main.run(Class::Point, |c| {
            c.execute(&sql, &[&key, &value, &ttl(ttl_ms)])?;
            Ok(())
        })
    }
    fn kv_put_new(&self, key: &str, value: &str, ttl_ms: Option<u64>) -> Result<bool> {
        let sql = format!(
            "INSERT INTO obop_kv (key, value, expires_ms)
             VALUES ($1, $2, CASE WHEN $3::bigint = 0 THEN 0 ELSE {NOW} + $3::bigint END)
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value,
                                             expires_ms = EXCLUDED.expires_ms
             WHERE obop_kv.expires_ms <> 0 AND obop_kv.expires_ms <= {NOW}"
        );
        self.main.run(Class::Point, |c| {
            Ok(c.execute(&sql, &[&key, &value, &ttl(ttl_ms)])? > 0)
        })
    }
    fn kv_get(&self, key: &str) -> Result<Option<String>> {
        let sql = format!(
            "SELECT value FROM obop_kv WHERE key = $1 AND (expires_ms = 0 OR expires_ms > {NOW})"
        );
        self.main.read(Class::Point, |c| {
            let r = c.query_opt(&sql, &[&key])?;
            Ok(r.map(|r| r.get::<_, String>(0)))
        })
    }
    fn kv_delete(&self, key: &str) -> Result<bool> {
        self.main.run(Class::Point, |c| {
            Ok(c.execute("DELETE FROM obop_kv WHERE key = $1", &[&key])? > 0)
        })
    }
    fn kv_scan(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        let sql = format!(
            "SELECT key, value FROM obop_kv
             WHERE left(key, length($1::text)) = $1::text AND (expires_ms = 0 OR expires_ms > {NOW})
             ORDER BY key"
        );
        self.main.read(Class::List, |c| {
            let rows = c.query(&sql, &[&prefix])?;
            Ok(rows
                .into_iter()
                .map(|r| (r.get::<_, String>(0), r.get::<_, String>(1)))
                .collect())
        })
    }
    fn purge_expired(&self) -> Result<usize> {
        let kv = format!("DELETE FROM obop_kv WHERE expires_ms <> 0 AND expires_ms <= {NOW}");
        let counters =
            format!("DELETE FROM obop_counter WHERE expires_ms <> 0 AND expires_ms <= {NOW}");
        self.main.run(Class::Batch, |c| {
            let a = c.execute(&kv, &[])?;
            let b = c.execute(&counters, &[])?;
            Ok((a + b) as usize)
        })
    }

    fn export(&self, batch: usize, sink: &mut RowSink<'_>) -> Result<()> {
        self.fresh();
        // One pooled connection, one repeatable-read read-only transaction: a consistent
        // snapshot that does not block writers and is paged by `seq`, so memory stays bounded.
        // The change history follows the records, from the same snapshot.
        self.moved(|| {
            let limit = batch.max(1) as i64;
            let export_sql = self.export_sql();
            self.main.snapshot(Class::Batch, |tx| {
                // The first statement takes the snapshot: the places of the models are checked
                // against it, so the export never leaves a model out.
                self.check_layout(tx)?;
                export_records(tx, &export_sql, limit, &mut *sink)
            })
        })
    }
    fn export_all(
        &self,
        batch: usize,
        modules: Option<&ModuleExport>,
        sink: &mut RowSink<'_>,
    ) -> Result<ModuleExported> {
        self.fresh();
        let mut out = ModuleExported::default();
        self.moved(|| {
            let limit = batch.max(1) as i64;
            let export_sql = self.export_sql();
            self.main.snapshot(Class::Batch, |tx| {
            // The name of this transaction's instant is taken before anything is read, for the
            // module connections to join.
            self.check_layout(tx)?;
            let name: Option<String> = match modules {
                Some(_) => Some(tx.query_one("SELECT pg_export_snapshot()", &[])?.get(0)),
                None => None,
            };
            export_records(tx, &export_sql, limit, &mut *sink)?;
            match (modules, name) {
                (Some(m), Some(name)) => {
                    // The module connections read while this transaction waits: its idle limit is
                    // raised to cover the longest statement one of them may run.
                    tx.batch_execute(&format!(
                        "SET LOCAL idle_in_transaction_session_timeout = {}",
                        obop_storage_modules::modsql::SNAPSHOT_STATEMENT_MS + 60_000
                    ))?;
                    out = obop_storage_modules::modbackup::export(tx, &name, m, batch, &mut *sink)?;
                }
                _ => {
                    let found = obop_storage_modules::modbackup::schemas_with_tables(tx)?;
                    if !found.is_empty() {
                        return Err(PErr::Msg(format!(
                            "module_rows_not_backed_up: the database holds tables of module SQL ({}), and this backup was given no module pool to read them with; a backup without them would restore a ledger whose tables are gone. Run the backup with a build that has the modules and OBOP_MODULE_DATABASE_URL set (D99)",
                            found.join(", ")
                        )));
                    }
                }
            }
            Ok(())
            })
        })?;
        Ok(out)
    }
    fn module_tables(&self, schema: &str) -> Result<Vec<ModuleTable>> {
        self.main.read(Class::List, |c| {
            obop_storage_modules::modbackup::tables(c, schema)
        })
    }
    fn module_wipe(&self, schema: &str, readers: &[String]) -> Result<()> {
        // The wipe opens its own transaction on the connection it is given.
        self.main.run(Class::Batch, |c| {
            obop_storage_modules::modbackup::wipe(c, schema, readers)
        })
    }
    fn module_load(
        &self,
        job: &ModuleLoad,
        next: &mut dyn FnMut() -> Result<Option<Chunk>>,
    ) -> Result<Vec<TableFacts>> {
        // The load opens its own transaction (it needs savepoint-free control of the settings),
        // so it takes the long lane and a connection and leaves the pool's transaction alone.
        self.main.run(Class::Batch, |c| {
            obop_storage_modules::modbackup::load(c, job, next)
        })
    }
    fn import(
        &self,
        wipe: bool,
        next: &mut dyn FnMut() -> Result<Option<Vec<Row>>>,
    ) -> Result<usize> {
        // The model may have moved since this process looked (the rows are streamed from `next`,
        // so a failed restore is not run again here: the operator runs it again).
        self.fresh();
        // The size of a statement: read before anything is written, so that a bad setting refuses
        // the restore with the old data in place.
        let batch = match self.import_batch {
            Some(b) => b,
            None => crate::pg_import::ImportBatch::from_env()?,
        };
        // A restore is a long write: it takes a long-read permit, so a few of them at once can
        // never take every connection.
        self.main.tx_decide(Class::Batch, true, |c| {
            // The entries of the change history come in among the records (D75): the pipeline
            // is preflight, wipe, rows (records and entries), then the partitions, the sequence
            // and the epoch of the feed (`pg_hist::Import`).
            let mut history = pg_hist::Import::preflight(c, wipe, self.hist.ddl())?;
            if wipe {
                for spec in self.typed.all() {
                    c.batch_execute(&format!("DELETE FROM \"{}\"", spec.model))?;
                }
                for t in ["obop_record", "obop_kv", "obop_counter"] {
                    c.batch_execute(&format!("DELETE FROM {t}"))?;
                }
                history.wipe(c)?;
            }
            let n = crate::pg_import::load(c, &self.typed, &mut history, batch, next)?;
            for spec in self.typed.all() {
                crate::pg_typed::reset_sequences(c, &spec)?;
            }
            history.finish(c)?;
            Ok((n, true))
        })
    }

    fn swap_fields(&self, swaps: &[Swap]) -> Result<usize> {
        self.fresh();
        self.moved(|| {
            self.main.tx_retry(Class::Batch, |c| {
                let mut n = 0;
                for s in swaps {
                    if let Some(spec) = self.typed.get(&s.model) {
                        n += crate::pg_typed::swap(c, &spec, &s.id, &s.field, &s.old, &s.new)?
                            as usize;
                        continue;
                    }
                    let new = J::from(s.new.clone());
                    let hit = c.execute(
                        "UPDATE obop_record SET data = jsonb_set(data, ARRAY[$4::text], $5::jsonb)
                         WHERE model = $1 AND id = $2 AND data->>$4 = $3",
                        &[&s.model, &s.id, &s.old, &s.field, &new],
                    )?;
                    n += hit as usize;
                }
                Ok(n)
            })
        })
    }
    fn kv_swap(&self, key: &str, old: &str, new: &str) -> Result<bool> {
        let sql = format!(
            "UPDATE obop_kv SET value = $3
             WHERE key = $1 AND value = $2 AND (expires_ms = 0 OR expires_ms > {NOW})"
        );
        self.main.run(Class::Point, |c| {
            Ok(c.execute(&sql, &[&key, &old, &new])? > 0)
        })
    }
    fn total(&self) -> Result<usize> {
        self.fresh();
        self.moved(|| {
            self.main.read(Class::Aggregate, |c| {
                self.check_layout(c)?;
                let r = c.query_one("SELECT COUNT(*) FROM obop_record", &[])?;
                let mut typed = 0;
                for spec in self.typed.all() {
                    typed += crate::pg_typed::count(c, &spec)?;
                }
                Ok(r.get::<_, i64>(0) as usize + typed + pg_hist::count(c)?)
            })
        })
    }
}

/// The records and then the change history, from the open snapshot transaction.
/// `export_sql` reads `seq, model, id, data` of every record, document or typed (D104).
fn export_records(
    tx: &mut postgres::Transaction<'_>,
    export_sql: &str,
    limit: i64,
    sink: &mut RowSink<'_>,
) -> PR<()> {
    let mut after = 0i64;
    loop {
        let rows = tx.query(export_sql, &[&after, &limit])?;
        let Some(last) = rows.last() else {
            break;
        };
        after = last.try_get::<_, i64>(0)?;
        let mut out: Vec<(String, String, Fields)> = Vec::with_capacity(rows.len());
        for r in &rows {
            out.push((
                r.try_get::<_, String>(1)?,
                r.try_get::<_, String>(2)?,
                pg_fields(r.try_get::<_, J>(3)?)?,
            ));
        }
        sink(&out)?;
    }
    pg_hist::export(tx, limit, sink)
}
