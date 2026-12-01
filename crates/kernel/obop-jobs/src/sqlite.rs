//! The SQLite job store (D100): the same rules as the PostgreSQL one, with one `BEGIN IMMEDIATE`
//! writer instead of row locks. For local and solo use and for tests (`:memory:`). Several stores
//! may open one file (they wait for each other's write transactions), which is what the tests of
//! concurrent claimers do.
//!
//! SQLite has no schemas, so the tables are called `obop_jobs_queue`, `obop_jobs_job` and
//! `obop_jobs_job_run`. There is no fence guard: a SQLite writer cannot share a transaction
//! with another file.

use crate::JobStore;
use crate::clock::Options;
use crate::plan::{
    Next, Running, check_lease, check_limit, check_name, check_new, check_outcome, check_owner,
    clean_text, settle,
};
use crate::types::{
    Backoff, Claim, Enqueued, Job, JobError, Ms, NewJob, Outcome, QueueStats, Run, Settled, State,
};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS obop_jobs_queue (
    name       TEXT PRIMARY KEY,
    paused     INTEGER NOT NULL DEFAULT 0,
    reason     TEXT NOT NULL DEFAULT '',
    changed_by TEXT NOT NULL DEFAULT '',
    changed_ms INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS obop_jobs_job (
    id              TEXT PRIMARY KEY,
    queue           TEXT NOT NULL,
    kind            TEXT NOT NULL,
    idem_key        TEXT,
    payload         TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('queued', 'running', 'done', 'dead')),
    priority        INTEGER NOT NULL DEFAULT 0,
    run_at_ms       INTEGER NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    failures        INTEGER NOT NULL DEFAULT 0,
    max_attempts    INTEGER NOT NULL,
    backoff_base_ms INTEGER NOT NULL,
    backoff_factor  INTEGER NOT NULL,
    backoff_max_ms  INTEGER NOT NULL,
    fence           INTEGER NOT NULL DEFAULT 0,
    lease_owner     TEXT NOT NULL DEFAULT '',
    lease_until_ms  INTEGER NOT NULL DEFAULT 0,
    last_error      TEXT NOT NULL DEFAULT '',
    dead_reason     TEXT NOT NULL DEFAULT '',
    created_ms      INTEGER NOT NULL,
    updated_ms      INTEGER NOT NULL,
    finished_ms     INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX IF NOT EXISTS obop_jobs_job_idem ON obop_jobs_job (queue, idem_key) WHERE idem_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS obop_jobs_job_due ON obop_jobs_job (queue, priority DESC, run_at_ms) WHERE state = 'queued';
CREATE INDEX IF NOT EXISTS obop_jobs_job_lease ON obop_jobs_job (lease_until_ms) WHERE state = 'running';
CREATE TABLE IF NOT EXISTS obop_jobs_job_run (
    job_id      TEXT NOT NULL REFERENCES obop_jobs_job (id) ON DELETE CASCADE,
    attempt     INTEGER NOT NULL,
    fence       INTEGER NOT NULL,
    owner       TEXT NOT NULL,
    started_ms  INTEGER NOT NULL,
    ended_ms    INTEGER NOT NULL DEFAULT 0,
    outcome     TEXT NOT NULL DEFAULT 'running',
    error       TEXT NOT NULL DEFAULT '',
    next_run_ms INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (job_id, attempt)
);";

const COLS: &str = "id, queue, kind, idem_key, payload, state, priority, run_at_ms, attempts, \
    failures, max_attempts, backoff_base_ms, backoff_factor, backoff_max_ms, fence, lease_owner, \
    lease_until_ms, last_error, dead_reason, created_ms, updated_ms, finished_ms";

/// The SQLite job store.
pub struct SqliteJobs {
    conn: Mutex<Connection>,
    opts: Options,
}

fn unavailable(e: rusqlite::Error) -> JobError {
    JobError::Unavailable(e.to_string())
}

fn i(ms: Ms) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX)
}

