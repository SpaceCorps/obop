//! App-only sign-in: an application that signs in as itself to one tenant of a provider, with the
//! client credentials grant (D101, N2).
//!
//! The first provider is `microsoft_graph_app`. Four rules hold for every provider with the auth
//! kind `oauth2_app`:
//!
//! - **One tenant, by GUID.** The tenant is the GUID in the connection's `tenant_id` and the one
//!   variable part of the token address. `common`, `organizations`, `consumers`, a domain name,
//!   the empty value and a GUID with other text around it are refused when a connection is saved
//!   and again whenever a session opens or asks the gates again ([`pin_tenant`]). A token that the
//!   sign-in service issues for another tenant is refused and not kept.
//! - **Two hosts.** The provider names the sign-in host and the API host and nothing else. A token
//!   request goes to the sign-in host only; a session's calls go through the one hardened client
//!   to the provider's exact hosts.
//! - **The secret from the sealed connection only.** The client secret is read from the sealed
//!   credentials of the connection when a token is needed and from nowhere else (a value of that
//!   name in the readable settings is never used). It is in no error, no log and no run.
//! - **A token cache that respects expiry.** The token is kept sealed, with its expiry (the
//!   smaller of what the service said and the `exp` of the token), in the connection's token
//!   field. It is renewed [`oauth::RENEW_MARGIN_SECS`] (60) seconds before it ends. One request
//!   that gets a 401 asks for a new token once and is repeated once.
//!
//! *Single flight, with no connection of the store held.* The renewal of a token is a call to the
//! outside, so nothing of the store is held while it runs (not `Backend::lock`, which on
//! PostgreSQL holds a pooled connection for as long as its guard lives). In one process a mutex
//! per connection lets one thread fetch while the rest wait and then read the token it stored; if
//! that fetch fails, the callers that waited for it get the same failure and send no request of
//! their own.
//! Between processes a short-lived value (a lease of [`LEASE_TTL`]) says "a process is fetching":
//! a caller that does not get it waits and reads the stored token; if the holder died, the lease
//! ends by its own expiry. Two processes may, rarely, both fetch; the result is two valid tokens
//! and one stays stored (Q154).
//!
//! The token is a JWT and its `tid` claim is compared with the pinned tenant. The signature is not
//! verified here: the token came straight from the pinned sign-in host over TLS, and the API
//! verifies it. The comparison catches a sign-in address that was mis-pointed and a token cached
//! under a tenant that has since been changed.
//!
//! Not run against Microsoft: every counterpart of the tests is a stand-in on a loopback address.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use serde_json::{Value as J, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::catalog::{AppOnlyDef, Provider};
use crate::model::Connection;
use crate::oauth::{self, OAuthConfig, TokenError, Tokens};
use crate::runtime::{PURPOSE_OAUTH, Runtime};
use crate::util::{now, random_hex, str_of};

/// The id of the core provider that signs in to Microsoft Graph as an application.
pub const GRAPH_APP: &str = "microsoft_graph_app";

/// How long a process that is fetching a token holds the lease that says so.
pub const LEASE_TTL: Duration = Duration::from_secs(30);

/// How long a caller that did not get the lease waits for the token to appear: the lease's own
/// life and a little more, so that a lease its holder never released ends and is taken over.
const WAIT_UP_TO: Duration = Duration::from_secs(36);
const WAIT_STEP: Duration = Duration::from_millis(40);

/// The tenant ids that are GUIDs and still not one tenant of an organisation: the nil GUID, and
/// the tenant that holds personal accounts (what the word `consumers` stands for).
const NOT_AN_ORGANISATION: [&str; 2] = [
    "00000000-0000-0000-0000-000000000000",
    "9188040d-6c67-4c5b-b112-36a304b66dad",
];

/// Why a tenant is not accepted. The text never repeats the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TenantError {
    Missing,
    /// `common`, `organizations` or `consumers`: a token for whichever tenant the app is
    /// consented in, which is the wrong boundary for an application's own credential.
    Alias,
    /// Anything that is not exactly a GUID: a domain name, a GUID with other text around it.
    NotAGuid,
    /// A GUID that is no organisation's tenant (the nil GUID, the tenant of personal accounts).
    Reserved,
}

impl std::fmt::Display for TenantError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Missing => "no tenant ID is set; it is the GUID of one tenant",
            Self::Alias => {
                "common, organizations and consumers are not one tenant; use the GUID of the tenant"
            }
            Self::NotAGuid => {
                "the tenant ID is not exactly one GUID (a domain name or other text is refused)"
            }
            Self::Reserved => "the tenant ID is not the GUID of an organisation's tenant",
        })
    }
}

impl std::error::Error for TenantError {}

