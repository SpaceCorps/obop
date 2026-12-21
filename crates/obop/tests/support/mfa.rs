use crate::app::App;
use crate::login::{PW, post, token};
use obop_auth::{Auth, AuthConfig, totp};
use serde_json::json;
use std::sync::Arc;

pub(crate) const T0: u64 = 1_700_000_010;

pub(crate) struct Rig {
    pub(crate) r: axum::Router,
    pub(crate) auth: Arc<Auth>,
}

pub(crate) fn rig(require_admins: bool) -> Rig {
    let app = App::new();
    app.seed_demo();
    let auth = Arc::new(Auth::with_test_config(
        app.store.backend(),
        AuthConfig {
            default_require_admins: require_admins,
            ..AuthConfig::insecure_dev()
        },
    ));
    auth.set_clock_for_test(T0);
    auth.create_user("root", PW, &["platform.admin".to_string()])
        .unwrap();
    auth.create_user("ada", PW, &["base.user".to_string()])
        .unwrap();
    auth.create_user("bob", PW, &["base.user".to_string()])
        .unwrap();
    let r = obop_http::router(
        obop_http::HttpState::new(app.dispatcher.clone(), auth.clone()),
        None,
    );
    Rig { r, auth }
}

/// Enrol over HTTP; returns the secret and the recovery codes.
pub(crate) async fn enrol(rig: &Rig, user: &str) -> (Vec<u8>, Vec<String>) {
    let t = token(&rig.r, user).await;
    let (s, b) = post(&rig.r, Some(&t), "/api/auth/mfa/begin", json!({})).await;
    assert_eq!(s, 200, "{b}");
    assert!(b["uri"].as_str().unwrap().starts_with("otpauth://totp/"));
    let secret = totp::base32_decode(b["secret"].as_str().unwrap()).unwrap();
    let code = totp::code_for_step(&secret, totp::step_at(T0));
    let (s, b) = post(
        &rig.r,
        Some(&t),
        "/api/auth/mfa/confirm",
        json!({"code": code}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let codes = b["recovery_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_string())
        .collect();
    (secret, codes)
}

pub(crate) fn code(secret: &[u8], at: u64) -> String {
    totp::code_for_step(secret, totp::step_at(at))
}

/// A well-formed code that is the code of none of the steps within ten of the one at `at`: a fixed
/// "000000" is the right code of about one random secret in 333,000 (K49), and a test that expects
/// a refusal of it then fails for no reason of its own.
pub(crate) fn wrong_code(secret: &[u8], at: u64) -> String {
    let cur = totp::step_at(at);
    let valid: Vec<String> = (cur.saturating_sub(10)..=cur + 10)
        .map(|s| totp::code_for_step(secret, s))
        .collect();
    (0u32..)
        .map(|n| format!("{n:06}"))
        .find(|c| !valid.contains(c))
        .expect("a million codes and a handful of valid ones")
}
