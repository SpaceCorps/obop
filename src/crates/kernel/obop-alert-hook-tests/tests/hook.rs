//! The operator is told once, in plain words, at one address, and the address stays a secret.

use obop_alert_hook::Hook;
use obop_outbound::net::testserver::{Server, ok, serve};
use obop_storage::Backend;
use obop_storage::testing::{Flaky, Mode};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::time::Duration;

const PATH: &str = "/services/T000/very-secret-part";
const REFUND: &str = "A refund is due.";
const REFUSED: &str = "Webhooks are refused.";

fn hook(s: &Server) -> Arc<Hook> {
    Arc::new(
        Hook::new(&format!("http://127.0.0.1:{}{PATH}", s.port), "obop test")
            .unwrap()
            .with_pauses(&[Duration::from_millis(20); 2]),
    )
}

fn store() -> Arc<dyn Backend> {
    obop_storage::open("memory:").unwrap()
}

fn seen(s: &Server) -> Vec<String> {
    s.requests.lock().unwrap().clone()
}

/// Wait for `n` requests, and a little longer for one too many.
fn exactly(s: &Server, n: usize) -> Vec<String> {
    for _ in 0..500 {
        if seen(s).len() >= n {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(150));
    let all = seen(s);
    assert_eq!(all.len(), n, "{all:#?}");
    all
}

#[test]
fn a_sentence_arrives_as_the_text_of_a_json_post() {
    let s = serve(|_| ok("ok"));
    hook(&s).tell(&store(), REFUND);
    let r = exactly(&s, 1).remove(0);
    assert!(r.starts_with(&format!("POST {PATH} HTTP/1.1\r\n")), "{r}");
    assert!(
        r.to_ascii_lowercase()
            .contains("content-type: application/json"),
        "{r}"
    );
    let body = r.split_once("\r\n\r\n").unwrap().1;
    let j: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(
        j,
        serde_json::json!({"text": "obop test: A refund is due. The details are in its log."})
    );
}

#[test]
fn a_sentence_is_sent_once_an_hour_whichever_process_says_it() {
    let s = serve(|_| ok("ok"));
    let (one, two, shared) = (hook(&s), hook(&s), store());
    one.tell(&shared, REFUND);
    exactly(&s, 1);
    // Again in this process, and in another one that shares the database.
    one.tell(&shared, REFUND);
    two.tell(&shared, REFUND);
    exactly(&s, 1);
    // Another sentence is another thing to know.
    two.tell(&shared, REFUSED);
    one.tell(&shared, REFUSED);
    let all = exactly(&s, 2);
    assert!(all[1].contains(REFUSED), "{}", all[1]);
}

/// A hook with a quiet time that a test can wait for.
fn brief(s: &Server, quiet: Duration) -> Arc<Hook> {
    Arc::new(
        Hook::new(&format!("http://127.0.0.1:{}{PATH}", s.port), "obop test")
            .unwrap()
            .with_quiet(quiet),
    )
}

/// Ask for what was held back until the quiet time is over and the address has `n` requests.
fn later(h: &Arc<Hook>, shared: &Arc<dyn Backend>, s: &Server, n: usize) {
    for _ in 0..1500 {
        h.tell_what_was_held_back(shared);
        if seen(s).len() >= n {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    exactly(s, n);
}

#[test]
fn what_is_raised_again_in_the_quiet_time_is_sent_when_it_is_over() {
    let s = serve(|_| ok("ok"));
    let (h, shared) = (brief(&s, Duration::from_millis(700)), store());
    // The second customer, and a third: one more message tells of both, and not at once.
    for _ in 0..3 {
        h.tell(&shared, REFUND);
    }
    exactly(&s, 1);
    later(&h, &shared, &s, 2);
    // Nothing was raised since, so nothing follows.
    std::thread::sleep(Duration::from_millis(900));
    h.tell_what_was_held_back(&shared);
    exactly(&s, 2);
}

#[test]
fn what_another_process_kept_from_being_sent_is_sent_later_unless_it_is_worth_nothing_then() {
    let s = serve(|_| ok("ok"));
    let quiet = Duration::from_secs(5);
    let (one, two, shared) = (brief(&s, quiet), brief(&s, quiet), store());
    one.tell(&shared, REFUND);
    one.mention(&shared, REFUSED);
    exactly(&s, 2);
    two.mention(&shared, REFUSED);
    two.tell(&shared, REFUND);
    exactly(&s, 2);
    later(&two, &shared, &s, 3);
    assert!(seen(&s)[2].contains(REFUND));
}

#[test]
fn an_address_that_was_changed_has_been_told_nothing_yet() {
    let (old, new, shared) = (serve(|_| ok("ok")), serve(|_| ok("ok")), store());
    hook(&old).tell(&shared, REFUND);
    exactly(&old, 1);
    hook(&new).tell(&shared, REFUND);
    exactly(&new, 1);
}

#[test]
fn a_database_that_does_not_answer_neither_silences_nor_floods() {
    let s = serve(|_| ok("ok"));
    let (flaky, shared) = Flaky::memory();
    flaky.set(Mode::All);
    flaky.refuse_counters(i64::MAX);
    let h = hook(&s);
    for _ in 0..20 {
        h.tell(&shared, REFUND);
    }
    exactly(&s, 1);
}

#[test]
fn what_could_not_be_delivered_is_tried_three_times_and_can_be_said_again() {
    let answered = Arc::new(AtomicU32::new(0));
    let n = answered.clone();
    let s = serve(move |_| {
        if n.fetch_add(1, SeqCst) < 3 {
            "HTTP/1.1 503 Busy\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into()
        } else {
            ok("ok")
        }
    });
    let (h, shared) = (hook(&s), store());
    h.tell(&shared, REFUND);
    // While it is being tried, the same sentence starts no second row of tries.
    h.tell(&shared, REFUND);
    exactly(&s, 3);
    h.tell(&shared, REFUND);
    exactly(&s, 4);
    h.tell(&shared, REFUND);
    exactly(&s, 4);
}

#[test]
fn an_address_is_refused_without_being_repeated() {
    for (url, why) in [
        ("https://user:hunter2@hooks.example.com/x", "credentials"),
        ("http://hooks.example.com/very-secret-part", "https"),
        ("http://127.0.0.1.example.com/very-secret-part", "https"),
        ("ftp://hooks.example.com/very-secret-part", "https"),
        ("very-secret-part", "not a valid URL"),
    ] {
        let e = Hook::new(url, "obop test").unwrap_err();
        assert!(e.contains(why), "{url}: {e}");
        for secret in ["hunter2", "very-secret-part"] {
            assert!(!e.contains(secret), "{e}");
        }
    }
    let h = Hook::new("https://hooks.example.com/very-secret-part", "obop test").unwrap();
    let shown = format!("{h:?}");
    assert!(shown.contains("hooks.example.com"), "{shown}");
    assert!(!shown.contains("very-secret-part"), "{shown}");
}
