//! Provider sessions: how a native module of a build makes calls to a provider it brought (D101,
//! N1).
//!
//! A module asks the runtime for a [`Session`] on a connection for one declared purpose
//! ([`Runtime::session`]). The runtime runs the gates the catalogue's providers pass, writes one
//! row to the data flow log and one run, and hands back a session that:
//!
//! - adds the credential itself: the module's request carries none, and a request that names an
//!   authorisation header is refused;
//! - sends through the one hardened client ([`crate::net::Client`]): https, the provider's exact
//!   hosts (and one host the connection pinned, if the provider allows that), public addresses
//!   only, no redirects, the operator's host list;
//! - asks the gates again every 30 seconds, from a fresh read of the connection, so a withdrawn
//!   consent or a revoked connection stops a long session within that time;
//! - holds no database connection, lock or transaction while a request is outside: everything it
//!   reads is read before the request and let go of;
//! - reports a failure as a retry class that maps onto the outcomes of the job runner (D100): a
//!   failure that may pass (a timeout, a 5xx, a 429 with its `Retry-After`) or one that will not.
//!
//! A session never retries by itself: the job that owns the work decides. It also never keeps
//! the credential: it is opened for one request, used and dropped, and every reason a failure
//! carries is cleaned of every secret value the connection holds and of every credential the
//! session put on the wire (a refreshed token, the Base64 of a user name and password).
//!
//! The rate cap and the volume cap are retriable, with the length of their window as the delay:
//! they clear by themselves. A gate that a person closes (consent, revocation, the master switch)
//! is blocked, and a run that ends on it is `retrying`, not `failed`.

use obop_types::DataClass;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::catalog::Provider;
use crate::egress::Refusal;
use crate::model::Connection;
use crate::net::{CallLimits, Client, NetError, Request, Response};
use crate::runtime::Runtime;
use crate::util::{now, parse_http_date, str_of};

/// How often a session asks the gates again.
pub const RECHECK: Duration = Duration::from_secs(30);
/// The longest `Retry-After` a session passes on (a server that asks for more is read as asking
/// for this).
pub const RETRY_AFTER_CEILING: Duration = Duration::from_secs(24 * 3600);

/// What a session is about: data comes in, or data goes out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Inbound,
    Outbound,
}

impl Flow {
    /// The word of the data flow log's `direction`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inbound => "inbound",
            Self::Outbound => "outbound",
        }
    }
}

/// Can a retry succeed? The same two words as D100's `RetryClass`, and meant to convert into it
/// one for one when the job runner is on this branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryClass {
    /// Maybe: a timeout, a 5xx, a rate limit, a store that was busy.
    Retriable,
    /// No: the provider refused for good, the request was wrong, a limit was reached.
    Permanent,
}

/// How much one session may do. A purpose can ask for less than the default or for more, and is
/// cut to the ceiling either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionLimits {
    pub max_calls: u32,
    pub max_bytes: u64,
    pub lifetime: Duration,
}

impl SessionLimits {
    pub const CEILING: SessionLimits = SessionLimits {
        max_calls: 10_000,
        max_bytes: 1024 * 1024 * 1024,
        lifetime: Duration::from_secs(3600),
    };

    pub fn capped(self) -> SessionLimits {
        let c = Self::CEILING;
        SessionLimits {
            max_calls: self.max_calls.min(c.max_calls),
            max_bytes: self.max_bytes.min(c.max_bytes),
            lifetime: self.lifetime.min(c.lifetime),
        }
    }
}

impl Default for SessionLimits {
    fn default() -> Self {
        SessionLimits {
            max_calls: 1_000,
            max_bytes: 64 * 1024 * 1024,
            lifetime: Duration::from_secs(600),
        }
    }
}

/// One thing a native provider may be used for. The provider declares its purposes when the build
/// starts, the consent of an instance covers the classes they name, and a module asks for a
/// session by the purpose's id: it cannot make up a purpose, a class or a direction at the call.
#[derive(Debug, Clone)]
pub struct SessionPurpose {
    /// Stable, lower case: `notices.read`, `photos.fetch`. Written to the data flow log.
    pub id: &'static str,
    /// What it is for, in words a person reading the processing register understands.
    pub description: &'static str,
    pub flow: Flow,
    /// The data classes a session of this purpose may carry (`none` for none of a person).
    pub classes: Vec<DataClass>,
    /// Whether what it carries is personal data: this decides the agreement and the EU rule.
    pub personal_data: bool,
    pub limits: SessionLimits,
    /// The most bytes one [`Session::fetch_bytes`] of this purpose may take (D101, N4, Q159): 5 MiB
    /// unless the purpose asks for more, and never more than 16 MiB. A request for a download cannot
    /// ask for more than this.
    pub fetch_cap: usize,
}

