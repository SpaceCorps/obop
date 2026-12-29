//! "Continue with Google" on the control plane, against a stand-in for Google on a loopback port
//! that signs real RS256 id tokens (the key of the passkey tests' fixture). It proves how this
//! control plane behaves given what Google's documentation says Google sends; it proves nothing
//! about Google itself, and nothing here has talked to Google.

use super::*;
use crate::google::{Google, GoogleConfig, PROVIDER};
use crate::{settings, testhttp};
use obop_auth::oidc::soft::StandIn;
use obop_auth::webauthn::{b64url, sha256};
use obop_commands::{LoginOutcome, MfaError};
use obop_http::PlatformApi;
use obop_http::platform_google::{GoogleBack, GoogleReturn, GoogleStart, GoogleStartError};
use provision::Fake;
use std::collections::HashMap;
use std::sync::Mutex;

const CLIENT: &str = "1234567890-abcdefghijklmnopqrstuvwxyz012345.apps.googleusercontent.com";
const OTHER_CLIENT: &str = "9999999999-zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz.apps.googleusercontent.com";
const SECRET: &str = "GOCSPX-stand-in-secret-value";
const PUBLIC: &str = "https://obop.test";
const REDIRECT: &str = "https://obop.test/api/platform/google/callback";
const T0: u64 = 1_800_000_000;
const ADA: &str = "ada@example.test";

struct Rig {
    p: Arc<Platform>,
    fake: Arc<Fake>,
    google: StandIn,
    /// What the token endpoint of the stand-in answers: the status and the id token.
    token: Arc<Mutex<(u16, String)>>,
    /// The key set the stand-in publishes.
    keys: Arc<Mutex<String>>,
    /// Every request the stand-in saw, raw.
    seen: Arc<Mutex<Vec<String>>>,
}

fn rig() -> Rig {
    let google = StandIn::new();
    let token = Arc::new(Mutex::new((200u16, String::new())));
    let keys = Arc::new(Mutex::new(google.jwks()));
    let (t, k) = (token.clone(), keys.clone());
    let (port, seen) = testhttp::serve(move |req| {
        if req.starts_with("POST /token ") || req.starts_with("POST /common/oauth2/v2.0/token ") {
            let (status, id) = t.lock().unwrap().clone();
            let body = if status == 200 {
                json!({
                    "access_token": "ya29.stand-in-access-token",
                    "expires_in": 3599,
                    "scope": "openid https://www.googleapis.com/auth/userinfo.email",
                    "token_type": "Bearer",
                    "id_token": id,
                })
            } else {
                json!({"error": "invalid_grant", "error_description": "Bad Request"})
            };
            (status, body.to_string())
        } else if req.starts_with("GET /oauth2/v3/certs ")
            || req.starts_with("GET /common/discovery/v2.0/keys ")
        {
            (200, k.lock().unwrap().clone())
        } else {
            (404, "{}".into())
        }
    });
    let backend = obop_storage::open("memory:").unwrap();
    let fake = Arc::new(Fake::default());
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        fake.clone(),
    );
    p.set_retry_policy(recovery::RetryPolicy::instant());
    p.set_clock(T0);
    p.set_google(Some(
        Google::new(GoogleConfig {
            client_id: CLIENT.into(),
            client_secret: SECRET.into(),
            public_url: PUBLIC.into(),
            test_base: Some(format!("http://127.0.0.1:{port}")),
        })
        .unwrap(),
    ));
    Rig {
        p,
        fake,
        google,
        token,
        keys,
        seen,
    }
}

/// A sign-in that was begun: what the browser holds and what Google was asked.
struct Begun {
    url: String,
    path: String,
    q: HashMap<String, String>,
    state: String,
    nonce: String,
    binder: String,
}

fn begin_from(r: &Rig, client: &str) -> Begun {
    begun(r.p.google_start(client).unwrap())
}

fn begun(s: GoogleStart) -> Begun {
    let u = url::Url::parse(&s.url).unwrap();
    let q: HashMap<String, String> = u
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    Begun {
        path: u.path().to_string(),
        state: q["state"].clone(),
        nonce: q["nonce"].clone(),
        binder: s.binder,
        url: s.url,
        q,
    }
}

fn begin(r: &Rig) -> Begun {
    begin_from(r, "")
}

/// The claims Google sends for a person who just signed in, as the documentation lists them.
fn claims(nonce: &str, sub: &str, email: &str) -> J {
    json!({
        "iss": "https://accounts.google.com",
        "azp": CLIENT,
        "aud": CLIENT,
        "sub": sub,
        "email": email,
        "email_verified": true,
        "nonce": nonce,
        "iat": T0,
        "exp": T0 + 3600,
    })
}

/// Make the token endpoint of the stand-in answer with a token for these claims.
fn say(r: &Rig, claims: &J) {
    *r.token.lock().unwrap() = (200, r.google.token(claims));
}

fn returned(b: &Begun, code: &str, error: &str) -> GoogleReturn {
    GoogleReturn {
        state: b.state.clone(),
        code: code.into(),
        error: error.into(),
    }
}

fn back_from(r: &Rig, client: &str, b: &Begun) -> GoogleBack {
    r.p.google_back(
        client,
        &returned(b, "the-authorization-code", ""),
        &b.binder,
    )
}

fn back(r: &Rig, b: &Begun) -> GoogleBack {
    back_from(r, "", b)
}

fn code_of(back: GoogleBack) -> String {
    match back {
        GoogleBack::Code(c) => c,
        other => panic!("no sign-in: {other:?}"),
    }
}

fn word_of(back: GoogleBack) -> &'static str {
    match back {
        GoogleBack::Failed(w) => w,
        other => panic!("it worked: {other:?}"),
    }
}

fn session_of(out: Result<LoginOutcome, MfaError>) -> String {
    match out {
        Ok(LoginOutcome::Session { token, .. }) => token,
        _ => panic!("no session"),
    }
}

/// A whole sign-in as a person who has no trouble: the session.
fn google_session(r: &Rig, sub: &str, email: &str) -> String {
    let b = begin(r);
    say(r, &claims(&b.nonce, sub, email));
    let code = code_of(back(r, &b));
    session_of(r.p.google_exchange("", &code, &b.binder))
}

