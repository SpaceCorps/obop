//! The open sign-in and the grant list of D106 over HTTP: the commands on the REST surface, and
//! a first Microsoft sign-in that makes an account and gets a working session through the real
//! router, the real `Auth` and the stand-in provider of `sso_tests` (not Entra). Synthetic
//! addresses only.

use super::*;

const CAROL_OID: &str = "0e0e0e0e-1111-2222-3333-444444444444";

#[tokio::test]
async fn open_a_first_sign_in_over_http_makes_an_administrator_from_the_list_with_a_working_session()
 {
    let w = world(true).await;
    let r = &w.router;
    let boss = first_step(r, "boss").await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let ada = first_step(r, "ada").await["token"]
        .as_str()
        .unwrap()
        .to_string();
    // A member sees none of it.
    for c in ["list", "add", "export"] {
        assert_eq!(
            post(r, Some(&ada), &format!("/api/sso_grant/{c}"), json!({}))
                .await
                .0,
            404
        );
    }
    // An administrator switches it on and keeps the list, over REST.
    let (s, b) = post(
        r,
        Some(&boss),
        "/api/sso_provider/set_open",
        json!({"auto_create": true, "allowed_domains": "example.test", "default_groups": "base.user", "trust_idp_for_admins": true}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["value"]["auto_create"], true, "{b}");
    assert_eq!(b["value"]["allowed_domains"], "example.test", "{b}");
    let (s, b) = post(
        r,
        Some(&boss),
        "/api/sso_grant/add",
        json!({"email": "carol@example.test", "groups": "platform.admin"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let (s, b) = post(r, Some(&boss), "/api/sso_grant/export", json!({})).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(
        b["value"]["csv"],
        "email,groups\ncarol@example.test,platform.admin\n"
    );
    // Carol signs in with Microsoft for the first time: an account, bound, an administrator,
    // and the session works at once.
    w.idp
        .edit(|c| c["preferred_username"] = json!("Carol@Example.test"));
    let mut jar = Jar::default();
    let back = w.sign_in(&mut jar, CAROL_OID).await;
    let ex = w.exchange(&mut jar, &code_of(&back)).await;
    assert_eq!(ex.status, 200, "{}", ex.body);
    assert_eq!(ex.json()["user"], "ms.0e0e0e0e", "{}", ex.body);
    let token = ex.json()["token"].as_str().unwrap().to_string();
    assert!(
        ex.json().get("mfa_enrolment_required").is_none(),
        "{}",
        ex.body
    );
    let p = w.auth.resolve(&token).expect("the session works");
    assert!(p.groups.contains("platform.admin") && !p.mfa_limited);
    let (s, b) = post(r, Some(&token), "/api/sso_grant/list", json!({})).await;
    assert_eq!(s, 200, "{b}");
    assert!(b.to_string().contains("ms.0e0e0e0e"), "{b}");
    // Removing the entry takes platform.admin from the live session at once.
    let (s, b) = post(
        r,
        Some(&boss),
        "/api/sso_grant/remove",
        json!({"email": "carol@example.test"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let p = w.auth.resolve(&token).expect("still signed in");
    assert!(!p.groups.contains("platform.admin") && p.groups.contains("base.user"));
    // Someone of another domain is refused like anyone else, and nothing is made.
    w.idp
        .edit(|c| c["preferred_username"] = json!("dan@elsewhere.test"));
    failed(&w.sign_in(&mut Jar::default(), BOSS_OID).await, "failed");
    assert!(
        w.events("oidc_refused")
            .iter()
            .any(|l| l.contains("elsewhere.test") && l.contains(BOSS_OID))
    );
    assert!(
        w.app
            .store
            .backend()
            .get("auth_user", "ms.0d0d0d0d")
            .unwrap()
            .is_none()
    );
    // Nothing of the provider's tokens is anywhere.
    w.assert_nowhere(CLIENT_SECRET);
    w.assert_nowhere(ACCESS_TOKEN);
    w.assert_nowhere(".eyJ");
}
