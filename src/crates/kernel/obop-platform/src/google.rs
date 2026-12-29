//! Google and Microsoft sign-in share the browser flow below. Microsoft uses the common v2
//! endpoints and identifies the account by tenant and object id. The original Google contract:
//! "Continue with Google" on the control plane's sign-up app: the accounts of the control plane
//! (the people who own instances), not the accounts inside an instance.
//!
//! The browser round trip is the authorization code flow with PKCE and a nonce. The routes are in
//! `obop-http` (`platform_google`); this file decides:
//!
//! 1. [`Platform::google_start`] makes the request: a `state`, a `nonce`, a PKCE verifier and a
//!    binder, keeps what it must remember for ten minutes in the shared store (under the hash of
//!    the `state`, so a database dump holds nothing that can be played back) and returns the
//!    address at Google. The binder goes to the browser in a cookie and nowhere else; the store
//!    keeps its hash, so a sign-in can only be finished by the browser that began it.
//! 2. [`Platform::google_back`] takes what Google sent the browser back with. The flow row is
//!    taken once. The code is traded for an id token at Google's token endpoint (with the client
//!    secret, which never leaves this process), the token is checked (`obop_auth::oidc::google`),
//!    and the person is found or made. The answer is a one-time code for the sign-up app, good for
//!    a minute, or a fixed word of what went wrong.
//! 3. [`Platform::google_exchange`] spends the one-time code (once, and only with the binder,
//!    which the callback put in a cookie of the code's own) and opens the session, or asks for
//!    the second factor the account has, as a password sign-in does. A session never travels in an
//!    address.
//!
//! The same round trip proves that the person at a signed-in session is still there, for what cannot
//! be taken back (`account_end`): [`Platform::google_confirm_start`] begins it, no account is made
//! on the way, and the code it ends in is good for ten minutes, for that and not for a sign-in
//! ([`Platform::google_confirmed`]).
//!
//! What is asked of Google is `openid email`: the identity (`sub`) and the address, nothing else.
//! No name, picture or contacts are requested, no access token is used or kept and no refresh
//! token is asked for.
//!
//! The rules of the accounts, which are the point of the whole thing:
//!
//! - The identity is Google's `sub`, never the address. A person who signs in again with the same
//!   Google account gets the same control-plane account, even if the address of the Google account
//!   changed.
//! - An identity is never bound to an account that exists already. If somebody made an account
//!   here with the address of a Google account (with a password, `exists`, or with another Google
//!   account, `another`), the person is told so and signs in the way that account was made. Taking
//!   over an account because a provider vouches for an address would let a mistaken or malicious
//!   provider claim the accounts that hold other people's instances.
//! - A new account made this way has no password. It cannot sign in with one, and the password
//!   steps (`Auth::password_ok`) refuse it. New instances need a chosen password only without
//!   hosted owner login (`Platform::instance_access`).
//! - Making an account counts against the same sign-up limit of the client address as a sign-up
//!   with a password does. Signing in to an account that exists does not.
//!
//! The setting names are in [`crate::settings::google_from`]. The end of the story, for an
//! operator, is in `docs/DEPLOY.md` "Continue with Google, on the sign-up app".

use crate::{Platform, Proof, Provider, address_bucket, keyed_ref};
use obop_auth::oidc::google::{AUTHORIZE, CERTS, Expect, Reason, TOKEN, verify_google_token};
use obop_auth::oidc::verify::{self, Jwks};

enum Event {
    Signup,
    Login,
    Refused,
}