fn wait_for(p: &Platform, tok: &str, id: &str, status: &str) -> Instance {
    for _ in 0..3000 {
        let i = p.get(tok, id).unwrap();
        if i.status == status {
            return i;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("never reached {status}");
}

fn form_of(req: &str) -> HashMap<String, String> {
    let body = req.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    url::form_urlencoded::parse(body.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

/// How many lines of this kind the security log holds.
fn logged(r: &Rig, kind: &str) -> usize {
    r.p.backend
        .list(obop_commands::audit::EVENT_TABLE)
        .unwrap()
        .iter()
        .filter(|(_, f)| f["kind"] == kind)
        .count()
}

fn requests(r: &Rig, line: &str) -> Vec<String> {
    r.seen
        .lock()
        .unwrap()
        .iter()
        .filter(|q| q.starts_with(line))
        .cloned()
        .collect()
}

// ---- the request -----------------------------------------------------------------------------

#[test]
fn the_browser_is_sent_to_google_asking_for_nothing_but_who_the_person_is() {
    let r = rig();
    let b = begin(&r);
    assert_eq!(b.path, "/o/oauth2/v2/auth");
    let q = &b.q;
    assert_eq!(q["client_id"], CLIENT);
    assert_eq!(q["redirect_uri"], REDIRECT);
    assert_eq!(q["response_type"], "code");
    let mut scope: Vec<&str> = q["scope"].split(' ').collect();
    scope.sort_unstable();
    assert_eq!(scope, ["email", "openid"], "no profile, no offline access");
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["prompt"], "select_account");
    assert_eq!(q["code_challenge"].len(), 43);
    for k in [
        "access_type",
        "login_hint",
        "hd",
        "include_granted_scopes",
        "client_secret",
        "code_verifier",
    ] {
        assert!(!q.contains_key(k), "{k} is not asked for");
    }
    for secret in [&b.state, &b.nonce, &b.binder] {
        assert_eq!(secret.len(), 64);
        assert!(secret.bytes().all(|c| c.is_ascii_hexdigit()));
    }
    assert_ne!(b.state, b.nonce);
    assert_ne!(b.state, b.binder);
    // The state the cookie is named after is the one in the address.
    let s = r.p.google_start("").unwrap();
    assert!(s.url.contains(&format!("state={}", s.state)));
    // The binder is for the cookie of the browser and for nothing else, and the secret is for the
    // token call and nothing else.
    assert!(!b.url.contains(&b.binder));
    assert!(!b.url.contains(SECRET));
    // The store holds no row under the state itself: it holds the hash of it.
    assert!(
        r.p.backend
            .kv_get(&format!("platform.google.flow:{}", b.state))
            .unwrap()
            .is_none()
    );
    // Two sign-ins share nothing.
    let c = begin(&r);
    assert_ne!(b.state, c.state);
    assert_ne!(b.nonce, c.nonce);
    assert_ne!(b.binder, c.binder);
    assert_ne!(b.q["code_challenge"], c.q["code_challenge"]);
}

#[test]
fn a_control_plane_without_google_settings_offers_nothing() {
    let r = rig();
    r.p.set_google(None);
    assert_eq!(
        r.p.google_start("").unwrap_err(),
        GoogleStartError::NotOffered
    );
    let api = Api(r.p.clone());
    assert!(!api.external_enabled(Provider::Google));
    assert_eq!(api.plans().unwrap()["google"], false);
    // A return, and the spending of a code, are refused with nothing read.
    let b = Begun {
        url: String::new(),
        path: String::new(),
        q: HashMap::new(),
        state: "0".repeat(64),
        nonce: String::new(),
        binder: "b".into(),
    };
    assert_eq!(word_of(back(&r, &b)), "unavailable");
    assert_eq!(
        r.p.google_exchange("", &"0".repeat(64), "b").unwrap_err(),
        MfaError::NotFound
    );
}

#[test]
fn the_plans_say_google_is_offered_when_it_is() {
    let r = rig();
    let api = Api(r.p.clone());
    assert!(api.external_enabled(Provider::Google));
    assert!(
        api.external_secure(Provider::Google),
        "the public address is https"
    );
    assert_eq!(api.plans().unwrap()["google"], true);
}

// ---- a person signs in ---------------------------------------------------------------------------

#[test]
fn a_new_person_gets_an_account_with_no_password_and_a_session() {
    let r = rig();
    let b = begin(&r);
    say(
        &r,
        &claims(&b.nonce, "110169484474386276334", "Ada@Example.test"),
    );
    let code = code_of(back(&r, &b));
    // What comes back to the browser is a code for the sign-up app, not a session.
    assert_eq!(code.len(), 64);
    assert!(r.p.me(&code).is_err());
    assert!(r.p.auth.resolve(&code).is_none());
    let token = session_of(r.p.google_exchange("", &code, &b.binder));
    assert_eq!(r.p.me(&token).unwrap(), ADA);
    assert!(r.p.auth.account_exists(ADA).unwrap());
    assert!(!r.p.auth.has_password(ADA).unwrap());
    assert_eq!(
        r.p.auth
            .external_account(PROVIDER, "110169484474386276334")
            .unwrap()
            .as_deref(),
        Some(ADA)
    );
    // No password signs in to it, not even the empty one or a long one.
    assert!(r.p.login(ADA, "correct horse battery").is_err());
    assert!(r.p.login(ADA, "").is_err());
    let api = Api(r.p.clone());
    assert_eq!(api.has_password(&token), Ok(false));
}

#[test]
fn the_token_call_carries_the_proof_key_the_secret_and_the_address_it_was_begun_with() {
    let r = rig();
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    code_of(back(&r, &b));
    let calls = requests(&r, "POST /token ");
    assert_eq!(calls.len(), 1);
    let f = form_of(&calls[0]);
    assert_eq!(f["grant_type"], "authorization_code");
    assert_eq!(f["code"], "the-authorization-code");
    assert_eq!(f["client_id"], CLIENT);
    assert_eq!(f["client_secret"], SECRET);
    assert_eq!(f["redirect_uri"], REDIRECT);
    // The verifier is the one whose hash was sent to Google at the start.
    assert_eq!(
        b64url(&sha256(f["code_verifier"].as_bytes())),
        b.q["code_challenge"]
    );
    // The key set was read once, and nothing else was asked of Google.
    assert_eq!(requests(&r, "GET /oauth2/v3/certs ").len(), 1);
    assert_eq!(r.seen.lock().unwrap().len(), 2);
}

#[test]
fn the_same_google_account_is_the_same_account_even_when_its_address_changed() {
    let r = rig();
    let first = google_session(&r, "sub-1", ADA);
    assert_eq!(r.p.me(&first).unwrap(), ADA);
    // Google now says another address for the same account: the account here is still the one.
    let second = google_session(&r, "sub-1", "ada@new-name.test");
    assert_eq!(r.p.me(&second).unwrap(), ADA);
    assert!(!r.p.auth.account_exists("ada@new-name.test").unwrap());
    assert_eq!(r.p.auth.user_count(), 1);
}

#[test]
fn an_account_that_exists_is_never_taken_over_by_an_identity_with_its_address() {
    let r = rig();
    r.p.signup(ADA, "correct horse battery").unwrap();
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-2", ADA));
    assert_eq!(word_of(back(&r, &b)), "exists");
    // Nothing was bound and the password still signs in.
    assert!(
        r.p.auth
            .external_account(PROVIDER, "sub-2")
            .unwrap()
            .is_none()
    );
    assert!(r.p.auth.has_password(ADA).unwrap());
    r.p.login(ADA, "correct horse battery").unwrap();
    // Nor is an account that Google made taken over by another Google account with its address.
    google_session(&r, "sub-3", "grace@example.test");
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-4", "grace@example.test"));
    // It has no password, so the person is not sent to look for one.
    assert_eq!(word_of(back(&r, &b)), "another");
    assert_eq!(r.p.auth.user_count(), 2);
}

#[test]
fn an_account_that_was_removed_by_hand_leaves_no_way_into_the_next_one_of_its_name() {
    let r = rig();
    google_session(&r, "sub-1", ADA);
    // The account record is removed, the binding is forgotten: the person can come back.
    assert!(r.p.backend.delete("auth_user", ADA).unwrap());
    let again = google_session(&r, "sub-1", ADA);
    assert_eq!(r.p.me(&again).unwrap(), ADA);
    // Removed again, and somebody signs up with the address and a password before that.
    assert!(r.p.backend.delete("auth_user", ADA).unwrap());
    r.p.signup(ADA, "correct horse battery").unwrap();
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    assert_eq!(word_of(back(&r, &b)), "exists");
    assert!(r.p.auth.has_password(ADA).unwrap());
}

#[test]
fn a_second_factor_that_is_asked_for_is_not_yet_a_sign_in() {
    let r = rig();
    google_session(&r, "sub-1", ADA);
    assert_eq!(logged(&r, "google_login"), 1);
    let mut on = obop_storage::Fields::new();
    on.insert("mfa_enabled".into(), J::Bool(true));
    r.p.backend.update("auth_user", ADA, &on).unwrap();
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    let code = code_of(back(&r, &b));
    assert!(matches!(
        r.p.google_exchange("", &code, &b.binder),
        Ok(LoginOutcome::MfaRequired { .. })
    ));
    assert_eq!(logged(&r, "google_login"), 1, "nobody is in yet");
}

#[test]
fn an_address_that_cannot_name_an_account_gets_a_word_and_makes_none() {
    let r = rig();
    // Addresses Google may well send that the name of an account here does not allow (letters,
    // digits and `. _ - @`): a plus tag, an apostrophe.
    for email in ["ada+tag@example.test", "o'brien@example.test"] {
        let b = begin(&r);
        say(&r, &claims(&b.nonce, "sub-1", email));
        assert_eq!(word_of(back(&r, &b)), "address", "{email}");
    }
    // An address with a space is no address at all: the token is refused, not the name.
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", "a b@example.test"));
    assert_eq!(word_of(back(&r, &b)), "failed");
    assert_eq!(r.p.auth.user_count(), 0);
}

#[test]
fn a_token_that_is_not_for_this_sign_in_makes_no_account() {
    let r = rig();
    let other_key = StandIn::with_other_key();
    type Change = Box<dyn Fn(&mut J)>;
    let table: Vec<(&str, Change)> = vec![
        (
            "another nonce",
            Box::new(|c: &mut J| c["nonce"] = "other".into()),
        ),
        (
            "another client",
            Box::new(|c: &mut J| c["aud"] = OTHER_CLIENT.into()),
        ),
        (
            "another party",
            Box::new(|c: &mut J| c["azp"] = OTHER_CLIENT.into()),
        ),
        (
            "another issuer",
            Box::new(|c: &mut J| c["iss"] = "https://evil.test".into()),
        ),
        (
            "an old token",
            Box::new(|c: &mut J| c["exp"] = (T0 - 600).into()),
        ),
        (
            "no subject",
            Box::new(|c: &mut J| {
                c.as_object_mut().unwrap().remove("sub");
            }),
        ),
        (
            "no address",
            Box::new(|c: &mut J| {
                c.as_object_mut().unwrap().remove("email");
            }),
        ),
    ];
    for (why, change) in table {
        let b = begin(&r);
        let mut c = claims(&b.nonce, "sub-1", ADA);
        change(&mut c);
        say(&r, &c);
        assert_eq!(word_of(back(&r, &b)), "failed", "{why}");
    }
    // A token signed with a key that is not in Google's key set.
    let b = begin(&r);
    *r.token.lock().unwrap() = (200, other_key.token(&claims(&b.nonce, "sub-1", ADA)));
    assert_eq!(word_of(back(&r, &b)), "failed", "a forged signature");
    // Google not having confirmed the address is the one case with its own word.
    let b = begin(&r);
    let mut c = claims(&b.nonce, "sub-1", ADA);
    c["email_verified"] = false.into();
    say(&r, &c);
    assert_eq!(word_of(back(&r, &b)), "unverified");
    assert_eq!(r.p.auth.user_count(), 0);
}

#[test]
fn what_google_refuses_and_what_it_cannot_answer_are_different_words() {
    let r = rig();
    let b = begin(&r);
    let denied =
        r.p.google_back("", &returned(&b, "", "access_denied"), &b.binder);
    assert_eq!(word_of(denied), "cancelled");
    let b = begin(&r);
    let other =
        r.p.google_back("", &returned(&b, "", "server_error"), &b.binder);
    assert_eq!(word_of(other), "failed");
    // The token endpoint says no (a used or old code, a wrong secret): failed.
    let b = begin(&r);
    *r.token.lock().unwrap() = (400, String::new());
    assert_eq!(word_of(back(&r, &b)), "failed");
    // The token endpoint is broken: try again later.
    let b = begin(&r);
    *r.token.lock().unwrap() = (503, String::new());
    assert_eq!(word_of(back(&r, &b)), "unavailable");
    // An answer with no id token.
    let b = begin(&r);
    *r.token.lock().unwrap() = (200, String::new());
    assert_eq!(word_of(back(&r, &b)), "failed");
    assert_eq!(r.p.auth.user_count(), 0);
}

// ---- who may finish a sign-in ------------------------------------------------------------------

#[test]
fn a_return_must_come_from_the_browser_that_began_the_sign_in() {
    let r = rig();
    // No cookie, another browser's cookie, and a cookie that is not even one of ours.
    let other = begin(&r);
    for binder in ["", other.binder.as_str(), "x"] {
        let c = begin(&r);
        say(&r, &claims(&c.nonce, "sub-1", ADA));
        let got =
            r.p.google_back("", &returned(&c, "the-authorization-code", ""), binder);
        assert_eq!(word_of(got), "failed", "binder {binder:?}");
    }
    // A return that failed that test spent the sign-in: the right cookie does not revive it.
    let c = begin(&r);
    say(&r, &claims(&c.nonce, "sub-1", ADA));
    r.p.google_back("", &returned(&c, "the-authorization-code", ""), "");
    assert_eq!(word_of(back(&r, &c)), "failed");
    // And nothing was asked of Google for any of them.
    assert!(requests(&r, "POST /token ").is_empty());
    assert_eq!(r.p.auth.user_count(), 0);
}

#[test]
fn a_sign_in_is_finished_once_and_not_after_ten_minutes() {
    let r = rig();
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    code_of(back(&r, &b));
    assert_eq!(word_of(back(&r, &b)), "failed", "the state is used once");
    // Ten minutes at Google's page is too long.
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    r.p.set_clock(T0 + 601);
    assert_eq!(word_of(back(&r, &b)), "failed");
    // A state nobody made, and one of the wrong shape, ask nothing of the store or of Google. Only
    // the first return of this test, the good one, called the token endpoint.
    assert_eq!(requests(&r, "POST /token ").len(), 1);
    for state in ["", "abc", &"0".repeat(64), &"G".repeat(64), &"0".repeat(65)] {
        let got = r.p.google_back(
            "",
            &GoogleReturn {
                state: state.to_string(),
                code: "c".into(),
                error: String::new(),
            },
            "b",
        );
        assert_eq!(word_of(got), "failed");
    }
    assert_eq!(
        requests(&r, "POST /token ").len(),
        1,
        "nothing but the good return asked Google"
    );
}

#[test]
fn the_one_time_code_is_spent_once_and_only_with_the_cookie_of_the_browser() {
    let r = rig();
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    let code = code_of(back(&r, &b));
    // Spent by another browser: refused, and the code is gone for the right one too.
    assert_eq!(
        r.p.google_exchange("", &code, "not-the-cookie")
            .unwrap_err(),
        MfaError::Expired
    );
    assert_eq!(
        r.p.google_exchange("", &code, &b.binder).unwrap_err(),
        MfaError::Expired
    );
    // Spent twice.
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    let code = code_of(back(&r, &b));
    session_of(r.p.google_exchange("", &code, &b.binder));
    assert_eq!(
        r.p.google_exchange("", &code, &b.binder).unwrap_err(),
        MfaError::Expired
    );
    // Spent without a cookie, and a code nobody made.
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    let code = code_of(back(&r, &b));
    assert_eq!(
        r.p.google_exchange("", &code, "").unwrap_err(),
        MfaError::Expired
    );
    assert_eq!(
        r.p.google_exchange("", &"0".repeat(64), &b.binder)
            .unwrap_err(),
        MfaError::Expired
    );
    assert_eq!(
        r.p.google_exchange("", "short", &b.binder).unwrap_err(),
        MfaError::Expired
    );
    // Spent after a minute.
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    let code = code_of(back(&r, &b));
    r.p.set_clock(T0 + 61);
    assert_eq!(
        r.p.google_exchange("", &code, &b.binder).unwrap_err(),
        MfaError::Expired
    );
}

#[test]
fn an_account_that_changed_its_credentials_or_was_disabled_meanwhile_is_not_signed_in() {
    let r = rig();
    google_session(&r, "sub-1", ADA);
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    let code = code_of(back(&r, &b));
    // An administrator disables the account between the return and the spending of the code.
    let mut f = r.p.backend.get("auth_user", ADA).unwrap().unwrap();
    f.insert("disabled".into(), J::Bool(true));
    r.p.backend.update("auth_user", ADA, &f).unwrap();
    assert_eq!(
        r.p.google_exchange("", &code, &b.binder).unwrap_err(),
        MfaError::Expired
    );
}

// ---- the person at a signed-in session, once more ----------------------------------------------

/// A trip to Google of somebody who is signed in: what the browser came back with, and its cookie.
fn confirm(r: &Rig, sub: &str, email: &str) -> (GoogleBack, String) {
    let b = begun(r.p.google_confirm_start("").unwrap());
    say(r, &claims(&b.nonce, sub, email));
    (back(r, &b), b.binder)
}

fn proof(r: &Rig, sub: &str, email: &str) -> (String, String) {
    match confirm(r, sub, email) {
        (GoogleBack::Confirmed(code), binder) => (code, binder),
        (other, _) => panic!("not confirmed: {other:?}"),
    }
}

fn change(r: &Rig, k: &str, v: J) {
    let mut f = obop_storage::Fields::new();
    f.insert(k.into(), v);
    r.p.backend.update("auth_user", ADA, &f).unwrap();
}

#[test]
fn a_person_who_signs_in_with_google_deletes_the_account_after_google_once_more() {
    let r = rig();
    let tok = google_session(&r, "sub-1", ADA);
    // They have no password here to be asked for.
    assert_eq!(
        r.p.delete_account(&tok, "whatever they type", None, None),
        Err(MfaError::BadPassword)
    );
    let (code, binder) = proof(&r, "sub-1", ADA);
    assert_eq!(r.p.me(&tok).unwrap(), ADA, "the trip changes nothing");
    assert_eq!(logged(&r, "google_login"), 1, "and is no sign-in");
    assert_eq!(
        r.p.delete_account_with_google(&tok, "", &code, &binder, None, None),
        Ok(0)
    );
    assert!(r.p.me(&tok).is_err());
    assert!(!r.p.auth.account_exists(ADA).unwrap());
    assert!(
        r.p.auth
            .external_account(PROVIDER, "sub-1")
            .unwrap()
            .is_none(),
        "the identity is bound to nothing"
    );
    // The same Google account can come back, as somebody new.
    let again = google_session(&r, "sub-1", ADA);
    assert!(r.p.list(&again).unwrap().is_empty());
}

#[test]
fn what_google_said_is_good_for_one_account_one_browser_one_try_and_one_purpose() {
    let r = rig();
    let ada = google_session(&r, "sub-1", ADA);
    let grace = google_session(&r, "sub-2", "grace@example.test");
    let delete = |tok: &str, (code, binder): (String, String)| {
        r.p.delete_account_with_google(tok, "", &code, &binder, None, None)
    };
    // The person picked another Google account, which has an account here.
    assert_eq!(
        delete(&ada, proof(&r, "sub-2", "grace@example.test")),
        Err(MfaError::Invalid(account_end::OTHER_GOOGLE.into()))
    );
    // Or one that has none: no account is made on the way.
    let users = r.p.auth.user_count();
    let (came_back, _) = confirm(&r, "sub-9", "somebody@example.test");
    assert_eq!(word_of(came_back), "not_yours");
    assert_eq!(r.p.auth.user_count(), users);
    // The code of a sign-in deletes nothing, and the one of this trip signs nobody in.
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    let sign_in = code_of(back(&r, &b));
    assert_eq!(
        delete(&ada, (sign_in, b.binder.clone())),
        Err(MfaError::Expired)
    );
    let (code, binder) = proof(&r, "sub-1", ADA);
    assert_eq!(
        r.p.google_exchange("", &code, &binder).unwrap_err(),
        MfaError::Expired
    );
    assert_eq!(delete(&ada, (code, binder)), Err(MfaError::Expired));
    // Another browser than the one that was at Google.
    let (code, _) = proof(&r, "sub-1", ADA);
    assert_eq!(
        delete(&ada, (code, "not-the-cookie".into())),
        Err(MfaError::Expired)
    );
    // Ten minutes later.
    let late = proof(&r, "sub-1", ADA);
    r.p.set_clock(T0 + 601);
    assert_eq!(delete(&ada, late), Err(MfaError::Expired));
    r.p.set_clock(T0);
    // The credentials of the account changed since.
    let before = proof(&r, "sub-1", ADA);
    change(&r, "epoch", J::from("another"));
    assert_eq!(delete(&ada, before), Err(MfaError::Expired));
    for tok in [&ada, &grace] {
        assert!(r.p.me(tok).is_ok(), "nobody was deleted");
    }
}

/// The second factor is asked before what Google said is used up, so a mistyped code does not send
/// the person to Google again.
#[test]
fn a_missing_second_factor_leaves_what_google_said_as_it_is() {
    let r = rig();
    let tok = google_session(&r, "sub-1", ADA);
    let (code, binder) = proof(&r, "sub-1", ADA);
    change(&r, "mfa_enabled", J::Bool(true));
    let asked =
        r.p.delete_account_with_google(&tok, "", &code, &binder, None, None);
    assert!(
        matches!(asked, Err(MfaError::Invalid(_) | MfaError::Denied(_))),
        "{asked:?}"
    );
    change(&r, "mfa_enabled", J::Bool(false));
    assert_eq!(
        r.p.delete_account_with_google(&tok, "", &code, &binder, None, None),
        Ok(0)
    );
}

// ---- limits -----------------------------------------------------------------------------------

#[test]
fn making_an_account_counts_against_the_sign_up_limit_and_signing_in_to_one_does_not() {
    let r = rig();
    r.p.set_signup_limit(1);
    let from = "203.0.113.9";
    let b = begin_from(&r, from);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    code_of(back_from(&r, from, &b));
    // A second new person from the same address is over the limit.
    let b = begin_from(&r, from);
    say(&r, &claims(&b.nonce, "sub-2", "grace@example.test"));
    assert_eq!(word_of(back_from(&r, from, &b)), "limited");
    assert!(!r.p.auth.account_exists("grace@example.test").unwrap());
    // The first person signs in again from the same address: nothing is counted for that.
    let b = begin_from(&r, from);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    code_of(back_from(&r, from, &b));
    // Another address has its own count.
    let b = begin_from(&r, "198.51.100.7");
    say(&r, &claims(&b.nonce, "sub-2", "grace@example.test"));
    code_of(back_from(&r, "198.51.100.7", &b));
    // A password sign-up shares the count of the address.
    assert!(r.p.signup_allowed(from).is_err());
}

#[test]
fn an_address_that_can_name_no_account_does_not_use_up_the_sign_ups_of_its_network() {
    let r = rig();
    r.p.set_signup_limit(1);
    let from = "203.0.113.9";
    for _ in 0..3 {
        let b = begin_from(&r, from);
        say(&r, &claims(&b.nonce, "sub-1", "ada+tag@example.test"));
        assert_eq!(word_of(back_from(&r, from, &b)), "address");
    }
    let b = begin_from(&r, from);
    say(&r, &claims(&b.nonce, "sub-2", ADA));
    code_of(back_from(&r, from, &b));
}

#[test]
fn refusals_anybody_can_cause_do_not_fill_the_security_log() {
    let r = rig();
    let without_a_cookie = |client: &str| {
        let b = begin_from(&r, client);
        let got = r.p.google_back(client, &returned(&b, "a-code", ""), "");
        assert_eq!(word_of(got), "failed");
    };
    for _ in 0..5 {
        without_a_cookie("203.0.113.9");
    }
    assert_eq!(logged(&r, "google_refused"), 1, "one line for one address");
    for n in 1..=80 {
        without_a_cookie(&format!("198.51.100.{n}"));
    }
    // Sixty in an hour for all addresses together, and the one that says there are more.
    assert_eq!(logged(&r, "google_refused"), 61);
    // A good code spent without its cookie is such a refusal, and one address causes one line.
    let r = rig();
    for _ in 0..3 {
        let b = begin(&r);
        say(&r, &claims(&b.nonce, "sub-1", ADA));
        let code = code_of(back(&r, &b));
        let got = r.p.google_exchange("203.0.113.9", &code, "");
        assert_eq!(got.unwrap_err(), MfaError::Expired);
    }
    assert_eq!(logged(&r, "google_refused"), 1);
}

/// The lines name a person's email address, so they have an end (N12, as Microsoft's do).
#[test]
fn the_lines_about_google_sign_ins_are_removed_after_a_year_and_other_lines_are_kept() {
    let r = rig();
    // The accounts have the real clock here (the rig fixes that of the control plane only).
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let day = 86_400;
    let write = |at: u64, kind: &str| {
        obop_commands::audit::record_event(&*r.p.backend, at, ADA, kind, "-", "an older line")
    };
    let kinds = ["google_signup", "google_login", "google_refused"];
    for kind in kinds {
        write(now - 366 * day, kind);
        write(now - 364 * day, kind);
    }
    write(now - 366 * day, "login_refused");
    // A sign-in does it, at most once a day.
    google_session(&r, "sub-1", ADA);
    assert_eq!(logged(&r, "google_signup"), 2, "the recent one and today's");
    assert_eq!(logged(&r, "google_login"), 2, "the recent one and today's");
    assert_eq!(logged(&r, "google_refused"), 1, "the recent one");
    assert_eq!(logged(&r, "login_refused"), 1, "not a line of this kind");
    // What this file writes is what the retention knows: a new kind has to be added to it.
    let known = obop_auth::oidc::OIDC_KINDS;
    let source = include_str!("google.rs");
    let written: Vec<&str> = source
        .split('"')
        .filter(|w| {
            w.strip_prefix("google_")
                .is_some_and(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_lowercase()))
        })
        .collect();
    assert!(kinds.iter().all(|k| written.contains(k)), "{written:?}");
    for kind in written {
        assert!(known.contains(&kind), "{kind} is never removed");
    }
}

#[test]
fn a_sign_in_nobody_finished_is_removed_from_the_store() {
    let r = rig();
    r.p.backend
        .kv_put("platform.google.flow:left", "{}", Some(1))
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    r.p.reconcile();
    assert_eq!(
        r.p.backend.purge_expired().unwrap(),
        0,
        "the pass of the timer removed it"
    );
}

#[test]
fn a_google_that_does_not_answer_holds_a_few_threads_and_no_more() {
    let r = rig();
    let g = r.p.google().unwrap();
    let held: Vec<_> = (0..8).map(|_| g.place().unwrap()).collect();
    assert!(g.place().is_err());
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    assert_eq!(word_of(back(&r, &b)), "unavailable");
    assert!(requests(&r, "POST /token ").is_empty(), "nothing was asked");
    drop(held);
    google_session(&r, "sub-1", ADA);
}

#[test]
fn beginning_and_returning_are_limited_for_each_address() {
    let r = rig();
    for n in 1..=60 {
        r.p.google_start("203.0.113.9")
            .unwrap_or_else(|e| panic!("start {n}: {e:?}"));
    }
    assert!(matches!(
        r.p.google_start("203.0.113.9"),
        Err(GoogleStartError::TooMany(wait)) if wait >= 1
    ));
    r.p.google_start("203.0.113.10").unwrap();
    // An address of the same IPv6 /64 is the same address.
    for _ in 0..60 {
        r.p.google_start("2001:db8:1:2::1").unwrap();
    }
    assert!(r.p.google_start("2001:db8:1:2:ffff::9").is_err());
    // Returns have a limit of their own, higher, and a flood of them with no state costs nothing.
    let b = begin(&r);
    for n in 0..200 {
        let got = r.p.google_back(
            "203.0.113.20",
            &GoogleReturn {
                state: format!("{n:064x}"),
                code: "c".into(),
                error: String::new(),
            },
            "b",
        );
        assert_eq!(word_of(got), "failed");
    }
    let flood = r.p.google_back(
        "203.0.113.20",
        &returned(&b, "the-authorization-code", ""),
        &b.binder,
    );
    assert_eq!(word_of(flood), "limited");
}

// ---- Google's keys -----------------------------------------------------------------------------

#[test]
fn a_rotated_key_is_read_once_and_not_oftener_than_every_half_minute() {
    let r = rig();
    let jwks = |kid: &str| StandIn::jwks_of(&[r.google.jwk_for(kid)]);
    let sign = |kid: &str, c: &J| {
        r.google
            .sign(&json!({"alg": "RS256", "typ": "JWT", "kid": kid}), c)
    };
    *r.keys.lock().unwrap() = jwks("key-a");
    let b = begin(&r);
    *r.token.lock().unwrap() = (200, sign("key-a", &claims(&b.nonce, "sub-1", ADA)));
    code_of(back(&r, &b));
    assert_eq!(requests(&r, "GET /oauth2/v3/certs ").len(), 1);
    // The key was cached: a second sign-in with it asks Google for nothing.
    let b = begin(&r);
    *r.token.lock().unwrap() = (200, sign("key-a", &claims(&b.nonce, "sub-1", ADA)));
    code_of(back(&r, &b));
    assert_eq!(requests(&r, "GET /oauth2/v3/certs ").len(), 1);
    // Google rotates. A token with the new key's name is refused for now: the key set was read a
    // moment ago, and a made-up key name must not make this process call Google at will.
    *r.keys.lock().unwrap() = jwks("key-b");
    let b = begin(&r);
    *r.token.lock().unwrap() = (200, sign("key-b", &claims(&b.nonce, "sub-1", ADA)));
    assert_eq!(word_of(back(&r, &b)), "failed");
    assert_eq!(requests(&r, "GET /oauth2/v3/certs ").len(), 1);
    // After half a minute the unknown name is looked up once, and the new key is used.
    r.p.set_clock(T0 + 31);
    let b = begin(&r);
    let mut c = claims(&b.nonce, "sub-1", ADA);
    c["iat"] = (T0 + 31).into();
    c["exp"] = (T0 + 3631).into();
    *r.token.lock().unwrap() = (200, sign("key-b", &c));
    code_of(back(&r, &b));
    assert_eq!(requests(&r, "GET /oauth2/v3/certs ").len(), 2);
}

#[test]
fn keys_that_cannot_be_read_mean_try_again_later_and_never_a_sign_in() {
    let r = rig();
    *r.keys.lock().unwrap() = "not a key set".into();
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    assert_eq!(word_of(back(&r, &b)), "unavailable");
    assert_eq!(r.p.auth.user_count(), 0);
    // Google is not asked again at every return of the next half minute.
    let b = begin(&r);
    say(&r, &claims(&b.nonce, "sub-1", ADA));
    assert_eq!(word_of(back(&r, &b)), "unavailable");
    assert_eq!(requests(&r, "GET /oauth2/v3/certs ").len(), 1);
    // After that it is, and the sign-in works.
    *r.keys.lock().unwrap() = r.google.jwks();
    r.p.set_clock(T0 + 31);
    google_session(&r, "sub-1", ADA);
    assert_eq!(requests(&r, "GET /oauth2/v3/certs ").len(), 2);
}

// ---- the instance of an account with no password ----------------------------------------------

#[test]
fn the_instance_of_an_account_with_no_password_gets_the_password_chosen_for_it() {
    let r = rig();
    let tok = google_session(&r, "sub-1", ADA);
    // No password for the instance, and one that is too short: refused, and nothing is made.
    let none = r.p.create_instance_as(&tok, "acme", "solo", 2, false, None);
    assert_eq!(none.unwrap_err(), NEEDS_INSTANCE_PASSWORD);
    let empty =
        r.p.create_instance_as(&tok, "acme", "solo", 2, false, Some(""));
    assert_eq!(empty.unwrap_err(), NEEDS_INSTANCE_PASSWORD);
    let short =
        r.p.create_instance_as(&tok, "acme", "solo", 2, false, Some("short"));
    assert_eq!(
        short.unwrap_err(),
        "password must be at least 12 characters"
    );
    assert!(r.p.list(&tok).unwrap().is_empty());
    assert_eq!(*r.fake.create_calls.lock().unwrap(), 0);
    // With one, the instance is made for the email of the account and the password chosen.
    let (i, _) =
        r.p.create_instance_as(
            &tok,
            "acme",
            "solo",
            2,
            false,
            Some("chosen for the instance"),
        )
        .unwrap();
    let i = wait_for(&r.p, &tok, &i.id, "running");
    let specs = r.fake.created.lock().unwrap();
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].owner_email, ADA);
    // The service was made with the hash of exactly that password: an account made from it signs
    // in with it.
    r.p.auth
        .create_user_hashed("check@example.test", &specs[0].password_hash, &[])
        .unwrap();
    r.p.login("check@example.test", "chosen for the instance")
        .unwrap();
    assert!(
        r.p.login("check@example.test", "correct horse battery")
            .is_err()
    );
    // It is not the hash of the password nobody has.
    assert_ne!(
        Some(specs[0].password_hash.clone()),
        r.p.auth.password_hash(ADA)
    );
    drop(specs);
    // Once the instance runs, the record keeps no hash.
    let done =
        r.p.backend
            .get("platform_instance", &i.id)
            .unwrap()
            .unwrap();
    assert_eq!(done["admin_hash"], "");
    // Set up again without it (a record that lost it), it is refused: the account's own record
    // holds the hash of a secret nobody has, and an instance made with it would let nobody in.
    let calls = *r.fake.create_calls.lock().unwrap();
    assert!(
        r.p.provision(&i.id)
            .unwrap_err()
            .contains("password chosen")
    );
    assert_eq!(*r.fake.create_calls.lock().unwrap(), calls);
}

