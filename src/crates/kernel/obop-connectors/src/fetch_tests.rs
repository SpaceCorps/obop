//! Tests of byte fetch (D101, N4). The counterpart is a stand-in media server on a loopback
//! address that answers a file, a 304, a 404, a throttle, a lie about its type, a body that never
//! ends and a body that drips; the store is in memory, with the blob store of the dispatcher the
//! runtime serves, and the PostgreSQL pool check is `tests/fetch_pg.rs`.

use super::*;
use crate::catalog::Provider;
use crate::egress::Refusal;
use crate::model::*;
use crate::runtime::{Config, Runtime};
use crate::secretbox::SecretBox;
use crate::session::{Classified, SessionLimits, SessionPurpose};
use obop_commands::{Dispatcher, Store};
use obop_storage::blob::{Blobs, id_of};
use obop_storage::testing::{Flaky, Mode};
use obop_storage::{Backend, Fields};
use obop_types::DataClass as C;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const SECRET: &str = "sk_live_NEVERSHOWTHIS_12345";
const MIB: usize = 1024 * 1024;

fn put(b: &Arc<dyn Backend>, model: &str, id: &str, v: Value) {
    b.insert(model, id, v.as_object().unwrap()).unwrap();
}

/// Bytes that start like a JPEG and go on with a fixed pseudo-random run.
fn jpeg(n: usize) -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0];
    let mut x: u32 = 0x1234_5678;
    while v.len() < n {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        v.push((x >> 24) as u8);
    }
    v.truncate(n);
    v
}

fn png(n: usize) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.resize(n.max(8), 7);
    v
}

// ---- the stand-in ---------------------------------------------------------------------------

/// A media server: one thread per connection, so that a body that never ends does not hold the
/// next request. `handler` gets the raw request and the socket.
struct Media {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
    /// Connections whose handler has returned.
    finished: Arc<AtomicUsize>,
}

fn media(handler: impl Fn(&str, &mut TcpStream) + Send + Sync + 'static) -> Media {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let finished = Arc::new(AtomicUsize::new(0));
    let handler = Arc::new(handler);
    let (s, f) = (seen.clone(), finished.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut st) = stream else { break };
            let (s, f, handler) = (s.clone(), f.clone(), handler.clone());
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match st.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let req = String::from_utf8_lossy(&buf).to_string();
                s.lock().unwrap().push(req.clone());
                handler(&req, &mut st);
                f.fetch_add(1, Ordering::SeqCst);
            });
        }
    });
    Media {
        port,
        seen,
        finished,
    }
}

/// An answer with a length, whatever the body is.
fn respond(s: &mut TcpStream, status: &str, headers: &[(&str, &str)], body: &[u8]) {
    let mut head = format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n",
        body.len()
    );
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body);
}

fn header_of(req: &str, name: &str) -> Option<String> {
    req.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
    })
}

fn target_of(req: &str) -> String {
    req.lines()
        .next()
        .unwrap_or("")
        .split(' ')
        .nth(1)
        .unwrap_or("")
        .to_string()
}

/// Send a body that has no declared length and never ends, in chunks, until the client goes away;
/// returns how many bytes were written when a write failed.
fn endless(s: &mut TcpStream, content_type: &str, first: &[u8]) -> usize {
    let head =
        format!("HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\nconnection: close\r\n\r\n");
    if s.write_all(head.as_bytes()).is_err() {
        return 0;
    }
    let mut sent = 0;
    let chunk = vec![0x55u8; 16 * 1024];
    if s.write_all(first).is_err() {
        return sent;
    }
    sent += first.len();
    // Bounded, so that a failure of the test cannot leave a thread writing for ever.
    for _ in 0..4096 {
        if s.write_all(&chunk).is_err() {
            return sent;
        }
        sent += chunk.len();
    }
    sent
}

// ---- the rig --------------------------------------------------------------------------------

fn provider() -> Provider {
    let mut p = Provider::native("acme", "Acme", vec!["127.0.0.1"]);
    p.direction = "both";
    p.auth_kind = "api_key";
    p.max_classes = vec![C::None, C::PublicDirectory, C::Internal];
    p.sessions = vec![
        SessionPurpose::inbound(
            "photos.fetch",
            "Fetch the photos of the people of the operator",
            &[C::PublicDirectory],
            true,
        ),
        SessionPurpose::inbound(
            "media.big",
            "Fetch media files of up to 8 MiB",
            &[C::PublicDirectory],
            true,
        )
        .with_fetch_cap(8 * MIB),
        SessionPurpose::outbound("notes.send", "Send a note"),
    ];
    p
}

struct Rig {
    rt: Arc<Runtime>,
    b: Arc<dyn Backend>,
    flaky: Arc<Flaky>,
    blobs: Arc<dyn Blobs>,
    media: Media,
    /// The runtime holds the dispatcher weakly, so the rig keeps it alive.
    _dispatcher: Arc<Dispatcher>,
}

