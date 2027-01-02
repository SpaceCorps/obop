//! Sign-in with Microsoft Entra (D91, ratified by OR-38): the provider's configuration, the checks of the
//! id token, the binding of a Microsoft identity to an account, the one-time code and the
//! session. The browser round trip and the two calls to the provider are in `obop-http`; this
//! crate never touches the network and is the only one that mints a session.
//!
//! Records (outside the module registry, like the other `auth_*` records):
//!
//! - `auth_sso_provider`, one record `provider`: kind, tenant, client id, the client secret sealed
//!   under `OBOP_SECRET_KEY` (purpose `sso-client-secret`), enabled, who and when. Re-sealed by
//!   `obop secrets rotate` (the inventory in `obop-keys`).
//! - `auth_sso_link`, one record per binding, keyed by the SHA-256 of `issuer|tenant|oid`, so the
//!   store's own unique key is the rule "one Microsoft identity, one account": the account, the
//!   object id and the tenant, who bound it and when. Never by e-mail, name or user principal name.
//! - `sso_only` on `auth_user`: the account has no password or passkey sign-in of its own.
//! - Short-lived: the one-time code, in the shared key-value store as `auth.sso:<SHA-256>`.
//! - The open sign-in (D106, `open`): the provider's settings `auto_create`, `allowed_domains`,
//!   `default_groups` and `trust_idp_for_admins`, the grant list `auth_sso_grant`, and on a
//!   governed binding the address and the name the token gave (`email`, `name`, `open`).
//!
//! Nothing of the provider is kept but the binding: the id token is read and dropped (with the
//! open sign-in on, the binding also keeps the admitted address and the name).
//!
//! Sign in with Google (D125, `google_link`) is a second provider with records and rules of its
//! own; it shares the one-time code and the last step of a sign-in with the Microsoft one.

pub mod google_link;
pub mod open;
/// The checks of a Google id token, for the control plane's sign-up app (`obop-platform`).
pub use obop_auth_protocols::oidc::google;
pub use obop_auth_protocols::oidc::{hosted, verify};

#[cfg(any(test, feature = "test-support"))]
pub use obop_auth_protocols::oidc::soft;

#[cfg(test)]
mod open_tests;
#[cfg(test)]
mod tests;

use crate::mfa::SessionError;
use crate::webauthn::sha256;
use crate::{Auth, Change, Epoch, bump_epoch, epoch_of, hex, random_bytes, str_list};
use obop_commands::{
    ADMIN_GROUP, AnonGroup, AnonLine, GoogleSsoChange, GoogleSsoIdentity, GoogleSsoLeg,
    GoogleSsoProvider, LoginOutcome, MfaError, Principal, SsoApi, SsoEndpoints, SsoError,
    SsoFlowSignIn, SsoIdentity, SsoLeg, SsoProvider,
};
use obop_storage::Fields;
use serde_json::{Value as J, json};
use verify::{Expect, Jwks, VerifyError};

pub const PROVIDER_TABLE: &str = "auth_sso_provider";
pub const LINK_TABLE: &str = "auth_sso_link";
const PROVIDER_ID: &str = "provider";
/// The purpose the client secret is sealed for.
pub const SECRET_PURPOSE: &str = "sso-client-secret";
/// How long a one-time code lives, in seconds.
pub const CODE_SECS: u64 = 60;
/// Administrators that stay able to sign in locally (password and a second factor) when an account
/// is made SSO-only, unless the server says another number: see [`Auth::break_glass_min`].
pub use obop_commands::BREAK_GLASS_MIN;
const MAX_SECRET_CHARS: usize = 512;
/// How long a line about a sign-in with no account to be named under is written once per source,
/// kind and [`AnonLine`] (`audit_throttled`), in milliseconds.
const THROTTLE_MS: u64 = 10 * 60 * 1000;
/// The most such lines that are written in an hour, for all sources together, in each of the
/// three groups of [`AnonLine::group`] (`audit_throttled`). Past it one summary line is written
/// and the rest are counted.
pub const ANON_LINES_PER_HOUR: u64 = 60;

/// How long an agent token of an account bound to a Microsoft identity lives (N18; the owner's
/// choice, ratified with D91 by OR-38: 90 days).
pub const MICROSOFT_AGENT_TOKEN_SECS: u64 = 90 * 86_400;

/// How long the lines that a sign-in with an outside identity writes to the security log
/// ([`OIDC_KINDS`]) are kept, in days (N12; the owner's default of 2026-11-17: twelve months). They
/// name Microsoft object ids, or the email address of a control plane account, which are personal
/// data. A whole number of days in `OBOP_OIDC_LOG_RETENTION_DAYS` changes it.
pub const OIDC_LOG_RETENTION_DAYS: u64 = 365;

/// The kinds of line that a sign-in with an outside identity writes, Microsoft's on an instance
/// (`oidc_*`) and Google's on the control plane (`google_*`, `obop-platform`): what the retention
/// of N12 removes.
pub const OIDC_KINDS: &[&str] = &[
    "oidc_provider_configured",
    "oidc_provider_cleared",
    "oidc_bind",
    "oidc_unbind",
    "oidc_sso_only",
    "oidc_start",
    "oidc_login",
    "oidc_refused",
    "oidc_cancelled",
    "oidc_error",
    "microsoft_signup",
    "microsoft_login",
    "microsoft_refused",
    "google_signup",
    "google_login",
    "google_refused",
];

/// The retention of those lines: `OBOP_OIDC_LOG_RETENTION_DAYS` when it is a whole number
/// of days of at least one, else [`OIDC_LOG_RETENTION_DAYS`].
pub fn oidc_log_retention_days() -> u64 {
    std::env::var("OBOP_OIDC_LOG_RETENTION_DAYS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|d| *d >= 1)
        .unwrap_or(OIDC_LOG_RETENTION_DAYS)
}
const ANON_WINDOW_MS: u64 = 60 * 60 * 1000;
/// How long the number of lines that were left out is kept to be reported by the first line of
/// the next hour.
const ANON_DROPPED_MS: u64 = 24 * ANON_WINDOW_MS;

/// The counter of the lines written in this hour in one group.
pub fn anon_count_key(group: AnonGroup) -> String {
    format!("auth.evt:sso:hour:{}", group.word())
}

/// The counter of the lines of one group that were left out and not reported yet.
pub fn anon_dropped_key(group: AnonGroup) -> String {
    format!("auth.evt:sso:dropped:{}", group.word())
}

/// The counter that says a line of this kind and sort from this source was written lately. The
/// text of the line is not part of it: it can carry what the caller chose.
pub fn throttle_key(source: &str, kind: &str, line: AnonLine) -> String {
    format!(
        "auth.evt:sso:{}",
        hex(&sha256(
            format!("{source}\n{kind}\n{}", line.word()).as_bytes()
        ))
    )
}

/// The setting that points the sign-in at a test authority.
const TEST_AUTHORITY_VAR: &str = "OBOP_OIDC_TEST_AUTHORITY";

/// The `OBOP_OIDC_TEST_AUTHORITY` of a development instance: a literal loopback address over
/// http that stands in for `https://login.microsoftonline.com`. For tests only, and only together
/// with `OBOP_CONNECTORS_ALLOW_LOOPBACK` (`1` or `true`, read by `obop_types::loopback_allowed`,
/// the function the outbound client reads it with): without that flag the value is ignored here,
/// with a line on stderr, so that it cannot change the issuer of the bindings of an instance that
/// does not let the outbound client reach a loopback address anyway. A value that is not an
/// `http://127.0.0.1:<port>` or `http://[::1]:<port>` address is ignored with a line on stderr as
/// well; an empty value, and Microsoft's own authority (which is what the sign-in uses anyway),
/// are ignored without one.
pub(crate) fn authority_from_env() -> Option<String> {
    authority_from_vars(|name| std::env::var(name).ok())
}

/// [`authority_from_env`] with the environment passed in: the names read and the way the flag is
/// taken are what a test of the wiring looks at (the process environment is not changed by a test).
fn authority_from_vars(get: impl Fn(&str) -> Option<String>) -> Option<String> {
    authority_from(
        get(TEST_AUTHORITY_VAR).as_deref(),
        get(obop_types::ALLOW_LOOPBACK_ENV).as_deref(),
    )
}

/// The checks of [`authority_from_env`] on the two values, so a test can try them without the
/// process environment. `loopback_flag` is the value of `OBOP_CONNECTORS_ALLOW_LOOPBACK`.
fn authority_from(value: Option<&str>, loopback_flag: Option<&str>) -> Option<String> {
    let v = value?.trim().trim_end_matches('/').to_string();
    if v.is_empty() || v == verify::AUTHORITY {
        return None;
    }
    if !obop_types::loopback_allowed(loopback_flag) {
        eprintln!(
            "OBOP_OIDC_TEST_AUTHORITY is ignored: it works only together with OBOP_CONNECTORS_ALLOW_LOOPBACK=1 (tests only)"
        );
        return None;
    }
    if verify::authority_ok(&v) {
        eprintln!(
            "WARNING: OBOP_OIDC_TEST_AUTHORITY is set: Microsoft sign-in trusts {v} as the authority. Tests only."
        );
        Some(v)
    } else {
        eprintln!(
            "OBOP_OIDC_TEST_AUTHORITY is ignored: it must be http://127.0.0.1:<port> or http://[::1]:<port>"
        );
        None
    }
}

fn unavailable(e: impl ToString) -> SsoError {
    SsoError::Unavailable(e.to_string())
}

fn invalid(m: impl Into<String>) -> SsoError {
    SsoError::Invalid(m.into())
}

/// Enabled and in the administrator group.
fn enabled_admin(u: &J) -> bool {
    str_list(&u["groups"]).iter().any(|g| g == ADMIN_GROUP) && u["disabled"].as_bool() != Some(true)
}

/// A binding to an outside provider that a change is about to take away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutsideBinding {
    Microsoft,
    Google,
}

