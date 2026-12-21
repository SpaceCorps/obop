//! Command values, principals and the contracts implemented by identity and payment providers.
//! These types are shared by the dispatcher, query planner and validation code.

pub use obop_masking::{PrincipalKind, RestoreError, Vault};
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    /// A JSON number that is not a 64 bit integer (a float, or an integer too large), kept as
    /// written. No field kind accepts it, so a float never turns into a value by accident; a
    /// decimal is sent as a string (D72).
    Num(String),
    Text(String),
    List(Vec<Value>),
    Map(BTreeMap<String, Value>),
}

impl Value {
    pub fn text(s: &str) -> Self {
        Self::Text(s.into())
    }
    pub fn map<const N: usize>(items: [(&str, Value); N]) -> Self {
        Self::Map(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Rest,
    Mcp,
    Cli,
}

/// The instance administrator group.
pub const ADMIN_GROUP: &str = "platform.admin";

/// A command group that every authenticated principal satisfies.
pub const ANY_GROUP: &str = "*";

/// Explicit agent-token grants, never permission groups or part of default sign-in.
pub const CHAT_READ: &str = "chat:read";
pub const CHAT_CONTINUE: &str = "chat:continue";

/// What follows the account's name in the principal of a person's agent tokens, all of them one
/// principal (`ada/agent`), and in the principal of the assistant inside obop when it works for that
/// person (`ada/assistant`, D110 and D118). Two principals: what is counted, kept or answered per
/// principal (the requests that wait for a person, bulk calls, uploads) is apart for the two.
pub const AGENT_OF: &str = "/agent";
pub const ASSISTANT_OF: &str = "/assistant";

/// The account behind the name of a principal: `ada` for `ada/agent` and for `ada/assistant`, and
/// the name itself for anybody else. The name of an account has no `/`, so nothing else is cut.
/// Everything that asks "whose agent is this" asks here: a place with a rule of its own would take
/// one of the two for a stranger, or for a person.
pub fn account_of(principal: &str) -> &str {
    [AGENT_OF, ASSISTANT_OF]
        .into_iter()
        .find_map(|s| principal.strip_suffix(s))
        .filter(|account| !account.is_empty())
        .unwrap_or(principal)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    pub id: String,
    pub kind: PrincipalKind,
    /// Permission groups of the principal (for an agent: of the user it acts for).
    pub groups: HashSet<String>,
    /// Token scopes. `None` means unrestricted; agents must carry `Some`.
    pub scopes: Option<HashSet<String>>,
    /// A session that signed in without the second factor the instance requires (D53). It may
    /// only reach the two-factor enrolment routes; every command refuses it.
    pub mfa_limited: bool,
    /// The `device` record a mobile app's access token was issued to (the D64 amendment). Set only
    /// for such a token. A principal with a device is the person narrowed to some groups, and the
    /// device commands let it see and end that one device and no other.
    pub device: Option<String>,
    /// Set for a service principal only (D102): what its account allows it per minute, per bulk
    /// call and per upload window. The engines that enforce those limits read it from here.
    pub service: Option<ServiceLimits>,
}

/// The limits of a service account (D102 Decision 6). `0` for the bulk and upload limits means
/// none is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceLimits {
    /// Calls a minute, counted when the key is resolved.
    pub per_minute: u32,
    /// Bulk calls a minute (`bulk_create`, `bulk_upsert` and `bulk_delete`, one count).
    pub bulk_per_minute: u32,
    /// Uploads in ten minutes.
    pub uploads_per_10_minutes: u32,
}

impl Default for ServiceLimits {
    fn default() -> Self {
        Self {
            per_minute: 600,
            bulk_per_minute: 12,
            uploads_per_10_minutes: 40,
        }
    }
}

impl Principal {
    pub fn user(id: &str, groups: &[&str]) -> Self {
        Self {
            id: id.into(),
            kind: PrincipalKind::User,
            groups: set(groups),
            scopes: None,
            mfa_limited: false,
            device: None,
            service: None,
        }
    }

    /// A service account's principal (D102): `id` is `service:<name>`, `groups` are what an
    /// administrator gave the account. It is not a person, has no scopes and is not an agent.
    pub fn service(id: &str, groups: &[&str], limits: ServiceLimits) -> Self {
        Self {
            id: id.into(),
            kind: PrincipalKind::Service,
            groups: set(groups),
            scopes: None,
            mfa_limited: false,
            device: None,
            service: Some(limits),
        }
    }

    pub fn agent(id: &str, on_behalf_groups: &[&str], scopes: &[&str]) -> Self {
        Self {
            id: id.into(),
            kind: PrincipalKind::Agent,
            groups: set(on_behalf_groups),
            scopes: Some(set(scopes)),
            mfa_limited: false,
            device: None,
            service: None,
        }
    }

