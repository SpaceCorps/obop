//! The free trial (OR-53): what it is made of, what limits it, and how it ends. A fake
//! provisioner, a fake Stripe and a fake llmproxy; nothing here touches a network and nothing
//! sleeps for a backoff.

use super::*;
use billing::FakeStripe;
use llmproxy::FakeProxy;
use obop_http::PlatformApi;
use provision::Fake;
use trial::{
    ALREADY_HAVE, FULL, NO_PLAN_CHANGE, PAID_NOT_OPEN, TOO_MANY_TODAY, TrialPolicy, policy_from,
};

const T0: u64 = 1_800_000_000;
const DAY: u64 = 86_400;

struct Rig {
    p: Arc<Platform>,
    fake: Arc<Fake>,
}

fn policy(days: u64, max: usize, per_day: u64) -> TrialPolicy {
    TrialPolicy {
        days,
        max_instances: max,
        per_account_per_day: per_day,
    }
}

/// A control plane that offers the trial and has no Stripe: what obop.dev is.
fn rig(trial: TrialPolicy) -> Rig {
    let backend = obop_storage::open("memory:").unwrap();
    let fake = Arc::new(Fake::default());
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        fake.clone(),
    );
    p.set_retry_policy(recovery::RetryPolicy::instant());
    p.set_clock(T0);
    p.set_trial(Some(trial));
    Rig { p, fake }
}

fn account(r: &Rig, email: &str) -> String {
    r.p.signup(email, "correct horse battery").unwrap()
}

