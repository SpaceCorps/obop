//! Accounts that sign in with an identity from outside, with no password of their own: on the
//! control plane, "Sign in with Google" (`obop-platform`). The browser round trip and the two calls
//! to the provider are in `obop-platform` and `obop-http`; this crate never touches the network, and
//! it is the only one that mints a session.
//!
//! The identity is the provider's stable id of the person (Google's `sub`), never the address: an
//! address can change hands, an id is never reused. The address is only the name of the account
//! that is made at the first sign-in, as it is for a sign-up with a password.
//!
//! Records (outside the module registry, like the other `auth_*` records):
//!
//! - `auth_external`, one record per identity, keyed `<provider>:<subject>`, so the store's own
//!   unique key is the rule "one outside identity, one account": the account (`user`), the provider
//!   and when it was bound. It is written in the same atomic write as the account itself.
//! - `external` on `auth_user`: the key of the identity that made the account. The two name each
//!   other, and only then is the identity a way in: an account record that was removed by hand
//!   leaves a binding to a name, and whoever makes the next account of that name must not find a
//!   stranger's Google account able to open it.
//! - `passwordless` on `auth_user`: the account was made by an outside sign-in and has no password
//!   anyone knows. Its `password_hash` is that of a random secret that was dropped at once, so no
//!   password matches; the flag says so, the password step refuses such an account by name (with
//!   the answer of a wrong password, counted as one) and `password_ok`, which every step that asks
//!   for the password again goes through, says no.
//!
//! An outside identity is never bound to an account that already exists: an account made with a
//! password, whoever's address it carries, is not taken over by someone who can show an identity
//! with the same address (the provider may be mistaken about the address, and the account may hold
//! what the person who made it put there). The caller says "an account with this address exists".

use crate::mfa::SessionError;
use crate::{Auth, account_name_ok, epoch_of, hex, is_duplicate_error, random_bytes};
use obop_commands::{LoginOutcome, MfaError};
use obop_storage::{ApplyError, Fields, Op};
use serde_json::{Value as J, json};

pub const EXTERNAL_TABLE: &str = "auth_external";
/// The longest provider name and subject kept (the record id is `<provider>:<subject>`).
const MAX_PROVIDER: usize = 32;
const MAX_SUBJECT: usize = 255;

/// Why an account could not be made for an outside identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalError {
    /// An account with this name exists already, or this identity is bound already (made at the
    /// same moment by another request): the person signs in the way the account was made.
    Exists,
    /// The address cannot be the name of an account here (letters, digits and `. _ - @` only).
    Name,
    /// The store refused a call, or the input is not one the store may hold.
    Unavailable(String),
}

/// What an outside identity is bound to.
enum Bound {
    /// Nothing: nobody signed in with it yet.
    No,
    /// An account that is not there any more, or another one that has its name since.
    Gone,
    /// The account it made.
    To(String),
}

fn id_of(provider: &str, subject: &str) -> Result<String, String> {
    let ok = |s: &str, max: usize| {
        !s.is_empty() && s.len() <= max && s.bytes().all(|b| (0x21..=0x7e).contains(&b))
    };
    if !ok(provider, MAX_PROVIDER) || provider.contains(':') || !ok(subject, MAX_SUBJECT) {
        return Err("not an identity this store may hold".into());
    }
    Ok(format!("{provider}:{subject}"))
}

impl Auth {
    fn bound(&self, id: &str) -> Result<Bound, String> {
        let Some(link) = self.backend.get(EXTERNAL_TABLE, id)? else {
            return Ok(Bound::No);
        };
        let Some(user) = link.get("user").and_then(J::as_str) else {
            return Ok(Bound::Gone);
        };
        let made_it = self
            .backend
            .get("auth_user", user)?
            .is_some_and(|u| u.get("external").and_then(J::as_str) == Some(id));
        Ok(if made_it {
            Bound::To(user.to_string())
        } else {
            Bound::Gone
        })
    }

    /// The account an outside identity is bound to, if there is one: the account it made, not
    /// another one that has the name since. A read the store refused is the error, never "no
    /// account": a sign-in that took it for none would make a second account for a person who has
    /// one.
    pub fn external_account(
        &self,
        provider: &str,
        subject: &str,
    ) -> Result<Option<String>, String> {
        Ok(match self.bound(&id_of(provider, subject)?)? {
            Bound::To(user) => Some(user),
            Bound::No | Bound::Gone => None,
        })
    }

    /// Whether an account of this name exists. A refused read is the error.
    pub fn account_exists(&self, name: &str) -> Result<bool, String> {
        Ok(self
            .backend
            .get("auth_user", &name.trim().to_lowercase())?
            .is_some())
    }

    /// The provider name for the signed-in account's confirmation step. Never expose the subject.
    pub fn external_provider(&self, name: &str) -> Result<Option<String>, String> {
        let user = self.backend.get("auth_user", name)?;
        Ok(user
            .as_ref()
            .and_then(|u| u.get("external")?.as_str()?.split_once(':'))
            .map(|(provider, _)| provider.to_owned()))
    }

    /// Whether the account has a password of its own (it does unless an outside sign-in made it).
    pub fn has_password(&self, name: &str) -> Result<bool, String> {
        Ok(!self.account_flag(&name.trim().to_lowercase(), "passwordless")?)
    }

