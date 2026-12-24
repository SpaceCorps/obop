//! Making an instance real, and tearing it down, so that no failure leaves a customer paying for
//! nothing (D110; audit BIL2, BIL3, SGN2, PRX2, PRX5).
//!
//! What a customer who has paid can count on:
//!
//! * A failed attempt cleans up after itself (the provisioner's half and the AI key, both
//!   idempotent) and is tried again: three attempts in the thread that started it, 0 s, 20 s and
//!   60 s apart, then three more at 5, 15 and 45 minutes, each started by the reconciler. The
//!   instance stays `provisioning` ("Setting up your instance") the whole time.
//! * Six failures in all end it: the subscription is cancelled, the record says `failed` with
//!   `refund_due`, and one `ALERT` line goes to stderr. The control plane never refunds by
//!   itself; an operator refunds the first payment in the Stripe Dashboard.
//! * All of it is state on the record (`provision_attempts`, `next_attempt_at`, `lease_until`),
//!   so a restart, or a thread that panicked, loses nothing: whoever finds a `provisioning` or
//!   `deleting` record whose lease ran out takes it up again, as a failed attempt.
//! * An instance without a subscription (a free trial, or the free mode of local development) is
//!   not retried: it fails at once and the person deletes it. An attempt that a restart cut off is
//!   not such a failure: it is made again, for these too.
//!
//! The reason a set-up failed is kept on the record in `failure` (secrets taken out) and in the
//! log. The customer sees a neutral sentence in `error`, never the provisioner's own text.

use crate::alerts::told;
use crate::{Platform, TABLE, now, provision, status_of, subscribe};
use obop_storage::Fields;
use serde_json::Value as J;
use std::sync::Arc;
use std::time::Duration;

/// Attempts at setting an instance up, in all, before it is given up.
pub const MAX_ATTEMPTS: u64 = 6;
/// How long an instance may wait for its payment before its name is given back. Stripe's own
/// Checkout link lives 24 hours.
pub const AWAITING_PAYMENT_MAX_AGE_SECS: u64 = 48 * 3600;
/// How long an instance whose checkout has completed (its record holds a Stripe subscription)
/// may wait for the money. A bank debit settles in days and its failure is reported later still,
/// and Stripe sends a webhook again for days when the control plane did not answer it (it was
/// down, or its signing secret was wrong until somebody fixed it). The 48 hours of an instance
/// that has no subscription would delete an instance whose customer has paid and cancel the
/// subscription behind their back (integration review F1). At this limit the name is given back
/// and the subscription is ended by the reconciler, and an alert says that Stripe has to be
/// looked at.
pub const AWAITING_PAYMENT_WITH_SUBSCRIPTION_MAX_AGE_SECS: u64 = 21 * 24 * 3600;

/// Why an attempt counts as failed when the process stopped in the middle of it. Nobody refused
/// anything, so it is made again whoever pays (`attempt_failed`).
const INTERRUPTED: &str = "the attempt before was interrupted";
/// The phase text while a set-up is being retried.
pub const RETRYING: &str = "Setting up your instance";
/// What a customer reads when a paid set-up was given up and the subscription is cancelled.
pub const SETUP_FAILED_REFUNDED: &str = "Setup failed. Your subscription was cancelled, so nothing more is charged. The first payment has to be refunded by the operator; this is flagged.";
/// The same, while the cancellation itself is still being retried.
pub const SETUP_FAILED_CANCELLING: &str = "Setup failed. Your subscription is being cancelled, so nothing more is charged. The first payment has to be refunded by the operator; this is flagged.";
/// What a customer reads when an instance that was never charged could not be set up.
pub const SETUP_FAILED: &str = "Setup failed. Delete this instance and create it again.";
/// What a customer reads when a deletion failed (it can be asked for again).
pub const DELETE_FAILED: &str = "Deleting failed. Try again in a few minutes.";

/// When the attempts happen. The default is the one of `docs/DEPLOY.md`; tests use `instant`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Seconds to wait before attempt 1, 2 and 3, which one thread runs one after the other.
    pub quick: [u64; 3],
    /// Seconds to wait after a failed attempt 3, 4 and 5 before the next one, which the
    /// reconciler starts.
    pub slow: [u64; 3],
    /// Seconds a set-up or a deletion counts as alive after its last sign of life (starting, or
    /// reporting a phase). A lease that ran out with no thread behind it means the process
    /// stopped.
    pub lease: u64,
}

impl Default for RetryPolicy {
    fn default() -> RetryPolicy {
        RetryPolicy {
            quick: [0, 20, 60],
            slow: [5 * 60, 15 * 60, 45 * 60],
            lease: 300,
        }
    }
}

impl RetryPolicy {
    /// No waiting at all: every attempt follows the last at once, in one thread. For tests.
    pub fn instant() -> RetryPolicy {
        RetryPolicy {
            quick: [0; 3],
            slow: [0; 3],
            lease: 300,
        }
    }

    /// Seconds to wait before the attempt that follows the `failed`-th failed one.
    pub fn delay_after(&self, failed: u64) -> u64 {
        match failed {
            0 => self.quick[0],
            1 | 2 => self.quick[failed as usize],
            n => self.slow[((n - 3) as usize).min(2)],
        }
    }
}

