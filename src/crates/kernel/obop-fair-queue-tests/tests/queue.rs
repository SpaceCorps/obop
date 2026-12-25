//! The cap, the order of the queue, and its two bounds.

use obop_fair_queue::{Counts, Queue, Refused};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Far enough that no test reaches it.
fn long() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

fn now() -> Instant {
    Instant::now()
}

/// Wait until so many callers stand in the queue.
fn until_waiting(q: &Arc<Queue>, n: usize) {
    let end = long();
    while q.counts().waiting != n {
        assert!(Instant::now() < end, "never {n} waiting: {:?}", q.counts());
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn no_more_run_at_once_than_there_are_places() {
    let q = Queue::new(3, 100);
    let (inside, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|s| {
        for n in 0..24 {
            let (q, inside, most) = (&q, &inside, &most);
            s.spawn(move || {
                let _place = q.enter(&format!("p{n}"), long()).unwrap();
                let here = inside.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(here, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(3));
                inside.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    assert_eq!(most.load(Ordering::SeqCst), 3, "all three places were used");
    assert_eq!(
        q.counts(),
        Counts {
            running: 0,
            waiting: 0
        }
    );
}

/// Each name enters in the order given, waits, and is then let in one at a time. The order they
/// were let in.
fn served(q: &Arc<Queue>, first: obop_fair_queue::Place, names: &[&str]) -> Vec<String> {
    let order = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for (n, who) in names.iter().enumerate() {
            let (q, order) = (q, &order);
            s.spawn(move || {
                let place = q.enter(who, long()).unwrap();
                order.lock().unwrap().push((*who).to_string());
                // The place is given back only after the order was noted.
                drop(place);
            });
            until_waiting(q, n + 1);
        }
        drop(first);
    });
    order.into_inner().unwrap()
}

#[test]
fn between_equals_the_first_to_come_is_the_first_served() {
    let q = Queue::new(1, 10);
    let first = q.enter("someone", now()).unwrap();
    assert_eq!(served(&q, first, &["a", "b", "c"]), ["a", "b", "c"]);
}

#[test]
fn a_person_who_holds_places_waits_behind_one_who_holds_none() {
    let q = Queue::new(3, 10);
    // ada runs two things and asks for two more before bob and eve ask for their first.
    let kept = [
        q.enter("ada", now()).unwrap(),
        q.enter("ada", now()).unwrap(),
    ];
    let last = q.enter("someone", now()).unwrap();
    assert_eq!(
        served(&q, last, &["ada", "ada", "bob", "eve"]),
        ["bob", "eve", "ada", "ada"]
    );
    drop(kept);
    // With nothing running for her any more she is like everybody else.
    let q = Queue::new(1, 10);
    let first = q.enter("someone", now()).unwrap();
    assert_eq!(served(&q, first, &["ada", "bob"]), ["ada", "bob"]);
}

#[test]
fn a_full_queue_refuses_at_once_and_a_wait_ends() {
    let q = Queue::new(1, 1);
    let held = q.enter("ada", now()).unwrap();
    std::thread::scope(|s| {
        let waits = s.spawn(|| q.enter("bob", long()).map(drop));
        until_waiting(&q, 1);
        let asked = Instant::now();
        assert_eq!(q.enter("eve", long()).err(), Some(Refused::Full));
        assert!(asked.elapsed() < Duration::from_secs(5), "it did not wait");
        drop(held);
        assert_eq!(waits.join().unwrap(), Ok(()), "bob had his turn");
    });
    let _held = q.enter("ada", now()).unwrap();
    let soon = Instant::now() + Duration::from_millis(20);
    assert_eq!(q.enter("bob", soon).err(), Some(Refused::TimedOut));
    assert_eq!(
        q.counts().waiting,
        0,
        "whoever gave up does not stand in the queue"
    );
}

#[test]
fn a_queue_with_no_room_to_wait_still_gives_its_free_places() {
    let q = Queue::new(1, 0);
    let held = q.enter("ada", now()).expect("the place is free");
    assert_eq!(q.enter("bob", long()).err(), Some(Refused::Full));
    drop(held);
    assert!(q.enter("bob", now()).is_ok());
}

#[test]
fn a_panic_gives_the_place_back() {
    let q = Queue::new(1, 0);
    let run = q.clone();
    let ended = std::thread::spawn(move || {
        let _place = run.enter("ada", now()).unwrap();
        panic!("the work failed (this panic is part of the test)");
    })
    .join();
    assert!(ended.is_err());
    assert_eq!(q.counts().running, 0);
    assert!(q.enter("bob", now()).is_ok());
}

#[test]
fn a_place_that_comes_free_is_not_lost_when_the_one_it_was_for_gives_up() {
    // Many short waits next to long ones: every long one is served in the end.
    let q = Queue::new(1, 100);
    std::thread::scope(|s| {
        for n in 0..8 {
            let q = &q;
            s.spawn(move || {
                for _ in 0..20 {
                    let soon = Instant::now() + Duration::from_micros(200);
                    drop(q.enter(&format!("short{n}"), soon));
                }
            });
            s.spawn(move || {
                for _ in 0..20 {
                    drop(q.enter(&format!("long{n}"), long()).expect("served"));
                }
            });
        }
    });
    assert_eq!(
        q.counts(),
        Counts {
            running: 0,
            waiting: 0
        }
    );
}