#[test]
fn the_hash_chosen_for_an_instance_is_kept_only_while_it_is_being_set_up() {
    let r = rig();
    let tok = google_session(&r, "sub-1", ADA);
    let (i, _) =
        r.p.create_instance_as(
            &tok,
            "acme",
            "solo",
            2,
            false,
            Some("chosen for the instance"),
        )
        .unwrap();
    wait_for(&r.p, &tok, &i.id, "running");
    let set = |status: &str| {
        let mut f = obop_storage::Fields::new();
        f.insert("status".into(), J::from(status));
        f.insert("admin_hash".into(), J::from("$argon2id$chosen"));
        r.p.backend.update("platform_instance", &i.id, &f).unwrap();
    };
    let hash = || {
        r.p.backend
            .get("platform_instance", &i.id)
            .unwrap()
            .unwrap()["admin_hash"]
            .clone()
    };
    // The subscription ended while the service was being made: the service holds the hash, and the
    // record is not set up again.
    set("suspended");
    r.p.provisioned(
        &i.id,
        provision::Provisioned {
            external_id: "svc".into(),
            url: "https://acme.test".into(),
        },
    );
    assert_eq!(hash(), "");
    // The same when the attempt failed.
    set("suspended");
    r.p.attempt_failed(&i.id, "no capacity");
    assert_eq!(hash(), "");
    // While it is being set up the hash stays: the next attempt needs it.
    set("provisioning");
    assert!(r.p.still_provisioning(&i.id));
    assert_eq!(hash(), "$argon2id$chosen");
}