fn u(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

fn job_of(r: &Row<'_>) -> Result<Job, JobError> {
    let payload: String = r.get(4).map_err(unavailable)?;
    let state: String = r.get(5).map_err(unavailable)?;
    let n = |idx: usize| -> Result<i64, JobError> { r.get(idx).map_err(unavailable) };
    let t = |idx: usize| -> Result<String, JobError> { r.get(idx).map_err(unavailable) };
    Ok(Job {
        id: t(0)?,
        queue: t(1)?,
        kind: t(2)?,
        key: r.get(3).map_err(unavailable)?,
        payload: serde_json::from_str(&payload)
            .map_err(|e| JobError::Unavailable(format!("a stored payload is not JSON: {e}")))?,
        state: State::parse(&state)?,
        priority: i32::try_from(n(6)?).unwrap_or(0),
        run_at_ms: u(n(7)?),
        attempts: u32::try_from(n(8)?).unwrap_or(0),
        failures: u32::try_from(n(9)?).unwrap_or(0),
        max_attempts: u32::try_from(n(10)?).unwrap_or(0),
        backoff: Backoff {
            base_ms: u(n(11)?),
            factor: u32::try_from(n(12)?).unwrap_or(1),
            max_ms: u(n(13)?),
        },
        fence: u(n(14)?),
        lease_owner: t(15)?,
        lease_until_ms: u(n(16)?),
        last_error: t(17)?,
        dead_reason: t(18)?,
        created_ms: u(n(19)?),
        updated_ms: u(n(20)?),
        finished_ms: u(n(21)?),
    })
}

impl SqliteJobs {
    /// Open the store on a file (made when missing) or `:memory:`, and make the tables.
    pub fn open(path: &str) -> Result<SqliteJobs, JobError> {
        SqliteJobs::open_with(path, Options::default())
    }

    pub fn open_with(path: &str, opts: Options) -> Result<SqliteJobs, JobError> {
        let conn = Connection::open(path).map_err(unavailable)?;
        conn.busy_timeout(Duration::from_secs(30))
            .map_err(unavailable)?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(unavailable)?;
        if path != ":memory:" {
            // Returns the new mode as a row, so it is read, not executed.
            conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))
                .map_err(unavailable)?;
        }
        // Several stores may start on one file: the first to get the write lock makes the tables.
        conn.execute_batch(&format!("BEGIN IMMEDIATE;\n{SCHEMA}\nCOMMIT;"))
            .map_err(unavailable)?;
        Ok(SqliteJobs {
            conn: Mutex::new(conn),
            opts,
        })
    }

    fn now(&self) -> Ms {
        self.opts.clock.now_ms()
    }

    /// Run `f` in one write transaction (`BEGIN IMMEDIATE`).
    fn write<T>(
        &self,
        f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, JobError>,
    ) -> Result<T, JobError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(unavailable)?;
        let v = f(&tx)?;
        tx.commit().map_err(unavailable)?;
        Ok(v)
    }

    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T, JobError>) -> Result<T, JobError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        f(&conn)
    }
}

