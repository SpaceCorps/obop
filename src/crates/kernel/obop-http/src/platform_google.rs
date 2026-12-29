//! Hosted Google and Microsoft sign-in. Provider-specific routes, cookies and fragments share
//! the flow described below for Google.
//! "Sign in with Google" on the control plane's sign-up app: four routes. The handlers are thin:
//! the platform decides (`obop-platform`, `google.rs`), these map its answers to redirects,
//! cookies and statuses.
//!
//! The round trip, and what each step holds:
//!
//! 1. `GET /api/platform/google/start`: the browser is sent to Google with a cookie that ties the
//!    sign-in to it. The cookie holds a random binder; the platform keeps only its hash. A browser
//!    that is at another name of this site (`www.`) is sent to the site's own address first:
//!    Google brings everybody back there, and a cookie stays with the name it was set at.
//! 2. Google sends the browser back to `GET /api/platform/google/callback`. The platform checks
//!    the state and the cookie, trades the code for an id token, checks the token, finds or makes
//!    the account, and the browser is sent on to the sign-up app with a one-time code in the
//!    fragment of the address. Never a session: a session in an address would be in the browser's
//!    history and in every log of it.
//! 3. The app spends the code once at `POST /api/platform/google/exchange`, with the binder in a
//!    cookie again, and gets what a password sign-in gets: a session, or the demand for a second
//!    factor.
//!
//! `GET /api/platform/google/confirm` begins the same round trip for a person who is signed in and
//! wants what cannot be taken back. It ends in a code of another name (`#google_confirm=`) that
//! signs nobody in: it is the proof that `platform_account` asks for.
//!
//! Every sign-in has cookies of its own, named after the secret in the address they belong to (the
//! `state`, then the code), so two tabs do not undo each other's sign-in, and an address somebody
//! made up clears nothing.
//!
//! Every failure of step 1 and 2 is the same redirect to the app with a fixed word in the fragment
//! (`#google_error=<word>`); no text of Google's, no address and no code is ever put in it. The
//! words are the ones the app knows (`web/apps/platform/src/google.tsx`).

use super::oauth::{cookie_value, harden, pair, parse_pairs, see_other, with_cookies};
use super::sso::{is_flow_id, is_navigation};
use super::{Api, PlatformApi, addr, blocking, err, mfa};
use axum::Json;
use axum::extract::State;
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::Response;
use serde_json::Value as J;
use std::sync::Arc;

/// What the names of the cookies that tie a sign-in to the browser that began it start with.
pub const COOKIE: &str = "obop_google_";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Google,
    Microsoft,
}
impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Microsoft => "microsoft",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::Microsoft => "Microsoft",
        }
    }
}

pub struct Proof<'a> {
    pub provider: Provider,
    pub code: &'a str,
    pub binder: &'a str,
}

pub(crate) fn routes(provider: Provider) -> axum::Router<Arc<dyn PlatformApi>> {
    let path = |action: &str| format!("/api/platform/{}/{action}", provider.name());
    use axum::routing::{get, post};
    axum::Router::new()
        .route(&path("start"), get(p_start))
        .route(&path("confirm"), get(p_confirm))
        .route(&path("callback"), get(p_callback))
        .route(&path("exchange"), post(p_exchange))
        .route(
            &path("delete-account"),
            post(super::platform_account::p_delete_external),
        )
        .layer(axum::Extension(provider))
}

/// How long the browser may take at Google's page: the life of the first cookie, and of the row
/// the platform keeps for the sign-in.
pub const FLOW_SECS: u64 = 600;
/// How long the app has to spend the one-time code (it does so at once): the life of the second
/// cookie, and of the row of the code.
pub const CODE_SECS: u64 = 60;
/// How long the proof that a signed-in person was at Google again is good for: they read once more
/// what goes before they decide.
pub const CONFIRM_SECS: u64 = 600;
/// Marks a start that was sent on to the site's own address, so it is sent on once only.
const AT_HOME: &str = "at=home";
/// The sign-up app. A relative address, and the return from Google is always at the site's own
/// address (`OBOP_PUBLIC_URL`), so that is where the person ends up.
const APP: &str = "/app/";

