//! Threads of their own for the commands that wait for something outside obop (D118).
//!
//! Every handler that touches the store runs on tokio's pool of blocking threads, at most 512 of
//! them, and an ordinary request needs one for a few milliseconds. A command that waits for a model's
//! answer needs one for seconds, up to minutes. Here it gets a thread that is not one of the pool's,
//! and ends with it. At most [`MOST`] run at once; the next request waits its turn without a thread.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use tokio::sync::{Semaphore, oneshot};

/// The most of these threads at one time, in this process. More than the assistant's places and its
/// queue together, so that its own queue decides who runs next and not this number.
pub const MOST: usize = 256;

static ROOM: Semaphore = Semaphore::const_new(MOST);
static RUNNING: Mutex<usize> = Mutex::new(0);
static ENDED: Condvar = Condvar::new();

/// Counts the thread as running until it ends, also by a panic.
struct Running;

impl Running {
    fn begin() -> Self {
        *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Self
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        ENDED.notify_all();
    }
}

/// Run `f` on a thread of its own and wait for it without holding one.
pub(crate) async fn run<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let room = ROOM.acquire().await.expect("never closed");
    let (answer, answered) = oneshot::channel();
    // Kept where it can be taken back: a system that has no thread to give must not lose it.
    let work = Arc::new(Mutex::new(Some(f)));
    let take = |w: &Mutex<Option<_>>| w.lock().unwrap_or_else(PoisonError::into_inner).take();
    let mine = work.clone();
    let running = Running::begin();
    let started = std::thread::Builder::new()
        .name("obop-apart".into())
        .spawn(move || {
            let _held = (room, running);
            if let Some(f) = take(&mine) {
                let _ = answer.send(f());
            }
        });
    if let Err(e) = started {
        eprintln!("http: no thread for a command that waits ({e}); it runs among the others");
        let f = take(&work).expect("nobody ran it");
        return tokio::task::spawn_blocking(f)
            .await
            .expect("handler panicked");
    }
    answered.await.expect("handler panicked")
}

/// Wait until none of these threads runs. For an orderly stop, after the server has stopped taking
/// requests: tokio waits for its own blocking threads when its runtime ends, and knows nothing of
/// these.
pub fn wait_until_done() {
    let mut n = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    while *n > 0 {
        n = ENDED.wait(n).unwrap_or_else(PoisonError::into_inner);
    }
}
