//! Sign-in with Microsoft at the level of the identity provider (D91): configuration, bindings, the
//! break-glass rule, the one-time code and what the session is for each kind of account. The token
//! checks themselves are in `verify_tests`; the browser round trip is in `obop-http` and the
//! tests of `crates/obop`.

use super::soft::StandIn;
use super::verify::AUTHORITY;
use super::{BREAK_GLASS_MIN, CODE_SECS, LINK_TABLE, PROVIDER_TABLE, code_key, link_key};
use crate::mfa::EVENT_TABLE;
use crate::mfa_tests::{
    PW, Rig, T0, code_at, enforcing, enrol, mfa_token, rig, rig_with, session, user_with,
};
use crate::passkey_tests::{ORIGIN, add, ctx, pw};
use crate::webauthn::soft::SoftAuthenticator;
use crate::{Auth, AuthConfig, SESSION_SECS, bump_epoch, token_hash};
use obop_commands::{
    ADMIN_GROUP, AccountsApi, AnonGroup, AnonLine, Authenticator, LoginOutcome, MfaApi, MfaError,
    PasskeyApi, Principal, SsoError, SsoIdentity,
};
use obop_storage::Fields;
use serde_json::{Value as J, json};

const TENANT: &str = "11111111-2222-3333-4444-555555555555";
const OTHER_TENANT: &str = "99999999-2222-3333-4444-555555555555";
const CLIENT: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const ADA_OID: &str = "0f0f0f0f-1111-2222-3333-444444444444";
const BOB_OID: &str = "0b0b0b0b-1111-2222-3333-444444444444";
const ROOT2_OID: &str = "0c0c0c0c-1111-2222-3333-444444444444";
const NONCE: &str = "nonce-of-this-sign-in";
const BINDER: &str = "browser-secret-of-this-sign-in-0123456789";
const SECRET: &str = "client-secret-value-9f3a";

fn sso(r: &Rig) -> &dyn obop_commands::SsoApi {
    r.a.sso().expect("the provider of the instance")
}

fn admin(name: &str) -> Principal {
    Principal::user(name, &[ADMIN_GROUP])
}

/// Three administrators with an authenticator app (the break-glass ones), `ada` bound to `ADA_OID`
/// and a provider that is configured and enabled.
fn world_with(config: AuthConfig) -> Rig {
    let r = rig_with(config);
    for n in ["root1", "root2", "root3"] {
        user_with(&r.a, n, &[ADMIN_GROUP]);
        enrol(&r.a, n);
    }
    user_with(&r.a, "ada", &["base.user"]);
    user_with(&r.a, "bob", &["base.user"]);
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    r.a.operator_sso_bind("ada", ADA_OID).unwrap();
    r
}

fn world() -> Rig {
    world_with(AuthConfig::insecure_dev())
}

/// What the verifier says about a token the stand-in signed for `oid`, with the claims edited.
fn identity_with(r: &Rig, oid: &str, edit: impl FnOnce(&mut J)) -> SsoIdentity {
    let s = StandIn::new();
    let mut c = StandIn::claims(AUTHORITY, TENANT, CLIENT, NONCE, oid, r.a.now());
    edit(&mut c);
    sso(r)
        .verify(&s.token(&c), s.jwks().as_bytes(), NONCE)
        .expect("a good token")
}

fn identity(r: &Rig, oid: &str) -> SsoIdentity {
    identity_with(r, oid, |_| {})
}

fn without_mfa(c: &mut J) {
    c["amr"] = json!(["pwd"]);
}

fn events(r: &Rig, kind: &str) -> Vec<String> {
    r.b.list(EVENT_TABLE)
        .unwrap()
        .into_iter()
        .filter(|(_, f)| f["kind"] == kind)
        .map(|(_, f)| f["detail"].as_str().unwrap_or("").to_string())
        .collect()
}

fn session_of(out: LoginOutcome) -> (String, bool) {
    match out {
        LoginOutcome::Session {
            token,
            mfa_enrolment_required,
            ..
        } => (token, mfa_enrolment_required),
        other => panic!("expected a session, got {other:?}"),
    }
}

fn invalid<T: std::fmt::Debug>(r: Result<T, SsoError>) -> String {
    match r {
        Err(SsoError::Invalid(m)) => m,
        other => panic!("expected a refusal of the input, got {other:?}"),
    }
}

/// The person signs in once with the button on their binding, as the administrator asks before
/// making the account Microsoft-only. (An account with an obop second factor is then asked for
/// it; nothing is finished, and the binding still records the sign-in.)
fn signed_in_once(r: &Rig, oid: &str) {
    let code = sso(r).begin(&identity(r, oid), BINDER).unwrap();
    sso(r).exchange(&code, BINDER).unwrap();
}

fn sso_only(r: &Rig, user: &str, on: bool) -> Result<J, SsoError> {
    sso(r).set_sso_only(&admin("root1"), user, on)
}

#[test]
fn the_configuration_is_checked_sealed_and_never_shown() {
    let r = rig();
    let root = admin("root");
    let cfg = |tenant: &str, client: &str, secret: Option<&str>| {
        sso(&r).configure(&root, tenant, client, secret, Some(true))
    };
    // The tenant is a GUID; the multi-tenant authorities are not a tenant.
    for t in [
        "common",
        "organizations",
        "consumers",
        "contoso.onmicrosoft.com",
        "",
    ] {
        invalid(cfg(t, CLIENT, Some(SECRET)));
    }
    assert!(invalid(cfg("common", CLIENT, Some(SECRET))).contains("multi-tenant"));
    invalid(cfg(TENANT, "not-a-guid", Some(SECRET)));
    // A secret is needed the first time, and it is a plain line of text.
    assert!(invalid(cfg(TENANT, CLIENT, None)).contains("client secret"));
    invalid(cfg(TENANT, CLIENT, Some("")));
    invalid(cfg(TENANT, CLIENT, Some("two\nlines")));
    invalid(cfg(TENANT, CLIENT, Some(&"x".repeat(513))));
    assert!(sso(&r).provider().unwrap().is_none() && !sso(&r).offered());

    let v = cfg(&TENANT.to_uppercase(), &CLIENT.to_uppercase(), Some(SECRET)).unwrap();
    assert_eq!(
        (v.tenant.as_str(), v.client_id.as_str(), v.enabled),
        (TENANT, CLIENT, true)
    );
    assert!(v.secret_set && sso(&r).offered());
    // Sealed at rest: the stored value is not the secret.
    let stored = r.b.get(PROVIDER_TABLE, "provider").unwrap().unwrap();
    let sealed = stored["client_secret"].as_str().unwrap();
    assert!(!sealed.contains(SECRET) && sealed != SECRET);
    // The leg opens it for the one call that needs it, and does not print it.
    let leg = sso(&r).leg().unwrap().unwrap();
    assert_eq!(leg.client_secret, SECRET);
    assert_eq!(
        (leg.authority.as_str(), leg.tenant.as_str()),
        (AUTHORITY, TENANT)
    );
    assert!(!format!("{leg:?}").contains(SECRET));
    // No secret in the answer or in the log.
    assert!(!format!("{:?}", sso(&r).provider().unwrap()).contains(SECRET));
    // A change without a new secret keeps the stored one; switched off it offers nothing.
    cfg(TENANT, CLIENT, None).unwrap();
    assert_eq!(sso(&r).leg().unwrap().unwrap().client_secret, SECRET);
    sso(&r)
        .configure(&root, TENANT, CLIENT, None, Some(false))
        .unwrap();
    assert!(!sso(&r).offered() && sso(&r).leg().unwrap().is_none());
    for (_, f) in r.b.list(EVENT_TABLE).unwrap() {
        assert!(
            !J::Object(f).to_string().contains(SECRET),
            "a secret in the log"
        );
    }
    assert_eq!(events(&r, "oidc_provider_configured").len(), 3);
}

#[test]
fn only_a_whole_administrator_session_configures_and_binds() {
    let r = world();
    let mut limited = admin("root1");
    limited.mfa_limited = true;
    let agent = Principal::agent("root1", &[ADMIN_GROUP], &[ADMIN_GROUP]);
    for p in [
        Principal::user("ada", &["base.user"]),
        limited,
        agent,
        Principal::user("sales", &["sales.manager"]),
    ] {
        let s = sso(&r);
        assert_eq!(
            s.configure(&p, TENANT, CLIENT, None, Some(true))
                .unwrap_err(),
            SsoError::NotFound
        );
        assert_eq!(s.clear(&p).unwrap_err(), SsoError::NotFound);
        assert_eq!(s.bind(&p, "bob", BOB_OID).unwrap_err(), SsoError::NotFound);
        assert_eq!(s.unbind(&p, "ada").unwrap_err(), SsoError::NotFound);
        assert_eq!(
            s.set_sso_only(&p, "ada", true).unwrap_err(),
            SsoError::NotFound
        );
        assert_eq!(s.bindings(&p).unwrap_err(), SsoError::NotFound);
    }
    // An approved proposal of an agent runs as `root1/agent`, a person's name with a suffix.
    assert!(sso(&r).bind(&admin("root1/agent"), "bob", BOB_OID).is_ok());
    assert_eq!(events(&r, "oidc_bind").len(), 2);
}

#[test]
fn a_secret_cannot_be_sealed_without_the_server_key() {
    let r = rig_with(AuthConfig {
        keys: obop_keys::KeyRing::default(),
        ..AuthConfig::insecure_dev()
    });
    assert!(matches!(
        sso(&r).configure(&admin("root"), TENANT, CLIENT, Some(SECRET), Some(true)),
        Err(SsoError::Unavailable(m)) if m.contains("OBOP_SECRET_KEY")
    ));
    assert!(!sso(&r).offered());
}

#[test]
fn one_identity_one_account_and_the_binding_is_the_object_id() {
    let r = rig();
    user_with(&r.a, "ada", &["base.user"]);
    user_with(&r.a, "bob", &["base.user"]);
    // Nothing binds before there is a provider.
    assert!(invalid(sso(&r).bind(&admin("root"), "ada", ADA_OID)).contains("configure"));
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    let a = admin("root");
    // Not an object id: a name, an address, nothing.
    for bad in [
        "ada@example.test",
        "Ada Lovelace",
        "",
        "0f0f0f0f-1111-2222-3333-44444444444",
    ] {
        assert!(invalid(sso(&r).bind(&a, "ada", bad)).contains("object id"));
    }
    invalid(sso(&r).bind(&a, "ghost", ADA_OID));
    let done = sso(&r).bind(&a, "Ada", &ADA_OID.to_uppercase()).unwrap();
    assert_eq!(done["oid"], ADA_OID);
    // The record is keyed by the hash of issuer, tenant and object id, and holds no name.
    let issuer = format!("{AUTHORITY}/{TENANT}/v2.0");
    let rec =
        r.b.get(LINK_TABLE, &link_key(&issuer, TENANT, ADA_OID))
            .unwrap()
            .unwrap();
    assert_eq!(
        (
            rec["user"].as_str(),
            rec["oid"].as_str(),
            rec["tid"].as_str()
        ),
        (Some("ada"), Some(ADA_OID), Some(TENANT))
    );
    assert!(
        !J::Object(rec)
            .to_string()
            .to_lowercase()
            .contains("example.test")
    );
    // One account, one identity; one identity, one account.
    assert!(invalid(sso(&r).bind(&a, "ada", BOB_OID)).contains("bound"));
    assert!(invalid(sso(&r).bind(&a, "bob", ADA_OID)).contains("another account"));
    assert!(invalid(sso(&r).bind(&a, "bob", &ADA_OID.to_uppercase())).contains("another account"));
    // A disabled account is not bound.
    r.a.operator_set_disabled("bob", true).unwrap();
    assert!(invalid(sso(&r).bind(&a, "bob", BOB_OID)).contains("disabled"));
    // The key depends on every part, and is stable.
    let k = link_key(&issuer, TENANT, ADA_OID);
    assert_eq!(k, link_key(&issuer, TENANT, ADA_OID));
    assert_ne!(k, link_key(&issuer, TENANT, BOB_OID));
    assert_ne!(k, link_key(&issuer, OTHER_TENANT, ADA_OID));
    assert_ne!(k, link_key("https://other.example", TENANT, ADA_OID));
    // Unbinding ends the way in; the repeat has nothing to do.
    let id = identity(&r, ADA_OID);
    sso(&r).unbind(&a, "ada").unwrap();
    assert!(invalid(sso(&r).unbind(&a, "ada")).contains("not bound"));
    assert!(matches!(
        sso(&r).begin(&id, BINDER),
        Err(SsoError::Refused(_))
    ));
}

#[test]
fn the_tenant_cannot_change_under_bound_accounts() {
    let r = world();
    let root = admin("root1");
    assert!(
        invalid(sso(&r).configure(&root, OTHER_TENANT, CLIENT, None, Some(true)))
            .contains("unbind")
    );
    // The same tenant, a new client id and a new secret are fine.
    let other_client = "bbbbbbbb-bbbb-cccc-dddd-eeeeeeeeeeee";
    sso(&r)
        .configure(
            &root,
            TENANT,
            other_client,
            Some("another-secret"),
            Some(true),
        )
        .unwrap();
    assert_eq!(
        sso(&r).leg().unwrap().unwrap().client_secret,
        "another-secret"
    );
}

#[test]
fn a_bound_identity_gets_a_one_time_code_that_is_spent_once_and_expires() {
    let r = world();
    let id = identity(&r, ADA_OID);
    let code = sso(&r).begin(&id, BINDER).unwrap();
    assert!(code.starts_with("obopsso_") && code.len() > 40);
    // Stored hashed, with an expiry; the code itself is not a key.
    assert!(r.b.kv_get(&format!("auth.sso:{code}")).unwrap().is_none());
    assert!(r.b.kv_get(&code_key(&code)).unwrap().is_some());
    let (token, limited) = session_of(sso(&r).exchange(&code, BINDER).unwrap().1);
    assert!(!limited);
    assert_eq!(r.a.resolve(&token).unwrap().id, "ada");
    // The session is the one a password gives: bearer, the same lifetime.
    let stored = r.b.get("auth_token", &token_hash(&token)).unwrap().unwrap();
    assert_eq!(stored["expires_at"], json!(T0 + SESSION_SECS));
    assert_eq!(stored["kind"], "user");
    // Spent.
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    assert!(r.b.kv_get(&code_key(&code)).unwrap().is_none());
    // A code nobody issued, and one that waited too long.
    assert!(matches!(
        sso(&r).exchange("obopsso_made_up", BINDER),
        Err(MfaError::Expired)
    ));
    let late = sso(&r).begin(&id, BINDER).unwrap();
    r.a.set_clock_for_test(T0 + CODE_SECS + 1);
    assert!(matches!(
        sso(&r).exchange(&late, BINDER),
        Err(MfaError::Expired)
    ));
    // Two sign-ins get two codes.
    r.a.set_clock_for_test(T0);
    assert_ne!(
        sso(&r).begin(&id, BINDER).unwrap(),
        sso(&r).begin(&id, BINDER).unwrap()
    );
    assert_eq!(events(&r, "oidc_login").len(), 1);
    // Neither the code nor the secret is in the log.
    for (_, f) in r.b.list(EVENT_TABLE).unwrap() {
        let line = J::Object(f).to_string();
        assert!(!line.contains(&code) && !line.contains(SECRET) && !line.contains("obopsso_"));
    }
}