/// The key of a binding: the SHA-256 of `issuer|tenant|oid`, so the store's unique key is the rule.
pub fn link_key(issuer: &str, tenant: &str, oid: &str) -> String {
    hex(&sha256(
        format!("obop-sso-link\n{issuer}\n{tenant}\n{oid}").as_bytes(),
    ))
}

/// The shortest browser secret `begin` accepts (the cookie is 43 characters).
const MIN_BINDER: usize = 16;

fn binder_hash(binder: &str) -> String {
    hex(&sha256(format!("obop-sso-binder\n{binder}").as_bytes()))
}

fn code_key(code: &str) -> String {
    format!("auth.sso:{}", hex(&sha256(code.as_bytes())))
}

fn clean_client_id(raw: &str) -> Result<String, SsoError> {
    let c = raw.trim().to_ascii_lowercase();
    if verify::is_guid(&c) {
        Ok(c)
    } else {
        Err(invalid(
            "the client id is the application (client) id of the app registration, a GUID",
        ))
    }
}

impl Auth {
    // ---- authority ---------------------------------------------------------------------------

    /// The authority the pinned tenant lives under: Microsoft's, or in a test the stand-in.
    pub fn oidc_authority(&self) -> String {
        self.oidc_authority
            .read()
            .ok()
            .and_then(|a| a.clone())
            .unwrap_or_else(|| verify::AUTHORITY.to_string())
    }

