//! A cap on how many things run at once, with a queue in front of it that is fair between people.
//!
//! Whoever wants to run asks for a place ([`Queue::enter`]) and gives it back by dropping it. When
//! every place is taken the caller waits, and the next free place goes to the waiting person who
//! holds the fewest places now, and between equals to the one who came first. So somebody who has
//! three things running does not take the place of a person who has none, however fast they ask.
//!
//! Both the number that wait and the time they wait are bounded: a caller that comes when the queue
//! is full, or whose time is up, is told so and runs nothing.
//!
//! The queue is one process's own. It knows no storage and no network, and takes no dependency.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Instant;

/// The queue: a number of places, and who waits for one.
pub struct Queue {
    places: usize,
    waiting_max: usize,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// How many places each person holds. Nobody is listed with none.
    held: HashMap<String, usize>,
    /// The places held, by everybody.
    running: usize,
    /// Who waits: the ticket (in order of arrival) and the person.
    waiting: Vec<(u64, String)>,
    next_ticket: u64,
}

impl State {
    /// The ticket that the next free place belongs to.
    fn first(&self) -> Option<u64> {
        self.waiting
            .iter()
            .min_by_key(|(ticket, who)| (self.held.get(who).copied().unwrap_or(0), *ticket))
            .map(|(ticket, _)| *ticket)
    }
}

/// Why no place was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// As many are waiting already as may wait.
    Full,
    /// No place came free in time.
    TimedOut,
}

/// How many run and how many wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub running: usize,
    pub waiting: usize,
}

impl Queue {
    /// A queue with `places` (at least one) and room for `waiting_max` callers that wait.
    pub fn new(places: usize, waiting_max: usize) -> Arc<Self> {
        Arc::new(Self {
            places: places.max(1),
            waiting_max,
            state: Mutex::default(),
            changed: Condvar::new(),
        })
    }

    pub fn places(&self) -> usize {
        self.places
    }

    pub fn counts(&self) -> Counts {
        let s = self.lock();
        Counts {
            running: s.running,
            waiting: s.waiting.len(),
        }
    }

    /// Take a place for `who`, waiting for one until `until`. The calling thread sleeps meanwhile.
    pub fn enter(self: &Arc<Self>, who: &str, until: Instant) -> Result<Place, Refused> {
        let mut s = self.lock();
        if s.running >= self.places && s.waiting.len() >= self.waiting_max {
            return Err(Refused::Full);
        }
        let ticket = s.next_ticket;
        s.next_ticket += 1;
        s.waiting.push((ticket, who.to_string()));
        loop {
            if s.running < self.places && s.first() == Some(ticket) {
                s.waiting.retain(|(t, _)| *t != ticket);
                s.running += 1;
                *s.held.entry(who.to_string()).or_insert(0) += 1;
                let more = s.running < self.places && !s.waiting.is_empty();
                drop(s);
                if more {
                    self.changed.notify_all();
                }
                return Ok(Place {
                    queue: self.clone(),
                    who: who.to_string(),
                });
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                s.waiting.retain(|(t, _)| *t != ticket);
                drop(s);
                // The free place may have been this ticket's to take: the next in line looks again.
                self.changed.notify_all();
                return Err(Refused::TimedOut);
            }
            s = self
                .changed
                .wait_timeout(s, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }

    /// The state is plain counters that every holder leaves whole, so a thread that panicked while
    /// it held the lock has not left it half changed.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The right to run. Given back when it is dropped, also by a panic.
pub struct Place {
    queue: Arc<Queue>,
    who: String,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut s = self.queue.lock();
        s.running = s.running.saturating_sub(1);
        if let Some(n) = s.held.get_mut(&self.who) {
            *n -= 1;
            if *n == 0 {
                s.held.remove(&self.who);
            }
        }
        drop(s);
        self.queue.changed.notify_all();
    }
}
