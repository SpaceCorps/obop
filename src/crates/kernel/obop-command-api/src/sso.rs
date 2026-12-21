//! Sign-in with an external identity provider (D91, ratified by OR-38): the port between the HTTP leg
//! (`obop-http`: the browser round trip and the two calls to the provider) and the identity
//! provider of the instance (`obop-auth`: the checks of the id token, the binding of a Microsoft
//! identity to an account, the one-time code and the session). Nothing here touches the network
//! and nothing here mints a session: `obop-auth` is the only crate that does.
//!
//! Microsoft Entra is one tenant, pinned in the configuration. Google (D125, PROPOSED) is a second
//! provider beside it, with a configuration and bindings of its own; its methods carry `google` in
//! their names and do nothing in an identity provider that does not implement them. Either way the
//! id token is verified and dropped; no token of a provider is stored.

use crate::{LoginOutcome, MfaError, Principal};
use std::io::Write;

/// The administrators who keep a sign-in of their own (password and a second factor) while accounts
/// sign in with Microsoft only, when the server says no other number (D91 decision 6).
pub const BREAK_GLASS_MIN: usize = 2;

/// The server setting that replaces [`BREAK_GLASS_MIN`]: a whole number. 0 asks for none, for an
/// instance that signs in with Microsoft only; the way in when Microsoft cannot be reached is then a
/// shell on the server.
pub const BREAK_GLASS_MIN_VAR: &str = "OBOP_SSO_BREAK_GLASS_MIN";

/// The number a value of [`BREAK_GLASS_MIN_VAR`] says. A value that is unset, empty, negative or
/// otherwise no whole number is [`BREAK_GLASS_MIN`]: a mistake in the setting never takes the rule
/// away. A function of its own, so a test can hold the rule without changing the environment of the
/// process.
pub fn break_glass_min_from(value: Option<&str>) -> usize {
    value
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(BREAK_GLASS_MIN)
}

/// [`break_glass_min_from`] of the environment of the process: what the server and the
/// `obop admin` commands both read. A value that is set and is no whole number is named on standard
/// error, once for the process (the value itself is not echoed).
pub fn break_glass_min_from_env() -> usize {
    let value = std::env::var_os(BREAK_GLASS_MIN_VAR).map(|v| v.to_string_lossy().into_owned());
    if value
        .as_deref()
        .map(str::trim)
        .is_some_and(|v| !v.is_empty() && v.parse::<usize>().is_err())
    {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            let _ = writeln!(
                std::io::stderr(),
                "warning: {BREAK_GLASS_MIN_VAR} is not a whole number: {BREAK_GLASS_MIN} is used"
            );
        });
    }
    break_glass_min_from(value.as_deref())
}

/// What a line of [`SsoApi::audit_throttled`] is about. A fixed set: it is part of the key under
/// which a line is counted, so a caller cannot choose it, and it decides which hourly ceiling
/// the line is counted against (`group`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnonLine {
    /// A sign-in was begun: the harmless line of the success path of the start.
    Start,
    /// A callback with a state that is not a flow of this server (unknown, spent or expired):
    /// nobody has signed in for it, and anybody can send it.
    NoFlow,
    // A sign-in went wrong, at its start or after it was begun; each word is what stopped it.
    /// The provider's settings could not be read.
    Settings,
    /// The discovery document could not be used.
    Discovery,
    /// The browser that came back is not the one that left.
    Browser,
    /// The provider ended the sign-in with an error (or the person said no).
    Provider,
    /// The provider's redirect carried no code.
    NoCode,
    /// The provider was switched off meanwhile.
    SwitchedOff,
    /// Too many calls to the provider were in the air.
    Busy,
    /// The token endpoint could not be reached.
    TokenUnreachable,
    /// The token endpoint answered 429 or 5xx.
    TokenUnwell,
    /// The token endpoint refused (an expired client secret shows here).
    TokenRefused,
    /// The key set could not be fetched.
    KeySet,
    /// The key set could not be used.
    KeySetUnusable,
    /// The id token was refused.
    IdToken,
    /// The account side could not finish the sign-in.
    Begin,
}

/// The groups of [`AnonLine`] that have an hourly ceiling each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnonGroup {
    /// The lines of begun sign-ins.
    Start,
    /// The lines of callbacks that carry no flow of this server.
    NoFlow,
    /// The lines of sign-ins that went wrong, at their start or after they were begun.
    Failed,
}

