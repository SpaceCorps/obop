//! The connectors over HTTP (D54): the generated command API with real bearer tokens, the signed
//! webhook door, the OAuth redirect against a fake provider on loopback, and a scan of every
//! response and every stored record for the secrets that were put in.

use axum::{
    body::Body,
    http::{Method, Request},
};
use http_body_util::BodyExt;
use obop_commands::{Dispatcher, Store};
use obop_connectors::catalog::{OAuthDef, providers};
use obop_connectors::webhook;
use obop_connectors::{Config, Runtime, SecretBox};
use serde_json::{Value as J, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

use crate::app::DevAuth;

const HOOK_SECRET: &str = "http-test-signing-secret-0001";
const API_KEY: &str = "sk_live_http_test_key_9999";
const CLIENT_SECRET: &str = "oauth-client-secret-http-test";

struct Rig {
    router: axum::Router,
    store: Store,
    rt: Arc<Runtime>,
    seen: Mutex<Vec<String>>,
}

struct Resp {
    status: u16,
    body: String,
}

impl Resp {
    fn json(&self) -> J {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("not JSON: {}", self.body))
    }
}

/// The brand an instance of the rig has (docs/spec/branding.md, slice S1d). The rig of the plain
/// tests builds its dispatcher with no `register_admin`, so its reader is inert and could never see a
/// row; the rig of the brand tests installs a real one and writes the row the way it is written.
#[derive(Clone)]
enum BrandRow<'a> {
    /// A reader over the store and no row: an instance that sets nothing.
    NoRow,
    /// The row `instance_brand.configure` writes for these fields.
    Configured(&'a [(&'a str, &'a str)]),
    /// A row put into the store as it is, whatever it holds: written around the command.
    Around(&'a [(&'a str, J)]),
}

fn rig_with(extra: Vec<obop_connectors::Provider>) -> Rig {
    rig_with_brand(extra, None)
}

fn rig_with_brand(extra: Vec<obop_connectors::Provider>, row: Option<BrandRow<'_>>) -> Rig {
    rig_over(Store::new(), extra, row)
}

/// The rig over a store the caller made (one whose reads can be refused, say).
fn rig_over(store: Store, extra: Vec<obop_connectors::Provider>, row: Option<BrandRow<'_>>) -> Rig {
    let d = Arc::new(Dispatcher::new());
    if let Some(row) = row {
        let reader = d.install_brand(store.backend());
        match row {
            BrandRow::NoRow => {}
            BrandRow::Configured(fields) => {
                let supplied = fields
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect();
                obop_commands::brand::apply(
                    &*store.backend(),
                    Some(&reader),
                    "operator",
                    &obop_commands::brand::Action::Configure(supplied),
                    false,
                )
                .unwrap_or_else(|e| panic!("the brand was refused: {e}"));
            }
            BrandRow::Around(fields) => store
                .backend()
                .apply_checked(&[obop_storage::Op::Put {
                    model: obop_commands::brand::MODEL.into(),
                    id: obop_commands::brand::ROW_ID.into(),
                    fields: fields
                        .iter()
                        .map(|(k, v)| (k.to_string(), v.clone()))
                        .collect(),
                }])
                .unwrap(),
        }
    }
    base::register(&d, &store);
    crm::register(&d, &store);
    let mut all = providers();
    all.extend(extra);
    let rt = Runtime::with_providers(
        store.backend(),
        d.clone(),
        SecretBox::for_tests(),
        Config {
            allow_loopback: true,
            public_url: Some("http://127.0.0.1:8080".into()),
            ..Config::default()
        },
        all,
        None,
    );
    connectors::register(&d, &store, &rt);
    base::seed(&store);
    let state = obop_http::HttpState::new(d, Arc::new(DevAuth::stock()));
    state.set_connectors(rt.clone());
    Rig {
        router: obop_http::router(state, None),
        store,
        rt,
        seen: Mutex::new(Vec::new()),
    }
}

fn rig() -> Rig {
    rig_with(vec![])
}

impl Rig {
    async fn send(&self, req: Request<Body>) -> Resp {
        let resp = self.router.clone().oneshot(req).await.unwrap();
        let status = resp.status().as_u16();
        let body = String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes())
            .to_string();
        self.seen.lock().unwrap().push(body.clone());
        Resp { status, body }
    }

    async fn api(&self, token: &str, cmd: &str, body: J) -> Resp {
        let (m, c) = cmd.split_once('.').unwrap();
        self.send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/{m}/{c}"))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
    }

    async fn ok(&self, token: &str, cmd: &str, body: J) -> J {
        let r = self.api(token, cmd, body).await;
        assert_eq!(r.status, 200, "{cmd}: {}", r.body);
        r.json()["value"].clone()
    }

    async fn hook(&self, id: &str, headers: &[(&str, String)], body: &[u8]) -> Resp {
        let mut b = Request::builder()
            .method(Method::POST)
            .uri(format!("/hooks/in/{id}"));
        for (k, v) in headers {
            b = b.header(*k, v);
        }
        self.send(b.body(Body::from(body.to_vec())).unwrap()).await
    }

    /// Every response so far and every stored record must be free of the secrets.
    fn assert_no_plaintext_secrets(&self, secrets: &[&str]) {
        for body in self.seen.lock().unwrap().iter() {
            for s in secrets {
                assert!(!body.contains(s), "{s} appeared in a response: {body}");
            }
        }
        let backend = self.store.backend();
        for table in [
            "connection",
            "consent",
            "provider_policy",
            "sync_run",
            "data_flow_log",
            "egress_policy",
            "connector_pseudonym",
            "connector_vault",
            "connector_extmap",
            "connector_origin",
            "connector_seen",
            "connector_oauth_state",
            "connector_key",
        ] {
            for (id, f) in backend.list(table).unwrap_or_default() {
                let text = serde_json::to_string(&f).unwrap();
                if table == "connector_key" {
                    continue; // the key of a database that has no OBOP_SECRET_KEY, by design
                }
                for s in secrets {
                    assert!(!text.contains(s), "{s} is stored in clear in {table} {id}");
                }
            }
        }
    }
}

fn signed(secret: &str, id: &str, ts: u64, body: &[u8]) -> Vec<(&'static str, String)> {
    vec![
        ("webhook-id", id.into()),
        ("webhook-timestamp", ts.to_string()),
        (
            "webhook-signature",
            webhook::sign_standard(secret, id, ts, body),
        ),
    ]
}

fn now() -> u64 {
    obop_connectors::util::now()
}

async fn enable(r: &Rig, provider: &str, extra: J) {
    let mut v =
        json!({"provider": provider, "enabled": true, "users_may_use": true, "dpa_recorded": true});
    v.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    r.ok("dev-admin", "provider_policy.create", v).await;
}