impl SessionPurpose {
    /// A purpose that brings data in.
    pub fn inbound(
        id: &'static str,
        description: &'static str,
        classes: &[DataClass],
        personal_data: bool,
    ) -> Self {
        Self {
            id,
            description,
            flow: Flow::Inbound,
            classes: classes.to_vec(),
            personal_data,
            limits: SessionLimits::default(),
            fetch_cap: crate::fetch::DEFAULT_MAX_BYTES,
        }
    }

    /// A purpose that sends something out and carries no data of a person (D101, Decision 4).
    pub fn outbound(id: &'static str, description: &'static str) -> Self {
        Self {
            id,
            description,
            flow: Flow::Outbound,
            classes: vec![DataClass::None],
            personal_data: false,
            limits: SessionLimits::default(),
            fetch_cap: crate::fetch::DEFAULT_MAX_BYTES,
        }
    }

    pub fn with_limits(mut self, limits: SessionLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Let a download of this purpose be larger than the 5 MiB it gets by default, up to the
    /// 16 MiB ceiling of a call (the answer to Q159 that D101 proposes).
    pub fn with_fetch_cap(mut self, bytes: usize) -> Self {
        self.fetch_cap = bytes.clamp(1, crate::fetch::MAX_BYTES_CEILING);
        self
    }
}

/// A provider whose host depends on the connection (a tenant's own address): the setting of the
/// connection that names it, and the domains it must end in. A value that is not an exact host
/// name below one of the domains is refused when a session opens, so a credential cannot be sent
/// to a host the provider never named by anyone typing a different one into the setting.
#[derive(Debug, Clone)]
pub struct HostPin {
    pub config_key: &'static str,
    pub suffixes: Vec<&'static str>,
}

/// The provider's reading of an answer that it takes for a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classified {
    pub class: RetryClass,
    /// Safe to show: never the body, never a secret (the session cleans it of the secrets it
    /// knows, but only those).
    pub reason: String,
    pub retry_after: Option<Duration>,
}

/// A provider's own classifier: it sees the status, the headers and the body of every answer, and
/// returns `Some` for one that is a failure, whatever its status says; `None` leaves the answer
/// to the standard reading.
pub type Classifier = fn(u16, &[(String, String)], &[u8]) -> Option<Classified>;

/// Why a call failed, in a class that a job can act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// The request was not acceptable (a header, a method, a body that is too big, a host).
    Request,
    /// The session's own limit (calls, bytes, lifetime) was reached, or it had ended.
    Limit,
    /// The provider could not be reached, or did not answer in time.
    Network,
    /// The provider answered with a status that is not a success.
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailureKind,
    pub class: RetryClass,
    /// Safe to show and to store: no secret, no URL, no body.
    pub reason: String,
    /// What the provider asked for, cut to [`RETRY_AFTER_CEILING`].
    pub retry_after: Option<Duration>,
    pub status: Option<u16>,
}

/// Why a session did not open, or a call did not happen or did not succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    /// A gate said no, when the session opened or when it asked again. This is what the job
    /// runner calls a blocked job (`Outcome::Blocked`): nothing failed, a gate is closed.
    Refused(Refusal),
    /// A call failed.
    Failed(Failure),
}

impl SessionError {
    pub fn class(&self) -> RetryClass {
        match self {
            // A store that was busy, and a cap that clears by itself as the hour or the day moves
            // on, are the refusals that a later try may not meet again.
            Self::Refused(Refusal::StoreBusy | Refusal::RateLimited(_) | Refusal::VolumeCap(_)) => {
                RetryClass::Retriable
            }
            Self::Refused(_) => RetryClass::Permanent,
            Self::Failed(f) => f.class,
        }
    }

    /// Is a gate closed, so that the work should wait for a person rather than count a failure?
    /// A busy store and a cap that clears by itself are not: they are retriable.
    pub fn is_blocked(&self) -> bool {
        matches!(self, Self::Refused(_)) && self.class() == RetryClass::Permanent
    }

    /// How long to wait before a retry. For a failed call it is what the provider asked. For a
    /// cap it is the length of the window the cap counts over: the hour of the rate cap, the day
    /// of the volume cap. Both windows roll, so this is the latest the cap can stay.
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::Failed(f) => f.retry_after,
            Self::Refused(Refusal::RateLimited(_)) => Some(Duration::from_secs(3600)),
            Self::Refused(Refusal::VolumeCap(_)) => Some(RETRY_AFTER_CEILING),
            Self::Refused(_) => None,
        }
    }

    /// The reason, safe to show.
    pub fn reason(&self) -> String {
        match self {
            Self::Refused(r) => r.to_string(),
            Self::Failed(f) => f.reason.clone(),
        }
    }
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason())
    }
}

impl std::error::Error for SessionError {}

pub(crate) fn failed(kind: FailureKind, class: RetryClass, reason: &str) -> SessionError {
    SessionError::Failed(Failure {
        kind,
        class,
        reason: reason.to_string(),
        retry_after: None,
        status: None,
    })
}

/// One request of a session. The credential is not part of it.
#[derive(Debug, Clone)]
pub struct CallRequest {
    pub method: &'static str,
    /// An absolute https URL on one of the session's hosts.
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// Opt in to a longer wait or a larger answer than the client's own (cut to 60 seconds and
    /// 16 MiB).
    pub limits: CallLimits,
}

