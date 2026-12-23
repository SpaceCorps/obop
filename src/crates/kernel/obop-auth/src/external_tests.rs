//! Accounts made by a sign-in with an outside identity (`external.rs`): the account and the
//! binding come into being together or not at all, an identity is never bound to an account that
//! was made another way, the password step and every step that asks for the password again say no
//! for such an account, and a sign-in that waited for the person (the Google round trip) is ended
//! by whatever changed the account while it waited.

use super::*;
use crate::mfa_tests::{PW, Rig, T0, groups, rig, session};
use obop_commands::{ADMIN_GROUP, Authenticator};

const PROVIDER: &str = "google";
const SUB: &str = "110169484474386276334";
const ADDRESS: &str = "ada@example.test";

fn logged(b: &Arc<dyn Backend>, kind: &str) -> Vec<String> {
    b.list(EVENT_TABLE)
        .unwrap()
        .into_iter()
        .filter(|(_, f)| f["kind"] == kind)
        .map(|(_, f)| f["detail"].as_str().unwrap().to_string())
        .collect()
}

fn patch(b: &Arc<dyn Backend>, user: &str, k: &str, v: J) {
    let mut p = Fields::new();
    p.insert(k.into(), v);
    assert!(b.update("auth_user", user, &p).unwrap());
}

#[test]
fn a_new_identity_makes_an_account_with_no_password_and_binds_itself_to_it() {
    let r = rig();
    assert_eq!(r.a.external_account(PROVIDER, SUB), Ok(None));
    // The address is the name, in lower case, as in a sign-up with a password.
    let name =
        r.a.create_external_account(PROVIDER, SUB, " Ada@Example.Test ")
            .unwrap();
    assert_eq!(name, ADDRESS);
    assert_eq!(
        r.a.external_account(PROVIDER, SUB),
        Ok(Some(ADDRESS.to_string()))
    );
    // The identity is the provider's id: another id, or another provider, is another identity.
    assert_eq!(r.a.external_account(PROVIDER, "999"), Ok(None));
    assert_eq!(r.a.external_account("other", SUB), Ok(None));
    assert!(r.a.account_exists(ADDRESS).unwrap());
    assert!(r.a.account_exists("ADA@example.test").unwrap());
    // The account has no groups and no password; the record says so and holds a real hash of a
    // secret nobody has.
    let u = r.b.get("auth_user", ADDRESS).unwrap().unwrap();
    assert_eq!(u["passwordless"], json!(true));
    assert_eq!(u["external"], json!(format!("{PROVIDER}:{SUB}")));
    assert_eq!(u["groups"], json!([]));
    assert!(
        u["password_hash"]
            .as_str()
            .unwrap()
            .starts_with("$argon2id$")
    );
    assert!(!r.a.has_password(ADDRESS).unwrap());
    // The binding is the record under the provider and the id, naming the account.
    let l =
        r.b.get(EXTERNAL_TABLE, &format!("{PROVIDER}:{SUB}"))
            .unwrap()
            .unwrap();
    assert_eq!(l["user"], json!(ADDRESS));
    assert_eq!(l["provider"], json!(PROVIDER));
    assert_eq!(l["created_at"], json!(T0));
    // An account with a password has one, and so does a name nobody holds.
    r.a.create_user("bob@example.test", PW, &[]).unwrap();
    assert!(r.a.has_password("bob@example.test").unwrap());
    assert!(r.a.has_password("nobody@example.test").unwrap());
}

#[test]
fn the_password_step_says_no_for_an_account_with_no_password() {
    let r = rig();
    r.a.create_external_account(PROVIDER, SUB, ADDRESS).unwrap();
    // No password gets in: the answer is that of a wrong password.
    for guess in [PW, "", "password"] {
        assert_eq!(
            r.a.login_step(ADDRESS, guess).unwrap_err(),
            "invalid username or password"
        );
    }
    // Not even the stored hash, taken as a password.
    let hash = r.a.password_hash(ADDRESS).unwrap();
    assert_eq!(
        r.a.login_step(ADDRESS, &hash).unwrap_err(),
        "invalid username or password"
    );
    assert!(!r.a.password_ok(ADDRESS, PW).unwrap());
}