/// Take what looks like a secret out of a text before it is stored, logged or shown: the value
/// of a `NAME=value` whose name says key, token, secret, password, credential, DSN or database
/// URL, also when the value is in quotes and holds spaces (`password="two words"`) or is a JSON
/// member (`"api_key": "a b"`); the password of a URL; whatever follows `Bearer`; and anything
/// that carries the prefix of one of our own or Stripe's secrets. A value that is not in quotes
/// may hold spaces too, and nothing says where it ends: everything up to the next option
/// (`--env`) or the next `NAME=value` goes with it, which is the safe way to be wrong. Control
/// characters go, and the text is cut at 500 characters.
pub fn redact(s: &str) -> String {
    let s = mask_quoted(s);
    let mut out: Vec<String> = Vec::new();
    let mut mask_next = false;
    let mut in_secret = false;
    for w in s.split_whitespace() {
        if in_secret && !starts_anew(w) {
            continue;
        }
        // A value in quotes is masked already, and is known to have ended.
        in_secret = secret_value(w).is_some_and(|v| !v.starts_with(MASK));
        if std::mem::take(&mut mask_next) {
            out.push("…".into());
            continue;
        }
        if w.eq_ignore_ascii_case("bearer") || w.eq_ignore_ascii_case("bearer:") {
            mask_next = true;
            out.push(w.into());
            continue;
        }
        out.push(redact_word(w));
    }
    out.join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(500)
        .collect()
}

/// Prefixes that mark a secret wherever they appear in a word.
const SECRET_MARKS: [&str; 9] = [
    "sk-", "sk_live_", "sk_test_", "rk_live_", "rk_test_", "whsec_", "obu_", "obop_", "pk_live_",
];

fn secret_name(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n.ends_with("KEY")
        || n.ends_with("TOKEN")
        || n.ends_with("SECRET")
        || n.ends_with("PASSWORD")
        || n.ends_with("PASSWD")
        || n.ends_with("CREDENTIALS")
        || n.ends_with("CREDENTIAL")
        || n.ends_with("DSN")
        || n.ends_with("DATABASE_URL")
        || n == "AUTHORIZATION"
}

/// What stands where a secret was.
const MASK: &str = "…";

/// The name at the end of `s`: its last letters, digits and underscores.
fn name_at_end(s: &str) -> &str {
    let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    s.rfind(|c| !is_name(c)).map_or(s, |i| {
        &s[i + s[i..].chars().next().map_or(1, char::len_utf8)..]
    })
}

/// The value of the word `w` when it is a `NAME=value` whose name says that it is a secret.
fn secret_value(w: &str) -> Option<&str> {
    let (before, value) = w.split_once('=')?;
    let name = name_at_end(before);
    (!name.is_empty() && secret_name(name)).then_some(value)
}

/// Whether the word `w` cannot belong to a value that began before it: an option (`--env`) or
/// another setting (`NAME=value`; the `==` at the end of a base64 text is none).
fn starts_anew(w: &str) -> bool {
    let option = w
        .strip_prefix("--")
        .is_some_and(|o| o.starts_with(|c: char| c.is_ascii_alphabetic()));
    let setting = w.split_once('=').is_some_and(|(before, value)| {
        !name_at_end(before).is_empty() && !value.is_empty() && !value.starts_with('=')
    });
    option || setting
}

/// Take the quoted value of a secret-named setting or JSON member out of `s`. The word by word
/// pass below cannot see where such a value ends, because the value may hold spaces, so this
/// runs first. The value goes with its quotes (`password="a b"` becomes `password=…`, and
/// `"api_key": "a b"` becomes `"api_key": …`); an escaped quote does not end it, and one that
/// is never closed takes the rest of the text, which is the safe way to be wrong.
fn mask_quoted(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        out.push(c);
        i += 1;
        if c != '=' && c != ':' {
            continue;
        }
        // The name ends where the separator is, or just before the quote that closes a JSON key.
        let mut end = i - 1;
        if end > 0 && matches!(chars[end - 1], '"' | '\'') {
            end -= 1;
        }
        let name: String = chars[..end]
            .iter()
            .rev()
            .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if name.is_empty() || !secret_name(&name) {
            continue;
        }
        let mut value = i;
        while value < chars.len() && matches!(chars[value], ' ' | '\t') {
            value += 1;
        }
        let Some(&quote) = chars.get(value).filter(|q| matches!(**q, '"' | '\'')) else {
            continue;
        };
        out.extend(&chars[i..value]);
        let mut at = value + 1;
        while at < chars.len() && chars[at] != quote {
            // A backslash takes the character after it along.
            at += if chars[at] == '\\' { 2 } else { 1 };
        }
        // `at` is the closing quote, or past the end when there is none.
        out.push('…');
        i = (at + 1).min(chars.len());
    }
    out
}

fn redact_word(w: &str) -> String {
    // NAME=value, with the value cut off where the name's secret says so.
    if let Some(value) = secret_value(w) {
        let tail = if w.ends_with(['"', '\'']) {
            &w[w.len() - 1..]
        } else {
            ""
        };
        return format!("{}{MASK}{tail}", &w[..w.len() - value.len()]);
    }
    // scheme://user:password@host
    if let Some(i) = w.find("://") {
        let rest = &w[i + 3..];
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        if let Some(at) = rest[..end].rfind('@') {
            return format!("{}://…@{}", &w[..i], &rest[at + 1..]);
        }
    }
    if let Some(mark) = SECRET_MARKS.iter().find(|m| w.contains(**m)) {
        return format!("{mark}…");
    }
    w.to_string()
}

