//! The AI key of an instance, kept in step with what its subscription says (D110; audit PRX2,
//! PRX5, BIL3; integration review F3).
//!
//! A change of the key (`update`, `unblock`, `block`, `delete`) is written on the record first, as
//! the intent `ai_sync`, in the same compare-and-set as the event that asks for it, and is applied
//! at the proxy afterwards with no lock held. Every write of an intent adds one to the generation
//! `ai_sync_gen`, so a call that was made for an older intent never clears a newer one: it clears
//! the debt only while the generation is still the one it applied, and when the generation moved
//! it reads the record again and applies what is there now. A call that fails writes nothing: the
//! intent is already on the record, and the reconciler applies it at its next pass. The debt keeps
//! the time it was first written (`ai_sync_since`), and one that is older than an hour raises one
//! alert.
//!
//! One thread applies the intents of an instance at a time, over all processes (D116; Z46). It
//! holds a lease on the record ([`Hold`]) with a fencing token, as `obop-jobs` has: each hold gets the
//! next number of `ai_fence`, and every write of a holder names its number, so one whose lease
//! went to somebody else can clear nothing. A writer that finds the key held leaves its intent
//! on the record, and the holder reads the record again after its call and applies the newer
//! one: the calls reach the proxy in the order the intents were written in.
//!
//! The proxy itself knows no fencing token. A holder that was held up for longer than its lease
//! (a machine that was suspended, clocks that differ by minutes) may make one call after a newer
//! one of the next holder. It finds its lease gone when it looks at the record after the call,
//! and then has what the key should be said once more ([`Platform::say_key_again`]), so that the
//! last call the proxy gets is the right one. What stays open is a call that the proxy takes
//! more than its time limit to carry out: nothing on its side puts that one in order.

use crate::alerts::told;
use crate::{
    Change, NO_LONGER_SET_UP, Platform, TABLE, llmproxy, owner_ref, plans, provision, status_of,
};
use obop_storage::Fields;
use serde_json::Value as J;

/// A change that has waited longer than this raises an alert.
pub(crate) const OLD_DEBT_SECS: u64 = 3600;

/// Calls one pass makes for one instance before it leaves the rest to the reconciler.
const ROUNDS: usize = 4;

/// How long a hold on a key lasts without a new look at the record. Between two looks a holder
/// asks the proxy twice at most (an `unblock` updates the limits first), and each request ends
/// within 25 seconds (the outbound client's 20 and 5 for the name), so one that is alive is well
/// inside it; one that died is waited for no longer than this.
pub(crate) const KEY_LEASE_SECS: u64 = 120;

pub(crate) fn text<'a>(f: &'a Fields, k: &str) -> &'a str {
    f.get(k).and_then(J::as_str).unwrap_or("")
}

pub(crate) fn number(f: &Fields, k: &str) -> u64 {
    f.get(k).and_then(J::as_u64).unwrap_or(0)
}

/// The value of a field as the record holds it, for a compare (a missing field is null).
pub(crate) fn raw(f: &Fields, k: &str) -> J {
    f.get(k).cloned().unwrap_or(J::Null)
}

/// What the key owes when `op` is asked for while `pending` is owed, and whether the generation
/// moves. `delete` is terminal; `block` and `unblock` replace each other and an `update` (an
/// `unblock` updates the limits first); an `update` is kept only when nothing stronger is owed,
/// but it moves the generation over a pending `update` or `unblock` all the same, so that a call
/// that is in flight with the older plan is not taken as having applied the newer one.
pub(crate) fn merge(pending: &str, op: &str) -> (&'static str, bool) {
    match (pending, op) {
        (_, "delete") => ("delete", pending != "delete"),
        ("delete", _) => ("delete", false),
        (_, "block") => ("block", pending != "block"),
        (_, "unblock") => ("unblock", pending != "unblock"),
        ("block", "update") => ("block", false),
        ("unblock", "update") => ("unblock", true),
        _ => ("update", true),
    }
}

/// The right to change the key of one instance at the proxy (see the module text): a lease on its
/// record, and the number (`ai_fence`) that this hold and no other has. Let go of when it is
/// dropped.
struct Hold<'a> {
    p: &'a Platform,
    id: String,
    fence: u64,
    /// When the lease ends, as this holder last wrote it.
    until: std::cell::Cell<u64>,
}

