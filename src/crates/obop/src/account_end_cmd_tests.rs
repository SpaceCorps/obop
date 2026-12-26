//! `obop platform delete-account`: what the operator is shown, what the command changes, and that
//! the control plane that runs afterwards finishes it. A fake provisioner; no network.

use crate::account_end_cmd::run;
use obop_auth::Auth;
use obop_platform::Platform;
use obop_platform::provision::Fake;
use obop_storage::Backend;
use std::sync::Arc;

const ADA: &str = "ada@example.test";

fn plane(b: &Arc<dyn Backend>, fake: &Arc<Fake>) -> Arc<Platform> {
    Platform::new(
        Arc::new(Auth::with_test_params(b.clone())),
        b.clone(),
        fake.clone(),
    )
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..3000 {
        if f() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("never happened: {what}");
}

#[test]
fn it_says_what_goes_and_then_the_control_plane_that_runs_takes_it_down() {
    let b = obop_storage::open("memory:").unwrap();
    let auth = Auth::with_test_params(b.clone());
    let fake = Arc::new(Fake::default());
    let p = plane(&b, &fake);
    let tok = p.signup(ADA, "correct horse battery").unwrap();
    let i = p.create_instance(&tok, "Acme").unwrap();
    until("the instance runs", || {
        p.get(&tok, &i.id).unwrap().status == "running"
    });

    // Asked without --yes: what would go, and nothing changed. The name is taken as it is typed.
    let said = run(&b, &auth, " Ada@Example.test ", false, 1).unwrap();
    assert_eq!(
        said,
        [
            "ada@example.test would be deleted for good, with:",
            "  the account, its password and everything that is signed in to it",
            "  the instance \"Acme\" (acme, running, business) and everything in it",
            "nothing was changed; run it again with --yes to delete all of this",
        ]
    );
    assert_eq!(p.list(&tok).unwrap().len(), 1, "still signed in");

    // With it: nobody is signed in any more, and the instance is left to the control plane.
    let said = run(&b, &auth, ADA, true, 2).unwrap();
    assert!(
        said.last().unwrap().contains("without --yes"),
        "it says how to look again: {said:?}"
    );
    assert!(p.list(&tok).is_err(), "signed out");
    assert!(p.login(ADA, "correct horse battery").is_err());
    assert!(fake.deleted.lock().unwrap().is_empty());
    let left = run(&b, &auth, ADA, false, 3).unwrap();
    assert_eq!(left[0], "ada@example.test is being deleted. Still there:");

    // The pass every control plane makes by itself takes the instance down, and then the account.
    p.reconcile();
    until("the account is gone", || {
        b.get("auth_user", ADA).unwrap().is_none()
    });
    assert_eq!(*fake.deleted.lock().unwrap(), ["acme"]);
    let again = run(&b, &auth, ADA, true, 4).unwrap_err();
    assert_eq!(
        again,
        "this database has no account ada@example.test and no instance of it"
    );
}

#[test]
fn an_account_without_an_instance_is_gone_at_once_and_an_administrator_stays() {
    let b = obop_storage::open("memory:").unwrap();
    let auth = Auth::with_test_params(b.clone());
    auth.create_user(ADA, "correct horse battery", &[]).unwrap();
    assert_eq!(
        run(&b, &auth, ADA, true, 1).unwrap(),
        ["ada@example.test is deleted"]
    );
    assert!(b.get("auth_user", ADA).unwrap().is_none());

    auth.create_user(
        "root@example.test",
        "correct horse battery",
        &["platform.admin".to_string()],
    )
    .unwrap();
    assert!(
        run(&b, &auth, "root@example.test", true, 1)
            .unwrap_err()
            .contains("administrator")
    );
    assert!(b.get("auth_user", "root@example.test").unwrap().is_some());
}
