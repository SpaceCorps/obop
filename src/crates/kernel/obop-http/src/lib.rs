//! REST surface (axum) over the one `Dispatcher`. Only this crate depends on axum (D29).
//!
//! `POST /api/{model}/{command}` with a JSON body, `GET /api/commands`, and
//! `POST /api/approve/{plan_id}`. Authentication is a bearer token resolved by the caller.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{any, get, post},
};
use obop_commands::{Authenticator, CallError, Dispatcher, Principal, Surface, Value, errors};
use serde_json::{Value as J, json};
use std::sync::Arc;

mod accounts;
mod addr;
pub mod apart;
pub mod blobs;
mod brand;
pub mod community;
pub mod connectors;
pub mod cors;
mod document;
pub mod drive;
pub mod literal;
pub mod mcp;
pub mod mfa;
pub mod oauth;
mod transcription;
/// OpenAPI generation shared by the instance and control plane.
pub mod openapi {
    pub use obop_http_openapi::{
        describe_brand, describe_commands, describe_oauth, describe_plans, instance, platform,
    };
}
mod observations;
pub mod ops;
pub(crate) mod passkeys;
pub mod passthrough;
pub mod payments;
pub mod plane_counts;
pub mod public;
pub mod public_urls;
pub mod routes;
mod setup;
use obop_http_session as shared;
pub mod shell;
mod sign;
use obop_http_signing::sign_page;
pub use obop_http_signing::sign_text;
pub(crate) mod sso;
mod stream;
pub mod website;

#[cfg(test)]
mod auth_platform_login_tests;
#[cfg(test)]
mod error_tests;
#[cfg(test)]
mod passthrough_tests;
mod platform_account;
pub mod platform_billing;
pub mod platform_google;
use platform_google::{Proof, Provider};
#[cfg(test)]
mod platform_health_tests;
#[cfg(test)]
mod route_keys_tests;
#[cfg(test)]
mod serve_tests;
#[cfg(test)]
mod stream_tests;

pub struct HttpState {
    dispatcher: Arc<Dispatcher>,
    auth: Arc<dyn Authenticator>,
    /// Vaults and MCP sessions live in the storage backend, shared by every server process.
    shared: Arc<shared::SharedState>,
    mcp: mcp::McpState,
    /// The OAuth authorization server (D64); `None` when the authenticator cannot issue its tokens.
    oauth: Option<Arc<obop_oauth::OAuth>>,
    /// Take the client address from `X-Forwarded-For` (behind a proxy you control).
    trust_proxy: std::sync::atomic::AtomicBool,
    /// The connectors engines, set once by the composition root (webhooks, OAuth redirect).
    connectors: std::sync::OnceLock<Arc<obop_connectors::Runtime>>,
    /// The payment module's webhook door (`/hooks/pay/{provider}`), set by the composition root.
    payments: std::sync::OnceLock<Arc<dyn obop_commands::PaymentHooks>>,
    /// The Google Drive the back office may browse, set by the composition root when one is
    /// connected (`OBOP_GDRIVE_BROWSE_REFRESH_TOKEN`).
    drive: std::sync::OnceLock<Arc<dyn drive::DriveSource>>,
    /// Where the back office is served (`/` or the admin prefix), for the page the sign-in with an
    /// outside provider ends on.
    back_office: std::sync::OnceLock<String>,
    /// Counters, caches and access rule of `/healthz`, `/readyz` and `/metrics` (D67).
    ops: ops::Ops,
    /// Browser origins allowed to call `/api` from another origin (D68); empty means none.
    cors: cors::Cors,
    /// The instance default language (`OBOP_DEFAULT_LANGUAGE`), added to the served back office
    /// shell for the screens that come before sign-in; set once by the composition root.
    default_language: std::sync::OnceLock<&'static str>,
    /// What this process remembers of the Microsoft sign-in provider (D91): caches only.
    sso: sso::Cache,
    /// The same for Google (D125): its keys, so the two key sets do not push each other out.
    google: sso::Cache,
    /// Where the browser is sent after the Microsoft round trip: the root of this origin, or the
    /// back office's own address under a public site. Set by the composition root, never by a
    /// request.
    sso_return: std::sync::OnceLock<String>,
    /// The log line about a post to the signer door that was refused for its origin (D92).
    sign_origin_log: sign::OriginLog,
    /// The module route trees (D102 R1), set once by the composition root.
    routes: std::sync::OnceLock<routes::Mounted>,
    /// Set by `public::router`: this process answers visitors with the public website and shop.
    public_site: std::sync::OnceLock<()>,
}

impl HttpState {
    /// The state with the default `/mcp` configuration. It reads no environment variable, so a
    /// test that builds its server with it behaves the same whatever the shell exports (O40);
    /// `obop serve` uses [`HttpState::from_env`].
    pub fn new(dispatcher: Arc<Dispatcher>, auth: Arc<dyn Authenticator>) -> Arc<Self> {
        Self::with_mcp(dispatcher, auth, mcp::McpConfig::default())
    }

    /// As `new`, with the `/mcp` configuration (`OBOP_PUBLIC_URL`, `OBOP_ALLOWED_ORIGINS`,
    /// `OBOP_MCP_RATE_PER_MINUTE`) and the authorization server's (`OBOP_OAUTH_MOBILE_SCHEMES`,
    /// L10) read from the environment: the server's own start.
    pub fn from_env(dispatcher: Arc<Dispatcher>, auth: Arc<dyn Authenticator>) -> Arc<Self> {
        Self::with_configs(
            dispatcher,
            auth,
            mcp::McpConfig::from_env(),
            obop_oauth::OAuthConfig::from_env(),
        )
    }

    /// As `new`, with explicit limits and origin allow-list for `/mcp` (tests, embedding).
    pub fn with_mcp(
        dispatcher: Arc<Dispatcher>,
        auth: Arc<dyn Authenticator>,
        mcp: mcp::McpConfig,
    ) -> Arc<Self> {
        Self::with_configs(dispatcher, auth, mcp, obop_oauth::OAuthConfig::default())
    }

    /// As `with_mcp`, with the configuration of the authorization server too (L10: the operator's
    /// list of mobile apps, `OBOP_OAUTH_MOBILE_SCHEMES`, read by `from_env`).
    pub fn with_configs(
        dispatcher: Arc<Dispatcher>,
        auth: Arc<dyn Authenticator>,
        mcp: mcp::McpConfig,
        oauth_config: obop_oauth::OAuthConfig,
    ) -> Arc<Self> {
        let shared = shared::SharedState::for_dispatcher(&dispatcher);
        let cimd = oauth_config
            .cimd_hosts
            .is_some()
            .then_some(oauth_config.cimd_allow_loopback);
        let oauth = obop_oauth::OAuth::new(shared.backend.clone(), auth.clone(), oauth_config);
        // Client ID Metadata Documents (E7i) are read only where the operator listed hosts.
        if let (Some(o), Some(loopback)) = (&oauth, cimd) {
            o.set_cimd_fetcher(oauth::cimd_fetcher(loopback));
        }
        Arc::new(Self {
            dispatcher,
            auth,
            oauth,
            trust_proxy: std::sync::atomic::AtomicBool::new(false),
            cors: cors::Cors::new(&mcp.allowed_origins),
            mcp: mcp::McpState::new(mcp, shared.clone()),
            shared,
            connectors: std::sync::OnceLock::new(),
            payments: std::sync::OnceLock::new(),
            drive: std::sync::OnceLock::new(),
            back_office: std::sync::OnceLock::new(),
            ops: ops::Ops::new(),
            default_language: std::sync::OnceLock::new(),
            sso: sso::Cache::default(),
            google: sso::Cache::default(),
            sso_return: std::sync::OnceLock::new(),
            sign_origin_log: sign::OriginLog::default(),
            routes: std::sync::OnceLock::new(),
            public_site: std::sync::OnceLock::new(),
        })
    }

    /// For tests: replace the clock (seconds) and the sink of the line this server writes about a
    /// post to the signer door that was refused for its origin (at most one every sixty seconds
    /// of that clock, D92). False when it was set before. The default is the time since the server
    /// started on a monotonic clock, and standard error.
    pub fn set_sign_origin_log(
        &self,
        clock: impl Fn() -> u64 + Send + Sync + 'static,
        sink: impl Fn(&str) + Send + Sync + 'static,
    ) -> bool {
        self.sign_origin_log.set_hooks(clock, sink)
    }

    /// Why a limited session is refused: it owes a new password (an administrator reset it) or
    /// two-factor enrolment.
    pub(crate) fn limited_rejection(&self, p: &Principal) -> AuthRejection {
        let owes_password = self
            .auth
            .mfa()
            .and_then(|m| m.status(p).ok())
            .is_some_and(|s| s["password_change_required"] == true);
        if owes_password {
            AuthRejection::PasswordChangeRequired
        } else {
            AuthRejection::MfaEnrolmentRequired
        }
    }

    /// Key the rate limits of the OAuth endpoints on the last `X-Forwarded-For` entry.
    pub fn set_trust_proxy(&self, on: bool) {
        self.trust_proxy
            .store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// The language the sign-in screens of the served back office start in (`OBOP_DEFAULT_LANGUAGE`,
    /// from `shell::parse` or `shell::from_env`). Call before `router`; `None` leaves the shell as built.
    pub fn set_default_language(&self, language: Option<&'static str>) {
        if let Some(l) = language {
            let _ = self.default_language.set(l);
        }
    }

    /// The default language the served shell carries, if one was set.
    pub fn default_language(&self) -> Option<&'static str> {
        self.default_language.get().copied()
    }