fn wait_for(p: &Platform, tok: &str, id: &str, status: &str) -> Instance {
    for _ in 0..3000 {
        let i = p.get(tok, id).unwrap();
        if i.status == status {
            return i;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!(
        "never reached {status}: {:?}",
        p.get(tok, id).map(|i| i.status)
    );
}

/// Until the account no longer lists the instance (a deleted instance is not listed).
fn wait_gone(p: &Platform, tok: &str, id: &str) {
    for _ in 0..3000 {
        if !p.list(tok).unwrap().iter().any(|i| i.id == id) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the instance was never deleted");
}

#[test]
fn industry_is_checked_before_provisioning_and_sent_to_the_instance() {
    let r = rig(policy(14, 1, 1));
    let tok = account(&r, "reader@example.test");
    let api = Api(r.p.clone());
    for body in [
        json!({"industry": "pos"}),
        json!({"industry": ["pos"]}),
        json!({"industry":"book-store","plan":"solo"}),
    ] {
        assert!(api.create_with(&tok, "bookshop", &body).is_err());
    }
    let made = api
        .create_with(
            &tok,
            "bookshop",
            &json!({"industry":"book-store","plan":"trial"}),
        )
        .unwrap();
    wait_for(&r.p, &tok, made["id"].as_str().unwrap(), "running");
    let made = r.fake.created.lock().unwrap();
    assert_eq!(made.len(), 1);
    assert!(
        made[0]
            .state_env
            .contains(&(trial::INDUSTRY_ENV, "book-store".into()))
    );
}

fn start(r: &Rig, tok: &str, name: &str) -> Instance {
    let (i, checkout) =
        r.p.create_instance_with(tok, name, plans::TRIAL, 2, true)
            .unwrap();
    assert!(checkout.is_none(), "a trial is never paid for");
    wait_for(&r.p, tok, &i.id, "running")
}

fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |k| {
        pairs
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| (*v).to_string())
    }
}

#[test]
fn the_settings_switch_the_trial_on_and_refuse_what_makes_no_sense() {
    assert_eq!(policy_from(&env(&[])), Ok(None));
    assert_eq!(policy_from(&env(&[("OBOP_TRIAL_DAYS", "  ")])), Ok(None));
    assert_eq!(
        policy_from(&env(&[("OBOP_TRIAL_DAYS", "14")])),
        Ok(Some(policy(14, 10, 5)))
    );
    assert_eq!(
        policy_from(&env(&[
            ("OBOP_TRIAL_DAYS", " 7 "),
            ("OBOP_TRIAL_MAX_INSTANCES", "25"),
            ("OBOP_TRIAL_PER_ACCOUNT_PER_DAY", "2"),
        ])),
        Ok(Some(policy(7, 25, 2)))
    );
    // A bad number stops the start and names its setting; none of them is guessed at.
    for (k, v) in [
        ("OBOP_TRIAL_DAYS", "0"),
        ("OBOP_TRIAL_DAYS", "91"),
        ("OBOP_TRIAL_DAYS", "two weeks"),
        ("OBOP_TRIAL_DAYS", "-3"),
    ] {
        let e = policy_from(&env(&[(k, v)])).unwrap_err();
        assert!(e.starts_with(k), "{e}");
    }
    // 0 is a setting: it closes the trial to new starts.
    assert_eq!(
        policy_from(&env(&[
            ("OBOP_TRIAL_DAYS", "14"),
            ("OBOP_TRIAL_MAX_INSTANCES", "0"),
        ])),
        Ok(Some(policy(14, 0, 5)))
    );
    for (k, v) in [
        ("OBOP_TRIAL_MAX_INSTANCES", "-1"),
        ("OBOP_TRIAL_MAX_INSTANCES", "1001"),
        ("OBOP_TRIAL_PER_ACCOUNT_PER_DAY", "0"),
        ("OBOP_TRIAL_PER_ACCOUNT_PER_DAY", "101"),
    ] {
        let e = policy_from(&env(&[("OBOP_TRIAL_DAYS", "14"), (k, v)])).unwrap_err();
        assert!(e.starts_with(k), "{e}");
    }
    // A limit with no trial to limit is a mistake, not a setting.
    assert!(
        policy_from(&env(&[("OBOP_TRIAL_MAX_INSTANCES", "5")]))
            .unwrap_err()
            .contains("need OBOP_TRIAL_DAYS")
    );
}

#[test]
fn the_settings_reach_the_control_plane_and_a_half_given_one_stops_it() {
    let r = rig(policy(1, 1, 1));
    r.p.set_trial(None);
    r.p.configure_with(&env(&[("OBOP_TRIAL_DAYS", "21")]), "0.0.0.0:8080")
        .unwrap();
    assert_eq!(r.p.trial_policy(), Some(policy(21, 10, 5)));
    let e =
        r.p.configure_with(&env(&[("OBOP_TRIAL_DAYS", "forever")]), "0.0.0.0:8080")
            .unwrap_err();
    assert!(e.starts_with("OBOP_TRIAL_DAYS"), "{e}");
    // The start lines say what the trial is and that nothing can be bought without Stripe.
    let said = r.p.announce().join("\n");
    assert!(said.contains("only thing offered"), "{said}");
    assert!(said.contains("21 days"), "{said}");
    assert!(
        !said.contains("WARNING: Stripe is not configured"),
        "{said}"
    );
}

#[test]
fn a_trial_is_made_at_once_with_no_payment_no_key_and_an_end() {
    let r = rig(policy(14, 10, 5));
    // An AI proxy is set: a trial still gets no key, because the allowance is what a plan sells.
    let proxy = Arc::new(FakeProxy::default());
    r.p.set_llmproxy(Some(proxy.clone()));
    let tok = account(&r, "ada@example.test");
    let i = start(&r, &tok, "Acme Trading");
    assert_eq!((i.plan.as_str(), i.status.as_str()), ("trial", "running"));
    assert_eq!(i.trial_ends_at, T0 + 14 * DAY);
    assert!(!i.ai && !i.billing, "no key and no subscription");
    assert!(proxy.calls().is_empty(), "the proxy was never asked");
    let spec = r.fake.created.lock().unwrap()[0].clone();
    assert_eq!(spec.slug, "acme-trading");
    assert!(spec.ai.is_none(), "the instance is told of no AI key");
    // The instance as the sign-up app reads it.
    let j = i.to_json();
    assert_eq!(j["plan"], "trial");
    assert_eq!(j["trial_ends_at"], T0 + 14 * DAY);
}

#[test]
fn with_no_stripe_a_plan_cannot_be_made_and_asking_for_none_starts_the_trial() {
    let r = rig(policy(14, 10, 5));
    let tok = account(&r, "ada@example.test");
    for plan in ["solo", "team", "business"] {
        assert_eq!(
            r.p.create_instance_with(&tok, "acme", plan, 2, true)
                .unwrap_err(),
            PAID_NOT_OPEN
        );
    }
    assert!(r.p.list(&tok).unwrap().is_empty(), "nothing was made");
    // Through the API a request that names no plan is the trial.
    let api = Api(r.p.clone());
    let j = api.create_with(&tok, "acme", &json!({})).unwrap();
    assert_eq!(j["plan"], "trial");
    assert_eq!(j["checkout_url"], J::Null);
    wait_for(&r.p, &tok, j["id"].as_str().unwrap(), "running");
}

#[test]
fn the_trial_is_refused_where_it_is_not_offered() {
    let r = rig(policy(14, 10, 5));
    r.p.set_trial(None);
    let tok = account(&r, "ada@example.test");
    assert_eq!(
        r.p.create_instance_with(&tok, "acme", plans::TRIAL, 2, true)
            .unwrap_err(),
        trial::NOT_OFFERED
    );
}

#[test]
fn an_account_holds_one_trial_and_a_deleted_one_gives_its_place_back() {
    let r = rig(policy(14, 10, 5));
    let tok = account(&r, "ada@example.test");
    let first = start(&r, &tok, "first");
    assert_eq!(
        r.p.create_instance_with(&tok, "second", plans::TRIAL, 2, true)
            .unwrap_err(),
        ALREADY_HAVE
    );
    r.p.delete_instance(&tok, &first.id).unwrap();
    wait_gone(&r.p, &tok, &first.id);
    // The name came back with it, and so did the account's place.
    start(&r, &tok, "first");
}

#[test]
fn a_name_that_is_taken_is_refused_and_does_not_spend_a_try() {
    let r = rig(policy(14, 10, 1));
    let ada = account(&r, "ada@example.test");
    let bob = account(&r, "bob@example.test");
    start(&r, &ada, "acme");
    assert_eq!(
        r.p.create_instance_with(&bob, "acme", plans::TRIAL, 2, true)
            .unwrap_err(),
        "the name acme is taken"
    );
    // Bob's one try of the day is still his.
    start(&r, &bob, "bobs-shop");
}

#[test]
fn a_name_that_something_without_a_record_holds_is_refused_like_any_other() {
    let r = rig(policy(14, 10, 1));
    let ada = account(&r, "ada@example.test");
    r.fake.held.lock().unwrap().push("acme".into());
    for plan in [plans::TRIAL, "solo"] {
        r.p.set_trial((plan == plans::TRIAL).then(|| policy(14, 10, 1)));
        assert_eq!(
            r.p.create_instance_with(&ada, "Acme", plan, 2, true)
                .unwrap_err(),
            "the name acme is taken"
        );
    }
    assert!(r.p.list(&ada).unwrap().is_empty(), "no record was made");
    assert_eq!(*r.fake.create_calls.lock().unwrap(), 0);
    // The one try of the day is still there, and a check that cannot be made stops nobody.
    r.p.set_trial(Some(policy(14, 10, 1)));
    *r.fake.held_fail.lock().unwrap() = Some("the cell does not answer".into());
    start(&r, &ada, "other");
}

#[test]
fn the_server_holds_only_as_many_trials_as_it_is_told_and_a_deleted_one_makes_room() {
    let r = rig(policy(14, 2, 5));
    assert!(r.p.trial_open());
    let tokens: Vec<String> = ["a", "b", "c"]
        .iter()
        .map(|n| account(&r, &format!("{n}@example.test")))
        .collect();
    let a = start(&r, &tokens[0], "alpha");
    start(&r, &tokens[1], "bravo");
    assert!(
        !r.p.trial_open(),
        "full: the form says so before anyone types"
    );
    assert_eq!(
        r.p.create_instance_with(&tokens[2], "charlie", plans::TRIAL, 2, true)
            .unwrap_err(),
        FULL
    );
    r.p.delete_instance(&tokens[0], &a.id).unwrap();
    wait_gone(&r.p, &tokens[0], &a.id);
    assert!(r.p.trial_open());
    start(&r, &tokens[2], "charlie");
}

#[test]
fn a_limit_of_zero_closes_the_trial_to_new_starts_and_lets_the_running_ones_end() {
    // The switch that stops new instances without leaving trial mode: with no trial and no
    // Stripe a control plane makes free instances for anyone, so "off" must not be "unset".
    let r = rig(policy(14, 1, 5));
    let ada = account(&r, "ada@example.test");
    let bob = account(&r, "bob@example.test");
    let i = start(&r, &ada, "acme");
    r.p.set_trial(Some(policy(14, 0, 5)));
    assert!(
        !r.p.trial_open(),
        "closed: the form says so before anyone types"
    );
    assert_eq!(
        r.p.create_instance_with(&bob, "bobs-shop", plans::TRIAL, 2, true)
            .unwrap_err(),
        FULL
    );
    // A paid plan is still not for sale, and nothing was made.
    assert_eq!(
        r.p.create_instance_with(&bob, "bobs-shop", "solo", 2, true)
            .unwrap_err(),
        PAID_NOT_OPEN
    );
    assert_eq!(r.fake.created.lock().unwrap().len(), 1);
    // The trial that runs keeps its end.
    r.p.set_clock(i.trial_ends_at);
    assert_eq!(r.p.recover(), 1);
    wait_gone(&r.p, &ada, &i.id);
}

#[test]
fn an_account_cannot_keep_the_provisioner_busy_by_making_and_deleting_trials() {
    let r = rig(policy(14, 10, 2));
    let tok = account(&r, "ada@example.test");
    for round in 0..2 {
        let i = start(&r, &tok, "churn");
        r.p.delete_instance(&tok, &i.id).unwrap();
        wait_gone(&r.p, &tok, &i.id);
        assert_eq!(r.fake.created.lock().unwrap().len(), round + 1);
    }
    assert_eq!(
        r.p.create_instance_with(&tok, "churn", plans::TRIAL, 2, true)
            .unwrap_err(),
        TOO_MANY_TODAY
    );
    assert_eq!(r.fake.created.lock().unwrap().len(), 2, "nothing was made");
    // The count belongs to the account, not to the server: another account is not held up.
    let bob = account(&r, "bob@example.test");
    start(&r, &bob, "bobs-shop");
}

/// D117: an instance that is a free trial may not send mail or call other services. The switch
/// follows the state of the record, so the instance that was paid for gets it off with its next
/// settings, and one that an operator registered keeps what the operator set.
#[test]
fn a_trial_may_not_call_out_and_a_paid_instance_may_from_its_next_settings_on() {
    let r = rig(policy(14, 10, 5));
    *r.fake.image.lock().unwrap() = Some("img:1".into());
    let tok = account(&r, "ada@example.test");
    let i = start(&r, &tok, "acme");
    let switch = |v: &str| {
        vec![
            ("OBOP_CONNECTORS_OUTBOUND", v.to_string()),
            (
                "OBOP_REQUIRE_MFA_FOR_ADMINS",
                if v == "trial" { "0".into() } else { "1".into() },
            ),
        ]
    };
    assert_eq!(
        r.fake.created.lock().unwrap()[0].state_env,
        switch("trial"),
        "from its first start"
    );
    let upgrade = |image: &str| {
        r.p.upgrade_instances(image, None, false, &|_| {}).unwrap();
        r.fake.upgrade_env.lock().unwrap().last().unwrap().clone()
    };
    assert_eq!(upgrade("img:2"), switch("trial"), "a trial stays one");
    let plan = |p: &str| {
        let mut f = Fields::new();
        f.insert("plan".into(), J::from(p));
        r.p.backend.update(TABLE, &i.id, &f).unwrap();
    };
    for paid in ["solo", "team", "business"] {
        plan(paid);
        assert_eq!(
            upgrade(&format!("img:{paid}")),
            switch("on"),
            "{paid}: said, not left out, or the old value would stay"
        );
    }
    plan("");
    assert_eq!(upgrade("img:3"), vec![], "the operator's own settings");
}

#[test]
fn a_trial_ends_when_its_time_is_up_and_not_before() {
    let r = rig(policy(14, 10, 5));
    let tok = account(&r, "ada@example.test");
    let i = start(&r, &tok, "acme");
    // The last second of the last day: it is still there.
    r.p.set_clock(i.trial_ends_at - 1);
    assert_eq!(r.p.recover(), 0);
    assert_eq!(r.p.get(&tok, &i.id).unwrap().status, "running");
    // At the moment it ends, the reconciler starts the deletion and the teardown is the one a
    // person's own deletion has.
    r.p.set_clock(i.trial_ends_at);
    assert_eq!(r.p.recover(), 1);
    wait_gone(&r.p, &tok, &i.id);
    assert_eq!(*r.fake.deleted.lock().unwrap(), vec!["acme".to_string()]);
    // It is not started twice, and the name and the place are free again.
    assert_eq!(r.p.recover(), 0);
    let again = start(&r, &tok, "acme");
    assert_eq!(again.trial_ends_at, r.p.clock() + 14 * DAY);
}

#[test]
fn a_trial_that_failed_to_set_up_is_taken_away_when_its_time_is_up() {
    let r = rig(policy(1, 10, 5));
    *r.fake.fail_with.lock().unwrap() = Some("the provider is down".into());
    let tok = account(&r, "ada@example.test");
    let (i, _) =
        r.p.create_instance_with(&tok, "acme", plans::TRIAL, 2, true)
            .unwrap();
    let failed = wait_for(&r.p, &tok, &i.id, "failed");
    assert_eq!(failed.plan, "trial");
    // The person is told to delete it (the sentence of every failed set-up); it ends by itself
    // when its time is up. It holds no place meanwhile (the next test).
    assert_eq!(failed.error, recovery::SETUP_FAILED);
    r.p.set_clock(T0 + DAY);
    assert_eq!(r.p.recover(), 1);
    wait_gone(&r.p, &tok, &i.id);
}

/// The control plane after a stop in the middle of the set-up of `id`: the record is still
/// `provisioning`, `attempts` of them counted so far, its half-made service exists, and the
/// process that takes over has no thread for it. The lease of the stopped one has just run out.
fn stopped_in_the_middle(r: &Rig, id: &str, attempts: u64) -> Arc<Platform> {
    r.p.patch(
        id,
        &[
            ("status", J::from("provisioning")),
            ("provision_attempts", J::from(attempts)),
            ("lease_until", J::from(T0 + 300)),
            ("attempt_started_at", J::from(T0)),
        ],
    )
    .unwrap();
    let backend = r.p.backend.clone();
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        r.fake.clone(),
    );
    p.set_retry_policy(recovery::RetryPolicy::instant());
    p.set_clock(T0 + 299);
    assert_eq!(p.recover(), 0, "the other process may still be alive");
    p.set_clock(T0 + 300);
    p
}

