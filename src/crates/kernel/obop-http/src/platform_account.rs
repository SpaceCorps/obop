//! The end of an account of the control plane (D115): two routes, one for an account with a
//! password and one for an account that signs in with Google. The platform decides
//! (`obop-platform`, `account_end.rs`).
//!
//! Both ask for a session and, once more, for what the person signs in with: a session left open
//! somewhere must not be enough for something that cannot be taken back. The route for Google is
//! under `/api/platform/google`, because that is as far as the cookie goes that proves which
//! browser was there.

use super::oauth::{cookie_value, harden, with_cookies};
use super::platform_google::{Proof, Provider, clear_cookie, cookie_name};
use super::{Api, addr, bearer, blocking, mfa};
use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use obop_commands::MfaError;
use serde_json::{Value as J, json};

/// `instances` have to be taken down first; the account is gone when there is none.
fn answer(r: Result<usize, MfaError>) -> Response {
    let mut r = match r {
        Ok(n) => Json(json!({"deleted": n == 0, "instances": n})).into_response(),
        Err(e) => mfa::mfa_error(e),
    };
    harden(&mut r);
    r
}

/// `POST /api/platform/account/delete` with `password`, and `code` or `recovery_code` when the
/// account has two-factor on.
pub(crate) async fn p_delete(State(api): Api, h: HeaderMap, Json(b): Json<J>) -> Response {
    blocking(move || {
        answer(api.delete_account(
            bearer(&h),
            b["password"].as_str().unwrap_or(""),
            mfa::text(&b, "code"),
            mfa::text(&b, "recovery_code"),
        ))
    })
    .await
}

/// `POST /api/platform/google/delete-account` with `proof` (the code the browser came back from
/// Google with), and `code` or `recovery_code` when the account has two-factor on.
pub(crate) async fn p_delete_external(
    State(api): Api,
    axum::Extension(provider): axum::Extension<Provider>,
    parts: Parts,
    Json(b): Json<J>,
) -> Response {
    let client = addr::client_address(api.trust_proxy(), &parts.headers, &parts.extensions);
    blocking(move || {
        let proof = b["proof"].as_str().unwrap_or("");
        let name = cookie_name(provider, proof);
        let binder = name
            .as_deref()
            .and_then(|n| cookie_value(&parts.headers, n))
            .unwrap_or_default();
        let done = api.delete_account_external(
            bearer(&parts.headers),
            &client,
            Proof {
                provider,
                code: proof,
                binder: &binder,
            },
            mfa::text(&b, "code"),
            mfa::text(&b, "recovery_code"),
        );
        // A second factor that was mistyped is asked for again, and the proof is still good then:
        // its cookie goes only with the proof.
        let over = matches!(done, Ok(_) | Err(MfaError::Expired));
        let cookies: Vec<String> = name
            .iter()
            .filter(|_| over)
            .map(|n| clear_cookie(provider, n, api.external_secure(provider)))
            .collect();
        with_cookies(answer(done), &cookies)
    })
    .await
}
