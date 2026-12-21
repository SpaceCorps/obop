//! The SQLite backend: local development and solo use (D44). Several processes may share one
//! file (WAL mode, a busy timeout); cross-process locks are file locks next to the database.

use super::*;
use crate::history::{self, Backfilled, ChangePage, ChangeQuery, HistoryQuery, HistoryStats};
use crate::sysfields::{self, ChangeRow, Clock};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

pub(crate) struct Sqlite {
    conn: Mutex<Connection>,
    /// The database file; `None` for an in-memory database.
    path: Option<String>,
    locks: Arc<LocalLocks>,
    /// The instants of the stamps (D75): the host clock, made to only grow.
    clock: Clock,
    /// The typed models (D104): their records are documents here, under the same contract.
    typed: crate::typed::Registry,
}

const SCHEMA: &str = "PRAGMA journal_mode = WAL;
     PRAGMA foreign_keys = ON;
     CREATE TABLE IF NOT EXISTS obop_record (
         seq   INTEGER PRIMARY KEY AUTOINCREMENT,
         model TEXT NOT NULL,
         id    TEXT NOT NULL,
         data  TEXT NOT NULL CHECK (json_valid(data)),
         UNIQUE (model, id)
     );
     CREATE TABLE IF NOT EXISTS obop_counter (
         key        TEXT PRIMARY KEY,
         n          INTEGER NOT NULL,
         expires_ms INTEGER NOT NULL
     );
     CREATE TABLE IF NOT EXISTS obop_kv (
         key        TEXT PRIMARY KEY,
         value      TEXT NOT NULL,
         expires_ms INTEGER NOT NULL
     );
     CREATE INDEX IF NOT EXISTS obop_kv_expiry ON obop_kv (expires_ms);";

/// The change history (D75). It is created by the first write that needs it, not when the file is
/// opened, so that a database from before the history opens as it always did (a read-only copy
/// can be opened, inspected and backed up), and a database nothing tracks never gets the table.
const HISTORY_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS obop_record_change (
         seq        INTEGER PRIMARY KEY AUTOINCREMENT,
         at         TEXT NOT NULL,
         model      TEXT NOT NULL,
         record_id  TEXT NOT NULL,
         op         TEXT NOT NULL CHECK (op IN ('create','update','delete','transition','erase','import')),
         actor      TEXT NOT NULL,
         via        TEXT NOT NULL CHECK (json_valid(via)),
         row_version INTEGER NOT NULL,
         changed    TEXT NOT NULL CHECK (json_valid(changed)),
         sealed     INTEGER NOT NULL DEFAULT 0,
         batch_id   TEXT,
         run_id     TEXT,
         txid       INTEGER NOT NULL DEFAULT 0
     );
     CREATE INDEX IF NOT EXISTS obop_record_change_rec
         ON obop_record_change (model, record_id, seq DESC);";

/// Whether the history table exists. A database where it does not has never recorded a change.
fn has_history(conn: &Connection) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master
                         WHERE type = 'table' AND name = 'obop_record_change')",
        (),
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n != 0)
    .map_err(e)
}

/// Create the history table if it is not there (inside the transaction of the write that needs it).
fn ensure_history(conn: &Connection) -> Result<()> {
    conn.execute_batch(HISTORY_SCHEMA).map_err(e)
}

/// The records that have no usable `row_version`: what the backfill stamps. The same rule as
/// `sysfields::row_version` (an integer of at least 1 that fits in an i64): `json_type` says
/// `integer` for a number above `i64::MAX` too, while `json_extract` gives it as a real, so the
/// type of the extracted value is asked (K24).
const UNSTAMPED: &str = "(typeof(json_extract(data, '$.row_version')) IS NOT 'integer'
                          OR json_extract(data, '$.row_version') < 1)";

/// The columns of an entry of the change history, in the order [`read_change`] reads them.
const CHANGE_COLUMNS: &str = "seq, at, model, record_id, op, actor, via, row_version, changed, sealed, batch_id, run_id, txid";

/// One entry from a row selected with [`CHANGE_COLUMNS`].
fn read_change(r: &rusqlite::Row<'_>) -> Result<ChangeRow> {
    Ok(ChangeRow {
        seq: r.get(0).map_err(e)?,
        at: r.get(1).map_err(e)?,
        model: r.get(2).map_err(e)?,
        record_id: r.get(3).map_err(e)?,
        op: r.get(4).map_err(e)?,
        actor: r.get(5).map_err(e)?,
        via: parse(&r.get::<_, String>(6).map_err(e)?)?,
        row_version: r.get(7).map_err(e)?,
        changed: parse(&r.get::<_, String>(8).map_err(e)?)?,
        sealed: r.get::<_, i64>(9).map_err(e)? != 0,
        batch_id: r.get(10).map_err(e)?,
        run_id: r.get(11).map_err(e)?,
        txid: r.get(12).map_err(e)?,
    })
}

