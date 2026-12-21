//! Recovery of provisioning and deletion (D110; audit BIL2, BIL3, SGN2, PRX2, PRX5) with a fake
//! Stripe, a fake llmproxy and a fake provisioner. The waits of the policy are zero or the clock
//! is moved by the test: nothing here sleeps for a backoff and nothing touches a network.

use super::*;
use billing::{Call as StripeCall, FakeStripe};
use llmproxy::LlmProxy;
use llmproxy::{Call as ProxyCall, FakeProxy};
use provision::Fake;
use recovery::{
    MAX_ATTEMPTS, RetryPolicy, SETUP_FAILED, SETUP_FAILED_CANCELLING, SETUP_FAILED_REFUNDED,
};

const T0: u64 = 1_800_000_000;

struct Rig {
    p: Arc<Platform>,
    fake: Arc<Fake>,
    stripe: Arc<FakeStripe>,
    proxy: Arc<FakeProxy>,
    tok: String,
}

fn rig(policy: RetryPolicy) -> Rig {
    rig_on(obop_storage::open("memory:").unwrap(), policy)
}

/// A rig on a store of the test's own choice (one that can be made to interleave or to fail).
fn rig_on(backend: Arc<dyn Backend>, policy: RetryPolicy) -> Rig {
    let fake = Arc::new(Fake::default());
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        fake.clone(),
    );
    let stripe = Arc::new(FakeStripe::new());
    let proxy = Arc::new(FakeProxy::default());
    p.set_retry_policy(policy);
    p.set_billing(Some(stripe.clone()));
    p.set_llmproxy(Some(proxy.clone()));
    let tok = p
        .signup("ada@example.test", "correct horse battery")
        .unwrap();
    Rig {
        p,
        fake,
        stripe,
        proxy,
        tok,
    }
}

/// The waits of the real policy, none of the sleeping: attempts 1 to 3 follow each other at
/// once, the later ones wait for the clock.
fn slow_only() -> RetryPolicy {
    RetryPolicy {
        quick: [0; 3],
        ..RetryPolicy::default()
    }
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

fn rec(p: &Platform, id: &str) -> Fields {
    p.backend.get(TABLE, id).unwrap().unwrap()
}

fn num(p: &Platform, id: &str, k: &str) -> u64 {
    rec(p, id).get(k).and_then(J::as_u64).unwrap_or(0)
}

fn status(p: &Platform, id: &str) -> String {
    rec(p, id)["status"].as_str().unwrap().to_string()
}

/// The work on `id` has ended (the thread that did it let go of its claim).
fn idle(p: &Platform, id: &str) {
    until("the thread lets go", || !p.is_active(id));
}

fn deliver(p: &Arc<Platform>, id: &str, body: &str) {
    let sig = FakeStripe::signed(body, now());
    p.stripe_webhook(
        &|n| (n == "stripe-signature").then(|| sig.clone()),
        body.as_bytes(),
    )
    .unwrap_or_else(|e| panic!("event {id}: {e:?}"));
}

/// A new instance whose checkout was paid: the record is `provisioning` and a thread is on it.
fn pay(r: &Rig, name: &str) -> String {
    pay_as(r, &r.tok, name)
}

/// The same for the account that holds `tok`.
fn pay_as(r: &Rig, tok: &str, name: &str) -> String {
    let (i, url) =
        r.p.create_instance_with(tok, name, "solo", 2, true)
            .unwrap();
    assert!(url.is_some());
    deliver(
        &r.p,
        name,
        &json!({"id": format!("evt_{name}"), "type": "checkout.session.completed",
            "data": {"object": {"client_reference_id": i.id, "customer": format!("cus_{name}"),
                "subscription": format!("sub_{name}"), "mode": "subscription",
                "payment_status": "paid"}}})
        .to_string(),
    );
    i.id
}

fn cancels(r: &Rig) -> usize {
    r.stripe
        .calls()
        .iter()
        .filter(|c| matches!(c, StripeCall::Cancel(_)))
        .count()
}

fn generates(r: &Rig) -> Vec<llmproxy::NewKey> {
    r.proxy
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            ProxyCall::Generate(k) => Some(k),
            _ => None,
        })
        .collect()
}

/// The fake proxy with a hand on each call. A `before` hook runs once, on the thread that makes
/// the call, right before the call is answered: another writer doing its part in the middle of
/// this one. It does not run while the hook list is locked, so a hook may make calls of its own.
struct Hooked {
    inner: Arc<FakeProxy>,
    before: std::sync::Mutex<Vec<(&'static str, Hook)>>,
}

type Hook = Box<dyn FnOnce() + Send>;

impl Hooked {
    /// Put a hooked proxy in front of the rig's fake: the log of `r.proxy` stays the one record.
    fn on(r: &Rig) -> Arc<Hooked> {
        let h = Arc::new(Hooked {
            inner: r.proxy.clone(),
            before: std::sync::Mutex::new(Vec::new()),
        });
        r.p.set_llmproxy(Some(h.clone()));
        h
    }

    fn before(&self, op: &'static str, f: impl FnOnce() + Send + 'static) {
        self.before.lock().unwrap().push((op, Box::new(f)));
    }

