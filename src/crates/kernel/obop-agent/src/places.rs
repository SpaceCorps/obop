//! How many turns run at once in the whole instance, and who gets the next place (D118).
//!
//! A turn is mostly waiting for the model, but it keeps a thread while it waits, reads and writes
//! the database when it uses a tool, and spends the instance's one key at the model's provider. So
//! the instance has a number of places (`OBOP_AI_TURNS`), on top of the bound of each person
//! ([`crate::chat::MAX_RUNNING_TURNS`]).
//!
//! Two things hold the number. In one server process the queue of `obop-fair-queue` decides who is
//! next: the person with the fewest turns running, and between equals the one who came first. Across
//! server processes on one database each running turn takes one of the numbered places in the shared
//! store: an entry that only one can make. It expires, and the turn renews it before every call to
//! the model, so a process that was killed blocks its places for [`PLACE_TTL_MS`] at most.

use obop_fair_queue::Queue;
use obop_storage::Backend;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How many places an instance has when `OBOP_AI_TURNS` does not say.
pub const DEFAULT_TURNS: usize = 32;
/// The most places the setting may give.
pub const MAX_TURNS: usize = 64;
/// How many sends may wait for a place in one server process; the next is refused at once.
pub const WAITING_MAX: usize = 100;
/// How long a send waits for a place before it is told to try again.
pub const MAX_WAIT: Duration = Duration::from_secs(30);

/// How long a place stays taken when nobody renews or gives it back. Longer than the longest call to
/// the model ([`crate::turn::MODEL_CALL_MAX`]) with the tools of a step after it.
const PLACE_TTL_MS: u64 = 2 * 60 * 1000;
/// How often a send that is next in its own process looks for a place that another one gave back.
const LOOK_AGAIN: Duration = Duration::from_millis(250);

const PREFIX: &str = "ai:turn:place:";

/// The places of the instance, as one server process sees them.
pub struct Places {
    queue: Arc<Queue>,
    wait: Duration,
}

impl Places {
    /// `turns` places (1 to [`MAX_TURNS`]); a send waits up to `wait` for one.
    pub fn new(turns: usize, wait: Duration) -> Self {
        Self {
            queue: Queue::new(turns.clamp(1, MAX_TURNS), WAITING_MAX),
            wait,
        }
    }

    /// A place for one turn of `who`, or `None` when none came free in time (or too many wait
    /// already). The thread sleeps while it waits.
    pub fn take<'a>(&self, b: &'a dyn Backend, who: &str) -> Result<Option<Place<'a>>, String> {
        let until = Instant::now() + self.wait;
        let Ok(mine) = self.queue.enter(who, until) else {
            return Ok(None);
        };
        loop {
            if let Some((key, holder)) = shared(b, self.queue.places())? {
                return Ok(Some(Place {
                    b,
                    key,
                    holder,
                    _mine: mine,
                }));
            }
            // Other processes hold them all.
            if Instant::now() >= until {
                return Ok(None);
            }
            std::thread::sleep(LOOK_AGAIN);
        }
    }

    /// How many turns run and how many sends wait, in this process.
    pub fn counts(&self) -> obop_fair_queue::Counts {
        self.queue.counts()
    }
}

/// Take a free place of the shared store: its key and what this turn wrote into it.
fn shared(b: &dyn Backend, places: usize) -> Result<Option<(String, String)>, String> {
    let taken: HashSet<String> = b.kv_scan(PREFIX)?.into_iter().map(|(k, _)| k).collect();
    for n in 0..places {
        let key = format!("{PREFIX}{n}");
        if taken.contains(&key) {
            continue;
        }
        let holder = uuid::Uuid::now_v7().to_string();
        // Only one process can make the entry; the one that comes second tries the next number.
        if b.kv_put_new(&key, &holder, Some(PLACE_TTL_MS))? {
            return Ok(Some((key, holder)));
        }
    }
    Ok(None)
}

/// The right to run one turn. Given back when it is dropped, whatever ended the turn.
pub struct Place<'a> {
    b: &'a dyn Backend,
    key: String,
    holder: String,
    _mine: obop_fair_queue::Place,
}

impl Place<'_> {
    /// Whether the entry is still the one this turn made: it expires when a process was stopped for
    /// longer than its time (a machine that slept), and another turn may have it since.
    fn is_mine(&self) -> bool {
        self.b
            .kv_get(&self.key)
            .is_ok_and(|v| v.as_deref() == Some(self.holder.as_str()))
    }

    /// Hold the place for another while. Called before every call to the model. A store that does
    /// not answer costs nothing here: the entry runs out later than the call.
    pub fn renew(&self) {
        if self.is_mine() {
            let _ = self.b.kv_put(&self.key, &self.holder, Some(PLACE_TTL_MS));
        }
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        // As for the lease of a chat: a storage fault that the request met must not keep the place.
        obop_storage::fault::allow(|| {
            if self.is_mine()
                && let Err(e) = self.b.kv_delete(&self.key)
            {
                eprintln!(
                    "ai: a place of the instance could not be given back ({e}); it is free again when it expires"
                );
            }
        });
    }
}