/// Where to send the browser, and what ties the sign-in to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleStart {
    /// Google's sign-in page, with the request in its address.
    pub url: String,
    /// The `state` in that address: the cookie is named after it.
    pub state: String,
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

/// What the return of the browser came to: the one-time code for the app, the proof that a
/// signed-in person was there (`p_confirm`), or the word of the failure (`cancelled`,
/// `unavailable`, `failed`, `exists`, `another`, `limited`, `address`, `unverified`, `not_yours`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoogleBack {
    Code(String),
    Confirmed(String),
    Failed(&'static str),
}

/// The name of the cookie that goes with a secret of ours (a `state` or a one-time code: 64 hex
/// digits). `None` for anything else: what a stranger put in an address never names a cookie.
pub(super) fn cookie_name(provider: Provider, secret: &str) -> Option<String> {
    is_flow_id(secret).then(|| format!("obop_{}_{}", provider.name(), &secret[..12]))
}

fn cookie(provider: Provider, name: &str, value: &str, max_age: u64, secure: bool) -> String {
    format!(
        "{name}={value}; Max-Age={max_age}; Path=/api/platform/{}; HttpOnly; SameSite=Lax{}",
        provider.name(),
        if secure { "; Secure" } else { "" }
    )
}

pub(super) fn clear_cookie(provider: Provider, name: &str, secure: bool) -> String {
    cookie(provider, name, "", 0, secure)
}