    /// The Argon2id hash of a password somebody chose, with this server's parameters: for the
    /// administrator of an instance that is made for an account with no password of its own. The
    /// rule of a sign-up: at least 12 characters.
    pub fn hash_new_password(&self, password: &str) -> Result<String, String> {
        if password.chars().count() < 12 {
            return Err("password must be at least 12 characters".into());
        }
        self.hash_password(password)
    }

    /// The credential epoch of the account as it is now (see `Epoch`): what a sign-in that has to
    /// wait for the person, as the Google round trip does, carries to [`Auth::sign_in_external`].
    pub fn credential_epoch(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self
            .backend
            .get("auth_user", &name.trim().to_lowercase())?
            .map(J::Object)
            .and_then(|u| epoch_of(&u)))
    }

    /// Make an account for an outside identity and bind the identity to it, both or neither. The
    /// account is named by the address, as a sign-up with a password names it, has no groups and
    /// no password. Refused when an account of that name exists or the identity is bound already
    /// (a binding whose account is gone is no binding: the new one takes its place).
    pub fn create_external_account(
        &self,
        provider: &str,
        subject: &str,
        address: &str,
    ) -> Result<String, ExternalError> {
        let id = id_of(provider, subject).map_err(ExternalError::Unavailable)?;
        let name = address.trim().to_lowercase();
        if !account_name_ok(&name) {
            return Err(ExternalError::Name);
        }
        let replaces = match self.bound(&id).map_err(ExternalError::Unavailable)? {
            Bound::To(_) => return Err(ExternalError::Exists),
            Bound::Gone => true,
            Bound::No => false,
        };
        // A password nobody has: the hash of a random secret that is not kept anywhere.
        let hash = self
            .hash_password(&hex(&random_bytes::<32>()))
            .map_err(ExternalError::Unavailable)?;
        let mut user = Fields::new();
        user.insert("password_hash".into(), J::from(hash));
        user.insert("groups".into(), json!([]));
        user.insert("passwordless".into(), J::Bool(true));
        user.insert("external".into(), J::from(id.as_str()));
        let mut link = Fields::new();
        link.insert("user".into(), J::from(name.as_str()));
        link.insert("provider".into(), J::from(provider));
        link.insert("created_at".into(), J::from(self.now()));
        // Of two requests that make the account at once, the store lets one insert the account, and
        // the other's binding goes with its refusal.
        let bind = if replaces {
            Op::Put {
                model: EXTERNAL_TABLE.into(),
                id,
                fields: link,
            }
        } else {
            Op::Insert {
                model: EXTERNAL_TABLE.into(),
                id,
                fields: link,
            }
        };
        let make = Op::Insert {
            model: "auth_user".into(),
            id: name.clone(),
            fields: user,
        };
        self.backend
            .apply_checked(&[make, bind])
            .map_err(|e| match e {
                ApplyError::Conflict { .. } => ExternalError::Exists,
                ApplyError::Storage(e) if is_duplicate_error(&e) => ExternalError::Exists,
                ApplyError::Storage(e) => ExternalError::Unavailable(e),
            })?;
        Ok(name)
    }

    /// Sign an account in after its outside identity was vouched for: the session, or the demand
    /// for a second factor when the account has one (a sign-in with Google does not skip it; the
    /// account's own second factor is the account's). `epoch` is the credential epoch the account
    /// had when the identity was checked: a change of the credentials since, a disabled or removed
    /// account, or an identity that is not bound to this account any more is no sign-in.
    pub fn sign_in_external(
        &self,
        provider: &str,
        subject: &str,
        name: &str,
        epoch: &Option<String>,
    ) -> Result<LoginOutcome, MfaError> {
        let id = id_of(provider, subject).map_err(MfaError::Invalid)?;
        let u = self.user_record(name).map_err(|e| match e {
            MfaError::NotFound => MfaError::Expired,
            other => other,
        })?;
        if u["disabled"].as_bool() == Some(true) {
            self.event(
                name,
                "login_refused",
                "-",
                "the account was disabled before the sign-in with an outside identity finished",
            );
            return Err(MfaError::Expired);
        }
        if epoch_of(&u) != *epoch {
            self.event(
                name,
                "login_refused",
                "-",
                "the credentials of the account changed before the sign-in with an outside identity finished",
            );
            return Err(MfaError::Expired);
        }
        // The binding as it is now, not as it was when the identity was looked at.
        match self.bound(&id) {
            Ok(Bound::To(user)) if user == name => {}
            Ok(_) => {
                self.event(
                    name,
                    "login_refused",
                    "-",
                    "the outside identity is not bound to the account (any more)",
                );
                return Err(MfaError::Expired);
            }
            Err(e) => return Err(MfaError::Unavailable(e)),
        }
        self.purge_tokens();
        self.after_first_factor(name, epoch).map_err(|e| {
            // A refusal at this point (the account went while the sign-in finished) is answered
            // like any other expired sign-in; only the store's own trouble is a 503.
            if e == SessionError::Refused.message() {
                MfaError::Expired
            } else {
                MfaError::Unavailable(e)
            }
        })
    }
}
