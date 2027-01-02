//! Sign in with Google on an instance (D125, PROPOSED): a second provider beside Microsoft (D91),
//! with a configuration and bindings of its own. Microsoft's records and rules are not touched.
//!
//! Records:
//!
//! - `auth_sso_provider`, one record `google`: client id, the client secret sealed under
//!   `OBOP_SECRET_KEY` (purpose `sso-client-secret`), enabled, the allowed Workspace domains, who
//!   and when.
//! - `auth_sso_google_link`, keyed by a hash, one record per account:
//!   - *waiting* (`email:<hash of the address>`): an administrator named the person's Google
//!     address; it expires after [`PENDING_SECS`];
//!   - *connected* (`sub:<hash of sub>`): the first verified sign-in with that address pinned
//!     Google's `sub`, and the address is never matched again.
//!
//! The rules (D125):
//!
//! - Only an account an administrator connected can sign in. No account is made, and an account
//!   is never matched because its name looks like the Google address.
//! - The first pin needs an address that Google is authoritative for (a Workspace `hd`, or
//!   `@gmail.com`), an enabled account that is not Microsoft-only, and for an administrator a
//!   working second factor and a password of its own.
//! - With allowed domains set, `hd` must be one of them at every sign-in.
//! - Google is the first factor only: an account's second factor is still asked.
//! - At the first pin, an account whose temporary password the person never changed loses that
//!   password (`passwordless`): whoever handed it out can no longer sign in with it, and the
//!   person signs in with Google. The way back is an administrator setting a temporary password
//!   (which gives the account a password again).

use super::{Found, PROVIDER_TABLE, SECRET_PURPOSE, open};
use crate::account::owed_notes;
use crate::webauthn::sha256;
use crate::{Auth, Change, Epoch, bump_epoch, epoch_of, hex, str_list};
use obop_commands::{
    ADMIN_GROUP, AnonLine, GoogleSsoChange, GoogleSsoIdentity, GoogleSsoLeg, GoogleSsoProvider,
    MfaError, SsoApi, SsoEndpoints, SsoError, SsoLeg,
};
use obop_storage::{Fields, Op};
use serde_json::{Value as J, json};

use super::google::{AUTHORIZE, CERTS, Expect, Reason, TOKEN, verify_google_token};
use super::verify::{self, Jwks};

/// The bindings of Google accounts.
pub const GOOGLE_LINK_TABLE: &str = "auth_sso_google_link";
const GOOGLE_PROVIDER_ID: &str = "google";
/// How long a connection waits for the first sign-in: 14 days.
pub const PENDING_SECS: u64 = 14 * 86_400;
/// The setting that points an instance's Google sign-in at a stand-in (tests only).
const TEST_BASE_VAR: &str = "OBOP_GOOGLE_TEST_BASE";
const MAX_CLIENT_ID: usize = 200;
const MAX_SECRET: usize = 200;
/// Who the log names for what a sign-in does by itself (`:` is not allowed in a user name).
const SIGN_IN_ACTOR: &str = "sso:sign-in";
/// The note on an account that its sessions are still to be ended after the first pin.
const PIN_OWED: &str = "google_pin";

fn unavailable(e: impl ToString) -> SsoError {
    SsoError::Unavailable(e.to_string())
}

fn invalid(m: impl Into<String>) -> SsoError {
    SsoError::Invalid(m.into())
}

fn of_mfa(e: MfaError) -> SsoError {
    match e {
        MfaError::Invalid(m) | MfaError::Denied(m) | MfaError::Locked(m) => SsoError::Invalid(m),
        MfaError::NotFound => SsoError::NotFound,
        MfaError::Unavailable(m) => SsoError::Unavailable(m),
        other => SsoError::Unavailable(format!("{other:?}")),
    }
}

/// The id of a waiting connection: the address (lower case), hashed.
pub fn pending_key(email: &str) -> String {
    format!(
        "email:{}",
        hex(&sha256(format!("obop-google-email\n{email}").as_bytes()))
    )
}

/// The id of a connected binding: Google's `sub`, hashed.
pub fn subject_key(subject: &str) -> String {
    format!(
        "sub:{}",
        hex(&sha256(format!("obop-google-sub\n{subject}").as_bytes()))
    )
}

/// The `OBOP_GOOGLE_TEST_BASE` of a development instance: a stand-in for Google on loopback. Read
/// only together with `OBOP_CONNECTORS_ALLOW_LOOPBACK`. Anything else is ignored without a line:
/// the control plane reads the same variable for its own "Continue with Google".
pub(crate) fn test_base_from_env() -> Option<String> {
    test_base_from(
        std::env::var(TEST_BASE_VAR).ok().as_deref(),
        std::env::var(obop_types::ALLOW_LOOPBACK_ENV)
            .ok()
            .as_deref(),
    )
}

