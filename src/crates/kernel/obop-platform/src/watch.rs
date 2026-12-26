//! What the control plane counts about its own work, so that an alert can be built on it (D116,
//! PROPOSED; `docs/ISSUES.md` Z38 and AA4; `docs/DEPLOY.md` "Watching the control plane").
//!
//! Two kinds of numbers. [`Counts`] is what this process has seen happen since it started: the
//! webhooks of Stripe by what became of them, the attempts at a set-up that failed and the set-ups
//! that were given up, the sign-ups that a limit refused, the alerts by what they are about.
//! [`Platform::gauges`] is what the records say now: the instances by status, the changes of an AI
//! key that wait and how long the oldest has, the subscriptions that still have to be ended, the
//! places of the free trial that are taken, and how long ago each comparison of the records with
//! the other side last succeeded and what it found.
//!
//! No name, no address and no id is in any of them. The words a number is counted under are the
//! ones written in this file, so the number of series is fixed too: a status that this file does
//! not know is counted under `other`.

use crate::alerts::told;
use crate::{Platform, TABLE, billing, status_of, trial};
use obop_http::plane_counts::{PlaneCounts, PlaneGauges};
use obop_http::platform_billing::HookError;
use serde_json::Value as J;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// What became of a webhook of Stripe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Webhook {
    /// Read and dealt with (an older event that rightly changes nothing included).
    Applied,
    /// Of a type obop does not use.
    Ignored,
    /// Applied before.
    Repeated,
    /// No instance of this control plane belongs to it.
    Unmatched,
    /// A test event for a live key, or the other way round.
    WrongMode,
    BadSignature,
    Malformed,
    /// The database was busy; Stripe sends it again.
    Unavailable,
    /// It could not be applied; Stripe sends it again.
    Failed,
    /// This control plane has no Stripe settings.
    NotSetUp,
    /// It carried no signature at all, so it was not Stripe that sent it.
    Unsigned,
}

impl Webhook {
    const ALL: [(Webhook, &'static str); 11] = [
        (Webhook::Applied, "applied"),
        (Webhook::Ignored, "ignored"),
        (Webhook::Repeated, "repeated"),
        (Webhook::Unmatched, "unmatched"),
        (Webhook::WrongMode, "wrong_mode"),
        (Webhook::BadSignature, "bad_signature"),
        (Webhook::Malformed, "malformed"),
        (Webhook::Unavailable, "unavailable"),
        (Webhook::Failed, "failed"),
        (Webhook::NotSetUp, "not_set_up"),
        (Webhook::Unsigned, "unsigned"),
    ];

    /// The event `kind` was applied, or it found nothing it belongs to.
    pub(crate) fn of_event(kind: &billing::Kind, matched: bool) -> Webhook {
        match (kind, matched) {
            (billing::Kind::WrongMode, _) => Webhook::WrongMode,
            (_, false) => Webhook::Unmatched,
            (billing::Kind::Ignored, true) => Webhook::Ignored,
            (_, true) => Webhook::Applied,
        }
    }

    fn of_error(e: &HookError) -> Webhook {
        match e {
            HookError::Unauthorized => Webhook::BadSignature,
            HookError::Malformed => Webhook::Malformed,
            HookError::Unavailable(_) => Webhook::Unavailable,
            HookError::Failed(_) => Webhook::Failed,
            HookError::NotConfigured => Webhook::NotSetUp,
        }
    }
}

/// The counters of this process.
#[derive(Default)]
pub(crate) struct Counts {
    webhooks: [AtomicU64; Webhook::ALL.len()],
    attempts_failed_paid: AtomicU64,
    attempts_failed_free: AtomicU64,
    setups_failed_paid: AtomicU64,
    setups_failed_free: AtomicU64,
    signups_refused: AtomicU64,
    alerts: [AtomicU64; told::COUNTED.len()],
}

impl Counts {
    /// `signed`: the request had a `Stripe-Signature` header, whatever stood in it.
    pub(crate) fn webhook(&self, outcome: &Result<Webhook, HookError>, signed: bool) {
        let w = match outcome {
            _ if !signed => Webhook::Unsigned,
            Ok(w) => *w,
            Err(e) => Webhook::of_error(e),
        };
        self.webhooks[w as usize].fetch_add(1, Relaxed);
    }

    /// One attempt at setting an instance up failed; others may follow.
    pub(crate) fn attempt_failed(&self, paid: bool) {
        if paid {
            &self.attempts_failed_paid
        } else {
            &self.attempts_failed_free
        }
        .fetch_add(1, Relaxed);
    }

    /// An alert line was written; `what` is the sentence of `alerts::told` that goes with it.
    pub(crate) fn alert(&self, what: &str) {
        if let Some(i) = told::COUNTED.iter().position(|(s, _)| *s == what) {
            self.alerts[i].fetch_add(1, Relaxed);
        }
    }