struct Identity {
    subject: String,
    email: String,
}
use obop_auth::webauthn::{b64url, sha256};
use obop_auth::{ExternalError, account_name_ok};
use obop_commands::{LoginOutcome, MfaError};
use obop_connectors::net::{Client, ClientConfig, Request};
use obop_http::platform_google::{
    CODE_SECS, CONFIRM_SECS, FLOW_SECS, GoogleBack, GoogleReturn, GoogleStart, GoogleStartError,
};
use obop_keys::{hex, random};
use serde_json::{Value as J, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// The name of the provider in the records of `Auth` (`auth_external`).
pub const PROVIDER: &str = "google";

/// The store keys of the rows that live a few minutes, before the hash of their secret.
fn flow(provider: Provider) -> &'static str {
    match provider {
        Provider::Google => "platform.google.flow:",
        Provider::Microsoft => "platform.microsoft.flow:",
    }
}
fn grant(provider: Provider) -> &'static str {
    match provider {
        Provider::Google => "platform.google.code:",
        Provider::Microsoft => "platform.microsoft.code:",
    }
}
/// What one client address (a IPv4 address or an IPv6 /64) may do in ten minutes: begin a sign-in
/// and come back from Google. A person who changes their mind needs a few; a script needs more.
const STARTS: u64 = 60;
const RETURNS: u64 = 200;
const WINDOW_MS: u64 = 600_000;
/// The most lines about refused sign-ins that the security log takes in an hour, from all addresses
/// together: anybody can cause one, and they must not bury the lines about real sign-ins.
const REFUSALS_PER_HOUR: u64 = 60;
const HOUR_MS: u64 = 3_600_000;
/// The most calls to Google that are in the air at once, and how long one may take. Each holds a
/// thread of the server: a Google that takes calls and does not answer must not hold them all. One
/// more is refused at once.
const MAX_IN_FLIGHT: usize = 8;
const CALL_TIMEOUT: Duration = Duration::from_secs(6);
/// Google's keys are fetched again after an hour, or once when a token names a key that is not
/// in the set. After that, and after a fetch that failed, not again for half a minute.
const KEYS_FRESH_SECS: u64 = 3_600;
const KEYS_RETRY_SECS: u64 = 30;
/// The longest authorization code and id token read (Google's are far shorter).
const MAX_CODE: usize = 2_048;
const MAX_ID_TOKEN: usize = 32 * 1024;

/// What the operator gave (`settings::google_from`).
pub struct GoogleConfig {
    pub client_id: String,
    pub client_secret: String,
    /// The address people reach this site at, for the redirect address: `https://obop.dev`.
    pub public_url: String,
    /// A stand-in for Google on this machine, for the tests (`OBOP_GOOGLE_TEST_BASE`):
    /// `http://127.0.0.1:PORT` and nothing else (the outbound client takes plain `http` only for a
    /// literal loopback address).
    pub test_base: Option<String>,
}

/// Google as this control plane talks to it.
pub struct HostedClient {
    provider: Provider,
    client: Client,
    client_id: String,
    secret: String,
    redirect_uri: String,
    authorize: url::Url,
    token: String,
    certs: String,
    /// The hosts the two calls may reach (the allow-list of the outbound client).
    hosts: Vec<String>,
    keys: Mutex<Keys>,
    in_flight: AtomicUsize,
    /// The address of this site, with no path.
    home: String,
    /// The stand-in for Google, when there is one.
    test_base: Option<String>,
}

#[derive(Default)]
struct Keys {
    set: Option<Jwks>,
    fetched: u64,
    tried: u64,
    /// The last fetch gave no key set.
    failed: bool,
}

/// One of the calls to Google this process may have in the air; given back when dropped.
pub(crate) struct Place<'a>(&'a AtomicUsize);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl std::fmt::Debug for HostedClient {
    /// Never the secret.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct(self.provider.label())
            .field("client_id", &self.client_id)
            .field("redirect_uri", &self.redirect_uri)
            .finish_non_exhaustive()
    }
}

fn is_loopback_host(h: &str) -> bool {
    matches!(h, "localhost" | "127.0.0.1" | "[::1]")
}

/// Whether the address people reach the site at is one of this machine.
pub(crate) fn on_this_machine(public_url: &str) -> bool {
    url::Url::parse(public_url.trim())
        .ok()
        .and_then(|u| u.host_str().map(is_loopback_host))
        .unwrap_or(false)
}

pub type Google = HostedClient;

impl HostedClient {
    /// Check the settings and make the client. The messages name the setting and never print its
    /// value (a secret may be in it, and the line goes to a log).
    pub fn new(cfg: GoogleConfig) -> Result<Google, String> {
        Self::configured(cfg, Provider::Google)
    }