#[test]
fn the_flag_itself_refuses_the_password_step_and_every_re_check_of_the_password() {
    // An account whose password is the right one, with the flag set: the refusal rests on the flag,
    // not on a hash that happens not to match.
    let r = rig();
    r.a.create_user("carol@example.test", PW, &[]).unwrap();
    assert!(r.a.login_step("carol@example.test", PW).is_ok());
    assert!(r.a.password_ok("carol@example.test", PW).unwrap());
    patch(&r.b, "carol@example.test", "passwordless", json!(true));
    assert_eq!(
        r.a.login_step("carol@example.test", PW).unwrap_err(),
        "invalid username or password"
    );
    assert!(!r.a.password_ok("carol@example.test", PW).unwrap());
    // It is told in the log, and counted like a wrong password.
    let lines = logged(&r.b, "login_refused");
    assert!(
        lines
            .iter()
            .any(|l| l.contains("has no password; it signs in with an outside identity")),
        "{lines:?}"
    );
    assert_eq!(
        r.b.counter_get(&Auth::failure_key("carol@example.test"))
            .unwrap(),
        1
    );
}

#[test]
fn an_identity_is_never_bound_to_an_account_that_was_made_another_way() {
    let r = rig();
    r.a.create_user(ADDRESS, PW, &[]).unwrap();
    // Somebody who can show a Google identity with this address does not get the account.
    assert_eq!(
        r.a.create_external_account(PROVIDER, SUB, ADDRESS),
        Err(ExternalError::Exists)
    );
    // Nothing of the failed attempt is left: no binding, and the password still works.
    assert_eq!(r.a.external_account(PROVIDER, SUB), Ok(None));
    assert!(
        r.b.get(EXTERNAL_TABLE, &format!("{PROVIDER}:{SUB}"))
            .unwrap()
            .is_none()
    );
    assert!(r.a.has_password(ADDRESS).unwrap());
    assert!(r.a.login_step(ADDRESS, PW).is_ok());
    // The same for an account an outside sign-in made: the identity that made it is the way in.
    let r = rig();
    r.a.create_external_account(PROVIDER, SUB, ADDRESS).unwrap();
    assert_eq!(
        r.a.create_external_account(PROVIDER, "another-sub", ADDRESS),
        Err(ExternalError::Exists)
    );
    assert_eq!(r.a.external_account(PROVIDER, "another-sub"), Ok(None));
    assert_eq!(
        r.a.external_account(PROVIDER, SUB),
        Ok(Some(ADDRESS.to_string()))
    );
}

#[test]
fn an_identity_that_is_bound_cannot_make_a_second_account() {
    let r = rig();
    r.a.create_external_account(PROVIDER, SUB, ADDRESS).unwrap();
    // The person changed their address at the provider: the same id, another address. The
    // binding is taken, so the write fails as a whole, and the new name has no account.
    assert_eq!(
        r.a.create_external_account(PROVIDER, SUB, "ada@new-home.test"),
        Err(ExternalError::Exists)
    );
    assert!(!r.a.account_exists("ada@new-home.test").unwrap());
    assert_eq!(
        r.a.external_account(PROVIDER, SUB),
        Ok(Some(ADDRESS.to_string()))
    );
}

#[test]
fn a_binding_whose_account_is_gone_opens_nothing_and_is_not_in_the_way() {
    // The account record was removed by hand (no command does it yet) and the binding was not.
    let r = rig();
    r.a.create_external_account(PROVIDER, SUB, ADDRESS).unwrap();
    assert!(r.b.delete("auth_user", ADDRESS).unwrap());
    assert_eq!(r.a.external_account(PROVIDER, SUB), Ok(None));
    // The person comes back: a new account, bound again.
    r.a.create_external_account(PROVIDER, SUB, ADDRESS).unwrap();
    assert_eq!(
        r.a.external_account(PROVIDER, SUB),
        Ok(Some(ADDRESS.to_string()))
    );
    // Removed again, and somebody else signs up with that address and a password before the
    // person is back. The identity is no way into the stranger's account, and does not take it.
    assert!(r.b.delete("auth_user", ADDRESS).unwrap());
    r.a.create_user(ADDRESS, PW, &[]).unwrap();
    assert_eq!(r.a.external_account(PROVIDER, SUB), Ok(None));
    let epoch = r.a.credential_epoch(ADDRESS).unwrap();
    assert_eq!(
        r.a.sign_in_external(PROVIDER, SUB, ADDRESS, &epoch)
            .unwrap_err(),
        MfaError::Expired
    );
    assert_eq!(
        r.a.create_external_account(PROVIDER, SUB, ADDRESS),
        Err(ExternalError::Exists)
    );
    assert!(r.a.has_password(ADDRESS).unwrap());
    assert!(r.a.login_step(ADDRESS, PW).is_ok());
}