    /// A person at the keyboard: a user principal that is not narrowed. The access token of a
    /// mobile app is also a user principal (it is the person's own client), but its scopes are
    /// narrowed to the groups the person handed over, and it must never manage the account
    /// itself: no password, no second factor, no passkey, no agent token, no approval.
    pub fn is_person(&self) -> bool {
        self.kind == PrincipalKind::User && self.scopes.is_none()
    }

    /// A CLI chat login requests no groups. Do not let it inherit unrelated commands
    /// that would otherwise be available to any signed-in agent.
    pub fn chat_only(&self) -> bool {
        self.kind == PrincipalKind::Agent
            && self.scopes.as_ref().is_some_and(|s| {
                s.contains(CHAT_READ)
                    && s.iter()
                        .all(|g| matches!(g.as_str(), CHAT_READ | CHAT_CONTINUE))
            })
    }

    /// Only personal agent tokens can carry these grants. Neither a group (including
    /// administrator) nor a narrowed user, the in-app assistant or a service qualifies.
    pub fn delegated_chat(&self, id: &str) -> bool {
        if self.mfa_limited || self.kind != PrincipalKind::Agent || !self.id.ends_with(AGENT_OF) {
            return false;
        }
        let Some(scopes) = &self.scopes else {
            return false;
        };
        scopes.contains(CHAT_READ)
            && match id {
                "ai_session.list" | "ai_session.search" | "ai_session.get" | "ai_message.list"
                | "ai_message.search" | "ai_message.get" => true,
                "ai.send" => scopes.contains(CHAT_CONTINUE),
                _ => false,
            }
    }

    /// Effective permission: the group is held (`platform.admin` holds every group, so modules
    /// installed later need no re-granting) and, if scoped, the scope allows it. An agent's scopes
    /// always list concrete groups, so an admin's agent still gets only what it was scoped to.
    pub fn allows(&self, group: &str) -> bool {
        // A session limited to two-factor enrolment holds nothing (D53), not even `*`.
        if self.mfa_limited {
            return false;
        }
        // `*` means any signed-in principal (settings every user may read).
        if group == ANY_GROUP {
            return true;
        }
        let held = self.groups.contains(group) || self.groups.contains(ADMIN_GROUP);
        held && self.scopes.as_ref().is_none_or(|s| s.contains(group))
    }

