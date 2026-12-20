//! The hosted plans (D110) over the control plane's real HTTP routes, with a fake Stripe and a
//! fake llmproxy: the plan table, creating an instance that waits for payment, Stripe's signed
//! webhook, the allowance and the billing portal.

use crate::mfa_tests::send;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use obop_auth::Auth;
use obop_platform::billing::FakeStripe;
use obop_platform::llmproxy::FakeProxy;
use obop_platform::provision::Fake;
use obop_platform::{Api, Platform};
use serde_json::{Value as J, json};
use std::sync::Arc;
use tower::ServiceExt;

fn plane() -> (axum::Router, Arc<Platform>, Arc<Fake>) {
    let backend = obop_storage::open("memory:").unwrap();
    let fake = Arc::new(Fake::default());
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        fake.clone(),
    );
    p.set_billing(Some(Arc::new(FakeStripe::new())));
    p.set_llmproxy(Some(Arc::new(FakeProxy::default())));
    (
        obop_http::platform_router(Arc::new(Api(p.clone())), None),
        p,
        fake,
    )
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

async fn hook(r: &axum::Router, body: &str, sig: Option<String>) -> u16 {
    let mut req = Request::builder()
        .method("POST")
        .uri("/api/platform/stripe/webhook")
        .header("content-type", "application/json");
    if let Some(s) = sig {
        req = req.header("stripe-signature", s);
    }
    let resp = r
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let _ = resp.into_body().collect().await;
    status
}

#[tokio::test]
async fn plans_are_public_and_an_instance_is_created_after_a_signed_payment() {
    let (r, p, fake) = plane();
    let (code, plans) = send(&r, "GET", None, "/api/platform/plans", J::Null).await;
    assert_eq!(code, 200);
    let ids: Vec<_> = plans["plans"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, ["solo", "team", "business"]);
    assert_eq!(plans["plans"][2]["price_eur"], 129);

    let (_, t) = send(
        &r,
        "POST",
        None,
        "/api/platform/signup",
        json!({"email": "ada@example.test", "password": "correct horse battery"}),
    )
    .await;
    let tok = t["token"].as_str().unwrap().to_string();
    // No token, no instance; a name that is too short, a plan that does not exist.
    let (c, _) = send(
        &r,
        "POST",
        None,
        "/api/platform/instances",
        json!({"name": "acme-shop", "plan": "solo"}),
    )
    .await;
    assert_eq!(c, 401);
    let (c, _) = send(
        &r,
        "POST",
        Some(&tok),
        "/api/platform/instances",
        json!({"name": "acme-shop", "plan": "gold"}),
    )
    .await;
    assert_eq!(c, 400);

    let (c, made) = send(
        &r,
        "POST",
        Some(&tok),
        "/api/platform/instances",
        json!({"name": "acme-shop", "plan": "team", "autonomy": 1}),
    )
    .await;
    assert_eq!(c, 202, "{made}");
    assert_eq!(made["instance"]["status"], "awaiting_payment");
    assert_eq!(made["status"], "awaiting_payment");
    assert!(
        made["checkout_url"]
            .as_str()
            .unwrap()
            .starts_with("https://checkout.stripe.test/")
    );
    let id = made["id"].as_str().unwrap().to_string();

    let body = json!({"id": "evt_http_1", "type": "checkout.session.completed", "data": {"object": {
        "client_reference_id": id, "customer": "cus_1", "subscription": "sub_1", "mode": "subscription"}}})
    .to_string();
    assert_eq!(hook(&r, &body, None).await, 400, "no signature");
    assert_eq!(
        hook(&r, &body, Some("t=1,v1=00".into())).await,
        400,
        "bad signature"
    );
    let (_, l) = send(&r, "GET", Some(&tok), "/api/platform/instances", J::Null).await;
    assert_eq!(l["instances"][0]["status"], "awaiting_payment");
    assert!(fake.created.lock().unwrap().is_empty());

    let sig = FakeStripe::signed(&body, now());
    assert_eq!(hook(&r, &body, Some(sig.clone())).await, 200);
    assert_eq!(
        hook(&r, &body, Some(sig)).await,
        200,
        "a replay is acknowledged and ignored"
    );
    for _ in 0..300 {
        if p.list(&tok).unwrap()[0].status == "running" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (_, l) = send(&r, "GET", Some(&tok), "/api/platform/instances", J::Null).await;
    let i = &l["instances"][0];
    assert_eq!(
        (
            i["status"].as_str(),
            i["plan"].as_str(),
            i["autonomy"].as_u64()
        ),
        (Some("running"), Some("team"), Some(1))
    );
    assert_eq!(fake.created.lock().unwrap().len(), 1);
    assert!(!l.to_string().contains("sk-fake"), "no key in a reply");

    let (c, u) = send(
        &r,
        "GET",
        Some(&tok),
        &format!("/api/platform/instances/{id}/ai-usage"),
        J::Null,
    )
    .await;
    assert_eq!(c, 200);
    assert_eq!(u["cap_usd"], 12.0);
    let (c, portal) = send(
        &r,
        "POST",
        Some(&tok),
        &format!("/api/platform/instances/{id}/billing-portal"),
        json!({}),
    )
    .await;
    assert_eq!(c, 200);
    assert!(
        portal["url"]
            .as_str()
            .unwrap()
            .starts_with("https://billing.stripe.test/")
    );
    let (c, up) = send(
        &r,
        "POST",
        Some(&tok),
        &format!("/api/platform/instances/{id}/plan"),
        json!({"plan": "business"}),
    )
    .await;
    assert_eq!((c, up["plan"].as_str()), (200, Some("business")));
    // Someone else's instance does not exist for them.
    let (_, t2) = send(
        &r,
        "POST",
        None,
        "/api/platform/signup",
        json!({"email": "bo@example.test", "password": "another long password"}),
    )
    .await;
    let other = t2["token"].as_str().unwrap();
    let (c, _) = send(
        &r,
        "GET",
        Some(other),
        &format!("/api/platform/instances/{id}/ai-usage"),
        J::Null,
    )
    .await;
    assert_eq!(c, 404);
}

#[tokio::test]
async fn the_webhook_is_not_found_where_billing_is_not_set_up_and_the_plans_are_in_the_openapi() {
    let backend = obop_storage::open("memory:").unwrap();
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        Arc::new(Fake::default()),
    );
    let r = obop_http::platform_router(Arc::new(Api(p)), None);
    assert_eq!(hook(&r, "{}", Some("t=1,v1=00".into())).await, 404);
    let (_, doc) = send(&r, "GET", None, "/openapi.json", J::Null).await;
    for path in [
        "/api/platform/plans",
        "/api/platform/stripe/webhook",
        "/api/platform/instances/{id}/billing-portal",
        "/api/platform/instances/{id}/plan",
        "/api/platform/instances/{id}/ai-usage",
    ] {
        assert!(doc["paths"][path].is_object(), "{path}");
    }
}