fn test_base_from(value: Option<&str>, loopback_flag: Option<&str>) -> Option<String> {
    let v = value?.trim().trim_end_matches('/').to_string();
    if !obop_types::loopback_allowed(loopback_flag) || !verify::authority_ok(&v) {
        return None;
    }
    eprintln!(
        "WARNING: {TEST_BASE_VAR} is set: Sign in with Google trusts {v} as Google. Tests only."
    );
    Some(v)
}

/// A Google OAuth client id: it ends in `.apps.googleusercontent.com`.
fn clean_client_id(raw: &str) -> Result<String, SsoError> {
    let c = raw.trim();
    if c.len() > MAX_CLIENT_ID
        || !c.ends_with(".apps.googleusercontent.com")
        || !c
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(invalid(
            "the client id is not a Google OAuth client id (it ends in .apps.googleusercontent.com)",
        ));
    }
    Ok(c.to_string())
}

fn clean_secret(raw: &str) -> Result<&str, SsoError> {
    let s = raw.trim();
    if s.is_empty() || s.len() > MAX_SECRET || s.bytes().any(|b| !(0x21..=0x7e).contains(&b)) {
        return Err(invalid(
            "the client secret is empty, too long or has spaces or other characters a secret does not have",
        ));
    }
    Ok(s)
}

fn clean_domains(raw: &[String]) -> Result<Vec<String>, SsoError> {
    let mut out: Vec<String> = Vec::new();
    for d in raw {
        let d = open::clean_domain(d).map_err(invalid)?;
        if !out.contains(&d) {
            out.push(d);
        }
    }
    if out.len() > open::MAX_DOMAINS {
        return Err(invalid(format!(
            "at most {} domains can be allowed",
            open::MAX_DOMAINS
        )));
    }
    out.sort();
    Ok(out)
}

fn view(r: &J) -> GoogleSsoProvider {
    GoogleSsoProvider {
        client_id: r["client_id"].as_str().unwrap_or("").to_string(),
        enabled: r["enabled"].as_bool() == Some(true),
        secret_set: r["client_secret"].is_string(),
        allowed_domains: str_list(&r["allowed_domains"]),
        updated_at: r["updated_at"].as_str().map(String::from),
        updated_by: r["updated_by"].as_str().map(String::from),
    }
}

/// Whether the domains let this `hd` in (an empty list lets every account in).
fn domain_allowed(domains: &[String], hosted_domain: Option<&str>) -> bool {
    domains.is_empty()
        || hosted_domain.is_some_and(|hd| domains.iter().any(|d| d.eq_ignore_ascii_case(hd)))
}

/// Whether Google is the authority on the address: a Workspace account (`hd`), or a Gmail address.
fn authoritative(identity: &GoogleSsoIdentity) -> bool {
    identity.hosted_domain.is_some() || identity.email.ends_with("@gmail.com")
}

fn is_admin(u: &J) -> bool {
    str_list(&u["groups"]).iter().any(|g| g == ADMIN_GROUP)
}

fn flag(u: &J, k: &str) -> bool {
    u[k].as_bool() == Some(true)
}

impl Auth {
    // ---- records ------------------------------------------------------------------------------

    fn google_record(&self) -> Result<Option<J>, SsoError> {
        Ok(self
            .backend
            .get(PROVIDER_TABLE, GOOGLE_PROVIDER_ID)
            .map_err(unavailable)?
            .map(J::Object))
    }

    /// The Google rows of an account (a waiting one, a connected one, never both for long).
    fn google_rows_of(&self, user: &str) -> Result<Vec<(String, J)>, String> {
        Ok(self
            .backend
            .find(GOOGLE_LINK_TABLE, "user", &J::from(user))?
            .into_iter()
            .map(|(k, f)| (k, J::Object(f)))
            .collect())
    }

    /// The connected binding of an account (Google's `sub` is pinned to it), if it has one.
    pub(crate) fn google_connected(&self, user: &str) -> Result<Option<(String, J)>, String> {
        Ok(self
            .google_rows_of(user)?
            .into_iter()
            .find(|(k, _)| k.starts_with("sub:")))
    }

    /// Whether the account can sign in with Google now: it is connected and the client is on.
    pub(super) fn google_signs_in(&self, user: &str) -> Result<bool, SsoError> {
        Ok(self.google_connected(user).map_err(unavailable)?.is_some()
            && self.google_record()?.is_some_and(|r| view(&r).enabled))
    }

    /// Whether the account has no password of its own and signs in with Google: the steps that ask
    /// for a password say so instead of "wrong password".
    pub(crate) fn refuse_without_password(&self, name: &str) -> Result<(), MfaError> {
        let without = self
            .account_flag(name, "passwordless")
            .map_err(MfaError::Unavailable)?
            && self
                .google_connected(name)
                .map_err(MfaError::Unavailable)?
                .is_some();
        if without {
            return Err(MfaError::Invalid(
                "this account has no password: it signs in with Google. An administrator can set it a temporary password".into(),
            ));
        }
        Ok(())
    }