    /// Whether the group is held by name (D103, P2), and usable: not through the instance
    /// administrator group, and, if scoped, allowed by the scope. This is what writing a read-only
    /// model asks for: an administrator does not write it by being an administrator, and an
    /// administrator's agent does not either. `*` is not a group anyone holds by name.
    pub fn holds_directly(&self, group: &str) -> bool {
        !self.mfa_limited
            && group != ANY_GROUP
            && self.groups.contains(group)
            && self.scopes.as_ref().is_none_or(|s| s.contains(group))
    }
}

fn set(items: &[&str]) -> HashSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[derive(Debug, PartialEq, Eq)]
pub enum CallError {
    UnknownCommand(String),
    /// The command is not exposed on this surface.
    NotOnSurface(String),
    Forbidden(String),
    /// A masked token in the input could not be restored.
    Restore(RestoreError),
    /// An agent proposed a command that needs human approval; approve `plan_id` to run it.
    ApprovalRequired {
        plan_id: String,
    },
    UnknownPlan(String),
    /// The plan was decided before this call reached it (D97): by whom (none for an expiry),
    /// when (RFC 3339) and how (`approved`, `rejected`, `failed`, `expired`). Given only to a
    /// person who may see the plan; anybody else gets `UnknownPlan`.
    AlreadyDecided {
        state: String,
        by: Option<String>,
        at: Option<String>,
    },
    /// The record is no longer at the version the caller read (D75). `current` is the version it
    /// has now. Nothing was written. Produced by `plan.approve` with a `seen_version` (D97).
    PreconditionFailed {
        current: i64,
    },
    /// The call ran and was refused. The text may start with a code of `errors::TABLE`
    /// (`code: message`); `errors::classify` is the only reader of it.
    Handler(String),
}

/// Identity provider for the network surfaces (D33). Implemented by `obop-auth`.
pub trait Authenticator: Send + Sync {
    /// Resolve a bearer token to a principal; `None` for unknown, expired or revoked tokens.
    fn resolve(&self, token: &str) -> Option<Principal>;
    /// Exchange credentials for a session token. Refuses a user who has two-factor sign-in on:
    /// use `login_step` and `login_mfa` for those.
    fn login(&self, username: &str, password: &str) -> Result<String, String>;
    /// First sign-in step: a session, or the demand for a second factor (D53).
    fn login_step(&self, username: &str, password: &str) -> Result<LoginOutcome, String> {
        self.login(username, password)
            .map(|token| LoginOutcome::Session {
                token,
                mfa_enrolment_required: false,
                password_change_required: false,
            })
    }
    /// [`Authenticator::login_step`] from the client at network address `source` (an IPv6 address
    /// by its /64; empty when the call did not come over a socket). An authenticator that hashes
    /// passwords limits what one address may try; the error then says "too many attempts".
    fn login_step_from(
        &self,
        _source: &str,
        username: &str,
        password: &str,
    ) -> Result<LoginOutcome, String> {
        self.login_step(username, password)
    }
    /// Second sign-in step: a TOTP `code` or a `recovery_code` for the short-lived `mfa_token`.
    fn login_mfa(
        &self,
        _mfa_token: &str,
        _code: Option<&str>,
        _recovery_code: Option<&str>,
    ) -> Result<LoginOutcome, MfaError> {
        Err(MfaError::NotFound)
    }
    /// Two-factor management, for authenticators that support it.
    fn mfa(&self) -> Option<&dyn MfaApi> {
        None
    }
    /// Account administration (D69), for authenticators that support it.
    fn accounts(&self) -> Option<&dyn AccountsApi> {
        None
    }
    /// Service accounts and their keys (D102), for authenticators that support them.
    fn services(&self) -> Option<&dyn ServiceApi> {
        None
    }
    /// Whether `key` is the key of a service account, live or not: a lookup with no effect. The
    /// REST layer asks it for a token that is no person's or agent's, to answer 403 where a
    /// service key is at a door that is not for it and 401 where nothing is known.
    fn is_service_key(&self, _key: &str) -> bool {
        false
    }
    /// Turn a service key into the principal of its account, at a door that says what contract it
    /// serves (D102). `resolve` and `resolve_with_audience` never return a service principal, so
    /// a route that has not asked for one cannot be reached with a key. The default knows no
    /// service key.
    fn resolve_service(
        &self,
        _key: &str,
        _door: ServiceUse<'_>,
    ) -> Result<Principal, ServiceError> {
        Err(ServiceError::Unknown)
    }
    /// Passkeys (WebAuthn, D65), for authenticators that support them.
    fn passkeys(&self) -> Option<&dyn PasskeyApi> {
        None
    }
    /// Sign-in with an external identity provider (Microsoft Entra, D91, ratified by OR-38), for
    /// authenticators that support it.
    fn sso(&self) -> Option<&dyn SsoApi> {
        None
    }
    /// The first administrator of a new instance, made in the browser with a set-up code (D96,
    /// PROPOSED), for authenticators that support it. `None`: the set-up routes do not exist.
    fn setup(&self) -> Option<&dyn SetupApi> {
        None
    }
    /// Resolve a bearer token and say which audience (resource) it was issued for. Tokens from
    /// the OAuth flow (D64) carry one and work only there; every other token has none.
    fn resolve_with_audience(&self, token: &str) -> Option<(Principal, Option<String>)> {
        self.resolve(token).map(|p| (p, None))
    }
    /// What the OAuth authorization server needs from the identity provider (D64).
    fn oauth(&self) -> Option<&dyn OAuthTokens> {
        None
    }
    /// How many people's sign-in sessions are valid now (not revoked, not expired), for the
    /// metrics endpoint (D67); `None` when the authenticator does not keep them.
    fn active_session_count(&self) -> Option<u64> {
        None
    }
    /// A human issues a scoped token for an agent acting on their behalf (D18). Scopes must be
    /// groups the human holds.
    fn issue_agent_token(
        &self,
        owner: &Principal,
        scopes: &[String],
        label: &str,
    ) -> Result<String, String>;
    /// As `issue_agent_token`, from a caller that knows the permission groups the instance has
    /// registered (`Dispatcher::known_groups`): a person who holds the administrator group, and so
    /// every group, may also put a group of `registered` on the token that their account does not
    /// list by name (D69 amendment of 2026-11-14, PROPOSED). The token still lists concrete groups.
    /// An authenticator that does not know the rule answers as `issue_agent_token`.
    fn issue_agent_token_among(
        &self,
        owner: &Principal,
        scopes: &[String],
        label: &str,
        _registered: &[String],
    ) -> Result<String, String> {
        self.issue_agent_token(owner, scopes, label)
    }
    /// The agent tokens `owner` issued that still work, newest first; never a token itself.
    /// `None` when the authenticator keeps no such list.
    fn agent_tokens_of(&self, _owner: &Principal) -> Option<Vec<AgentTokenInfo>> {
        None
    }
    /// End one agent token of `owner` by its id. False when there is no such token of theirs.
    fn revoke_agent_token(&self, _owner: &Principal, _id: &str) -> bool {
        false
    }
}

/// One agent token as its owner sees it in a list: what it is called and may do, never the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTokenInfo {
    /// The id of the stored record (a hash of the token), for `revoke_agent_token`.
    pub id: String,
    pub label: String,
    /// The permission groups the token is narrowed to, sorted.
    pub scopes: Vec<String>,
    /// Unix seconds.
    pub created_at: u64,
    /// Unix seconds; `None` when the token has no end of its own (one made by an account bound to
    /// a Microsoft identity ends after 90 days, N18).
    pub expires_at: Option<u64>,
}

