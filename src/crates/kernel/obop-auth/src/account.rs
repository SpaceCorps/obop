//! Sessions, password and account management of the signed-in human, and the administrator's
//! view of the accounts (B7, D59). Every change that matters is written to the security event
//! log (`security_event`) with who did it; nothing logged or returned is a secret.

use crate::{Auth, Change, bump_epoch, hex, random_bytes, str_list, token_hash};
use obop_commands::audit::rfc3339;
use obop_commands::{ADMIN_GROUP, MfaError, Principal};
use obop_storage::Fields;
use serde_json::{Value as J, json};

/// What ending the devices of a person has done so far, kept across the tries of one request: how
/// many were ended.
#[derive(Default)]
pub(crate) struct DeviceTally {
    pub ended: usize,
}

/// Shortest password anyone may choose.
pub const MIN_PASSWORD_CHARS: usize = 12;

fn person(p: &Principal) -> Result<&str, MfaError> {
    // Agent tokens are not people: they have no password, sessions or accounts to manage. Nor is
    // the narrowed token of a mobile app.
    if p.is_person() {
        Ok(&p.id)
    } else {
        Err(MfaError::NotFound)
    }
}

/// The notes of an account that say which change has not yet ended all the sessions it should
/// (`sessions_owed`), by the name of the change. Only notes of the current shape are read.
pub(crate) fn owed_notes(u: &J) -> Fields {
    u["sessions_owed"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter(|(_, v)| v.is_object())
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default()
}

fn admin_name(p: &Principal) -> Result<&str, MfaError> {
    let n = person(p)?;
    if p.groups.contains(ADMIN_GROUP) && !p.mfa_limited {
        Ok(n)
    } else {
        Err(MfaError::NotFound)
    }
}

impl Auth {
    /// A flag of the account that is set to `true`. A read the store refused is the error, never
    /// "not set": a sign-in decided from a refused read would let a disabled or Microsoft-only
    /// account in, or skip its second factor (N22).
    pub(crate) fn account_flag(&self, name: &str, key: &str) -> Result<bool, String> {
        Ok(self
            .backend
            .get("auth_user", name)?
            .is_some_and(|u| u.get(key).and_then(J::as_bool) == Some(true)))
    }

    /// Whether an administrator disabled the account.
    pub(crate) fn is_disabled(&self, name: &str) -> Result<bool, String> {
        self.account_flag(name, "disabled")
    }

    pub(crate) fn must_change_password(&self, name: &str) -> Result<bool, String> {
        self.account_flag(name, "must_change_password")
    }

    /// Revoke the sessions of a user, all but the one whose token hash is `keep`. Agent tokens
    /// are separate credentials and are not touched. Returns how many ended.
    ///
    /// Every caller has just changed something (a password, the groups, the account itself) that
    /// the other sessions must not outlive, so a refused list or revoke is never "0 ended": it is
    /// tried again, and if it is still refused the request fails as a partial one
    /// ([`Auth::needed`]).
    pub(crate) fn revoke_user_sessions(
        &self,
        name: &str,
        keep: Option<&str>,
        ch: &Change,
    ) -> Result<usize, MfaError> {
        self.revoke_sessions_until(name, keep, None, ch)
    }

    /// As [`Auth::revoke_user_sessions`], limited to the sessions that began at `until` or
    /// before: finishing a revocation later must not sign out the sessions made since.
    fn revoke_sessions_until(
        &self,
        name: &str,
        keep: Option<&str>,
        until: Option<u64>,
        ch: &Change,
    ) -> Result<usize, MfaError> {
        let mut n = 0;
        // The credential that changed was what let the person sign in on a phone too: a device is
        // a sign-in like a session, and ends with them (the app signs in again through the system
        // browser, with the new credential). First, so that a step the store refuses leaves the
        // sessions as live as the entry of the log says. Each device is written to the log before
        // it is ended, so a later step that fails does not lose the entry.
        let mut devices = DeviceTally::default();
        self.needed(ch, "ending the devices", || {
            self.end_devices(name, until, &ch.actor, ch.kind, &mut devices)
        })?;
        self.needed(ch, "ending the sessions", || {
            for (id, t) in self.backend.list("auth_token")? {
                let t = J::Object(t);
                if t["owner"].as_str() == Some(name)
                    && t["kind"].as_str() == Some("user")
                    && t["revoked"].as_bool() != Some(true)
                    && keep != Some(id.as_str())
                    && until.is_none_or(|u| t["created_at"].as_u64().is_none_or(|c| c <= u))
                {
                    let mut p = Fields::new();
                    p.insert("revoked".into(), J::Bool(true));
                    if self.backend.update("auth_token", &id, &p)? {
                        n += 1;
                    }
                }
            }
            Ok(())
        })?;
        Ok(n)
    }

    /// End the devices of `name` that are still in force (and, with `until`, were registered at
    /// that time or before): the refresh-token family and the access token of the device, then the
    /// record together with its one `device_revoked` entry of the security log (`actor`, `why`) in
    /// one atomic batch (`devices::end_with_entry`, L11), so the entry exists exactly when the
    /// device was ended: a repeat writes no second one, and a refused batch loses none. Every step
    /// reads again what is left, so a repeat finishes what a refused store left undone. `tally`
    /// counts the devices ended, also by a call that fails part way.
    ///
    /// Only rows this crate's partner wrote (`devices::is_ours`) are touched: a table of the same
    /// name that somebody else once filled is not ours to end.
    pub(crate) fn end_devices(
        &self,
        name: &str,
        until: Option<u64>,
        actor: &str,
        why: &str,
        tally: &mut DeviceTally,
    ) -> Result<(), String> {
        use obop_commands::devices as dev;
        let cutoff = until.map(dev::instant);
        for (id, d) in self.backend.find(dev::MODEL, "user", &J::from(name))? {
            if !dev::is_active(&d) || !dev::is_ours(&d) {
                continue;
            }
            if let Some(c) = &cutoff
                && d.get("registered_at")
                    .and_then(J::as_str)
                    .is_some_and(|r| r > c.as_str())
            {
                continue;
            }
            let now = self.now();
            if let Some(gid) = d.get("grant").and_then(J::as_str)
                && let Some(g) = self.backend.get("oauth_grant", gid)?
            {
                if g.get("revoked").and_then(J::as_bool) != Some(true) {
                    let mut p = Fields::new();
                    p.insert("revoked".into(), J::Bool(true));
                    p.insert("revoked_at".into(), J::from(now));
                    self.backend.update("oauth_grant", gid, &p)?;
                }
                if let Some(a) = g.get("access_id").and_then(J::as_str) {
                    let mut p = Fields::new();
                    p.insert("revoked".into(), J::Bool(true));
                    self.backend.update("auth_token", a, &p)?;
                }
                for (rid, _) in self.backend.find("oauth_refresh", "grant", &J::from(gid))? {
                    self.backend.delete("oauth_refresh", &rid)?;
                }
            }
            // The device and its entry of the log in one batch (L11): last, so a step above that
            // the store refuses leaves the device in force for the repeat, with no entry yet.
            if dev::end_with_entry(
                &*self.backend,
                &id,
                now,
                name,
                actor,
                &format!("{}: ended by {why}", dev::describe(&d, &id)),
            )? {
                tally.ended += 1;
            }
        }
        Ok(())
    }

    /// Write down, before the change is made, that its sessions are owed a revocation (`op`
    /// names the change; `keep` is the session that made it and stays). If the change commits
    /// and ending the sessions is then refused for long enough, the repeat of the same request
    /// finds this and finishes the work (D74); without it the repeat would meet "two-factor is
    /// not on" or "no such passkey" and the sessions of a stolen password would live on.
    ///
    /// The notes of an account are one object by `op` (`sessions_owed.<op> = {keep, at}`), so a
    /// pending offboarding survives a later reset or disable, and taking one note back leaves the
    /// others. The caller holds the account lock (`mfa_guard`), so the object is read, changed and
    /// written without another writer in between.
    ///
    /// Returns the note of the same change that was there already (an earlier request of it that
    /// could not finish): a note that existed is never taken back, see [`Auth::retract_owed`].
    pub(crate) fn owe_revocation(
        &self,
        name: &str,
        op: &str,
        keep: Option<&str>,
    ) -> Result<Option<J>, MfaError> {
        let previous = owed_notes(&self.user_record(name)?).remove(op);
        let patch = self.owed_patch(name, op, keep)?;
        // Not a change of the request: if the change it announces is then refused, nothing was
        // changed and the answer says so (it was answered "partial" for a note alone).
        obop_storage::fault::uncounted(|| self.put(name, &patch))?;
        Ok(previous)
    }

    /// The patch that adds the note of `op` to the notes the account has, for a caller that writes
    /// it in the same atomic batch as its change.
    pub(crate) fn owed_patch(
        &self,
        name: &str,
        op: &str,
        keep: Option<&str>,
    ) -> Result<Fields, MfaError> {
        let mut owed = owed_notes(&self.user_record(name)?);
        owed.insert(op.into(), json!({"keep": keep, "at": self.now()}));
        let mut p = Fields::new();
        p.insert("sessions_owed".into(), J::Object(owed));
        Ok(p)
    }

    /// The revocation of `op` was done: forget it is owed (the notes of other changes stay).
    /// Best effort: a note left behind only makes the next repeat of the same change end the
    /// sessions that began before it, once more.
    pub(crate) fn clear_owed(&self, name: &str, op: &str) {
        let _ = obop_storage::fault::patiently(3, std::time::Duration::from_millis(100), || {
            obop_storage::fault::uncounted_allowed(|| {
                let Some(u) = self.backend.get("auth_user", name)? else {
                    return Ok(());
                };
                let mut owed = owed_notes(&J::Object(u));
                if owed.remove(op).is_none() {
                    return Ok(());
                }
                let mut p = Fields::new();
                p.insert(
                    "sessions_owed".into(),
                    if owed.is_empty() {
                        J::Null
                    } else {
                        J::Object(owed)
                    },
                );
                self.backend.update("auth_user", name, &p).map(|_| ())
            })
        });
    }

    /// Take the note of `op` back after the change it announced was refused, if that change
    /// certainly did not happen: the store refused it before it began (a full pool, a statement
    /// that was rolled back, the guard) and the change made no commit (`changes_before` is
    /// [`obop_storage::fault::change_count`] taken before it). After a refusal whose outcome is
    /// unknown (the connection broke while the change was in flight) or after a change that did
    /// commit in part, the note stays: the repeat needs it, and a note for a change that did not
    /// happen only makes that repeat end the older sessions once more.
    ///
    /// `previous` is what [`Auth::owe_revocation`] replaced: a note an earlier request of the same
    /// change left (its sessions or tokens are still owed) is put back, not removed.
    pub(crate) fn retract_owed(
        &self,
        name: &str,
        op: &str,
        e: &MfaError,
        changes_before: u32,
        previous: Option<J>,
    ) {
        let unknown =
            matches!(e, MfaError::Unavailable(m) if obop_storage::fault::may_have_applied(m));
        if unknown || obop_storage::fault::change_count() != changes_before {
            return;
        }
        match previous {
            None => self.clear_owed(name, op),
            Some(note) => {
                let _ = obop_storage::fault::patiently(
                    3,
                    std::time::Duration::from_millis(100),
                    || {
                        obop_storage::fault::uncounted_allowed(|| {
                            let Some(u) = self.backend.get("auth_user", name)? else {
                                return Ok(());
                            };
                            let mut owed = owed_notes(&J::Object(u));
                            owed.insert(op.into(), note.clone());
                            let mut p = Fields::new();
                            p.insert("sessions_owed".into(), J::Object(owed));
                            self.backend.update("auth_user", name, &p).map(|_| ())
                        })
                    },
                );
            }
        }
    }

    /// A repeat of the change `op` that already happened: if it left a revocation owed, do it
    /// now and say how many sessions ended (`Some`); else `None`, and the caller answers as it did.
    pub(crate) fn finish_owed(
        &self,
        name: &str,
        op: &str,
        ch: &Change,
    ) -> Result<Option<usize>, MfaError> {
        let u = self.user_record(name)?;
        let Some(owed) = owed_notes(&u).remove(op) else {
            return Ok(None);
        };
        let keep = owed["keep"].as_str().map(String::from);
        // The cutoff is the change of the credentials, not the note written before it (L16): a
        // sign-in that finished between the two passed the epoch compare with the old epoch and
        // must end too. One made after the change carries the new epoch and is spared.
        let changed = u.get("epoch_at").and_then(J::as_u64).unwrap_or(0);
        let until = owed["at"].as_u64().map(|at| at.max(changed));
        let n = self.revoke_sessions_until(name, keep.as_deref(), until, ch)?;
        self.clear_owed(name, op);
        Ok(Some(n))
    }

    /// Remove tokens that ended a day ago or more, and spent second-step tokens. Runs at most
    /// once every ten minutes across all server processes.
    pub(crate) fn purge_tokens(&self) {
        self.purge_old_sso_lines();
        let first = self
            .backend
            .counter_add("auth.purge", 600_000, false)
            .is_ok_and(|n| n == 1);
        if !first {
            return;
        }
        let cutoff = self.now().saturating_sub(86_400);
        for (id, t) in self.backend.list("auth_token").unwrap_or_default() {
            // A service key (D102) is never purged here: its row is what makes a revoked or ended
            // key stay refused, listed as such, and impossible to import again by its hash. It goes
            // with nothing but its account's own retirement rules.
            if t.get("kind").and_then(J::as_str) == Some("service") {
                continue;
            }
            let ended = t
                .get("expires_at")
                .and_then(J::as_u64)
                .is_some_and(|e| e < cutoff)
                || (t.get("revoked").and_then(J::as_bool) == Some(true)
                    && t.get("created_at")
                        .and_then(J::as_u64)
                        .is_none_or(|c| c < cutoff));
            if ended {
                let _ = self.backend.delete("auth_token", &id);
            }
        }
        for (id, t) in self.backend.list("auth_mfa_token").unwrap_or_default() {
            if t.get("expires_at")
                .and_then(J::as_u64)
                .is_none_or(|e| e < cutoff)
            {
                let _ = self.backend.delete("auth_mfa_token", &id);
            }
        }
    }

    // ---- the person's own sessions ----------------------------------------------------------

    pub(crate) fn sessions_impl(&self, p: &Principal, session: &str) -> Result<J, MfaError> {
        let name = person(p)?;
        let (now, current) = (self.now(), token_hash(session));
        let mut rows: Vec<(u64, J)> = self
            .backend
            .list("auth_token")
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, t)| {
                t.get("owner").and_then(J::as_str) == Some(name)
                    && t.get("kind").and_then(J::as_str) == Some("user")
                    && t.get("revoked").and_then(J::as_bool) != Some(true)
                    && t.get("expires_at")
                        .and_then(J::as_u64)
                        .is_none_or(|e| e > now)
            })
            .map(|(id, t)| {
                let created = t.get("created_at").and_then(J::as_u64);
                (
                    created.unwrap_or(0),
                    json!({
                        // A prefix of the hash that is stored; it cannot be turned into the token.
                        "id": &id[..12.min(id.len())],
                        "created_at": created.map(rfc3339),
                        "expires_at": t.get("expires_at").and_then(J::as_u64).map(rfc3339),
                        "current": id == current,
                        "limited": t.get("limited").and_then(J::as_bool) == Some(true),
                    }),
                )
            })
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.0));
        Ok(json!({"user": name, "sessions": rows.into_iter().map(|(_, r)| r).collect::<Vec<_>>()}))
    }

    pub(crate) fn revoke_sessions_impl(
        &self,
        p: &Principal,
        session: &str,
        keep_current: bool,
    ) -> Result<usize, MfaError> {
        let name = person(p)?;
        let h = token_hash(session);
        let ch = Change::new(name, "sessions_revoked", name, "sessions signed out");
        let n = self.revoke_user_sessions(name, keep_current.then_some(h.as_str()), &ch)?;
        self.event(
            name,
            "sessions_revoked",
            name,
            &format!(
                "{n} session(s) signed out{}",
                if keep_current { ", this one kept" } else { "" }
            ),
        );
        Ok(n)
    }

    // ---- password -----------------------------------------------------------------------------

    pub(crate) fn change_password_impl(
        &self,
        p: &Principal,
        session: &str,
        current: &str,
        new: &str,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<(), MfaError> {
        let name = person(p)?;
        let _g = self.mfa_guard()?;
        if self.locked_out(name) {
            return Err(MfaError::Locked(
                "too many attempts, try again in a minute".into(),
            ));
        }
        let u = self.user_record(name)?;
        // An account that signs in with Google and never chose a password has none to change.
        self.refuse_without_password(name)?;
        // A Microsoft-only account has no password to change (the hash that is left is not
        // accepted by `password_ok`); say so instead of "wrong password".
        if u["sso_only"].as_bool() == Some(true) {
            return Err(MfaError::Invalid(
                "this account signs in with Microsoft only: there is no password to change".into(),
            ));
        }
        if !self.password_ok(name, current)? {
            self.record_failure(name).map_err(MfaError::Unavailable)?;
            self.event(
                name,
                "password_change_failed",
                name,
                "wrong current password",
            );
            return Err(MfaError::BadPassword);
        }
        // With two-factor on, the password alone does not change the password.
        if self
            .has_second_factor(name)
            .map_err(MfaError::Unavailable)?
        {
            self.check_second_factor(name, code, recovery)?;
        }
        if new.chars().count() < MIN_PASSWORD_CHARS {
            return Err(MfaError::Invalid(format!(
                "the new password must be at least {MIN_PASSWORD_CHARS} characters"
            )));
        }
        if new == current {
            return Err(MfaError::Invalid(
                "the new password must differ from the current one".into(),
            ));
        }
        let hash = self.hash_password(new).map_err(MfaError::Unavailable)?;
        let mut patch = Fields::new();
        patch.insert("password_hash".into(), J::from(hash));
        patch.insert("must_change_password".into(), J::Bool(false));
        patch.insert("password_changed_at".into(), J::from(self.now()));
        bump_epoch(&mut patch, self.now());
        self.put(name, &patch)?;
        let h = token_hash(session);
        // A repeat would need the old password, which no longer works (and counts towards the
        // lockout): the person ends the other sessions themselves.
        let ch = Change::new(name, "password_change", name, "password changed").then(
            "the other sessions are still live: sign out everywhere under Security (a repeat of this request needs the old password, which no longer works)",
        );
        let n = self.revoke_user_sessions(name, Some(&h), &ch)?;
        // The session that proved the old password may now do everything its person may, unless
        // two-factor enrolment is still owed.
        let groups = str_list(&u["groups"]);
        // The other sessions are ended by now: what is missing from here on is not the same as
        // above, and so is what the person can do about it.
        let ch = Change::new(name, "password_change", name, "password changed").then(
            "the other sessions are already ended; this session is still limited: sign in again",
        );
        // Read until no read of it was refused: a policy read as "not required" because the store
        // refused the lookup would free a session that still owes its two-factor enrolment.
        let still_limited = self
            .settled(|| Ok(self.enrolment_required_for(&groups)? && !self.has_second_factor(name)?))
            .and_then(|r: Result<bool, String>| r.map_err(MfaError::Unavailable))
            .map_err(|e| match e {
                MfaError::Unavailable(m) => {
                    self.incomplete(&ch, "reading the two-factor policy", m)
                }
                other => other,
            })?;
        let mut lift = Fields::new();
        lift.insert("limited".into(), J::Bool(still_limited));
        self.needed(&ch, "lifting the limit of this session", || {
            self.backend.update("auth_token", &h, &lift)
        })?;
        self.event(
            name,
            "password_change",
            name,
            &format!("password changed; {n} other session(s) signed out"),
        );
        Ok(())
    }

    // ---- administrators ---------------------------------------------------------------------

    pub(crate) fn users_impl(&self, admin: &Principal) -> Result<J, MfaError> {
        admin_name(admin)?;
        let now = self.now();
        let mut sessions: std::collections::HashMap<String, usize> = Default::default();
        for (_, t) in self.backend.list("auth_token").unwrap_or_default() {
            if t.get("kind").and_then(J::as_str) == Some("user")
                && t.get("revoked").and_then(J::as_bool) != Some(true)
                && t.get("expires_at")
                    .and_then(J::as_u64)
                    .is_none_or(|e| e > now)
                && let Some(o) = t.get("owner").and_then(J::as_str)
            {
                *sessions.entry(o.to_string()).or_default() += 1;
            }
        }
        let mut passkeys: std::collections::HashMap<String, usize> = Default::default();
        for (_, k) in self
            .backend
            .list(crate::passkey::PASSKEY_TABLE)
            .unwrap_or_default()
        {
            if let Some(o) = k.get("user").and_then(J::as_str) {
                *passkeys.entry(o.to_string()).or_default() += 1;
            }
        }
        // Who is bound to a Microsoft identity (D91): the object id. A binding the open sign-in
        // governs (D106) also has the address and the name the token gave.
        let mut bound: std::collections::HashMap<String, String> = Default::default();
        let mut profile: std::collections::HashMap<String, (J, J)> = Default::default();
        for (_, l) in self
            .backend
            .list(crate::oidc::LINK_TABLE)
            .unwrap_or_default()
        {
            if let (Some(u), Some(o)) = (
                l.get("user").and_then(J::as_str),
                l.get("oid").and_then(J::as_str),
            ) {
                bound.insert(u.to_string(), o.to_string());
                if l.get("open").and_then(J::as_bool) == Some(true) {
                    profile.insert(
                        u.to_string(),
                        (
                            l.get("email").cloned().unwrap_or(J::Null),
                            l.get("name").cloned().unwrap_or(J::Null),
                        ),
                    );
                }
            }
        }
        // Who is connected to, or waiting for, a Google account (D125).
        let google = self.google_states();
        let mut users: Vec<J> = self
            .backend
            .list("auth_user")
            .unwrap_or_default()
            .into_iter()
            .map(|(name, u)| {
                json!({
                    "sso_only": u.get("sso_only").and_then(J::as_bool) == Some(true),
                    "sso_oid": bound.get(&name),
                    "sso_email": profile.get(&name).map(|p| p.0.clone()).unwrap_or(J::Null),
                    "sso_name": profile.get(&name).map(|p| p.1.clone()).unwrap_or(J::Null),
                    "google_state": google.get(&name).map(|g| g.0),
                    "google_email": google.get(&name).map(|g| g.1.as_str()),
                    "passwordless": u.get("passwordless").and_then(J::as_bool) == Some(true),
                    // No password at all, or one nobody knows (an account the open Microsoft
                    // sign-in made has neither the hash nor the `passwordless` flag).
                    "has_password": u.get("password_hash").is_some_and(J::is_string)
                        && u.get("passwordless").and_then(J::as_bool) != Some(true),
                    "name": name,
                    "groups": str_list(&u["groups"]),
                    "admin": str_list(&u["groups"]).iter().any(|g| g == ADMIN_GROUP),
                    "disabled": u.get("disabled").and_then(J::as_bool) == Some(true),
                    "offboarded": u.get("offboarded").and_then(J::as_bool) == Some(true),
                    "mfa_enabled": u.get("mfa_enabled").and_then(J::as_bool) == Some(true)
                        || passkeys.get(&name).is_some_and(|n| *n > 0),
                    "passkeys": passkeys.get(&name).copied().unwrap_or(0),
                    "must_change_password": u.get("must_change_password").and_then(J::as_bool) == Some(true),
                    "sessions": sessions.get(&name).copied().unwrap_or(0),
                })
            })
            .collect();
        users.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        Ok(json!({"users": users}))
    }

    pub(crate) fn set_user_disabled_impl(
        &self,
        admin: &Principal,
        target: &str,
        disabled: bool,
    ) -> Result<(), MfaError> {
        let actor = admin_name(admin)?;
        // An approved proposal of an agent runs as `alice/agent`, which may not disable `alice`.
        let user = obop_commands::account_of(actor);
        self.set_disabled_as(actor, Some(user), target, disabled)
    }

    /// `actor_user`: the account the actor signs in as, which may not disable itself; `None` for
    /// the operator's CLI.
    pub(crate) fn set_disabled_as(
        &self,
        actor: &str,
        actor_user: Option<&str>,
        target: &str,
        disabled: bool,
    ) -> Result<(), MfaError> {
        let target = target.trim().to_lowercase();
        if actor_user == Some(target.as_str()) {
            return Err(MfaError::Invalid(
                "you cannot disable your own account".into(),
            ));
        }
        let _g = self.mfa_guard()?;
        let u = self.known_user(&target)?;
        let is_admin = str_list(&u["groups"]).iter().any(|g| g == ADMIN_GROUP);
        let was = u["disabled"].as_bool() == Some(true);
        // The rule counts the administrators who sign in without Microsoft only (D91): an
        // account that has no sign-in of its own does not keep the instance reachable (with
        // `OBOP_SSO_BREAK_GLASS_MIN` 0 every administrator counts). A refused list is the store's
        // trouble, not "none".
        if disabled && !was && is_admin && self.other_admins(&target)? == 0 {
            return Err(MfaError::Invalid(format!(
                "the last enabled administrator cannot be disabled{}",
                self.microsoft_only_admins_note()
            )));
        }
        // While accounts depend on Microsoft, the break-glass administrators (2 unless the server
        // says another number) keep a sign-in of their own.
        let warning = if disabled && !was {
            self.guard_break_glass(&target, actor_user.is_none())?
        } else {
            None
        };
        let mut patch = Fields::new();
        patch.insert("disabled".into(), J::Bool(disabled));
        bump_epoch(&mut patch, self.now());
        let was_offboarded = u["offboarded"].as_bool() == Some(true);
        if !disabled && was_offboarded {
            patch.insert("offboarded".into(), J::Bool(false));
        }
        // An account that is already disabled keeps the note it has (an offboarding's is stronger).
        let note = disabled && !was;
        let mut previous = None;
        if note {
            // Written before the account goes: if ending its sessions is then refused, enabling
            // it later finishes that first (D74).
            previous = self.owe_revocation(&target, "user_disable", None)?;
        } else if !disabled {
            // What a disable or an offboarding could not end comes first, or enabling would bring
            // it back; if that is refused the account stays as it is.
            let ch = Change::new(&target, "user_enable", actor, "account enabled");
            self.settle_before_enable(&target, &ch)?;
        }
        let before = obop_storage::fault::change_count();
        if let Err(e) = self.put(&target, &patch) {
            if note {
                self.retract_owed(&target, "user_disable", &e, before, previous);
            }
            return Err(e);
        }
        if disabled {
            let ch = Change::new(&target, "user_disable", actor, "account disabled");
            let n = self.revoke_user_sessions(&target, None, &ch)?;
            if note {
                self.clear_owed(&target, "user_disable");
            }
            self.event(
                &target,
                "user_disable",
                actor,
                &format!(
                    "account disabled; {n} session(s) signed out; its tokens stop working{}",
                    warning.map(|w| format!("; {w}")).unwrap_or_default()
                ),
            );
        } else if was_offboarded {
            self.event(
                &target,
                "user_enable",
                actor,
                "account enabled after offboarding; the sessions, agent tokens and connected apps revoked then stay revoked",
            );
        } else {
            self.event(&target, "user_enable", actor, "account enabled");
        }
        Ok(())
    }

    pub(crate) fn reset_user_password_impl(
        &self,
        admin: &Principal,
        target: &str,
        temporary: &str,
    ) -> Result<(), MfaError> {
        let actor = admin_name(admin)?;
        let target = target.trim().to_lowercase();
        if target == actor {
            return Err(MfaError::Invalid(
                "change your own password under Security with your current password".into(),
            ));
        }
        if temporary.chars().count() < MIN_PASSWORD_CHARS {
            return Err(MfaError::Invalid(format!(
                "the temporary password must be at least {MIN_PASSWORD_CHARS} characters"
            )));
        }
        let _g = self.mfa_guard()?;
        let user = self.known_user(&target)?;
        // An account that signs in with Microsoft only (D91) has no password sign-in, so a
        // temporary password would be a way in that the setting was meant to close.
        if user["sso_only"].as_bool() == Some(true) {
            return Err(MfaError::Invalid(
                "the account signs in with Microsoft only: turn that off before setting a password"
                    .into(),
            ));
        }
        let hash = self
            .hash_password(temporary)
            .map_err(MfaError::Unavailable)?;
        let mut patch = Fields::new();
        patch.insert("password_hash".into(), J::from(hash));
        patch.insert("must_change_password".into(), J::Bool(true));
        // An account that an outside sign-in made (`external.rs`) has a password from here on, and
        // both ways in. Left as it was, the reset would say it worked and the password would not.
        if user["passwordless"].as_bool() == Some(true) {
            patch.insert("passwordless".into(), J::Bool(false));
        }
        bump_epoch(&mut patch, self.now());
        self.put(&target, &patch)?;
        let ch = Change::new(&target, "password_reset", actor, "temporary password set");
        let n = self.revoke_user_sessions(&target, None, &ch)?;
        // A person locked out by wrong guesses may need this to get back in at all.
        let _ = self.backend.counter_reset(&Self::failure_key(&target));
        self.event(
            &target,
            "password_reset",
            actor,
            &format!("temporary password set; {n} session(s) signed out; a new password is required at the next sign-in"),
        );
        Ok(())
    }
}

/// A random temporary password for tools that need to suggest one (24 hex digits, 96 bits).
pub fn suggest_temporary_password() -> String {
    hex(&random_bytes::<12>())
}

#[cfg(test)]
mod tests;
