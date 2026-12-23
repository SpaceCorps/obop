//! The id token checks of "Sign in with Google" as a table: every row is a way a token can be
//! wrong, and every one must be refused; the first rows are the tokens that must pass. A check that
//! is left out of `verify_google_token` makes its row fail.

use super::google::*;
use super::soft::StandIn;
use super::verify::{Jwks, SKEW_SECS};
use crate::webauthn::b64url;
use serde_json::{Value as J, json};

const CLIENT: &str = "1234567890-abcdefghijklmnopqrstuvwxyz012345.apps.googleusercontent.com";
const OTHER_CLIENT: &str = "9999999999-zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz.apps.googleusercontent.com";
const NONCE: &str = "nonce-of-this-sign-in";
const NOW: u64 = 1_800_000_000;
const SUB: &str = "110169484474386276334";

fn expect() -> Expect<'static> {
    Expect {
        client_id: CLIENT,
        nonce: NONCE,
        now: NOW,
    }
}

/// The claims of a token Google would send for a person who just signed in: everything the
/// documentation lists for the `openid email profile` scopes, the address confirmed.
fn claims() -> J {
    json!({
        "iss": "https://accounts.google.com",
        "azp": CLIENT,
        "aud": CLIENT,
        "sub": SUB,
        "email": "Ada@Example.test",
        "email_verified": true,
        "name": "Ada Example",
        "given_name": "Ada",
        "family_name": "Example",
        "picture": "https://lh3.googleusercontent.com/a/standin",
        "locale": "en",
        "at_hash": "standin-at-hash",
        "nonce": NONCE,
        "iat": NOW,
        "exp": NOW + 3600,
    })
}

fn keys(s: &StandIn) -> Jwks {
    Jwks::parse(s.jwks().as_bytes()).unwrap()
}

fn remove(c: &mut J, k: &str) {
    c.as_object_mut().unwrap().remove(k);
}

/// Change the claims and sign them again with the stand-in key.
fn with(f: impl FnOnce(&mut J)) -> (StandIn, String) {
    let s = StandIn::new();
    let mut c = claims();
    f(&mut c);
    let t = s.token(&c);
    (s, t)
}

fn verdict(f: impl FnOnce(&mut J)) -> Result<GoogleIdentity, Reason> {
    let (s, t) = with(f);
    verify_google_token(&t, &keys(&s), &expect())
}

fn refused(f: impl FnOnce(&mut J), why: &str) {
    match verdict(f) {
        Err(Reason::Refused(w)) => assert!(
            w.contains(why),
            "refused for {w:?}, wanted a reason with {why:?}"
        ),
        other => panic!("wanted a refusal about {why:?}, got {other:?}"),
    }
}

#[test]
fn a_good_token_passes_and_says_who() {
    let s = StandIn::new();
    let id = verify_google_token(&s.token(&claims()), &keys(&s), &expect()).unwrap();
    assert_eq!(id.subject, SUB);
    // The address is read in lower case, whatever case Google sent it in.
    assert_eq!(id.email, "ada@example.test");
}

#[test]
fn both_spellings_of_googles_issuer_are_accepted_and_no_other() {
    for iss in ["https://accounts.google.com", "accounts.google.com"] {
        let id = verdict(|c| c["iss"] = J::from(iss)).unwrap();
        assert_eq!(id.subject, SUB, "{iss}");
    }
    for iss in [
        "http://accounts.google.com",
        "https://accounts.google.com/",
        "https://accounts.google.com.evil.test",
        "https://evil.test/accounts.google.com",
        "https://accounts.google.com:443",
        "https://login.microsoftonline.com/11111111-2222-3333-4444-555555555555/v2.0",
        "https://appleid.apple.com",
        "ACCOUNTS.GOOGLE.COM",
        "",
    ] {
        refused(|c| c["iss"] = J::from(iss), "issuer");
    }
    refused(|c| remove(c, "iss"), "issuer");
    refused(
        |c| c["iss"] = json!(["https://accounts.google.com"]),
        "issuer",
    );
    refused(|c| c["iss"] = J::Null, "issuer");
}

