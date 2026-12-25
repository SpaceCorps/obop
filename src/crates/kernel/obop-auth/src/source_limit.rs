//! What one network address may try at the sign-in routes. The lockout counts wrong passwords
//! per account, so a client that tries name after name is never stopped by it, and each try costs
//! a password hash (Argon2id, about 19 MiB of memory for a moment). So an address may make only so
//! many wrong tries a minute, and only so many password checks run at once. A sign-up anyone may
//! send costs the same hash, so it takes a place and counts as a try.

use crate::{Auth, token_hash};
use obop_commands::LoginOutcome;
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// Wrong sign-ins and sign-ups one address may make in a window.
pub(crate) const MAX_FAILED_PER_SOURCE: u64 = 20;
/// The window of that count.
pub(crate) const SOURCE_WINDOW_MS: u64 = 60_000;
/// Password checks one address may have running at once in a process.
pub(crate) const MAX_CHECKS_PER_SOURCE: usize = 8;
/// Password checks the sign-in routes may have running at once in a process.
pub(crate) const MAX_CHECKS: usize = 16;

const TOO_MANY: &str = "too many attempts, try again in a minute";

/// The password checks that are running, by address.
#[derive(Default)]
pub(crate) struct Gate {
    running: Mutex<HashMap<String, usize>>,
}

/// One running check; its place is given back when it is dropped.
pub struct Slot<'a> {
    gate: &'a Gate,
    source: String,
}

impl Gate {
    /// A place for one more check from `source`, or `None` when there are too many.
    pub(crate) fn enter(&self, source: &str) -> Option<Slot<'_>> {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        let all: usize = running.values().sum();
        let mine = running.get(source).copied().unwrap_or(0);
        if all >= MAX_CHECKS || mine >= MAX_CHECKS_PER_SOURCE {
            return None;
        }
        running.insert(source.to_string(), mine + 1);
        Some(Slot {
            gate: self,
            source: source.to_string(),
        })
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut running = self
            .gate
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = running.get_mut(&self.source) {
            *n -= 1;
            if *n == 0 {
                running.remove(&self.source);
            }
        }
    }
}

impl Auth {
    /// A place at the gate of the sign-in for the password hashes of a sign-up anyone may send,
    /// for a client at `source`: the try counts with the wrong sign-ins of the address, and the
    /// place is held until the value is dropped. A call with no address has no limit and takes
    /// none.
    pub fn sign_up_place(&self, source: &str) -> Result<Option<Slot<'_>>, String> {
        if source.is_empty() {
            return Ok(None);
        }
        let Some(slot) = self.checks.enter(source) else {
            return Err(TOO_MANY.into());
        };
        // Counted before the work, so tries at the same moment do not all pass. There is no
        // account to lock, so a count the store will not give refuses the try.
        let key = format!("auth.fail-from:{}", token_hash(source));
        let tries = self.backend.counter_add(&key, SOURCE_WINDOW_MS, false);
        if tries.unwrap_or(u64::MAX) > MAX_FAILED_PER_SOURCE {
            return Err(TOO_MANY.into());
        }
        Ok(Some(slot))
    }

    /// An account from a sign-up anyone may send (the forum's), for a client at `source`: no
    /// groups. It costs a password hash, so it takes its place with [`Auth::sign_up_place`].
    pub fn create_user_from(
        &self,
        source: &str,
        username: &str,
        password: &str,
    ) -> Result<(), String> {
        let _place = self.sign_up_place(source)?;
        self.create_user(username, password, &[])
    }

    /// The sign-in step of a client at `source`. A call with no address (not over a socket) has
    /// no limit of its own. Only wrong tries are counted, so an office behind one address can
    /// sign in as often as it likes.
    pub(crate) fn login_step_limited(
        &self,
        source: &str,
        username: &str,
        password: &str,
    ) -> Result<LoginOutcome, String> {
        if source.is_empty() {
            return self.login_step_impl(username, password);
        }
        let key = format!("auth.fail-from:{}", token_hash(source));
        // A count the store will not give does not lock everyone out: the lockout of the account,
        // which fails closed, still holds.
        if self.backend.counter_get(&key).unwrap_or(0) >= MAX_FAILED_PER_SOURCE {
            return Err(TOO_MANY.into());
        }
        let Some(_slot) = self.checks.enter(source) else {
            return Err(TOO_MANY.into());
        };
        let done = self.login_step_impl(username, password);
        if matches!(&done, Err(e) if e.starts_with("invalid ")) {
            let _ = self.backend.counter_add(&key, SOURCE_WINDOW_MS, false);
        }
        done
    }
}