#[test]
fn an_account_with_a_password_gives_its_own_and_a_password_sent_along_is_not_read() {
    let r = rig();
    // Absent, empty, too short and fine: none of them matters to an account with a password. One
    // account for each, because a plan holds one instance.
    for (n, chosen) in [None, Some(""), Some("short"), Some("a different password")]
        .into_iter()
        .enumerate()
    {
        let email = format!("grace{n}@example.test");
        let tok = r.p.signup(&email, "correct horse battery").unwrap();
        let (i, _) =
            r.p.create_instance_as(&tok, &format!("grace-{n}"), "solo", 2, false, chosen)
                .unwrap();
        wait_for(&r.p, &tok, &i.id, "running");
        let own = r.p.auth.password_hash(&email).unwrap();
        let specs = r.fake.created.lock().unwrap();
        let spec = specs
            .iter()
            .find(|s| s.owner_email == email)
            .expect("the instance was made for this account");
        assert_eq!(spec.password_hash, own, "{chosen:?}");
        drop(specs);
        assert_eq!(Api(r.p.clone()).has_password(&tok), Ok(true));
    }
}

#[test]
fn the_free_trial_of_an_account_with_no_password_gets_the_same_treatment() {
    let r = rig();
    r.p.set_trial(Some(trial::TrialPolicy {
        days: 14,
        max_instances: 10,
        per_account_per_day: 5,
    }));
    let tok = google_session(&r, "sub-1", ADA);
    let refused =
        r.p.create_instance_as(&tok, "acme", plans::TRIAL, 2, false, None);
    assert_eq!(refused.unwrap_err(), NEEDS_INSTANCE_PASSWORD);
    assert!(r.p.list(&tok).unwrap().is_empty());
    let (i, _) =
        r.p.create_instance_as(
            &tok,
            "acme",
            plans::TRIAL,
            2,
            false,
            Some("chosen for the trial"),
        )
        .unwrap();
    let i = wait_for(&r.p, &tok, &i.id, "running");
    assert!(i.trial_ends_at > 0);
    let specs = r.fake.created.lock().unwrap();
    r.p.auth
        .create_user_hashed("check@example.test", &specs[0].password_hash, &[])
        .unwrap();
    r.p.login("check@example.test", "chosen for the trial")
        .unwrap();
}