#[test]
fn the_audience_is_this_client_and_nothing_else() {
    // A token Google made for another application, correctly signed.
    refused(|c| c["aud"] = J::from(OTHER_CLIENT), "audience");
    refused(
        |c| {
            c["aud"] = J::from(OTHER_CLIENT);
            c["azp"] = J::from(OTHER_CLIENT);
        },
        "audience",
    );
    refused(|c| remove(c, "aud"), "audience");
    refused(|c| c["aud"] = J::Null, "audience");
    refused(|c| c["aud"] = J::from(7), "audience");
    refused(|c| c["aud"] = J::from(""), "audience");
    // A list is read only when it is exactly this client.
    assert!(verdict(|c| c["aud"] = json!([CLIENT])).is_ok());
    refused(|c| c["aud"] = json!([CLIENT, OTHER_CLIENT]), "audience");
    refused(|c| c["aud"] = json!([OTHER_CLIENT, CLIENT]), "audience");
    refused(|c| c["aud"] = json!([]), "audience");
    refused(|c| c["aud"] = json!([7]), "audience");
    // The client id is a prefix of nothing and a suffix of nothing.
    refused(|c| c["aud"] = J::from(format!("{CLIENT}x")), "audience");
    refused(|c| c["aud"] = J::from(format!("x{CLIENT}")), "audience");
    refused(|c| c["aud"] = J::from(CLIENT.to_uppercase()), "audience");
    // The authorized party, when there is one, is this client too.
    refused(|c| c["azp"] = J::from(OTHER_CLIENT), "authorized party");
    refused(|c| c["azp"] = J::Null, "authorized party");
    refused(|c| c["azp"] = J::from(1), "authorized party");
    assert!(verdict(|c| remove(c, "azp")).is_ok());
}

#[test]
fn a_control_plane_without_a_client_id_accepts_nothing() {
    let s = StandIn::new();
    let mut c = claims();
    c["aud"] = J::from("");
    c["azp"] = J::from("");
    let e = Expect {
        client_id: "",
        ..expect()
    };
    assert!(matches!(
        verify_google_token(&s.token(&c), &keys(&s), &e),
        Err(Reason::Refused(w)) if w.contains("audience")
    ));
}

#[test]
fn the_nonce_is_the_one_of_this_sign_in() {
    refused(|c| c["nonce"] = J::from("another-sign-in"), "nonce");
    refused(|c| c["nonce"] = J::from(format!("{NONCE}x")), "nonce");
    refused(|c| c["nonce"] = J::from(&NONCE[..NONCE.len() - 1]), "nonce");
    refused(|c| c["nonce"] = J::from(""), "nonce");
    refused(|c| remove(c, "nonce"), "nonce");
    refused(|c| c["nonce"] = J::Null, "nonce");
    refused(|c| c["nonce"] = J::from(7), "nonce");
    // A flow with no nonce of its own cannot be matched by a token with none either.
    let s = StandIn::new();
    let mut c = claims();
    c["nonce"] = J::from("");
    let e = Expect {
        nonce: "",
        ..expect()
    };
    assert!(matches!(
        verify_google_token(&s.token(&c), &keys(&s), &e),
        Err(Reason::Refused(w)) if w.contains("nonce")
    ));
}

#[test]
fn the_times_are_checked_with_a_small_skew() {
    // Expired, and only just: the skew is the same as for Microsoft.
    assert!(verdict(|c| c["exp"] = J::from(NOW - SKEW_SECS + 1)).is_ok());
    refused(|c| c["exp"] = J::from(NOW - SKEW_SECS), "expired");
    refused(|c| c["exp"] = J::from(NOW - 3600), "expired");
    refused(|c| c["exp"] = J::from(0), "expired");
    refused(|c| remove(c, "exp"), "no expiry");
    refused(|c| c["exp"] = J::Null, "no expiry");
    refused(|c| c["exp"] = J::from("1800003600"), "not a number");
    refused(|c| c["exp"] = J::from(-1), "not a number");
    refused(|c| c["exp"] = J::from(1.5e9 + 0.5), "not a number");
    // Not yet valid, issued in the future.
    assert!(verdict(|c| c["nbf"] = J::from(NOW + SKEW_SECS)).is_ok());
    refused(|c| c["nbf"] = J::from(NOW + SKEW_SECS + 1), "not valid yet");
    assert!(verdict(|c| c["iat"] = J::from(NOW + SKEW_SECS)).is_ok());
    refused(|c| c["iat"] = J::from(NOW + SKEW_SECS + 1), "future");
    refused(|c| c["iat"] = J::from("now"), "not a number");
    refused(|c| c["nbf"] = J::from("now"), "not a number");
    // A token with no iat or nbf is fine: Google sends iat, not nbf.
    assert!(verdict(|c| remove(c, "iat")).is_ok());
    assert!(verdict(|c| remove(c, "nbf")).is_ok());
}