#[tokio::test]
async fn the_command_api_scopes_records_to_their_owner_and_holds_agents_to_proposals() {
    let r = rig();
    enable(&r, "webhook_out", json!({})).await;
    // Unauthenticated callers get nothing.
    let anon = r
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/connection/list")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await;
    assert_eq!(anon.status, 401);
    let make = |name: &str| {
        json!({"name": name, "provider": "webhook_out",
        "config": json!({"url": "http://127.0.0.1:9/hook"}).to_string(),
        "credentials": json!({"signing_secret": HOOK_SECRET}).to_string(),
        "field_allowlist": json!({"party": ["name"]}).to_string()})
    };
    let mine = r.ok("dev-sales", "connection.create", make("mine")).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let theirs = r
        .ok("dev-admin", "connection.create", make("admin's"))
        .await["id"]
        .as_str()
        .unwrap()
        .to_string();
    // dev-sales sees its own; dev-admin sees both; neither sees a credential.
    let list = r.ok("dev-sales", "connection.list", json!({})).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["id"], mine.as_str());
    assert_eq!(
        r.ok("dev-admin", "connection.list", json!({}))
            .await
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let other = r
        .api("dev-sales", "connection.get", json!({"id": theirs}))
        .await;
    assert_eq!(other.status, 400);
    assert_eq!(other.json()["error"], format!("no connection {theirs}"));
    // Credentials are denied fields in every reply, not values.
    let got = r
        .api("dev-sales", "connection.get", json!({"id": mine}))
        .await;
    assert!(
        got.json()["denied"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d == "connection.credentials")
    );
    assert!(got.json()["value"].get("credentials").is_none());
    // The agent token proposes; nothing happens until a human approves.
    let c = r
        .api("dev-agent", "connection.revoke", json!({"id": theirs}))
        .await;
    assert_eq!(c.status, 202);
    assert_eq!(c.json()["approval_required"], true);
    assert_eq!(
        r.store.field("connection", &theirs, "state"),
        Some(obop_commands::Value::text("draft"))
    );
    let plan = c.json()["plan_id"].as_str().unwrap().to_string();
    let ap = r
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/approve/{plan}"))
                .header("authorization", "Bearer dev-admin")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(ap.status, 200, "{}", ap.body);
    assert_eq!(
        r.store.field("connection", &theirs, "state"),
        Some(obop_commands::Value::text("revoked"))
    );
    // The generated metadata marks the admin-only pieces: a plain user does not see them.
    let meta = |t: &'static str| {
        let router = r.router.clone();
        async move {
            let resp = router
                .oneshot(
                    Request::builder()
                        .uri("/api/meta")
                        .header("authorization", format!("Bearer {t}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let v: J =
                serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            v["modules"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["id"] == "connectors")
                .unwrap()["models"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["name"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        }
    };
    let admin_models = meta("dev-admin").await;
    let user_models = meta("dev-sales").await;
    assert!(
        admin_models.contains(&"processing_register".to_string())
            && admin_models.contains(&"egress_policy".to_string())
    );
    assert!(
        !user_models.contains(&"processing_register".to_string())
            && !user_models.contains(&"egress_policy".to_string())
            && !user_models.contains(&"provider_policy".to_string())
    );
    assert!(
        user_models.contains(&"connection".to_string())
            && user_models.contains(&"connector_provider".to_string())
    );
    r.assert_no_plaintext_secrets(&[HOOK_SECRET]);
}

#[tokio::test]
async fn the_webhook_door_checks_the_signature_the_age_and_the_size_before_anything_else() {
    let r = rig();
    enable(&r, "webhook_in", json!({})).await;
    let c = r
        .ok("dev-admin", "connection.create", json!({
            "name": "Form", "provider": "webhook_in",
            "config": json!({"target_model": "lead", "mapping": json!({"title": "title"}).to_string()}).to_string(),
            "credentials": json!({"signing_secret": HOOK_SECRET}).to_string(),
            "field_allowlist": json!({"lead": ["title"]}).to_string()}))
        .await;
    let id = c["id"].as_str().unwrap().to_string();
    r.ok("dev-admin", "consent.create", json!({"connection": id, "purpose": "Create leads from the form", "legal_basis": "contract"})).await;
    // Not connected yet: signed requests are refused with a reason, unsigned ones are 401.
    let body = br#"{"title":"Hello"}"#;
    let ts = now();
    let res = r
        .hook(&id, &signed(HOOK_SECRET, "e1", ts, body), body)
        .await;
    assert_eq!(res.status, 403, "{}", res.body);
    r.ok("dev-admin", "connection.connect", json!({"id": id}))
        .await;
    let res = r
        .hook(&id, &signed(HOOK_SECRET, "e1", ts, body), body)
        .await;
    assert_eq!(
        (res.status, res.json()["accepted"].as_u64()),
        (202, Some(1)),
        "{}",
        res.body
    );
    assert_eq!(r.store.count("lead"), 1);
    // A replay, a wrong secret, a missing header and a stale timestamp are all the same 401.
    let replay = r
        .hook(&id, &signed(HOOK_SECRET, "e1", ts, body), body)
        .await;
    let wrong = r
        .hook(
            &id,
            &signed("another-secret-another-secret", "e2", ts, body),
            body,
        )
        .await;
    let none = r.hook(&id, &[], body).await;
    let stale = r
        .hook(&id, &signed(HOOK_SECRET, "e3", ts - 3600, body), body)
        .await;
    for x in [&replay, &wrong, &none, &stale] {
        assert_eq!(
            (x.status, x.body.as_str()),
            (401, replay.body.as_str()),
            "{}",
            x.body
        );
    }
    assert_eq!(replay.json()["error"], "invalid signature");
    assert_eq!(r.store.count("lead"), 1);
    // An unknown connection and a wrong method.
    assert_eq!(
        r.hook("nope", &signed(HOOK_SECRET, "e4", ts, body), body)
            .await
            .status,
        404
    );
    let get = r
        .send(
            Request::builder()
                .method(Method::GET)
                .uri(format!("/hooks/in/{id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(get.status, 405);
    // A body over the limit is refused before it is read as JSON.
    let big = vec![b'x'; 300 * 1024];
    assert_eq!(
        r.hook(&id, &signed(HOOK_SECRET, "e5", ts, &big), &big)
            .await
            .status,
        413
    );
    // A payload that does not map to the allowlist is a 422 with the reason, and creates nothing.
    ok_pause_and_remap(&r, &id).await;
    let body2 = br#"{"title":"x","mail":"a@b.test"}"#;
    let res = r
        .hook(&id, &signed(HOOK_SECRET, "e6", ts, body2), body2)
        .await;
    assert_eq!(res.status, 422, "{}", res.body);
    assert!(res.json()["error"].as_str().unwrap().contains("allowlist"));
    assert_eq!(r.store.count("lead"), 1);
    r.assert_no_plaintext_secrets(&[HOOK_SECRET]);
}

async fn ok_pause_and_remap(r: &Rig, id: &str) {
    r.ok("dev-admin", "connection.pause", json!({"id": id}))
        .await;
    r.ok("dev-admin", "connection.update", json!({"id": id, "config": json!({"target_model": "lead", "mapping": json!({"title": "title", "mail": "contact_email"}).to_string()}).to_string()})).await;
    r.ok("dev-admin", "connection.resume", json!({"id": id}))
        .await;
}

#[tokio::test]
async fn the_oauth_flow_runs_against_a_local_fake_provider_and_tokens_stay_sealed() {
    // The fake provider: it remembers the challenge of the code it issued and checks PKCE and the
    // client secret at the token endpoint, as a real one does.
    let codes = Arc::new(Mutex::new(HashMap::<String, String>::new()));
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let known = codes.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            // A request can arrive in several packets: read until the declared body is complete.
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = s.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let want = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if body.len() >= want {
                        break;
                    }
                }
            }
            let req = String::from_utf8_lossy(&buf).to_string();
            let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
            let f: HashMap<String, String> = url_pairs(body);
            let reply = match f.get("grant_type").map(String::as_str) {
                Some("authorization_code") => {
                    let ok = f["client_secret"] == CLIENT_SECRET
                        && f["client_id"] == "cid"
                        && known.lock().unwrap().get(&f["code"]).is_some_and(|c| {
                            *c == obop_connectors::oauth::challenge_of(&f["code_verifier"])
                        });
                    if ok {
                        r#"{"access_token":"at-1-secret","refresh_token":"rt-1-secret","expires_in":30}"#
                    } else {
                        "bad"
                    }
                }
                Some("refresh_token") if f["refresh_token"] == "rt-1-secret" => {
                    r#"{"access_token":"at-2-secret","expires_in":3600}"#
                }
                _ => "bad",
            };
            let (status, body) = if reply == "bad" {
                ("400 Bad Request", r#"{"error":"invalid_grant"}"#)
            } else {
                ("200 OK", reply)
            };
            let _ = s.write_all(format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    let mut fake = obop_connectors::catalog::provider("rest_api_pull").unwrap();
    fake.id = "fake_oauth";
    fake.name = "Fake OAuth provider";
    fake.auth_kind = "oauth2";
    fake.allowed_hosts = vec!["127.0.0.1"];
    fake.oauth = Some(OAuthDef {
        auth_url: Box::leak(format!("http://127.0.0.1:{port}/authorize").into_boxed_str()),
        token_url: Box::leak(format!("http://127.0.0.1:{port}/token").into_boxed_str()),
        scopes: "read",
        extra: &[],
    });
    let r = rig_with(vec![fake]);
    // Without the administrator's client, there is nothing to start.
    r.ok("dev-admin", "provider_policy.create", json!({"provider": "fake_oauth", "enabled": true, "users_may_use": true, "dpa_recorded": true})).await;
    let c = r
        .ok("dev-admin", "connection.create", json!({"name": "Calendar", "provider": "fake_oauth",
            "config": json!({"url": format!("http://127.0.0.1:{port}/events"), "target_model": "lead"}).to_string()}))
        .await;
    let id = c["id"].as_str().unwrap().to_string();
    let none = r
        .api("dev-admin", "connection.oauth_start", json!({"id": id}))
        .await;
    assert_eq!(none.status, 400);
    assert!(
        none.json()["error"]
            .as_str()
            .unwrap()
            .contains("client id and secret")
    );
    let pid = r.ok("dev-admin", "provider_policy.list", json!({})).await[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    r.ok(
        "dev-admin",
        "provider_policy.update",
        json!({"id": pid, "oauth_client_id": "cid", "oauth_client_secret": CLIENT_SECRET}),
    )
    .await;
    // The client secret is sealed at rest and never returned.
    let stored = r
        .store
        .backend()
        .get("provider_policy", &pid)
        .unwrap()
        .unwrap();
    assert!(
        stored["oauth_client_secret"]
            .as_str()
            .unwrap()
            .starts_with("e2.")
    );
    let pol = r
        .api("dev-admin", "provider_policy.get", json!({"id": pid}))
        .await;
    assert!(!pol.body.contains(CLIENT_SECRET) && !pol.body.contains("e2."));

    let start = r
        .ok("dev-admin", "connection.oauth_start", json!({"id": id}))
        .await;
    let url = url::Url::parse(
        serde_json::from_str::<J>(start["result"].as_str().unwrap()).unwrap()["url"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
    assert_eq!(
        (q["client_id"].as_str(), q["code_challenge_method"].as_str()),
        ("cid", "S256")
    );
    assert_eq!(q["redirect_uri"], "http://127.0.0.1:8080/oauth/callback");
    // The person agrees at the provider, which hands the browser a code bound to the challenge.
    codes
        .lock()
        .unwrap()
        .insert("code-1".into(), q["code_challenge"].clone());
    let cb = |state: &str, code: &str| {
        Request::builder()
            .uri(format!("/oauth/callback?state={state}&code={code}"))
            .body(Body::empty())
            .unwrap()
    };
    // A guessed state is refused; the real one works once.
    let bad = r.send(cb("guess", "code-1")).await;
    assert!(bad.body.contains("Not connected") && !bad.body.contains("guess"));
    let good = r.send(cb(&q["state"], "code-1")).await;
    assert!(
        good.body.contains("Connected") && !good.body.contains("at-1"),
        "{}",
        good.body
    );
    let again = r.send(cb(&q["state"], "code-1")).await;
    assert!(again.body.contains("Not connected"));
    let denied = r
        .send(
            Request::builder()
                .uri("/oauth/callback?error=access_denied&error_description=%3Cscript%3E")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert!(denied.body.contains("did not authorise") && !denied.body.contains("<script>"));
    // The tokens are sealed; the access token is refreshed when it is about to expire.
    let stored = r.store.backend().get("connection", &id).unwrap().unwrap();
    assert!(stored["oauth_tokens"].as_str().unwrap().starts_with("e2."));
    let (conn, _) = r.rt.connection(&id).unwrap();
    assert_eq!(
        r.rt.access_token(&conn).unwrap(),
        "at-2-secret",
        "30 s left is inside the refresh margin"
    );
    let (conn, _) = r.rt.connection(&id).unwrap();
    assert_eq!(r.rt.access_token(&conn).unwrap(), "at-2-secret");
    r.assert_no_plaintext_secrets(&[CLIENT_SECRET, "at-1-secret", "rt-1-secret", "at-2-secret"]);
}

fn url_pairs(s: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(s.as_bytes())
        .into_owned()
        .collect()
}

#[tokio::test]
async fn an_api_key_never_appears_in_a_response_a_log_row_or_the_database() {
    let r = rig();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let _ = s.write_all(
                b"HTTP/1.1 500 Oops\r\ncontent-length: 5\r\nconnection: close\r\n\r\nboom!",
            );
        }
    });
    enable(&r, "rest_api_pull", json!({})).await;
    let c = r
        .ok("dev-admin", "connection.create", json!({"name": "Pull", "provider": "rest_api_pull",
            "config": json!({"url": format!("http://127.0.0.1:{port}/x"), "target_model": "lead"}).to_string(),
            "credentials": json!({"api_key": API_KEY}).to_string(),
            "field_allowlist": json!({"lead": ["title"]}).to_string()}))
        .await;
    let id = c["id"].as_str().unwrap().to_string();
    r.ok("dev-admin", "consent.create", json!({"connection": id, "purpose": "Read leads from the partner", "legal_basis": "contract"})).await;
    r.ok("dev-admin", "connection.connect", json!({"id": id}))
        .await;
    let failed = r
        .api("dev-admin", "connection.sync", json!({"id": id}))
        .await;
    assert_eq!(failed.status, 400);
    assert!(failed.json()["error"].as_str().unwrap().contains("500"));
    for cmd in [
        "connection.get",
        "connection.list",
        "sync_run.list",
        "data_flow_log.list",
        "processing_register.list",
        "consent.list",
    ] {
        r.api("dev-admin", cmd, json!({"id": id})).await;
    }
    let _ = r
        .api("dev-admin", "connection.test", json!({"id": id}))
        .await;
    r.assert_no_plaintext_secrets(&[API_KEY]);
    // The hint shows at most the last four characters.
    let got = r.ok("dev-admin", "connection.get", json!({"id": id})).await;
    assert!(got["credentials_hint"].as_str().unwrap().ends_with("9999"));
}

#[tokio::test]
async fn a_flood_at_the_webhook_door_is_limited_before_any_signature_work() {
    let r = rig();
    let mut limited = 0;
    for _ in 0..260 {
        let res = r.hook("flood-target", &[], b"{}").await;
        assert!(matches!(res.status, 404 | 429), "{}", res.status);
        if res.status == 429 {
            limited += 1;
        }
    }
    assert!(limited > 0, "the door must start refusing a flood");
}

/// A minimal MCP client over the router: initialize, then call tools as the agent token.
async fn mcp(r: &Rig, body: J, session: Option<&str>) -> (u16, Option<String>, J) {
    let mut b = Request::builder()
        .method(Method::POST)
        .uri("/mcp")
        .header("host", "inst.test")
        .header("authorization", "Bearer dev-agent")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    if let Some(s) = session {
        b = b.header("mcp-session-id", s);
    }
    let resp = r
        .router
        .clone()
        .oneshot(b.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let sid = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).to_string();
    r.seen.lock().unwrap().push(text.clone());
    (status, sid, serde_json::from_str(&text).unwrap_or(J::Null))
}

#[tokio::test]
async fn agents_get_the_generated_tools_and_the_connect_family_needs_approval() {
    let r = rig();
    enable(&r, "webhook_out", json!({})).await;
    let (st, sid, _) = mcp(
        &r,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}),
        None,
    )
    .await;
    assert_eq!(st, 200);
    let sid = sid.unwrap();
    mcp(
        &r,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        Some(&sid),
    )
    .await;
    let (_, _, list) = mcp(
        &r,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        Some(&sid),
    )
    .await;
    let tools: Vec<String> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    for want in [
        "connection__create",
        "connection__connect",
        "connection__pause",
        "connection__revoke",
        "connection__sync",
        "consent__create",
        "consent__withdraw",
        "privacy_preview__render",
        "processing_register__export_csv",
        "connector_provider__list",
        "data_flow_log__search",
    ] {
        assert!(tools.iter().any(|t| t == want), "{want} is generated");
    }
    // Generated, not hand-written: no tool exists for the engine internals or the secret tables.
    assert!(
        !tools.iter().any(|t| t.contains("vault")
            || t.contains("pseudonym")
            || t.contains("oauth_callback"))
    );
    // Create a connection through the tool: the credentials go in, never out.
    let (_, _, made) = mcp(
        &r,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"connection__create","arguments":{
            "name":"Agent hook","provider":"webhook_out",
            "credentials": json!({"signing_secret": HOOK_SECRET}).to_string(),
            "config": json!({"url":"http://127.0.0.1:9/hook"}).to_string(),
            "field_allowlist": json!({"party":["name"]}).to_string()}}}),
        Some(&sid),
    )
    .await;
    assert_ne!(made["result"]["isError"], true, "{made}");
    let id = made["result"]["structuredContent"]["value"]["id"]
        .as_str()
        .or_else(|| made["result"]["structuredContent"]["id"].as_str())
        .unwrap_or_else(|| panic!("{made}"))
        .to_string();
    // Connecting is only a proposal for an agent.
    let (_, _, c) = mcp(
        &r,
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"connection__connect","arguments":{"id":id}}}),
        Some(&sid),
    )
    .await;
    assert_eq!(
        c["result"]["structuredContent"]["status"], "approval_required",
        "{c}"
    );
    assert_eq!(
        r.store.field("connection", &id, "state"),
        Some(obop_commands::Value::text("draft"))
    );
    // Reading it back shows the field as withheld, never its value.
    let (_, _, got) = mcp(
        &r,
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"connection__get","arguments":{"id":id}}}),
        Some(&sid),
    )
    .await;
    assert!(
        got.to_string().contains("connection.credentials"),
        "named as withheld: {got}"
    );
    r.assert_no_plaintext_secrets(&[HOOK_SECRET]);
}

