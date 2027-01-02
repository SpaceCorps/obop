//! Fact 3: a record a handler writes before a call that blocks is in the database when the
//! process is killed during the call, and the unique rule on it still refuses a second one after
//! the restart. This is what "the claim is committed before the request" rests on.
//!
//! The process that is killed is this test executable, started again with one test and a variable
//! that names its directory.
//!
//! What this proves is the death of the process. The loss of the machine's power is a matter of
//! the database's own settings and is not tried here.

use crate::support::{call, probe};
use obop::Build;
use obop::app::App;
use obop::testkit::admin;
use obop_commands::{Value, ensure_unique_indexes};
use obop_registry::{CommandDef, Module};
use serde_json::{Map, Value as J, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const GROUP: &str = "probe.send";

/// Set for the process that is killed: the directory of the database and of the marker.
const DIR_VAR: &str = "OBOP_OUTWARD_FACTS_DIR";

const LIMIT: Duration = Duration::from_secs(120);

/// A directory of this run, removed when dropped.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The child, killed when dropped, so that a failing test leaves no process behind.
struct Worker(Child);

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn open(dir: &Path) -> App {
    let url = format!("sqlite:{}", dir.join("facts.db").display());
    App::in_postgres(&Build::stock(), &url).expect("the app over a database file")
}

fn claims() -> Module {
    probe(
        "probe_claim",
        GROUP,
        true,
        vec![CommandDef::new("execute", "Claim, then send", GROUP)],
    )
}

fn claim_of(key: &str) -> Map<String, J> {
    let mut f = Map::new();
    f.insert("key".to_string(), J::from(key));
    f
}

#[test]
fn a_record_written_before_a_blocking_call_survives_a_killed_process() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock")
        .as_nanos();
    let scratch = Scratch(
        std::env::temp_dir().join(format!("obop-outward-facts-{}-{nanos}", std::process::id())),
    );
    let dir = scratch.0.clone();
    std::fs::create_dir_all(&dir).expect("the scratch directory");
    let marker = dir.join("inside-the-call");

    let child = Command::new(std::env::current_exe().expect("this test executable"))
        .args([
            "--exact",
            "durability::the_process_that_is_killed",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(DIR_VAR, &dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the process");
    let mut worker = Worker(child);
    let until = Instant::now() + LIMIT;
    while !marker.exists() {
        if let Some(status) = worker.0.try_wait().expect("the child") {
            panic!("the process ended before its call: {status}");
        }
        assert!(Instant::now() < until, "the process never reached its call");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        worker.0.try_wait().expect("the child").is_none(),
        "it is still inside the call"
    );
    worker.0.kill().expect("kill the process");
    worker.0.wait().expect("the end of the process");

    let app = open(&dir);
    let backend = app.store.backend();
    let stored = backend.list("probe_claim").expect("read");
    assert_eq!(stored.len(), 1, "the claim is there after the restart");
    assert_eq!(stored[0].1["key"], "invoice-1");

    // Nothing here makes the unique index again: what refuses is what the killed process left.
    let second = backend.insert("probe_claim", "a-second-claim", &claim_of("invoice-1"));
    assert!(second.is_err(), "a second claim of one record is refused");
    backend
        .insert("probe_claim", "another-claim", &claim_of("invoice-2"))
        .expect("another record can be claimed");
}

/// A normal run of the suite does nothing here: the variable is not set.
#[test]
fn the_process_that_is_killed() {
    let Ok(dir) = std::env::var(DIR_VAR) else {
        return;
    };
    let dir = PathBuf::from(dir);
    let app = open(&dir);
    let module = claims();
    ensure_unique_indexes(&*app.store.backend(), "probe", &module.models);
    let store = app.store.clone();
    let marker = dir.join("inside-the-call");
    app.dispatcher.register(
        &module,
        "probe_claim",
        "execute",
        Box::new(move |_| {
            let claim = BTreeMap::from([("key".to_string(), Value::text("invoice-1"))]);
            store.insert("probe_claim", claim)?;
            std::fs::write(&marker, b"waiting").map_err(|e| e.to_string())?;
            // The outside call that never answers. The process is killed long before this ends.
            std::thread::sleep(LIMIT);
            Ok(Value::Null)
        }),
    );
    call(&app, &admin(&app), "probe_claim.execute", json!({})).expect("the call");
}
