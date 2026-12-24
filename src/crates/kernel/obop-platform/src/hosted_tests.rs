//! The hosted plans (D110) with a fake Stripe and a fake llmproxy: nothing here touches a network.

use super::*;
use billing::{Call as StripeCall, FakeStripe};
use llmproxy::{Call as ProxyCall, FakeProxy};
use obop_http::platform_billing::HookError;
use provision::Fake;

struct Rig {
    p: Arc<Platform>,
    fake: Arc<Fake>,
    stripe: Arc<FakeStripe>,
    proxy: Arc<FakeProxy>,
}

fn rig() -> Rig {
    let backend = obop_storage::open("memory:").unwrap();
    let fake = Arc::new(Fake::default());
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        fake.clone(),
    );
    let stripe = Arc::new(FakeStripe::new());
    let proxy = Arc::new(FakeProxy::default());
    // Failed set-ups are retried without waiting (the waits are tested in `recovery_tests`).
    p.set_retry_policy(recovery::RetryPolicy::instant());
    p.set_billing(Some(stripe.clone()));
    p.set_llmproxy(Some(proxy.clone()));
    Rig {
        p,
        fake,
        stripe,
        proxy,
    }
}

/// Wait until the instance has this status and the thread that works on it is done: a set-up that
/// is given up writes its status first, and its last words when the subscription has ended.
fn wait_for(p: &Platform, tok: &str, id: &str, status: &str) -> Instance {
    for _ in 0..3000 {
        if !p.is_active(id) {
            let i = p.get(tok, id).unwrap();
            if i.status == status {
                return i;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!(
        "never reached {status}: {:?}",
        p.get(tok, id).map(|i| i.status)
    );
}

fn event(id: &str, kind: &str, object: J) -> String {
    json!({"id": id, "type": kind, "data": {"object": object}}).to_string()
}

fn deliver(p: &Arc<Platform>, body: &str) -> Result<(), HookError> {
    deliver_at(p, body, now())
}

fn deliver_at(p: &Arc<Platform>, body: &str, ts: u64) -> Result<(), HookError> {
    let sig = FakeStripe::signed(body, ts);
    p.stripe_webhook(
        &|n| (n == "stripe-signature").then(|| sig.clone()),
        body.as_bytes(),
    )
}

fn paid(r: &Rig, tok: &str, name: &str, plan: &str) -> (Instance, String) {
    let (i, url) = r.p.create_instance_with(tok, name, plan, 2, true).unwrap();
    assert!(url.is_some());
    let sub = format!("sub_{name}");
    deliver(
        &r.p,
        &event(
            &format!("evt_done_{name}"),
            "checkout.session.completed",
            json!({"client_reference_id": i.id, "customer": format!("cus_{name}"), "subscription": sub, "mode": "subscription", "payment_status": "paid"}),
        ),
    )
    .unwrap();
    (wait_for(&r.p, tok, &i.id, "running"), sub)
}

fn account(r: &Rig) -> String {
    r.p.signup("ada@example.test", "correct horse battery")
        .unwrap()
}

#[test]
fn an_instance_waits_for_payment_and_only_a_signed_paid_event_starts_it() {
    let r = rig();
    let tok = account(&r);
    let (i, url) =
        r.p.create_instance_with(&tok, "acme-shop", "team", 3, true)
            .unwrap();
    assert_eq!(i.status, "awaiting_payment");
    assert!(url.unwrap().starts_with("https://checkout.stripe.test/"));
    let StripeCall::Checkout(c) = &r.stripe.calls()[0] else {
        panic!()
    };
    assert_eq!((c.plan, c.instance_id.as_str()), ("team", i.id.as_str()));
    assert!(c.success_url.starts_with("https://obop.test/app/"));
    assert!(
        r.fake.created.lock().unwrap().is_empty(),
        "nothing before payment"
    );
    assert!(r.proxy.calls().is_empty(), "no key before payment");

    let body = event(
        "evt_1",
        "checkout.session.completed",
        json!({"client_reference_id": i.id, "customer": "cus_1", "subscription": "sub_1", "mode": "subscription", "payment_status": "paid"}),
    );
    // A forged signature, a stale one and a missing one change nothing.
    let sig = FakeStripe::signed(&body, now());
    assert_eq!(
        r.p.stripe_webhook(&|_| Some(sig.replace("v1=", "v1=ab")), body.as_bytes())
            .unwrap_err(),
        HookError::Unauthorized
    );
    assert_eq!(
        deliver_at(&r.p, &body, now() - 3600).unwrap_err(),
        HookError::Unauthorized
    );
    assert_eq!(
        r.p.stripe_webhook(&|_| None, body.as_bytes()).unwrap_err(),
        HookError::Unauthorized
    );
    assert_eq!(r.p.get(&tok, &i.id).unwrap().status, "awaiting_payment");

    deliver(&r.p, &body).unwrap();
    let running = wait_for(&r.p, &tok, &i.id, "running");
    assert_eq!(running.plan, "team");
    assert!(running.ai && running.billing);
    let specs = r.fake.created.lock().unwrap();
    assert_eq!(specs.len(), 1);
    let ai = specs[0].ai.as_ref().unwrap();
    assert_eq!(ai.key, FakeProxy::secret_of(1));
    assert_eq!(ai.model, "claude-haiku-5-5");
    assert_eq!(ai.models, ["claude-haiku-5-5", "claude-sonnet-5-5"]);
    assert_eq!((ai.plan.as_str(), ai.autonomy), ("team", 3));
}

#[test]
fn a_replayed_event_and_the_second_event_of_one_payment_start_nothing_twice() {
    let r = rig();
    let tok = account(&r);
    let (i, _) =
        r.p.create_instance_with(&tok, "acme-shop", "solo", 2, true)
            .unwrap();
    let done = event(
        "evt_1",
        "checkout.session.completed",
        json!({"client_reference_id": i.id, "customer": "cus_1", "subscription": "sub_1", "mode": "subscription", "payment_status": "paid"}),
    );
    deliver(&r.p, &done).unwrap();
    deliver(&r.p, &done).unwrap(); // the very same event again: ignored
    deliver(
        &r.p,
        &event("evt_2", "invoice.paid", json!({"subscription": "sub_1"})),
    )
    .unwrap(); // the first invoice of the same payment
    wait_for(&r.p, &tok, &i.id, "running");
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(r.fake.created.lock().unwrap().len(), 1);
    let generates = r
        .proxy
        .calls()
        .iter()
        .filter(|c| matches!(c, ProxyCall::Generate(_)))
        .count();
    assert_eq!(generates, 1);
}

#[test]
fn each_plan_makes_a_key_with_its_budget_models_rate_and_no_personal_data() {
    for (plan, usd, models, rpm) in [
        ("solo", 4.0, 1, 30),
        ("team", 12.0, 2, 60),
        ("business", 35.0, 3, 120),
    ] {
        let r = rig();
        let tok = account(&r);
        let (i, _) = paid(&r, &tok, "acme-shop", plan);
        let ProxyCall::Generate(k) = r.proxy.calls()[0].clone() else {
            panic!()
        };
        assert_eq!(k.alias, format!("obop-{}", i.id));
        assert!(k.alias.len() > 20, "{}", k.alias);
        assert_eq!(k.limits.max_budget_usd, usd, "{plan}");
        assert_eq!(k.limits.budget_duration, "30d");
        assert_eq!(k.limits.models.len(), models);
        assert_eq!(k.limits.rpm_limit, rpm);
        assert_eq!(k.limits.max_parallel_requests, 4);
        assert_eq!((k.plan.as_str(), k.instance.as_str()), (plan, "acme-shop"));
        // No personal data goes to the proxy. The check is on the fields, one by one: the old
        // check looked for "ada" in the debug text of the whole key, which failed about once in
        // forty runs because the instance id and the owner reference are random hexadecimal text
        // that can spell it. The owner is a keyed reference: sixteen hexadecimal digits that are
        // neither the e-mail address nor a hash of it that anyone could compute.
        use sha2::{Digest, Sha256};
        assert_eq!(k.owner_ref.len(), 16);
        assert!(
            k.owner_ref.chars().all(|c| c.is_ascii_hexdigit()),
            "{}",
            k.owner_ref
        );
        assert_eq!(
            k.owner_ref,
            owner_ref(&r.p.backend, "ada@example.test").unwrap()
        );
        for typed in ["ada@example.test", "Ada@Example.test"] {
            let unsalted = obop_keys::hex(&Sha256::digest(typed.as_bytes())[..8]);
            assert_ne!(k.owner_ref, unsalted, "{typed}");
        }
        for (field, text) in [
            ("alias", &k.alias),
            ("instance", &k.instance),
            ("plan", &k.plan),
            ("owner_ref", &k.owner_ref),
        ] {
            assert!(
                !text.contains('@') && !text.contains("example.test"),
                "the {field} of the key carries the address: {text}"
            );
        }
    }
}

#[test]
fn the_key_secret_is_in_no_record_no_reply_and_no_debug_output() {
    let r = rig();
    let tok = account(&r);
    let (i, _) = paid(&r, &tok, "acme-shop", "business");
    let secret = FakeProxy::secret_of(1);
    for (_, f) in r.p.backend.list(TABLE).unwrap() {
        assert!(!serde_json::to_string(&f).unwrap().contains(&secret));
    }
    assert!(!i.to_json().to_string().contains(&secret));
    assert!(!format!("{:?}", r.fake.created.lock().unwrap()).contains(&secret));
    let api = Api(r.p.clone());
    use obop_http::PlatformApi;
    assert!(!api.list(&tok).unwrap()[0].to_string().contains(&secret));
    // Only the id of the key is kept, and it is not the secret.
    let f = r.p.backend.get(TABLE, &i.id).unwrap().unwrap();
    assert_eq!(f["ai_key_id"], "hash-1");
}

#[test]
fn plans_cap_the_instances_of_an_account() {
    let r = rig();
    let tok = account(&r);
    paid(&r, &tok, "alpha-one", "solo");
    let e =
        r.p.create_instance_with(&tok, "alpha-two", "solo", 2, true)
            .unwrap_err();
    assert!(e.contains("Solo plan allows 1 instance"), "{e}");
    // Business allows three: the account may grow into it.
    paid(&r, &tok, "alpha-two", "business");
    paid(&r, &tok, "alpha-three", "business");
    let e =
        r.p.create_instance_with(&tok, "alpha-four", "business", 2, true)
            .unwrap_err();
    assert!(e.contains("allows 3 instances"), "{e}");
    assert!(
        r.p.create_instance_with(&tok, "alpha-five", "gold", 2, true)
            .is_err()
    );
    // A name is taken while an unpaid instance holds it.
    let other =
        r.p.signup("bo@example.test", "another long password")
            .unwrap();
    r.p.create_instance_with(&other, "beta-one", "solo", 2, true)
        .unwrap();
    assert!(
        r.p.create_instance_with(&account_two(&r), "beta-one", "solo", 2, true)
            .unwrap_err()
            .contains("taken")
    );
}

fn account_two(r: &Rig) -> String {
    r.p.signup("cy@example.test", "yet another password")
        .unwrap()
}

#[test]
fn a_failed_payment_a_cancelled_subscription_and_a_paid_invoice_move_the_instance_and_its_key() {
    let r = rig();
    let tok = account(&r);
    let (i, sub) = paid(&r, &tok, "acme-shop", "team");
    deliver(
        &r.p,
        &event(
            "evt_f",
            "invoice.payment_failed",
            json!({"parent": {"subscription_details": {"subscription": sub}}}),
        ),
    )
    .unwrap();
    assert_eq!(r.p.get(&tok, &i.id).unwrap().status, "past_due");
    // Paying again clears it.
    deliver(
        &r.p,
        &event(
            "evt_p",
            "invoice.paid",
            json!({"subscription": sub, "lines": {"data": [{"period": {"end": 1_900_000_000u64}}]}}),
        ),
    )
    .unwrap();
    let back = r.p.get(&tok, &i.id).unwrap();
    assert_eq!(
        (back.status.as_str(), back.paid_until),
        ("running", 1_900_000_000)
    );

    // Stripe gave up on an invoice: the subscription is unpaid. (One that is cancelled is over
    // for good: nothing brings that back.)
    deliver(
        &r.p,
        &event(
            "evt_d",
            "customer.subscription.updated",
            json!({"id": sub, "status": "unpaid"}),
        ),
    )
    .unwrap();
    assert_eq!(r.p.get(&tok, &i.id).unwrap().status, "suspended");
    assert!(r.proxy.calls().contains(&ProxyCall::Block("hash-1".into())));

    // A later paid invoice brings it back and unblocks the key at the plan's limits.
    deliver(
        &r.p,
        &event("evt_p2", "invoice.paid", json!({"subscription": sub})),
    )
    .unwrap();
    assert_eq!(r.p.get(&tok, &i.id).unwrap().status, "running");
    let calls = r.proxy.calls();
    assert!(calls.contains(&ProxyCall::Unblock("hash-1".into())));
    assert!(calls.iter().any(
        |c| matches!(c, ProxyCall::Update(id, l) if id == "hash-1" && l.max_budget_usd == 12.0)
    ));
}

#[test]
fn a_block_the_proxy_refuses_is_remembered_and_retried() {
    let r = rig();
    let tok = account(&r);
    let (i, sub) = paid(&r, &tok, "acme-shop", "solo");
    *r.proxy.fail.lock().unwrap() = vec![("block".into(), "proxy down".into())];
    deliver(
        &r.p,
        &event("evt_d", "customer.subscription.deleted", json!({"id": sub})),
    )
    .unwrap();
    assert_eq!(r.p.get(&tok, &i.id).unwrap().status, "suspended");
    let f = r.p.backend.get(TABLE, &i.id).unwrap().unwrap();
    assert_eq!(f["ai_sync"], "block");
    assert_eq!(r.p.reconcile_keys(), 1, "still failing");
    r.proxy.fail.lock().unwrap().clear();
    assert_eq!(r.p.reconcile_keys(), 1);
    assert!(r.proxy.calls().contains(&ProxyCall::Block("hash-1".into())));
    let f = r.p.backend.get(TABLE, &i.id).unwrap().unwrap();
    assert_eq!(f["ai_sync"], "");
    assert_eq!(r.p.reconcile_keys(), 0);
}

#[test]
fn a_plan_change_moves_the_subscription_and_the_key_and_respects_the_cap() {
    let r = rig();
    let tok = account(&r);
    let (i, sub) = paid(&r, &tok, "acme-shop", "solo");
    let up = r.p.change_plan(&tok, &i.id, "business").unwrap();
    assert_eq!(up.plan, "business");
    assert!(
        r.stripe
            .calls()
            .contains(&StripeCall::ChangePlan(sub.clone(), "business".into()))
    );
    let calls = r.proxy.calls();
    assert!(calls.iter().any(|c| matches!(c, ProxyCall::Update(_, l)
        if l.max_budget_usd == 35.0 && l.models.len() == 3 && l.rpm_limit == 120)));
    // Stripe's own subscription.updated (from the portal) applies the same way, once.
    deliver(
        &r.p,
        &event(
            "evt_u",
            "customer.subscription.updated",
            json!({"id": sub, "items": {"data": [{"price": {"id": "price_team"}}]}}),
        ),
    )
    .unwrap();
    assert_eq!(r.p.get(&tok, &i.id).unwrap().plan, "team");
    // Two instances do not fit on Solo or Team.
    paid(&r, &tok, "acme-two", "business");
    let e = r.p.change_plan(&tok, &i.id, "solo").unwrap_err();
    assert!(e.contains("allows 1 instance"), "{e}");
    assert!(r.p.change_plan(&tok, &i.id, "gold").is_err());
}

#[test]
fn deleting_an_instance_deletes_its_key_and_ends_its_subscription() {
    let r = rig();
    let tok = account(&r);
    let (i, sub) = paid(&r, &tok, "acme-shop", "team");
    r.p.delete_instance(&tok, &i.id).unwrap();
    for _ in 0..3000 {
        if r.p.get(&tok, &i.id).is_err()
            && r.proxy
                .calls()
                .contains(&ProxyCall::Delete("hash-1".into()))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        r.proxy
            .calls()
            .contains(&ProxyCall::Delete("hash-1".into()))
    );
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(r.stripe.calls().contains(&StripeCall::Cancel(sub.clone())));
    // Stripe then reports the subscription gone: nothing to suspend, nothing breaks.
    deliver(
        &r.p,
        &event("evt_d", "customer.subscription.deleted", json!({"id": sub})),
    )
    .unwrap();
}

#[test]
fn an_unpaid_instance_can_be_deleted_and_a_payment_that_arrives_late_cancels_the_subscription_and_says_a_refund_is_due()
 {
    // Cancelling a subscription refunds nothing: the refund is made by hand in Stripe's
    // Dashboard, and the alert line below is what tells the operator to make it (audit DOC7).
    crate::alerts::keep();
    let r = rig();
    let tok = account(&r);
    let (i, _) =
        r.p.create_instance_with(&tok, "acme-shop", "solo", 2, true)
            .unwrap();
    assert_eq!(r.p.delete_instance(&tok, &i.id).unwrap().status, "deleting");
    for _ in 0..3000 {
        if r.p.get(&tok, &i.id).is_err() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(r.p.get(&tok, &i.id).is_err());
    assert!(
        r.fake.deleted.lock().unwrap().is_empty(),
        "nothing was ever made"
    );
    deliver(
        &r.p,
        &event(
            "evt_late",
            "checkout.session.completed",
            json!({"client_reference_id": i.id, "customer": "cus_9", "subscription": "sub_9", "mode": "subscription", "payment_status": "paid"}),
        ),
    )
    .unwrap();
    assert!(
        r.stripe
            .calls()
            .contains(&StripeCall::Cancel("sub_9".into()))
    );
    assert!(r.fake.created.lock().unwrap().is_empty());
    assert!(
        crate::alerts::take().contains(
            &"ALERT obop-platform: late payment for deleted instance, subscription cancelled, refund due (subscription sub_9)".to_string()
        )
    );
}

#[test]
fn a_provisioning_failure_deletes_the_key_it_made() {
    let r = rig();
    let tok = account(&r);
    *r.fake.fail_with.lock().unwrap() = Some("no capacity".into());
    let (i, _) =
        r.p.create_instance_with(&tok, "acme-shop", "solo", 2, true)
            .unwrap();
    deliver(
        &r.p,
        &event(
            "evt_1",
            "checkout.session.completed",
            json!({"client_reference_id": i.id, "customer": "cus_1", "subscription": "sub_1", "mode": "subscription", "payment_status": "paid"}),
        ),
    )
    .unwrap();
    let failed = wait_for(&r.p, &tok, &i.id, "failed");
    // The customer reads a neutral sentence; the provisioner's own words stay on the record.
    assert_eq!(failed.error, recovery::SETUP_FAILED_REFUNDED);
    let f = r.p.backend.get(TABLE, &i.id).unwrap().unwrap();
    assert_eq!(f["failure"], "no capacity");
    for _ in 0..3000 {
        if r.proxy
            .calls()
            .contains(&ProxyCall::Delete("hash-1".into()))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        r.proxy
            .calls()
            .contains(&ProxyCall::Delete("hash-1".into()))
    );
}

#[test]
fn a_refused_key_fails_the_provisioning_and_a_refused_checkout_gives_the_name_back() {
    let r = rig();
    let tok = account(&r);
    *r.proxy.fail.lock().unwrap() = vec![("generate".into(), "proxy down".into())];
    let (i, _) =
        r.p.create_instance_with(&tok, "acme-shop", "solo", 2, true)
            .unwrap();
    deliver(
        &r.p,
        &event(
            "evt_1",
            "checkout.session.completed",
            json!({"client_reference_id": i.id, "customer": "cus_1", "subscription": "sub_1", "mode": "subscription", "payment_status": "paid"}),
        ),
    )
    .unwrap();
    let failed = wait_for(&r.p, &tok, &i.id, "failed");
    assert_eq!(failed.error, recovery::SETUP_FAILED_REFUNDED);
    let f = r.p.backend.get(TABLE, &i.id).unwrap().unwrap();
    assert!(
        f["failure"]
            .as_str()
            .unwrap()
            .contains("AI key could not be made")
    );
    assert!(r.fake.created.lock().unwrap().is_empty());

    *r.stripe.fail.lock().unwrap() = Some("stripe down".into());
    let tok = account_two(&r);
    assert!(
        r.p.create_instance_with(&tok, "other-shop", "solo", 2, true)
            .unwrap_err()
            .contains("payment could not be started")
    );
    r.stripe.fail.lock().unwrap().take();
    // The name came back.
    r.p.create_instance_with(&tok, "other-shop", "solo", 2, true)
        .unwrap();
}

#[test]
fn without_billing_an_instance_is_made_at_once_and_still_gets_its_key() {
    let r = rig();
    r.p.set_billing(None);
    assert!(r.p.announce().iter().any(|l| l.contains("not charged")));
    let tok = account(&r);
    let (i, url) =
        r.p.create_instance_with(&tok, "acme-shop", "team", 1, true)
            .unwrap();
    assert!(url.is_none());
    assert_eq!(i.status, "provisioning");
    let running = wait_for(&r.p, &tok, &i.id, "running");
    assert!(running.ai && !running.billing);
    assert_eq!(
        r.fake.created.lock().unwrap()[0]
            .ai
            .as_ref()
            .unwrap()
            .autonomy,
        1
    );
    // No proxy either: no key, no AI variables.
    r.p.set_llmproxy(None);
    let (j, _) =
        r.p.create_instance_with(&tok, "other-shop", "business", 1, true)
            .unwrap();
    let j = wait_for(&r.p, &tok, &j.id, "running");
    assert!(!j.ai);
    assert!(r.fake.created.lock().unwrap()[1].ai.is_none());
}

#[test]
fn the_ai_allowance_and_the_billing_portal_belong_to_the_owner() {
    let r = rig();
    let tok = account(&r);
    let (i, _) = paid(&r, &tok, "acme-shop", "team");
    *r.proxy.spend.lock().unwrap() = 1.8;
    let u = r.p.ai_usage(&tok, &i.id).unwrap();
    assert_eq!(u["spend_usd"], 1.8);
    assert_eq!(u["cap_usd"], 12.0);
    assert_eq!(u["approx_tokens_used"], 10_000_000);
    assert_eq!(u["approx_tokens_cap"], 65_000_000);
    assert_eq!(u["resets_at"], "2027-01-18T00:00:00Z");
    assert_eq!(
        r.p.billing_portal(&tok, &i.id).unwrap(),
        "https://billing.stripe.test/p/cus_acme-shop"
    );
    let other =
        r.p.signup("bo@example.test", "another long password")
            .unwrap();
    assert_eq!(r.p.ai_usage(&other, &i.id).unwrap_err(), "no such instance");
    assert_eq!(
        r.p.billing_portal(&other, &i.id).unwrap_err(),
        "no such instance"
    );
}

#[test]
fn the_http_adapter_reads_plan_and_autonomy_and_returns_the_checkout_url() {
    use obop_http::PlatformApi;
    let r = rig();
    let tok = account(&r);
    let api = Api(r.p.clone());
    assert_eq!(api.plans().unwrap()["plans"].as_array().unwrap().len(), 3);
    let j = api
        .create_with(
            &tok,
            "acme-shop",
            &json!({"name": "acme-shop", "plan": "team", "autonomy": "full"}),
        )
        .unwrap();
    assert_eq!(j["status"], "awaiting_payment");
    assert_eq!(j["instance"]["plan"], "team");
    assert_eq!(j["autonomy"], 3);
    assert!(j["checkout_url"].as_str().unwrap().starts_with("https://"));
    assert!(
        api.create_with(&tok, "other-shop", &json!({"plan": "solo", "autonomy": 9}))
            .unwrap_err()
            .contains("autonomy")
    );
    assert_eq!(
        api.stripe_webhook(&|_| None, b"{}").unwrap_err(),
        HookError::Unauthorized
    );
}