/// A claim on an instance: while it lives, this process is the one working on the instance, and
/// no other thread of it (the reconciler, a second delete) starts the same work.
pub(crate) struct Claim {
    platform: Arc<Platform>,
    id: String,
    /// The record carried a lease that had run out: an earlier attempt or deletion never wrote
    /// its end (the process stopped, or the thread panicked).
    pub(crate) interrupted: bool,
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.platform
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.id);
    }
}

/// Run a store call from a thread that has nobody to answer: a busy store means "later", not
/// "no" (D74), so the call is waited out, up to about a minute.
fn patient<T>(f: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    obop_storage::fault::patiently(60, Duration::from_secs(1), f)
}

/// What a failed attempt leaves to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Next {
    /// This thread tries again after this many seconds.
    Again(u64),
    /// The reconciler tries again when the time comes.
    Later,
    /// Nothing more: the instance is `failed`.
    Over,
}

/// When an instance that waits for its payment gives its name back: 48 hours after its payment
/// page was made (Stripe's lives for 24), or, once a page was finished, 21 days after the instance
/// was made. A person who asks for page after page has the 21 days in all. `None` for a record that does not say when it was made.
fn unpaid_until(f: &Fields) -> Option<u64> {
    let num = |k: &str| f.get(k).and_then(J::as_u64).unwrap_or(0);
    let made = Some(num("created_at")).filter(|t| *t > 0)?;
    let last = made + AWAITING_PAYMENT_WITH_SUBSCRIPTION_MAX_AGE_SECS;
    let waits_for_money = f
        .get("stripe_subscription")
        .and_then(J::as_str)
        .is_some_and(|s| !s.is_empty());
    if waits_for_money {
        return Some(last);
    }
    Some(last.min(made.max(num("checkout_at")) + AWAITING_PAYMENT_MAX_AGE_SECS))
}

impl Platform {
    /// Seconds since the epoch, by the clock the control plane works by: the real one, unless a
    /// test set another with `set_clock`. Every time on a record that recovery reads comes from
    /// here.
    pub fn clock(&self) -> u64 {
        match self.clock_at.load(std::sync::atomic::Ordering::Relaxed) {
            0 => now(),
            t => t,
        }
    }

    /// Fix the clock at `secs` (0 gives the real one back). For tests.
    pub fn set_clock(&self, secs: u64) {
        self.clock_at
            .store(secs, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn retry_policy(&self) -> RetryPolicy {
        self.retry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn set_retry_policy(&self, p: RetryPolicy) {
        *self
            .retry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = p;
    }

    /// The `ALERT` lines this control plane printed, oldest first.
    pub fn alerts(&self) -> Vec<String> {
        self.alerts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Write an `ALERT obop-platform:` line (the one formatter of `alerts.rs`), keep a copy for
    /// the tests, which cannot read the thread of a recovery run, and tell the operator's address
    /// the sentence `told` (one of `alerts::told`).
    pub(crate) fn alert(&self, told: &'static str, what: String) {
        let line = crate::alerts::alert(&what);
        self.counts.alert(told);
        self.tell(told);
        let mut a = self
            .alerts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if a.len() >= 100 {
            a.remove(0);
        }
        a.push(line);
    }

    pub(crate) fn is_active(&self, id: &str) -> bool {
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(id)
    }

    /// Take the instance for this thread, or `None` when another thread or process has it, or
    /// the record is no longer in `status`. The lease is written under the cross-process lock.
    pub(crate) fn claim(self: &Arc<Self>, id: &str, status: &str) -> Option<Claim> {
        let _g = patient(|| self.backend.lock("platform.instances")).ok()?;
        let f = patient(|| self.backend.get(TABLE, id)).ok()??;
        if f.get("status").and_then(J::as_str) != Some(status) {
            return None;
        }
        let at = self.clock();
        let lease = f.get("lease_until").and_then(J::as_u64).unwrap_or(0);
        if lease > at {
            return None;
        }
        if !self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_string())
        {
            return None;
        }
        let mut p = Fields::new();
        p.insert(
            "lease_until".into(),
            J::from(at + self.retry_policy().lease),
        );
        if status == "provisioning" {
            p.insert("attempt_started_at".into(), J::from(at));
            p.insert("next_attempt_at".into(), J::from(0u64));
        }
        if patient(|| self.backend.update(TABLE, id, &p)).is_err() {
            self.active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(id);
            return None;
        }
        Some(Claim {
            platform: self.clone(),
            id: id.to_string(),
            interrupted: lease > 0,
        })
    }

    // ---- setting an instance up -----------------------------------------------------------

    /// Start the work for a record that is `provisioning`: a thread of its own, which takes the
    /// claim and runs the attempts.
    pub(crate) fn spawn_provision(self: &Arc<Self>, id: &str) {
        let (me, id) = (self.clone(), id.to_string());
        std::thread::spawn(move || me.run_provisioning(&id));
    }

    fn run_provisioning(self: &Arc<Self>, id: &str) {
        let Some(claim) = self.claim(id, "provisioning") else {
            return;
        };
        let mut interrupted = claim.interrupted;
        loop {
            let outcome = if std::mem::take(&mut interrupted) {
                Err(INTERRUPTED.to_string())
            } else {
                self.attempt(id)
            };
            match outcome {
                Ok(p) => {
                    self.provisioned(id, p);
                    return;
                }
                Err(e) => match self.attempt_failed(id, &e) {
                    Next::Again(secs) => {
                        if secs > 0 {
                            std::thread::sleep(Duration::from_secs(secs));
                        }
                        // The wait was long and the record may have moved on (the subscription
                        // ended and the instance is suspended): no key and no service are made
                        // for an instance that is no longer being set up (audit BIL3, PRX5).
                        if !self.still_provisioning(id) {
                            return;
                        }
                    }
                    Next::Later | Next::Over => return,
                },
            }
        }
    }

    /// Whether the record is still `provisioning`. When it is not, the work ends here: what the
    /// last attempt made was cleaned up when it failed, so what is left is the sign of life
    /// (the phase text and the lease), which is taken off so that the record does not claim that
    /// work is under way. A record that cannot be read is left as it is: the lease runs out and
    /// the reconciler takes the instance up again.
    pub(crate) fn still_provisioning(&self, id: &str) -> bool {
        let Ok(Some(f)) = patient(|| self.backend.get(TABLE, id)) else {
            return false;
        };
        if f.get("status").and_then(J::as_str) == Some("provisioning") {
            return true;
        }
        let mut p = Fields::new();
        p.insert("phase".into(), J::from(""));
        p.insert("lease_until".into(), J::from(0u64));
        p.insert("next_attempt_at".into(), J::from(0u64));
        p.insert("attempt_started_at".into(), J::from(0u64));
        // Nothing is set up from this record any more, so the hash chosen for the administrator of
        // the instance has nothing left to do.
        p.insert("admin_hash".into(), J::from(""));
        self.finish_record(id, &p);
        false
    }

    /// One attempt. A provisioner that panics is a failed attempt like any other.
    fn attempt(&self, id: &str) -> Result<provision::Provisioned, String> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.provision(id)))
            .unwrap_or_else(|_| Err("the provisioner stopped unexpectedly".into()))
    }

