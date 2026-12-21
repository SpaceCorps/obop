//! D107: one instance with more than one public address (`OBOP_EXTRA_PUBLIC_URLS`). The Microsoft
//! round trip of the back office is the case that matters: it must come back to the host it went out
//! from, because the cookie of the flow is kept for that host, and it must not depend on the proxy
//! having said `X-Forwarded-Proto`. The tests drive the real router with the stand-in provider of
//! `sso_tests`; `Host` is the only thing that differs between the requests.

use super::*;
use obop_http::mcp::McpConfig;

const MAIN: &str = "https://app.test";
const EXTRA: &str = "https://admin.test";

async fn two_addresses() -> World {
    let mcp = McpConfig {
        public_url: Some(MAIN.into()),
        extra_public_urls: vec![EXTRA.into()],
        ..McpConfig::default()
    };
    // The requests of these tests carry no `X-Forwarded-Proto`: the case of a platform whose edge
    // does not send it.
    world_full(
        App::new(),
        true,
        AuthConfig::insecure_dev(),
        Some("/admin"),
        Some(mcp),
    )
    .await
}

/// The whole round trip as one browser at `host`: start, "Microsoft" says yes, callback, exchange.
/// Returns the address the provider was told to come back to and where the callback sent the browser.
async fn round_trip(w: &World, host: &str, extra: &[(&str, &str)]) -> (String, String, String) {
    let mut jar = Jar::default();
    let s = w
        .send_to(host, "GET", "/api/auth/oidc/start", &jar, None, extra)
        .await;
    assert_eq!(s.status, 303, "{}", s.body);
    jar.absorb(&s);
    let cookie = s.all("set-cookie")[0].to_string();
    let redirect_uri = pairs(s.location().split_once('?').unwrap().1)["redirect_uri"].clone();
    let uri = w.idp.authorize(&s.location(), ADA_OID);
    let back = w.send_to(host, "GET", &uri, &jar, None, extra).await;
    jar.absorb(&back);
    (redirect_uri, back.location(), cookie)
}

#[tokio::test]
async fn flow_a_declared_host_comes_back_to_itself_with_no_forwarded_protocol() {
    let w = two_addresses().await;
    let (redirect_uri, back, cookie) = round_trip(&w, "admin.test", &[]).await;
    assert_eq!(
        redirect_uri, CALLBACK_EXTRA,
        "the address it was declared with"
    );
    assert!(
        cookie.contains("; Secure") && cookie.contains("HttpOnly"),
        "{cookie}"
    );
    assert!(back.starts_with("/admin/#oidc="), "{back}");
}

#[tokio::test]
async fn flow_the_main_host_and_every_other_host_keep_the_main_address() {
    let w = two_addresses().await;
    let (redirect_uri, back, cookie) = round_trip(&w, "app.test", &[]).await;
    assert_eq!(redirect_uri, CALLBACK_MAIN);
    assert!(cookie.contains("; Secure"), "{cookie}");
    assert!(back.starts_with("/admin/#oidc="), "{back}");
    // A host nobody declared, with a forwarded host and protocol that name the declared one: the
    // request does not choose; it gets the main address.
    let forged = [
        ("x-forwarded-host", "admin.test"),
        ("x-forwarded-proto", "http"),
    ];
    let (redirect_uri, _, _) = round_trip(&w, "evil.test", &forged).await;
    assert_eq!(redirect_uri, CALLBACK_MAIN);
    // Not the same host in another spelling either.
    for host in ["admin.test.", "admin.test:443", "xadmin.test"] {
        let (redirect_uri, _, _) = round_trip(&w, host, &[]).await;
        assert_eq!(redirect_uri, CALLBACK_MAIN, "Host {host}");
    }
}

#[tokio::test]
async fn flow_a_declared_host_signs_in_end_to_end() {
    let w = two_addresses().await;
    let mut jar = Jar::default();
    let s = w
        .send_to("admin.test", "GET", "/api/auth/oidc/start", &jar, None, &[])
        .await;
    jar.absorb(&s);
    let uri = w.idp.authorize(&s.location(), ADA_OID);
    let back = w.send_to("admin.test", "GET", &uri, &jar, None, &[]).await;
    jar.absorb(&back);
    let l = back.location();
    let code = l
        .strip_prefix("/admin/#oidc=")
        .unwrap_or_else(|| panic!("{l}"))
        .to_string();
    let x = w.exchange(&mut jar, &code).await;
    assert_eq!(x.status, 200, "{}", x.body);
    assert!(x.body.contains("token"), "a session came back");
}

#[tokio::test]
async fn failures_a_flow_begun_in_one_browser_does_not_finish_in_another() {
    let w = two_addresses().await;
    let jar = Jar::default();
    let s = w
        .send_to("admin.test", "GET", "/api/auth/oidc/start", &jar, None, &[])
        .await;
    let uri = w.idp.authorize(&s.location(), ADA_OID);
    // The callback arrives with no cookie of the flow (another host, another browser).
    let other = Jar::default();
    let back = w.send_to("app.test", "GET", &uri, &other, None, &[]).await;
    assert!(
        back.location().starts_with("/admin/#oidc_error="),
        "{}",
        back.location()
    );
}