    fn run(&self, op: &str) {
        let hook = {
            let mut b = self.before.lock().unwrap();
            b.iter().position(|(o, _)| *o == op).map(|i| b.remove(i).1)
        };
        if let Some(f) = hook {
            f();
        }
    }
}

impl LlmProxy for Hooked {
    fn generate(&self, key: &llmproxy::NewKey) -> Result<llmproxy::GeneratedKey, String> {
        self.run("generate");
        self.inner.generate(key)
    }
    fn update(&self, key_id: &str, limits: &llmproxy::KeyLimits) -> Result<(), String> {
        self.run("update");
        self.inner.update(key_id, limits)
    }
    fn block(&self, key_id: &str) -> Result<(), String> {
        self.run("block");
        self.inner.block(key_id)
    }
    fn unblock(&self, key_id: &str) -> Result<(), String> {
        self.run("unblock");
        self.inner.unblock(key_id)
    }
    fn delete(&self, key_id: &str) -> Result<(), String> {
        self.run("delete");
        self.inner.delete(key_id)
    }
    fn info(&self, key_id: &str) -> Result<llmproxy::KeyInfo, String> {
        self.inner.info(key_id)
    }
    fn base_url(&self) -> String {
        self.inner.base_url()
    }
}

/// An end of the subscription of `name`, as Stripe sends it.
fn subscription_ends(p: &Arc<Platform>, name: &str) {
    deliver(
        p,
        "sub",
        &json!({"id": format!("evt_{name}_gone"), "type": "customer.subscription.deleted",
            "data": {"object": {"id": format!("sub_{name}")}}})
        .to_string(),
    );
}

#[test]
fn a_failure_that_goes_away_is_retried_and_the_customer_never_sees_failed() {
    let r = rig(RetryPolicy::instant());
    r.fake.fail_next(2, "no capacity");
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    assert_eq!(*r.fake.create_calls.lock().unwrap(), 3);
    assert_eq!(r.fake.created.lock().unwrap().len(), 1);
    assert_eq!(num(&r.p, &id, "provision_attempts"), 2);
    let f = rec(&r.p, &id);
    assert_eq!(f["failure"], "", "a set-up that worked has no failure");
    assert_eq!(f["error"], "");
    assert_eq!(
        f["stripe_subscription"], "sub_acme-shop",
        "still subscribed"
    );
    assert_eq!(cancels(&r), 0);
    assert_eq!(num(&r.p, &id, "lease_until"), 0);
    assert!(r.p.alerts().is_empty());
    // One key per instance, whatever the number of attempts: each failed attempt deleted its
    // key before the next made one, and every one of them used the alias of the instance.
    let keys = generates(&r);
    assert_eq!(keys.len(), 3);
    assert!(keys.iter().all(|k| k.alias == format!("obop-{id}")));
    assert_eq!(
        r.proxy.live_keys(),
        [(format!("obop-{id}"), "hash-3".into())]
    );
    assert_eq!(f["ai_key_id"], "hash-3");
    assert!(
        r.proxy
            .calls()
            .contains(&ProxyCall::Delete("hash-1".into()))
            && r.proxy
                .calls()
                .contains(&ProxyCall::Delete("hash-2".into()))
    );
    assert!(
        r.proxy
            .calls()
            .iter()
            .all(|c| !matches!(c, ProxyCall::DeleteAlias(_))),
        "no key was found by its alias: the ids were known"
    );
}

#[test]
fn a_proxy_that_is_down_for_a_while_does_not_fail_a_paid_instance() {
    let r = rig(RetryPolicy::instant());
    *r.proxy.fail_next.lock().unwrap() = vec![("generate".into(), 2, "proxy down".into())];
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    assert_eq!(num(&r.p, &id, "provision_attempts"), 2);
    assert_eq!(cancels(&r), 0);
    assert_eq!(
        *r.fake.create_calls.lock().unwrap(),
        1,
        "the provisioner was only asked once the key existed"
    );
    assert_eq!(r.proxy.live_keys().len(), 1);
    assert!(r.fake.created.lock().unwrap()[0].ai.is_some());
}

#[test]
fn six_failures_end_it_cancel_the_subscription_flag_the_refund_and_say_so_once() {
    let r = rig(RetryPolicy::instant());
    *r.fake.fail_with.lock().unwrap() = Some(
        "no capacity for OBOP_SECRET_KEY=deadbeef at postgres://obop:hunter2@db.example/x".into(),
    );
    let id = pay(&r, "acme-shop");
    until("failed", || status(&r.p, &id) == "failed");
    idle(&r.p, &id);
    assert_eq!(*r.fake.create_calls.lock().unwrap(), 6);
    let f = rec(&r.p, &id);
    assert_eq!(f["error"], SETUP_FAILED_REFUNDED);
    assert_eq!(f["refund_due"], true);
    assert_eq!(f["provision_attempts"], 6);
    assert_eq!(f["stripe_subscription"], "", "the subscription is gone");
    assert_eq!(f["phase"], "");
    assert_eq!(num(&r.p, &id, "lease_until"), 0);
    assert_eq!(num(&r.p, &id, "next_attempt_at"), 0);
    // What the provisioner said is kept for the operator, without its secrets, and never shown.
    let why = f["failure"].as_str().unwrap();
    assert!(why.contains("no capacity"), "{why}");
    assert!(
        !why.contains("deadbeef") && !why.contains("hunter2"),
        "{why}"
    );
    let shown = r.p.get(&r.tok, &id).unwrap().to_json().to_string();
    assert!(
        !shown.contains("no capacity") && !shown.contains("deadbeef"),
        "{shown}"
    );
    // The subscription was cancelled once, nothing was refunded by the control plane, the key
    // is gone, and the operator was told exactly once.
    assert_eq!(
        r.stripe
            .calls()
            .iter()
            .filter(|c| matches!(c, StripeCall::Cancel(s) if s == "sub_acme-shop"))
            .count(),
        1
    );
    assert!(r.proxy.live_keys().is_empty());
    assert_eq!(
        r.p.alerts(),
        [format!(
            "ALERT obop-platform: paid instance {id} could not be set up; subscription cancelled; refund due"
        )]
    );
    // The person can delete it; the name comes back; the refund flag stays on the record.
    r.p.delete_instance(&r.tok, &id).unwrap();
    until("deleted", || status(&r.p, &id) == "deleted");
    idle(&r.p, &id);
    assert_eq!(rec(&r.p, &id)["refund_due"], true);
    assert_eq!(
        cancels(&r),
        1,
        "a cancelled subscription is not cancelled again"
    );
}

#[test]
fn an_instance_that_was_never_charged_fails_at_once_and_is_not_retried() {
    let r = rig(RetryPolicy::instant());
    r.p.set_billing(None);
    r.p.set_llmproxy(None);
    *r.fake.fail_with.lock().unwrap() = Some("no capacity".into());
    let (i, _) =
        r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
            .unwrap();
    until("failed", || status(&r.p, &i.id) == "failed");
    idle(&r.p, &i.id);
    assert_eq!(*r.fake.create_calls.lock().unwrap(), 1);
    let f = rec(&r.p, &i.id);
    assert_eq!(
        (f["error"].as_str().unwrap(), f["refund_due"].clone()),
        (SETUP_FAILED, json!(false))
    );
    assert!(r.p.alerts().is_empty());
}

#[test]
fn the_later_attempts_wait_five_fifteen_and_forty_five_minutes_and_each_is_the_reconcilers() {
    let r = rig(slow_only());
    r.p.set_clock(T0);
    *r.fake.fail_with.lock().unwrap() = Some("no capacity".into());
    let id = pay(&r, "acme-shop");
    // Three attempts follow each other; then the instance waits, still "setting up".
    until("three attempts", || {
        num(&r.p, &id, "provision_attempts") == 3 && num(&r.p, &id, "lease_until") == 0
    });
    idle(&r.p, &id);
    let f = rec(&r.p, &id);
    assert_eq!(f["status"], "provisioning");
    assert_eq!(f["phase"], recovery::RETRYING);
    assert_eq!(f["error"], "");
    assert_eq!(num(&r.p, &id, "next_attempt_at"), T0 + 300);
    assert_eq!(*r.fake.create_calls.lock().unwrap(), 3);
    assert_eq!(cancels(&r), 0);

    // Not yet.
    r.p.set_clock(T0 + 299);
    assert_eq!(r.p.recover(), 0);
    assert_eq!(*r.fake.create_calls.lock().unwrap(), 3);

    // Attempt 4 at +5 minutes, which fails and waits 15 minutes more.
    r.p.set_clock(T0 + 300);
    assert_eq!(r.p.recover(), 1);
    until("attempt 4", || {
        num(&r.p, &id, "provision_attempts") == 4 && num(&r.p, &id, "lease_until") == 0
    });
    idle(&r.p, &id);
    assert_eq!(num(&r.p, &id, "next_attempt_at"), T0 + 300 + 900);
    r.p.set_clock(T0 + 300 + 899);
    assert_eq!(r.p.reconcile(), 0);

    // Attempt 5 at +15 minutes more; attempt 6 at +45 minutes more is the last.
    r.p.set_clock(T0 + 300 + 900);
    assert_eq!(r.p.reconcile(), 1);
    until("attempt 5", || {
        num(&r.p, &id, "provision_attempts") == 5 && num(&r.p, &id, "lease_until") == 0
    });
    idle(&r.p, &id);
    assert_eq!(num(&r.p, &id, "next_attempt_at"), T0 + 300 + 900 + 2700);
    assert_eq!(status(&r.p, &id), "provisioning");
    r.p.set_clock(T0 + 300 + 900 + 2700);
    assert_eq!(r.p.reconcile(), 1);
    until("failed", || status(&r.p, &id) == "failed");
    idle(&r.p, &id);
    assert_eq!(*r.fake.create_calls.lock().unwrap(), 6);
    let f = rec(&r.p, &id);
    assert_eq!(
        (f["refund_due"].clone(), f["error"].as_str().unwrap()),
        (json!(true), SETUP_FAILED_REFUNDED)
    );
    assert_eq!(cancels(&r), 1);
    assert_eq!(r.p.alerts().len(), 1);
    // Nothing starts again.
    r.p.set_clock(T0 + 100_000);
    assert_eq!(r.p.reconcile(), 0);
}

#[test]
fn an_attempt_the_reconciler_starts_can_succeed_and_the_subscription_stays() {
    let r = rig(slow_only());
    r.p.set_clock(T0);
    *r.fake.fail_with.lock().unwrap() = Some("no capacity".into());
    let id = pay(&r, "acme-shop");
    until("waiting", || {
        num(&r.p, &id, "provision_attempts") == 3 && num(&r.p, &id, "lease_until") == 0
    });
    idle(&r.p, &id);
    *r.fake.fail_with.lock().unwrap() = None;
    r.p.set_clock(T0 + 300);
    assert_eq!(r.p.reconcile(), 1);
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    let f = rec(&r.p, &id);
    assert_eq!(
        (f["failure"].as_str().unwrap(), f["error"].as_str().unwrap()),
        ("", "")
    );
    assert_eq!(f["stripe_subscription"], "sub_acme-shop");
    assert_eq!(cancels(&r), 0);
    assert_eq!(r.proxy.live_keys().len(), 1);
    assert_eq!(r.p.reconcile(), 0);
}

#[test]
fn a_provisioner_that_panics_is_a_failed_attempt_and_not_a_stuck_instance() {
    let r = rig(RetryPolicy::instant());
    *r.fake.panic_once.lock().unwrap() = true;
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    assert_eq!(num(&r.p, &id, "provision_attempts"), 1);
    assert_eq!(r.proxy.live_keys().len(), 1);
    assert_eq!(cancels(&r), 0);
}

/// A second control plane over the same database: what a restart is.
fn restarted(r: &Rig) -> Arc<Platform> {
    let backend = r.p.backend.clone();
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        r.fake.clone(),
    );
    p.set_retry_policy(RetryPolicy::instant());
    p.set_billing(Some(r.stripe.clone()));
    p.set_llmproxy(Some(r.proxy.clone()));
    p
}