    /// For tests: use `authority` (a loopback address) instead of Microsoft's. Not in a build
    /// without the `test-support` feature.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_oidc_authority_for_test(&self, authority: &str) {
        assert!(verify::authority_ok(authority), "not an authority");
        *self.oidc_authority.write().unwrap() = Some(authority.to_string());
    }

    // ---- state ---------------------------------------------------------------------------------

    fn provider_record(&self) -> Result<Option<J>, SsoError> {
        Ok(self
            .backend
            .get(PROVIDER_TABLE, PROVIDER_ID)
            .map_err(unavailable)?
            .map(J::Object))
    }

    fn view(r: &J) -> SsoProvider {
        SsoProvider {
            kind: r["kind"].as_str().unwrap_or("entra").to_string(),
            tenant: r["tenant"].as_str().unwrap_or("").to_string(),
            client_id: r["client_id"].as_str().unwrap_or("").to_string(),
            enabled: r["enabled"].as_bool() == Some(true),
            secret_set: r["client_secret"].is_string(),
            updated_at: r["updated_at"].as_str().map(String::from),
            updated_by: r["updated_by"].as_str().map(String::from),
        }
    }

    /// Whether the account signs in with Microsoft only.
    /// Remove the lines of [`OIDC_KINDS`] that are older than the retention (N12). Runs
    /// at most once a day across all server processes (with the purge of ended tokens); a read or
    /// a delete the store refuses leaves the line for the next day. Returns how many went.
    pub(crate) fn purge_old_sso_lines(&self) -> usize {
        let first = self
            .backend
            .counter_add("auth.oidc_retention", 86_400_000, false)
            .is_ok_and(|n| n == 1);
        if !first {
            return 0;
        }
        self.purge_sso_lines_before(
            self.now()
                .saturating_sub(oidc_log_retention_days().saturating_mul(86_400)),
        )
    }

    /// The work of [`Auth::purge_old_sso_lines`]: the lines written before `cutoff` (seconds).
    /// The id of a line begins with the second it was written (`audit::event_record`).
    pub(crate) fn purge_sso_lines_before(&self, cutoff: u64) -> usize {
        let table = obop_commands::audit::EVENT_TABLE;
        let mut n = 0;
        for kind in OIDC_KINDS {
            for (id, _) in self
                .backend
                .find(table, "kind", &J::from(*kind))
                .unwrap_or_default()
            {
                let at = id.get(..12).and_then(|s| s.parse::<u64>().ok());
                if at.is_some_and(|at| at < cutoff) && self.backend.delete(table, &id).is_ok() {
                    n += 1;
                }
            }
        }
        if n > 0 {
            eprintln!(
                "security log: removed {n} lines about sign-ins with Microsoft or Google past their retention"
            );
        }
        n
    }

    pub(crate) fn is_sso_only(&self, name: &str) -> Result<bool, String> {
        self.account_flag(name, "sso_only")
    }

    /// The binding of an account as `(link id, record)`, with a lookup that reports a refusal.
    pub(crate) fn link_of(&self, user: &str) -> Result<Option<(String, J)>, SsoError> {
        Ok(self
            .backend
            .find(LINK_TABLE, "user", &J::from(user))
            .map_err(unavailable)?
            .into_iter()
            .next()
            .map(|(k, f)| (k, J::Object(f))))
    }

    /// N18 for the agent tokens a person made before their account was bound: each live one that
    /// has no end, or a later one, ends `MICROSOFT_AGENT_TOKEN_SECS` from now (an earlier end is
    /// kept, so a repeat changes nothing). The tokens of phone apps and of the OAuth sign-in keep
    /// their own short lives. Answers how many tokens got an end.
    pub(crate) fn end_agent_tokens_of(&self, user: &str) -> Result<usize, String> {
        let now = self.now();
        let end = now + MICROSOFT_AGENT_TOKEN_SECS;
        let mut n = 0;
        for (id, t) in self.backend.find("auth_token", "owner", &J::from(user))? {
            if !crate::plain_agent_token(&t, now)
                || t.get("expires_at")
                    .and_then(J::as_u64)
                    .is_some_and(|e| e <= end)
            {
                continue;
            }
            let mut p = Fields::new();
            p.insert("expires_at".into(), J::from(end));
            if self.backend.update("auth_token", &id, &p)? {
                n += 1;
            }
        }
        Ok(n)
    }

    /// The same for every bound account, at the start of a server: a binding made by a build
    /// before N18 left the tokens of the account without an end. Answers how many got one.
    pub fn end_agent_tokens_of_bound_accounts(&self) -> Result<usize, String> {
        let mut n = 0;
        for (_, link) in self.backend.list(LINK_TABLE)? {
            if let Some(user) = link.get("user").and_then(J::as_str) {
                n += self.end_agent_tokens_of(user)?;
            }
        }
        // The same for the connected Google accounts (D125); a waiting one changes nothing.
        for (id, link) in self.backend.list(google_link::GOOGLE_LINK_TABLE)? {
            if id.starts_with("sub:")
                && let Some(user) = link.get("user").and_then(J::as_str)
            {
                n += self.end_agent_tokens_of(user)?;
            }
        }
        Ok(n)
    }

    /// A working second factor: a passkey, or an authenticator app whose secret the key ring
    /// of this server really opens (a replaced `OBOP_SECRET_KEY` leaves the flag on and the
    /// secret unreadable). A lookup the store refused is "none" (the guard fails closed).
    fn working_second_factor(&self, name: &str, u: &J) -> bool {
        self.working_totp(name, u) || self.passkeys_checked(name).is_ok_and(|p| !p.is_empty())
    }

    /// An authenticator app that is on and whose secret this server's key ring opens.
    pub(crate) fn working_totp(&self, name: &str, u: &J) -> bool {
        u["mfa_enabled"].as_bool() == Some(true)
            && u["totp_secret"]
                .as_str()
                .is_some_and(|sealed| self.open_secret(name, sealed).is_ok())
    }

    /// Whether `u` is a break-glass administrator: enabled, in the administrator group, not
    /// Microsoft-only, with a working second factor.
    fn is_break_glass(&self, name: &str, u: &J) -> bool {
        str_list(&u["groups"]).iter().any(|g| g == ADMIN_GROUP)
            && u["disabled"].as_bool() != Some(true)
            && u["sso_only"].as_bool() != Some(true)
            // An account without a password depends on the provider that signs it in (D125).
            && u["passwordless"].as_bool() != Some(true)
            // An administrator the grant list made depends on Microsoft (D106).
            && !open::managed_admin(u)
            && self.working_second_factor(name, u)
    }

    /// What the refusals of the "last administrator" rule add while enabled administrators are
    /// not counted by it, and how to give one a password again. With
    /// `OBOP_SSO_BREAK_GLASS_MIN` 0 the only ones left out are those nobody can sign in to.
    pub(crate) fn microsoft_only_admins_note(&self) -> String {
        let Ok(users) = self.backend.list("auth_user") else {
            return String::new();
        };
        let admins: Vec<(String, J)> = users
            .into_iter()
            .map(|(name, u)| (name, J::Object(u)))
            .filter(|(_, u)| enabled_admin(u))
            .collect();
        if self.break_glass_min() == 0 {
            let unreachable = admins
                .iter()
                .any(|(name, u)| self.can_sign_in(name, u, None).is_ok_and(|can| !can));
            return if unreachable {
                " (administrator accounts that have no way to sign in now are not counted)".into()
            } else {
                String::new()
            };
        }
        let mut note = String::new();
        if admins
            .iter()
            .any(|(_, u)| u["sso_only"].as_bool() == Some(true))
        {
            note.push_str(" (administrators who sign in with Microsoft only are not counted: `obop admin sso only NAME off` gives one of them its password back)");
        }
        if admins
            .iter()
            .any(|(_, u)| u["passwordless"].as_bool() == Some(true))
        {
            note.push_str(" (administrators without a password, who sign in with Google, are not counted: set one a temporary password)");
        }
        note
    }

    /// How many enabled administrators other than `except` the "last administrator" rule of
    /// disabling, offboarding and removing the group counts. It counts those with a sign-in of
    /// their own: an administrator who signs in with Microsoft only, or who has no password and
    /// signs in with Google (D125), does not keep the instance reachable when that provider is not.
    /// An administrator whose group the grant list of the open sign-in gave (D106) is not counted
    /// either: the list, and so Microsoft, decides whether it stays one. With
    /// `OBOP_SSO_BREAK_GLASS_MIN` 0 no local sign-in is asked for, and every enabled
    /// administrator somebody can sign in as counts, by whatever way ([`Auth::can_sign_in`]): the
    /// rule then keeps one administrator.
    pub(crate) fn other_admins(&self, except: &str) -> Result<usize, MfaError> {
        let any_way = self.break_glass_min() == 0;
        let mut count = 0;
        for (name, u) in self
            .backend
            .list("auth_user")
            .map_err(MfaError::Unavailable)?
        {
            let u = J::Object(u);
            if name == except || !enabled_admin(&u) {
                continue;
            }
            let counts = if any_way {
                self.can_sign_in(&name, &u, None)?
            } else {
                u["sso_only"].as_bool() != Some(true)
                    && u["passwordless"].as_bool() != Some(true)
                    && !open::managed_admin(&u)
            };
            count += usize::from(counts);
        }
        Ok(count)
    }

    /// Whether somebody can sign in to the account `u` of `name` as things are now, `without` that
    /// outside binding if one is named. An account that signs in with Microsoft only has its
    /// Microsoft binding and nothing else. Any other may have a password, a binding to a provider
    /// that is on, an identity the sign-up vouched for (a control plane), or a passkey that signs
    /// in by itself. A lookup the store refused is the error (the guards that ask fail closed).
    fn can_sign_in(
        &self,
        name: &str,
        u: &J,
        without: Option<OutsideBinding>,
    ) -> Result<bool, MfaError> {
        let trouble = |e| MfaError::Unavailable(describe_sso(e));
        let microsoft = || -> Result<bool, MfaError> {
            if without == Some(OutsideBinding::Microsoft) {
                return Ok(false);
            }
            let Some((_, link)) = self.link_of(name).map_err(trouble)? else {
                return Ok(false);
            };
            Ok(self
                .provider_record()
                .map_err(trouble)?
                .map(|p| Self::view(&p))
                .is_some_and(|v| v.enabled && link["tid"].as_str() == Some(v.tenant.as_str())))
        };
        if u["sso_only"].as_bool() == Some(true) {
            return microsoft();
        }
        let password = u["passwordless"].as_bool() != Some(true) && u["password_hash"].is_string();
        Ok(password
            || microsoft()?
            || (without != Some(OutsideBinding::Google)
                && self.google_signs_in(name).map_err(trouble)?)
            || u["external"].is_string()
            || (u["passkey_login"].as_bool() == Some(true)
                && self
                    .passkeys_checked(name)?
                    .iter()
                    .any(|(_, k)| k["user_verified"].as_bool() == Some(true))))
    }

    /// With `OBOP_SSO_BREAK_GLASS_MIN` 0: why the `going` binding of the enabled administrator
    /// `user` may not be taken away. It is the last way to sign in to the account, and the
    /// account is the actor's own, or no other administrator can sign in. With any other number
    /// nothing is asked here.
    pub(crate) fn strands_administrator(
        &self,
        user: &str,
        u: &J,
        actor_user: Option<&str>,
        going: OutsideBinding,
    ) -> Result<Option<String>, MfaError> {
        // A Microsoft-only account never had Google as a way in.
        let never_a_way = going == OutsideBinding::Google && u["sso_only"].as_bool() == Some(true);
        if self.break_glass_min() != 0
            || never_a_way
            || !enabled_admin(u)
            || self.can_sign_in(user, u, Some(going))?
        {
            return Ok(None);
        }
        let why = if actor_user == Some(user) {
            "it is your own account"
        } else if self.other_admins(user)? == 0 {
            "no other administrator can sign in"
        } else {
            return Ok(None);
        };
        Ok(Some(format!(
            "{user} would have no way to sign in afterwards, and {why}: have an administrator set it a temporary password first, or add another administrator who can sign in"
        )))
    }

    /// Whether taking away the local sign-in of `target` (the account is disabled, offboarded,
    /// loses the administrator group, or its last second factor goes) would leave fewer than
    /// [`Auth::break_glass_min`] break-glass administrators while an enabled account signs in with
    /// Microsoft only. `Some(why)` when it would. Only an account that is a break-glass
    /// administrator now can be the cause, so every other change passes; with a number of 0 every
    /// change does.
    pub(crate) fn break_glass_shortfall(&self, target: &str) -> Result<Option<String>, MfaError> {
        let min = self.break_glass_min();
        if min == 0 {
            return Ok(None);
        }
        let users = self
            .backend
            .list("auth_user")
            .map_err(MfaError::Unavailable)?;
        let microsoft_only = users
            .iter()
            .filter(|(n, u)| {
                n != target
                    && u.get("sso_only").and_then(J::as_bool) == Some(true)
                    && u.get("disabled").and_then(J::as_bool) != Some(true)
            })
            .count();
        if microsoft_only == 0 {
            return Ok(None);
        }
        let Some((_, me)) = users.iter().find(|(n, _)| n == target) else {
            return Ok(None);
        };
        if !self.is_break_glass(target, &J::Object(me.clone())) {
            return Ok(None);
        }
        let rest = self
            .break_glass(Some(target))
            .map_err(|e| MfaError::Unavailable(describe_sso(e)))?;
        if rest.len() >= min {
            return Ok(None);
        }
        Ok(Some(format!(
            "{microsoft_only} account(s) sign in with Microsoft only, and {target} is one of the administrators who can still sign in without it; {} would remain, fewer than {min}. Add another administrator with a password and a second factor first, or give the Microsoft-only accounts their own sign-in back",
            rest.len()
        )))
    }

    /// The guard for a request of a person (REST, MCP, the sign-in page): refuse. For the
    /// operator at the command line (database access is the authority, and the way out when an
    /// account is compromised) the same finding is a warning in the log and on screen.
    pub(crate) fn guard_break_glass(
        &self,
        target: &str,
        operator: bool,
    ) -> Result<Option<String>, MfaError> {
        match self.break_glass_shortfall(target)? {
            None => Ok(None),
            Some(why) if operator => {
                eprintln!("WARNING: {why}");
                Ok(Some(format!("WARNING: {why}")))
            }
            Some(why) => Err(MfaError::Invalid(why)),
        }
    }

    /// The enabled administrators other than `except` that are not SSO-only and hold a working
    /// second factor: the ones that can still sign in when Microsoft cannot (break-glass).
    fn break_glass(&self, except: Option<&str>) -> Result<Vec<String>, SsoError> {
        let mut out = Vec::new();
        for (name, u) in self.backend.list("auth_user").map_err(unavailable)? {
            let u = J::Object(u);
            if Some(name.as_str()) != except
                && str_list(&u["groups"]).iter().any(|g| g == ADMIN_GROUP)
                && u["disabled"].as_bool() != Some(true)
                && u["sso_only"].as_bool() != Some(true)
                && u["passwordless"].as_bool() != Some(true)
                && !open::managed_admin(&u)
                && self.working_second_factor(&name, &u)
            {
                out.push(name);
            }
        }
        out.sort();
        Ok(out)
    }

    fn sso_event(&self, user: &str, kind: &str, actor: &str, detail: &str) {
        self.event(user, kind, actor, detail);
    }

    /// The administrator a call runs as (a person whose session is whole), and the account that
    /// administrator signs in as (an approved proposal of an agent runs as `alice/agent`).
    fn sso_admin<'a>(&self, p: &'a Principal) -> Result<(&'a str, &'a str), SsoError> {
        crate::admin::admin_of(p).map_err(|_| SsoError::NotFound)
    }

    /// The binding a sign-in was made for, if it is still the account's and the provider that
    /// vouched for it is still on and still the tenant of that binding. Read again when the
    /// one-time code of the back office is spent (the person has up to 60 seconds), when a phone
    /// sign-in on the OAuth pages finishes (no code stands between its halves), and when the
    /// second step of such a sign-in is asked for again: unbinding, switching the provider off or
    /// clearing it stops a sign-in that is in the air from going on. (A `mfa_token` that was
    /// minted before lives its five minutes: unbinding ends it through the credential epoch, a
    /// switch-off or a clear does not, as on the web.)
    fn binding_holds(
        &self,
        idp: Idp,
        user: &str,
        link_id: &str,
    ) -> Result<Option<&'static str>, MfaError> {
        if idp == Idp::Google {
            return self.google_binding_holds(user, link_id);
        }
        let link = self
            .backend
            .get(LINK_TABLE, link_id)
            .map_err(MfaError::Unavailable)?;
        let Some(link) = link.map(J::Object) else {
            return Ok(Some("the account was unbound before the sign-in finished"));
        };
        if link["user"].as_str() != Some(user) {
            return Ok(Some("the binding belongs to another account now"));
        }
        let provider = self
            .provider_record()
            .map_err(|e| MfaError::Unavailable(describe_sso(e)))?;
        match provider.map(|p| Self::view(&p)) {
            Some(v) if v.enabled && link["tid"].as_str() == Some(v.tenant.as_str()) => Ok(None),
            Some(v) if !v.enabled => Ok(Some(
                "the provider was switched off before the sign-in finished",
            )),
            Some(_) => Ok(Some(
                "the provider is of another tenant than the binding, since the sign-in began",
            )),
            None => Ok(Some("the provider was removed before the sign-in finished")),
        }
    }

    // ---- the one-time code -----------------------------------------------------------------

    /// The one-time code of a verified sign-in, bound to the browser that signed in.
    fn mint_code(
        &self,
        idp: Idp,
        found: &Found,
        mfa: bool,
        binder: &str,
    ) -> Result<String, SsoError> {
        let code = format!("obopsso_{}", hex(&random_bytes::<32>()));
        let mut rec = json!({
            "user": found.user,
            "link": found.link,
            "epoch": found.epoch,
            "mfa": mfa,
            "binder": binder_hash(binder),
            "expires_at": self.now() + CODE_SECS,
        });
        if idp == Idp::Google {
            rec["provider"] = J::from("google");
        }
        self.backend
            .kv_put(&code_key(&code), &rec.to_string(), Some(CODE_SECS * 1000))
            .map_err(unavailable)?;
        Ok(code)
    }

    fn code_take(&self, code: &str) -> Option<J> {
        let key = code_key(code);
        let raw = self.backend.kv_get(&key).ok().flatten();
        let used = self.backend.kv_delete(&key).unwrap_or(false);
        let rec: J = serde_json::from_str(&raw?).ok()?;
        (used && rec["expires_at"].as_u64().is_some_and(|e| e > self.now())).then_some(rec)
    }

    // ---- the operator's own tools (database access is the authority, as for `admin create`) ----

    /// Bind from the command line. Same rules as the administrator's.
    pub fn operator_sso_bind(&self, user: &str, oid: &str) -> Result<J, String> {
        self.bind_as("operator", user, oid).map_err(describe_sso)
    }

    pub fn operator_sso_unbind(&self, user: &str) -> Result<J, String> {
        self.unbind_as("operator", None, user).map_err(describe_sso)
    }

    pub fn operator_sso_only(&self, user: &str, on: bool) -> Result<J, String> {
        self.sso_only_as("operator", user, on).map_err(describe_sso)
    }

    pub fn operator_sso_configure(
        &self,
        tenant: &str,
        client_id: &str,
        client_secret: Option<&str>,
        enabled: Option<bool>,
    ) -> Result<SsoProvider, String> {
        self.configure_as("operator", tenant, client_id, client_secret, enabled)
            .map_err(describe_sso)
    }

    pub fn operator_sso_clear(&self) -> Result<(), String> {
        self.clear_as("operator").map_err(describe_sso)
    }

    /// The accounts with their binding, and the break-glass administrators, for the command line.
    pub fn operator_sso_status(&self) -> Result<J, String> {
        self.bindings_impl().map_err(describe_sso)
    }

    // ---- configuration ------------------------------------------------------------------------

    fn configure_as(
        &self,
        actor: &str,
        tenant: &str,
        client_id: &str,
        client_secret: Option<&str>,
        enabled: Option<bool>,
    ) -> Result<SsoProvider, SsoError> {
        let tenant = verify::tenant_id(tenant).map_err(SsoError::Invalid)?;
        let client_id = clean_client_id(client_id)?;
        let _g = self
            .mfa_guard()
            .map_err(|e| unavailable(format!("{e:?}")))?;
        let before = self.provider_record()?;
        let sealed = match client_secret {
            Some(s) => {
                let s = s.trim();
                if s.is_empty()
                    || s.chars().count() > MAX_SECRET_CHARS
                    || s.chars().any(char::is_control)
                {
                    return Err(invalid(
                        "the client secret is empty, too long or has control characters",
                    ));
                }
                if self.config.keys.is_empty() {
                    return Err(unavailable(
                        "the client secret is sealed with the server secret OBOP_SECRET_KEY, which is not set",
                    ));
                }
                Some(
                    self.config
                        .keys
                        .seal_str(SECRET_PURPOSE, s)
                        .map_err(|e| unavailable(String::from(e)))?,
                )
            }
            None => before
                .as_ref()
                .and_then(|b| b["client_secret"].as_str())
                .map(String::from),
        };
        if sealed.is_none() {
            return Err(invalid("a client secret is needed"));
        }
        // Whatever the record says (it may have been cleared): no binding of another tenant stays
        // under a provider of this one. Such a binding could never match a sign-in, and an account
        // made Microsoft-only on it would be locked out.
        let foreign = self
            .backend
            .list(LINK_TABLE)
            .map_err(unavailable)?
            .into_iter()
            .filter(|(_, l)| l.get("tid").and_then(J::as_str) != Some(tenant.as_str()))
            .count();
        if foreign > 0 {
            return Err(invalid(format!(
                "{foreign} account(s) are bound to another tenant: unbind them before this tenant is set"
            )));
        }
        // A first configuration is switched on; a later one keeps the switch unless it is given.
        let enabled = enabled.unwrap_or_else(|| {
            before
                .as_ref()
                .is_none_or(|b| b["enabled"].as_bool() == Some(true))
        });
        let mut f = Fields::new();
        f.insert("kind".into(), J::from("entra"));
        f.insert("tenant".into(), J::from(tenant.as_str()));
        f.insert("client_id".into(), J::from(client_id.as_str()));
        f.insert("client_secret".into(), sealed.map_or(J::Null, J::from));
        f.insert("enabled".into(), J::Bool(enabled));
        f.insert(
            "updated_at".into(),
            J::from(obop_commands::audit::rfc3339(self.now())),
        );
        f.insert("updated_by".into(), J::from(actor));
        if before.is_some() {
            self.backend
                .update(PROVIDER_TABLE, PROVIDER_ID, &f)
                .map_err(unavailable)?;
        } else {
            self.backend
                .insert(PROVIDER_TABLE, PROVIDER_ID, &f)
                .map_err(unavailable)?;
        }
        self.sso_event(
            "-",
            "oidc_provider_configured",
            actor,
            &format!(
                "tenant {tenant}, client id {client_id}, {}; client secret {}",
                if enabled { "enabled" } else { "not enabled" },
                if client_secret.is_some() {
                    "replaced"
                } else {
                    "kept"
                }
            ),
        );
        Ok(Self::view(&J::Object(f)))
    }

    fn clear_as(&self, actor: &str) -> Result<(), SsoError> {
        let _g = self
            .mfa_guard()
            .map_err(|e| unavailable(format!("{e:?}")))?;
        if self.provider_record()?.is_none() {
            return Err(invalid("no provider is configured"));
        }
        let only = self
            .backend
            .list("auth_user")
            .map_err(unavailable)?
            .iter()
            .filter(|(_, u)| u.get("sso_only").and_then(J::as_bool) == Some(true))
            .count();
        self.backend
            .delete(PROVIDER_TABLE, PROVIDER_ID)
            .map_err(unavailable)?;
        self.sso_event(
            "-",
            "oidc_provider_cleared",
            actor,
            &format!("the provider's configuration was removed; {only} SSO-only account(s) cannot sign in until it is configured again or an administrator turns Microsoft-only off for them (the break-glass administrators can)"),
        );
        Ok(())
    }

    // ---- binding ---------------------------------------------------------------------------------

    fn bind_as(&self, actor: &str, user: &str, oid: &str) -> Result<J, SsoError> {
        let user = user.trim().to_lowercase();
        let oid = oid.trim().to_ascii_lowercase();
        if !verify::is_guid(&oid) {
            return Err(invalid(
                "the object id is the user's object id in the directory, a GUID",
            ));
        }
        let _g = self
            .mfa_guard()
            .map_err(|e| unavailable(format!("{e:?}")))?;
        // Read under the lock: a provider changed in between cannot get a binding of its old tenant.
        let provider = self
            .provider_record()?
            .ok_or_else(|| invalid("configure the provider before binding an account"))?;
        let tenant = provider["tenant"].as_str().unwrap_or("").to_string();
        let issuer = verify::issuer(&self.oidc_authority(), &tenant);
        let u = self.user_record(&user).map_err(|e| match e {
            MfaError::NotFound => invalid(format!("no user {user}")),
            other => unavailable(format!("{other:?}")),
        })?;
        if u["disabled"].as_bool() == Some(true) {
            return Err(invalid("the account is disabled: enable it first"));
        }
        if self.link_of(&user)?.is_some() {
            return Err(invalid(format!(
                "{user} is bound to a Microsoft identity already: unbind it first"
            )));
        }
        let id = link_key(&issuer, &tenant, &oid);
        let mut f = Fields::new();
        f.insert("user".into(), J::from(user.as_str()));
        f.insert("issuer".into(), J::from(issuer.as_str()));
        f.insert("tid".into(), J::from(tenant.as_str()));
        f.insert("oid".into(), J::from(oid.as_str()));
        f.insert(
            "bound_at".into(),
            J::from(obop_commands::audit::rfc3339(self.now())),
        );
        f.insert("bound_by".into(), J::from(actor));
        self.backend.insert(LINK_TABLE, &id, &f).map_err(|e| {
            if e.contains("duplicate") || e.contains("UNIQUE") || e.contains("unique") {
                invalid("that object id is bound to another account already")
            } else {
                unavailable(e)
            }
        })?;
        // The agent tokens the account made before it was bound end as the ones it makes from now
        // on do (N18). A token issued after the binding was written gets its end when it is made.
        // When the store refuses, the binding is taken back and the repeat finishes it; if that
        // is refused too, the pass at the next start ends the tokens.
        let ended = match self.end_agent_tokens_of(&user) {
            Ok(n) => n,
            Err(e) => {
                let _ = self.backend.delete(LINK_TABLE, &id);
                return Err(unavailable(e));
            }
        };
        self.sso_event(
            &user,
            "oidc_bind",
            actor,
            &format!(
                "bound to object id {oid} in tenant {tenant}; {ended} agent token(s) now end in {} days",
                MICROSOFT_AGENT_TOKEN_SECS / 86_400
            ),
        );
        Ok(json!({"user": user, "oid": oid, "tenant": tenant}))
    }

    fn unbind_as(&self, actor: &str, actor_user: Option<&str>, user: &str) -> Result<J, SsoError> {
        let user = user.trim().to_lowercase();
        let _g = self
            .mfa_guard()
            .map_err(|e| unavailable(format!("{e:?}")))?;
        let u = self.user_record(&user).map_err(|e| match e {
            MfaError::NotFound => invalid(format!("no user {user}")),
            other => unavailable(format!("{other:?}")),
        })?;
        if u["sso_only"].as_bool() == Some(true) {
            return Err(invalid(
                "the account signs in with Microsoft only: turn that off before unbinding it",
            ));
        }
        let ch = Change::new(&user, "oidc_unbind", actor, "unbound from Microsoft");
        let Some((id, link)) = self.link_of(&user)? else {
            // The repeat of an unbinding that could not end the sessions finishes that (D74).
            if let Some(n) = self
                .finish_owed(&user, "sso_unbind", &ch)
                .map_err(|e| unavailable(format!("{e:?}")))?
            {
                self.sso_event(
                    &user,
                    "oidc_unbind",
                    actor,
                    &format!("unbound; {n} session(s) signed out (repeated)"),
                );
                return Ok(json!({"user": user, "changed": false, "sessions_ended": n}));
            }
            return Err(invalid(format!(
                "{user} is not bound to a Microsoft identity"
            )));
        };
        // With no break-glass number the binding may be the only way in (an account the open
        // sign-in made has no password, and turning "Microsoft only" off gives it none).
        if let Some(why) = self
            .strands_administrator(&user, &u, actor_user, OutsideBinding::Microsoft)
            .map_err(|e| unavailable(format!("{e:?}")))?
        {
            return Err(invalid(why));
        }
        // What a binding gave the account (sessions, and a sign-in in the air) ends with it. The
        // note is written first, the credential epoch must change (a code issued before this
        // cannot be spent after it), then the binding goes and the sessions end.
        let previous = self
            .owe_revocation(&user, "sso_unbind", None)
            .map_err(|e| unavailable(format!("{e:?}")))?;
        let before = obop_storage::fault::change_count();
        let mut p = Fields::new();
        bump_epoch(&mut p, self.now());
        if let Err(e) = self.put(&user, &p) {
            self.retract_owed(&user, "sso_unbind", &e, before, previous);
            return Err(unavailable(format!("{e:?}")));
        }
        self.backend.delete(LINK_TABLE, &id).map_err(unavailable)?;
        let n = self
            .revoke_user_sessions(&user, None, &ch)
            .map_err(|e| unavailable(format!("{e:?}")))?;
        self.clear_owed(&user, "sso_unbind");
        self.sso_event(
            &user,
            "oidc_unbind",
            actor,
            &format!(
                "unbound from object id {}; {n} session(s) signed out, and the phone apps of the account with them; agent tokens made in those sessions and apps connected through the OAuth sign-in for MCP clients (D64: their grants and refresh tokens) keep working until the account is offboarded",
                link["oid"].as_str().unwrap_or("?")
            ),
        );
        Ok(json!({"user": user, "oid": link["oid"], "changed": true, "sessions_ended": n}))
    }

    fn sso_only_as(&self, actor: &str, user: &str, on: bool) -> Result<J, SsoError> {
        let user = user.trim().to_lowercase();
        let _g = self
            .mfa_guard()
            .map_err(|e| unavailable(format!("{e:?}")))?;
        let u = self.user_record(&user).map_err(|e| match e {
            MfaError::NotFound => invalid(format!("no user {user}")),
            other => unavailable(format!("{other:?}")),
        })?;
        let was = u["sso_only"].as_bool() == Some(true);
        let ch = Change::new(
            &user,
            "oidc_sso_only",
            actor,
            "signs in with Microsoft only",
        );
        if was == on {
            // The repeat of a request that changed the flag and could not end the sessions
            // finishes that (D74).
            if on
                && let Some(n) = self
                    .finish_owed(&user, "sso_only", &ch)
                    .map_err(|e| unavailable(format!("{e:?}")))?
            {
                self.sso_event(
                    &user,
                    "oidc_sso_only",
                    actor,
                    &format!("signs in with Microsoft only; {n} session(s) signed out (repeated)"),
                );
            }
            return Ok(json!({"user": user, "sso_only": on, "changed": false}));
        }
        if !on {
            let mut p = Fields::new();
            p.insert("sso_only".into(), J::Bool(false));
            // A password that has been unused since the account was made Microsoft-only is not
            // handed back as it was: the person has to choose a new one. An account without one
            // (made by the open sign-in) has nothing to change, and a change it could not make
            // would leave its sign-ins limited for good; an administrator may set it a password.
            let has_password = u["password_hash"].is_string();
            if has_password {
                p.insert("must_change_password".into(), J::Bool(true));
            }
            bump_epoch(&mut p, self.now());
            self.put(&user, &p)
                .map_err(|e| unavailable(format!("{e:?}")))?;
            self.sso_event(
                &user,
                "oidc_sso_only",
                actor,
                if has_password {
                    "turned off: the account may use its password again (it must be changed at the next sign-in)"
                } else {
                    "turned off: the account has no password; an administrator can set it a temporary one"
                },
            );
            return Ok(json!({"user": user, "sso_only": false, "changed": true}));
        }
        // Turning it on.
        let provider = self.provider_record()?;
        if !provider.as_ref().is_some_and(|p| Self::view(p).enabled) {
            return Err(invalid(
                "the Microsoft sign-in is not enabled: an account cannot be made SSO-only without it",
            ));
        }
        if u["disabled"].as_bool() == Some(true) {
            return Err(invalid("the account is disabled: enable it first"));
        }
        let Some((_, link)) = self.link_of(&user)? else {
            return Err(invalid(format!(
                "{user} is not bound to a Microsoft identity: bind it first, or the person could not sign in"
            )));
        };
        let current = provider.as_ref().map(|p| Self::view(p).tenant);
        if link["tid"].as_str() != current.as_deref()
            || link["issuer"].as_str()
                != current
                    .as_deref()
                    .map(|t| verify::issuer(&self.oidc_authority(), t))
                    .as_deref()
        {
            return Err(invalid(format!(
                "the binding of {user} is not to the tenant of the provider (the provider was changed after it was made): unbind and bind again"
            )));
        }
        // The first real use of a binding proves the object id is the person's and that the
        // registration sends the profile scope (a token with an object id): without it a wrong id
        // would lock the person out. It does not prove the optional claims: a token without `amr`
        // signs in as well. The `oidc_login` line says whether the provider reported a second
        // factor, which the operator reads before turning this on (docs/DEPLOY.md).
        if link["last_login_at"].as_str().is_none() {
            return Err(invalid(format!(
                "{user} has never signed in with Microsoft on this binding: ask them to sign in once with the button first, so that a wrong object id shows now and not as a lockout"
            )));
        }
        let rest = self.break_glass(Some(&user))?;
        let min = self.break_glass_min();
        if rest.len() < min {
            return Err(invalid(format!(
                "at least {min} other enabled administrators must keep signing in locally (password and an authenticator app or a passkey, not SSO-only) before an account is made SSO-only; there are {} now{}",
                rest.len(),
                if rest.is_empty() {
                    String::new()
                } else {
                    format!(": {}", rest.join(", "))
                }
            )));
        }
        let previous = self
            .owe_revocation(&user, "sso_only", None)
            .map_err(|e| unavailable(format!("{e:?}")))?;
        let before = obop_storage::fault::change_count();
        let mut p = Fields::new();
        p.insert("sso_only".into(), J::Bool(true));
        // A temporary password the person can no longer use would limit every session to a
        // password change.
        p.insert("must_change_password".into(), J::Bool(false));
        bump_epoch(&mut p, self.now());
        if let Err(e) = self.put(&user, &p) {
            self.retract_owed(&user, "sso_only", &e, before, previous);
            return Err(unavailable(format!("{e:?}")));
        }
        let n = self
            .revoke_user_sessions(&user, None, &ch)
            .map_err(|e| unavailable(format!("{e:?}")))?;
        self.clear_owed(&user, "sso_only");
        self.sso_event(
            &user,
            "oidc_sso_only",
            actor,
            &format!(
                "signs in with Microsoft only; {n} session(s) signed out, and the phone apps of the account with them; agent tokens and apps connected through the OAuth sign-in for MCP clients keep working until the account is offboarded; {} break-glass administrator(s) remain",
                rest.len()
            ),
        );
        Ok(json!({"user": user, "sso_only": true, "changed": true, "break_glass": rest}))
    }

    fn bindings_impl(&self) -> Result<J, SsoError> {
        let links = self.backend.list(LINK_TABLE).map_err(unavailable)?;
        let provider_tenant = self.provider_record()?.map(|r| Self::view(&r).tenant);
        let mut rows: Vec<J> = Vec::new();
        for (name, u) in self.backend.list("auth_user").map_err(unavailable)? {
            let link = links
                .iter()
                .find(|(_, l)| l.get("user").and_then(J::as_str) == Some(name.as_str()));
            let current = provider_tenant.as_deref();
            rows.push(json!({
                "name": name,
                "bound": link.is_some(),
                "oid": link.and_then(|(_, l)| l.get("oid")).cloned().unwrap_or(J::Null),
                "sso_only": u.get("sso_only").and_then(J::as_bool) == Some(true),
                // A binding of another tenant than the provider's can never match a sign-in.
                "binding_current": link.map(|(_, l)| l.get("tid").and_then(J::as_str) == current),
                "last_login_at": link.and_then(|(_, l)| l.get("last_login_at")).cloned().unwrap_or(J::Null),
                // The open sign-in (D106): whether the grant list governs the account, and the
                // address and the name the token gave.
                "governed": link.is_some_and(|(_, l)| l.get("open").and_then(J::as_bool) == Some(true)),
                "email": link.and_then(|(_, l)| l.get("email")).cloned().unwrap_or(J::Null),
                "display_name": link.and_then(|(_, l)| l.get("name")).cloned().unwrap_or(J::Null),
                "managed_groups": str_list(open::managed_of(&u).unwrap_or(&J::Null)),
            }));
        }
        rows.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        let record = self.provider_record()?;
        let provider = record.as_ref().map(Self::view);
        let open = record.as_ref().map(open::Open::of).unwrap_or_default();
        let bg = self.break_glass(None)?;
        Ok(json!({
            "provider": provider.map(|p| json!({
                "kind": p.kind, "tenant": p.tenant, "client_id": p.client_id,
                "enabled": p.enabled, "secret_set": p.secret_set,
                "updated_at": p.updated_at, "updated_by": p.updated_by,
                "auto_create": open.auto_create,
                "allowed_domains": open.domains,
                "default_groups": open.default_groups,
                "trust_idp_for_admins": open.trust_admins,
            })),
            "accounts": rows,
            "break_glass": bg,
            "break_glass_enough": bg.len() >= self.break_glass_min(),
            "break_glass_min": self.break_glass_min(),
        }))
    }
}