#[test]
fn two_factor_is_not_begun_by_an_account_that_could_never_turn_it_off() {
    let r = rig();
    r.a.create_external_account(PROVIDER, SUB, ADDRESS).unwrap();
    let epoch = r.a.credential_epoch(ADDRESS).unwrap();
    let LoginOutcome::Session { token, .. } =
        r.a.sign_in_external(PROVIDER, SUB, ADDRESS, &epoch)
            .unwrap()
    else {
        panic!("expected a session")
    };
    let p = r.a.resolve(&token).unwrap();
    assert!(matches!(r.a.begin(&p), Err(MfaError::Invalid(m)) if m.contains("no password")));
    let u = r.b.get("auth_user", ADDRESS).unwrap().unwrap();
    assert!(u.get("totp_pending").is_none_or(J::is_null));
}

#[test]
fn a_password_an_administrator_sets_is_a_second_way_in() {
    let r = rig();
    r.a.create_user("root", PW, &groups(&[ADMIN_GROUP]))
        .unwrap();
    let (_, root) = session(&r.a, "root");
    r.a.create_external_account(PROVIDER, SUB, ADDRESS).unwrap();
    r.a.reset_user_password(&root, ADDRESS, "a temporary passphrase")
        .unwrap();
    // The password that was set works, and has to be changed.
    assert!(r.a.has_password(ADDRESS).unwrap());
    let LoginOutcome::Session {
        password_change_required,
        ..
    } = r.a.login_step(ADDRESS, "a temporary passphrase").unwrap()
    else {
        panic!("expected a session")
    };
    assert!(password_change_required);
    // The identity still is the account's.
    let epoch = r.a.credential_epoch(ADDRESS).unwrap();
    assert!(r.a.sign_in_external(PROVIDER, SUB, ADDRESS, &epoch).is_ok());
}

#[test]
fn an_address_that_cannot_be_an_account_name_makes_nothing() {
    let r = rig();
    for bad in [
        "",
        "   ",
        "ada+news@example.test",
        "ada smith@example.test",
        "ada@exämple.test",
    ] {
        assert_eq!(
            r.a.create_external_account(PROVIDER, SUB, bad),
            Err(ExternalError::Name),
            "{bad:?}"
        );
    }
    assert_eq!(r.a.external_account(PROVIDER, SUB), Ok(None));
    assert_eq!(r.b.count("auth_user").unwrap(), 0);
    assert_eq!(r.b.count(EXTERNAL_TABLE).unwrap(), 0);
    // An identity the store may not hold (an empty id, a space, a colon in the provider) is refused
    // before anything is written.
    for (p, s) in [
        ("", SUB),
        (PROVIDER, ""),
        (PROVIDER, "a b"),
        ("goo:gle", SUB),
    ] {
        assert!(matches!(
            r.a.create_external_account(p, s, ADDRESS),
            Err(ExternalError::Unavailable(_))
        ));
        assert!(r.a.external_account(p, s).is_err());
    }
    assert_eq!(r.b.count("auth_user").unwrap(), 0);
}