impl AnonGroup {
    pub const ALL: [AnonGroup; 3] = [AnonGroup::Start, AnonGroup::NoFlow, AnonGroup::Failed];

    pub fn word(self) -> &'static str {
        match self {
            AnonGroup::Start => "start",
            AnonGroup::NoFlow => "no_flow",
            AnonGroup::Failed => "failed",
        }
    }
}

impl AnonLine {
    /// Every line, so that a test can forget the counters of all of them.
    pub const ALL: [AnonLine; 16] = [
        AnonLine::Start,
        AnonLine::NoFlow,
        AnonLine::Settings,
        AnonLine::Discovery,
        AnonLine::Browser,
        AnonLine::Provider,
        AnonLine::NoCode,
        AnonLine::SwitchedOff,
        AnonLine::Busy,
        AnonLine::TokenUnreachable,
        AnonLine::TokenUnwell,
        AnonLine::TokenRefused,
        AnonLine::KeySet,
        AnonLine::KeySetUnusable,
        AnonLine::IdToken,
        AnonLine::Begin,
    ];

    /// The ceiling the line is counted against: a begun sign-in, a callback that belongs to no
    /// sign-in of this server, or a sign-in that went wrong after it was begun.
    pub fn group(self) -> AnonGroup {
        match self {
            AnonLine::Start => AnonGroup::Start,
            AnonLine::NoFlow => AnonGroup::NoFlow,
            _ => AnonGroup::Failed,
        }
    }

    /// The word the line is keyed by.
    pub fn word(self) -> &'static str {
        match self {
            AnonLine::Start => "start",
            AnonLine::NoFlow => "no_flow",
            AnonLine::Settings => "settings",
            AnonLine::Discovery => "discovery",
            AnonLine::Browser => "browser",
            AnonLine::Provider => "provider",
            AnonLine::NoCode => "no_code",
            AnonLine::SwitchedOff => "switched_off",
            AnonLine::Busy => "busy",
            AnonLine::TokenUnreachable => "token_unreachable",
            AnonLine::TokenUnwell => "token_unwell",
            AnonLine::TokenRefused => "token_refused",
            AnonLine::KeySet => "key_set",
            AnonLine::KeySetUnusable => "key_set_unusable",
            AnonLine::IdToken => "id_token",
            AnonLine::Begin => "begin",
        }
    }
}

/// The configuration of the one provider, as an administrator sees it. The client secret is never
/// part of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoProvider {
    /// `entra`.
    pub kind: String,
    /// The pinned tenant (a GUID). Never `common`, `organizations` or `consumers`.
    pub tenant: String,
    pub client_id: String,
    /// Whether the sign-in is offered (the button on the sign-in page).
    pub enabled: bool,
    /// Whether a client secret is stored (sealed under `OBOP_SECRET_KEY`).
    pub secret_set: bool,
    pub updated_at: Option<String>,
    pub updated_by: Option<String>,
}

/// What the browser leg needs to talk to the provider. The secret is opened for this one use.
#[derive(Clone)]
pub struct SsoLeg {
    /// `https://login.microsoftonline.com` (a loopback address in tests only).
    pub authority: String,
    pub tenant: String,
    pub client_id: String,
    pub client_secret: String,
}

impl std::fmt::Debug for SsoLeg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SsoLeg")
            .field("authority", &self.authority)
            .field("tenant", &self.tenant)
            .field("client_id", &self.client_id)
            .field("client_secret", &"(sealed)")
            .finish()
    }
}

/// The three addresses of the provider's discovery document that the leg uses, all checked to lie
/// under the pinned tenant of the authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoEndpoints {
    pub authorization: String,
    pub token: String,
    pub jwks: String,
}

/// A verified identity: what an id token that passed every check says. Handed back to
/// `SsoApi::begin` (the back office's one-time code) and to `SsoApi::sign_in_for_flow` (a mobile
/// app's sign-in on the OAuth pages) and nowhere else; it carries no token and no name or address
/// of the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoIdentity {
    pub issuer: String,
    pub tenant: String,
    /// The object id of the person in the directory (the stable identifier; never an e-mail).
    pub oid: String,
    /// The `amr` claim as a list (absent: empty).
    pub amr: Vec<String>,
    pub auth_time: Option<u64>,
    /// What the token says about the person beyond who they are (D106). Read by the verifier
    /// after the signature; used only by an open sign-in (a provider with `auto_create` on) and
    /// never stored, logged or shown otherwise.
    pub profile: SsoProfile,
}

