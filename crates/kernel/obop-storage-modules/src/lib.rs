//! Native modules' PostgreSQL schemas, grants, sessions, erasure and backups.
//! The record store calls these functions on the same connection as its own writes.

use obop_storage_pool::{fault, pgpool, tls, trip};
use obop_storage_records::{Fields, Result, Row, RowSink};

pub mod modbackup;
pub mod modddl;
pub mod moderase;
pub mod modlink;
pub mod modread;
mod modsession;
pub mod modsql;

/// Accessors used only by the record backend. Keep the public methods on
/// `SqlSession` and `DdlLimits` limited to those the native module API needs.
pub mod backend {
    use crate::{Result, modddl::DdlLimits, modsql::SqlSession};

    pub fn zone(session: &SqlSession) -> &'static str {
        session.zone()
    }

    pub fn has_locale(session: &SqlSession) -> bool {
        session.has_locale()
    }

    pub fn ddl_settings(limits: &DdlLimits, schema: &str, local: bool) -> Result<String> {
        limits.settings(schema, local)
    }
}

/// Internal probes used by the storage integration tests.
#[cfg(feature = "test-support")]
pub mod test_support {
    use crate::{Result, modsql::SqlSession};

    pub fn session_statements(session: &SqlSession) -> Result<String> {
        session.statements(true)
    }
}