    pub(crate) fn configured(cfg: GoogleConfig, provider: Provider) -> Result<Self, String> {
        let client_id = cfg.client_id.trim().to_string();
        let microsoft = provider == Provider::Microsoft;
        if microsoft && !verify::is_guid(&client_id) {
            return Err("OBOP_MICROSOFT_CLIENT_ID must be an application ID (GUID)".into());
        }
        if !microsoft
            && (client_id.len() > 200
                || !client_id.ends_with(".apps.googleusercontent.com")
                || !client_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')))
        {
            return Err("OBOP_GOOGLE_CLIENT_ID is not a Google OAuth client id (it ends in .apps.googleusercontent.com)".into());
        }
        let secret = cfg.client_secret.trim().to_string();
        if secret.is_empty()
            || secret.len() > 200
            || secret.bytes().any(|b| !(0x21..=0x7e).contains(&b))
        {
            if microsoft {
                return Err(
                    "OBOP_MICROSOFT_CLIENT_SECRET must be a non-empty printable secret".into(),
                );
            }
            return Err("OBOP_GOOGLE_CLIENT_SECRET is not a client secret (printable characters and no spaces)".into());
        }
        let public = cfg.public_url.trim().trim_end_matches('/').to_string();
        let origin = url::Url::parse(&public).ok().filter(|u| {
            let loopback = u.host_str().is_some_and(is_loopback_host);
            u.username().is_empty()
                && u.password().is_none()
                && matches!(u.path(), "" | "/")
                && u.query().is_none()
                && u.fragment().is_none()
                && (u.scheme() == "https" || (u.scheme() == "http" && loopback))
        });
        if origin.is_none() {
            return Err("OBOP_PUBLIC_URL must be the address people reach this site at for sign-in: https://host with no path (http only on this machine)".into());
        }
        let test_base = cfg
            .test_base
            .map(|b| b.trim().trim_end_matches('/').to_string());
        let (authorize, token, certs) = if microsoft {
            let base = test_base.as_deref().unwrap_or(verify::AUTHORITY);
            if !verify::authority_ok(base) || (test_base.is_some() && !on_this_machine(&public)) {
                return Err("Microsoft test endpoints require loopback".into());
            }
            (
                format!("{base}/common/oauth2/v2.0/authorize"),
                format!("{base}/common/oauth2/v2.0/token"),
                format!("{base}/common/discovery/v2.0/keys"),
            )
        } else {
            match &test_base {
                None => (AUTHORIZE.to_string(), TOKEN.to_string(), CERTS.to_string()),
                Some(base) => {
                    let ok = url::Url::parse(base).ok().is_some_and(|u| {
                        u.scheme() == "http"
                            && u.host_str() == Some("127.0.0.1")
                            && matches!(u.path(), "" | "/")
                    });
                    if !ok {
                        return Err("OBOP_GOOGLE_TEST_BASE must be http://127.0.0.1:PORT (a stand-in for Google on this machine, for tests only)".into());
                    }
                    (
                        format!("{base}/o/oauth2/v2/auth"),
                        format!("{base}/token"),
                        format!("{base}/oauth2/v3/certs"),
                    )
                }
            }
        };
        let authorize =
            url::Url::parse(&authorize).map_err(|_| "the Google address is not a URL")?;
        let mut hosts = Vec::new();
        for u in [&token, &certs] {
            let h = url::Url::parse(u)
                .ok()
                .and_then(|u| u.host_str().map(String::from))
                .ok_or("the Google address has no host")?;
            if !hosts.contains(&h) {
                hosts.push(h);
            }
        }
        Ok(Self {
            provider,
            client: Client::new(ClientConfig {
                allow_loopback: test_base.is_some(),
                timeout: CALL_TIMEOUT,
                ..ClientConfig::default()
            }),
            client_id,
            secret,
            redirect_uri: format!("{public}/api/platform/{}/callback", provider.name()),
            authorize,
            token,
            certs,
            hosts,
            keys: Mutex::default(),
            in_flight: AtomicUsize::new(0),
            home: public,
            test_base,
        })
    }

    /// The address of this site, with no path: Google brings everybody back there, so that is where
    /// a sign-in has to begin.
    pub fn home(&self) -> &str {
        &self.home
    }

    /// The stand-in that is trusted instead of Google, when there is one (tests).
    pub fn test_base(&self) -> Option<&str> {
        self.test_base.as_deref()
    }

    /// A place among the calls that are in the air, or none: nothing waits for one.
    pub(crate) fn place(&self) -> Result<Place<'_>, String> {
        if self.in_flight.fetch_add(1, Ordering::SeqCst) >= MAX_IN_FLIGHT {
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            return Err("too many calls to Google are in the air".into());
        }
        Ok(Place(&self.in_flight))
    }

    /// The address Google sends the browser back to: what the operator registers as the
    /// "authorized redirect URI" of the OAuth client.
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Whether the cookie of a sign-in is marked `Secure` (the site is reached over https).
    pub fn secure(&self) -> bool {
        self.redirect_uri.starts_with("https://")
    }

    /// Google's page that begins a sign-in. `openid email` and nothing else, the PKCE challenge,
    /// and `select_account`, so a person with several Google accounts is asked which one.
    fn authorize_url(&self, state: &str, nonce: &str, challenge: &str) -> String {
        let mut u = self.authorize.clone();
        u.query_pairs_mut().extend_pairs([
            ("client_id", self.client_id.as_str()),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("response_type", "code"),
            (
                "scope",
                if self.provider == Provider::Microsoft {
                    "openid profile email"
                } else {
                    "openid email"
                },
            ),
            ("state", state),
            ("nonce", nonce),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
            ("prompt", "select_account"),
        ]);
        u.to_string()
    }