    /// Where the back office is when it is not at `/`: the browser comes back from Microsoft to
    /// `<prefix>/` (the prefix of `--public-site`, one safe path segment such as `/admin`).
    pub fn set_sso_return_prefix(&self, prefix: &str) {
        if public::admin_prefix_ok(prefix) {
            let _ = self.sso_return.set(format!("{prefix}/"));
        }
    }

    pub(crate) fn sso_return(&self) -> &str {
        self.sso_return.get().map_or("/", String::as_str)
    }

    /// Who may read `/metrics` (D67). The default is nobody: the route answers 404.
    pub fn set_metrics_access(&self, access: ops::MetricsAccess) {
        self.ops.set_access(access);
    }

    /// The PostgreSQL server behind the database, for the WAL archive series of `/metrics` (D73).
    pub fn set_server_info(&self, info: Arc<dyn obop_ops::pgadmin::ServerInfo>) {
        self.ops.set_server_info(info);
    }

    /// Serve the payment providers' webhook door.
    pub fn set_payments(&self, hooks: Arc<dyn obop_commands::PaymentHooks>) {
        let _ = self.payments.set(hooks);
    }

    /// Let the back office browse a Google Drive and import files from it.
    pub fn set_drive(&self, source: Arc<dyn drive::DriveSource>) {
        let _ = self.drive.set(source);
    }

    /// Where the back office is served: `/` or the admin prefix such as `/admin`.
    pub fn set_back_office_path(&self, path: &str) {
        let _ = self.back_office.set(path.to_string());
    }

    /// Serve the connectors' public doors (`/hooks/in/{id}`, `/oauth/callback`).
    pub fn set_connectors(&self, rt: Arc<obop_connectors::Runtime>) {
        let _ = self.connectors.set(rt);
    }

    /// One vault per bearer token, so mask tokens are stable inside a session (D40); it lives in
    /// the shared store, so the same token works on any server process. A session limited to
    /// two-factor enrolment (D53) is refused here with 403 `mfa_enrolment_required`.
    fn auth(&self, h: &HeaderMap) -> Result<(Principal, shared::VaultRef), AuthRejection> {
        self.auth_for(h, false)
    }

    /// As `auth`, for the routes a mobile app uses (the commands, the metadata and the OpenAPI
    /// document): the access token of a mobile app, which is bound to `<base>/api`, is accepted
    /// there and nowhere else. The account routes (`/api/auth/*`), the approval of a proposal and
    /// the blob routes stay on `auth`, which refuses every token that carries an audience.
    fn auth_api(&self, h: &HeaderMap) -> Result<(Principal, shared::VaultRef), AuthRejection> {
        self.auth_for(h, true)
    }

    fn auth_for(
        &self,
        h: &HeaderMap,
        mobile_ok: bool,
    ) -> Result<(Principal, shared::VaultRef), AuthRejection> {
        let token = h
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(AuthRejection::Unauthorized)?;
        let Some((p, audience)) = self.auth.resolve_with_audience(token) else {
            return self.service_door(token, mobile_ok);
        };
        // A token issued by the OAuth flow is for one resource only (RFC 8707, D64): /mcp for an
        // MCP client, /api for a mobile app, and a mobile token is no use on the routes of `auth`.
        if let Some(a) = audience
            && !(mobile_ok && a == obop_oauth::api_resource(&self.mcp.base_url(h)))
        {
            return Err(AuthRejection::Unauthorized);
        }
        if p.mfa_limited {
            return Err(self.limited_rejection(&p));
        }
        let agent = p.kind == obop_commands::PrincipalKind::Agent;
        Ok((p, self.shared.vault(token, agent)))
    }
}

impl HttpState {
    /// A token that is no person's and no agent's: a service key (D102), or nothing known. A key
    /// is taken at the doors of the commands and the metadata (`mobile_ok`, the routes of
    /// `auth_api`) as the principal of its account, if it has no contract; at every other door
    /// (the account routes, the approval of a plan, the blobs, the drive) it is answered 403, which
    /// says "this key is real and not for here". `/mcp` and the OAuth routes never ask: they answer
    /// 401 to a service key as to any token they do not know.
    fn service_door(
        &self,
        token: &str,
        core_door: bool,
    ) -> Result<(Principal, shared::VaultRef), AuthRejection> {
        use obop_commands::{ServiceError, ServiceUse};
        if !self.auth.is_service_key(token) {
            return Err(AuthRejection::Unauthorized);
        }
        if !core_door {
            return Err(service_elsewhere(
                &*self.auth,
                token,
                "account, file or drive route",
            ));
        }
        match self.auth.resolve_service(token, ServiceUse::CORE) {
            Ok(p) => Ok((p, self.shared.vault(token, false))),
            Err(ServiceError::Unknown) => Err(AuthRejection::Unauthorized),
            Err(ServiceError::WrongSurface) => Err(AuthRejection::ServiceNotHere),
            Err(ServiceError::RateLimited { retry_after }) => {
                Err(AuthRejection::RateLimited(retry_after))
            }
            Err(ServiceError::Unavailable(why)) => Err(AuthRejection::Unavailable(why)),
        }
    }
}

/// A service key at a door no service key is made for: the key goes through the same checks as
/// at a door it is for (it is logged, limited and counted), and a live one is answered 403. An
/// ended or revoked key is answered 401, as on the core routes.
pub(crate) fn service_elsewhere(
    auth: &dyn obop_commands::Authenticator,
    token: &str,
    via: &str,
) -> AuthRejection {
    use obop_commands::{ServiceError, ServiceUse};
    match auth.resolve_service(token, ServiceUse::nowhere(via)) {
        Ok(_) | Err(ServiceError::WrongSurface) => AuthRejection::ServiceNotHere,
        Err(ServiceError::Unknown) => AuthRejection::Unauthorized,
        Err(ServiceError::RateLimited { retry_after }) => AuthRejection::RateLimited(retry_after),
        Err(ServiceError::Unavailable(why)) => AuthRejection::Unavailable(why),
    }
}

type Shared = State<Arc<HttpState>>;

/// Why a bearer token did not get through.
pub(crate) enum AuthRejection {
    Unauthorized,
    MfaEnrolmentRequired,
    PasswordChangeRequired,
    /// A service key at a door it is not for (D102): 403 `service_account`.
    ServiceNotHere,
    /// A service account spent its calls a minute (D102): 429 with the seconds to wait.
    RateLimited(u64),
    /// The store would not answer while the key was looked up.
    Unavailable(String),
}

impl IntoResponse for AuthRejection {
    fn into_response(self) -> Response {
        match self {
            Self::Unauthorized => StatusCode::UNAUTHORIZED.into_response(),
            Self::MfaEnrolmentRequired => mfa::enrolment_required(),
            Self::PasswordChangeRequired => mfa::password_change_required(),
            Self::ServiceNotHere => api_error(
                StatusCode::FORBIDDEN,
                "this service key is not for this route",
                "service_account",
                "A service key calls commands on the REST route, or the routes of its contracts. It has no sign-in and cannot use the account, approval, file or drive routes.",
            ),
            Self::RateLimited(wait) => {
                let mut r = api_error(
                    StatusCode::TOO_MANY_REQUESTS,
                    "this service account has used its calls for this minute",
                    "rate_limited",
                    "Try again after the time in Retry-After, or ask an administrator to raise the limit of the account.",
                );
                r.headers_mut().insert(
                    axum::http::header::RETRY_AFTER,
                    axum::http::HeaderValue::from(wait.max(1)),
                );
                r
            }
            Self::Unavailable(why) => unavailable(&why),
        }
    }
}

tokio::task_local! {
    /// What the blocking parts of the current request did to the store: the first storage fault
    /// (pool exhausted, database unreachable, statement timed out) and whether a change was
    /// committed; read by `ops::storage_faults` (D74).
    pub(crate) static FAULT: std::cell::Cell<obop_storage::fault::Outcome>;
}

/// Storage backends block (the PostgreSQL client runs its own runtime, which panics if used on an
/// async worker), so every handler that touches the dispatcher, the authenticator or the platform
/// runs on the blocking pool. A blocking part runs on one thread from start to end, so it is a
/// request scope of `obop_storage::fault`: a storage fault noted in it, and a change committed in
/// it, are handed to the request here (and a fault of an earlier part is handed to this one, so
/// that it, too, changes nothing). The layer `ops::storage_faults` decides the answer.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (out, outcome) = tokio::task::spawn_blocking(in_scope(f))
        .await
        .expect("handler panicked");
    note_outcome(outcome);
    out
}

/// As [`blocking`], for a command that spends its time waiting for something outside obop
/// (`Dispatcher::waits_outside`): it gets a thread of its own ([`apart`]), so however many of them
/// wait, the pool that answers the ordinary requests keeps its threads (D118).
async fn blocking_apart<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (out, outcome) = apart::run(in_scope(f)).await;
    note_outcome(outcome);
    out
}