    fn actor_without_password(&self, actor_user: Option<&str>) -> Result<bool, SsoError> {
        match actor_user {
            Some(a) => self.account_flag(a, "passwordless").map_err(unavailable),
            None => Ok(false),
        }
    }

    // ---- configuration --------------------------------------------------------------------------

    pub(crate) fn google_configure_as(
        &self,
        actor: &str,
        actor_user: Option<&str>,
        change: &GoogleSsoChange,
    ) -> Result<GoogleSsoProvider, SsoError> {
        let client_id = clean_client_id(&change.client_id)?;
        let domains = match &change.allowed_domains {
            Some(d) => Some(clean_domains(d)?),
            None => None,
        };
        let _g = self.mfa_guard().map_err(of_mfa)?;
        let before = self.google_record()?;
        let sealed = match change.client_secret.as_deref() {
            Some(s) => {
                let s = clean_secret(s)?;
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
        let Some(sealed) = sealed else {
            return Err(invalid("a client secret is needed"));
        };
        // A first configuration is switched on; a later one keeps the switch unless it is given.
        let enabled = change.enabled.unwrap_or_else(|| {
            before
                .as_ref()
                .is_none_or(|b| b["enabled"].as_bool() == Some(true))
        });
        if !enabled && self.actor_without_password(actor_user)? {
            return Err(invalid(
                "your own account has no password, so turning Google sign-in off would lock you out: another administrator must do it",
            ));
        }
        let domains = domains.unwrap_or_else(|| {
            before
                .as_ref()
                .map(|b| str_list(&b["allowed_domains"]))
                .unwrap_or_default()
        });
        let mut f = Fields::new();
        f.insert("kind".into(), J::from("google"));
        f.insert("client_id".into(), J::from(client_id.as_str()));
        f.insert("client_secret".into(), J::from(sealed));
        f.insert("enabled".into(), J::Bool(enabled));
        f.insert("allowed_domains".into(), json!(domains));
        f.insert(
            "updated_at".into(),
            J::from(obop_commands::audit::rfc3339(self.now())),
        );
        f.insert("updated_by".into(), J::from(actor));
        if before.is_some() {
            self.backend
                .update(PROVIDER_TABLE, GOOGLE_PROVIDER_ID, &f)
                .map_err(unavailable)?;
        } else {
            self.backend
                .insert(PROVIDER_TABLE, GOOGLE_PROVIDER_ID, &f)
                .map_err(unavailable)?;
        }
        self.event(
            "-",
            "oidc_provider_configured",
            actor,
            &format!(
                "Google: client id {client_id}, {}; allowed domains: {}; client secret {}",
                if enabled { "enabled" } else { "not enabled" },
                if domains.is_empty() {
                    "any".to_string()
                } else {
                    domains.join(", ")
                },
                if change.client_secret.is_some() {
                    "replaced"
                } else {
                    "kept"
                }
            ),
        );
        Ok(view(&J::Object(f)))
    }

    /// How many connected accounts have no password of their own.
    fn google_without_password(&self) -> Result<usize, SsoError> {
        let mut n = 0;
        for (id, l) in self.backend.list(GOOGLE_LINK_TABLE).map_err(unavailable)? {
            if !id.starts_with("sub:") {
                continue;
            }
            if let Some(user) = l.get("user").and_then(J::as_str)
                && self
                    .account_flag(user, "passwordless")
                    .map_err(unavailable)?
            {
                n += 1;
            }
        }
        Ok(n)
    }

    pub(crate) fn google_clear_as(
        &self,
        actor: &str,
        actor_user: Option<&str>,
    ) -> Result<(), SsoError> {
        let _g = self.mfa_guard().map_err(of_mfa)?;
        if self.google_record()?.is_none() {
            return Err(invalid("Google sign-in is not configured"));
        }
        if self.actor_without_password(actor_user)? {
            return Err(invalid(
                "your own account has no password, so removing Google sign-in would lock you out: another administrator must do it",
            ));
        }
        let stranded = self.google_without_password()?;
        self.backend
            .delete(PROVIDER_TABLE, GOOGLE_PROVIDER_ID)
            .map_err(unavailable)?;
        self.event(
            "-",
            "oidc_provider_cleared",
            actor,
            &format!(
                "Google: the configuration was removed; the connections stay. {stranded} connected account(s) without a password cannot sign in until it is set up again or an administrator sets each a temporary password"
            ),
        );
        Ok(())
    }

    pub(crate) fn google_status_impl(&self) -> Result<Option<GoogleSsoProvider>, SsoError> {
        Ok(self.google_record()?.map(|r| view(&r)))
    }

    // ---- connecting --------------------------------------------------------------------------

    pub(crate) fn google_bind_as(
        &self,
        actor: &str,
        user: &str,
        email: &str,
    ) -> Result<J, SsoError> {
        let user = user.trim().to_lowercase();
        let email = open::clean_email(email).map_err(invalid)?;
        let _g = self.mfa_guard().map_err(of_mfa)?;
        if self.google_record()?.is_none() {
            return Err(invalid(
                "set up Google sign-in before connecting an account",
            ));
        }
        let u = self.user_record(&user).map_err(|e| match e {
            MfaError::NotFound => invalid(format!("no user {user}")),
            other => of_mfa(other),
        })?;
        if flag(&u, "disabled") {
            return Err(invalid("the account is disabled: enable it first"));
        }
        if flag(&u, "sso_only") {
            return Err(invalid(
                "the account signs in with Microsoft only, so Google sign-in is refused for it",
            ));
        }
        let mine = self.google_rows_of(&user).map_err(unavailable)?;
        if mine.iter().any(|(k, _)| k.starts_with("sub:")) {
            return Err(invalid(format!(
                "{user} is connected to a Google account already: disconnect it first"
            )));
        }
        let now = self.now();
        let id = pending_key(&email);
        let taken = self
            .backend
            .find(GOOGLE_LINK_TABLE, "email", &J::from(email.as_str()))
            .map_err(unavailable)?
            .into_iter()
            .any(|(k, f)| {
                let f = J::Object(f);
                f["user"].as_str() != Some(user.as_str())
                    && (k.starts_with("sub:") || f["expires_at"].as_u64().is_some_and(|e| e > now))
            });
        if taken {
            return Err(invalid(
                "that Google address is connected to (or waiting for) another account",
            ));
        }
        let expires = now + PENDING_SECS;
        let mut f = Fields::new();
        f.insert("user".into(), J::from(user.as_str()));
        f.insert("email".into(), J::from(email.as_str()));
        f.insert("expires_at".into(), J::from(expires));
        f.insert(
            "bound_at".into(),
            J::from(obop_commands::audit::rfc3339(now)),
        );
        f.insert("bound_by".into(), J::from(actor));
        // One waiting connection per account: an earlier one (another address) goes with this.
        let mut ops: Vec<Op> = mine
            .iter()
            .filter(|(k, _)| *k != id)
            .map(|(k, _)| Op::Delete {
                model: GOOGLE_LINK_TABLE.into(),
                id: k.clone(),
            })
            .collect();
        ops.push(Op::Put {
            model: GOOGLE_LINK_TABLE.into(),
            id,
            fields: f,
        });
        self.backend
            .apply_checked(&ops)
            .map_err(|e| unavailable(format!("{e:?}")))?;
        let admin = is_admin(&u);
        let needs_factor = admin && !self.working_second_factor(&user, &u);
        let temporary = flag(&u, "must_change_password");
        self.event(
            &user,
            "oidc_bind",
            actor,
            &format!(
                "Google: waiting for the first sign-in with {email} (for {} days)",
                PENDING_SECS / 86_400
            ),
        );
        Ok(json!({
            "user": user,
            "email": email,
            "needs_second_factor": needs_factor,
            "temporary_password": temporary,
        }))
    }

    pub(crate) fn google_unbind_as(
        &self,
        actor: &str,
        actor_user: Option<&str>,
        user: &str,
    ) -> Result<J, SsoError> {
        let user = user.trim().to_lowercase();
        let _g = self.mfa_guard().map_err(of_mfa)?;
        let u = self.user_record(&user).map_err(|e| match e {
            MfaError::NotFound => invalid(format!("no user {user}")),
            other => of_mfa(other),
        })?;
        let rows = self.google_rows_of(&user).map_err(unavailable)?;
        let ch = Change::new(&user, "oidc_unbind", actor, "disconnected from Google");
        if rows.is_empty() {
            // The repeat of a request that disconnected and could not end the sessions (D74).
            if let Some(n) = self
                .finish_owed(&user, "google_unbind", &ch)
                .map_err(of_mfa)?
            {
                self.event(
                    &user,
                    "oidc_unbind",
                    actor,
                    &format!("Google: disconnected; {n} session(s) signed out (repeated)"),
                );
                return Ok(json!({"user": user, "changed": false, "sessions_ended": n}));
            }
            return Err(invalid(format!("{user} is not connected to Google")));
        }
        let email = rows
            .iter()
            .find_map(|(_, r)| r["email"].as_str())
            .unwrap_or("?")
            .to_string();
        let delete: Vec<Op> = rows
            .iter()
            .map(|(k, _)| Op::Delete {
                model: GOOGLE_LINK_TABLE.into(),
                id: k.clone(),
            })
            .collect();
        if !rows.iter().any(|(k, _)| k.starts_with("sub:")) {
            // Nothing was ever signed in with it: nothing to end.
            self.backend
                .apply_checked(&delete)
                .map_err(|e| unavailable(format!("{e:?}")))?;
            self.event(
                &user,
                "oidc_unbind",
                actor,
                &format!("Google: the waiting connection for {email} was removed"),
            );
            return Ok(json!({"user": user, "changed": true, "sessions_ended": 0}));
        }
        let passwordless = flag(&u, "passwordless");
        if passwordless && actor_user == Some(user.as_str()) {
            return Err(invalid(
                "your own account has no password, so disconnecting Google would lock you out: another administrator must set you a temporary password first",
            ));
        }
        // With no break-glass number the last administrator anybody can sign in as keeps its way
        // in, also at the command line.
        if let Some(why) = self
            .strands_administrator(&user, &u, actor_user, super::OutsideBinding::Google)
            .map_err(of_mfa)?
        {
            return Err(invalid(why));
        }
        let previous = self
            .owe_revocation(&user, "google_unbind", None)
            .map_err(of_mfa)?;
        let before = obop_storage::fault::change_count();
        let mut p = Fields::new();
        bump_epoch(&mut p, self.now());
        if let Err(e) = self.put(&user, &p) {
            self.retract_owed(&user, "google_unbind", &e, before, previous);
            return Err(of_mfa(e));
        }
        self.backend
            .apply_checked(&delete)
            .map_err(|e| unavailable(format!("{e:?}")))?;
        let n = self
            .revoke_user_sessions(&user, None, &ch)
            .map_err(of_mfa)?;
        self.clear_owed(&user, "google_unbind");
        self.event(
            &user,
            "oidc_unbind",
            actor,
            &format!(
                "Google: disconnected from {email}; {n} session(s) signed out, and the phone apps of the account with them; agent tokens and connected apps keep working until the account is offboarded{}",
                if passwordless {
                    "; the account has no password: set it a temporary one so the person can sign in"
                } else {
                    ""
                }
            ),
        );
        Ok(json!({"user": user, "changed": true, "sessions_ended": n, "no_password": passwordless}))
    }

    // ---- the leg ---------------------------------------------------------------------------------

    pub(crate) fn google_offered_impl(&self) -> bool {
        self.google_record()
            .ok()
            .flatten()
            .is_some_and(|r| view(&r).enabled && view(&r).secret_set)
    }

    fn google_base(&self) -> Option<String> {
        self.google_test_base.read().ok().and_then(|b| b.clone())
    }

    /// For tests: use `base` (a loopback address) instead of Google's addresses. Not in a build
    /// without the `test-support` feature.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_google_base_for_test(&self, base: &str) {
        assert!(verify::authority_ok(base), "not a loopback address");
        *self.google_test_base.write().unwrap() = Some(base.to_string());
    }

    pub(crate) fn google_leg_impl(&self) -> Result<Option<GoogleSsoLeg>, SsoError> {
        let Some(r) = self.google_record()? else {
            return Ok(None);
        };
        let v = view(&r);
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
        let (authority, endpoints) = match self.google_base() {
            None => (
                "https://accounts.google.com".to_string(),
                SsoEndpoints {
                    authorization: AUTHORIZE.into(),
                    token: TOKEN.into(),
                    jwks: CERTS.into(),
                },
            ),
            Some(base) => (
                base.clone(),
                SsoEndpoints {
                    authorization: format!("{base}/o/oauth2/v2/auth"),
                    token: format!("{base}/token"),
                    jwks: format!("{base}/oauth2/v3/certs"),
                },
            ),
        };
        Ok(Some(GoogleSsoLeg {
            leg: SsoLeg {
                authority,
                tenant: GOOGLE_PROVIDER_ID.into(),
                client_id: v.client_id,
                client_secret: secret,
            },
            endpoints,
        }))
    }

    pub(crate) fn google_verify_impl(
        &self,
        id_token: &str,
        jwks: &[u8],
        nonce: &str,
    ) -> Result<GoogleSsoIdentity, SsoError> {
        let r = self
            .google_record()?
            .ok_or_else(|| unavailable("Google sign-in is not configured"))?;
        let keys = Jwks::parse(jwks).map_err(unavailable)?;
        let client_id = r["client_id"].as_str().unwrap_or("");
        let exp = Expect {
            client_id,
            nonce,
            now: self.now(),
        };
        let who = verify_google_token(id_token, &keys, &exp).map_err(|e| match e {
            Reason::UnknownKey => SsoError::UnknownKey,
            Reason::Unverified => SsoError::Refused("Google has not confirmed the address".into()),
            Reason::Refused(why) => SsoError::Refused(why.to_string()),
        })?;
        Ok(GoogleSsoIdentity {
            subject: who.subject,
            email: who.email,
            hosted_domain: who.hosted_domain,
        })
    }

    // ---- signing in ----------------------------------------------------------------------------

    fn google_refuse(&self, user: &str, why: &str) -> SsoError {
        self.event(user, "oidc_refused", "-", &format!("Google: {why}"));
        SsoError::Refused(why.to_string())
    }

    /// A refusal that no account can be named under. Anybody with a Google account can cause one
    /// (with an External audience), so it is written as every such line: once per source in ten
    /// minutes and at most `ANON_LINES_PER_HOUR` an hour for all sources together.
    fn google_refuse_stranger(&self, source: &str, why: &str) -> SsoError {
        SsoApi::audit_throttled(
            self,
            source,
            "oidc_refused",
            AnonLine::Begin,
            &format!("Google: {why}"),
        );
        SsoError::Refused(why.to_string())
    }

    /// The account a verified Google identity may sign in as, pinning the identity to it at the
    /// first sign-in. Every refusal is written to the log and is `Refused`.
    pub(super) fn google_account_of(
        &self,
        identity: &GoogleSsoIdentity,
        source: &str,
    ) -> Result<Found, SsoError> {
        let Some(r) = self.google_record()? else {
            return Err(self.google_refuse_stranger(source, "Google sign-in is not configured"));
        };
        let v = view(&r);
        if !v.enabled {
            return Err(
                self.google_refuse_stranger(source, "Google sign-in was switched off meanwhile")
            );
        }
        if !domain_allowed(&v.allowed_domains, identity.hosted_domain.as_deref()) {
            return Err(self.google_refuse_stranger(
                source,
                &format!(
                    "{} is not of an allowed Google Workspace domain",
                    identity.email
                ),
            ));
        }
        let id = subject_key(&identity.subject);
        if let Some(link) = self
            .backend
            .get(GOOGLE_LINK_TABLE, &id)
            .map_err(unavailable)?
        {
            let link = J::Object(link);
            // A first sign-in that removed a temporary password and could not end its sessions.
            self.google_finish_pin(link["user"].as_str().unwrap_or(""))?;
            return self.google_found(identity, &id, &link);
        }
        self.google_pin(identity, &id, source)
    }

    /// End the sessions that the first pin still owes (`google_pin` removed a temporary password
    /// and the revocation was refused). Takes the account lock only when something is owed.
    fn google_finish_pin(&self, user: &str) -> Result<(), SsoError> {
        match self.user_record(user) {
            Ok(u) if owed_notes(&u).contains_key(PIN_OWED) => {}
            // No account is `google_found`'s to refuse.
            Ok(_) | Err(MfaError::NotFound) => return Ok(()),
            Err(e) => return Err(of_mfa(e)),
        }
        let _g = self.mfa_guard().map_err(of_mfa)?;
        self.google_finish_pin_locked(user)
    }

    /// [`Auth::google_finish_pin`] for a caller that holds the account lock.
    fn google_finish_pin_locked(&self, user: &str) -> Result<(), SsoError> {
        let ch = Change::new(
            user,
            "oidc_bind",
            SIGN_IN_ACTOR,
            "temporary password removed",
        );
        match self.finish_owed(user, PIN_OWED, &ch) {
            Ok(_) | Err(MfaError::NotFound) => Ok(()),
            Err(e) => Err(of_mfa(e)),
        }
    }

    /// A connected identity: the account as it is now.
    fn google_found(
        &self,
        identity: &GoogleSsoIdentity,
        id: &str,
        link: &J,
    ) -> Result<Found, SsoError> {
        let user = link["user"].as_str().unwrap_or("").to_string();
        let u = match self.user_record(&user) {
            Ok(u) => u,
            Err(MfaError::NotFound) => {
                return Err(self.google_refuse(&user, "the connected account does not exist"));
            }
            Err(e) => return Err(of_mfa(e)),
        };
        if flag(&u, "disabled") {
            return Err(self.google_refuse(&user, "the account is disabled"));
        }
        if flag(&u, "sso_only") {
            return Err(self.google_refuse(&user, "the account signs in with Microsoft only"));
        }
        // The address is only shown: keep it up to date, and never match on it again. The domain
        // is what the exchange checks the allowed domains against, so it is the one of this token.
        let hd = identity.hosted_domain.as_deref();
        if link["email"].as_str() != Some(identity.email.as_str()) || link["hd"].as_str() != hd {
            let mut p = Fields::new();
            p.insert("email".into(), J::from(identity.email.as_str()));
            p.insert("hd".into(), hd.map_or(J::Null, J::from));
            self.backend
                .update(GOOGLE_LINK_TABLE, id, &p)
                .map_err(unavailable)?;
        }
        Ok(Found {
            user,
            link: id.to_string(),
            epoch: epoch_of(&u),
        })
    }

    /// The first sign-in of a waiting connection: every rule of D125, then the pin, in one batch.
    fn google_pin(
        &self,
        identity: &GoogleSsoIdentity,
        id: &str,
        source: &str,
    ) -> Result<Found, SsoError> {
        let waiting = pending_key(&identity.email);
        let nobody = || format!("no account waits for the Google address {}", identity.email);
        if self
            .backend
            .get(GOOGLE_LINK_TABLE, &waiting)
            .map_err(unavailable)?
            .is_none()
        {
            return Err(self.google_refuse_stranger(source, &nobody()));
        }
        let _g = self.mfa_guard().map_err(of_mfa)?;
        // Another server pinned it while this one waited for the lock.
        if let Some(link) = self
            .backend
            .get(GOOGLE_LINK_TABLE, id)
            .map_err(unavailable)?
        {
            let link = J::Object(link);
            self.google_finish_pin_locked(link["user"].as_str().unwrap_or(""))?;
            return self.google_found(identity, id, &link);
        }
        let Some(pending) = self
            .backend
            .get(GOOGLE_LINK_TABLE, &waiting)
            .map_err(unavailable)?
            .map(J::Object)
        else {
            return Err(self.google_refuse_stranger(source, &nobody()));
        };
        let user = pending["user"].as_str().unwrap_or("").to_string();
        let now = self.now();
        if pending["expires_at"].as_u64().is_none_or(|e| e <= now) {
            return Err(self.google_refuse(
                &user,
                "the connection waited too long for its first sign-in: connect the account again",
            ));
        }
        if !authoritative(identity) {
            return Err(self.google_refuse(
                &user,
                "Google is not the authority on this address (it is neither a Google Workspace account nor @gmail.com)",
            ));
        }
        let u = match self.user_record(&user) {
            Ok(u) => u,
            Err(MfaError::NotFound) => {
                return Err(self.google_refuse(&user, "the connected account does not exist"));
            }
            Err(e) => return Err(of_mfa(e)),
        };
        if flag(&u, "disabled") {
            return Err(self.google_refuse(&user, "the account is disabled"));
        }
        if flag(&u, "sso_only") {
            return Err(self.google_refuse(&user, "the account signs in with Microsoft only"));
        }
        if self.google_connected(&user).map_err(unavailable)?.is_some() {
            return Err(
                self.google_refuse(&user, "the account is connected to another Google account")
            );
        }
        let temporary = flag(&u, "must_change_password");
        if is_admin(&u) {
            // Whoever controls the address could otherwise enrol a second factor of their own.
            if !self.working_second_factor(&user, &u) {
                return Err(self.google_refuse(
                    &user,
                    "an administrator needs a second factor (an authenticator app or a passkey) before the first Google sign-in",
                ));
            }
            // An administrator keeps a password of their own: it is the way in without Google.
            if temporary {
                return Err(self.google_refuse(
                    &user,
                    "an administrator must choose their own password before the first Google sign-in",
                ));
            }
        }
        // A connected account hands on agent tokens that end by themselves, as a Microsoft one.
        let ended = self.end_agent_tokens_of(&user).map_err(unavailable)?;
        let at = obop_commands::audit::rfc3339(now);
        let mut l = Fields::new();
        l.insert("user".into(), J::from(user.as_str()));
        l.insert("sub".into(), J::from(identity.subject.as_str()));
        l.insert("email".into(), J::from(identity.email.as_str()));
        if let Some(hd) = &identity.hosted_domain {
            l.insert("hd".into(), J::from(hd.as_str()));
        }
        l.insert("bound_at".into(), J::from(at.as_str()));
        l.insert("bound_by".into(), pending["bound_by"].clone());
        let mut ops = vec![
            Op::Delete {
                model: GOOGLE_LINK_TABLE.into(),
                id: waiting,
            },
            Op::Insert {
                model: GOOGLE_LINK_TABLE.into(),
                id: id.to_string(),
                fields: l,
            },
        ];
        if temporary {
            // The temporary password the person never changed goes: they never need one.
            let mut p = Fields::new();
            p.insert("password_hash".into(), J::Null);
            p.insert("passwordless".into(), J::Bool(true));
            p.insert("must_change_password".into(), J::Bool(false));
            bump_epoch(&mut p, now);
            // In the same batch: if ending the sessions below is refused, the next sign-in does it.
            p.extend(self.owed_patch(&user, PIN_OWED, None).map_err(of_mfa)?);
            ops.push(Op::Merge {
                model: "auth_user".into(),
                id: user.clone(),
                patch: p,
            });
        }
        self.backend
            .apply_checked(&ops)
            .map_err(|e| unavailable(format!("{e:?}")))?;
        self.event(
            &user,
            "oidc_bind",
            SIGN_IN_ACTOR,
            &format!(
                "Google: connected to {} (subject {}) at its first sign-in; {ended} agent token(s) now end in {} days{}",
                identity.email,
                identity.subject,
                super::MICROSOFT_AGENT_TOKEN_SECS / 86_400,
                if temporary {
                    "; the temporary password that was never changed was removed: the account signs in with Google (an administrator can set a new one)"
                } else {
                    ""
                }
            ),
        );
        if temporary {
            // Sessions that were made with the temporary password end with it.
            let ch = Change::new(
                &user,
                "oidc_bind",
                SIGN_IN_ACTOR,
                "temporary password removed",
            );
            self.revoke_user_sessions(&user, None, &ch)
                .map_err(of_mfa)?;
            self.clear_owed(&user, PIN_OWED);
        }
        let epoch: Epoch = epoch_of(&self.user_record(&user).map_err(of_mfa)?);
        Ok(Found {
            user,
            link: id.to_string(),
            epoch,
        })
    }

    /// Why the binding of a Google sign-in no longer holds, or `None` while it does.
    pub(super) fn google_binding_holds(
        &self,
        user: &str,
        link_id: &str,
    ) -> Result<Option<&'static str>, MfaError> {
        let link = self
            .backend
            .get(GOOGLE_LINK_TABLE, link_id)
            .map_err(MfaError::Unavailable)?;
        let Some(link) = link.map(J::Object) else {
            return Ok(Some(
                "the account was disconnected before the sign-in finished",
            ));
        };
        if link["user"].as_str() != Some(user) {
            return Ok(Some("the binding belongs to another account now"));
        }
        let record = self
            .google_record()
            .map_err(|e| MfaError::Unavailable(super::describe_sso(e)))?;
        match record.map(|r| view(&r)) {
            Some(v) if !v.enabled => Ok(Some(
                "Google sign-in was switched off before the sign-in finished",
            )),
            Some(v) if !domain_allowed(&v.allowed_domains, link["hd"].as_str()) => Ok(Some(
                "the allowed domains were changed before the sign-in finished",
            )),
            Some(_) => Ok(None),
            None => Ok(Some(
                "Google sign-in was removed before the sign-in finished",
            )),
        }
    }