impl CallRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: "GET",
            url: url.into(),
            headers: Vec::new(),
            body: None,
            limits: CallLimits::default(),
        }
    }

    pub fn post(url: impl Into<String>, content_type: &str, body: Vec<u8>) -> Self {
        Self {
            method: "POST",
            url: url.into(),
            headers: vec![("content-type".into(), content_type.into())],
            body: Some(body),
            limits: CallLimits::default(),
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn limits(mut self, limits: CallLimits) -> Self {
        self.limits = limits;
        self
    }
}

/// Headers a module may not set: the session sets them, or the transport does.
const OWNED_HEADERS: [&str; 8] = [
    "authorization",
    "proxy-authorization",
    "cookie",
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "upgrade",
];

/// The hosts a session of `provider` on `conn` may reach: the provider's exact names, and the one
/// host the connection pinned when the provider lets it ([`HostPin`]).
pub fn session_hosts(conn: &Connection, provider: &Provider) -> Result<Vec<String>, Refusal> {
    // An app-only connection is for one tenant, and a value that is not one GUID is refused here:
    // at the open, at every check, and in the connection's test (D101, N2).
    if provider.app_only.is_some() {
        crate::app_only::pin_tenant(conn.cfg("tenant_id")).map_err(Refusal::TenantNotPinned)?;
    }
    let mut hosts: Vec<String> = provider
        .allowed_hosts
        .iter()
        .map(|h| h.to_string())
        .collect();
    if let Some(pin) = &provider.pinned_host {
        let v = conn.cfg(pin.config_key).trim().to_ascii_lowercase();
        if v.is_empty() {
            if hosts.is_empty() {
                return Err(Refusal::HostNotPinned(format!(
                    "the connection has no value for {}",
                    pin.config_key
                )));
            }
        } else if crate::catalog::exact_host(&v)
            && pin.suffixes.iter().any(|s| v.ends_with(&format!(".{s}")))
        {
            hosts.push(v);
        } else {
            return Err(Refusal::HostNotPinned(format!(
                "the value of {} is not a host below {}",
                pin.config_key,
                pin.suffixes.join(" or ")
            )));
        }
    }
    if hosts.is_empty() {
        return Err(Refusal::HostNotPinned("the provider names no host".into()));
    }
    Ok(hosts)
}

/// A session that is open. Dropping it without [`Session::finish`] or [`Session::fail`] records
/// the run as failed.
pub struct Session {
    rt: Arc<Runtime>,
    conn: Connection,
    provider: Provider,
    purpose: SessionPurpose,
    hosts: Vec<String>,
    limits: SessionLimits,
    run: String,
    opened: Instant,
    last_check: Instant,
    recheck: Duration,
    calls: u32,
    bytes: u64,
    /// A gate that said no on a recheck: every later call says the same.
    closed: Option<Refusal>,
    /// What went on the wire as a credential (a token the session had refreshed, the Base64 of a
    /// user name and password): a reason is cleaned of these as well as of what the connection
    /// holds. Never shown, never in `Debug`.
    wire: Vec<String>,
    ended: bool,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("connection", &self.conn.id)
            .field("provider", &self.provider.id)
            .field("purpose", &self.purpose.id)
            .field("calls", &self.calls)
            .finish_non_exhaustive()
    }
}