impl JobStore for SqliteJobs {
    fn enqueue(&self, job: NewJob) -> Result<Enqueued, JobError> {
        let payload = check_new(&job)?;
        let now = self.now();
        let id = uuid::Uuid::now_v7().to_string();
        let run_at = i(job.run_at_ms.unwrap_or(now));
        self.write(|tx| {
            let n = tx
                .execute(
                    "INSERT INTO obop_jobs_job (id, queue, kind, idem_key, payload, state, \
                       priority, run_at_ms, max_attempts, backoff_base_ms, backoff_factor, \
                       backoff_max_ms, created_ms, updated_ms) \
                     VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12) \
                     ON CONFLICT (queue, idem_key) WHERE idem_key IS NOT NULL DO NOTHING",
                    params![
                        id,
                        job.queue,
                        job.kind,
                        job.key,
                        payload,
                        job.priority,
                        run_at,
                        job.max_attempts,
                        i(job.backoff.base_ms),
                        job.backoff.factor,
                        i(job.backoff.max_ms),
                        i(now),
                    ],
                )
                .map_err(unavailable)?;
            if n == 1 {
                return Ok(Enqueued { id, created: true });
            }
            let existing: String = tx
                .query_row(
                    "SELECT id FROM obop_jobs_job WHERE queue = ?1 AND idem_key = ?2",
                    params![job.queue, job.key],
                    |r| r.get(0),
                )
                .map_err(unavailable)?;
            Ok(Enqueued {
                id: existing,
                created: false,
            })
        })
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
        let now = self.now();
        // The names are checked above and hold no quote, so they can be listed in the SQL; every
        // other value is a parameter.
        let filter = if queues.is_empty() {
            String::new()
        } else {
            let list: Vec<String> = queues.iter().map(|q| format!("'{q}'")).collect();
            format!("AND queue IN ({})", list.join(", "))
        };
        let sql = format!(
            "SELECT {COLS} FROM obop_jobs_job j \
             WHERE ((state = 'queued' AND run_at_ms <= ?1) OR (state = 'running' AND lease_until_ms <= ?1)) \
               {filter} \
               AND NOT EXISTS (SELECT 1 FROM obop_jobs_queue q WHERE q.name = j.queue AND q.paused = 1) \
             ORDER BY priority DESC, run_at_ms, created_ms LIMIT ?2"
        );
        self.write(|tx| {
            let mut out: Vec<Claim> = Vec::new();
            for _ in 0..3 {
                let want = limit - out.len();
                if want == 0 {
                    break;
                }
                let jobs: Vec<Job> = {
                    let mut st = tx.prepare(&sql).map_err(unavailable)?;
                    let rows = st
                        .query_map(params![i(now), want as i64], |r| Ok(job_of(r)))
                        .map_err(unavailable)?;
                    let mut v = Vec::new();
                    for row in rows {
                        v.push(row.map_err(unavailable)??);
                    }
                    v
                };
                if jobs.is_empty() {
                    break;
                }
                let mut any_dead = false;
                for mut job in jobs {
                    let mut failures = job.failures;
                    let mut last_error = job.last_error.clone();
                    if job.state == State::Running {
                        failures += 1;
                        let why = clean_text(&format!("the lease of {} ran out", job.lease_owner));
                        tx.execute(
                            "UPDATE obop_jobs_job_run SET ended_ms = ?3, outcome = 'lease_expired', \
                               error = ?4 WHERE job_id = ?1 AND attempt = ?2 AND outcome = 'running'",
                            params![job.id, job.attempts, i(now), why],
                        )
                        .map_err(unavailable)?;
                        if failures >= job.max_attempts {
                            let reason =
                                format!("retries exhausted after {failures} attempts: {why}");
                            tx.execute(
                                "UPDATE obop_jobs_job SET state = 'dead', failures = ?2, \
                                   dead_reason = ?3, last_error = ?4, lease_owner = '', \
                                   lease_until_ms = 0, updated_ms = ?5, finished_ms = ?5 \
                                 WHERE id = ?1",
                                params![job.id, failures, reason, why, i(now)],
                            )
                            .map_err(unavailable)?;
                            any_dead = true;
                            continue;
                        }
                        last_error = why;
                    }
                    let until = now.saturating_add(lease_ms);
                    tx.execute(
                        "UPDATE obop_jobs_job SET state = 'running', attempts = attempts + 1, \
                           fence = fence + 1, lease_owner = ?2, lease_until_ms = ?3, \
                           failures = ?4, last_error = ?5, updated_ms = ?6 WHERE id = ?1",
                        params![job.id, owner, i(until), failures, last_error, i(now)],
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
                        "INSERT INTO obop_jobs_job_run (job_id, attempt, fence, owner, started_ms) \
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![job.id, job.attempts, i(job.fence), owner, i(now)],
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
        let n = self.write(|tx| {
            tx.execute(
                "UPDATE obop_jobs_job SET lease_until_ms = ?3, updated_ms = ?4 \
                 WHERE id = ?1 AND fence = ?2 AND state = 'running'",
                params![claim.job.id, i(claim.fence), i(until), i(now)],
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
        let sql = format!("SELECT {COLS} FROM obop_jobs_job WHERE id = ?1");
        self.write(|tx| {
            let job = tx
                .query_row(&sql, params![claim.job.id], |r| Ok(job_of(r)))
                .optional()
                .map_err(unavailable)?
                .ok_or(JobError::NotFound)??;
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
                        "UPDATE obop_jobs_job SET state = 'done', lease_owner = '', \
                           lease_until_ms = 0, updated_ms = ?2, finished_ms = ?2 WHERE id = ?1",
                        params![job.id, i(now)],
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
                    let payload = payload
                        .map(|p| serde_json::to_string(&p))
                        .transpose()
                        .map_err(|e| JobError::Invalid(e.to_string()))?;
                    tx.execute(
                        "UPDATE obop_jobs_job SET state = 'queued', run_at_ms = ?2, failures = ?3, \
                           payload = COALESCE(?4, payload), last_error = ?5, lease_owner = '', \
                           lease_until_ms = 0, updated_ms = ?6 WHERE id = ?1",
                        params![job.id, i(run_at_ms), failures, payload, last_error, i(now)],
                    )
                    .map_err(unavailable)?;
                    (Settled::Requeued { run_at_ms }, word, reason, run_at_ms)
                }
                Next::Dead {
                    failures,
                    reason,
                    outcome: word,
                } => {
                    tx.execute(
                        "UPDATE obop_jobs_job SET state = 'dead', failures = ?2, dead_reason = ?3, \
                           last_error = ?3, lease_owner = '', lease_until_ms = 0, \
                           updated_ms = ?4, finished_ms = ?4 WHERE id = ?1",
                        params![job.id, failures, reason, i(now)],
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
                "UPDATE obop_jobs_job_run SET ended_ms = ?3, outcome = ?4, error = ?5, \
                   next_run_ms = ?6 WHERE job_id = ?1 AND attempt = ?2",
                params![job.id, job.attempts, i(now), word, why, i(next_run)],
            )
            .map_err(unavailable)?;
            Ok(settled)
        })
    }

    fn get(&self, id: &str) -> Result<Option<Job>, JobError> {
        let sql = format!("SELECT {COLS} FROM obop_jobs_job WHERE id = ?1");
        self.read(|c| {
            c.query_row(&sql, params![id], |r| Ok(job_of(r)))
                .optional()
                .map_err(unavailable)?
                .transpose()
        })
    }

    fn history(&self, id: &str) -> Result<Vec<Run>, JobError> {
        self.read(|c| {
            let mut st = c
                .prepare(
                    "SELECT attempt, fence, owner, started_ms, ended_ms, outcome, error, next_run_ms \
                     FROM obop_jobs_job_run WHERE job_id = ?1 ORDER BY attempt",
                )
                .map_err(unavailable)?;
            let rows = st
                .query_map(params![id], |r| {
                    Ok(Run {
                        attempt: u32::try_from(r.get::<_, i64>(0)?).unwrap_or(0),
                        fence: u(r.get(1)?),
                        owner: r.get(2)?,
                        started_ms: u(r.get(3)?),
                        ended_ms: u(r.get(4)?),
                        outcome: r.get(5)?,
                        error: r.get(6)?,
                        next_run_ms: u(r.get(7)?),
                    })
                })
                .map_err(unavailable)?;
            rows.map(|r| r.map_err(unavailable)).collect()
        })
    }

    fn dead(&self, queue: Option<&str>, limit: usize) -> Result<Vec<Job>, JobError> {
        let limit = check_limit(limit)?;
        if let Some(q) = queue {
            check_name("queue", q)?;
        }
        let sql = format!(
            "SELECT {COLS} FROM obop_jobs_job WHERE state = 'dead' \
             AND (?1 IS NULL OR queue = ?1) ORDER BY finished_ms DESC, id LIMIT ?2"
        );
        self.read(|c| {
            let mut st = c.prepare(&sql).map_err(unavailable)?;
            let rows = st
                .query_map(params![queue, limit as i64], |r| Ok(job_of(r)))
                .map_err(unavailable)?;
            let mut v = Vec::new();
            for row in rows {
                v.push(row.map_err(unavailable)??);
            }
            Ok(v)
        })
    }

    fn revive(&self, id: &str) -> Result<(), JobError> {
        let now = self.now();
        self.write(|tx| {
            let n = tx
                .execute(
                    "UPDATE obop_jobs_job SET state = 'queued', run_at_ms = ?2, failures = 0, \
                       dead_reason = '', lease_owner = '', lease_until_ms = 0, updated_ms = ?2, \
                       finished_ms = 0 WHERE id = ?1 AND state = 'dead'",
                    params![id, i(now)],
                )
                .map_err(unavailable)?;
            if n == 1 {
                return Ok(());
            }
            let exists = tx
                .query_row(
                    "SELECT 1 FROM obop_jobs_job WHERE id = ?1",
                    params![id],
                    |_| Ok(()),
                )
                .optional()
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
        self.write(|tx| {
            tx.execute(
                "INSERT INTO obop_jobs_queue (name, paused, reason, changed_by, changed_ms) \
                 VALUES (?1, 1, ?2, ?3, ?4) \
                 ON CONFLICT (name) DO UPDATE SET paused = 1, reason = excluded.reason, \
                   changed_by = excluded.changed_by, changed_ms = excluded.changed_ms",
                params![queue, reason, by, i(now)],
            )
            .map_err(unavailable)
            .map(|_| ())
        })
    }

    fn resume(&self, queue: &str) -> Result<(), JobError> {
        check_name("queue", queue)?;
        let now = self.now();
        self.write(|tx| {
            tx.execute(
                "UPDATE obop_jobs_queue SET paused = 0, reason = '', changed_ms = ?2 WHERE name = ?1",
                params![queue, i(now)],
            )
            .map_err(unavailable)
            .map(|_| ())
        })
    }

    fn stats(&self) -> Result<Vec<QueueStats>, JobError> {
        self.read(|c| {
            let mut by_name: std::collections::BTreeMap<String, QueueStats> =
                std::collections::BTreeMap::new();
            {
                let mut st = c
                    .prepare(
                        "SELECT queue, \
                           coalesce(sum(state = 'queued'), 0), coalesce(sum(state = 'running'), 0), \
                           coalesce(sum(state = 'done'), 0), coalesce(sum(state = 'dead'), 0), \
                           min(CASE WHEN state = 'queued' THEN run_at_ms END) \
                         FROM obop_jobs_job GROUP BY queue",
                    )
                    .map_err(unavailable)?;
                let rows = st
                    .query_map([], |r| {
                        let queue: String = r.get(0)?;
                        let oldest: Option<i64> = r.get(5)?;
                        Ok(QueueStats {
                            queue,
                            paused: false,
                            pause_reason: String::new(),
                            queued: u(r.get(1)?),
                            running: u(r.get(2)?),
                            done: u(r.get(3)?),
                            dead: u(r.get(4)?),
                            oldest_queued_ms: oldest.map(u),
                        })
                    })
                    .map_err(unavailable)?;
                for row in rows {
                    let s = row.map_err(unavailable)?;
                    by_name.insert(s.queue.clone(), s);
                }
            }
            let mut st = c
                .prepare("SELECT name, paused, reason FROM obop_jobs_queue")
                .map_err(unavailable)?;
            let rows = st
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)? != 0,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(unavailable)?;
            for row in rows {
                let (name, paused, reason) = row.map_err(unavailable)?;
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