#[test]
fn a_bound_identity_signs_in_to_its_own_account_only() {
    let r = rig();
    r.a.create_external_account(PROVIDER, SUB, ADDRESS).unwrap();
    r.a.create_external_account(PROVIDER, "2002", "bob@example.test")
        .unwrap();
    let epoch = r.a.credential_epoch(ADDRESS).unwrap();
    let LoginOutcome::Session {
        token,
        mfa_enrolment_required,
        password_change_required,
    } =
        r.a.sign_in_external(PROVIDER, SUB, ADDRESS, &epoch)
            .unwrap()
    else {
        panic!("expected a session")
    };
    assert!(!mfa_enrolment_required && !password_change_required);
    assert_eq!(r.a.resolve(&token).unwrap().id, ADDRESS);
    // Bob's identity is not Ada's account, and neither is one that is bound to nobody.
    for (sub, name) in [
        ("2002", ADDRESS),
        (SUB, "bob@example.test"),
        ("3003", ADDRESS),
    ] {
        let e = r.a.credential_epoch(name).unwrap();
        assert_eq!(
            r.a.sign_in_external(PROVIDER, sub, name, &e).unwrap_err(),
            MfaError::Expired,
            "{sub} {name}"
        );
    }
    // The refusals are in the log and the sessions made are Ada's alone.
    assert!(
        logged(&r.b, "login_refused")
            .iter()
            .any(|l| l.contains("not bound to the account"))
    );
    let sessions: Vec<_> =
        r.b.list("auth_token")
            .unwrap()
            .into_iter()
            .filter(|(_, t)| t["kind"] == "user")
            .collect();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].1["owner"], json!(ADDRESS));
}

#[test]
fn what_changes_the_account_while_the_person_is_away_ends_the_sign_in() {
    // Each case reads the epoch, as the callback of the round trip does, changes the account, and
    // then finishes the sign-in, as the exchange does.
    type Change = fn(&Rig);
    let cases: [(&str, Change); 3] = [
        ("credentials changed", |r| {
            patch(&r.b, ADDRESS, "epoch", json!("a-new-epoch"));
        }),
        ("disabled", |r| {
            patch(&r.b, ADDRESS, "disabled", json!(true));
        }),
        ("removed", |r| {
            assert!(r.b.delete("auth_user", ADDRESS).unwrap());
        }),
    ];
    for (what, change) in cases {
        let r = rig();
        r.a.create_external_account(PROVIDER, SUB, ADDRESS).unwrap();
        let epoch = r.a.credential_epoch(ADDRESS).unwrap();
        change(&r);
        assert_eq!(
            r.a.sign_in_external(PROVIDER, SUB, ADDRESS, &epoch)
                .unwrap_err(),
            MfaError::Expired,
            "{what}"
        );
        // No session was made for it.
        assert_eq!(
            r.b.list("auth_token")
                .unwrap()
                .iter()
                .filter(|(_, t)| t["kind"] == "user")
                .count(),
            0,
            "{what}"
        );
    }
    // The binding removed while the person was away is a refusal too.
    let r = rig();
    r.a.create_external_account(PROVIDER, SUB, ADDRESS).unwrap();
    let epoch = r.a.credential_epoch(ADDRESS).unwrap();
    assert!(
        r.b.delete(EXTERNAL_TABLE, &format!("{PROVIDER}:{SUB}"))
            .unwrap()
    );
    assert_eq!(
        r.a.sign_in_external(PROVIDER, SUB, ADDRESS, &epoch)
            .unwrap_err(),
        MfaError::Expired
    );
}

#[test]
fn an_account_with_a_second_factor_is_still_asked_for_it() {
    let r = rig();
    r.a.create_external_account(PROVIDER, SUB, ADDRESS).unwrap();
    patch(&r.b, ADDRESS, "mfa_enabled", json!(true));
    let epoch = r.a.credential_epoch(ADDRESS).unwrap();
    // Google vouched for the person; the second factor is the account's own, and is not skipped.
    assert!(matches!(
        r.a.sign_in_external(PROVIDER, SUB, ADDRESS, &epoch)
            .unwrap(),
        LoginOutcome::MfaRequired { .. }
    ));
    assert_eq!(
        r.b.list("auth_token")
            .unwrap()
            .iter()
            .filter(|(_, t)| t["kind"] == "user")
            .count(),
        0
    );
}

#[test]
fn an_identity_that_is_not_a_valid_one_is_no_sign_in() {
    let r = rig();
    r.a.create_external_account(PROVIDER, SUB, ADDRESS).unwrap();
    let epoch = r.a.credential_epoch(ADDRESS).unwrap();
    for (p, s) in [
        ("", SUB),
        (PROVIDER, ""),
        (PROVIDER, "a b"),
        ("goo:gle", SUB),
    ] {
        assert!(matches!(
            r.a.sign_in_external(p, s, ADDRESS, &epoch),
            Err(MfaError::Invalid(_))
        ));
    }
}
