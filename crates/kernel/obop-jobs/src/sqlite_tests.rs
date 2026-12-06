//! The shared tests against SQLite, on a file that several stores open (the file is what lets
//! the claimers be separate connections), and the tests that are SQLite's own.

use crate::conformance::{Rig, shared_tests};
use crate::schedule_conformance::schedule_tests;
use crate::scoped_conformance::scoped_tests;
use crate::{JobStore, ManualClock, NewJob, Options, SqliteJobs};
use obop_storage::testing::TempPath;
use serde_json::json;
use std::sync::Arc;

fn rig() -> Option<Rig> {
    let path = TempPath::new("obop-jobs-sqlite");
    let file = path.path().to_string_lossy().to_string();
    // Make the tables once, so that the stores that follow only open.
    SqliteJobs::open(&file).unwrap();
    Some(Rig::new(
        move |o: Options| Arc::new(SqliteJobs::open_with(&file, o).unwrap()) as Arc<dyn JobStore>,
        2_000,
        path,
    ))
}

shared_tests!(rig());
schedule_tests!(rig());
scoped_tests!(rig());

/// A module's handle over SQLite in memory: one store, opened once, that every `store()` of the
/// rig returns (a second open of `:memory:` would be another, empty database).
mod in_memory {
    use crate::conformance::Rig;
    use crate::scoped_conformance::scoped_tests;
    use crate::{JobStore, Options, SqliteJobs};
    use std::sync::{Arc, OnceLock};

    fn rig() -> Option<Rig> {
        let one: OnceLock<Arc<dyn JobStore>> = OnceLock::new();
        Some(Rig::new(
            move |o: Options| {
                one.get_or_init(|| Arc::new(SqliteJobs::open_with(":memory:", o).unwrap()))
                    .clone()
            },
            100,
            (),
        ))
    }

    scoped_tests!(rig());
}

#[test]
fn an_in_memory_store_works_and_a_reopened_file_keeps_its_jobs() {
    let clock = Arc::new(ManualClock::new(1_000));
    let mem =
        SqliteJobs::open_with(":memory:", Options::default().with_clock(clock.clone())).unwrap();
    let id = mem.enqueue(NewJob::new("q", "k", json!({}))).unwrap().id;
    assert!(mem.get(&id).unwrap().is_some());

    let path = TempPath::new("obop-jobs-sqlite-reopen");
    let file = path.path().to_string_lossy().to_string();
    let id = {
        let s = SqliteJobs::open(&file).unwrap();
        s.enqueue(NewJob::new("q", "k", json!({"a": 1})).key("once"))
            .unwrap()
            .id
    };
    let s = SqliteJobs::open(&file).unwrap();
    let again = s
        .enqueue(NewJob::new("q", "k", json!({})).key("once"))
        .unwrap();
    assert!(!again.created);
    assert_eq!(again.id, id);
}

#[test]
fn the_sqlite_schema_digest_is_pinned() {
    // Edited SQL must not reach a database unannounced: change this value together with a new
    // ledger step that carries the change.
    assert_eq!(
        crate::sqlite_schema_digest(),
        "84b7d52fbc04c41fce43451279a26baa2c73c4d972cc97035b558f3d55261e3c"
    );
}

#[test]
fn open_existing_makes_nothing_and_refuses_a_file_without_the_tables() {
    let path = TempPath::new("obop-jobs-sqlite-existing");
    let file = path.path().to_string_lossy().to_string();
    let e = SqliteJobs::open_existing(&file, Options::default())
        .err()
        .expect("no tables yet");
    assert!(e.to_string().contains("jobs/0001"), "{e}");
    // The refusal made nothing: the file has no tables.
    {
        let c = rusqlite::Connection::open(&file).unwrap();
        let n: i64 = c
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
    }
    SqliteJobs::open(&file).unwrap();
    let s = SqliteJobs::open_existing(&file, Options::default()).unwrap();
    s.enqueue(NewJob::new("q", "k", json!({}))).unwrap();
}
