//! The PostgreSQL job store (D100): schema `obop_jobs`, claims with `FOR UPDATE SKIP LOCKED`.
//!
//! Each method is one short transaction on a connection of its own small pool; a connection is
//! never held while a job runs. Every value is a bound parameter. The only text built into SQL is
//! the name of the role in [`PgJobs::grant`], which is checked first and quoted.

use crate::JobStore;
use crate::clock::Options;
use crate::plan::{
    Next, Running, check_lease, check_limit, check_name, check_new, check_outcome, check_owner,
    clean_text, settle,
};
use crate::types::{
    Backoff, Claim, Enqueued, Job, JobError, Ms, NewJob, Outcome, QueueStats, Run, Settled, State,
};
use obop_storage::Ddl;
use obop_storage::tls::PgConnector;
use postgres::{Client, GenericClient, Row, Transaction};
use sha2::{Digest, Sha256};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// Serialises schema work between processes; the same key `obop-storage` uses.
const LOCK_SQL: &str = "SELECT pg_advisory_xact_lock(hashtextextended('obop-schema', 0))";
/// Makes the session read the catalogue as it is now (see `obop-storage/src/schema.rs`).
const FRESH_SQL: &str = "SELECT 1 FROM pg_catalog.pg_class LIMIT 0";
const MAX_IDLE: usize = 4;

const SCHEMA: &str = "CREATE SCHEMA IF NOT EXISTS obop_jobs;
CREATE TABLE IF NOT EXISTS obop_jobs.queue (
    name       TEXT PRIMARY KEY,
    paused     BOOLEAN NOT NULL DEFAULT FALSE,
    reason     TEXT NOT NULL DEFAULT '',
    changed_by TEXT NOT NULL DEFAULT '',
    changed_ms BIGINT NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS obop_jobs.job (
    id              TEXT PRIMARY KEY,
    queue           TEXT NOT NULL,
    kind            TEXT NOT NULL,
    idem_key        TEXT,
    payload         JSONB NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('queued', 'running', 'done', 'dead')),
    priority        INTEGER NOT NULL DEFAULT 0,
    run_at_ms       BIGINT NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    failures        INTEGER NOT NULL DEFAULT 0,
    max_attempts    INTEGER NOT NULL,
    backoff_base_ms BIGINT NOT NULL,
    backoff_factor  INTEGER NOT NULL,
    backoff_max_ms  BIGINT NOT NULL,
    fence           BIGINT NOT NULL DEFAULT 0,
    lease_owner     TEXT NOT NULL DEFAULT '',
    lease_until_ms  BIGINT NOT NULL DEFAULT 0,
    last_error      TEXT NOT NULL DEFAULT '',
    dead_reason     TEXT NOT NULL DEFAULT '',
    created_ms      BIGINT NOT NULL,
    updated_ms      BIGINT NOT NULL,
    finished_ms     BIGINT NOT NULL DEFAULT 0,
    guard           SMALLINT NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX IF NOT EXISTS job_idem ON obop_jobs.job (queue, idem_key) WHERE idem_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS job_due ON obop_jobs.job (queue, priority DESC, run_at_ms) WHERE state = 'queued';
CREATE INDEX IF NOT EXISTS job_lease ON obop_jobs.job (lease_until_ms) WHERE state = 'running';
CREATE INDEX IF NOT EXISTS job_dead ON obop_jobs.job (finished_ms) WHERE state = 'dead';
CREATE TABLE IF NOT EXISTS obop_jobs.job_run (
    job_id      TEXT NOT NULL REFERENCES obop_jobs.job (id) ON DELETE CASCADE,
    attempt     INTEGER NOT NULL,
    fence       BIGINT NOT NULL,
    owner       TEXT NOT NULL,
    started_ms  BIGINT NOT NULL,
    ended_ms    BIGINT NOT NULL DEFAULT 0,
    outcome     TEXT NOT NULL DEFAULT 'running',
    error       TEXT NOT NULL DEFAULT '',
    next_run_ms BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (job_id, attempt)
);";

/// The SQL that makes the schema (idempotent).
pub fn schema_sql() -> &'static str {
    SCHEMA
}

