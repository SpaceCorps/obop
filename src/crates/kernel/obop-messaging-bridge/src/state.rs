use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value as J;
use std::path::PathBuf;
#[derive(Clone)]
pub struct Ledger {
    path: PathBuf,
}
impl Ledger {
    pub fn new(path: PathBuf) -> rusqlite::Result<Self> {
        let this = Self { path };
        let c = this.open()?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS deliveries(id TEXT PRIMARY KEY,digest TEXT NOT NULL,state TEXT NOT NULL,retry_at INTEGER NOT NULL DEFAULT 0,attempts INTEGER NOT NULL DEFAULT 1); CREATE TABLE IF NOT EXISTS inbox(id TEXT PRIMARY KEY,digest TEXT NOT NULL,payload TEXT,state TEXT NOT NULL DEFAULT 'pending',attempts INTEGER NOT NULL DEFAULT 0); CREATE TABLE IF NOT EXISTS windows(peer TEXT PRIMARY KEY,last_at INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS config(provider TEXT,account TEXT); CREATE TABLE IF NOT EXISTS handoffs(id TEXT PRIMARY KEY,digest TEXT NOT NULL,state TEXT NOT NULL,target_record TEXT,target_reference TEXT); CREATE TABLE IF NOT EXISTS cursors(peer TEXT PRIMARY KEY,cursor TEXT NOT NULL);")?;
        Ok(this)
    }
    fn open(&self) -> rusqlite::Result<Connection> {
        let c = Connection::open(&self.path)?;
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(c)
    }
    pub fn bind(&self, provider: &str, account: &str) -> rusqlite::Result<()> {
        let mut c = self.open()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior = tx
            .query_row("SELECT provider,account FROM config LIMIT 1", [], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .optional()?;
        match prior {
            Some((p, a)) if p != provider || a != account => {
                return Err(rusqlite::Error::InvalidQuery);
            }
            None => {
                tx.execute(
                    "INSERT INTO config VALUES(?1,?2)",
                    params![provider, account],
                )?;
            }
            _ => {}
        }
        tx.commit()?;
        Ok(())
    }
    pub fn claim(&self, id: &str, digest: &str, now: u64) -> rusqlite::Result<String> {
        let now = sqlite_time(now)?;
        let mut c = self.open()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = tx
            .query_row(
                "SELECT digest,state,retry_at,attempts FROM deliveries WHERE id=?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?;
        let result = match row {
            None => {
                tx.execute(
                    "INSERT INTO deliveries(id,digest,state) VALUES(?1,?2,'sending')",
                    params![id, digest],
                )?;
                "send"
            }
            Some((d, _, _, _)) if d != digest => "conflict",
            Some((_, s, t, a)) if s == "retry" && (1..6).contains(&a) && t >= 0 && t <= now => {
                tx.execute(
                    "UPDATE deliveries SET state='sending',attempts=attempts+1 WHERE id=?1",
                    [id],
                )?;
                "send"
            }
            Some((_, s, _, a)) if s == "retry" && a >= 6 => "failed",
            Some((_, s, _, _)) if s == "sending" => "review",
            Some((_, s, _, _)) => {
                tx.commit()?;
                return Ok(s);
            }
        };
        tx.commit()?;
        Ok(result.into())
    }
    pub fn finish(&self, id: &str, state: &str, retry_at: u64) -> rusqlite::Result<()> {
        self.open()?.execute(
            "UPDATE deliveries SET state=?1,retry_at=?2 WHERE id=?3 AND state='sending'",
            params![state, sqlite_time(retry_at)?, id],
        )?;
        Ok(())
    }
    pub fn insert(&self, id: &str, digest: &str, record: &J) -> rusqlite::Result<bool> {
        let mut c = self.open()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = tx
            .query_row("SELECT digest FROM inbox WHERE id=?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?;
        if let Some(d) = row {
            return Ok(d == digest);
        }
        let count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM inbox WHERE state != 'complete'",
            [],
            |r| r.get(0),
        )?;
        if count >= 5000 {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO inbox(id,digest,payload) VALUES(?1,?2,?3)",
            params![id, digest, record.to_string()],
        )?;
        tx.commit()?;
        Ok(true)
    }
    pub fn next(&self) -> rusqlite::Result<Option<(String, String)>> {
        self.open()?
            .query_row(
                "SELECT id,payload FROM inbox WHERE state='pending' ORDER BY rowid LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
    }
    pub fn inbox_finish(&self, id: &str, result: &str) -> rusqlite::Result<()> {
        self.open()?.execute("UPDATE inbox SET state=CASE WHEN ?1='accepted' THEN 'complete' WHEN ?1='review' OR attempts>=8 THEN 'review' ELSE 'pending' END,payload=CASE WHEN ?1='accepted' THEN NULL ELSE payload END,attempts=attempts+1 WHERE id=?2 AND state='pending'",params![result,id])?;
        Ok(())
    }
    pub fn window(&self, peer: &str, at: u64, clock: u64) -> rusqlite::Result<()> {
        if at <= clock && clock - at < 86400 {
            self.open()?.execute("INSERT INTO windows VALUES(?1,?2) ON CONFLICT(peer) DO UPDATE SET last_at=max(last_at,excluded.last_at)",params![peer,sqlite_time(at)?])?;
        }
        Ok(())
    }
    pub fn reply(&self, peer: &str, clock: u64) -> rusqlite::Result<bool> {
        let clock = sqlite_time(clock)?;
        Ok(self
            .open()?
            .query_row("SELECT last_at FROM windows WHERE peer=?1", [peer], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?
            .is_some_and(|at| at >= 0 && at <= clock && clock - at < 86400))
    }
    pub fn cursor(&self, peer: &str, initial: &str) -> rusqlite::Result<String> {
        Ok(self
            .open()?
            .query_row("SELECT cursor FROM cursors WHERE peer=?1", [peer], |r| {
                r.get(0)
            })
            .optional()?
            .unwrap_or_else(|| initial.to_string()))
    }
    pub fn save_cursor(&self, peer: &str, id: &str) -> rusqlite::Result<()> {
        self.open()?.execute("INSERT INTO cursors VALUES(?1,?2) ON CONFLICT(peer) DO UPDATE SET cursor=excluded.cursor",params![peer,id])?;
        Ok(())
    }
    pub fn claim_handoff(
        &self,
        id: &str,
        digest: &str,
    ) -> rusqlite::Result<(String, String, String)> {
        let mut c = self.open()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = tx
            .query_row(
                "SELECT digest,state,target_record,target_reference FROM handoffs WHERE id=?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                        r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    ))
                },
            )
            .optional()?;
        let result = match row {
            None => {
                tx.execute(
                    "INSERT INTO handoffs(id,digest,state) VALUES(?1,?2,'creating')",
                    params![id, digest],
                )?;
                ("create".into(), String::new(), String::new())
            }
            Some((got, _, _, _)) if got != digest => {
                ("conflict".into(), String::new(), String::new())
            }
            Some((_, state, _, _)) if state == "creating" => {
                ("review".into(), String::new(), String::new())
            }
            Some((_, state, record, reference)) => (state, record, reference),
        };
        tx.commit()?;
        Ok(result)
    }
    pub fn finish_handoff(
        &self,
        id: &str,
        state: &str,
        record: &str,
        reference: &str,
    ) -> rusqlite::Result<()> {
        self.open()?.execute("UPDATE handoffs SET state=?1,target_record=?2,target_reference=?3 WHERE id=?4 AND state='creating'",params![state,record,reference,id])?;
        Ok(())
    }
}

// SQLite INTEGER is signed. Reject times outside that domain rather than truncating.
fn sqlite_time(t: u64) -> rusqlite::Result<i64> {
    i64::try_from(t).map_err(|_| rusqlite::Error::InvalidQuery)
}
