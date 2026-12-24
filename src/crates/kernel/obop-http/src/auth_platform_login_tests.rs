//! The control-plane login answers a store fault as one (UB2): a 503 with a time to wait, never a
//! 401 that tells the person their password was wrong, and never the store's own text.

use super::*;
use axum::body::Body;
use axum::http::Request as HttpRequest;
use tower::ServiceExt;

/// A control plane whose login answers with `answer` and whose sign-up limit, when `wait` is set,
/// refuses every address for that many seconds.
struct Plane {
    answer: &'static str,
    wait: Option<u64>,
}

impl PlatformApi for Plane {
    fn signup_allowed(&self, _: &str) -> Result<(), u64> {
        self.wait.map_or(Ok(()), Err)
    }
    fn signup(&self, _: &str, _: &str) -> Result<String, String> {
        Err("no".into())
    }
    fn login(&self, _: &str, _: &str) -> Result<String, String> {
        Err(self.answer.into())
    }
    fn me(&self, _: &str) -> Result<String, String> {
        Err("no".into())
    }
    fn list(&self, _: &str) -> Result<Vec<J>, String> {
        Ok(Vec::new())
    }
    fn create(&self, _: &str, _: &str) -> Result<J, String> {
        Err("no".into())
    }
    fn delete(&self, _: &str, _: &str) -> Result<J, String> {
        Err("no".into())
    }
}

async fn login(answer: &'static str) -> (StatusCode, Option<String>, String) {
    let r = platform_router(Arc::new(Plane { answer, wait: None }), None);
    let req = HttpRequest::builder()
        .method("POST")
        .uri("/api/platform/login")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"email":"a@example.com","password":"x"}"#))
        .unwrap();
    let resp = r.oneshot(req).await.unwrap();
    let status = resp.status();
    let wait = resp
        .headers()
        .get(axum::http::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 16)
        .await
        .unwrap();
    (status, wait, String::from_utf8_lossy(&bytes).to_string())
}

#[tokio::test]
async fn a_refused_read_of_the_account_is_a_503_and_never_a_wrong_password() {
    let (s, wait, body) = login("storage_unavailable: connection refused (db.internal:5432)").await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(wait.is_some(), "a time to wait");
    assert!(!body.contains("db.internal"), "no store text: {body}");
    let (s, _, body) = login("storage_busy: every connection is in use").await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(!body.contains("every connection"), "no store text: {body}");
    // A wrong password is still a 401, and the lockout a 429.
    assert_eq!(
        login("invalid email or password").await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login("too many failed attempts, try again later").await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn a_refused_sign_up_is_a_429_that_points_at_retry_after_and_not_at_a_minute() {
    let r = platform_router(
        Arc::new(Plane {
            answer: "",
            wait: Some(2400),
        }),
        None,
    );
    let req = HttpRequest::builder()
        .method("POST")
        .uri("/api/platform/signup")
        .header("content-type", "application/json")
        .body(Body::from(
            r#"{"email":"a@example.com","password":"correct horse battery"}"#,
        ))
        .unwrap();
    let resp = r.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        resp.headers()
            .get(axum::http::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok()),
        Some("2400")
    );
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 16)
        .await
        .unwrap();
    let body: J = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["code"], "rate_limited");
    // The sentence the sign-up app matches (web/apps/platform/src/serverMessage.ts).
    assert_eq!(
        body["error"],
        "too many sign-ups from this address, try again later"
    );
    let hint = body["hint"].as_str().unwrap();
    assert!(hint.contains("Retry-After"), "{hint}");
    assert!(!hint.contains("minute"), "the limit counts an hour: {hint}");
}

/// Keeps the address each sign-in was given as its source, and refuses it.
#[derive(Default)]
struct Sources(std::sync::Mutex<Vec<String>>);

struct Recording(Arc<Sources>);

impl Recording {
    fn refuse(&self, source: &str) -> Result<obop_commands::LoginOutcome, String> {
        self.0.0.lock().unwrap().push(source.to_string());
        Err("invalid username or password".into())
    }
}

impl obop_commands::Authenticator for Recording {
    fn resolve(&self, _: &str) -> Option<obop_commands::Principal> {
        None
    }
    fn login(&self, _: &str, _: &str) -> Result<String, String> {
        Err("not in this test".into())
    }
    fn login_step_from(
        &self,
        source: &str,
        _: &str,
        _: &str,
    ) -> Result<obop_commands::LoginOutcome, String> {
        self.refuse(source)
    }
    fn issue_agent_token(
        &self,
        _: &obop_commands::Principal,
        _: &[String],
        _: &str,
    ) -> Result<String, String> {
        Err("not in this test".into())
    }
}

impl PlatformApi for Recording {
    fn signup(&self, _: &str, _: &str) -> Result<String, String> {
        Err("no".into())
    }
    fn login(&self, _: &str, _: &str) -> Result<String, String> {
        Err("not in this test".into())
    }
    fn login_step_from(
        &self,
        source: &str,
        _: &str,
        _: &str,
    ) -> Result<obop_commands::LoginOutcome, String> {
        self.refuse(source)
    }
    fn me(&self, _: &str) -> Result<String, String> {
        Err("no".into())
    }
    fn list(&self, _: &str) -> Result<Vec<J>, String> {
        Ok(Vec::new())
    }
    fn create(&self, _: &str, _: &str) -> Result<J, String> {
        Err("no".into())
    }
    fn delete(&self, _: &str, _: &str) -> Result<J, String> {
        Err("no".into())
    }
}

async fn sign_in_from(r: &Router, uri: &str, peer: &str) {
    let mut req = HttpRequest::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .header("x-forwarded-for", "192.0.2.1")
        .body(Body::from(
            r#"{"username":"a","email":"a@example.com","password":"x"}"#,
        ))
        .unwrap();
    req.extensions_mut().insert(axum::extract::ConnectInfo(
        peer.parse::<std::net::SocketAddr>().unwrap(),
    ));
    let resp = r.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn both_sign_in_routes_name_the_address_of_the_client() {
    let seen = Arc::new(Sources::default());
    let plane = platform_router(Arc::new(Recording(seen.clone())), None);
    let state = HttpState::new(
        Arc::new(obop_commands::Dispatcher::new()),
        Arc::new(Recording(seen.clone())),
    );
    let instance = router(state.clone(), None);
    for (r, uri) in [
        (&plane, "/api/platform/login"),
        (&instance, "/api/auth/login"),
    ] {
        // The peer of the socket, an IPv6 address by its /64; a header of the client is not read.
        sign_in_from(r, uri, "203.0.113.9:4000").await;
        sign_in_from(r, uri, "[2001:db8:1:2:aaaa::1]:4000").await;
    }
    // Behind a trusted proxy the address the proxy wrote counts.
    state.set_trust_proxy(true);
    sign_in_from(&instance, "/api/auth/login", "203.0.113.9:4000").await;
    assert_eq!(
        *seen.0.lock().unwrap(),
        [
            "203.0.113.9",
            "2001:db8:1:2::/64",
            "203.0.113.9",
            "2001:db8:1:2::/64",
            "192.0.2.1",
        ]
    );
}
