//! The authorization endpoint: validating a request, and the browser flow that follows it
//! (sign in, a second factor when the account has one, consent). A flow is one short-lived
//! record in the shared storage, found by a random id and bound to the browser that started it by
//! a second random value held in a cookie (only its hash is stored). Every step after the first
//! must present both and the CSRF token of the flow, so a page on another site can neither
//! continue nor complete somebody's consent.

use crate::client::{Class, Client};
use crate::redirect::RedirectForm;
use crate::util::{clean_text, ct_eq, rand_hex, sha_hex};
use crate::{OAuth, OAuthError, api_resource, mcp_resource, redirect};
use obop_commands::brand::Shown;
use obop_commands::devices::never_for_mobile;
use obop_commands::{LoginOutcome, MfaError, SsoFlowSignIn};
use serde_json::{Value as J, json};
use std::sync::Arc;

/// The parameters of `GET /oauth/authorize`.
#[derive(Debug, Default, Clone)]
pub struct AuthorizeParams {
    pub response_type: Option<String>,
    pub client_id: Option<String>,
    pub redirect_uri: Option<String>,
    pub scope: Option<String>,
    pub state: Option<String>,
    pub code_challenge: Option<String>,
    pub code_challenge_method: Option<String>,
    pub resources: Vec<String>,
    pub lang: Option<String>,
}

/// A request that passed every check.
#[derive(Debug, Clone)]
pub struct Validated {
    pub client: Client,
    pub redirect_uri: String,
    pub state: Option<String>,
    pub challenge: String,
    pub resource: String,
    pub hint: Vec<String>,
}

/// Why an authorization request was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthzError {
    /// The client or the redirect URI cannot be trusted: say so on a page, never redirect.
    Page { key: &'static str },
    /// Everything up to the redirect URI is fine: send the error there (RFC 6749 4.1.2.1).
    Redirect {
        redirect_uri: String,
        state: Option<String>,
        error: &'static str,
        description: &'static str,
    },
}