/// `f` as a request scope of `obop_storage::fault` on the thread that runs it.
fn in_scope<T>(f: impl FnOnce() -> T) -> impl FnOnce() -> (T, obop_storage::fault::Outcome) {
    let earlier = FAULT.try_with(std::cell::Cell::get).unwrap_or_default();
    move || {
        /// Leaves the scope also when the handler panics: the thread goes back to the pool.
        struct Leave;
        impl Drop for Leave {
            fn drop(&mut self) {
                obop_storage::fault::clear();
            }
        }
        let _leave = Leave;
        obop_storage::fault::begin_request(earlier);
        let out = f();
        (out, obop_storage::fault::end_request())
    }
}

/// Hand what a blocking part did to the store to the request it belongs to.
fn note_outcome(outcome: obop_storage::fault::Outcome) {
    let _ = FAULT.try_with(|c| {
        let mut now = c.get();
        if now.fault.is_none() {
            now.fault = outcome.fault;
        }
        now.wrote |= outcome.wrote;
        now.partial |= outcome.partial;
        c.set(now);
    });
}

/// The REST routes under `/api`, without any static or public fallback. `not_found` is what the
/// layout answers a path of the API that is no route; the logo route sends it when no brand is set.
pub(crate) fn api_routes(state: Arc<HttpState>, not_found: brand::NotFound) -> Router {
    let app = Router::new()
        .route("/healthz", get(ops::healthz))
        .route("/readyz", get(ops::readyz))
        .route("/metrics", get(ops::metrics))
        .route("/api/auth/login", post(login))
        .route("/api/auth/sso", get(sso::status))
        .route(
            "/api/auth/setup",
            get(setup::status)
                .post(setup::complete)
                .layer(axum::extract::DefaultBodyLimit::max(setup::MAX_BODY)),
        )
        .route("/api/auth/oidc/start", get(sso::start))
        .route("/api/auth/oidc/hosted",post(sso::hosted).layer(axum::extract::DefaultBodyLimit::max(sso::MAX_BODY)))
        .route("/api/auth/oidc/callback", get(sso::callback))
        .route(
            "/api/auth/oidc/exchange",
            post(sso::exchange).layer(axum::extract::DefaultBodyLimit::max(sso::MAX_BODY)),
        )
        .route("/api/auth/agent-token", post(agent_token))
        .route("/api/auth/agent-tokens", get(agent_tokens))
        .route(
            "/api/auth/agent-tokens/{id}/revoke",
            post(revoke_agent_token),
        )
        .route("/api/commands", get(commands))
        .route("/api/ai/transcription/live", get(transcription::open))
        .route("/api/meta", get(meta))
        .route("/api/openapi.json", get(instance_openapi))
        // The contract documents of the route trees, `openapi-<contract>.json` (D102 R5): any other
        // single segment is the 404 it always was.
        .route(
            "/api/{doc}",
            any(
                move |State(s): Shared,
                      axum::extract::Path(file): axum::extract::Path<String>,
                      method: axum::http::Method,
                      h: HeaderMap| {
                    routes::contract_document(s, file, method, h, not_found)
                },
            ),
        )
        .route("/api/approve/{plan_id}", post(approve))
        .route(
            "/hooks/in/{id}",
            post(connectors::hook).layer(axum::extract::DefaultBodyLimit::max(
                obop_connectors::webhook::MAX_BODY,
            )),
        )
        .route("/oauth/callback", get(connectors::oauth_callback))
        .route("/oauth/personal-google", get(connectors::oauth_callback))
        .route("/hooks/observe.js", get(observations::script))
        .route("/hooks/observe/{source}", post(observations::receive).layer(axum::extract::DefaultBodyLimit::max(4096)))
        .route(
            "/hooks/pay/{provider}",
            post(payments::hook).layer(axum::extract::DefaultBodyLimit::max(payments::MAX_BODY)),
        )
        .route(
            "/api/blobs",
            post(blobs::upload).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/api/blobs/{id}", get(blobs::download))
        .route("/api/drive/status", get(drive::status))
        .route("/api/drive/files", get(drive::files))
        .route("/api/drive/import", post(drive::import))
        .route("/api/drive/drives", get(drive::drives))
        .route("/api/drive/folders", post(drive::create_folder))
        .route("/api/drive/docs", post(drive::create_doc))
        .route(
            "/api/drive/upload",
            post(drive::upload).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .merge(brand::routes(not_found))
        .route("/api/{model}/{command}", post(call))
        .route("/mcp", any(mcp::endpoint))
        .route("/mcp/server-card", get(mcp::server_card_canonical))
        .route(
            "/.well-known/mcp/server-card.json",
            get(mcp::server_card_json),
        )
        .route("/.well-known/ai-catalog.json", get(mcp::ai_catalog))
        .route(
            "/.well-known/oauth-protected-resource",
            get(mcp::oauth_protected_resource),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(mcp::oauth_protected_resource_mcp),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(oauth::authorization_server),
        )
        .route(
            "/oauth/register",
            post(oauth::register)
                .options(oauth::preflight)
                .layer(body_limit()),
        )
        .route(
            "/oauth/token",
            post(oauth::token)
                .options(oauth::preflight)
                .layer(body_limit()),
        )
        .route(
            "/oauth/revoke",
            post(oauth::revoke)
                .options(oauth::preflight)
                .layer(body_limit()),
        )
        .route(
            "/sign/{rid}/{token}",
            get(sign::page)
                .post(sign::submit)
                .layer(axum::extract::DefaultBodyLimit::max(sign::MAX_BODY)),
        )
        .route("/sign/{rid}/{token}/document.pdf", get(sign::document))
        .route("/signed/{doc}/{token}", get(sign::signed_copy))
        .route("/oauth/authorize", get(oauth::authorize))
        .route("/oauth/authorize/microsoft", get(oauth::microsoft))
        .route("/oauth/authorize/return", get(oauth::microsoft_return))
        .route(
            "/oauth/authorize/login",
            post(oauth::login).layer(body_limit()),
        )
        .route("/oauth/authorize/mfa", post(oauth::mfa).layer(body_limit()))
        .route(
            "/oauth/authorize/decision",
            post(oauth::decision).layer(body_limit()),
        )
        .route(
            "/oauth/authorize/passkey/options",
            post(oauth::passkey_options).layer(body_limit()),
        )
        .route(
            "/oauth/authorize/passkey",
            post(oauth::passkey).layer(axum::extract::DefaultBodyLimit::max(32 * 1024)),
        )
        .route("/api/auth/oauth/grants", get(oauth::list_grants))
        .route(
            "/api/auth/oauth/grants/{id}/revoke",
            post(oauth::revoke_grant),
        )
        .merge(passkeys::routes())
        .merge(accounts::routes())
        .with_state(state.clone())
        // The module route trees (D102 R1) are nested at `/api/<prefix>`, in front of the model
        // route above: the router takes a static segment before a parameter.
        ;
    routes::mount(&state, app).merge(mfa::routes("/api/auth", state.auth.clone()))
}

fn body_limit() -> axum::extract::DefaultBodyLimit {
    axum::extract::DefaultBodyLimit::max(oauth::MAX_BODY)
}

/// Unknown API paths answer JSON, never the HTML shell, so agents can parse the error.
async fn api_not_found() -> Response {
    api_not_found_response()
}

/// The answer of `api_not_found`, for the one route that sends it when it has nothing to serve.
fn api_not_found_response() -> Response {
    api_error(
        StatusCode::NOT_FOUND,
        "not found",
        "not_found",
        "The API is described at /api/openapi.json.",
    )
}

fn api_error(status: StatusCode, message: &str, code: &str, hint: &str) -> Response {
    (
        status,
        Json(json!({"error": message, "code": code, "hint": hint})),
    )
        .into_response()
}

async fn instance_openapi(State(s): Shared, h: HeaderMap) -> Response {
    // The brand is asked first and once (docs/spec/branding.md, section 4), also for a caller with
    // no token: the title of the document is the instance's own.
    let brand = mcp::document_brand(&s).await;
    blocking(move || instance_openapi_blocking(s, h, brand)).await
}

/// The instance's OpenAPI document for the caller: with a valid token it lists the commands that
/// token may use; without one it lists only sign-in and the discovery endpoints. `brand` is the
/// one the handler read for this request.
fn instance_openapi_blocking(
    s: Arc<HttpState>,
    h: HeaderMap,
    brand: obop_brand::Brand,
) -> Response {
    let base = s.mcp.base_url(&h);
    let (modules, plans, others) = match s.auth_api(&h) {
        Ok((p, _)) => (
            s.dispatcher.meta(Surface::Rest, &p),
            s.dispatcher
                .visible(Surface::Rest, &p)
                .into_iter()
                .filter_map(|id| id.strip_prefix("plan.").map(String::from))
                .collect(),
            s.dispatcher.commands_outside_meta(Surface::Rest, &p),
        ),
        Err(_) => (Vec::new(), Vec::<String>::new(), Vec::new()),
    };
    let mut doc = openapi::instance(&base, &modules);
    let plans: Vec<&str> = plans.iter().map(String::as_str).collect();
    openapi::describe_plans(&mut doc, &plans);
    openapi::describe_commands(&mut doc, &others);
    if s.oauth.is_some() {
        openapi::describe_oauth(&mut doc, &base);
    }
    openapi::describe_brand(&mut doc, &brand);
    let mut r = Json(doc).into_response();
    r.headers_mut().insert(
        axum::http::header::VARY,
        axum::http::HeaderValue::from_static("Authorization"),
    );
    r
}

pub fn router(state: Arc<HttpState>, static_dir: Option<&str>) -> Router {
    let api = api_routes(state.clone(), api_not_found_response);
    let app = match static_dir {
        Some(dir) => api.fallback_service(spa_with_json_api_404(dir, &state)),
        None => api.fallback(api_not_found),
    };
    instrument(app, state)
}

/// Count every response, fallbacks included, for `/metrics`, and answer a storage fault with 503.
pub(crate) fn instrument(app: Router, state: Arc<HttpState>) -> Router {
    app.layer(axum::middleware::from_fn(ops::storage_faults))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            cors::layer,
        ))
        .layer(axum::middleware::from_fn_with_state(state, ops::track))
}

