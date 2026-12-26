//! The end of an account for good, with every row about it (D115, AA7). The control plane is the
//! one caller: a person deletes the account they signed up with, or the operator does it for them.
//!
//! What the account has elsewhere (its instances) ends between the two steps, and that takes
//! minutes, so the account is closed first ([`Auth::close_account`]: no token of it works and
//! nobody signs in to it) and erased last ([`Auth::erase_account`]). Both can be run again after a
//! stop in the middle; what is gone already is skipped.
//!
//! An account of an instance is offboarded and not erased: its name stands on the records it
//! wrote, and removing those is a question of its own.

use crate::mfa::{EVENT_TABLE, MFA_TOKEN_TABLE};
use crate::{Auth, EXTERNAL_TABLE, PASSKEY_TABLE, account, admin, oidc};
use obop_commands::{ADMIN_GROUP, MfaError};
use obop_storage::{Backend, Fields, Op};
use serde_json::Value as J;

/// The tables with rows that belong to one account, and the field that names it. The row of the
/// account itself (`auth_user`) and the outside identity that made it go last, in one step.
const ROWS: [(&str, &str); 7] = [
    ("auth_token", "owner"),
    (MFA_TOKEN_TABLE, "user"),
    (PASSKEY_TABLE, "user"),
    (obop_commands::devices::MODEL, "user"),
    ("oauth_grant", "owner"),
    (oidc::LINK_TABLE, "user"),
    (oidc::google_link::GOOGLE_LINK_TABLE, "user"),
];

/// Take `name` out of the security log: a line about the account goes, and in a line about
/// something else that the account caused, the name does.
fn clear_log(b: &dyn Backend, name: &str) -> Result<(), String> {
    for (id, _) in b.find(EVENT_TABLE, "user", &J::from(name))? {
        b.delete(EVENT_TABLE, &id)?;
    }
    for (id, _) in b.find(EVENT_TABLE, "actor", &J::from(name))? {
        let mut p = Fields::new();
        p.insert("actor".into(), J::from("-"));
        b.update(EVENT_TABLE, &id, &p)?;
    }
    Ok(())
}

impl Auth {
    /// Whether the person at a signed-in session knows the password of the account, and has its
    /// second factor when it has one: what an answer that cannot be taken back is asked for. A
    /// miss counts toward the lockout, as at the sign-in.
    pub fn confirm_person(
        &self,
        name: &str,
        password: &str,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<(), MfaError> {
        let _g = self.mfa_guard()?;
        if self.locked_out(name) {
            return Err(MfaError::Locked(
                "too many attempts, try again in a minute".into(),
            ));
        }
        if !self.password_ok(name, password)? {
            self.record_failure(name).map_err(MfaError::Unavailable)?;
            return Err(MfaError::BadPassword);
        }
        self.second_factor_if_any(name, code, recovery)
    }

    /// The second factor alone, for a person who has no password here (they sign in with Google).
    /// An account without a second factor passes.
    pub fn confirm_second_factor(
        &self,
        name: &str,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<(), MfaError> {
        let _g = self.mfa_guard()?;
        self.second_factor_if_any(name, code, recovery)
    }

    fn second_factor_if_any(
        &self,
        name: &str,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<(), MfaError> {
        if self
            .has_second_factor(name)
            .map_err(MfaError::Unavailable)?
        {
            self.check_second_factor(name, code, recovery)?;
        }
        Ok(())
    }

    /// Whether the account may run this server (`platform.admin`, or every group).
    pub fn is_administrator(&self, name: &str) -> Result<bool, String> {
        Ok(self
            .try_principal(name)?
            .is_some_and(|p| p.groups.contains(ADMIN_GROUP) || p.groups.contains("*")))
    }

    /// Let nobody in to the account any more, and end everything that is signed in to it. When
    /// that was done before, or there is no such account, nothing is written, the log included.
    pub fn close_account(&self, name: &str) -> Result<(), String> {
        let Some(u) = self.backend.get("auth_user", name)?.map(J::Object) else {
            return Ok(());
        };
        let closed = u["disabled"].as_bool() == Some(true)
            && u["offboarded"].as_bool() == Some(true)
            && account::owed_notes(&u).is_empty();
        if !closed {
            self.operator_offboard(name, "the account is being deleted")?;
        }
        Ok(())
    }

    /// Remove every row about the account `name`, which nobody can sign in to any more
    /// ([`Auth::close_account`]): its tokens, half-finished sign-ins, passkeys, devices, grants
    /// and bindings, its lines of the security log, and last, in one step with `last`, the account
    /// and the outside identity that made it. `last` is what the caller has to drop with it: when
    /// the account is gone, so is the note that it is being deleted, and a new account of the same
    /// name can never be taken for the old one.
    pub fn erase_account(&self, name: &str, last: Vec<Op>) -> Result<(), String> {
        let _g = self.mfa_guard().map_err(admin::describe)?;
        let b = &*self.backend;
        for (gid, _) in b.find("oauth_grant", "owner", &J::from(name))? {
            for (rid, _) in b.find("oauth_refresh", "grant", &J::from(gid.as_str()))? {
                b.delete("oauth_refresh", &rid)?;
            }
        }
        for (table, field) in ROWS {
            for (id, _) in b.find(table, field, &J::from(name))? {
                b.delete(table, &id)?;
            }
        }
        clear_log(b, name)?;
        // The counter of wrong passwords holds the name in its key; it would go in a minute.
        let _ = b.counter_reset(&Self::failure_key(name));
        let mut ops: Vec<Op> = b
            .find(EXTERNAL_TABLE, "user", &J::from(name))?
            .into_iter()
            .map(|(id, _)| Op::Delete {
                model: EXTERNAL_TABLE.into(),
                id,
            })
            .collect();
        if b.get("auth_user", name)?.is_some() {
            ops.push(Op::Delete {
                model: "auth_user".into(),
                id: name.into(),
            });
        }
        ops.extend(last);
        b.apply_checked(&ops).map_err(|e| e.to_string())
    }
}