#[test]
fn the_create_call_reads_the_password_of_the_instance_from_its_body() {
    let r = rig();
    let tok = google_session(&r, "sub-1", ADA);
    let api = Api(r.p.clone());
    let none = api.create_with(&tok, "acme", &json!({"plan": "solo"}));
    assert_eq!(none.unwrap_err(), NEEDS_INSTANCE_PASSWORD);
    let made = api
        .create_with(
            &tok,
            "acme",
            &json!({"plan": "solo", "admin_password": "chosen for the instance"}),
        )
        .unwrap();
    assert_eq!(made["name"], "acme");
    // The password is not in the answer, nor in the record, nor in the list.
    assert!(!made.to_string().contains("chosen for the instance"));
    let list = serde_json::to_string(&api.list(&tok).unwrap()).unwrap();
    assert!(!list.contains("chosen for the instance"));
    assert!(!list.contains("argon2"));
}

// ---- the settings -----------------------------------------------------------------------------

fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let m: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |k| m.get(k).cloned()
}

#[test]
fn the_google_settings_are_all_or_nothing_and_say_which_one_is_missing() {
    assert!(settings::google_from(&env(&[])).unwrap().is_none());
    assert!(
        settings::google_from(&env(&[("OBOP_GOOGLE_CLIENT_ID", "  ")]))
            .unwrap()
            .is_none()
    );
    let only_id = settings::google_from(&env(&[("OBOP_GOOGLE_CLIENT_ID", CLIENT)])).unwrap_err();
    assert!(
        only_id.starts_with("OBOP_GOOGLE_CLIENT_SECRET"),
        "{only_id}"
    );
    let only_secret =
        settings::google_from(&env(&[("OBOP_GOOGLE_CLIENT_SECRET", SECRET)])).unwrap_err();
    assert!(
        only_secret.starts_with("OBOP_GOOGLE_CLIENT_ID"),
        "{only_secret}"
    );
    // A stand-in address means nothing without the rest.
    let base = settings::google_from(&env(&[("OBOP_GOOGLE_TEST_BASE", "http://127.0.0.1:1")]))
        .unwrap_err();
    assert!(base.starts_with("OBOP_GOOGLE_CLIENT_ID"), "{base}");
    // The redirect address is made from the public address, which has to be there.
    let no_public = settings::google_from(&env(&[
        ("OBOP_GOOGLE_CLIENT_ID", CLIENT),
        ("OBOP_GOOGLE_CLIENT_SECRET", SECRET),
    ]))
    .unwrap_err();
    assert!(no_public.starts_with("OBOP_PUBLIC_URL"), "{no_public}");
    let g = settings::google_from(&env(&[
        ("OBOP_GOOGLE_CLIENT_ID", CLIENT),
        ("OBOP_GOOGLE_CLIENT_SECRET", SECRET),
        ("OBOP_PUBLIC_URL", "https://obop.dev/"),
    ]))
    .unwrap()
    .unwrap();
    assert_eq!(
        g.redirect_uri(),
        "https://obop.dev/api/platform/google/callback"
    );
    assert!(g.secure());
}