impl Runtime {
    /// Open a session on `connection` for `purpose`, one of the purposes its provider declares.
    ///
    /// The gates are those of a record flow (docs/CONNECTORS.md 2.2) as far as a call that
    /// carries no record of the instance can meet them: the master switch, the provider's
    /// direction, the connection, an active consent that covers the purpose's classes, the
    /// provider's maximum classes, the connection's class policy (a class the policy denies, a
    /// high-risk class with no recorded acknowledgement), the agreement for personal data, the
    /// EU rule, the provider enabled by an administrator, the hosts, and the rate and volume caps.
    /// A refusal is written to the data flow log with its reason. A session that opens writes
    /// one row to the log, before the first call, and one run; both are written or the session
    /// does not open (D74).
    pub fn session(
        self: &Arc<Self>,
        connection: &str,
        purpose: &str,
    ) -> Result<Session, SessionError> {
        let (conn, provider) = match self.connection(connection) {
            Ok(x) => x,
            Err(e) if obop_storage::fault::Fault::is_transient(&e) => {
                return Err(SessionError::Refused(Refusal::StoreBusy));
            }
            Err(_) => {
                return Err(failed(
                    FailureKind::Request,
                    RetryClass::Permanent,
                    "there is no such connection or provider",
                ));
            }
        };
        let Some(declared) = provider.session_purpose(purpose).cloned() else {
            // Logged: a module that asks for a purpose the provider never declared is a mistake an
            // operator may want to see.
            let r = Refusal::UnknownPurpose(purpose.chars().take(64).collect());
            self.egress.log(
                &conn,
                if provider.can_receive() {
                    "inbound"
                } else {
                    "outbound"
                },
                &format!("session:{}", purpose.chars().take(64).collect::<String>()),
                0,
                &[],
                &[],
                "session",
                "",
                "refused",
                &r.to_string(),
            );
            return Err(SessionError::Refused(r));
        };
        let model = format!("session:{}", declared.id);
        let at = now();
        let gated = self
            .egress
            .authorise_session(&conn, &provider, &declared, true, at)
            .and_then(|()| session_hosts(&conn, &provider));
        let hosts = match gated {
            Ok(h) => h,
            Err(r) => {
                if r != Refusal::StoreBusy {
                    self.egress.log(
                        &conn,
                        declared.flow.as_str(),
                        &model,
                        0,
                        &[],
                        &[],
                        "session",
                        "",
                        "refused",
                        &r.to_string(),
                    );
                }
                return Err(SessionError::Refused(r));
            }
        };
        // Written before the first call, and both or none: a session that cannot be recorded does
        // not start. The run goes first and the row of the log second, because the log row is the
        // one that counts against the rate cap and the one an auditor reads: a session that
        // stops at the second write leaves no released row behind, only a run that is taken
        // away again (and, if even that is refused, one that is closed as retrying).
        let run = self
            .try_start_run(&conn, declared.flow.as_str(), "session")
            .map_err(|_| SessionError::Refused(Refusal::StoreBusy))?;
        if self
            .egress
            .try_log(
                &conn,
                declared.flow.as_str(),
                &model,
                0,
                &[],
                &[],
                "session",
                "",
                "released",
                "",
            )
            .is_err()
        {
            self.discard_run(&run);
            return Err(SessionError::Refused(Refusal::StoreBusy));
        }
        let limits = declared.limits.capped();
        Ok(Session {
            rt: self.clone(),
            conn,
            provider,
            purpose: declared,
            hosts,
            limits,
            run,
            opened: Instant::now(),
            last_check: Instant::now(),
            recheck: RECHECK,
            calls: 0,
            bytes: 0,
            closed: None,
            wire: Vec::new(),
            ended: false,
        })
    }

    /// The headers that carry the connection's credential, built from what the sealed credentials
    /// hold. Opened for one request and dropped with it.
    fn session_auth(
        &self,
        conn: &Connection,
        provider: &Provider,
        stale: Option<&str>,
    ) -> Result<Vec<(String, String)>, AuthFailure> {
        match provider.auth_kind {
            "none" => Ok(vec![]),
            "api_key" | "bearer_token" => {
                let creds = self.credentials(conn).map_err(AuthFailure::text)?;
                let key = str_of(&creds, "api_key");
                if key.is_empty() {
                    return Err(AuthFailure::permanent("the connection holds no key"));
                }
                let name = match conn.cfg("header_name") {
                    "" => provider.api_key_header,
                    n => n,
                };
                Ok(vec![if name.is_empty() {
                    ("authorization".into(), format!("Bearer {key}"))
                } else {
                    (name.to_string(), key.to_string())
                }])
            }
            "basic" => {
                use base64::Engine as _;
                let creds = self.credentials(conn).map_err(AuthFailure::text)?;
                let (user, pass) = (str_of(&creds, "username"), str_of(&creds, "password"));
                if user.is_empty() {
                    return Err(AuthFailure::permanent("the connection holds no user name"));
                }
                let token = base64::engine::general_purpose::STANDARD
                    .encode(format!("{user}:{pass}").as_bytes());
                Ok(vec![("authorization".into(), format!("Basic {token}"))])
            }
            "oauth2" => Ok(vec![(
                "authorization".into(),
                format!(
                    "Bearer {}",
                    self.access_token_typed(conn).map_err(AuthFailure::token)?
                ),
            )]),
            // The application signs in as itself (D101, N2). `stale` is the token a call was just
            // refused with: a new one is fetched, once, however many sessions were refused.
            "oauth2_app" => Ok(vec![(
                "authorization".into(),
                format!(
                    "Bearer {}",
                    self.app_token(conn, provider, stale)
                        .map_err(AuthFailure::token)?
                ),
            )]),
            _ => Err(AuthFailure::permanent(
                "the provider's way of signing in is not one a session can use",
            )),
        }
    }

    /// Every secret value the connection holds, for cleaning a reason of them. A value shorter
    /// than 4 characters is not cleaned: it would blank out ordinary words.
    fn secret_values(&self, conn: &Connection) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(creds) = self.credentials(conn) {
            for v in creds.values() {
                if let Some(s) = v.as_str().filter(|s| s.chars().count() >= 4) {
                    out.push(s.to_string());
                }
            }
        }
        if !conn.oauth_tokens.is_empty()
            && let Ok(text) = self
                .secrets
                .open(crate::runtime::PURPOSE_OAUTH, &conn.oauth_tokens)
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
        {
            for k in ["access_token", "refresh_token"] {
                if let Some(s) = v[k].as_str().filter(|s| s.chars().count() >= 4) {
                    out.push(s.to_string());
                }
            }
        }
        out
    }
}