#[tokio::test]
async fn the_purge_command_applies_retention_to_a_real_database() {
    let path = obop_storage::testing::TempPath::new("obop-connectors-purge");
    let url = path.url();
    {
        let store = Store::open(&url).unwrap();
        let b = store.backend();
        let old = obop_connectors::util::iso(now() - 400 * 86_400);
        let fresh = obop_connectors::util::iso(now());
        for (id, at) in [("old", &old), ("new", &fresh)] {
            b.insert(
                "data_flow_log",
                id,
                json!({"connection": "gone", "at": at, "outcome": "released"})
                    .as_object()
                    .unwrap(),
            )
            .unwrap();
            b.insert(
                "sync_run",
                id,
                json!({"connection": "gone", "started_at": at, "status": "succeeded"})
                    .as_object()
                    .unwrap(),
            )
            .unwrap();
        }
    }
    let opts = crate::Opts {
        db: Some(url.clone()),
        token: None,
        demo: false,
        dev_auth: false,
        public_site: false,
        trust_proxy: false,
        admin_prefix: "/admin".into(),
        build: crate::Build::stock(),
    };
    assert!(crate::connectors_purge(&opts).is_ok());
    let b = Store::open(&url).unwrap().backend();
    assert!(
        b.get("data_flow_log", "old").unwrap().is_none()
            && b.get("data_flow_log", "new").unwrap().is_some()
    );
    assert!(
        b.get("sync_run", "old").unwrap().is_none() && b.get("sync_run", "new").unwrap().is_some()
    );
}