/// The back office single-page app, except that an unknown `/api/...` path answers JSON (agents
/// cannot parse the HTML shell) instead of falling through to it.
fn spa_with_json_api_404(dir: &str, state: &HttpState) -> Router {
    let shell = shell::Shell::for_state(dir, state);
    Router::new().fallback(move |req: axum::extract::Request| {
        let shell = shell.clone();
        async move {
            if req.uri().path().starts_with("/api/") {
                return api_not_found().await;
            }
            shell.serve(req).await
        }
    })
}

async fn login(
    State(s): Shared,
    parts: axum::http::request::Parts,
    Json(body): Json<J>,
) -> Response {
    let source = sso::source_of(&s, &parts);
    blocking(move || login_blocking(s, &source, body)).await
}

fn login_blocking(s: Arc<HttpState>, source: &str, body: J) -> Response {
    let (u, p) = (
        body["username"].as_str().unwrap_or(""),
        body["password"].as_str().unwrap_or(""),
    );
    s.shared.maybe_purge();
    match s.auth.login_step_from(source, u, p) {
        Ok(out) => mfa::outcome(Some(&*s.auth), out),
        Err(e) if e.contains("too many") => {
            (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error": e}))).into_response()
        }
        // A refused read of the account is no wrong password: the client may try again (D74, N22).
        Err(e) if obop_storage::fault::Fault::is_transient(&e) => unavailable(&e),
        Err(e) => (StatusCode::UNAUTHORIZED, Json(json!({"error": e}))).into_response(),
    }
}

/// A signed-in human issues a scoped token for an agent. The token is shown once.
async fn agent_token(State(s): Shared, h: HeaderMap, Json(body): Json<J>) -> Response {
    blocking(move || agent_token_blocking(s, h, body)).await
}

fn agent_token_blocking(s: Arc<HttpState>, h: HeaderMap, body: J) -> Response {
    let (p, _) = match s.auth(&h) {
        Ok(x) => x,
        Err(c) => return c.into_response(),
    };
    let scopes: Vec<String> = body["scopes"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    // The groups the instance has registered: an administrator may hand on any of them (D69
    // amendment of 2026-11-14), everybody else only what their account lists.
    match s.auth.issue_agent_token_among(
        &p,
        &scopes,
        body["label"].as_str().unwrap_or("agent"),
        &s.dispatcher.known_groups(),
    ) {
        Ok(token) => Json(json!({"token": token})).into_response(),
        // A refused read of the store is no bad request: the client may ask again (D74).
        Err(e) if obop_storage::fault::Fault::is_transient(&e) => unavailable(&e),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

async fn agent_tokens(State(s): Shared, h: HeaderMap) -> Response {
    blocking(move || agent_tokens_blocking(s, h)).await
}

/// The agent tokens the signed-in person issued that still work (never a token itself), and the
/// groups they may put on a new one. An agent sees no such route.
fn agent_tokens_blocking(s: Arc<HttpState>, h: HeaderMap) -> Response {
    let (p, _) = match s.auth(&h) {
        Ok(x) => x,
        Err(c) => return c.into_response(),
    };
    let Some(tokens) = Some(&p)
        .filter(|p| p.is_person())
        .and_then(|p| s.auth.agent_tokens_of(p))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut delegable: std::collections::BTreeSet<String> = p
        .groups
        .iter()
        .filter(|g| *g != obop_commands::ANY_GROUP)
        .cloned()
        .collect();
    if p.groups.contains(obop_commands::ADMIN_GROUP) {
        delegable.extend(s.dispatcher.known_groups());
    }
    delegable.remove(obop_commands::CHAT_READ);
    delegable.remove(obop_commands::CHAT_CONTINUE);
    let tokens: Vec<J> = tokens
        .iter()
        .map(|t| {
            json!({
                "id": t.id, "label": t.label, "scopes": t.scopes, "created_at": t.created_at,
                "expires_at": t.expires_at,
            })
        })
        .collect();
    Json(json!({"tokens": tokens, "delegable": delegable})).into_response()
}

async fn revoke_agent_token(State(s): Shared, h: HeaderMap, Path(id): Path<String>) -> Response {
    blocking(move || {
        let (p, _) = match s.auth(&h) {
            Ok(x) => x,
            Err(c) => return c.into_response(),
        };
        if p.is_person() && s.auth.revoke_agent_token(&p, &id) {
            Json(json!({"revoked": true})).into_response()
        } else {
            (StatusCode::NOT_FOUND, Json(json!({"error": "not found"}))).into_response()
        }
    })
    .await
}

async fn meta(State(s): Shared, h: HeaderMap) -> Response {
    blocking(move || meta_blocking(s, h)).await
}

/// Everything the UI renders from: modules, models, readable fields and actions for this caller.
fn meta_blocking(s: Arc<HttpState>, h: HeaderMap) -> Response {
    let (p, _) = match s.auth_api(&h) {
        Ok(x) => x,
        Err(c) => return c.into_response(),
    };
    let mut body = obop_mcp::meta_json(&s.dispatcher, Surface::Rest, &p);
    // Whether this server answers visitors: without the public site no page is seen, so the back
    // office offers no "View on site" and says so on the Website and eCommerce overviews.
    body["public_site"] = json!(s.public_site.get().is_some());
    let mut r = Json(body).into_response();
    let base = s.mcp.base_url(&h);
    if let Ok(v) = axum::http::HeaderValue::from_str(&format!(
        "<{base}/mcp>; rel=\"mcp\", <{base}/.well-known/mcp/server-card.json>; rel=\"mcp-server-card\""
    )) {
        r.headers_mut().insert(axum::http::header::LINK, v);
    }
    r
}

async fn commands(State(s): Shared, h: HeaderMap) -> Response {
    blocking(move || commands_blocking(s, h)).await
}

fn commands_blocking(s: Arc<HttpState>, h: HeaderMap) -> Response {
    let (p, _) = match s.auth_api(&h) {
        Ok(x) => x,
        Err(c) => return c.into_response(),
    };
    let list: Vec<J> = s
        .dispatcher
        .catalog(Surface::Rest, &p)
        .into_iter()
        .map(|c| json!({"id": c.id, "description": c.description, "needs_approval": c.needs_approval}))
        .collect();
    Json(json!({"commands": list})).into_response()
}

/// The language a REST request asked for (D52 amendment): the `lang` parameter, then the
/// `obop_lang` cookie, then `Accept-Language` with its q-values, a region read as its language
/// (`sv-SE` is `sv`); only the seven languages obop ships count, and a source that names none of
/// them falls through to the next. The rules are the forum's (`obop_community::i18n::negotiate`),
/// so the two cannot drift. `None`: the request asked for none of them.
pub(crate) fn request_language(uri: &Uri, h: &HeaderMap) -> Option<&'static str> {
    use obop_community::i18n;
    let mut req =
        obop_community::Req::new("POST", uri.path_and_query().map_or("/", |p| p.as_str()));
    for name in ["cookie", "accept-language"] {
        let values: Vec<&str> = h
            .get_all(name)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect();
        if !values.is_empty() {
            let sep = if name == "cookie" { "; " } else { ", " };
            req.headers.insert(name.to_string(), values.join(sep));
        }
    }
    i18n::requested(
        req.q("lang").as_deref(),
        req.cookie(i18n::COOKIE).as_deref(),
        req.header("accept-language"),
    )
    .map(i18n::Lang::code)
}

async fn call(
    State(s): Shared,
    h: HeaderMap,
    uri: Uri,
    Path((model, command)): Path<(String, String)>,
    body: Option<Json<J>>,
) -> Response {
    let lang = request_language(&uri, &h);
    if command == "search" && stream::wanted(&h) {
        return stream::search(s, h, lang, model, body).await;
    }
    if s.dispatcher.waits_outside(&format!("{model}.{command}")) {
        return blocking_apart(move || call_blocking(s, h, lang, model, command, body)).await;
    }
    blocking(move || call_blocking(s, h, lang, model, command, body)).await
}

fn call_blocking(
    s: Arc<HttpState>,
    h: HeaderMap,
    lang: Option<&'static str>,
    model: String,
    command: String,
    body: Option<Json<J>>,
) -> Response {
    let (p, session) = match s.auth_api(&h) {
        Ok(x) => x,
        Err(c) => return c.into_response(),
    };
    let input = Value::from_json(&body.map_or(json!({}), |Json(j)| j));
    let id = format!("{model}.{command}");
    // The refusal of an assertion is worded in the language of the request; MCP and the command
    // line open no scope and keep the manifest's text.
    let _lang = obop_commands::locale::scope(lang);
    match obop_commands::session::with_token(bearer(&h), || {
        session.with(|vault| s.dispatcher.call(Surface::Rest, &p, vault, &id, &input))
    }) {
        Ok(result) => respond(result),
        Err(e) => unavailable(&e),
    }
}

async fn approve(
    State(s): Shared,
    h: HeaderMap,
    uri: Uri,
    Path(plan_id): Path<String>,
) -> Response {
    let lang = request_language(&uri, &h);
    blocking(move || approve_blocking(s, h, lang, plan_id)).await
}

fn approve_blocking(
    s: Arc<HttpState>,
    h: HeaderMap,
    lang: Option<&'static str>,
    plan_id: String,
) -> Response {
    let (p, session) = match s.auth(&h) {
        Ok(x) => x,
        Err(c) => return c.into_response(),
    };
    let _lang = obop_commands::locale::scope(lang);
    match session.with(|vault| s.dispatcher.approve(&p, vault, &plan_id)) {
        Ok(result) => respond(result),
        Err(e) => unavailable(&e),
    }
}

/// The shared store could not be reached or a lock was not granted in time. A refusal that names
/// its code word is a storage fault and answers as one (`errors::of_storage_text`); anything else
/// is a lock that was not granted in time.
fn unavailable(why: &str) -> Response {
    // `log_safe`, as in the lines below: `why` is normally the store's own text, but a handler
    // error that starts with a code word of the store reaches here through `err` as it was.
    log_line(&format!("shared state unavailable: {}", log_safe(why)));
    if let Some(c) = errors::of_storage_text(why) {
        return classified(c);
    }
    let mut r = api_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "the server is busy, try again",
        "unavailable",
        "A lock or the database did not answer in time. Try again after the time in Retry-After.",
    );
    // Never a 503 without a time to wait (D74).
    r.headers_mut().insert(
        axum::http::header::RETRY_AFTER,
        axum::http::HeaderValue::from(1),
    );
    r
}

/// A text for one line of the log: no control characters (the line and paragraph separators U+2028
/// and U+2029 are not control characters and are blanked too), no more than 300 characters.
fn log_safe(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .take(300)
        .collect()
}

/// One line to the log of the server. Not `eprintln!`, which panics when stderr cannot be written
/// (a closed pipe to a log collector): the panic of a handler becomes "handler panicked" in
/// `blocking` and the caller would get a dropped connection instead of the answer the line is
/// about.
pub(crate) fn log_line(line: &str) {
    use std::io::Write;
    // A test that asks to see the lines (`captured`) gets them and the real stderr stays quiet;
    // everything else writes. The write itself is held by the process test `brand_enrol_process`
    // of the binary, which runs a server whose stderr is closed.
    if taken_by_a_test(line) {
        return;
    }
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// Whether a test that collects the lines of this thread took this one. Written as two functions
/// and not as a `#[cfg(test)]` on a statement, which the scan of `addr_scan_tests` lists.
#[cfg(test)]
fn taken_by_a_test(line: &str) -> bool {
    log_capture::take(line)
}

#[cfg(not(test))]
fn taken_by_a_test(_line: &str) -> bool {
    false
}

/// The lines `log_line` is given on a thread while a test collects them. A module, because the
/// scan of `addr_scan_tests` lists a `#[cfg(test)]` on anything that is not an item or a module.
#[cfg(test)]
mod log_capture {
    use std::cell::RefCell;

    thread_local! {
        static LOGGED: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    }

    /// The lines of every thread, for a test whose server logs from the threads of `blocking`.
    static EVERYWHERE: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

    /// Keeps the line when this thread collects, and says so; else when a test collects from
    /// every thread.
    pub(super) fn take(line: &str) -> bool {
        let mine = LOGGED.with(|l| match l.borrow_mut().as_mut() {
            Some(lines) => {
                lines.push(line.to_string());
                true
            }
            None => false,
        });
        if mine {
            return true;
        }
        match EVERYWHERE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            Some(lines) => {
                lines.push(line.to_string());
                true
            }
            None => false,
        }
    }

    /// Runs `f` and returns, with its result, the lines any thread gave to `log_line` meanwhile
    /// (those of tests running at the same time too). A second test that asks waits for the first.
    pub(crate) fn captured_everywhere<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *EVERYWHERE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Vec::new());
        let out = f();
        let lines = EVERYWHERE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_default();
        (out, lines)
    }

    /// Runs `f` and returns, with its result, the lines it gave to `log_line` on this thread.
    pub(crate) fn captured<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
        LOGGED.with(|l| *l.borrow_mut() = Some(Vec::new()));
        let out = f();
        let lines = LOGGED.with(|l| l.borrow_mut().take().unwrap_or_default());
        (out, lines)
    }
}