/// Why the credential could not be put on a request.
#[derive(Debug)]
pub(crate) enum AuthFailure {
    /// The store was busy: a later try may meet it again.
    Busy,
    Failed {
        kind: FailureKind,
        class: RetryClass,
        reason: String,
        status: Option<u16>,
        retry_after: Option<Duration>,
    },
}

impl AuthFailure {
    fn permanent(reason: &str) -> Self {
        Self::Failed {
            kind: FailureKind::Request,
            class: RetryClass::Permanent,
            reason: reason.into(),
            status: None,
            retry_after: None,
        }
    }

    /// A text from the runtime: a busy store is `Busy`, anything else will not pass.
    fn text(e: String) -> Self {
        if obop_storage::fault::Fault::is_transient(&e) {
            Self::Busy
        } else {
            Self::permanent(&e)
        }
    }

    /// A refresh that failed: a token endpoint that timed out, that answered 5xx or 429, or that
    /// said `temporarily_unavailable` may pass; one that refused the grant (`invalid_grant`) will
    /// not.
    fn token(e: crate::oauth::TokenError) -> Self {
        use crate::oauth::TokenError as T;
        let class = if e.is_retriable() {
            RetryClass::Retriable
        } else {
            RetryClass::Permanent
        };
        let reason = e.to_string();
        match e {
            T::Other(text) => Self::text(text),
            T::Net(_) => Self::Failed {
                kind: if class == RetryClass::Retriable {
                    FailureKind::Network
                } else {
                    FailureKind::Request
                },
                class,
                reason,
                status: None,
                retry_after: None,
            },
            T::Refused {
                status, headers, ..
            } => Self::Failed {
                kind: FailureKind::Status,
                class,
                reason,
                status: Some(status),
                retry_after: if class == RetryClass::Retriable {
                    retry_after_of(&headers)
                } else {
                    None
                },
            },
        }
    }
}

/// `text` with every secret value replaced, and cut to 200 characters.
pub(crate) fn clean(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    // Longest first, so that a secret that holds another is replaced whole.
    let mut s: Vec<&String> = secrets.iter().collect();
    s.sort_by_key(|x| std::cmp::Reverse(x.len()));
    for secret in s {
        out = out.replace(secret.as_str(), "[secret]");
    }
    out.chars().take(200).collect()
}

fn retry_after_of(headers: &[(String, String)]) -> Option<Duration> {
    let v = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("retry-after"))?
        .1
        .trim()
        .to_string();
    let secs = match v.parse::<u64>() {
        Ok(n) => n,
        Err(_) => parse_http_date(&v)?.saturating_sub(now()),
    };
    Some(Duration::from_secs(secs).min(RETRY_AFTER_CEILING))
}

/// The standard reading of an answer that no classifier took: `None` for a success.
fn standard(status: u16, headers: &[(String, String)]) -> Option<Failure> {
    if (200..300).contains(&status) {
        return None;
    }
    let retriable = matches!(status, 408 | 425 | 429) || status >= 500;
    Some(Failure {
        kind: FailureKind::Status,
        class: if retriable {
            RetryClass::Retriable
        } else {
            RetryClass::Permanent
        },
        reason: match status {
            401 | 403 => format!("the provider refused the credential (HTTP {status})"),
            404 => "the provider has no such thing (HTTP 404)".to_string(),
            429 => "the provider asked to slow down (HTTP 429)".to_string(),
            _ => format!("the provider answered HTTP {status}"),
        },
        // A delay comes only with a status that may pass: a server that says "wait" about a 404
        // is not asking anything.
        retry_after: if retriable {
            retry_after_of(headers)
        } else {
            None
        },
        status: Some(status),
    })
}

impl Session {
    pub fn connection(&self) -> &str {
        &self.conn.id
    }

    pub fn purpose(&self) -> &str {
        self.purpose.id
    }

    pub fn calls(&self) -> u32 {
        self.calls
    }

    /// The hosts this session may reach.
    pub fn hosts(&self) -> &[String] {
        &self.hosts
    }

    /// Ask the gates again at most every `every` (never less often than the 30 seconds of
    /// [`RECHECK`]): a way to tighten the interval, for a long call that a person is waiting on.
    pub fn recheck_every(&mut self, every: Duration) {
        self.recheck = every.min(RECHECK);
    }

    /// One call; an answer that is not a success is an error, read by the provider's classifier
    /// and then by the standard reading (HTTP 408, 425, 429 and 5xx may pass, the rest will not).
    pub fn call(&mut self, req: CallRequest) -> Result<Response, SessionError> {
        let reply = self.exchange(req)?;
        self.judge(reply)
    }