#[test]
fn a_trial_whose_set_up_a_restart_cut_off_is_set_up_again() {
    let r = rig(policy(14, 10, 5));
    // Like Sliplane: a second service of the same name is refused, so the half-made one of the
    // attempt that was cut off has to be gone first.
    *r.fake.strict_names.lock().unwrap() = true;
    let tok = account(&r, "ada@example.test");
    let i = start(&r, &tok, "acme");
    let p = stopped_in_the_middle(&r, &i.id, 0);
    assert_eq!(p.recover(), 1);
    let again = wait_for(&p, &tok, &i.id, "running");
    assert_eq!((again.error.as_str(), again.plan.as_str()), ("", "trial"));
    assert_eq!(*r.fake.create_calls.lock().unwrap(), 2);
    let f = p.backend.get(TABLE, &i.id).unwrap().unwrap();
    assert_eq!(f["provision_attempts"], J::from(1u64));
    assert_eq!(
        f["trial_ends_at"],
        J::from(T0 + 14 * DAY),
        "the restart does not make the trial longer or shorter"
    );
}

#[test]
fn a_trial_that_was_cut_off_is_not_tried_for_ever() {
    // The attempt after the restart fails by itself: the end, as for every trial.
    let r = rig(policy(14, 10, 5));
    let tok = account(&r, "ada@example.test");
    let i = start(&r, &tok, "acme");
    *r.fake.fail_with.lock().unwrap() = Some("no capacity".into());
    let p = stopped_in_the_middle(&r, &i.id, 0);
    assert_eq!(p.recover(), 1);
    let failed = wait_for(&p, &tok, &i.id, "failed");
    assert_eq!(failed.error, recovery::SETUP_FAILED);
    assert_eq!(*r.fake.create_calls.lock().unwrap(), 2);

    // A control plane that stops in the middle of every attempt: the sixth is the last.
    let r = rig(policy(14, 10, 5));
    let tok = account(&r, "ada@example.test");
    let i = start(&r, &tok, "acme");
    let p = stopped_in_the_middle(&r, &i.id, recovery::MAX_ATTEMPTS - 1);
    assert_eq!(p.recover(), 1);
    wait_for(&p, &tok, &i.id, "failed");
    assert_eq!(
        *r.fake.create_calls.lock().unwrap(),
        1,
        "no attempt after the last"
    );
}