fn respond(r: Result<obop_commands::Response, CallError>) -> Response {
    match r {
        Ok(r) => Json(json!({"value": r.value.to_json(), "denied": r.denied})).into_response(),
        Err(e) => {
            // `classify` reads what this request did to the store (the scope `blocking` opened).
            let c = errors::classify(&e);
            if c.code == errors::code::LOCK_TIMEOUT {
                // J6: the operator sees writes that queue for the write lock past its wait. The
                // code only: the text is the dispatcher's own, but a log line needs no more.
                log_line(&format!("write lock wait ran out on a call: {}", c.code));
            } else if c.applied.is_some() {
                // The explanation of a refusal reaches no caller, but the operator needs it. Only
                // the text the store itself made is printed: the text of a call that failed of its
                // own after a fault was noted can carry what the caller sent (a name, an address,
                // line breaks that forge log lines).
                let genuine = matches!(
                    &e,
                    CallError::Handler(m) if obop_storage::fault::Fault::of_message(m).is_some()
                );
                log_line(&format!(
                    "storage fault on a call: {} {}",
                    c.code,
                    if genuine {
                        log_safe(c.detail.as_deref().unwrap_or(""))
                    } else {
                        String::new()
                    }
                ));
            }
            classified(c)
        }
    }
}

/// The answer for a classified call error: its status and body (`obop_commands::errors` decides
/// both; unknown, hidden and forbidden look the same there, so a caller cannot probe for
/// commands), and the headers `classified_headers` sets.
fn classified(c: errors::Classified) -> Response {
    let status = StatusCode::from_u16(c.status).unwrap_or(StatusCode::BAD_REQUEST);
    let mut r = (status, Json(c.body.clone())).into_response();
    classified_headers(&c, &mut r);
    r
}

/// The headers a classification asks for: `ETag` for the version a failed precondition found,
/// `Retry-After` when it says "later" and `X-Obop-Applied` for a storage fault (D74: what became of
/// the request's own changes, the word that is also in the body).
pub(crate) fn classified_headers(c: &errors::Classified, r: &mut Response) {
    if let Some(v) = c.current_version
        && let Ok(v) = axum::http::HeaderValue::from_str(&format!("\"{v}\""))
    {
        r.headers_mut().insert(axum::http::header::ETAG, v);
    }
    if let Some(s) = c.retry_after {
        r.headers_mut().insert(
            axum::http::header::RETRY_AFTER,
            axum::http::HeaderValue::from(s),
        );
    }
    if let Some(a) = c.applied {
        r.headers_mut().insert(
            "x-obop-applied",
            axum::http::HeaderValue::from_static(a.word()),
        );
    }
}

/// How long a client may take to send the head of a request (O38).
pub const HEADER_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// How long a request body may stall between two of its pieces before the request ends (O38).
pub const BODY_STALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub async fn serve(addr: &str, app: Router) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    serve_on(listener, app, HEADER_READ_TIMEOUT, BODY_STALL_TIMEOUT).await
}

/// Serve `app` on `listener` over HTTP/1.1, with a read timeout on the head of each request and a
/// stall timeout on its body, so a client that sends the headers of a post and then idles (or
/// never finishes its headers) is let go instead of holding a connection forever (O38;
/// `axum::serve` has neither). The peer address is put on every request as `ConnectInfo`: it is
/// what the public site and the signer's door key their rate limits on.
pub async fn serve_on(
    listener: tokio::net::TcpListener,
    app: Router,
    header_timeout: std::time::Duration,
    body_timeout: std::time::Duration,
) -> std::io::Result<()> {
    use tower::ServiceExt as _;
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(x) => x,
            // A connection that went away before it was accepted is the client's affair; anything
            // else (too many open files) is waited out, as `axum::serve` does.
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::ConnectionReset
                ) =>
            {
                continue;
            }
            Err(_) => {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
        };
        let app = app.clone();
        let svc =
            hyper::service::service_fn(move |req: axum::http::Request<hyper::body::Incoming>| {
                let mut req = req.map(|b| {
                    axum::body::Body::new(tower_http::timeout::TimeoutBody::new(body_timeout, b))
                });
                req.extensions_mut()
                    .insert(axum::extract::ConnectInfo(peer));
                app.clone().oneshot(req)
            });
        tokio::spawn(async move {
            let _ = hyper::server::conn::http1::Builder::new()
                .timer(hyper_util::rt::TokioTimer::new())
                .header_read_timeout(header_timeout)
                .serve_connection(hyper_util::rt::TokioIo::new(stream), svc)
                .with_upgrades()
                .await;
        });
    }
}

