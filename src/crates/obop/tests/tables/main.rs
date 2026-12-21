//! Check that every internal table name is reserved by the host.

use obop::app;

// The reader of the Rust source that the scans of obop-http use, compiled here too (it is a file of
// that crate's tests and uses nothing of it): the scan of the tables the program names needs the
// real `App`, which only this crate has. What this crate's scan does not use is left alone.
#[allow(dead_code)]
#[path = "../../../kernel/obop-http/src/src_scan.rs"]
mod src_scan;

mod internal_tables_scan_tests;
mod recorded_tables_tests;