/// The tenant of a connection: exactly one GUID, in lower case. The one place that decides what a
/// tenant is, for saving a connection, opening a session and building the token address.
pub fn pin_tenant(raw: &str) -> Result<String, TenantError> {
    if raw.is_empty() {
        return Err(TenantError::Missing);
    }
    if ["common", "organizations", "consumers"]
        .iter()
        .any(|a| raw.eq_ignore_ascii_case(a))
    {
        return Err(TenantError::Alias);
    }
    let b = raw.as_bytes();
    let shape = b.len() == 36
        && b.iter().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        });
    if !shape {
        return Err(TenantError::NotAGuid);
    }
    let t = raw.to_ascii_lowercase();
    if NOT_AN_ORGANISATION.contains(&t.as_str()) {
        return Err(TenantError::Reserved);
    }
    Ok(t)
}

/// The token address of `tenant` (a value [`pin_tenant`] gave).
pub fn token_url(def: &AppOnlyDef, tenant: &str) -> String {
    format!(
        "{}/{tenant}/oauth2/v2.0/token",
        def.authority.trim_end_matches('/')
    )
}

/// The one host a token request may reach.
fn authority_host(def: &AppOnlyDef) -> Option<String> {
    url::Url::parse(def.authority)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
}

/// What a token says about itself that a check needs: the tenant it was issued in and when it
/// ends. `None` for anything that is not a JWT with a readable payload.
fn claims_of(token: &str) -> Option<(String, Option<u64>)> {
    let mut parts = token.split('.');
    let (_, payload, _) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let v: J = serde_json::from_slice(&B64URL.decode(payload).ok()?).ok()?;
    Some((v["tid"].as_str()?.to_ascii_lowercase(), v["exp"].as_u64()))
}