fn describe_sso(e: SsoError) -> String {
    match e {
        SsoError::Refused(m) | SsoError::Invalid(m) | SsoError::Unavailable(m) => m,
        SsoError::UnknownKey => "the signing key is not known".into(),
        SsoError::NotFound => "not allowed".into(),
    }
}

/// Which provider vouched for a sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Idp {
    Microsoft,
    Google,
}

impl Idp {
    fn name(self) -> &'static str {
        match self {
            Idp::Microsoft => "Microsoft",
            Idp::Google => "Google",
        }
    }

    /// A line of the security log about a sign-in: the log tells the two providers apart by the
    /// prefix of a line about Google (D125).
    fn line(self, why: &str) -> String {
        match self {
            Idp::Microsoft => why.to_string(),
            Idp::Google => format!("Google: {why}"),
        }
    }
}

/// Where a sign-in came in: the back office's own page (the one-time code and its cookie), or the
/// OAuth sign-in pages of a mobile app (the phone sign-in). Only the line in the log tells them
/// apart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Via {
    BackOffice,
    OAuthPages,
}

/// The account a verified identity is bound to, as `account_of` found it.
struct Found {
    user: String,
    /// The id of the binding.
    link: String,
    /// The credential epoch of the account when it was looked at.
    epoch: Epoch,
}