pub fn is_challenge(s: &str) -> bool {
    s.len() == 43
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn is_verifier(s: &str) -> bool {
    (43..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// A group that runs the instance or an area of it. It is not ticked at first on the consent page
/// of an MCP client. (A mobile app has its own, stricter rule: `obop_commands::devices::
/// never_for_mobile`, and nothing is ticked at first unless the app named it.)
pub(crate) fn is_admin_like(g: &str) -> bool {
    g.starts_with("platform.") || g.ends_with(".admin")
}

/// The groups the consent page offers a mobile app: those the client declared when it registered,
/// that the person holds, and that a phone may ever have. The decision checks the same rule again.
pub(crate) fn mobile_offer(declared: &[String], held: &[String]) -> Vec<String> {
    let mut offered: Vec<String> = held
        .iter()
        .filter(|g| declared.contains(g) && !never_for_mobile(g))
        .cloned()
        .collect();
    offered.sort();
    offered.dedup();
    offered
}

/// What the page needs to show a step.
#[derive(Debug, Clone)]
pub struct FlowCtx {
    pub id: String,
    pub csrf: String,
    pub lang: String,
    pub client_name: String,
    pub redirect_origin: String,
    pub redirect_host: String,
    /// Whether the result goes to an app by its scheme, to a program on this computer, or to a web
    /// address (only an MCP client has that): the page says which.
    pub redirect_form: RedirectForm,
    pub user: Option<String>,
    /// What kind of application asks (a mobile app is told so, and is offered no administrative
    /// group).
    pub class: Class,
    /// The groups the signed-in person holds: the most they can hand over.
    pub groups: Vec<String>,
    /// The ones to tick at first.
    pub preselected: Vec<String>,
    /// Whether the sign-in page offers "Sign in with Microsoft". The OAuth crate cannot see the
    /// provider (it has no HTTP client and no connectors runtime), so `obop-http` sets this after
    /// `view`: the connectors runtime exists and the provider is configured and enabled. For a
    /// mobile app's flow and an MCP client's alike (N5).
    pub microsoft: bool,
    /// The longest the person may hand over for, in days: the cap of a Microsoft-only account
    /// once somebody is signed in on the flow (a phone's or an MCP client's), else the general
    /// maximum.
    pub max_days: u32,
    /// The instance brand every page of this request shows: the one the handler read at the start
    /// of the request (docs/spec/branding.md, section 4), so that the name and the logo of a page
    /// come from one read. This crate has no reader, so `view` takes the brand as an argument and
    /// puts it here: a handler cannot get a page context without handing it one. The field is
    /// private to this crate, so no other crate can build a `FlowCtx` with a default brand in it.
    pub(crate) brand: Arc<Shown>,
}

/// Why a step of the flow was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowError {
    /// Unknown, expired or finished: start again from the app.
    Gone,
    /// The browser binding or the CSRF token did not match.
    Forbidden,
    /// Too many attempts; seconds to wait.
    Busy(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginOut {
    /// Signed in: show the consent step.
    Consent,
    /// A second factor is needed; the token goes into the next form.
    Mfa(String),
    /// The code was wrong: ask again with the same token.
    MfaRetry(String),
    /// Refused, for this reason (a key of the page catalogue).
    Failed(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecideOut {
    /// Send the browser here.
    Redirect(String),
    /// Show the consent step again with this message.
    Retry(&'static str),
}

/// What the Microsoft round trip hands to the flow of a mobile app (the phone sign-in).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicrosoftOutcome {
    /// A verified identity signed in (`SsoApi::sign_in_for_flow`).
    SignedIn(SsoFlowSignIn),
    /// The round trip ended without one, for one of the fixed words of the redirect
    /// (`cancelled`, `unavailable`, `busy`, `failed`, and also `enrol` and `pwchange`, the two
    /// that the callback derives from the session). Anything else is read as `failed`.
    Failed(String),
}

/// The words a failed Microsoft step may leave in the flow, and the page text for each. A closed
/// set: a word that is not here is `failed`, so nothing the provider or a caller sent is ever
/// shown, stored or looked up.
pub const MICROSOFT_WORDS: [(&str, &str); 6] = [
    ("cancelled", "err.ms_cancelled"),
    ("unavailable", "err.ms_unavailable"),
    ("busy", "err.ms_busy"),
    ("failed", "err.ms_failed"),
    // The sign-in itself worked and the instance still limits the session; the same two texts the
    // password step gives.
    ("enrol", "err.enrol"),
    ("pwchange", "err.pwchange"),
];

fn microsoft_word(word: &str) -> &'static str {
    MICROSOFT_WORDS
        .iter()
        .find(|(w, _)| *w == word)
        .map_or("failed", |(w, _)| w)
}

/// The page-catalogue key of the text for a word of the Microsoft step (`err.ms_failed` for a
/// word that is not in the closed set).
pub fn microsoft_key(word: &str) -> &'static str {
    MICROSOFT_WORDS
        .iter()
        .find(|(w, _)| *w == word)
        .map_or("err.ms_failed", |(_, k)| k)
}

/// The word for a page key that `resolve_outcome` gave (`err.enrol`, `err.pwchange`; anything
/// else is `failed`).
fn word_of_key(key: &str) -> &'static str {
    match key {
        "err.enrol" => "enrol",
        "err.pwchange" => "pwchange",
        _ => "failed",
    }
}

/// What a sign-in outcome comes to once the session it carried is read and ended.
enum Resolved {
    /// The second step is asked; the token is for the page (or dropped).
    Mfa(String),
    /// The person (the account's id) is signed in.
    Person(String),
    /// Refused, for this reason (a key of the page catalogue).
    Failed(&'static str),
}

/// What a Microsoft outcome is written as.
enum Placed {
    Person(String),
    Pending,
    Word(&'static str),
}

/// What the callback has of a sign-in that reached the account side: who it is for and the
/// credential epoch that sign-in compared.
struct Signed {
    user: String,
    epoch: Option<String>,
}

pub const EXPIRY_DAYS: [u32; 4] = [1, 7, 30, 90];
pub const DEFAULT_DAYS: u32 = 30;
/// The longest any grant lasts, in days.
pub const MAX_DAYS: u32 = 90;
/// The longest a phone grant of an account that signs in with Microsoft only lasts (a relayed
/// choice of the owner, ratified with D91 by OR-38, item 7).
pub const MICROSOFT_ONLY_MAX_DAYS: u32 = 30;

/// How long a phone grant may last for an account that does, or does not, sign in with Microsoft
/// only. The one place the number is decided: the consent page lists up to it, the decision refuses
/// above it and the exchange of the code clamps to it (a code record is the flow's word about the
/// account, and the account may have changed since).
pub fn max_days(microsoft_only: bool) -> u32 {
    if microsoft_only {
        MICROSOFT_ONLY_MAX_DAYS
    } else {
        MAX_DAYS
    }
}
const MAX_LOGIN_ATTEMPTS: u64 = 8;

fn flow_key(id: &str) -> String {
    format!("oauth:flow:{id}")
}

impl OAuth {
    /// Check an authorization request against the registered client, the PKCE rules and this
    /// instance's resource identifier.
    pub fn validate_authorize(
        &self,
        base: &str,
        p: &AuthorizeParams,
    ) -> Result<Validated, AuthzError> {
        self.validate_authorize_from(base, p, None)
    }

    /// As `validate_authorize`, for a request from the client address `ip`: a metadata document
    /// the request makes the server read is counted against that address too (E7i).
    pub fn validate_authorize_from(
        &self,
        base: &str,
        p: &AuthorizeParams,
        ip: Option<&str>,
    ) -> Result<Validated, AuthzError> {
        let page = |key| AuthzError::Page { key };
        let client = p
            .client_id
            .as_deref()
            .and_then(|id| self.client_from(id, ip))
            .ok_or(page("err.client"))?;
        let matches = |u: &str| match client.class {
            // A client registered before the operator listed the hosts is held to the list too.
            Class::Mcp => {
                redirect::matches(&client.redirect_uris, u) && self.cfg.mcp_redirect_allowed(u)
            }
            Class::Mobile => redirect::matches_mobile(&client.redirect_uris, u),
        };
        let redirect_uri = match p.redirect_uri.as_deref() {
            Some(u) if matches(u) => u.to_string(),
            Some(_) => return Err(page("err.redirect")),
            None if client.redirect_uris.len() == 1 && matches(&client.redirect_uris[0]) => {
                client.redirect_uris[0].clone()
            }
            None => return Err(page("err.redirect")),
        };
        let state = p
            .state
            .as_deref()
            .map(|s| s.chars().take(512).collect::<String>());
        let fail = |error: &'static str, description: &'static str| AuthzError::Redirect {
            redirect_uri: redirect_uri.clone(),
            state: state.clone(),
            error,
            description,
        };
        if p.response_type.as_deref() != Some("code") {
            return Err(fail(
                "unsupported_response_type",
                "only response_type=code is supported",
            ));
        }
        let challenge = match p.code_challenge.as_deref() {
            Some(c) if is_challenge(c) => c.to_string(),
            _ => {
                return Err(fail(
                    "invalid_request",
                    "code_challenge is required (PKCE with S256)",
                ));
            }
        };
        if p.code_challenge_method.as_deref() != Some("S256") {
            return Err(fail(
                "invalid_request",
                "code_challenge_method must be S256",
            ));
        }
        let (resource, wrong_resource) = match client.class {
            Class::Mcp => (
                mcp_resource(base),
                "resource must be the /mcp endpoint of this instance",
            ),
            Class::Mobile => (
                api_resource(base),
                "resource must be the /api endpoint of this instance",
            ),
        };
        let ok_resource = |r: &str| r.trim_end_matches('/') == resource;
        if p.resources.iter().any(|r| !ok_resource(r)) {
            return Err(fail("invalid_target", wrong_resource));
        }
        let hint: Vec<String> = p
            .scope
            .as_deref()
            .unwrap_or("")
            .split_whitespace()
            .take(64)
            .map(|s| s.chars().take(100).collect())
            .collect();
        // A mobile client may ask only for what it declared when it registered.
        if client.class.is_mobile() && hint.iter().any(|g| !client.scope.contains(g)) {
            return Err(fail(
                "invalid_scope",
                "scope names a group the app did not declare when it registered",
            ));
        }
        Ok(Validated {
            client,
            redirect_uri,
            state,
            challenge,
            resource,
            hint,
        })
    }

    /// The redirect that carries a refusal back to the application.
    pub fn error_redirect(
        &self,
        base: &str,
        redirect_uri: &str,
        state: Option<&str>,
        error: &str,
        description: &str,
    ) -> String {
        let mut params = vec![("error", error), ("error_description", description)];
        if let Some(s) = state {
            params.push(("state", s));
        }
        params.push(("iss", base));
        redirect::with_params(redirect_uri, &params)
    }

    /// Start the browser flow for a valid request. Returns the flow id and the secret that goes
    /// into the cookie.
    pub fn begin(
        &self,
        v: &Validated,
        ip: &str,
        lang: &str,
    ) -> Result<(String, String), OAuthError> {
        self.housekeeping();
        self.limit(
            &format!("oauth:rl:authz:{}", &sha_hex(ip)[..24]),
            self.cfg.authorize_per_ip,
            600_000,
        )?;
        let id = rand_hex::<16>();
        let binder = rand_hex::<32>();
        let rec = json!({
            "client_id": v.client.id,
            "client_name": v.client.name,
            "class": v.client.class.as_str(),
            "redirect_uri": v.redirect_uri,
            "state": v.state,
            "challenge": v.challenge,
            "resource": v.resource,
            "hint": v.hint,
            // What a mobile client declared at registration, copied so the page and the decision
            // read the same list for the whole flow.
            "declared": v.client.scope,
            "csrf": rand_hex::<16>(),
            "binder": sha_hex(&binder),
            "user": J::Null,
            "attempts": 0,
            "lang": lang,
        });
        self.flow_put(&id, &rec)
            .map_err(|_| OAuthError::storage_busy())?;
        Ok((id, binder))
    }

    fn flow_put(&self, id: &str, rec: &J) -> Result<(), String> {
        self.backend.kv_put(
            &flow_key(id),
            &rec.to_string(),
            Some(self.cfg.flow_ttl_secs * 1000),
        )
    }

    /// The flow `id` for the browser holding `binder`; with `csrf`, also that token. The stored
    /// row is read first: a row that is gone (expired, finished, ended by too many tries) is
    /// `Gone` (410) whatever the browser holds, and only a row that is there is compared with the
    /// binder, so a browser whose cookie has ended (ten minutes after the authorization request,
    /// never renewed) gets `Forbidden` (403) while a later write of the pages, failed or
    /// successful, keeps the row alive, and `Gone` once the row has ended too. The Microsoft step
    /// never renews the row after `begin` (the callback's compare-and-set keeps the expiry; the
    /// tap and the return address write nothing), so on that path the row ends with the cookie.
    fn load(&self, id: &str, binder: &str, csrf: Option<&str>) -> Result<J, FlowError> {
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(FlowError::Gone);
        }
        let raw = self
            .backend
            .kv_get(&flow_key(id))
            .ok()
            .flatten()
            .ok_or(FlowError::Gone)?;
        let rec: J = serde_json::from_str(&raw).map_err(|_| FlowError::Gone)?;
        if !ct_eq(&sha_hex(binder), rec["binder"].as_str().unwrap_or("-")) {
            return Err(FlowError::Forbidden);
        }
        if let Some(c) = csrf
            && !ct_eq(c, rec["csrf"].as_str().unwrap_or("-"))
        {
            return Err(FlowError::Forbidden);
        }
        Ok(rec)
    }

    fn ctx(&self, id: &str, rec: &J, brand: &Arc<Shown>) -> FlowCtx {
        let user = rec["user"].as_str().map(String::from);
        let class = Class::of_record(rec);
        let mut groups: Vec<String> = user
            .as_deref()
            .and_then(|u| self.tokens().principal_of(u))
            .map(|p| p.groups.into_iter().collect())
            .unwrap_or_default();
        groups.sort();
        let strings = |k: &str| -> Vec<String> {
            rec[k]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        let hint = strings("hint");
        // A phone is lost: a mobile app is offered only the groups it declared, that the person
        // holds and that a phone may ever have, and none is ticked unless the app asked for it.
        let (groups, preselected) = if class.is_mobile() {
            let offered = mobile_offer(&strings("declared"), &groups);
            let ticked = offered
                .iter()
                .filter(|g| hint.contains(g))
                .cloned()
                .collect();
            (offered, ticked)
        } else {
            let requested: Vec<String> = groups
                .iter()
                .filter(|g| hint.contains(g))
                .cloned()
                .collect();
            let ticked = if requested.is_empty() {
                groups
                    .iter()
                    .filter(|g| !is_admin_like(g))
                    .cloned()
                    .collect()
            } else {
                requested
            };
            (groups, ticked)
        };
        let uri = rec["redirect_uri"].as_str().unwrap_or("");
        FlowCtx {
            id: id.to_string(),
            csrf: rec["csrf"].as_str().unwrap_or("").to_string(),
            lang: rec["lang"].as_str().unwrap_or("en").to_string(),
            client_name: rec["client_name"].as_str().unwrap_or("").to_string(),
            redirect_origin: redirect::origin(uri),
            redirect_host: redirect::display_host(uri),
            redirect_form: redirect::form_of(uri),
            user,
            class,
            groups,
            preselected,
            microsoft: false,
            max_days: MAX_DAYS,
            brand: brand.clone(),
        }
    }

    /// The flow as the page shows it (no CSRF check: this is a read), with the brand that the
    /// handler read at the start of its request. In a non-test build there is no form of `view`
    /// without a brand, so a page of a request cannot be made from a context that forgot to take it.
    pub fn view(&self, id: &str, binder: &str, brand: &Arc<Shown>) -> Result<FlowCtx, FlowError> {
        let rec = self.load(id, binder, None)?;
        let mut ctx = self.ctx(id, &rec, brand);
        if let Some(user) = ctx.user.as_deref() {
            ctx.max_days = self.grant_cap(user)?;
        }
        Ok(ctx)
    }

    /// [`OAuth::view`] for an instance with no brand set, for the tests of the flow itself that look
    /// at who is signed in and the like. Compiled for this crate's tests only: a handler has no way
    /// to a page context without handing over the brand it read.
    #[cfg(test)]
    pub(crate) fn view_plain(&self, id: &str, binder: &str) -> Result<FlowCtx, FlowError> {
        self.view(id, binder, &Arc::new(Shown::not_set(None)))
    }

    /// The longest a grant of `user` may last (a phone's or an MCP client's). A refused read is not "no cap": the page is
    /// not shown, and the decision is not taken, on a guess about the kind of account.
    fn grant_cap(&self, user: &str) -> Result<u32, FlowError> {
        self.tokens()
            .is_microsoft_only(user)
            .map(max_days)
            .map_err(|_| FlowError::Gone)
    }

    fn count_attempt(&self, id: &str, rec: &mut J) -> Result<(), FlowError> {
        let n = rec["attempts"].as_u64().unwrap_or(0) + 1;
        if n >= MAX_LOGIN_ATTEMPTS {
            let _ = self.backend.kv_delete(&flow_key(id));
            return Err(FlowError::Gone);
        }
        rec["attempts"] = J::from(n);
        Ok(())
    }

    /// First sign-in step. The session the sign-in creates is revoked at once: all the flow needs
    /// is to know who the person is.
    pub fn login(
        &self,
        id: &str,
        binder: &str,
        csrf: &str,
        ip: &str,
        username: &str,
        password: &str,
    ) -> Result<LoginOut, FlowError> {
        let mut rec = self.load(id, binder, Some(csrf))?;
        self.limit(
            &format!("oauth:rl:login:{}", &sha_hex(ip)[..24]),
            self.cfg.login_per_ip,
            600_000,
        )
        .map_err(|e| FlowError::Busy(e.retry_after.unwrap_or(60)))?;
        // A mobile sign-in by password is bound to the credential epoch of the account read
        // before the credential is looked at (the order the sessions of K10 use): a change that
        // lands after this read, a new password, a second factor or passkey removed, a reset, a
        // disable, is seen by the decision and by the code exchange, and what was begun before it
        // cannot finish after it. (A sign-in by passkey alone has no such read; see `after_login`.)
        // A refused read ends the step: it is a 503, never "unchanged".
        if Class::of_record(&rec).is_mobile() {
            let name = username.trim().to_lowercase();
            let epoch = self
                .tokens()
                .credential_epoch(&name)
                .map_err(|_| FlowError::Gone)?;
            rec["pre_user"] = J::from(name);
            rec["pre_epoch"] = epoch.map_or(J::Null, J::from);
        }
        // Counted and gated by the client's address, as the other sign-in routes are.
        match self.auth.login_step_from(ip, username, password) {
            Ok(out) => self.after_login(id, &mut rec, out),
            // A refused read of the account is no wrong password: no attempt is spent, and the
            // page says to try again (D74, N22).
            Err(e) if obop_storage::fault::Fault::is_transient(&e) => Err(FlowError::Busy(5)),
            Err(e) => {
                self.count_attempt(id, &mut rec)?;
                let _ = self.flow_put(id, &rec);
                Ok(LoginOut::Failed(if e.contains("too many") {
                    "err.locked"
                } else {
                    "err.login"
                }))
            }
        }
    }

    /// Second sign-in step: a code from the authenticator app, or a recovery code.
    pub fn login_mfa(
        &self,
        id: &str,
        binder: &str,
        csrf: &str,
        ip: &str,
        mfa_token: &str,
        code: &str,
    ) -> Result<LoginOut, FlowError> {
        let mut rec = self.load(id, binder, Some(csrf))?;
        self.limit(
            &format!("oauth:rl:login:{}", &sha_hex(ip)[..24]),
            self.cfg.login_per_ip,
            600_000,
        )
        .map_err(|e| FlowError::Busy(e.retry_after.unwrap_or(60)))?;
        let code = code.trim();
        let digits = code.chars().filter(char::is_ascii_digit).count();
        let (totp, recovery) = if code.len() == 6 && digits == 6 {
            (Some(code), None)
        } else {
            (None, Some(code))
        };
        match self.auth.login_mfa(mfa_token, totp, recovery) {
            Ok(out) => self.after_login(id, &mut rec, out),
            Err(obop_commands::MfaError::Denied(_)) => {
                self.count_attempt(id, &mut rec)?;
                let _ = self.flow_put(id, &rec);
                Ok(LoginOut::MfaRetry(mfa_token.to_string()))
            }
            Err(_) => {
                self.count_attempt(id, &mut rec)?;
                let _ = self.flow_put(id, &rec);
                Ok(LoginOut::Failed("err.code_expired"))
            }
        }
    }

    /// Options for a passkey sign-in on the page: the second step of `mfa_token`, or usernameless.
    pub fn passkey_options(
        &self,
        ctx: &obop_commands::WebauthnCtx,
        id: &str,
        binder: &str,
        csrf: &str,
        mfa_token: Option<&str>,
    ) -> Result<J, FlowError> {
        self.passkey_options_for(ctx, id, binder, csrf, mfa_token, None)
    }

    /// As `passkey_options`; with a `username` typed on the page and no `mfa_token`, the options
    /// of that name (username-first, E7c: its keys, or the same stand-in ids for any name that
    /// has none, so the answer does not say whether the name exists).
    pub fn passkey_options_for(
        &self,
        ctx: &obop_commands::WebauthnCtx,
        id: &str,
        binder: &str,
        csrf: &str,
        mfa_token: Option<&str>,
        username: Option<&str>,
    ) -> Result<J, FlowError> {
        let _ = self.load(id, binder, Some(csrf))?;
        let api = self.auth.passkeys().ok_or(FlowError::Forbidden)?;
        let name = username.map(str::trim).filter(|n| !n.is_empty());
        match (mfa_token, name) {
            (None, Some(name)) => api.passkey_login_options_for(ctx, name),
            _ => api.passkey_login_options(ctx, mfa_token),
        }
        .map_err(|e| match e {
            obop_commands::MfaError::Locked(_) => FlowError::Busy(60),
            _ => FlowError::Forbidden,
        })
    }

    /// The browser's answer to a passkey request: signs in without a password, or completes the
    /// second step of `mfa_token`.
    pub fn login_passkey(
        &self,
        ctx: &obop_commands::WebauthnCtx,
        id: &str,
        binder: &str,
        csrf: &str,
        mfa_token: Option<&str>,
        credential: &J,
    ) -> Result<LoginOut, FlowError> {
        let mut rec = self.load(id, binder, Some(csrf))?;
        self.limit(
            &format!("oauth:rl:login:{}", &sha_hex(&ctx.ip)[..24]),
            self.cfg.login_per_ip,
            600_000,
        )
        .map_err(|e| FlowError::Busy(e.retry_after.unwrap_or(60)))?;
        let api = self.auth.passkeys().ok_or(FlowError::Forbidden)?;
        match api.passkey_login_seen(ctx, mfa_token, credential) {
            Ok((out, seen)) => {
                // A sign-in by passkey alone: the epoch its check compared is the baseline (L19),
                // never one read after it.
                if let Some((user, epoch)) = seen {
                    rec["pre_user"] = J::from(user);
                    rec["pre_epoch"] = epoch.map_or(J::Null, J::from);
                }
                self.after_login(id, &mut rec, out)
            }
            Err(obop_commands::MfaError::Locked(_)) => {
                self.count_attempt(id, &mut rec)?;
                let _ = self.flow_put(id, &rec);
                Ok(LoginOut::Failed("err.locked"))
            }
            Err(obop_commands::MfaError::Denied(_)) => {
                self.count_attempt(id, &mut rec)?;
                let _ = self.flow_put(id, &rec);
                Ok(match mfa_token {
                    Some(t) => LoginOut::MfaRetry(t.to_string()),
                    None => LoginOut::Failed("err.passkey"),
                })
            }
            Err(_) => {
                self.count_attempt(id, &mut rec)?;
                let _ = self.flow_put(id, &rec);
                Ok(LoginOut::Failed(if mfa_token.is_some() {
                    "err.code_expired"
                } else {
                    "err.passkey"
                }))
            }
        }
    }

    /// What can complete the second step of `mfa_token` (`totp`, `passkey`).
    pub fn mfa_methods(&self, mfa_token: &str) -> Vec<&'static str> {
        self.auth
            .passkeys()
            .map_or_else(|| vec!["totp"], |p| p.methods(mfa_token))
    }

    fn after_login(&self, id: &str, rec: &mut J, out: LoginOutcome) -> Result<LoginOut, FlowError> {
        match self.resolve_outcome(out) {
            Resolved::Mfa(mfa_token) => {
                // The epoch read before the password was looked at goes with the flow to the
                // second step.
                let _ = self.flow_put(id, rec);
                Ok(LoginOut::Mfa(mfa_token))
            }
            Resolved::Failed(key) => Ok(LoginOut::Failed(key)),
            Resolved::Person(who) => {
                self.seat(rec, &who)?;
                self.flow_put(id, rec).map_err(|_| FlowError::Gone)?;
                Ok(LoginOut::Consent)
            }
        }
    }

    /// Read who a sign-in outcome is for, and end the session it carried: all a flow needs is to
    /// know who the person is.
    fn resolve_outcome(&self, out: LoginOutcome) -> Resolved {
        match out {
            LoginOutcome::MfaRequired { mfa_token } => Resolved::Mfa(mfa_token),
            LoginOutcome::Session {
                token,
                mfa_enrolment_required,
                password_change_required,
            } => {
                let who = self.auth.resolve(&token);
                self.tokens().revoke_session(&token);
                if mfa_enrolment_required {
                    return Resolved::Failed("err.enrol");
                }
                if password_change_required {
                    return Resolved::Failed("err.pwchange");
                }
                match who.filter(|p| p.kind == obop_commands::PrincipalKind::User) {
                    Some(p) => Resolved::Person(p.id),
                    None => Resolved::Failed("err.login"),
                }
            }
        }
    }

    /// Put the signed-in person into the flow record (nothing is written to the store here).
    fn seat(&self, rec: &mut J, who: &str) -> Result<(), FlowError> {
        if Class::of_record(rec).is_mobile() {
            // The epoch read before the credential was looked at, when it is for the same person:
            // a sign-in by password, with or without a second factor, by Microsoft (the epoch its
            // sign-in compared) or by passkey alone (the epoch the check of the assertion
            // compared, L19). A credential change that commits after that read is seen by the
            // later compares, which hold this baseline. Only a flow with no such read for this
            // person reads the epoch here; the exchange of the code closes every other window,
            // atomically.
            let epoch = if rec["pre_user"].as_str() == Some(who) {
                rec["pre_epoch"].as_str().map(String::from)
            } else {
                self.tokens()
                    .credential_epoch(who)
                    .map_err(|_| FlowError::Gone)?
            };
            rec["epoch"] = epoch.map_or(J::Null, J::from);
        }
        rec["user"] = J::from(who);
        rec["attempts"] = J::from(0);
        // A person who is seated has no Microsoft step pending or failed.
        if let Some(m) = rec.as_object_mut() {
            for k in ["ms_error", "mfa_pending"] {
                m.remove(k);
            }
        }
        Ok(())
    }

    // ---- the Microsoft step of the sign-in pages (the phone leg of D91, and MCP clients, N5) -----

    /// The start of the Microsoft step for flow `id`, for the browser holding `binder`: nobody
    /// may be signed in on the flow yet. (No CSRF token: this is a link, and the
    /// binder cookie is the proof; what it starts is only a round trip to the provider.) Returns
    /// the language of the flow's pages.
    pub fn microsoft_start(&self, id: &str, binder: &str) -> Result<String, FlowError> {
        let rec = self.load(id, binder, None)?;
        if rec["user"].as_str().is_some() {
            return Err(FlowError::Forbidden);
        }
        Ok(rec["lang"].as_str().unwrap_or("en").to_string())
    }

    /// The end of the Microsoft round trip for flow `id`, written by the callback. It runs in the
    /// browser that began the round trip, which holds no cookie of the flow (that one is for
    /// `/oauth`): the flow is found by its id, which only the start of the round trip, behind the
    /// flow's cookie, could put into the round trip.
    ///
    /// It writes into the record only: the person and the credential epoch the sign-in compared
    /// (over `pre_user` and `pre_epoch`, whatever an earlier failed password try left there), or
    /// that a second step is pending (and for whom), or one of the fixed words. No token, claim,
    /// code or secret is stored. The write is a
    /// compare-and-set of the record as it was read, which keeps its lifetime: a flow that is gone
    /// (finished, expired, ended by too many wrong tries) is not made again, and a record that
    /// another request changed meanwhile is read again (three tries) and never overwritten from a
    /// stale copy. A failed step leaves a person who is signed in as it is, and ends a second
    /// step that an earlier step left pending. After three lost swaps nothing is written and
    /// `Busy` is returned; the callback drops it, so the return address shows whatever the record
    /// already held (the consent step if a person is seated, an earlier pending second step, an
    /// older word, and only if there is none of those the general failure text) and the person
    /// taps the link again.
    pub fn microsoft_done(&self, id: &str, outcome: MicrosoftOutcome) -> Result<(), FlowError> {
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(FlowError::Gone);
        }
        // What the outcome comes to. The side effects (reading who the session is for and ending
        // it) happen once; the writes below may be tried again.
        let (placed, signed) = match outcome {
            MicrosoftOutcome::Failed(word) => (Placed::Word(microsoft_word(&word)), None),
            MicrosoftOutcome::SignedIn(s) => {
                // `mfa` and `auth_time` are what the sign-in decided with; the flow keeps neither (no
                // claim value is stored, and nothing after the consent reads them).
                let SsoFlowSignIn {
                    user,
                    outcome,
                    epoch,
                    ..
                } = s;
                let placed = match self.resolve_outcome(outcome) {
                    // The account the session is for must be the one the sign-in compared.
                    Resolved::Person(p) if p == user => Placed::Person(p),
                    Resolved::Person(_) => Placed::Word("failed"),
                    Resolved::Mfa(_) => Placed::Pending,
                    Resolved::Failed(key) => Placed::Word(word_of_key(key)),
                };
                (placed, Some(Signed { user, epoch }))
            }
        };
        for _ in 0..3 {
            let key = flow_key(id);
            let raw = self
                .backend
                .kv_get(&key)
                .map_err(|_| FlowError::Gone)?
                .ok_or(FlowError::Gone)?;
            let mut rec: J = serde_json::from_str(&raw).map_err(|_| FlowError::Gone)?;
            match (&placed, &signed) {
                (Placed::Person(who), Some(s)) => {
                    rec["pre_user"] = J::from(s.user.as_str());
                    rec["pre_epoch"] = s.epoch.as_deref().map_or(J::Null, J::from);
                    self.seat(&mut rec, who)?;
                }
                (Placed::Pending, Some(s)) => {
                    // The second step is asked on the page that follows; the token minted for it
                    // is not kept (the page asks for a new one, so a reload can show it again).
                    // Who it is for is kept apart from `pre_user`, which a password try on the
                    // same flow overwrites.
                    rec["pre_user"] = J::from(s.user.as_str());
                    rec["pre_epoch"] = s.epoch.as_deref().map_or(J::Null, J::from);
                    rec["mfa_pending"] = json!({"user": s.user, "epoch": s.epoch});
                    if let Some(m) = rec.as_object_mut() {
                        m.remove("ms_error");
                    }
                }
                (Placed::Word(w), _) => {
                    rec["ms_error"] = J::from(*w);
                    // A later failed step ends a second step that an earlier one left pending:
                    // the page shows the latest outcome, not the earlier first factor.
                    if let Some(m) = rec.as_object_mut() {
                        m.remove("mfa_pending");
                    }
                }
                // A person or a pending step without a sign-in cannot be made.
                _ => rec["ms_error"] = J::from("failed"),
            }
            match self.backend.kv_swap(&key, &raw, &rec.to_string()) {
                Ok(true) => return Ok(()),
                // Changed or gone meanwhile: look again (a gone flow ends the loop as `Gone`).
                Ok(false) => {}
                Err(_) => return Err(FlowError::Gone),
            }
        }
        Err(FlowError::Busy(1))
    }

    /// The page the browser lands on when it comes back from the Microsoft round trip. Reads the
    /// record the callback wrote and writes nothing into it, so a reload (or Back) shows the same
    /// thing and spends no flow state: the consent step when the person is signed in; the
    /// second-factor step when the provider's sign-in was only the first factor (this outcome is
    /// the one that does write elsewhere: each call counts one hit of the per-address sign-in
    /// window, and either mints a fresh `mfa_token` for the pending account or, when the second
    /// step is refused, writes one `oidc_refused` line); the sign-in page with the fixed text of
    /// the word the callback left; the sign-in page with a general text when it left nothing.
    /// (The page that follows reads the provider and the account's setting as well.)
    pub fn microsoft_return(
        &self,
        id: &str,
        binder: &str,
        ip: &str,
    ) -> Result<LoginOut, FlowError> {
        let rec = self.load(id, binder, None)?;
        if rec["user"].as_str().is_some() {
            return Ok(LoginOut::Consent);
        }
        let pending = &rec["mfa_pending"];
        if let Some(user) = pending["user"].as_str() {
            self.limit(
                &format!("oauth:rl:login:{}", &sha_hex(ip)[..24]),
                self.cfg.login_per_ip,
                600_000,
            )
            .map_err(|e| FlowError::Busy(e.retry_after.unwrap_or(60)))?;
            let Some(api) = self.auth.sso() else {
                return Ok(LoginOut::Failed("err.ms_failed"));
            };
            return Ok(
                match api.second_step_for_flow(user, pending["epoch"].as_str()) {
                    Ok(token) => LoginOut::Mfa(token),
                    Err(MfaError::Unavailable(_)) => LoginOut::Failed("err.ms_unavailable"),
                    Err(_) => LoginOut::Failed("err.ms_failed"),
                },
            );
        }
        Ok(LoginOut::Failed(
            rec["ms_error"]
                .as_str()
                .map_or("err.ms_failed", microsoft_key),
        ))
    }

    /// "Not you?": forget who signed in.
    pub fn switch_user(&self, id: &str, binder: &str, csrf: &str) -> Result<(), FlowError> {
        let mut rec = self.load(id, binder, Some(csrf))?;
        rec["user"] = J::Null;
        self.flow_put(id, &rec).map_err(|_| FlowError::Gone)
    }

    /// The person's answer. Approving needs at least one group, only groups the person holds,
    /// and one of the offered lifetimes.
    #[allow(clippy::too_many_arguments)]
    pub fn decide(
        &self,
        base: &str,
        id: &str,
        binder: &str,
        csrf: &str,
        approve: bool,
        groups: &[String],
        days: u32,
    ) -> Result<DecideOut, FlowError> {
        let rec = self.load(id, binder, Some(csrf))?;
        let Some(user) = rec["user"].as_str().map(String::from) else {
            return Err(FlowError::Forbidden);
        };
        let uri = rec["redirect_uri"].as_str().unwrap_or("").to_string();
        let state = rec["state"].as_str().map(String::from);
        let client_name = rec["client_name"].as_str().unwrap_or("").to_string();
        let client_id = rec["client_id"].as_str().unwrap_or("").to_string();
        if !approve {
            if !self.backend.kv_delete(&flow_key(id)).unwrap_or(false) {
                return Err(FlowError::Gone);
            }
            self.audit(
                &user,
                "oauth_denied",
                &format!("{} ({client_id}) was refused", clean_text(&client_name, 80)),
            );
            return Ok(DecideOut::Redirect(self.error_redirect(
                base,
                &uri,
                state.as_deref(),
                "access_denied",
                "the person refused",
            )));
        }
        let Some(principal) = self.tokens().principal_of(&user) else {
            return Err(FlowError::Gone);
        };
        // The agent may only narrow what the owner holds (D18).
        if groups.iter().any(|g| !principal.groups.contains(g)) {
            return Ok(DecideOut::Retry("err.scope_widen"));
        }
        let class = Class::of_record(&rec);
        let mut chosen: Vec<String> = groups.to_vec();
        chosen.sort();
        chosen.dedup();
        if class.is_mobile() {
            // The rule of the page, again on the server: a tampered form gets nothing the page did
            // not offer, whatever the person holds.
            if chosen.iter().any(|g| never_for_mobile(g)) {
                return Ok(DecideOut::Retry("err.mobile_admin"));
            }
            let declared: Vec<String> = rec["declared"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            let held: Vec<String> = principal.groups.iter().cloned().collect();
            let offered = mobile_offer(&declared, &held);
            if chosen.iter().any(|g| !offered.contains(g)) {
                return Ok(DecideOut::Retry("err.mobile_scope"));
            }
            // What was begun before a change of the credentials does not finish after it.
            let now = self
                .tokens()
                .credential_epoch(&user)
                .map_err(|_| FlowError::Gone)?;
            if now.as_deref() != rec["epoch"].as_str() {
                let _ = self.backend.kv_delete(&flow_key(id));
                return Err(FlowError::Gone);
            }
            // At most so many devices signed in for one person.
            if self.active_devices(&user).map_err(|_| FlowError::Gone)?
                >= self.cfg.max_devices_per_user
            {
                self.audit(
                    &user,
                    "device_limit",
                    &format!(
                        "{} ({client_id}) was refused: {} devices are signed in",
                        clean_text(&client_name, 80),
                        self.cfg.max_devices_per_user
                    ),
                );
                return Ok(DecideOut::Retry("err.devices_full"));
            }
        } else if chosen.is_empty() {
            return Ok(DecideOut::Retry("err.no_scope"));
        }
        if !EXPIRY_DAYS.contains(&days) {
            return Ok(DecideOut::Retry("err.expiry"));
        }
        // The cap of a Microsoft-only account, again on the server: a form that was posted by
        // hand gets nothing the page did not list.
        if days > self.grant_cap(&user)? {
            return Ok(DecideOut::Retry("err.expiry_cap"));
        }
        // Whoever deletes the flow first is the one answer.
        if !self.backend.kv_delete(&flow_key(id)).unwrap_or(false) {
            return Err(FlowError::Gone);
        }
        let code = format!("oac_{}", rand_hex::<32>());
        let now = self.now();
        let entry = json!({
            "client_id": client_id,
            "client_name": client_name,
            "class": class.as_str(),
            "redirect_uri": uri,
            "challenge": rec["challenge"],
            "resource": rec["resource"],
            "owner": user,
            "scopes": chosen,
            // The credential epoch of the account the sign-in was bound to (a mobile client's).
            "epoch": rec["epoch"],
            "days": days,
            "exp": now + self.cfg.code_ttl_secs,
        });
        self.backend
            .kv_put(
                &format!("oauth:code:{}", sha_hex(&code)),
                &entry.to_string(),
                Some(self.cfg.code_ttl_secs * 1000 * 2),
            )
            .map_err(|_| FlowError::Gone)?;
        self.touch_client(&client_id);
        self.audit(
            &user,
            "oauth_authorize",
            &format!(
                "{} ({client_id}) was given {} for {days} days",
                clean_text(&client_name, 80),
                chosen.join(", ")
            ),
        );
        let mut params = vec![("code", code.as_str())];
        if let Some(s) = state.as_deref() {
            params.push(("state", s));
        }
        params.push(("iss", base));
        Ok(DecideOut::Redirect(redirect::with_params(&uri, &params)))
    }
}