#[test]
fn a_restart_in_the_middle_of_provisioning_is_taken_up_when_the_lease_runs_out() {
    let r = rig(RetryPolicy::instant());
    r.p.set_clock(T0);
    // An instance that was paid for, whose attempt was making its key when the process stopped:
    // the key exists, its id is on the record, and no thread is left.
    let (i, _) =
        r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
            .unwrap();
    let stale = r
        .proxy
        .generate(&llmproxy::NewKey {
            alias: format!("obop-{}", i.id),
            limits: llmproxy::KeyLimits::for_plan(plans::plan("solo").unwrap()),
            instance: "acme-shop".into(),
            plan: "solo".into(),
            owner_ref: "x".into(),
        })
        .unwrap();
    r.p.patch(
        &i.id,
        &[
            ("status", J::from("provisioning")),
            ("stripe_subscription", J::from("sub_1")),
            ("ai_key_id", J::from(stale.id.as_str())),
            ("lease_until", J::from(T0 + 300)),
            ("attempt_started_at", J::from(T0)),
        ],
    )
    .unwrap();

    let p2 = restarted(&r);
    p2.set_clock(T0 + 10);
    assert_eq!(
        p2.reconcile(),
        0,
        "the lease may belong to a process that is still alive"
    );
    assert_eq!(status(&p2, &i.id), "provisioning");
    p2.set_clock(T0 + 301);
    assert_eq!(p2.reconcile(), 1);
    until("running", || status(&p2, &i.id) == "running");
    idle(&p2, &i.id);
    // The interrupted attempt counted as a failure, cleaned up its key, and the next one made
    // the instance.
    assert_eq!(num(&p2, &i.id, "provision_attempts"), 1);
    assert!(
        r.proxy
            .calls()
            .contains(&ProxyCall::Delete(stale.id.clone()))
    );
    assert_eq!(r.proxy.live_keys().len(), 1);
    assert_ne!(r.proxy.live_keys()[0].1, stale.id);
    assert_eq!(r.fake.created.lock().unwrap().len(), 1);
    assert_eq!(cancels(&r), 0);
    assert_eq!(p2.reconcile(), 0);
}

#[test]
fn a_restart_in_the_middle_of_deleting_finishes_the_deletion_key_and_subscription_included() {
    let r = rig(RetryPolicy::instant());
    r.p.set_clock(T0);
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    // The delete began and the process stopped before the provisioner answered.
    r.p.patch(
        &id,
        &[
            ("status", J::from("deleting")),
            ("phase", J::from("Removing the instance")),
            ("lease_until", J::from(T0 + 300)),
        ],
    )
    .unwrap();
    let p2 = restarted(&r);
    p2.set_clock(T0 + 301);
    assert_eq!(p2.reconcile(), 1);
    until("deleted", || status(&p2, &id) == "deleted");
    idle(&p2, &id);
    until("key and subscription ended", || {
        r.proxy.live_keys().is_empty() && cancels(&r) == 1
    });
    assert!(
        r.fake
            .deleted
            .lock()
            .unwrap()
            .contains(&"acme-shop".to_string())
    );
    assert_eq!(p2.reconcile(), 0);
}

#[test]
fn asking_again_for_a_deletion_whose_thread_is_gone_takes_it_up() {
    let r = rig(RetryPolicy::instant());
    r.p.set_clock(T0);
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    r.p.patch(
        &id,
        &[
            ("status", J::from("deleting")),
            ("lease_until", J::from(T0 + 300)),
        ],
    )
    .unwrap();
    // The lease is alive: asking changes nothing.
    assert_eq!(r.p.delete_instance(&r.tok, &id).unwrap().status, "deleting");
    idle(&r.p, &id);
    assert_eq!(status(&r.p, &id), "deleting");
    // Gone for good: asking finishes it.
    r.p.set_clock(T0 + 301);
    assert_eq!(r.p.delete_instance(&r.tok, &id).unwrap().status, "deleting");
    until("deleted", || status(&r.p, &id) == "deleted");
}

#[test]
fn a_stop_between_the_end_of_an_instance_and_the_end_of_its_key_and_subscription_is_finished() {
    let r = rig(RetryPolicy::instant());
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    // The deletion wrote `deleted` together with what was still owed, then the process stopped.
    r.p.patch(
        &id,
        &[
            ("status", J::from("deleted")),
            ("ai_sync", J::from("delete")),
            ("billing_sync", J::from("cancel")),
        ],
    )
    .unwrap();
    let p2 = restarted(&r);
    assert_eq!(p2.reconcile(), 2);
    assert!(r.proxy.live_keys().is_empty());
    assert_eq!(cancels(&r), 1);
    let f = rec(&p2, &id);
    assert_eq!(
        (
            f["ai_sync"].as_str().unwrap(),
            f["billing_sync"].as_str().unwrap()
        ),
        ("", "")
    );
    assert_eq!(p2.reconcile(), 0);
}

#[test]
fn a_real_deletion_records_what_it_still_owes_in_the_same_write_that_ends_it() {
    // The Stripe that will not cancel and the proxy that will not delete: the instance is gone
    // and both debts are on its record for the reconciler.
    let r = rig(RetryPolicy::instant());
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    *r.stripe.fail.lock().unwrap() = Some("stripe down".into());
    *r.proxy.fail.lock().unwrap() = vec![("delete".into(), "proxy down".into())];
    r.p.delete_instance(&r.tok, &id).unwrap();
    until("deleted", || status(&r.p, &id) == "deleted");
    idle(&r.p, &id);
    let f = rec(&r.p, &id);
    assert_eq!(
        (
            f["ai_sync"].as_str().unwrap(),
            f["billing_sync"].as_str().unwrap()
        ),
        ("delete", "cancel")
    );
    assert_eq!(r.p.reconcile_keys(), 2, "still failing");
    r.stripe.fail.lock().unwrap().take();
    r.proxy.fail.lock().unwrap().clear();
    assert_eq!(r.p.reconcile_keys(), 2);
    assert!(r.proxy.live_keys().is_empty());
    assert_eq!(r.p.reconcile_keys(), 0);
}

#[test]
fn a_stop_before_the_proxy_or_stripe_is_asked_leaves_both_debts_on_the_record() {
    // The test above reads the record after both calls have failed, which an order that sets the
    // flags only after a failed call satisfies too. Here the proxy never answers: whoever asks it
    // waits while this test holds the list of its failures, so the deletion stands exactly where a
    // process that stopped between the end of the instance and the end of its key would stand.
    let r = rig(RetryPolicy::instant());
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    let hold = r.proxy.fail.lock().unwrap();
    r.p.delete_instance(&r.tok, &id).unwrap();
    until("the instance is ended", || status(&r.p, &id) == "deleted");
    let f = rec(&r.p, &id);
    let owed = |k: &str| f.get(k).and_then(J::as_str).unwrap_or("").to_string();
    assert_eq!(
        (owed("ai_sync"), owed("billing_sync")),
        ("delete".to_string(), "cancel".to_string()),
        "a stop here must leave both debts on the record, in the write that ended the instance"
    );
    assert_eq!(cancels(&r), 0, "Stripe has not been asked yet");
    assert_eq!(
        r.proxy.live_keys().len(),
        1,
        "the key is still there: the proxy has not answered"
    );
    // The proxy answers; the deletion goes on to the end and clears what it owed.
    drop(hold);
    idle(&r.p, &id);
    assert_eq!(cancels(&r), 1);
    assert!(r.proxy.live_keys().is_empty());
    assert_eq!(r.p.reconcile_keys(), 0);
}

#[test]
fn a_retry_never_meets_the_half_made_service_of_the_attempt_before() {
    // A `create` that returned an error and left its half-made service behind, as a provider
    // can. A stop in the wait for the service is not this case: it is the next test.
    let r = rig(RetryPolicy::instant());
    *r.fake.strict_names.lock().unwrap() = true;
    *r.fake.residue_on_failure.lock().unwrap() = true;
    r.fake.fail_next(1, "the build timed out");
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    // Without the clean-up between the attempts the second `create` meets "already exists".
    assert_eq!(*r.fake.create_calls.lock().unwrap(), 2);
    assert_eq!(num(&r.p, &id, "provision_attempts"), 1);
    assert!(
        r.fake
            .deleted
            .lock()
            .unwrap()
            .contains(&"acme-shop".to_string())
    );
    assert!(r.fake.live.lock().unwrap().contains("acme-shop"));
    assert_eq!(cancels(&r), 0);
}