    /// Read an answer that [`Session::exchange`] returned: `Ok` for a success, the failure for
    /// any other, by the provider's classifier and then by the standard rule. A reader that looks
    /// at a status first (a 410 that means "start again") and leaves the rest to this gets the
    /// same failures as [`Session::call`].
    pub(crate) fn judge(&self, reply: Response) -> Result<Response, SessionError> {
        // The provider's classifier speaks first, and only to say that an answer is a failure
        // (the status of a body that carries an error says 200, as some services do). Anything
        // it leaves alone is read by the standard rule.
        let verdict = match self
            .provider
            .classifier
            .and_then(|c| c(reply.status, &reply.headers, &reply.body))
        {
            Some(c) => Some(Failure {
                kind: FailureKind::Status,
                class: c.class,
                reason: c.reason,
                retry_after: c
                    .retry_after
                    .or_else(|| retry_after_of(&reply.headers))
                    .map(|d| d.min(RETRY_AFTER_CEILING)),
                status: Some(reply.status),
            }),
            None => standard(reply.status, &reply.headers),
        };
        match verdict {
            None => Ok(reply),
            Some(mut f) => {
                // The reason is cleaned of every secret the connection holds, whoever wrote it.
                f.reason = clean(&f.reason, &self.secrets());
                Err(SessionError::Failed(f))
            }
        }
    }

    /// One call whose answer is returned whatever its status is: the status is the module's to
    /// read (a 404 that means "there is none", a 304 that means "unchanged"). Everything that
    /// stops the call from happening or from being answered is still an error.
    pub fn exchange(&mut self, req: CallRequest) -> Result<Response, SessionError> {
        self.exchange_via(
            req,
            &mut |client, request, limits| client.send_with(request, limits),
            &|r: &Response| (r.status, r.body.len() as u64),
            &|| 0,
        )
    }

