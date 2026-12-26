//! The checks of an OpenID Connect id token from Google, for "Sign in with Google" on the control
//! plane's sign-up app and on an instance (D125). The method is that of `verify` (Microsoft, D91): no storage and no
//! network, a compact JWS, RS256 only, the signature by `ring` first and the claims after it, and
//! every function takes untrusted input and answers a plain reason. The shape, the header and the
//! signature are the very code of the Microsoft check (`verify::verify_signature`), so the two
//! cannot drift apart.
//!
//! What is checked in the claims, and why:
//!
//! 1. `iss` is one of the two spellings Google documents for its one issuer. There is no tenant:
//!    every Google account signs in at the same issuer, which is why the audience matters.
//! 2. `aud` is this client id (a string, or a list of exactly one) and `azp`, when present, too: a
//!    token Google made for another app is no sign-in here.
//! 3. `nonce` equals the one of this flow, compared in constant time: a token that was issued for
//!    another sign-in, or stolen from one, is refused.
//! 4. `exp` is required and in the future, `nbf` and `iat` are not in the future (a skew of two
//!    minutes), as for Microsoft.
//! 5. `sub` is Google's stable id of the account, 1 to 255 printable ASCII characters. It is the
//!    identity: an address can change hands, a `sub` is never reused.
//! 6. `email` is present and looks like one address, and `email_verified` is true. Only after
//!    the token proved to be Google's and for this sign-in is a missing or false `email_verified`
//!    reported as [`Reason::Unverified`], so the caller can tell the person why.
//! 7. `hd`, when present, is read as the Google Workspace domain of the account (lower case). It
//!    is absent for a personal account; a value that is not a domain reads as absent.
//!
//! The addresses of Google ([`AUTHORIZE`], [`TOKEN`], [`CERTS`]) are constants here so that the
//! control plane and an instance use one copy; this module itself never calls them. The two issuer
//! spellings, the claim names and the `email_verified` claim are those of Google's documentation
//! (general knowledge, not tried against Google from here).

use super::verify::{Jwks, SKEW_SECS, VerifyError, time_claim, verify_signature};
use crate::totp::ct_eq;
use serde_json::Value as J;

/// The issuer of every Google id token, in the two spellings Google documents.
pub const ISSUERS: [&str; 2] = ["https://accounts.google.com", "accounts.google.com"];
/// Google's authorization endpoint.
pub const AUTHORIZE: &str = "https://accounts.google.com/o/oauth2/v2/auth";
/// Google's token endpoint.
pub const TOKEN: &str = "https://oauth2.googleapis.com/token";
/// Google's key set (the keys that sign id tokens).
pub const CERTS: &str = "https://www.googleapis.com/oauth2/v3/certs";
/// The longest `sub` Google documents (255 ASCII characters).
pub const MAX_SUBJECT: usize = 255;
/// The longest address (RFC 5321).
pub const MAX_EMAIL: usize = 254;

/// What a token is checked against.
#[derive(Debug, Clone, Copy)]
pub struct Expect<'a> {
    /// The OAuth client id of this control plane.
    pub client_id: &'a str,
    /// The nonce of this flow.
    pub nonce: &'a str,
    /// Unix seconds.
    pub now: u64,
}

/// Who a verified token says the person is. Nothing else of the token is kept: no name, no
/// picture, no locale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleIdentity {
    /// Google's id of the account. The identity of the person here.
    pub subject: String,
    /// The address, in lower case. Google said it had confirmed it.
    pub email: String,
    /// The `hd` claim: the Google Workspace domain of the account, in lower case. `None` for a
    /// personal account.
    pub hosted_domain: Option<String>,
}

/// Why a token was not accepted. The text is for the security log, never shown to the person who
/// tried; [`Reason::Unverified`] is the one case that gets its own sentence on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// The key the header names is not in the key set: fetch it again, once, and retry.
    UnknownKey,
    /// The token is Google's and is for this sign-in, but Google has not confirmed the address.
    Unverified,
    Refused(&'static str),
}

impl From<VerifyError> for Reason {
    fn from(e: VerifyError) -> Self {
        match e {
            VerifyError::UnknownKey => Reason::UnknownKey,
            VerifyError::Refused(why) => Reason::Refused(why),
        }
    }
}