#[test]
fn the_subject_is_one_printable_ascii_word_of_at_most_255_characters() {
    assert_eq!(
        verdict(|c| c["sub"] = J::from("a".repeat(255)))
            .unwrap()
            .subject
            .len(),
        255
    );
    refused(|c| c["sub"] = J::from("a".repeat(256)), "subject");
    refused(|c| remove(c, "sub"), "subject");
    refused(|c| c["sub"] = J::from(""), "subject");
    refused(|c| c["sub"] = J::Null, "subject");
    // Google's `sub` is text: a number is not read as one.
    refused(
        |c| c["sub"] = J::from(1_101_694_844_743_862_763u64),
        "subject",
    );
    refused(|c| c["sub"] = J::from("11 22"), "subject");
    refused(|c| c["sub"] = J::from("11\n22"), "subject");
    refused(|c| c["sub"] = J::from("11\u{0}22"), "subject");
    refused(|c| c["sub"] = J::from("11\u{e9}22"), "subject");
    refused(|c| c["sub"] = J::from(" 1122"), "subject");
}

#[test]
fn the_address_is_one_address() {
    for ok in [
        "ada@example.test",
        "Ada.Lovelace@Example.Test",
        "a@b",
        "ada+news@example.test",
        "ada_l-1@sub.example.test",
    ] {
        let id = verdict(|c| c["email"] = J::from(ok)).unwrap();
        assert_eq!(id.email, ok.to_lowercase());
    }
    for bad in [
        "",
        "ada",
        "@example.test",
        "ada@",
        "ada@@example.test",
        "ada@b@example.test",
        "ada @example.test",
        "ada@example .test",
        "ada\t@example.test",
        "ada@example.test\n",
        "ada@exa\u{0}mple.test",
        "ada@example\u{a0}.test",
    ] {
        refused(|c| c["email"] = J::from(bad), "address");
    }
    refused(|c| remove(c, "email"), "address");
    refused(|c| c["email"] = J::Null, "address");
    refused(|c| c["email"] = J::from(7), "address");
    refused(|c| c["email"] = json!(["ada@example.test"]), "address");
    // 254 characters is the longest address; 255 is too long.
    let long = |n: usize| format!("{}@example.test", "a".repeat(n - "@example.test".len()));
    assert!(verdict(|c| c["email"] = J::from(long(254))).is_ok());
    refused(|c| c["email"] = J::from(long(255)), "address");
}

#[test]
fn an_address_google_has_not_confirmed_is_unverified_and_never_read() {
    // The claim is `true` (or, as some documentation shows it, the text "true"): nothing else is a
    // confirmation, and a missing claim is not one.
    assert!(verdict(|c| c["email_verified"] = J::from(true)).is_ok());
    assert!(verdict(|c| c["email_verified"] = J::from("true")).is_ok());
    for v in [
        json!(false),
        json!("false"),
        json!("True"),
        json!("TRUE"),
        json!("yes"),
        json!(1),
        json!(0),
        json!(null),
        json!([true]),
        json!({"v": true}),
        json!(""),
    ] {
        assert_eq!(
            verdict(|c| c["email_verified"] = v.clone()),
            Err(Reason::Unverified),
            "{v}"
        );
    }
    assert_eq!(
        verdict(|c| remove(c, "email_verified")),
        Err(Reason::Unverified)
    );
}

