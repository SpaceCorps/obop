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
//! One thread of this process applies the intents of an instance at a time: a writer that finds
//! the instance being applied leaves its intent on the record, and the thread that holds it reads
//! the record again after its call and applies the newer one. Two processes that apply the same
//! instance at once are not ordered by this (the compare-and-set loses no intent, but a slow call
//! of one can land at the proxy after a newer call of the other).

use crate::{
    Change, NO_LONGER_SET_UP, Platform, TABLE, llmproxy, owner_ref, plans, provision, status_of,
};
use obop_storage::Fields;
use serde_json::Value as J;

/// A change that has waited longer than this raises an alert.
pub(crate) const OLD_DEBT_SECS: u64 = 3600;

/// Calls one pass makes for one instance before it leaves the rest to the reconciler.
const ROUNDS: usize = 4;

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

/// One thread of this process applies the intents of one instance (see the module text).
struct Applying<'a> {
    p: &'a Platform,
    id: String,
}

impl<'a> Applying<'a> {
    fn take(p: &'a Platform, id: &str) -> Option<Applying<'a>> {
        p.key_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_string())
            .then(|| Applying {
                p,
                id: id.to_string(),
            })
    }
}

impl Drop for Applying<'_> {
    fn drop(&mut self) {
        self.p
            .key_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.id);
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
            let Some(applying) = Applying::take(self, id) else {
                return called;
            };
            let refused = self.apply_rounds(id, &mut called);
            drop(applying);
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

    /// The rounds of one pass: read the record, apply its intent, clear it by compare-and-set on
    /// the generation, read again. Answers the generation whose call the proxy refused, if one was.
    fn apply_rounds(&self, id: &str, called: &mut bool) -> Option<u64> {
        let mut refused: Option<u64> = None;
        for _ in 0..ROUNDS {
            let Ok(Some(f)) = self.backend.get(TABLE, id) else {
                return refused;
            };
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
                    if op == "delete" {
                        p.insert("ai_key_id".into(), J::from(""));
                    }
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
        refused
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
            self.alert(format!(
                "the AI key of instance {id} has had a change waiting for {} hours ({op}); the llmproxy refuses it or cannot be reached, and it is tried again at every pass",
                age / 3600
            ));
        }
    }
}
