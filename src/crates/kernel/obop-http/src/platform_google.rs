//! "Sign in with Google" on the control plane's sign-up app: three routes. The handlers are thin:
//! the platform decides (`obop-platform`, `google.rs`), these map its answers to redirects,
//! cookies and statuses.
//!
//! The round trip, and what each step holds:
//!
//! 1. `GET /api/platform/google/start`: the browser is sent to Google with a cookie that ties the
//!    sign-in to it. The cookie holds a random binder; the platform keeps only its hash.
//! 2. Google sends the browser back to `GET /api/platform/google/callback`. The platform checks
//!    the state and the cookie, trades the code for an id token, checks the token, finds or makes
//!    the account, and the browser is sent on to the sign-up app with a one-time code in the
//!    fragment of the address. Never a session: a session in an address would be in the browser's
//!    history and in every log of it.
//! 3. The app spends the code once at `POST /api/platform/google/exchange`, with the same cookie,
//!    and gets what a password sign-in gets: a session, or the demand for a second factor.
//!
//! Every failure of step 1 and 2 is the same redirect to the app with a fixed word in the fragment
//! (`#google_error=<word>`); no text of Google's, no address and no code is ever put in it. The
//! words are the ones the app knows (`web/apps/platform/src/google.tsx`).

use super::oauth::{cookie_value, harden, pair, parse_pairs, see_other, with_cookies};
use super::sso::is_navigation;
use super::{Api, addr, blocking, err, mfa};
use axum::Json;
use axum::extract::State;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::Value as J;

/// The cookie that ties a sign-in to the browser that began it.
pub const COOKIE: &str = "obop_google";
const COOKIE_PATH: &str = "/api/platform/google";
/// How long the cookie lives: as long as the flow row of the platform.
pub const COOKIE_SECS: u64 = 600;
/// The sign-up app. A relative address: the browser goes to the page it came from.
const APP: &str = "/app/";

/// Where to send the browser, and what ties the sign-in to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleStart {
    /// Google's sign-in page, with the request in its address.
    pub url: String,
    /// The secret that goes into the cookie and nowhere else.
    pub binder: String,
}

/// Why a sign-in could not begin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoogleStartError {
    /// Google sign-in is not set up on this control plane.
    NotOffered,
    /// Too many starts from this address: the seconds until it may begin again.
    TooMany(u64),
    /// The store refused a call.
    Unavailable,
}

/// What Google sent the browser back with. Each is length-bounded by the platform before use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoogleReturn {
    pub state: String,
    pub code: String,
    pub error: String,
}

/// What the return of the browser came to: the one-time code for the app, or the word of the
/// failure (`cancelled`, `unavailable`, `failed`, `exists`, `limited`, `address`, `unverified`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoogleBack {
    Code(String),
    Failed(&'static str),
}

fn cookie(value: &str, max_age: u64, secure: bool) -> String {
    format!(
        "{COOKIE}={value}; Max-Age={max_age}; Path={COOKIE_PATH}; HttpOnly; SameSite=Lax{}",
        if secure { "; Secure" } else { "" }
    )
}

fn clear_cookie(secure: bool) -> String {
    cookie("", 0, secure)
}

fn to_app(fragment: &str, cookies: &[String]) -> Response {
    with_cookies(see_other(&format!("{APP}#{fragment}")), cookies)
}

fn not_offered() -> Response {
    err(
        StatusCode::NOT_FOUND,
        "Sign in with Google is not set up on this control plane".into(),
    )
}

/// `GET /api/platform/google/start`: send the browser to Google. Only a navigation of the browser
/// (a click on the button) is served.
pub(crate) async fn p_start(State(api): Api, parts: Parts) -> Response {
    if !api.google_enabled() {
        return not_offered();
    }
    if !is_navigation(&parts) {
        return super::sso::not_a_navigation();
    }
    let client = addr::client_address(api.trust_proxy(), &parts.headers, &parts.extensions);
    blocking(move || {
        let secure = api.google_secure();
        match api.google_start(&client) {
            Ok(s) => with_cookies(see_other(&s.url), &[cookie(&s.binder, COOKIE_SECS, secure)]),
            Err(GoogleStartError::NotOffered) => not_offered(),
            Err(GoogleStartError::TooMany(_)) => to_app("google_error=limited", &[]),
            Err(GoogleStartError::Unavailable) => to_app("google_error=unavailable", &[]),
        }
    })
    .await
}

/// `GET /api/platform/google/callback`: Google sends the browser back. Whatever happens, the
/// browser ends up at the sign-up app.
pub(crate) async fn p_callback(State(api): Api, parts: Parts) -> Response {
    if !api.google_enabled() {
        return not_offered();
    }
    if !is_navigation(&parts) {
        return super::sso::not_a_navigation();
    }
    let client = addr::client_address(api.trust_proxy(), &parts.headers, &parts.extensions);
    let binder = cookie_value(&parts.headers, COOKIE).unwrap_or_default();
    let pairs = parts.uri.query().and_then(parse_pairs);
    blocking(move || {
        let secure = api.google_secure();
        let Some(pairs) = pairs else {
            return to_app("google_error=failed", &[clear_cookie(secure)]);
        };
        let q = GoogleReturn {
            state: pair(&pairs, "state").unwrap_or("").to_string(),
            code: pair(&pairs, "code").unwrap_or("").to_string(),
            error: pair(&pairs, "error").unwrap_or("").to_string(),
        };
        match api.google_back(&client, &q, &binder) {
            // The cookie stays: the app needs it for the one call that spends the code.
            GoogleBack::Code(code) => to_app(&format!("google={code}"), &[]),
            GoogleBack::Failed(word) => {
                to_app(&format!("google_error={word}"), &[clear_cookie(secure)])
            }
        }
    })
    .await
}

/// `POST /api/platform/google/exchange`: the app spends the one-time code, with the cookie of the
/// browser that signed in. The answer is that of a password sign-in.
pub(crate) async fn p_exchange(State(api): Api, h: HeaderMap, Json(b): Json<J>) -> Response {
    if !api.google_enabled() {
        return not_offered();
    }
    let code = b["code"].as_str().unwrap_or("").to_string();
    let binder = cookie_value(&h, COOKIE).unwrap_or_default();
    blocking(move || {
        let secure = api.google_secure();
        let mut r = match api.google_exchange(&code, &binder) {
            Ok(out) => mfa::outcome(api.authenticator().as_deref(), out),
            Err(e) => mfa::mfa_error(e),
        };
        harden(&mut r);
        // The code is spent and the cookie has done its work, whatever the answer.
        with_cookies(r, &[clear_cookie(secure)])
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cookie_is_http_only_lax_and_confined_to_the_google_routes() {
        let c = cookie("abc", 600, false);
        assert_eq!(
            c,
            "obop_google=abc; Max-Age=600; Path=/api/platform/google; HttpOnly; SameSite=Lax"
        );
        assert!(cookie("abc", 600, true).ends_with("; Secure"));
        let gone = clear_cookie(true);
        assert!(gone.starts_with("obop_google=; Max-Age=0;"), "{gone}");
    }

    #[test]
    fn a_failure_goes_back_to_the_app_with_a_word_and_never_a_text() {
        let r = to_app("google_error=failed", &[clear_cookie(false)]);
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        assert_eq!(r.headers()["location"], "/app/#google_error=failed");
        assert_eq!(r.headers().get_all("set-cookie").iter().count(), 1);
        assert_eq!(r.headers()["cache-control"], "no-store");
    }
}