#[test]
fn a_stop_while_the_service_comes_up_leaves_nothing_for_the_retry_to_meet() {
    // On Sliplane the service is made, and then comes a wait of minutes for it to be live; the
    // id of the service used to reach the record only when the whole wait was over. Like Sliplane
    // the fake refuses a name that is taken and removes a service only when it is given its id.
    let r = rig(RetryPolicy::instant());
    r.p.set_clock(T0);
    *r.fake.strict_names.lock().unwrap() = true;
    *r.fake.service_needs_id.lock().unwrap() = true;
    *r.fake.wait_for_service.lock().unwrap() = true;
    let coming_up = r.fake.coming_up.lock().unwrap();
    let id = pay(&r, "acme-shop");
    until("the service has its id on the record", || {
        rec(&r.p, &id)["external_id"] == "fake-acme-shop"
    });
    assert_eq!(
        status(&r.p, &id),
        "provisioning",
        "the service is still coming up"
    );
    assert!(r.fake.live.lock().unwrap().contains("acme-shop"));

    // The process stops here: nothing finishes this attempt, and its lease runs out. Another
    // control plane over the same database takes the instance up.
    let p2 = restarted(&r);
    p2.set_clock(T0 + 10);
    assert_eq!(p2.reconcile(), 0, "the lease may still be alive");
    p2.set_clock(T0 + 301);
    assert_eq!(p2.reconcile(), 1);
    until("running", || status(&p2, &id) == "running");
    idle(&p2, &id);
    // The interrupted attempt's service was removed by the id on the record, so the retry made
    // its own under a name that was free again; without the id it meets "already exists" on
    // every attempt and the paid instance ends `failed`.
    assert_eq!(*r.fake.deleted_ids.lock().unwrap(), ["fake-acme-shop"]);
    assert_eq!(*r.fake.create_calls.lock().unwrap(), 2);
    assert_eq!(num(&p2, &id, "provision_attempts"), 1);
    assert!(r.fake.live.lock().unwrap().contains("acme-shop"));
    assert_eq!(rec(&p2, &id)["external_id"], "fake-acme-shop");
    assert_eq!(r.proxy.live_keys().len(), 1, "one key for one instance");
    assert_eq!(cancels(&r), 0);
    assert!(p2.alerts().is_empty());

    // The thread of the stopped process, let go at the end, finds the instance made already and
    // leaves it so.
    drop(coming_up);
    idle(&r.p, &id);
    assert_eq!(status(&r.p, &id), "running");
}

#[test]
fn a_lost_reply_from_the_proxy_does_not_leave_two_keys_or_block_the_retry() {
    let r = rig(RetryPolicy::instant());
    *r.proxy.lose_replies.lock().unwrap() = 1;
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    // The first key was made but the answer never came: the record holds no id for it. The
    // retry meets that alias and replaces the key; only the second one is left.
    assert_eq!(num(&r.p, &id, "provision_attempts"), 1);
    let alias = format!("obop-{id}");
    assert!(
        r.proxy
            .calls()
            .contains(&ProxyCall::DeleteAlias(alias.clone()))
    );
    assert_eq!(r.proxy.live_keys(), [(alias, "hash-2".into())]);
    assert_eq!(rec(&r.p, &id)["ai_key_id"], "hash-2");
    assert_eq!(cancels(&r), 0);
}

#[test]
fn a_refused_key_deletion_never_deletes_the_key_that_replaced_it() {
    let r = rig(RetryPolicy::instant());
    r.fake.fail_next(1, "no capacity");
    // The proxy refuses two deletes: the key of attempt 1 stays flagged for deletion, and attempt
    // 2 finds it still there (and replaces it by its alias when it makes its own).
    *r.proxy.fail_next.lock().unwrap() = vec![("delete".into(), 2, "proxy down".into())];
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    let f = rec(&r.p, &id);
    assert_eq!(
        f["ai_sync"], "",
        "the new key cleared the debt of the old one"
    );
    assert_eq!(f["ai_key_id"], "hash-2");
    assert_eq!(
        r.proxy.live_keys(),
        [(format!("obop-{id}"), "hash-2".into())]
    );
    // The timer finds nothing to do, and the live key stays.
    assert_eq!(r.p.reconcile(), 0);
    assert_eq!(r.proxy.live_keys().len(), 1);
}

#[test]
fn an_unpaid_instance_gives_its_name_and_its_slot_back_after_48_hours() {
    let r = rig(RetryPolicy::instant());
    r.p.set_clock(T0);
    let (i, _) =
        r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
            .unwrap();
    assert_eq!(i.status, "awaiting_payment");
    r.p.set_clock(T0 + 48 * 3600 - 1);
    assert_eq!(r.p.reconcile(), 0);
    assert!(
        r.p.create_instance_with(&r.tok, "other-shop", "solo", 2, true)
            .unwrap_err()
            .contains("Solo plan allows 1 instance"),
        "the slot is still taken"
    );
    r.p.set_clock(T0 + 48 * 3600);
    assert_eq!(r.p.reconcile(), 1);
    assert_eq!(status(&r.p, &i.id), "deleted");
    assert!(r.p.list(&r.tok).unwrap().is_empty());
    // The name and the account's slot are free again.
    r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
        .unwrap();
    // A payment that still arrives afterwards is cancelled, as for any deleted instance.
    deliver(
        &r.p,
        "late",
        &json!({"id": "evt_late", "type": "checkout.session.completed",
            "data": {"object": {"client_reference_id": i.id, "customer": "cus_9",
                "subscription": "sub_9", "mode": "subscription",
                "payment_status": "paid"}}})
        .to_string(),
    );
    assert!(
        r.stripe
            .calls()
            .contains(&StripeCall::Cancel("sub_9".into()))
    );
    assert_eq!(r.p.reconcile(), 0);
    // The customer paid for an instance that is gone: the record says so (the operator finds the
    // refunds by this flag), the alert is in the list the control plane keeps, and nothing was
    // started from the deleted record, whose name somebody else holds now.
    assert_eq!(rec(&r.p, &i.id)["refund_due"], true);
    assert!(
        r.p.alerts()
            .iter()
            .any(|a| a.contains("late payment for deleted instance") && a.contains("sub_9")),
        "{:?}",
        r.p.alerts()
    );
    assert_eq!(status(&r.p, &i.id), "deleted");
    assert!(r.fake.created.lock().unwrap().is_empty());
    assert!(generates(&r).is_empty());
}

#[test]
fn an_instance_that_is_running_or_waiting_for_its_turn_is_left_alone_by_the_timer() {
    let r = rig(RetryPolicy::instant());
    r.p.set_clock(T0);
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    assert_eq!(r.p.reconcile(), 0);
    r.p.set_clock(T0 + 10 * 24 * 3600);
    assert_eq!(r.p.reconcile(), 0);
    assert_eq!(status(&r.p, &id), "running");
}

#[test]
fn in_stripes_test_mode_the_key_is_made_with_the_capped_allowance_and_keeps_it_on_a_plan_change() {
    let r = rig(RetryPolicy::instant());
    r.p.set_key_cap_usd(Some(0.5));
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    assert_eq!(generates(&r)[0].limits.max_budget_usd, 0.5);
    r.p.change_plan(&r.tok, &id, "business").unwrap();
    let capped = r.proxy.calls().iter().any(
        |c| matches!(c, ProxyCall::Update(_, l) if l.max_budget_usd == 0.5 && l.models.len() == 3),
    );
    assert!(capped, "{:?}", r.proxy.calls());
}

#[test]
fn the_owner_reference_is_keyed_stable_and_not_the_old_unsalted_hash() {
    use sha2::{Digest, Sha256};
    let a = obop_storage::open("memory:").unwrap();
    let b = obop_storage::open("memory:").unwrap();
    let first = owner_ref(&a, "ada@example.test").unwrap();
    assert_eq!(first.len(), 16);
    assert_eq!(
        first,
        owner_ref(&a, "Ada@Example.test ").unwrap(),
        "one owner, one reference"
    );
    assert_ne!(first, owner_ref(&a, "bo@example.test").unwrap());
    assert_ne!(
        first,
        owner_ref(&b, "ada@example.test").unwrap(),
        "another control plane has another secret"
    );
    let old = obop_keys::hex(&Sha256::digest(b"ada@example.test")[..8]);
    assert_ne!(
        first, old,
        "a dictionary of email addresses no longer finds the owner"
    );
    assert!(!first.contains('@'));
}

// ---- the reconciler and the work it must leave alone (audit PRX5, BIL3) ---------------------------