impl Auth {
    /// The account a verified identity may sign in as: the provider as it is now, the binding of
    /// the identity, the account enabled. Every refusal is written to the log here and is
    /// `Refused`. The first half of a sign-in; [`Auth::finish_sign_in`] is the second.
    fn account_of(&self, identity: &SsoIdentity) -> Result<Found, SsoError> {
        let refuse = |user: &str, why: &str| -> SsoError {
            self.event(user, "oidc_refused", "-", why);
            SsoError::Refused(why.to_string())
        };
        // The tenant of the identity is the pinned one (verified), but a provider changed since
        // the flow began is not the one it was checked against.
        let Some(p) = self.provider_record()? else {
            return Err(refuse("-", "no provider is configured"));
        };
        let v = Self::view(&p);
        if !v.enabled || v.tenant != identity.tenant {
            return Err(refuse(
                "-",
                "the provider was changed or switched off during the sign-in",
            ));
        }
        // The open sign-in (D106). Off, nothing below differs from D91.
        let open = open::Open::of(&p);
        let id = link_key(&identity.issuer, &identity.tenant, &identity.oid);
        let link = self.backend.get(LINK_TABLE, &id).map_err(unavailable)?;
        let Some(link) = link.map(J::Object) else {
            if open.auto_create {
                return self.create_at_sign_in(&open, identity);
            }
            return Err(refuse(
                "-",
                &format!(
                    "no account is bound to object id {} in tenant {}",
                    identity.oid, identity.tenant
                ),
            ));
        };
        let user = link["user"].as_str().unwrap_or("").to_string();
        let u = match self.user_record(&user) {
            Ok(u) => u,
            Err(MfaError::NotFound) => {
                return Err(refuse(&user, "the account of the binding does not exist"));
            }
            Err(e) => return Err(unavailable(format!("{e:?}"))),
        };
        if u["disabled"].as_bool() == Some(true) {
            return Err(refuse(&user, "the account is disabled"));
        }
        let epoch = if open.auto_create {
            // The list is applied before the epoch is read: the epoch the sign-in compares is the
            // one its own change of groups wrote, so that change does not end the sign-in.
            self.sync_at_sign_in(&open, identity, &id)?;
            epoch_of(&self.user_record(&user).map_err(|e| match e {
                MfaError::NotFound => refuse(&user, "the account of the binding does not exist"),
                other => unavailable(format!("{other:?}")),
            })?)
        } else {
            epoch_of(&u)
        };
        Ok(Found {
            user,
            link: id,
            epoch,
        })
    }

