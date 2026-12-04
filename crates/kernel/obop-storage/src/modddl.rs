//! What a module's SQL migration steps ask of the database (D99, S2).
//!
//! A step of a native module (`obop-migrate`, `modsteps.rs`) is a list of SQL statements that make
//! or change tables in the module's schema `mod_<id>`. It runs on the connection the operator gave
//! the command (the owner role), never on the module pool of S1, and it must commit together with
//! its ledger row. So the storage backend offers three calls, all PostgreSQL only:
//!
//! - [`Backend::module_ddl_step`]: the statements and a batch of record writes (the ledger row and
//!   the module's version record) in ONE transaction. Either all of it is kept or none.
//! - [`Backend::module_ddl_statement`]: one statement, alone, on a connection of its own and in no
//!   transaction block. For the steps of kind `SqlConcurrent` (`CREATE INDEX CONCURRENTLY`, a
//!   large backfill in pieces).
//! - [`Backend::module_schema_facts`]: what the runner must know before it runs: whether the
//!   schema and the module's group role exist, who the connection is, how many rows the tables a
//!   plan names hold, and which indexes are left invalid by a build that did not finish.
//!
//! The statements are text that the lint of `obop-migrate` has already passed and in which
//! `{schema}` has been replaced by the schema's name. This layer does not read them: it sets the
//! limits and the `search_path` and sends them.

use crate::Result;
use crate::modsql::SqlSession;

/// What one DDL statement runs under: the limits (`obop_migrate::ddl::Policy`: five seconds
/// waiting for a lock, thirty minutes of running) and the module's session settings, so that a
/// step reads a time or a date as the module's calls do (D99 Decision 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DdlLimits {
    pub lock_timeout_ms: u64,
    pub statement_timeout_ms: u64,
    /// The module's [`SqlSession`]. Its database locale is not looked at here.
    pub session: SqlSession,
}

impl DdlLimits {
    /// `SET` statements for one transaction (`SET LOCAL`) or one session (`SET`), with the
    /// `search_path` that puts the module's schema first and nothing else but `pg_temp` after it,
    /// and the session settings. Joined by `"; "`, which no value holds.
    pub(crate) fn settings(&self, schema: &str, local: bool) -> Result<String> {
        check_schema(schema)?;
        let l = if local { " LOCAL" } else { "" };
        Ok(format!(
            "SET{l} lock_timeout = {}; SET{l} statement_timeout = {}; SET{l} search_path = {schema}, pg_temp; {}",
            self.lock_timeout_ms,
            self.statement_timeout_ms,
            self.session.statements(local)?
        ))
    }
}

/// A schema name that may be put into a statement without quotes: `mod_` and a module id.
pub(crate) fn check_schema(schema: &str) -> Result<()> {
    let ok = schema.len() <= 63
        && schema.starts_with("mod_")
        && schema.len() > 4
        && schema
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{schema:?} is not a module schema name (mod_ and a module id)"
        ))
    }
}

/// What the database says about a module's schema before a step runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SchemaFacts {
    /// The schema exists (`obop modules sql provision` made it).
    pub exists: bool,
    /// The database role of this connection: it is what the ledger records as the role that ran
    /// the step.
    pub current_user: String,
    /// Whether the group role asked about exists (`None`: none was asked about).
    pub group_exists: Option<bool>,
    /// The exact number of rows of each table asked about that exists in the schema.
    pub tables: Vec<(String, u64)>,
    /// Indexes of the schema that are marked invalid: what a `CREATE INDEX CONCURRENTLY` that
    /// failed or was killed leaves behind.
    pub invalid_indexes: Vec<String>,
}

/// The three calls, for a backend that cannot do them: everything but PostgreSQL.
pub(crate) fn unsupported<T>() -> Result<T> {
    Err("module SQL migrations need PostgreSQL (D44, D99); this database is not PostgreSQL".into())
}
