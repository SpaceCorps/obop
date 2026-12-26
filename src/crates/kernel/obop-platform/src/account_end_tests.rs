//! The end of an account (`account_end.rs`): what is asked before, that everything of it goes and
//! in which order, that nothing in the store names the person afterwards, and that a stop at any
//! point is made good. A fake provisioner, a fake Stripe and a fake llmproxy; nothing here touches
//! a network. The way through Google is in `google_tests.rs`.

use super::*;
use account_end::{ADMINISTRATOR, BEING_DELETED, ENDING};
use billing::{Call as StripeCall, FakeStripe};
use llmproxy::{Call as ProxyCall, FakeProxy};
use obop_commands::MfaError;
use obop_storage::testing::Flaky;
use provision::Fake;
use trial::TrialPolicy;

const T0: u64 = 1_800_000_000;
const DAY: u64 = 86_400;
const ADA: &str = "ada@example.test";
const BOB: &str = "bob@example.test";
const PW: &str = "correct horse battery";

struct Rig {
    p: Arc<Platform>,
    b: Arc<dyn Backend>,
    fake: Arc<Fake>,
    stripe: Arc<FakeStripe>,
    proxy: Arc<FakeProxy>,
}

/// A control plane on a store, as a start of the process makes it.
fn plane(
    b: &Arc<dyn Backend>,
    fake: &Arc<Fake>,
    stripe: &Arc<FakeStripe>,
    proxy: &Arc<FakeProxy>,
) -> Arc<Platform> {
    let p = Platform::new(
        Arc::new(Auth::with_test_params(b.clone())),
        b.clone(),
        fake.clone(),
    );
    p.set_retry_policy(recovery::RetryPolicy::instant());
    p.set_clock(T0);
    p.set_billing(Some(stripe.clone()));
    p.set_llmproxy(Some(proxy.clone()));
    p.set_trial(Some(TrialPolicy {
        days: 14,
        max_instances: 10,
        per_account_per_day: 5,
    }));
    p
}

fn rig_on(b: Arc<dyn Backend>) -> Rig {
    let (fake, stripe, proxy) = (
        Arc::new(Fake::default()),
        Arc::new(FakeStripe::new()),
        Arc::new(FakeProxy::default()),
    );
    let p = plane(&b, &fake, &stripe, &proxy);
    Rig {
        p,
        b,
        fake,
        stripe,
        proxy,
    }
}

