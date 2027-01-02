//! The open sign-in and the grant list (D106) at the level of the identity provider: accounts made
//! at the first sign-in, admission (tenant, domain, guests, the address), the grant list and its
//! provenance, administrators from the list and the break-glass rules, the credential epoch, the
//! file form of the list and the lines of the log. Against the stand-in for the provider of
//! `soft.rs`; nothing here is Entra. The HTTP round trip is in `crates/obop/tests/identity/sso_tests/open.rs`,
//! and the command line with a backup and a restore in `crates/obop/tests/sso_cli.rs`.

use super::google_link::GOOGLE_LINK_TABLE;
use super::open::{GRANT_TABLE, SIGN_IN_ACTOR};
use super::soft::StandIn;
use super::verify::AUTHORITY;
use super::{LINK_TABLE, link_key};
use crate::mfa::EVENT_TABLE;
use crate::mfa_tests::{PW, Rig, T0, enforcing, enrol, rig_with, user_with};
use crate::{Auth, AuthConfig};
use obop_commands::{
    ADMIN_GROUP, AccountsApi, Authenticator, BREAK_GLASS_MIN, GoogleSsoChange, LoginOutcome,
    MfaApi, MfaError, Principal, SsoApi, SsoError, SsoGrantRow, SsoIdentity, SsoOpenChange,
    break_glass_min_from,
};
use serde_json::{Value as J, json};

const TENANT: &str = "11111111-2222-3333-4444-555555555555";
const OTHER_TENANT: &str = "99999999-2222-3333-4444-555555555555";
const CLIENT: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const ADA_OID: &str = "0f0f0f0f-1111-2222-3333-444444444444";
const BOB_OID: &str = "0b0b0b0b-1111-2222-3333-444444444444";
const CAT_OID: &str = "0c0c0c0c-1111-2222-3333-444444444444";
const NONCE: &str = "nonce-of-this-sign-in";
const BINDER: &str = "browser-secret-of-this-sign-in-0123456789";
const SECRET: &str = "client-secret-value-9f3a";
const ADA: &str = "ada@example.test";
const BOB: &str = "bob@example.test";
const ADA_LOGIN: &str = "ms.0f0f0f0f";

/// A change of the claims of a token.
type Edit = Box<dyn Fn(&mut J)>;