/// The profile claims of a verified id token that an open sign-in reads (D106). With the scope
/// `openid profile` that obop asks for, Microsoft's documentation of v2.0 id tokens names
/// `preferred_username` and `name` as the claims of the `profile` scope, `idp` as the claim that
/// names another identity provider than the issuer (a guest), and `acct` as an optional claim of
/// the app registration (0 a member of the tenant, 1 a guest). General knowledge, not tried
/// against a real tenant. Its `Debug` form names which claims are present, never their values.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct SsoProfile {
    /// `preferred_username`, lower case, when it is text of at most 256 characters without
    /// control characters. The address an open sign-in admits and matches the grant list on.
    pub username: Option<String>,
    /// `name`, when it is text of at most 256 characters; control characters are dropped.
    pub name: Option<String>,
    /// `idp`, when present. A value that is not text is `"?"`, so a rule that refuses a present
    /// `idp` refuses it too.
    pub idp: Option<String>,
    /// `acct`, when present. A value that is not a whole number is `u64::MAX`.
    pub acct: Option<u64>,
}

impl std::fmt::Debug for SsoProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let set = |o: bool| if o { "(present)" } else { "(absent)" };
        f.debug_struct("SsoProfile")
            .field("username", &set(self.username.is_some()))
            .field("name", &set(self.name.is_some()))
            .field("idp", &set(self.idp.is_some()))
            .field("acct", &self.acct)
            .finish()
    }
}

/// A change of the open sign-in settings of the provider (D106); `None` keeps the stored value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SsoOpenChange {
    /// Whether a verified sign-in that nobody is bound to makes an account and binds it.
    pub auto_create: Option<bool>,
    /// The domains whose addresses an open sign-in admits (exact, lower case). Empty: none.
    pub allowed_domains: Option<Vec<String>>,
    /// The groups every account of an open sign-in holds while it is governed by the list.
    pub default_groups: Option<Vec<String>>,
    /// Whether a Microsoft sign-in is enough for an administrator the grant list made.
    pub trust_idp_for_admins: Option<bool>,
}

/// One row of a grant list file (D106): an address and the groups it is granted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoGrantRow {
    /// The line of the file, for messages.
    pub line: usize,
    pub email: String,
    pub groups: Vec<String>,
}

impl SsoIdentity {
    /// Whether the provider says a second factor was used.
    pub fn mfa(&self) -> bool {
        self.amr.iter().any(|m| m == "mfa")
    }
}

/// A Microsoft sign-in that finished for an OAuth flow (the phone sign-in, D91 and the D64
/// amendment): what the OAuth pages need to go on, and nothing the provider sent. It is made and
/// used inside one request; no one-time code stands between the two halves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoFlowSignIn {
    /// The account the identity is bound to.
    pub user: String,
    /// What the sign-in step gives, as the password step does: a session (the pages read who it
    /// is and end it at once), a session limited to enrolment or a password change, or the demand
    /// for an obop second factor.
    pub outcome: LoginOutcome,
    /// The credential epoch of the account that the sign-in compared: the flow is bound to this
    /// value and not to one read later.
    pub epoch: Option<String>,
    /// Whether the provider reported a second factor.
    pub mfa: bool,
    /// The `auth_time` of the id token when it carried a usable one. Kept for the step-up (D91
    /// Decision 3); nothing reads it yet.
    pub auth_time: Option<u64>,
}

/// The configuration of Google sign-in (D125), as an administrator sees it. The client secret is
/// never part of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleSsoProvider {
    pub client_id: String,
    pub enabled: bool,
    /// Whether a client secret is stored (sealed under `OBOP_SECRET_KEY`).
    pub secret_set: bool,
    /// The Google Workspace domains that may sign in (the `hd` claim). Empty: any Google account
    /// that is connected.
    pub allowed_domains: Vec<String>,
    pub updated_at: Option<String>,
    pub updated_by: Option<String>,
}

/// A change of the Google configuration: `None` keeps the stored value (the client id is always
/// given; a first configuration needs a secret and is switched on).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoogleSsoChange {
    pub client_id: String,
    pub client_secret: Option<String>,
    pub enabled: Option<bool>,
    pub allowed_domains: Option<Vec<String>>,
}

impl GoogleSsoChange {
    /// A change that sets the client id and keeps everything else.
    pub fn of(client_id: &str) -> Self {
        Self {
            client_id: client_id.to_string(),
            ..Self::default()
        }
    }
}

