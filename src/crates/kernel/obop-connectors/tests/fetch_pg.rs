//! A download holds no connection of the store while the file is on its way (D101, N4), checked
//! against the real pool of PostgreSQL, and the bytes are kept in the database's own blob store
//! and read back whole. It is the only test of this file, so that the pool readings are this
//! test's own. Set `OBOP_TEST_POSTGRES_URL` to run it.

use obop_commands::{Dispatcher, Store};
use obop_connectors::catalog::Provider;
use obop_connectors::fetch::{BlobTarget, FetchSpec, Fetched};
use obop_connectors::net::{Client, ClientConfig};
use obop_connectors::runtime::{Config, Runtime};
use obop_connectors::secretbox::SecretBox;
use obop_connectors::session::SessionPurpose;
use obop_storage::blob::id_of;
use obop_storage::testing::TestDb;
use obop_types::DataClass;
use serde_json::json;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn in_use() -> usize {
    obop_storage::pool::stats().iter().map(|s| s.in_use).sum()
}

#[test]
fn no_connection_of_the_pool_is_held_while_a_file_is_outside_and_the_bytes_are_kept_in_postgresql()
{
    let Some(db) = TestDb::new() else { return };
    let store = Store::open(db.url()).expect("open the scratch database");
    let backend = store.backend();

    // A file of about 1 MiB that starts like a JPEG.
    let mut file = vec![0xFF, 0xD8, 0xFF, 0xE0];
    let mut x: u32 = 7;
    while file.len() < 1024 * 1024 {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        file.push((x >> 24) as u8);
    }

    // The counterpart: it reads the pool when the request arrives, after a pause, and again
    // between the two halves of the body, and records the highest reading.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let worst = Arc::new(AtomicUsize::new(0));
    let (w, body) = (worst.clone(), file.clone());
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut buf = [0u8; 4096];
        let _ = s.read(&mut buf);
        std::thread::sleep(std::time::Duration::from_millis(150));
        w.fetch_max(in_use(), Ordering::SeqCst);
        let head = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: image/jpeg\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        let half = body.len() / 2;
        let _ = s.write_all(head.as_bytes());
        let _ = s.write_all(&body[..half]);
        std::thread::sleep(std::time::Duration::from_millis(150));
        w.fetch_max(in_use(), Ordering::SeqCst);
        let _ = s.write_all(&body[half..]);
    });

    let mut p = Provider::native("acme", "Acme", vec!["127.0.0.1"]);
    p.direction = "inbound";
    p.auth_kind = "api_key";
    p.max_classes = vec![DataClass::None];
    p.sessions = vec![SessionPurpose::inbound(
        "photos.fetch",
        "Fetch photos",
        &[DataClass::None],
        false,
    )];
    let d = Arc::new(Dispatcher::new());
    d.register_crud(
        &obop_registry::Module {
            id: "t".into(),
            name: "T".into(),
            ..Default::default()
        },
        &store,
    );
    let rt = Runtime::with_providers(
        backend.clone(),
        d.clone(),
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

    let mut s = rt.session("c1", "photos.fetch").expect("the session opens");
    let got = s
        .fetch_bytes(&FetchSpec::new(
            format!("http://127.0.0.1:{port}/photo"),
            &["image/jpeg"],
            BlobTarget::new("user-7", "person.photo", "ada.jpg"),
        ))
        .expect("the download is kept");
    let id = id_of(&file);
    match got {
        Fetched::Stored(st) => {
            assert_eq!(st.id, id);
            assert_eq!(st.size, file.len() as u64);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        worst.load(Ordering::SeqCst),
        0,
        "a connection of the pool was checked out while the file was outside"
    );
    s.finish(1);

    // The bytes are in the database, whole, and the claim is the principal's for the field.
    let blobs = store.blobs();
    assert_eq!(blobs.read_all(&id, 2 * 1024 * 1024).unwrap().unwrap(), file);
    let info = blobs.info(&id).unwrap().unwrap();
    assert_eq!(info.content_type, "image/jpeg");
    assert_eq!(info.pending.len(), 1);
    assert_eq!(info.pending[0].0, "user-7");
    assert_eq!(info.pending[0].3, "person.photo");
    let runs = backend.list("sync_run").unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1["status"], "succeeded");
    assert_eq!(runs[0].1["records"], 1);
}