fn rig() -> Rig {
    rig_on(obop_storage::open("memory:").unwrap())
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

/// Every thread the platform started has ended (each one holds the platform until it returns).
fn quiet(p: &Arc<Platform>) {
    until("every thread of the platform has ended", || {
        Arc::strong_count(p) == 1
    });
}

fn runs(r: &Rig, tok: &str, id: &str) {
    until("the instance runs", || {
        r.p.get(tok, id).unwrap().status == "running"
    });
    quiet(&r.p);
}

fn trial(r: &Rig, tok: &str, name: &str) -> Instance {
    let (i, _) =
        r.p.create_instance_with(tok, name, plans::TRIAL, 2, true)
            .unwrap();
    runs(r, tok, &i.id);
    i
}

/// An event of Stripe, as it sends it.
fn deliver(r: &Rig, id: &str, ty: &str, object: J) {
    let body = json!({"id": id, "type": ty, "data": {"object": object}}).to_string();
    let sig = FakeStripe::signed(&body, now());
    r.p.stripe_webhook(
        &|n| (n == "stripe-signature").then(|| sig.clone()),
        body.as_bytes(),
    )
    .unwrap();
}

/// The event of the finished and paid page of the instance `id`.
fn finished_page(r: &Rig, event: &str, id: &str, sub: &str) {
    let page = r.stripe.page_of(id).unwrap().id;
    deliver(
        r,
        event,
        "checkout.session.completed",
        json!({"id": page, "client_reference_id": id, "customer": format!("cus_{sub}"),
            "subscription": sub, "mode": "subscription", "payment_status": "paid"}),
    );
}

/// An instance on a plan, paid for.
fn paid(r: &Rig, tok: &str, name: &str, sub: &str) -> Instance {
    let (i, _) =
        r.p.create_instance_with(tok, name, "solo", 2, true)
            .unwrap();
    finished_page(r, &format!("evt_{sub}"), &i.id, sub);
    runs(r, tok, &i.id);
    i
}

/// Everything the store holds, a line each: records and short-lived values, keys included.
fn everything(b: &Arc<dyn Backend>) -> Vec<String> {
    let mut all = Vec::new();
    b.export(100, &mut |rows| {
        for (model, id, f) in rows {
            all.push(format!("{model}/{id} {}", J::Object(f.clone())));
        }
        Ok(())
    })
    .unwrap();
    all.extend(
        b.kv_scan("")
            .unwrap()
            .into_iter()
            .map(|(k, v)| format!("value {k} {v}")),
    );
    all
}

/// The lines of the store that hold one of the words.
fn naming(b: &Arc<dyn Backend>, words: &[&str]) -> Vec<String> {
    everything(b)
        .into_iter()
        .filter(|l| words.iter().any(|w| l.contains(w)))
        .collect()
}

fn gone(r: &Rig, name: &str) {
    until("the account is gone", || {
        r.b.get("auth_user", name).unwrap().is_none()
    });
    quiet(&r.p);
}

// ---- everything goes ------------------------------------------------------------------------------

#[test]
fn an_account_goes_with_its_instances_and_nothing_names_the_person_afterwards() {
    let r = rig();
    let ada = r.p.signup(ADA, PW).unwrap();
    let elsewhere = r.p.login(ADA, PW).unwrap();
    // An instance that was deleted before is a record that names her too.
    let old = {
        let o = paid(&r, &ada, "Old Loom", "sub_old");
        r.p.delete_instance(&ada, &o.id).unwrap();
        quiet(&r.p);
        o
    };
    let plan = paid(&r, &ada, "Analytical Engines", "sub_ada");
    let free = trial(&r, &ada, "Difference Works");
    // The security log knows an instance by its address: one line of this kind for her instance.
    r.p.mint_update_token(&plan.slug).unwrap();
    // Somebody else, whose records must not change.
    let bob = r.p.signup(BOB, PW).unwrap();
    let his = trial(&r, &bob, "Bobs Bikes");
    r.p.mint_update_token(&his.slug).unwrap();
    let of_bob = naming(&r.b, &[BOB, "bobs-bikes", "Bobs Bikes"]);
    assert!(of_bob.len() >= 4, "{of_bob:#?}");
    let words = [
        ADA,
        "analytical-engines",
        "Analytical Engines",
        "difference-works",
        "Difference Works",
        "old-loom",
        "Old Loom",
    ];
    assert!(
        naming(&r.b, &words)
            .iter()
            .any(|l| l.starts_with("security_event/") && l.contains("analytical-engines")),
        "the log names the instance before"
    );

    assert_eq!(r.p.delete_account(&ada, PW, None, None), Ok(2));
    // Everywhere signed out, at once, and nobody gets in again.
    assert!(r.p.me(&ada).is_err());
    assert!(r.p.me(&elsewhere).is_err());
    assert!(r.p.login(ADA, PW).is_err());
    gone(&r, ADA);

    let mut down = r.fake.deleted.lock().unwrap().clone();
    down.sort();
    assert_eq!(down, ["analytical-engines", "difference-works", "old-loom"]);
    let cancelled: Vec<_> = r
        .stripe
        .calls()
        .into_iter()
        .filter(|c| matches!(c, StripeCall::Cancel(s) if s == "sub_ada"))
        .collect();
    assert_eq!(cancelled.len(), 1, "her subscription ended");
    assert!(
        r.proxy.live_keys().is_empty(),
        "and so did the keys of her plans"
    );
    assert!(
        r.proxy
            .calls()
            .iter()
            .any(|c| matches!(c, ProxyCall::Delete(_)))
    );

    assert_eq!(naming(&r.b, &words), Vec::<String>::new());
    // What stays says that an instance existed, on which plan, and which customer it was at Stripe.
    for (id, plan_id, customer) in [
        (&plan.id, "solo", "cus_sub_ada"),
        (&old.id, "solo", "cus_sub_old"),
        (&free.id, "trial", ""),
    ] {
        let f = r.b.get(TABLE, id).unwrap().unwrap();
        assert_eq!(f["status"], "deleted");
        assert_eq!(f["plan"], plan_id);
        assert_eq!(f["stripe_customer"], customer);
        assert_eq!(f["stripe_subscription"], "", "it ended");
        assert!(f["created_at"].as_u64().unwrap() > 0);
    }
    let ends: Vec<_> =
        r.b.find(obop_auth::EVENT_TABLE, "kind", &J::from("account_deleted"))
            .unwrap();
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0].1["user"], "-");
    assert_eq!(ends[0].1["actor"], "person");
    // Everybody else is as before.
    assert_eq!(
        naming(&r.b, &[BOB, "bobs-bikes", "Bobs Bikes"]),
        of_bob,
        "another account was touched"
    );
    assert_eq!(r.p.list(&bob).unwrap().len(), 1);

    // The address is free: a new account of it has none of the old one's instances, and the name
    // of an instance is free as well.
    let again = r.p.signup(ADA, "another long password").unwrap();
    assert!(r.p.list(&again).unwrap().is_empty());
    trial(&r, &again, "Difference Works");
}