    /// The one path of a call, whatever way its answer is read: the limits and the gates of the
    /// session, the credential, the one repeat after a 401 of an app-only provider, the hardened
    /// client. `send` makes the request and reads the answer (all at once, or in chunks, D101
    /// N4), and `measure` says the status and the number of bytes the answer brought, which the
    /// session counts against its own limit. `send` runs once per attempt. `partial` says how
    /// many bytes the last attempt took before it failed with an error (a body that ran past the
    /// cap, a read that timed out): they are counted too, so that a provider that keeps sending
    /// bodies that are too large cannot read past the session's byte limit.
    pub(crate) fn exchange_via<R>(
        &mut self,
        req: CallRequest,
        send: &mut dyn FnMut(&Client, Request<'_>, CallLimits) -> Result<R, NetError>,
        measure: &dyn Fn(&R) -> (u16, u64),
        partial: &dyn Fn() -> u64,
    ) -> Result<R, SessionError> {
        if self.ended {
            return Err(failed(
                FailureKind::Limit,
                RetryClass::Permanent,
                "the session has ended",
            ));
        }
        if let Some(r) = &self.closed {
            return Err(SessionError::Refused(r.clone()));
        }
        if self.calls >= self.limits.max_calls {
            return Err(failed(
                FailureKind::Limit,
                RetryClass::Permanent,
                "the session reached its limit of calls",
            ));
        }
        if self.bytes >= self.limits.max_bytes {
            return Err(failed(
                FailureKind::Limit,
                RetryClass::Permanent,
                "the session reached its limit of bytes",
            ));
        }
        if self.opened.elapsed() >= self.limits.lifetime {
            return Err(failed(
                FailureKind::Limit,
                RetryClass::Permanent,
                "the session reached its lifetime; open a new one",
            ));
        }
        self.check_request(&req)?;
        if self.last_check.elapsed() >= self.recheck {
            self.ask_the_gates_again()?;
        }
        // Everything that reads or writes the store is done before the request leaves, and none
        // of it is held: the request waits on the network with no connection, lock or
        // transaction of the store in hand.
        let mut req = req;
        // An OAuth token is read again for every call: another session, or this one a call ago,
        // may have refreshed it, and a refresh token that rotates is spent by the first use. The
        // token of an application that signs in as itself is read again for the same reason.
        let app_only = self.provider.auth_kind == "oauth2_app";
        let oauth = app_only || self.provider.auth_kind == "oauth2";
        if app_only && let Err(e) = self.rt.client.check_shape(&req.url, &self.hosts) {
            // A token is not asked for, from the sign-in service, for a call that could never be
            // sent: the address is judged before the credential is made (D101, N2).
            return Err(failed(
                FailureKind::Request,
                RetryClass::Permanent,
                &clean(&e.to_string(), &self.secrets()),
            ));
        }
        // The token a 401 refused: the repeat does not use it again (D101, N2).
        let mut stale: Option<String> = None;
        loop {
            let repeat_possible = app_only && stale.is_none();
            if oauth {
                self.reload_tokens()?;
            }
            let auth = match self
                .rt
                .session_auth(&self.conn, &self.provider, stale.as_deref())
            {
                Ok(h) => {
                    if oauth {
                        // The call may have refreshed the token and stored the new pair.
                        self.reload_tokens()?;
                    }
                    self.remember(&h);
                    h
                }
                Err(AuthFailure::Busy) => return Err(SessionError::Refused(Refusal::StoreBusy)),
                Err(AuthFailure::Failed {
                    kind,
                    class,
                    reason,
                    status,
                    retry_after,
                }) => {
                    return Err(SessionError::Failed(Failure {
                        kind,
                        class,
                        reason: clean(&reason, &self.secrets()),
                        retry_after,
                        status,
                    }));
                }
            };
            let used = auth
                .iter()
                .find(|(k, _)| k == "authorization")
                .and_then(|(_, v)| v.strip_prefix("Bearer "))
                .map(str::to_string);
            let mut headers = req.headers.clone();
            headers.extend(auth);
            // The body is kept for the one repeat that a 401 may cause.
            let body = if repeat_possible {
                req.body.clone()
            } else {
                req.body.take()
            };
            self.calls += 1;
            let sent = send(
                &self.rt.client,
                Request {
                    method: req.method,
                    url: &req.url,
                    headers,
                    body,
                    allowed_hosts: &self.hosts,
                },
                req.limits,
            );
            match sent {
                Ok(r) => {
                    let (status, size) = measure(&r);
                    self.bytes += size;
                    if status == 401
                        && repeat_possible
                        && used.is_some()
                        && self.calls < self.limits.max_calls
                        && self.bytes < self.limits.max_bytes
                    {
                        // The token was refused: it may have been revoked or have ended early.
                        // One new token, one repeat; a second 401 is the module's to read.
                        stale = used;
                        continue;
                    }
                    return Ok(r);
                }
                Err(e) => {
                    self.bytes += partial();
                    use crate::net::NetError::*;
                    let (kind, class) = match &e {
                        Timeout | Transport(_) | Resolve(_) => {
                            (FailureKind::Network, RetryClass::Retriable)
                        }
                        BadUrl(_) | HostNotAllowed(_) | BlockedAddress(_) | Redirect(_) => {
                            (FailureKind::Request, RetryClass::Permanent)
                        }
                        TooLarge(_) => (FailureKind::Limit, RetryClass::Permanent),
                    };
                    // Cleaned like every other reason: the text of a network error is the
                    // transport's.
                    return Err(failed(kind, class, &clean(&e.to_string(), &self.secrets())));
                }
            }
        }
    }

    /// Can the session make one more call without meeting its own limit (calls, bytes, lifetime)?
    /// A reader that works through many pages asks this before each one, so that it stops with
    /// its progress kept rather than on a failure.
    pub fn has_room(&self) -> bool {
        // A gate that closed is not a limit: the next call says so, as a refusal.
        self.calls < self.limits.max_calls
            && self.bytes < self.limits.max_bytes
            && self.opened.elapsed() < self.limits.lifetime
    }

    /// What a download of this session may be at most (D101, N4): the purpose's cap.
    pub(crate) fn fetch_cap(&self) -> usize {
        self.purpose
            .fetch_cap
            .clamp(1, crate::fetch::MAX_BYTES_CEILING)
    }

    /// Does this session bring data in? A download is an inbound flow.
    pub(crate) fn is_inbound(&self) -> bool {
        self.purpose.flow == Flow::Inbound
    }

    /// Does the provider's own classifier call this answer a failure, whatever its status says?
    pub(crate) fn classifier_fails(&self, reply: &Response) -> bool {
        self.provider
            .classifier
            .and_then(|c| c(reply.status, &reply.headers, &reply.body))
            .is_some()
    }

    /// `text` cleaned of every secret this session can name, and cut to 200 characters.
    pub(crate) fn clean_text(&self, text: &str) -> String {
        clean(text, &self.secrets())
    }

    /// The blob store of the instance (D60), through the dispatcher the runtime serves. A build
    /// without one (no module is registered against a store) cannot download.
    pub(crate) fn blob_store(&self) -> Result<Arc<dyn obop_storage::blob::Blobs>, SessionError> {
        match self.rt.dispatcher().map(|d| d.blob_service()) {
            Ok(Some(svc)) => Ok(svc.blobs()),
            _ => Err(failed(
                FailureKind::Request,
                RetryClass::Permanent,
                "this instance has no blob store to keep a download in",
            )),
        }
    }

    /// Every secret this session can name: what the connection holds and what it has sent.
    fn secrets(&self) -> Vec<String> {
        let mut v = self.rt.secret_values(&self.conn);
        v.extend(self.wire.iter().cloned());
        v
    }

    /// Keep the values of the credential headers just built (and what follows `Bearer ` or
    /// `Basic `), so that a reason is cleaned of them.
    fn remember(&mut self, headers: &[(String, String)]) {
        for (_, v) in headers {
            let bare = v
                .strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("Basic "))
                .unwrap_or(v.as_str());
            for x in [v.as_str(), bare] {
                if x.chars().count() >= 4 && !self.wire.iter().any(|w| w == x) {
                    self.wire.push(x.to_string());
                }
            }
        }
    }

