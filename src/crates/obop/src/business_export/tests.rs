use super::*;
use crate::app::App;
use obop_commands::{Authenticator, Surface, Vault};
use obop_storage::blob;
use std::io::Read;

const PASSWORD: &str = "a very long temporary password";

fn session(app: &App, user: &str) -> (String, Principal) {
    let auth = obop_auth::Auth::with_test_params(app.store.backend());
    auth.create_user(user, PASSWORD, &[OWNER.into()]).unwrap();
    let token = auth.login(user, PASSWORD).unwrap();
    let p = auth.resolve(&token).unwrap();
    (token, p)
}

fn call(app: &App, p: &Principal, surface: Surface, id: &str, input: J) -> Result<J, String> {
    let mut body = input;
    let token = body["session"].take();
    obop_commands::session::with_token(token.as_str().unwrap_or_default(), || {
        app.dispatcher.call(
            surface,
            p,
            &mut Vault::default(),
            id,
            &Value::from_json(&body),
        )
    })
    .map(|r| r.value.to_json())
    .map_err(|e| format!("{e:?}"))
}

#[test]
fn private_export_is_complete_checked_and_resumable() {
    let app = App::new();
    let db = app.store.backend();
    let (token, p) = session(&app, "ada");
    let (other_token, other) = session(&app, "sam");
    let bytes = vec![42u8; CHUNK + 100];
    let photo = app
        .store
        .blobs()
        .put(
            &bytes,
            blob::NewBlob {
                content_type: "image/png".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let sentinel = "this-value-must-never-be-exported";
    let fields = json!({"name":"A private contact","photo":photo,"undeclared":sentinel});
    db.insert("party", "p1", fields.as_object().unwrap())
        .unwrap();
    db.insert(
        "connection",
        "c1",
        json!({"state":"active","credentials":sentinel,"oauth_tokens":sentinel})
            .as_object()
            .unwrap(),
    )
    .unwrap();
    db.insert(
        "obop_meta",
        "key",
        json!({"key":sentinel}).as_object().unwrap(),
    )
    .unwrap();
    let watched = token.clone();
    app.dispatcher.observe(
        "business_test",
        Box::new(move |cmd, _, input, out| {
            if cmd.starts_with("business.") {
                assert!(!input.to_json().to_string().contains(&watched));
                assert!(out.to_json().get("data").is_none());
            }
        }),
    );
    let job = call(
        &app,
        &p,
        Surface::Rest,
        "business.export",
        json!({"session":token}),
    )
    .unwrap();
    let id = job["id"].as_str().unwrap();
    assert_eq!(job["state"], "running");
    let input = json!({"id":id,"session":token});
    let mut status = job.clone();
    for _ in 0..500 {
        status = call(&app, &p, Surface::Mcp, "business.status", input.clone()).unwrap();
        if status["state"] != "running" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(status["state"], "ready", "{status}");
    assert!(
        call(
            &app,
            &other,
            Surface::Cli,
            "business.status",
            json!({"id":id,"session":other_token})
        )
        .is_err()
    );
    let chunks = status["chunks"].as_u64().unwrap();
    assert!(chunks >= 2);
    let read = |part| {
        call(
            &app,
            &p,
            Surface::Cli,
            "business.download",
            json!({"session":token,"id":id,"part":part}),
        )
    };
    assert!(read(chunks).is_err());
    let last = read(chunks - 1).unwrap();
    let mut tar = vec![];
    for i in 0..chunks {
        let part = read(i).unwrap();
        if i == chunks - 1 {
            assert_eq!(part, last);
        }
        tar.extend(STANDARD.decode(part["data"].as_str().unwrap()).unwrap());
        let sealed = db
            .kv_get(&format!("business_export:{id}:{i}"))
            .unwrap()
            .unwrap();
        assert!(obop_keys::is_sealed(&sealed));
    }
    assert_eq!(blob::id_of(&tar), status["sha256"]);
    archive::verify(&tar[..]).unwrap();
    assert!(archive::verify(&tar[..tar.len() - 1]).is_err());
    assert!(archive::verify(tar.as_slice().chain(b"extra".as_slice())).is_err());
    let text = String::from_utf8_lossy(&tar);
    for secret in [sentinel, &token, "$argon2id$"] {
        assert!(!text.contains(secret));
    }
    let mut content = std::collections::BTreeMap::new();
    for entry in tar::Archive::new(tar.as_slice()).entries().unwrap() {
        let mut entry = entry.unwrap();
        let name = entry.path().unwrap().to_string_lossy().to_string();
        let mut data = vec![];
        entry.read_to_end(&mut data).unwrap();
        content.insert(name, data);
    }
    let party: J = serde_json::from_slice(&content["records/party.ndjson"]).unwrap();
    assert_eq!(party["id"], "p1");
    assert_eq!(party["photo"], photo);
    assert_eq!(content[&format!("attachments/{photo}")], bytes);
    assert!(content.contains_key("records/security_event.ndjson"));
    let connection: J = serde_json::from_slice(&content["records/connection.ndjson"]).unwrap();
    assert_eq!(connection["state"], "needs_reauth");
    let at = text.find("A private contact").unwrap();
    tar[at] ^= 1;
    assert!(archive::verify(&tar[..]).is_err());
    let kinds = db
        .list("security_event")
        .unwrap()
        .into_iter()
        .map(|(_, f)| f["kind"].clone())
        .collect::<Vec<_>>();
    for kind in ["export_requested", "export_ready", "export_download"] {
        assert!(kinds.contains(&json!(kind)));
    }
}

#[test]
fn export_needs_a_recent_sign_in_and_an_explicit_grant() {
    let app = App::new();
    let (token, p) = session(&app, "ada");
    let ask = |who: &Principal, session: &str| {
        call(
            &app,
            who,
            Surface::Cli,
            "business.export",
            json!({"wait":true,"session":session}),
        )
    };
    assert!(ask(&p, "bogus").is_err());
    assert!(ask(&Principal::user("ada", &["platform.admin"]), &token).is_err());
    let mut scoped = p.clone();
    scoped.scopes = Some(p.groups.clone());
    assert!(ask(&scoped, &token).is_err());
    let db = app.store.backend();
    db.update(
        "auth_token",
        &blob::id_of(token.as_bytes()),
        json!({"created_at":now()-301}).as_object().unwrap(),
    )
    .unwrap();
    assert!(ask(&p, &token).unwrap_err().contains("step_up_required"));
    db.update(
        "auth_token",
        &blob::id_of(token.as_bytes()),
        json!({"created_at":now()}).as_object().unwrap(),
    )
    .unwrap();
    assert_eq!(ask(&p, &token).unwrap()["state"], "ready");
}

#[tokio::test]
async fn http_export_uses_only_the_authentication_header_and_rechecks_the_current_session() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let app = App::new();
    let (token, _) = session(&app, "ada");
    let auth = Arc::new(obop_auth::Auth::with_test_params(app.store.backend()));
    let second = auth.login("ada", PASSWORD).unwrap();
    let router = obop_http::router(
        obop_http::HttpState::new(app.dispatcher.clone(), auth.clone()),
        None,
    );
    let post = async |bearer: &str, command: &str, body: J| {
        let request = Request::post(format!("/api/business/{command}"))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {bearer}"))
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let data = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice::<J>(&data).unwrap_or_default(),
        )
    };
    let (status, response) = post(&token, "export", json!({"wait":true})).await;
    assert_eq!(status, 200, "{response}");
    assert_eq!(response["value"]["state"], "ready");
    let part = json!({"id":response["value"]["id"],"part":0});
    assert_eq!(post(&token, "download", part.clone()).await.0, 200);
    let mut forged = part.clone();
    forged["session"] = json!(token);
    assert_ne!(post(&second, "download", forged).await.0, 200);
    assert!(auth.revoke(&token));
    assert_ne!(post(&token, "download", part).await.0, 200);
}