    /// The set-up of an instance was given up: its record says `failed`.
    pub(crate) fn setup_failed(&self, paid: bool) {
        if paid {
            &self.setups_failed_paid
        } else {
            &self.setups_failed_free
        }
        .fetch_add(1, Relaxed);
    }

    pub(crate) fn signup_refused(&self) {
        self.signups_refused.fetch_add(1, Relaxed);
    }
}

/// The statuses an instance can be counted under. A `deleted` one is not counted.
const STATUSES: [&str; 8] = [
    "awaiting_payment",
    "provisioning",
    "running",
    "past_due",
    "suspended",
    "failed",
    "deleting",
    "other",
];

/// Something this control plane compares its records with, and the word it is counted under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    /// The services at the provider against the instances (`Platform::compare_services`).
    Services,
}

impl Comparison {
    pub const ALL: [Comparison; 1] = [Comparison::Services];

    pub fn word(self) -> &'static str {
        match self {
            Comparison::Services => "services",
        }
    }

    fn key(self) -> String {
        format!("platform.compared:{}", self.word())
    }
}

impl Platform {
    /// What this process has counted since it started.
    pub fn counts(&self) -> PlaneCounts {
        let c = &self.counts;
        PlaneCounts {
            webhooks: Webhook::ALL
                .iter()
                .map(|(w, word)| (*word, c.webhooks[*w as usize].load(Relaxed)))
                .collect(),
            setup_attempts_failed: vec![
                ("yes", c.attempts_failed_paid.load(Relaxed)),
                ("no", c.attempts_failed_free.load(Relaxed)),
            ],
            setups_failed: vec![
                ("yes", c.setups_failed_paid.load(Relaxed)),
                ("no", c.setups_failed_free.load(Relaxed)),
            ],
            signups_refused: c.signups_refused.load(Relaxed),
            alerts: told::COUNTED
                .iter()
                .zip(&c.alerts)
                .map(|((_, word), n)| (*word, n.load(Relaxed)))
                .collect(),
        }
    }

    /// What the records say now. `None` when the store does not answer: no number is better than
    /// a wrong one, and `obop_db_up` says why there is none.
    pub fn gauges(&self) -> Option<PlaneGauges> {
        let all = self.backend.list(TABLE).ok()?;
        let at = self.clock();
        let mut by_status = STATUSES.map(|s| (s, 0u64));
        let (mut waiting, mut oldest, mut trials, mut ends) = (0u64, 0u64, 0u64, 0u64);
        for (_, f) in &all {
            // A deleted instance can still owe the end of its subscription, and the customer is
            // charged until Stripe has taken it.
            ends += u64::from(f.get("billing_sync").and_then(J::as_str) == Some("cancel"));
            let status = status_of(f);
            if status != "deleted" {
                let i = STATUSES
                    .iter()
                    .position(|s| *s == status)
                    .unwrap_or(STATUSES.len() - 1);
                by_status[i].1 += 1;
            }
            // A deleted instance can still owe the deletion of its key.
            if f.get("ai_sync")
                .and_then(J::as_str)
                .is_some_and(|v| !v.is_empty())
            {
                waiting += 1;
                let since = f.get("ai_sync_since").and_then(J::as_u64).unwrap_or(0);
                if since > 0 {
                    oldest = oldest.max(at.saturating_sub(since));
                }
            }
            trials += u64::from(trial::is_live_trial(f));
        }
        let (mut comparisons, mut differences) = (Vec::new(), Vec::new());
        for c in Comparison::ALL {
            if let Some(kept) = self.backend.kv_get(&c.key()).ok()? {
                // The time, and what was found once it has succeeded.
                let mut kept = kept.split(' ').map(str::parse::<u64>);
                let t = kept.next().and_then(Result::ok).unwrap_or(0);
                comparisons.push((c.word(), at.saturating_sub(t)));
                if let Some(Ok(n)) = kept.next() {
                    differences.push((c.word(), n));
                }
            }
        }
        Some(PlaneGauges {
            instances: by_status.to_vec(),
            key_changes_waiting: waiting,
            key_change_oldest_age: oldest,
            subscription_ends_waiting: ends,
            trial_places: self
                .trial_policy()
                .map(|p| (trials, p.max_instances as u64)),
            comparisons,
            differences,
        })
    }

    /// The comparison `what` is about to run. Until it has succeeded once, its age counts from
    /// the first time it was tried, so one that never works is seen as well.
    pub fn comparison_tried(&self, what: Comparison) {
        if let Err(e) = self
            .backend
            .kv_put_new(&what.key(), &self.clock().to_string(), None)
        {
            eprintln!("platform: the time of a comparison could not be kept: {e}");
        }
    }

    /// The comparison `what` ran to its end without a fault and found so many `differences`. Both
    /// are kept in the store, so a restart and every other process know them.
    pub fn comparison_done(&self, what: Comparison, differences: u64) {
        let kept = format!("{} {differences}", self.clock());
        if let Err(e) = self.backend.kv_put(&what.key(), &kept, None) {
            eprintln!("platform: the time of a comparison could not be kept: {e}");
        }
    }
}