/// The few identity operations the OAuth authorization server (D64) needs. Tokens it issues are
/// the scoped agent tokens of D18 with a short life, an audience and a link to their grant.
pub trait OAuthTokens: Send + Sync {
    /// The person's principal (current groups); `None` when unknown or disabled.
    fn principal_of(&self, user: &str) -> Option<Principal>;
    /// A scoped agent token for `owner` that lives `ttl_secs`, works only for `audience` and
    /// belongs to `grant`. Returns the token (shown once) and its id (for `revoke_token_id`).
    /// Scopes must be groups the owner holds.
    fn issue_oauth_access(
        &self,
        owner: &str,
        scopes: &[String],
        label: &str,
        ttl_secs: u64,
        audience: &str,
        grant: &str,
    ) -> Result<(String, String), String>;
    /// As `issue_oauth_access`, for the access token of a mobile app (the D64 amendment): the
    /// token resolves to the person themselves, with the groups of `scopes` and no more, not to an
    /// agent, and it works only while the `device` record `device` is in force. Scopes must be
    /// groups the owner holds.
    #[allow(clippy::too_many_arguments)]
    fn issue_mobile_access(
        &self,
        _owner: &str,
        _scopes: &[String],
        _label: &str,
        _ttl_secs: u64,
        _audience: &str,
        _grant: &str,
        _device: &str,
    ) -> Result<(String, String), String> {
        Err("this identity provider issues no tokens for mobile apps".into())
    }
    /// The credential epoch of the account `user`: a value that changes whenever a password, a
    /// second factor, a passkey, the groups or the state of the account change in a way that ends
    /// sign-ins (a new password, a reset, a disable, an offboarding, new groups). `Ok(None)` for an
    /// account that never changed or does not exist; a lookup the store refused is an error, never
    /// "unchanged". A sign-in flow and a code are bound to it, so that what was begun before such a
    /// change cannot finish after it.
    fn credential_epoch(&self, _user: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Whether the account `user` signs in with Microsoft only (D91). A policy that restricts
    /// reads this, so a lookup the store refused, an account that does not exist and an identity
    /// provider that cannot say are errors and never "no": a caller that gets an error ends the step
    /// (the consent page is not shown, the decision is not taken, the exchange of the code answers
    /// 503 and gives the code back) and never goes on as for an account that is not Microsoft-only.
    fn is_microsoft_only(&self, _user: &str) -> Result<bool, String> {
        Err(
            "this identity provider cannot say whether an account signs in with Microsoft only"
                .into(),
        )
    }
    /// Revoke a token by the id `issue_oauth_access` returned.
    fn revoke_token_id(&self, id: &str) -> bool;
    /// As `revoke_token_id`, but a call the store refused is an error ("try again"), not `false`
    /// ("there was no such token").
    fn try_revoke_token_id(&self, id: &str) -> Result<bool, String> {
        Ok(self.revoke_token_id(id))
    }
    /// Revoke a session token that was only needed to prove a sign-in.
    fn revoke_session(&self, token: &str) -> bool;
    /// The grant an access token belongs to.
    fn grant_of(&self, token: &str) -> Option<String>;
    /// Append to the security event log (never a token, a code or a secret).
    fn audit(&self, user: &str, kind: &str, actor: &str, detail: &str);
}

/// What the first (or second) sign-in step produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginOutcome {
    Session {
        token: String,
        /// The session is limited to two-factor enrolment because the instance requires it.
        mfa_enrolment_required: bool,
        /// The session is limited to changing the password because an administrator reset it.
        password_change_required: bool,
    },
    MfaRequired {
        mfa_token: String,
    },
}