/// The ids of the instances in the order the store lists them.
fn listed(p: &Platform) -> Vec<String> {
    p.backend
        .list(TABLE)
        .unwrap()
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

#[test]
fn the_reconciler_applies_what_the_record_owes_when_it_gets_to_it_and_not_what_an_old_list_said() {
    use obop_storage::testing::Flaky;
    let (flaky, backend) = Flaky::memory();
    let r = rig_on(backend, RetryPolicy::instant());
    let tok2 =
        r.p.signup("bo@example.test", "another long password")
            .unwrap();
    let a = pay(&r, "alpha-one");
    let b = pay_as(&r, &tok2, "beta-one");
    for id in [&a, &b] {
        until("running", || status(&r.p, id) == "running");
        idle(&r.p, id);
    }
    // Both owe the deletion of their key (the proxy refused it once).
    for id in [&a, &b] {
        r.p.patch(id, &[("ai_sync", J::from("delete"))]).unwrap();
    }
    let order = listed(&r.p);
    let (first, second) = (order[0].clone(), order[1].clone());
    let first_key = rec(&r.p, &first)["ai_key_id"].as_str().unwrap().to_string();
    // While the reconciler deals with the first, the set-up of the second makes a new key and
    // so ends its debt: the list the reconciler holds is old by the time it gets to it.
    let later = second.clone();
    flaky.after_the_get_of(
        TABLE,
        0,
        Box::new(move |inner| {
            let mut p = Fields::new();
            p.insert("ai_key_id".into(), J::from("hash-new"));
            p.insert("ai_sync".into(), J::from(""));
            inner.update(TABLE, &later, &p).unwrap();
        }),
    );
    assert_eq!(
        r.p.reconcile_keys(),
        1,
        "only the first still owed anything when its turn came"
    );
    let calls = r.proxy.calls();
    assert!(calls.contains(&ProxyCall::Delete(first_key)));
    assert!(
        !calls.contains(&ProxyCall::Delete("hash-new".into())),
        "the key that replaced the old one was not deleted: {calls:?}"
    );
    let f = rec(&r.p, &second);
    assert_eq!(
        (
            f["ai_key_id"].as_str().unwrap(),
            f["ai_sync"].as_str().unwrap()
        ),
        ("hash-new", "")
    );
}

#[test]
fn the_outcome_of_a_slow_call_to_the_proxy_does_not_overwrite_a_key_stored_meanwhile() {
    use obop_storage::testing::Flaky;
    let (flaky, backend) = Flaky::memory();
    let r = rig_on(backend, RetryPolicy::instant());
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    let old_key = rec(&r.p, &id)["ai_key_id"].as_str().unwrap().to_string();
    r.p.patch(&id, &[("ai_sync", J::from("delete"))]).unwrap();
    // Right after the reconciler read the record (and so decided to delete the old key), a
    // set-up stores the key that replaces it and ends the debt.
    let same = id.clone();
    flaky.after_the_get_of(
        TABLE,
        0,
        Box::new(move |inner| {
            let mut p = Fields::new();
            p.insert("ai_key_id".into(), J::from("hash-new"));
            p.insert("ai_sync".into(), J::from(""));
            inner.update(TABLE, &same, &p).unwrap();
        }),
    );
    assert_eq!(r.p.reconcile_keys(), 1);
    assert!(r.proxy.calls().contains(&ProxyCall::Delete(old_key)));
    let f = rec(&r.p, &id);
    assert_eq!(
        f["ai_key_id"], "hash-new",
        "the end of the deletion of the old key must not blank the id of the new one"
    );
    assert_eq!(f["ai_sync"], "");
}

#[test]
fn the_reconciler_leaves_an_instance_alone_while_work_is_under_way_on_it() {
    let r = rig(RetryPolicy::instant());
    r.p.set_clock(T0);
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    // A key change and the end of the subscription are owed.
    r.p.patch(
        &id,
        &[
            ("ai_sync", J::from("block")),
            ("billing_sync", J::from("cancel")),
        ],
    )
    .unwrap();
    let blocks = || {
        r.proxy
            .calls()
            .iter()
            .filter(|c| matches!(c, ProxyCall::Block(_)))
            .count()
    };
    // A thread of this process works on the instance.
    r.p.active.lock().unwrap().insert(id.clone());
    assert_eq!(r.p.reconcile_keys(), 0);
    assert_eq!((blocks(), cancels(&r)), (0, 0));
    r.p.active.lock().unwrap().remove(&id);
    // Another process holds a lease on the record.
    r.p.patch(&id, &[("lease_until", J::from(T0 + 300))])
        .unwrap();
    r.p.set_clock(T0 + 10);
    assert_eq!(r.p.reconcile_keys(), 0);
    assert_eq!((blocks(), cancels(&r)), (0, 0));
    // The lease ran out: nothing works on the instance, and both debts are paid.
    r.p.set_clock(T0 + 301);
    assert_eq!(r.p.reconcile_keys(), 2);
    assert_eq!((blocks(), cancels(&r)), (1, 1));
    let f = rec(&r.p, &id);
    assert_eq!(
        (
            f["ai_sync"].as_str().unwrap(),
            f["billing_sync"].as_str().unwrap()
        ),
        ("", "")
    );
}

// ---- BIL3: an attempt stops when the instance is no longer being set up ---------------------------

#[test]
fn a_set_up_that_is_suspended_between_two_attempts_makes_no_second_key_and_no_second_service() {
    let r = rig(RetryPolicy::instant());
    // The provisioner is about to be asked for the first time: hold its answer.
    let mut gate = r.fake.fail_with.lock().unwrap();
    let id = pay(&r, "acme-shop");
    until("the first attempt asks the provisioner", || {
        *r.fake.create_calls.lock().unwrap() == 1
    });
    // The subscription ends while the attempt is on its way.
    deliver(
        &r.p,
        "sub",
        &json!({"id": "evt_sub_gone", "type": "customer.subscription.deleted",
            "data": {"object": {"id": "sub_acme-shop"}}})
        .to_string(),
    );
    assert_eq!(status(&r.p, &id), "suspended");
    // The attempt fails, as it would have failed anyway; the next one must not be made.
    *gate = Some("no capacity".into());
    drop(gate);
    idle(&r.p, &id);
    assert_eq!(
        *r.fake.create_calls.lock().unwrap(),
        1,
        "no second service was asked for"
    );
    assert_eq!(generates(&r).len(), 1, "no second key was made");
    assert!(
        r.proxy.live_keys().is_empty(),
        "the key of the failed attempt was cleaned up"
    );
    let f = rec(&r.p, &id);
    assert_eq!(f["status"], "suspended", "it did not become failed");
    // The failure is not the set-up's to count: the record is the customer's (F2).
    assert_eq!(
        f.get("provision_attempts").and_then(J::as_u64).unwrap_or(0),
        0
    );
    assert_eq!(f["phase"], "", "nothing claims to be setting it up");
    assert_eq!(num(&r.p, &id, "lease_until"), 0);
    assert_eq!(cancels(&r), 0);
    assert!(r.p.alerts().is_empty());
}

#[test]
fn an_instance_suspended_before_its_key_exists_gets_a_blocked_key_and_no_service() {
    let r = rig(RetryPolicy::instant());
    // The set-up waits at its first call to the proxy, the making of the key.
    let hold = r.proxy.fail.lock().unwrap();
    let id = pay(&r, "acme-shop");
    until("the set-up is at the key", || {
        rec(&r.p, &id).get("phase").and_then(J::as_str) == Some("Creating the AI key")
    });
    // The subscription ends before the key exists: the block finds nothing to block.
    deliver(
        &r.p,
        "sub",
        &json!({"id": "evt_sub_gone", "type": "customer.subscription.deleted",
            "data": {"object": {"id": "sub_acme-shop"}}})
        .to_string(),
    );
    assert_eq!(status(&r.p, &id), "suspended");
    assert_eq!(rec(&r.p, &id)["ai_key_id"], "");
    drop(hold);
    idle(&r.p, &id);
    let f = rec(&r.p, &id);
    assert_eq!(
        f["status"], "suspended",
        "the set-up did not make it running"
    );
    // The attempt read the record again once the key was on it, saw that it was no longer being
    // set up, blocked the key and stopped: no minutes were spent on a service nobody will use.
    assert!(
        r.fake.created.lock().unwrap().is_empty(),
        "no service was asked for"
    );
    assert_eq!(f["url"], "");
    assert_eq!(
        (f["phase"].as_str().unwrap(), f["error"].as_str().unwrap()),
        ("", "")
    );
    assert_eq!(num(&r.p, &id, "lease_until"), 0);
    assert_eq!(generates(&r).len(), 1);
    assert!(
        r.proxy.calls().contains(&ProxyCall::Block("hash-1".into())),
        "the key made after the end of the subscription is blocked: {:?}",
        r.proxy.calls()
    );
    assert_eq!(
        r.proxy.live_keys().len(),
        1,
        "the blocked key is kept, not deleted"
    );
    assert_eq!(f["ai_sync"], "");
    // The customer did not fail a set-up: no refund flag, no alert, no cancel, no attempt counted.
    assert_ne!(f.get("refund_due"), Some(&json!(true)));
    assert!(r.p.alerts().is_empty(), "{:?}", r.p.alerts());
    assert_eq!(cancels(&r), 0);
    assert_eq!(
        f.get("provision_attempts").and_then(J::as_u64).unwrap_or(0),
        0
    );
}

#[test]
fn a_phase_report_renews_the_lease_of_a_set_up_that_is_under_way_and_gives_none_to_another() {
    let r = rig(RetryPolicy::instant());
    r.p.set_clock(T0);
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    // A set-up that holds a lease of five minutes, 200 seconds old.
    r.p.patch(
        &id,
        &[
            ("status", J::from("provisioning")),
            ("lease_until", J::from(T0 + 300)),
        ],
    )
    .unwrap();
    r.p.set_clock(T0 + 200);
    r.p.set_phase(&id, "Building the service");
    assert_eq!(rec(&r.p, &id)["phase"], "Building the service");
    assert_eq!(
        num(&r.p, &id, "lease_until"),
        T0 + 200 + 300,
        "a sign of life gives the lease its five minutes again"
    );
    // A record that holds no lease is not given one by a report: nothing is working on it.
    r.p.patch(&id, &[("lease_until", J::from(0u64))]).unwrap();
    r.p.set_phase(&id, "Building the service");
    assert_eq!(num(&r.p, &id, "lease_until"), 0);
}

// ---- BIL3: the sentence after a failure whose cancellation was pending -----------------------------

#[test]
fn once_the_timer_ends_the_subscription_the_failure_no_longer_says_it_is_being_cancelled() {
    let r = rig(RetryPolicy::instant());
    // The provisioner is about to be asked for the first time: hold its answer.
    let mut gate = r.fake.fail_with.lock().unwrap();
    let id = pay(&r, "acme-shop");
    until("the first attempt asks the provisioner", || {
        *r.fake.create_calls.lock().unwrap() == 1
    });
    // Stripe is down from here on, so the last attempt cannot end the subscription.
    *r.stripe.fail.lock().unwrap() = Some("stripe down".into());
    *gate = Some("no capacity".into());
    drop(gate);
    until("failed", || status(&r.p, &id) == "failed");
    idle(&r.p, &id);
    let f = rec(&r.p, &id);
    assert_eq!(f["error"], SETUP_FAILED_CANCELLING);
    assert_eq!(f["billing_sync"], "cancel");
    assert_eq!(f["stripe_subscription"], "sub_acme-shop");
    assert_eq!(f["refund_due"], true);
    // Stripe is back and the timer ends the subscription: the sentence is the plain one.
    r.stripe.fail.lock().unwrap().take();
    assert_eq!(r.p.reconcile_keys(), 1);
    let f = rec(&r.p, &id);
    assert_eq!(f["stripe_subscription"], "");
    assert_eq!(f["billing_sync"], "");
    assert_eq!(f["error"], SETUP_FAILED_REFUNDED);
    assert_eq!(
        f["refund_due"], true,
        "the first payment is still to be refunded"
    );
    assert_eq!(
        r.p.get(&r.tok, &id).unwrap().error,
        SETUP_FAILED_REFUNDED,
        "what the person reads"
    );
    // A failure that is not about a cancellation keeps its own sentence.
    r.p.patch(
        &id,
        &[("billing_sync", J::from("cancel")), ("error", J::from("x"))],
    )
    .unwrap();
    r.p.reconcile_keys();
    assert_eq!(rec(&r.p, &id)["error"], "x");
}

// ---- PRX5: the address of the control plane is set before the timer's first pass -------------------

#[test]
fn the_first_pass_of_the_timer_hands_the_provisioner_the_address_of_the_control_plane() {
    let r = rig(RetryPolicy::instant());
    // An instance that was paid for and left half made by an earlier process: `provisioning`,
    // no thread on it, no lease. The first pass of the timer takes it up at once.
    let (i, _) =
        r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
            .unwrap();
    r.p.patch(
        &i.id,
        &[
            ("status", J::from("provisioning")),
            ("stripe_subscription", J::from("sub_1")),
        ],
    )
    .unwrap();
    assert_eq!(r.p.public_url(), "", "nothing told yet");
    let env = |k: &str| (k == "OBOP_PUBLIC_URL").then(|| "https://obop.test/".to_string());
    r.p.configure_and_run(&env, "127.0.0.1:8090", std::time::Duration::from_secs(3600))
        .unwrap();
    until(
        "the first pass asks the provisioner for the service",
        || !r.fake.created.lock().unwrap().is_empty(),
    );
    let specs = r.fake.created.lock().unwrap().clone();
    assert_eq!(specs.len(), 1);
    assert_eq!(
        specs[0].control_url, "https://obop.test",
        "the instance is told where to reach the control plane"
    );
}

// ---- F1: an instance whose customer has paid is not expired out from under them ---------------------

/// A new instance whose checkout completed with the payment still open (a bank debit): the record
/// is `awaiting_payment` and holds the subscription.
fn unpaid_checkout(r: &Rig, name: &str) -> String {
    let (i, url) =
        r.p.create_instance_with(&r.tok, name, "solo", 2, true)
            .unwrap();
    assert!(url.is_some());
    deliver(
        &r.p,
        name,
        &json!({"id": format!("evt_{name}_checkout"), "type": "checkout.session.completed",
            "data": {"object": {"client_reference_id": i.id, "customer": format!("cus_{name}"),
                "subscription": format!("sub_{name}"), "mode": "subscription",
                "payment_status": "unpaid"}}})
        .to_string(),
    );
    assert_eq!(status(&r.p, &i.id), "awaiting_payment");
    assert_eq!(
        rec(&r.p, &i.id)["stripe_subscription"],
        format!("sub_{name}")
    );
    i.id
}

fn refund_due(p: &Platform, id: &str) -> bool {
    rec(p, id)
        .get("refund_due")
        .and_then(J::as_bool)
        .unwrap_or(false)
}

#[test]
fn a_bank_debit_that_settles_after_the_48_hours_still_gets_its_instance() {
    let r = rig(RetryPolicy::instant());
    r.p.set_clock(T0);
    let id = unpaid_checkout(&r, "acme-shop");
    // The customer paid by debit on a Friday evening: the instance holds a subscription, so the
    // timer leaves it alone far beyond the 48 hours of one that has none.
    for days in [2u64, 3, 5, 14, 20] {
        r.p.set_clock(T0 + days * 24 * 3600 + 5);
        assert_eq!(r.p.reconcile(), 0, "day {days}");
        assert_eq!(status(&r.p, &id), "awaiting_payment", "day {days}");
    }
    assert_eq!(cancels(&r), 0);
    // The debit settles: the instance is made as if nothing had been waited for.
    deliver(
        &r.p,
        "settled",
        &json!({"id": "evt_settled", "type": "checkout.session.async_payment_succeeded",
            "data": {"object": {"client_reference_id": id, "customer": "cus_acme-shop",
                "subscription": "sub_acme-shop", "mode": "subscription",
                "payment_status": "paid"}}})
        .to_string(),
    );
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    assert_eq!(rec(&r.p, &id)["stripe_subscription"], "sub_acme-shop");
    assert!(!refund_due(&r.p, &id));
    assert_eq!(cancels(&r), 0);
    assert!(r.p.alerts().is_empty(), "{:?}", r.p.alerts());
    assert_eq!(r.fake.created.lock().unwrap().len(), 1);
}

#[test]
fn an_instance_with_a_subscription_is_expired_at_21_days_its_subscription_ended_and_an_alert_raised()
 {
    let r = rig(RetryPolicy::instant());
    r.p.set_clock(T0);
    let id = unpaid_checkout(&r, "acme-shop");
    r.p.set_clock(T0 + recovery::AWAITING_PAYMENT_WITH_SUBSCRIPTION_MAX_AGE_SECS - 1);
    assert_eq!(r.p.recover(), 0);
    assert_eq!(status(&r.p, &id), "awaiting_payment");
    r.p.set_clock(T0 + recovery::AWAITING_PAYMENT_WITH_SUBSCRIPTION_MAX_AGE_SECS);
    assert_eq!(
        recovery::AWAITING_PAYMENT_WITH_SUBSCRIPTION_MAX_AGE_SECS,
        21 * 24 * 3600
    );
    assert_eq!(r.p.recover(), 1);
    // The name is free, and the end of the subscription is owed in the same write.
    let f = rec(&r.p, &id);
    assert_eq!(f["status"], "deleted");
    assert_eq!(f["billing_sync"], "cancel");
    assert_eq!(
        f["stripe_subscription"], "sub_acme-shop",
        "still there for the reconciler"
    );
    assert_eq!(cancels(&r), 0, "Stripe is asked by the reconciler");
    let said = r.p.alerts();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("ALERT obop-platform: ")
            && said[0].contains("expired after 21 days")
            && said[0].contains(&id)
            && said[0].contains("sub_acme-shop"),
        "{said:?}"
    );
    // The reconciler ends the subscription and the debt is gone.
    assert_eq!(r.p.reconcile_keys(), 1);
    assert_eq!(cancels(&r), 1);
    let f = rec(&r.p, &id);
    assert_eq!(
        (
            f["stripe_subscription"].as_str().unwrap(),
            f["billing_sync"].as_str().unwrap()
        ),
        ("", "")
    );
    assert!(r.p.list(&r.tok).unwrap().is_empty());
    r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
        .unwrap();
}