/// The address of an instance is free again when it is gone, so the log can hold lines about two
/// instances under one address. Only those of the person who goes are changed.
#[test]
fn the_lines_of_a_later_instance_at_the_same_address_are_left_alone() {
    let r = rig();
    let ada = r.p.signup(ADA, PW).unwrap();
    let first = trial(&r, &ada, "Loom");
    r.p.mint_update_token("loom").unwrap();
    r.p.delete_instance(&ada, &first.id).unwrap();
    quiet(&r.p);
    // An hour later somebody else takes the address.
    r.p.set_clock(T0 + 3600);
    let bob = r.p.signup(BOB, PW).unwrap();
    let his = trial(&r, &bob, "Loom");
    r.p.mint_update_token("loom").unwrap();
    // The id of a line begins with its time.
    let lines = |user: &str| -> Vec<String> {
        r.b.find(obop_auth::EVENT_TABLE, "user", &J::from(user))
            .unwrap()
            .into_iter()
            .map(|(id, _)| id[..12].to_string())
            .collect()
    };
    let (hers_at, his_at) = (format!("{T0:012}"), format!("{:012}", T0 + 3600));
    assert_eq!(lines("loom"), [hers_at.clone(), his_at.clone()]);
    assert_eq!(r.p.delete_account(&ada, PW, None, None), Ok(0));
    assert_eq!(naming(&r.b, &[ADA]), Vec::<String>::new());
    assert_eq!(lines("loom"), [his_at], "his line is still his");
    assert_eq!(lines(&first.id), [hers_at], "hers is about a nameless one");
    assert_eq!(r.p.list(&bob).unwrap()[0].id, his.id);
}

// ---- what is asked --------------------------------------------------------------------------------

#[test]
fn the_password_is_asked_for_and_misses_are_counted() {
    let r = rig();
    let ada = r.p.signup(ADA, PW).unwrap();
    trial(&r, &ada, "Loom");
    let before = everything(&r.b).len();
    for _ in 0..5 {
        assert_eq!(
            r.p.delete_account(&ada, "not the password", None, None),
            Err(MfaError::BadPassword)
        );
    }
    // Not even the right one now: the pause of the sign-in.
    assert!(matches!(
        r.p.delete_account(&ada, PW, None, None),
        Err(MfaError::Locked(_))
    ));
    assert_eq!(r.p.me(&ada).unwrap(), ADA, "still signed in");
    assert!(r.b.list(ENDING).unwrap().is_empty());
    assert_eq!(r.fake.deleted.lock().unwrap().len(), 0);
    assert!(everything(&r.b).len() >= before);
    // A session nobody has is not asked anything.
    assert_eq!(
        r.p.delete_account("obs_nobody", PW, None, None),
        Err(MfaError::Expired)
    );
}

