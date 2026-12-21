//! HTTP fixtures for the pinned discovery documents.
#[path = "../support/pin.rs"]
mod shared;
pub(crate) use shared::{answer, check, sha};

use crate::app::App;
use crate::login::{PW, send};
use obop_auth::{Auth, AuthConfig};
use serde_json::json;
use std::sync::Arc;

/// An instance whose anonymous documents are pinned: its name in the pin table, its router and
/// a token that works on it.
pub(crate) struct Instance {
    pub(crate) name: &'static str,
    pub(crate) router: axum::Router,
    pub(crate) token: String,
    /// The app behind the router, for a test that writes a record to its store.
    pub(crate) app: App,
}

/// The two instances the anonymous documents are pinned on: `dev`, over the development
/// authenticator (no OAuth server), and `auth`, over the real `Auth` (which has one). Both use
/// the default configuration, so a variable of the environment (`OBOP_PUBLIC_URL`) cannot move
/// a pin.
pub(crate) async fn instances() -> Vec<Instance> {
    let dev_app = App::new();
    dev_app.seed_demo();
    let dev = obop_http::router(
        obop_http::HttpState::with_mcp(
            dev_app.dispatcher.clone(),
            Arc::new(obop_cli::DevAuth::stock()),
            obop_http::mcp::McpConfig::default(),
        ),
        None,
    );
    let app = App::new();
    app.seed_demo();
    let auth = Arc::new(Auth::with_test_config(
        app.store.backend(),
        AuthConfig::insecure_dev(),
    ));
    auth.create_user("ada", PW, &["base.user".to_string()])
        .unwrap();
    let real = obop_http::router(
        obop_http::HttpState::with_mcp(
            app.dispatcher.clone(),
            auth,
            obop_http::mcp::McpConfig::default(),
        ),
        None,
    );
    let (s, b) = send(
        &real,
        "POST",
        None,
        "/api/auth/login",
        json!({"username": "ada", "password": PW}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let token = b["token"].as_str().unwrap().to_string();
    vec![
        Instance {
            name: "dev",
            router: dev,
            token: "dev-agent".into(),
            app: dev_app,
        },
        Instance {
            name: "auth",
            router: real,
            token,
            app,
        },
    ]
}

/// `GET path` as a client of `inst.test` behind a TLS proxy asks, with no token: the answer as
/// the pin hashes it, with the version of this build written as `<CORE_VERSION>`.
pub(crate) async fn document(r: &axum::Router, path: &str) -> String {
    exchange(r, "GET", path).await
}

/// As `document`, for any method and with an empty body.
pub(crate) async fn exchange(r: &axum::Router, method: &str, path: &str) -> String {
    exchange_as(r, method, path, None).await
}

/// As `exchange`, signed in with the bearer `token` when there is one.
pub(crate) async fn exchange_as(
    r: &axum::Router,
    method: &str,
    path: &str,
    token: Option<&str>,
) -> String {
    use tower::ServiceExt;
    let mut req = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", "inst.test")
        .header("x-forwarded-proto", "https");
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let req = req.body(axum::body::Body::empty()).unwrap();
    unversioned(&answer(r.clone().oneshot(req).await.unwrap()).await)
}

/// The text with the version of this build written as `<CORE_VERSION>`, so that a pin of a
/// document that names the version does not move with every release.
pub(crate) fn unversioned(text: &str) -> String {
    text.replace(obop_types::CORE_VERSION, "<CORE_VERSION>")
}
