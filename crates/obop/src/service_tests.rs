//! D102 part 1 through the whole program: the commands on the three surfaces, the REST rule for a
//! service key, what an agent can and cannot do with a key, the limits and the backup. Named
//! acceptance tests are the functions below.

use crate::accounts_tests::rig;
use crate::mfa_tests::{post, send, token};
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use obop_commands::{ADMIN_GROUP, Principal, ServiceError, ServiceUse, Surface};
use serde_json::{Value as J, json};
use tower::ServiceExt;

const COMMANDS: [&str; 12] = [
    "service_account.list",
    "service_account.get",
    "service_account.add",
    "service_account.set_groups",
    "service_account.set_limits",
    "service_account.disable",
    "service_account.enable",
    "service_account.retire",
    "service_key.list",
    "service_key.issue",
    "service_key.import",
    "service_key.revoke",
];

/// A service account with `groups` and one key, made by `root` over REST. Returns the key.
pub(crate) async fn account_with_key(
    r: &axum::Router,
    root: &str,
    name: &str,
    groups: &str,
) -> String {
    let (s, b) = post(
        r,
        Some(root),
        "/api/service_account/add",
        json!({"id": name, "description": "a test", "groups": groups}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let (s, b) = post(
        r,
        Some(root),
        "/api/service_key/issue",
        json!({"account": name, "days": 30, "label": "test"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    b["value"]["key"].as_str().unwrap().to_string()
}

#[test]
fn the_service_commands_are_on_rest_mcp_and_cli() {
    let a = rig();
    let admin = Principal::user("root", &[ADMIN_GROUP]);
    for surface in [Surface::Rest, Surface::Mcp, Surface::Cli] {
        let catalog: Vec<String> = a
            .app
            .dispatcher
            .catalog(surface, &admin)
            .into_iter()
            .map(|c| c.id)
            .collect();
        for id in COMMANDS {
            assert!(catalog.iter().any(|c| c == id), "{id} on {surface:?}");
        }
    }
    // The ones that change anything need approval when an agent asks; the reads do not.
    let rest = a.app.dispatcher.catalog(Surface::Rest, &admin);
    for c in rest.iter().filter(|c| COMMANDS.contains(&c.id.as_str())) {
        let read = c.id.ends_with(".list") || c.id.ends_with(".get");
        assert_eq!(c.needs_approval, !read, "{}", c.id);
    }
    // A person without the administrator group sees none of them.
    let ada = Principal::user("ada", &["base.user"]);
    let seen = a.app.dispatcher.catalog(Surface::Rest, &ada);
    assert!(seen.iter().all(|c| !c.id.starts_with("service_")));
}

#[tokio::test]
async fn a_service_key_calls_commands_and_has_no_door_to_the_account_routes() {
    let a = rig();
    let r = &a.rig.r;
    let root = token(r, "root").await;
    let key = account_with_key(r, &root, "report", "base.user").await;
    assert!(key.starts_with("obop_svc_"));

    // It calls commands as the account, with the account's group and no other.
    let (s, b) = post(r, Some(&key), "/api/party/list", json!({})).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(
        post(r, Some(&key), "/api/lead/list", json!({})).await.0,
        404
    );
    // It is no administrator: the service commands answer as they do to anyone without the group.
    for id in [
        "service_account/list",
        "service_key/issue",
        "user_account/list",
    ] {
        let (s, _) = post(r, Some(&key), &format!("/api/{id}"), json!({})).await;
        assert!(s == 403 || s == 404, "{id}: {s}");
    }
    // 403 on the account routes, the approval route, the files; 401 on /mcp and on a wrong key.
    for (method, path) in [
        ("GET", "/api/auth/agent-tokens"),
        ("POST", "/api/auth/agent-token"),
        ("GET", "/api/auth/users"),
        ("POST", "/api/auth/password"),
        ("POST", "/api/approve/x"),
        ("GET", "/api/blobs/x"),
        ("GET", "/api/drive/status"),
    ] {
        let (s, b) = send(r, method, Some(&key), path, json!({})).await;
        assert_eq!(s, 403, "{method} {path}: {b}");
        assert_eq!(b["code"], "service_account", "{path}");
    }
    assert_eq!(post(r, Some(&key), "/mcp", json!({})).await.0, 401);
    assert_eq!(
        post(r, Some("obop_svc_not_a_key"), "/api/party/list", json!({}))
            .await
            .0,
        401
    );
    // The key is no password: it signs nobody in.
    let (s, _) = post(
        r,
        None,
        "/api/auth/login",
        json!({"username": "service:report", "password": key}),
    )
    .await;
    assert_eq!(s, 401);
    // The list of keys shows an id and never the key.
    let (s, b) = post(r, Some(&root), "/api/service_key/list", json!({})).await;
    assert_eq!(s, 200, "{b}");
    assert!(!b.to_string().contains(&key["obop_svc_".len()..]));
    assert_eq!(b["value"][0]["account"], "report");
    assert_eq!(b["value"][0]["status"], "live");
    // Revoking stops it at once on the next request.
    let id = b["value"][0]["id"].as_str().unwrap().to_string();
    let (s, b) = post(
        r,
        Some(&root),
        "/api/service_key/revoke",
        json!({"account": "report", "id": id}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(
        post(r, Some(&key), "/api/party/list", json!({})).await.0,
        401
    );
}

/// The lines of the security log of one kind, read as the administrator.
async fn log_of(r: &axum::Router, root: &str, kind: &str) -> Vec<J> {
    let (s, b) = post(
        r,
        Some(root),
        "/api/security_event/list",
        json!({"limit": 200}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    b["value"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == kind)
        .cloned()
        .collect()
}

#[tokio::test]
async fn a_service_key_is_403_on_every_auth_route() {
    let a = rig();
    let r = &a.rig.r;
    let root = token(r, "root").await;
    let key = account_with_key(r, &root, "report", "base.user").await;
    // Every route under /api/auth that asks for a bearer token of a person, with the ids a path
    // takes filled in. A route that is not mounted in this rig would answer 404 and fail here.
    let routes = [
        ("GET", "/api/auth/groups"),
        ("POST", "/api/auth/users"),
        ("POST", "/api/auth/users/x/groups"),
        ("POST", "/api/auth/users/x/offboard"),
        ("POST", "/api/auth/password"),
        ("POST", "/api/auth/agent-token"),
        ("GET", "/api/auth/agent-tokens"),
        ("POST", "/api/auth/agent-tokens/x/revoke"),
        ("GET", "/api/auth/oauth/grants"),
        ("POST", "/api/auth/oauth/grants/x/revoke"),
        ("GET", "/api/auth/mfa"),
        ("POST", "/api/auth/mfa/begin"),
        ("POST", "/api/auth/mfa/confirm"),
        ("POST", "/api/auth/mfa/disable"),
        ("POST", "/api/auth/mfa/recovery"),
        ("POST", "/api/auth/mfa/reset"),
        ("GET", "/api/auth/passkeys"),
        ("POST", "/api/auth/passkeys/register/options"),
        ("POST", "/api/auth/passkeys/register/finish"),
        ("POST", "/api/auth/passkeys/passwordless"),
        ("POST", "/api/auth/passkeys/proof/options"),
        ("POST", "/api/auth/passkeys/proof"),
        ("POST", "/api/auth/passkeys/x/rename"),
        ("POST", "/api/auth/passkeys/x/remove"),
    ];
    for (method, path) in routes {
        let (s, b) = send(r, method, Some(&key), path, json!({})).await;
        assert_eq!(s, 403, "{method} {path}: {b}");
        assert_eq!(b["code"], "service_account", "{method} {path}");
    }
}

#[tokio::test]
async fn a_key_at_a_door_that_is_not_for_it_is_logged_and_counted() {
    let a = rig();
    let r = &a.rig.r;
    let root = token(r, "root").await;
    let key = account_with_key(r, &root, "report", "base.user").await;
    let (s, b) = post(
        r,
        Some(&root),
        "/api/service_account/set_limits",
        json!({"id": "report", "per_minute": 3}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    // A live key at the account routes (a plain route and a two-factor route) is refused and
    // logged, once for the key and the reason, and each call counts against the account.
    assert_eq!(
        send(r, "GET", Some(&key), "/api/auth/users", json!({}))
            .await
            .0,
        403
    );
    assert_eq!(
        send(r, "GET", Some(&key), "/api/auth/mfa", json!({}))
            .await
            .0,
        403
    );
    assert_eq!(
        send(r, "GET", Some(&key), "/api/blobs/x", json!({}))
            .await
            .0,
        403
    );
    let refused = log_of(r, &root, "service_key_refused").await;
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(
        refused[0]["detail"]
            .as_str()
            .unwrap()
            .contains("wrong door")
    );
    assert!(!refused[0].to_string().contains(&key["obop_svc_".len()..]));
    // The account spent its three calls a minute on those: the fourth call is limited, at any door.
    assert_eq!(
        send(r, "GET", Some(&key), "/api/auth/users", json!({}))
            .await
            .0,
        429
    );
    assert_eq!(
        post(r, Some(&key), "/api/party/list", json!({})).await.0,
        429
    );
    // A revoked key at the same routes is 401, and the log says it was revoked.
    let (_, keys) = post(r, Some(&root), "/api/service_key/list", json!({})).await;
    let id = keys["value"][0]["id"].as_str().unwrap().to_string();
    let (s, b) = post(
        r,
        Some(&root),
        "/api/service_key/revoke",
        json!({"account": "report", "id": id}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(
        send(r, "GET", Some(&key), "/api/auth/users", json!({}))
            .await
            .0,
        401
    );
    assert_eq!(
        send(r, "GET", Some(&key), "/api/auth/mfa", json!({}))
            .await
            .0,
        401
    );
    let refused = log_of(r, &root, "service_key_refused").await;
    assert!(
        refused
            .iter()
            .any(|e| e["detail"].as_str().unwrap().contains("revoked")),
        "{refused:?}"
    );
}

#[tokio::test]
async fn an_agent_can_only_propose_a_key_and_never_sees_it() {
    let a = rig();
    let r = &a.rig.r;
    let root = token(r, "root").await;
    let (s, b) = post(
        r,
        Some(&root),
        "/api/auth/agent-token",
        json!({"scopes": ["platform.admin"], "label": "helper"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let agent = b["token"].as_str().unwrap().to_string();
    // The agent proposes the account and the key: nothing is made until a person approves.
    let (s, b) = post(
        r,
        Some(&agent),
        "/api/service_account/add",
        json!({"id": "proposed", "groups": "base.user"}),
    )
    .await;
    assert_eq!(s, 202, "{b}");
    let (s, b) = post(r, Some(&root), "/api/service_account/list", json!({})).await;
    assert_eq!((s, b["value"].as_array().unwrap().len()), (200, 0));
    // Make it for real as the person, then let the agent propose the key.
    let (s, _) = post(
        r,
        Some(&root),
        "/api/service_account/add",
        json!({"id": "proposed", "groups": "base.user"}),
    )
    .await;
    assert_eq!(s, 200);
    let (s, proposal) = post(
        r,
        Some(&agent),
        "/api/service_key/issue",
        json!({"account": "proposed", "days": 10}),
    )
    .await;
    assert_eq!(s, 202, "{proposal}");
    let plan_id = proposal["plan_id"].as_str().unwrap().to_string();
    assert!(!proposal.to_string().contains("obop_svc_"));
    // Nothing exists yet.
    let (_, keys) = post(r, Some(&root), "/api/service_key/list", json!({})).await;
    assert_eq!(keys["value"].as_array().unwrap().len(), 0);
    // The person approves and is the one who sees the key, once.
    let (s, done) = post(
        r,
        Some(&root),
        &format!("/api/approve/{plan_id}"),
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{done}");
    let key = done["value"]["key"].as_str().unwrap().to_string();
    assert!(key.starts_with("obop_svc_"));
    assert_eq!(
        post(r, Some(&key), "/api/party/list", json!({})).await.0,
        200
    );
    // The agent cannot read it back, and the list never has it.
    let (_, listed) = post(r, Some(&agent), "/api/service_key/list", json!({})).await;
    assert!(!listed.to_string().contains(&key["obop_svc_".len()..]));
    let (_, listed) = post(r, Some(&root), "/api/service_key/list", json!({})).await;
    assert!(!listed.to_string().contains(&key["obop_svc_".len()..]));
    // A key is not in the security log either, and the log names the approver.
    let (_, log) = post(
        r,
        Some(&root),
        "/api/security_event/list",
        json!({"limit": 200}),
    )
    .await;
    assert!(!log.to_string().contains(&key["obop_svc_".len()..]));
    let issued: Vec<&J> = log["value"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "service_key_issued")
        .collect();
    assert_eq!(issued.len(), 1);
    assert_eq!(issued[0]["user"], "service:proposed");
    assert!(
        issued[0]["detail"]
            .as_str()
            .unwrap()
            .contains("approved by root")
    );
}

#[tokio::test]
async fn a_command_that_needs_approval_is_refused_for_a_service() {
    let a = rig();
    let r = &a.rig.r;
    let root = token(r, "root").await;
    let key = account_with_key(r, &root, "eraser", "base.user,privacy.officer").await;
    let (_, parties) = post(r, Some(&root), "/api/party/list", json!({})).await;
    let id = parties["value"][0]["id"].as_str().unwrap().to_string();
    let before = parties["value"][0].clone();
    let (s, b) = post(r, Some(&key), "/api/party/erase", json!({"id": id})).await;
    assert!(s == 403 || s == 404, "{s} {b}");
    assert!(
        b.get("plan_id").is_none(),
        "no plan is made for a service: {b}"
    );
    // The party is as it was.
    let (_, after) = post(r, Some(&root), "/api/party/get", json!({"id": id})).await;
    assert_eq!(after["value"]["name"], before["name"]);
}

#[tokio::test]
async fn the_bulk_limit_of_a_service_is_its_accounts_own() {
    let a = rig();
    let r = &a.rig.r;
    let root = token(r, "root").await;
    let one = account_with_key(r, &root, "one", "base.user").await;
    let none = account_with_key(r, &root, "none", "base.user").await;
    for (name, limit) in [("one", 1), ("none", 0)] {
        let (s, b) = post(
            r,
            Some(&root),
            "/api/service_account/set_limits",
            json!({"id": name, "bulk_per_minute": limit}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        assert_eq!(b["value"]["bulk_per_minute"], limit);
    }
    let rows = |n: &str| json!({"rows": [{"name": format!("Bulk {n}")}]});
    let (s, b) = post(r, Some(&one), "/api/party/bulk_create", rows("a")).await;
    assert_eq!(s, 200, "{b}");
    let (s, b) = post(r, Some(&one), "/api/party/bulk_create", rows("b")).await;
    assert_eq!(s, 429, "the second call in a minute: {b}");
    let (s, b) = post(r, Some(&none), "/api/party/bulk_create", rows("c")).await;
    assert_eq!(s, 429, "no bulk call at all: {b}");
    // A person keeps the instance's own number.
    let (s, b) = post(r, Some(&root), "/api/party/bulk_create", rows("d")).await;
    assert_eq!(s, 200, "{b}");
}

#[tokio::test]
async fn a_limited_key_answers_429_with_retry_after() {
    let a = rig();
    let r = &a.rig.r;
    let root = token(r, "root").await;
    let key = account_with_key(r, &root, "slow", "base.user").await;
    let (s, b) = post(
        r,
        Some(&root),
        "/api/service_account/set_limits",
        json!({"id": "slow", "per_minute": 2}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    for _ in 0..2 {
        assert_eq!(
            post(r, Some(&key), "/api/party/list", json!({})).await.0,
            200
        );
    }
    let resp = r
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/party/list")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {key}"))
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 429);
    let wait: u64 = resp
        .headers()
        .get("retry-after")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=60).contains(&wait), "{wait}");
    let body: J =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["code"], "rate_limited");
    // The other callers are not slowed: a person has no such limit.
    assert_eq!(
        post(r, Some(&root), "/api/party/list", json!({})).await.0,
        200
    );
}

#[tokio::test]
async fn the_service_tables_are_internal_and_in_a_backup() {
    let a = rig();
    let r = &a.rig.r;
    let root = token(r, "root").await;
    let key = account_with_key(r, &root, "kept", "base.user").await;
    // No generated command reaches the tables, whoever asks.
    for model in ["auth_service", "auth_token"] {
        assert_eq!(
            post(r, Some(&root), &format!("/api/{model}/list"), json!({}))
                .await
                .0,
            404,
            "{model}"
        );
    }
    // Take the whole store out and put it into another: the account and the key come with it.
    let b = a.app.store.backend();
    let mut rows = Vec::new();
    b.export(100, &mut |batch| {
        rows.extend(batch.iter().cloned());
        Ok(())
    })
    .unwrap();
    assert!(
        rows.iter()
            .any(|(m, id, _)| m == "auth_service" && id == "kept")
    );
    let copy = obop_storage::open("memory:").unwrap();
    let mut feed = Some(rows);
    copy.import(true, &mut || Ok(feed.take())).unwrap();
    let restored = obop_auth::Auth::with_test_params(copy);
    let p = restored.resolve_service(&key, ServiceUse::CORE).unwrap();
    assert_eq!(p.id, "service:kept");
    assert!(p.allows("base.user"));
    assert_eq!(
        restored.resolve_service("obop_svc_nothing", ServiceUse::CORE),
        Err(ServiceError::Unknown)
    );
}

#[test]
fn the_hash_tool_reads_a_pipe_and_refuses_a_terminal() {
    let key = format!("obop_svc_{}", "0123456789abcdef".repeat(4));
    let line = crate::service_key_line(
        &mut std::io::Cursor::new(format!(
            "{key}
"
        )),
        false,
    )
    .unwrap();
    assert!(line.starts_with("obop-key-hash-v1:"), "{line}");
    assert!(!line.contains(&key));
    // A terminal is refused before anything is read, and the answer does not hold the key.
    let mut input = std::io::Cursor::new(format!(
        "{key}
"
    ));
    let e = crate::service_key_line(&mut input, true).unwrap_err();
    assert!(e.contains("pipe it in") && !e.contains(&key), "{e}");
    assert_eq!(input.position(), 0, "nothing was read");
    // A short key is refused and the refusal does not repeat it.
    let e = crate::service_key_line(
        &mut std::io::Cursor::new(
            "short
",
        ),
        false,
    )
    .unwrap_err();
    assert!(
        !e.contains(
            "short
"
        ),
        "{e}"
    );
}