#[test]
fn a_set_up_that_failed_holds_no_place_but_a_deletion_that_failed_does() {
    // One place on the server, and a provider that is down.
    let r = rig(policy(14, 1, 5));
    *r.fake.fail_with.lock().unwrap() = Some("the provider is down".into());
    let ada = account(&r, "ada@example.test");
    let (a, _) =
        r.p.create_instance_with(&ada, "acme", plans::TRIAL, 2, true)
            .unwrap();
    wait_for(&r.p, &ada, &a.id, "failed");
    *r.fake.fail_with.lock().unwrap() = None;
    // Nothing of it is left, so it neither fills the server nor shuts its own account out: Ada
    // starts another under another name, and its own name is held until she deletes the failed one.
    assert!(
        r.p.create_instance_with(&ada, "acme", plans::TRIAL, 2, true)
            .unwrap_err()
            .contains("taken")
    );
    let second = start(&r, &ada, "acme-two");
    assert_eq!(second.status, "running");
    // The one place is now taken by a trial that runs, and a stranger is told so.
    let bob = account(&r, "bob@example.test");
    assert_eq!(
        r.p.create_instance_with(&bob, "bobs-shop", plans::TRIAL, 2, true)
            .unwrap_err(),
        FULL
    );
    // A deletion that fails leaves a service that may still be there: it keeps its place.
    *r.fake.delete_fail.lock().unwrap() = Some("the provider is down".into());
    r.p.delete_instance(&ada, &second.id).unwrap();
    let stuck = wait_for(&r.p, &ada, &second.id, "failed");
    assert_eq!(stuck.error, recovery::DELETE_FAILED);
    assert_eq!(
        r.p.create_instance_with(&bob, "bobs-shop", plans::TRIAL, 2, true)
            .unwrap_err(),
        FULL
    );
    // Once the provider answers again it is taken down, and the place is free.
    *r.fake.delete_fail.lock().unwrap() = None;
    r.p.delete_instance(&ada, &second.id).unwrap();
    wait_gone(&r.p, &ada, &second.id);
    assert_eq!(start(&r, &bob, "bobs-shop").status, "running");
}

