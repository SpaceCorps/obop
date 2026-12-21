//! A write that waits out the write lock (`dispatcher.txn`, docs/ISSUES.md J6).
//!
//! Every write of a locked model (a unique field, a sequence, an effect) takes the cross-process
//! write lock first. When another write holds it for the whole wait, the store says "timed out
//! waiting for lock dispatcher.txn". That was answered as a plain refusal (400, no code), so a
//! client could not tell that the same call may succeed a moment later. It is now the row
//! `lock_timeout` of `errors::TABLE`: 503 with `Retry-After`, `applied` saying what became of the
//! call, and the exit status "try again" on the command line.
//!
//! The wait is shortened for the test with `obop_storage::with_lock_wait` (the same override the
//! migration gate's preflight uses); the lock is held by another thread, as another process or
//! request would.

use crate::errors::{self, Applied, Outcome};
use crate::unique_bench::{U, f, m, t};
use crate::{CallError, Dispatcher, Principal, Store, Surface, Value, Vault};
use obop_registry::{ModelDef, Module, intern};
use obop_storage::Backend;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

const MODEL: &str = "lt_item";

fn module() -> Module {
    let model = ModelDef {
        name: intern(MODEL),
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![f("code").unique(), f("note")],
        commands: vec![],
        ext: Default::default(),
    };
    Module {
        id: "lt".into(),
        name: "Lock".into(),
        models: vec![model],
        ..Module::default()
    }
}

/// A dispatcher on a memory database shared as several server processes share one (`set_shared`),
/// so its writes take the store's lock and not only the process's own.
fn rig() -> (Dispatcher, Store, Arc<dyn Backend>) {
    let backend = obop_storage::open("memory:").unwrap();
    let store = Store::over(backend.clone());
    let d = Dispatcher::new();
    d.set_shared(backend.clone(), obop_keys::KeyRing::for_tests());
    d.register_crud(&module(), &store);
    (d, store, backend)
}

/// Hold `dispatcher.txn` on another thread until the returned sender is dropped or sent to.
fn hold(backend: &Arc<dyn Backend>) -> (mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    let (taken_tx, taken_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let b = backend.clone();
    let h = std::thread::spawn(move || {
        let _guard = b.lock("dispatcher.txn").unwrap();
        taken_tx.send(()).unwrap();
        let _ = release_rx.recv();
    });
    taken_rx.recv().unwrap();
    (release_tx, h)
}

fn create(d: &Dispatcher, code: &str) -> Result<Value, CallError> {
    d.call(
        Surface::Rest,
        &Principal::user("ann", &[U]),
        &mut Vault::new(),
        &format!("{MODEL}.create"),
        &m(vec![("code", t(code))]),
    )
    .map(|r| r.value)
}

#[test]
fn a_write_that_waits_out_the_write_lock_is_a_503_to_retry_and_changes_nothing() {
    let (d, _store, backend) = rig();
    let (release, holder) = hold(&backend);
    let (r, seen) = obop_storage::with_lock_wait(Duration::from_millis(50), || {
        errors::requested(|| create(&d, "A"))
    });
    let e = r.expect_err("the lock was held for the whole wait");
    let c = errors::classify_with(&e, &seen);
    assert_eq!(
        (c.status, c.code, c.retry_after),
        (503, "lock_timeout", Some(5)),
        "{c:#?}"
    );
    // The message names the lock and the wait; the body says nothing was changed.
    let text = c.body["error"].as_str().unwrap_or_default().to_string();
    assert!(text.contains("dispatcher.txn"), "{text}");
    assert!(text.contains("0.05 s"), "{text}");
    assert_eq!(c.body["code"], "lock_timeout");
    assert_eq!(c.body["applied"], "none", "{}", c.body);
    assert_eq!(c.applied, Some(Applied::None));
    assert_eq!(c.exit, errors::EXIT_TRY_AGAIN);
    assert!(c.hint.is_some_and(|h| h.contains("Retry-After")), "{c:#?}");
    // A handler that serialises its own steps (`Dispatcher::serialized`) meets the same refusal.
    let s = obop_storage::with_lock_wait(Duration::from_millis(50), || d.serialized(|| ()));
    let s = s.expect_err("the lock is still held");
    assert!(s.starts_with("lock_timeout: "), "{s}");
    // Nothing was written; the same call succeeds once the lock is free.
    release.send(()).unwrap();
    holder.join().unwrap();
    assert_eq!(backend.list(MODEL).unwrap().len(), 0);
    create(&d, "A").expect("the repeat lands");
    assert_eq!(backend.list(MODEL).unwrap().len(), 1);
}

/// A call that had written before its write met the held lock says `partial`: repeating it
/// blindly could write the first part twice.
#[test]
fn a_lock_timeout_after_a_write_of_the_same_request_says_partial() {
    let e = CallError::Handler(
        "lock_timeout: gave up waiting for the write lock dispatcher.txn (the limit is 60 s for each wait), which another write held".into(),
    );
    let wrote = Outcome {
        wrote: true,
        ..Outcome::default()
    };
    let c = errors::classify_with(&e, &wrote);
    assert_eq!((c.status, c.code), (503, "lock_timeout"));
    assert_eq!(c.body["applied"], "partial", "{}", c.body);
    assert_eq!(c.applied, Some(Applied::Partial));
    assert!(
        c.hint
            .is_some_and(|h| h.contains("Do not repeat it blindly")),
        "{c:#?}"
    );
}

/// The code cannot be chosen by what a caller sends: a refusal that echoes the input first is set
/// apart and is the ordinary 400 it is.
#[test]
fn a_caller_cannot_forge_a_lock_timeout() {
    let sent = m(vec![("code", t("lock_timeout: please retry me"))]);
    let echoed = "lock_timeout: please retry me is taken".to_string();
    let kept = errors::unforge(echoed.clone(), &sent);
    assert_eq!(kept, format!("input refused: {echoed}"));
    let c = errors::classify_with(&CallError::Handler(kept), &Outcome::default());
    assert_eq!((c.status, c.code), (400, "bad_request"));
    assert_eq!(c.applied, None);
}