#[test]
fn a_code_is_worth_nothing_to_another_browser_than_the_one_that_signed_in() {
    // Login CSRF: someone signs in at Microsoft in their own browser, gets the one-time code and
    // puts it in a link for a victim. The victim's browser does not hold the browser secret.
    let r = world();
    let id = identity(&r, ADA_OID);
    let code = sso(&r).begin(&id, BINDER).unwrap();
    assert!(matches!(
        sso(&r).exchange(&code, "another-browsers-secret-0123456789"),
        Err(MfaError::Expired)
    ));
    assert!(matches!(
        sso(&r).exchange(&code, ""),
        Err(MfaError::Expired)
    ));
    // The code was spent by the attempt: the right browser cannot use it afterwards either.
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    assert!(
        events(&r, "oidc_refused")
            .iter()
            .any(|d| d.contains("another browser"))
    );
    // Only its hash is kept with the code.
    let code = sso(&r).begin(&id, BINDER).unwrap();
    let stored = r.b.kv_get(&code_key(&code)).unwrap().unwrap();
    assert!(!stored.contains(BINDER));
    // No browser secret, no code.
    assert!(matches!(sso(&r).begin(&id, ""), Err(SsoError::Invalid(_))));
    assert!(matches!(
        sso(&r).begin(&id, "short"),
        Err(SsoError::Invalid(_))
    ));
}

#[test]
fn an_identity_nobody_is_bound_to_signs_in_as_nobody() {
    let r = world();
    // Another object id in the right tenant, however well signed.
    let stranger = identity(&r, BOB_OID);
    assert!(matches!(
        sso(&r).begin(&stranger, BINDER),
        Err(SsoError::Refused(_))
    ));
    assert_eq!(events(&r, "oidc_refused").len(), 1);
    assert!(events(&r, "oidc_refused")[0].contains(BOB_OID));
    // The same object id in another tenant or under another issuer is another identity.
    let mut forged = identity(&r, ADA_OID);
    forged.tenant = OTHER_TENANT.into();
    assert!(sso(&r).begin(&forged, BINDER).is_err());
    let mut forged = identity(&r, ADA_OID);
    forged.issuer = format!("{AUTHORITY}/{OTHER_TENANT}/v2.0");
    assert!(sso(&r).begin(&forged, BINDER).is_err());
}

#[test]
fn the_account_and_the_provider_are_checked_again_when_the_code_is_spent() {
    let r = world();
    let id = identity(&r, ADA_OID);
    // Disabled before the code is issued.
    r.a.operator_set_disabled("ada", true).unwrap();
    assert!(matches!(
        sso(&r).begin(&id, BINDER),
        Err(SsoError::Refused(_))
    ));
    r.a.operator_set_disabled("ada", false).unwrap();
    // Disabled between the callback and the exchange.
    let code = sso(&r).begin(&id, BINDER).unwrap();
    r.a.operator_set_disabled("ada", true).unwrap();
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    r.a.operator_set_disabled("ada", false).unwrap();
    // Offboarded in between.
    let code = sso(&r).begin(&id, BINDER).unwrap();
    r.a.operator_offboard("ada", "left").unwrap();
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    r.a.operator_set_disabled("ada", false).unwrap();
    // The credentials changed in between (a reset, new groups): the half-finished sign-in ends.
    let code = sso(&r).begin(&id, BINDER).unwrap();
    let mut patch = Fields::new();
    bump_epoch(&mut patch, r.a.now());
    r.b.update("auth_user", "ada", &patch).unwrap();
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    // Refused by the exchange itself, and the line says why (the first factor would refuse it
    // later as well, with a word of its own).
    assert!(
        events(&r, "oidc_refused")
            .iter()
            .any(|d| d.contains("credentials of the account changed before the sign-in finished")),
        "{:?}",
        events(&r, "oidc_refused")
    );
    // Unbound in between.
    let code = sso(&r).begin(&id, BINDER).unwrap();
    sso(&r).unbind(&admin("root1"), "ada").unwrap();
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    // The provider switched off between the verification and the code.
    r.a.operator_sso_bind("ada", ADA_OID).unwrap();
    r.a.operator_sso_configure(TENANT, CLIENT, None, Some(false))
        .unwrap();
    assert!(matches!(
        sso(&r).begin(&id, BINDER),
        Err(SsoError::Refused(_))
    ));
    assert!(!events(&r, "oidc_refused").is_empty());
}

/// `binding_holds` is the defence for a code that is made in the moment between the epoch bump of
/// an unbind and its delete of the link (the comparison of the epochs cannot see that moment). The
/// record is changed here without a bump, as that moment leaves it.
#[test]
fn a_code_for_a_binding_that_is_gone_or_now_another_accounts_is_not_spent() {
    let r = world();
    let id = identity(&r, ADA_OID);
    let link = link_key(&format!("{AUTHORITY}/{TENANT}/v2.0"), TENANT, ADA_OID);
    // The link of the account belongs to somebody else now.
    let code = sso(&r).begin(&id, BINDER).unwrap();
    let mut f = Fields::new();
    f.insert("user".into(), json!("bob"));
    r.b.update(LINK_TABLE, &link, &f).unwrap();
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    assert!(
        events(&r, "oidc_refused")
            .iter()
            .any(|d| d.contains("belongs to another account")),
        "{:?}",
        events(&r, "oidc_refused")
    );
    // The link is gone, and the account's credentials were not touched.
    f.insert("user".into(), json!("ada"));
    r.b.update(LINK_TABLE, &link, &f).unwrap();
    let code = sso(&r).begin(&id, BINDER).unwrap();
    r.b.delete(LINK_TABLE, &link).unwrap();
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    assert!(
        events(&r, "oidc_refused")
            .iter()
            .any(|d| d.contains("unbound before the sign-in finished")),
        "{:?}",
        events(&r, "oidc_refused")
    );
}

/// An unbind and a bind of the same object id make the same link again: a code that was made
/// before finds a link that is there, and only the change of the credential epoch refuses it.
#[test]
fn a_code_made_before_an_unbind_is_not_spent_after_the_same_identity_is_bound_again() {
    let r = world();
    let id = identity(&r, ADA_OID);
    let code = sso(&r).begin(&id, BINDER).unwrap();
    sso(&r).unbind(&admin("root1"), "ada").unwrap();
    sso(&r).bind(&admin("root1"), "ada", ADA_OID).unwrap();
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    // A code made after the new binding is spent.
    let fresh = sso(&r).begin(&id, BINDER).unwrap();
    assert!(sso(&r).exchange(&fresh, BINDER).is_ok());
}

/// The lines about a sign-in that has no account to be named under: one per source, kind and sort
/// in ten minutes whatever the text says.
#[test]
fn an_anonymous_line_is_one_per_source_kind_and_sort_in_ten_minutes_whatever_its_text() {
    let r = world();
    let lines = |kind: &str| events(&r, kind);
    let src = "203.0.113.1";
    // The text is not in the key: forty texts, one line.
    for i in 0..40 {
        sso(&r).audit_throttled(
            src,
            "oidc_error",
            AnonLine::Provider,
            &format!("text number {i}"),
        );
    }
    assert_eq!(lines("oidc_error").len(), 1);
    assert!(lines("oidc_error")[0].contains("text number 0"));
    assert!(lines("oidc_error")[0].contains("not written for 10 minutes"));
    // Another sort of line of the same kind from the same source is a line of its own (the
    // slot is the reason too: a failure is not swallowed by an earlier line of the kind)...
    sso(&r).audit_throttled(src, "oidc_error", AnonLine::TokenUnwell, "x");
    assert_eq!(lines("oidc_error").len(), 2);
    // ... and a repeat of either is not.
    sso(&r).audit_throttled(src, "oidc_error", AnonLine::TokenUnwell, "x");
    sso(&r).audit_throttled(src, "oidc_error", AnonLine::Provider, "x");
    assert_eq!(lines("oidc_error").len(), 2);
    // Another kind, and another source, are lines of their own.
    sso(&r).audit_throttled(src, "oidc_refused", AnonLine::Provider, "x");
    sso(&r).audit_throttled("203.0.113.2", "oidc_error", AnonLine::Provider, "x");
    assert_eq!(
        (lines("oidc_refused").len(), lines("oidc_error").len()),
        (1, 3)
    );
    // The slot lasts ten minutes (the counter says how long it has to live).
    let ttl =
        r.b.counter_ttl_ms(&super::throttle_key(src, "oidc_error", AnonLine::Provider))
            .unwrap()
            .expect("the slot is a counter that expires");
    assert!(
        (10 * 60 * 1000 - 10_000..=10 * 60 * 1000).contains(&ttl),
        "{ttl} ms"
    );
    // Only the sign-in kinds can be written through the throttled port as well: another kind
    // becomes an `oidc_error` line and is never a line of its own kind.
    let other = world();
    sso(&other).audit_throttled(
        "203.0.113.9",
        "login_ok",
        AnonLine::Provider,
        "pretending to be a password sign-in",
    );
    assert!(events(&other, "login_ok").is_empty());
    assert_eq!(events(&other, "oidc_error").len(), 1);
}

/// A hundred sources write a line of one sort: sixty are written, the first one past that says so
/// (and no other), the next hour says how many were left out, once.
#[test]
fn a_group_of_anonymous_lines_has_an_hourly_ceiling_of_sixty_that_says_so_and_reports_what_it_left_out()
 {
    let r = world();
    let lines = |kind: &str| events(&r, kind);
    let ceiling = super::ANON_LINES_PER_HOUR as usize;
    assert_eq!(ceiling, 60);
    let write = |i: usize| {
        sso(&r).audit_throttled(
            &format!("198.51.100.{i}"),
            "oidc_error",
            AnonLine::TokenUnwell,
            "the token endpoint answered 503",
        );
    };
    let said = || -> Vec<String> {
        lines("oidc_error")
            .into_iter()
            .filter(|l| l.contains("ceiling"))
            .collect()
    };
    // Exactly the ceiling: all written, nothing said.
    for i in 0..ceiling {
        write(i);
    }
    assert_eq!(lines("oidc_error").len(), ceiling);
    assert!(said().is_empty());
    // The first line past it is the line that says so, and nothing else is written.
    write(ceiling);
    assert_eq!(lines("oidc_error").len(), ceiling + 1);
    assert_eq!(said().len(), 1, "{:?}", said());
    assert!(
        said()[0].contains("sign-ins that went wrong") && said()[0].contains("60 an hour"),
        "{:?}",
        said()
    );
    for i in ceiling + 1..100 {
        write(i);
    }
    assert_eq!(
        lines("oidc_error").len(),
        ceiling + 1,
        "the rest is not written"
    );
    // The hour is an hour, and what was left out is kept to be reported (a day at most).
    let ttl = |key: String| {
        r.b.counter_ttl_ms(&key)
            .unwrap()
            .expect("a counter that expires")
    };
    let hour = 60 * 60 * 1000;
    let t = ttl(super::anon_count_key(AnonGroup::Failed));
    assert!((hour - 10_000..=hour).contains(&t), "{t} ms");
    let t = ttl(super::anon_dropped_key(AnonGroup::Failed));
    assert!((23 * hour..=24 * hour).contains(&t), "{t} ms");
    // The hour ends: the first line of the next one says how many were left out, once.
    let left_out = 100 - ceiling;
    r.b.counter_reset(&super::anon_count_key(AnonGroup::Failed))
        .unwrap();
    sso(&r).audit_throttled("192.0.2.1", "oidc_error", AnonLine::TokenUnwell, "z");
    let reports = || -> Vec<String> {
        lines("oidc_error")
            .into_iter()
            .filter(|l| l.contains("were not written"))
            .collect()
    };
    assert_eq!(reports().len(), 1, "{:?}", reports());
    assert!(
        reports()[0].starts_with(&format!(
            "{left_out} line(s) about sign-ins that went wrong"
        )),
        "{:?}",
        reports()
    );
    sso(&r).audit_throttled("192.0.2.2", "oidc_error", AnonLine::TokenUnwell, "z");
    assert_eq!(reports().len(), 1, "reported once");
    // Another hour: the report reset what it reported, so nothing is left to say.
    r.b.counter_reset(&super::anon_count_key(AnonGroup::Failed))
        .unwrap();
    sso(&r).audit_throttled("192.0.2.3", "oidc_error", AnonLine::TokenUnwell, "z");
    assert_eq!(reports().len(), 1, "not reported again");
}

/// R2H-1: the harmless line of a begun sign-in and the lines of callbacks that belong to no
/// sign-in are counted against ceilings of their own, so a busy hour of sign-ins, or anybody who
/// sends callbacks with a made-up state, cannot use up the budget of the lines that say why a
/// sign-in went wrong (an expired client secret shows as a refusal of the token endpoint).
#[test]
fn begun_sign_ins_and_callbacks_with_no_flow_cannot_use_up_the_lines_that_say_why_a_sign_in_failed()
{
    let r = world();
    let ceiling = super::ANON_LINES_PER_HOUR as usize;
    // A busy hour: a hundred addresses begin a sign-in.
    for i in 0..100 {
        sso(&r).audit_throttled(
            &format!("198.51.100.{i}"),
            "oidc_start",
            AnonLine::Start,
            "a sign-in with Microsoft was begun",
        );
    }
    assert_eq!(events(&r, "oidc_start").len(), ceiling);
    // And a hundred send a callback with a state that is no flow of ours.
    for i in 0..100 {
        sso(&r).audit_throttled(
            &format!("203.0.113.{i}"),
            "oidc_refused",
            AnonLine::NoFlow,
            "the sign-in flow is unknown, already used or expired",
        );
    }
    let refused = events(&r, "oidc_refused");
    assert_eq!(refused.len(), ceiling);
    // Each ceiling says what it counts.
    let said: Vec<String> = events(&r, "oidc_error")
        .into_iter()
        .filter(|l| l.contains("ceiling"))
        .collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        said.iter().any(|l| l.contains("about sign-ins begun")),
        "{said:?}"
    );
    assert!(
        said.iter()
            .any(|l| l.contains("about callbacks that belong to no sign-in of this server")),
        "{said:?}"
    );
    // The expired secret: the lines that say so are still written, from a new address and from an
    // address that has been sending noise of the same kind.
    sso(&r).audit_throttled(
        "192.0.2.50",
        "oidc_refused",
        AnonLine::TokenRefused,
        "the token endpoint answered 401 \"invalid_client\"",
    );
    sso(&r).audit_throttled(
        "203.0.113.5",
        "oidc_refused",
        AnonLine::IdToken,
        "the id token was refused: the audience is not this client",
    );
    let refused = events(&r, "oidc_refused");
    assert_eq!(refused.len(), ceiling + 2, "{}", refused.len());
    assert!(
        refused.iter().any(|l| l.contains("401")),
        "the failure line is written"
    );
    assert!(
        refused.iter().any(|l| l.contains("audience")),
        "a failure line of the kind the address's noise line has is written"
    );
    // They were counted against the budget of failures, which has room for sixty of them.
    assert_eq!(
        r.b.counter_get(&super::anon_count_key(AnonGroup::Failed))
            .unwrap(),
        2
    );
    assert_eq!(
        r.b.counter_get(&super::anon_count_key(AnonGroup::Start))
            .unwrap(),
        100
    );
}