fn rig_with(p: Provider, handler: impl Fn(&str, &mut TcpStream) + Send + Sync + 'static) -> Rig {
    rig_on(p, handler, true)
}

fn rig_on(
    p: Provider,
    handler: impl Fn(&str, &mut TcpStream) + Send + Sync + 'static,
    with_blob_store: bool,
) -> Rig {
    let (flaky, b) = Flaky::memory();
    let media = media(handler);
    let d = Arc::new(Dispatcher::new());
    let store = Store::over(b.clone());
    if with_blob_store {
        d.register_crud(
            &obop_registry::Module {
                id: "t".into(),
                name: "T".into(),
                ..Default::default()
            },
            &store,
        );
    }
    let rt = Runtime::with_providers(
        b.clone(),
        d.clone(),
        SecretBox::for_tests(),
        Config {
            public_url: Some("https://obop.example".into()),
            allow_loopback: true,
            ..Config::default()
        },
        vec![p],
        None,
    );
    let sealed = rt.seal_credentials(json!({"api_key": SECRET}).as_object().unwrap());
    put(
        &b,
        CONNECTION,
        "c1",
        json!({
            "name": "Acme", "provider": "acme", "state": "connected",
            "owner_scope": "instance", "owner_user": "root", "owner_groups": "",
            "config": "{}", "credentials": sealed, "oauth_tokens": "", "policy": "",
        }),
    );
    put(
        &b,
        CONSENT,
        "k1",
        json!({"connection": "c1", "state": "active", "classes": "public_directory,internal"}),
    );
    put(
        &b,
        PROVIDER_POLICY,
        "pp",
        json!({"provider": "acme", "enabled": true, "dpa_recorded": true}),
    );
    Rig {
        rt,
        b,
        flaky,
        blobs: store.blobs(),
        media,
        _dispatcher: d,
    }
}

impl Rig {
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.media.port)
    }

    fn open(&self) -> Session {
        self.rt.session("c1", "photos.fetch").unwrap()
    }

    fn requests(&self) -> Vec<String> {
        self.media.seen.lock().unwrap().clone()
    }

    fn runs(&self) -> Vec<Fields> {
        let mut v: Vec<(String, Fields)> = self.b.list(SYNC_RUN).unwrap();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v.into_iter().map(|x| x.1).collect()
    }

    fn blob_rows(&self) -> usize {
        self.b.list(obop_storage::blob::MODEL).unwrap().len()
    }

    fn spec(&self, path: &str) -> FetchSpec {
        FetchSpec::new(
            self.url(path),
            &["image/jpeg", "image/png"],
            BlobTarget::new("user-7", "person.photo", "ada.jpg"),
        )
    }

    /// Five failed runs in a row stop a connection; a test that fails on purpose puts it back.
    fn heal(&self) {
        self.b
            .update(
                CONNECTION,
                "c1",
                json!({"state": "connected"}).as_object().unwrap(),
            )
            .unwrap();
    }
}

fn failure(e: SessionError) -> Failure {
    match e {
        SessionError::Failed(f) => f,
        other => panic!("expected a failed call, got {other:?}"),
    }
}

fn serve_file(
    bytes: Vec<u8>,
    content_type: &'static str,
) -> impl Fn(&str, &mut TcpStream) + Send + Sync {
    move |_, s| {
        respond(
            s,
            "200 OK",
            &[("content-type", content_type), ("etag", "\"v1\"")],
            &bytes,
        );
    }
}

// ---- a file is kept -------------------------------------------------------------------------

#[test]
fn a_photo_is_hashed_as_it_streams_and_kept_in_the_blob_store() {
    let bytes = jpeg(300 * 1024);
    let r = rig_with(
        provider(),
        serve_file(bytes.clone(), "image/jpeg; charset=binary"),
    );
    let mut s = r.open();
    let got = s.fetch_bytes(&r.spec("/photo")).unwrap();
    let id = id_of(&bytes);
    assert_eq!(
        got,
        Fetched::Stored(Stored {
            id: id.clone(),
            size: bytes.len() as u64,
            content_type: "image/jpeg".into(),
            etag: Some("\"v1\"".into()),
        })
    );
    // The blob store has the same bytes under the checksum, as a pending upload of the principal
    // for the field, named as cleaned.
    let info = r
        .blobs
        .info(&id)
        .unwrap()
        .expect("the blob is in the store");
    assert_eq!(info.size, bytes.len() as u64);
    assert_eq!(info.content_type, "image/jpeg");
    assert_eq!(info.pending.len(), 1);
    assert_eq!(info.pending[0].0, "user-7");
    assert_eq!(info.pending[0].2, "ada.jpg");
    assert_eq!(info.pending[0].3, "person.photo");
    assert_eq!(
        r.blobs.read_all(&id, 8 * MIB as u64).unwrap().unwrap(),
        bytes
    );
    // The request: a GET that names what it accepts, carries the credential the runtime added,
    // and asks no conditional question.
    let req = &r.requests()[0];
    assert!(req.starts_with("GET /photo "));
    assert_eq!(header_of(req, "accept").unwrap(), "image/jpeg, image/png");
    assert_eq!(
        header_of(req, "authorization").unwrap(),
        format!("Bearer {SECRET}")
    );
    assert!(header_of(req, "if-none-match").is_none());
    assert!(!format!("{got:?}").contains(SECRET));
    // The run says one file.
    s.finish(1);
    let runs = r.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["status"], "succeeded");
    assert_eq!(runs[0]["records"], 1);
}

