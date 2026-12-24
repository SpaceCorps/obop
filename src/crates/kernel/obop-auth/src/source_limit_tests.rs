//! The limit of one address at the sign-in routes: wrong tries are counted by address, whatever
//! names they try, and only so many password checks run at once.

use crate::mfa_tests::{PW, rig, user_with};
use crate::source_limit::{Gate, MAX_CHECKS, MAX_CHECKS_PER_SOURCE, MAX_FAILED_PER_SOURCE};
use obop_commands::Authenticator;

const HERE: &str = "203.0.113.9";
const THERE: &str = "198.51.100.7";

#[test]
fn an_address_may_make_only_so_many_wrong_tries_whatever_names_it_tries() {
    let r = rig();
    user_with(&r.a, "ada", &["base.user"]);
    for i in 0..MAX_FAILED_PER_SOURCE {
        let e =
            r.a.login_step_from(HERE, &format!("nobody{i}"), "not the password")
                .unwrap_err();
        assert_eq!(e, "invalid username or password", "try {i}");
    }
    // The next try is refused before any password is looked at, a right one too.
    for name in ["ada", "nobody99"] {
        let e = r.a.login_step_from(HERE, name, PW).unwrap_err();
        assert!(e.starts_with("too many attempts"), "{e}");
    }
    // Another address, and a call with no address, are not held back by it.
    assert!(r.a.login_step_from(THERE, "ada", PW).is_ok());
    assert!(r.a.login_step_from("", "ada", PW).is_ok());
}

#[test]
fn right_passwords_are_not_counted_against_an_address() {
    let r = rig();
    user_with(&r.a, "ada", &["base.user"]);
    for i in 0..MAX_FAILED_PER_SOURCE + 5 {
        assert!(r.a.login_step_from(HERE, "ada", PW).is_ok(), "sign-in {i}");
    }
}

#[test]
fn only_so_many_password_checks_run_at_once() {
    let gate = Gate::default();
    let mut held: Vec<_> = (0..MAX_CHECKS_PER_SOURCE)
        .map(|_| gate.enter(HERE).expect("a place"))
        .collect();
    assert!(
        gate.enter(HERE).is_none(),
        "one address takes only its share"
    );
    let mut others = 0;
    while let Some(slot) = gate.enter(&format!("192.0.2.{others}")) {
        held.push(slot);
        others += 1;
    }
    assert_eq!(held.len(), MAX_CHECKS);
    drop(held.pop());
    assert!(gate.enter("192.0.2.200").is_some(), "a place is given back");
}