#[test]
fn bad_google_settings_are_refused_without_printing_their_values() {
    let good = |k: &str| match k {
        "OBOP_GOOGLE_CLIENT_ID" => Some(CLIENT.to_string()),
        "OBOP_GOOGLE_CLIENT_SECRET" => Some(SECRET.to_string()),
        "OBOP_PUBLIC_URL" => Some("https://obop.dev".to_string()),
        _ => None,
    };
    assert!(settings::google_from(&good).unwrap().is_some());
    let with = |key: &'static str, value: &'static str| {
        move |k: &str| {
            if k == key {
                Some(value.to_string())
            } else {
                good(k)
            }
        }
    };
    let cases: [(&str, &str, &str); 10] = [
        (
            "OBOP_GOOGLE_CLIENT_ID",
            "not-a-google-client",
            "OBOP_GOOGLE_CLIENT_ID",
        ),
        (
            "OBOP_GOOGLE_CLIENT_ID",
            "x y.apps.googleusercontent.com",
            "OBOP_GOOGLE_CLIENT_ID",
        ),
        (
            "OBOP_GOOGLE_CLIENT_SECRET",
            "two words",
            "OBOP_GOOGLE_CLIENT_SECRET",
        ),
        ("OBOP_PUBLIC_URL", "http://obop.dev", "OBOP_PUBLIC_URL"),
        (
            "OBOP_PUBLIC_URL",
            "https://obop.dev/some/path",
            "OBOP_PUBLIC_URL",
        ),
        ("OBOP_PUBLIC_URL", "obop.dev", "OBOP_PUBLIC_URL"),
        (
            "OBOP_GOOGLE_TEST_BASE",
            "https://accounts.google.com",
            "OBOP_GOOGLE_TEST_BASE",
        ),
        (
            "OBOP_GOOGLE_TEST_BASE",
            "http://example.com",
            "OBOP_GOOGLE_TEST_BASE",
        ),
        (
            "OBOP_GOOGLE_TEST_BASE",
            "http://127.0.0.1:9/x",
            "OBOP_GOOGLE_TEST_BASE",
        ),
        // A stand-in that would do on this machine is not believed on a public site.
        (
            "OBOP_GOOGLE_TEST_BASE",
            "http://127.0.0.1:9",
            "OBOP_GOOGLE_TEST_BASE",
        ),
    ];
    for (key, value, names) in cases {
        let e = settings::google_from(&with(key, value)).unwrap_err();
        assert!(e.starts_with(names), "{key}={value}: {e}");
        assert!(!e.contains(value), "the value is printed: {e}");
    }
    // This machine may be reached over http: that is how it is tried.
    let local = with("OBOP_PUBLIC_URL", "http://127.0.0.1:8090");
    let g = settings::google_from(&local).unwrap().unwrap();
    assert_eq!(
        g.redirect_uri(),
        "http://127.0.0.1:8090/api/platform/google/callback"
    );
    assert!(!g.secure());
    assert_eq!(g.home(), "http://127.0.0.1:8090");
    // There a stand-in may be used: by its literal address, which is all the outbound client takes.
    let stand_in = |base: &'static str| {
        move |k: &str| match k {
            "OBOP_GOOGLE_TEST_BASE" => Some(base.to_string()),
            "OBOP_PUBLIC_URL" => Some("http://127.0.0.1:8090".to_string()),
            _ => good(k),
        }
    };
    let g = settings::google_from(&stand_in("http://127.0.0.1:9/")).unwrap();
    assert_eq!(g.unwrap().test_base(), Some("http://127.0.0.1:9"));
    for other in [
        "http://localhost:9",
        "http://[::1]:9",
        "https://127.0.0.1:9",
        "http://example.com",
    ] {
        let e = settings::google_from(&stand_in(other)).unwrap_err();
        assert!(
            e.starts_with("OBOP_GOOGLE_TEST_BASE must be"),
            "{other}: {e}"
        );
    }
}