#[test]
fn the_same_bytes_twice_are_one_blob() {
    let bytes = jpeg(10_000);
    let r = rig_with(provider(), serve_file(bytes.clone(), "image/jpeg"));
    let mut s = r.open();
    let a = s.fetch_bytes(&r.spec("/a")).unwrap();
    let b = s.fetch_bytes(&r.spec("/b")).unwrap();
    assert_eq!(a, b);
    assert_eq!(r.blob_rows(), 1);
    let info = r.blobs.info(&id_of(&bytes)).unwrap().unwrap();
    assert_eq!(
        info.pending.len(),
        1,
        "one claim of the same principal for the same field"
    );
    s.finish(2);
}

#[test]
fn the_type_is_read_without_its_parameters_and_in_lower_case() {
    let r = rig_with(provider(), serve_file(jpeg(2_000), "IMAGE/JPEG; q=1"));
    let mut s = r.open();
    match s.fetch_bytes(&r.spec("/p")).unwrap() {
        Fetched::Stored(st) => assert_eq!(st.content_type, "image/jpeg"),
        other => panic!("{other:?}"),
    }
    s.finish(1);
}

// ---- conditional requests -------------------------------------------------------------------

#[test]
fn an_unchanged_etag_is_a_304_and_nothing_is_read_or_stored() {
    let bytes = jpeg(5_000);
    let served = bytes.clone();
    let r = rig_with(provider(), move |req, s| {
        if header_of(req, "if-none-match").as_deref() == Some("\"v1\"") {
            respond(s, "304 Not Modified", &[("etag", "\"v1\"")], b"");
        } else {
            respond(
                s,
                "200 OK",
                &[("content-type", "image/jpeg"), ("etag", "\"v2\"")],
                &served,
            );
        }
    });
    let mut s = r.open();
    let got = s
        .fetch_bytes(&r.spec("/photo").if_none_match("\"v1\""))
        .unwrap();
    assert_eq!(
        got,
        Fetched::NotModified {
            etag: Some("\"v1\"".into())
        }
    );
    assert_eq!(
        header_of(&r.requests()[0], "if-none-match").unwrap(),
        "\"v1\""
    );
    assert_eq!(r.blob_rows(), 0, "a 304 stores nothing");
    // A changed file comes with its new etag.
    let got = s
        .fetch_bytes(&r.spec("/photo").if_none_match("\"v0\""))
        .unwrap();
    match got {
        Fetched::Stored(st) => assert_eq!(st.etag.as_deref(), Some("\"v2\"")),
        other => panic!("{other:?}"),
    }
    assert_eq!(r.blob_rows(), 1);
    s.finish(1);
}

#[test]
fn a_304_that_nobody_asked_for_is_a_failure() {
    let r = rig_with(provider(), |_, s| respond(s, "304 Not Modified", &[], b""));
    let mut s = r.open();
    let f = failure(s.fetch_bytes(&r.spec("/photo")).unwrap_err());
    assert_eq!(f.class, RetryClass::Permanent);
    assert_eq!(f.status, Some(304));
    s.fail(&SessionError::Failed(f));
}

#[test]
fn an_etag_that_cannot_be_sent_is_refused_before_a_request() {
    let r = rig_with(provider(), serve_file(jpeg(100), "image/jpeg"));
    let mut s = r.open();
    for bad in ["", "a\r\nx-evil: 1", &"x".repeat(300), "caf\u{e9}"] {
        let f = failure(s.fetch_bytes(&r.spec("/p").if_none_match(bad)).unwrap_err());
        assert_eq!(f.kind, FailureKind::Request);
    }
    assert!(r.requests().is_empty());
    s.finish(0);
}

// ---- a missing file -------------------------------------------------------------------------

#[test]
fn a_404_is_a_missing_file_and_not_an_error() {
    let r = rig_with(provider(), |_, s| {
        respond(
            s,
            "404 Not Found",
            &[("content-type", "application/json")],
            br#"{"error":{"code":"ImageNotFound"}}"#,
        );
    });
    let mut s = r.open();
    assert_eq!(s.fetch_bytes(&r.spec("/nobody")).unwrap(), Fetched::Missing);
    assert_eq!(r.blob_rows(), 0);
    s.finish(0);
    assert_eq!(r.runs()[0]["status"], "succeeded");
}