/// Append `row` with its number if it has one (a restore), else the next one.
fn insert_change(tx: &rusqlite::Connection, row: &ChangeRow) -> Result<()> {
    let seq = (row.seq > 0).then_some(row.seq);
    tx.execute(
        "INSERT INTO obop_record_change
             (seq, at, model, record_id, op, actor, via, row_version, changed, sealed,
              batch_id, run_id, txid)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        rusqlite::params![
            seq,
            row.at,
            row.model,
            row.record_id,
            row.op,
            row.actor,
            J::Object(row.via.clone()).to_string(),
            row.row_version,
            J::Object(row.changed.clone()).to_string(),
            row.sealed,
            row.batch_id,
            row.run_id,
            row.txid,
        ],
    )
    .map(|_| ())
    .map_err(e)
}

fn e(err: rusqlite::Error) -> String {
    err.to_string()
}

/// The columns of the unique index of a D57 rule, one per field, in the order of `fields`: the
/// first is the field the rule is about (the empty text is no value), the others its scope (a
/// missing field and the empty text are the same). The one place both the index and the lookup
/// that must use it take them from, so they cannot drift.
fn unique_columns(fields: &[&str]) -> Result<Vec<String>> {
    if fields.is_empty() {
        return Err("a unique rule needs at least one field".to_string());
    }
    fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let f = ident(f)?;
            Ok(if i == 0 {
                format!("NULLIF(json_extract(data, '$.{f}'), '')")
            } else {
                format!("COALESCE(json_extract(data, '$.{f}'), '')")
            })
        })
        .collect()
}

/// The statement that makes the unique index of `fields` on `model`. Its text is what deployed
/// databases were given by every version since D57.
pub(crate) fn unique_index_sql(name: &str, model: &str, fields: &[&str]) -> Result<String> {
    let model = ident(model)?;
    Ok(format!(
        "CREATE UNIQUE INDEX IF NOT EXISTS {name} ON obop_record ({}) WHERE model = '{model}'",
        unique_columns(fields)?.join(", ")
    ))
}

/// The statement of [`Backend::find_unique`]: the same columns, each compared with a bound value,
/// and the same `model = '...'` as the partial index, so SQLite can use the index. The model is a
/// validated literal, never a parameter: a literal is the predicate of the index whatever the
/// version of SQLite and however it treats a parameter, so the plan never depends on that.
pub(crate) fn unique_lookup_sql(model: &str, fields: &[&str]) -> Result<String> {
    let model = ident(model)?;
    let tests: Vec<String> = unique_columns(fields)?
        .iter()
        .enumerate()
        .map(|(i, column)| format!("{column} = ?{}", i + 1))
        .collect();
    Ok(format!(
        "SELECT id, data FROM obop_record WHERE model = '{model}' AND {} ORDER BY seq",
        tests.join(" AND ")
    ))
}

/// The values of a lookup as SQLite compares them with `json_extract`: text for a string, an
/// integer for an integer and for a boolean (`json_extract` gives 1 and 0 for them); `None` for
/// anything else, and for an empty first value, which the index treats as no value at all.
fn unique_binds(values: &[J]) -> Option<Vec<rusqlite::types::Value>> {
    use rusqlite::types::Value as Sql;
    if matches!(values.first(), Some(J::String(s)) if s.is_empty()) {
        return None;
    }
    values
        .iter()
        .map(|v| match v {
            J::String(s) => Some(Sql::Text(s.clone())),
            J::Number(n) => n.as_i64().map(Sql::Integer),
            J::Bool(b) => Some(Sql::Integer(i64::from(*b))),
            _ => None,
        })
        .collect()
}

impl Sqlite {
    pub(crate) fn open(path: &str) -> Result<Self> {
        Self::open_with_clock(path, Clock::system())
    }