#[test]
fn a_stand_in_for_google_is_announced_as_one() {
    let r = rig();
    let said = r.p.announce().join("\n");
    assert!(
        said.contains("WARNING: OBOP_GOOGLE_TEST_BASE is set"),
        "{said}"
    );
}

#[test]
fn a_wrong_google_setting_leaves_the_button_off_and_the_start_stands() {
    let site = [("OBOP_PUBLIC_URL", PUBLIC), ("OBOP_TRIAL_DAYS", "14")];
    let cases: [(&[(&str, &str)], &str); 4] = [
        (
            &[("OBOP_GOOGLE_CLIENT_ID", CLIENT)],
            "OBOP_GOOGLE_CLIENT_SECRET is not set",
        ),
        (
            &[("OBOP_GOOGLE_CLIENT_SECRET", SECRET)],
            "OBOP_GOOGLE_CLIENT_ID is not set",
        ),
        // The two swapped: neither may be printed, one of them is the secret.
        (
            &[
                ("OBOP_GOOGLE_CLIENT_ID", SECRET),
                ("OBOP_GOOGLE_CLIENT_SECRET", CLIENT),
            ],
            "OBOP_GOOGLE_CLIENT_ID is not a Google OAuth client id",
        ),
        // A stand-in for Google that is not on this machine is never talked to.
        (
            &[
                ("OBOP_GOOGLE_CLIENT_ID", CLIENT),
                ("OBOP_GOOGLE_CLIENT_SECRET", SECRET),
                ("OBOP_GOOGLE_TEST_BASE", "https://google.example"),
            ],
            "OBOP_GOOGLE_TEST_BASE is for tests on this machine",
        ),
    ];
    for (google, why) in cases {
        // Google was on: a wrong setting does not leave the old client in place either.
        let r = rig();
        assert!(r.p.google().is_some());
        let all: Vec<(&str, &str)> = site.iter().chain(google).copied().collect();
        r.p.configure_with(&env(&all), "0.0.0.0:8080").unwrap();
        assert!(r.p.google().is_none(), "{why}");
        let said = r.p.announce().join("\n");
        assert!(said.contains("Continue with Google is off"), "{said}");
        assert!(said.contains(why), "{said}");
        assert!(!said.contains(SECRET), "{said}");
        assert_eq!(
            r.p.google_start("192.0.2.7").err(),
            Some(GoogleStartError::NotOffered),
            "{why}"
        );
        // Put right, it is on, and the complaint is gone.
        let good = [
            ("OBOP_GOOGLE_CLIENT_ID", CLIENT),
            ("OBOP_GOOGLE_CLIENT_SECRET", SECRET),
        ];
        let all: Vec<(&str, &str)> = site.iter().chain(&good).copied().collect();
        r.p.configure_with(&env(&all), "0.0.0.0:8080").unwrap();
        assert!(r.p.google().is_some());
        let said = r.p.announce().join("\n");
        assert!(
            said.contains(&format!("must be exactly {REDIRECT}")),
            "{said}"
        );
        assert!(!said.contains("because of a setting"), "{said}");
    }
}

/// Every setting of Google, Stripe, the proxy and the alerts that `settings.rs` reads is on the
/// list of what an instance started on this machine never inherits, so a new one is not
/// forgotten there.
#[test]
fn an_instance_inherits_no_setting_of_google_stripe_or_the_proxy() {
    let src = include_str!("settings.rs");
    let src = src.split("#[cfg(test)]").next().unwrap();
    let read: std::collections::BTreeSet<&str> = src
        .split('"')
        .filter(|s| {
            [
                "OBOP_GOOGLE_",
                "OBOP_MICROSOFT_",
                "OBOP_STRIPE_",
                "OBOP_LLMPROXY_",
                "OBOP_PLATFORM_ALERT_",
            ]
            .iter()
            .any(|p| s.len() > p.len() && s.starts_with(p))
                && s.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
        })
        .collect();
    assert!(read.len() >= 10, "the settings were found: {read:?}");
    for name in read {
        assert!(
            provision::CONTROL_ONLY_ENV.contains(&name),
            "{name} is not in CONTROL_ONLY_ENV"
        );
    }
}

#[test]
fn the_secret_is_never_printed() {
    let r = rig();
    let g = r.p.google().unwrap();
    let shown = format!("{g:?}");
    assert!(!shown.contains(SECRET), "{shown}");
    assert!(shown.contains(CLIENT));
    // Nor is it in what the start says at boot, or in the line a refusal of Google leaves.
    let said = r.p.announce().join("\n");
    assert!(!said.contains(SECRET), "{said}");
    assert!(said.contains(REDIRECT), "{said}");
}

#[test]
fn the_start_says_so_when_google_is_off_and_where_to_register_when_it_is_on() {
    let r = rig();
    let on = r.p.announce().join("\n");
    assert!(on.contains(&format!("must be exactly {REDIRECT}")), "{on}");
    r.p.set_google(None);
    let off = r.p.announce().join("\n");
    assert!(off.contains("Continue with Google is off"), "{off}");
}

const MS_CLIENT: &str = "01234567-abcd-4123-a123-123456789abc";
const PERSONAL: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";
const WORK: &str = "abcdef01-0123-4567-89ab-cdef12345678";
const MS: Provider = Provider::Microsoft;

fn microsoft_rig() -> Rig {
    let r = rig();
    let ms = google::HostedClient::configured(
        GoogleConfig {
            client_id: MS_CLIENT.into(),
            client_secret: SECRET.into(),
            public_url: "http://localhost:9000".into(),
            test_base: r.p.google().unwrap().test_base().map(String::from),
        },
        MS,
    )
    .unwrap();
    *r.p.microsoft.lock().unwrap() = Ok(Some(Arc::new(ms)));
    r
}

fn microsoft_claims(b: &Begun, tenant: &str, email: &str) -> J {
    json!({"iss":format!("https://login.microsoftonline.com/{tenant}/v2.0"),"tid":tenant,
 "ver":"2.0","aud":MS_CLIENT,"sub":"pairwise-subject","oid":"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
 "email":email,"nonce":b.nonce,"iat":T0,"exp":T0+3600})
}