#[test]
fn an_instance_that_gained_a_subscription_since_the_timer_listed_it_is_not_expired_at_48_hours() {
    use obop_storage::testing::Flaky;
    let (flaky, backend) = Flaky::memory();
    let r = rig_on(backend, RetryPolicy::instant());
    r.p.set_clock(T0);
    let (i, _) =
        r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
            .unwrap();
    r.p.set_clock(T0 + 48 * 3600);
    // The timer lists the records (an instance of 48 hours, no subscription), and before it takes
    // the lock to expire it the checkout completes: the record is not what the list said.
    let held = r.p.backend.lock("platform.instances").unwrap();
    flaky.reset_reads();
    let p = r.p.clone();
    let timer = std::thread::spawn(move || p.recover());
    until("the timer has listed the records", || {
        flaky.reads().lists > 0
    });
    r.p.patch(
        &i.id,
        &[
            ("stripe_customer", J::from("cus_1")),
            ("stripe_subscription", J::from("sub_1")),
        ],
    )
    .unwrap();
    drop(held);
    assert_eq!(timer.join().unwrap(), 0, "decided on the record as it is");
    assert_eq!(status(&r.p, &i.id), "awaiting_payment");
}

// ---- F4: a delete that races the paid event, and status writes from an old copy -----------------------