    /// The second half of a sign-in: the account, its binding and the provider as they are now
    /// (disabled, removed, changed or unbound since the identity was looked at is no sign-in), the
    /// credential epoch compared with `pending`, and what the password step gives next (a whole
    /// session, a session limited to enrolment, or the demand for an obop second factor).
    fn finish_sign_in(
        &self,
        idp: Idp,
        name: &str,
        pending: &Epoch,
        mfa: bool,
        link_id: &str,
        via: Via,
    ) -> Result<LoginOutcome, MfaError> {
        // The account as it is now: disabled, removed or changed since the callback is no sign-in.
        let u = self.user_record(name).map_err(|e| match e {
            MfaError::NotFound => MfaError::Expired,
            other => other,
        })?;
        if u["disabled"].as_bool() == Some(true) {
            self.event(
                name,
                "oidc_refused",
                "-",
                &idp.line("the account was disabled before the sign-in finished"),
            );
            return Err(MfaError::Expired);
        }
        if epoch_of(&u) != *pending {
            self.event(
                name,
                "oidc_refused",
                "-",
                &idp.line("the credentials of the account changed before the sign-in finished"),
            );
            return Err(MfaError::Expired);
        }
        // The binding and the provider as they are now, not as they were when the identity was
        // looked at.
        if let Some(why) = self.binding_holds(idp, name, link_id)? {
            self.event(name, "oidc_refused", "-", &idp.line(why));
            return Err(MfaError::Expired);
        }
        // The first sign-in on a binding is what lets an administrator make the account
        // Microsoft-only. A refused write only means the administrator is asked to sign in again.
        // (A sign-in on the OAuth pages of a phone app counts: it is a real Microsoft sign-in.)
        // A Google sign-in never stamps the Microsoft binding: that stamp is what lets an
        // administrator make the account Microsoft-only.
        match idp {
            Idp::Google => self.google_stamp(link_id),
            Idp::Microsoft => {
                if let Ok(Some((id, _))) = self.link_of(name) {
                    let mut p = Fields::new();
                    p.insert(
                        "last_login_at".into(),
                        J::from(obop_commands::audit::rfc3339(self.now())),
                    );
                    let _ = self.backend.update(LINK_TABLE, &id, &p);
                }
            }
        }
        let sso_only = u["sso_only"].as_bool() == Some(true);
        // An administrator the grant list made (D106) who signs in with Microsoft only: the
        // provider's `trust_idp_for_admins` alone decides whether this sign-in is enough.
        let list_admin = sso_only && open::managed_admin(&u);
        let trusted = list_admin
            && self
                .open_settings()
                .map_err(|e| MfaError::Unavailable(describe_sso(e)))?
                .trust_admins;
        self.purge_tokens();
        let out = if trusted {
            self.session_outcome(name, false, pending)
                .map_err(SessionError::mfa)?
        } else if sso_only && mfa && !list_admin {
            // Microsoft says a second factor was used, and for an account that has no other way in
            // that is its second factor: whole session, no obop code asked.
            self.session_outcome(name, false, pending)
                .map_err(SessionError::mfa)?
        } else {
            // A refusal at this point (the account went while the sign-in finished) is answered
            // like any other expired sign-in; only the store's own trouble is a 503.
            self.after_first_factor(name, pending).map_err(|e| {
                if e == "invalid username or password" {
                    MfaError::Expired
                } else {
                    MfaError::Unavailable(e)
                }
            })?
        };
        self.event(
            name,
            "oidc_login",
            name,
            &format!(
                "signed in with {}{}; the provider {} a second factor{}{}",
                idp.name(),
                match via {
                    Via::BackOffice => "",
                    Via::OAuthPages => " on the OAuth sign-in pages of an app",
                },
                if mfa { "reports" } else { "does not report" },
                if trusted {
                    "; an administrator from the grant list, and the provider trusts its sign-in for administrators (trust_idp_for_admins)"
                } else if list_admin {
                    "; an administrator from the grant list, and the provider does not trust its sign-in for administrators"
                } else {
                    ""
                },
                match &out {
                    LoginOutcome::Session {
                        mfa_enrolment_required: true,
                        ..
                    } => "; the session is limited to enrolment",
                    LoginOutcome::MfaRequired { .. } => "; an obop second factor is asked",
                    _ => "",
                }
            ),
        );
        Ok(out)
    }
}