    /// Read the connection's tokens again, and nothing else: the gates are asked on their own
    /// schedule, the tokens are asked at every call. A connection whose tokens were cleared (a
    /// revocation) stops here at once.
    fn reload_tokens(&mut self) -> Result<(), SessionError> {
        match Connection::load(&*self.rt.backend, &self.conn.id) {
            Ok(c) => {
                self.conn.oauth_tokens = c.oauth_tokens;
                Ok(())
            }
            Err(e) if obop_storage::fault::Fault::is_transient(&e) => {
                Err(SessionError::Refused(Refusal::StoreBusy))
            }
            Err(_) => {
                let r = Refusal::NotConnected("gone".into());
                self.closed = Some(r.clone());
                Err(SessionError::Refused(r))
            }
        }
    }

    fn check_request(&self, req: &CallRequest) -> Result<(), SessionError> {
        let bad = |why: &str| Err(failed(FailureKind::Request, RetryClass::Permanent, why));
        let allowed: &[&str] = match self.purpose.flow {
            Flow::Inbound => &["GET", "HEAD", "POST"],
            Flow::Outbound => &["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"],
        };
        if !allowed.contains(&req.method) {
            return bad("this method is not one a session of this purpose may use");
        }
        for (k, v) in &req.headers {
            let name = k.to_ascii_lowercase();
            let credential_header = |h: &str| !h.is_empty() && name == h.to_ascii_lowercase();
            if OWNED_HEADERS.contains(&name.as_str())
                || credential_header(self.provider.api_key_header)
                || credential_header(self.conn.cfg("header_name"))
            {
                return bad(
                    "a request does not set a header that carries a credential or the transport's own",
                );
            }
            if k.is_empty() || v.contains(['\r', '\n']) || k.contains(['\r', '\n', ':', ' ']) {
                return bad("a header has a line break or a bad name");
            }
        }
        Ok(())
    }

    /// The gates again, from a fresh read of the connection.
    fn ask_the_gates_again(&mut self) -> Result<(), SessionError> {
        let conn = match Connection::load(&*self.rt.backend, &self.conn.id) {
            Ok(c) => c,
            Err(e) if obop_storage::fault::Fault::is_transient(&e) => {
                // Not a refusal of the flow: try again at the next call.
                return Err(SessionError::Refused(Refusal::StoreBusy));
            }
            Err(_) => {
                let r = Refusal::NotConnected("gone".into());
                self.closed = Some(r.clone());
                return Err(SessionError::Refused(r));
            }
        };
        let verdict = self
            .rt
            .egress
            .authorise_session(&conn, &self.provider, &self.purpose, false, now())
            .and_then(|()| session_hosts(&conn, &self.provider));
        match verdict {
            Ok(hosts) => {
                self.conn = conn;
                self.hosts = hosts;
                self.last_check = Instant::now();
                Ok(())
            }
            Err(Refusal::StoreBusy) => Err(SessionError::Refused(Refusal::StoreBusy)),
            Err(r) => {
                self.closed = Some(r.clone());
                self.rt.egress.log(
                    &self.conn,
                    self.purpose.flow.as_str(),
                    &format!("session:{}", self.purpose.id),
                    0,
                    &[],
                    &[],
                    "session",
                    "",
                    "refused",
                    &r.to_string(),
                );
                Err(SessionError::Refused(r))
            }
        }
    }

    /// End the session: `records` is what the module took in (or sent), for the run and for the
    /// connection's volume cap.
    pub fn finish(mut self, records: usize) {
        self.ended = true;
        self.rt
            .finish_run(&self.run, "succeeded", records, 0, 0, "");
    }

    /// End the session with part of the work done: the run is `partial` and says why.
    pub fn finish_partial(mut self, records: usize, why: &str) {
        self.ended = true;
        let secrets = self.secrets();
        self.rt
            .finish_run(&self.run, "partial", records, 0, 0, &clean(why, &secrets));
    }

    /// End the session with a failure. A failure that may pass is `retrying`, one that will not is
    /// `failed`; five failed runs in a row stop the connection until someone has looked, as for
    /// every other flow. A gate that closed during the session (a withdrawn consent, a
    /// revocation) is not a failure of the connection and is recorded as `retrying` too, with
    /// the reason: the work waits for the gate, and it does not count towards the five.
    pub fn fail(self, err: &SessionError) {
        self.fail_after(err, 0);
    }

    /// As [`Session::fail`], for a session that took `records` in before it failed (a pull that
    /// read pages and then met a 429): the run says how many, because the volume cap of the
    /// connection sums what runs took in, whatever way they ended.
    pub fn fail_after(mut self, err: &SessionError, records: usize) {
        self.ended = true;
        let secrets = self.secrets();
        let status = if err.is_blocked() || err.class() == RetryClass::Retriable {
            "retrying"
        } else {
            "failed"
        };
        self.rt.finish_run(
            &self.run,
            status,
            records,
            0,
            0,
            &clean(&err.reason(), &secrets),
        );
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.ended {
            self.rt.finish_run(
                &self.run,
                "failed",
                0,
                0,
                0,
                "the session ended without a result",
            );
        }
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