/// The SHA-256 of [`schema_sql`], lowercase hex. A ledger step that installs the schema records
/// it, and a test fails when the SQL changes without a new step (as `schema::Part::digest` does
/// for the record store).
pub fn schema_digest() -> String {
    Sha256::digest(SCHEMA.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What [`PgJobs::grant`] gives a role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Grants {
    /// Enough to run [`PgJobs::guard`] and nothing more: usage of the schema, `SELECT` of the
    /// three columns the guard reads and `UPDATE` of the column `guard`, which nothing else uses
    /// (PostgreSQL requires an `UPDATE` privilege for any row-locking `SELECT`).
    ///
    /// What this role cannot do: change a state, a fence or a lease. What it can do: lock any
    /// job row. The guard's `FOR SHARE` runs as the caller, so it needs that privilege, and with
    /// this guard it cannot be taken away. A role that holds the lock in an open transaction
    /// stalls `complete` and makes `claim` skip those rows. Give this only to a role that is
    /// trusted to run short transactions, and set `idle_in_transaction_session_timeout` and
    /// `lock_timeout` on it.
    ///
    /// The stall is not needed by a guard as such: a `SECURITY DEFINER` function that takes the
    /// same lock for the one job and fence it is given would let the role lock no other row. This
    /// store does not have one yet; D100 records it as an alternative for the owner to rule on.
    Guard,
    /// What a process that runs the store needs: usage and `SELECT`, `INSERT`, `UPDATE` and
    /// `DELETE` on the three tables.
    Runtime,
}

const COLS: &str = "j.id, j.queue, j.kind, j.idem_key, j.payload, j.state, j.priority, \
    j.run_at_ms, j.attempts, j.failures, j.max_attempts, j.backoff_base_ms, j.backoff_factor, \
    j.backoff_max_ms, j.fence, j.lease_owner, j.lease_until_ms, j.last_error, j.dead_reason, \
    j.created_ms, j.updated_ms, j.finished_ms";

/// The PostgreSQL job store.
pub struct PgJobs {
    connector: PgConnector,
    idle: Mutex<Vec<Client>>,
    opts: Options,
}

fn unavailable(e: postgres::Error) -> JobError {
    // The message of the server's error only: its detail can echo a stored value.
    match e.as_db_error() {
        Some(d) => JobError::Unavailable(format!("{} ({})", d.message(), d.code().code())),
        None => JobError::Unavailable(e.to_string()),
    }
}

fn i(ms: Ms) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX)
}