#[test]
fn a_trial_has_no_plan_to_change_and_cannot_become_a_free_plan() {
    let r = rig(policy(14, 10, 5));
    let tok = account(&r, "ada@example.test");
    let i = start(&r, &tok, "acme");
    for plan in ["solo", "team", "business"] {
        assert_eq!(
            r.p.change_plan(&tok, &i.id, plan).unwrap_err(),
            NO_PLAN_CHANGE
        );
    }
    assert_eq!(r.p.get(&tok, &i.id).unwrap().plan, "trial");
    // There is no billing portal either: nothing was ever bought.
    assert!(r.p.billing_portal(&tok, &i.id).is_err());
}

#[test]
fn beside_the_plans_a_trial_does_not_count_against_what_a_plan_allows() {
    let r = rig(policy(14, 10, 5));
    let stripe = Arc::new(FakeStripe::new());
    r.p.set_billing(Some(stripe.clone()));
    let tok = account(&r, "ada@example.test");
    let t = start(&r, &tok, "tryout");
    // The person who liked it buys Solo, which allows one instance: the trial is not one of
    // them, and nothing was made without payment.
    let (paid, url) =
        r.p.create_instance_with(&tok, "the-real-one", "solo", 2, true)
            .unwrap();
    assert!(url.unwrap().starts_with("https://checkout.stripe.test/"));
    assert_eq!(paid.status, "awaiting_payment");
    // And a second Solo is refused as it always was, the trial not making it two.
    assert!(
        r.p.create_instance_with(&tok, "another", "solo", 2, true)
            .unwrap_err()
            .contains("the Solo plan allows 1 instance")
    );
    assert_eq!(r.p.get(&tok, &t.id).unwrap().plan, "trial");
}

