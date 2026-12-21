//! One set of storage contracts exercised through the same public API as callers.

use obop_storage::*;
use serde_json::Value as J;
use std::sync::Arc;

#[path = "../support/batches.rs"]
mod batches;
#[path = "../support/changes.rs"]
mod changes;
#[path = "../support/typed_fixture.rs"]
mod typed_fixture;

mod golden_tests;
mod shared_tests;
mod sys_tests;
mod tls_tests;
mod typed_pg_tests;