fn u(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

fn job_of(r: &Row) -> Result<Job, JobError> {
    let get_state: String = r.try_get(5).map_err(unavailable)?;
    Ok(Job {
        id: r.try_get(0).map_err(unavailable)?,
        queue: r.try_get(1).map_err(unavailable)?,
        kind: r.try_get(2).map_err(unavailable)?,
        key: r.try_get(3).map_err(unavailable)?,
        payload: r.try_get(4).map_err(unavailable)?,
        state: State::parse(&get_state)?,
        priority: r.try_get(6).map_err(unavailable)?,
        run_at_ms: u(r.try_get(7).map_err(unavailable)?),
        attempts: u32::try_from(r.try_get::<_, i32>(8).map_err(unavailable)?).unwrap_or(0),
        failures: u32::try_from(r.try_get::<_, i32>(9).map_err(unavailable)?).unwrap_or(0),
        max_attempts: u32::try_from(r.try_get::<_, i32>(10).map_err(unavailable)?).unwrap_or(0),
        backoff: Backoff {
            base_ms: u(r.try_get(11).map_err(unavailable)?),
            factor: u32::try_from(r.try_get::<_, i32>(12).map_err(unavailable)?).unwrap_or(1),
            max_ms: u(r.try_get(13).map_err(unavailable)?),
        },
        fence: u(r.try_get(14).map_err(unavailable)?),
        lease_owner: r.try_get(15).map_err(unavailable)?,
        lease_until_ms: u(r.try_get(16).map_err(unavailable)?),
        last_error: r.try_get(17).map_err(unavailable)?,
        dead_reason: r.try_get(18).map_err(unavailable)?,
        created_ms: u(r.try_get(19).map_err(unavailable)?),
        updated_ms: u(r.try_get(20).map_err(unavailable)?),
        finished_ms: u(r.try_get(21).map_err(unavailable)?),
    })
}

fn schema_present<C: GenericClient>(c: &mut C) -> Result<bool, JobError> {
    let row = c
        .query_one(
            "SELECT to_regclass('obop_jobs.queue') IS NOT NULL \
                AND to_regclass('obop_jobs.job') IS NOT NULL \
                AND to_regclass('obop_jobs.job_run') IS NOT NULL",
            &[],
        )
        .map_err(unavailable)?;
    row.try_get(0).map_err(unavailable)
}

impl PgJobs {
    /// Open the store on `url` (a `postgres://` address, TLS as `obop-storage` reads it). With
    /// [`Ddl::IfMissing`] the schema is made when it is missing; with [`Ddl::Never`] a missing
    /// schema is an error that says so and no DDL is issued.
    pub fn open(url: &str, ddl: Ddl) -> Result<PgJobs, JobError> {
        PgJobs::open_with(url, ddl, Options::default())
    }

    pub fn open_with(url: &str, ddl: Ddl, opts: Options) -> Result<PgJobs, JobError> {
        let connector = PgConnector::new(url).map_err(JobError::Unavailable)?;
        let jobs = PgJobs {
            connector,
            idle: Mutex::new(Vec::new()),
            opts,
        };
        let mut c = jobs.take()?;
        let made = jobs.ensure(&mut c, ddl);
        jobs.put(c);
        made?;
        Ok(jobs)
    }

    fn ensure(&self, c: &mut Client, ddl: Ddl) -> Result<(), JobError> {
        if schema_present(c)? {
            return Ok(());
        }
        match ddl {
            Ddl::Never => Err(JobError::Unavailable(
                "the job schema obop_jobs is missing and this process may not create it: \
                 create it once with a role that may (Ddl::IfMissing)"
                    .into(),
            )),
            Ddl::IfMissing => {
                let mut tx = c.transaction().map_err(unavailable)?;
                tx.batch_execute(LOCK_SQL).map_err(unavailable)?;
                tx.batch_execute(FRESH_SQL).map_err(unavailable)?;
                if !schema_present(&mut tx)? {
                    tx.batch_execute(SCHEMA).map_err(unavailable)?;
                }
                tx.commit().map_err(unavailable)
            }
        }
    }

    fn take(&self) -> Result<Client, JobError> {
        loop {
            let c = self
                .idle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop();
            match c {
                Some(c) if !c.is_closed() => return Ok(c),
                Some(_) => continue,
                None => break,
            }
        }
        let mut c = self.connector.connect().map_err(JobError::Unavailable)?;
        c.batch_execute("SET application_name = 'obop-jobs'; SET statement_timeout = '60s'")
            .map_err(unavailable)?;
        Ok(c)
    }

    fn put(&self, c: Client) {
        if c.is_closed() {
            return;
        }
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        if idle.len() < MAX_IDLE {
            idle.push(c);
        }
    }

    /// Run `f` in one transaction: committed when it returns `Ok`, rolled back when it does not.
    fn tx<T>(
        &self,
        f: impl FnOnce(&mut Transaction<'_>) -> Result<T, JobError>,
    ) -> Result<T, JobError> {
        let mut c = self.take()?;
        let r = (|| {
            let mut tx = c.transaction().map_err(unavailable)?;
            let v = f(&mut tx)?;
            tx.commit().map_err(unavailable)?;
            Ok(v)
        })();
        self.put(c);
        r
    }

    fn now(&self) -> Ms {
        self.opts.clock.now_ms()
    }

    /// The fence guard (Decision 6). Call it as the first statement of the transaction in which a
    /// handler writes anything outside the job tables. It takes a share lock on the job's row
    /// when the claim's fence is still the job's and the job is running, so a takeover (which
    /// must update the row) skips the job until this transaction ends; it returns `LeaseLost`
    /// when the claim is stale, and the caller must roll back.
    ///
    /// Do not call [`JobStore::complete`] on another connection while this transaction is open:
    /// `complete` waits for the row and this transaction would wait for `complete`.
    pub fn guard(tx: &mut Transaction<'_>, claim: &Claim) -> Result<(), JobError> {
        let rows = tx
            .query(
                "SELECT 1 FROM obop_jobs.job \
                 WHERE id = $1 AND fence = $2 AND state = 'running' FOR SHARE",
                &[&claim.job.id, &i(claim.fence)],
            )
            .map_err(unavailable)?;
        if rows.is_empty() {
            Err(JobError::LeaseLost)
        } else {
            Ok(())
        }
    }

    /// Give `role` the privileges of `grants`. Run it as the role that owns the schema.
    pub fn grant(&self, role: &str, grants: Grants) -> Result<(), JobError> {
        let ok = !role.is_empty()
            && role.len() <= 63
            && role.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
            && role
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !ok {
            return Err(JobError::Invalid(
                "a role name is 1 to 63 characters from a-z 0-9 _".into(),
            ));
        }
        let sql = match grants {
            Grants::Guard => format!(
                "GRANT USAGE ON SCHEMA obop_jobs TO \"{role}\"; \
                 GRANT SELECT (id, fence, state) ON obop_jobs.job TO \"{role}\"; \
                 GRANT UPDATE (guard) ON obop_jobs.job TO \"{role}\";"
            ),
            Grants::Runtime => format!(
                "GRANT USAGE ON SCHEMA obop_jobs TO \"{role}\"; \
                 GRANT SELECT, INSERT, UPDATE, DELETE \
                 ON obop_jobs.queue, obop_jobs.job, obop_jobs.job_run TO \"{role}\";"
            ),
        };
        let mut c = self.take()?;
        let r = c.batch_execute(&sql).map_err(unavailable);
        self.put(c);
        r
    }
}

impl JobStore for PgJobs {
    fn enqueue(&self, job: NewJob) -> Result<Enqueued, JobError> {
        check_new(&job)?;
        let now = self.now();
        let id = uuid::Uuid::now_v7().to_string();
        let run_at = i(job.run_at_ms.unwrap_or(now));
        for _ in 0..3 {
            let made = self.tx(|tx| {
                let rows = tx
                    .query(
                        "INSERT INTO obop_jobs.job (id, queue, kind, idem_key, payload, state, \
                           priority, run_at_ms, max_attempts, backoff_base_ms, backoff_factor, \
                           backoff_max_ms, created_ms, updated_ms) \
                         VALUES ($1, $2, $3, $4, $5, 'queued', $6, $7, $8, $9, $10, $11, $12, $12) \
                         ON CONFLICT (queue, idem_key) WHERE idem_key IS NOT NULL DO NOTHING \
                         RETURNING id",
                        &[
                            &id,
                            &job.queue,
                            &job.kind,
                            &job.key,
                            &job.payload,
                            &job.priority,
                            &run_at,
                            &(job.max_attempts as i32),
                            &i(job.backoff.base_ms),
                            &(job.backoff.factor as i32),
                            &i(job.backoff.max_ms),
                            &i(now),
                        ],
                    )
                    .map_err(unavailable)?;
                if !rows.is_empty() {
                    return Ok(Some(Enqueued {
                        id: id.clone(),
                        created: true,
                    }));
                }
                // The key already names a job: the one that won the race, or an older one.
                let key = job.key.as_deref();
                let rows = tx
                    .query(
                        "SELECT id FROM obop_jobs.job WHERE queue = $1 AND idem_key = $2",
                        &[&job.queue, &key],
                    )
                    .map_err(unavailable)?;
                match rows.first() {
                    Some(r) => Ok(Some(Enqueued {
                        id: r.try_get(0).map_err(unavailable)?,
                        created: false,
                    })),
                    // Removed between the two statements: try again.
                    None => Ok(None),
                }
            })?;
            if let Some(e) = made {
                return Ok(e);
            }
        }
        Err(JobError::Unavailable(
            "the job for this idempotency key kept disappearing".into(),
        ))
    }

    fn claim(
        &self,
        queues: &[&str],
        owner: &str,
        lease: Duration,
        limit: usize,
    ) -> Result<Vec<Claim>, JobError> {
        check_owner(owner)?;
        let lease_ms = check_lease(lease)?;
        let limit = check_limit(limit)?;
        for q in queues {
            check_name("queue", q)?;
        }
        let queues: Vec<String> = queues.iter().map(|q| (*q).to_string()).collect();
        let now = self.now();
        let sql = format!(
            "SELECT {COLS} FROM obop_jobs.job j \
             WHERE (cardinality($1::text[]) = 0 OR j.queue = ANY($1)) \
               AND ((j.state = 'queued' AND j.run_at_ms <= $2) \
                 OR (j.state = 'running' AND j.lease_until_ms <= $2)) \
               AND NOT EXISTS (SELECT 1 FROM obop_jobs.queue q WHERE q.name = j.queue AND q.paused) \
             ORDER BY j.priority DESC, j.run_at_ms, j.created_ms \
             LIMIT $3 FOR UPDATE OF j SKIP LOCKED"
        );
        self.tx(|tx| {
            let mut out: Vec<Claim> = Vec::new();
            // A round can dead-letter jobs instead of claiming them, so ask again, a few times.
            for _ in 0..3 {
                let want = limit - out.len();
                if want == 0 {
                    break;
                }
                let rows = tx
                    .query(&sql, &[&queues, &i(now), &(want as i64)])
                    .map_err(unavailable)?;
                if rows.is_empty() {
                    break;
                }
                let mut any_dead = false;
                for row in &rows {
                    let mut job = job_of(row)?;
                    let mut failures = job.failures;
                    let mut last_error = job.last_error.clone();
                    if job.state == State::Running {
                        // The attempt of a holder whose lease ran out ends as a failure, so a job
                        // that kills its worker does not loop for ever.
                        failures += 1;
                        let why = clean_text(&format!("the lease of {} ran out", job.lease_owner));
                        tx.execute(
                            "UPDATE obop_jobs.job_run SET ended_ms = $3, outcome = 'lease_expired', \
                               error = $4 WHERE job_id = $1 AND attempt = $2 AND outcome = 'running'",
                            &[&job.id, &(job.attempts as i32), &i(now), &why],
                        )
                        .map_err(unavailable)?;
                        if failures >= job.max_attempts {
                            let reason =
                                format!("retries exhausted after {failures} attempts: {why}");
                            tx.execute(
                                "UPDATE obop_jobs.job SET state = 'dead', failures = $2, \
                                   dead_reason = $3, last_error = $4, lease_owner = '', \
                                   lease_until_ms = 0, updated_ms = $5, finished_ms = $5 \
                                 WHERE id = $1",
                                &[&job.id, &(failures as i32), &reason, &why, &i(now)],
                            )
                            .map_err(unavailable)?;
                            any_dead = true;
                            continue;
                        }
                        last_error = why;
                    }
                    let until = now.saturating_add(lease_ms);
                    tx.execute(
                        "UPDATE obop_jobs.job SET state = 'running', attempts = attempts + 1, \
                           fence = fence + 1, lease_owner = $2, lease_until_ms = $3, \
                           failures = $4, last_error = $5, updated_ms = $6 WHERE id = $1",
                        &[
                            &job.id,
                            &owner,
                            &i(until),
                            &(failures as i32),
                            &last_error,
                            &i(now),
                        ],
                    )
                    .map_err(unavailable)?;
                    job.state = State::Running;
                    job.attempts += 1;
                    job.fence += 1;
                    job.lease_owner = owner.to_string();
                    job.lease_until_ms = until;
                    job.failures = failures;
                    job.last_error = last_error;
                    job.updated_ms = now;
                    tx.execute(
                        "INSERT INTO obop_jobs.job_run (job_id, attempt, fence, owner, started_ms) \
                         VALUES ($1, $2, $3, $4, $5)",
                        &[
                            &job.id,
                            &(job.attempts as i32),
                            &i(job.fence),
                            &owner,
                            &i(now),
                        ],
                    )
                    .map_err(unavailable)?;
                    out.push(Claim {
                        fence: job.fence,
                        owner: owner.to_string(),
                        lease_until_ms: until,
                        job,
                    });
                }
                if !any_dead {
                    break;
                }
            }
            Ok(out)
        })
    }

    fn extend(&self, claim: &Claim, lease: Duration) -> Result<Ms, JobError> {
        let lease_ms = check_lease(lease)?;
        let now = self.now();
        let until = now.saturating_add(lease_ms);
        let n = self.tx(|tx| {
            tx.execute(
                "UPDATE obop_jobs.job SET lease_until_ms = $3, updated_ms = $4 \
                 WHERE id = $1 AND fence = $2 AND state = 'running'",
                &[&claim.job.id, &i(claim.fence), &i(until), &i(now)],
            )
            .map_err(unavailable)
        })?;
        if n == 1 {
            Ok(until)
        } else {
            Err(JobError::LeaseLost)
        }
    }

    fn complete(&self, claim: &Claim, outcome: Outcome) -> Result<Settled, JobError> {
        check_outcome(&outcome)?;
        let now = self.now();
        let jitter = (self.opts.jitter)();
        let sql = format!("SELECT {COLS} FROM obop_jobs.job j WHERE j.id = $1 FOR UPDATE");
        self.tx(|tx| {
            let rows = tx.query(&sql, &[&claim.job.id]).map_err(unavailable)?;
            let Some(row) = rows.first() else {
                return Err(JobError::NotFound);
            };
            let job = job_of(row)?;
            if job.state != State::Running || job.fence != claim.fence {
                return Err(JobError::LeaseLost);
            }
            let next = settle(
                &Running {
                    failures: job.failures,
                    max_attempts: job.max_attempts,
                    backoff: job.backoff,
                },
                &outcome,
                now,
                jitter,
            );
            let (settled, word, why, next_run) = match next {
                Next::Done => {
                    tx.execute(
                        "UPDATE obop_jobs.job SET state = 'done', lease_owner = '', \
                           lease_until_ms = 0, updated_ms = $2, finished_ms = $2 WHERE id = $1",
                        &[&job.id, &i(now)],
                    )
                    .map_err(unavailable)?;
                    (Settled::Done, "done", String::new(), 0)
                }
                Next::Requeue {
                    run_at_ms,
                    failures,
                    payload,
                    outcome: word,
                    reason,
                } => {
                    let last_error = if word == "retry" {
                        reason.clone()
                    } else {
                        job.last_error.clone()
                    };
                    tx.execute(
                        "UPDATE obop_jobs.job SET state = 'queued', run_at_ms = $2, failures = $3, \
                           payload = COALESCE($4, payload), last_error = $5, lease_owner = '', \
                           lease_until_ms = 0, updated_ms = $6 WHERE id = $1",
                        &[
                            &job.id,
                            &i(run_at_ms),
                            &(failures as i32),
                            &payload,
                            &last_error,
                            &i(now),
                        ],
                    )
                    .map_err(unavailable)?;
                    (Settled::Requeued { run_at_ms }, word, reason, run_at_ms)
                }
                Next::Dead {
                    failures,
                    reason,
                    outcome: word,
                } => {
                    let last = reason.clone();
                    tx.execute(
                        "UPDATE obop_jobs.job SET state = 'dead', failures = $2, dead_reason = $3, \
                           last_error = $3, lease_owner = '', lease_until_ms = 0, \
                           updated_ms = $4, finished_ms = $4 WHERE id = $1",
                        &[&job.id, &(failures as i32), &last, &i(now)],
                    )
                    .map_err(unavailable)?;
                    (
                        Settled::Dead {
                            reason: reason.clone(),
                        },
                        word,
                        reason,
                        0,
                    )
                }
            };
            tx.execute(
                "UPDATE obop_jobs.job_run SET ended_ms = $3, outcome = $4, error = $5, \
                   next_run_ms = $6 WHERE job_id = $1 AND attempt = $2",
                &[
                    &job.id,
                    &(job.attempts as i32),
                    &i(now),
                    &word,
                    &why,
                    &i(next_run),
                ],
            )
            .map_err(unavailable)?;
            Ok(settled)
        })
    }

    fn get(&self, id: &str) -> Result<Option<Job>, JobError> {
        let sql = format!("SELECT {COLS} FROM obop_jobs.job j WHERE j.id = $1");
        self.tx(|tx| {
            let rows = tx.query(&sql, &[&id]).map_err(unavailable)?;
            rows.first().map(job_of).transpose()
        })
    }

    fn history(&self, id: &str) -> Result<Vec<Run>, JobError> {
        self.tx(|tx| {
            let rows = tx
                .query(
                    "SELECT attempt, fence, owner, started_ms, ended_ms, outcome, error, next_run_ms \
                     FROM obop_jobs.job_run WHERE job_id = $1 ORDER BY attempt",
                    &[&id],
                )
                .map_err(unavailable)?;
            rows.iter()
                .map(|r| {
                    Ok(Run {
                        attempt: u32::try_from(r.try_get::<_, i32>(0).map_err(unavailable)?)
                            .unwrap_or(0),
                        fence: u(r.try_get(1).map_err(unavailable)?),
                        owner: r.try_get(2).map_err(unavailable)?,
                        started_ms: u(r.try_get(3).map_err(unavailable)?),
                        ended_ms: u(r.try_get(4).map_err(unavailable)?),
                        outcome: r.try_get(5).map_err(unavailable)?,
                        error: r.try_get(6).map_err(unavailable)?,
                        next_run_ms: u(r.try_get(7).map_err(unavailable)?),
                    })
                })
                .collect()
        })
    }

    fn dead(&self, queue: Option<&str>, limit: usize) -> Result<Vec<Job>, JobError> {
        let limit = check_limit(limit)?;
        if let Some(q) = queue {
            check_name("queue", q)?;
        }
        let sql = format!(
            "SELECT {COLS} FROM obop_jobs.job j WHERE j.state = 'dead' \
             AND ($1::text IS NULL OR j.queue = $1) \
             ORDER BY j.finished_ms DESC, j.id LIMIT $2"
        );
        self.tx(|tx| {
            let rows = tx
                .query(&sql, &[&queue, &(limit as i64)])
                .map_err(unavailable)?;
            rows.iter().map(job_of).collect()
        })
    }

    fn revive(&self, id: &str) -> Result<(), JobError> {
        let now = self.now();
        self.tx(|tx| {
            let n = tx
                .execute(
                    "UPDATE obop_jobs.job SET state = 'queued', run_at_ms = $2, failures = 0, \
                       dead_reason = '', lease_owner = '', lease_until_ms = 0, updated_ms = $2, \
                       finished_ms = 0 WHERE id = $1 AND state = 'dead'",
                    &[&id, &i(now)],
                )
                .map_err(unavailable)?;
            if n == 1 {
                return Ok(());
            }
            let exists = tx
                .query_opt("SELECT 1 FROM obop_jobs.job WHERE id = $1", &[&id])
                .map_err(unavailable)?
                .is_some();
            if exists {
                Err(JobError::Invalid("only a dead job can be revived".into()))
            } else {
                Err(JobError::NotFound)
            }
        })
    }

    fn pause(&self, queue: &str, by: &str, reason: &str) -> Result<(), JobError> {
        check_name("queue", queue)?;
        let (by, reason) = (clean_text(by), clean_text(reason));
        let now = self.now();
        self.tx(|tx| {
            tx.execute(
                "INSERT INTO obop_jobs.queue (name, paused, reason, changed_by, changed_ms) \
                 VALUES ($1, TRUE, $2, $3, $4) \
                 ON CONFLICT (name) DO UPDATE SET paused = TRUE, reason = EXCLUDED.reason, \
                   changed_by = EXCLUDED.changed_by, changed_ms = EXCLUDED.changed_ms",
                &[&queue, &reason, &by, &i(now)],
            )
            .map_err(unavailable)
            .map(|_| ())
        })
    }

    fn resume(&self, queue: &str) -> Result<(), JobError> {
        check_name("queue", queue)?;
        let now = self.now();
        self.tx(|tx| {
            tx.execute(
                "UPDATE obop_jobs.queue SET paused = FALSE, reason = '', changed_ms = $2 \
                 WHERE name = $1",
                &[&queue, &i(now)],
            )
            .map_err(unavailable)
            .map(|_| ())
        })
    }

    fn stats(&self) -> Result<Vec<QueueStats>, JobError> {
        self.tx(|tx| {
            let mut by_name: std::collections::BTreeMap<String, QueueStats> =
                std::collections::BTreeMap::new();
            let rows = tx
                .query(
                    "SELECT queue, \
                       count(*) FILTER (WHERE state = 'queued'), \
                       count(*) FILTER (WHERE state = 'running'), \
                       count(*) FILTER (WHERE state = 'done'), \
                       count(*) FILTER (WHERE state = 'dead'), \
                       min(run_at_ms) FILTER (WHERE state = 'queued') \
                     FROM obop_jobs.job GROUP BY queue",
                    &[],
                )
                .map_err(unavailable)?;
            for r in &rows {
                let queue: String = r.try_get(0).map_err(unavailable)?;
                let oldest: Option<i64> = r.try_get(5).map_err(unavailable)?;
                by_name.insert(
                    queue.clone(),
                    QueueStats {
                        queue,
                        paused: false,
                        pause_reason: String::new(),
                        queued: u(r.try_get(1).map_err(unavailable)?),
                        running: u(r.try_get(2).map_err(unavailable)?),
                        done: u(r.try_get(3).map_err(unavailable)?),
                        dead: u(r.try_get(4).map_err(unavailable)?),
                        oldest_queued_ms: oldest.map(u),
                    },
                );
            }
            let rows = tx
                .query("SELECT name, paused, reason FROM obop_jobs.queue", &[])
                .map_err(unavailable)?;
            for r in &rows {
                let name: String = r.try_get(0).map_err(unavailable)?;
                let paused: bool = r.try_get(1).map_err(unavailable)?;
                let reason: String = r.try_get(2).map_err(unavailable)?;
                let entry = by_name.entry(name.clone()).or_insert_with(|| QueueStats {
                    queue: name,
                    paused: false,
                    pause_reason: String::new(),
                    queued: 0,
                    running: 0,
                    done: 0,
                    dead: 0,
                    oldest_queued_ms: None,
                });
                entry.paused = paused;
                entry.pause_reason = if paused { reason } else { String::new() };
            }
            Ok(by_name.into_values().collect())
        })
    }
}