/// Why a two-factor call failed; the HTTP layer maps each to a status code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MfaError {
    /// Bad input or wrong state (already enrolled, nothing pending): 400.
    Invalid(String),
    /// A wrong code: 401 `invalid_code`.
    Denied(String),
    /// A wrong password: 401 `invalid_password`.
    BadPassword,
    /// The `mfa_token` is unknown, spent or older than five minutes: 401 `mfa_expired`.
    Expired,
    /// Too many attempts: 429.
    Locked(String),
    /// The caller may not do this (not an admin): 404, like an unknown command.
    NotFound,
    /// The server cannot do it (no `OBOP_SECRET_KEY`): 503.
    Unavailable(String),
}

/// Two-factor management of the signed-in human (D53). `session` is the bearer token of the
/// caller's session, so a limited session can be lifted once enrolment is confirmed.
pub trait MfaApi: Send + Sync {
    fn status(&self, p: &Principal) -> Result<serde_json::Value, MfaError>;
    /// Start enrolment: a fresh secret (base32 and `otpauth://`), nothing active yet.
    fn begin(&self, p: &Principal) -> Result<serde_json::Value, MfaError>;
    /// A valid code activates the pending secret and returns the recovery codes, once.
    fn confirm(
        &self,
        p: &Principal,
        session: &str,
        code: &str,
    ) -> Result<serde_json::Value, MfaError>;
    /// Needs the password and a current code or a recovery code. Signs out every session of the
    /// person (a stolen session must not outlive the second factor).
    fn disable(
        &self,
        p: &Principal,
        password: &str,
        code: Option<&str>,
        recovery_code: Option<&str>,
    ) -> Result<(), MfaError>;
    /// As `disable`, keeping the session the call came from signed in.
    fn disable_in_session(
        &self,
        p: &Principal,
        _session: &str,
        password: &str,
        code: Option<&str>,
        recovery_code: Option<&str>,
    ) -> Result<(), MfaError> {
        self.disable(p, password, code, recovery_code)
    }
    fn regenerate_recovery(
        &self,
        p: &Principal,
        password: &str,
        code: Option<&str>,
        recovery_code: Option<&str>,
    ) -> Result<serde_json::Value, MfaError>;
    /// `platform.admin` removes another user's second factor; never one's own.
    fn admin_reset(&self, admin: &Principal, target: &str) -> Result<(), MfaError>;

    // ---- sessions, password and accounts (B7) -------------------------------------------

    /// The person's own sessions: when they started, when they end, which one this is. Nothing
    /// in the answer can be used as a credential.
    fn sessions(&self, _p: &Principal, _session: &str) -> Result<serde_json::Value, MfaError> {
        Err(MfaError::NotFound)
    }
    /// Sign the person out: every session, or every one but the calling session. Returns how
    /// many ended. Agent tokens issued by the person are separate credentials and stay.
    fn revoke_sessions(
        &self,
        _p: &Principal,
        _session: &str,
        _keep_current: bool,
    ) -> Result<usize, MfaError> {
        Err(MfaError::NotFound)
    }
    /// Change one's own password: needs the current password and, when two-factor is on, a
    /// code or recovery code. Ends the person's other sessions.
    fn change_password(
        &self,
        _p: &Principal,
        _session: &str,
        _current: &str,
        _new: &str,
        _code: Option<&str>,
        _recovery_code: Option<&str>,
    ) -> Result<(), MfaError> {
        Err(MfaError::NotFound)
    }
    /// `platform.admin` lists the accounts (never a hash or a secret).
    fn users(&self, _admin: &Principal) -> Result<serde_json::Value, MfaError> {
        Err(MfaError::NotFound)
    }
    /// `platform.admin` disables or enables another account. Disabling ends its sessions and
    /// blocks its tokens; it is refused for oneself and for the last enabled administrator.
    fn set_user_disabled(
        &self,
        _admin: &Principal,
        _target: &str,
        _disabled: bool,
    ) -> Result<(), MfaError> {
        Err(MfaError::NotFound)
    }
    /// `platform.admin` sets a temporary password for another account: its sessions end and the
    /// person must choose a new password at the next sign-in.
    fn reset_user_password(
        &self,
        _admin: &Principal,
        _target: &str,
        _temporary: &str,
    ) -> Result<(), MfaError> {
        Err(MfaError::NotFound)
    }
}

/// Where a WebAuthn ceremony takes place, as the server sees it (D65). The HTTP layer derives it
/// from the public URL (or, without one, the request) so the origin and the relying party id can
/// never come from the browser's own claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebauthnCtx {
    /// The relying party id: the host of the origin, no port.
    pub rp_id: String,
    /// The origin the browser must report in `clientDataJSON` (scheme, host, port).
    pub origin: String,
    /// Shown by the authenticator next to the account.
    pub rp_name: String,
    /// The client address, for rate limits.
    pub ip: String,
}