#[test]
fn the_plans_reply_tells_the_sign_up_app_what_is_on_offer() {
    let r = rig(policy(14, 1, 5));
    let api = Api(r.p.clone());
    let j = api.plans().unwrap();
    assert_eq!(j["billing"], false);
    assert_eq!(j["plans_open"], false, "no plan can be bought");
    assert_eq!(j["trial"], json!({"days": 14, "open": true}));
    // Full: the app says so before the form.
    let tok = account(&r, "ada@example.test");
    start(&r, &tok, "acme");
    assert_eq!(api.plans().unwrap()["trial"]["open"], false);
    // With Stripe the plans can be bought and the trial is beside them.
    r.p.set_billing(Some(Arc::new(FakeStripe::new())));
    let j = api.plans().unwrap();
    assert_eq!(
        (j["billing"].clone(), j["plans_open"].clone()),
        (json!(true), json!(true))
    );
    assert!(j["trial"].is_object());
    // Without a trial, a control plane is what it was: plans shown, no trial.
    r.p.set_trial(None);
    r.p.set_billing(None);
    let j = api.plans().unwrap();
    assert_eq!(j["trial"], J::Null);
    assert_eq!(j["plans_open"], true);
}

#[test]
fn without_the_trial_a_control_plane_makes_free_instances_as_it_did() {
    let r = rig(policy(14, 10, 5));
    r.p.set_trial(None);
    let tok = account(&r, "ada@example.test");
    let (i, url) =
        r.p.create_instance_with(&tok, "acme", "solo", 2, true)
            .unwrap();
    assert!(url.is_none());
    assert_eq!(wait_for(&r.p, &tok, &i.id, "running").trial_ends_at, 0);
}