/// The word of a failure in a request whose store refused a call: `unavailable`, whatever step gave
/// up on it. A cancellation stays one.
fn under_fault(word: &'static str) -> &'static str {
    if word != "cancelled" && obop_storage::fault::noted().is_some() {
        "unavailable"
    } else {
        word
    }
}

/// Where a start at another name of this site goes on: the same address at the site's own name
/// (`home`, `https://obop.dev`). `None` when the browser is there, when the request does not say
/// where it is, and when it was sent on already: behind a proxy that rewrites the `Host` the two
/// never agree, and a browser sent round in a circle signs nobody in.
fn begin_at(home: &str, parts: &Parts) -> Option<String> {
    let at = parts
        .headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .or_else(|| parts.uri.authority().map(|a| a.as_str()))?;
    let (scheme, own) = home.split_once("://")?;
    let port = if scheme == "https" { ":443" } else { ":80" };
    let bare = |h: &str| h.strip_suffix(port).unwrap_or(h).to_ascii_lowercase();
    let sent_on = parts
        .uri
        .query()
        .is_some_and(|q| q.split('&').any(|p| p == AT_HOME));
    // The path is one of the two this router knows, never one somebody made up.
    (!sent_on && bare(at) != bare(own)).then(|| format!("{home}{}?{AT_HOME}", parts.uri.path()))
}

fn to_app(fragment: &str, cookies: &[String]) -> Response {
    with_cookies(see_other(&format!("{APP}#{fragment}")), cookies)
}

/// Google sign-in is off here, or it was switched off while the person was at Google or had the
/// button in front of them: the app says so and has the form.
fn switched_off(provider: Provider) -> Response {
    to_app(&format!("{}_error=unavailable", provider.name()), &[])
}

/// `GET /api/platform/google/start`: send the browser to Google. Only a navigation of the browser
/// (a click on the button) is served.
pub(crate) async fn p_start(
    State(api): Api,
    axum::Extension(provider): axum::Extension<Provider>,
    parts: Parts,
) -> Response {
    begin(api, parts, provider, false).await
}

/// `GET /api/platform/google/confirm`: the same for a person who is signed in and proves who they
/// are once more. What comes back signs nobody in.
pub(crate) async fn p_confirm(
    State(api): Api,
    axum::Extension(provider): axum::Extension<Provider>,
    parts: Parts,
) -> Response {
    begin(api, parts, provider, true).await
}

async fn begin(
    api: Arc<dyn PlatformApi>,
    parts: Parts,
    provider: Provider,
    confirm: bool,
) -> Response {
    if !is_navigation(&parts) {
        return super::sso::not_a_navigation();
    }
    if !api.external_enabled(provider) {
        return switched_off(provider);
    }
    if let Some(home) = begin_at(&api.external_home(provider), &parts) {
        return see_other(&home);
    }
    let client = addr::client_address(api.trust_proxy(), &parts.headers, &parts.extensions);
    blocking(move || {
        let secure = api.external_secure(provider);
        match if confirm {
            api.external_confirm_start(provider, &client)
        } else {
            api.external_start(provider, &client)
        } {
            Ok(s) => {
                let cookies: Vec<String> = cookie_name(provider, &s.state)
                    .map(|n| cookie(provider, &n, &s.binder, FLOW_SECS, secure))
                    .into_iter()
                    .collect();
                with_cookies(see_other(&s.url), &cookies)
            }
            Err(GoogleStartError::TooMany(_)) => {
                to_app(&format!("{}_error=limited", provider.name()), &[])
            }
            Err(GoogleStartError::NotOffered | GoogleStartError::Unavailable) => {
                switched_off(provider)
            }
        }
    })
    .await
}

/// `GET /api/platform/google/callback`: Google sends the browser back. Whatever happens, the
/// browser ends up at the sign-up app.
pub(crate) async fn p_callback(
    State(api): Api,
    axum::Extension(provider): axum::Extension<Provider>,
    parts: Parts,
) -> Response {
    if !is_navigation(&parts) {
        return super::sso::not_a_navigation();
    }
    if !api.external_enabled(provider) {
        return switched_off(provider);
    }
    let client = addr::client_address(api.trust_proxy(), &parts.headers, &parts.extensions);
    let Some(pairs) = parts.uri.query().and_then(parse_pairs) else {
        return to_app(&format!("{}_error=failed", provider.name()), &[]);
    };
    let of = |k: &str| pair(&pairs, k).unwrap_or("").to_string();
    let q = GoogleReturn {
        state: of("state"),
        code: of("code"),
        error: of("error"),
    };
    // The cookie of the sign-in that came back, and of no other one this browser has under way.
    let name = cookie_name(provider, &q.state);
    let binder = name
        .as_deref()
        .and_then(|n| cookie_value(&parts.headers, n))
        .unwrap_or_default();
    blocking(move || {
        let secure = api.external_secure(provider);
        // A `state` works once, so its cookie has done its work, whatever the answer.
        let mut cookies: Vec<String> = name
            .iter()
            .map(|n| clear_cookie(provider, n, secure))
            .collect();
        match api.external_back(provider, &client, &q, &binder) {
            GoogleBack::Code(code) => {
                // The app needs the binder once more, for the one call that spends the code.
                cookies.extend(
                    cookie_name(provider, &code)
                        .map(|n| cookie(provider, &n, &binder, CODE_SECS, secure)),
                );
                to_app(&format!("{}={code}", provider.name()), &cookies)
            }
            GoogleBack::Confirmed(code) => {
                cookies.extend(
                    cookie_name(provider, &code)
                        .map(|n| cookie(provider, &n, &binder, CONFIRM_SECS, secure)),
                );
                to_app(&format!("{}_confirm={code}", provider.name()), &cookies)
            }
            GoogleBack::Failed(word) => to_app(
                &format!("{}_error={}", provider.name(), under_fault(word)),
                &cookies,
            ),
        }
    })
    .await
}

/// `POST /api/platform/google/exchange`: the app spends the one-time code, with the cookie of the
/// browser that signed in. The answer is that of a password sign-in.
pub(crate) async fn p_exchange(
    State(api): Api,
    axum::Extension(provider): axum::Extension<Provider>,
    parts: Parts,
    Json(b): Json<J>,
) -> Response {
    if !api.external_enabled(provider) {
        return err(
            StatusCode::NOT_FOUND,
            format!(
                "Sign in with {} is not set up on this control plane",
                provider.label()
            ),
        );
    }
    let client = addr::client_address(api.trust_proxy(), &parts.headers, &parts.extensions);
    let code = b["code"].as_str().unwrap_or("").to_string();
    let name = cookie_name(provider, &code);
    let binder = name
        .as_deref()
        .and_then(|n| cookie_value(&parts.headers, n))
        .unwrap_or_default();
    blocking(move || {
        let secure = api.external_secure(provider);
        let mut r = match api.external_exchange(provider, &client, &code, &binder) {
            Ok(out) => mfa::outcome(api.authenticator().as_deref(), out),
            Err(e) => mfa::mfa_error(e),
        };
        harden(&mut r);
        // The code is spent and its cookie has done its work, whatever the answer.
        let cookies: Vec<String> = name
            .iter()
            .map(|n| clear_cookie(provider, n, secure))
            .collect();
        with_cookies(r, &cookies)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three routes over a platform that finishes every sign-in it is shown a binder for.
    struct Fixed {
        /// Google is set up.
        on: bool,
        home: &'static str,
        /// The binders the return and the exchange were called with.
        seen: std::sync::Mutex<Vec<String>>,
    }

    const STATE_A: &str = "aaaaaaaaaaaa0000000000000000000000000000000000000000000000000000";
    const STATE_B: &str = "bbbbbbbbbbbb0000000000000000000000000000000000000000000000000000";
    const CODE: &str = "cccccccccccc0000000000000000000000000000000000000000000000000000";

    impl crate::PlatformApi for Fixed {
        fn signup(&self, _: &str, _: &str) -> Result<String, String> {
            Err("no".into())
        }
        fn login(&self, _: &str, _: &str) -> Result<String, String> {
            Err("no".into())
        }
        fn me(&self, _: &str) -> Result<String, String> {
            Err("no".into())
        }
        fn list(&self, _: &str) -> Result<Vec<J>, String> {
            Ok(vec![])
        }
        fn create(&self, _: &str, _: &str) -> Result<J, String> {
            Err("no".into())
        }
        fn delete(&self, _: &str, _: &str) -> Result<J, String> {
            Err("no".into())
        }
        fn external_enabled(&self, _: Provider) -> bool {
            self.on
        }
        fn external_secure(&self, _: Provider) -> bool {
            true
        }
        fn external_home(&self, _: Provider) -> String {
            self.home.into()
        }
        fn external_start(&self, _: Provider, _: &str) -> Result<GoogleStart, GoogleStartError> {
            Ok(GoogleStart {
                url: "https://accounts.google.test/auth?state=x".into(),
                state: STATE_A.into(),
                binder: "binder-a".into(),
            })
        }
        fn external_back(
            &self,
            _: Provider,
            _: &str,
            q: &GoogleReturn,
            binder: &str,
        ) -> GoogleBack {
            self.seen.lock().unwrap().push(binder.into());
            if q.error == "access_denied" {
                GoogleBack::Failed("cancelled")
            } else if binder.is_empty() {
                GoogleBack::Failed("failed")
            } else if q.state == STATE_B {
                GoogleBack::Confirmed(CODE.into())
            } else {
                GoogleBack::Code(CODE.into())
            }
        }
        fn external_exchange(
            &self,
            _: Provider,
            _: &str,
            _: &str,
            binder: &str,
        ) -> Result<obop_commands::LoginOutcome, obop_commands::MfaError> {
            self.seen.lock().unwrap().push(binder.into());
            Err(obop_commands::MfaError::Expired)
        }
        fn external_confirm_start(
            &self,
            _: Provider,
            _: &str,
        ) -> Result<GoogleStart, GoogleStartError> {
            Ok(GoogleStart {
                url: "https://accounts.google.test/auth?state=again".into(),
                state: STATE_B.into(),
                binder: "binder-b".into(),
            })
        }
        /// Asks for the second factor first, as the platform does, and takes `123456` for it.
        fn delete_account_external(
            &self,
            token: &str,
            _: &str,
            proof: Proof<'_>,
            code: Option<&str>,
            _: Option<&str>,
        ) -> Result<usize, obop_commands::MfaError> {
            use obop_commands::MfaError;
            let Proof {
                code: proof,
                binder,
                ..
            } = proof;
            assert_eq!((token, proof), ("obs_ada", CODE));
            self.seen.lock().unwrap().push(binder.into());
            match code {
                None => Err(MfaError::Invalid("a code is needed".into())),
                Some("123456") => Ok(2),
                Some(_) => Err(MfaError::Denied("wrong code".into())),
            }
        }
    }

    fn app(home: &'static str) -> (std::sync::Arc<Fixed>, axum::Router) {
        app_with(true, home)
    }

    fn app_with(on: bool, home: &'static str) -> (std::sync::Arc<Fixed>, axum::Router) {
        let api = std::sync::Arc::new(Fixed {
            on,
            home,
            seen: std::sync::Mutex::default(),
        });
        (api.clone(), crate::platform_router(api, None))
    }

    async fn call(r: &axum::Router, req: axum::http::request::Builder, body: &str) -> Response {
        use tower::ServiceExt;
        r.clone()
            .oneshot(req.body(axum::body::Body::from(body.to_string())).unwrap())
            .await
            .unwrap()
    }

    fn get(path: &str, host: &str, cookie: &str) -> axum::http::request::Builder {
        let b = axum::http::Request::get(path).header("host", host);
        if cookie.is_empty() {
            b
        } else {
            b.header("cookie", cookie)
        }
    }

    fn cookies(r: &Response) -> Vec<String> {
        r.headers()
            .get_all("set-cookie")
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn the_cookie_is_http_only_lax_and_confined_to_the_google_routes() {
        let c = cookie(Provider::Google, "obop_google_x", "abc", 600, false);
        assert_eq!(
            c,
            "obop_google_x=abc; Max-Age=600; Path=/api/platform/google; HttpOnly; SameSite=Lax"
        );
        assert!(cookie(Provider::Google, "obop_google_x", "abc", 600, true).ends_with("; Secure"));
        let gone = clear_cookie(Provider::Google, "obop_google_x", true);
        assert!(gone.starts_with("obop_google_x=; Max-Age=0;"), "{gone}");
    }

    #[test]
    fn a_cookie_is_named_after_a_secret_of_ours_and_after_nothing_else() {
        assert_eq!(
            cookie_name(Provider::Google, STATE_A).as_deref(),
            Some("obop_google_aaaaaaaaaaaa")
        );
        for other in ["", "abc", "a; Path=/; x=", &"g".repeat(64), &"a".repeat(65)] {
            assert_eq!(cookie_name(Provider::Google, other), None, "{other:?}");
        }
    }

    #[test]
    fn a_failure_goes_back_to_the_app_with_a_word_and_never_a_text() {
        let r = to_app(
            "google_error=failed",
            &[clear_cookie(Provider::Google, "obop_google_x", false)],
        );
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        assert_eq!(r.headers()["location"], "/app/#google_error=failed");
        assert_eq!(r.headers().get_all("set-cookie").iter().count(), 1);
        assert_eq!(r.headers()["cache-control"], "no-store");
    }

    #[tokio::test]
    async fn a_browser_that_finds_google_switched_off_is_sent_back_to_the_app() {
        let (api, r) = app_with(false, "https://obop.test");
        let back = format!("/api/platform/google/callback?state={STATE_A}&code=x");
        for path in [
            "/api/platform/google/start",
            "/api/platform/google/confirm",
            back.as_str(),
        ] {
            let off = call(&r, get(path, "obop.test", ""), "").await;
            assert_eq!(off.status(), StatusCode::SEE_OTHER, "{path}");
            assert_eq!(
                off.headers()["location"],
                "/app/#google_error=unavailable",
                "{path}"
            );
            assert!(cookies(&off).is_empty());
            // A page that asks for the address as something else than a navigation gets nothing.
            let other = get(path, "obop.test", "").header("sec-fetch-mode", "cors");
            assert_eq!(call(&r, other, "").await.status(), StatusCode::BAD_REQUEST);
        }
        // The call the app makes itself is answered as a call.
        let spend = axum::http::Request::post("/api/platform/google/exchange")
            .header("content-type", "application/json");
        assert_eq!(
            call(&r, spend, "{\"code\":\"x\"}").await.status(),
            StatusCode::NOT_FOUND
        );
        assert!(api.seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_start_at_another_name_of_the_site_goes_on_at_its_own_address_once() {
        let (_, r) = app("https://obop.test");
        // `www` is another name: the browser goes to the site's own address, with no cookie yet.
        let at_www = call(
            &r,
            get("/api/platform/google/start", "www.obop.test", ""),
            "",
        )
        .await;
        assert_eq!(at_www.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            at_www.headers()["location"],
            "https://obop.test/api/platform/google/start?at=home"
        );
        assert!(cookies(&at_www).is_empty());
        // There, and with the mark whatever the name is (a proxy that rewrites it), it begins.
        for (path, host) in [
            ("/api/platform/google/start", "obop.test"),
            ("/api/platform/google/start", "OBOP.test:443"),
            ("/api/platform/google/start?at=home", "10.0.0.7:8080"),
        ] {
            let began = call(&r, get(path, host, ""), "").await;
            assert_eq!(
                began.headers()["location"],
                "https://accounts.google.test/auth?state=x",
                "{path} at {host}"
            );
            let set = cookies(&began);
            assert_eq!(set.len(), 1, "{set:?}");
            assert!(
                set[0].starts_with("obop_google_aaaaaaaaaaaa=binder-a; Max-Age=600; "),
                "{set:?}"
            );
        }
        // A request that does not say where it is begins too.
        let bare = axum::http::Request::get("/api/platform/google/start");
        let began = call(&r, bare, "").await;
        assert!(
            began.headers()["location"]
                .to_str()
                .unwrap()
                .contains("accounts.google.test")
        );
    }

    #[tokio::test]
    async fn microsoft_return_uses_only_its_own_cookie_path_and_fragment() {
        let (_, r) = app("https://obop.test");
        let path = format!("/api/platform/microsoft/callback?state={STATE_A}&code=x");
        let other = call(
            &r,
            get(&path, "obop.test", "obop_google_aaaaaaaaaaaa=binder-a"),
            "",
        )
        .await;
        assert_eq!(other.headers()["location"], "/app/#microsoft_error=failed");
        let ok = call(
            &r,
            get(&path, "obop.test", "obop_microsoft_aaaaaaaaaaaa=binder-a"),
            "",
        )
        .await;
        assert_eq!(ok.headers()["location"], format!("/app/#microsoft={CODE}"));
        let set = cookies(&ok);
        assert_eq!(set.len(), 2);
        assert!(set.iter().all(
            |c| c.starts_with("obop_microsoft_") && c.contains("Path=/api/platform/microsoft;")
        ));
    }

    #[tokio::test]
    async fn two_sign_ins_of_one_browser_do_not_undo_each_other() {
        let (api, r) = app("https://obop.test");
        let both = "obop_google_aaaaaaaaaaaa=binder-a; obop_google_bbbbbbbbbbbb=binder-b";
        // The first tab comes back: its own binder is read, and only its own cookie goes.
        let a = call(
            &r,
            get(
                &format!("/api/platform/google/callback?state={STATE_A}&code=x"),
                "obop.test",
                both,
            ),
            "",
        )
        .await;
        assert_eq!(a.headers()["location"], format!("/app/#google={CODE}"));
        let set = cookies(&a);
        assert_eq!(set.len(), 2, "{set:?}");
        assert!(set[0].starts_with("obop_google_aaaaaaaaaaaa=; Max-Age=0; "));
        assert!(set[1].starts_with("obop_google_cccccccccccc=binder-a; Max-Age=60; "));
        assert!(
            set.iter()
                .all(|c| c.contains("HttpOnly") && c.contains("Secure"))
        );
        // The second one was cancelled at Google: nothing but its own cookie goes either.
        let b = call(
            &r,
            get(
                &format!("/api/platform/google/callback?state={STATE_B}&error=access_denied"),
                "obop.test",
                "obop_google_bbbbbbbbbbbb=binder-b; obop_google_cccccccccccc=binder-a",
            ),
            "",
        )
        .await;
        assert_eq!(b.headers()["location"], "/app/#google_error=cancelled");
        let set = cookies(&b);
        assert_eq!(set.len(), 1, "{set:?}");
        assert!(set[0].starts_with("obop_google_bbbbbbbbbbbb=; Max-Age=0; "));
        // The app of the first tab spends its code with the binder of its own sign-in.
        let spent = call(
            &r,
            axum::http::Request::post("/api/platform/google/exchange")
                .header("content-type", "application/json")
                .header("cookie", "obop_google_cccccccccccc=binder-a"),
            &format!("{{\"code\":\"{CODE}\"}}"),
        )
        .await;
        assert!(cookies(&spent)[0].starts_with("obop_google_cccccccccccc=; Max-Age=0; "));
        assert_eq!(
            *api.seen.lock().unwrap(),
            ["binder-a", "binder-b", "binder-a"]
        );
    }

    /// Somebody who is signed in goes to Google once more: what comes back is another word than a
    /// sign-in's, with a cookie that lasts as long as the person may take to press the button, and
    /// it stays while the second factor is asked for again.
    #[tokio::test]
    async fn a_person_who_is_signed_in_comes_back_with_a_proof_and_not_with_a_sign_in() {
        let (api, r) = app("https://obop.test");
        // The same rules as for the start: its own address first, and no cookie before that.
        let at_www = call(
            &r,
            get("/api/platform/google/confirm", "www.obop.test", ""),
            "",
        )
        .await;
        assert_eq!(
            at_www.headers()["location"],
            "https://obop.test/api/platform/google/confirm?at=home"
        );
        let went = call(&r, get("/api/platform/google/confirm", "obop.test", ""), "").await;
        assert_eq!(
            went.headers()["location"],
            "https://accounts.google.test/auth?state=again"
        );
        assert!(cookies(&went)[0].starts_with("obop_google_bbbbbbbbbbbb=binder-b; Max-Age=600; "));
        let back = call(
            &r,
            get(
                &format!("/api/platform/google/callback?state={STATE_B}&code=x"),
                "obop.test",
                "obop_google_bbbbbbbbbbbb=binder-b",
            ),
            "",
        )
        .await;
        assert_eq!(
            back.headers()["location"],
            format!("/app/#google_confirm={CODE}")
        );
        let set = cookies(&back);
        assert!(
            set[1].starts_with("obop_google_cccccccccccc=binder-b; Max-Age=600; "),
            "{set:?}"
        );
        let delete = |code: &str| {
            let body = format!("{{\"proof\":\"{CODE}\"{code}}}");
            let req = axum::http::Request::post("/api/platform/google/delete-account")
                .header("content-type", "application/json")
                .header("authorization", "Bearer obs_ada")
                .header("cookie", "obop_google_cccccccccccc=binder-b");
            let r = r.clone();
            async move { call(&r, req, &body).await }
        };
        for (sent, status) in [("", 400), (",\"code\":\"000000\"", 401)] {
            let asked = delete(sent).await;
            assert_eq!(asked.status().as_u16(), status);
            assert!(cookies(&asked).is_empty(), "the proof is still good");
        }
        let done = delete(",\"code\":\"123456\"").await;
        assert_eq!(done.status(), StatusCode::OK);
        assert_eq!(done.headers()["cache-control"], "no-store");
        assert!(cookies(&done)[0].starts_with("obop_google_cccccccccccc=; Max-Age=0; "));
        let body = axum::body::to_bytes(done.into_body(), 1 << 16)
            .await
            .unwrap();
        let body: J = serde_json::from_slice(&body).unwrap();
        assert_eq!(body, serde_json::json!({"deleted": false, "instances": 2}));
        // The first is the trip itself.
        assert_eq!(*api.seen.lock().unwrap(), ["binder-b"; 4]);
    }

    #[tokio::test]
    async fn an_address_somebody_made_up_clears_no_cookie() {
        let (api, r) = app("https://obop.test");
        let held = "obop_google_aaaaaaaaaaaa=binder-a";
        for query in [
            "",
            "?state=x&code=y",
            "?state=%ff&code=y",
            "?state=a%3B%20Path%3D%2F&code=y",
        ] {
            let path = format!("/api/platform/google/callback{query}");
            let back = call(&r, get(&path, "obop.test", held), "").await;
            assert_eq!(
                back.headers()["location"],
                "/app/#google_error=failed",
                "{query}"
            );
            assert!(cookies(&back).is_empty(), "{query}");
        }
        // And the binder of the sign-in under way was not used for any of them.
        assert!(api.seen.lock().unwrap().iter().all(String::is_empty));
    }
}