/// What a person proves again before a passkey is added, renamed or removed: the password, and
/// when a second factor is on, a code, a recovery code or a passkey proof given beforehand
/// (`PasskeyApi::proof`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Reauth<'a> {
    pub password: &'a str,
    pub code: Option<&'a str>,
    pub recovery_code: Option<&'a str>,
}

/// Passkey management and sign-in (WebAuthn, D65). Credentials are JSON as the browser's
/// `PublicKeyCredential` gives them, with every binary field base64url encoded.
pub trait PasskeyApi: Send + Sync {
    /// The person's passkeys (names, dates, flags; never anything usable as a credential).
    fn list(&self, p: &Principal, ctx: &WebauthnCtx) -> Result<serde_json::Value, MfaError>;
    /// Start adding a passkey: needs the password again (and a second factor when one is on).
    /// Returns `publicKey` creation options and consumes nothing but the re-authentication.
    fn register_options(
        &self,
        p: &Principal,
        ctx: &WebauthnCtx,
        reauth: &Reauth<'_>,
    ) -> Result<serde_json::Value, MfaError>;
    /// Finish adding it. The first second factor of a person also returns recovery codes, once.
    fn register_finish(
        &self,
        p: &Principal,
        session: &str,
        ctx: &WebauthnCtx,
        name: &str,
        credential: &serde_json::Value,
    ) -> Result<serde_json::Value, MfaError>;
    fn rename(
        &self,
        p: &Principal,
        id: &str,
        name: &str,
        reauth: &Reauth<'_>,
    ) -> Result<(), MfaError>;
    /// Remove one; refused when it is the last second factor and the policy requires one.
    /// Every other session of the person ends.
    fn remove(
        &self,
        p: &Principal,
        session: &str,
        id: &str,
        reauth: &Reauth<'_>,
    ) -> Result<(), MfaError>;
    /// Allow or forbid signing in with a passkey alone (user verification required).
    fn set_passwordless(
        &self,
        p: &Principal,
        on: bool,
        reauth: &Reauth<'_>,
    ) -> Result<(), MfaError>;
    /// `publicKey` request options for proving possession of a passkey inside a session.
    fn proof_options(
        &self,
        p: &Principal,
        ctx: &WebauthnCtx,
    ) -> Result<serde_json::Value, MfaError>;
    /// Verify that assertion; for the next 60 seconds one re-authentication of that person
    /// accepts it in place of a code.
    fn proof(
        &self,
        p: &Principal,
        ctx: &WebauthnCtx,
        credential: &serde_json::Value,
    ) -> Result<(), MfaError>;
    /// Request options for signing in: for the second step when `mfa_token` is given, else
    /// usernameless (discoverable credentials).
    fn passkey_login_options(
        &self,
        ctx: &WebauthnCtx,
        mfa_token: Option<&str>,
    ) -> Result<serde_json::Value, MfaError>;
    /// Request options for signing in with a passkey alone after the person typed a name
    /// (username-first, E7c): the passkeys of that name that may sign in, or stand-in ids that are
    /// the same on every ask when there are none, so the answer does not say whether the name
    /// exists. For keys that do not keep the name themselves (some hardware keys).
    fn passkey_login_options_for(
        &self,
        _ctx: &WebauthnCtx,
        _username: &str,
    ) -> Result<serde_json::Value, MfaError> {
        Err(MfaError::Invalid("not offered here".into()))
    }
    /// Verify the assertion: the second step with `mfa_token`, else passwordless sign-in.
    fn passkey_login(
        &self,
        ctx: &WebauthnCtx,
        mfa_token: Option<&str>,
        credential: &serde_json::Value,
    ) -> Result<LoginOutcome, MfaError>;
    /// [`PasskeyApi::passkey_login`], with, for a sign-in by passkey alone, who it was for and the
    /// credential epoch the check of the assertion compared: the baseline an OAuth flow keeps, so
    /// that a change of credentials that commits after the check is seen by the later compares
    /// (docs/ISSUES.md L19). `None` for the second step, whose epoch the first step read.
    #[allow(clippy::type_complexity)]
    fn passkey_login_seen(
        &self,
        ctx: &WebauthnCtx,
        mfa_token: Option<&str>,
        credential: &serde_json::Value,
    ) -> Result<(LoginOutcome, Option<(String, Option<String>)>), MfaError> {
        self.passkey_login(ctx, mfa_token, credential)
            .map(|out| (out, None))
    }
    /// The second-step methods a pending sign-in offers: `totp` and `passkey`.
    fn methods(&self, mfa_token: &str) -> Vec<&'static str>;
}