// ---- Golden pins of the return page (S1a-0 of the branding work) -------------------------------

use crate::pin;

/// The whole answer of `GET uri` on the rig's router: status, headers and body, as one text.
async fn answer_of(r: &Rig, uri: &str) -> String {
    let req = Request::builder().uri(uri).body(Body::empty()).unwrap();
    pin::answer(r.router.clone().oneshot(req).await.unwrap()).await
}

/// A provider on loopback whose token endpoint hands tokens to any code: the return page does not
/// depend on them, only on whether the exchange worked.
struct FakeOauth {
    stop: Arc<std::sync::atomic::AtomicBool>,
    port: u16,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Ends the listener thread when the test ends, by a pass or by a failed pin alike: it sets the
/// flag, wakes the blocked `accept` with one connection and joins the thread.
impl Drop for FakeOauth {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The catalogue entry of the fake provider, and the guard of its listener.
fn fake_oauth() -> (obop_connectors::Provider, FakeOauth) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopped = stop.clone();
    let listener = std::thread::spawn(move || {
        for s in l.incoming() {
            if stopped.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let Ok(mut s) = s else { break };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = s.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let want = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if body.len() >= want {
                        break;
                    }
                }
            }
            let body = r#"{"access_token":"at-pin-secret","refresh_token":"rt-pin-secret","expires_in":3600}"#;
            let _ = s.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    let mut fake = obop_connectors::catalog::provider("rest_api_pull").unwrap();
    fake.id = "fake_oauth";
    fake.name = "Fake OAuth provider";
    fake.auth_kind = "oauth2";
    fake.allowed_hosts = vec!["127.0.0.1"];
    fake.oauth = Some(OAuthDef {
        auth_url: Box::leak(format!("http://127.0.0.1:{port}/authorize").into_boxed_str()),
        token_url: Box::leak(format!("http://127.0.0.1:{port}/token").into_boxed_str()),
        scopes: "read",
        extra: &[],
    });
    (
        fake,
        FakeOauth {
            stop,
            port,
            thread: Some(listener),
        },
    )
}

/// The administrator's steps up to the provider's link on the rig: a policy with a client, a
/// connection, the start of the authorization. Returns the `state` of the link, which a callback
/// with any code turns into "Connected".
async fn start_fake_connection(r: &Rig, port: u16) -> String {
    r.ok(
        "dev-admin",
        "provider_policy.create",
        json!({"provider": "fake_oauth", "enabled": true, "users_may_use": true,
               "dpa_recorded": true, "oauth_client_id": "cid", "oauth_client_secret": CLIENT_SECRET}),
    )
    .await;
    let c = r
        .ok("dev-admin", "connection.create", json!({"name": "Calendar", "provider": "fake_oauth",
            "config": json!({"url": format!("http://127.0.0.1:{port}/events"), "target_model": "lead"}).to_string()}))
        .await;
    let id = c["id"].as_str().unwrap().to_string();
    let start = r
        .ok("dev-admin", "connection.oauth_start", json!({"id": id}))
        .await;
    let url = url::Url::parse(
        serde_json::from_str::<J>(start["result"].as_str().unwrap()).unwrap()["url"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    url_pairs(url.query().unwrap())["state"].clone()
}

/// K19: a connection revoked while its OAuth flow is open gets no tokens. The revocation ends the
/// pending flow, so the callback finds no state; and a callback that already holds the connection
/// when it is revoked refuses to store what the provider answered.
#[tokio::test]
async fn a_revoked_connection_gets_no_tokens_from_a_flow_that_was_open() {
    let (fake, end) = fake_oauth();
    let r = rig_with(vec![fake]);
    let state = start_fake_connection(&r, end.port).await;
    let b = r.store.backend();
    let (id, _) = b
        .list("connection")
        .unwrap()
        .into_iter()
        .find(|(_, f)| f["provider"] == "fake_oauth")
        .unwrap();
    assert_eq!(
        b.find("connector_oauth_state", "connection", &J::from(id.as_str()))
            .unwrap()
            .len(),
        1,
        "the flow is open"
    );
    r.ok("dev-admin", "connection.revoke", json!({"id": id}))
        .await;
    assert!(
        b.find("connector_oauth_state", "connection", &J::from(id.as_str()))
            .unwrap()
            .is_empty(),
        "the revocation ended the flow"
    );
    let _ = answer_of(&r, &format!("/oauth/callback?state={state}&code=code-1")).await;
    let stored = b.get("connection", &id).unwrap().unwrap();
    assert_eq!(
        stored["oauth_tokens"], "",
        "no tokens on a revoked connection"
    );
    // The callback that loaded the connection before it was revoked: the write is refused.
    let (c, _) = r.rt.connection(&id).unwrap();
    let tokens = obop_connectors::oauth::Tokens::from_json(&json!({
        "access_token": "a", "refresh_token": "r", "expires_at": 4_000_000_000u64
    }))
    .unwrap();
    let e = r.rt.store_tokens(&c, &tokens).unwrap_err();
    assert!(e.contains("revoked"), "{e}");
    assert_eq!(
        b.get("connection", &id).unwrap().unwrap()["oauth_tokens"],
        ""
    );
}

/// `GET /oauth/callback` answers with one page in five ways (`page()` in `obop-http`'s
/// `connectors.rs`): the provider said no, the account is connected (to Google Drive or to any
/// other connection), the answer could not be completed, and the bare address. This pins four of
/// them, each with its status, headers and body; the Drive one is pinned in `drive_admin_tests`,
/// which has the fake Google it needs. They are what an instance with no brand sends today.
#[tokio::test]
async fn pins_the_return_page_of_the_oauth_callback_as_an_instance_with_no_brand_sends_it() {
    let (fake, end) = fake_oauth();
    let r = rig_with(vec![fake]);
    let state = start_fake_connection(&r, end.port).await;

    let mut now = Vec::new();
    let mut add = |name: &str, answer: String| now.push((name.to_string(), pin::sha(&answer)));
    add(
        "denied",
        answer_of(
            &r,
            "/oauth/callback?error=access_denied&error_description=%3Cscript%3E",
        )
        .await,
    );
    add(
        "failed",
        answer_of(&r, "/oauth/callback?state=guess&code=code-1").await,
    );
    add("bare", answer_of(&r, "/oauth/callback").await);
    add(
        "connected_other",
        answer_of(&r, &format!("/oauth/callback?state={state}&code=code-1")).await,
    );
    pin::check("CONNECTOR_RETURN_PINS", CONNECTOR_RETURN_PINS, &now);
}

// Printed by `OBOP_PRINT_PINS=1` on origin/main 12a59a79 and pasted here.
#[rustfmt::skip]
const CONNECTOR_RETURN_PINS: &[(&str, &str)] = &[
    ("denied", "2af756626a9d549919c4bcc1df9a35983756a9db416553b5ee9972cd61e0884e"),
    ("failed", "299fa05160734f985cb0dcf3ef242e5f9d6b4db336de372fa17b530057a8d4fd"),
    ("bare", "c05a8a0a704b1e7b71fa83d23f0c6720011d9a3f9356f4bd566eb7b88debd854"),
    ("connected_other", "90e66d9567052d7ed8008da5fa6fd2877dc088374e15014f9c785b3b77124f8c"),
];

/// S1d: the three return pages that need no provider, on a real app, with no brand and with one. With a
/// brand the link says `Back to MOHV` where it said `Back to obop`, and nothing else of the page moves
/// (the address the browser is taken back to has no name in it); the page of the bare address has no
/// name and is the pin of an instance with no row, byte for byte. Once the brand is cleared the
/// pages are the pins again. (The router is the one of a real app: the rig of the pins has no
/// administrator module, so its dispatcher has an inert reader that could never see a row.)
#[tokio::test]
async fn with_a_brand_row_the_return_pages_of_the_oauth_callback_say_the_name_of_the_instance() {
    let app = crate::app::App::new();
    let state = obop_http::HttpState::new(app.dispatcher.clone(), Arc::new(DevAuth::stock()));
    state.set_connectors(app.connectors.clone());
    let router = obop_http::router(state, None);
    let pages = |router: axum::Router| async move {
        let mut out = Vec::new();
        for (name, uri) in [
            (
                "denied",
                "/oauth/callback?error=access_denied&error_description=%3Cscript%3E",
            ),
            ("failed", "/oauth/callback?state=guess&code=code-1"),
            ("bare", "/oauth/callback"),
        ] {
            let req = Request::builder().uri(uri).body(Body::empty()).unwrap();
            out.push((
                name,
                pin::answer(router.clone().oneshot(req).await.unwrap()).await,
            ));
        }
        out
    };
    let was = pages(router.clone()).await;
    for (name, answer) in &was {
        let (_, pinned) = CONNECTOR_RETURN_PINS
            .iter()
            .find(|(n, _)| n == name)
            .unwrap();
        assert_eq!(pin::sha(answer), *pinned, "{name}: the pin of no brand");
    }

    crate::brand_row_tests::set_brand(&app);
    let now = pages(router.clone()).await;
    for ((name, before), (_, after)) in was.iter().zip(&now) {
        let expected = before.replace("Back to obop", "Back to MOHV");
        assert_eq!(after, &expected, "{name}");
        assert!(
            *name == "bare" || after.contains("<a href=\"/#/connectors/catalog\">Back to MOHV</a>"),
            "{name}: {after}"
        );
        assert!(
            !after.to_lowercase().contains("obop"),
            "{name} names the product: {after}"
        );
    }
    // The bare address says nothing of the instance and is the pin of no brand.
    let (_, bare) = now.iter().find(|(n, _)| *n == "bare").unwrap();
    let (_, pinned) = CONNECTOR_RETURN_PINS
        .iter()
        .find(|(n, _)| *n == "bare")
        .unwrap();
    assert_eq!(pin::sha(bare), *pinned);

    // Cleared, the pages are the pins again.
    obop_commands::brand::apply(
        &*app.store.backend(),
        Some(&app.dispatcher.brand()),
        "operator",
        &obop_commands::brand::Action::Clear,
        false,
    )
    .unwrap();
    let after = pages(router).await;
    for ((name, before), (_, again)) in was.iter().zip(&after) {
        assert_eq!(again, before, "{name} after the brand was cleared");
    }
}

/// S1d: four of the five outputs of the callback, with a brand and with none, on a rig that has a real
/// reader of the brand. The four that the pins hold are asked of the rig with no row and of the rig with a
/// brand; the one for Google Drive is held in `drive_admin_tests.rs`, which has the fake Google it
/// needs. With a brand each says `MOHV` in the link and in the sentence of a good connection, in
/// English, and is otherwise the page of the instance with no row; the page of a refused or failed
/// connection and the bare address carry no sentence with the name.
#[tokio::test]
async fn with_a_brand_four_of_the_five_outputs_of_the_oauth_callback_say_the_name() {
    let (fake, end) = fake_oauth();
    let plain = rig_with_brand(vec![fake.clone()], Some(BrandRow::NoRow));
    let branded = rig_with_brand(
        vec![fake],
        Some(BrandRow::Configured(&crate::brand_row_tests::FIELDS)),
    );
    let plain_state = start_fake_connection(&plain, end.port).await;
    let branded_state = start_fake_connection(&branded, end.port).await;
    let cases = |state: String| {
        vec![
            (
                "denied",
                "/oauth/callback?error=access_denied&error_description=%3Cscript%3E".to_string(),
            ),
            (
                "failed",
                "/oauth/callback?state=guess&code=code-1".to_string(),
            ),
            ("bare", "/oauth/callback".to_string()),
            (
                "connected_other",
                format!("/oauth/callback?state={state}&code=code-1"),
            ),
        ]
    };
    let mut seen_sentence = 0;
    for ((name, plain_uri), (_, branded_uri)) in
        cases(plain_state).into_iter().zip(cases(branded_state))
    {
        let before = answer_of(&plain, &plain_uri).await;
        let after = answer_of(&branded, &branded_uri).await;
        // No brand: the rig with a reader and no row sends what the pins hold, which says the
        // product (the four pins are asserted in the test above, for the rig with no reader).
        let (_, pinned) = CONNECTOR_RETURN_PINS
            .iter()
            .find(|(n, _)| *n == name)
            .unwrap();
        assert_eq!(pin::sha(&before), *pinned, "{name}: no brand");
        let expected = before
            .replace("Back to obop", "Back to MOHV")
            .replace("Taking you back to obop.", "Taking you back to MOHV.");
        assert_eq!(after, expected, "{name}: with a brand");
        assert!(
            !after.to_lowercase().contains("obop"),
            "{name} names the product: {after}"
        );
        if name == "connected_other" {
            assert!(
                after.contains("The account is authorised. Taking you back to MOHV."),
                "{after}"
            );
            assert!(
                after.contains("<a href=\"/#/connectors/connection\">Back to MOHV</a>"),
                "{after}"
            );
            seen_sentence += 1;
        }
        if name != "bare" {
            assert!(after.contains("Back to MOHV"), "{name}: {after}");
            // The address of the way back, in the link and in the refresh, carries no name.
            assert!(after.contains("content=\"3;url=/#/connectors/"), "{name}");
            assert!(!after.contains("MOHV/"), "{name}");
        }
    }
    assert_eq!(seen_sentence, 1);
}

/// The callback writes (it spends the single-use state and stores the tokens), so it reads the brand
/// before it does anything. With the first read refused it is the 503 of D74, the state is not spent
/// and nothing is stored; once the store answers, the same address connects the account and the page
/// says the name.
#[tokio::test]
async fn a_callback_whose_first_brand_read_fails_spends_no_state_and_is_a_503() {
    use obop_storage::testing::{Flaky, Mode};
    let (fake, end) = fake_oauth();
    let (flaky, backend) = Flaky::memory();
    // The row is put into the store before anything has asked the reader, so that the reader has no
    // cell yet and the first page request has to read the store.
    let row = [("name", json!("MOHV"))];
    let r = rig_over(
        Store::over(backend),
        vec![fake],
        Some(BrandRow::Around(&row)),
    );
    let state = start_fake_connection(&r, end.port).await;
    let stored = |r: &Rig| {
        let b = r.store.backend();
        (
            b.list("connection").unwrap(),
            b.list("connector_oauth_state").unwrap(),
            b.list("connector_vault").unwrap(),
        )
    };
    let before = stored(&r);
    let writes = flaky.seen_writes().len();
    let uri = format!("/oauth/callback?state={state}&code=code-1");

    // Every output of the callback that makes a page reads the brand first, so each is the 503 of
    // D74 and none spends the state that sits beside the answer of the provider in the first.
    let arms = [
        (
            "denied",
            format!("/oauth/callback?error=access_denied&state={state}"),
        ),
        (
            "failed",
            "/oauth/callback?state=guess&code=code-1".to_string(),
        ),
        ("bare", "/oauth/callback".to_string()),
        ("connected", uri.clone()),
    ];
    flaky.refuse_model(obop_commands::brand::MODEL, Mode::Reads);
    for (what, arm) in &arms {
        let refused_before = flaky.refused();
        let answer = answer_of(&r, arm).await;
        assert!(answer.starts_with("503\n"), "{what}: {answer}");
        assert!(
            answer.to_lowercase().contains("retry-after: 1"),
            "{what}: {answer}"
        );
        assert!(
            !answer.to_lowercase().contains("connected") && !answer.contains("Back to"),
            "{what}: not a page of the callback: {answer}"
        );
        assert!(
            flaky.refused() > refused_before,
            "{what}: the brand's read was refused"
        );
    }
    assert_eq!(stored(&r), before, "nothing was stored or spent");
    assert_eq!(
        flaky.seen_writes().len(),
        writes,
        "no batch reached the store"
    );

    // The store answers: the same address, the same state, connects the account.
    flaky.allow_models();
    let answer = answer_of(&r, &uri).await;
    assert!(answer.starts_with("200\n"), "{answer}");
    assert!(
        answer.contains("The account is authorised. Taking you back to MOHV."),
        "{answer}"
    );
    assert_ne!(stored(&r), before, "it stored the tokens");
}

/// A row written around the command: a name with every character that HTML needs escaped and that the
/// read check lets through. It reaches the link and the sentence of the callback escaped, and
/// the address of the refresh not at all. A name that fails the read check (a tag) is the default
/// name, never the tag.
#[tokio::test]
async fn a_hostile_name_written_around_the_command_is_escaped_on_the_return_page() {
    let (fake, end) = fake_oauth();
    let name = "Acme & \"Sons\" 'x'";
    let row = [("name", json!(name))];
    let r = rig_with_brand(vec![fake], Some(BrandRow::Around(&row)));
    let state = start_fake_connection(&r, end.port).await;
    for (what, uri) in [
        ("denied", "/oauth/callback?error=access_denied".to_string()),
        (
            "failed",
            "/oauth/callback?state=guess&code=code-1".to_string(),
        ),
        (
            "connected",
            format!("/oauth/callback?state={state}&code=code-1"),
        ),
    ] {
        let answer = answer_of(&r, &uri).await;
        assert!(!answer.contains(name), "{what}: the name raw: {answer}");
        assert!(
            answer.contains("Back to Acme &amp; &quot;Sons&quot; &#39;x&#39;</a>"),
            "{what}: {answer}"
        );
        // Escaped once: a name that was escaped before it reached the page would show `&amp;amp;`
        // (and `&amp;#39;` for the apostrophe).
        assert!(
            !answer.contains("&amp;amp;") && !answer.contains("&amp;#39;"),
            "{what}: escaped twice: {answer}"
        );
        if what == "connected" {
            assert!(
                answer.contains(
                    "<p>The account is authorised. Taking you back to Acme &amp; &quot;Sons&quot; &#39;x&#39;.</p>"
                ),
                "{what}: the sentence: {answer}"
            );
        }
        // The refresh holds the path of the way back and nothing else.
        assert!(
            answer.contains("content=\"3;url=/#/connectors/"),
            "{what}: {answer}"
        );
        assert!(
            !answer.contains("Acme/") && !answer.contains("url=Acme"),
            "{what}"
        );
    }
    // The state was spent by the third answer: the same address is a failed authorization now, and
    // its page names the instance the same way.
    let spent = answer_of(&r, &format!("/oauth/callback?state={state}&code=code-1")).await;
    assert!(spent.contains("Not connected"), "{spent}");
    assert!(
        spent.contains("Back to Acme &amp; &quot;Sons&quot; &#39;x&#39;</a>"),
        "{spent}"
    );
    // The bare address has no link and no sentence with a name: nothing of the row is on it.
    let bare = answer_of(&r, "/oauth/callback").await;
    assert!(
        !bare.contains("Acme") && !bare.contains("Back to"),
        "the bare address names the instance: {bare}"
    );

    let tag = [("name", json!("<b>Bold</b>"))];
    let r = rig_with_brand(vec![], Some(BrandRow::Around(&tag)));
    let denied = answer_of(&r, "/oauth/callback?error=access_denied").await;
    assert!(
        !denied.contains("<b>") && !denied.contains("&lt;b&gt;"),
        "{denied}"
    );
    assert!(denied.contains("Back to obop</a>"), "{denied}");
}

/// A name the policy accepts may end in a mark that ends a sentence (`e.V.`, `Inc.`, `Yahoo!`): the
/// sentence of a good connection then ends in that one, not in two (`e.V..`, `Yahoo!.`), and the link
/// says the name whole. A name that ends in another punctuation mark the policy accepts, `)`, still
/// gets the full stop.
#[tokio::test]
async fn a_name_that_ends_in_a_stop_mark_ends_the_sentence_of_a_good_connection_once() {
    for (name, sentence) in [
        ("Example Club e.V.", "Example Club e.V."),
        ("Yahoo!", "Yahoo!"),
        ("Example (Sweden)", "Example (Sweden)."),
    ] {
        let (fake, end) = fake_oauth();
        let r = rig_with_brand(vec![fake], Some(BrandRow::Configured(&[("name", name)])));
        let state = start_fake_connection(&r, end.port).await;
        let answer = answer_of(&r, &format!("/oauth/callback?state={state}&code=code-1")).await;
        assert!(answer.starts_with("200\n"), "{name}: {answer}");
        assert!(
            answer.contains(&format!(
                "<p>The account is authorised. Taking you back to {sentence}</p>"
            )),
            "{name}: {answer}"
        );
        for twice in ["e.V..", "Yahoo!.", "!.", "..</p>"] {
            assert!(!answer.contains(twice), "{name}: two marks: {answer}");
        }
        assert!(
            answer.contains(&format!(
                "<a href=\"/#/connectors/connection\">Back to {name}</a>"
            )),
            "{name}: {answer}"
        );
    }
}

/// A read of the brand that fails in none of the classes of D74 (the store is up and cannot answer: a
/// missing table, a row that cannot be decoded) is no fault the layer above knows. In a process that
/// has never had a good read the callback shows the stand-in, the name of an instance with no brand,
/// with status 200 and no word of D74, and goes on: it spends the state and stores the tokens, as
/// `docs/CONNECTORS.md` says. Once the store answers, the page is the brand's.
#[tokio::test]
async fn a_first_brand_read_that_fails_in_no_class_of_d74_shows_the_stand_in_and_the_callback_goes_on()
 {
    use obop_storage::testing::Flaky;
    let (fake, end) = fake_oauth();
    let (flaky, backend) = Flaky::memory();
    let row = [("name", json!("MOHV"))];
    let r = rig_over(
        Store::over(backend),
        vec![fake],
        Some(BrandRow::Around(&row)),
    );
    let state = start_fake_connection(&r, end.port).await;
    let stored = |r: &Rig| {
        let b = r.store.backend();
        (
            b.list("connection").unwrap(),
            b.list("connector_oauth_state").unwrap(),
            b.list("connector_vault").unwrap(),
        )
    };
    let before = stored(&r);
    flaky.fail_gets_of(
        obop_commands::brand::MODEL,
        "relation \"record\" does not exist",
    );
    let uri = format!("/oauth/callback?state={state}&code=code-1");
    let answer = answer_of(&r, &uri).await;
    assert!(answer.starts_with("200\n"), "{answer}");
    assert!(
        !answer.to_lowercase().contains("retry-after"),
        "no word of D74: {answer}"
    );
    assert!(
        answer.contains("The account is authorised. Taking you back to obop."),
        "{answer}"
    );
    assert!(answer.contains("Back to obop</a>"), "{answer}");
    assert_ne!(
        stored(&r),
        before,
        "it went on: the state was spent and the tokens stored"
    );

    // The store answers: the state is spent, and the page of that failure is the brand's.
    flaky.allow_models();
    let spent = answer_of(&r, &uri).await;
    assert!(spent.contains("Not connected"), "{spent}");
    assert!(spent.contains("Back to MOHV</a>"), "{spent}");
}

/// After a good read the same failure shows the brand of the last good read, not the stand-in:
/// `docs/CONNECTORS.md` says the page names `obop` only in a process that has had no good read. The
/// callback goes on as it always did, with status 200 and no word of D74, and no 503 follows however
/// long the store cannot answer; the name is MOHV in the link and in the sentence.
#[tokio::test]
async fn after_a_good_brand_read_a_read_that_fails_in_no_class_of_d74_names_the_last_good_brand() {
    use obop_storage::testing::Flaky;
    let (fake, end) = fake_oauth();
    let (flaky, backend) = Flaky::memory();
    let row = [("name", json!("MOHV"))];
    let r = rig_over(
        Store::over(backend),
        vec![fake],
        Some(BrandRow::Around(&row)),
    );
    let state = start_fake_connection(&r, end.port).await;
    // A good read, through a call that spends nothing: the cell holds MOHV.
    let good = answer_of(&r, "/oauth/callback?error=access_denied").await;
    assert!(good.contains("Back to MOHV</a>"), "{good}");
    let filled = std::time::Instant::now();
    // The cell is stale, so the next call asks the store, which cannot answer.
    crate::brand_row_tests::wait_until_stale(filled);
    flaky.fail_gets_of(
        obop_commands::brand::MODEL,
        "relation \"record\" does not exist",
    );
    let asked = flaky.gets_of(obop_commands::brand::MODEL);
    let uri = format!("/oauth/callback?state={state}&code=code-1");
    let answer = answer_of(&r, &uri).await;
    assert!(
        flaky.gets_of(obop_commands::brand::MODEL) > asked,
        "the store was asked and could not answer"
    );
    assert!(answer.starts_with("200\n"), "{answer}");
    assert!(
        !answer.to_lowercase().contains("retry-after"),
        "no word of D74: {answer}"
    );
    assert!(
        answer.contains("The account is authorised. Taking you back to MOHV."),
        "{answer}"
    );
    assert!(answer.contains("Back to MOHV</a>"), "{answer}");
    assert!(
        !answer.to_lowercase().contains("obop"),
        "the stand-in is for a process with no good read: {answer}"
    );
    // The next call is the same, and the page of a spent state names MOHV too.
    let spent = answer_of(&r, &uri).await;
    assert!(spent.starts_with("200\n"), "{spent}");
    assert!(spent.contains("Not connected"), "{spent}");
    assert!(spent.contains("Back to MOHV</a>"), "{spent}");
}
