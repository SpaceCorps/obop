//! The one DDL component of the declared and automatic indexes (D78 Decision 4): builds and
//! drops an index of `obop_record` on a dedicated direct session.
//!
//! * `CREATE INDEX CONCURRENTLY` and `DROP INDEX CONCURRENTLY` run on a connection of their own,
//!   never on the pool (whose batches are limited to 60 s), at the owner's address
//!   (`OBOP_DATABASE_OWNER_URL`), else the lock address (`OBOP_LOCK_DATABASE_URL`), else the
//!   runtime address. Behind a pooler in transaction mode with no direct address nothing is
//!   attempted ([`IndexOutcome::NeedsDirect`]).
//! * `lock_timeout = 0` for the concurrent create and drop only: a concurrent build waits for
//!   older snapshots as lock waits and does not block writers, so D73's 5 s limit would abort
//!   every build that starts behind a long export and leave debris. `statement_timeout` is the
//!   ceiling (`OBOP_DDL_STATEMENT_TIMEOUT_MS`, default 30 minutes) and
//!   `client_connection_check_interval = 1000` makes the server abort a build whose client died.
//! * The cross-process lock `obop.indexes` is tried, not waited for: the loser skips
//!   ([`IndexOutcome::Busy`]) and retries at its next pass.
//! * The session's role must be able to use the owner of `obop_record`, otherwise nothing is
//!   attempted ([`IndexOutcome::NeedsOwner`]; it is an answer and not an error).
//! * `IF NOT EXISTS` silently skips an INVALID index, so the state is read before and after:
//!   an INVALID leftover is dropped (it is still maintained by every write), and a build that
//!   ends invalid is dropped and reported.
//! * A message names the model, the index, its kind and the SQLSTATE, and never the server's
//!   text: a unique or value error echoes data.

use crate::pgpool::{Class, Pooler, tune};
use crate::tls::PgConnector;
use crate::{Backend, IndexFound, IndexOutcome, IndexSpec, Pg, Result, index};
use postgres::Client;
use std::time::Duration;

/// The cross-process lock of index work.
pub const LOCK: &str = "obop.indexes";

/// The default ceiling of one DDL statement.
const DEFAULT_TIMEOUT_MS: u64 = 30 * 60 * 1000;

/// `OBOP_DDL_STATEMENT_TIMEOUT_MS`: 1,000 to 86,400,000; empty or unset is 30 minutes.
pub fn ddl_timeout_from(v: Option<&str>) -> Result<u64> {
    match v.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(DEFAULT_TIMEOUT_MS),
        Some(v) => match v.parse::<u64>() {
            Ok(n) if (1_000..=86_400_000).contains(&n) => Ok(n),
            _ => Err(
                "OBOP_DDL_STATEMENT_TIMEOUT_MS: whole milliseconds from 1000 to 86400000".into(),
            ),
        },
    }
}