    pub(crate) fn provisioned(&self, id: &str, p: provision::Provisioned) {
        let mut patch = Fields::new();
        patch.insert("phase".into(), J::from(""));
        patch.insert("error".into(), J::from(""));
        patch.insert("failure".into(), J::from(""));
        patch.insert("url".into(), J::from(p.url));
        patch.insert("external_id".into(), J::from(p.external_id));
        patch.insert("lease_until".into(), J::from(0u64));
        patch.insert("attempt_started_at".into(), J::from(0u64));
        patch.insert("next_attempt_at".into(), J::from(0u64));
        // The instance is `running` only if it is still `provisioning` at the moment of the
        // write, by compare-and-set: an end of the subscription (`suspended`) that lands between
        // a read and a write is not overwritten, whichever lock the event takes. The service
        // exists either way, so what the set-up made (its address and its provider id, which a
        // later teardown needs) is written whatever became of the status.
        let mut running = patch.clone();
        running.insert("status".into(), J::from("running"));
        // The password hash an account with no password of its own chose for the instance has done
        // its work: the service holds it now (`Platform::instance_admin_hash`). It goes with the
        // status and not before: a record that is still `provisioning` is set up again with it.
        running.insert("admin_hash".into(), J::from(""));
        if self.finish_record_if(id, &running, &[("status", J::from("provisioning"))]) {
            return;
        }
        self.finish_record(id, &patch);
        // An instance whose subscription ended while it was being set up stays what it became.
        // The end of the subscription asked for a block while this attempt had made no key yet,
        // so the block found nothing to do: the key made since is blocked here (the call to the
        // proxy is a network call, so no lock is held).
        let status = patient(|| self.backend.get(TABLE, id))
            .ok()
            .flatten()
            .and_then(|f| f.get("status").and_then(J::as_str).map(String::from))
            .unwrap_or_default();
        if !matches!(status.as_str(), "" | "provisioning") {
            let mut done = Fields::new();
            done.insert("admin_hash".into(), J::from(""));
            self.finish_record(id, &done);
        }
        if status == "suspended" {
            self.sync_key(id, "block");
        }
    }