/// What the control-plane routes need from the platform (implemented by `obop-platform`).
pub trait PlatformApi: Send + Sync {
    fn signup(&self, email: &str, password: &str) -> Result<String, String>;
    /// [`PlatformApi::signup`] from the client at network address `source` (an IPv6 address by
    /// its /64; empty when the call did not come over a socket), which the accounts limit as they
    /// do a sign-in: a sign-up costs password hashes.
    fn signup_from(&self, _source: &str, email: &str, password: &str) -> Result<String, String> {
        self.signup(email, password)
    }
    /// Whether the address of a client is read from the header of a proxy in front of the
    /// control plane (`--trust-proxy`), as for every other limit (`addr::client_address`).
    fn trust_proxy(&self) -> bool {
        false
    }
    /// Count a sign-up from `client` (the address, empty when the call did not come over a
    /// socket) against its limit: `Err(seconds)` says how long until it may sign up again.
    /// Called before the sign-up, so a script cannot get past it by sending its requests at
    /// once.
    fn signup_allowed(&self, _client: &str) -> Result<(), u64> {
        Ok(())
    }
    fn login(&self, email: &str, password: &str) -> Result<String, String>;
    /// First sign-in step; a second factor may be demanded (D53).
    fn login_step(
        &self,
        email: &str,
        password: &str,
    ) -> Result<obop_commands::LoginOutcome, String> {
        self.login(email, password)
            .map(|token| obop_commands::LoginOutcome::Session {
                token,
                mfa_enrolment_required: false,
                password_change_required: false,
            })
    }
    /// [`PlatformApi::login_step`] from the client at network address `source` (an IPv6 address
    /// by its /64; empty when the call did not come over a socket), which the accounts limit as
    /// they do for an instance.
    fn login_step_from(
        &self,
        _source: &str,
        email: &str,
        password: &str,
    ) -> Result<obop_commands::LoginOutcome, String> {
        self.login_step(email, password)
    }
    /// The authenticator behind the accounts, for the optional two-factor routes (D53).
    fn authenticator(&self) -> Option<Arc<dyn Authenticator>> {
        None
    }
    fn me(&self, token: &str) -> Result<String, String>;
    /// One-use credential for a dashboard launch into the signed-in person's own instance.
    fn launch(&self, _token: &str, _id: &str) -> Result<J, String> {
        Err("no such instance".into())
    }
    fn external_provider(&self, _email: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Whether new instances can be opened through this external account.
    fn owner_login_available(&self, _provider: &str) -> bool {
        false
    }
    /// Whether the signed-in account has a password of its own.
    fn has_password(&self, _token: &str) -> Result<bool, String> {
        Ok(true)
    }
    fn list(&self, token: &str) -> Result<Vec<J>, String>;
    fn create(&self, token: &str, name: &str) -> Result<J, String>;
    fn delete(&self, token: &str, id: &str) -> Result<J, String>;
    // ---- Hosted sign-in (`platform_google`) ----------------------------------------------
    /// Whether "Sign in with Google" is set up on this control plane. When it is not, a browser
    /// that comes to one of its addresses is sent to the sign-up app, and the exchange is a 404.
    fn external_enabled(&self, _provider: Provider) -> bool {
        false
    }
    /// Whether the cookies of a Google sign-in are marked `Secure` (the public address is https).
    fn external_secure(&self, _provider: Provider) -> bool {
        false
    }
    /// The address of this site that Google sends people back to, with no path
    /// (`https://obop.dev`): a sign-in that is started at another name of the site goes on there.
    fn external_home(&self, _provider: Provider) -> String {
        String::new()
    }
    /// Begin a sign-in for the client at `client` (its address, empty when unknown).
    fn external_start(
        &self,
        _provider: Provider,
        _client: &str,
    ) -> Result<platform_google::GoogleStart, platform_google::GoogleStartError> {
        Err(platform_google::GoogleStartError::NotOffered)
    }
    /// The browser came back from Google with `q` and the cookie `binder` of the browser that began
    /// the sign-in (empty when it sent none).
    fn external_back(
        &self,
        _provider: Provider,
        _client: &str,
        _q: &platform_google::GoogleReturn,
        _binder: &str,
    ) -> platform_google::GoogleBack {
        platform_google::GoogleBack::Failed("failed")
    }
    /// Spend the one-time code the app was sent, with the cookie of the browser that signed in.
    /// `client` is the address of the browser, as in the other two.
    fn external_exchange(
        &self,
        _provider: Provider,
        _client: &str,
        _code: &str,
        _binder: &str,
    ) -> Result<obop_commands::LoginOutcome, obop_commands::MfaError> {
        Err(obop_commands::MfaError::NotFound)
    }
    /// Begin the round trip to Google that proves once more who a signed-in person is
    /// (`platform_google::p_confirm`).
    fn external_confirm_start(
        &self,
        _provider: Provider,
        _client: &str,
    ) -> Result<platform_google::GoogleStart, platform_google::GoogleStartError> {
        Err(platform_google::GoogleStartError::NotOffered)
    }
    // ---- the end of an account (`platform_account`) -------------------------------------------
    /// Delete the account of the signed-in person with everything it has, for good: with its
    /// password, and its second factor when it has one. The answer is how many of its instances
    /// have to be taken down first (none: the account is gone).
    fn delete_account(
        &self,
        _token: &str,
        _password: &str,
        _code: Option<&str>,
        _recovery: Option<&str>,
    ) -> Result<usize, obop_commands::MfaError> {
        Err(obop_commands::MfaError::NotFound)
    }
    /// The same for an account with no password: `proof` is the code that a round trip begun with
    /// `google_confirm_start` ended in, `binder` the cookie of the browser that made it.
    fn delete_account_external(
        &self,
        _token: &str,
        _client: &str,
        _proof: Proof<'_>,
        _code: Option<&str>,
        _recovery: Option<&str>,
    ) -> Result<usize, obop_commands::MfaError> {
        Err(obop_commands::MfaError::NotFound)
    }
    /// The hosted plans (D110). Public.
    fn plans(&self) -> Result<J, String> {
        Err("this control plane has no plans".into())
    }
    /// Create with the whole request body (`plan`, `autonomy`, D110); the reply carries
    /// `checkout_url` when payment comes first.
    fn create_with(&self, token: &str, name: &str, _body: &J) -> Result<J, String> {
        self.create(token, name)
    }
    /// A verified Stripe webhook, from the raw body and its headers.
    fn stripe_webhook(
        &self,
        _header: &dyn Fn(&str) -> Option<String>,
        _body: &[u8],
    ) -> Result<(), platform_billing::HookError> {
        Err(platform_billing::HookError::NotConfigured)
    }
    fn billing_portal(&self, _token: &str, _id: &str) -> Result<J, String> {
        Err("billing is not set up".into())
    }
    /// The instance, and in `pay_url` the page of Stripe's where what it waits for is paid now
    /// (null when nothing is to be paid).
    fn pay(&self, _token: &str, _id: &str) -> Result<J, String> {
        Err("billing is not set up".into())
    }
    /// The instance after the change, and `pay_url` as in `pay` when the change waits for a
    /// payment that needs the person.
    fn change_plan(&self, _token: &str, _id: &str, _plan: &str) -> Result<J, String> {
        Err("plans are not set up".into())
    }
    /// A payment page that turns a free trial into the plan in place: `{checkout_url}`.
    fn subscribe(&self, _token: &str, _id: &str, _plan: &str) -> Result<J, String> {
        Err("billing is not set up".into())
    }
    fn ai_usage(&self, _token: &str, _id: &str) -> Result<J, String> {
        Err("AI is not set up".into())
    }
    /// The published core releases (D63). Public.
    fn releases(&self) -> Result<J, String> {
        Err("this control plane publishes no releases".into())
    }
    /// The state of an instance's update, for the holder of its update token (D63).
    fn update_status(&self, _update_token: &str) -> Result<J, String> {
        Err("this control plane does not run updates".into())
    }
    /// Ask to be moved to a published release.
    fn update_start(
        &self,
        _update_token: &str,
        _version: &str,
        _from_version: &str,
    ) -> Result<J, String> {
        Err("this control plane does not run updates".into())
    }
    /// Ask to go back to the image before the last update.
    fn update_rollback(&self, _update_token: &str) -> Result<J, String> {
        Err("this control plane does not run updates".into())
    }
    /// Whether the control plane's database answers, for `/readyz` (I6). `Err` names the cause
    /// for the log only; the route answers with a fixed reason.
    fn ready(&self) -> Result<(), String> {
        Ok(())
    }
    /// What this process has counted about its own work, for `/metrics` (D116).
    fn counts(&self) -> Option<plane_counts::PlaneCounts> {
        None
    }
    /// What the records say now, for `/metrics` (D116); `None` when they cannot be read.
    fn gauges(&self) -> Option<plane_counts::PlaneGauges> {
        None
    }
}

type Api = State<Arc<dyn PlatformApi>>;

fn bearer(h: &HeaderMap) -> &str {
    h.get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("")
}

fn err(status: StatusCode, e: String) -> Response {
    // A refused database call is never a 400, 401 or 404 the client would not retry (D74).
    if obop_storage::fault::Fault::is_transient(&e) {
        return unavailable(&e);
    }
    let (code, hint) = match status {
        StatusCode::UNAUTHORIZED => ("unauthorized", "Sign in, or pass a valid bearer token."),
        StatusCode::NOT_FOUND => (
            "not_found",
            "Check the id, or the API description at /openapi.json.",
        ),
        StatusCode::TOO_MANY_REQUESTS => ("rate_limited", "Wait a minute and try again."),
        StatusCode::BAD_REQUEST => (
            "invalid_input",
            "Fix the input described in the error and retry.",
        ),
        _ => ("error", "See the API description at /openapi.json."),
    };
    (
        status,
        Json(json!({"error": e, "code": code, "hint": hint})),
    )
        .into_response()
}

async fn platform_openapi(headers: HeaderMap) -> Response {
    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost");
    let proto = if headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        == Some("https")
    {
        "https"
    } else {
        "http"
    };
    Json(openapi::platform(&format!("{proto}://{host}"))).into_response()
}

/// Routes of the control plane: sign up, sign in and manage your instances.
pub fn platform_router(api: Arc<dyn PlatformApi>, static_dir: Option<&str>) -> Router {
    platform_router_with_metrics(api, static_dir, ops::MetricsAccess::Disabled, Router::new())
}

/// [`platform_router`] with `/metrics` open to `metrics` (I6): `obop platform serve` passes
/// `MetricsAccess::from_env`, the same rule as an instance (D67). Disabled answers 404.
/// `extra` (the forum and status routes of `platform serve`) is merged before the layers, so
/// its requests are counted in `/metrics` too.
pub fn platform_router_with_metrics(
    api: Arc<dyn PlatformApi>,
    static_dir: Option<&str>,
    metrics: ops::MetricsAccess,
    extra: Router,
) -> Router {
    platform_router_with_site_policy(api, static_dir, metrics, extra, false)
}

/// Public marketing retirement redirects are opt-in. The existing router APIs default to off.
pub fn platform_router_with_site_policy(
    api: Arc<dyn PlatformApi>,
    static_dir: Option<&str>,
    metrics: ops::MetricsAccess,
    extra: Router,
    retired_routes: bool,
) -> Router {
    let plane = ops::PlaneOps::new(metrics);
    let r = Router::new()
        .route("/api/platform/signup", post(p_signup))
        .route("/api/platform/login", post(p_login))
        .route("/api/platform/me", get(p_me))
        .route("/api/platform/instances", get(p_list).post(p_create))
        .route("/api/platform/instances/{id}/delete", post(p_delete))
        .route("/api/platform/instances/{id}/launch", post(p_launch))
        .route("/api/platform/plans", get(platform_billing::p_plans))
        .merge(platform_google::routes(Provider::Google))
        .merge(platform_google::routes(Provider::Microsoft))
        .route(
            "/api/platform/account/delete",
            post(platform_account::p_delete),
        )
        .route(
            "/api/platform/stripe/webhook",
            post(platform_billing::p_stripe_webhook),
        )
        .route(
            "/api/platform/instances/{id}/billing-portal",
            post(platform_billing::p_billing_portal),
        )
        .route(
            "/api/platform/instances/{id}/plan",
            post(platform_billing::p_change_plan),
        )
        .route(
            "/api/platform/instances/{id}/pay",
            post(platform_billing::p_pay),
        )
        .route(
            "/api/platform/instances/{id}/subscribe",
            post(platform_billing::p_subscribe),
        )
        .route(
            "/api/platform/instances/{id}/ai-usage",
            get(platform_billing::p_ai_usage),
        )
        .route("/api/releases", get(p_releases))
        .route("/api/platform/releases", get(p_releases))
        .route("/api/platform/update/status", get(p_update_status))
        .route("/api/platform/update/start", post(p_update_start))
        .route("/api/platform/update/rollback", post(p_update_rollback))
        // Health of the control plane (I6), open and as terse as an instance's (D67).
        .route("/healthz", get(ops::healthz))
        .route("/readyz", get(p_readyz))
        .with_state(api.clone())
        .route(
            "/metrics",
            get(ops::plane_metrics).with_state((plane.clone(), api.clone())),
        )
        .route("/openapi.json", get(platform_openapi))
        .route("/api/openapi.json", get(platform_openapi))
        .merge(extra);
    // Optional TOTP for the owner's own account (D53): same routes as an instance, not enforced.
    let r = match api.authenticator() {
        Some(a) => r.merge(mfa::routes("/api/platform", a)),
        None => r,
    };
    let r = match static_dir {
        // The control plane serves the marketing site: real 404s, clean-URL redirects and
        // Markdown for agents (docs/site/SITE.md, "Server requirements").
        Some(dir) => r.fallback_service(website::service_with_retired_routes(
            dir.into(),
            retired_routes,
        )),
        None => r,
    };
    // The control plane's database is pooled too: a refused call is a 503 here as well (D74),
    // not a 401 "invalid username or password" or a 404.
    r.layer(axum::middleware::from_fn(ops::storage_faults))
        .layer(axum::middleware::from_fn_with_state(
            plane,
            ops::plane_track,
        ))
}

/// `GET /readyz` of the control plane: 200 while its database answers, else 503 with a fixed
/// reason. A pool that is only full counts as ready, as on an instance.
async fn p_readyz(State(api): Api) -> Response {
    let ready = blocking(move || api.ready()).await;
    match ready {
        Err(e)
            if obop_storage::fault::Fault::of_message(&e)
                != Some(obop_storage::fault::Fault::Busy) =>
        {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                [
                    ("content-type", "application/json"),
                    ("cache-control", "no-store"),
                ],
                "{\"status\":\"unavailable\",\"reason\":\"database unreachable\"}",
            )
                .into_response()
        }
        _ => (
            StatusCode::OK,
            [
                ("content-type", "application/json"),
                ("cache-control", "no-store"),
            ],
            "{\"status\":\"ready\"}",
        )
            .into_response(),
    }
}

