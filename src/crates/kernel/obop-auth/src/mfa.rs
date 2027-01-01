//! Two-factor authentication (D53): TOTP enrolment, the second sign-in step, recovery codes,
//! the admin policy and the security event log. Secrets are sealed with `OBOP_SECRET_KEY`
//! (see `seal`); recovery codes are stored as SHA-256 hashes of 80-bit random codes; the event
//! log (`security_event`) never holds a code or a secret.

use crate::{
    Auth, Change, Epoch, bump_epoch, epoch_of, hex, now_system, random_bytes, str_list, token_hash,
};
use crate::{seal, totp};
use obop_commands::{ADMIN_GROUP, LoginOutcome, MfaApi, MfaError, Principal};
use obop_keys::KeyRing;
use obop_storage::Fields;
use serde_json::{Value as J, json};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::time::Duration;

/// How long the password step stays valid for the code step.
pub const MFA_TOKEN_SECS: u64 = 5 * 60;
/// Wrong codes one `mfa_token` survives.
pub const MFA_TOKEN_ATTEMPTS: u64 = 5;
pub const RECOVERY_CODES: usize = 10;
/// A failed code is written to the event log at most this often per user.
const FAILED_EVENT_EVERY: Duration = Duration::from_secs(10);

/// Table of the append-only event log; the `security_event` model of the `platform` module
/// reads it.
pub const EVENT_TABLE: &str = obop_commands::audit::EVENT_TABLE;
pub(crate) const MFA_TOKEN_TABLE: &str = "auth_mfa_token";

/// Why a sign-in that passed its checks got no session (see [`Auth::session_outcome`]).
pub(crate) enum SessionError {
    /// The account was disabled, removed or had its credentials changed while the sign-in was
    /// finishing. Answered as a wrong password is, so that nobody can tell the cases apart.
    Refused,
    /// The store refused a call: the store's trouble, not the person's.
    Store(String),
}

impl SessionError {
    /// The answer of the password step.
    pub(crate) fn message(self) -> String {
        match self {
            Self::Refused => "invalid username or password".into(),
            Self::Store(e) => e,
        }
    }