#[test]
fn the_disabled_flag_alone_ends_a_half_finished_sign_in() {
    // Every path that disables an account also changes its credential epoch today; the exchange
    // reads the flag itself so that a path that does not still ends the sign-in.
    let r = world();
    let code = sso(&r).begin(&identity(&r, ADA_OID), BINDER).unwrap();
    let mut patch = Fields::new();
    patch.insert("disabled".into(), J::Bool(true));
    r.b.update("auth_user", "ada", &patch).unwrap();
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    assert!(
        events(&r, "oidc_refused")
            .iter()
            .any(|d| d.contains("disabled")),
        "{:?}",
        events(&r, "oidc_refused")
    );
}

#[test]
fn the_one_time_code_lives_sixty_seconds_and_not_a_second_more() {
    // The lifetime is stated in D91 and in docs/DEPLOY.md: pinned here by its number, not by the
    // constant that sets it.
    let r = world();
    let id = identity(&r, ADA_OID);
    let early = sso(&r).begin(&id, BINDER).unwrap();
    let late = sso(&r).begin(&id, BINDER).unwrap();
    r.a.set_clock_for_test(T0 + 59);
    assert!(sso(&r).exchange(&early, BINDER).is_ok());
    r.a.set_clock_for_test(T0 + 60);
    assert!(matches!(
        sso(&r).exchange(&late, BINDER),
        Err(MfaError::Expired)
    ));
    assert_eq!(CODE_SECS, 60);
}

#[test]
fn an_account_with_its_own_second_factor_still_gets_asked_for_it() {
    let r = world();
    let (secret, _) = enrol(&r.a, "ada");
    // Microsoft says mfa, but ada is not SSO-only: her obop second factor stays.
    let code = sso(&r).begin(&identity(&r, ADA_OID), BINDER).unwrap();
    let (who, LoginOutcome::MfaRequired { mfa_token: t }) =
        sso(&r).exchange(&code, BINDER).unwrap()
    else {
        panic!("an obop second factor was expected")
    };
    assert_eq!(who, "ada", "the page is told who is signing in");
    assert!(r.a.resolve(&t).is_none(), "an mfa token is not a session");
    r.a.set_clock_for_test(T0 + 60);
    let (token, limited) = session_of(
        r.a.login_mfa(&t, Some(&code_at(&secret, T0 + 60)), None)
            .unwrap(),
    );
    assert!(!limited && r.a.resolve(&token).unwrap().id == "ada");
    // And without `mfa` in amr nothing changes.
    let id = identity_with(&r, ADA_OID, without_mfa);
    assert!(!id.mfa());
    let code = sso(&r).begin(&id, BINDER).unwrap();
    assert!(matches!(
        sso(&r).exchange(&code, BINDER).unwrap().1,
        LoginOutcome::MfaRequired { .. }
    ));
}

#[test]
fn an_sso_only_account_takes_microsofts_second_factor_as_its_own() {
    let r = world_with(enforcing());
    // An administrator who has no obop second factor: with the policy on, a password session
    // would be limited to enrolment.
    user_with(&r.a, "boss", &[ADMIN_GROUP]);
    r.a.operator_sso_bind("boss", BOB_OID).unwrap();
    let (_, limited) = session_of(r.a.login_step("boss", PW).unwrap());
    assert!(limited, "the policy limits a password session of an admin");
    signed_in_once(&r, BOB_OID);
    sso_only(&r, "boss", true).unwrap();
    // Microsoft reports a second factor: a whole session, no obop code.
    let code = sso(&r).begin(&identity(&r, BOB_OID), BINDER).unwrap();
    let (token, limited) = session_of(sso(&r).exchange(&code, BINDER).unwrap().1);
    assert!(!limited);
    let p = r.a.resolve(&token).unwrap();
    assert!(p.allows(ADMIN_GROUP) && !p.mfa_limited);
    // Microsoft does not report one: nothing stands for the second factor, so the session is
    // limited to enrolment, exactly as for a password.
    let code = sso(&r)
        .begin(&identity_with(&r, BOB_OID, without_mfa), BINDER)
        .unwrap();
    let (token, limited) = session_of(sso(&r).exchange(&code, BINDER).unwrap().1);
    assert!(limited);
    assert!(r.a.resolve(&token).unwrap().mfa_limited);
    let line = events(&r, "oidc_login");
    // The first one is the sign-in made before the account was Microsoft-only.
    assert_eq!(line.len(), 3);
    assert!(line[1].contains("reports a second factor") && line[2].contains("does not report"));
}

#[test]
fn an_sso_only_account_refuses_its_password_and_ends_its_sessions() {
    let r = world();
    signed_in_once(&r, ADA_OID);
    let (old, p) = session(&r.a, "ada");
    assert!(r.a.resolve(&old).is_some());
    let agent =
        r.a.issue_agent_token(&p, &["base.user".to_string()], "bot")
            .unwrap();
    let on = sso_only(&r, "ada", true).unwrap();
    assert_eq!(on["changed"], true);
    assert_eq!(on["break_glass"], json!(["root1", "root2", "root3"]));
    // Signed out at once; the agent token made in the session keeps working (D91 section 5: only
    // its 90-day lifetime ends it, N18).
    assert!(r.a.resolve(&old).is_none());
    assert!(r.a.resolve(&agent).is_some());
    // The password, right or wrong, gets the answer of a wrong password.
    let right = r.a.login_step("ada", PW).unwrap_err();
    let wrong = r.a.login_step("ada", "not the password").unwrap_err();
    let ghost = r.a.login_step("ghost", PW).unwrap_err();
    assert_eq!(right, wrong);
    assert_eq!(right, ghost);
    assert!(r.a.login("ada", PW).is_err());
    assert_eq!(events(&r, "login_refused").len(), 2);
    assert!(events(&r, "login_refused")[0].contains("Microsoft only"));
    // The repeat changes nothing; an SSO-only account is not unbound; turning it off gives the
    // password back.
    assert_eq!(sso_only(&r, "ada", true).unwrap()["changed"], false);
    assert!(invalid(sso(&r).unbind(&admin("root1"), "ada")).contains("turn that off"));
    let off = sso_only(&r, "ada", false).unwrap();
    assert_eq!(off["changed"], true);
    assert!(r.a.login_step("ada", PW).is_ok());
    // No password can be set for it while it is SSO-only.
    sso_only(&r, "ada", true).unwrap();
    assert!(matches!(
        r.a.reset_user_password(&admin("root1"), "ada", "a temporary password"),
        Err(MfaError::Invalid(m)) if m.contains("Microsoft only")
    ));
    assert!(r.a.login_step("ada", "a temporary password").is_err());
}