    pub(super) fn google_stamp(&self, link_id: &str) {
        let mut p = Fields::new();
        p.insert(
            "last_login_at".into(),
            J::from(obop_commands::audit::rfc3339(self.now())),
        );
        let _ = self.backend.update(GOOGLE_LINK_TABLE, link_id, &p);
    }

    /// What People shows of each account's Google connection: `(state, address)` by account, the
    /// state `connected`, `waiting` or `expired`.
    pub(crate) fn google_states(
        &self,
    ) -> std::collections::HashMap<String, (&'static str, String)> {
        let now = self.now();
        let mut out: std::collections::HashMap<String, (&'static str, String)> = Default::default();
        for (id, l) in self.backend.list(GOOGLE_LINK_TABLE).unwrap_or_default() {
            let l = J::Object(l);
            let (Some(user), Some(email)) = (l["user"].as_str(), l["email"].as_str()) else {
                continue;
            };
            let state = if id.starts_with("sub:") {
                "connected"
            } else if l["expires_at"].as_u64().is_some_and(|e| e > now) {
                "waiting"
            } else {
                "expired"
            };
            if state == "connected" || out.get(user).is_none_or(|(s, _)| *s != "connected") {
                out.insert(user.to_string(), (state, email.to_string()));
            }
        }
        out
    }

    // ---- the operator's own tools (database access is the authority) ---------------------------

    pub fn operator_google_configure(
        &self,
        change: &GoogleSsoChange,
    ) -> Result<GoogleSsoProvider, String> {
        self.google_configure_as("operator", None, change)
            .map_err(super::describe_sso)
    }

    pub fn operator_google_clear(&self) -> Result<(), String> {
        self.google_clear_as("operator", None)
            .map_err(super::describe_sso)
    }

    pub fn operator_google_bind(&self, user: &str, email: &str) -> Result<J, String> {
        self.google_bind_as("operator", user, email)
            .map_err(super::describe_sso)
    }

    pub fn operator_google_unbind(&self, user: &str) -> Result<J, String> {
        self.google_unbind_as("operator", None, user)
            .map_err(super::describe_sso)
    }

    /// The settings and the connected accounts, for the command line.
    pub fn operator_google_status(&self) -> Result<J, String> {
        let p = self.google_status_impl().map_err(super::describe_sso)?;
        let states = self.google_states();
        let mut rows: Vec<J> = Vec::new();
        for (name, u) in self.backend.list("auth_user").map_err(|e| e.to_string())? {
            let Some((state, email)) = states.get(&name) else {
                continue;
            };
            rows.push(json!({
                "name": name,
                "state": state,
                "email": email,
                "passwordless": u.get("passwordless").and_then(J::as_bool) == Some(true),
            }));
        }
        rows.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        Ok(json!({
            "provider": p.map(|p| json!({
                "client_id": p.client_id, "enabled": p.enabled, "secret_set": p.secret_set,
                "allowed_domains": p.allowed_domains,
                "updated_at": p.updated_at, "updated_by": p.updated_by,
            })),
            "accounts": rows,
        }))
    }
}