fn owner_url_from_env() -> Option<String> {
    std::env::var("OBOP_DATABASE_OWNER_URL")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// What a failed DDL statement says: the SQLSTATE and a fixed phrase, never the server's text.
fn ddl_error(e: &postgres::Error, what: &str) -> String {
    match e.as_db_error() {
        Some(d) => {
            let code = d.code().code();
            let why = match code {
                "57014" => "the statement ran into OBOP_DDL_STATEMENT_TIMEOUT_MS or was cancelled",
                "54000" => "a value of an indexed field is too long to index",
                "42501" => "the role may not do this; use the owner's address",
                "55P03" => "a lock could not be taken",
                "40P01" => "a deadlock was detected",
                "53200" | "53300" | "53100" => "the server is out of memory, connections or disk",
                _ => "the server refused the statement",
            };
            format!("{what} failed (SQLSTATE {code}): {why}")
        }
        None => format!("{what} failed: the connection to the database broke"),
    }
}

impl Pg {
    /// The address of the DDL session, `None` when there is none to use (a pooler in transaction
    /// mode and no direct address). `owner_db` demands the owner's address.
    fn ddl_url(&self, owner_db: bool) -> Result<Option<String>> {
        self.ddl_url_from(owner_url_from_env(), owner_db)
    }

    /// [`Self::ddl_url`] with the value of `OBOP_DATABASE_OWNER_URL` given.
    ///
    /// The owner's address is used only when the operator asks for it (`--owner-db`, D77
    /// Decision 6): a server that has the variable in its environment still builds, if it builds
    /// at all, as its own role, and gets `needs_owner` when that role does not own the table
    /// (D78 Decision 5).
    pub(crate) fn ddl_url_from(
        &self,
        owner_env: Option<String>,
        owner_db: bool,
    ) -> Result<Option<String>> {
        if owner_db {
            return owner_env.map(Some).ok_or_else(|| {
                "--owner-db needs OBOP_DATABASE_OWNER_URL, the address of the role that owns the records table"
                    .to_string()
            });
        }
        if let Some(l) = &self.cfg.lock_url {
            return Ok(Some(l.clone()));
        }
        if self.cfg.pooler == Pooler::Transaction {
            return Ok(None);
        }
        Ok(Some(self.url.clone()))
    }

    fn ddl_session(&self, url: &str) -> Result<Client> {
        tune(PgConnector::new(url)?, "obop-index", &self.cfg).connect()
    }

    /// Does the session's role belong to (or equal) the owner of the records table?
    fn may_use_owner(c: &mut Client) -> Result<bool> {
        let row = c
            .query_opt(
                "SELECT pg_has_role(current_user, c.relowner, 'USAGE') FROM pg_class c \
                 WHERE c.oid = 'obop_record'::regclass",
                &[],
            )
            .map_err(|e| ddl_error(&e, "the check of the table owner"))?;
        Ok(row.is_some_and(|r| r.get::<_, bool>(0)))
    }

    /// `Some((valid, building))` of the index `name` on the records table.
    fn index_state(c: &mut Client, name: &str) -> Result<Option<(bool, bool)>> {
        let row = c
            .query_opt(
                "SELECT i.indisvalid, EXISTS (SELECT 1 FROM pg_stat_progress_create_index p \
                 WHERE p.index_relid = i.indexrelid) \
                 FROM pg_index i JOIN pg_class x ON x.oid = i.indexrelid \
                 WHERE i.indrelid = 'obop_record'::regclass AND x.relname = $1",
                &[&name],
            )
            .map_err(|e| ddl_error(&e, "the read of the index state"))?;
        Ok(row.map(|r| (r.get(0), r.get(1))))
    }

    /// What a trigram index needs and the server may lack: `pg_trgm` and the ICU collation.
    fn trigram_missing(c: &mut Client) -> Result<Option<String>> {
        let row = c
            .query_one(
                "SELECT EXISTS (SELECT 1 FROM pg_extension WHERE extname = 'pg_trgm'), \
                        EXISTS (SELECT 1 FROM pg_collation WHERE collname = 'und-x-icu')",
                &[],
            )
            .map_err(|e| ddl_error(&e, "the check of pg_trgm"))?;
        let (trgm, icu): (bool, bool) = (row.get(0), row.get(1));
        Ok(if !trgm {
            Some("the extension pg_trgm is not installed in this database (CREATE EXTENSION pg_trgm, as the owner)".into())
        } else if !icu {
            Some(
                "the server was built without ICU, so the collation und-x-icu does not exist"
                    .into(),
            )
        } else {
            None
        })
    }

    fn try_index_lock(&self) -> Result<Option<crate::LockGuard>> {
        match crate::with_lock_wait(Duration::ZERO, || Backend::lock(self, LOCK)) {
            Ok(g) => Ok(Some(g)),
            Err(e) if e.contains("timed out waiting for lock") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Everything the DDL session needs before a concurrent statement.
    fn concurrent_session(&self, url: &str) -> Result<Client> {
        let ms = ddl_timeout_from(
            std::env::var("OBOP_DDL_STATEMENT_TIMEOUT_MS")
                .ok()
                .as_deref(),
        )?;
        let mut c = self.ddl_session(url)?;
        c.batch_execute(&format!(
            "SET statement_timeout = {ms}; SET lock_timeout = 0"
        ))
        .map_err(|e| ddl_error(&e, "the session setup"))?;
        // Not available on every platform (it is a no-op off Linux); a failure is not one.
        let _ = c.batch_execute("SET client_connection_check_interval = 1000");
        Ok(c)
    }

    pub(crate) fn build_index(&self, spec: &IndexSpec, owner_db: bool) -> Result<IndexOutcome> {
        let sql = spec.create_sql()?;
        let name = spec.name();
        let what = format!(
            "the build of the index {name} ({}, {})",
            spec.describe(),
            spec.kind.name()
        );
        let Some(url) = self.ddl_url(owner_db)? else {
            return Ok(IndexOutcome::NeedsDirect);
        };
        let mut c = self.concurrent_session(&url)?;
        if !Self::may_use_owner(&mut c)? {
            return Ok(IndexOutcome::NeedsOwner);
        }
        if spec.kind == index::SpecKind::Trigram
            && let Some(why) = Self::trigram_missing(&mut c)?
        {
            return Ok(IndexOutcome::Unsupported(why));
        }
        let Some(_lock) = self.try_index_lock()? else {
            return Ok(IndexOutcome::Busy);
        };
        match Self::index_state(&mut c, &name)? {
            Some((true, _)) => return Ok(IndexOutcome::AlreadyValid),
            Some((false, true)) => return Ok(IndexOutcome::Busy),
            Some((false, false)) => {
                // A killed build leaves an index that is not valid but is still maintained by
                // every write: drop it and build it again.
                c.batch_execute(&index::drop_sql(&name)?)
                    .map_err(|e| ddl_error(&e, &format!("the drop of the invalid index {name}")))?;
            }
            None => {}
        }
        if let Err(e) = c.batch_execute(&sql) {
            // A build that fails leaves an invalid index behind: take it away now.
            if let Ok(Some((false, false))) = Self::index_state(&mut c, &name)
                && let Ok(d) = index::drop_sql(&name)
            {
                let _ = c.batch_execute(&d);
            }
            return Err(ddl_error(&e, &what));
        }
        match Self::index_state(&mut c, &name)? {
            Some((true, _)) => Ok(IndexOutcome::Built),
            _ => {
                let _ = c.batch_execute(&index::drop_sql(&name)?);
                Err(format!(
                    "{what} ended with an index that is not valid, which was dropped"
                ))
            }
        }
    }

    pub(crate) fn drop_index(&self, name: &str, owner_db: bool) -> Result<IndexOutcome> {
        let sql = index::drop_sql(name)?;
        let Some(url) = self.ddl_url(owner_db)? else {
            return Ok(IndexOutcome::NeedsDirect);
        };
        let mut c = self.concurrent_session(&url)?;
        if !Self::may_use_owner(&mut c)? {
            return Ok(IndexOutcome::NeedsOwner);
        }
        let Some(_lock) = self.try_index_lock()? else {
            return Ok(IndexOutcome::Busy);
        };
        c.batch_execute(&sql)
            .map_err(|e| ddl_error(&e, &format!("the drop of the index {name}")))?;
        Ok(IndexOutcome::Dropped)
    }

    pub(crate) fn analyze_records(&self, owner_db: bool) -> Result<()> {
        let Some(url) = self.ddl_url(owner_db)? else {
            return Ok(());
        };
        let mut c = self.ddl_session(&url)?;
        if !Self::may_use_owner(&mut c)? {
            return Ok(());
        }
        // Everything but the concurrent statements runs under the short limit of D73.
        c.batch_execute("SET lock_timeout = '5s'; SET statement_timeout = '300s'")
            .map_err(|e| ddl_error(&e, "the session setup"))?;
        c.batch_execute("ANALYZE obop_record")
            .map_err(|e| ddl_error(&e, "ANALYZE of the records table"))
    }

    pub(crate) fn indexes_found(&self) -> Result<Vec<IndexFound>> {
        self.main.run(Class::Point, |c| {
            let rows = c.query(
                "SELECT x.relname::text, i.indisvalid, \
                        EXISTS (SELECT 1 FROM pg_stat_progress_create_index p \
                                WHERE p.index_relid = i.indexrelid), \
                        COALESCE(s.idx_scan, 0)::bigint, pg_relation_size(i.indexrelid)::bigint, \
                        pg_get_indexdef(i.indexrelid) \
                 FROM pg_index i \
                 JOIN pg_class x ON x.oid = i.indexrelid \
                 LEFT JOIN pg_stat_user_indexes s ON s.indexrelid = i.indexrelid \
                 WHERE i.indrelid = 'obop_record'::regclass \
                 ORDER BY x.relname",
                &[],
            )?;
            Ok(rows
                .iter()
                .map(|r| IndexFound {
                    name: r.get(0),
                    valid: r.get(1),
                    building: r.get(2),
                    scans: r.get(3),
                    size_bytes: r.get(4),
                    definition: r.get(5),
                })
                .collect())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_statement_timeout_setting_is_read_strictly() {
        assert_eq!(ddl_timeout_from(None).unwrap(), 30 * 60 * 1000);
        assert_eq!(ddl_timeout_from(Some("  ")).unwrap(), 30 * 60 * 1000);
        assert_eq!(ddl_timeout_from(Some("5000")).unwrap(), 5000);
        for bad in ["999", "abc", "-1", "86400001", "1.5"] {
            let e = ddl_timeout_from(Some(bad)).unwrap_err();
            assert!(e.contains("OBOP_DDL_STATEMENT_TIMEOUT_MS"), "{e}");
        }
    }
}