fn refuse<T>(why: &'static str) -> Result<T, Reason> {
    Err(Reason::Refused(why))
}

/// Check an id token. See the module description.
pub fn verify_google_token(
    token: &str,
    jwks: &Jwks,
    exp: &Expect<'_>,
) -> Result<GoogleIdentity, Reason> {
    let c = verify_signature(token, jwks)?;
    claims(&c, exp)
}

/// `sub` is a string of 1 to 255 printable ASCII characters (no space, no control character).
fn subject(c: &J) -> Option<&str> {
    c["sub"]
        .as_str()
        .filter(|s| (1..=MAX_SUBJECT).contains(&s.len()))
        .filter(|s| s.bytes().all(|b| (0x21..=0x7e).contains(&b)))
}

/// One address: at most 254 characters, one `@` with something on both sides, and nothing in it
/// that is a space or a control character. It is lower-cased, as Google sends it in practice.
fn address(c: &J) -> Option<String> {
    let s = c["email"].as_str()?;
    if s.is_empty()
        || s.len() > MAX_EMAIL
        || s.chars().any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return None;
    }
    let (local, domain) = s.split_once('@')?;
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return None;
    }
    Some(s.to_lowercase())
}

/// The `hd` claim, when it is a text that looks like a domain (at most 253 characters of
/// letters, digits, hyphens and dots).
fn hosted_domain(c: &J) -> Option<String> {
    let s = c["hd"].as_str()?;
    (!s.is_empty()
        && s.len() <= 253
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.')))
    .then(|| s.to_ascii_lowercase())
}

/// `email_verified` is `true`, or (as some of Google's documentation shows it) the text `"true"`.
/// Anything else, a missing claim included, is not a confirmation.
fn confirmed(c: &J) -> bool {
    match &c["email_verified"] {
        J::Bool(b) => *b,
        J::String(s) => s == "true",
        _ => false,
    }
}

fn claims(c: &J, exp: &Expect<'_>) -> Result<GoogleIdentity, Reason> {
    match c["iss"].as_str() {
        Some(i) if ISSUERS.contains(&i) => {}
        _ => return refuse("the issuer is not Google's"),
    }
    let aud_ok = match &c["aud"] {
        J::String(a) => a == exp.client_id,
        J::Array(a) => a.len() == 1 && a[0].as_str() == Some(exp.client_id),
        _ => false,
    };
    if exp.client_id.is_empty() || !aud_ok {
        return refuse("the audience is not this client");
    }
    if let Some(azp) = c.get("azp")
        && azp.as_str() != Some(exp.client_id)
    {
        return refuse("the authorized party is not this client");
    }
    match c["nonce"].as_str() {
        Some(n) if !exp.nonce.is_empty() && ct_eq(n.as_bytes(), exp.nonce.as_bytes()) => {}
        _ => return refuse("the nonce is not the one of this sign-in"),
    }
    let time = |k: &str| time_claim(c, k);
    let Some(exp_at) = time("exp")? else {
        return refuse("the token has no expiry");
    };
    if exp_at.saturating_add(SKEW_SECS) <= exp.now {
        return refuse("the token has expired");
    }
    if let Some(nbf) = time("nbf")?
        && nbf > exp.now.saturating_add(SKEW_SECS)
    {
        return refuse("the token is not valid yet");
    }
    if let Some(iat) = time("iat")?
        && iat > exp.now.saturating_add(SKEW_SECS)
    {
        return refuse("the token was issued in the future");
    }
    let Some(subject) = subject(c) else {
        return refuse("the token carries no usable subject (sub)");
    };
    let Some(email) = address(c) else {
        return refuse("the token carries no usable address (email)");
    };
    // Last: only a token that is Google's, for this client and this sign-in, and fresh, is
    // allowed to say "the address is not confirmed" in a way the person is told about.
    if !confirmed(c) {
        return Err(Reason::Unverified);
    }
    Ok(GoogleIdentity {
        subject: subject.to_string(),
        email,
        hosted_domain: hosted_domain(c),
    })
}