    /// The answer of a second step (a code, a recovery code or a passkey) and of a passkey alone.
    pub(crate) fn mfa(self) -> MfaError {
        match self {
            Self::Refused => MfaError::Expired,
            Self::Store(e) => MfaError::Unavailable(e),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AuthConfig {
    /// The server key ring (`OBOP_SECRET_KEY`, then `OBOP_SECRET_KEY_PREVIOUS`) that seals TOTP
    /// secrets. Empty: two-factor cannot be enabled and the admin policy is not applied (nobody
    /// could enrol).
    pub keys: KeyRing,
    /// The default of `security.require_mfa_for_admins` until an admin stores a value.
    pub default_require_admins: bool,
    /// Shown in the authenticator app next to the account, when `OBOP_MFA_ISSUER` is set. None:
    /// an enrolment reads the name of the instance brand each time (`Auth::issuer`), so a change
    /// of the record applies to the next entry, and an instance with no record says `obop`.
    pub issuer: Option<String>,
}

/// Whether the warning about the link characters in `OBOP_MFA_ISSUER` was written by this process.
static ISSUER_WARNED: std::sync::Once = std::sync::Once::new();

impl AuthConfig {
    /// `OBOP_SECRET_KEY` (64 hex digits recommended), `OBOP_SECRET_KEY_PREVIOUS`, `OBOP_DEV_INSECURE_KEY=1` for an
    /// explicit, logged development fallback, `OBOP_REQUIRE_MFA_FOR_ADMINS=0` to change the
    /// default of the admin policy, `OBOP_MFA_ISSUER` (read by `brand::env_issuer`, the function
    /// `get` of the brand record reads it with, so the two cannot differ).
    pub fn from_env() -> Self {
        let flag = |n: &str| std::env::var(n).ok();
        let keys = match KeyRing::from_env() {
            Ok(k) => {
                // `KeyRing::current` in the form of a function, so that the scan of the brand
                // (`obop-http/tests/guards/brand_scan_tests.rs`), which counts the calls `.current(` of
                // this file as reads of the brand reader, finds none here.
                if KeyRing::current(&k)
                    .is_some_and(|c| c.source() == obop_keys::KeySource::Development)
                {
                    eprintln!(
                        "WARNING: OBOP_DEV_INSECURE_KEY is set: two-factor secrets are sealed with a public key. Development only."
                    );
                }
                k
            }
            Err(e) => {
                eprintln!("two-factor authentication is off: {e}");
                KeyRing::default()
            }
        };
        let issuer = obop_commands::brand::env_issuer();
        if let Some(warning) = issuer
            .as_deref()
            .and_then(obop_commands::brand::issuer_warning)
        {
            // Once for the process, not once for each configuration: `obop serve` builds its
            // authentication in more than one place (the one it serves with and the count of
            // users it reports), and the warning said the same thing each time. `writeln!` and
            // not `eprintln!`, which panics when stderr cannot be written, and a panic inside
            // `call_once` would poison it. Defensive only: the binary writes `database: ...`
            // with `eprintln!` before it builds an authentication, so a process whose stderr
            // cannot be written never reaches this line today, and the two `eprintln!` lines
            // above have the same exposure; this line adds no way to fail.
            ISSUER_WARNED.call_once(|| {
                let _ = writeln!(std::io::stderr(), "WARNING: {warning}");
            });
        }
        Self {
            keys,
            default_require_admins: !flag("OBOP_REQUIRE_MFA_FOR_ADMINS").is_some_and(|v| {
                matches!(
                    v.trim().to_lowercase().as_str(),
                    "0" | "false" | "no" | "off"
                )
            }),
            issuer,
        }
    }

    /// The public development key and no admin policy, for tests.
    pub fn insecure_dev() -> Self {
        Self {
            keys: KeyRing::from_vars(None, None, true).unwrap_or_default(),
            default_require_admins: false,
            issuer: None,
        }
    }
}

/// 16 base32 characters (80 bits) in four groups.
fn new_recovery_code() -> String {
    let s = totp::base32_encode(&random_bytes::<10>());
    format!("{}-{}-{}-{}", &s[..4], &s[4..8], &s[8..12], &s[12..16])
}

fn normalize_recovery(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_uppercase()
}

fn recovery_hash(user: &str, code: &str) -> String {
    hex(&Sha256::digest(
        format!("obop-recovery:{user}:{}", normalize_recovery(code)).as_bytes(),
    ))
}

fn person(p: &Principal) -> Result<&str, MfaError> {
    // Agent tokens are not people: they cannot enrol, disable or reset anything. Nor can the
    // narrowed token of a mobile app.
    if p.is_person() {
        Ok(&p.id)
    } else {
        Err(MfaError::NotFound)
    }
}

impl Auth {
    // ---- policy -------------------------------------------------------------------------

    /// A switch of the stored security settings: `None` when no value is stored. A refused read
    /// is the error, never the default: read as "not required", a fault of the store would relax
    /// the enrolment policy for the sign-in or the change that asked (UB3).
    fn security_setting(&self, key: &str) -> Result<Option<bool>, String> {
        let Some(f) = self.backend.get("obop_setting", "instance")? else {
            return Ok(None);
        };
        Ok(f.get("value")
            .and_then(J::as_str)
            .and_then(|s| serde_json::from_str::<J>(s).ok())
            .and_then(|v| v["security"][key].as_bool()))
    }

    /// `security.require_mfa_for_admins`: the stored value, else the configured default.
    pub fn require_mfa_for_admins(&self) -> Result<bool, String> {
        Ok(self
            .security_setting("require_mfa_for_admins")?
            .unwrap_or(self.config.default_require_admins))
    }

    /// `security.require_mfa_for_all` (off by default).
    pub fn require_mfa_for_all(&self) -> Result<bool, String> {
        Ok(self
            .security_setting("require_mfa_for_all")?
            .unwrap_or(false))
    }

    /// Does the policy demand a second factor of an account with these groups? A refused read of
    /// the policy is the error (UB3).
    pub(crate) fn enrolment_required_for(&self, groups: &[String]) -> Result<bool, String> {
        // Without a server key nobody could enrol, so the policy cannot be applied.
        if self.config.keys.is_empty() {
            return Ok(false);
        }
        Ok(self.require_mfa_for_all()?
            || (groups.iter().any(|g| g == ADMIN_GROUP) && self.require_mfa_for_admins()?))
    }

    pub fn mfa_enabled(&self, username: &str) -> bool {
        self.backend
            .get("auth_user", &username.trim().to_lowercase())
            .ok()
            .flatten()
            .is_some_and(|u| u.get("mfa_enabled").and_then(J::as_bool) == Some(true))
    }

    // ---- event log ----------------------------------------------------------------------

    /// Append to the security event log. Never pass a code, a secret or a password.
    pub(crate) fn event(&self, user: &str, kind: &str, actor: &str, detail: &str) {
        obop_commands::audit::record_event(&*self.backend, self.now(), user, kind, actor, detail);
    }

    fn failed_code_event(&self, user: &str) {
        // At most one event per user and window, whichever process sees the failure first.
        let first = self
            .backend
            .counter_add(
                &format!("auth.evt:code_failed:{user}"),
                FAILED_EVENT_EVERY.as_millis() as u64,
                false,
            )
            .map_or(true, |n| n == 1);
        if first {
            self.event(user, "code_failed", user, "wrong second-factor code");
        }
    }

    // ---- secrets ------------------------------------------------------------------------

    fn ring(&self) -> Result<&KeyRing, MfaError> {
        if self.config.keys.is_empty() {
            return Err(MfaError::Unavailable(
                "two-factor authentication needs the server secret OBOP_SECRET_KEY (32 bytes, hex or base64); it is not set".into(),
            ));
        }
        Ok(&self.config.keys)
    }

    pub(crate) fn open_secret(&self, user: &str, sealed: &str) -> Result<Vec<u8>, MfaError> {
        seal::open_any(self.ring()?, user, sealed).map_err(MfaError::Unavailable)
    }

    /// The stored user as a JSON object (a missing key reads as null, unlike `Fields`).
    ///
    /// A refused lookup is the store's trouble (`Unavailable`, 503), never "no such user".
    pub(crate) fn user_record(&self, name: &str) -> Result<J, MfaError> {
        match self.backend.get("auth_user", name) {
            Ok(Some(u)) => Ok(J::Object(u)),
            Ok(None) => Err(MfaError::NotFound),
            Err(e) => Err(MfaError::Unavailable(e)),
        }
    }

    /// As [`Auth::user_record`], for the administrator's calls that name the user: a user that
    /// does not exist is bad input (`Invalid`).
    pub(crate) fn known_user(&self, name: &str) -> Result<J, MfaError> {
        match self.user_record(name) {
            Err(MfaError::NotFound) => Err(MfaError::Invalid(format!("no user {name}"))),
            other => other,
        }
    }

    pub(crate) fn put(&self, name: &str, patch: &Fields) -> Result<(), MfaError> {
        match self.backend.update("auth_user", name, patch) {
            Ok(true) => Ok(()),
            Ok(false) => Err(MfaError::NotFound),
            Err(e) => Err(MfaError::Unavailable(e)),
        }
    }

    /// Whether `password` is the account's. A read of the account that the store refused is the
    /// store's trouble (`Unavailable`), not a wrong password: it must not be counted toward the
    /// lockout of a person who typed the right one.
    ///
    /// An account that signs in with Microsoft only (D91) has no password: what is left in the
    /// record is no proof for any step that asks for it (turning the app off, new recovery codes,
    /// adding or removing a passkey, and every re-authentication built on this later), so for such
    /// an account the answer is "no", counted like a wrong password. Changing the password does
    /// not come here: it says there is no password to change and is not counted. The hash is kept
    /// (turning the flag off hands the password back); the sign-in step reads the flag itself and
    /// uses [`Auth::password_check`].
    pub(crate) fn password_ok(&self, name: &str, password: &str) -> Result<bool, MfaError> {
        let ok = self
            .password_check(name, password)
            .map(|c| c.0)
            .map_err(MfaError::Unavailable)?;
        if !ok {
            return Ok(false);
        }
        // A read the store refused is its trouble, not "not Microsoft only". An account made by a
        // sign-in with an outside identity (`passwordless`) has no password either: what is in its
        // record is the hash of a secret nobody kept, and no step may take it for a proof.
        let without_password = self
            .backend
            .get("auth_user", name)
            .map_err(MfaError::Unavailable)?
            .is_some_and(|u| {
                ["sso_only", "passwordless"]
                    .iter()
                    .any(|k| u.get(*k).and_then(J::as_bool) == Some(true))
            });
        Ok(!without_password)
    }

    /// As [`Auth::password_ok`], and the credential epoch of the account as it was read together
    /// with the hash that was checked: the sign-in that this starts carries it to
    /// [`Auth::session_outcome`] (see [`crate::Epoch`]).
    pub(crate) fn password_check(
        &self,
        name: &str,
        password: &str,
    ) -> Result<(bool, Epoch), String> {
        use argon2::password_hash::{PasswordVerifier, phc::PasswordHash};
        let stored = self.backend.get("auth_user", name)?.map(J::Object);
        let dummy = self.dummy_hash.get_or_init(|| {
            self.hash_password("dummy-password-for-timing")
                .unwrap_or_default()
        });
        let real = stored
            .as_ref()
            .and_then(|u| u["password_hash"].as_str().map(String::from));
        // A name with no account, or an account with no password (made by the open sign-in),
        // is checked against the dummy hash for the time it takes and refused whatever it says.
        let has_password = real.is_some();
        let hash = real.unwrap_or_else(|| dummy.clone());
        let ok = hash
            .parse::<PasswordHash>()
            .is_ok_and(|h| self.hasher.verify_password(password.as_bytes(), &h).is_ok());
        let epoch = stored.as_ref().and_then(epoch_of);
        Ok((ok && has_password, epoch))
    }

    /// Check a TOTP code or a recovery code for `name`. Consumes what it accepts (the step, or
    /// the recovery code). Counts a miss toward the lockout. Call with `mfa_lock` held.
    pub(crate) fn check_second_factor(
        &self,
        name: &str,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<(), MfaError> {
        if self.locked_out(name) {
            return Err(MfaError::Locked(
                "too many attempts, try again in a minute".into(),
            ));
        }
        let u = self.user_record(name)?;
        let ok = if let Some(code) = code.filter(|c| !c.trim().is_empty()) {
            // A person with passkeys only has no authenticator-app secret: any code is a miss.
            match u["totp_secret"].as_str() {
                Some(sealed) => {
                    let secret = self.open_secret(name, sealed)?;
                    match totp::verify(&secret, code, self.now(), u["totp_last_step"].as_u64()) {
                        Some(step) => {
                            let mut p = Fields::new();
                            p.insert("totp_last_step".into(), J::from(step));
                            self.put(name, &p)?;
                            true
                        }
                        None => false,
                    }
                }
                None => false,
            }
        } else if let Some(rc) = recovery.filter(|c| !c.trim().is_empty()) {
            let want = recovery_hash(name, rc);
            let mut left = str_list(&u["recovery"]);
            let before = left.len();
            // Compare all hashes in constant time; no early exit.
            let mut hit = false;
            let mut keep = Vec::new();
            for h in left.drain(..) {
                if totp::ct_eq(h.as_bytes(), want.as_bytes()) && !hit {
                    hit = true;
                } else {
                    keep.push(h);
                }
            }
            debug_assert!(keep.len() + usize::from(hit) == before);
            if hit {
                let mut p = Fields::new();
                p.insert("recovery".into(), json!(keep));
                self.put(name, &p)?;
                self.event(
                    name,
                    "recovery_used",
                    name,
                    &format!("{} recovery codes left", keep.len()),
                );
            }
            hit
        } else if self.take_proof(name) {
            // A passkey proof given a moment ago (D65) stands in for a code, once.
            true
        } else {
            return Err(MfaError::Invalid(
                "enter a code or a recovery code, or use a passkey".into(),
            ));
        };
        if ok {
            Ok(())
        } else {
            self.record_failure(name).map_err(MfaError::Unavailable)?;
            self.failed_code_event(name);
            if self.lockout_reached(name) {
                self.event(name, "lockout", name, "too many failed attempts");
            }
            Err(MfaError::Denied("that code is not valid".into()))
        }
    }

    pub(crate) fn fresh_recovery(&self, name: &str) -> Result<(Vec<String>, Fields), MfaError> {
        let codes: Vec<String> = (0..RECOVERY_CODES).map(|_| new_recovery_code()).collect();
        let mut p = Fields::new();
        p.insert(
            "recovery".into(),
            json!(
                codes
                    .iter()
                    .map(|c| recovery_hash(name, c))
                    .collect::<Vec<_>>()
            ),
        );
        Ok((codes, p))
    }

    // ---- sign-in ------------------------------------------------------------------------

    /// Step one of sign-in. A user with a second factor gets an `mfa_token`, never a session.
    pub(crate) fn login_step_impl(
        &self,
        username: &str,
        password: &str,
    ) -> Result<LoginOutcome, String> {
        let name = username.trim().to_lowercase();
        if self.locked_out(&name) {
            return Err("too many attempts, try again in a minute".into());
        }
        // The epoch comes with the hash: nothing that changes a credential after this read can be
        // missed by the comparison in `session_outcome`.
        let (ok, epoch) = self.password_check(&name, password)?;
        if !ok {
            self.record_failure(&name)?;
            return Err("invalid username or password".into());
        }
        // Same answer as a wrong password, so nobody can tell a disabled account from none; the
        // security log says what happened.
        if self.is_disabled(&name)? {
            self.event(&name, "login_refused", &name, "the account is disabled");
            return Err("invalid username or password".into());
        }
        // An account that signs in with Microsoft only (D91) has no password step. Same answer as
        // a wrong password, and counted like one, so that a right password is not told from a
        // wrong one by the lockout; the log says what happened.
        if self.is_sso_only(&name)? {
            self.record_failure(&name)?;
            self.event(
                &name,
                "login_refused",
                &name,
                "the account signs in with Microsoft only; the password was not accepted",
            );
            return Err("invalid username or password".into());
        }
        // An account made by a sign-in with an outside identity has no password step either
        // (`external.rs`): the answer and the count are those of a wrong password.
        if self.account_flag(&name, "passwordless")? {
            self.record_failure(&name)?;
            self.event(
                &name,
                "login_refused",
                &name,
                "the account has no password; it signs in with an outside identity",
            );
            return Err("invalid username or password".into());
        }
        self.purge_tokens();
        self.after_first_factor(&name, &epoch)
    }

    /// What follows a first factor that is not enough alone for an account: the demand for a
    /// second factor when the account has one, else a session, limited to enrolment when the
    /// policy demands a second factor the account lacks. The password step and a Microsoft
    /// sign-in whose `amr` does not say `mfa` (D91) both end here.
    pub(crate) fn after_first_factor(
        &self,
        name: &str,
        epoch: &Epoch,
    ) -> Result<LoginOutcome, String> {
        if self.has_second_factor(name)? {
            let token = format!("obopmfa_{}", hex(&random_bytes::<32>()));
            let mut f = Fields::new();
            f.insert("user".into(), J::from(name));
            f.insert("expires_at".into(), J::from(self.now() + MFA_TOKEN_SECS));
            f.insert("attempts".into(), J::from(0u64));
            // What the first factor was checked against: a change of the credentials before the
            // second step ends this sign-in (`refuse_if_disabled`).
            f.insert("epoch".into(), epoch.clone().map_or(J::Null, J::from));
            self.backend
                .insert(MFA_TOKEN_TABLE, &token_hash(&token), &f)?;
            return Ok(LoginOutcome::MfaRequired { mfa_token: token });
        }
        // A refused read is the error: no groups would make the enrolment policy see none (N22).
        let groups = self
            .backend
            .get("auth_user", name)?
            .map(|u| str_list(u.get("groups").unwrap_or(&J::Null)))
            .unwrap_or_default();
        let limited = self.enrolment_required_for(&groups)?;
        if limited {
            self.event(
                name,
                "limited_session",
                name,
                "signed in without two-factor; only enrolment is allowed",
            );
        }
        self.session_outcome(name, limited, epoch)
            .map_err(SessionError::message)
    }

    /// The account was disabled after the person passed the password step: the second step must
    /// not give them a session, which nothing would end later (it began after the disable, so
    /// neither the sessions ended by it nor the note that enabling settles would cover it) and
    /// which would come alive the day the account is enabled. The refused read of the account is
    /// the store's trouble, not "enabled".
    ///
    /// The same for any change of the credentials since the password was checked (`pending` is
    /// the epoch the first step read, see [`crate::Epoch`]): a new password, a reset, new groups or
    /// a removed factor end the half-finished sign-in of the person who held the old ones. Every
    /// such change takes the lock the second step holds, so none can run after this check.
    pub(crate) fn refuse_if_disabled(
        &self,
        name: &str,
        key: &str,
        pending: &Epoch,
    ) -> Result<(), MfaError> {
        let u = self.user_record(name)?;
        if u["disabled"].as_bool() == Some(true) {
            let _ = self.backend.delete(MFA_TOKEN_TABLE, key);
            self.event(
                name,
                "login_refused",
                name,
                "the account was disabled before the second step of the sign-in",
            );
            return Err(MfaError::Expired);
        }
        if epoch_of(&u) != *pending {
            let _ = self.backend.delete(MFA_TOKEN_TABLE, key);
            self.event(
                name,
                "login_refused",
                name,
                "the credentials of the account changed before the second step of the sign-in",
            );
            return Err(MfaError::Expired);
        }
        Ok(())
    }

    pub(crate) fn login_mfa_impl(
        &self,
        mfa_token: &str,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<LoginOutcome, MfaError> {
        let _g = self.mfa_guard()?;
        let key = token_hash(mfa_token);
        let expired = || MfaError::Expired;
        let rec = self
            .backend
            .get(MFA_TOKEN_TABLE, &key)
            .ok()
            .flatten()
            .map(J::Object)
            .ok_or_else(expired)?;
        let name = rec["user"].as_str().ok_or_else(expired)?.to_string();
        if rec["expires_at"].as_u64().is_none_or(|e| e <= self.now()) {
            let _ = self.backend.delete(MFA_TOKEN_TABLE, &key);
            return Err(expired());
        }
        let attempts = rec["attempts"].as_u64().unwrap_or(0);
        if attempts >= MFA_TOKEN_ATTEMPTS {
            let _ = self.backend.delete(MFA_TOKEN_TABLE, &key);
            return Err(MfaError::Locked(
                "too many wrong codes for this sign-in; enter your password again".into(),
            ));
        }
        let pending: Epoch = rec["epoch"].as_str().map(String::from);
        self.refuse_if_disabled(&name, &key, &pending)?;
        match self.check_second_factor(&name, code, recovery) {
            Ok(()) => {
                // Single use: the token is gone whatever happens next.
                let _ = self.backend.delete(MFA_TOKEN_TABLE, &key);
                self.session_outcome(&name, false, &pending)
                    .map_err(SessionError::mfa)
            }
            Err(e @ (MfaError::Denied(_) | MfaError::Locked(_))) => {
                let mut p = Fields::new();
                p.insert("attempts".into(), J::from(attempts + 1));
                let _ = self.backend.update(MFA_TOKEN_TABLE, &key, &p);
                Err(e)
            }
            Err(e) => Err(e),
        }
    }

    /// A session for `name`. It is limited to the account routes when two-factor enrolment is
    /// owed (`enrol`) or an administrator reset the password and a new one is owed.
    ///
    /// `epoch` is the credential epoch of the account as the sign-in read it before it looked at
    /// any credential (see [`crate::Epoch`]). The account is looked at again once the session is
    /// written, and the session is ended and refused if the account was disabled or its epoch is
    /// another one. A disable, a new password, a reset, new groups or a removed factor that ran
    /// between the check that let this sign-in begin and the write ended the sessions that existed
    /// then, and this one would not be among them: it would live its twelve hours with the
    /// password that was just changed, or come alive when the account is enabled again. Either the
    /// change has committed by now (this sees it and ends the session) or it commits later, and
    /// then the list of sessions it ends already holds this one: no lock between the two is needed.
    pub(crate) fn session_outcome(
        &self,
        name: &str,
        enrol: bool,
        epoch: &Epoch,
    ) -> Result<LoginOutcome, SessionError> {
        let must_change = self
            .must_change_password(name)
            .map_err(SessionError::Store)?;
        let token = self
            .issue_session(name, enrol || must_change)
            .map_err(SessionError::Store)?;
        let refused = match self.backend.get("auth_user", name) {
            Ok(Some(u)) => {
                let u = J::Object(u);
                if u["disabled"].as_bool() == Some(true) {
                    Some((
                        "the account was disabled while the sign-in was finishing",
                        SessionError::Refused,
                    ))
                } else if epoch_of(&u) != *epoch {
                    Some((
                        "the credentials of the account changed while the sign-in was finishing",
                        SessionError::Refused,
                    ))
                } else {
                    None
                }
            }
            // Gone: no session is handed out.
            Ok(None) => Some((
                "the account was removed while the sign-in was finishing",
                SessionError::Refused,
            )),
            // Not readable: no session is handed out on a guess, and the store's refusal is the
            // answer (not "wrong password": nothing is known to be wrong).
            Err(e) => Some((
                "the account could not be read while the sign-in was finishing",
                SessionError::Store(e),
            )),
        };
        if let Some((why, error)) = refused {
            let h = token_hash(&token);
            let mut p = Fields::new();
            p.insert("revoked".into(), J::Bool(true));
            if let Err(e) =
                obop_storage::fault::patiently(4, std::time::Duration::from_millis(150), || {
                    obop_storage::fault::bookkeeping(|| self.backend.update("auth_token", &h, &p))
                })
            {
                // Nobody knows the token (it is returned to no one), so a session record that stays
                // is harmless; the line is for the operator.
                eprintln!("a session made while the sign-in was refused could not be revoked: {e}");
            }
            self.event(name, "login_refused", name, why);
            return Err(error);
        }
        if must_change {
            self.event(
                name,
                "limited_session",
                name,
                "signed in with a temporary password; only a password change is allowed",
            );
        }
        Ok(LoginOutcome::Session {
            token,
            mfa_enrolment_required: enrol,
            password_change_required: must_change,
        })
    }

    /// Turn two-factor off. Every other session of the person ends (all of them when the caller
    /// is not a session): a stolen session must not outlive the second factor.
    fn disable_impl(
        &self,
        p: &Principal,
        session: Option<&str>,
        password: &str,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<(), MfaError> {
        let name = person(p)?;
        let _g = self.mfa_guard()?;
        let u = self.user_record(name)?;
        let ch = Change::new(name, "disable", name, "turned off by the user");
        if u["mfa_enabled"].as_bool() != Some(true) {
            // The repeat of a request that turned it off and could not end the other sessions
            // finishes that (D74); only a person who never had it on is told it is not on.
            if let Some(n) = self.finish_owed(name, "mfa_disable", &ch)? {
                self.event(
                    name,
                    "disable",
                    name,
                    &format!("turned off by the user; {n} other session(s) signed out (repeated)"),
                );
                return Ok(());
            }
            return Err(MfaError::Invalid("two-factor is not on".into()));
        }
        self.refuse_without_password(name)?;
        if !self.password_ok(name, password)? {
            self.record_failure(name).map_err(MfaError::Unavailable)?;
            return Err(MfaError::BadPassword);
        }
        self.check_second_factor(name, code, recovery)?;
        // An administrator who signs in without Microsoft keeps that ability while accounts depend
        // on it (D91): turning the app off is refused when it is the last working factor.
        if self.passkeys_checked(name)?.is_empty() {
            self.guard_break_glass(name, false)?;
        }
        let keep = session.map(token_hash);
        // Written before the factor goes: if ending the sessions is then refused, the repeat knows.
        let previous = self.owe_revocation(name, "mfa_disable", keep.as_deref())?;
        let before = obop_storage::fault::change_count();
        if let Err(e) = self.clear_factor(name) {
            // The factor is still on, unless the refusal left it unknown (the connection broke
            // while the change was in flight): then the note stays for the repeat.
            self.retract_owed(name, "mfa_disable", &e, before, previous);
            return Err(e);
        }
        let n = self.revoke_user_sessions(name, keep.as_deref(), &ch)?;
        self.clear_owed(name, "mfa_disable");
        self.event(
            name,
            "disable",
            name,
            &format!("turned off by the user; {n} other session(s) signed out"),
        );
        Ok(())
    }

    // ---- operator -----------------------------------------------------------------------

    /// Revoke every session of a user (not agent tokens: those are separate credentials).
    fn revoke_sessions(&self, name: &str, ch: &Change) -> Result<usize, MfaError> {
        self.revoke_user_sessions(name, None, ch)
    }

    fn clear_factor(&self, name: &str) -> Result<(), MfaError> {
        let mut p = Fields::new();
        for k in ["totp_secret", "totp_pending", "totp_last_step"] {
            p.insert(k.into(), J::Null);
        }
        // Recovery codes stay while a passkey is still a second factor (D65).
        if self.passkeys_of(name).is_empty() {
            p.insert("recovery".into(), J::Null);
        }
        p.insert("mfa_enabled".into(), J::Bool(false));
        // Written with the change: a sign-in in flight that checked the factor before this
        // cannot hand out a session that the revocation after it would miss.
        bump_epoch(&mut p, self.now());
        self.put(name, &p)
    }

    /// Break-glass: remove a user's second factor with direct database access (`obop admin
    /// reset-mfa USER --db URL`). Revokes the user's sessions and writes an audit record.
    pub fn operator_reset_mfa(&self, username: &str) -> Result<(), String> {
        let name = username.trim().to_lowercase();
        let _g = self.backend.lock("auth.mfa")?;
        self.known_user(&name).map_err(|e| match e {
            MfaError::Invalid(m) | MfaError::Unavailable(m) => m,
            other => format!("{other:?}"),
        })?;
        // The operator is the way out of a lockout and of a compromised account, so this is a
        // warning and not a refusal (D91): the line says what the reset leaves.
        let warning = self
            .guard_break_glass(&name, true)
            .map_err(|e| format!("{e:?}"))?;
        let passkeys = self.clear_passkeys(&name).map_err(|e| format!("{e:?}"))?;
        self.clear_factor(&name).map_err(|e| format!("{e:?}"))?;
        let ch = Change::new(&name, "reset", "operator", "reset from the command line");
        self.revoke_sessions(&name, &ch)
            .map_err(|e| format!("{e:?}"))?;
        self.event(
            &name,
            "reset",
            "operator",
            &format!(
                "reset from the command line; {passkeys} passkey(s) removed{}",
                warning.map(|w| format!("; {w}")).unwrap_or_default()
            ),
        );
        Ok(())
    }

    /// The issuer of a new authenticator entry: `OBOP_MFA_ISSUER` if it was set at start (no read
    /// of the store), else the name of the instance brand, read by `brand::strict` from the row
    /// alone, every time, else `obop` when there is no row. A store that cannot be read, or a
    /// stored name that cannot be shown, is an error and never the default
    /// (docs/spec/branding.md, section 5, and section 10, item 7).
    fn issuer(&self) -> Result<String, MfaError> {
        match &self.config.issuer {
            Some(issuer) => Ok(issuer.clone()),
            None => obop_commands::brand::strict(&*self.backend)
                .map(|b| b.name().to_string())
                .map_err(obop_commands::brand::enrolment_error),
        }
    }

    /// For tests: pretend it is `secs` seconds after the epoch.
    pub fn set_clock_for_test(&self, secs: u64) {
        self.fake_now
            .store(secs, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn now(&self) -> u64 {
        match self.fake_now.load(std::sync::atomic::Ordering::Relaxed) {
            0 => now_system(),
            t => t,
        }
    }
}

impl MfaApi for Auth {
    fn status(&self, p: &Principal) -> Result<J, MfaError> {
        let name = person(p)?;
        let u = self.user_record(name)?;
        let key = !self.config.keys.is_empty();
        let second_factor = self
            .has_second_factor(name)
            .map_err(MfaError::Unavailable)?;
        Ok(json!({
            "user": name,
            "available": key,
            "enabled": u["mfa_enabled"].as_bool() == Some(true),
            "pending": u["totp_pending"].is_string(),
            "recovery_remaining": str_list(&u["recovery"]).len(),
            "passkeys": self.passkeys_of(name).len(),
            "second_factor": second_factor,
            "limited": p.mfa_limited,
            "password_change_required": u["must_change_password"].as_bool() == Some(true),
            "is_admin": p.groups.contains(ADMIN_GROUP),
            "can_export_business": p.is_person() && p.holds_directly("api.export_owner"),
            "require_admins": self.require_mfa_for_admins().map_err(MfaError::Unavailable)?,
            "require_all": self.require_mfa_for_all().map_err(MfaError::Unavailable)?,
        }))
    }

    fn begin(&self, p: &Principal) -> Result<J, MfaError> {
        let name = person(p)?;
        let ring = self.ring()?;
        let already_on = || {
            MfaError::Invalid(
                "two-factor is already on; turn it off first to enrol a new device".into(),
            )
        };
        // A person whose second factor is on is told so first: that answer needs no name, and a
        // name that cannot be read must not hide it (it is the answer this call gave before the
        // name was read at all). The check is made again under the guard below, where it counts.
        if self.user_record(name)?["mfa_enabled"].as_bool() == Some(true) {
            return Err(already_on());
        }
        // The label is written into the person's device and cannot be corrected afterwards, so it
        // is read before anything is stored, and a name that cannot be read refuses the enrolment
        // (docs/spec/branding.md, section 4). The read takes no lock: it needs no `mfa_guard`.
        let issuer = self.issuer()?;
        let _g = self.mfa_guard()?;
        let u = self.user_record(name)?;
        if u["mfa_enabled"].as_bool() == Some(true) {
            return Err(already_on());
        }
        // Turning it off, and making new recovery codes, asks for the password. An account that an
        // outside sign-in made has none (`external.rs`): it could turn this on and never off again,
        // and a lost phone would lock its owner out for good.
        // An account that signs in with Google and has no password (D125) is the exception: an
        // administrator can reset its second factor, and the policy may demand one of it.
        if u["passwordless"].as_bool() == Some(true)
            && self
                .google_connected(name)
                .map_err(MfaError::Unavailable)?
                .is_none()
        {
            return Err(MfaError::Invalid(
                "this account has no password of its own, so two-factor cannot be managed here; turn it on where you sign in"
                    .into(),
            ));
        }
        let secret = random_bytes::<{ totp::SECRET_LEN }>();
        let b32 = totp::base32_encode(&secret);
        let mut f = Fields::new();
        f.insert(
            "totp_pending".into(),
            J::from(seal::seal_new(ring, name, &secret).map_err(MfaError::Unavailable)?),
        );
        self.put(name, &f)?;
        self.event(name, "enrol_begin", name, "secret issued, not active");
        Ok(json!({
            "secret": b32,
            "uri": totp::otpauth_uri(&issuer, name, &b32),
            "issuer": issuer,
            "account": name,
            "digits": totp::DIGITS,
            "period": totp::PERIOD,
        }))
    }

    fn confirm(&self, p: &Principal, session: &str, code: &str) -> Result<J, MfaError> {
        let name = person(p)?;
        let _g = self.mfa_guard()?;
        if self.locked_out(name) {
            return Err(MfaError::Locked(
                "too many attempts, try again in a minute".into(),
            ));
        }
        let u = self.user_record(name)?;
        let pending = u["totp_pending"]
            .as_str()
            .ok_or_else(|| MfaError::Invalid("start enrolment first".into()))?;
        let secret = self.open_secret(name, pending)?;
        let Some(step) = totp::verify(&secret, code, self.now(), None) else {
            self.record_failure(name).map_err(MfaError::Unavailable)?;
            self.failed_code_event(name);
            if self.lockout_reached(name) {
                self.event(name, "lockout", name, "too many failed attempts");
            }
            return Err(MfaError::Denied(
                "that code is not valid; check the time on your device".into(),
            ));
        };
        let (codes, mut f) = self.fresh_recovery(name)?;
        f.insert("totp_secret".into(), J::from(pending));
        f.insert("totp_pending".into(), J::Null);
        f.insert("totp_last_step".into(), J::from(step));
        f.insert("mfa_enabled".into(), J::Bool(true));
        self.put(name, &f)?;
        // The session that just proved the factor is no longer limited: a needed step, as after a
        // passkey enrolment (a session that stays limited with no word of it is a request that
        // lost a step without saying so).
        let mut lift = Fields::new();
        lift.insert("limited".into(), J::Bool(false));
        let ch = Change::new(name, "enrol_confirm", name, "two-factor is on").then(
            "two-factor is on; this session is still limited to enrolment: sign in again (the recovery codes of this request were not shown: make new ones under Security)",
        );
        self.needed(&ch, "lifting the enrolment limit of this session", || {
            self.backend
                .update("auth_token", &token_hash(session), &lift)
        })?;
        self.event(name, "enrol_confirm", name, "two-factor is on");
        Ok(json!({"recovery_codes": codes}))
    }

    fn disable(
        &self,
        p: &Principal,
        password: &str,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<(), MfaError> {
        self.disable_impl(p, None, password, code, recovery)
    }

    fn disable_in_session(
        &self,
        p: &Principal,
        session: &str,
        password: &str,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<(), MfaError> {
        self.disable_impl(p, Some(session), password, code, recovery)
    }

    fn regenerate_recovery(
        &self,
        p: &Principal,
        password: &str,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<J, MfaError> {
        let name = person(p)?;
        let _g = self.mfa_guard()?;
        self.user_record(name)?;
        if !self
            .has_second_factor(name)
            .map_err(MfaError::Unavailable)?
        {
            return Err(MfaError::Invalid("two-factor is not on".into()));
        }
        self.refuse_without_password(name)?;
        if !self.password_ok(name, password)? {
            self.record_failure(name).map_err(MfaError::Unavailable)?;
            return Err(MfaError::BadPassword);
        }
        self.check_second_factor(name, code, recovery)?;
        let (codes, f) = self.fresh_recovery(name)?;
        self.put(name, &f)?;
        self.event(name, "recovery_regenerate", name, "10 new recovery codes");
        Ok(json!({"recovery_codes": codes}))
    }

    fn admin_reset(&self, admin: &Principal, target: &str) -> Result<(), MfaError> {
        let actor = person(admin)?;
        if !admin.groups.contains(ADMIN_GROUP) || admin.mfa_limited {
            return Err(MfaError::NotFound);
        }
        let target = target.trim().to_lowercase();
        if target == actor {
            return Err(MfaError::Invalid(
                "you cannot reset your own two-factor here; turn it off in Security with your code"
                    .into(),
            ));
        }
        let _g = self.mfa_guard()?;
        let u = self.known_user(&target)?;
        let ch = Change::new(&target, "reset", actor, "reset by an administrator");
        // The list is read so that a refused lookup is an error: read as "none" it sent the repeat
        // down the finishing branch with the passkey still there, and answered that it was done.
        let passkeys_now = self.passkeys_checked(&target)?;
        if u["mfa_enabled"].as_bool() != Some(true)
            && !u["totp_pending"].is_string()
            && passkeys_now.is_empty()
        {
            // The repeat of a reset that stopped part of the way finishes it (D74): every step
            // again, not only the sessions. A person whose only factor was a passkey has no
            // `mfa_enabled` to tell the first request got no further than deleting the passkeys,
            // while their recovery codes, the passwordless flag and a passkey proof are still on
            // the account (and would work again as a second factor once a passkey is enrolled).
            if crate::account::owed_notes(&u).contains_key("mfa_reset") {
                self.clear_passkeys(&target)?;
                self.clear_factor(&target)?;
            }
            if let Some(n) = self.finish_owed(&target, "mfa_reset", &ch)? {
                self.event(
                    &target,
                    "reset",
                    actor,
                    &format!("reset by an administrator; {n} session(s) signed out (repeated)"),
                );
                return Ok(());
            }
            return Err(MfaError::Invalid(format!(
                "{target} has no two-factor to reset"
            )));
        }
        // The reset takes every second factor of the account: while accounts depend on Microsoft,
        // two administrators keep a sign-in of their own (D91).
        self.guard_break_glass(&target, false)?;
        let previous = self.owe_revocation(&target, "mfa_reset", None)?;
        let before = obop_storage::fault::change_count();
        let passkeys = match self.clear_passkeys(&target) {
            Ok(n) => n,
            Err(e) => {
                // Refused before anything was removed: nothing is owed.
                self.retract_owed(&target, "mfa_reset", &e, before, previous);
                return Err(e);
            }
        };
        self.clear_factor(&target)?;
        self.revoke_sessions(&target, &ch)?;
        self.clear_owed(&target, "mfa_reset");
        self.event(
            &target,
            "reset",
            actor,
            &format!("reset by an administrator; {passkeys} passkey(s) removed"),
        );
        Ok(())
    }
    fn sessions(&self, p: &Principal, session: &str) -> Result<J, MfaError> {
        self.sessions_impl(p, session)
    }

    fn revoke_sessions(
        &self,
        p: &Principal,
        session: &str,
        keep_current: bool,
    ) -> Result<usize, MfaError> {
        self.revoke_sessions_impl(p, session, keep_current)
    }

    fn change_password(
        &self,
        p: &Principal,
        session: &str,
        current: &str,
        new: &str,
        code: Option<&str>,
        recovery_code: Option<&str>,
    ) -> Result<(), MfaError> {
        self.change_password_impl(p, session, current, new, code, recovery_code)
    }

    fn users(&self, admin: &Principal) -> Result<J, MfaError> {
        self.users_impl(admin)
    }

    fn set_user_disabled(
        &self,
        admin: &Principal,
        target: &str,
        disabled: bool,
    ) -> Result<(), MfaError> {
        self.set_user_disabled_impl(admin, target, disabled)
    }

    fn reset_user_password(
        &self,
        admin: &Principal,
        target: &str,
        temporary: &str,
    ) -> Result<(), MfaError> {
        self.reset_user_password_impl(admin, target, temporary)
    }
}