#[test]
fn an_sso_only_account_does_not_sign_in_with_a_passkey_alone() {
    let r = world();
    let (token, p) = session(&r.a, "ada");
    let mut key = SoftAuthenticator::es256();
    add(&r, &token, &p, &mut key, "Phone").unwrap();
    let opts = r.a.proof_options(&p, &ctx()).unwrap();
    r.a.proof(&p, &ctx(), &key.get(&opts, ORIGIN)).unwrap();
    r.a.set_passwordless(&p, true, &pw()).unwrap();
    let alone = |key: &mut SoftAuthenticator| {
        let opts = r.a.passkey_login_options(&ctx(), None).unwrap();
        r.a.passkey_login(&ctx(), None, &key.get(&opts, ORIGIN))
    };
    // Before: passwordless works.
    assert!(matches!(alone(&mut key), Ok(LoginOutcome::Session { .. })));
    signed_in_once(&r, ADA_OID);
    sso_only(&r, "ada", true).unwrap();
    match alone(&mut key) {
        Err(MfaError::Denied(m)) => assert!(m.contains("could not be used")),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(
        events(&r, "login_refused")
            .iter()
            .any(|d| d.contains("passkey alone"))
    );
    // Turned off, it works again.
    sso_only(&r, "ada", false).unwrap();
    assert!(matches!(alone(&mut key), Ok(LoginOutcome::Session { .. })));
}

#[test]
fn an_account_is_made_sso_only_only_with_a_binding_a_provider_and_break_glass_administrators() {
    // Two administrators, one with a second factor and one without.
    let r = rig();
    for n in ["root1", "root2"] {
        user_with(&r.a, n, &[ADMIN_GROUP]);
    }
    enrol(&r.a, "root1");
    user_with(&r.a, "ada", &["base.user"]);
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    // Not bound.
    assert!(invalid(sso_only(&r, "ada", true)).contains("not bound"));
    r.a.operator_sso_bind("ada", ADA_OID).unwrap();
    // Bound, but the person never signed in with the button: the object id is untried.
    assert!(invalid(sso_only(&r, "ada", true)).contains("never signed in"));
    signed_in_once(&r, ADA_OID);
    // One administrator with a second factor is not enough; the one without does not count.
    let m = invalid(sso_only(&r, "ada", true));
    assert!(m.contains(&format!("at least {BREAK_GLASS_MIN}")) && m.contains("there are 1 now"));
    assert!(m.contains("root1") && !m.contains("root2"));
    // A disabled administrator does not count, whatever second factor it holds.
    user_with(&r.a, "root3", &[ADMIN_GROUP]);
    enrol(&r.a, "root3");
    r.a.operator_set_disabled("root3", true).unwrap();
    assert!(invalid(sso_only(&r, "ada", true)).contains("there are 1 now"));
    r.a.operator_set_disabled("root3", false).unwrap();
    // An administrator with a passkey and no app counts.
    let (token, p) = session(&r.a, "root2");
    let mut key = SoftAuthenticator::es256();
    add(&r, &token, &p, &mut key, "Key").unwrap();
    assert_eq!(sso_only(&r, "ada", true).unwrap()["changed"], true);
    let status = sso(&r).bindings(&admin("root1")).unwrap();
    assert_eq!(status["break_glass"], json!(["root1", "root2", "root3"]));
    assert_eq!(status["break_glass_enough"], true);
    // An administrator who is SSO-only does not count as one that signs in locally: after root1
    // only root2 and root3 remain, which is enough; after root2 only root3 would.
    r.a.operator_sso_bind("root1", BOB_OID).unwrap();
    signed_in_once(&r, BOB_OID);
    assert_eq!(sso_only(&r, "root1", true).unwrap()["changed"], true);
    r.a.operator_sso_bind("root2", ROOT2_OID).unwrap();
    signed_in_once(&r, ROOT2_OID);
    let m = invalid(sso_only(&r, "root2", true));
    assert!(m.contains("there are 1 now") && m.contains("root3"), "{m}");
    // Provider off: nothing can be made SSO-only.
    r.a.operator_sso_configure(TENANT, CLIENT, None, Some(false))
        .unwrap();
    user_with(&r.a, "bob", &["base.user"]);
    assert!(invalid(sso_only(&r, "bob", true)).contains("not enabled"));
    // The status shows who is bound and who signs in with Microsoft only.
    let status = sso(&r).bindings(&admin("root1")).unwrap();
    let row = |n: &str| {
        status["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == n)
            .cloned()
            .unwrap()
    };
    assert_eq!(row("ada")["sso_only"], true);
    assert_eq!(row("ada")["oid"], ADA_OID);
    assert_eq!(row("bob")["bound"], false);
    assert_eq!(status["break_glass"], json!(["root2", "root3"]));
    assert_eq!(status["break_glass_enough"], true);
}

#[test]
fn a_disabled_account_is_not_made_sso_only() {
    let r = world();
    r.a.operator_set_disabled("ada", true).unwrap();
    assert!(invalid(sso_only(&r, "ada", true)).contains("disabled"));
    invalid(sso_only(&r, "ghost", true));
}

#[test]
fn clearing_the_provider_keeps_the_bindings_and_says_who_depends_on_it() {
    let r = world();
    signed_in_once(&r, ADA_OID);
    sso_only(&r, "ada", true).unwrap();
    let id = identity(&r, ADA_OID);
    sso(&r).clear(&admin("root1")).unwrap();
    assert!(!sso(&r).offered() && sso(&r).provider().unwrap().is_none());
    assert!(sso(&r).leg().unwrap().is_none());
    assert!(matches!(
        sso(&r).begin(&id, BINDER),
        Err(SsoError::Refused(_))
    ));
    let line = events(&r, "oidc_provider_cleared");
    assert_eq!(line.len(), 1);
    assert!(line[0].contains("1 SSO-only"), "{}", line[0]);
    // The binding stays for the day the provider is configured again.
    let status = sso(&r).bindings(&admin("root1")).unwrap();
    assert!(status["provider"].is_null());
    assert!(
        status["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["name"] == "ada" && a["bound"] == true)
    );
    assert!(invalid(sso(&r).clear(&admin("root1"))).contains("no provider"));
}

#[test]
fn the_provider_port_checks_the_token_against_this_instance() {
    let r = world();
    let s = StandIn::new();
    let now = r.a.now();
    let good = StandIn::claims(AUTHORITY, TENANT, CLIENT, NONCE, ADA_OID, now);
    let jwks = s.jwks();
    let verify = |c: &J, nonce: &str| sso(&r).verify(&s.token(c), jwks.as_bytes(), nonce);
    assert!(verify(&good, NONCE).is_ok());
    assert!(matches!(
        verify(&good, "another nonce"),
        Err(SsoError::Refused(_))
    ));
    let mut c = good.clone();
    c["aud"] = J::from("11111111-0000-0000-0000-000000000000");
    assert!(matches!(verify(&c, NONCE), Err(SsoError::Refused(_))));
    let mut c = good.clone();
    c["tid"] = J::from(OTHER_TENANT);
    c["iss"] = J::from(format!("{AUTHORITY}/{OTHER_TENANT}/v2.0"));
    assert!(matches!(verify(&c, NONCE), Err(SsoError::Refused(_))));
    // A key the cached set does not hold asks for the set to be fetched again.
    let unknown = s.sign(&json!({"alg": "RS256", "kid": "rotated"}), &good);
    assert_eq!(
        sso(&r).verify(&unknown, jwks.as_bytes(), NONCE),
        Err(SsoError::UnknownKey)
    );
    // A key set that is not one is the provider's trouble, not a refusal of the person.
    assert!(matches!(
        sso(&r).verify(&s.token(&good), b"<html>", NONCE),
        Err(SsoError::Unavailable(_))
    ));
    // The discovery document of the pinned tenant, and nobody else's.
    let ok = sso(&r)
        .endpoints(s.discovery(AUTHORITY, TENANT).as_bytes())
        .unwrap();
    assert!(ok.token.starts_with(&format!("{AUTHORITY}/{TENANT}/")));
    assert!(matches!(
        sso(&r).endpoints(s.discovery(AUTHORITY, OTHER_TENANT).as_bytes()),
        Err(SsoError::Refused(_))
    ));
}

/// D91 Decision 1: the variable has no effect without `OBOP_CONNECTORS_ALLOW_LOOPBACK`. It must
/// not change the issuer of a binding (and so the identity of a person) on an instance that is not
/// a test instance.
#[test]
fn the_test_authority_is_ignored_without_the_loopback_flag() {
    use super::authority_from;
    let lo = "http://127.0.0.1:4455";
    // The variable alone, and the flag in any spelling the outbound client does not read.
    assert_eq!(authority_from(Some(lo), None), None);
    for flag in ["", "0", "yes", "TRUE", "on", " 1"] {
        assert_eq!(authority_from(Some(lo), Some(flag)), None, "flag {flag:?}");
    }
    // The two spellings of `obop_connectors::runtime::Config::from_env`.
    for flag in ["1", "true"] {
        assert_eq!(authority_from(Some(lo), Some(flag)).as_deref(), Some(lo));
    }
    // An instance that started with the variable alone trusts Microsoft's own authority, and a
    // binding made under it holds the real issuer; with the flag too, the stand-in's.
    let issuer_of_a_binding = |authority: Option<String>, user: &str, oid: &str| {
        let r = world();
        *r.a.oidc_authority.write().unwrap() = authority;
        user_with(&r.a, user, &["base.user"]);
        r.a.operator_sso_bind(user, oid).unwrap();
        let rows: Vec<String> =
            r.b.list(LINK_TABLE)
                .unwrap()
                .into_iter()
                .filter(|(_, f)| f["user"] == user)
                .map(|(_, f)| f["issuer"].as_str().unwrap().to_string())
                .collect();
        assert_eq!(rows.len(), 1);
        rows[0].clone()
    };
    assert_eq!(
        issuer_of_a_binding(authority_from(Some(lo), None), "eve", BOB_OID),
        format!("{AUTHORITY}/{TENANT}/v2.0")
    );
    assert_eq!(
        issuer_of_a_binding(authority_from(Some(lo), Some("1")), "eve", BOB_OID),
        format!("{lo}/{TENANT}/v2.0")
    );
}

/// The wiring of that rule: `Auth::with_config` reads the process environment through
/// `authority_from_vars`. The test passes the environment in, so that it sees which two settings
/// are read, that the flag is taken from `OBOP_CONNECTORS_ALLOW_LOOPBACK` (and not assumed) and
/// that the variable alone, whatever the other setting says, changes nothing. The same read of the
/// real environment of a real process is in `crates/obop/tests/sso_cli.rs`.
#[test]
fn the_test_authority_is_read_from_the_two_settings_it_names_and_the_flag_from_its_own() {
    use super::authority_from_vars;
    use std::cell::RefCell;
    const VAR: &str = "OBOP_OIDC_TEST_AUTHORITY";
    const FLAG: &str = "OBOP_CONNECTORS_ALLOW_LOOPBACK";
    let lo = "http://127.0.0.1:4455";
    let read = |pairs: &[(&str, &str)]| -> (Option<String>, Vec<String>) {
        let asked = RefCell::new(Vec::new());
        let got = authority_from_vars(|name| {
            asked.borrow_mut().push(name.to_string());
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        });
        let mut asked = asked.into_inner();
        asked.sort();
        (got, asked)
    };
    // Both set: honoured, and exactly these two names are read.
    let (got, asked) = read(&[(VAR, lo), (FLAG, "1")]);
    assert_eq!(got.as_deref(), Some(lo));
    assert_eq!(asked, [FLAG, VAR]);
    assert_eq!(read(&[(VAR, lo), (FLAG, "true")]).0.as_deref(), Some(lo));
    // The variable alone is ignored; so is the flag alone; and a flag in a spelling that the
    // outbound client does not read.
    assert_eq!(read(&[(VAR, lo)]).0, None);
    assert_eq!(read(&[(FLAG, "1")]).0, None);
    assert_eq!(read(&[]).0, None);
    for flag in ["yes", "0", "", "TRUE", "on", " 1", "false"] {
        assert_eq!(read(&[(VAR, lo), (FLAG, flag)]).0, None, "flag {flag:?}");
    }
    // The flag is judged by the function the outbound client uses.
    for flag in ["1", "true", "yes", "0", "", "TRUE"] {
        assert_eq!(
            read(&[(VAR, lo), (FLAG, flag)]).0.is_some(),
            obop_types::loopback_allowed(Some(flag)),
            "flag {flag:?}"
        );
    }
    // Other settings do not stand in for either of them.
    assert_eq!(
        read(&[("OBOP_OIDC_TEST_AUTHORITY_2", lo), (FLAG, "1")]).0,
        None
    );
    assert_eq!(read(&[(VAR, lo), ("OBOP_ALLOW_LOOPBACK", "1")]).0, None);
}

#[test]
fn the_stand_in_authority_is_loopback_over_http_or_nothing() {
    use super::authority_from;
    let on = Some("1");
    assert_eq!(authority_from(None, on), None);
    assert_eq!(authority_from(Some(""), on), None);
    assert_eq!(authority_from(Some(AUTHORITY), on), None);
    assert_eq!(
        authority_from(Some(" http://127.0.0.1:4455/ "), on).as_deref(),
        Some("http://127.0.0.1:4455")
    );
    for bad in [
        "https://login.microsoftonline.com.evil.test",
        "http://evil.test:80",
        "http://localhost:4455",
        "https://127.0.0.1:4455",
        "http://127.0.0.1:4455/tenant",
    ] {
        assert_eq!(authority_from(Some(bad), on), None, "{bad}");
    }
    // The authority a test sets is the one the tokens are checked under.
    let r = world();
    r.a.set_oidc_authority_for_test("http://127.0.0.1:4455");
    assert_eq!(r.a.oidc_authority(), "http://127.0.0.1:4455");
    let s = StandIn::new();
    let c = StandIn::claims(
        "http://127.0.0.1:4455",
        TENANT,
        CLIENT,
        NONCE,
        ADA_OID,
        r.a.now(),
    );
    assert!(
        sso(&r)
            .verify(&s.token(&c), s.jwks().as_bytes(), NONCE)
            .is_ok()
    );
    // A token of the real authority is then not this instance's.
    let c = StandIn::claims(AUTHORITY, TENANT, CLIENT, NONCE, ADA_OID, r.a.now());
    assert!(
        sso(&r)
            .verify(&s.token(&c), s.jwks().as_bytes(), NONCE)
            .is_err()
    );
}

#[test]
fn only_the_sign_in_kinds_can_be_written_to_the_log_through_the_port() {
    let r = world();
    let binds = events(&r, "oidc_bind").len(); // the one of the setup
    sso(&r).audit("ada", "oidc_start", "begun");
    sso(&r).audit(
        "ada",
        "oidc_cancelled",
        "the person said no at the provider",
    );
    sso(&r).audit("ada", "login_ok", "pretending to be a password sign-in");
    sso(&r).audit("ada", "oidc_bind", "pretending to be an administrator");
    assert_eq!(events(&r, "oidc_start").len(), 1);
    assert_eq!(events(&r, "oidc_cancelled").len(), 1);
    assert!(events(&r, "login_ok").is_empty());
    assert_eq!(events(&r, "oidc_bind").len(), binds);
    assert_eq!(events(&r, "oidc_error").len(), 2);
}

#[test]
fn the_password_sign_in_of_an_ordinary_account_is_unchanged() {
    // A guard for the change to the password step: an account with a second factor still gets
    // the two-step sign-in, and one without still gets a session.
    let r = world();
    let (secret, _) = enrol(&r.a, "bob");
    let t = mfa_token(&r.a, "bob");
    r.a.set_clock_for_test(T0 + 60);
    let (token, limited) = session_of(
        r.a.login_mfa(&t, Some(&code_at(&secret, T0 + 60)), None)
            .unwrap(),
    );
    assert!(!limited && r.a.resolve(&token).is_some());
    let (token, limited) = session_of(r.a.login_step("ada", PW).unwrap());
    assert!(!limited && r.a.resolve(&token).is_some());
}

#[test]
fn the_client_secret_survives_a_key_rotation() {
    // The secret is listed in the rotation inventory under the purpose it is sealed with, and
    // `secrets rotate` re-seals it so that the new key alone opens it.
    use obop_keys::reseal::{FIELDS, Options, Purpose, run};
    assert!(FIELDS.iter().any(|f| f.model == PROVIDER_TABLE
        && f.field == "client_secret"
        && matches!(f.purpose, Purpose::Fixed(p) if p == super::SECRET_PURPOSE)));
    let old = "old-master-key-for-the-test-only!!";
    let new = "new-master-key-for-the-test-only!!";
    let r = rig_with(AuthConfig {
        keys: obop_keys::KeyRing::from_secrets(old, &[]).unwrap(),
        ..AuthConfig::insecure_dev()
    });
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    let ring = obop_keys::KeyRing::from_secrets(new, &[old]).unwrap();
    let report = run(&r.b, &ring, Options::default(), &mut |_| {}).unwrap();
    assert!(report.to_reseal >= 1, "{report:?}");
    // Only the new key is left.
    let only_new = obop_keys::KeyRing::from_secrets(new, &[]).unwrap();
    let a = crate::Auth::with_test_config(
        r.b.clone(),
        AuthConfig {
            keys: only_new,
            ..AuthConfig::insecure_dev()
        },
    );
    assert_eq!(
        a.sso().unwrap().leg().unwrap().unwrap().client_secret,
        SECRET
    );
}

// ---- the break-glass rule on every way of taking a local sign-in away (D91 Decision 6) --------

/// root1, root2 and root3 (administrators with an authenticator app), `ada` bound, signed in once
/// and Microsoft-only, and root3 disabled: exactly [`BREAK_GLASS_MIN`] local administrators are
/// left, root1 and root2. Returns the rig and the secret of root2's app.
fn depending_world() -> (Rig, Vec<u8>) {
    let r = rig();
    let mut secret2 = Vec::new();
    for n in ["root1", "root2", "root3"] {
        user_with(&r.a, n, &[ADMIN_GROUP]);
        let (secret, _) = enrol(&r.a, n);
        if n == "root2" {
            secret2 = secret;
        }
    }
    user_with(&r.a, "ada", &["base.user"]);
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    r.a.operator_sso_bind("ada", ADA_OID).unwrap();
    signed_in_once(&r, ADA_OID);
    sso_only(&r, "ada", true).unwrap();
    // Three local administrators, one may go.
    r.a.set_user_disabled(&admin("root1"), "root3", true)
        .unwrap();
    assert_eq!(
        sso(&r).bindings(&admin("root1")).unwrap()["break_glass"],
        json!(["root1", "root2"])
    );
    (r, secret2)
}

fn shortfall<T: std::fmt::Debug>(r: Result<T, MfaError>) -> String {
    match r {
        Err(MfaError::Invalid(m)) => {
            assert!(
                m.contains("sign in with Microsoft only") && m.contains("fewer than 2"),
                "{m}"
            );
            m
        }
        other => panic!("expected the break-glass refusal, got {other:?}"),
    }
}

fn known() -> Vec<String> {
    vec!["base.user".into(), ADMIN_GROUP.into(), "sales.user".into()]
}

#[test]
fn an_administrator_is_not_disabled_offboarded_or_demoted_below_two_local_ones() {
    let (r, _) = depending_world();
    let root = admin("root1");
    shortfall(r.a.set_user_disabled(&root, "root2", true));
    shortfall(r.a.offboard_user(&root, "root2", "left"));
    shortfall(r.a.set_user_groups(&root, "root2", &["base.user".to_string()], &known()));
    // Nothing was done by any of them.
    let u = r.b.get("auth_user", "root2").unwrap().unwrap();
    assert_ne!(u.get("disabled"), Some(&json!(true)));
    assert!(
        u["groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g == ADMIN_GROUP)
    );
    // Changes that take no local sign-in away pass: another group for the same administrator,
    // and an account that is not a break-glass administrator.
    let with_sales = vec![
        "base.user".to_string(),
        ADMIN_GROUP.to_string(),
        "sales.user".to_string(),
    ];
    r.a.set_user_groups(&root, "root2", &with_sales, &known())
        .unwrap();
    user_with(&r.a, "carol", &["base.user"]);
    r.a.set_user_disabled(&root, "carol", true).unwrap();
    r.a.offboard_user(&root, "carol", "left").unwrap();
    // A third local administrator makes room for one of them again.
    user_with(&r.a, "root4", &[ADMIN_GROUP]);
    enrol(&r.a, "root4");
    r.a.set_user_disabled(&root, "root2", true).unwrap();
}

#[test]
fn the_last_administrator_rule_does_not_count_microsoft_only_administrators() {
    let r = rig();
    user_with(&r.a, "solo", &[ADMIN_GROUP]);
    user_with(&r.a, "boss", &[ADMIN_GROUP]);
    // `boss` signs in with Microsoft only (the state, as the flag leaves it).
    let mut f = Fields::new();
    f.insert("sso_only".into(), json!(true));
    r.b.update("auth_user", "boss", &f).unwrap();
    let boss = admin("boss");
    for refusal in [
        r.a.set_user_disabled(&boss, "solo", true),
        r.a.offboard_user(&boss, "solo", "left").map(|_| ()),
        r.a.set_user_groups(&boss, "solo", &["base.user".to_string()], &known())
            .map(|_| ()),
    ] {
        match refusal {
            Err(MfaError::Invalid(m)) => {
                assert!(m.contains("last enabled administrator"), "{m}");
                // The way out is named, because the list of administrators shows others.
                assert!(
                    m.contains("not counted") && m.contains("obop admin sso only NAME off"),
                    "{m}"
                );
            }
            other => panic!("expected the last-administrator refusal, got {other:?}"),
        }
    }
    // A second local administrator and it is allowed.
    user_with(&r.a, "root2", &[ADMIN_GROUP]);
    r.a.set_user_disabled(&boss, "solo", true).unwrap();
}

#[test]
fn turning_the_authenticator_app_off_or_an_administrators_reset_keeps_two_local_ones() {
    let (r, secret2) = depending_world();
    // root2 turns the app off for itself: it is the only second factor it has.
    r.a.set_clock_for_test(T0 + 60);
    let t = mfa_token(&r.a, "root2");
    let (token, _) = session_of(
        r.a.login_mfa(&t, Some(&code_at(&secret2, T0 + 60)), None)
            .unwrap(),
    );
    let p = r.a.resolve(&token).unwrap();
    r.a.set_clock_for_test(T0 + 120);
    shortfall(r.a.disable(&p, PW, Some(&code_at(&secret2, T0 + 120)), None));
    // Another administrator resets it for them.
    shortfall(r.a.admin_reset(&admin("root1"), "root2"));
    // root2 still has the app and still counts.
    assert_eq!(
        sso(&r).bindings(&admin("root1")).unwrap()["break_glass"],
        json!(["root1", "root2"])
    );
    // With a third local administrator the same request goes through.
    user_with(&r.a, "root4", &[ADMIN_GROUP]);
    enrol(&r.a, "root4");
    r.a.admin_reset(&admin("root1"), "root2").unwrap();
}

#[test]
fn removing_the_last_passkey_of_a_local_administrator_keeps_two_local_ones() {
    let r = rig();
    for n in ["root1", "root3"] {
        user_with(&r.a, n, &[ADMIN_GROUP]);
        enrol(&r.a, n);
    }
    // An administrator whose only second factor is a passkey.
    user_with(&r.a, "keys", &[ADMIN_GROUP]);
    let (token, p) = session(&r.a, "keys");
    let mut key = SoftAuthenticator::es256();
    add(&r, &token, &p, &mut key, "Key").unwrap();
    let id = r.a.list(&p, &ctx()).unwrap()["passkeys"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    user_with(&r.a, "ada", &["base.user"]);
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    r.a.operator_sso_bind("ada", ADA_OID).unwrap();
    signed_in_once(&r, ADA_OID);
    sso_only(&r, "ada", true).unwrap();
    r.a.set_user_disabled(&admin("root1"), "root3", true)
        .unwrap();
    let prove = |key: &mut SoftAuthenticator| {
        let opts = r.a.proof_options(&p, &ctx()).unwrap();
        r.a.proof(&p, &ctx(), &key.get(&opts, ORIGIN)).unwrap();
    };
    prove(&mut key);
    shortfall(r.a.remove(&p, &token, &id, &pw()));
    assert_eq!(
        r.a.list(&p, &ctx()).unwrap()["passkeys"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // With Microsoft no longer needed by anyone, it is allowed.
    sso_only(&r, "ada", false).unwrap();
    prove(&mut key);
    r.a.remove(&p, &token, &id, &pw()).unwrap();
}

/// The rule refuses only a change that leaves an administrator with no second factor (N20 b): with
/// exactly two break-glass administrators, one that holds an authenticator app and a passkey may
/// remove the passkey, and then, with a passkey again, turn the app off; the last factor is not
/// removed.
#[test]
fn a_break_glass_administrator_with_two_second_factors_may_drop_one_of_them() {
    let (r, secret2) = depending_world();
    r.a.set_clock_for_test(T0 + 60);
    let t = mfa_token(&r.a, "root2");
    let (token, _) = session_of(
        r.a.login_mfa(&t, Some(&code_at(&secret2, T0 + 60)), None)
            .unwrap(),
    );
    let p = r.a.resolve(&token).unwrap();
    let prove = |key: &mut SoftAuthenticator| {
        let opts = r.a.proof_options(&p, &ctx()).unwrap();
        r.a.proof(&p, &ctx(), &key.get(&opts, ORIGIN)).unwrap();
    };
    let first_id = |r: &Rig| {
        r.a.list(&p, &ctx()).unwrap()["passkeys"][0]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // Adding a passkey asks for the password and a code of the app again.
    let add_at = |key: &mut SoftAuthenticator, name: &str, at: u64| {
        r.a.set_clock_for_test(at);
        let code = code_at(&secret2, at);
        let again = obop_commands::Reauth {
            password: PW,
            code: Some(&code),
            ..Default::default()
        };
        let opts = r.a.register_options(&p, &ctx(), &again).unwrap();
        let cred = key.create(&opts, ORIGIN);
        r.a.register_finish(&p, &token, &ctx(), name, &cred)
            .unwrap();
    };
    // The app and a passkey: the passkey goes, the app is left.
    let mut key = SoftAuthenticator::es256();
    add_at(&mut key, "Key", T0 + 90);
    prove(&mut key);
    r.a.remove(&p, &token, &first_id(&r), &pw()).unwrap();
    assert_eq!(
        sso(&r).bindings(&admin("root1")).unwrap()["break_glass"],
        json!(["root1", "root2"])
    );
    // A passkey again and the app goes, the passkey is left.
    let mut key = SoftAuthenticator::es256();
    add_at(&mut key, "Key 2", T0 + 150);
    r.a.set_clock_for_test(T0 + 210);
    r.a.disable(&p, PW, Some(&code_at(&secret2, T0 + 210)), None)
        .unwrap();
    assert_eq!(
        sso(&r).bindings(&admin("root1")).unwrap()["break_glass"],
        json!(["root1", "root2"]),
        "the passkey keeps root2 a break-glass administrator"
    );
    // The last one stays.
    prove(&mut key);
    shortfall(r.a.remove(&p, &token, &first_id(&r), &pw()));
}

#[test]
fn the_operator_is_warned_not_stopped_and_the_line_says_what_was_left() {
    let (r, _) = depending_world();
    r.a.operator_reset_mfa("root2").unwrap();
    let reset = events(&r, "reset");
    assert!(
        reset
            .iter()
            .any(|d| d.contains("WARNING") && d.contains("fewer than 2")),
        "{reset:?}"
    );
    r.a.operator_set_disabled("root1", true).unwrap();
    assert!(
        events(&r, "user_disable")
            .iter()
            .any(|d| d.contains("WARNING"))
    );
    // The operator's groups command and offboarding warn the same way.
    user_with(&r.a, "root5", &[ADMIN_GROUP]);
    enrol(&r.a, "root5");
    user_with(&r.a, "root6", &[ADMIN_GROUP]);
    enrol(&r.a, "root6");
    r.a.operator_set_groups("root5", &["base.user".to_string()], &known())
        .unwrap();
    assert!(
        events(&r, "user_groups")
            .iter()
            .any(|d| d.contains("WARNING")),
        "{:?}",
        events(&r, "user_groups")
    );
    r.a.operator_offboard("root6", "left").unwrap();
    assert!(
        events(&r, "user_offboard")
            .iter()
            .any(|d| d.contains("WARNING"))
    );
}

#[test]
fn a_replaced_server_key_leaves_an_authenticator_app_that_does_not_count() {
    // The flag is on, the secret is sealed under a key this server no longer holds: that
    // administrator cannot sign in with the app and is not a break-glass administrator.
    let (r, _) = depending_world();
    let mut f = Fields::new();
    f.insert("totp_secret".into(), json!("not-a-sealed-secret"));
    r.b.update("auth_user", "root2", &f).unwrap();
    assert_eq!(
        sso(&r).bindings(&admin("root1")).unwrap()["break_glass"],
        json!(["root1"]),
        "an app whose secret cannot be opened is no way in"
    );
    assert_eq!(
        sso(&r).bindings(&admin("root1")).unwrap()["break_glass_enough"],
        false
    );
}

#[test]
fn an_account_made_microsoft_only_needs_a_sign_in_on_its_binding_and_the_current_tenant() {
    let r = world();
    // Bound but never used.
    assert!(invalid(sso_only(&r, "ada", true)).contains("never signed in"));
    // A sign-in of someone else's binding does not count.
    r.a.operator_sso_bind("bob", BOB_OID).unwrap();
    signed_in_once(&r, BOB_OID);
    assert!(invalid(sso_only(&r, "ada", true)).contains("never signed in"));
    signed_in_once(&r, ADA_OID);
    sso_only(&r, "ada", true).unwrap();
    let status = sso(&r).bindings(&admin("root1")).unwrap();
    let row = status["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "ada")
        .cloned()
        .unwrap();
    assert!(row["last_login_at"].is_string() && row["binding_current"] == true);
    // Turning it off hands the password back, but the old one is not: it must be changed.
    sso_only(&r, "ada", false).unwrap();
    let u = r.b.get("auth_user", "ada").unwrap().unwrap();
    assert_eq!(u["must_change_password"], true);
}

#[test]
fn the_tenant_pin_holds_after_the_provider_was_cleared() {
    let r = world();
    let root = admin("root1");
    signed_in_once(&r, ADA_OID);
    sso(&r).clear(&root).unwrap();
    // No provider record, a binding of the old tenant: another tenant is refused all the same.
    assert!(
        invalid(sso(&r).configure(&root, OTHER_TENANT, CLIENT, Some(SECRET), Some(true)))
            .contains("unbind")
    );
    // The same tenant again is fine, and the binding still works.
    sso(&r)
        .configure(&root, TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    sso_only(&r, "ada", true).unwrap();
    // Unbound, the tenant can change.
    sso_only(&r, "ada", false).unwrap();
    sso(&r).unbind(&root, "ada").unwrap();
    sso(&r).clear(&root).unwrap();
    sso(&r)
        .configure(&root, OTHER_TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
}

#[test]
fn a_binding_of_another_tenant_than_the_providers_is_not_made_microsoft_only() {
    let r = world();
    signed_in_once(&r, ADA_OID);
    // The binding is rewritten as if it was made under another tenant (a provider that was
    // changed behind the administrators' back): it can never match a sign-in.
    let id = link_key(&format!("{AUTHORITY}/{TENANT}/v2.0"), TENANT, ADA_OID);
    let mut f = Fields::new();
    f.insert("tid".into(), json!(OTHER_TENANT));
    r.b.update(LINK_TABLE, &id, &f).unwrap();
    assert!(invalid(sso_only(&r, "ada", true)).contains("not to the tenant"));
    let status = sso(&r).bindings(&admin("root1")).unwrap();
    let row = status["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "ada")
        .cloned()
        .unwrap();
    assert_eq!(row["binding_current"], false);
}

/// What an unbind ends and what it leaves, as the line of the log says it: the sessions, and with
/// them the phone apps (a device is a sign-in like a session); not the agent tokens the account
/// made, and not an application connected through the OAuth sign-in for MCP clients.
#[test]
fn an_unbind_ends_the_sessions_and_the_phone_apps_but_not_agent_tokens_or_mcp_apps() {
    ends_sessions_and_phones_only("oidc_unbind", |r| {
        sso(r).unbind(&admin("root1"), "ada").unwrap();
    });
}

/// Making the account Microsoft-only runs the same ending as an unbind (`revoke_user_sessions`),
/// and leaves the same things working (N20 g; D91 section 5, unchanged by the owner's answer of
/// 2026-11-18).
#[test]
fn microsoft_only_ends_the_sessions_and_the_phone_apps_but_not_agent_tokens_or_mcp_apps() {
    ends_sessions_and_phones_only("oidc_sso_only", |r| {
        sso_only(r, "ada", true).unwrap();
    });
}

/// `change` ends the sessions and the phone app of `ada` (signed in once with Microsoft) and leaves
/// her agent token and her MCP application working, as the line of kind `kind` says.
fn ends_sessions_and_phones_only(kind: &str, change: impl Fn(&Rig)) {
    use obop_commands::OAuthTokens;
    let r = world();
    signed_in_once(&r, ADA_OID);
    let (session_token, p) = session(&r.a, "ada");
    let scopes = vec!["base.user".to_string()];
    let agent = r.a.issue_agent_token(&p, &scopes, "bot").unwrap();
    // Two connected applications of the account: a grant that no device record belongs to (an MCP
    // client), and one that a device record names (a phone app).
    let connect = |grant: &str| -> String {
        let mut g = Fields::new();
        g.insert("owner".into(), J::from("ada"));
        g.insert("client_id".into(), J::from("c1"));
        g.insert("revoked".into(), J::Bool(false));
        g.insert("expires_at".into(), J::from(T0 + 86_400));
        r.b.insert("oauth_grant", grant, &g).unwrap();
        let mut rf = Fields::new();
        rf.insert("grant".into(), J::from(grant));
        r.b.insert("oauth_refresh", &format!("refresh-{grant}"), &rf)
            .unwrap();
        let (token, _) =
            r.a.issue_oauth_access("ada", &scopes, "app", 3600, "https://x.test/mcp", grant)
                .unwrap();
        let mut patch = Fields::new();
        patch.insert("access_id".into(), J::from(token_hash(&token)));
        r.b.update("oauth_grant", grant, &patch).unwrap();
        token
    };
    let mcp = connect("grant-mcp");
    let phone = connect("grant-phone");
    let mut d = Fields::new();
    for (k, v) in [
        ("user", "ada"),
        ("state", "active"),
        ("grant", "grant-phone"),
        ("registered_at", "2026-10-31T10:00:00.000000Z"),
        ("name", "Ada's phone"),
        ("platform", "ios"),
        ("client_name", "obop"),
    ] {
        d.insert(k.into(), J::from(v));
    }
    r.b.insert("device", "dev-1", &d).unwrap();

    change(&r);

    let revoked = |table: &str, id: &str| r.b.get(table, id).unwrap().unwrap()["revoked"] == true;
    // Ended: the session, and the phone (its device, grant, access token and refresh token).
    assert!(r.a.resolve(&session_token).is_none());
    assert_eq!(
        r.b.get("device", "dev-1").unwrap().unwrap()["state"],
        "revoked"
    );
    assert!(revoked("oauth_grant", "grant-phone"));
    assert!(revoked("auth_token", &token_hash(&phone)));
    assert!(
        r.b.get("oauth_refresh", "refresh-grant-phone")
            .unwrap()
            .is_none()
    );
    // Not ended (D91 section 5): the agent token and the MCP application, which the line of the
    // log says.
    assert!(r.a.resolve(&agent).is_some(), "the agent token works");
    assert!(!revoked("oauth_grant", "grant-mcp"));
    assert!(!revoked("auth_token", &token_hash(&mcp)));
    assert!(
        r.b.get("oauth_refresh", "refresh-grant-mcp")
            .unwrap()
            .is_some()
    );
    let line = events(&r, kind).pop().unwrap();
    assert!(
        line.contains("the phone apps of the account with them")
            && line.contains("agent tokens")
            && line.contains("for MCP clients")
            && line.contains("keep working"),
        "{line}"
    );
}

/// N18 (ratified with D91 by OR-38): an agent token of an account bound to a Microsoft identity
/// ends after 90 days; one of an account that is not bound does not end by itself.
#[test]
fn an_agent_token_of_a_microsoft_bound_account_ends_after_ninety_days() {
    let r = world();
    let scopes = vec!["base.user".to_string()];
    let expiry = |token: &str| {
        r.b.get("auth_token", &token_hash(token)).unwrap().unwrap()["expires_at"].clone()
    };
    crate::mfa_tests::user_with(&r.a, "eve", &["base.user"]);
    let (_, p) = session(&r.a, "eve");
    let unbound = r.a.issue_agent_token(&p, &scopes, "bot").unwrap();
    assert_eq!(expiry(&unbound), J::Null, "not bound: no end");
    signed_in_once(&r, ADA_OID);
    let (_, p) = session(&r.a, "ada");
    let bound = r.a.issue_agent_token(&p, &scopes, "bot").unwrap();
    assert_eq!(
        expiry(&bound),
        json!(r.a.now() + super::MICROSOFT_AGENT_TOKEN_SECS)
    );
    assert_eq!(super::MICROSOFT_AGENT_TOKEN_SECS, 90 * 86_400);
    // The list the Agent tokens screen shows names the end (N18), and none for the unbound one.
    {
        use obop_commands::Authenticator;
        let listed = r.a.agent_tokens_of(&p).unwrap();
        assert_eq!(
            listed[0].expires_at,
            Some(r.a.now() + super::MICROSOFT_AGENT_TOKEN_SECS)
        );
        let (_, eve) = session(&r.a, "eve");
        assert_eq!(r.a.agent_tokens_of(&eve).unwrap()[0].expires_at, None);
    }
    assert!(
        events(&r, "agent_token_issued")
            .last()
            .unwrap()
            .contains("ends in 90 days")
    );
    assert!(r.a.resolve(&bound).is_some());
    r.a.set_clock_for_test(r.a.now() + super::MICROSOFT_AGENT_TOKEN_SECS + 1);
    assert!(r.a.resolve(&bound).is_none(), "ended after 90 days");
}

/// N18 for the tokens made before the binding: binding an account ends its agent tokens within 90
/// days, and the pass at the start of a server does the same for an account bound by a build that
/// did not, once.
#[test]
fn agent_tokens_made_before_a_microsoft_binding_end_within_ninety_days() {
    let r = world();
    let scopes = vec!["base.user".to_string()];
    let expiry = |token: &str| {
        r.b.get("auth_token", &token_hash(token)).unwrap().unwrap()["expires_at"].clone()
    };
    let (_, bob) = session(&r.a, "bob");
    let old = r.a.issue_agent_token(&bob, &scopes, "old").unwrap();
    let gone = r.a.issue_agent_token(&bob, &scopes, "gone").unwrap();
    assert!(r.a.revoke(&gone));
    assert_eq!(expiry(&old), J::Null, "not bound yet: no end");
    r.a.set_clock_for_test(r.a.now() + 3_600);
    r.a.operator_sso_bind("bob", BOB_OID).unwrap();
    let end = r.a.now() + super::MICROSOFT_AGENT_TOKEN_SECS;
    assert_eq!(expiry(&old), json!(end), "bound: it ends in 90 days");
    assert_eq!(expiry(&gone), J::Null, "a revoked token is left as it is");
    assert!(
        events(&r, "oidc_bind")
            .last()
            .unwrap()
            .contains("1 agent token(s) now end in 90 days"),
        "{:?}",
        events(&r, "oidc_bind")
    );
    // A token of a bound account that an older build made without an end gets one at the start,
    // and a second pass changes nothing.
    let (_, ada) = session(&r.a, "ada");
    let legacy = r.a.issue_agent_token(&ada, &scopes, "legacy").unwrap();
    let mut p = Fields::new();
    p.insert("expires_at".into(), J::Null);
    assert!(r.b.update("auth_token", &token_hash(&legacy), &p).unwrap());
    r.a.set_clock_for_test(r.a.now() + 86_400);
    assert_eq!(r.a.end_agent_tokens_of_bound_accounts().unwrap(), 1);
    let later = r.a.now() + super::MICROSOFT_AGENT_TOKEN_SECS;
    assert_eq!(expiry(&legacy), json!(later));
    assert_eq!(expiry(&old), json!(end), "an earlier end is kept");
    assert_eq!(r.a.end_agent_tokens_of_bound_accounts().unwrap(), 0);
    r.a.set_clock_for_test(later + 1);
    assert!(r.a.resolve(&legacy).is_none());
    assert!(r.a.resolve(&old).is_none());
}

#[test]
fn unbinding_ends_the_sessions_and_a_code_in_the_air_and_says_how_many() {
    let r = world();
    signed_in_once(&r, ADA_OID);
    let (one, _) = session(&r.a, "ada");
    let (two, _) = session(&r.a, "ada");
    let code = sso(&r).begin(&identity(&r, ADA_OID), BINDER).unwrap();
    let done = sso(&r).unbind(&admin("root1"), "ada").unwrap();
    assert_eq!(done["changed"], true);
    assert!(
        done["sessions_ended"].as_u64().unwrap() >= 2,
        "the two sessions made here at least: {done}"
    );
    assert!(r.a.resolve(&one).is_none() && r.a.resolve(&two).is_none());
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    let line = events(&r, "oidc_unbind");
    assert!(line[0].contains("session(s) signed out") && line[0].contains("agent tokens"));
    // The account is still there with its password, and the binding is gone.
    assert!(r.a.login_step("ada", PW).is_ok());
    assert!(invalid(sso(&r).unbind(&admin("root1"), "ada")).contains("not bound"));
}

#[test]
fn an_unbinding_that_could_not_end_the_sessions_is_finished_by_repeating_it() {
    use obop_storage::testing::Mode;
    let (r, flaky) = crate::admin_tests::flaky_rig();
    for n in ["root1", "root2", "root3"] {
        user_with(&r.a, n, &[ADMIN_GROUP]);
    }
    user_with(&r.a, "ada", &["base.user"]);
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    r.a.operator_sso_bind("ada", ADA_OID).unwrap();
    signed_in_once(&r, ADA_OID);
    let (stolen, _) = session(&r.a, "ada");
    flaky.refuse_model("auth_token", Mode::Reads);
    let (done, out) = crate::admin_tests::request(|| sso(&r).unbind(&admin("root1"), "ada"));
    flaky.allow_models();
    assert!(done.is_err() && out.partial, "{done:?} {out:?}");
    // The repeat ends what is left and reports it; the binding is gone either way.
    let again = sso(&r).unbind(&admin("root1"), "ada").unwrap();
    assert_eq!(again["changed"], false);
    assert!(again["sessions_ended"].as_u64().unwrap() >= 1, "{again}");
    assert!(r.a.resolve(&stolen).is_none());
}

#[test]
fn an_unbinding_refused_at_any_call_never_leaves_a_session_alive_when_it_says_done() {
    let mut met = 0;
    for skip in 0..80 {
        let (r, flaky) = crate::admin_tests::flaky_rig();
        for n in ["root1", "root2"] {
            user_with(&r.a, n, &[ADMIN_GROUP]);
        }
        user_with(&r.a, "ada", &["base.user"]);
        r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
            .unwrap();
        r.a.operator_sso_bind("ada", ADA_OID).unwrap();
        let (old, _) = session(&r.a, "ada");
        flaky.refuse_call_after(skip);
        let (done, _) = crate::admin_tests::request(|| sso(&r).unbind(&admin("root1"), "ada"));
        met += i32::from(flaky.refused() > 0);
        flaky.allow_models();
        if done.is_ok() {
            assert!(
                r.a.resolve(&old).is_none(),
                "skip {skip}: said done, session alive"
            );
        }
        // Repeating finishes it, whatever stopped it.
        let _ = sso(&r).unbind(&admin("root1"), "ada");
        assert!(r.a.resolve(&old).is_none(), "skip {skip}: {done:?}");
        let id = link_key(&format!("{AUTHORITY}/{TENANT}/v2.0"), TENANT, ADA_OID);
        assert!(r.b.get(LINK_TABLE, &id).unwrap().is_none(), "skip {skip}");
    }
    assert!(met >= 8, "the sweep met a refusal at {met} positions");
}

// ---- more than one process: a code made on one server is spent on another, once --------------

fn second_auth(r: &Rig) -> Auth {
    let a = Auth::with_test_config(r.b.clone(), AuthConfig::insecure_dev());
    a.set_clock_for_test(T0);
    a
}

#[test]
fn a_code_begun_on_one_server_is_spent_on_another_and_by_only_one_of_two_racers() {
    let r = world();
    let other = second_auth(&r);
    let id = identity(&r, ADA_OID);
    // Begun here, spent there (two server processes on one database).
    let code = sso(&r).begin(&id, BINDER).unwrap();
    let (who, _) = other.sso().unwrap().exchange(&code, BINDER).unwrap();
    assert_eq!(who, "ada");
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    // Two racers for one code, one on each server, released together: exactly one wins, every
    // time. (The sharper race, eight racers and 300 rounds, is the next test.)
    for round in 0..25 {
        let code = sso(&r).begin(&id, BINDER).unwrap();
        let gate = std::sync::Barrier::new(2);
        let (x, y) = std::thread::scope(|s| {
            let a = s.spawn(|| {
                gate.wait();
                sso(&r).exchange(&code, BINDER).is_ok()
            });
            let b = s.spawn(|| {
                gate.wait();
                other.sso().unwrap().exchange(&code, BINDER).is_ok()
            });
            (a.join().unwrap(), b.join().unwrap())
        });
        assert_eq!(
            usize::from(x) + usize::from(y),
            1,
            "round {round}: one winner"
        );
    }
}

/// Many readers of one code: only the one whose delete removed it may go on (D59: several server
/// processes on one database). `code_take` reads the code and then deletes it, and only the delete
/// is the claim, so the racers are released at once by a barrier, eight of them, in many rounds;
/// without the barrier a thread that starts first has finished before the next one is running.
#[test]
fn eight_racers_for_one_code_leave_exactly_one_winner_in_every_round() {
    let (_flaky, db) = obop_storage::testing::Flaky::memory();
    let a = Auth::with_test_config(db.clone(), AuthConfig::insecure_dev());
    a.set_clock_for_test(T0);
    for round in 0..300 {
        let code = format!("obopsso_race_{round}");
        let rec = json!({
            "user": "ada",
            "binder": "-",
            "expires_at": T0 + CODE_SECS,
        });
        db.kv_put(&code_key(&code), &rec.to_string(), Some(CODE_SECS * 1000))
            .unwrap();
        let gate = std::sync::Barrier::new(8);
        let winners = std::thread::scope(|s| {
            let racers: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        gate.wait();
                        a.code_take(&code).is_some()
                    })
                })
                .collect();
            racers
                .into_iter()
                .map(|h| h.join().unwrap())
                .filter(|won| *won)
                .count()
        });
        assert_eq!(winners, 1, "round {round}: one winner");
        assert!(db.kv_get(&code_key(&code)).unwrap().is_none());
    }
}

/// The tests of the provider on PostgreSQL share one database, and so its one provider record and
/// its bindings: they take turns, or one pins its tenant while the other still has a binding.
pub(super) static POSTGRES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The same flow on a real PostgreSQL: `OBOP_TEST_POSTGRES_URL=postgres://... cargo test -p obop-auth`.
/// The provider and its bindings are one set per database, so the test clears what it made.
#[test]
fn sign_in_with_microsoft_works_on_postgres_when_available() {
    let Ok(url) = std::env::var("OBOP_TEST_POSTGRES_URL") else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    let _turn = POSTGRES.lock().unwrap_or_else(|e| e.into_inner());
    let b = obop_storage::open(&url).unwrap();
    let a = Auth::with_test_config(b.clone(), AuthConfig::insecure_dev());
    a.set_clock_for_test(T0);
    let pid = std::process::id();
    let (user, oid) = (
        format!("pgsso{pid}"),
        format!("{pid:08x}-1111-2222-3333-444444444444"),
    );
    let tenant = format!("{pid:08x}-2222-3333-4444-555555555555");
    // Whatever an earlier, interrupted run of this test or of the open sign-in's test left.
    for (id, f) in b.list(LINK_TABLE).unwrap() {
        if f["user"].as_str().is_some_and(|u| u.starts_with("pgsso"))
            || f["email"].as_str().is_some_and(|e| e.starts_with("pg"))
        {
            b.delete(LINK_TABLE, &id).unwrap();
        }
    }
    let _ = a.operator_sso_clear();
    a.create_user(&user, PW, &["base.user".to_string()])
        .unwrap();
    a.operator_sso_configure(&tenant, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    a.operator_sso_bind(&user, &oid).unwrap();
    let s = StandIn::new();
    let claims = StandIn::claims(AUTHORITY, &tenant, CLIENT, NONCE, &oid, a.now());
    let api = a.sso().unwrap();
    let id = api
        .verify(&s.token(&claims), s.jwks().as_bytes(), NONCE)
        .unwrap();
    // Begun on one connection pool, spent on another, once.
    let other = Auth::with_test_config(
        obop_storage::open(&url).unwrap(),
        AuthConfig::insecure_dev(),
    );
    other.set_clock_for_test(T0);
    // Several rounds, the racers released together; a round's winner is the one whose delete
    // removed the code.
    for round in 0..10 {
        let code = api.begin(&id, BINDER).unwrap();
        let gate = std::sync::Barrier::new(2);
        let (x, y) = std::thread::scope(|sc| {
            let h1 = sc.spawn(|| {
                gate.wait();
                api.exchange(&code, BINDER).is_ok()
            });
            let h2 = sc.spawn(|| {
                gate.wait();
                other.sso().unwrap().exchange(&code, BINDER).is_ok()
            });
            (h1.join().unwrap(), h2.join().unwrap())
        });
        assert_eq!(usize::from(x) + usize::from(y), 1, "round {round}");
    }
    // Unbinding ends the session this made.
    let admin = Principal::user("root", &[ADMIN_GROUP]);
    let done = api.unbind(&admin, &user).unwrap();
    assert!(done["sessions_ended"].as_u64().unwrap() >= 1);
    api.clear(&admin).unwrap();
}

#[test]
fn a_right_password_on_a_microsoft_only_account_locks_it_like_a_wrong_one() {
    // Counted like a wrong password, a right one cannot be told from a wrong one by the lockout.
    let r = world();
    signed_in_once(&r, ADA_OID);
    sso_only(&r, "ada", true).unwrap();
    let said = |r: &Rig, pw: &str| r.a.login_step("ada", pw).unwrap_err();
    let refused = said(&r, PW);
    assert_eq!(refused, said(&r, "not the password"));
    for _ in 0..4 {
        said(&r, PW);
    }
    // Five failures lock the account whatever was typed: the two attempts above and the first
    // three of the loop are five (right passwords count like wrong ones), and the attempts after
    // them get the lockout's answer, as after five wrong ones (the sixth is the last of the loop,
    // the seventh and the eighth are the two that are asserted).
    assert!(said(&r, PW).contains("too many attempts"), "locked");
    assert!(said(&r, "not the password").contains("too many attempts"));
}

#[test]
fn the_provider_is_checked_again_when_the_code_is_spent_not_only_when_it_is_made() {
    let r = world();
    let id = identity(&r, ADA_OID);
    // Switched off between the callback and the exchange.
    let code = sso(&r).begin(&id, BINDER).unwrap();
    r.a.operator_sso_configure(TENANT, CLIENT, None, Some(false))
        .unwrap();
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    assert!(
        events(&r, "oidc_refused")
            .iter()
            .any(|d| d.contains("switched off before the sign-in finished"))
    );
    r.a.operator_sso_configure(TENANT, CLIENT, None, Some(true))
        .unwrap();
    // Cleared between the callback and the exchange.
    let code = sso(&r).begin(&id, BINDER).unwrap();
    sso(&r).clear(&admin("root1")).unwrap();
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    assert!(
        events(&r, "oidc_refused")
            .iter()
            .any(|d| d.contains("removed before the sign-in finished"))
    );
    // Moved to another tenant (the binding's rewritten to model it) between the two.
    sso(&r)
        .configure(&admin("root1"), TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    let code = sso(&r).begin(&id, BINDER).unwrap();
    let link = link_key(&format!("{AUTHORITY}/{TENANT}/v2.0"), TENANT, ADA_OID);
    let mut f = Fields::new();
    f.insert("tid".into(), json!(OTHER_TENANT));
    r.b.update(LINK_TABLE, &link, &f).unwrap();
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    assert!(
        events(&r, "oidc_refused")
            .iter()
            .any(|d| d.contains("another tenant than the binding"))
    );
}

/// Seconds later: onto a new step of the authenticator app, with the lockout counter of `ada`
/// emptied (it runs on the real clock, not on the test clock).
fn later(r: &Rig) -> u64 {
    r.a.set_clock_for_test(r.a.now() + 61);
    r.a.clear_failures_for_test("ada");
    r.a.now()
}

/// How many wrong passwords the lockout has counted for `ada`.
fn counted(r: &Rig) -> u64 {
    r.b.counter_get(&Auth::failure_key("ada")).unwrap()
}

#[test]
fn a_leftover_password_proves_nothing_for_a_microsoft_only_account_on_any_path() {
    // The hash is kept while the flag is on (turning it off gives the password back), so no step
    // that asks for the password of a signed-in person may accept it: changing the password,
    // turning the app off, new recovery codes, and the re-authentication that adding, renaming
    // and removing a passkey and the passwordless switch are built on (and any later one).
    let r = world();
    let (token0, p0) = session(&r.a, "ada");
    let mut key = SoftAuthenticator::es256();
    add(&r, &token0, &p0, &mut key, "Phone").unwrap();
    let begun = r.a.begin(&p0).unwrap();
    let secret = crate::totp::base32_decode(begun["secret"].as_str().unwrap()).unwrap();
    r.a.confirm(&p0, &token0, &code_at(&secret, T0)).unwrap();
    let id = r.a.list(&p0, &ctx()).unwrap()["passkeys"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    signed_in_once(&r, ADA_OID);
    sso_only(&r, "ada", true).unwrap();
    // The whole session Microsoft's second factor gives.
    let code = sso(&r).begin(&identity(&r, ADA_OID), BINDER).unwrap();
    let (token, limited) = session_of(sso(&r).exchange(&code, BINDER).unwrap().1);
    assert!(!limited);
    let p = r.a.resolve(&token).unwrap();
    let prove = |r: &Rig, key: &mut SoftAuthenticator| {
        let opts = r.a.proof_options(&p, &ctx()).unwrap();
        r.a.proof(&p, &ctx(), &key.get(&opts, ORIGIN)).unwrap();
    };
    // Each refusal is a wrong password for the lockout, so that the leftover cannot be guessed at.
    let bad = |what: &str, got: Result<(), MfaError>| {
        assert!(matches!(got, Err(MfaError::BadPassword)), "{what}: {got:?}");
        assert_eq!(counted(&r), 1, "{what}: counted like a wrong password");
    };

    // The right password, a right code, a right passkey proof: refused on every path.
    let now = later(&r);
    match r.a.change_password(
        &p,
        &token,
        PW,
        "a brand new password",
        Some(&code_at(&secret, now)),
        None,
    ) {
        Err(MfaError::Invalid(m)) => {
            assert!(m.contains("Microsoft only") && m.contains("no password"))
        }
        other => panic!("expected a refusal in words, got {other:?}"),
    }
    assert_eq!(counted(&r), 0, "the answer does not depend on the password");
    let now = later(&r);
    bad(
        "disable",
        r.a.disable(&p, PW, Some(&code_at(&secret, now)), None),
    );
    let now = later(&r);
    bad(
        "regenerate_recovery",
        r.a.regenerate_recovery(&p, PW, Some(&code_at(&secret, now)), None)
            .map(|_| ()),
    );
    later(&r);
    prove(&r, &mut key);
    bad(
        "register_options",
        r.a.register_options(&p, &ctx(), &pw()).map(|_| ()),
    );
    later(&r);
    prove(&r, &mut key);
    bad("rename", r.a.rename(&p, &id, "Renamed", &pw()));
    later(&r);
    prove(&r, &mut key);
    bad("remove", r.a.remove(&p, &token, &id, &pw()));
    later(&r);
    prove(&r, &mut key);
    bad("set_passwordless", r.a.set_passwordless(&p, true, &pw()));
    // Nothing changed, and each refusal of the password was counted and written down.
    assert!(r.a.mfa_enabled("ada") && r.a.passkey_count("ada") == 1);
    assert!(events(&r, "recovery_regenerate").is_empty());
    assert!(events(&r, "disable").is_empty());
    assert_eq!(events(&r, "passkey_failed").len(), 4);
    later(&r);
    assert!(
        r.a.resolve(&token).is_some(),
        "the session itself is untouched"
    );

    // Turned off, the password is the person's again, and every path works with it.
    sso_only(&r, "ada", false).unwrap();
    let now = later(&r);
    let t = mfa_token(&r.a, "ada");
    let (token, _) = session_of(
        r.a.login_mfa(&t, Some(&code_at(&secret, now)), None)
            .unwrap(),
    );
    let p = r.a.resolve(&token).unwrap();
    let now = later(&r);
    r.a.regenerate_recovery(&p, PW, Some(&code_at(&secret, now)), None)
        .unwrap();
    later(&r);
    let opts = r.a.proof_options(&p, &ctx()).unwrap();
    r.a.proof(&p, &ctx(), &key.get(&opts, ORIGIN)).unwrap();
    r.a.set_passwordless(&p, true, &pw()).unwrap();
    let now = later(&r);
    r.a.change_password(
        &p,
        &token,
        PW,
        "a brand new password",
        Some(&code_at(&secret, now)),
        None,
    )
    .unwrap();
    // The password is the new one now, and turning the app off works with it.
    let now = later(&r);
    r.a.disable(
        &p,
        "a brand new password",
        Some(&code_at(&secret, now)),
        None,
    )
    .unwrap();
    assert!(!r.a.mfa_enabled("ada"));
}

#[test]
fn a_store_that_cannot_be_read_is_never_a_yes_for_the_password_of_a_microsoft_only_account() {
    // The answer is "no" for the account and "unavailable" for a refused read; at no position of
    // the call does a refused store make the leftover hash count.
    let (r, flaky) = crate::admin_tests::flaky_rig();
    for n in ["root1", "root2", "root3"] {
        user_with(&r.a, n, &[ADMIN_GROUP]);
        enrol(&r.a, n);
    }
    user_with(&r.a, "ada", &["base.user"]);
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    r.a.operator_sso_bind("ada", ADA_OID).unwrap();
    signed_in_once(&r, ADA_OID);
    assert!(r.a.password_ok("ada", PW).unwrap(), "an ordinary account");
    sso_only(&r, "ada", true).unwrap();
    assert!(!r.a.password_ok("ada", PW).unwrap());
    let mut unavailable = 0;
    for skip in 0..6 {
        flaky.refuse_call_after(skip);
        match r.a.password_ok("ada", PW) {
            Ok(true) => panic!("a refused read at position {skip} made the password count"),
            Ok(false) => {}
            Err(MfaError::Unavailable(_)) => unavailable += 1,
            Err(other) => panic!("position {skip}: {other:?}"),
        }
    }
    flaky.refuse_call_after(1_000);
    assert!(
        unavailable >= 2,
        "both reads of the account are checked: {unavailable}"
    );
}

// ---- the phone sign-in (WP2): a verified identity signs in to an OAuth flow in one call -----------

fn flow_sign_in(r: &Rig, id: &SsoIdentity) -> Result<obop_commands::SsoFlowSignIn, MfaError> {
    sso(r).sign_in_for_flow(id)
}

fn epoch_in_store(r: &Rig, user: &str) -> Option<String> {
    r.b.get("auth_user", user)
        .unwrap()
        .unwrap()
        .get("epoch")
        .and_then(J::as_str)
        .map(String::from)
}

/// Give `user` a credential epoch, as any change of credentials does.
fn change_credentials(r: &Rig, user: &str) {
    let mut patch = Fields::new();
    bump_epoch(&mut patch, r.a.now());
    r.b.update("auth_user", user, &patch).unwrap();
}

#[test]
fn the_flow_sign_in_gives_the_person_the_compared_epoch_the_claim_and_leaves_no_code_behind() {
    let r = world();
    change_credentials(&r, "ada");
    let epoch = epoch_in_store(&r, "ada");
    assert!(epoch.is_some());
    let id = identity(&r, ADA_OID);
    assert_eq!(id.auth_time, Some(T0));
    let got = flow_sign_in(&r, &id).unwrap();
    assert_eq!(got.user, "ada");
    assert_eq!(got.epoch, epoch, "the epoch that was compared");
    assert!(got.mfa, "the stand-in reports a second factor");
    assert_eq!(got.auth_time, Some(T0));
    // A bound account that is not Microsoft-only and has no second factor gets what a password
    // gives: a session (which the pages read and end at once).
    let (token, limited) = session_of(got.outcome);
    assert!(!limited);
    assert_eq!(r.a.resolve(&token).unwrap().id, "ada");
    // No one-time code, no binder, no flow: nothing was stored for the second half.
    assert!(
        r.b.kv_scan("auth.sso").unwrap().is_empty(),
        "{:?}",
        r.b.kv_scan("auth.sso").unwrap()
    );
    // It is a real Microsoft sign-in: the binding records it, and the log says where it came in
    // and what the provider reported, and nothing of the token.
    let binding = r.b.list(LINK_TABLE).unwrap();
    assert!(binding[0].1["last_login_at"].is_string());
    let lines = events(&r, "oidc_login");
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].contains("on the OAuth sign-in pages of an app")
            && lines[0].contains("reports a second factor"),
        "{lines:?}"
    );
    // The same identity again: another session, still no code.
    assert!(flow_sign_in(&r, &id).is_ok());
    assert!(r.b.kv_scan("auth.sso").unwrap().is_empty());
}

#[test]
fn the_flow_sign_in_without_the_optional_claims_is_accepted_and_says_so() {
    let r = world();
    let id = identity_with(&r, ADA_OID, |c| {
        let o = c.as_object_mut().unwrap();
        o.remove("amr");
        o.remove("auth_time");
    });
    let got = flow_sign_in(&r, &id).unwrap();
    assert!(!got.mfa);
    assert_eq!(got.auth_time, None, "absent and malformed look the same");
    // A malformed `auth_time` is no time either.
    let id = identity_with(&r, ADA_OID, |c| c["auth_time"] = json!("yesterday"));
    assert_eq!(flow_sign_in(&r, &id).unwrap().auth_time, None);
    assert!(
        events(&r, "oidc_login")
            .iter()
            .any(|l| l.contains("does not report")),
        "{:?}",
        events(&r, "oidc_login")
    );
}

#[test]
fn the_flow_sign_in_refuses_what_the_one_time_code_refuses() {
    let r = world();
    let id = identity(&r, ADA_OID);
    let refused = |r: &Rig, id: &SsoIdentity| {
        assert!(
            matches!(flow_sign_in(r, id), Err(MfaError::Expired)),
            "expected a refusal"
        );
    };
    // An identity nobody is bound to.
    refused(&r, &identity(&r, ROOT2_OID));
    // Another tenant than the provider's.
    refused(
        &r,
        &SsoIdentity {
            tenant: OTHER_TENANT.into(),
            ..id.clone()
        },
    );
    // A disabled account.
    r.a.operator_set_disabled("ada", true).unwrap();
    refused(&r, &id);
    r.a.operator_set_disabled("ada", false).unwrap();
    // An account that is not there any more (the binding stays).
    let mut gone = id.clone();
    gone.oid = BOB_OID.into();
    r.a.operator_sso_bind("bob", BOB_OID).unwrap();
    r.b.delete("auth_user", "bob").unwrap();
    refused(&r, &gone);
    // Unbound.
    sso(&r).unbind(&admin("root1"), "ada").unwrap();
    refused(&r, &id);
    r.a.operator_sso_bind("ada", ADA_OID).unwrap();
    assert!(flow_sign_in(&r, &id).is_ok(), "bound again");
    // The provider switched off.
    r.a.operator_sso_configure(TENANT, CLIENT, None, Some(false))
        .unwrap();
    refused(&r, &id);
    // Every refusal wrote a line that names the reason, none the claims.
    let lines = events(&r, "oidc_refused").join("\n");
    for why in [
        "no account is bound to object id",
        "the provider was changed or switched off during the sign-in",
        "the account is disabled",
        "the account of the binding does not exist",
    ] {
        assert!(lines.contains(why), "{why} missing in {lines}");
    }
    assert!(!lines.contains("Ada Example") && !lines.contains("ada@example.test"));
    assert!(r.b.kv_scan("auth.sso").unwrap().is_empty());
}

/// B.4 of the lead's addendum: a bound account that is not Microsoft-only gets the obop second
/// factor only if one is enrolled, or the enrolment-only session where the policy demands one.
#[test]
fn the_flow_sign_in_of_a_bound_account_follows_the_second_factor_rules_of_the_password_step() {
    // Enrolled: the demand for the obop second factor, whatever Microsoft reports.
    let r = world();
    let (secret, _) = enrol(&r.a, "ada");
    let got = flow_sign_in(&r, &identity(&r, ADA_OID)).unwrap();
    let LoginOutcome::MfaRequired { mfa_token: t } = got.outcome else {
        panic!("an obop second factor was expected")
    };
    assert!(got.mfa, "Microsoft's report does not replace it");
    assert!(r.a.resolve(&t).is_none(), "an mfa token is not a session");
    r.a.set_clock_for_test(T0 + 60);
    let (token, limited) = session_of(
        r.a.login_mfa(&t, Some(&code_at(&secret, T0 + 60)), None)
            .unwrap(),
    );
    assert!(!limited && r.a.resolve(&token).unwrap().id == "ada");

    // Not enrolled, with the policy (an administrator): a session limited to enrolment.
    let r = world_with(enforcing());
    user_with(&r.a, "boss", &[ADMIN_GROUP]);
    r.a.operator_sso_bind("boss", BOB_OID).unwrap();
    let (_, limited) = session_of(flow_sign_in(&r, &identity(&r, BOB_OID)).unwrap().outcome);
    assert!(
        limited,
        "the policy limits a Microsoft sign-in of an admin too"
    );

    // Not enrolled, without the policy: a plain session.
    let r = world();
    let (_, limited) = session_of(flow_sign_in(&r, &identity(&r, ADA_OID)).unwrap().outcome);
    assert!(!limited);

    // Microsoft-only with `mfa` is a whole session; without it, what a password would give.
    let r = world_with(enforcing());
    user_with(&r.a, "boss", &[ADMIN_GROUP]);
    r.a.operator_sso_bind("boss", BOB_OID).unwrap();
    signed_in_once(&r, BOB_OID);
    sso_only(&r, "boss", true).unwrap();
    let (_, limited) = session_of(flow_sign_in(&r, &identity(&r, BOB_OID)).unwrap().outcome);
    assert!(!limited);
    let (_, limited) = session_of(
        flow_sign_in(&r, &identity_with(&r, BOB_OID, without_mfa))
            .unwrap()
            .outcome,
    );
    assert!(limited, "nothing stands for the second factor");
}

/// The epoch the flow gets is the one the sign-in compared, whenever the credentials change: there
/// is no position of the call at which a change lands and the flow is bound to the new epoch.
#[test]
fn a_change_of_credentials_at_any_point_of_the_flow_sign_in_refuses_it_or_leaves_the_old_epoch() {
    let mut refused = 0;
    let mut finished = 0;
    for skip in 0..14 {
        let (r, flaky) = crate::admin_tests::flaky_rig();
        for n in ["root1", "root2", "root3"] {
            user_with(&r.a, n, &[ADMIN_GROUP]);
            enrol(&r.a, n);
        }
        user_with(&r.a, "ada", &["base.user"]);
        r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
            .unwrap();
        r.a.operator_sso_bind("ada", ADA_OID).unwrap();
        change_credentials(&r, "ada");
        let before = epoch_in_store(&r, "ada");
        let id = identity(&r, ADA_OID);
        // After the (skip+1)th read of the account, another request changes the credentials.
        flaky.after_the_get_of(
            "auth_user",
            skip,
            Box::new(|inner| {
                let mut patch = Fields::new();
                bump_epoch(&mut patch, T0);
                inner.update("auth_user", "ada", &patch).unwrap();
            }),
        );
        let got = flow_sign_in(&r, &id);
        let after = epoch_in_store(&r, "ada");
        match got {
            Err(MfaError::Expired) => refused += 1,
            Ok(g) => {
                finished += 1;
                assert_eq!(
                    g.epoch, before,
                    "position {skip}: the flow is bound to the epoch that was compared"
                );
                if after != before {
                    assert_ne!(
                        g.epoch, after,
                        "position {skip}: a baseline read after the change would hide it"
                    );
                }
            }
            Err(other) => panic!("position {skip}: {other:?}"),
        }
    }
    assert!(
        refused >= 1,
        "a change before the compare refuses the sign-in"
    );
    assert!(
        finished >= 1,
        "a change after the last check lets it finish with the old epoch"
    );
}

#[test]
fn whether_an_account_is_microsoft_only_is_an_answer_or_an_error_never_a_guess() {
    use obop_commands::OAuthTokens;
    let (r, flaky) = crate::admin_tests::flaky_rig();
    for n in ["root1", "root2", "root3"] {
        user_with(&r.a, n, &[ADMIN_GROUP]);
        enrol(&r.a, n);
    }
    user_with(&r.a, "ada", &["base.user"]);
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    r.a.operator_sso_bind("ada", ADA_OID).unwrap();
    assert_eq!(OAuthTokens::is_microsoft_only(&r.a, "ada"), Ok(false));
    assert_eq!(
        OAuthTokens::is_microsoft_only(&r.a, " ADA "),
        Ok(false),
        "the name is read as the sign-in reads it"
    );
    signed_in_once(&r, ADA_OID);
    sso_only(&r, "ada", true).unwrap();
    assert_eq!(OAuthTokens::is_microsoft_only(&r.a, "ada"), Ok(true));
    // An account that is not there is not "no".
    assert!(OAuthTokens::is_microsoft_only(&r.a, "nobody").is_err());
    // A store that refuses the read is not "no" either, at the one position where it is read.
    flaky.refuse_call_after(0);
    let e = OAuthTokens::is_microsoft_only(&r.a, "ada").unwrap_err();
    assert!(!e.is_empty());
    flaky.refuse_call_after(1_000);
    assert_eq!(OAuthTokens::is_microsoft_only(&r.a, "ada"), Ok(true));
}

#[test]
fn a_reloaded_second_step_gets_a_fresh_token_only_while_the_first_factor_still_stands() {
    let r = world();
    let (secret, _) = enrol(&r.a, "ada");
    change_credentials(&r, "ada");
    let got = flow_sign_in(&r, &identity(&r, ADA_OID)).unwrap();
    let LoginOutcome::MfaRequired { mfa_token: first } = got.outcome else {
        panic!("an obop second factor was expected")
    };
    let epoch = got.epoch.clone();
    // The page was reloaded: a fresh token, which is not the first one and completes the sign-in.
    let again = sso(&r)
        .second_step_for_flow("ada", epoch.as_deref())
        .unwrap();
    assert_ne!(again, first);
    assert!(r.a.resolve(&again).is_none());
    r.a.set_clock_for_test(T0 + 60);
    let (token, _) = session_of(
        r.a.login_mfa(&again, Some(&code_at(&secret, T0 + 60)), None)
            .unwrap(),
    );
    assert_eq!(r.a.resolve(&token).unwrap().id, "ada");
    r.a.set_clock_for_test(T0);
    // The credentials changed since: nothing is minted, and the refusal is on the record (the line
    // that DEPLOY.md "Mobile apps" promises; counted, so that an earlier line cannot stand in).
    let refusals = |needle: &str| {
        events(&r, "oidc_refused")
            .iter()
            .filter(|l| l.contains(needle))
            .count()
    };
    const CHANGED: &str = "the credentials of the account changed before the second step";
    const DISABLED: &str = "the account was disabled before the second step";
    let tokens_before = r.b.list("auth_mfa_token").unwrap().len();
    change_credentials(&r, "ada");
    assert_eq!((refusals(CHANGED), refusals(DISABLED)), (0, 0));
    assert!(matches!(
        sso(&r).second_step_for_flow("ada", epoch.as_deref()),
        Err(MfaError::Expired)
    ));
    assert_eq!((refusals(CHANGED), refusals(DISABLED)), (1, 0));
    // Disabled (the epoch is read after the change, so the refusal is the disabled flag's and not
    // a changed epoch), unknown, and an epoch that is none while the account has one.
    r.a.operator_set_disabled("ada", true).unwrap();
    let now = epoch_in_store(&r, "ada");
    assert!(matches!(
        sso(&r).second_step_for_flow("ada", now.as_deref()),
        Err(MfaError::Expired)
    ));
    assert_eq!((refusals(CHANGED), refusals(DISABLED)), (1, 1));
    r.a.operator_set_disabled("ada", false).unwrap();
    // An account that does not exist writes no line: the events of every kind are counted, not
    // only the lines of `oidc_refused` and not only the two texts above (the doc of
    // `SsoApi::second_step_for_flow` says "none").
    let all = || r.b.list(EVENT_TABLE).unwrap().len();
    let lines = all();
    assert!(matches!(
        sso(&r).second_step_for_flow("nobody", None),
        Err(MfaError::Expired)
    ));
    assert_eq!(all(), lines, "a missing account wrote a line");
    // An epoch that is none while the account has one is a change of credentials: one line.
    assert!(matches!(
        sso(&r).second_step_for_flow("ada", None),
        Err(MfaError::Expired)
    ));
    assert_eq!(all(), lines + 1);
    assert_eq!(refusals(CHANGED), 2);
    // An account without a second factor never gets a token, and never a session, from this call.
    // It is bound (an unbound one is refused earlier, with a line of its own), with its own epoch,
    // so the check of the second factor is the one that refuses: no line.
    r.a.operator_sso_bind("bob", BOB_OID).unwrap();
    let lines = all();
    assert!(matches!(
        sso(&r).second_step_for_flow("bob", epoch_in_store(&r, "bob").as_deref()),
        Err(MfaError::Expired)
    ));
    assert_eq!(all(), lines, "a missing second factor wrote a line");
    let sessions_before = r.b.list("auth_token").unwrap().len();
    let _ = sso(&r).second_step_for_flow("bob", epoch_in_store(&r, "bob").as_deref());
    assert_eq!(r.b.list("auth_token").unwrap().len(), sessions_before);
    assert_eq!(all(), lines, "a missing second factor wrote a line");
    // The refusals above minted no token.
    assert_eq!(r.b.list("auth_mfa_token").unwrap().len(), tokens_before);
}

/// The second factor goes between the two looks of the reloaded second step, with no change of the
/// credential epoch: the call hands out nothing, and the session that the password step would
/// have made is not left behind as a live row.
#[test]
fn a_second_factor_that_goes_between_the_two_looks_leaves_no_session_behind() {
    let (mut refused, mut minted) = (0, 0);
    for skip in 0..40 {
        let (r, flaky) = crate::admin_tests::flaky_rig();
        for n in ["root1", "root2", "root3"] {
            user_with(&r.a, n, &[ADMIN_GROUP]);
            enrol(&r.a, n);
        }
        user_with(&r.a, "ada", &["base.user"]);
        enrol(&r.a, "ada");
        r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
            .unwrap();
        r.a.operator_sso_bind("ada", ADA_OID).unwrap();
        let epoch = epoch_in_store(&r, "ada");
        // The rows of sessions that are not revoked (a revoked row is kept, and is worth nothing).
        let live = |r: &Rig| {
            r.b.list("auth_token")
                .unwrap()
                .into_iter()
                .filter(|(_, f)| f.get("revoked").and_then(J::as_bool) != Some(true))
                .count()
        };
        let sessions = live(&r);
        // After the (skip+1)th read of the account, the second factor is switched off without any
        // change of the epoch (a writer that does not bump it).
        flaky.after_the_get_of(
            "auth_user",
            skip,
            Box::new(|inner| {
                let mut patch = Fields::new();
                patch.insert("mfa_enabled".into(), J::Bool(false));
                inner.update("auth_user", "ada", &patch).unwrap();
            }),
        );
        let got = sso(&r).second_step_for_flow("ada", epoch.as_deref());
        flaky.allow_models();
        match got {
            Ok(_) => {
                minted += 1;
                // The hook never fired: the call has passed every position.
                break;
            }
            Err(MfaError::Expired) => {
                refused += 1;
                assert_eq!(
                    live(&r),
                    sessions,
                    "position {skip}: a session was left behind"
                );
            }
            Err(other) => panic!("position {skip}: {other:?}"),
        }
    }
    assert!(
        refused >= 1 && minted >= 1,
        "{refused} refused, {minted} minted"
    );
}

/// A store that is not well is not a verdict: the phone sign-in answers "unavailable" (a 503 that
/// the app can try again), not "expired" (a sign-in that is over), whichever of the first reads the
/// store refuses.
#[test]
fn a_store_that_refuses_the_reads_of_the_flow_sign_in_is_unavailable_and_not_expired() {
    for model in ["auth_sso_provider", "auth_sso_link", "auth_user"] {
        let (r, flaky) = crate::admin_tests::flaky_rig();
        for n in ["root1", "root2", "root3"] {
            user_with(&r.a, n, &[ADMIN_GROUP]);
            enrol(&r.a, n);
        }
        user_with(&r.a, "ada", &["base.user"]);
        r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
            .unwrap();
        r.a.operator_sso_bind("ada", ADA_OID).unwrap();
        let id = identity(&r, ADA_OID);
        flaky.refuse_model(model, obop_storage::testing::Mode::Reads);
        let got = flow_sign_in(&r, &id);
        flaky.allow_models();
        assert!(
            matches!(got, Err(MfaError::Unavailable(_))),
            "{model}: {got:?}"
        );
        // And nothing was left: the same call works once the store is well.
        assert!(flow_sign_in(&r, &id).is_ok(), "{model}");
    }
}

/// The reload of the second step asks what the web exchange asks before it mints the same token:
/// the binding and the provider as they are now.
#[test]
fn a_reloaded_second_step_is_refused_for_an_account_unbound_or_a_provider_gone_since() {
    let r = world();
    let (_secret, _) = enrol(&r.a, "ada");
    change_credentials(&r, "ada");
    let got = flow_sign_in(&r, &identity(&r, ADA_OID)).unwrap();
    assert!(matches!(got.outcome, LoginOutcome::MfaRequired { .. }));
    let epoch = got.epoch.clone();
    let tokens = r.b.list("auth_mfa_token").unwrap().len();
    // The provider is switched off: no token.
    r.a.operator_sso_configure(TENANT, CLIENT, None, Some(false))
        .unwrap();
    assert!(matches!(
        sso(&r).second_step_for_flow("ada", epoch.as_deref()),
        Err(MfaError::Expired)
    ));
    assert!(
        events(&r, "oidc_refused")
            .iter()
            .any(|l| l.contains("switched off before the sign-in finished")),
        "{:?}",
        events(&r, "oidc_refused")
    );
    // Switched on again, it works; unbound (which also changes the credential epoch), it does not.
    r.a.operator_sso_configure(TENANT, CLIENT, None, Some(true))
        .unwrap();
    let epoch = epoch_in_store(&r, "ada");
    assert!(
        sso(&r)
            .second_step_for_flow("ada", epoch.as_deref())
            .is_ok()
    );
    r.a.operator_sso_unbind("ada").unwrap();
    let epoch = epoch_in_store(&r, "ada");
    assert!(matches!(
        sso(&r).second_step_for_flow("ada", epoch.as_deref()),
        Err(MfaError::Expired)
    ));
    assert_eq!(
        r.b.list("auth_mfa_token").unwrap().len(),
        tokens + 1,
        "only the one reload that was allowed minted a token"
    );
    // The refusal of the unbound account is on the record, as the other one above is.
    assert!(
        events(&r, "oidc_refused")
            .iter()
            .any(|l| l.contains("the account was unbound before the second step")),
        "{:?}",
        events(&r, "oidc_refused")
    );
}

/// The provider is cleared (the record is gone, the bindings stay) after the first factor: the
/// reload of the second step is refused, as for a provider that was switched off.
#[test]
fn a_reloaded_second_step_is_refused_once_the_provider_is_cleared() {
    let r = world();
    let (_secret, _) = enrol(&r.a, "ada");
    change_credentials(&r, "ada");
    let got = flow_sign_in(&r, &identity(&r, ADA_OID)).unwrap();
    assert!(matches!(got.outcome, LoginOutcome::MfaRequired { .. }));
    let epoch = got.epoch.clone();
    let tokens = r.b.list("auth_mfa_token").unwrap().len();
    // Cleared: the bindings are kept, the provider is not there.
    r.a.operator_sso_clear().unwrap();
    assert!(matches!(
        sso(&r).second_step_for_flow("ada", epoch.as_deref()),
        Err(MfaError::Expired)
    ));
    assert!(
        events(&r, "oidc_refused")
            .iter()
            .any(|l| l.contains("the provider was removed")),
        "{:?}",
        events(&r, "oidc_refused")
    );
    assert_eq!(
        r.b.list("auth_mfa_token").unwrap().len(),
        tokens,
        "no token for a provider that is gone"
    );
}

/// N12 (the owner's default of 2026-11-17): the `oidc_*` lines of the security log, which name
/// Microsoft object ids, are removed after twelve months; other lines are kept, and the purge
/// runs with the purge of ended tokens, at most once a day.
#[test]
fn microsoft_sign_in_lines_older_than_twelve_months_are_removed_and_nothing_else() {
    let r = crate::mfa_tests::rig();
    crate::mfa_tests::user_with(&r.a, "ada", &["base.user"]);
    let now = r.a.now();
    let day = 86_400;
    let old = now - (super::OIDC_LOG_RETENTION_DAYS + 1) * day;
    let recent = now - (super::OIDC_LOG_RETENTION_DAYS - 1) * day;
    let write = |at: u64, kind: &str| {
        obop_commands::audit::record_event(&*r.b, at, "-", kind, "-", "oid 0000-1111")
    };
    write(old, "oidc_refused");
    write(old, "oidc_login");
    write(recent, "oidc_refused");
    write(old, "login_refused");
    let kinds = || -> Vec<String> {
        let mut v: Vec<String> =
            r.b.list(EVENT_TABLE)
                .unwrap()
                .into_iter()
                .filter(|(_, f)| f["detail"] == "oid 0000-1111")
                .map(|(id, f)| format!("{}:{}", &id[..12], f["kind"].as_str().unwrap()))
                .collect();
        v.sort();
        v
    };
    assert_eq!(kinds().len(), 4);
    // A sign-in runs the purge (with that of ended tokens).
    let _ = r.a.login_step("ada", crate::mfa_tests::PW).unwrap();
    assert_eq!(
        kinds(),
        [
            format!("{old:012}:login_refused"),
            format!("{recent:012}:oidc_refused"),
        ]
    );
    // Once a day: a second sign-in the same day removes nothing more, even an old line.
    write(old, "oidc_error");
    assert_eq!(r.a.purge_old_sso_lines(), 0);
    assert_eq!(kinds().len(), 3);
    assert_eq!(r.a.purge_sso_lines_before(now - 365 * day), 1);
}