#[test]
fn a_provider_can_call_a_404_a_failure_and_its_reason_is_cleaned() {
    let mut p = provider();
    p.classifier = Some(|status, _, body| {
        let text = String::from_utf8_lossy(body);
        (status == 404 && text.contains("ResourceNotFound")).then(|| Classified {
            class: RetryClass::Permanent,
            reason: format!("the address is wrong: {text}"),
            retry_after: None,
        })
    });
    let r = rig_with(p, |req, s| {
        let body = if target_of(req) == "/gone" {
            r#"{"error":"ImageNotFound"}"#.to_string()
        } else {
            format!(r#"{{"error":"ResourceNotFound","echo":"{SECRET}"}}"#)
        };
        respond(
            s,
            "404 Not Found",
            &[("content-type", "application/json")],
            body.as_bytes(),
        );
    });
    let mut s = r.open();
    assert_eq!(s.fetch_bytes(&r.spec("/gone")).unwrap(), Fetched::Missing);
    let f = failure(s.fetch_bytes(&r.spec("/wrong")).unwrap_err());
    assert_eq!(f.class, RetryClass::Permanent);
    assert!(f.reason.contains("the address is wrong"));
    assert!(
        !f.reason.contains(SECRET),
        "the reason is cleaned of the secret"
    );
    s.fail(&SessionError::Failed(f));
}

// ---- other statuses -------------------------------------------------------------------------

#[test]
fn a_throttle_is_a_retry_with_its_delay_and_a_refusal_of_the_credential_is_not() {
    let r = rig_with(provider(), |req, s| match target_of(req).as_str() {
        "/slow" => respond(
            s,
            "429 Too Many Requests",
            &[("retry-after", "7")],
            b"slow down",
        ),
        "/down" => respond(s, "503 Service Unavailable", &[], b""),
        "/deny" => respond(s, "403 Forbidden", &[("retry-after", "7")], b"no"),
        _ => respond(s, "201 Created", &[], b""),
    });
    let mut s = r.open();
    let f = failure(s.fetch_bytes(&r.spec("/slow")).unwrap_err());
    assert_eq!(
        (f.class, f.retry_after, f.status),
        (
            RetryClass::Retriable,
            Some(Duration::from_secs(7)),
            Some(429)
        )
    );
    let f = failure(s.fetch_bytes(&r.spec("/down")).unwrap_err());
    assert_eq!((f.class, f.status), (RetryClass::Retriable, Some(503)));
    let f = failure(s.fetch_bytes(&r.spec("/deny")).unwrap_err());
    assert_eq!((f.class, f.retry_after), (RetryClass::Permanent, None));
    // A success that is not a 200 is not a file.
    let f = failure(s.fetch_bytes(&r.spec("/other")).unwrap_err());
    assert_eq!((f.class, f.status), (RetryClass::Permanent, Some(201)));
    s.fail(&SessionError::Failed(f));
}

#[test]
fn a_redirect_is_not_followed() {
    let r = rig_with(provider(), |_, s| {
        respond(
            s,
            "302 Found",
            &[("location", "http://127.0.0.1:1/elsewhere")],
            b"",
        );
    });
    let mut s = r.open();
    let f = failure(s.fetch_bytes(&r.spec("/photo")).unwrap_err());
    assert_eq!(
        (f.kind, f.class),
        (FailureKind::Request, RetryClass::Permanent)
    );
    assert_eq!(r.requests().len(), 1);
    s.fail(&SessionError::Failed(f));
}

// ---- the cap --------------------------------------------------------------------------------

#[test]
fn a_declared_length_above_the_cap_is_refused_without_reading_the_body() {
    // The server declares 6 MiB and sends nothing of it: a client that waited for the body would
    // wait until its time limit.
    let r = rig_with(provider(), |_, s| {
        let head = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: image/jpeg\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            6 * MIB
        );
        let _ = s.write_all(head.as_bytes());
        std::thread::sleep(Duration::from_secs(5));
    });
    let started = Instant::now();
    let mut s = r.open();
    let f = failure(s.fetch_bytes(&r.spec("/big")).unwrap_err());
    assert_eq!(
        (f.kind, f.class),
        (FailureKind::Limit, RetryClass::Permanent)
    );
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "the body was waited for"
    );
    assert_eq!(r.blob_rows(), 0);
    s.fail(&SessionError::Failed(f));
}

#[test]
fn a_body_that_never_ends_is_stopped_at_the_cap_and_the_connection_is_dropped() {
    let written = Arc::new(AtomicUsize::new(usize::MAX));
    let w = written.clone();
    let r = rig_with(provider(), move |_, s| {
        w.store(endless(s, "image/jpeg", &jpeg(64)), Ordering::SeqCst);
    });
    let started = Instant::now();
    let mut s = r.open();
    let f = failure(
        s.fetch_bytes(&r.spec("/endless").max_bytes(64 * 1024))
            .unwrap_err(),
    );
    assert_eq!(
        (f.kind, f.class),
        (FailureKind::Limit, RetryClass::Permanent)
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    // The server's write failed: the client went away, long before the time limit and long
    // before the server ran out of body (64 MiB of it).
    let t = Instant::now();
    while r.media.finished.load(Ordering::SeqCst) == 0 && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        r.media.finished.load(Ordering::SeqCst),
        1,
        "the connection was not dropped"
    );
    assert!(written.load(Ordering::SeqCst) < 64 * MIB);
    assert_eq!(r.blob_rows(), 0, "nothing of a refused download is stored");
    s.fail(&SessionError::Failed(f));
}