    pub(crate) fn open_with_clock(path: &str, clock: Clock) -> Result<Self> {
        let memory = path == ":memory:" || path.is_empty();
        let conn = if memory {
            Connection::open_in_memory()
        } else {
            Connection::open(path)
        }
        .map_err(e)?;
        conn.busy_timeout(std::time::Duration::from_secs(30))
            .map_err(e)?;
        // Two processes opening a fresh file at once may both try to switch the journal mode or
        // create tables; the busy timeout covers the wait, and a retry covers the rare race.
        let mut last = Ok(());
        for _ in 0..5 {
            last = conn.execute_batch(SCHEMA).map_err(e);
            if last.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        last?;
        Ok(Self {
            conn: Mutex::new(conn),
            path: (!memory).then(|| path.to_string()),
            locks: Arc::default(),
            clock,
            typed: crate::typed::Registry::default(),
        })
    }
}

#[cfg(test)]
impl Sqlite {
    /// Run `f` on the connection (for a test that asks SQLite itself, such as a query plan).
    pub(crate) fn with_conn<T>(&self, f: impl FnOnce(&Connection) -> T) -> T {
        f(&self.conn.lock().unwrap())
    }
}

struct FileGuard {
    file: std::fs::File,
    _local: LocalGuard,
}

impl Drop for FileGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn expiry(ttl_ms: Option<u64>) -> i64 {
    ttl_ms.map_or(0, |t| (now_ms() + t.max(1)) as i64)
}

impl Backend for Sqlite {
    fn insert(&self, model: &str, id: &str, fields: &Fields) -> Result<()> {
        let data = J::Object(fields.clone()).to_string();
        self.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO obop_record (model, id, data) VALUES (?1, ?2, ?3)",
                (model, id, data),
            )
            .map(|_| ())
            .map_err(e)
    }
    fn get(&self, model: &str, id: &str) -> Result<Option<Fields>> {
        let id = self.typed.id(model, id);
        let id = id.as_str();
        let g = self.conn.lock().unwrap();
        let mut st = g
            .prepare("SELECT data FROM obop_record WHERE model = ?1 AND id = ?2")
            .map_err(e)?;
        let mut rows = st.query((model, id)).map_err(e)?;
        match rows.next().map_err(e)? {
            Some(r) => Ok(Some(parse(&r.get::<_, String>(0).map_err(e)?)?)),
            None => Ok(None),
        }
    }
    fn list(&self, model: &str) -> Result<Vec<(String, Fields)>> {
        let g = self.conn.lock().unwrap();
        let mut st = g
            .prepare("SELECT id, data FROM obop_record WHERE model = ?1 ORDER BY seq")
            .map_err(e)?;
        let rows = st
            .query_map((model,), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(e)?;
        rows.map(|r| {
            let (id, data) = r.map_err(e)?;
            Ok((id, parse(&data)?))
        })
        .collect()
    }
    fn update(&self, model: &str, id: &str, patch: &Fields) -> Result<bool> {
        let id = self.typed.id(model, id);
        let id = id.as_str();
        let mut g = self.conn.lock().unwrap();
        let tx = g
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(e)?;
        let current: Option<String> = tx
            .query_row(
                "SELECT data FROM obop_record WHERE model = ?1 AND id = ?2",
                (model, id),
                |r| r.get(0),
            )
            .optional()
            .map_err(e)?;
        let Some(current) = current else {
            return Ok(false);
        };
        let data = J::Object(merged(parse(&current)?, patch)).to_string();
        tx.execute(
            "UPDATE obop_record SET data = ?3 WHERE model = ?1 AND id = ?2",
            (model, id, data),
        )
        .map_err(e)?;
        tx.commit().map_err(e)?;
        Ok(true)
    }
    fn count(&self, model: &str) -> Result<usize> {
        self.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM obop_record WHERE model = ?1",
                (model,),
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as usize)
            .map_err(e)
    }
    fn delete(&self, model: &str, id: &str) -> Result<bool> {
        let id = self.typed.id(model, id);
        let id = id.as_str();
        self.conn
            .lock()
            .unwrap()
            .execute(
                "DELETE FROM obop_record WHERE model = ?1 AND id = ?2",
                (model, id),
            )
            .map(|n| n > 0)
            .map_err(e)
    }
    fn insert_many(&self, rows: &[(String, String, Fields)]) -> Result<()> {
        let mut g = self.conn.lock().unwrap();
        let tx = g
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(e)?;
        for (model, id, fields) in rows {
            tx.execute(
                "INSERT INTO obop_record (model, id, data) VALUES (?1, ?2, ?3)",
                (model, id, J::Object(fields.clone()).to_string()),
            )
            .map_err(e)?;
        }
        tx.commit().map_err(e)
    }
    fn scan(
        &self,
        model: &str,
        visit: &mut dyn FnMut(&str, &Fields) -> Result<bool>,
    ) -> Result<()> {
        let g = self.conn.lock().unwrap();
        let mut st = g
            .prepare("SELECT id, data FROM obop_record WHERE model = ?1 ORDER BY seq")
            .map_err(|e| e.to_string())?;
        let mut rows = st.query((model,)).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let id: String = r.get(0).map_err(|e| e.to_string())?;
            let data: String = r.get(1).map_err(|e| e.to_string())?;
            if !visit(&id, &parse(&data)?)? {
                break;
            }
        }
        Ok(())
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
        struct S<'a>(
            &'a rusqlite::Transaction<'a>,
            &'a Clock,
            &'a crate::typed::Registry,
        );
        impl TxView for S<'_> {
            fn typed(&self, model: &str) -> Option<Arc<crate::typed::TypedSpec>> {
                self.2.get(model)
            }
            fn tx_get(&mut self, model: &str, id: &str) -> Result<Option<Fields>> {
                let text: Option<String> = self
                    .0
                    .query_row(
                        "SELECT data FROM obop_record WHERE model = ?1 AND id = ?2",
                        (model, id),
                        |r| r.get(0),
                    )
                    .map(Some)
                    .or_else(|e| {
                        if e == rusqlite::Error::QueryReturnedNoRows {
                            Ok(None)
                        } else {
                            Err(e)
                        }
                    })
                    .map_err(|e| e.to_string())?;
                text.map(|t| parse(&t)).transpose()
            }
            fn tx_insert(&mut self, model: &str, id: &str, fields: &Fields) -> Result<()> {
                self.0
                    .execute(
                        "INSERT INTO obop_record (model, id, data) VALUES (?1, ?2, ?3)",
                        (model, id, J::Object(fields.clone()).to_string()),
                    )
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
            fn tx_put(&mut self, model: &str, id: &str, fields: &Fields) -> Result<()> {
                self.0
                    .execute(
                        "UPDATE obop_record SET data = ?3 WHERE model = ?1 AND id = ?2",
                        (model, id, J::Object(fields.clone()).to_string()),
                    )
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
            fn tx_delete(&mut self, model: &str, id: &str) -> Result<()> {
                self.0
                    .execute(
                        "DELETE FROM obop_record WHERE model = ?1 AND id = ?2",
                        (model, id),
                    )
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
            fn tx_now(&mut self) -> Result<i64> {
                Ok(self.1.tick())
            }
            fn tx_history(&mut self, rows: &[ChangeRow]) -> Result<()> {
                ensure_history(self.0)?;
                for r in rows {
                    insert_change(
                        self.0,
                        &ChangeRow {
                            seq: 0,
                            txid: 0,
                            ..r.clone()
                        },
                    )?;
                }
                Ok(())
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
                ensure_history(self.0)?;
                let stored: Vec<(i64, String)> = {
                    let mut st = self
                        .0
                        .prepare(
                            "SELECT seq, changed FROM obop_record_change
                             WHERE model = ?1 AND record_id = ?2 AND op <> 'erase' ORDER BY seq",
                        )
                        .map_err(e)?;
                    let it = st
                        .query_map((model, id), |r| Ok((r.get(0)?, r.get(1)?)))
                        .map_err(e)?;
                    it.collect::<std::result::Result<_, _>>().map_err(e)?
                };
                let mut erased: std::collections::BTreeSet<String> = Default::default();
                let mut entries = 0usize;
                for (seq, text) in stored {
                    if let Some((changed, names)) = sysfields::scrub_changed(&parse(&text)?, keep) {
                        self.0
                            .execute(
                                "UPDATE obop_record_change SET changed = ?2, sealed = 0
                                 WHERE seq = ?1",
                                (seq, J::Object(changed).to_string()),
                            )
                            .map_err(e)?;
                        entries += 1;
                        erased.extend(names);
                    }
                }
                insert_change(
                    self.0,
                    &ChangeRow {
                        seq: 0,
                        at: sysfields::fmt_micros(at),
                        model: model.to_string(),
                        record_id: id.to_string(),
                        op: "erase".to_string(),
                        actor: actor.to_string(),
                        via: via.clone(),
                        row_version,
                        changed: sysfields::erase_changed(erased, entries),
                        sealed: false,
                        batch_id: None,
                        run_id: None,
                        txid: 0,
                    },
                )?;
                Ok(entries as u64)
            }
        }
        let mut g = self.conn.lock().unwrap();
        let tx = g
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| ApplyError::Storage(e.to_string()))?;
        let r = run_ops(&mut S(&tx, &self.clock, &self.typed), ops, ctx, tracking);
        match r {
            Ok(()) => tx.commit().map_err(|e| ApplyError::Storage(e.to_string())),
            Err(e) => {
                let _ = tx.rollback();
                Err(e)
            }
        }
    }
    fn find(&self, model: &str, field: &str, value: &J) -> Result<Vec<(String, Fields)>> {
        use rusqlite::types::Value as SqlValue;
        let bound = match value {
            J::String(s) => SqlValue::Text(s.clone()),
            J::Number(n) if n.is_i64() => SqlValue::Integer(n.as_i64().unwrap_or(0)),
            J::Bool(b) => SqlValue::Integer(i64::from(*b)),
            _ => {
                return Ok(self
                    .list(model)?
                    .into_iter()
                    .filter(|(_, f)| f.get(field) == Some(value))
                    .collect());
            }
        };
        let g = self.conn.lock().unwrap();
        let mut st = g
            .prepare(
                "SELECT id, data FROM obop_record WHERE model = ?1 \
                 AND json_extract(data, '$.' || ?2) = ?3 ORDER BY seq",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map(rusqlite::params![model, field, bound], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        // A JSON string "5" and a JSON number 5 are different values; SQLite compares by type
        // affinity here, so keep only exact matches.
        let mut out = Vec::new();
        for r in rows {
            let (id, data) = r.map_err(|e| e.to_string())?;
            let f = parse(&data)?;
            if f.get(field) == Some(value) {
                out.push((id, f));
            }
        }
        Ok(out)
    }
    fn find_unique(
        &self,
        model: &str,
        fields: &[&str],
        values: &[J],
    ) -> Result<Vec<(String, Fields)>> {
        unique_head(fields, values)?;
        // A value SQLite cannot compare exactly (a fraction, a list, an object, an empty first
        // value) or a name the index cannot carry goes the way of the default, the same answer.
        let keyed = match (unique_lookup_sql(model, fields), unique_binds(values)) {
            (Ok(sql), Some(binds)) => Some((sql, binds)),
            _ => None,
        };
        let Some((sql, binds)) = keyed else {
            #[cfg(any(test, feature = "test-support"))]
            crate::testing::note_fallback();
            let (field, value) = unique_head(fields, values)?;
            return Ok(self
                .find(model, field, value)?
                .into_iter()
                .filter(|(_, rec)| unique_matches(rec, fields, values))
                .collect());
        };
        let g = self.conn.lock().unwrap();
        let mut st = g.prepare_cached(&sql).map_err(e)?;
        #[cfg(any(test, feature = "test-support"))]
        st.reset_status(rusqlite::StatementStatus::VmStep);
        let rows = st
            .query_map(rusqlite::params_from_iter(binds), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(e)?;
        // SQLite compares a bound integer with a stored integer, real or boolean (`1` is `true`,
        // `5.0` is `5`) and a bound text with a stored text; the candidates are then held to the
        // exact rule of `unique_matches`.
        let mut out = Vec::new();
        for r in rows {
            let (id, data) = r.map_err(e)?;
            let rec = parse(&data)?;
            if unique_matches(&rec, fields, values) {
                out.push((id, rec));
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        crate::testing::note_keyed(&sql, st.get_status(rusqlite::StatementStatus::VmStep));
        Ok(out)
    }
    fn ensure_unique(&self, name: &str, model: &str, fields: &[&str]) -> Result<()> {
        let sql = unique_index_sql(ident(name)?, model, fields)?;
        self.conn
            .lock()
            .unwrap()
            .execute_batch(&sql)
            .map_err(|e| e.to_string())
    }
    fn unique_indexes(&self) -> Result<Vec<String>> {
        let g = self.conn.lock().unwrap();
        let mut st = g
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'obop_record' \
                 AND name LIKE 'obop\\_uq\\_%' ESCAPE '\\' ORDER BY name",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
    fn drop_unique_index(&self, name: &str) -> Result<()> {
        let name = crate::unique_index_ident(name)?;
        self.conn
            .lock()
            .unwrap()
            .execute_batch(&format!("DROP INDEX IF EXISTS {name}"))
            .map_err(|e| e.to_string())
    }
    fn layout_set(&self, spec: &crate::typed::TypedSpec, _module: &str) -> Result<()> {
        self.typed.set(spec.clone());
        Ok(())
    }
    fn next_key(&self, model: &str) -> Result<Option<String>> {
        if self.typed.get(model).is_none() {
            return Ok(None);
        }
        // The largest integer key stored, read as a number by the database: a draw does not read
        // and parse every document of the model (a bulk create draws once per row). A key that is
        // not an integer in its plain form (`7`, not `07`) is no key of an integer-keyed model.
        let top: Option<i64> = self
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT max(CAST(id AS INTEGER)) FROM obop_record WHERE model = ?1                  AND CAST(CAST(id AS INTEGER) AS TEXT) = id",
                (model,),
                |r| r.get(0),
            )
            .map_err(|x| x.to_string())?;
        let ids: Vec<String> = top.map(|n| n.to_string()).into_iter().collect();
        // The counter of a drawn key is kept in the file, so a restart never hands out a number
        // again, as a PostgreSQL sequence does not (D104, Q175). `obop_counter` never expires a
        // row whose `expires_ms` is 0.
        let key = format!("obop.typed_seq:{model}");
        let kept: Option<i64> = self
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT n FROM obop_counter WHERE key = ?1", (&key,), |r| {
                r.get(0)
            })
            .optional()
            .map_err(|x| x.to_string())?;
        if let Some(n) = kept {
            self.typed.seed(model, n);
        }
        let id = self.typed.draw(model, ids.iter().map(String::as_str));
        if let Some(n) = id.as_deref().and_then(|i| i.parse::<i64>().ok()) {
            self.conn
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO obop_counter (key, n, expires_ms) VALUES (?1, ?2, 0)                      ON CONFLICT (key) DO UPDATE SET n = max(obop_counter.n, excluded.n)",
                    (&key, n),
                )
                .map_err(|x| x.to_string())?;
        }
        Ok(id)
    }
    fn kind(&self) -> &'static str {
        "sqlite"
    }
    /// The clock the stamps take (D75), ticked: later than every stamp already taken, earlier
    /// than every later one (D78 Decision 9).
    fn clock_micros(&self) -> Result<i64> {
        Ok(self.clock.tick())
    }

    fn lock(&self, key: &str) -> Result<LockGuard> {
        let local = self.locks.take(key)?;
        let Some(path) = &self.path else {
            return Ok(Box::new(local));
        };
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(format!("{path}.lock-{}", lock_file_part(key)))
            .map_err(|x| format!("cannot open the lock file: {x}"))?;
        let deadline = std::time::Instant::now() + crate::lock_wait(key)?;
        loop {
            match file.try_lock() {
                Ok(()) => {
                    return Ok(Box::new(FileGuard {
                        file,
                        _local: local,
                    }));
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    if std::time::Instant::now() >= deadline {
                        return Err(format!("timed out waiting for lock {key}"));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(std::fs::TryLockError::Error(x)) => {
                    return Err(format!("cannot lock {key}: {x}"));
                }
            }
        }
    }

    fn counter_add(&self, key: &str, ttl_ms: u64, extend: bool) -> Result<u64> {
        let now = now_ms() as i64;
        let exp = if ttl_ms == 0 { 0 } else { now + ttl_ms as i64 };
        self.conn
            .lock()
            .unwrap()
            .query_row(
                "INSERT INTO obop_counter (key, n, expires_ms) VALUES (?1, 1, ?2)
                 ON CONFLICT (key) DO UPDATE SET
                     n = CASE WHEN obop_counter.expires_ms <> 0 AND obop_counter.expires_ms <= ?3
                              THEN 1 ELSE obop_counter.n + 1 END,
                     expires_ms = CASE
                         WHEN obop_counter.expires_ms <> 0 AND obop_counter.expires_ms <= ?3
                              THEN excluded.expires_ms
                         WHEN ?4 THEN excluded.expires_ms
                         ELSE obop_counter.expires_ms END
                 RETURNING n",
                (key, exp, now, extend),
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as u64)
            .map_err(e)
    }
    fn counter_get(&self, key: &str) -> Result<u64> {
        let now = now_ms() as i64;
        self.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT n FROM obop_counter WHERE key = ?1 AND (expires_ms = 0 OR expires_ms > ?2)",
                (key, now),
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map(|n| n.unwrap_or(0) as u64)
            .map_err(e)
    }
    fn counter_ttl_ms(&self, key: &str) -> Result<Option<u64>> {
        let now = now_ms() as i64;
        self.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT expires_ms FROM obop_counter WHERE key = ?1 AND expires_ms > ?2",
                (key, now),
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map(|x| x.map(|x| (x - now) as u64))
            .map_err(e)
    }
    fn counter_reset(&self, key: &str) -> Result<()> {
        self.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM obop_counter WHERE key = ?1", (key,))
            .map(|_| ())
            .map_err(e)
    }

    fn kv_put(&self, key: &str, value: &str, ttl_ms: Option<u64>) -> Result<()> {
        self.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO obop_kv (key, value, expires_ms) VALUES (?1, ?2, ?3)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value,
                                                 expires_ms = excluded.expires_ms",
                (key, value, expiry(ttl_ms)),
            )
            .map(|_| ())
            .map_err(e)
    }
    fn kv_put_new(&self, key: &str, value: &str, ttl_ms: Option<u64>) -> Result<bool> {
        let now = now_ms() as i64;
        self.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO obop_kv (key, value, expires_ms) VALUES (?1, ?2, ?3)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value,
                                                 expires_ms = excluded.expires_ms
                 WHERE obop_kv.expires_ms <> 0 AND obop_kv.expires_ms <= ?4",
                (key, value, expiry(ttl_ms), now),
            )
            .map(|n| n > 0)
            .map_err(e)
    }
    fn kv_get(&self, key: &str) -> Result<Option<String>> {
        let now = now_ms() as i64;
        self.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT value FROM obop_kv WHERE key = ?1 AND (expires_ms = 0 OR expires_ms > ?2)",
                (key, now),
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(e)
    }
    fn kv_delete(&self, key: &str) -> Result<bool> {
        self.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM obop_kv WHERE key = ?1", (key,))
            .map(|n| n > 0)
            .map_err(e)
    }
    fn kv_scan(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        let now = now_ms() as i64;
        let g = self.conn.lock().unwrap();
        let mut st = g
            .prepare(
                "SELECT key, value FROM obop_kv
                 WHERE substr(key, 1, length(?1)) = ?1 AND (expires_ms = 0 OR expires_ms > ?2)
                 ORDER BY key",
            )
            .map_err(e)?;
        let rows = st
            .query_map((prefix, now), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(e)?;
        rows.map(|r| r.map_err(e)).collect()
    }
    fn purge_expired(&self) -> Result<usize> {
        let now = now_ms() as i64;
        let g = self.conn.lock().unwrap();
        let a = g
            .execute(
                "DELETE FROM obop_kv WHERE expires_ms <> 0 AND expires_ms <= ?1",
                (now,),
            )
            .map_err(e)?;
        let b = g
            .execute(
                "DELETE FROM obop_counter WHERE expires_ms <> 0 AND expires_ms <= ?1",
                (now,),
            )
            .map_err(e)?;
        Ok(a + b)
    }

    fn export(&self, batch: usize, sink: &mut RowSink<'_>) -> Result<()> {
        // A file database is read on a connection of its own, inside one read transaction (WAL
        // gives it a stable snapshot) so writers are not held up; an in-memory one uses the
        // shared connection.
        match &self.path {
            Some(p) => {
                let mut own = Connection::open(p).map_err(e)?;
                own.busy_timeout(std::time::Duration::from_secs(30))
                    .map_err(e)?;
                export_from(&mut own, batch, sink)
            }
            None => export_from(&mut self.conn.lock().unwrap(), batch, sink),
        }
    }
    fn import(
        &self,
        wipe: bool,
        next: &mut dyn FnMut() -> Result<Option<Vec<Row>>>,
    ) -> Result<usize> {
        let mut g = self.conn.lock().unwrap();
        let tx = g
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(e)?;
        if wipe {
            for t in ["obop_record", "obop_kv", "obop_counter"] {
                tx.execute(&format!("DELETE FROM {t}"), ()).map_err(e)?;
            }
            if has_history(&tx)? {
                tx.execute("DELETE FROM obop_record_change", ())
                    .map_err(e)?;
            }
        }
        let mut n = 0;
        let mut history_ready = false;
        while let Some(batch) = next()? {
            for (model, id, fields) in batch {
                if sysfields::is_entry_row(&model, &fields) {
                    // An entry of the change history: the id is its number, kept. (A row of that
                    // model without the marker is an ordinary record and is inserted below.)
                    let seq = id
                        .parse::<i64>()
                        .ok()
                        .filter(|s| *s >= 1)
                        .ok_or_else(|| format!("record_change {id}: the id is not a number"))?;
                    let row = ChangeRow::from_fields(seq, &fields)?;
                    if !history_ready {
                        ensure_history(&tx)?;
                        history_ready = true;
                    }
                    insert_change(&tx, &row).map_err(|x| format!("record_change {seq}: {x}"))?;
                    n += 1;
                    continue;
                }
                tx.execute(
                    "INSERT INTO obop_record (model, id, data) VALUES (?1, ?2, ?3)",
                    (&model, &id, J::Object(fields).to_string()),
                )
                .map_err(e)?;
                n += 1;
            }
        }
        tx.commit().map_err(e)?;
        Ok(n)
    }

    fn swap_fields(&self, swaps: &[Swap]) -> Result<usize> {
        let mut g = self.conn.lock().unwrap();
        let tx = g
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(e)?;
        let mut n = 0;
        for s in swaps {
            let current: Option<String> = tx
                .query_row(
                    "SELECT data FROM obop_record WHERE model = ?1 AND id = ?2",
                    (&s.model, &s.id),
                    |r| r.get(0),
                )
                .optional()
                .map_err(e)?;
            let Some(current) = current else { continue };
            let mut f = parse(&current)?;
            if f.get(&s.field).and_then(J::as_str) != Some(s.old.as_str()) {
                continue;
            }
            f.insert(s.field.clone(), J::from(s.new.clone()));
            tx.execute(
                "UPDATE obop_record SET data = ?3 WHERE model = ?1 AND id = ?2",
                (&s.model, &s.id, J::Object(f).to_string()),
            )
            .map_err(e)?;
            n += 1;
        }
        tx.commit().map_err(e)?;
        Ok(n)
    }
    fn kv_swap(&self, key: &str, old: &str, new: &str) -> Result<bool> {
        let now = now_ms() as i64;
        self.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE obop_kv SET value = ?3
                 WHERE key = ?1 AND value = ?2 AND (expires_ms = 0 OR expires_ms > ?4)",
                (key, old, new, now),
            )
            .map(|n| n > 0)
            .map_err(e)
    }
    fn total(&self) -> Result<usize> {
        let g = self.conn.lock().unwrap();
        let count = |table: &str| -> Result<usize> {
            g.query_row(&format!("SELECT COUNT(*) FROM {table}"), (), |r| {
                r.get::<_, i64>(0)
            })
            .map(|n| n as usize)
            .map_err(e)
        };
        let records = count("obop_record")?;
        Ok(if has_history(&g)? {
            records + count("obop_record_change")?
        } else {
            records
        })
    }

    fn history(&self, q: &HistoryQuery) -> Result<Vec<ChangeRow>> {
        let g = self.conn.lock().unwrap();
        // No table: nothing was ever recorded in this database (a failed check is an error).
        if !has_history(&g)? {
            return Ok(Vec::new());
        }
        let mut st = g
            .prepare(&format!(
                "SELECT {CHANGE_COLUMNS} FROM obop_record_change
                 WHERE model = ?1 AND record_id = ?2
                   AND (?3 IS NULL OR seq < ?3) AND (?4 IS NULL OR op = ?4)
                   AND (?5 IS NULL OR at >= ?5)
                 ORDER BY seq DESC LIMIT ?6"
            ))
            .map_err(e)?;
        let mut rows = st
            .query(rusqlite::params![
                q.model,
                q.record_id,
                q.before_seq,
                q.op,
                q.since_at,
                i64::try_from(q.limit).unwrap_or(i64::MAX),
            ])
            .map_err(e)?;
        let mut out = Vec::new();
        while let Some(r) = rows.next().map_err(e)? {
            out.push(read_change(r)?);
        }
        Ok(out)
    }

    fn changes(&self, q: &ChangeQuery) -> Result<ChangePage> {
        let limit = history::feed_limit(q)?;
        // The epoch lives in the short-lived values, which take the connection themselves.
        let epoch = history::feed_epoch(self)?;
        let g = self.conn.lock().unwrap();
        if !has_history(&g)? {
            // Nothing was ever recorded here; a cursor can only be the start.
            history::resume(&epoch, q.after.as_ref(), 0)?;
            return Ok(history::page(&epoch, q, Vec::new()));
        }
        let newest: i64 = g
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM obop_record_change",
                (),
                |r| r.get(0),
            )
            .map_err(e)?;
        let (txid, seq) = history::resume(&epoch, q.after.as_ref(), newest)?;
        let list = |v: &[String]| (!v.is_empty()).then(|| serde_json::json!(v).to_string());
        let mut rows = Vec::new();
        // Every entry here has txid 0, so a cursor with a transaction number is past them all.
        if txid == 0 && limit > 0 {
            let mut st = g
                .prepare(&format!(
                    "SELECT {CHANGE_COLUMNS} FROM obop_record_change
                     WHERE seq > ?1
                       AND (?2 IS NULL OR model IN (SELECT value FROM json_each(?2)))
                       AND (?3 IS NULL OR op IN (SELECT value FROM json_each(?3)))
                       AND (?4 IS NULL OR at >= ?4)
                     ORDER BY seq LIMIT ?5"
                ))
                .map_err(e)?;
            let mut it = st
                .query(rusqlite::params![
                    seq,
                    list(&q.models),
                    list(&q.ops),
                    q.since_at,
                    limit as i64
                ])
                .map_err(e)?;
            while let Some(r) = it.next().map_err(e)? {
                rows.push(read_change(r)?);
            }
        }
        Ok(history::page(&epoch, q, rows))
    }

    fn ensure_history_schema(&self) -> Result<()> {
        // The table is made by the first write that needs it; this makes it now, in a
        // transaction of its own, for a caller that wants to know before the first write.
        let mut g = self.conn.lock().unwrap();
        let tx = g
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(e)?;
        ensure_history(&tx)?;
        tx.commit().map_err(e)
    }

    fn history_stats(&self) -> Result<HistoryStats> {
        let g = self.conn.lock().unwrap();
        if !has_history(&g)? {
            return Ok(HistoryStats::default());
        }
        let (n, oldest): (i64, Option<String>) = g
            .query_row(
                "SELECT COUNT(*), MIN(at) FROM obop_record_change",
                (),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(e)?;
        Ok(HistoryStats {
            entries_estimate: n,
            oldest_at: oldest,
            ..HistoryStats::default()
        })
    }

    fn backfill_sysfields(
        &self,
        models: &[String],
        fallback_at: &str,
        batch: usize,
    ) -> Result<Backfilled> {
        if sysfields::parse_micros(fallback_at).is_none() {
            return Err(format!("{fallback_at:?} is not a canonical instant"));
        }
        let mut g = self.conn.lock().unwrap();
        let tx = g
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(e)?;
        let mut out = Backfilled::default();
        let batch = batch.max(1);
        // At most `batch` records are read and stamped, whatever the size of the model.
        for model in models {
            let room = batch - out.stamped;
            if room == 0 {
                break;
            }
            let candidates: Vec<(String, String)> = {
                let mut st = tx
                    .prepare(&format!(
                        "SELECT id, data FROM obop_record
                         WHERE model = ?1 AND {UNSTAMPED} ORDER BY seq LIMIT ?2"
                    ))
                    .map_err(e)?;
                let it = st
                    .query_map((model, room as i64), |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(e)?;
                it.collect::<std::result::Result<_, _>>().map_err(e)?
            };
            for (id, data) in candidates {
                let Some(stamped) = sysfields::backfilled(&id, &parse(&data)?, fallback_at) else {
                    continue;
                };
                tx.execute(
                    "UPDATE obop_record SET data = ?3 WHERE model = ?1 AND id = ?2",
                    (model, &id, J::Object(stamped).to_string()),
                )
                .map_err(e)?;
                out.stamped += 1;
            }
        }
        // What is left, counted (not read), in the same transaction.
        for model in models {
            let n: i64 = tx
                .query_row(
                    &format!("SELECT COUNT(*) FROM obop_record WHERE model = ?1 AND {UNSTAMPED}"),
                    (model,),
                    |r| r.get(0),
                )
                .map_err(e)?;
            out.remaining += n as usize;
        }
        tx.commit().map_err(e)?;
        Ok(out)
    }
}

fn export_from(conn: &mut Connection, batch: usize, sink: &mut RowSink<'_>) -> Result<()> {
    let tx = conn.transaction().map_err(e)?;
    let mut after = 0i64;
    loop {
        let rows: Vec<(i64, String, String, String)> = {
            let mut st = tx
                .prepare(
                    "SELECT seq, model, id, data FROM obop_record WHERE seq > ?1
                     ORDER BY seq LIMIT ?2",
                )
                .map_err(e)?;
            let it = st
                .query_map((after, batch.max(1) as i64), |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .map_err(e)?;
            it.collect::<std::result::Result<_, _>>().map_err(e)?
        };
        let Some(last) = rows.last() else { break };
        after = last.0;
        let out: Vec<(String, String, Fields)> = rows
            .into_iter()
            .map(|(_, m, i, d)| Ok((m, i, parse(&d)?)))
            .collect::<Result<_>>()?;
        sink(&out)?;
    }
    // The history comes after the records, from the same snapshot, as rows of the model
    // `record_change` (D75) whose id is the number of the entry. A database without the table has
    // never recorded a change.
    if !has_history(&tx)? {
        return Ok(());
    }
    let mut after = 0i64;
    loop {
        let entries: Vec<ChangeRow> = {
            let mut st = tx
                .prepare(&format!(
                    "SELECT {CHANGE_COLUMNS} FROM obop_record_change WHERE seq > ?1
                     ORDER BY seq LIMIT ?2"
                ))
                .map_err(e)?;
            let mut it = st.query((after, batch.max(1) as i64)).map_err(e)?;
            let mut v = Vec::new();
            while let Some(r) = it.next().map_err(e)? {
                v.push(read_change(r)?);
            }
            v
        };
        let Some(last) = entries.last() else { break };
        after = last.seq;
        let out: Vec<Row> = entries
            .iter()
            .map(|r| {
                (
                    sysfields::ENTRY_MODEL.to_string(),
                    r.seq.to_string(),
                    r.to_fields(),
                )
            })
            .collect();
        sink(&out)?;
    }
    Ok(())
}