#[test]
fn an_administrator_of_the_control_plane_is_not_deleted_here() {
    let r = rig();
    r.p.auth
        .create_user("root@example.test", PW, &["platform.admin".to_string()])
        .unwrap();
    let tok = r.p.login("root@example.test", PW).unwrap();
    assert_eq!(
        r.p.delete_account(&tok, PW, None, None),
        Err(MfaError::Invalid(ADMINISTRATOR.into()))
    );
    assert!(r.p.me(&tok).is_ok());
    assert!(r.b.list(ENDING).unwrap().is_empty());
}

// ---- money ----------------------------------------------------------------------------------------

/// What was paid for an instance the person had is not money for nothing, although the account's end
/// takes its address off the record: not when the end of the subscription is refused while the
/// account goes and is made later, and not when events of Stripe come after everything is gone.
#[test]
fn what_was_paid_for_a_used_instance_is_not_flagged_once_the_account_is_gone() {
    let r = rig();
    // Stripe tells the same time as this control plane.
    r.stripe.set_clock(T0);
    let ada = r.p.signup(ADA, PW).unwrap();
    let i = paid(&r, &ada, "Loom", "sub_ada");
    *r.stripe.fail.lock().unwrap() = Some("Stripe is away".into());
    assert_eq!(r.p.delete_account(&ada, PW, None, None), Ok(1));
    gone(&r, ADA);
    let record = || r.b.get(TABLE, &i.id).unwrap().unwrap();
    assert_eq!(record()["stripe_subscription"], "sub_ada", "still to end");
    *r.stripe.fail.lock().unwrap() = None;
    r.p.reconcile();
    quiet(&r.p);
    assert_eq!(
        record()["stripe_subscription"],
        "",
        "ended at the next pass"
    );
    assert_ne!(record().get("refund_due"), Some(&J::Bool(true)));
    finished_page(&r, "evt_late_page", &i.id, "sub_ada");
    deliver(
        &r,
        "evt_late_invoice",
        "invoice.paid",
        json!({"subscription": "sub_ada", "status_transitions": {"paid_at": T0}}),
    );
    assert_ne!(record().get("refund_due"), Some(&J::Bool(true)));
    let said = r.p.alerts();
    assert!(said.iter().all(|a| !a.contains("refund")), "{said:?}");
}

/// Nobody can sign in any more to stop the payments, so the subscription of an instance that runs
/// does not wait for a teardown that fails.
#[test]
fn a_subscription_ends_although_its_instance_cannot_be_deleted_yet() {
    let r = rig();
    r.stripe.set_clock(T0);
    let ada = r.p.signup(ADA, PW).unwrap();
    let i = paid(&r, &ada, "Loom", "sub_ada");
    *r.fake.delete_fail.lock().unwrap() = Some("the provider is away".into());
    assert_eq!(r.p.delete_account(&ada, PW, None, None), Ok(1));
    quiet(&r.p);
    let f = r.b.get(TABLE, &i.id).unwrap().unwrap();
    assert_eq!(f["status"], "failed");
    assert_eq!(f["stripe_subscription"], "", "it takes nothing more");
    assert_ne!(f.get("refund_due"), Some(&J::Bool(true)), "it was used");
    let cancels = r
        .stripe
        .calls()
        .into_iter()
        .filter(|c| matches!(c, StripeCall::Cancel(s) if s == "sub_ada"));
    assert_eq!(cancels.count(), 1);
    *r.fake.delete_fail.lock().unwrap() = None;
    r.p.reconcile();
    gone(&r, ADA);
}

/// A set-up that runs is let finish, and keeps its subscription until then: one that is given up
/// ends it itself and flags the money for a refund, which an end ahead of that would lose.
#[test]
fn a_paid_set_up_that_fails_while_the_account_goes_is_flagged_for_a_refund() {
    let r = rig();
    r.p.set_retry_policy(recovery::RetryPolicy {
        quick: [0; 3],
        slow: [300; 3],
        lease: 300,
    });
    *r.fake.fail_with.lock().unwrap() = Some("no room".into());
    let ada = r.p.signup(ADA, PW).unwrap();
    let (i, _) =
        r.p.create_instance_with(&ada, "Loom", "solo", 2, true)
            .unwrap();
    finished_page(&r, "evt_sub_ada", &i.id, "sub_ada");
    quiet(&r.p);
    assert_eq!(r.p.delete_account(&ada, PW, None, None), Ok(1));
    let record = || r.b.get(TABLE, &i.id).unwrap().unwrap();
    assert_eq!(record()["status"], "provisioning");
    assert_eq!(record()["stripe_subscription"], "sub_ada", "not over yet");
    for hour in 1..=5 {
        r.p.set_clock(T0 + hour * 3600);
        r.p.reconcile();
        quiet(&r.p);
    }
    gone(&r, ADA);
    assert_eq!(record()["refund_due"], true, "paid for and never made");
    assert_eq!(record()["stripe_subscription"], "");
}