/// Surface naming adapters. Each surface maps to the same command id.
pub mod names {
    /// `POST /api/party/get` -> `party.get`
    pub fn from_rest(method: &str, path: &str) -> Option<String> {
        let rest = path.strip_prefix("/api/")?;
        let (model, cmd) = rest.split_once('/')?;
        (method == "POST" && !cmd.contains('/')).then(|| format!("{model}.{cmd}"))
    }
    /// MCP tool `party__get` -> `party.get` (double underscore: ids may contain single ones)
    pub fn from_mcp(tool: &str) -> Option<String> {
        tool.split_once("__").map(|(m, c)| format!("{m}.{c}"))
    }
    /// CLI `party get` -> `party.get`
    pub fn from_cli(words: &[&str]) -> Option<String> {
        match words {
            [m, c] => Some(format!("{m}.{c}")),
            _ => None,
        }
    }
    pub fn to_mcp(id: &str) -> String {
        id.replacen('.', "__", 1)
    }
}

pub mod accounts;
pub mod audit;
pub mod csv;
pub mod devices;
pub mod document;
pub mod json;
pub mod pay;
pub mod public;
pub use public::{PublicRead, PublicReceipt, PublicSpec, PublicSubmit};
pub mod service;
pub mod setup;
pub mod shapes;
pub mod sso;
pub use accounts::{AccountsApi, NewUser};
pub use pay::{FakeView, HookReply, PaymentHooks, PaymentPort, PaymentView, StartPayment, Started};
pub use service::{NewKey, ServiceApi, ServiceError, ServiceUse};
pub use setup::{SetupApi, SetupError, SetupRequest, SetupStatus};
pub use sso::{
    AnonGroup, AnonLine, BREAK_GLASS_MIN, BREAK_GLASS_MIN_VAR, GoogleSsoChange, GoogleSsoIdentity,
    GoogleSsoLeg, GoogleSsoProvider, SsoApi, SsoEndpoints, SsoError, SsoFlowSignIn, SsoGrantRow,
    SsoIdentity, SsoLeg, SsoOpenChange, SsoProfile, SsoProvider, break_glass_min_from,
    break_glass_min_from_env,
};
#[cfg(test)]
mod document_tests;
#[cfg(test)]
mod sso_anon_tests;

/// Who is calling, as far as the engine needs to know: for row-level access and for the group
/// checks of effects. Built from the principal by the dispatcher, which places it in the input
/// under `_actor*` keys that clients cannot send.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Actor {
    /// The person: for an agent, the user it acts for.
    pub id: String,
    /// The principal holds the instance administrator group (and, for an agent, its scopes allow
    /// it).
    pub admin: bool,
    /// Groups held and usable (scopes applied).
    pub groups: BTreeSet<String>,
    /// The groups held by name and usable, which the instance administrator group does not
    /// widen (`Principal::holds_directly`): what a read-only model asks for (D103, P2).
    pub direct: BTreeSet<String>,
    /// The principal as the audit trail names it (`alice`, `alice/agent`, `alice/assistant`).
    pub caller: String,
    pub agent: bool,
    /// The bulk calls (`bulk_create`, `bulk_upsert` and `bulk_delete`, one shared count) a minute
    /// a service account allows itself (D102); `None` for everybody else, who have the
    /// instance's `OBOP_BULK_PER_MINUTE`. `Some(0)` allows none.
    pub bulk_limit: Option<u64>,
}

const A_ID: &str = "_actor";
const A_ADMIN: &str = "_actor_admin";
const A_GROUPS: &str = "_actor_groups";
const A_DIRECT: &str = "_actor_direct";
/// The person who approved the call and the groups they hold by name (`stamp_approver`).
const A_APPROVER: &str = "_actor_approver";
const A_APPROVER_DIRECT: &str = "_actor_approver_direct";
const A_CALLER: &str = "_actor_caller";
const A_AGENT: &str = "_actor_agent";
const A_BULK_LIMIT: &str = "_actor_bulk_limit";

impl Actor {
    pub fn of(p: &Principal) -> Self {
        Self {
            id: account_of(&p.id).to_string(),
            admin: p.allows(ADMIN_GROUP),
            // The groups `allows` grants: those held, and for a scoped principal the groups of its
            // scopes too, which an administrator holds through `platform.admin` without holding
            // them by name (an administrator's agent scoped to `purchase.user` may run the
            // purchase actions and their effects, as the dispatcher already lets it).
            groups: p
                .groups
                .iter()
                .chain(p.scopes.iter().flatten())
                .filter(|g| p.allows(g))
                .cloned()
                .collect(),
            direct: p
                .groups
                .iter()
                .filter(|g| p.holds_directly(g))
                .cloned()
                .collect(),
            caller: p.id.clone(),
            agent: p.kind == crate::PrincipalKind::Agent,
            bulk_limit: p.service.map(|l| u64::from(l.bulk_per_minute)),
        }
    }