/// What the browser leg needs to talk to Google: the settings with the secret opened, and the
/// three addresses (Google's own, or a stand-in on loopback in tests).
#[derive(Debug, Clone)]
pub struct GoogleSsoLeg {
    pub leg: SsoLeg,
    pub endpoints: SsoEndpoints,
}

/// A verified Google identity: what an id token that passed every check says.
#[derive(Clone, PartialEq, Eq)]
pub struct GoogleSsoIdentity {
    /// Google's `sub`: the identity of the account, never reused.
    pub subject: String,
    /// The address, lower case, confirmed by Google.
    pub email: String,
    /// The `hd` claim (the Workspace domain), absent for a personal account.
    pub hosted_domain: Option<String>,
}

impl std::fmt::Debug for GoogleSsoIdentity {
    /// Which claims are present, never their values.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleSsoIdentity")
            .field("hosted_domain", &self.hosted_domain.is_some())
            .finish_non_exhaustive()
    }
}

/// Why a step of the Microsoft sign-in did not go through. The person is told one thing for
/// `Refused` and `UnknownKey`; the security log gets the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SsoError {
    /// Not a valid sign-in: a check of the token failed, nobody is bound, the account is
    /// disabled. The text is for the log, never for the browser.
    Refused(String),
    /// The id token names a key the cached key set does not hold: fetch the key set again (once,
    /// rate limited) and retry before refusing.
    UnknownKey,
    /// Bad input from an administrator (a tenant that is not a GUID, an object id that is not
    /// one, a rule of the break-glass guard).
    Invalid(String),
    /// The store or the key ring could not do it.
    Unavailable(String),
    /// The caller may not do this (not an administrator): answered like an unknown command.
    NotFound,
}

/// The identity provider's side of the sign-in with Microsoft (D91). Implemented by `obop-auth`.
pub trait SsoApi: Send + Sync {
    /// Consume an owner launch from the hosting control plane, when provisioned.
    fn hosted_begin(
        &self,
        _ticket: &str,
        _origin: &str,
        _binder: &str,
    ) -> Result<String, SsoError> {
        Err(SsoError::Refused("no hosted owner".into()))
    }

    /// Whether the sign-in button is offered: a provider is configured and enabled. A store that
    /// does not answer is "no" (nothing is offered on a guess).
    fn offered(&self) -> bool;

    /// The configuration, without the secret; `None` when none is stored.
    fn provider(&self) -> Result<Option<SsoProvider>, SsoError>;

    /// The configuration of an enabled provider with the secret opened, for the one HTTP leg.
    /// `Ok(None)` when none is stored or it is not enabled.
    fn leg(&self) -> Result<Option<SsoLeg>, SsoError>;

    /// Check the discovery document of the pinned tenant: its `issuer` is exactly the issuer of
    /// the tenant and its three endpoints lie under the authority and the tenant.
    fn endpoints(&self, discovery: &[u8]) -> Result<SsoEndpoints, SsoError>;

    /// Verify an id token against the key set (the JSON of the `jwks_uri`) and the `nonce` of the
    /// flow it was asked for. Checks the signature, the algorithm, the issuer, the tenant, the
    /// audience, the nonce and the times; see D91.
    fn verify(&self, id_token: &str, jwks: &[u8], nonce: &str) -> Result<SsoIdentity, SsoError>;

    /// A verified identity asks to sign in: find the account it is bound to and, if that account
    /// may sign in, return a one-time code (single use, 60 seconds, stored hashed) for
    /// `exchange`. Every refusal is `Refused`; the log says which. `binder` is a secret that only
    /// the browser that signed in holds (an HttpOnly cookie): the code is worth nothing to a
    /// browser that does not present it, so a code cannot be carried to another browser in a link
    /// (login CSRF). Only its hash is stored.
    fn begin(&self, identity: &SsoIdentity, binder: &str) -> Result<String, SsoError>;

    /// Spend the one-time code and give the sign-in step its result, as the password step does:
    /// a session, a session limited to enrolment, or the demand for an obop second factor. The
    /// code is spent also when `binder` is not the one it was issued for. The account's name
    /// comes with the outcome, so the page can show who is signed in (also while a second factor
    /// is still asked for).
    fn exchange(&self, code: &str, binder: &str) -> Result<(String, LoginOutcome), MfaError>;