impl SsoApi for Auth {
    fn hosted_begin(&self, raw: &str, origin: &str, binder: &str) -> Result<String, SsoError> {
        let refused = || SsoError::Refused("invalid hosted sign-in".into());
        if binder.len() < MIN_BINDER || origin.is_empty() || origin == "null" {
            return Err(refused());
        }
        let ticket = hosted::Ticket::parse(raw).ok_or_else(refused)?;
        let name = &ticket.user;
        let u = self.user_record(name).map_err(|_| refused())?;
        let key = u["hosted_key"].as_str().ok_or_else(refused)?;
        if u["hosted_origin"] != origin || u["disabled"] == true || u["sso_only"] == true {
            return Err(refused());
        }
        let nonce = ticket.verify(key, origin, self.now()).ok_or_else(refused)?;
        // The signed nonce can be used once, including across simultaneous requests.
        if self
            .backend
            .counter_add(&format!("auth.hosted:{nonce}"), 120_000, false)
            .map_err(unavailable)?
            != 1
        {
            return Err(refused());
        }
        let code = format!("obopsso_{}", hex(&random_bytes::<32>()));
        let rec = json!({"provider":"hosted","user":name,"epoch":epoch_of(&u),"link":key,
            "binder":binder_hash(binder),"expires_at":self.now()+CODE_SECS});
        self.backend
            .kv_put(&code_key(&code), &rec.to_string(), Some(CODE_SECS * 1000))
            .map_err(unavailable)?;
        Ok(code)
    }

    fn offered(&self) -> bool {
        self.provider_record()
            .ok()
            .flatten()
            .is_some_and(|r| Self::view(&r).enabled && r["client_secret"].is_string())
    }

    fn provider(&self) -> Result<Option<SsoProvider>, SsoError> {
        Ok(self.provider_record()?.map(|r| Self::view(&r)))
    }

    fn leg(&self) -> Result<Option<SsoLeg>, SsoError> {
        let Some(r) = self.provider_record()? else {
            return Ok(None);
        };
        let v = Self::view(&r);
        if !v.enabled {
            return Ok(None);
        }
        let sealed = r["client_secret"]
            .as_str()
            .ok_or_else(|| unavailable("no client secret is stored"))?;
        if self.config.keys.is_empty() {
            return Err(unavailable("the server secret OBOP_SECRET_KEY is not set"));
        }
        let secret = self
            .config
            .keys
            .open_str(SECRET_PURPOSE, sealed)
            .map_err(|_| {
                unavailable("the client secret could not be opened with the server key ring")
            })?;
        // A tenant stored by a hand that skipped the checks is not used.
        let tenant = verify::tenant_id(&v.tenant)
            .map_err(|_| unavailable("the stored tenant is not valid"))?;
        Ok(Some(SsoLeg {
            authority: self.oidc_authority(),
            tenant,
            client_id: v.client_id,
            client_secret: secret,
        }))
    }

    fn endpoints(&self, discovery: &[u8]) -> Result<SsoEndpoints, SsoError> {
        let p = self
            .provider_record()?
            .ok_or_else(|| unavailable("no provider is configured"))?;
        let tenant = verify::tenant_id(p["tenant"].as_str().unwrap_or(""))
            .map_err(|_| unavailable("the stored tenant is not valid"))?;
        let e = verify::parse_discovery(discovery, &self.oidc_authority(), &tenant)
            .map_err(SsoError::Refused)?;
        Ok(SsoEndpoints {
            authorization: e.authorization,
            token: e.token,
            jwks: e.jwks,
        })
    }

    fn verify(&self, id_token: &str, jwks: &[u8], nonce: &str) -> Result<SsoIdentity, SsoError> {
        let p = self
            .provider_record()?
            .ok_or_else(|| unavailable("no provider is configured"))?;
        let tenant = verify::tenant_id(p["tenant"].as_str().unwrap_or(""))
            .map_err(|_| unavailable("the stored tenant is not valid"))?;
        let client_id = p["client_id"].as_str().unwrap_or("");
        let keys = Jwks::parse(jwks).map_err(unavailable)?;
        let authority = self.oidc_authority();
        let exp = Expect {
            authority: &authority,
            tenant: &tenant,
            client_id,
            nonce,
            now: self.now(),
        };
        verify::verify_id_token(id_token, &keys, &exp).map_err(|e| match e {
            VerifyError::UnknownKey => SsoError::UnknownKey,
            VerifyError::Refused(why) => SsoError::Refused(why.to_string()),
        })
    }

    fn begin(&self, identity: &SsoIdentity, binder: &str) -> Result<String, SsoError> {
        if binder.len() < MIN_BINDER {
            return Err(invalid("the browser secret of the sign-in is missing"));
        }
        let found = self.account_of(identity)?;
        self.mint_code(Idp::Microsoft, &found, identity.mfa(), binder)
    }

    fn exchange(&self, code: &str, binder: &str) -> Result<(String, LoginOutcome), MfaError> {
        let rec = self.code_take(code).ok_or(MfaError::Expired)?;
        let name = rec["user"].as_str().ok_or(MfaError::Expired)?.to_string();
        // The code is spent. Presented by another browser than the one that signed in, it is
        // worth nothing: a link that carries a code to someone else signs that person in as the
        // one who made the link.
        let held = rec["binder"].as_str().unwrap_or("");
        let idp = if rec["provider"].as_str() == Some("google") {
            Idp::Google
        } else {
            Idp::Microsoft
        };
        if binder.len() < MIN_BINDER
            || !crate::totp::ct_eq(held.as_bytes(), binder_hash(binder).as_bytes())
        {
            self.event(
                &name,
                "oidc_refused",
                "-",
                &idp.line(
                    "the one-time code was presented by another browser than the one that signed in",
                ),
            );
            return Err(MfaError::Expired);
        }
        let pending: Epoch = rec["epoch"].as_str().map(String::from);
        if rec["provider"] == "hosted" {
            let u = self.user_record(&name)?;
            if u["hosted_key"].as_str().is_none()
                || u["hosted_key"] != rec["link"]
                || u["sso_only"] == true
                || u["disabled"] == true
                || epoch_of(&u) != pending
            {
                return Err(MfaError::Expired);
            }
            // The upstream first factor never satisfies local MFA or enrolment.
            let outcome = self
                .after_first_factor(&name, &pending)
                .map_err(MfaError::Unavailable)?;
            self.event(
                &name,
                "oidc_login",
                "-",
                "hosted owner passed the first factor",
            );
            return Ok((name, outcome));
        }
        let mfa = rec["mfa"].as_bool() == Some(true);
        let out = self.finish_sign_in(
            idp,
            &name,
            &pending,
            mfa,
            rec["link"].as_str().unwrap_or(""),
            Via::BackOffice,
        )?;
        Ok((name, out))
    }

    fn sign_in_for_flow(&self, identity: &SsoIdentity) -> Result<SsoFlowSignIn, MfaError> {
        let found = self.account_of(identity).map_err(|e| match e {
            SsoError::Unavailable(m) => MfaError::Unavailable(m),
            // The reason is in the log already (`account_of` wrote it).
            _ => MfaError::Expired,
        })?;
        let mfa = identity.mfa();
        // The epoch handed back is the one `finish_sign_in` compares (and `session_outcome`
        // compares again): never one read after it.
        let outcome = self.finish_sign_in(
            Idp::Microsoft,
            &found.user,
            &found.epoch,
            mfa,
            &found.link,
            Via::OAuthPages,
        )?;
        Ok(SsoFlowSignIn {
            user: found.user,
            outcome,
            epoch: found.epoch,
            mfa,
            auth_time: identity.auth_time,
        })
    }