/// One sign-up from a peer (and, behind a proxy, the address the proxy wrote): the status and
/// the `Retry-After` of the answer.
async fn signup_from(
    r: &axum::Router,
    peer: &str,
    forwarded: Option<&str>,
    email: &str,
) -> (u16, Option<String>) {
    let mut req = Request::builder()
        .method("POST")
        .uri("/api/platform/signup")
        .header("content-type", "application/json");
    if let Some(f) = forwarded {
        req = req.header("x-forwarded-for", f);
    }
    let mut req = req
        .body(Body::from(
            json!({"email": email, "password": "correct horse battery"}).to_string(),
        ))
        .unwrap();
    req.extensions_mut().insert(axum::extract::ConnectInfo(
        peer.parse::<std::net::SocketAddr>().unwrap(),
    ));
    let resp = r.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let wait = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let _ = resp.into_body().collect().await;
    (status, wait)
}

#[tokio::test]
async fn signing_up_is_limited_to_five_an_hour_for_each_client_address() {
    let (r, _, _) = plane();
    let peer = "203.0.113.9:51000";
    for n in 0..5 {
        let (code, _) = signup_from(&r, peer, None, &format!("user{n}@example.test")).await;
        assert_eq!(code, 200, "sign-up {n}");
    }
    let (code, wait) = signup_from(&r, peer, None, "user5@example.test").await;
    assert_eq!(code, 429);
    let wait: u64 = wait.expect("a 429 says how long to wait").parse().unwrap();
    assert!((1..=3600).contains(&wait), "{wait}");
    // Another address is another visitor, and the refused one never got an account.
    let (code, _) = signup_from(&r, "203.0.113.10:51000", None, "user5@example.test").await;
    assert_eq!(code, 200);
    // Nobody can choose the bucket: without --trust-proxy the header is ignored.
    let (code, _) = signup_from(&r, peer, Some("198.51.100.77"), "user6@example.test").await;
    assert_eq!(code, 429);
}

#[tokio::test]
async fn behind_a_trusted_proxy_the_limit_follows_the_address_the_proxy_wrote() {
    let (r, p, _) = plane();
    p.set_trust_proxy(true);
    let proxy = "10.0.0.2:51000";
    for n in 0..5 {
        // The client's own line comes first; the proxy's entry is the last.
        let (code, _) = signup_from(
            &r,
            proxy,
            Some(&format!("1.2.3.{n}, 198.51.100.7")),
            &format!("user{n}@example.test"),
        )
        .await;
        assert_eq!(code, 200, "sign-up {n}");
    }
    let (code, wait) = signup_from(
        &r,
        proxy,
        Some("9.9.9.9, 198.51.100.7"),
        "user5@example.test",
    )
    .await;
    assert_eq!((code, wait.is_some()), (429, true));
    let (code, _) = signup_from(&r, proxy, Some("198.51.100.8"), "user5@example.test").await;
    assert_eq!(code, 200);
}

#[tokio::test]
async fn a_call_with_no_peer_is_not_limited_because_there_is_nothing_to_count_on() {
    let (r, _, _) = plane();
    for n in 0..7 {
        let (code, _) = send(
            &r,
            "POST",
            None,
            "/api/platform/signup",
            json!({"email": format!("user{n}@example.test"), "password": "correct horse battery"}),
        )
        .await;
        assert_eq!(code, 200, "sign-up {n}");
    }
}