    /// Whether the actor may use `group`. `*` is every signed-in principal.
    pub fn holds(&self, group: &str) -> bool {
        group == ANY_GROUP || self.admin || self.groups.contains(group)
    }

    /// Whether the actor may write the records of `def` with the commands of the model's write
    /// group: for an ordinary model, it holds the group; for a read-only one (D103, P2), it holds
    /// the group by name. Every writer of the engine asks this, not `holds(def.write_group)`.
    pub fn may_write(&self, def: &obop_registry::ModelDef) -> bool {
        if def.ext.read_only {
            self.direct.contains(def.write_group)
        } else {
            self.holds(def.write_group)
        }
    }

    /// The actor a call carries. Without one (a handler called outside the dispatcher) the actor
    /// is nobody: it holds no group and owns nothing.
    pub fn from_input(input: &Value) -> Self {
        let Value::Map(m) = input else {
            return Self::default();
        };
        let text = |k: &str| match m.get(k) {
            Some(Value::Text(t)) => t.clone(),
            _ => String::new(),
        };
        let texts = |k: &str| -> BTreeSet<String> {
            match m.get(k) {
                Some(Value::List(l)) => l
                    .iter()
                    .filter_map(|x| match x {
                        Value::Text(t) => Some(t.clone()),
                        _ => None,
                    })
                    .collect(),
                _ => BTreeSet::new(),
            }
        };
        let mut direct = texts(A_DIRECT);
        // A plan a person approved (`stamp_approver`): a read-only model is written only when the
        // approver holds its write group by name too (D103, P2), so an effect of the approved
        // call is held to both, as the approval of a direct write is.
        if matches!(m.get(A_APPROVER), Some(Value::Text(_))) {
            let approver = texts(A_APPROVER_DIRECT);
            direct.retain(|g| approver.contains(g));
        }
        Self {
            id: text(A_ID),
            admin: m.get(A_ADMIN) == Some(&Value::Bool(true)),
            groups: match m.get(A_GROUPS) {
                Some(Value::List(l)) => l
                    .iter()
                    .filter_map(|x| match x {
                        Value::Text(t) => Some(t.clone()),
                        _ => None,
                    })
                    .collect(),
                _ => BTreeSet::new(),
            },
            direct,
            caller: {
                let c = text(A_CALLER);
                if c.is_empty() { text("_caller") } else { c }
            },
            agent: m.get(A_AGENT) == Some(&Value::Bool(true)),
            bulk_limit: match m.get(A_BULK_LIMIT) {
                Some(Value::Int(n)) => u64::try_from(*n).ok(),
                _ => None,
            },
        }
    }
}

/// Dispatcher support for stamping a handler input after removing client-supplied actor keys.
pub mod input {
    use super::*;
    pub fn stamp(actor: &Actor, m: &mut BTreeMap<String, Value>) {
        m.insert(A_ID.into(), Value::text(&actor.id));
        m.insert(A_ADMIN.into(), Value::Bool(actor.admin));
        m.insert(
            A_GROUPS.into(),
            Value::List(actor.groups.iter().map(|g| Value::text(g)).collect()),
        );
        m.insert(
            A_DIRECT.into(),
            Value::List(actor.direct.iter().map(|g| Value::text(g)).collect()),
        );
        m.insert(A_CALLER.into(), Value::text(&actor.caller));
        m.insert(A_AGENT.into(), Value::Bool(actor.agent));
        if let Some(n) = actor.bulk_limit {
            m.insert(A_BULK_LIMIT.into(), Value::Int(n as i64));
        }
    }

    /// The instant of the call (D88 Decision 7), microseconds since the epoch: what `now()`
    /// reads. Under the actor prefix, which the dispatcher strips from what a client sends, so a
    /// client cannot choose it.
    pub const NOW: &str = "_actor_now";

    /// Stamp the instant of the call, replacing one that is there (a plan keeps the instant of its
    /// proposal until it is approved).
    pub fn stamp_now(m: &mut BTreeMap<String, Value>, micros: i64) {
        m.insert(NOW.into(), Value::Int(micros));
    }

    /// The instant the dispatcher stamped, if it did. A handler called outside the dispatcher
    /// has none and reads the engine clock itself.
    pub fn now_of(input: &Value) -> Option<i64> {
        match input {
            Value::Map(m) => match m.get(NOW) {
                Some(Value::Int(us)) => Some(*us),
                _ => None,
            },
            _ => None,
        }
    }
}
