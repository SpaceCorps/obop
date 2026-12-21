//! Query specifications, typed records, index definitions and pure SQL emission.
//! Preparing a statement needs no connection to a database.

use obop_storage_records::{Fields, Result, ident};
use serde_json::Value as J;

pub mod index;
pub mod keyexpr;
pub mod keyset;
pub mod pg_sql;
pub mod pg_typed;
pub mod spec;
pub mod typed;
pub mod typed_num;
pub mod typed_time;