    /// An attempt failed: clean up after it, count it, and decide what comes next.
    ///
    /// Only a record that is still `provisioning` is the set-up's to change. One that is not (the
    /// customer ended the subscription while the attempt ran, so it is `suspended`) is left as
    /// the event made it: the failure is not a failed set-up of a paid instance, so there is no
    /// `failed`, no refund flag and no alert, and no second attempt. What the attempt made on the
    /// provider's side is removed. Its key too, except when the attempt stopped on purpose before
    /// the provisioner was asked (`NO_LONGER_SET_UP`): that key was given its fate (blocked, or
    /// deleted) where it was made, and stays as it is.
    pub(crate) fn attempt_failed(self: &Arc<Self>, id: &str, reason: &str) -> Next {
        // Read before the text is redacted: these are decisions, not messages.
        let stopped_on_purpose = reason == crate::NO_LONGER_SET_UP;
        let interrupted = reason == INTERRUPTED;
        let reason = redact(reason);
        let Ok(Some(f)) = patient(|| self.backend.get(TABLE, id)) else {
            return Next::Over;
        };
        let status = status_of(&f);
        if status != "provisioning" {
            if stopped_on_purpose {
                self.clean_up_service(id);
            } else {
                self.clean_up_attempt(id);
            }
            return self.left_alone(id, status, &reason);
        }
        let n = f.get("provision_attempts").and_then(J::as_u64).unwrap_or(0) + 1;
        let paid = !f
            .get("stripe_subscription")
            .and_then(J::as_str)
            .unwrap_or("")
            .is_empty();
        eprintln!("platform: setting up instance {id} failed (attempt {n}): {reason}");
        self.counts.attempt_failed(paid);
        self.clean_up_attempt(id);
        let policy = self.retry_policy();
        let at = self.clock();
        let mut p = Fields::new();
        p.insert("provision_attempts".into(), J::from(n));
        p.insert("failure".into(), J::from(reason.as_str()));
        p.insert("attempt_started_at".into(), J::from(0u64));
        // Every write below is made only while the record is still `provisioning`: the
        // subscription can end during the clean-up, and the record is then the customer's.
        let still = [("status", J::from("provisioning"))];
        // A set-up nobody pays for is not tried again when it fails; one that a restart cut off
        // has not failed, and a deploy of the control plane is such a restart.
        if (paid || interrupted) && n < MAX_ATTEMPTS {
            let delay = policy.delay_after(n);
            p.insert("phase".into(), J::from(RETRYING));
            p.insert("error".into(), J::from(""));
            if n < 3 || delay == 0 {
                // This thread goes on; its lease covers the wait.
                p.insert("lease_until".into(), J::from(at + delay + policy.lease));
                p.insert("next_attempt_at".into(), J::from(0u64));
                if !self.finish_record_if(id, &p, &still) {
                    return self.left_alone(id, "no longer provisioning", &reason);
                }
                return Next::Again(delay);
            }
            p.insert("lease_until".into(), J::from(0u64));
            p.insert("next_attempt_at".into(), J::from(at + delay));
            if !self.finish_record_if(id, &p, &still) {
                return self.left_alone(id, "no longer provisioning", &reason);
            }
            return Next::Later;
        }
        // The last attempt. The end of the set-up, the refund and the debt of ending the
        // subscription are written in one step, and the subscription is ended after it: Stripe
        // reports that end within a second, and the report must find the set-up given up and not
        // still under way.
        p.insert("status".into(), J::from("failed"));
        p.insert("phase".into(), J::from(""));
        p.insert("lease_until".into(), J::from(0u64));
        p.insert("next_attempt_at".into(), J::from(0u64));
        p.insert("refund_due".into(), J::from(paid));
        // No attempt is left: the hash chosen for the instance's administrator is not needed.
        p.insert("admin_hash".into(), J::from(""));
        p.insert(
            "error".into(),
            J::from(if paid {
                SETUP_FAILED_CANCELLING
            } else {
                SETUP_FAILED
            }),
        );
        if paid {
            let sub = f["stripe_subscription"].as_str().unwrap_or("");
            p.insert("refund_for".into(), J::from(sub));
            p.insert("refund_flagged_at".into(), J::from(at));
            p.insert("billing_sync".into(), J::from("cancel"));
            p.insert("billing_sync_since".into(), J::from(at));
        }
        if !self.finish_record_if(id, &p, &still) {
            return self.left_alone(id, "no longer provisioning", &reason);
        }
        self.counts.setup_failed(paid);
        if paid {
            // Its success puts "was cancelled" in the place of "is being cancelled".
            let cancelled = self.cancel_subscription(id);
            self.alert(
                told::PAID_SETUP_FAILED,
                format!(
                    "paid instance {id} could not be set up; subscription {}; refund due",
                    if cancelled {
                        "cancelled"
                    } else {
                        "cancel pending"
                    }
                ),
            );
        }
        Next::Over
    }

    /// The record is no longer `provisioning` (`status`): the subscription ended while the
    /// attempt ran, or the record moved on under it. What the record says is an event's or the
    /// customer's, not the set-up's: the sign of life (phase text and lease) is taken off and
    /// nothing else is written, so the record keeps the status it was given.
    fn left_alone(&self, id: &str, status: &str, reason: &str) -> Next {
        eprintln!(
            "platform: the set-up of instance {id} stopped ({reason}); the record is {status}, changed by an event or by the customer and not by the set-up, so nothing is written"
        );
        self.still_provisioning(id);
        Next::Over
    }

    /// Whatever a failed attempt left: the provisioner's half (a service, a database; the
    /// provisioner's `delete` takes away what was made for this record and is safe on what does
    /// not exist) and the AI key. A key the proxy would not delete is remembered and retried by
    /// the reconciler.
    fn clean_up_attempt(&self, id: &str) {
        self.clean_up_service(id);
        self.drop_key(id);
    }

    fn clean_up_service(&self, id: &str) {
        let Ok(Some(f)) = patient(|| self.backend.get(TABLE, id)) else {
            return;
        };
        let g = |k: &str| f.get(k).and_then(J::as_str).unwrap_or("").to_string();
        let (slug, ext) = (g("slug"), g("external_id"));
        if let Err(e) = self.provisioner.delete(id, &slug, &ext, &|_| {}) {
            eprintln!(
                "platform: cleaning up after a failed set-up of instance {id}: {}",
                redact(&e)
            );
        }
    }