    fn send(
        &self,
        method: &str,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> Result<(u16, Vec<u8>), String> {
        let _place = self.place()?;
        let mut headers = vec![("accept".to_string(), "application/json".to_string())];
        if body.is_some() {
            headers.push((
                "content-type".to_string(),
                "application/x-www-form-urlencoded".to_string(),
            ));
        }
        self.client
            .send(Request {
                method,
                url,
                headers,
                body,
                allowed_hosts: &self.hosts,
            })
            .map(|r| (r.status, r.body))
            .map_err(|e| clip(&e.to_string()))
    }

    /// Trade the authorization code for an id token. The access token that comes with it is
    /// neither read nor kept.
    fn redeem(&self, code: &str, verifier: &str) -> Result<String, Fail> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("code", code),
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.secret.as_str()),
                ("redirect_uri", self.redirect_uri.as_str()),
                ("grant_type", "authorization_code"),
                ("code_verifier", verifier),
            ])
            .finish()
            .into_bytes();
        let (status, body) = self.send("POST", &self.token, Some(body)).map_err(|e| {
            eprintln!("platform: external sign-in: the token call failed: {e}");
            Fail::Unavailable
        })?;
        let v: J = serde_json::from_slice(&body).unwrap_or(J::Null);
        match status {
            200 => match v["id_token"].as_str() {
                Some(t) if !t.is_empty() && t.len() <= MAX_ID_TOKEN => Ok(t.to_string()),
                _ => {
                    eprintln!("platform: external sign-in: the token answer holds no id token");
                    Err(Fail::Refused)
                }
            },
            400..=499 => {
                // The `error` of an OAuth refusal is one of a short fixed list (RFC 6749 5.2):
                // `invalid_client` tells the operator of a wrong id or secret, `invalid_grant` of
                // a code that is old or was used, and it is the only thing of the answer that is
                // printed. A redirect address Google was not told about never gets this far:
                // Google says so to the person and does not send the browser back.
                eprintln!(
                    "platform: external sign-in: the token call was refused ({status}, {})",
                    oauth_error(&v)
                );
                Err(Fail::Refused)
            }
            _ => {
                eprintln!("platform: external sign-in: the token call answered {status}");
                Err(Fail::Unavailable)
            }
        }
    }

    /// Google's signing keys: the set held, if it is fresh, else fetched. `refetch` is the one
    /// retry of a token that names an unknown key. Neither that nor a Google that does not answer
    /// makes this process ask more than once in half a minute.
    fn key_set(&self, now: u64, refetch: bool) -> Result<Jwks, ()> {
        {
            let mut k = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
            let fresh = k.set.is_some() && now < k.fetched.saturating_add(KEYS_FRESH_SECS);
            if fresh && !refetch {
                return k.set.clone().ok_or(());
            }
            if (refetch || k.failed) && now < k.tried.saturating_add(KEYS_RETRY_SECS) {
                // Somebody asked a moment ago: what they got is the answer.
                return k.set.clone().ok_or(());
            }
            k.tried = now;
        }
        let fetched = self
            .send("GET", &self.certs, None)
            .and_then(|(status, body)| match status {
                200 => Jwks::parse(&body),
                other => Err(format!("answered {other}")),
            });
        let mut k = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        match fetched {
            Ok(set) => {
                k.set = Some(set.clone());
                k.fetched = now;
                k.failed = false;
                Ok(set)
            }
            Err(e) => {
                eprintln!("platform: external sign-in: the signing keys could not be read: {e}");
                k.failed = true;
                // An old set is better than none: Google rotates its keys over days.
                k.set.clone().ok_or(())
            }
        }
    }

    /// Who the id token says the person is, or why not. The key set is fetched again once if the
    /// token names a key it does not hold.
    fn identity(&self, token: &str, nonce: &str, now: u64) -> Result<Identity, Fate> {
        let exp = Expect {
            client_id: &self.client_id,
            nonce,
            now,
        };
        for refetch in [false, true] {
            let keys = self.key_set(now, refetch).map_err(|()| Fate::Unavailable)?;
            if self.provider == Provider::Microsoft {
                match verify::verify_microsoft_account(token, &keys, &self.client_id, nonce, now) {
                    Ok((subject, email)) => {
                        return Ok(Identity {
                            subject,
                            email: email.unwrap_or_default(),
                        });
                    }
                    Err(verify::VerifyError::UnknownKey) if !refetch => continue,
                    Err(verify::VerifyError::UnknownKey) => {
                        return Err(Fate::Refused("unknown Microsoft signing key"));
                    }
                    Err(verify::VerifyError::Refused(why)) => return Err(Fate::Refused(why)),
                }
            }
            match verify_google_token(token, &keys, &exp) {
                Err(Reason::UnknownKey) if !refetch => {}
                Err(Reason::UnknownKey) => {
                    return Err(Fate::Refused(
                        "the token names a key Google does not publish",
                    ));
                }
                Err(Reason::Unverified) => return Err(Fate::Unverified),
                Err(Reason::Refused(why)) => return Err(Fate::Refused(why)),
                Ok(who) => {
                    return Ok(Identity {
                        subject: who.subject,
                        email: who.email,
                    });
                }
            }
        }
        Err(Fate::Refused(
            "the token names a key Google does not publish",
        ))
    }
}