#[test]
fn a_body_of_exactly_the_cap_is_kept_and_one_byte_more_is_not() {
    let cap = 64 * 1024;
    let r = rig_with(provider(), |req, s| {
        let n = if target_of(req) == "/exact" {
            64 * 1024
        } else {
            64 * 1024 + 1
        };
        respond(s, "200 OK", &[("content-type", "image/jpeg")], &jpeg(n));
    });
    let mut s = r.open();
    match s.fetch_bytes(&r.spec("/exact").max_bytes(cap)).unwrap() {
        Fetched::Stored(st) => assert_eq!(st.size, cap as u64),
        other => panic!("{other:?}"),
    }
    let f = failure(s.fetch_bytes(&r.spec("/over").max_bytes(cap)).unwrap_err());
    assert_eq!(f.kind, FailureKind::Limit);
    s.fail(&SessionError::Failed(f));
}

#[test]
fn the_cap_is_the_purposes_and_a_request_cannot_raise_it() {
    let r = rig_with(provider(), |req, s| {
        let n: usize = target_of(req).trim_start_matches('/').parse().unwrap();
        respond(s, "200 OK", &[("content-type", "image/jpeg")], &jpeg(n));
    });
    // The default is 5 MiB, and a request for 16 MiB is cut to it.
    let mut s = r.open();
    match s
        .fetch_bytes(&r.spec(&format!("/{}", 5 * MIB)).max_bytes(16 * MIB))
        .unwrap()
    {
        Fetched::Stored(st) => assert_eq!(st.size, 5 * MIB as u64),
        other => panic!("{other:?}"),
    }
    let f = failure(
        s.fetch_bytes(&r.spec(&format!("/{}", 5 * MIB + 1)).max_bytes(16 * MIB))
            .unwrap_err(),
    );
    assert_eq!(f.kind, FailureKind::Limit);
    s.fail(&SessionError::Failed(f));
    r.heal();
    // A purpose that declares 8 MiB takes 6 MiB, and not 9.
    let mut big = r.rt.session("c1", "media.big").unwrap();
    match big.fetch_bytes(&r.spec(&format!("/{}", 6 * MIB))).unwrap() {
        Fetched::Stored(st) => assert_eq!(st.size, 6 * MIB as u64),
        other => panic!("{other:?}"),
    }
    let f = failure(
        big.fetch_bytes(&r.spec(&format!("/{}", 9 * MIB)).max_bytes(16 * MIB))
            .unwrap_err(),
    );
    assert_eq!(f.kind, FailureKind::Limit);
    big.fail(&SessionError::Failed(f));
}

#[test]
fn a_purpose_cannot_ask_for_more_than_the_ceiling_of_a_call() {
    let p = SessionPurpose::inbound("x.y", "d", &[C::None], false).with_fetch_cap(1024 * MIB);
    assert_eq!(p.fetch_cap, MAX_BYTES_CEILING);
    assert_eq!(MAX_BYTES_CEILING, 16 * MIB);
    assert_eq!(
        SessionPurpose::inbound("x.y", "d", &[C::None], false).fetch_cap,
        5 * MIB
    );
    assert_eq!(SessionPurpose::outbound("x.z", "d").fetch_cap, 5 * MIB);
}

#[test]
fn the_bytes_of_a_download_count_against_the_limit_of_the_session() {
    let mut p = provider();
    p.sessions[0] =
        SessionPurpose::inbound("photos.fetch", "Fetch photos", &[C::PublicDirectory], true)
            .with_limits(SessionLimits {
                max_calls: 100,
                max_bytes: 10_000,
                lifetime: Duration::from_secs(60),
            });
    let r = rig_with(p, serve_file(jpeg(8_000), "image/jpeg"));
    let mut s = r.open();
    assert!(s.fetch_bytes(&r.spec("/a")).is_ok());
    assert!(s.has_room());
    assert!(s.fetch_bytes(&r.spec("/b")).is_ok());
    assert!(
        !s.has_room(),
        "16,000 bytes passed through a session of 10,000"
    );
    let f = failure(s.fetch_bytes(&r.spec("/c")).unwrap_err());
    assert_eq!(f.kind, FailureKind::Limit);
    assert_eq!(
        r.requests().len(),
        2,
        "the third download was not asked for"
    );
    s.fail(&SessionError::Failed(f));
}