// ---- where the person signs in to an instance -------------------------------------------------

#[test]
fn a_listed_instance_says_where_its_back_office_is() {
    let r = rig(policy(14, 10, 5));
    let api = Api(r.p.clone());
    let tok = account(&r, "ada@example.test");
    let (i, _) =
        r.p.create_instance_with(&tok, "acme", plans::TRIAL, 2, true)
            .unwrap();
    let running = wait_for(&r.p, &tok, &i.id, "running");
    let listed = api.list(&tok).unwrap();
    assert_eq!(listed.len(), 1);
    // An instance from the image has its public site at `/` and the back office under `/admin/`.
    assert_eq!(
        listed[0]["admin_url"],
        format!("{}/admin/", running.url.trim_end_matches('/'))
    );
    assert_eq!(
        listed[0]["url"], running.url,
        "the address itself is still there"
    );
}

#[test]
fn the_back_office_address_is_the_address_and_the_path_of_the_provisioner() {
    assert_eq!(admin_url("", "/admin/"), "", "no address, no link");
    assert_eq!(
        admin_url("https://acme.test", "/admin/"),
        "https://acme.test/admin/"
    );
    assert_eq!(
        admin_url("https://acme.test/", "/admin/"),
        "https://acme.test/admin/",
        "one slash, not two"
    );
    // An instance started on this machine has the back office at its root.
    assert_eq!(
        admin_url("http://127.0.0.1:4100", "/"),
        "http://127.0.0.1:4100/"
    );
    assert_eq!(Fake::default().admin_path(), "/admin/");
    let local = provision::Local::new("obop".into(), "data".into(), None);
    assert_eq!(local.admin_path(), "/");
}