fn paid_checkout_body(name: &str, instance: &str) -> String {
    json!({"id": format!("evt_{name}_paid"), "type": "checkout.session.completed",
        "data": {"object": {"client_reference_id": instance, "customer": format!("cus_{name}"),
            "subscription": format!("sub_{name}"), "mode": "subscription",
            "payment_status": "paid"}}})
    .to_string()
}

#[test]
fn a_delete_that_races_the_paid_event_is_refused_and_the_instance_is_the_customers() {
    use obop_storage::testing::Flaky;
    let (flaky, backend) = Flaky::memory();
    let r = rig_on(backend, RetryPolicy::instant());
    // The set-up of the paid instance stops once its service is made, so the instance stays
    // `provisioning` for as long as the test holds the lock.
    *r.fake.wait_for_service.lock().unwrap() = true;
    let coming_up = r.fake.coming_up.lock().unwrap();
    let (i, _) =
        r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
            .unwrap();
    // Right after the delete has read the record (it was still waiting for its payment, as the
    // delete saw it) the payment arrives and the set-up begins.
    let (p, id) = (r.p.clone(), i.id.clone());
    flaky.after_the_get_of(
        TABLE,
        0,
        Box::new(move |_| deliver(&p, "race", &paid_checkout_body("acme-shop", &id))),
    );
    let answer = r.p.delete_instance(&r.tok, &i.id);
    // The delete decides on the record as it is when it writes: the set-up has begun, so it is
    // refused (it used to write `deleting` over `provisioning`, and the set-up then left a
    // service behind a record that said it was gone).
    assert_eq!(answer.unwrap_err(), "wait until provisioning finishes");
    assert_eq!(status(&r.p, &i.id), "provisioning");
    assert_ne!(
        rec(&r.p, &i.id).get("delete_never_started"),
        Some(&json!(true))
    );
    drop(coming_up);
    until("running", || status(&r.p, &i.id) == "running");
    idle(&r.p, &i.id);
    assert!(r.fake.live.lock().unwrap().contains("acme-shop"));
    assert_eq!(r.proxy.live_keys().len(), 1);
    assert_eq!(cancels(&r), 0);
}

#[test]
fn a_payment_that_arrives_while_the_instance_is_being_deleted_is_flagged_and_its_subscription_ended()
 {
    use obop_storage::testing::Flaky;
    let (flaky, backend) = Flaky::memory();
    let r = rig_on(backend, RetryPolicy::instant());
    let (i, _) =
        r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
            .unwrap();
    // The delete has begun: nothing was made for an instance that was never paid for.
    r.p.patch(
        &i.id,
        &[
            ("status", J::from("deleting")),
            ("delete_never_started", J::from(true)),
            ("lease_until", J::from(0u64)),
        ],
    )
    .unwrap();
    // The deletion has read the record (no subscription on it) when the payment arrives: the
    // claim reads it first, the deletion second.
    let (p, id) = (r.p.clone(), i.id.clone());
    flaky.after_the_get_of(
        TABLE,
        1,
        Box::new(move |_| deliver(&p, "late", &paid_checkout_body("acme-shop", &id))),
    );
    r.p.run_deletion(&i.id);
    let f = rec(&r.p, &i.id);
    assert_eq!(f["status"], "deleted");
    // Nothing is made from the payment ...
    assert!(r.fake.created.lock().unwrap().is_empty());
    assert!(generates(&r).is_empty());
    // ... its subscription is ended with the instance, which the deletion read again to see, and
    // the customer who paid for nothing is flagged for a refund.
    assert_eq!(cancels(&r), 1, "{:?}", r.stripe.calls());
    assert_eq!(f["refund_due"], true);
    assert!(
        r.p.alerts()
            .iter()
            .any(|a| a.contains("being deleted") && a.contains("refund due")),
        "{:?}",
        r.p.alerts()
    );
    assert_eq!(f.get("billing_sync").and_then(J::as_str).unwrap_or(""), "");
    assert_eq!(
        f.get("stripe_subscription")
            .and_then(J::as_str)
            .unwrap_or(""),
        ""
    );
}

#[test]
fn a_payment_that_arrives_just_after_the_deletion_ended_is_a_late_payment() {
    use obop_storage::testing::Flaky;
    let (flaky, backend) = Flaky::memory();
    let r = rig_on(backend, RetryPolicy::instant());
    let (i, _) =
        r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
            .unwrap();
    // The payment event has read the record while it was being deleted (and so is going to say
    // so), and the deletion ends before the event looks again.
    r.p.patch(&i.id, &[("status", J::from("deleting"))])
        .unwrap();
    let (p, id) = (r.p.clone(), i.id.clone());
    flaky.after_the_get_of(
        TABLE,
        0,
        Box::new(move |_| {
            p.run_deletion(&id);
        }),
    );
    deliver(&r.p, "late", &paid_checkout_body("acme-shop", &i.id));
    let f = rec(&r.p, &i.id);
    assert_eq!(f["status"], "deleted");
    // Whichever of the two ended the subscription, it is ended, and the refund is owed.
    assert!(cancels(&r) >= 1, "{:?}", r.stripe.calls());
    assert_eq!(f["refund_due"], true);
    assert!(
        r.p.alerts().iter().any(|a| a.contains("refund due")),
        "{:?}",
        r.p.alerts()
    );
    assert!(r.fake.created.lock().unwrap().is_empty());
}

#[test]
fn a_service_a_set_up_left_on_a_record_flagged_never_started_is_still_torn_down() {
    let r = rig(RetryPolicy::instant());
    let id = pay(&r, "acme-shop");
    until("running", || status(&r.p, &id) == "running");
    idle(&r.p, &id);
    // What the old race left: `deleting`, the flag of an instance that was never paid for, and
    // the service, the key and the subscription of one that was.
    r.p.patch(
        &id,
        &[
            ("status", J::from("deleting")),
            ("delete_never_started", J::from(true)),
            ("lease_until", J::from(0u64)),
        ],
    )
    .unwrap();
    assert_eq!(r.p.reconcile(), 1);
    until("deleted", || status(&r.p, &id) == "deleted");
    idle(&r.p, &id);
    assert_eq!(
        *r.fake.deleted_ids.lock().unwrap(),
        ["fake-acme-shop"],
        "the provisioner was asked to remove the service by its id"
    );
    assert!(!r.fake.live.lock().unwrap().contains("acme-shop"));
    until("key and subscription ended", || {
        r.proxy.live_keys().is_empty() && cancels(&r) == 1
    });
}

#[test]
fn an_instance_that_was_never_paid_for_is_deleted_without_asking_the_provisioner() {
    let r = rig(RetryPolicy::instant());
    r.p.set_clock(T0);
    let (i, _) =
        r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
            .unwrap();
    let d = r.p.delete_instance(&r.tok, &i.id).unwrap();
    assert_eq!(d.status, "deleting");
    until("deleted", || status(&r.p, &i.id) == "deleted");
    idle(&r.p, &i.id);
    assert!(
        r.fake.deleted.lock().unwrap().is_empty(),
        "nothing to tear down"
    );
    assert_eq!(rec(&r.p, &i.id)["delete_never_started"], true);
    // One that holds a service (a set-up that began and was given up) has it torn down, whatever
    // its status says.
    let (j, _) =
        r.p.create_instance_with(&r.tok, "other-shop", "solo", 2, true)
            .unwrap();
    r.p.patch(&j.id, &[("external_id", J::from("svc-left-over"))])
        .unwrap();
    r.p.delete_instance(&r.tok, &j.id).unwrap();
    until("deleted", || status(&r.p, &j.id) == "deleted");
    idle(&r.p, &j.id);
    assert_eq!(*r.fake.deleted_ids.lock().unwrap(), ["svc-left-over"]);
    assert_eq!(
        rec(&r.p, &j.id)["delete_never_started"],
        false,
        "an instance that holds a service is never marked as one that was never made"
    );
}