#[test]
fn the_bytes_of_a_download_that_failed_part_way_count_against_the_limit_of_the_session() {
    let mut p = provider();
    p.sessions[0] =
        SessionPurpose::inbound("photos.fetch", "Fetch photos", &[C::PublicDirectory], true)
            .with_limits(SessionLimits {
                max_calls: 100,
                max_bytes: 40_000,
                lifetime: Duration::from_secs(60),
            });
    let r = rig_with(p, move |_, s| {
        endless(s, "image/jpeg", &jpeg(64));
    });
    let mut s = r.open();
    assert!(s.has_room());
    // The body runs past the cap of 64 KiB and is cut there: what was read is paid for.
    let f = failure(
        s.fetch_bytes(&r.spec("/endless").max_bytes(64 * 1024))
            .unwrap_err(),
    );
    assert_eq!(f.kind, FailureKind::Limit);
    assert!(
        !s.has_room(),
        "a body of more than 40,000 bytes was read and the session still has room"
    );
    let f2 = failure(s.fetch_bytes(&r.spec("/endless")).unwrap_err());
    assert_eq!(f2.kind, FailureKind::Limit);
    assert_eq!(
        r.requests().len(),
        1,
        "the second download was not asked for"
    );
    s.fail(&SessionError::Failed(f));
}

#[test]
fn the_type_returned_is_the_type_the_blob_is_kept_with() {
    let bytes = jpeg(3_000);
    let r = rig_with(provider(), serve_file(bytes.clone(), "image/jpeg"));
    // The same bytes were stored before, with another type: that is the type the blob is served
    // with, and the one the download reports.
    r.blobs
        .put(
            &bytes,
            NewBlob {
                content_type: "text/plain".into(),
                width: None,
                height: None,
                uploader: "user-1".into(),
                filename: "old.txt".into(),
            },
        )
        .unwrap();
    let mut s = r.open();
    match s.fetch_bytes(&r.spec("/again")).unwrap() {
        Fetched::Stored(st) => {
            let kept = r.blobs.info(&st.id).unwrap().unwrap().content_type;
            assert_eq!(st.content_type, kept);
        }
        other => panic!("{other:?}"),
    }
    s.finish(1);
}

// ---- the allow-list and the signature -------------------------------------------------------

#[test]
fn a_type_that_is_not_on_the_list_is_refused_and_its_body_is_not_read() {
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    let r = rig_with(provider(), move |req, s| {
        h.fetch_add(1, Ordering::SeqCst);
        match target_of(req).as_str() {
            "/json" => respond(s, "200 OK", &[("content-type", "application/json")], b"{}"),
            "/html" => respond(
                s,
                "200 OK",
                &[("content-type", "text/html")],
                b"<script>1</script>",
            ),
            "/none" => respond(s, "200 OK", &[], &jpeg(100)),
            _ => {
                // A page that is large and wrongly typed: the head says what it is, and the
                // body never comes.
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\ncontent-length: 4000000\r\nconnection: close\r\n\r\n",
                );
                std::thread::sleep(Duration::from_secs(5));
            }
        }
    });
    let started = Instant::now();
    let mut s = r.open();
    let f = failure(s.fetch_bytes(&r.spec("/json")).unwrap_err());
    assert_eq!(
        (f.kind, f.class),
        (FailureKind::Status, RetryClass::Permanent)
    );
    assert!(f.reason.contains("application/json"), "{}", f.reason);
    let f = failure(s.fetch_bytes(&r.spec("/html")).unwrap_err());
    assert!(f.reason.contains("text/html"));
    let f = failure(s.fetch_bytes(&r.spec("/none")).unwrap_err());
    assert!(f.reason.contains("no usable media type"), "{}", f.reason);
    let f = failure(s.fetch_bytes(&r.spec("/octet")).unwrap_err());
    assert!(f.reason.contains("application/octet-stream"));
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "a body of the wrong type was waited for"
    );
    assert_eq!(r.blob_rows(), 0);
    s.fail(&SessionError::Failed(f));
}

#[test]
fn bytes_that_are_not_what_the_declared_type_says_are_refused() {
    let r = rig_with(provider(), |req, s| match target_of(req).as_str() {
        // A PNG that is a JPEG, and a page that says it is a JPEG.
        "/swap" => respond(s, "200 OK", &[("content-type", "image/png")], &jpeg(2_000)),
        "/page" => respond(
            s,
            "200 OK",
            &[("content-type", "image/jpeg")],
            b"<html><body>log in</body></html>",
        ),
        "/short" => respond(s, "200 OK", &[("content-type", "image/png")], b"\x89PN"),
        "/png" => respond(s, "200 OK", &[("content-type", "image/png")], &png(500)),
        _ => respond(s, "200 OK", &[("content-type", "image/jpeg")], &[]),
    });
    let mut s = r.open();
    for path in ["/swap", "/page", "/short"] {
        let f = failure(s.fetch_bytes(&r.spec(path)).unwrap_err());
        assert!(
            f.reason.contains("not what the declared type says"),
            "{path}: {}",
            f.reason
        );
        assert_eq!(
            (f.kind, f.class),
            (FailureKind::Status, RetryClass::Permanent)
        );
    }
    assert!(matches!(
        s.fetch_bytes(&r.spec("/png")).unwrap(),
        Fetched::Stored(_)
    ));
    // An empty body is not a file.
    let f = failure(s.fetch_bytes(&r.spec("/empty")).unwrap_err());
    assert!(f.reason.contains("no bytes"));
    assert_eq!(r.blob_rows(), 1, "only the PNG was kept");
    s.fail(&SessionError::Failed(f));
}

