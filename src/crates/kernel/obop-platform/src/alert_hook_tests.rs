//! The operator's address is told that something needs a look, in words that name nobody (D116).
//! What it is told is a sentence of `alerts::told`; the line with the ids stays in the log.

use super::*;
use alerts::told;
use billing::FakeStripe;
use obop_outbound::net::testserver::{Server, ok, serve};
use provision::Fake;
use recovery::RetryPolicy;

const PATH: &str = "/services/very-secret-part";

fn env(s: Option<&Server>) -> impl Fn(&str) -> Option<String> {
    let url = s.map(|s| format!("http://127.0.0.1:{}{PATH}", s.port));
    move |k| (k == "OBOP_PLATFORM_ALERT_URL").then(|| url.clone())?
}

fn platform_on(backend: Arc<dyn Backend>) -> (Arc<Platform>, Arc<Fake>) {
    let fake = Arc::new(Fake::default());
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        fake.clone(),
    );
    p.set_retry_policy(RetryPolicy::instant());
    (p, fake)
}

/// The texts the address was told, once there are `n` of them and no more come.
fn texts(s: &Server, n: usize) -> Vec<String> {
    for _ in 0..1000 {
        if s.requests.lock().unwrap().len() >= n {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    std::thread::sleep(std::time::Duration::from_millis(150));
    let all: Vec<String> = s
        .requests
        .lock()
        .unwrap()
        .iter()
        .map(|r| {
            assert!(r.starts_with(&format!("POST {PATH} ")), "{r}");
            let j: J = serde_json::from_str(r.split_once("\r\n\r\n").unwrap().1).unwrap();
            assert_eq!(j.as_object().unwrap().len(), 1, "{j}");
            j["text"].as_str().unwrap().to_string()
        })
        .collect();
    assert_eq!(all.len(), n, "{all:#?}");
    all
}

fn said(what: &str) -> String {
    format!("obop control plane: {what} The details are in its log.")
}

fn send(p: &Arc<Platform>, body: &str, sig: &str) {
    let _ = p.stripe_webhook(
        &|n| (n == "stripe-signature").then(|| sig.to_string()),
        body.as_bytes(),
    );
}

#[test]
fn the_address_is_told_what_happened_and_only_the_log_says_to_whom() {
    let s = serve(|_| ok("ok"));
    let (p, fake) = platform_on(obop_storage::open("memory:").unwrap());
    p.configure_with(&env(Some(&s)), "127.0.0.1:0").unwrap();
    p.set_billing(Some(Arc::new(FakeStripe::new())));
    let tok = p
        .signup("ada.lovelace@example.test", "correct horse battery")
        .unwrap();
    // A customer pays, and none of the six attempts works.
    fake.fail_next(
        6,
        "the cell already has a role or a database obop_acme_shop",
    );
    let (i, _) = p
        .create_instance_with(&tok, "Acme Shop", "business", 2, true)
        .unwrap();
    let paid = json!({"id": "evt_1", "type": "checkout.session.completed", "data": {"object": {
        "client_reference_id": i.id, "customer": "cus_77", "subscription": "sub_77",
        "mode": "subscription", "payment_status": "paid"}}})
    .to_string();
    send(&p, &paid, &FakeStripe::signed(&paid, now()));
    let told_first = texts(&s, 1);
    assert_eq!(told_first, [said(told::PAID_SETUP_FAILED)]);
    let line = p.alerts().remove(0);
    assert!(line.contains(&i.id), "the log names the instance: {line}");
    for personal in ["ada", "lovelace", "acme", "Acme", "77", &i.id] {
        assert!(!told_first[0].contains(personal), "{personal}");
    }
    // Somebody sends forged webhooks all day, and one event has the wrong mode: one more text.
    for _ in 0..5 {
        send(&p, &paid, "t=1,v1=00");
    }
    send(&p, "not json", &FakeStripe::signed("not json", now()));
    let live = json!({"id": "evt_2", "type": "invoice.paid", "livemode": true}).to_string();
    send(&p, &live, &FakeStripe::signed(&live, now()));
    assert_eq!(texts(&s, 2)[1], said(told::WEBHOOK_REFUSED));
}

#[test]
fn each_way_a_webhook_is_refused_tells_the_address() {
    let live = json!({"id": "evt_2", "type": "invoice.paid", "livemode": true}).to_string();
    for (body, sig) in [
        ("{}", "t=1,v1=00".to_string()),
        ("not json", FakeStripe::signed("not json", now())),
        (live.as_str(), FakeStripe::signed(&live, now())),
    ] {
        let s = serve(|_| ok("ok"));
        let (p, _) = platform_on(obop_storage::open("memory:").unwrap());
        p.configure_with(&env(Some(&s)), "127.0.0.1:0").unwrap();
        p.set_billing(Some(Arc::new(FakeStripe::new())));
        send(&p, body, &sig);
        assert_eq!(texts(&s, 1), [said(told::WEBHOOK_REFUSED)], "{body}");
    }
    // One that is only not ours is no fault, and a request without any signature is not from
    // Stripe: a stranger who tries the address wakes nobody.
    let s = serve(|_| ok("ok"));
    let (p, _) = platform_on(obop_storage::open("memory:").unwrap());
    p.configure_with(&env(Some(&s)), "127.0.0.1:0").unwrap();
    p.set_billing(Some(Arc::new(FakeStripe::new())));
    let other = json!({"id": "evt_3", "type": "customer.created"}).to_string();
    send(&p, &other, &FakeStripe::signed(&other, now()));
    assert!(p.stripe_webhook(&|_| None, other.as_bytes()).is_err());
    texts(&s, 0);
}

#[test]
fn a_webhook_that_cannot_be_applied_tells_the_address() {
    let s = serve(|_| ok("ok"));
    let (flaky, backend) = obop_storage::testing::Flaky::memory();
    let (p, _) = platform_on(backend);
    p.configure_with(&env(Some(&s)), "127.0.0.1:0").unwrap();
    p.set_billing(Some(Arc::new(FakeStripe::new())));
    let paid = json!({"id": "evt_4", "type": "checkout.session.completed", "data": {"object": {
        "client_reference_id": "i-1", "customer": "cus_1", "subscription": "sub_1",
        "mode": "subscription", "payment_status": "paid"}}})
    .to_string();
    flaky.fail_gets_of(TABLE, "no space left on the device");
    send(&p, &paid, &FakeStripe::signed(&paid, now()));
    assert_eq!(texts(&s, 1), [said(told::WEBHOOK_NOT_APPLIED)]);
}

#[test]
fn a_start_says_so_once_an_hour_so_the_operator_sees_that_the_address_works() {
    let s = serve(|_| ok("ok"));
    let backend = obop_storage::open("memory:").unwrap();
    let long = std::time::Duration::from_secs(3600);
    for _ in 0..2 {
        let (p, _) = platform_on(backend.clone());
        p.configure_and_run(&env(Some(&s)), "127.0.0.1:0", long)
            .unwrap();
        assert_eq!(texts(&s, 1), [said(told::STARTED)]);
    }
}

#[test]
fn nothing_is_sent_unless_the_operator_gives_an_address_and_a_wrong_one_stops_the_start() {
    let (p, _) = platform_on(obop_storage::open("memory:").unwrap());
    p.configure_with(&env(None), "127.0.0.1:0").unwrap();
    assert!(p.alert_hook.lock().unwrap().is_none());
    assert!(!p.announce().join("\n").contains("ALERT_URL"));
    let set =
        |url: &'static str| move |k: &str| (k == "OBOP_PLATFORM_ALERT_URL").then(|| url.into());
    let good = "https://hooks.example.com/services/very-secret-part";
    p.configure_with(&set(good), "127.0.0.1:0").unwrap();
    let start = p.announce().join("\n");
    assert!(start.contains("OBOP_PLATFORM_ALERT_URL"), "{start}");
    assert!(start.contains("hooks.example.com"), "{start}");
    assert!(!start.contains("very-secret-part"), "{start}");
    for bad in [
        "http://hooks.example.com/very-secret-part",
        "https://me:very-secret-part@hooks.example.com/",
        "very-secret-part",
    ] {
        let e = p.configure_with(&set(bad), "127.0.0.1:0").unwrap_err();
        assert!(e.starts_with("OBOP_PLATFORM_ALERT_URL: "), "{e}");
        assert!(!e.contains("very-secret-part"), "{e}");
    }
}