/// The release feed instances read (D63): public, cacheable for a minute.
async fn p_releases(State(api): Api) -> Response {
    blocking(move || match api.releases() {
        Ok(j) => ([("cache-control", "public, max-age=60")], Json(j)).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e),
    })
    .await
}

/// What an update token's holder may do. The status code tells the cases apart without
/// revealing which part of a token was wrong.
fn update_answer(r: Result<J, String>) -> Response {
    match r {
        Ok(j) => Json(j).into_response(),
        Err(e) if e.contains("not a valid update token") => err(StatusCode::UNAUTHORIZED, e),
        Err(e) if e.contains("too many requests") => err(StatusCode::TOO_MANY_REQUESTS, e),
        Err(e) if e.contains("already") => err(StatusCode::CONFLICT, e),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

async fn p_update_status(State(api): Api, h: HeaderMap) -> Response {
    blocking(move || update_answer(api.update_status(bearer(&h)))).await
}

async fn p_update_start(State(api): Api, h: HeaderMap, Json(b): Json<J>) -> Response {
    blocking(move || {
        // Only a published version may be named: there is no field for an image.
        update_answer(api.update_start(
            bearer(&h),
            b["version"].as_str().unwrap_or(""),
            b["from_version"].as_str().unwrap_or(""),
        ))
    })
    .await
}

async fn p_update_rollback(State(api): Api, h: HeaderMap) -> Response {
    blocking(move || update_answer(api.update_rollback(bearer(&h)))).await
}

async fn p_signup(
    State(api): Api,
    parts: axum::http::request::Parts,
    Json(b): Json<J>,
) -> Response {
    let client = addr::client_address(api.trust_proxy(), &parts.headers, &parts.extensions);
    blocking(move || p_signup_blocking(api, &client, b)).await
}

/// The answer to a sign-up the limit refused: 429 and the time to wait. The limit counts an hour,
/// so the hint of a 429 that says "a minute" would be wrong here: it points at `Retry-After`.
fn too_many_signups(wait: u64) -> Response {
    let mut r = (
        StatusCode::TOO_MANY_REQUESTS,
        Json(json!({
            "error": "too many sign-ups from this address, try again later",
            "code": "rate_limited",
            "hint": "Try again after the number of seconds in the Retry-After header.",
        })),
    )
        .into_response();
    r.headers_mut().insert(
        axum::http::header::RETRY_AFTER,
        axum::http::HeaderValue::from(wait.max(1)),
    );
    r
}

fn p_signup_blocking(api: Arc<dyn PlatformApi>, client: &str, b: J) -> Response {
    if let Err(wait) = api.signup_allowed(client) {
        return too_many_signups(wait);
    }
    match api.signup_from(
        &sso::source_bucket(client),
        b["email"].as_str().unwrap_or(""),
        b["password"].as_str().unwrap_or(""),
    ) {
        Ok(t) => Json(json!({"token": t})).into_response(),
        // The gate of the sign-in, not the hourly limit above: it is open again within a minute.
        Err(e) if e.starts_with("too many") => err(StatusCode::TOO_MANY_REQUESTS, e),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

async fn p_login(State(api): Api, parts: axum::http::request::Parts, Json(b): Json<J>) -> Response {
    let client = addr::client_address(api.trust_proxy(), &parts.headers, &parts.extensions);
    let source = sso::source_bucket(&client);
    blocking(move || p_login_blocking(api, &source, b)).await
}

fn p_login_blocking(api: Arc<dyn PlatformApi>, source: &str, b: J) -> Response {
    match api.login_step_from(
        source,
        b["email"].as_str().unwrap_or(""),
        b["password"].as_str().unwrap_or(""),
    ) {
        Ok(out) => mfa::outcome(api.authenticator().as_deref(), out),
        // A refused read of the account is no wrong password, as on the instance login (UB2).
        Err(e) if obop_storage::fault::Fault::is_transient(&e) => unavailable(&e),
        Err(e) if e.contains("too many") => err(StatusCode::TOO_MANY_REQUESTS, e),
        Err(e) => err(StatusCode::UNAUTHORIZED, e),
    }
}

async fn p_me(State(api): Api, h: HeaderMap) -> Response {
    blocking(move || p_me_blocking(api, h)).await
}

fn p_me_blocking(api: Arc<dyn PlatformApi>, h: HeaderMap) -> Response {
    match api.me(bearer(&h)) {
        Ok(email) => match api
            .has_password(bearer(&h))
            .and_then(|password| Ok((password, api.external_provider(&email)?)))
        {
            Ok((password, provider)) => {
                let mut out = json!({"email": email, "password": password});
                if let Some(provider) = provider {
                    if !password && api.owner_login_available(&provider) {
                        out["owner_login"] = J::Bool(true);
                    }
                    out["provider"] = J::from(provider);
                }
                Json(out).into_response()
            }
            Err(_) => err(
                StatusCode::SERVICE_UNAVAILABLE,
                "the account could not be read, try again".into(),
            ),
        },
        Err(e) => err(StatusCode::UNAUTHORIZED, e),
    }
}

async fn p_list(State(api): Api, h: HeaderMap) -> Response {
    blocking(move || p_list_blocking(api, h)).await
}

fn p_list_blocking(api: Arc<dyn PlatformApi>, h: HeaderMap) -> Response {
    match api.list(bearer(&h)) {
        Ok(l) => Json(json!({"instances": l})).into_response(),
        Err(e) => err(StatusCode::UNAUTHORIZED, e),
    }
}

async fn p_create(State(api): Api, h: HeaderMap, Json(b): Json<J>) -> Response {
    blocking(move || p_create_blocking(api, h, b)).await
}

fn p_create_blocking(api: Arc<dyn PlatformApi>, h: HeaderMap, b: J) -> Response {
    match api.create_with(bearer(&h), b["name"].as_str().unwrap_or(""), &b) {
        Ok(i) => (StatusCode::ACCEPTED, Json(i)).into_response(),
        Err(e) if e == "not signed in" => err(StatusCode::UNAUTHORIZED, e),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

async fn p_launch(State(api): Api, h: HeaderMap, Path(id): Path<String>) -> Response {
    blocking(move || {
        let mut r = match api.launch(bearer(&h), &id) {
            Ok(result) => Json(result).into_response(),
            Err(e) if e == "not signed in" => err(StatusCode::UNAUTHORIZED, e),
            Err(_) => err(StatusCode::NOT_FOUND, "no such instance".into()),
        };
        oauth::harden(&mut r);
        r
    })
    .await
}

async fn p_delete(State(api): Api, h: HeaderMap, Path(id): Path<String>) -> Response {
    blocking(move || p_delete_blocking(api, h, id)).await
}

fn p_delete_blocking(api: Arc<dyn PlatformApi>, h: HeaderMap, id: String) -> Response {
    match api.delete(bearer(&h), &id) {
        Ok(i) => (StatusCode::ACCEPTED, Json(i)).into_response(),
        Err(e) if e == "not signed in" => err(StatusCode::UNAUTHORIZED, e),
        Err(e) if e == "no such instance" => err(StatusCode::NOT_FOUND, e),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

#[cfg(test)]
mod fault_answers {
    use super::*;
    use obop_commands::MfaError;

    fn retry_after(r: &Response) -> Option<String> {
        r.headers()
            .get(axum::http::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .map(String::from)
    }

    #[test]
    fn a_handler_error_that_is_the_stores_trouble_is_a_503_and_never_a_400() {
        use obop_storage::fault::{self, Fault};
        // The pool notes the refusal on the thread of the request; the answer rests on that, so a
        // text that merely begins with the word is the caller's own.
        let words = [
            ("storage_busy: every connection is in use", Fault::Busy, "1"),
            (
                "storage_unavailable: the database cannot be reached",
                Fault::Unavailable,
                "5",
            ),
        ];
        for (text, f, wait) in words {
            fault::clear();
            fault::note(f);
            let r = respond(Err(CallError::Handler(text.into())));
            assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE, "{text}");
            assert_eq!(retry_after(&r).as_deref(), Some(wait), "{text}");
            fault::clear();
            let r = respond(Err(CallError::Handler(text.into())));
            assert_eq!(
                r.status(),
                StatusCode::BAD_REQUEST,
                "no fault was noted: {text}"
            );
        }
        // An error of the command itself is still the caller's.
        let r = respond(Err(CallError::Handler("name is required".into())));
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    }

    /// J6: a write that waited out the write lock (`dispatcher.txn`) is a 503 the client may
    /// repeat after `Retry-After`, with `X-Obop-Applied`, never the 400 of a call that is wrong.
    #[test]
    fn a_write_that_waited_out_the_write_lock_is_a_503_with_a_time_to_wait() {
        obop_storage::fault::clear();
        let (r, lines) = super::log_capture::captured(|| {
            respond(Err(CallError::Handler(
                "lock_timeout: gave up waiting for the write lock dispatcher.txn (the limit is 60 s for each wait), which another write held".into(),
            )))
        });
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(retry_after(&r).as_deref(), Some("5"));
        assert_eq!(
            r.headers()
                .get("x-obop-applied")
                .and_then(|v| v.to_str().ok()),
            Some("none")
        );
        // The operator sees it as what it is, not as a fault of the store.
        assert_eq!(
            lines,
            vec!["write lock wait ran out on a call: lock_timeout"]
        );
    }

    #[test]
    fn two_factor_and_control_plane_errors_that_name_the_store_are_503_with_a_time_to_wait() {
        let busy = || "storage_timeout: a statement ran into its time limit".to_string();
        let r = mfa::mfa_error(MfaError::Unavailable(busy()));
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(retry_after(&r).as_deref(), Some("5"));
        // Without the store's code word it is the server-key message as before.
        let r = mfa::mfa_error(MfaError::Unavailable("OBOP_SECRET_KEY is not set".into()));
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(retry_after(&r).is_none());
        for status in [
            StatusCode::BAD_REQUEST,
            StatusCode::UNAUTHORIZED,
            StatusCode::NOT_FOUND,
        ] {
            let r = err(status, busy());
            assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE, "{status}");
            assert_eq!(retry_after(&r).as_deref(), Some("5"));
        }
        assert_eq!(
            err(StatusCode::UNAUTHORIZED, "invalid email or password".into()).status(),
            StatusCode::UNAUTHORIZED
        );
    }
}

#[cfg(test)]
mod log_tests {
    use super::log_capture::captured;
    use super::{CallError, StatusCode, log_safe, respond, unavailable};

    #[test]
    fn a_line_of_the_log_has_no_control_characters_and_a_bound() {
        assert_eq!(
            log_safe("a\nstorage fault on a call: forged\r\tb"),
            "a storage fault on a call: forged  b"
        );
        // The line and paragraph separators are not control characters and start a line in a
        // viewer that follows the Unicode rule: blanked as well.
        assert_eq!(
            log_safe("a\u{2028}forged\u{2029}b\u{85}c"),
            "a forged b c",
            "U+2028, U+2029 and the next-line control"
        );
        assert_eq!(log_safe(&"x".repeat(1000)).chars().count(), 300);
        assert_eq!(
            log_safe("all database connections are in use"),
            "all database connections are in use"
        );
    }

    #[test]
    fn a_shared_state_that_is_unavailable_writes_one_line_that_cannot_forge_another() {
        // A lock that was not granted: the 503 with a time to wait, and its line.
        let (r, lines) = captured(|| unavailable("lock wait expired for marker-lock"));
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(r.headers().contains_key(axum::http::header::RETRY_AFTER));
        assert_eq!(
            lines,
            vec!["shared state unavailable: lock wait expired for marker-lock".to_string()]
        );
        // A text that starts with a code word of the store and holds line breaks (it reaches
        // `unavailable` through `err` as it came): one line, the breaks blanked, the answer as before.
        let (r, lines) = captured(|| {
            unavailable("storage_busy: every connection is in use\nobop: forged\u{2028}line")
        });
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            lines,
            vec![
                "shared state unavailable: storage_busy: every connection is in use obop: forged line"
                    .to_string()
            ]
        );
    }

    #[test]
    fn a_storage_fault_on_a_call_writes_a_line_with_the_stores_text_and_never_the_callers() {
        use obop_storage::fault::{self, Fault};
        // The store's own refusal: its text is the operator's, with the breaks blanked.
        fault::clear();
        fault::note(Fault::Busy);
        let (r, lines) = captured(|| {
            respond(Err(CallError::Handler(
                "storage_busy: every connection is in use\nobop: forged".into(),
            )))
        });
        fault::clear();
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with("storage fault on a call: storage_busy"),
            "{lines:?}"
        );
        assert!(
            lines[0].ends_with("every connection is in use obop: forged"),
            "{lines:?}"
        );
        // A call that failed of its own after a fault was noted: the line has the code and none of
        // what the caller sent.
        fault::note(Fault::Busy);
        let (r, lines) = captured(|| {
            respond(Err(CallError::Handler(
                "name Ada Lovelace is taken\nobop: forged".into(),
            )))
        });
        fault::clear();
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            lines,
            vec!["storage fault on a call: storage_busy ".to_string()]
        );
        // No fault, no line.
        let (r, lines) = captured(|| respond(Err(CallError::Handler("name is required".into()))));
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert!(lines.is_empty(), "{lines:?}");
    }
}