#[test]
fn a_download_with_the_wrong_first_bytes_is_stopped_when_they_come() {
    let written = Arc::new(AtomicUsize::new(usize::MAX));
    let w = written.clone();
    let r = rig_with(provider(), move |_, s| {
        w.store(
            endless(s, "image/png", b"<?xml version=\"1.0\"?><svg"),
            Ordering::SeqCst,
        );
    });
    let mut s = r.open();
    let f = failure(s.fetch_bytes(&r.spec("/svg")).unwrap_err());
    assert!(f.reason.contains("not what the declared type says"));
    let t = Instant::now();
    while r.media.finished.load(Ordering::SeqCst) == 0 && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(r.media.finished.load(Ordering::SeqCst), 1);
    assert!(
        written.load(Ordering::SeqCst) < 64 * MIB,
        "the whole body was taken"
    );
    s.fail(&SessionError::Failed(f));
}

#[test]
fn a_request_that_accepts_everything_or_active_content_is_refused_before_a_request() {
    let r = rig_with(provider(), serve_file(jpeg(100), "image/jpeg"));
    let mut s = r.open();
    let store = || BlobTarget::new("user-7", "", "");
    let url = r.url("/p");
    let cases: Vec<FetchSpec> = vec![
        FetchSpec::new(&url, &[], store()),
        FetchSpec::new(&url, &["*/*"], store()),
        FetchSpec::new(&url, &["image/*"], store()),
        FetchSpec::new(&url, &["image/svg+xml"], store()),
        FetchSpec::new(&url, &["image/jpeg", "text/html"], store()),
        FetchSpec::new(&url, &["application/xhtml+xml"], store()),
        FetchSpec::new(&url, &["application/atom+xml"], store()),
        FetchSpec::new(&url, &["text/javascript"], store()),
        FetchSpec::new(&url, &["Image/JPEG"], store()),
        FetchSpec::new(&url, &["image jpeg"], store()),
        FetchSpec::new(&url, &["image/jpeg"], store()).max_bytes(0),
        FetchSpec::new(&url, &["image/jpeg"], store()).expect_sha256("abc"),
        FetchSpec::new("", &["image/jpeg"], store()),
        FetchSpec::new(&url, &["image/jpeg"], BlobTarget::new("", "", "")),
        FetchSpec::new(&url, &["image/jpeg"], BlobTarget::new("u", "a.b.c", "")),
        FetchSpec::new(&url, &["image/jpeg"], BlobTarget::new("u", "no field", "")),
    ];
    for (i, spec) in cases.iter().enumerate() {
        let f = failure(s.fetch_bytes(spec).unwrap_err());
        assert_eq!(
            (f.kind, f.class),
            (FailureKind::Request, RetryClass::Permanent),
            "case {i}"
        );
    }
    assert!(
        r.requests().is_empty(),
        "a request was made for a refused spec"
    );
    s.finish(0);
}

#[test]
fn a_download_belongs_to_a_purpose_that_brings_data_in() {
    let r = rig_with(provider(), serve_file(jpeg(100), "image/jpeg"));
    let mut s = r.rt.session("c1", "notes.send").unwrap();
    let f = failure(s.fetch_bytes(&r.spec("/p")).unwrap_err());
    assert_eq!(f.kind, FailureKind::Request);
    assert!(r.requests().is_empty());
    s.fail(&SessionError::Failed(f));
}

// ---- the checksum ---------------------------------------------------------------------------

#[test]
fn a_checksum_that_does_not_match_stores_nothing() {
    let bytes = jpeg(4_000);
    let r = rig_with(provider(), serve_file(bytes.clone(), "image/jpeg"));
    let mut s = r.open();
    let right = id_of(&bytes);
    let wrong = id_of(b"something else");
    let f = failure(
        s.fetch_bytes(&r.spec("/p").expect_sha256(&wrong))
            .unwrap_err(),
    );
    assert!(f.reason.contains("checksum"));
    assert_eq!(
        (f.kind, f.class),
        (FailureKind::Status, RetryClass::Permanent)
    );
    assert_eq!(r.blob_rows(), 0);
    // The right one, in capitals too, is kept.
    assert!(matches!(
        s.fetch_bytes(&r.spec("/p").expect_sha256(&right.to_uppercase()))
            .unwrap(),
        Fetched::Stored(_)
    ));
    assert_eq!(r.blob_rows(), 1);
    s.fail(&SessionError::Failed(f));
}

// ---- the gates ------------------------------------------------------------------------------