/// Why the trade of the code for a token did not give one.
enum Fail {
    /// Google said no (the code was used or is old, the secret or the redirect address is wrong).
    Refused,
    /// Google could not be reached, or answered with an error of its own.
    Unavailable,
}

/// What came of the id token.
enum Fate {
    /// The token is Google's and for this sign-in, but Google has not confirmed the address.
    Unverified,
    Refused(&'static str),
    Unavailable,
}

/// The `error` code of an OAuth refusal, kept to what such a code can be (lower case letters and
/// underscores, a short one): nothing else of Google's answer reaches the log.
fn oauth_error(v: &J) -> String {
    let e: String = v["error"]
        .as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_lowercase() || *c == '_')
        .take(40)
        .collect();
    if e.is_empty() { "-".into() } else { e }
}

fn clip(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(160).collect()
}

/// A secret of this flow, as the store keeps it: a hash with the purpose in front of it. The
/// database never holds a `state`, a binder or a code that could be played back.
fn tag(purpose: &str, secret: &str) -> String {
    hex(&sha256(
        format!("obop-google-{purpose}\n{secret}").as_bytes(),
    ))
}

/// Equal, in time that does not depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |diff, (x, y)| diff | (x ^ y))
            == 0
}

/// The store key of a row that lives for a few minutes.
fn row_key(prefix: &str, secret: &str) -> String {
    format!("{prefix}{}", tag("row", secret))
}

/// What a read of a one-time row came to.
enum Taken {
    Row(J),
    /// There is none: it never existed, was used, or is old.
    Gone,
    /// The store did not answer.
    Store,
}

impl Platform {
    pub(crate) fn provider(&self, provider: Provider) -> Option<std::sync::Arc<HostedClient>> {
        match provider {
            Provider::Google => self.google(),
            Provider::Microsoft => self
                .microsoft
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .ok()
                .cloned()
                .flatten(),
        }
    }

    /// Switch Google sign-in on (or off, with `None`).
    pub fn set_google(&self, g: Option<Google>) {
        self.set_google_from(Ok(g));
    }

    /// What the settings gave (`settings::google_from`): Google, nothing, or what is wrong with
    /// them, and then it is off and the start says why.
    pub(crate) fn set_google_from(&self, g: Result<Option<Google>, String>) {
        let (google, problem) = match g {
            Ok(g) => (g, None),
            Err(why) => (None, Some(why)),
        };
        *self.google.lock().unwrap_or_else(PoisonError::into_inner) =
            google.map(std::sync::Arc::new);
        *self
            .google_problem
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = problem;
    }