/// What a holder finds when it looks at the record again.
enum Look {
    /// Still its own, for another [`KEY_LEASE_SECS`]: the record as it is now.
    Held(Fields),
    /// The lease ran out and another holder has the key.
    Lost,
    /// The store did not answer, or the record is gone.
    Unknown,
}

impl<'a> Hold<'a> {
    /// Take the key of instance `id`, with the record as it was read. `None` when the record owes
    /// it nothing, while another thread or process holds it, and when the store does not answer:
    /// an intent then stays on the record for the holder, or for the reconciler.
    fn take(p: &'a Platform, id: &str) -> Option<(Hold<'a>, Fields)> {
        let f = p.backend.get(TABLE, id).ok()??;
        if text(&f, "ai_sync").is_empty() {
            p.forget_alert(id);
            return None;
        }
        if number(&f, "ai_lease_until") > p.clock() {
            return None;
        }
        let fence = number(&f, "ai_fence") + 1;
        let until = p.clock() + KEY_LEASE_SECS;
        let mut take = Fields::new();
        take.insert("ai_fence".into(), J::from(fence));
        take.insert("ai_lease_until".into(), J::from(until));
        let expect = [
            ("ai_fence", raw(&f, "ai_fence")),
            ("ai_lease_until", raw(&f, "ai_lease_until")),
        ];
        // Only the one whose write went through has the number: a `Hold` that was made for the
        // other would let go of the winner's lease when it is dropped.
        if !matches!(p.patch_if(id, &take, &expect), Ok(true)) {
            return None;
        }
        let hold = Hold {
            p,
            id: id.to_string(),
            fence,
            until: std::cell::Cell::new(until),
        };
        Some((hold, f))
    }

    /// Whether the lease has run out by now, so that another holder may have made a call while
    /// this one made its last.
    fn ran_out(&self) -> bool {
        self.p.clock() >= self.until.get()
    }

    /// What a write of this holder rests on.
    fn mine(&self) -> (&'static str, J) {
        ("ai_fence", J::from(self.fence))
    }

    /// Read the record again and, when it owes the key something, keep the lease for the call
    /// that follows.
    fn look(&self) -> Look {
        let Ok(Some(f)) = self.p.backend.get(TABLE, &self.id) else {
            return Look::Unknown;
        };
        if number(&f, "ai_fence") != self.fence {
            return Look::Lost;
        }
        if text(&f, "ai_sync").is_empty() {
            return Look::Held(f);
        }
        let until = self.p.clock() + KEY_LEASE_SECS;
        let mut keep = Fields::new();
        keep.insert("ai_lease_until".into(), J::from(until));
        match self.p.patch_if(&self.id, &keep, &[self.mine()]) {
            Ok(true) => {
                self.until.set(until);
                Look::Held(f)
            }
            Ok(false) => Look::Lost,
            Err(_) => Look::Unknown,
        }
    }
}

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        let mut free = Fields::new();
        free.insert("ai_lease_until".into(), J::from(0u64));
        // One that is not written runs out by itself.
        let _ = self.p.patch_if(&self.id, &free, &[self.mine()]);
    }
}

fn call(
    llm: &dyn llmproxy::LlmProxy,
    op: &str,
    key: &str,
    limits: Option<llmproxy::KeyLimits>,
) -> Result<(), String> {
    match (op, limits) {
        ("block", _) => llm.block(key),
        ("delete", _) => llm.delete(key),
        ("unblock", Some(l)) => llm.update(key, &l).and_then(|()| llm.unblock(key)),
        ("update", Some(l)) => llm.update(key, &l),
        _ => Err("the plan is unknown".into()),
    }
}