    // ---- tearing an instance down ---------------------------------------------------------

    pub(crate) fn spawn_delete(self: &Arc<Self>, id: &str) {
        let (me, id) = (self.clone(), id.to_string());
        std::thread::spawn(move || me.run_deletion(&id));
    }

    pub(crate) fn run_deletion(self: &Arc<Self>, id: &str) {
        let Some(_claim) = self.claim(id, "deleting") else {
            return;
        };
        let Ok(Some(f)) = patient(|| self.backend.get(TABLE, id)) else {
            return;
        };
        let g = |k: &str| f.get(k).and_then(J::as_str).unwrap_or("").to_string();
        let (slug, ext) = (g("slug"), g("external_id"));
        // The shortcut for an instance that was never paid for holds only while the record still
        // shows that nothing was made for it: whatever a set-up left on it since the flag was
        // written (a service, a key, an attempt) is torn down, not skipped. The provisioner's
        // `delete` is safe on what does not exist.
        let never_started = f
            .get("delete_never_started")
            .and_then(J::as_bool)
            .unwrap_or(false)
            && ext.is_empty()
            && g("ai_key_id").is_empty()
            && f.get("provision_attempts").and_then(J::as_u64).unwrap_or(0) == 0;
        let report = |ph: &str| self.set_phase(id, ph);
        let torn = if never_started {
            Ok(())
        } else {
            self.provisioner.delete(id, &slug, &ext, &report)
        };
        let mut patch = Fields::new();
        patch.insert("phase".into(), J::from(""));
        patch.insert("lease_until".into(), J::from(0u64));
        let deleted = torn.is_ok();
        match torn {
            Ok(()) => {
                // The key and the subscription end with the instance (D110). What is owed is
                // written in the same step as the end, so a stop between the two leaves a
                // record the reconciler finishes. It is decided on the record as it is when the
                // service is gone, not as it was when the deletion began: a payment that arrives
                // meanwhile stores its subscription, and one that is not seen here is never
                // ended. The write is a compare-and-set on the ids it was decided from, so one
                // that lands between the read and the write is seen at the next round.
                let mut written = false;
                for _ in 0..5 {
                    let Ok(Some(now)) = patient(|| self.backend.get(TABLE, id)) else {
                        return;
                    };
                    if now.get("status").and_then(J::as_str) != Some("deleting") {
                        return;
                    }
                    let held = |k: &str| {
                        now.get(k)
                            .and_then(J::as_str)
                            .is_some_and(|v| !v.is_empty())
                    };
                    let mut p = patch.clone();
                    p.insert("status".into(), J::from("deleted"));
                    p.insert("admin_hash".into(), J::from(""));
                    let seen = |k: &str| now.get(k).cloned().unwrap_or(J::Null);
                    let mut expect = vec![
                        ("status", J::from("deleting")),
                        ("ai_key_id", seen("ai_key_id")),
                        ("stripe_subscription", seen("stripe_subscription")),
                        ("stripe_checkout", seen("stripe_checkout")),
                    ];
                    if held("ai_key_id") {
                        self.owe_key(&now, "delete", &mut p, &mut expect);
                    }
                    self.owe_the_end(&now, &mut p);
                    if self.finish_record_if(id, &p, &expect) {
                        written = true;
                        break;
                    }
                }
                if !written {
                    // The record kept changing, or the store did not answer: it is still
                    // `deleting`, and the reconciler takes the deletion up again.
                    return;
                }
            }
            Err(e) => {
                let e = redact(&e);
                eprintln!("platform: deleting instance {id} failed: {e}");
                patch.insert("status".into(), J::from("failed"));
                patch.insert("failure".into(), J::from(e));
                patch.insert("error".into(), J::from(DELETE_FAILED));
                patch.insert("admin_hash".into(), J::from(""));
                self.finish_record(id, &patch);
                // The record says `failed`, as after a set-up that was cleaned up, so nothing
                // else tells that something was left standing.
                self.alert(
                    told::DELETION_FAILED,
                    format!("instance {id} could not be deleted: its service or its database may still be there, and a subscription behind it may not be ended"),
                );
            }
        }
        if deleted {
            self.apply_key(id);
            // The page first: a payment on it in the last moment brings a subscription along.
            self.close_page(id);
            self.cancel_subscription(id);
            self.after_deletion(&g("owner"));
        }
    }

    /// What the end of the instance with the record `f` leaves to do at Stripe, written in the
    /// step `p` that ends it: its subscription ends, and its payment page is closed.
    fn owe_the_end(&self, f: &Fields, p: &mut Fields) {
        let at = self.clock();
        p.insert("deleted_at".into(), J::from(at));
        for (holds, debt, op) in [
            ("stripe_subscription", "billing_sync", "cancel"),
            ("stripe_checkout", "checkout_sync", "expire"),
        ] {
            let held = |k: &str| f.get(k).and_then(J::as_str).unwrap_or("");
            if !held(holds).is_empty() && held(debt) != op {
                p.insert(debt.into(), J::from(op));
                p.insert(format!("{debt}_since"), J::from(at));
            }
        }
    }

    // ---- the reconciler's share -----------------------------------------------------------