fn known() -> Vec<String> {
    ["base.user", "staff.user", "sales.manager", ADMIN_GROUP]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

fn sso(r: &Rig) -> &dyn SsoApi {
    r.a.sso().expect("the provider of the instance")
}

fn admin(name: &str) -> Principal {
    Principal::user(name, &[ADMIN_GROUP])
}

/// Two break-glass administrators (password and an authenticator app) and a configured provider.
fn world_with(config: AuthConfig) -> Rig {
    let r = rig_with(config);
    for n in ["root1", "root2"] {
        user_with(&r.a, n, &[ADMIN_GROUP]);
        enrol(&r.a, n);
    }
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    r
}

/// The world with the open sign-in on for `example.test`, and `staff.user` for everyone.
fn open_world_with(config: AuthConfig) -> Rig {
    let r = world_with(config);
    set_open(
        &r,
        SsoOpenChange {
            auto_create: Some(true),
            allowed_domains: Some(vec!["example.test".into()]),
            default_groups: Some(vec!["staff.user".into()]),
            trust_idp_for_admins: None,
        },
    )
    .unwrap();
    r
}

fn open_world() -> Rig {
    open_world_with(AuthConfig::insecure_dev())
}

fn set_open(r: &Rig, c: SsoOpenChange) -> Result<J, String> {
    r.a.operator_sso_set_open(&c, &known())
}

fn trust(r: &Rig, on: bool) {
    set_open(
        r,
        SsoOpenChange {
            trust_idp_for_admins: Some(on),
            ..Default::default()
        },
    )
    .unwrap();
}

/// What the verifier says about a token the stand-in signed for `oid` with the sign-in address
/// `email`, with the claims edited.
fn person_with(r: &Rig, oid: &str, email: &str, edit: impl FnOnce(&mut J)) -> SsoIdentity {
    let s = StandIn::new();
    let mut c = StandIn::claims(AUTHORITY, TENANT, CLIENT, NONCE, oid, r.a.now());
    c["preferred_username"] = J::from(email);
    edit(&mut c);
    sso(r)
        .verify(&s.token(&c), s.jwks().as_bytes(), NONCE)
        .expect("a good token")
}

fn person(r: &Rig, oid: &str, email: &str) -> SsoIdentity {
    person_with(r, oid, email, |_| {})
}

/// A whole sign-in of the back office: the one-time code and its exchange.
fn sign_in(r: &Rig, id: &SsoIdentity) -> Result<(String, LoginOutcome), String> {
    let code = sso(r).begin(id, BINDER).map_err(|e| format!("{e:?}"))?;
    sso(r).exchange(&code, BINDER).map_err(|e| format!("{e:?}"))
}

fn session(out: &LoginOutcome) -> (String, bool) {
    match out {
        LoginOutcome::Session {
            token,
            mfa_enrolment_required,
            ..
        } => (token.clone(), *mfa_enrolment_required),
        other => panic!("expected a session, got {other:?}"),
    }
}

fn groups(r: &Rig, user: &str) -> Vec<String> {
    let u = r.b.get("auth_user", user).unwrap().unwrap();
    crate::str_list(&u["groups"])
}

fn managed(r: &Rig, user: &str) -> Vec<String> {
    let u = r.b.get("auth_user", user).unwrap().unwrap();
    crate::str_list(super::open::managed_of(&u).unwrap_or(&J::Null))
}

fn events(r: &Rig, kind: &str) -> Vec<(String, String, String)> {
    r.b.list(EVENT_TABLE)
        .unwrap()
        .into_iter()
        .filter(|(_, f)| f["kind"] == kind)
        .map(|(_, f)| {
            (
                f["user"].as_str().unwrap_or("").to_string(),
                f["actor"].as_str().unwrap_or("").to_string(),
                f["detail"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn grant(r: &Rig, email: &str, g: &[&str]) -> J {
    let g: Vec<String> = g.iter().map(|s| s.to_string()).collect();
    r.a.operator_grant_set(email, &g, &known()).unwrap()
}

fn refused(r: Result<(String, LoginOutcome), String>) -> String {
    match r {
        Err(e) => e,
        Ok(o) => panic!("expected a refusal, got {o:?}"),
    }
}

fn accounts(r: &Rig) -> usize {
    r.b.count("auth_user").unwrap()
}

// ---- auto_create off -----------------------------------------------------------------------

#[test]
fn auto_create_off_leaves_the_sign_in_as_it_was() {
    let r = world_with(AuthConfig::insecure_dev());
    // Settings and a list that would give groups, with the switch off.
    set_open(
        &r,
        SsoOpenChange {
            auto_create: Some(false),
            allowed_domains: Some(vec!["example.test".into()]),
            default_groups: Some(vec!["staff.user".into()]),
            trust_idp_for_admins: Some(true),
        },
    )
    .unwrap();
    grant(&r, ADA, &["sales.manager"]);
    let before = accounts(&r);
    // An identity nobody is bound to: refused with D91's line, nothing made.
    let e = refused(sign_in(&r, &person(&r, ADA_OID, ADA)));
    assert!(e.contains("no account is bound to object id"), "{e}");
    assert!(!e.contains("open sign-in"), "{e}");
    assert_eq!(accounts(&r), before);
    assert!(r.b.list(LINK_TABLE).unwrap().is_empty());
    // A bound account signs in as D91 says, and nothing of the list or the token is kept.
    user_with(&r.a, "ada", &["base.user"]);
    r.a.operator_sso_bind("ada", ADA_OID).unwrap();
    let (name, out) = sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    assert_eq!(name, "ada");
    assert!(matches!(
        out,
        LoginOutcome::MfaRequired { .. } | LoginOutcome::Session { .. }
    ));
    assert_eq!(groups(&r, "ada"), vec!["base.user"]);
    assert!(managed(&r, "ada").is_empty());
    let link =
        r.b.get(
            LINK_TABLE,
            &link_key(&format!("{AUTHORITY}/{TENANT}/v2.0"), TENANT, ADA_OID),
        )
        .unwrap()
        .unwrap();
    for k in ["email", "name", "open", "auto_created"] {
        assert!(link.get(k).is_none(), "{k} kept with the switch off");
    }
    // ... and the grant list does not reach it (it is not governed).
    grant(&r, ADA, &["sales.manager", "base.user"]);
    assert_eq!(groups(&r, "ada"), vec!["base.user"]);
}

// ---- making the account -----------------------------------------------------------------------

#[test]
fn an_account_without_a_password_accepts_none_after_microsoft_only_is_turned_off() {
    let r = open_world();
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    r.a.operator_sso_only(ADA_LOGIN, false).unwrap();
    // No text signs in for it, the one the time of a refusal is measured with least of all.
    for password in ["dummy-password-for-timing", PW, ""] {
        let e = r.a.login_step(ADA_LOGIN, password).unwrap_err();
        assert_eq!(e, "invalid username or password", "{password:?}");
        assert!(
            !r.a.password_ok(ADA_LOGIN, password).unwrap(),
            "{password:?}"
        );
    }
    // Its next sign-in with Microsoft is a full one: there is no password it would have to
    // change first, and it could not.
    let (_, out) = sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    let LoginOutcome::Session {
        password_change_required,
        ..
    } = out
    else {
        panic!("expected a session, got {out:?}")
    };
    assert!(!password_change_required);
}

#[test]
fn a_first_sign_in_makes_one_microsoft_only_account_and_binds_it() {
    let r = open_world();
    let before = accounts(&r);
    let (name, out) = sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    assert_eq!(name, ADA_LOGIN);
    let (token, limited) = session(&out);
    assert!(!limited);
    // A working session at once, with the default groups.
    let p = r.a.resolve(&token).expect("the session works");
    assert_eq!(p.id, ADA_LOGIN);
    assert!(p.groups.contains("staff.user"));
    assert_eq!(accounts(&r), before + 1);
    let u = r.b.get("auth_user", ADA_LOGIN).unwrap().unwrap();
    assert_eq!(u["sso_only"], true);
    assert!(u.get("password_hash").is_none(), "no password");
    assert_ne!(u.get("mfa_enabled"), Some(&J::Bool(true)));
    assert_eq!(groups(&r, ADA_LOGIN), vec!["staff.user"]);
    assert_eq!(managed(&r, ADA_LOGIN), vec!["staff.user"]);
    let links = r.b.list(LINK_TABLE).unwrap();
    assert_eq!(links.len(), 1);
    let (id, l) = &links[0];
    assert_eq!(
        id,
        &link_key(&format!("{AUTHORITY}/{TENANT}/v2.0"), TENANT, ADA_OID)
    );
    assert_eq!(l["user"], ADA_LOGIN);
    assert_eq!(l["email"], ADA);
    assert_eq!(l["name"], "Ada Example");
    assert_eq!(l["open"], true);
    assert_eq!(l["auto_created"], true);
    assert_eq!(l["bound_by"], SIGN_IN_ACTOR);
    // The password step knows no password for it.
    assert!(r.a.login_step(ADA_LOGIN, PW).is_err());
    // The log: the account and its binding, by the sign-in itself.
    let made = events(&r, "user_create");
    assert!(
        made.iter().any(|(u, a, d)| u == ADA_LOGIN
            && a == SIGN_IN_ACTOR
            && d.contains("first Microsoft sign-in")),
        "{made:?}"
    );
    assert!(
        events(&r, "oidc_bind")
            .iter()
            .any(|(u, _, d)| u == ADA_LOGIN && d.contains(ADA_OID))
    );
}

#[test]
fn a_second_sign_in_reuses_the_account_and_its_binding() {
    let r = open_world();
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    let n = accounts(&r);
    let epoch = r.b.get("auth_user", ADA_LOGIN).unwrap().unwrap()["epoch"].clone();
    let (name, out) = sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    assert_eq!(name, ADA_LOGIN);
    session(&out);
    assert_eq!(accounts(&r), n);
    assert_eq!(r.b.list(LINK_TABLE).unwrap().len(), 1);
    // Nothing changed hands, so no new epoch was written.
    assert_eq!(
        r.b.get("auth_user", ADA_LOGIN).unwrap().unwrap()["epoch"],
        epoch
    );
    assert_eq!(
        events(&r, "user_create")
            .iter()
            .filter(|(u, _, _)| u == ADA_LOGIN)
            .count(),
        1
    );
}

#[test]
fn an_address_outside_the_allowed_domains_is_refused_and_nothing_is_written() {
    let r = open_world();
    let before = accounts(&r);
    let e = refused(sign_in(&r, &person(&r, ADA_OID, "ada@elsewhere.test")));
    assert!(
        e.contains("the domain elsewhere.test of the sign-in address is not on the allowed list"),
        "{e}"
    );
    // A sub-domain is another domain.
    let e = refused(sign_in(&r, &person(&r, ADA_OID, "ada@mail.example.test")));
    assert!(e.contains("mail.example.test"), "{e}");
    assert_eq!(accounts(&r), before);
    assert!(r.b.list(LINK_TABLE).unwrap().is_empty());
    // The line names the object id, the tenant and the domain, never the token.
    let lines = events(&r, "oidc_refused");
    assert!(
        lines
            .iter()
            .any(|(_, _, d)| d.contains(ADA_OID) && d.contains(TENANT))
    );
    // An empty list admits nobody.
    set_open(
        &r,
        SsoOpenChange {
            allowed_domains: Some(vec![]),
            ..Default::default()
        },
    )
    .unwrap();
    let e = refused(sign_in(&r, &person(&r, ADA_OID, ADA)));
    assert!(e.contains("allowed_domains is empty"), "{e}");
    assert_eq!(accounts(&r), before);
}

#[test]
fn a_guest_or_external_account_is_refused() {
    let r = open_world();
    let before = accounts(&r);
    let issuer = format!("{AUTHORITY}/{TENANT}/v2.0");
    let cases: Vec<(Edit, &str)> = vec![
        // Another tenant's account invited as a guest: `idp` names its home tenant.
        (
            Box::new(|c: &mut J| {
                c["idp"] = json!(format!("https://sts.windows.net/{OTHER_TENANT}/"))
            }),
            "another identity provider",
        ),
        // A personal Microsoft account invited as a guest.
        (
            Box::new(|c: &mut J| c["idp"] = json!("live.com")),
            "another identity provider",
        ),
        // An `idp` that is not even text is not "absent".
        (
            Box::new(|c: &mut J| c["idp"] = json!(7)),
            "another identity provider",
        ),
        // The optional claim `acct`: 1 is a guest; a value that is not a number is refused too.
        (Box::new(|c: &mut J| c["acct"] = json!(1)), "guest (acct)"),
        (Box::new(|c: &mut J| c["acct"] = json!("0")), "guest (acct)"),
        // A guest's user principal name.
        (
            Box::new(|c: &mut J| {
                c["preferred_username"] = json!("ada_elsewhere.test#EXT#@example.test")
            }),
            "#EXT#",
        ),
    ];
    for (edit, why) in cases {
        let e = refused(sign_in(&r, &person_with(&r, ADA_OID, ADA, |c| edit(c))));
        assert!(e.contains(why), "{why}: {e}");
    }
    assert_eq!(accounts(&r), before);
    // An `idp` equal to the issuer, and `acct` 0, are a member's.
    let id = person_with(&r, ADA_OID, ADA, |c| {
        c["idp"] = json!(issuer);
        c["acct"] = json!(0);
    });
    assert_eq!(sign_in(&r, &id).unwrap().0, ADA_LOGIN);
}

#[test]
fn a_token_of_another_tenant_is_refused() {
    let r = open_world();
    let before = accounts(&r);
    // The verifier refuses the token itself.
    let s = StandIn::new();
    let mut c = StandIn::claims(AUTHORITY, OTHER_TENANT, CLIENT, NONCE, ADA_OID, r.a.now());
    c["preferred_username"] = json!(ADA);
    assert!(matches!(
        sso(&r).verify(&s.token(&c), s.jwks().as_bytes(), NONCE),
        Err(SsoError::Refused(_))
    ));
    // An identity of another tenant that reached the account side is refused there too.
    let mut id = person(&r, ADA_OID, ADA);
    id.tenant = OTHER_TENANT.into();
    refused(sign_in(&r, &id));
    assert_eq!(accounts(&r), before);
}

#[test]
fn a_token_without_a_sign_in_address_is_refused() {
    let r = open_world();
    let before = accounts(&r);
    let e = refused(sign_in(
        &r,
        &person_with(&r, ADA_OID, ADA, |c| {
            c.as_object_mut().unwrap().remove("preferred_username");
        }),
    ));
    assert!(e.contains("no sign-in address (preferred_username"), "{e}");
    for bad in [
        "ada",
        "ada@",
        "@example.test",
        "a da@example.test",
        "ada@example",
    ] {
        let e = refused(sign_in(&r, &person(&r, ADA_OID, bad)));
        assert!(
            e.contains("not an e-mail address") || e.contains("not on the allowed list"),
            "{bad}: {e}"
        );
    }
    // A claim that is not text, or too long, is absent.
    let e = refused(sign_in(
        &r,
        &person_with(&r, ADA_OID, ADA, |c| c["preferred_username"] = json!(["x"])),
    ));
    assert!(e.contains("no sign-in address"), "{e}");
    let long = format!("{}@example.test", "a".repeat(300));
    let e = refused(sign_in(&r, &person(&r, ADA_OID, &long)));
    assert!(e.contains("no sign-in address"), "{e}");
    assert_eq!(accounts(&r), before);
    // The address is compared without regard to case.
    assert_eq!(
        sign_in(&r, &person(&r, ADA_OID, "Ada@Example.TEST"))
            .unwrap()
            .0,
        ADA_LOGIN
    );
    let l = &r.b.list(LINK_TABLE).unwrap()[0].1;
    assert_eq!(l["email"], ADA);
}

#[test]
fn the_login_is_derived_from_the_object_id_and_steps_past_a_taken_name() {
    let r = open_world();
    // Somebody else holds the 8-digit name already.
    user_with(&r.a, ADA_LOGIN, &["base.user"]);
    let (name, _) = sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    assert_eq!(name, "ms.0f0f0f0f1111");
    // The account that held the name is not touched or bound.
    assert_eq!(groups(&r, ADA_LOGIN), vec!["base.user"]);
    assert_eq!(r.b.list(LINK_TABLE).unwrap().len(), 1);
    // The same object id signs in to the same account again.
    assert_eq!(
        sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap().0,
        "ms.0f0f0f0f1111"
    );
    // Another object id gets its own.
    assert_eq!(
        sign_in(&r, &person(&r, BOB_OID, BOB)).unwrap().0,
        "ms.0b0b0b0b"
    );
}

// ---- the grant list ----------------------------------------------------------------------------

#[test]
fn adding_an_entry_gives_its_groups_at_once_to_the_governed_account() {
    let r = open_world();
    let (_, out) = sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    let (token, _) = session(&out);
    let done = grant(&r, ADA, &["sales.manager"]);
    assert_eq!(done["applied"][0]["user"], ADA_LOGIN);
    assert_eq!(done["applied"][0]["added"], json!(["sales.manager"]));
    // At once: the live session sees it on its next request, no sign-in needed.
    assert!(
        r.a.resolve(&token)
            .unwrap()
            .groups
            .contains("sales.manager")
    );
    assert_eq!(managed(&r, ADA_LOGIN), vec!["staff.user", "sales.manager"]);
    // An entry for an address nobody signed in with yet changes nothing now.
    let done = grant(&r, BOB, &["sales.manager"]);
    assert_eq!(done["applied"], json!([]));
    // ... and gives its groups at Bob's first sign-in.
    sign_in(&r, &person(&r, BOB_OID, BOB)).unwrap();
    assert_eq!(
        groups(&r, "ms.0b0b0b0b"),
        vec!["staff.user", "sales.manager"]
    );
    // Unknown groups are refused; the address is checked.
    assert!(
        r.a.operator_grant_set(ADA, &["no.such".into()], &known())
            .is_err()
    );
    assert!(
        r.a.operator_grant_set("not-an-address", &["base.user".into()], &known())
            .is_err()
    );
}

#[test]
fn removing_an_entry_takes_the_lists_groups_and_keeps_hand_grants() {
    let r = open_world();
    grant(&r, ADA, &["sales.manager", "base.user"]);
    let (_, out) = sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    // A session and an agent token of the account, resolved again after the entry goes.
    let (token, _) = session(&out);
    let owner = r.a.principal(ADA_LOGIN).unwrap();
    let agent =
        r.a.issue_agent_token_by_operator(&owner, &["sales.manager".into()], "bot", &known())
            .unwrap();
    assert!(r.a.resolve(&agent).unwrap().allows("sales.manager"));
    assert_eq!(
        groups(&r, ADA_LOGIN),
        vec!["staff.user", "sales.manager", "base.user"]
    );
    // An administrator takes base.user away by hand and gives it back by hand: a hand grant now.
    let g = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    r.a.operator_set_groups(ADA_LOGIN, &g(&["staff.user", "sales.manager"]), &known())
        .unwrap();
    r.a.operator_set_groups(
        ADA_LOGIN,
        &g(&["staff.user", "sales.manager", "base.user"]),
        &known(),
    )
    .unwrap();
    assert_eq!(managed(&r, ADA_LOGIN), vec!["staff.user", "sales.manager"]);
    let done = r.a.operator_grant_remove(ADA).unwrap();
    assert_eq!(done["applied"][0]["removed"], json!(["sales.manager"]));
    // The list's own group went, the hand grant stayed, the defaults stay.
    assert_eq!(groups(&r, ADA_LOGIN), vec!["staff.user", "base.user"]);
    assert_eq!(managed(&r, ADA_LOGIN), vec!["staff.user"]);
    // At once for the open session and the agent token: both read the account's groups now.
    let live = r.a.resolve(&token).unwrap();
    assert!(!live.groups.contains("sales.manager"));
    assert!(live.groups.contains("base.user"));
    assert!(!r.a.resolve(&agent).unwrap().allows("sales.manager"));
    assert!(r.a.operator_grant_remove(ADA).is_err(), "no entry any more");
    // A group held by hand and then listed stays a hand grant (no adopt rule): removing the entry
    // again does not take it.
    grant(&r, ADA, &["base.user"]);
    assert_eq!(managed(&r, ADA_LOGIN), vec!["staff.user"]);
    r.a.operator_grant_remove(ADA).unwrap();
    assert!(groups(&r, ADA_LOGIN).contains(&"base.user".to_string()));
}

#[test]
fn a_sign_in_applies_the_list() {
    let r = open_world();
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    // The list changed behind the code's back (a restore, another server): the next sign-in
    // applies it.
    let mut f = obop_storage::Fields::new();
    f.insert("email".into(), J::from(ADA));
    f.insert("groups".into(), json!(["sales.manager"]));
    r.b.insert(GRANT_TABLE, ADA, &f).unwrap();
    assert_eq!(groups(&r, ADA_LOGIN), vec!["staff.user"]);
    let (_, out) = sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    let (token, _) = session(&out);
    assert!(
        r.a.resolve(&token)
            .unwrap()
            .groups
            .contains("sales.manager")
    );
    // A line names the account and the actor of the sign-in.
    assert!(
        events(&r, "user_groups")
            .iter()
            .any(|(u, a, d)| u == ADA_LOGIN
                && a == SIGN_IN_ACTOR
                && d.contains("added sales.manager"))
    );
    // And when the entry is gone the next sign-in takes it away.
    r.b.delete(GRANT_TABLE, ADA).unwrap();
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    assert_eq!(groups(&r, ADA_LOGIN), vec!["staff.user"]);
}

#[test]
fn default_groups_go_to_every_governed_account_and_never_include_platform_admin() {
    let r = open_world();
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    sign_in(&r, &person(&r, BOB_OID, BOB)).unwrap();
    set_open(
        &r,
        SsoOpenChange {
            default_groups: Some(vec!["base.user".into()]),
            ..Default::default()
        },
    )
    .unwrap();
    // At once, for both.
    for u in [ADA_LOGIN, "ms.0b0b0b0b"] {
        assert_eq!(groups(&r, u), vec!["base.user"], "{u}");
    }
    let e = set_open(
        &r,
        SsoOpenChange {
            default_groups: Some(vec![ADMIN_GROUP.into()]),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(e.contains("not a default group"), "{e}");
    let e = set_open(
        &r,
        SsoOpenChange {
            default_groups: Some(vec!["no.such".into()]),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(e.contains("not a registered permission group"), "{e}");
}

// ---- administrators from the list -------------------------------------------------------------

#[test]
fn a_sign_in_that_grants_platform_admin_gives_a_working_session_at_once_with_trust_on() {
    // The instance asks a second factor of administrators.
    let r = open_world_with(enforcing());
    trust(&r, true);
    grant(&r, ADA, &[ADMIN_GROUP]);
    // The first sign-in makes the account, gives it platform.admin, and the session it gets is
    // whole: the change of groups (and of the epoch) inside the sign-in does not end it.
    let (name, out) = sign_in(
        &r,
        &person_with(&r, ADA_OID, ADA, |c| c["amr"] = json!(["pwd"])),
    )
    .unwrap();
    assert_eq!(name, ADA_LOGIN);
    let (token, limited) = session(&out);
    assert!(!limited, "a whole session, no obop second factor asked");
    let p = r.a.resolve(&token).unwrap();
    assert!(p.groups.contains(ADMIN_GROUP) && !p.mfa_limited);
    // The same for an account that exists and gets platform.admin at this sign-in.
    sign_in(&r, &person(&r, BOB_OID, BOB)).unwrap();
    let mut f = obop_storage::Fields::new();
    f.insert("email".into(), J::from(BOB));
    f.insert("groups".into(), json!([ADMIN_GROUP]));
    r.b.insert(GRANT_TABLE, BOB, &f).unwrap();
    let (_, out) = sign_in(&r, &person(&r, BOB_OID, BOB)).unwrap();
    let (token, limited) = session(&out);
    assert!(!limited);
    assert!(r.a.resolve(&token).unwrap().groups.contains(ADMIN_GROUP));
    let login = events(&r, "oidc_login");
    assert!(
        login
            .iter()
            .any(|(u, _, d)| u == ADA_LOGIN && d.contains("trust_idp_for_admins"))
    );
    // A later change of groups does not limit the trusted administrator's live session.
    grant(&r, ADA, &[ADMIN_GROUP, "sales.manager"]);
    let p = r.a.resolve(&token).unwrap();
    assert!(!p.mfa_limited);
}

#[test]
fn platform_admin_from_the_list_with_trust_off_is_limited_to_enrolment() {
    let r = open_world_with(enforcing());
    grant(&r, ADA, &[ADMIN_GROUP]);
    // Even with `mfa` in amr: the trust is the provider's setting alone.
    let (_, out) = sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    let (token, limited) = session(&out);
    assert!(limited, "limited to enrolment");
    assert!(r.a.resolve(&token).unwrap().mfa_limited);
    // Turning the trust on frees the live session at once; off limits it again.
    trust(&r, true);
    assert!(!r.a.resolve(&token).unwrap().mfa_limited);
    trust(&r, false);
    assert!(r.a.resolve(&token).unwrap().mfa_limited);
    // A Microsoft-only administrator made by hand keeps D91's rule: amr=mfa is its second
    // factor, whatever the trust says.
    user_with(&r.a, "carol", &["base.user"]);
    r.a.operator_sso_bind("carol", CAT_OID).unwrap();
    let id = person(&r, CAT_OID, "carol@elsewhere.test");
    sign_in(&r, &id).unwrap();
    r.a.operator_sso_only("carol", true).unwrap();
    r.a.operator_set_groups("carol", &[ADMIN_GROUP.to_string()], &known())
        .unwrap();
    let (_, out) = sign_in(&r, &person(&r, CAT_OID, "carol@elsewhere.test")).unwrap();
    assert!(!session(&out).1);
}

#[test]
fn an_administrator_from_the_list_is_not_a_local_or_break_glass_administrator() {
    let r = open_world_with(enforcing());
    trust(&r, true);
    grant(&r, ADA, &[ADMIN_GROUP]);
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    assert!(groups(&r, ADA_LOGIN).contains(&ADMIN_GROUP.to_string()));
    let status = r.a.operator_sso_status().unwrap();
    let bg: Vec<&str> = status["break_glass"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x.as_str())
        .collect();
    assert_eq!(bg, ["root1", "root2"]);
    // The local administrators stay protected: the last one is not demoted, disabled or
    // offboarded, though an administrator from the list exists.
    r.a.operator_set_disabled("root2", true).unwrap();
    let e = r.a.operator_set_groups("root1", &[], &known()).unwrap_err();
    assert!(e.contains("last enabled administrator"), "{e}");
    assert!(r.a.operator_set_disabled("root1", true).is_err());
    assert!(r.a.operator_offboard("root1", "").is_err());
    // A hand-bound account with a password that the list makes an administrator is not counted
    // as a local one either.
    user_with(&r.a, "dan", &["base.user"]);
    r.a.operator_sso_bind("dan", BOB_OID).unwrap();
    grant(&r, BOB, &[ADMIN_GROUP]);
    r.a.operator_set_disabled("root2", false).unwrap();
    sign_in(&r, &person(&r, BOB_OID, BOB)).unwrap();
    assert!(groups(&r, "dan").contains(&ADMIN_GROUP.to_string()));
    enrol(&r.a, "dan");
    let bg = r.a.operator_sso_status().unwrap()["break_glass"].clone();
    assert_eq!(bg, json!(["root1", "root2"]));
    r.a.operator_set_disabled("root2", true).unwrap();
    assert!(r.a.operator_set_groups("root1", &[], &known()).is_err());
    // Nor by the guard of the last second factors: root1 is the one break-glass administrator
    // left, so its factor is guarded, and dan's (a password and an app, but its platform.admin
    // comes from the list) is not.
    assert!(r.a.break_glass_shortfall("root1").unwrap().is_some());
    assert_eq!(r.a.break_glass_shortfall("dan").unwrap(), None);
    // Taking platform.admin away by the list is never refused by the last-administrator rule.
    r.a.operator_grant_remove(ADA).unwrap();
    assert!(!groups(&r, ADA_LOGIN).contains(&ADMIN_GROUP.to_string()));
}

#[test]
fn platform_admin_is_held_back_while_too_few_break_glass_administrators_remain() {
    let r = open_world();
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    // One of the two break-glass administrators goes (the operator is warned, not stopped).
    r.a.operator_set_disabled("root2", true).unwrap();
    let done = grant(&r, ADA, &[ADMIN_GROUP, "sales.manager"]);
    assert_eq!(done["applied"][0]["held"], json!([ADMIN_GROUP]));
    assert_eq!(groups(&r, ADA_LOGIN), vec!["staff.user", "sales.manager"]);
    assert!(
        events(&r, "user_groups")
            .iter()
            .any(|(u, _, d)| u == ADA_LOGIN && d.contains("held back: platform.admin"))
    );
    // No new account is made while fewer than two remain.
    let e = refused(sign_in(&r, &person(&r, BOB_OID, BOB)));
    assert!(e.contains("fewer than 2 administrators"), "{e}");
    // Two again: `apply` gives what was held.
    r.a.operator_set_disabled("root2", false).unwrap();
    let done = r.a.operator_grants_apply().unwrap();
    assert_eq!(done["applied"][0]["added"], json!([ADMIN_GROUP]));
    assert!(groups(&r, ADA_LOGIN).contains(&ADMIN_GROUP.to_string()));
}

#[test]
fn the_open_sign_in_is_switched_on_only_with_two_break_glass_administrators() {
    let r = rig_with(AuthConfig::insecure_dev());
    user_with(&r.a, "root1", &[ADMIN_GROUP]);
    enrol(&r.a, "root1");
    let on = SsoOpenChange {
        auto_create: Some(true),
        ..Default::default()
    };
    // No provider yet.
    assert!(
        set_open(&r, on.clone())
            .unwrap_err()
            .contains("configure the provider")
    );
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    let e = set_open(&r, on.clone()).unwrap_err();
    assert!(e.contains("at least 2 administrators"), "{e}");
    // An administrator without a second factor does not count.
    user_with(&r.a, "root2", &[ADMIN_GROUP]);
    assert!(set_open(&r, on.clone()).is_err());
    enrol(&r.a, "root2");
    let s = set_open(&r, on).unwrap();
    assert_eq!(s["auto_create"], true);
    // Bad domains are refused, and the settings are read back.
    let e = set_open(
        &r,
        SsoOpenChange {
            allowed_domains: Some(vec!["not a domain".into()]),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(e.contains("is not a domain"), "{e}");
    let s = set_open(
        &r,
        SsoOpenChange {
            allowed_domains: Some(vec!["Example.TEST".into(), "@example.org".into()]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s["allowed_domains"], json!(["example.test", "example.org"]));
    let p = &r.a.operator_sso_status().unwrap()["provider"];
    assert_eq!(p["auto_create"], true);
    assert_eq!(p["allowed_domains"], json!(["example.test", "example.org"]));
    // A configure of the provider keeps the open settings.
    r.a.operator_sso_configure(TENANT, CLIENT, None, None)
        .unwrap();
    assert_eq!(
        r.a.operator_sso_status().unwrap()["provider"]["auto_create"],
        true
    );
}

// ---- the number of local administrators (OBOP_SSO_BREAK_GLASS_MIN) -----------------------------

#[test]
fn the_break_glass_number_is_two_unless_the_setting_is_a_whole_number() {
    // Unset, empty, not a number, negative and a number too large to hold: the rule stays.
    for v in [
        None,
        Some(""),
        Some("   "),
        Some("two"),
        Some("2.0"),
        Some("-1"),
        Some("-0"),
        Some("99999999999999999999999999"),
    ] {
        assert_eq!(break_glass_min_from(v), 2, "{v:?}");
    }
    for (v, n) in [("0", 0), ("1", 1), ("3", 3), (" 3\n", 3)] {
        assert_eq!(break_glass_min_from(Some(v)), n, "{v:?}");
    }
    assert_eq!(BREAK_GLASS_MIN, 2);
    // A test rig takes the default, not the environment of whoever runs the tests.
    assert_eq!(rig_with(AuthConfig::insecure_dev()).a.break_glass_min(), 2);
}

#[test]
fn with_a_number_of_zero_the_open_sign_in_needs_no_local_administrator() {
    // Administrators must have a second factor here: `trust_idp_for_admins` is what spares the
    // administrator from the list an obop one, as with any number.
    let r = rig_with(enforcing());
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    let on = SsoOpenChange {
        auto_create: Some(true),
        allowed_domains: Some(vec!["example.test".into()]),
        default_groups: Some(vec!["staff.user".into()]),
        trust_idp_for_admins: Some(true),
    };
    let e = set_open(&r, on.clone()).unwrap_err();
    assert!(e.contains("at least 2 administrators"), "{e}");
    r.a.set_break_glass_min_for_test(0);
    assert_eq!(set_open(&r, on).unwrap()["auto_create"], true);
    // The first sign-in makes a Microsoft-only account with platform.admin and a whole session.
    grant(&r, ADA, &[ADMIN_GROUP]);
    let (name, out) = sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    assert_eq!(name, ADA_LOGIN);
    let (token, limited) = session(&out);
    assert!(!limited);
    let p = r.a.resolve(&token).unwrap();
    assert!(p.groups.contains(ADMIN_GROUP) && !p.mfa_limited);
    // An entry added later gives it at once to an account that exists.
    sign_in(&r, &person(&r, BOB_OID, BOB)).unwrap();
    let done = grant(&r, BOB, &[ADMIN_GROUP]);
    assert_eq!(done["applied"][0]["added"], json!([ADMIN_GROUP]));
    assert_eq!(done["applied"][0]["held"], json!([]));
    // There is no local administrator, and that is enough.
    let s = r.a.operator_sso_status().unwrap();
    assert_eq!(s["break_glass"], json!([]));
    assert_eq!(s["break_glass_enough"], true);
    assert_eq!(s["break_glass_min"], 0);
    assert_eq!(accounts(&r), 2);
    assert!(
        r.b.list("auth_user")
            .unwrap()
            .iter()
            .all(|(_, u)| u["sso_only"] == true)
    );
}

#[test]
fn with_a_number_of_zero_the_list_never_takes_the_last_administrator() {
    let r = rig_with(enforcing());
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    r.a.set_break_glass_min_for_test(0);
    set_open(
        &r,
        SsoOpenChange {
            auto_create: Some(true),
            allowed_domains: Some(vec!["example.test".into()]),
            default_groups: Some(vec!["staff.user".into()]),
            trust_idp_for_admins: Some(true),
        },
    )
    .unwrap();
    let is_admin = |u: &str| groups(&r, u).contains(&ADMIN_GROUP.to_string());
    grant(&r, ADA, &[ADMIN_GROUP]);
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    // The only administrator keeps the role when its entry is replaced, removed or left out of
    // an imported file, and at a sign-in whose address is no longer admitted.
    grant(&r, ADA, &["sales.manager"]);
    assert!(is_admin(ADA_LOGIN));
    r.a.operator_grant_remove(ADA).unwrap();
    assert!(is_admin(ADA_LOGIN));
    r.a.operator_grants_import(&[], &known(), false).unwrap();
    assert!(is_admin(ADA_LOGIN));
    set_open(
        &r,
        SsoOpenChange {
            allowed_domains: Some(vec!["mistyped.test".into()]),
            ..Default::default()
        },
    )
    .unwrap();
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    assert!(is_admin(ADA_LOGIN));
    assert!(events(&r, "user_groups").iter().any(|(_, _, d)| {
        d.contains("(a sign-in)") && d.contains("the last enabled administrator keeps it")
    }));
    // It stays a role of the list: with a second administrator the next apply takes it away.
    set_open(
        &r,
        SsoOpenChange {
            allowed_domains: Some(vec!["example.test".into()]),
            ..Default::default()
        },
    )
    .unwrap();
    // The address is recorded again at a sign-in that admits it.
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    assert!(is_admin(ADA_LOGIN));
    grant(&r, BOB, &[ADMIN_GROUP]);
    sign_in(&r, &person(&r, BOB_OID, BOB)).unwrap();
    r.a.operator_grants_apply().unwrap();
    assert!(!is_admin(ADA_LOGIN));
    let bob =
        r.b.list("auth_user")
            .unwrap()
            .into_iter()
            .map(|(n, _)| n)
            .find(|n| n != ADA_LOGIN)
            .unwrap();
    assert!(is_admin(&bob));
    // Now that one is the last.
    r.a.operator_grant_remove(BOB).unwrap();
    assert!(is_admin(&bob));
    // An imported file that moves the role leaves it with the new holder only, in either
    // direction (so whichever account is looked at first).
    let row = |email: &str| SsoGrantRow {
        line: 2,
        email: email.into(),
        groups: vec![ADMIN_GROUP.to_string()],
    };
    r.a.operator_grants_import(&[row(ADA)], &known(), false)
        .unwrap();
    assert!(is_admin(ADA_LOGIN) && !is_admin(&bob));
    r.a.operator_grants_import(&[row(BOB)], &known(), false)
        .unwrap();
    assert!(!is_admin(ADA_LOGIN) && is_admin(&bob));
    // So does a sign-in that takes the address of the only administrator.
    r.a.operator_grants_import(&[row(ADA)], &known(), false)
        .unwrap();
    assert!(is_admin(ADA_LOGIN) && !is_admin(&bob));
    sign_in(&r, &person(&r, BOB_OID, ADA)).unwrap();
    assert!(!is_admin(ADA_LOGIN) && is_admin(&bob));
}

/// `solo`, an administrator with a password and an app, and two who sign in with Microsoft only:
/// `boss`, made so by hand, and the one the grant list made (`ADA_LOGIN`). Only a number of 0 (or
/// 1) lets `boss` be made Microsoft-only beside one local administrator. The number is left at 0.
fn solo_and_two_microsoft_only_administrators() -> Rig {
    let r = rig_with(AuthConfig::insecure_dev());
    user_with(&r.a, "solo", &[ADMIN_GROUP]);
    enrol(&r.a, "solo");
    user_with(&r.a, "boss", &[ADMIN_GROUP]);
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    r.a.operator_sso_bind("boss", BOB_OID).unwrap();
    sign_in(&r, &person(&r, BOB_OID, "boss@elsewhere.test")).unwrap();
    let e = r.a.operator_sso_only("boss", true).unwrap_err();
    assert!(e.contains("at least 2 other enabled administrators"), "{e}");
    r.a.set_break_glass_min_for_test(0);
    r.a.operator_sso_only("boss", true).unwrap();
    set_open(
        &r,
        SsoOpenChange {
            auto_create: Some(true),
            allowed_domains: Some(vec!["example.test".into()]),
            default_groups: None,
            trust_idp_for_admins: Some(true),
        },
    )
    .unwrap();
    grant(&r, ADA, &[ADMIN_GROUP]);
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    r
}

#[test]
fn with_zero_the_last_local_administrator_goes_once_any_other_administrator_remains() {
    let r = solo_and_two_microsoft_only_administrators();
    let actor = admin("boss");
    let to_base = ["base.user".to_string()];
    // With 2 the administrators who sign in with Microsoft only do not count, as before.
    r.a.set_break_glass_min_for_test(2);
    for refusal in [
        r.a.set_user_disabled(&actor, "solo", true),
        r.a.offboard_user(&actor, "solo", "").map(|_| ()),
        r.a.set_user_groups(&actor, "solo", &to_base, &known())
            .map(|_| ()),
    ] {
        let m = format!("{:?}", refusal.unwrap_err());
        assert!(
            m.contains("last enabled administrator") && m.contains("not counted"),
            "{m}"
        );
    }
    // With 0 each of them is allowed.
    r.a.set_break_glass_min_for_test(0);
    r.a.set_user_groups(&actor, "solo", &to_base, &known())
        .unwrap();
    assert!(!groups(&r, "solo").contains(&ADMIN_GROUP.to_string()));
    r.a.set_user_groups(&actor, "solo", &[ADMIN_GROUP.to_string()], &known())
        .unwrap();
    r.a.set_user_disabled(&actor, "solo", true).unwrap();
    r.a.set_user_disabled(&actor, "solo", false).unwrap();
    r.a.offboard_user(&actor, "solo", "left").unwrap();
    // Two are left, one made Microsoft-only by hand and one from the grant list, and each counts
    // for the other...
    r.a.operator_set_disabled("boss", true).unwrap();
    // ...and the last enabled administrator of all stays, whoever asks.
    for refusal in [
        r.a.set_user_disabled(&actor, ADA_LOGIN, true),
        r.a.offboard_user(&actor, ADA_LOGIN, "").map(|_| ()),
        r.a.set_user_groups(&actor, ADA_LOGIN, &to_base, &known())
            .map(|_| ()),
    ] {
        let m = format!("{:?}", refusal.unwrap_err());
        assert!(
            m.contains("last enabled administrator") && !m.contains("not counted"),
            "{m}"
        );
    }
    let e = r.a.operator_set_disabled(ADA_LOGIN, true).unwrap_err();
    assert!(e.contains("last enabled administrator"), "{e}");
    assert!(r.a.operator_offboard(ADA_LOGIN, "").is_err());
    assert!(
        r.a.operator_set_groups(ADA_LOGIN, &to_base, &known())
            .is_err()
    );
    assert!(groups(&r, ADA_LOGIN).contains(&ADMIN_GROUP.to_string()));
    // The one that was disabled counts again once it is enabled.
    r.a.operator_set_disabled("boss", false).unwrap();
    r.a.operator_set_disabled(ADA_LOGIN, true).unwrap();
}

#[test]
fn an_administrator_without_a_password_counts_only_with_a_number_of_zero() {
    let r = rig_with(AuthConfig::insecure_dev());
    for n in ["solo", "gina"] {
        user_with(&r.a, n, &[ADMIN_GROUP]);
    }
    // As an account is that has no password and signs in with Google (D125).
    without_password(&r, "gina");
    connected_to_google(&r, "gina");

    let e = r.a.operator_set_disabled("solo", true).unwrap_err();
    assert!(e.contains("last enabled administrator"), "{e}");

    r.a.set_break_glass_min_for_test(0);
    r.a.operator_set_disabled("solo", true).unwrap();
    // ...and now that account is the last one, and stays.
    let to_base = ["base.user".to_string()];
    for refusal in [
        r.a.operator_set_disabled("gina", true),
        r.a.operator_offboard("gina", "").map(|_| ()),
        r.a.operator_set_groups("gina", &to_base, &known())
            .map(|_| ()),
    ] {
        let m = refusal.unwrap_err();
        assert!(m.contains("last enabled administrator"), "{m}");
    }
    assert!(groups(&r, "gina").contains(&ADMIN_GROUP.to_string()));
}

/// `name` as an account is that has no password of its own.
fn without_password(r: &Rig, name: &str) {
    let mut f = obop_storage::Fields::new();
    f.insert("password_hash".into(), J::Null);
    f.insert("passwordless".into(), J::Bool(true));
    assert!(r.b.update("auth_user", name, &f).unwrap());
}

/// Connect `user` to a Google account as the first Google sign-in leaves it (D125): the client on,
/// and the binding pinned to Google's `sub`.
fn connected_to_google(r: &Rig, user: &str) {
    r.a.operator_google_configure(&GoogleSsoChange {
        client_secret: Some(SECRET.into()),
        enabled: Some(true),
        ..GoogleSsoChange::of("123-abc.apps.googleusercontent.com")
    })
    .unwrap();
    let mut l = obop_storage::Fields::new();
    l.insert("user".into(), J::from(user));
    l.insert("sub".into(), J::from(format!("of-{user}")));
    l.insert("email".into(), J::from(format!("{user}@example.test")));
    r.b.insert(GOOGLE_LINK_TABLE, &format!("sub:of-{user}"), &l)
        .unwrap();
}

/// A number of 0, the open sign-in on with its trust, and no account yet.
fn zero_and_open() -> Rig {
    let r = rig_with(AuthConfig::insecure_dev());
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    r.a.set_break_glass_min_for_test(0);
    set_open(
        &r,
        SsoOpenChange {
            auto_create: Some(true),
            allowed_domains: Some(vec!["example.test".into()]),
            default_groups: None,
            trust_idp_for_admins: Some(true),
        },
    )
    .unwrap();
    r
}

/// The one administrator of an instance, made by the open sign-in and so without a password, with
/// "Microsoft only" turned off again: the binding is its only way in.
fn only_administrator_with_no_password() -> Rig {
    let r = zero_and_open();
    grant(&r, ADA, &[ADMIN_GROUP]);
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    r.a.operator_sso_only(ADA_LOGIN, false).unwrap();
    r
}

#[test]
fn with_zero_the_binding_that_is_the_last_administrators_only_way_in_stays() {
    let r = only_administrator_with_no_password();
    // The account itself, another administrator's call and the command line: all refused.
    for actor in [ADA_LOGIN, "somebody"] {
        let refusal = sso(&r).unbind(&admin(actor), ADA_LOGIN);
        let m = format!("{:?}", refusal.unwrap_err());
        assert!(m.contains("no way to sign in afterwards"), "{m}");
    }
    let e = r.a.operator_sso_unbind(ADA_LOGIN).unwrap_err();
    assert!(e.contains("no other administrator can sign in"), "{e}");
    assert_eq!(r.b.list(LINK_TABLE).unwrap().len(), 1);
    // With an administrator who has a password beside it, one's own way in still stays...
    user_with(&r.a, "root", &[ADMIN_GROUP]);
    let refusal = sso(&r).unbind(&admin(ADA_LOGIN), ADA_LOGIN);
    let m = format!("{:?}", refusal.unwrap_err());
    assert!(m.contains("your own account"), "{m}");
    // ...the People list says who has no password...
    let users = r.a.users(&admin("root")).unwrap();
    let has = |name: &str| {
        users["users"]
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["name"] == name)
            .unwrap()["has_password"]
            .clone()
    };
    assert_eq!((has(ADA_LOGIN), has("root")), (json!(false), json!(true)));
    // ...and the other one may remove it.
    sso(&r).unbind(&admin("root"), ADA_LOGIN).unwrap();

    // With 2, the default, nothing is asked here, as before.
    let r = only_administrator_with_no_password();
    r.a.set_break_glass_min_for_test(2);
    r.a.operator_sso_unbind(ADA_LOGIN).unwrap();
}

#[test]
fn with_zero_the_google_connection_that_is_the_last_way_in_stays() {
    let r = rig_with(AuthConfig::insecure_dev());
    user_with(&r.a, "gina", &[ADMIN_GROUP]);
    without_password(&r, "gina");
    connected_to_google(&r, "gina");
    r.a.set_break_glass_min_for_test(0);
    let e = r.a.operator_google_unbind("gina").unwrap_err();
    assert!(e.contains("no way to sign in afterwards"), "{e}");
    user_with(&r.a, "root", &[ADMIN_GROUP]);
    r.a.operator_google_unbind("gina").unwrap();
}

#[test]
fn with_zero_an_administrator_nobody_can_sign_in_to_does_not_count() {
    let r = only_administrator_with_no_password();
    // Another account with platform.admin and no way in: no password, binding or connection.
    user_with(&r.a, "ghost", &[ADMIN_GROUP]);
    without_password(&r, "ghost");
    // The list does not take the role from the one somebody can sign in to, and says so.
    let done = r.a.operator_grant_remove(ADA).unwrap();
    assert_eq!(done["applied"][0]["kept"], json!([ADMIN_GROUP]));
    assert_eq!(done["applied"][0]["removed"], json!([]));
    assert!(groups(&r, ADA_LOGIN).contains(&ADMIN_GROUP.to_string()));
    // Nor may that one be disabled, offboarded or taken out of the group.
    let to_base = ["base.user".to_string()];
    for refusal in [
        r.a.operator_set_disabled(ADA_LOGIN, true),
        r.a.operator_offboard(ADA_LOGIN, "").map(|_| ()),
        r.a.operator_set_groups(ADA_LOGIN, &to_base, &known())
            .map(|_| ()),
    ] {
        let m = refusal.unwrap_err();
        assert!(
            m.contains("last enabled administrator") && m.contains("no way to sign in"),
            "{m}"
        );
    }
    // With a temporary password the other one can be signed in to, and counts.
    r.a.reset_user_password(&admin(ADA_LOGIN), "ghost", "a temporary passphrase")
        .unwrap();
    r.a.operator_set_disabled(ADA_LOGIN, true).unwrap();
}

#[test]
fn with_zero_a_microsoft_only_administrator_counts_while_the_provider_is_on() {
    let r = solo_and_two_microsoft_only_administrators();
    r.a.operator_sso_configure(TENANT, CLIENT, None, Some(false))
        .unwrap();
    let e = r.a.operator_set_disabled("solo", true).unwrap_err();
    assert!(e.contains("last enabled administrator"), "{e}");
    r.a.operator_sso_configure(TENANT, CLIENT, None, Some(true))
        .unwrap();
    r.a.operator_set_disabled("solo", true).unwrap();
}

#[test]
fn with_zero_a_kept_role_goes_when_another_administrator_signs_in() {
    // The role moves to somebody who has no account yet: ada keeps it until that one is there.
    let r = zero_and_open();
    let is_admin = |u: &str| groups(&r, u).contains(&ADMIN_GROUP.to_string());
    grant(&r, ADA, &[ADMIN_GROUP]);
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    grant(&r, BOB, &[ADMIN_GROUP]);
    let done = r.a.operator_grant_remove(ADA).unwrap();
    assert_eq!(done["applied"][0]["kept"], json!([ADMIN_GROUP]));
    assert!(is_admin(ADA_LOGIN));
    let (bob, _) = sign_in(&r, &person(&r, BOB_OID, BOB)).unwrap();
    assert!(is_admin(&bob));
    assert!(!is_admin(ADA_LOGIN), "the list no longer names ada");
    assert!(events(&r, "user_groups").iter().any(|(user, _, d)| {
        user == ADA_LOGIN && d.contains("another administrator signed in")
    }));

    // The same when the other one has an account already, and only signs in.
    let r = zero_and_open();
    let is_admin = |u: &str| groups(&r, u).contains(&ADMIN_GROUP.to_string());
    grant(&r, ADA, &[ADMIN_GROUP]);
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    let (bob, _) = sign_in(&r, &person(&r, BOB_OID, BOB)).unwrap();
    r.a.operator_grant_remove(ADA).unwrap();
    grant(&r, BOB, &[ADMIN_GROUP]);
    assert!(is_admin(ADA_LOGIN) && is_admin(&bob));
    sign_in(&r, &person(&r, BOB_OID, BOB)).unwrap();
    assert!(!is_admin(ADA_LOGIN) && is_admin(&bob));
}

#[test]
fn with_zero_no_change_is_refused_for_the_way_in_without_microsoft() {
    // Two local administrators and one Microsoft-only account: with 2, whatever takes a local
    // sign-in away from one of them is refused.
    let r = world_with(AuthConfig::insecure_dev());
    user_with(&r.a, "ada", &["base.user"]);
    r.a.operator_sso_bind("ada", ADA_OID).unwrap();
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    r.a.operator_sso_only("ada", true).unwrap();
    let root = admin("root1");
    let to_base = ["base.user".to_string()];
    for refusal in [
        r.a.set_user_disabled(&root, "root2", true),
        r.a.offboard_user(&root, "root2", "").map(|_| ()),
        r.a.set_user_groups(&root, "root2", &to_base, &known())
            .map(|_| ()),
        r.a.admin_reset(&root, "root2"),
    ] {
        let m = format!("{:?}", refusal.unwrap_err());
        assert!(m.contains("fewer than 2"), "{m}");
    }
    // With 0 none is. The guard of the second factors (an app or a passkey) is the same one.
    r.a.set_break_glass_min_for_test(0);
    assert_eq!(r.a.break_glass_shortfall("root2").unwrap(), None);
    r.a.admin_reset(&root, "root2").unwrap();
    r.a.set_user_groups(&root, "root2", &to_base, &known())
        .unwrap();
    r.a.set_user_groups(&root, "root2", &[ADMIN_GROUP.to_string()], &known())
        .unwrap();
    r.a.set_user_disabled(&root, "root2", true).unwrap();
    r.a.set_user_disabled(&root, "root2", false).unwrap();
    r.a.offboard_user(&root, "root2", "").unwrap();
    // Nor is the operator warned.
    r.a.operator_reset_mfa("root1").unwrap();
    for kind in ["reset", "user_disable", "user_offboard", "user_groups"] {
        let lines = events(&r, kind);
        assert!(!lines.is_empty(), "{kind}");
        assert!(
            lines.iter().all(|(_, _, d)| !d.contains("WARNING")),
            "{lines:?}"
        );
    }
}

#[test]
fn another_number_behaves_as_two_did() {
    let r = world_with(AuthConfig::insecure_dev());
    r.a.set_break_glass_min_for_test(3);
    let on = SsoOpenChange {
        auto_create: Some(true),
        allowed_domains: Some(vec!["example.test".into()]),
        ..Default::default()
    };
    let e = set_open(&r, on.clone()).unwrap_err();
    assert!(
        e.contains("at least 3 administrators") && e.contains("there are 2 now"),
        "{e}"
    );
    assert_eq!(
        r.a.operator_sso_status().unwrap()["break_glass_enough"],
        false
    );
    assert_eq!(r.a.operator_sso_status().unwrap()["break_glass_min"], 3);
    user_with(&r.a, "root3", &[ADMIN_GROUP]);
    enrol(&r.a, "root3");
    set_open(&r, on).unwrap();
    assert_eq!(
        r.a.operator_sso_status().unwrap()["break_glass_enough"],
        true
    );
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    // One of the three goes (the operator is warned, not stopped): the platform.admin of the list
    // is held back and no account is made.
    r.a.operator_set_disabled("root3", true).unwrap();
    assert!(
        events(&r, "user_disable")
            .iter()
            .any(|(_, _, d)| d.contains("WARNING") && d.contains("fewer than 3"))
    );
    let done = grant(&r, ADA, &[ADMIN_GROUP]);
    assert_eq!(done["applied"][0]["held"], json!([ADMIN_GROUP]));
    assert!(
        events(&r, "user_groups")
            .iter()
            .any(|(_, _, d)| d.contains("at least 3 administrators"))
    );
    let e = refused(sign_in(&r, &person(&r, BOB_OID, BOB)));
    assert!(
        e.contains("fewer than 3 administrators") && e.contains("(2 now)"),
        "{e}"
    );
    // An account is made Microsoft-only only with three others.
    user_with(&r.a, "carol", &["base.user"]);
    r.a.operator_sso_bind("carol", CAT_OID).unwrap();
    sign_in(&r, &person(&r, CAT_OID, "carol@elsewhere.test")).unwrap();
    let e = r.a.operator_sso_only("carol", true).unwrap_err();
    assert!(e.contains("at least 3 other enabled administrators"), "{e}");
    r.a.operator_set_disabled("root3", false).unwrap();
    r.a.operator_sso_only("carol", true).unwrap();
    // And a request that would leave two is refused.
    let refusal = r.a.set_user_disabled(&admin("root1"), "root2", true);
    let m = format!("{:?}", refusal.unwrap_err());
    assert!(m.contains("fewer than 3"), "{m}");
}

// ---- the file form, the log, the address ------------------------------------------------------------

#[test]
fn import_replaces_the_list_checks_every_row_first_and_export_reads_back() {
    let r = open_world();
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    grant(&r, ADA, &["sales.manager"]);
    grant(&r, "old@example.test", &["base.user"]);
    let row = |line: usize, e: &str, g: &[&str]| SsoGrantRow {
        line,
        email: e.into(),
        groups: g.iter().map(|s| s.to_string()).collect(),
    };
    // One bad row (an unknown group, an address twice, not an address) changes nothing.
    for bad in [
        vec![row(2, ADA, &["base.user"]), row(3, BOB, &["no.such"])],
        vec![
            row(2, ADA, &["base.user"]),
            row(3, "ADA@example.test", &["base.user"]),
        ],
        vec![row(2, "nobody", &["base.user"])],
    ] {
        let e =
            r.a.operator_grants_import(&bad, &known(), false)
                .unwrap_err();
        assert!(e.contains("nothing was changed"), "{e}");
    }
    assert_eq!(groups(&r, ADA_LOGIN), vec!["staff.user", "sales.manager"]);
    // A dry run says what would change and changes nothing.
    let rows = vec![row(2, ADA, &["base.user"]), row(3, BOB, &["sales.manager"])];
    let d = r.a.operator_grants_import(&rows, &known(), true).unwrap();
    assert_eq!(d["added"], json!([BOB]));
    assert_eq!(d["changed"], json!([ADA]));
    assert_eq!(d["removed"], json!(["old@example.test"]));
    assert_eq!(groups(&r, ADA_LOGIN), vec!["staff.user", "sales.manager"]);
    // The real run replaces the list and applies it at once.
    r.a.operator_grants_import(&rows, &known(), false).unwrap();
    assert_eq!(groups(&r, ADA_LOGIN), vec!["staff.user", "base.user"]);
    let list = r.a.operator_grants().unwrap();
    let emails: Vec<&str> = list["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["email"].as_str().unwrap())
        .collect();
    assert_eq!(emails, [ADA, BOB]);
    assert_eq!(list["entries"][0]["accounts"], json!([ADA_LOGIN]));
    // The import is one line in the log.
    assert!(
        events(&r, "oidc_provider_configured")
            .iter()
            .any(|(_, a, d)| a == "operator"
                && d.contains(
                    "grant list replaced from a file: 2 entries (1 added, 1 changed, 1 removed)"
                ))
    );
}

#[test]
fn an_import_the_store_refuses_half_way_leaves_the_old_list_whole() {
    let (r, flaky) = crate::admin_tests::flaky_rig();
    for n in ["root1", "root2"] {
        user_with(&r.a, n, &[ADMIN_GROUP]);
        enrol(&r.a, n);
    }
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    set_open(
        &r,
        SsoOpenChange {
            auto_create: Some(true),
            allowed_domains: Some(vec!["example.test".into()]),
            ..Default::default()
        },
    )
    .unwrap();
    grant(&r, ADA, &["sales.manager"]);
    grant(&r, BOB, &["base.user"]);
    grant(&r, "old@example.test", &["base.user"]);
    let before = r.a.operator_grants().unwrap()["entries"].clone();
    // A delete, a change and an addition: one batch, refused by the store.
    let rows = vec![
        SsoGrantRow {
            line: 2,
            email: ADA.into(),
            groups: vec!["base.user".into()],
        },
        SsoGrantRow {
            line: 3,
            email: BOB.into(),
            groups: vec!["base.user".into()],
        },
        SsoGrantRow {
            line: 4,
            email: "new@example.test".into(),
            groups: vec!["staff.user".into()],
        },
    ];
    flaky.refuse_applies(1);
    assert!(r.a.operator_grants_import(&rows, &known(), false).is_err());
    assert_eq!(r.a.operator_grants().unwrap()["entries"], before);
    // The repeat replaces the list.
    let done = r.a.operator_grants_import(&rows, &known(), false).unwrap();
    assert_eq!(done["removed"], json!(["old@example.test"]));
    let after = r.a.operator_grants().unwrap();
    let emails: Vec<&str> = after["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["email"].as_str().unwrap())
        .collect();
    assert_eq!(emails, [ADA, BOB, "new@example.test"]);
}

#[test]
fn the_lines_of_the_log_name_the_account_and_never_the_token() {
    let r = open_world();
    let s = StandIn::new();
    let mut c = StandIn::claims(AUTHORITY, TENANT, CLIENT, NONCE, ADA_OID, r.a.now());
    c["preferred_username"] = json!(ADA);
    let token = s.token(&c);
    let id = sso(&r).verify(&token, s.jwks().as_bytes(), NONCE).unwrap();
    grant(&r, ADA, &["sales.manager"]);
    sign_in(&r, &id).unwrap();
    refused(sign_in(&r, &person(&r, BOB_OID, "bob@elsewhere.test")));
    r.a.operator_grant_remove(ADA).unwrap();
    let sig = token.rsplit('.').next().unwrap();
    for (_, f) in r.b.list(EVENT_TABLE).unwrap() {
        let text = J::Object(f.clone()).to_string();
        assert!(
            !text.contains(sig) && !text.contains(&token[..40]),
            "a token in the log: {text}"
        );
        assert!(!text.contains(NONCE), "the nonce in the log: {text}");
        // The lines about the account's groups name the account and not its address.
        if f["kind"] == "user_groups" {
            assert!(!text.contains(ADA), "{text}");
            assert_eq!(f["user"], ADA_LOGIN);
        }
    }
    // The list change names who changed what.
    assert!(
        events(&r, "oidc_provider_configured")
            .iter()
            .any(|(_, a, d)| a == "operator"
                && d.contains(&format!("grant list: {ADA} grants sales.manager")))
    );
    // The `Debug` form of an identity keeps the address out.
    assert!(!format!("{id:?}").contains(ADA));
}

#[test]
fn a_hand_bound_account_is_governed_after_its_first_open_sign_in_and_unbound_accounts_never_are() {
    let r = open_world();
    user_with(&r.a, "ada", &["base.user"]);
    r.a.operator_sso_bind("ada", ADA_OID).unwrap();
    // Not governed before its first open sign-in: a list change does not reach it.
    grant(&r, ADA, &["sales.manager"]);
    assert_eq!(groups(&r, "ada"), vec!["base.user"]);
    // The sign-in records the address and applies the list and the defaults; the hand grant stays.
    let (name, _) = sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    assert_eq!(name, "ada");
    assert_eq!(
        groups(&r, "ada"),
        vec!["base.user", "staff.user", "sales.manager"]
    );
    assert_eq!(managed(&r, "ada"), vec!["staff.user", "sales.manager"]);
    // The break-glass administrators and every account without a binding are never touched.
    grant(&r, "root1@example.test", &["sales.manager"]);
    r.a.operator_grants_apply().unwrap();
    assert_eq!(groups(&r, "root1"), vec![ADMIN_GROUP]);
    assert!(managed(&r, "root1").is_empty());
    // A hand-bound account whose token is not admitted stays as it was.
    user_with(&r.a, "bob", &["base.user"]);
    r.a.operator_sso_bind("bob", BOB_OID).unwrap();
    sign_in(&r, &person(&r, BOB_OID, "bob@elsewhere.test")).unwrap();
    assert_eq!(groups(&r, "bob"), vec!["base.user"]);
}

#[test]
fn an_address_belongs_to_the_last_identity_that_signed_in_with_it() {
    let r = open_world();
    grant(&r, ADA, &["sales.manager"]);
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    assert!(groups(&r, ADA_LOGIN).contains(&"sales.manager".to_string()));
    // The directory gives the sign-in name to another person (a new object id).
    sign_in(&r, &person(&r, CAT_OID, ADA)).unwrap();
    assert!(groups(&r, "ms.0c0c0c0c").contains(&"sales.manager".to_string()));
    // The first account lost the address and what the list gave by it; it keeps the defaults.
    assert_eq!(groups(&r, ADA_LOGIN), vec!["staff.user"]);
    let lists = r.a.operator_grants().unwrap();
    assert_eq!(lists["entries"][0]["accounts"], json!(["ms.0c0c0c0c"]));
}

#[test]
fn a_list_change_racing_a_sign_in_ends_that_sign_in_cleanly() {
    let r = open_world();
    sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap();
    let code = sso(&r).begin(&person(&r, ADA_OID, ADA), BINDER).unwrap();
    // Between the callback and the exchange the list gives the account a group.
    grant(&r, ADA, &["sales.manager"]);
    assert!(matches!(
        sso(&r).exchange(&code, BINDER),
        Err(MfaError::Expired)
    ));
    assert!(
        events(&r, "oidc_refused")
            .iter()
            .any(|(_, _, d)| d.contains("credentials of the account changed"))
    );
    // A fresh sign-in works.
    session(&sign_in(&r, &person(&r, ADA_OID, ADA)).unwrap().1);
}

#[test]
fn the_phone_sign_in_makes_the_account_too() {
    let r = open_world();
    let f = sso(&r).sign_in_for_flow(&person(&r, ADA_OID, ADA)).unwrap();
    assert_eq!(f.user, ADA_LOGIN);
    session(&f.outcome);
    let stored = r.b.get("auth_user", ADA_LOGIN).unwrap().unwrap()["epoch"]
        .as_str()
        .map(String::from);
    assert_eq!(f.epoch, stored);
}

#[test]
fn only_a_whole_administrator_session_changes_the_list() {
    let r = open_world();
    let mut limited = admin("root1");
    limited.mfa_limited = true;
    for p in [Principal::user("ada", &["base.user"]), limited] {
        let s = sso(&r);
        assert_eq!(s.grants(&p).unwrap_err(), SsoError::NotFound);
        assert_eq!(
            s.grant_set(&p, ADA, &[], &known()).unwrap_err(),
            SsoError::NotFound
        );
        assert_eq!(s.grant_remove(&p, ADA).unwrap_err(), SsoError::NotFound);
        assert_eq!(
            s.grants_import(&p, &[], &known(), true).unwrap_err(),
            SsoError::NotFound
        );
        assert_eq!(s.grants_apply(&p).unwrap_err(), SsoError::NotFound);
        assert_eq!(
            s.set_open(&p, &SsoOpenChange::default(), &known())
                .unwrap_err(),
            SsoError::NotFound
        );
    }
    // A whole session of an administrator does, and the log names it.
    sso(&r)
        .grant_set(&admin("root1"), ADA, &["base.user".to_string()], &known())
        .unwrap();
    assert!(
        events(&r, "oidc_provider_configured")
            .iter()
            .any(|(_, a, _)| a == "root1")
    );
}

#[test]
fn sign_in_with_the_open_sign_in_works_on_postgres_when_available() {
    let Ok(url) = std::env::var("OBOP_TEST_POSTGRES_URL") else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    // The D91 test on PostgreSQL pins another tenant in the same database: one at a time.
    let _turn = super::tests::POSTGRES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let b = obop_storage::open(&url).unwrap();
    let a = Auth::with_test_config(b.clone(), AuthConfig::insecure_dev());
    a.set_clock_for_test(T0);
    let r = Rig { a, b };
    // What an earlier, interrupted run of either test left is removed first, and every name
    // carries the process id.
    let pid = std::process::id();
    let leftovers = |r: &Rig| {
        for (id, f) in r.b.list(LINK_TABLE).unwrap() {
            if f["email"].as_str().is_some_and(|e| e.starts_with("pg"))
                || f["user"].as_str().is_some_and(|u| u.starts_with("pgsso"))
            {
                r.b.delete(LINK_TABLE, &id).unwrap();
            }
        }
        for (id, _) in r.b.list(GRANT_TABLE).unwrap() {
            if id.starts_with("pg") {
                r.b.delete(GRANT_TABLE, &id).unwrap();
            }
        }
        let _ = r.a.operator_sso_clear();
    };
    leftovers(&r);
    for n in ["root1", "root2"] {
        let n = format!("{n}pg{pid}");
        user_with(&r.a, &n, &[ADMIN_GROUP]);
        enrol(&r.a, &n);
    }
    r.a.operator_sso_configure(TENANT, CLIENT, Some(SECRET), Some(true))
        .unwrap();
    set_open(
        &r,
        SsoOpenChange {
            auto_create: Some(true),
            allowed_domains: Some(vec!["example.test".into()]),
            default_groups: Some(vec!["staff.user".into()]),
            trust_idp_for_admins: Some(true),
        },
    )
    .unwrap();
    let email = format!("pg{pid}@example.test");
    grant(&r, &email, &[ADMIN_GROUP]);
    let oid = format!("{:08x}-1111-2222-3333-444444444444", pid);
    let (name, out) = sign_in(&r, &person(&r, &oid, &email)).unwrap();
    assert_eq!(name, format!("ms.{:08x}", pid));
    let (token, limited) = session(&out);
    assert!(!limited);
    assert!(r.a.resolve(&token).unwrap().groups.contains(ADMIN_GROUP));
    r.a.operator_grant_remove(&email).unwrap();
    assert!(!r.a.resolve(&token).unwrap().groups.contains(ADMIN_GROUP));
    let rows = vec![SsoGrantRow {
        line: 2,
        email: email.clone(),
        groups: vec!["sales.manager".into()],
    }];
    r.a.operator_grants_import(&rows, &known(), false).unwrap();
    assert!(
        r.a.resolve(&token)
            .unwrap()
            .groups
            .contains("sales.manager")
    );
    // The next test on this database finds no binding of this one, no provider and none of its
    // accounts.
    leftovers(&r);
    for n in [name, format!("root1pg{pid}"), format!("root2pg{pid}")] {
        r.b.delete("auth_user", &n).unwrap();
    }
}
