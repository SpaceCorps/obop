//! The renewal of an app-only token holds no connection of the store (D101, N2), checked against
//! the real pool of PostgreSQL: the token request is a call to the outside, and while it waits the
//! pool has nothing checked out (`Backend::lock` would hold one). It is the only test of this
//! file, so that the pool readings are this test's own. Set `OBOP_TEST_POSTGRES_URL` to run it.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use obop_commands::Dispatcher;
use obop_connectors::catalog::{AppOnlyDef, ConfigField, Provider};
use obop_connectors::net::{Client, ClientConfig};
use obop_connectors::runtime::{Config, Runtime};
use obop_connectors::secretbox::SecretBox;
use obop_connectors::session::{CallRequest, SessionPurpose};
use obop_storage::testing::TestDb;
use obop_types::DataClass;
use serde_json::json;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TENANT: &str = "11111111-2222-3333-4444-555555555555";

fn in_use() -> usize {
    obop_storage::pool::stats().iter().map(|s| s.in_use).sum()
}

fn token() -> String {
    let head = B64URL.encode(r#"{"alg":"RS256"}"#);
    let exp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let body = B64URL.encode(json!({"tid": TENANT, "exp": exp}).to_string());
    format!("{head}.{body}.c2ln")
}

#[test]
fn a_renewal_holds_no_connection_of_the_pool() {
    let Some(db) = TestDb::new() else { return };
    let backend = obop_storage::open(db.url()).expect("open the scratch database");

    // The counterpart: the sign-in service and the API in one. For each request it waits, reads
    // the pool while the request is outside, and answers.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let readings: Arc<Mutex<Vec<(String, usize)>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = readings.clone();
    std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 8192];
            let n = s.read(&mut buf).unwrap_or(0);
            let line = String::from_utf8_lossy(&buf[..n])
                .lines()
                .next()
                .unwrap_or("")
                .to_string();
            std::thread::sleep(Duration::from_millis(300));
            seen.lock().unwrap().push((line.clone(), in_use()));
            let body = if line.contains("/oauth2/v2.0/token") {
                json!({"token_type": "Bearer", "expires_in": 3600, "access_token": token()})
                    .to_string()
            } else {
                "{}".to_string()
            };
            let _ = s.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });

    let authority: &'static str = Box::leak(format!("http://127.0.0.1:{port}").into_boxed_str());
    let mut p = Provider::native("graphtest", "Graph stand-in", vec!["127.0.0.1"]);
    p.direction = "inbound";
    p.auth_kind = "oauth2_app";
    p.max_classes = vec![DataClass::None];
    p.app_only = Some(AppOnlyDef {
        authority,
        scope: "https://graph.example/.default",
    });
    p.config = vec![
        ConfigField {
            key: "tenant_id",
            label: "Tenant ID",
            secret: false,
            required: true,
            help: "",
        },
        ConfigField {
            key: "client_id",
            label: "Client ID",
            secret: false,
            required: true,
            help: "",
        },
        ConfigField {
            key: "client_secret",
            label: "Client secret",
            secret: true,
            required: true,
            help: "",
        },
    ];
    p.sessions = vec![SessionPurpose::inbound(
        "graph.check",
        "Check that the application can sign in",
        &[DataClass::None],
        false,
    )];
    let rt = Runtime::with_providers(
        backend.clone(),
        Arc::new(Dispatcher::new()),
        SecretBox::for_tests(),
        Config {
            public_url: None,
            allow_loopback: true,
            ..Config::default()
        },
        vec![p],
        Some(Client::new(ClientConfig {
            allow_loopback: true,
            ..ClientConfig::default()
        })),
    );
    let sealed = rt.seal_credentials(
        json!({"client_secret": "cs~Pool-Client-Secret-1"})
            .as_object()
            .unwrap(),
    );
    let put = |model: &str, id: &str, v: serde_json::Value| {
        backend.insert(model, id, v.as_object().unwrap()).unwrap();
    };
    put(
        "connection",
        "c1",
        json!({"name": "Graph", "provider": "graphtest", "state": "connected",
               "owner_scope": "instance", "owner_user": "root", "owner_groups": "",
               "config": json!({"tenant_id": TENANT, "client_id": "app-1"}).to_string(),
               "credentials": sealed, "oauth_tokens": "", "policy": ""}),
    );
    put(
        "consent",
        "k1",
        json!({"connection": "c1", "state": "active", "classes": "none"}),
    );
    put(
        "provider_policy",
        "pp",
        json!({"provider": "graphtest", "enabled": true, "dpa_recorded": true}),
    );

    let mut s = rt.session("c1", "graph.check").expect("the session opens");
    // Due at once: the gates read the store before the request leaves, and let go of it.
    s.recheck_every(Duration::ZERO);
    let reply = s
        .call(CallRequest::get(format!(
            "http://127.0.0.1:{port}/v1.0/organization"
        )))
        .expect("the call is answered");
    assert_eq!(reply.status, 200);
    s.finish(1);

    let seen = readings.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "one token request and one call: {seen:?}");
    assert!(seen[0].0.contains("/oauth2/v2.0/token"), "{seen:?}");
    for (line, held) in &seen {
        assert_eq!(
            *held, 0,
            "a connection of the pool was checked out while `{line}` was outside"
        );
    }
    // The token was stored, and the lease that guarded the renewal is let go.
    let c = backend.get("connection", "c1").unwrap().unwrap();
    assert!(c["oauth_tokens"].as_str().unwrap().starts_with("e2."));
    assert_eq!(backend.kv_get("connectors.token:c1").unwrap(), None);
}
