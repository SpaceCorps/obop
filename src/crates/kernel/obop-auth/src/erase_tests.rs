//! The end of an account for good (`erase.rs`): what a person at a signed-in session is asked for,
//! and that no row about the account is left in any table of the identity provider.

use super::*;
use crate::mfa_tests::{PW, Rig, T0, code_at, enrol, mfa_token, rig, session, user_with};
use obop_commands::{Authenticator, MfaError};
use obop_storage::Op;

const ADA: &str = "ada@example.test";
const BOB: &str = "bob@example.test";

/// Every record of the store and every short-lived value, a line each, that holds `word`.
/// The rows that name the person `word`: by the address (`ada@...`) or by the id of a row made
/// for them (`pk_ada`). Not by the bare word: the hashes of another person's password and recovery
/// codes are random text and now and then hold it.
fn naming(b: &Arc<dyn Backend>, word: &str) -> Vec<String> {
    let word = word.split('@').next().unwrap_or(word);
    let (address, row) = (format!("{word}@"), format!("_{word}"));
    let mut all = Vec::new();
    b.export(100, &mut |rows| {
        all.extend(
            rows.iter()
                .map(|(model, id, f)| format!("{model}/{id} {}", J::Object(f.clone()))),
        );
        Ok(())
    })
    .unwrap();
    all.extend(
        b.kv_scan("")
            .unwrap()
            .into_iter()
            .map(|(k, v)| format!("value {k} {v}")),
    );
    all.retain(|l| l.contains(&address) || l.contains(&row));
    all
}

fn insert(r: &Rig, table: &str, id: &str, fields: J) {
    r.b.insert(table, id, fields.as_object().unwrap()).unwrap();
}

/// An account with a row in every table that knows people: two sessions, a sign-in that waits for
/// its second step, two-factor, a passkey, a phone with its grant, a sign-in with Microsoft bound
/// to it, the Google identity that made it, and lines of the log it caused and is about.
fn everywhere(r: &Rig, name: &str) -> String {
    user_with(&r.a, name, &["base.user"]);
    let (token, _) = session(&r.a, name);
    enrol(&r.a, name);
    mfa_token(&r.a, name);
    let of = |what: &str| format!("{what}_{}", &name[..3]);
    insert(r, PASSKEY_TABLE, &of("pk"), json!({"user": name}));
    insert(r, "device", &of("dev"), json!({"user": name}));
    insert(r, "oauth_grant", &of("og"), json!({"owner": name}));
    insert(r, "oauth_refresh", &of("rf"), json!({"grant": of("og")}));
    insert(r, oidc::LINK_TABLE, &of("link"), json!({"user": name}));
    insert(r, EXTERNAL_TABLE, &of("google"), json!({"user": name}));
    obop_commands::audit::record_event(&*r.b, T0, "somebody", "user_offboarded", name, "by them");
    token
}

#[test]
fn no_row_about_an_erased_account_is_left_and_nobody_elses_is_touched() {
    let r = rig();
    let token = everywhere(&r, ADA);
    everywhere(&r, BOB);
    assert!(naming(&r.b, ADA).len() >= 10, "{:#?}", naming(&r.b, ADA));
    let bobs = naming(&r.b, "bob");

    r.a.close_account(ADA).unwrap();
    assert!(r.a.resolve(&token).is_none(), "signed out");
    assert!(r.a.login(ADA, PW).is_err());
    assert!(r.a.account_exists(ADA).unwrap(), "closed, and still there");
    // Done again it writes nothing: a pass of the reconciler every five minutes fills no log.
    let lines = r.b.count(EVENT_TABLE).unwrap();
    r.a.close_account(ADA).unwrap();
    assert_eq!(r.b.count(EVENT_TABLE).unwrap(), lines);

    r.a.erase_account(ADA, Vec::new()).unwrap();
    assert_eq!(naming(&r.b, "ada"), Vec::<String>::new());
    assert_eq!(naming(&r.b, "bob"), bobs);
    // What the account did to somebody else stays in the log, by nobody.
    let kept = r.b.find(EVENT_TABLE, "user", &J::from("somebody")).unwrap();
    let by: Vec<_> = kept.iter().map(|(_, f)| f["actor"].clone()).collect();
    assert_eq!(by, [J::from("-"), J::from(BOB)]);
    // Again, and for an account that never was: nothing to do is no error.
    r.a.erase_account(ADA, Vec::new()).unwrap();
    r.a.close_account(ADA).unwrap();
    assert_eq!(naming(&r.b, "ada"), Vec::<String>::new());
}