// ---- while it goes --------------------------------------------------------------------------------

/// A request that passed its sign-in a moment before the account began to go makes nothing: the
/// note is read under the lock an instance is made under.
#[test]
fn an_account_that_is_being_deleted_gets_no_new_instance() {
    let r = rig();
    let ada = r.p.signup(ADA, PW).unwrap();
    let mut note = Fields::new();
    note.insert("by".into(), J::from("person"));
    note.insert("at".into(), J::from(T0));
    r.b.insert(ENDING, ADA, &note).unwrap();
    for plan in [plans::TRIAL, "solo"] {
        assert_eq!(
            r.p.create_instance_with(&ada, "Loom", plan, 2, true)
                .unwrap_err(),
            BEING_DELETED
        );
    }
    assert!(r.b.list(TABLE).unwrap().is_empty());
}

/// Taking down what is half made would leave the other half behind, so a set-up ends first.
#[test]
fn an_instance_that_is_being_set_up_is_finished_and_then_taken_down() {
    let r = rig();
    let ada = r.p.signup(ADA, PW).unwrap();
    *r.fake.wait_for_service.lock().unwrap() = true;
    let up = r.fake.coming_up.lock().unwrap();
    let (i, _) =
        r.p.create_instance_with(&ada, "Loom", plans::TRIAL, 2, true)
            .unwrap();
    until("the service is made", || {
        r.fake.live.lock().unwrap().contains("loom")
    });
    assert_eq!(r.p.delete_account(&ada, PW, None, None), Ok(1));
    r.p.reconcile();
    assert!(r.fake.deleted.lock().unwrap().is_empty(), "not yet");
    assert!(r.b.get("auth_user", ADA).unwrap().is_some());
    drop(up);
    until("the set-up ends", || {
        r.b.get(TABLE, &i.id).unwrap().unwrap()["status"] == "running"
    });
    quiet(&r.p);
    r.p.reconcile();
    gone(&r, ADA);
    assert_eq!(*r.fake.deleted.lock().unwrap(), ["loom"]);
    assert_eq!(naming(&r.b, &[ADA, "loom", "Loom"]), Vec::<String>::new());
}

/// A provider that refuses to delete keeps the account waiting; the operator hears of it after a
/// day, once a day, with the ids of the instances and no name.
#[test]
fn an_instance_that_cannot_be_deleted_keeps_the_account_waiting_and_the_operator_is_told() {
    let r = rig();
    let ada = r.p.signup(ADA, PW).unwrap();
    let i = trial(&r, &ada, "Loom");
    *r.fake.delete_fail.lock().unwrap() = Some("the provider is away".into());
    assert_eq!(r.p.delete_account(&ada, PW, None, None), Ok(1));
    quiet(&r.p);
    assert_eq!(r.b.get(TABLE, &i.id).unwrap().unwrap()["status"], "failed");
    let told = || {
        r.p.alerts()
            .into_iter()
            .filter(|a| a.contains("an account that was to be deleted"))
            .collect::<Vec<_>>()
    };
    for (after, times) in [(3600, 0), (DAY + 60, 1), (DAY + 360, 1), (2 * DAY + 120, 2)] {
        r.p.set_clock(T0 + after);
        r.p.reconcile();
        quiet(&r.p);
        assert_eq!(told().len(), times, "after {after} seconds");
    }
    assert!(told()[0].contains(&i.id));
    assert!(!told()[0].contains(ADA) && !told()[0].contains("loom"));
    // The provider is back: the next pass finishes it.
    *r.fake.delete_fail.lock().unwrap() = None;
    r.p.reconcile();
    gone(&r, ADA);
    assert_eq!(naming(&r.b, &[ADA, "loom"]), Vec::<String>::new());
}

