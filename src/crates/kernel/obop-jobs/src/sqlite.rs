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
use crate::schedule::{
    Fire, FireOutcome, MAX_FIRE_BATCH, Missed, NEVER_MS, NewSchedule, Schedule, add_note,
    check_schedule, first_slot, plan_fire, slot_key,
};
use crate::timetable::{Timetable, Zone};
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
CREATE INDEX IF NOT EXISTS obop_jobs_job_state_changed ON obop_jobs_job (state, updated_ms DESC);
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
);
CREATE TABLE IF NOT EXISTS obop_jobs_schedule (
    id            TEXT PRIMARY KEY,
    queue         TEXT NOT NULL,
    kind          TEXT NOT NULL,
    payload       TEXT NOT NULL,
    timetable     TEXT NOT NULL,
    zone          TEXT NOT NULL,
    missed        TEXT NOT NULL CHECK (missed IN ('skip', 'catch_up')),
    grace_ms      INTEGER NOT NULL,
    anchor_ms     INTEGER NOT NULL,
    next_slot_ms  INTEGER NOT NULL,
    last_slot_ms  INTEGER NOT NULL DEFAULT 0,
    paused        INTEGER NOT NULL DEFAULT 0,
    paused_by     TEXT NOT NULL DEFAULT '',
    paused_reason TEXT NOT NULL DEFAULT '',
    paused_ms     INTEGER NOT NULL DEFAULT 0,
    declared      INTEGER NOT NULL DEFAULT 0,
    created_ms    INTEGER NOT NULL,
    updated_ms    INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS obop_jobs_schedule_due ON obop_jobs_schedule (next_slot_ms) WHERE paused = 0;
CREATE TABLE IF NOT EXISTS obop_jobs_schedule_fire (
    schedule_id TEXT NOT NULL REFERENCES obop_jobs_schedule (id) ON DELETE CASCADE,
    slot_ms     INTEGER NOT NULL,
    fired_ms    INTEGER NOT NULL,
    outcome     TEXT NOT NULL CHECK (outcome IN ('enqueued', 'skipped')),
    job_id      TEXT NOT NULL DEFAULT '',
    missed      INTEGER NOT NULL DEFAULT 0,
    note        TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (schedule_id, slot_ms)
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

/// Insert a job, or find the one its idempotency key already names.
fn enqueue_in(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    job: &NewJob,
    payload: &str,
    run_at: i64,
    now: Ms,
) -> Result<Enqueued, JobError> {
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
        return Ok(Enqueued {
            id: id.to_string(),
            created: true,
        });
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
}

const SCHEDULE_COLS: &str = "id, queue, kind, payload, timetable, zone, missed, grace_ms, \
    anchor_ms, next_slot_ms, last_slot_ms, paused, paused_by, paused_reason, paused_ms, declared, \
    created_ms, updated_ms";

fn schedule_of(r: &Row<'_>) -> Result<Schedule, JobError> {
    let payload: String = r.get(3).map_err(unavailable)?;
    let missed: String = r.get(6).map_err(unavailable)?;
    let n = |idx: usize| -> Result<i64, JobError> { r.get(idx).map_err(unavailable) };
    let t = |idx: usize| -> Result<String, JobError> { r.get(idx).map_err(unavailable) };
    Ok(Schedule {
        id: t(0)?,
        queue: t(1)?,
        kind: t(2)?,
        payload: serde_json::from_str(&payload)
            .map_err(|e| JobError::Unavailable(format!("a stored payload is not JSON: {e}")))?,
        timetable: t(4)?,
        zone: t(5)?,
        missed: Missed::parse(&missed)?,
        grace_ms: u(n(7)?),
        anchor_ms: u(n(8)?),
        next_slot_ms: u(n(9)?),
        last_slot_ms: u(n(10)?),
        paused: n(11)? != 0,
        paused_by: t(12)?,
        paused_reason: t(13)?,
        paused_ms: u(n(14)?),
        declared: n(15)? != 0,
        created_ms: u(n(16)?),
        updated_ms: u(n(17)?),
    })
}

fn fire_of(r: &Row<'_>) -> Result<Fire, JobError> {
    let outcome: String = r.get(3).map_err(unavailable)?;
    let n = |idx: usize| -> Result<i64, JobError> { r.get(idx).map_err(unavailable) };
    let t = |idx: usize| -> Result<String, JobError> { r.get(idx).map_err(unavailable) };
    Ok(Fire {
        schedule_id: t(0)?,
        slot_ms: u(n(1)?),
        fired_ms: u(n(2)?),
        outcome: FireOutcome::parse(&outcome)?,
        job_id: t(4)?,
        missed: u32::try_from(n(5)?).unwrap_or(0),
        note: t(6)?,
    })
}

fn load_schedule(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<Option<Schedule>, JobError> {
    let sql = format!("SELECT {SCHEDULE_COLS} FROM obop_jobs_schedule WHERE id = ?1");
    tx.query_row(&sql, params![id], |r| Ok(schedule_of(r)))
        .optional()
        .map_err(unavailable)?
        .transpose()
}

/// The SQL that makes the SQLite tables (idempotent).
pub fn sqlite_schema_sql() -> &'static str {
    SCHEMA
}

/// The SHA-256 of [`sqlite_schema_sql`], lowercase hex (see [`crate::schema_digest`]).
pub fn sqlite_schema_digest() -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(SCHEMA.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn tables_present(conn: &Connection) -> Result<bool, JobError> {
    let n: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name IN \
             ('obop_jobs_queue', 'obop_jobs_job', 'obop_jobs_job_run', \
              'obop_jobs_schedule', 'obop_jobs_schedule_fire')",
            [],
            |r| r.get(0),
        )
        .map_err(unavailable)?;
    Ok(n == 5)
}

impl SqliteJobs {
    /// Open the store on a file (made when missing) or `:memory:`, and make the tables.
    pub fn open(path: &str) -> Result<SqliteJobs, JobError> {
        SqliteJobs::open_with(path, Options::default())
    }

    pub fn open_with(path: &str, opts: Options) -> Result<SqliteJobs, JobError> {
        SqliteJobs::open_inner(path, opts, true)
    }

    /// Open the store on a file that already has the tables; nothing is made. `Unavailable` when
    /// a table is missing, so a process that must not create them (the ledger step has not run)
    /// says so.
    pub fn open_existing(path: &str, opts: Options) -> Result<SqliteJobs, JobError> {
        SqliteJobs::open_inner(path, opts, false)
    }

    /// Whether the five job tables are in the file; nothing is made.
    pub fn installed(path: &str) -> Result<bool, JobError> {
        let conn = Connection::open(path).map_err(unavailable)?;
        conn.busy_timeout(Duration::from_secs(30))
            .map_err(unavailable)?;
        tables_present(&conn)
    }

    fn open_inner(path: &str, opts: Options, make: bool) -> Result<SqliteJobs, JobError> {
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
        if make {
            // Several stores may start on one file: the first to get the write lock makes the
            // tables.
            conn.execute_batch(&format!("BEGIN IMMEDIATE;\n{SCHEMA}\nCOMMIT;"))
                .map_err(unavailable)?;
        } else if !tables_present(&conn)? {
            return Err(JobError::Unavailable(
                "the job tables obop_jobs_* are missing: the migration step jobs/0001 has not run"
                    .into(),
            ));
        }
        Ok(SqliteJobs {
            conn: Mutex::new(conn),
            opts,
        })
    }

    /// `create_schedule` and `declare_schedule`.
    fn put_schedule(&self, schedule: NewSchedule, declare: bool) -> Result<Schedule, JobError> {
        let prep = check_schedule(&schedule)?;
        let now = self.now();
        let (text, zone) = (
            prep.timetable.as_str().to_string(),
            prep.zone.name().to_string(),
        );
        self.write(|tx| {
            match load_schedule(tx, &schedule.id)? {
                None => {
                    let first = first_slot(&prep.timetable, &prep.zone, now, now)?;
                    tx.execute(
                        "INSERT INTO obop_jobs_schedule (id, queue, kind, payload, timetable, zone, \
                           missed, grace_ms, anchor_ms, next_slot_ms, declared, created_ms, updated_ms) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?9, ?9)",
                        params![
                            schedule.id,
                            schedule.queue,
                            schedule.kind,
                            prep.payload_text,
                            text,
                            zone,
                            schedule.missed.as_str(),
                            i(schedule.grace_ms),
                            i(now),
                            i(first),
                            declare,
                        ],
                    )
                    .map_err(unavailable)?;
                }
                Some(_) if !declare => {
                    return Err(JobError::Invalid(format!(
                        "a schedule named {} exists",
                        schedule.id
                    )));
                }
                Some(old) => {
                    let moved = old.timetable != text || old.zone != zone;
                    let (anchor, next) = if moved {
                        (now, first_slot(&prep.timetable, &prep.zone, now, now)?)
                    } else {
                        (old.anchor_ms, old.next_slot_ms)
                    };
                    tx.execute(
                        "UPDATE obop_jobs_schedule SET queue = ?2, kind = ?3, payload = ?4, \
                           timetable = ?5, zone = ?6, missed = ?7, grace_ms = ?8, anchor_ms = ?9, \
                           next_slot_ms = ?10, declared = 1, updated_ms = ?11 WHERE id = ?1",
                        params![
                            schedule.id,
                            schedule.queue,
                            schedule.kind,
                            prep.payload_text,
                            text,
                            zone,
                            schedule.missed.as_str(),
                            i(schedule.grace_ms),
                            i(anchor),
                            i(next),
                            i(now),
                        ],
                    )
                    .map_err(unavailable)?;
                }
            }
            load_schedule(tx, &schedule.id)?
                .ok_or_else(|| JobError::Unavailable("the schedule vanished".into()))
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
        self.write(|tx| enqueue_in(tx, &id, &job, &payload, run_at, now))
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

    fn jobs(
        &self,
        state: Option<State>,
        queue: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Job>, JobError> {
        let limit = check_limit(limit)?;
        if let Some(q) = queue {
            check_name("queue", q)?;
        }
        let state = state.map(State::as_str);
        let sql = format!(
            "SELECT {COLS} FROM obop_jobs_job WHERE (?1 IS NULL OR state = ?1)              AND (?2 IS NULL OR queue = ?2) ORDER BY updated_ms DESC, id LIMIT ?3"
        );
        self.read(|c| {
            let mut st = c.prepare(&sql).map_err(unavailable)?;
            let rows = st
                .query_map(params![state, queue, limit as i64], |r| Ok(job_of(r)))
                .map_err(unavailable)?;
            let mut v = Vec::new();
            for row in rows {
                v.push(row.map_err(unavailable)??);
            }
            Ok(v)
        })
    }

    fn last_done(&self, queue: &str, kind: &str) -> Result<Option<Job>, JobError> {
        check_name("queue", queue)?;
        check_name("kind", kind)?;
        let sql = format!(
            "SELECT {COLS} FROM obop_jobs_job WHERE state = 'done' AND queue = ?1 AND kind = ?2 ORDER BY finished_ms DESC, id DESC LIMIT 1"
        );
        self.read(|c| {
            c.query_row(&sql, params![queue, kind], |r| Ok(job_of(r)))
                .optional()
                .map_err(unavailable)?
                .transpose()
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

    fn create_schedule(&self, schedule: NewSchedule) -> Result<Schedule, JobError> {
        self.put_schedule(schedule, false)
    }

    fn declare_schedule(&self, schedule: NewSchedule) -> Result<Schedule, JobError> {
        self.put_schedule(schedule, true)
    }

    fn schedule(&self, id: &str) -> Result<Option<Schedule>, JobError> {
        self.write(|tx| load_schedule(tx, id))
    }

    fn schedules(&self) -> Result<Vec<Schedule>, JobError> {
        let sql = format!("SELECT {SCHEDULE_COLS} FROM obop_jobs_schedule ORDER BY id");
        self.read(|conn| {
            let mut st = conn.prepare(&sql).map_err(unavailable)?;
            let rows = st
                .query_map([], |r| Ok(schedule_of(r)))
                .map_err(unavailable)?;
            let mut v = Vec::new();
            for row in rows {
                v.push(row.map_err(unavailable)??);
            }
            Ok(v)
        })
    }

    fn pause_schedule(&self, id: &str, by: &str, reason: &str) -> Result<(), JobError> {
        let (by, reason) = (clean_text(by), clean_text(reason));
        let now = self.now();
        let n = self.write(|tx| {
            tx.execute(
                "UPDATE obop_jobs_schedule SET paused = 1, paused_by = ?2, paused_reason = ?3, \
                   paused_ms = ?4, updated_ms = ?4 WHERE id = ?1",
                params![id, by, reason, i(now)],
            )
            .map_err(unavailable)
        })?;
        if n == 1 {
            Ok(())
        } else {
            Err(JobError::NotFound)
        }
    }

    fn resume_schedule(&self, id: &str) -> Result<(), JobError> {
        let now = self.now();
        self.write(|tx| {
            let Some(s) = load_schedule(tx, id)? else {
                return Err(JobError::NotFound);
            };
            if !s.paused {
                return Ok(());
            }
            let (tt, zone) = (Timetable::parse(&s.timetable)?, Zone::get(&s.zone)?);
            // Slots that passed while it was paused are not caught up.
            let next = first_slot(&tt, &zone, s.anchor_ms, now)?;
            tx.execute(
                "UPDATE obop_jobs_schedule SET paused = 0, paused_by = '', paused_reason = '', \
                   next_slot_ms = ?2, updated_ms = ?3 WHERE id = ?1",
                params![id, i(next), i(now)],
            )
            .map_err(unavailable)
            .map(|_| ())
        })
    }

    fn delete_schedule(&self, id: &str) -> Result<(), JobError> {
        let n = self.write(|tx| {
            tx.execute("DELETE FROM obop_jobs_schedule WHERE id = ?1", params![id])
                .map_err(unavailable)
        })?;
        if n == 1 {
            Ok(())
        } else {
            Err(JobError::NotFound)
        }
    }

    fn fire_due(&self, limit: usize) -> Result<Vec<Fire>, JobError> {
        if !(1..=MAX_FIRE_BATCH).contains(&limit) {
            return Err(JobError::Invalid(
                "a scheduler step takes 1 to 1,000 schedules".into(),
            ));
        }
        let now = self.now();
        let sql = format!(
            "SELECT {SCHEDULE_COLS} FROM obop_jobs_schedule \
             WHERE paused = 0 AND next_slot_ms <= ?1 ORDER BY next_slot_ms, id LIMIT ?2"
        );
        self.write(|tx| {
            let due: Vec<Schedule> = {
                let mut st = tx.prepare(&sql).map_err(unavailable)?;
                let rows = st
                    .query_map(params![i(now), limit as i64], |r| Ok(schedule_of(r)))
                    .map_err(unavailable)?;
                let mut v = Vec::new();
                for row in rows {
                    v.push(row.map_err(unavailable)??);
                }
                v
            };
            let mut out = Vec::new();
            for s in due {
                let plan = match plan_fire(&s, now) {
                    Ok(p) => p,
                    Err(why) => {
                        // A schedule that cannot be read must not stop the others.
                        let why = clean_text(&format!("the scheduler paused it: {why}"));
                        tx.execute(
                            "UPDATE obop_jobs_schedule SET paused = 1, paused_by = 'scheduler', \
                               paused_reason = ?2, paused_ms = ?3, updated_ms = ?3 WHERE id = ?1",
                            params![s.id, why, i(now)],
                        )
                        .map_err(unavailable)?;
                        continue;
                    }
                };
                let mut note = plan.note.clone();
                // The fire row is the guard of the slot: whoever inserts it handles the slot.
                let first = tx
                    .execute(
                        "INSERT INTO obop_jobs_schedule_fire \
                           (schedule_id, slot_ms, fired_ms, outcome, job_id, missed, note) \
                         VALUES (?1, ?2, ?3, 'skipped', '', ?4, ?5) \
                         ON CONFLICT (schedule_id, slot_ms) DO NOTHING",
                        params![s.id, i(plan.slot_ms), i(now), plan.missed, note],
                    )
                    .map_err(unavailable)?
                    == 1;
                let mut job_id = String::new();
                let mut outcome = FireOutcome::Skipped;
                if first && plan.enqueue {
                    let mut job = NewJob::new(&s.queue, &s.kind, s.payload.clone())
                        .key(&slot_key(&s.id, plan.slot_ms));
                    job.run_at_ms = Some(now);
                    let payload = check_new(&job)?;
                    let id = uuid::Uuid::now_v7().to_string();
                    let made = enqueue_in(tx, &id, &job, &payload, i(now), now)?;
                    if !made.created {
                        note = clean_text(&add_note(&note, "the job of this slot already existed"));
                    }
                    job_id = made.id;
                    outcome = FireOutcome::Enqueued;
                    tx.execute(
                        "UPDATE obop_jobs_schedule_fire SET outcome = 'enqueued', job_id = ?3, \
                           note = ?4 WHERE schedule_id = ?1 AND slot_ms = ?2",
                        params![s.id, i(plan.slot_ms), job_id, note],
                    )
                    .map_err(unavailable)?;
                }
                tx.execute(
                    "UPDATE obop_jobs_schedule SET next_slot_ms = ?2, last_slot_ms = ?3, \
                       updated_ms = ?4 WHERE id = ?1",
                    params![s.id, i(plan.next_ms.min(NEVER_MS)), i(plan.slot_ms), i(now)],
                )
                .map_err(unavailable)?;
                if first {
                    out.push(Fire {
                        schedule_id: s.id.clone(),
                        slot_ms: plan.slot_ms,
                        fired_ms: now,
                        outcome,
                        job_id,
                        missed: plan.missed,
                        note,
                    });
                }
            }
            Ok(out)
        })
    }

    fn fires(&self, id: &str, limit: usize) -> Result<Vec<Fire>, JobError> {
        let limit = check_limit(limit)?;
        self.read(|conn| {
            let mut st = conn
                .prepare(
                    "SELECT schedule_id, slot_ms, fired_ms, outcome, job_id, missed, note \
                     FROM obop_jobs_schedule_fire WHERE schedule_id = ?1 \
                     ORDER BY slot_ms DESC LIMIT ?2",
                )
                .map_err(unavailable)?;
            let rows = st
                .query_map(params![id, limit as i64], |r| Ok(fire_of(r)))
                .map_err(unavailable)?;
            let mut v = Vec::new();
            for row in rows {
                v.push(row.map_err(unavailable)??);
            }
            Ok(v)
        })
    }
}