/// What the caller drops with the account goes in the same step: when it cannot, neither does.
#[test]
fn the_account_and_what_goes_with_it_go_together_or_not_at_all() {
    let r = rig();
    user_with(&r.a, ADA, &[]);
    insert(&r, "the_note", ADA, json!({"by": "person"}));
    insert(&r, "taken", "x", json!({}));
    let drop_note = || Op::Delete {
        model: "the_note".into(),
        id: ADA.into(),
    };
    let refused = Op::Insert {
        model: "taken".into(),
        id: "x".into(),
        fields: Fields::new(),
    };
    assert!(r.a.erase_account(ADA, vec![drop_note(), refused]).is_err());
    assert!(r.a.account_exists(ADA).unwrap());
    assert!(r.b.get("the_note", ADA).unwrap().is_some());
    r.a.erase_account(ADA, vec![drop_note()]).unwrap();
    assert!(!r.a.account_exists(ADA).unwrap());
    assert!(r.b.get("the_note", ADA).unwrap().is_none());
}

#[test]
fn a_person_confirms_with_the_password_and_with_the_second_factor_when_there_is_one() {
    let r = rig();
    user_with(&r.a, ADA, &[]);
    assert_eq!(r.a.confirm_person(ADA, PW, None, None), Ok(()));
    assert_eq!(
        r.a.confirm_person(ADA, "not the password", None, None),
        Err(MfaError::BadPassword)
    );
    assert_eq!(r.a.confirm_second_factor(ADA, None, None), Ok(()));

    let (secret, codes) = enrol(&r.a, ADA);
    r.a.set_clock_for_test(T0 + 60);
    assert!(
        matches!(
            r.a.confirm_person(ADA, PW, None, None),
            Err(MfaError::Invalid(_) | MfaError::Denied(_))
        ),
        "the password alone is not enough any more"
    );
    let code = code_at(&secret, T0 + 60);
    // The password first: a right code is not used up by a wrong password.
    assert_eq!(
        r.a.confirm_person(ADA, "not the password", Some(&code), None),
        Err(MfaError::BadPassword)
    );
    assert_eq!(r.a.confirm_person(ADA, PW, Some(&code), None), Ok(()));
    assert!(
        r.a.confirm_person(ADA, PW, Some(&code), None).is_err(),
        "a code works once"
    );
    assert_eq!(
        r.a.confirm_second_factor(ADA, None, Some(&codes[0])),
        Ok(())
    );
}

#[test]
fn five_misses_close_the_question_for_a_while() {
    let r = rig();
    user_with(&r.a, ADA, &[]);
    for _ in 0..MAX_FAILURES {
        assert_eq!(
            r.a.confirm_person(ADA, "not the password", None, None),
            Err(MfaError::BadPassword)
        );
    }
    assert!(matches!(
        r.a.confirm_person(ADA, PW, None, None),
        Err(MfaError::Locked(_))
    ));
}

#[test]
fn an_administrator_is_one_by_either_group() {
    let r = rig();
    user_with(&r.a, "one@example.test", &["platform.admin"]);
    user_with(&r.a, "two@example.test", &["*"]);
    user_with(&r.a, ADA, &["base.user"]);
    assert_eq!(r.a.is_administrator("one@example.test"), Ok(true));
    assert_eq!(r.a.is_administrator("two@example.test"), Ok(true));
    assert_eq!(r.a.is_administrator(ADA), Ok(false));
    assert_eq!(r.a.is_administrator("nobody@example.test"), Ok(false));
}
