//! Fact 2: while the handler of a command waits for something outside, other writes commit, when
//! the command's model has no unique, sequence or effect rule and no guard of it asks for the
//! write lock. The control is the same command with a guard that asks for the lock: the other
//! write then waits until it is done, so a send must never be registered that way.

use crate::support::{app, call, probe};
use obop::app::App;
use obop::testkit::admin;
use obop_commands::{Value, Verdict};
use obop_registry::CommandDef;
use serde_json::json;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const GROUP: &str = "probe.send";

/// Long enough for a slow machine, short enough that a hung test ends.
const LIMIT: Duration = Duration::from_secs(60);

struct Held {
    app: Arc<App>,
    /// The handler is inside its wait.
    inside: Receiver<()>,
    /// Let the handler finish.
    release: Sender<()>,
}

/// An app with a command whose handler waits, as a call to an outside service does.
fn held(serialize: bool) -> Held {
    let app = Arc::new(app());
    let module = probe(
        "probe_send",
        GROUP,
        false,
        vec![CommandDef::new("execute", "Send", GROUP)],
    );
    let (in_tx, inside) = channel();
    let (release, wait) = channel::<()>();
    let (in_tx, wait) = (Mutex::new(in_tx), Mutex::new(wait));
    app.dispatcher.register(
        &module,
        "probe_send",
        "execute",
        Box::new(move |_| {
            let _ = in_tx.lock().unwrap().send(());
            let _ = wait.lock().unwrap().recv_timeout(LIMIT);
            Ok(Value::Null)
        }),
    );
    app.dispatcher.mark_waits_outside("probe_send.execute");
    if serialize {
        app.dispatcher.add_guard(
            "probe",
            "probe_send.execute",
            true,
            Box::new(|_, _| Ok(Verdict::default())),
        );
    }
    Held {
        app,
        inside,
        release,
    }
}

/// Start the send, and once it waits, start a write that takes the write lock (the guard of
/// `provider_policy.create` asks for it). Says whether the write was done within `within` while
/// the send still waited.
fn write_while_sending(h: &Held, within: Duration) -> bool {
    let sender = {
        let app = h.app.clone();
        std::thread::spawn(move || {
            call(&app, &admin(&app), "probe_send.execute", json!({})).map(|_| ())
        })
    };
    h.inside.recv_timeout(LIMIT).expect("the send is under way");
    let (done_tx, done) = channel();
    let writer = {
        let app = h.app.clone();
        std::thread::spawn(move || {
            let r = call(
                &app,
                &admin(&app),
                "provider_policy.create",
                json!({"provider": "csv_export"}),
            )
            .map(|_| ());
            let _ = done_tx.send(r);
        })
    };
    let meanwhile = done.recv_timeout(within);
    let committed = match &meanwhile {
        Ok(r) => {
            r.as_ref().expect("the other write");
            let stored = h
                .app
                .store
                .backend()
                .list("provider_policy")
                .expect("read")
                .len();
            assert_eq!(stored, 1, "the other write is committed during the send");
            true
        }
        Err(_) => false,
    };
    h.release.send(()).expect("release the send");
    sender.join().expect("the sender").expect("the send");
    writer.join().expect("the writer");
    assert_eq!(
        h.app
            .store
            .backend()
            .list("provider_policy")
            .expect("read")
            .len(),
        1
    );
    committed
}

#[test]
fn another_write_commits_while_a_waiting_command_without_rules_is_under_way() {
    let h = held(false);
    assert!(h.app.dispatcher.waits_outside("probe_send.execute"));
    assert!(write_while_sending(&h, LIMIT));
}

#[test]
fn a_waiting_command_that_asks_for_the_write_lock_holds_every_other_locked_write_back() {
    let h = held(true);
    assert!(!write_while_sending(&h, Duration::from_millis(700)));
}