    /// Why Google is off although one of its settings is there.
    pub(crate) fn google_problem(&self) -> Option<String> {
        self.google_problem
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Google, when the operator set it up.
    pub fn google(&self) -> Option<std::sync::Arc<Google>> {
        self.google
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// A line of the security log of the control plane. The user is the name of the account, which
    /// is the person's address, and `-` while no account is known; the actor is always `-`. The
    /// text never holds an address, a code, a token or the `sub`.
    fn external_log(&self, provider: Provider, user: &str, kind: Event, detail: &str) {
        let kind = match (provider, kind) {
            (Provider::Google, Event::Signup) => "google_signup",
            (Provider::Google, Event::Login) => "google_login",
            (Provider::Google, Event::Refused) => "google_refused",
            (Provider::Microsoft, Event::Signup) => "microsoft_signup",
            (Provider::Microsoft, Event::Login) => "microsoft_login",
            (Provider::Microsoft, Event::Refused) => "microsoft_refused",
        };
        obop_commands::audit::record_event(&*self.backend, self.clock(), user, kind, "-", detail);
    }

    /// The line about a sign-in that came to nothing, with no account to be named under. One for
    /// each client address and reason in ten minutes, and `REFUSALS_PER_HOUR` in an hour for all of
    /// them; the first one past that says so. A counter that cannot be read writes the line.
    fn external_refused(&self, provider: Provider, client: &str, why: &str) {
        let add = |key: &str, ms: u64| self.backend.counter_add(key, ms, false).unwrap_or(1);
        if let Some(key) = self.google_limit_key("refused", client)
            && add(&format!("{key}:{}", &tag("why", why)[..12]), WINDOW_MS) > 1
        {
            return;
        }
        match add("platform.google.refused", HOUR_MS) {
            n if n <= REFUSALS_PER_HOUR => self.external_log(provider,"-", Event::Refused, why),
            n if n == REFUSALS_PER_HOUR + 1 => self.external_log(provider,
                "-",
                Event::Refused,
                &format!("{REFUSALS_PER_HOUR} refused sign-ins in an hour are written down: the others of this hour are not"),
            ),
            _ => {}
        }
    }

    /// The counter of what one client address does at one of the Google routes: the keyed hash of
    /// its address bucket, so the database holds no address. `None` for a call with no address
    /// and when the database cannot make the key: a limiter must not take the sign-in down with
    /// the database.
    fn google_limit_key(&self, what: &str, client: &str) -> Option<String> {
        if client.is_empty() {
            return None;
        }
        keyed_ref(
            &self.backend,
            "google-limit",
            &format!("{what}\n{}", address_bucket(client)),
        )
        .ok()
        .map(|t| format!("platform.google.{what}:{t}"))
    }

    /// Read a row that may be used once, and use it up. The secret is checked for the shape of
    /// what this module hands out before the store is asked, and the row says itself how long it
    /// is good (a store that keeps an expired row a while does not make an old sign-in good).
    fn google_take(&self, prefix: &str, secret: &str) -> Taken {
        if secret.len() != 64
            || !secret
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Taken::Gone;
        }
        let key = row_key(prefix, secret);
        let raw = match self.backend.kv_get(&key) {
            Ok(Some(raw)) => raw,
            Ok(None) => return Taken::Gone,
            Err(_) => return Taken::Store,
        };
        // Only the request that deletes the row may use it.
        match self.backend.kv_delete(&key) {
            Ok(true) => {}
            Ok(false) => return Taken::Gone,
            Err(_) => return Taken::Store,
        }
        let Ok(row) = serde_json::from_str::<J>(&raw) else {
            return Taken::Gone;
        };
        if row["exp"].as_u64().is_none_or(|e| e <= self.clock()) {
            return Taken::Gone;
        }
        Taken::Row(row)
    }

    /// Begin a sign-in for the client at `client`.
    pub fn google_start(&self, client: &str) -> Result<GoogleStart, GoogleStartError> {
        self.external_begin(Provider::Google, client, false)
    }

    /// Send a person who is signed in to Google once more, to prove who they are before something
    /// that cannot be taken back.
    pub fn google_confirm_start(&self, client: &str) -> Result<GoogleStart, GoogleStartError> {
        self.external_begin(Provider::Google, client, true)
    }

    pub(crate) fn external_begin(
        &self,
        provider: Provider,
        client: &str,
        confirm: bool,
    ) -> Result<GoogleStart, GoogleStartError> {
        let g = self
            .provider(provider)
            .ok_or(GoogleStartError::NotOffered)?;
        if let Some(key) = self.google_limit_key("start", client)
            && let Err(wait) = obop_storage::limit::hit(&*self.backend, &key, STARTS, WINDOW_MS)
        {
            return Err(GoogleStartError::TooMany(wait));
        }
        let state = hex(&random::<32>());
        let nonce = hex(&random::<32>());
        let binder = hex(&random::<32>());
        let verifier = b64url(&random::<32>());
        let challenge = b64url(&sha256(verifier.as_bytes()));
        let row = json!({
            "nonce": nonce,
            "verifier": verifier,
            "binder": tag("binder", &binder),
            "confirm": confirm,
            "exp": self.clock() + FLOW_SECS,
        });
        self.backend
            .kv_put(
                &row_key(flow(provider), &state),
                &row.to_string(),
                Some(FLOW_SECS * 1000),
            )
            .map_err(|_| GoogleStartError::Unavailable)?;
        Ok(GoogleStart {
            url: g.authorize_url(&state, &nonce, &challenge),
            state,
            binder,
        })
    }

    /// The browser came back from Google. See the module description. The answer is a one-time
    /// code, or the word the sign-up app shows a sentence for.
    pub fn google_back(&self, client: &str, q: &GoogleReturn, binder: &str) -> GoogleBack {
        self.external_back(Provider::Google, client, q, binder)
    }

    pub(crate) fn external_back(
        &self,
        provider: Provider,
        client: &str,
        q: &GoogleReturn,
        binder: &str,
    ) -> GoogleBack {
        use GoogleBack::{Code, Confirmed, Failed};
        let Some(g) = self.provider(provider) else {
            return Failed("unavailable");
        };
        if let Some(key) = self.google_limit_key("return", client)
            && obop_storage::limit::hit(&*self.backend, &key, RETURNS, WINDOW_MS).is_err()
        {
            return Failed("limited");
        }
        let flow = match self.google_take(flow(provider), &q.state) {
            Taken::Row(r) => r,
            Taken::Gone => return Failed("failed"),
            Taken::Store => return Failed("unavailable"),
        };
        // The browser that comes back is the one that went: a return that is played into another
        // browser (a link somebody was given, a page that sends the address on) has no cookie.
        if binder.is_empty()
            || !same(
                &tag("binder", binder),
                flow["binder"].as_str().unwrap_or(""),
            )
        {
            self.external_refused(
                provider,
                client,
                "a return came without the cookie of the sign-in",
            );
            return Failed("failed");
        }
        if !q.error.is_empty() {
            return Failed(if q.error == "access_denied" {
                "cancelled"
            } else {
                "failed"
            });
        }
        if q.code.is_empty()
            || q.code.len() > MAX_CODE
            || q.code.bytes().any(|b| !(0x21..=0x7e).contains(&b))
        {
            return Failed("failed");
        }
        let token = match g.redeem(&q.code, flow["verifier"].as_str().unwrap_or("")) {
            Ok(t) => t,
            Err(Fail::Refused) => return Failed("failed"),
            Err(Fail::Unavailable) => return Failed("unavailable"),
        };
        let who = match g.identity(&token, flow["nonce"].as_str().unwrap_or(""), self.clock()) {
            Ok(who) => who,
            Err(Fate::Unverified) => {
                self.external_refused(provider, client, "Google has not confirmed the address");
                return Failed("unverified");
            }
            Err(Fate::Refused(why)) => {
                self.external_refused(provider, client, why);
                return Failed("failed");
            }
            Err(Fate::Unavailable) => return Failed("unavailable"),
        };
        let confirm = flow["confirm"].as_bool() == Some(true);
        let found = if confirm {
            // Who has an account is asked, and nobody is given one: a person who picks another
            // Google account is told so.
            match self.auth.external_account(provider.name(), &who.subject) {
                Ok(Some(user)) => Ok((user, false)),
                Ok(None) => Err(("not_yours", "")),
                Err(_) => Err(("unavailable", "")),
            }
        } else {
            self.external_account_for(provider, &who, client)
        };
        let (user, created) = match found {
            Ok(found) => found,
            Err((word, why)) => {
                if !why.is_empty() {
                    self.external_refused(provider, client, why);
                }
                return Failed(word);
            }
        };
        if created {
            self.external_log(
                provider,
                &user,
                Event::Signup,
                "an account was made with an external identity",
            );
        }
        let Ok(epoch) = self.auth.credential_epoch(&user) else {
            return Failed("unavailable");
        };
        let code = hex(&random::<32>());
        let life = if confirm { CONFIRM_SECS } else { CODE_SECS };
        let row = json!({
            "user": user,
            "subject": who.subject,
            "epoch": epoch,
            "binder": tag("binder", binder),
            "confirm": confirm,
            "exp": self.clock() + life,
        });
        if self
            .backend
            .kv_put(
                &row_key(grant(provider), &code),
                &row.to_string(),
                Some(life * 1000),
            )
            .is_err()
        {
            return Failed("unavailable");
        }
        if confirm { Confirmed(code) } else { Code(code) }
    }

    /// The control-plane account of an external identity, and whether this call made it. The error
    /// is the word for the sign-up app and the line for the security log (empty: none).
    fn external_account_for(
        &self,
        provider: Provider,
        who: &Identity,
        client: &str,
    ) -> Result<(String, bool), (&'static str, &'static str)> {
        const NAME: (&str, &str) = (
            "address",
            "the address of an external identity cannot be the name of an account here",
        );
        let busy = ("unavailable", "");
        match self.auth.external_account(provider.name(), &who.subject) {
            Ok(Some(user)) => return Ok((user, false)),
            Ok(None) => {}
            Err(_) => return Err(busy),
        }
        // Before the sign-up is counted: an address that can never make an account must not use up
        // the sign-ups of the people behind the same network address.
        if !account_name_ok(who.email.trim()) {
            return Err(NAME);
        }
        match self.auth.account_exists(&who.email) {
            Ok(false) => {}
            Ok(true) => return self.name_taken(provider, who),
            Err(_) => return Err(busy),
        }
        if self.signup_allowed(client).is_err() {
            return Err((
                "limited",
                "a sign-up was refused by the limit of the client address",
            ));
        }
        match self
            .auth
            .create_external_account(provider.name(), &who.subject, &who.email)
        {
            Ok(user) => Ok((user, true)),
            Err(ExternalError::Name) => Err(NAME),
            Err(ExternalError::Unavailable(_)) => Err(busy),
            Err(ExternalError::Exists) => self.name_taken(provider, who),
        }
    }

    /// There is an account with the address of this identity. It is this identity's own when the
    /// same person signed in twice at once and the other request made it a moment ago. Any other is
    /// not given away (see the module description), and the word says how it is signed in to.
    fn name_taken(
        &self,
        provider: Provider,
        who: &Identity,
    ) -> Result<(String, bool), (&'static str, &'static str)> {
        let busy = ("unavailable", "");
        match self.auth.external_account(provider.name(), &who.subject) {
            Ok(Some(user)) => return Ok((user, false)),
            Ok(None) => {}
            Err(_) => return Err(busy),
        }
        Err(match self.auth.has_password(&who.email) {
            Ok(true) => (
                "exists",
                "an account with the address of an external identity exists and is not bound to it",
            ),
            Ok(false) => (
                "another",
                "an account with the address of an external identity is bound to another one",
            ),
            Err(_) => busy,
        })
    }

    /// Take the row of a one-time code, with the cookie of the browser that came back with it, for
    /// what it was made for: a sign-in, or the proof that somebody is still there (`confirm`).
    fn external_spend(
        &self,
        provider: Provider,
        client: &str,
        code: &str,
        binder: &str,
        confirm: bool,
    ) -> Result<J, MfaError> {
        if self.provider(provider).is_none() {
            return Err(MfaError::NotFound);
        }
        let row = match self.google_take(grant(provider), code) {
            Taken::Row(r) => r,
            Taken::Gone => return Err(MfaError::Expired),
            Taken::Store => {
                return Err(MfaError::Unavailable("the store did not answer".into()));
            }
        };
        if binder.is_empty() || !same(&tag("binder", binder), row["binder"].as_str().unwrap_or(""))
        {
            self.external_refused(
                provider,
                client,
                "a one-time sign-in code was spent without the cookie of the sign-in",
            );
            return Err(MfaError::Expired);
        }
        if (row["confirm"].as_bool() == Some(true)) != confirm {
            return Err(MfaError::Expired);
        }
        Ok(row)
    }

    /// Whether the person of the account `name` was at Google a moment ago and came back to this
    /// browser with `code`. Another Google account's is said to be that; one of this account whose
    /// credentials or binding changed since has expired.
    pub(crate) fn external_confirmed(
        &self,
        client: &str,
        proof: Proof<'_>,
        name: &str,
    ) -> Result<(), MfaError> {
        let Proof {
            provider,
            code,
            binder,
        } = proof;
        let row = self.external_spend(provider, client, code, binder, true)?;
        if row["user"].as_str() != Some(name) {
            return Err(if provider == Provider::Google {
                MfaError::Invalid(crate::account_end::OTHER_GOOGLE.into())
            } else {
                MfaError::Expired
            });
        }
        let bound = self
            .auth
            .external_account(provider.name(), row["subject"].as_str().unwrap_or(""))
            .map_err(MfaError::Unavailable)?;
        let epoch = self
            .auth
            .credential_epoch(name)
            .map_err(MfaError::Unavailable)?;
        if bound.as_deref() != Some(name) || row["epoch"].as_str() != epoch.as_deref() {
            return Err(MfaError::Expired);
        }
        Ok(())
    }

    /// Spend the one-time code the sign-up app was sent, with the cookie of the browser that
    /// signed in. The answer is that of a password sign-in: a session, or the demand for the
    /// second factor of the account.
    pub fn google_exchange(
        &self,
        client: &str,
        code: &str,
        binder: &str,
    ) -> Result<LoginOutcome, MfaError> {
        self.external_exchange(Provider::Google, client, code, binder)
    }

    pub(crate) fn external_exchange(
        &self,
        provider: Provider,
        client: &str,
        code: &str,
        binder: &str,
    ) -> Result<LoginOutcome, MfaError> {
        let row = self.external_spend(provider, client, code, binder, false)?;
        let (Some(user), Some(subject)) = (row["user"].as_str(), row["subject"].as_str()) else {
            return Err(MfaError::Expired);
        };
        let epoch = row["epoch"].as_str().map(String::from);
        let out = self
            .auth
            .sign_in_external(provider.name(), subject, user, &epoch)?;
        // The demand for a second factor is not a sign-in: whoever cannot answer it is not in.
        if matches!(out, LoginOutcome::Session { .. }) {
            self.external_log(
                provider,
                user,
                Event::Login,
                "signed in with an external identity",
            );
        }
        Ok(out)
    }
}