    /// The phone sign-in: a verified identity signs in to an OAuth flow. `begin` and `exchange` in
    /// one call, with the same checks and the same effects (the account, its binding and the
    /// provider as they are now, the credential epoch compared, `last_login_at` stamped, one
    /// `oidc_login` line that says it was the OAuth sign-in pages), and no one-time code written
    /// anywhere. Returns the epoch that was compared.
    fn sign_in_for_flow(&self, identity: &SsoIdentity) -> Result<SsoFlowSignIn, MfaError>;

    /// The demand for an obop second factor again, for a flow whose first factor (a Microsoft
    /// sign-in) was accepted earlier at `epoch` and whose page was reloaded: a fresh `mfa_token`.
    /// Refused (`Expired`) when the account no longer exists, is disabled, its credentials changed
    /// since `epoch`, it is not bound any more, the provider is switched off, cleared or of
    /// another tenant than the binding, or the account has no second factor any more. The four
    /// refusals about the account's state and binding (disabled, credentials changed, not bound,
    /// provider) each write an `oidc_refused` line; a missing account and a missing second factor
    /// write none. A store that cannot answer is `Unavailable`, not a refusal, with one
    /// exception: the read of whether the account has a second factor swallows a refused read and
    /// answers `Expired` (docs/ISSUES.md N22, which is not fixed here). This stops a fresh token
    /// from being minted; a token minted earlier lives its own five minutes (`MFA_TOKEN_SECS`),
    /// as on the web. Never returns a session.
    fn second_step_for_flow(&self, user: &str, epoch: Option<&str>) -> Result<String, MfaError>;

    /// Write a line to the security log (`oidc_*`); never a token, a code or a secret.
    fn audit(&self, user: &str, kind: &str, detail: &str);

    /// A line about a sign-in that has no account to be named under (a begun sign-in, a callback
    /// that belongs to none, a sign-in that went wrong on the way): at most one security event per
    /// `source`, kind and [`AnonLine`] in ten minutes (the text is not part of that, it can be
    /// the caller's), and at most sixty lines an hour for all sources together in each of the
    /// three groups of [`AnonLine::group`], so that a flood of one group does not hide another.
    /// The first line past the ceiling of a group says so, and the first line of its next hour
    /// says how many were not written. `source` is the caller's address as the HTTP layer buckets
    /// it (an IPv6 address by its /64). `detail` must be a fixed text: nothing the caller sent
    /// goes into it, except a word out of a fixed set, or the address of a verified id token that
    /// no account can be named under (Google, D125).
    fn audit_throttled(&self, source: &str, kind: &str, line: AnonLine, detail: &str);

    // ---- administration (an administrator whose session is whole; agents only propose) ----

    /// Store the configuration. The tenant must be a GUID (`common`, `organizations`,
    /// `consumers` and anything else are refused). `client_secret` `None` keeps the stored one,
    /// and `enabled` `None` keeps the stored switch (a first configuration is switched on).
    fn configure(
        &self,
        admin: &Principal,
        tenant: &str,
        client_id: &str,
        client_secret: Option<&str>,
        enabled: Option<bool>,
    ) -> Result<SsoProvider, SsoError>;

    /// Remove the configuration (the bindings stay; nobody can sign in with Microsoft meanwhile).
    /// SSO-only accounts then have no way in except the break-glass administrators' help, so the
    /// log entry says how many there were.
    fn clear(&self, admin: &Principal) -> Result<(), SsoError>;

    /// Bind the object id `oid` (in the pinned tenant) to the existing account `user`. The
    /// account must exist and be enabled, and neither may be bound already. Creates no account,
    /// no person, no grant and no group.
    fn bind(&self, admin: &Principal, user: &str, oid: &str)
    -> Result<serde_json::Value, SsoError>;

    /// Remove the binding of `user`. Refused while the account is SSO-only (turn that off first).
    fn unbind(&self, admin: &Principal, user: &str) -> Result<serde_json::Value, SsoError>;

    /// Make the account SSO-only (it refuses the password and the passkey on its own) or turn
    /// that off. Turning it on needs a binding, and leaves at least [`BREAK_GLASS_MIN`] (the
    /// server's [`BREAK_GLASS_MIN_VAR`]; 0 asks for none) other enabled administrators that are
    /// not SSO-only and hold a working second factor (break-glass).
    fn set_sso_only(
        &self,
        admin: &Principal,
        user: &str,
        on: bool,
    ) -> Result<serde_json::Value, SsoError>;

    /// The accounts with their binding and SSO-only flag, and how many break-glass administrators
    /// the instance has. For administrators.
    fn bindings(&self, admin: &Principal) -> Result<serde_json::Value, SsoError>;

