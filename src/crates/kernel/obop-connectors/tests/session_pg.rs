//! A session holds no connection of the store while a request is outside (D101, N1), checked
//! against the real pool of PostgreSQL. It is the only test of this file, so that the pool
//! readings are this test's own. Set `OBOP_TEST_POSTGRES_URL` to run it.

use obop_commands::Dispatcher;
use obop_connectors::catalog::Provider;
use obop_connectors::net::{Client, ClientConfig};
use obop_connectors::runtime::{Config, Runtime};
use obop_connectors::secretbox::SecretBox;
use obop_connectors::session::{CallRequest, SessionPurpose};
use obop_storage::testing::TestDb;
use obop_types::DataClass;
use serde_json::json;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

fn in_use() -> usize {
    obop_storage::pool::stats().iter().map(|s| s.in_use).sum()
}

#[test]
fn no_connection_of_the_pool_is_held_while_a_request_is_outside() {
    let Some(db) = TestDb::new() else { return };
    let backend = obop_storage::open(db.url()).expect("open the scratch database");

    // The counterpart: it reads the pool when the request arrives and again before it answers.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen_in_use = Arc::new(AtomicUsize::new(usize::MAX));
    let seen = seen_in_use.clone();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut buf = [0u8; 4096];
        let _ = s.read(&mut buf);
        std::thread::sleep(Duration::from_millis(300));
        seen.store(in_use(), Ordering::SeqCst);
        let body = "{}";
        let _ = s.write_all(
            format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        );
    });

    let mut p = Provider::native("acme", "Acme", vec!["127.0.0.1"]);
    p.direction = "inbound";
    p.auth_kind = "api_key";
    p.max_classes = vec![DataClass::None];
    p.sessions = vec![SessionPurpose::inbound(
        "health.check",
        "Check that the provider answers",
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
    let sealed = rt.seal_credentials(json!({"api_key": "k_test_1234567"}).as_object().unwrap());
    let put = |model: &str, id: &str, v: serde_json::Value| {
        backend.insert(model, id, v.as_object().unwrap()).unwrap();
    };
    put(
        "connection",
        "c1",
        json!({"name": "Acme", "provider": "acme", "state": "connected", "owner_scope": "instance",
               "owner_user": "root", "owner_groups": "", "config": "{}", "credentials": sealed,
               "oauth_tokens": "", "policy": ""}),
    );
    put(
        "consent",
        "k1",
        json!({"connection": "c1", "state": "active", "classes": "none"}),
    );
    put(
        "provider_policy",
        "pp",
        json!({"provider": "acme", "enabled": true, "dpa_recorded": true}),
    );

    let mut s = rt.session("c1", "health.check").expect("the session opens");
    // Due at once: the gates read the store before the request leaves, and let go of it.
    s.recheck_every(Duration::ZERO);
    let reply = s
        .call(CallRequest::get(format!("http://127.0.0.1:{port}/ping")))
        .expect("the call is answered");
    assert_eq!(reply.status, 200);
    assert_eq!(
        seen_in_use.load(Ordering::SeqCst),
        0,
        "a connection of the pool was checked out while the request was outside"
    );
    s.finish(1);
    let runs = backend.list("sync_run").unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1["status"], "succeeded");
}