/// What a stored token is bound to: the tenant, the application and the scope. A token that was
/// stored under other settings is not used, whatever its expiry says.
fn binding(tenant: &str, client_id: &str, scope: &str) -> String {
    let mut h = Sha256::new();
    for part in ["obop-app-only", tenant, client_id, scope] {
        h.update(part.as_bytes());
        h.update([0]);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The gate of one connection: in one process, one thread fetches while the others wait. When
/// that fetch fails, the callers that were waiting for it get the same failure and do not each
/// send a failing request of their own.
#[derive(Default)]
struct Gate {
    turn: Mutex<()>,
    /// How many fetches under this gate have failed.
    failures: AtomicU64,
    /// The last failure, kept for the callers that queued while it happened.
    last: Mutex<Option<TokenError>>,
}

/// A gate for each connection.
#[derive(Default)]
pub struct Renewals(Mutex<HashMap<String, Arc<Gate>>>);

impl Renewals {
    fn of(&self, connection: &str) -> Arc<Gate> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(connection.to_string())
            .or_default()
            .clone()
    }
}

/// The settings of a connection that a token request needs, checked.
struct Settings {
    def: AppOnlyDef,
    tenant: String,
    client_id: String,
    bind: String,
}

fn settings(c: &Connection, p: &Provider) -> Result<Settings, TokenError> {
    let def = p
        .app_only
        .clone()
        .ok_or("this provider does not sign the application in")?;
    let tenant = pin_tenant(c.cfg("tenant_id")).map_err(|e| TokenError::Other(e.to_string()))?;
    let client_id = c.cfg("client_id").to_string();
    if client_id.is_empty() || client_id.len() > 200 || client_id.contains(char::is_control) {
        return Err("the application (client) ID is missing or not acceptable".into());
    }
    let bind = binding(&tenant, &client_id, def.scope);
    Ok(Settings {
        def,
        tenant,
        client_id,
        bind,
    })
}

/// A stored token that may be used now: opened, bound to these settings, issued for this tenant,
/// outside the renewal margin, and not the one the caller has just been refused with.
fn usable(
    rt: &Runtime,
    sealed: &str,
    s: &Settings,
    stale: Option<&str>,
    at: u64,
) -> Option<Tokens> {
    if sealed.is_empty() {
        return None;
    }
    let text = rt.secrets.open(PURPOSE_OAUTH, sealed).ok()?;
    let v: J = serde_json::from_str(&text).ok()?;
    if v["binding"].as_str() != Some(s.bind.as_str()) {
        return None;
    }
    let t = Tokens::from_json(&v)?;
    if oauth::needs_refresh(&t, at) || stale == Some(t.access_token.as_str()) {
        return None;
    }
    let (tid, _) = claims_of(&t.access_token)?;
    (tid == s.tenant).then_some(t)
}

impl Runtime {
    /// The access token of a place for uploaded files (D113) that signs in as an application.
    /// `refused` is a token the service just refused: another one is fetched. A connection of
    /// any other kind gets none here.
    pub fn storage_token(&self, connection: &str, refused: Option<&str>) -> Result<String, String> {
        let (c, p) = self.connection(connection)?;
        if p.engine != crate::catalog::Engine::Storage || p.app_only.is_none() {
            return Err("that connection is not a file storage".into());
        }
        if !c.is_connected() {
            return Err(format!("{} is {}, not connected", c.name, c.state));
        }
        self.app_token(&c, &p, refused).map_err(|e| e.to_string())
    }

    /// An access token of the application for `conn`, from the cache when one is good, otherwise
    /// from the sign-in service (one request, however many callers ask). `stale` is the token a
    /// call has just been refused with (a 401): it is not used again.
    pub(crate) fn app_token(
        &self,
        conn: &Connection,
        p: &Provider,
        stale: Option<&str>,
    ) -> Result<String, TokenError> {
        let s = settings(conn, p)?;
        if let Some(t) = usable(self, &conn.oauth_tokens, &s, stale, now()) {
            return Ok(t.access_token);
        }
        // In this process: one at a time. No connection of the store is held while this waits.
        let gate = self.renewals.of(&conn.id);
        let failures_seen = gate.failures.load(Ordering::SeqCst);
        let _in_process = gate.turn.lock().unwrap_or_else(|e| e.into_inner());
        // A fetch that failed while this caller waited for its turn answers this caller too: the
        // sign-in service is not asked again, once for each caller, for a request that fails.
        // The stored token is read first: a later caller may have stored a good one since.
        let mut failed_meanwhile = gate.failures.load(Ordering::SeqCst) != failures_seen;
        let lease_key = format!("connectors.token:{}", conn.id);
        let mine = random_hex(12);
        let started = Instant::now();
        loop {
            // Another thread or process may have stored a token while this one waited.
            let fresh = Connection::load(&*self.backend, &conn.id)?;
            if fresh.is_connected()
                && let Some(t) = usable(self, &fresh.oauth_tokens, &s, stale, now())
            {
                return Ok(t.access_token);
            }
            if std::mem::take(&mut failed_meanwhile)
                && let Some(e) = gate.last.lock().unwrap_or_else(|e| e.into_inner()).clone()
            {
                return Err(e);
            }
            if !fresh.is_connected() {
                return Err(format!("the connection is {}, not connected", fresh.state).into());
            }
            if self
                .backend
                .kv_put_new(&lease_key, &mine, Some(LEASE_TTL.as_millis() as u64))?
            {
                // The lease is ours: nobody else is fetching. Asked once more, in case a token
                // was stored between the read above and the lease.
                let result: Result<String, TokenError> = (|| {
                    let again = Connection::load(&*self.backend, &conn.id)?;
                    if let Some(t) = usable(self, &again.oauth_tokens, &s, stale, now()) {
                        return Ok(t.access_token);
                    }
                    self.fetch_app_token(&again, &s)
                })();
                // Let go of the lease if it is still ours (a lease that expired meanwhile may be
                // another process's now).
                if self.backend.kv_get(&lease_key).ok().flatten().as_deref() == Some(mine.as_str())
                {
                    let _ = self.backend.kv_delete(&lease_key);
                }
                if let Err(e) = &result {
                    *gate.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.clone());
                    gate.failures.fetch_add(1, Ordering::SeqCst);
                }
                return result;
            }
            if started.elapsed() >= WAIT_UP_TO {
                return Err(TokenError::Net(crate::net::NetError::Timeout));
            }
            std::thread::sleep(WAIT_STEP);
        }
    }

    /// One request to the token endpoint, the answer checked and stored.
    fn fetch_app_token(&self, c: &Connection, s: &Settings) -> Result<String, TokenError> {
        // The one place the client secret is read, and only from the sealed credentials.
        let creds = self.credentials(c)?;
        let secret = str_of(&creds, "client_secret");
        if secret.is_empty() {
            return Err("the connection holds no client secret".into());
        }
        let host = authority_host(&s.def).ok_or("the sign-in service has no host")?;
        let cfg = OAuthConfig {
            auth_url: String::new(),
            token_url: token_url(&s.def, &s.tenant),
            client_id: s.client_id.clone(),
            client_secret: secret.to_string(),
            scopes: s.def.scope.to_string(),
            redirect_uri: String::new(),
            extra: vec![],
        };
        // Nothing of the store is held from here until the answer is back.
        let mut t = oauth::client_credentials(&self.client, &cfg, &[host])?;
        let Some((tid, exp)) = claims_of(&t.access_token) else {
            return Err("the sign-in service sent a token that does not name its tenant".into());
        };
        if tid != s.tenant {
            return Err(
                "the sign-in service sent a token for another tenant; it was not kept".into(),
            );
        }
        // What the service said and what the token says: the sooner of the two.
        if let Some(exp) = exp {
            t.expires_at = t.expires_at.min(exp);
        }
        let mut v = t.to_json();
        v["binding"] = json!(s.bind);
        self.store_tokens_text(c, &v.to_string())?;
        Ok(t.access_token)
    }
}

#[cfg(test)]
#[path = "app_only_tests.rs"]
mod tests;