    // ---- the open sign-in and the grant list (D106; an identity provider without them refuses) ----

    /// Change the open sign-in settings of the provider. `known` are the registered groups.
    fn set_open(
        &self,
        _admin: &Principal,
        _change: &SsoOpenChange,
        _known: &[String],
    ) -> Result<serde_json::Value, SsoError> {
        Err(no_open())
    }

    /// The grant list: every entry with the accounts it governs, and the settings.
    fn grants(&self, _admin: &Principal) -> Result<serde_json::Value, SsoError> {
        Err(no_open())
    }

    /// Set the groups of one address (an entry is made or replaced) and apply it at once.
    fn grant_set(
        &self,
        _admin: &Principal,
        _email: &str,
        _groups: &[String],
        _known: &[String],
    ) -> Result<serde_json::Value, SsoError> {
        Err(no_open())
    }

    /// Remove the entry of one address and apply that at once.
    fn grant_remove(
        &self,
        _admin: &Principal,
        _email: &str,
    ) -> Result<serde_json::Value, SsoError> {
        Err(no_open())
    }

    /// Replace the whole list by `rows` (all rows are checked first; one bad row changes
    /// nothing) and apply it at once; `dry_run` only says what would change.
    fn grants_import(
        &self,
        _admin: &Principal,
        _rows: &[SsoGrantRow],
        _known: &[String],
        _dry_run: bool,
    ) -> Result<serde_json::Value, SsoError> {
        Err(no_open())
    }

    /// Apply the list and the default groups to every governed account now.
    fn grants_apply(&self, _admin: &Principal) -> Result<serde_json::Value, SsoError> {
        Err(no_open())
    }

    // ---- Google (D125; an identity provider without it refuses) ----

    /// Whether the Google button is offered: configured and enabled. A store that does not answer
    /// is "no".
    fn google_offered(&self) -> bool {
        false
    }

    /// The Google settings (without the secret);
    /// `None` when none is stored. For administrators.
    fn google_status(&self, _admin: &Principal) -> Result<Option<GoogleSsoProvider>, SsoError> {
        Err(no_google())
    }

    /// Store the Google settings.
    fn google_configure(
        &self,
        _admin: &Principal,
        _change: &GoogleSsoChange,
    ) -> Result<GoogleSsoProvider, SsoError> {
        Err(no_google())
    }

    /// Remove the Google settings (the connections stay).
    fn google_clear(&self, _admin: &Principal) -> Result<(), SsoError> {
        Err(no_google())
    }

    /// Connect the account `user` to the Google account with the address `email`: the first
    /// verified sign-in with that address pins Google's `sub` to the account. Creates no account
    /// and gives no permission.
    fn google_bind(
        &self,
        _admin: &Principal,
        _user: &str,
        _email: &str,
    ) -> Result<serde_json::Value, SsoError> {
        Err(no_google())
    }

    /// Remove the Google connection of `user`.
    fn google_unbind(
        &self,
        _admin: &Principal,
        _user: &str,
    ) -> Result<serde_json::Value, SsoError> {
        Err(no_google())
    }

    /// The settings of an enabled Google sign-in with the secret opened, for the one HTTP leg.
    /// `Ok(None)` when none is stored or it is not enabled.
    fn google_leg(&self) -> Result<Option<GoogleSsoLeg>, SsoError> {
        Ok(None)
    }

    /// Verify a Google id token against the key set and the `nonce` of the flow.
    fn google_verify(
        &self,
        _id_token: &str,
        _jwks: &[u8],
        _nonce: &str,
    ) -> Result<GoogleSsoIdentity, SsoError> {
        Err(no_google())
    }

    /// A verified Google identity asks to sign in: as [`SsoApi::begin`], and the first sign-in of
    /// a connection pins the identity to its account. The one-time code is spent by
    /// [`SsoApi::exchange`]. `source` is the caller's address as for
    /// [`SsoApi::audit_throttled`]: the refusals of an identity that no account waits for are
    /// counted against it.
    fn google_begin(
        &self,
        _identity: &GoogleSsoIdentity,
        _binder: &str,
        _source: &str,
    ) -> Result<String, SsoError> {
        Err(no_google())
    }
}

fn no_open() -> SsoError {
    SsoError::Unavailable("this identity provider has no open sign-in".into())
}

fn no_google() -> SsoError {
    SsoError::Unavailable("this identity provider has no Google sign-in".into())
}