#[test]
fn a_host_the_provider_did_not_name_is_never_reached_and_no_credential_leaves() {
    let other = media(serve_file(jpeg(100), "image/jpeg"));
    let r = rig_with(provider(), serve_file(jpeg(100), "image/jpeg"));
    let mut s = r.open();
    // The same address with a name the provider did not declare, and a literal other address.
    for url in [
        format!("http://localhost:{}/p", other.port),
        format!("http://[::1]:{}/p", other.port),
        format!("http://127.0.0.2:{}/p", other.port),
        "https://example.com/p".to_string(),
    ] {
        let spec = FetchSpec::new(url, &["image/jpeg"], BlobTarget::new("u", "", ""));
        let f = failure(s.fetch_bytes(&spec).unwrap_err());
        assert_eq!(
            (f.kind, f.class),
            (FailureKind::Request, RetryClass::Permanent)
        );
    }
    assert!(other.seen.lock().unwrap().is_empty());
    assert!(r.requests().is_empty());
    s.finish(0);
}

#[test]
fn a_withdrawn_consent_stops_the_next_download_with_no_request() {
    let r = rig_with(provider(), serve_file(jpeg(1_000), "image/jpeg"));
    let mut s = r.open();
    s.recheck_every(Duration::ZERO);
    assert!(s.fetch_bytes(&r.spec("/a")).is_ok());
    r.b.update(
        CONSENT,
        "k1",
        json!({"state": "withdrawn"}).as_object().unwrap(),
    )
    .unwrap();
    let e = s.fetch_bytes(&r.spec("/b")).unwrap_err();
    assert!(e.is_blocked(), "{e:?}");
    assert!(
        matches!(
            e,
            SessionError::Refused(Refusal::NoConsent | Refusal::ConsentWithdrawn)
        ),
        "{e:?}"
    );
    assert_eq!(r.requests().len(), 1);
    // And the next after it is refused without asking again.
    assert!(s.fetch_bytes(&r.spec("/c")).is_err());
    assert_eq!(r.requests().len(), 1);
    s.fail(&e);
}

#[test]
fn a_build_with_no_blob_store_downloads_nothing() {
    let r = rig_on(provider(), serve_file(jpeg(100), "image/jpeg"), false);
    let mut s = r.open();
    let f = failure(s.fetch_bytes(&r.spec("/p")).unwrap_err());
    assert_eq!(
        (f.kind, f.class),
        (FailureKind::Request, RetryClass::Permanent)
    );
    assert!(f.reason.contains("no blob store"));
    assert!(
        r.requests().is_empty(),
        "the provider was asked for a file that had nowhere to go"
    );
    s.fail(&SessionError::Failed(f));
}

#[test]
fn a_busy_blob_store_is_a_retry_after_the_bytes_came() {
    let r = rig_with(provider(), serve_file(jpeg(1_000), "image/jpeg"));
    let mut s = r.open();
    // The store goes busy after the session opened and before the bytes are kept (the session
    // reads nothing of the store while the file is on its way).
    r.flaky.set(Mode::Reads);
    let e = s.fetch_bytes(&r.spec("/p")).unwrap_err();
    assert_eq!(e.class(), RetryClass::Retriable);
    assert!(
        matches!(e, SessionError::Refused(Refusal::StoreBusy)),
        "{e:?}"
    );
    r.flaky.set(Mode::Healthy);
    assert_eq!(r.blob_rows(), 0);
    s.fail(&e);
    assert_eq!(r.runs()[0]["status"], "retrying");
}

// ---- time -----------------------------------------------------------------------------------

#[test]
fn a_body_that_drips_is_given_up_at_the_time_limit_of_the_call() {
    let r = rig_with(provider(), |_, s| {
        let _ = s.write_all(
            b"HTTP/1.1 200 OK\r\ncontent-type: image/jpeg\r\nconnection: close\r\n\r\n\xFF\xD8\xFF\xE0",
        );
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(100));
            if s.write_all(b"x").is_err() {
                return;
            }
        }
    });
    let started = Instant::now();
    let mut s = r.open();
    let f = failure(
        s.fetch_bytes(&r.spec("/drip").timeout(Duration::from_secs(1)))
            .unwrap_err(),
    );
    assert_eq!(
        (f.kind, f.class),
        (FailureKind::Network, RetryClass::Retriable)
    );
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(r.blob_rows(), 0);
    s.fail(&SessionError::Failed(f));
}

// ---- the credential -------------------------------------------------------------------------

#[test]
fn the_module_cannot_name_a_credential_and_no_failure_carries_one() {
    let r = rig_with(provider(), |req, s| {
        // A server that echoes the credential it was sent.
        let auth = header_of(req, "authorization").unwrap_or_default();
        respond(s, "500 Server Error", &[], auth.as_bytes());
    });
    let mut s = r.open();
    let f = failure(s.fetch_bytes(&r.spec("/p")).unwrap_err());
    assert!(!f.reason.contains(SECRET), "{}", f.reason);
    // The credential is not a header of the module's.
    let mut req = CallRequest::get(r.url("/p")).header("authorization", "Bearer mine");
    req.limits = CallLimits::default();
    assert!(s.call(req).is_err());
    s.fail(&SessionError::Failed(f));
    r.heal();
}