#[test]
fn microsoft_personal_and_work_signups_are_distinct_and_bound_to_the_browser() {
    let r = microsoft_rig();
    let api = Api(r.p.clone());
    assert_eq!(api.plans().unwrap()["microsoft"], true);
    for (tenant, address, expected) in [
        (PERSONAL, ADA, ADA),
        (PERSONAL, "new@outlook.com", ADA),
        (WORK, "work@example.test", "work@example.test"),
    ] {
        let b = begun(r.p.external_begin(MS, "", false).unwrap());
        assert_eq!(b.path, "/common/oauth2/v2.0/authorize");
        assert_eq!(b.q["scope"], "openid profile email");
        assert_eq!(
            b.q["redirect_uri"],
            "http://localhost:9000/api/platform/microsoft/callback"
        );
        assert_eq!(b.q["code_challenge_method"], "S256");
        say(&r, &microsoft_claims(&b, tenant, address));
        let q = returned(&b, "ms-code", "");
        assert_eq!(word_of(r.p.google_back("", &q, &b.binder)), "failed");
        let code = code_of(r.p.external_back(MS, "", &q, &b.binder));
        assert_eq!(word_of(r.p.external_back(MS, "", &q, &b.binder)), "failed");
        assert!(r.p.google_exchange("", &code, &b.binder).is_err());
        let token = session_of(r.p.external_exchange(MS, "", &code, &b.binder));
        assert!(r.p.external_exchange(MS, "", &code, &b.binder).is_err());
        assert_eq!(api.me(&token).unwrap(), expected);
        assert!(!api.has_password(&token).unwrap());
        assert_eq!(
            api.external_provider(expected).unwrap().as_deref(),
            Some("microsoft")
        );
    }
    assert_eq!(logged(&r, "microsoft_signup"), 2);
    assert_eq!(logged(&r, "microsoft_login"), 3);
}

#[test]
fn microsoft_cannot_claim_a_google_account_or_use_an_unrelated_signing_key() {
    let r = microsoft_rig();
    google_session(&r, "google-ada", ADA);
    for (claim, bad, reason) in [
        ("email", ADA, "another"),
        ("email", "", "address"),
        ("aud", "wrong", "failed"),
        ("nonce", "wrong", "failed"),
        ("tid", WORK, "failed"),
        ("iss", "https://example.test", "failed"),
    ] {
        let b = begun(r.p.external_begin(MS, "", false).unwrap());
        let mut c = microsoft_claims(&b, PERSONAL, ADA);
        c[claim] = J::from(bad);
        say(&r, &c);
        assert_eq!(
            word_of(r.p.external_back(MS, "", &returned(&b, "ms-code", ""), &b.binder)),
            reason
        );
    }
    let r = microsoft_rig();
    let mut key = r.google.jwk_for(&r.google.kid);
    key["issuer"] = J::from(format!("https://login.microsoftonline.com/{WORK}/v2.0"));
    *r.keys.lock().unwrap() = StandIn::jwks_of(&[key]);
    let b = begun(r.p.external_begin(MS, "", false).unwrap());
    say(&r, &microsoft_claims(&b, PERSONAL, ADA));
    assert_eq!(
        word_of(r.p.external_back(MS, "", &returned(&b, "ms-code", ""), &b.binder)),
        "failed"
    );
}

#[test]
fn microsoft_is_optional_and_uses_only_the_common_authority() {
    assert!(settings::microsoft_from(&env(&[])).unwrap().is_none());
    assert!(settings::microsoft_from(&env(&[("OBOP_MICROSOFT_CLIENT_ID", MS_CLIENT)])).is_err());
    let ms = settings::microsoft_from(&env(&[
        ("OBOP_MICROSOFT_CLIENT_ID", MS_CLIENT),
        ("OBOP_MICROSOFT_CLIENT_SECRET", SECRET),
        ("OBOP_PUBLIC_URL", PUBLIC),
    ]))
    .unwrap()
    .unwrap();
    assert_eq!(
        ms.redirect_uri(),
        "https://obop.test/api/platform/microsoft/callback"
    );
    assert!(!format!("{ms:?}").contains(SECRET));
}

#[test]
fn google_owner_can_start_a_trial_without_a_password_and_enter_the_back_office() {
    use obop_commands::SsoApi;
    let r = rig();
    let tok = google_session(&r, "sub-1", ADA);
    r.p.set_public_url(PUBLIC);
    r.p.set_trial(Some(trial::TrialPolicy {
        days: 14,
        max_instances: 1,
        per_account_per_day: 1,
    }));
    let start = |password| {
        r.p.create_instance_as(&tok, "acme", "trial", 2, false, password)
    };
    assert_eq!(start(None).unwrap_err(), NEEDS_INSTANCE_PASSWORD);
    r.p.owner_launch
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        start(Some("short")).unwrap_err(),
        "password must be at least 12 characters"
    );
    let (trial, _) = start(None).unwrap();
    let trial = wait_for(&r.p, &tok, &trial.id, "running");
    assert!(trial.owner_login);
    let spec = r.fake.created.lock().unwrap()[0].clone();
    assert_ne!(
        Some(spec.password_hash.clone()),
        r.p.auth.password_hash(ADA)
    );
    let instance = Auth::with_test_params(obop_storage::open("memory:").unwrap());
    instance.set_clock_for_test(T0);
    instance
        .create_hosted_user(
            ADA,
            &spec.password_hash,
            &[obop_commands::ADMIN_GROUP.to_string()],
            Some((&spec.control_url, spec.launch_key.as_deref().unwrap())),
        )
        .unwrap();
    let launch = r.p.launch(&tok, &trial.id).unwrap();
    let binder = "b".repeat(64);
    let code = instance
        .hosted_begin(launch["ticket"].as_str().unwrap(), PUBLIC, &binder)
        .unwrap();
    let (user, out) = instance.exchange(&code, &binder).unwrap();
    assert_eq!(user, ADA);
    assert!(matches!(out, LoginOutcome::Session { .. }));
}

#[test]
fn the_hosted_owner_can_enter_only_their_own_new_instance_once() {
    use obop_commands::SsoApi;
    let r = microsoft_rig();
    r.p.set_public_url(PUBLIC);
    r.p.owner_launch
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let b = begun(r.p.external_begin(MS, "", false).unwrap());
    say(&r, &microsoft_claims(&b, PERSONAL, ADA));
    let code = code_of(r.p.external_back(MS, "", &returned(&b, "ms-code", ""), &b.binder));
    let tok = session_of(r.p.external_exchange(MS, "", &code, &b.binder));
    let other = google_session(&r, "other", "another@example.test");
    let (i, _) =
        r.p.create_instance_as(
            &tok,
            "acme",
            "solo",
            2,
            false,
            Some("local backup password"),
        )
        .unwrap();
    let i = wait_for(&r.p, &tok, &i.id, "running");
    assert!(i.owner_login);
    let spec = r.fake.created.lock().unwrap()[0].clone();
    let instance = Auth::with_test_params(obop_storage::open("memory:").unwrap());
    instance.set_clock_for_test(T0);
    instance
        .create_hosted_user(
            ADA,
            &spec.password_hash,
            &[obop_commands::ADMIN_GROUP.to_string()],
            Some((&spec.control_url, spec.launch_key.as_deref().unwrap())),
        )
        .unwrap();
    assert!(r.p.launch(&other, &i.id).is_err());
    let launch = r.p.launch(&tok, &i.id).unwrap();
    assert_eq!(
        launch["action"],
        "https://acme.fake.test/api/auth/oidc/hosted"
    );
    let ticket = launch["ticket"].as_str().unwrap();
    let binder = "a".repeat(64);
    assert!(
        instance
            .hosted_begin(ticket, "https://other.example", &binder)
            .is_err()
    );
    assert!(
        instance
            .hosted_begin(&format!("{ticket}x"), PUBLIC, &binder)
            .is_err()
    );
    let code = instance.hosted_begin(ticket, PUBLIC, &binder).unwrap();
    assert!(instance.hosted_begin(ticket, PUBLIC, &binder).is_err());
    let (user, out) = instance.exchange(&code, &binder).unwrap();
    assert_eq!(user, ADA);
    assert!(matches!(out, LoginOutcome::Session { .. }));
    assert!(instance.exchange(&code, &binder).is_err());
    let next = r.p.launch(&tok, &i.id).unwrap();
    instance.set_clock_for_test(T0 + 60);
    assert!(
        instance
            .hosted_begin(next["ticket"].as_str().unwrap(), PUBLIC, &binder)
            .is_err()
    );
}