impl Platform {
    /// Add the intent `op` to a write of the record `f`, merged with the one it holds. The write
    /// then rests on the intent and the generation it was merged with, so an intent written
    /// meanwhile makes it lose and the writer decide again. Nothing is added when what is owed
    /// already covers `op`, nor when the instance has no key and owes none: there is nothing to
    /// change then, but the write rests on there being no key yet, so that the key which an
    /// attempt that is under way stores meanwhile makes it lose and the writer decides again with
    /// the key in view (the write would otherwise end the instance and leave its new key open).
    pub(crate) fn owe_key(
        &self,
        f: &Fields,
        op: &'static str,
        patch: &mut Fields,
        expect: &mut Vec<(&'static str, J)>,
    ) {
        let pending = text(f, "ai_sync");
        if text(f, "ai_key_id").is_empty() && pending.is_empty() {
            expect.push(("ai_key_id", raw(f, "ai_key_id")));
            expect.push(("ai_sync", raw(f, "ai_sync")));
            return;
        }
        let (merged, moved) = merge(pending, op);
        if !moved {
            return;
        }
        expect.push(("ai_sync", raw(f, "ai_sync")));
        expect.push(("ai_sync_gen", raw(f, "ai_sync_gen")));
        patch.insert("ai_sync".into(), J::from(merged));
        patch.insert("ai_sync_gen".into(), J::from(number(f, "ai_sync_gen") + 1));
        if pending.is_empty() {
            patch.insert("ai_sync_since".into(), J::from(self.clock()));
        }
    }

    /// Make the AI key of the instance `id` (its record is `f`) for `plan` and answer what its
    /// service is started with. A key an earlier attempt left (its deletion was refused, or the
    /// process stopped before the service had it) goes first: nothing holds its secret, and one
    /// instance never has two. Only an instance that is still in one of the states `while_in`
    /// when the key is on its record goes on; any other gets [`NO_LONGER_SET_UP`].
    pub(crate) fn make_key(
        &self,
        id: &str,
        f: &Fields,
        plan: &plans::Plan,
        llm: &dyn llmproxy::LlmProxy,
        while_in: &[&str],
    ) -> Result<provision::AiEnv, String> {
        if !text(f, "ai_key_id").is_empty() {
            self.drop_key(id);
        }
        let k = llm
            .generate(&llmproxy::NewKey {
                // One alias per instance, so a retry meets its own key and nobody else's.
                alias: format!("obop-{id}"),
                limits: self.key_limits(plan),
                instance: text(f, "slug").into(),
                plan: plan.id.into(),
                owner_ref: owner_ref(&self.backend, text(f, "owner"))?,
            })
            .map_err(|e| format!("the AI key could not be made: {e}"))?;
        let mut p = Fields::new();
        p.insert("ai_key_id".into(), J::from(k.id.as_str()));
        // The new key supersedes whatever an old, refused deletion was still to remove.
        p.insert("ai_sync".into(), J::from(""));
        p.insert("ai_sync_since".into(), J::from(0u64));
        p.insert("ai_blocked".into(), J::from(false));
        self.backend.update(TABLE, id, &p)?;
        // The subscription may have ended while the key was being made: its end asked for a
        // block when the record held no key, so the block found nothing to do. The record is
        // read once more, now that the key is on it. An instance that moved on gets no service
        // from this: the key is blocked (the subscription ended), or deleted (anything else).
        let now = self.backend.get(TABLE, id)?.ok_or("no such instance")?;
        let status = status_of(&now);
        if !while_in.contains(&status) {
            self.sync_key(
                id,
                if status == "suspended" {
                    "block"
                } else {
                    "delete"
                },
            );
            return Err(NO_LONGER_SET_UP.into());
        }
        // The plan may have changed as well: an event that came while the key was being made
        // found no key whose limits it could change. The key gets the limits of the plan the
        // record has now, and the service is given that plan (Z46).
        let mut plan = plan;
        if let Some(newer) = plans::plan(text(&now, "plan")).filter(|p| p.id != plan.id) {
            plan = newer;
            self.sync_key(id, "update");
        }
        Ok(provision::AiEnv {
            base_url: llm.base_url(),
            key: k.secret,
            model: plan.default_model().into(),
            models: plan.models.iter().map(|m| (*m).to_string()).collect(),
            plan: plan.id.into(),
            autonomy: f
                .get("autonomy")
                .and_then(J::as_u64)
                .map_or(plans::DEFAULT_AUTONOMY, |a| a.min(3) as u8),
        })
    }

    /// Delete the key of an instance that did not start, and forget it.
    pub(crate) fn drop_key(&self, id: &str) {
        self.sync_key(id, "delete");
    }

    /// Write `op` as the intent of the instance's key and apply it. A refusal of the proxy leaves
    /// the intent on the record, where `reconcile_keys` finds it, so a failed call never leaves
    /// a key that outlives its subscription for good. A `block` is written only while the
    /// instance is still `suspended`: whoever asks has read it so, and a payment that resumed it
    /// since has asked for the key to be opened, which a block written now would replace.
    pub(crate) fn sync_key(&self, id: &str, op: &'static str) {
        let decided = self.change_if(id, |f| {
            (op != "block" || status_of(f) == "suspended").then(|| Change::keep().owing(op))
        });
        match decided {
            Ok(_) => {
                self.apply_key(id);
            }
            Err(e) => {
                eprintln!(
                    "platform: the change of the AI key of instance {id} ({op}) could not be written down: {e}"
                );
            }
        }
    }

    /// What the reconciler does for one instance: apply the change the record owes its key *now*
    /// (read here and not taken from a list made earlier), and leave the instance alone while a
    /// thread of this process works on it or its record holds a lease that has not run out
    /// (another process works on it): that work owns the key (audit PRX5, BIL3). True when the
    /// proxy was asked, or a debt for a key that is gone was forgotten.
    pub(crate) fn settle_key(&self, id: &str) -> bool {
        let Ok(Some(f)) = self.backend.get(TABLE, id) else {
            return false;
        };
        if text(&f, "ai_sync").is_empty() {
            self.forget_alert(id);
            return false;
        }
        self.alert_if_old(id, &f);
        if self.is_busy(id, &f) {
            return false;
        }
        self.apply_key(id)
    }

    /// Apply what the record owes the key of instance `id` until it owes nothing, or until the
    /// proxy refuses what is owed. No lock is held while the proxy is asked. True when the
    /// proxy was asked, or a debt for a key that is gone was forgotten.
    pub(crate) fn apply_key(&self, id: &str) -> bool {
        let mut called = false;
        // The second and third passes close the gap in which an intent is written after the last
        // read of a pass and before its hold on the instance is let go: its writer found the
        // instance being applied and left, so nobody would apply it until the reconciler did.
        for _ in 0..3 {
            let Some((hold, f)) = Hold::take(self, id) else {
                return called;
            };
            let refused = self.apply_rounds(&hold, f, &mut called);
            drop(hold);
            let more = match self.backend.get(TABLE, id) {
                Ok(Some(f)) if text(&f, "ai_sync").is_empty() => {
                    self.forget_alert(id);
                    false
                }
                Ok(Some(f)) => Some(number(&f, "ai_sync_gen")) != refused,
                _ => false,
            };
            if !more {
                break;
            }
        }
        called
    }

    /// The rounds of one pass: apply the intent of the record `f`, clear it by compare-and-set on
    /// the generation and the hold, look at the record again. Answers the generation whose call
    /// the proxy refused, if one was.
    fn apply_rounds(&self, hold: &Hold, mut f: Fields, called: &mut bool) -> Option<u64> {
        let id = hold.id.as_str();
        let mut refused: Option<u64> = None;
        for round in 0..ROUNDS {
            if round > 0 {
                f = match hold.look() {
                    Look::Held(f) => f,
                    Look::Lost => {
                        // Whether the last call came before or after those of the next holder is
                        // not known.
                        self.say_key_again(id);
                        return refused;
                    }
                    Look::Unknown => {
                        // The store did not answer. The last call is in order unless it went on
                        // for longer than the lease.
                        if hold.ran_out() {
                            self.say_key_again(id);
                        }
                        return refused;
                    }
                };
            }
            let op = text(&f, "ai_sync");
            if op.is_empty() {
                return None;
            }
            let gen_now = number(&f, "ai_sync_gen");
            if refused == Some(gen_now) {
                // That one was refused a moment ago; the reconciler asks again later.
                return refused;
            }
            let key = text(&f, "ai_key_id");
            let mut p = Fields::new();
            p.insert("ai_sync".into(), J::from(""));
            p.insert("ai_sync_since".into(), J::from(0u64));
            let expect = [
                ("ai_sync_gen", raw(&f, "ai_sync_gen")),
                ("ai_key_id", raw(&f, "ai_key_id")),
                hold.mine(),
            ];
            if key.is_empty() {
                // Nothing to change: a debt left for a key that is gone is forgotten, unless a
                // newer intent was written meanwhile.
                *called = true;
                self.finish_record_if(id, &p, &expect);
                continue;
            }
            let Some(llm) = self.llm() else {
                self.alert_if_old(id, &f);
                return Some(gen_now);
            };
            let limits = plans::plan(text(&f, "plan")).map(|plan| self.key_limits(plan));
            *called = true;
            match call(&*llm, op, key, limits) {
                Ok(()) => {
                    // What the key is now, for a holder that has to say it again.
                    match op {
                        "delete" => p.insert("ai_key_id".into(), J::from("")),
                        "block" => p.insert("ai_blocked".into(), J::from(true)),
                        "unblock" => p.insert("ai_blocked".into(), J::from(false)),
                        _ => None,
                    };
                    if !self.finish_record_if(id, &p, &expect) {
                        eprintln!(
                            "platform: the AI key of instance {id} was changed again during the call to the llmproxy ({op}); the newer change is applied next"
                        );
                    }
                }
                Err(e) => {
                    eprintln!(
                        "platform: the AI key of instance {id} could not be changed ({op}): {e}"
                    );
                    self.alert_if_old(id, &f);
                    refused = Some(gen_now);
                }
            }
        }
        // No look at the record follows the last round.
        if hold.ran_out() {
            self.say_key_again(id);
        }
        refused
    }

    /// A holder that lost its lease made a call that may have come after those of the next one.
    /// What the key should be is owed once more: the change that waits, as a new one (the call
    /// that is being made for it is then not the last), or, with none, what was applied last.
    /// Whoever holds the key next applies it in order.
    fn say_key_again(&self, id: &str) {
        eprintln!(
            "platform: a call about the AI key of instance {id} took longer than its hold on the key, which another process has now; what the key should be is applied once more"
        );
        for _ in 0..5 {
            // A busy store means "later": whoever comes here has nobody to do it instead.
            let read =
                obop_storage::fault::patiently(60, std::time::Duration::from_secs(1), || {
                    self.backend.get(TABLE, id)
                });
            let Ok(Some(f)) = read else {
                return;
            };
            if text(&f, "ai_key_id").is_empty() {
                return;
            }
            // A key that was blocked before this was written down belongs to a suspended instance,
            // or to one that has not paid for some days.
            let blocked = f.get("ai_blocked").and_then(J::as_bool).unwrap_or_else(|| {
                status_of(&f) == "suspended" || f.get("ai_held").and_then(J::as_bool) == Some(true)
            });
            let (op, since) = match text(&f, "ai_sync") {
                "" if blocked => ("block", self.clock()),
                "" => ("unblock", self.clock()),
                waits => (waits, number(&f, "ai_sync_since")),
            };
            let mut p = Fields::new();
            p.insert("ai_sync".into(), J::from(op));
            p.insert("ai_sync_gen".into(), J::from(number(&f, "ai_sync_gen") + 1));
            p.insert("ai_sync_since".into(), J::from(since));
            let expect =
                ["ai_sync", "ai_sync_gen", "ai_key_id", "ai_blocked"].map(|k| (k, raw(&f, k)));
            let wrote =
                obop_storage::fault::patiently(60, std::time::Duration::from_secs(1), || {
                    self.patch_if(id, &p, &expect)
                });
            if !matches!(wrote, Ok(false)) {
                return;
            }
        }
    }

    /// The debt of the instance is paid: the memory that it raised an alert is dropped with it
    /// (a later debt is a new one and alerts once more when it is old).
    fn forget_alert(&self, id: &str) {
        self.key_alerted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id);
    }

    /// A change that has waited for more than an hour raises one alert for that debt: the
    /// instance, what is owed and for how long, never the key.
    fn alert_if_old(&self, id: &str, f: &Fields) {
        let (op, since) = (text(f, "ai_sync"), number(f, "ai_sync_since"));
        if op.is_empty() {
            return;
        }
        if since == 0 {
            // A debt from before the time was kept starts to count when it is first seen.
            let mut p = Fields::new();
            p.insert("ai_sync_since".into(), J::from(self.clock()));
            let expect = ["ai_sync", "ai_sync_gen", "ai_sync_since"].map(|k| (k, raw(f, k)));
            let _ = self.patch_if(id, &p, &expect);
            return;
        }
        let age = self.clock().saturating_sub(since);
        if age < OLD_DEBT_SECS {
            return;
        }
        let first = self
            .key_alerted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_string(), since)
            != Some(since);
        if first {
            self.alert(told::KEY_CHANGE_WAITS, format!(
                "the AI key of instance {id} has had a change waiting for {} hours ({op}); the llmproxy refuses it or cannot be reached, and it is tried again at every pass",
                age / 3600
            ));
        }
    }
}