// ---- a stop in the middle -------------------------------------------------------------------------

/// A process is cut off from its store at one position after the other, for good, and a new one
/// takes over. Either nothing had begun (the person is still in and asks again) or the account goes
/// to the end, and nothing is left that names the person.
#[test]
fn a_stop_at_any_point_is_made_good_by_the_next_start() {
    let (mut whole, mut finished) = (0, 0);
    for at in 0.. {
        let b = obop_storage::open("memory:").unwrap();
        // The way the first process reaches the store. From the position on it reaches nothing any
        // more, for good, so whatever its threads still try changes nothing.
        let way = Flaky::new(b.clone());
        let old = rig_on(way.clone());
        let ada = old.p.signup(ADA, PW).unwrap();
        trial(&old, &ada, "Loom");
        old.p.mint_update_token("loom").unwrap();
        let refused = way.refused();
        way.refuse_calls_after(at, i64::MAX);
        let said = old.p.delete_account(&ada, PW, None, None);
        until("the first process is done or cut off", || {
            Arc::strong_count(&old.p) == 1 || way.refused() > refused
        });
        let hit = way.refused() > refused;
        // A thread that waits for the store to answer again keeps the lock it holds, and a process
        // that is gone holds none: such a thread gets the store back, so that it ends.
        for _ in 0..20 {
            if Arc::strong_count(&old.p) > 1 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        if Arc::strong_count(&old.p) > 1 {
            way.refuse_call_after(0);
            quiet(&old.p);
        }
        let r = Rig {
            p: plane(&b, &old.fake, &old.stripe, &old.proxy),
            b,
            fake: old.fake.clone(),
            stripe: old.stripe.clone(),
            proxy: old.proxy.clone(),
        };
        let p = &r.p;
        // Beyond the lease of whatever the old process was doing.
        p.set_clock(T0 + 3600);
        for _ in 0..4 {
            p.reconcile();
            quiet(p);
        }
        if r.b.get("auth_user", ADA).unwrap().is_some() {
            assert!(said.is_err(), "refused at {at}: said to begin, and did not");
            assert_eq!(p.list(&ada).unwrap().len(), 1, "refused at {at}");
            assert!(p.login(ADA, PW).is_ok(), "refused at {at}");
            whole += 1;
        } else {
            assert_eq!(
                naming(&r.b, &[ADA, "loom", "Loom"]),
                Vec::<String>::new(),
                "refused at {at}"
            );
            assert_eq!(*r.fake.deleted.lock().unwrap().last().unwrap(), "loom");
            finished += 1;
        }
        if !hit {
            break;
        }
    }
    assert!(whole >= 3 && finished >= 10, "{whole} and {finished}");
}

/// The same with one refusal at a time, which the process itself outlives.
#[test]
fn a_refusal_at_any_point_is_made_good_by_the_next_pass() {
    for at in 0.. {
        let (flaky, b) = Flaky::memory();
        let r = rig_on(b);
        let ada = r.p.signup(ADA, PW).unwrap();
        trial(&r, &ada, "Loom");
        let refused = flaky.refused();
        flaky.refuse_call_after(at);
        let said = r.p.delete_account(&ada, PW, None, None);
        quiet(&r.p);
        let hit = flaky.refused() > refused;
        for n in 1..=4 {
            r.p.set_clock(T0 + n * 3600);
            r.p.reconcile();
            quiet(&r.p);
        }
        if r.b.get("auth_user", ADA).unwrap().is_some() {
            assert!(said.is_err(), "refused at {at}: said to begin, and did not");
            assert_eq!(r.p.delete_account(&ada, PW, None, None), Ok(1));
            gone(&r, ADA);
        }
        assert_eq!(
            naming(&r.b, &[ADA, "loom", "Loom"]),
            Vec::<String>::new(),
            "refused at {at}"
        );
        if !hit {
            break;
        }
    }
}
