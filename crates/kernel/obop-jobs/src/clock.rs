//! The clock and the jitter of a store. Tests replace both.

use crate::types::{MAX_JITTER_PER_MILLE, Ms};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The time source of a store. The process's own clock is the default (Decision 4: skew costs a
/// rare second run, never a corrupt write, because of the fence).
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> Ms;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> Ms {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }
}

/// A clock that moves only when told to.
pub struct ManualClock(AtomicU64);

impl ManualClock {
    pub fn new(start_ms: Ms) -> ManualClock {
        ManualClock(AtomicU64::new(start_ms))
    }

    pub fn advance_ms(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }

    pub fn set_ms(&self, ms: Ms) {
        self.0.store(ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> Ms {
        self.0.load(Ordering::SeqCst)
    }
}

/// Gives the thousandths of a backoff to take off, 0 to [`MAX_JITTER_PER_MILLE`].
pub type Jitter = Arc<dyn Fn() -> u32 + Send + Sync>;

/// What a store is built with.
#[derive(Clone)]
pub struct Options {
    pub clock: Arc<dyn Clock>,
    pub jitter: Jitter,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            clock: Arc::new(SystemClock),
            jitter: Arc::new(random_jitter),
        }
    }
}

impl Options {
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Options {
        self.clock = clock;
        self
    }

    pub fn with_jitter(mut self, jitter: Jitter) -> Options {
        self.jitter = jitter;
        self
    }
}

fn random_jitter() -> u32 {
    let mut b = [0u8; 4];
    getrandom::fill(&mut b).expect("operating system randomness");
    u32::from_le_bytes(b) % (MAX_JITTER_PER_MILLE + 1)
}