    fn second_step_for_flow(&self, user: &str, epoch: Option<&str>) -> Result<String, MfaError> {
        let name = user.trim().to_lowercase();
        let pending: Epoch = epoch.map(String::from);
        let u = self.user_record(&name).map_err(|e| match e {
            MfaError::NotFound => MfaError::Expired,
            other => other,
        })?;
        if u["disabled"].as_bool() == Some(true) {
            self.event(
                &name,
                "oidc_refused",
                "-",
                "the account was disabled before the second step of the sign-in",
            );
            return Err(MfaError::Expired);
        }
        if epoch_of(&u) != pending {
            self.event(
                &name,
                "oidc_refused",
                "-",
                "the credentials of the account changed before the second step of the sign-in",
            );
            return Err(MfaError::Expired);
        }
        // The binding and the provider as they are now, as the web exchange asks before it mints
        // the same token: an account unbound, a provider switched off, cleared or changed since
        // the first step gets no fresh token. (A token minted before this call is not withdrawn:
        // unbinding ends it through the epoch, the others do not, as on the web.)
        let Some((link_id, _)) = self
            .link_of(&name)
            .map_err(|e| MfaError::Unavailable(describe_sso(e)))?
        else {
            self.event(
                &name,
                "oidc_refused",
                "-",
                "the account was unbound before the second step of the sign-in",
            );
            return Err(MfaError::Expired);
        };
        if let Some(why) = self.binding_holds(Idp::Microsoft, &name, &link_id)? {
            self.event(&name, "oidc_refused", "-", why);
            return Err(MfaError::Expired);
        }
        if !self
            .has_second_factor(&name)
            .map_err(MfaError::Unavailable)?
        {
            return Err(MfaError::Expired);
        }
        match self.after_first_factor(&name, &pending) {
            Ok(LoginOutcome::MfaRequired { mfa_token }) => Ok(mfa_token),
            // The factor went between the two looks: no session comes out of this call.
            Ok(LoginOutcome::Session { token, .. }) => {
                self.revoke(&token);
                Err(MfaError::Expired)
            }
            Err(e) => Err(MfaError::Unavailable(e)),
        }
    }

    fn audit(&self, user: &str, kind: &str, detail: &str) {
        // Only the kinds of this sign-in; a caller cannot write any other entry.
        let kind = match kind {
            "oidc_refused" | "oidc_start" | "oidc_cancelled" | "oidc_error" => kind,
            _ => "oidc_error",
        };
        self.event(user, kind, "-", detail);
    }

    fn audit_throttled(&self, source: &str, kind: &str, line: AnonLine, detail: &str) {
        let kind = match kind {
            "oidc_refused" | "oidc_start" | "oidc_cancelled" | "oidc_error" => kind,
            _ => "oidc_error",
        };
        // One line per source, kind and sort in ten minutes, whichever process sees it first (the
        // text is not in the key). An unreadable counter writes the line (an unthrottled line is
        // better than a missing one).
        let first = self
            .backend
            .counter_add(&throttle_key(source, kind, line), THROTTLE_MS, false)
            .map_or(true, |n| n == 1);
        if !first {
            return;
        }
        // And at most ANON_LINES_PER_HOUR in an hour for all sources together in the group of the
        // line, so that many addresses do not fill the log either, and so that the harmless lines
        // of the begun sign-ins and the lines of requests that belong to no sign-in do not use up
        // the budget of the lines that say why a sign-in went wrong. The first line past the
        // ceiling says so; the number that was not written is reported by the first line of the
        // next hour of the group.
        let group = line.group();
        let (count_key, dropped_key) = (anon_count_key(group), anon_dropped_key(group));
        let what = match group {
            AnonGroup::Start => "sign-ins begun",
            AnonGroup::NoFlow => "callbacks that belong to no sign-in of this server",
            AnonGroup::Failed => "sign-ins that went wrong",
        };
        let n = self
            .backend
            .counter_add(&count_key, ANON_WINDOW_MS, false)
            .unwrap_or(0);
        if n > ANON_LINES_PER_HOUR {
            let _ = self
                .backend
                .counter_add(&dropped_key, ANON_DROPPED_MS, false);
            if n == ANON_LINES_PER_HOUR + 1 {
                self.event(
                    "-",
                    "oidc_error",
                    "-",
                    &format!("the lines about {what} reached the ceiling of {ANON_LINES_PER_HOUR} an hour: the others of this hour are not written, their number is written by the first line of the next hour"),
                );
            }
            return;
        }
        if n == 1
            && let Ok(dropped) = self.backend.counter_get(&dropped_key)
            && dropped > 0
        {
            let _ = self.backend.counter_reset(&dropped_key);
            self.event(
                "-",
                "oidc_error",
                "-",
                &format!("{dropped} line(s) about {what} were not written because the ceiling of {ANON_LINES_PER_HOUR} an hour was reached"),
            );
        }
        self.event(
            "-",
            kind,
            "-",
            &format!("{detail} (the next lines like this one from this address are not written for 10 minutes)"),
        );
    }

    fn configure(
        &self,
        admin: &Principal,
        tenant: &str,
        client_id: &str,
        client_secret: Option<&str>,
        enabled: Option<bool>,
    ) -> Result<SsoProvider, SsoError> {
        let (actor, _) = self.sso_admin(admin)?;
        self.configure_as(actor, tenant, client_id, client_secret, enabled)
    }

    fn clear(&self, admin: &Principal) -> Result<(), SsoError> {
        let (actor, _) = self.sso_admin(admin)?;
        self.clear_as(actor)
    }

    fn bind(&self, admin: &Principal, user: &str, oid: &str) -> Result<J, SsoError> {
        let (actor, _) = self.sso_admin(admin)?;
        self.bind_as(actor, user, oid)
    }

    fn unbind(&self, admin: &Principal, user: &str) -> Result<J, SsoError> {
        let (actor, account) = self.sso_admin(admin)?;
        self.unbind_as(actor, Some(account), user)
    }

    fn set_sso_only(&self, admin: &Principal, user: &str, on: bool) -> Result<J, SsoError> {
        let (actor, _) = self.sso_admin(admin)?;
        self.sso_only_as(actor, user, on)
    }

    fn bindings(&self, admin: &Principal) -> Result<J, SsoError> {
        self.sso_admin(admin)?;
        self.bindings_impl()
    }

    fn set_open(
        &self,
        admin: &Principal,
        change: &obop_commands::SsoOpenChange,
        known: &[String],
    ) -> Result<J, SsoError> {
        let (actor, _) = self.sso_admin(admin)?;
        self.set_open_as(actor, change, known)
    }

    fn grants(&self, admin: &Principal) -> Result<J, SsoError> {
        self.sso_admin(admin)?;
        self.grants_impl()
    }

    fn grant_set(
        &self,
        admin: &Principal,
        email: &str,
        groups: &[String],
        known: &[String],
    ) -> Result<J, SsoError> {
        let (actor, _) = self.sso_admin(admin)?;
        self.grant_set_as(actor, email, groups, known)
    }

    fn grant_remove(&self, admin: &Principal, email: &str) -> Result<J, SsoError> {
        let (actor, _) = self.sso_admin(admin)?;
        self.grant_remove_as(actor, email)
    }

    fn grants_import(
        &self,
        admin: &Principal,
        rows: &[obop_commands::SsoGrantRow],
        known: &[String],
        dry_run: bool,
    ) -> Result<J, SsoError> {
        let (actor, _) = self.sso_admin(admin)?;
        self.grants_import_as(actor, rows, known, dry_run)
    }

    fn grants_apply(&self, admin: &Principal) -> Result<J, SsoError> {
        let (actor, _) = self.sso_admin(admin)?;
        self.grants_apply_as(actor)
    }

    fn google_offered(&self) -> bool {
        self.google_offered_impl()
    }

    fn google_status(&self, admin: &Principal) -> Result<Option<GoogleSsoProvider>, SsoError> {
        self.sso_admin(admin)?;
        self.google_status_impl()
    }

    fn google_configure(
        &self,
        admin: &Principal,
        change: &GoogleSsoChange,
    ) -> Result<GoogleSsoProvider, SsoError> {
        let (actor, account) = self.sso_admin(admin)?;
        self.google_configure_as(actor, Some(account), change)
    }

    fn google_clear(&self, admin: &Principal) -> Result<(), SsoError> {
        let (actor, account) = self.sso_admin(admin)?;
        self.google_clear_as(actor, Some(account))
    }

    fn google_bind(&self, admin: &Principal, user: &str, email: &str) -> Result<J, SsoError> {
        let (actor, _) = self.sso_admin(admin)?;
        self.google_bind_as(actor, user, email)
    }

    fn google_unbind(&self, admin: &Principal, user: &str) -> Result<J, SsoError> {
        let (actor, account) = self.sso_admin(admin)?;
        self.google_unbind_as(actor, Some(account), user)
    }

    fn google_leg(&self) -> Result<Option<GoogleSsoLeg>, SsoError> {
        self.google_leg_impl()
    }

    fn google_verify(
        &self,
        id_token: &str,
        jwks: &[u8],
        nonce: &str,
    ) -> Result<GoogleSsoIdentity, SsoError> {
        self.google_verify_impl(id_token, jwks, nonce)
    }

    fn google_begin(
        &self,
        identity: &GoogleSsoIdentity,
        binder: &str,
        source: &str,
    ) -> Result<String, SsoError> {
        if binder.len() < MIN_BINDER {
            return Err(invalid("the browser secret of the sign-in is missing"));
        }
        let found = self.google_account_of(identity, source)?;
        // Google says nothing about a second factor: the account's own is asked.
        self.mint_code(Idp::Google, &found, false, binder)
    }
}
