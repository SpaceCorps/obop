//! The shared tests against SQLite, on a file that several stores open (the file is what lets
//! the claimers be separate connections), and the tests that are SQLite's own.

use crate::conformance::{Rig, shared_tests};
use crate::schedule_conformance::schedule_tests;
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
