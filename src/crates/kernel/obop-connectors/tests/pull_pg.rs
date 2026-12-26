//! A pull holds no connection of the store while a page is outside (D101, N3), checked against
//! the real pool of PostgreSQL, over three pages with a checkpoint after each. It is the only
//! test of this file, so that the pool readings are this test's own. Set
//! `OBOP_TEST_POSTGRES_URL` to run it.

use obop_commands::Dispatcher;
use obop_connectors::catalog::Provider;
use obop_connectors::net::{Client, ClientConfig};
use obop_connectors::pull::{MemoryCursors, Page, PageSink, PullEnd, PullSpec, SinkError};
use obop_connectors::runtime::{Config, Runtime};
use obop_connectors::secretbox::SecretBox;
use obop_connectors::session::SessionPurpose;
use obop_storage::testing::TestDb;
use obop_types::DataClass;
use serde_json::json;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

fn in_use() -> usize {
    obop_storage::pool::stats().iter().map(|s| s.in_use).sum()
}

struct Count(usize);

impl PageSink for Count {
    fn reset(&mut self) -> Result<(), SinkError> {
        Ok(())
    }

    fn page(&mut self, page: Page<'_>) -> Result<(), SinkError> {
        self.0 += page.items.len();
        Ok(())
    }
}

#[test]
fn no_connection_of_the_pool_is_held_while_a_page_is_outside() {
    let Some(db) = TestDb::new() else { return };
    let backend = obop_storage::open(db.url()).expect("open the scratch database");

    // The counterpart: three pages. It reads the pool when each request arrives, after a pause,
    // and records the highest reading.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let worst = Arc::new(AtomicUsize::new(0));
    let served = Arc::new(Mutex::new(0usize));
    let (w, n) = (worst.clone(), served.clone());
    std::thread::spawn(move || {
        for _ in 0..3 {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            std::thread::sleep(std::time::Duration::from_millis(150));
            w.fetch_max(in_use(), Ordering::SeqCst);
            let mut page = n.lock().unwrap();
            *page += 1;
            let body = if *page < 3 {
                json!({"value": [{"id": *page}],
                       "@odata.nextLink": format!("http://127.0.0.1:{port}/p{}", *page + 1)})
            } else {
                json!({"value": [{"id": 3}],
                       "@odata.deltaLink": format!("http://127.0.0.1:{port}/d")})
            }
            .to_string();
            let _ = s.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });

    let mut p = Provider::native("acme", "Acme", vec!["127.0.0.1"]);
    p.direction = "inbound";
    p.auth_kind = "api_key";
    p.max_classes = vec![DataClass::None];
    p.sessions = vec![SessionPurpose::inbound(
        "directory.pull",
        "Read the directory",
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

    let mut s = rt
        .session("c1", "directory.pull")
        .expect("the session opens");
    // The gates are asked again before every page, so that a read of the store sits between
    // two pages as well.
    s.recheck_every(std::time::Duration::ZERO);
    let mut cursors = MemoryCursors::default();
    let mut sink = Count(0);
    let res = s.pull(
        &PullSpec::odata("users", format!("http://127.0.0.1:{port}/p1")).expect_delta(),
        &mut cursors,
        &mut sink,
    );
    assert_eq!(
        res.end,
        PullEnd::Done {
            full: true,
            delta: true
        }
    );
    assert_eq!(sink.0, 3);
    assert_eq!(
        worst.load(Ordering::SeqCst),
        0,
        "a connection of the pool was checked out while a page was outside"
    );
    s.finish_pull(&res);
    let runs = backend.list("sync_run").unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1["status"], "succeeded");
    assert_eq!(runs[0].1["records"], 3);
}