    /// Take up what a stop left behind: attempts that are due, attempts and deletions whose
    /// lease ran out with no thread behind them, unpaid instances that waited too long, free
    /// trials whose time is up, and plans whose service does not have their settings yet. Returns
    /// how many things it started. A lease that has not run out belongs to another process and is
    /// left alone.
    pub fn recover(self: &Arc<Self>) -> usize {
        let at = self.clock();
        let Ok(all) = self.backend.list(TABLE) else {
            return 0;
        };
        let mut started = 0;
        for (id, f) in all {
            let num = |k: &str| f.get(k).and_then(J::as_u64).unwrap_or(0);
            match f.get("status").and_then(J::as_str).unwrap_or("") {
                s @ ("provisioning" | "deleting") => {
                    if self.is_active(&id) || num("lease_until") > at {
                        continue;
                    }
                    if s == "provisioning" {
                        if num("lease_until") == 0 && num("next_attempt_at") > at {
                            continue;
                        }
                        self.spawn_provision(&id);
                    } else {
                        self.spawn_delete(&id);
                    }
                    started += 1;
                }
                "awaiting_payment" => {
                    // The first test is on the list read here: `expire_unpaid` decides again, on
                    // the record as it is then (a checkout may have completed meanwhile).
                    let over = unpaid_until(&f).is_some_and(|end| at >= end);
                    if over && self.expire_unpaid(&id, at) {
                        started += 1;
                    }
                }
                // A free trial whose time is up (`trial`): the first test is on the list read
                // here, and `expire_trial` decides again on the record under the lock.
                s @ ("running" | "failed") => {
                    let ends = subscribe::kept_until(&f);
                    if ends > 0 && at >= ends && self.expire_trial(&id, at) {
                        started += 1;
                    } else if s == "running" && self.settings_are_due(&id, &f, at) {
                        self.spawn_settings(&id);
                        started += 1;
                    }
                }
                _ => {}
            }
        }
        started
    }

    /// Give the name of an instance that was never paid for back, when its time is up
    /// ([`unpaid_until`]). Stripe is asked first, with no lock held: a payment whose event never
    /// came starts the instance instead. While Stripe does not answer the instance waits for the
    /// next pass, until the 21 days are up, which nothing outlives. The end writes down in the
    /// same step what is left to do at Stripe (the subscription, the payment page), as a deletion
    /// does.
    fn expire_unpaid(self: &Arc<Self>, id: &str, at: u64) -> bool {
        let due = |f: &Fields| {
            status_of(f) == "awaiting_payment" && unpaid_until(f).is_some_and(|end| at >= end)
        };
        let Ok(Some(f)) = self.backend.get(TABLE, id) else {
            return false;
        };
        if !due(&f) {
            return false;
        }
        if self.billing().is_some()
            && let Err(e) = self.look(id)
        {
            eprintln!(
                "platform: instance {id} was not paid for in time and Stripe cannot be asked: {}",
                redact(&e)
            );
            let made = f.get("created_at").and_then(J::as_u64).unwrap_or(0);
            if at < made + AWAITING_PAYMENT_WITH_SUBSCRIPTION_MAX_AGE_SECS {
                return false;
            }
        }
        // A delete, or the start of a set-up, reads and writes the status under this lock.
        let Ok(held) = self.backend.lock("platform.instances") else {
            return false;
        };
        let Ok(Some(f)) = self.backend.get(TABLE, id) else {
            return false;
        };
        if !due(&f) {
            return false;
        }
        let mut p = Fields::new();
        p.insert("status".into(), J::from("deleted"));
        p.insert("phase".into(), J::from(""));
        p.insert("admin_hash".into(), J::from(""));
        self.owe_the_end(&f, &mut p);
        let seen = |k: &'static str| (k, f.get(k).cloned().unwrap_or(J::Null));
        let expect = [
            seen("status"),
            seen("stripe_subscription"),
            seen("stripe_checkout"),
        ];
        if !matches!(self.patch_if(id, &p, &expect), Ok(true)) {
            return false;
        }
        drop(held);
        let sub = f
            .get("stripe_subscription")
            .and_then(J::as_str)
            .unwrap_or("");
        if sub.is_empty() {
            eprintln!("platform: instance {id} was not paid for in time; its name is free again");
        } else {
            // The money did not come in all this time, or Stripe could not be asked: a payment
            // that arrives later has to be found there by hand.
            self.alert(told::UNPAID_EXPIRED, format!(
                "unpaid instance {id} expired after {} days with a subscription ({sub}); the subscription is being cancelled; check Stripe for a payment that needs a refund",
                AWAITING_PAYMENT_WITH_SUBSCRIPTION_MAX_AGE_SECS / 86_400
            ));
        }
        true
    }