#[test]
fn unverified_is_only_said_of_a_token_that_is_otherwise_good() {
    // A token for another client, or another sign-in, or an expired one, is refused for that
    // reason even when its address is not confirmed: the person is never told "unverified" by
    // something that is not a valid Google sign-in at all.
    refused(
        |c| {
            c["email_verified"] = J::from(false);
            c["aud"] = J::from(OTHER_CLIENT);
            c["azp"] = J::from(OTHER_CLIENT);
        },
        "audience",
    );
    refused(
        |c| {
            c["email_verified"] = J::from(false);
            c["nonce"] = J::from("another-sign-in");
        },
        "nonce",
    );
    refused(
        |c| {
            c["email_verified"] = J::from(false);
            c["exp"] = J::from(NOW - 3600);
        },
        "expired",
    );
    refused(
        |c| {
            c["email_verified"] = J::from(false);
            c["iss"] = J::from("https://evil.test");
        },
        "issuer",
    );
    // And a token with an unconfirmed address and no usable address says the address is the problem.
    refused(
        |c| {
            c["email_verified"] = J::from(false);
            remove(c, "email");
        },
        "address",
    );
}

#[test]
fn the_algorithm_and_the_key_are_checked_before_anything_is_read() {
    let s = StandIn::new();
    let good = s.token(&claims());
    // `none`, a shared secret, other RSA and EC algorithms: the algorithm is the server's, not the token's.
    for alg in [
        "none", "HS256", "RS384", "RS512", "ES256", "PS256", "rs256", "",
    ] {
        let t = s.sign(&json!({"alg": alg, "typ": "JWT", "kid": s.kid}), &claims());
        assert!(
            matches!(
                verify_google_token(&t, &keys(&s), &expect()),
                Err(Reason::Refused(w)) if w.contains("RS256")
            ),
            "alg {alg:?}"
        );
    }
    // A token signed by another key under the right name does not verify.
    let forged = StandIn::with_other_key().token(&claims());
    assert!(matches!(
        verify_google_token(&forged, &keys(&s), &expect()),
        Err(Reason::Refused(w)) if w.contains("signature")
    ));
    // A key the key set does not have: the caller fetches the key set again once.
    let t = s.sign(
        &json!({"alg": "RS256", "typ": "JWT", "kid": "some-new-key"}),
        &claims(),
    );
    assert_eq!(
        verify_google_token(&t, &keys(&s), &expect()),
        Err(Reason::UnknownKey)
    );
    // Cut, padded or changed: the claims are read only from a token that verifies.
    let parts: Vec<&str> = good.split('.').collect();
    let mut c = claims();
    c["email"] = J::from("root@example.test");
    let swapped = format!(
        "{}.{}.{}",
        parts[0],
        b64url(c.to_string().as_bytes()),
        parts[2]
    );
    assert!(matches!(
        verify_google_token(&swapped, &keys(&s), &expect()),
        Err(Reason::Refused(w)) if w.contains("signature")
    ));
    for bad in [
        "",
        "a.b",
        "a.b.c.d",
        &good[..good.len() - 4],
        &format!("{good}."),
        &format!("{good}AAAA"),
    ] {
        assert!(
            matches!(
                verify_google_token(bad, &keys(&s), &expect()),
                Err(Reason::Refused(_))
            ),
            "{bad:?}"
        );
    }
    // An oversized token is refused before it is parsed.
    let big = format!("{good}{}", "A".repeat(40 * 1024));
    assert!(matches!(
        verify_google_token(&big, &keys(&s), &expect()),
        Err(Reason::Refused(w)) if w.contains("too large")
    ));
}

#[test]
fn googles_key_set_is_read_as_published() {
    // The shape Google publishes: RSA keys with `alg`, `use`, `kid`, `n` and `e`.
    let s = StandIn::new();
    let mut k = s.jwk_for("google-key-1");
    k["alg"] = J::from("RS256");
    let jwks = Jwks::parse(StandIn::jwks_of(&[k]).as_bytes()).unwrap();
    let t = s.sign(
        &json!({"alg": "RS256", "typ": "JWT", "kid": "google-key-1"}),
        &claims(),
    );
    assert!(verify_google_token(&t, &jwks, &expect()).is_ok());
}