#[test]
fn an_event_never_overwrites_a_delete_that_started_after_it_was_read() {
    use obop_storage::testing::Flaky;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    // (the status the instance is in, the event that moves it)
    let cases = [
        ("past_due", "invoice.paid"),
        ("suspended", "invoice.paid"),
        ("running", "invoice.payment_failed"),
        ("running", "customer.subscription.deleted"),
    ];
    let mut windows = 0;
    for (from, ty) in cases {
        // The delete starts after each of the reads of the record in turn: before the handler
        // has decided, and between its last read and its write.
        for after in 0..6 {
            let (flaky, backend) = Flaky::memory();
            let r = rig_on(backend, RetryPolicy::instant());
            let id = pay(&r, "acme-shop");
            until("running", || status(&r.p, &id) == "running");
            idle(&r.p, &id);
            r.p.patch(&id, &[("status", J::from(from))]).unwrap();
            let calls_before = r.proxy.calls().len();
            let early = Arc::new(AtomicBool::new(false));
            let (same, seen) = (id.clone(), early.clone());
            flaky.after_the_get_of(
                TABLE,
                after,
                Box::new(move |inner| {
                    // A read after the handler has written its status is too late for this test.
                    if inner.get(TABLE, &same).unwrap().unwrap()["status"] == from {
                        seen.store(true, SeqCst);
                        let mut p = Fields::new();
                        p.insert("status".into(), J::from("deleting"));
                        inner.update(TABLE, &same, &p).unwrap();
                    }
                }),
            );
            let object = if ty.starts_with("invoice") {
                json!({"subscription": "sub_acme-shop"})
            } else {
                json!({"id": "sub_acme-shop"})
            };
            deliver(
                &r.p,
                "event",
                &json!({"id": format!("evt_{ty}"), "type": ty, "created": T0,
                    "data": {"object": object}})
                .to_string(),
            );
            if !early.load(SeqCst) {
                continue;
            }
            windows += 1;
            assert_eq!(
                status(&r.p, &id),
                "deleting",
                "{from} + {ty}, delete after read {after}: the delete was written over"
            );
            let new_calls = r.proxy.calls().split_off(calls_before);
            assert!(
                new_calls
                    .iter()
                    .all(|c| !matches!(c, ProxyCall::Block(_) | ProxyCall::Unblock(_))),
                "{from} + {ty}, delete after read {after}: the key of an instance being deleted was changed: {new_calls:?}"
            );
        }
    }
    // The handlers read the record at least twice before they write (the copy that finds the
    // instance, and the one the write rests on), so each case has two windows or more.
    assert!(windows >= 8, "only {windows} windows were tried");
}

#[test]
fn a_set_up_that_ends_after_the_subscription_did_leaves_the_instance_suspended_with_its_key_blocked()
 {
    use obop_storage::testing::Flaky;
    let (flaky, backend) = Flaky::memory();
    let r = rig_on(backend, RetryPolicy::instant());
    // The service is made and the set-up waits for it to come up.
    *r.fake.wait_for_service.lock().unwrap() = true;
    let coming_up = r.fake.coming_up.lock().unwrap();
    let id = pay(&r, "acme-shop");
    until("the service has its id", || {
        rec(&r.p, &id)["external_id"] == "fake-acme-shop"
    });
    // The subscription ends in the instant between the set-up's last look at the status and its
    // write of `running`: right before that write, the end of the subscription lands.
    let fired = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (same, seen) = (id.clone(), fired.clone());
    flaky.before_the_next_apply(Box::new(move |inner| {
        seen.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut p = Fields::new();
        p.insert("status".into(), J::from("suspended"));
        p.insert("suspended_at".into(), J::from(1u64));
        inner.update(TABLE, &same, &p).unwrap();
    }));
    drop(coming_up);
    idle(&r.p, &id);
    assert!(
        fired.load(std::sync::atomic::Ordering::SeqCst),
        "the end of the subscription landed before the write of the status"
    );
    let f = rec(&r.p, &id);
    assert_eq!(
        f["status"], "suspended",
        "the set-up did not make it running"
    );
    assert_eq!(
        f["url"], "https://acme-shop.fake.test",
        "the service exists"
    );
    assert_eq!(f["external_id"], "fake-acme-shop");
    assert_eq!(num(&r.p, &id, "lease_until"), 0);
    assert!(
        r.proxy.calls().contains(&ProxyCall::Block("hash-1".into())),
        "the key is blocked: {:?}",
        r.proxy.calls()
    );
}

// ---- F2: an attempt that fails or stops on a record the customer ended ---------------------------------

/// An instance whose checkout was paid, with `attempts` set-up attempts already counted.
fn pay_after(r: &Rig, name: &str, attempts: u64) -> String {
    let (i, _) =
        r.p.create_instance_with(&r.tok, name, "solo", 2, true)
            .unwrap();
    r.p.patch(&i.id, &[("provision_attempts", J::from(attempts))])
        .unwrap();
    deliver(&r.p, name, &paid_checkout_body(name, &i.id));
    i.id
}

#[test]
fn the_last_attempt_that_fails_on_a_record_the_customer_ended_flags_no_refund() {
    let r = rig(RetryPolicy::instant());
    // The provisioner is about to be asked: hold its answer.
    let mut gate = r.fake.fail_with.lock().unwrap();
    let id = pay_after(&r, "acme-shop", MAX_ATTEMPTS - 1);
    until("the attempt asks the provisioner", || {
        *r.fake.create_calls.lock().unwrap() == 1
    });
    // The customer ends the subscription while the sixth and last attempt is on its way.
    subscription_ends(&r.p, "acme-shop");
    assert_eq!(status(&r.p, &id), "suspended");
    *gate = Some("no capacity".into());
    drop(gate);
    idle(&r.p, &id);
    let f = rec(&r.p, &id);
    assert_eq!(f["status"], "suspended", "it did not become failed");
    assert_ne!(
        f.get("refund_due"),
        Some(&json!(true)),
        "nothing was paid for in vain"
    );
    assert!(r.p.alerts().is_empty(), "{:?}", r.p.alerts());
    assert_eq!(
        cancels(&r),
        0,
        "the customer ended the subscription already"
    );
    assert_eq!(
        f["provision_attempts"],
        MAX_ATTEMPTS - 1,
        "the failure was not counted"
    );
    assert_eq!(f["error"], "");
    assert_eq!(f["phase"], "");
    assert_eq!(num(&r.p, &id, "lease_until"), 0);
    assert!(
        r.proxy.live_keys().is_empty(),
        "the key of the failed attempt was cleaned up"
    );
}

#[test]
fn a_subscription_that_ends_while_a_failed_attempt_is_cleaned_up_is_not_written_over() {
    // The first attempt fails and the subscription ends in the middle of its clean-up (a
    // retry is next), and the last one does the same (`failed` and a refund are next).
    for attempts in [0, MAX_ATTEMPTS - 1] {
        let r = rig(RetryPolicy::instant());
        *r.fake.fail_with.lock().unwrap() = Some("no capacity".into());
        let hooked = Hooked::on(&r);
        let p = r.p.clone();
        // The key of the failed attempt is deleted in the clean-up: the subscription ends then.
        hooked.before("delete", move || subscription_ends(&p, "acme-shop"));
        let id = pay_after(&r, "acme-shop", attempts);
        until("the subscription ended", || {
            status(&r.p, &id) == "suspended"
        });
        idle(&r.p, &id);
        let f = rec(&r.p, &id);
        assert_eq!(
            f["status"], "suspended",
            "attempts {attempts}: it was written over"
        );
        assert_ne!(
            f.get("refund_due"),
            Some(&json!(true)),
            "attempts {attempts}"
        );
        assert!(
            r.p.alerts().is_empty(),
            "attempts {attempts}: {:?}",
            r.p.alerts()
        );
        assert_eq!(f["phase"], "", "attempts {attempts}");
        assert_eq!(num(&r.p, &id, "lease_until"), 0, "attempts {attempts}");
        assert_eq!(f["error"], "", "attempts {attempts}");
        assert_eq!(
            *r.fake.create_calls.lock().unwrap(),
            1,
            "attempts {attempts}: no second attempt"
        );
        assert_eq!(
            f.get("provision_attempts").and_then(J::as_u64).unwrap_or(0),
            attempts,
            "attempts {attempts}: the failure was counted on a record that is not the set-up's"
        );
    }
}