    /// One pass of everything the timer does: the prices of the plans, the rows whose time is up,
    /// recovery, the comparison with Stripe, then the payment pages, key changes and subscription
    /// ends that were refused.
    pub fn reconcile(self: &Arc<Self>) -> usize {
        self.check_prices();
        // The store hides a row that lives for minutes (a Google sign-in nobody finished, the
        // counter of a limit) when its time is up and leaves removing it to its host. An instance
        // does that as it serves; on a control plane nothing else does.
        if let Err(e) = self.backend.purge_expired() {
            eprintln!("platform: the rows whose time is up could not be removed: {e}");
        }
        let recovered = self.recover();
        self.compare();
        self.close_pages();
        recovered + self.reconcile_keys() + self.go_on_with_account_ends()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_taken_out_of_what_a_cli_prints() {
        let line = "error: sliplane services create --name obop-acme --secret-env OBOP_AI_KEY=sk-instance-key --secret-env OBOP_DATABASE_URL=postgres://obop:hunter2@db.example:5432/acme?sslmode=require --secret-env OBOP_SECRET_KEY=deadbeefcafe --env OBOP_AI_PLAN=solo failed: 500";
        let r = redact(line);
        for leak in ["sk-instance-key", "hunter2", "deadbeefcafe"] {
            assert!(!r.contains(leak), "{leak} in {r}");
        }
        assert!(r.contains("OBOP_AI_KEY=…"), "{r}");
        assert!(r.contains("OBOP_DATABASE_URL=…"), "{r}");
        assert!(r.contains("OBOP_SECRET_KEY=…"), "{r}");
        assert!(
            r.contains("OBOP_AI_PLAN=solo"),
            "what is not secret stays: {r}"
        );
        assert!(r.contains("services create"), "{r}");
        // A URL on its own, a bearer header, our own token prefixes, a libpq string.
        let r = redact(
            "postgres://u:p4ss@h/db Authorization: Bearer abc123 obu_0123abcd whsec_zzz password=hunter2 'KEY=\"v\"'",
        );
        for leak in ["p4ss", "abc123", "0123abcd", "zzz", "hunter2"] {
            assert!(!r.contains(leak), "{leak} in {r}");
        }
        assert!(r.contains("postgres://…@h/db"), "{r}");
        assert_eq!(redact("no capacity\u{7} left"), "no capacity left");
        assert_eq!(redact(&"x ".repeat(400)).chars().count(), 500);
    }

    #[test]
    fn a_quoted_secret_is_taken_out_whole_even_when_it_holds_spaces() {
        // A value in quotes with a space in it, as a shell, a config file or a JSON error
        // body prints it: the word by word pass saw only the first word of it.
        for (line, leaks, keeps) in [
            (
                "failed: password=\"two words here\" and then more",
                &["two", "words", "here"][..],
                &["failed:", "password=…", "and then more"][..],
            ),
            (
                "env OBOP_SECRET_KEY='deadbeef cafe' --plan solo",
                &["deadbeef", "cafe"],
                &["OBOP_SECRET_KEY=…", "--plan solo"],
            ),
            (
                "{\"password\":\"x y\",\"name\":\"acme shop\"}",
                &["x y"],
                &["\"password\":…", "acme shop"],
            ),
            (
                "{\"api_key\": \"sk live words\", \"error\": \"no capacity\"}",
                &["sk live", "words"],
                &["\"api_key\": …", "no capacity"],
            ),
            (
                "authorization: \"Basic dXNl cjpw\" retry",
                &["dXNl", "cjpw"],
                &["authorization: …", "retry"],
            ),
            // The quote inside the value does not end it.
            (
                "token=\"a \\\"b c\\\" d\" tail",
                &["a ", "b c", " d"],
                &["token=…", "tail"],
            ),
            // A value that is never closed takes the rest of the text.
            (
                "x token=\"abc def ghi",
                &["abc", "def", "ghi"],
                &["x token=…"],
            ),
        ] {
            let r = redact(line);
            for leak in leaks {
                assert!(!r.contains(leak), "{leak:?} in {r:?} (from {line:?})");
            }
            for keep in keeps {
                assert!(r.contains(keep), "{keep:?} not in {r:?} (from {line:?})");
            }
        }
        // A value with no quotes around it ends where something else begins: whatever could be
        // part of it goes with its first word (Z48).
        for (line, leaks, keep) in [
            (
                "env OBOP_SECRET_KEY=deadbeef cafe f00d --plan solo was refused",
                &["deadbeef", "cafe", "f00d"][..],
                "env OBOP_SECRET_KEY=… --plan solo was refused",
            ),
            (
                "password=two words here user=ada: no such user",
                &["two", "words", "here"],
                "password=… user=ada: no such user",
            ),
            (
                "retry token=abc -def == gh== is not valid",
                &["abc", "def", "gh"],
                "retry token=…",
            ),
            (
                "secret=one two password=three four --env A=b",
                &["one", "two", "three", "four"],
                "secret=… password=… --env A=b",
            ),
        ] {
            let r = redact(line);
            for leak in leaks {
                assert!(!r.contains(leak), "{leak:?} in {r:?} (from {line:?})");
            }
            assert_eq!(r, keep);
        }
        // Quoted text of a name that is not a secret stays as it is, and so does a quote that
        // follows no separator.
        for plain in [
            "name=\"two words\" plan='solo team'",
            "{\"name\": \"acme shop\", \"plan\": \"solo\"}",
            "said \"no capacity left\" twice",
            "key words: \"not a value\"",
        ] {
            assert_eq!(redact(plain), plain);
        }
    }

    #[test]
    fn the_waits_follow_the_policy() {
        let p = RetryPolicy::default();
        let waits: Vec<u64> = (0..=5).map(|n| p.delay_after(n)).collect();
        assert_eq!(waits, [0, 20, 60, 300, 900, 2700]);
        assert!(
            (1..=5).all(|n| RetryPolicy::instant().delay_after(n) == 0),
            "the test policy never waits"
        );
    }
}
