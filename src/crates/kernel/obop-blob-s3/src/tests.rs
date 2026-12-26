//! The store against a scripted S3 on a loopback port, and, when `OBOP_TEST_DOCKER=1`, against a
//! real S3 server (SeaweedFS) in a container of its own. No call goes to a real provider.

use super::*;
use obop_storage::blob::{Blobs, Catalog, NewBlob, id_of};
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

const ACCESS: &str = "AKTEST123";
const SECRET: &str = "s3-secret-value";
const BLOB_KEY: &str = "a-test-blob-key-of-32-characters!";
const OTHER_KEY: &str = "another-test-key-of-32-characters";

#[derive(Default)]
struct State {
    objects: BTreeMap<String, Vec<u8>>,
    /// Answers for the next requests, before anything else: status, extra header, body.
    faults: VecDeque<(u16, String, String)>,
    /// `METHOD target` of every request.
    seen: Vec<String>,
    page: usize,
    versioning: String,
}

struct Fake {
    base: String,
    st: Arc<Mutex<State>>,
}

fn error_xml(code: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><Error><Code>{code}</Code><Message>{ACCESS} {SECRET}</Message></Error>"
    )
}

fn answer(c: &mut TcpStream, status: u16, extra: &str, body: &[u8], head: bool) {
    let _ = write!(
        c,
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n",
        body.len()
    );
    if !head {
        let _ = c.write_all(body);
    }
}

fn serve(mut c: TcpStream, st: &Mutex<State>, host: &str) {
    let mut r = BufReader::new(c.try_clone().unwrap());
    let mut line = String::new();
    if r.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = line.split_whitespace();
    let (method, target) = (
        parts.next().unwrap().to_string(),
        parts.next().unwrap().to_string(),
    );
    let mut h = BTreeMap::new();
    loop {
        let mut l = String::new();
        r.read_line(&mut l).unwrap();
        let Some((k, v)) = l.trim_end().split_once(':') else {
            break;
        };
        h.insert(k.to_ascii_lowercase(), v.trim().to_string());
    }
    let len = h.get("content-length").map_or(0, |v| v.parse().unwrap());
    let mut body = vec![0; len];
    r.read_exact(&mut body).unwrap();

    let mut st = st.lock().unwrap();
    st.seen.push(format!("{method} {target}"));
    let head = method == "HEAD";
    if let Some((status, extra, text)) = st.faults.pop_front() {
        return answer(&mut c, status, &extra, text.as_bytes(), head);
    }
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    // What a real server checks: the body is the one that was signed, and the signature holds.
    let want = authorization(&Signing {
        method: &method,
        host,
        path,
        query,
        body_sha256: &sha256_hex(&body),
        date: &h["x-amz-date"],
        region: "auto",
        access_key: ACCESS,
        secret_key: SECRET,
    });
    if h.get("host").map(String::as_str) != Some(host) || h.get("authorization") != Some(&want) {
        let e = error_xml("SignatureDoesNotMatch");
        return answer(&mut c, 403, "", e.as_bytes(), head);
    }
    if path == "/files" {
        if query == "versioning=" {
            let x = format!(
                "<VersioningConfiguration>{}</VersioningConfiguration>",
                st.versioning
            );
            return answer(&mut c, 200, "", x.as_bytes(), false);
        }
        let q = |n: &str| {
            query
                .split('&')
                .find_map(|p| p.strip_prefix(n)?.strip_prefix('='))
                .unwrap_or("")
                .replace("%2F", "/")
                .replace("%2B", "+")
        };
        let from: usize = q("continuation-token")
            .trim_start_matches("a+/")
            .parse()
            .unwrap_or(0);
        let all: Vec<_> = st
            .objects
            .keys()
            .filter(|k| k.starts_with(&q("prefix")))
            .collect();
        let page = st.page.max(1);
        let mut x = String::from("<ListBucketResult>");
        for k in all.iter().skip(from).take(page) {
            x.push_str(&format!("<Contents><Key>{k}</Key></Contents>"));
        }
        if from + page < all.len() {
            x.push_str(&format!(
                "<IsTruncated>true</IsTruncated><NextContinuationToken>a+/{}</NextContinuationToken>",
                from + page
            ));
        }
        x.push_str("</ListBucketResult>");
        return answer(&mut c, 200, "", x.as_bytes(), false);
    }
    let name = path.strip_prefix("/files/").unwrap().to_string();
    match method.as_str() {
        "PUT" => {
            st.objects.insert(name, body);
            answer(&mut c, 200, "", b"", false);
        }
        "DELETE" => {
            st.objects.remove(&name);
            answer(&mut c, 204, "", b"", false);
        }
        _ => match st.objects.get(&name) {
            Some(b) => answer(&mut c, 200, "", b, head),
            None => answer(&mut c, 404, "", error_xml("NoSuchKey").as_bytes(), head),
        },
    }
}

impl Fake {
    fn start() -> Fake {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = l.local_addr().unwrap().to_string();
        let st = Arc::new(Mutex::new(State {
            page: 1000,
            ..State::default()
        }));
        let (s, h) = (st.clone(), host.clone());
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                serve(c, &s, &h);
            }
        });
        Fake {
            base: format!("http://{host}"),
            st,
        }
    }

    fn config(&self, place: &str, key: &str, previous: &str) -> Config {
        let mut c = Config::from_vars(place, &|n| {
            Some(match n {
                "OBOP_S3_ENDPOINT" => self.base.clone(),
                "OBOP_S3_ACCESS_KEY_ID" => ACCESS.into(),
                "OBOP_S3_SECRET_ACCESS_KEY" => SECRET.into(),
                "OBOP_BLOB_KEY" => key.into(),
                "OBOP_BLOB_KEY_PREVIOUS" => previous.into(),
                _ => return None,
            })
        })
        .unwrap();
        c.retry_pause = Duration::from_millis(1);
        c.max_attempts = 3;
        c
    }

    fn store(&self) -> S3Bytes {
        S3Bytes::new(self.config("files", BLOB_KEY, "")).unwrap()
    }

    fn fail(&self, status: u16, extra: &str, body: &str) {
        let f = (status, extra.to_string(), body.to_string());
        self.st.lock().unwrap().faults.push_back(f);
    }

    fn seen(&self) -> usize {
        self.st.lock().unwrap().seen.len()
    }
}

fn read(r: Option<Box<dyn Read + Send>>) -> Vec<u8> {
    let mut v = Vec::new();
    r.expect("the file is there").read_to_end(&mut v).unwrap();
    v
}

fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 31 % 251) as u8).collect()
}

/// What any S3 store must do; run against the fake and against a real server.
fn exercise(s: &S3Bytes) {
    // Around the size of a sealed chunk (64 KiB), empty, and several chunks.
    let mut keys = Vec::new();
    for n in [0, 1, 65_535, 65_536, 65_537, 3_000_000] {
        let data = pattern(n);
        let key = id_of(&data);
        s.put(&key, &data).unwrap();
        s.put(&key, &data).unwrap();
        assert_eq!(read(s.open(&key).unwrap()), data, "{n} bytes");
        keys.push(key);
    }
    let thumb = format!("{}.w640", keys[1]);
    s.put(&thumb, b"small").unwrap();
    keys.push(thumb.clone());
    let mut listed = s.keys().unwrap();
    listed.sort();
    keys.sort();
    assert_eq!(listed, keys);

    assert!(s.delete(&thumb).unwrap());
    assert!(!s.delete(&thumb).unwrap(), "it is gone already");
    assert!(s.open(&thumb).unwrap().is_none());
    let probe = s.probe().unwrap();
    assert_ne!(probe.versioned, Some(true));
    assert_eq!(
        s.keys().unwrap().len(),
        keys.len() - 1,
        "the probe cleans up"
    );
}

#[test]
fn files_go_in_and_come_out_of_the_bucket_unchanged() {
    exercise(&Fake::start().store());
}

#[test]
fn the_bucket_holds_ciphertext_only() {
    let fake = Fake::start();
    let text = b"salary of Ada: 100000 ".repeat(5000);
    let key = id_of(&text);
    fake.store().put(&key, &text).unwrap();
    let st = fake.st.lock().unwrap();
    let raw = &st.objects[&key];
    assert!(!raw.windows(6).any(|w| w == b"salary"));
    assert!(!raw.windows(8).any(|w| w == &BLOB_KEY.as_bytes()[..8]));
}

#[test]
fn a_changed_cut_or_swapped_object_is_refused() {
    let fake = Fake::start();
    let s = fake.store();
    let (a, b) = (pattern(200_000), vec![7u8; 200_000]);
    let (ka, kb) = (id_of(&a), id_of(&b));
    s.put(&ka, &a).unwrap();
    s.put(&kb, &b).unwrap();
    let raw = fake.st.lock().unwrap().objects[&ka].clone();
    let read_it = || -> std::result::Result<Vec<u8>, String> {
        let mut out = Vec::new();
        s.open(&ka)?
            .unwrap()
            .read_to_end(&mut out)
            .map_err(|e| e.to_string())?;
        Ok(out)
    };
    let set = |v: Vec<u8>| {
        fake.st.lock().unwrap().objects.insert(ka.clone(), v);
    };
    assert_eq!(read_it().unwrap(), a);
    for at in [0, 20, 100, raw.len() / 2, raw.len() - 1] {
        let mut bad = raw.clone();
        bad[at] ^= 1;
        set(bad);
        assert!(read_it().is_err(), "a changed byte at {at}");
    }
    for len in [0, 5, 100, raw.len() / 2, raw.len() - 1] {
        set(raw[..len].to_vec());
        assert!(read_it().is_err(), "cut to {len}");
    }
    let swapped = fake.st.lock().unwrap().objects[&kb].clone();
    set(swapped);
    assert!(read_it().is_err(), "another file under this name");
    set(b"a plain file somebody copied in".to_vec());
    assert!(read_it().is_err(), "a file obop never sealed");
}

#[test]
fn a_new_key_opens_old_files_only_while_the_old_one_is_listed() {
    let fake = Fake::start();
    let key = id_of(b"x");
    fake.store().put(&key, b"x").unwrap();
    let with = |prev: &str| S3Bytes::new(fake.config("files", OTHER_KEY, prev)).unwrap();
    assert_eq!(read(with(BLOB_KEY).open(&key).unwrap()), b"x");
    let e = with("").open(&key).err().unwrap();
    assert!(e.contains("OBOP_BLOB_KEY_PREVIOUS"), "{e}");
    assert!(!e.contains(BLOB_KEY) && !e.contains(OTHER_KEY), "{e}");
}

#[test]
fn a_list_goes_through_every_page_and_stays_in_the_prefix() {
    let fake = Fake::start();
    let s = S3Bytes::new(fake.config("files/one/a", BLOB_KEY, "")).unwrap();
    let mut want: Vec<_> = (0..7u8).map(|i| id_of(&[i])).collect();
    for k in &want {
        s.put(k, b"x").unwrap();
    }
    {
        let mut st = fake.st.lock().unwrap();
        st.page = 2;
        for other in ["one/a/notes.txt", "one/b/", ""] {
            st.objects
                .insert(format!("{other}{}", id_of(b"other")), vec![]);
        }
    }
    let mut got = s.keys().unwrap();
    got.sort();
    want.sort();
    assert_eq!(got, want);
    // A page that says there is more and not where is an error, never a short list.
    fake.fail(
        200,
        "",
        "<ListBucketResult><IsTruncated>true</IsTruncated></ListBucketResult>",
    );
    assert!(s.keys().is_err());
}

#[test]
fn a_missing_bucket_or_a_refusal_is_not_a_missing_file() {
    let fake = Fake::start();
    let s = fake.store();
    let key = id_of(b"x");
    assert!(s.open(&key).unwrap().is_none());
    for (status, code, want) in [
        (404, "NoSuchBucket", "no such bucket"),
        (403, "AccessDenied", "no right"),
        (403, "InvalidAccessKeyId", "OBOP_S3_ACCESS_KEY_ID"),
        (403, "RequestTimeTooSkewed", "clock"),
    ] {
        fake.fail(status, "", &error_xml(code));
        let e = s.open(&key).err().unwrap();
        assert!(e.contains(want) && e.contains(code), "{e}");
        // The message of the storage, which may repeat the request, is left out.
        assert!(!e.contains(SECRET) && !e.contains(ACCESS), "{e}");
    }
}

#[test]
fn transient_failures_are_retried_a_bounded_number_of_times() {
    let fake = Fake::start();
    let s = fake.store();
    let key = id_of(b"x");
    fake.fail(503, "", &error_xml("SlowDown"));
    fake.fail(429, "", "");
    s.put(&key, b"x").unwrap();
    assert_eq!(fake.seen(), 3);
    for _ in 0..3 {
        fake.fail(500, "", "");
    }
    let e = s.put(&key, b"x").unwrap_err();
    assert!(e.contains("500") && e.contains("3 attempts"), "{e}");
    assert_eq!(fake.seen(), 6);
    fake.fail(403, "", &error_xml("AccessDenied"));
    assert!(s.put(&key, b"x").is_err());
    assert_eq!(fake.seen(), 7, "a refusal is not retried");
}

#[test]
fn a_redirect_is_not_followed() {
    let (fake, other) = (Fake::start(), Fake::start());
    let to = format!("Location: {}/files/x\r\n", other.base);
    for status in [301, 307] {
        fake.fail(status, &to, "");
        assert!(fake.store().put(&id_of(b"x"), b"x").is_err());
        fake.fail(status, &to, "");
        assert!(fake.store().open(&id_of(b"x")).is_err());
    }
    assert_eq!(other.seen(), 0);
}

#[test]
fn a_bad_key_is_refused_before_anything_is_sent() {
    let fake = Fake::start();
    let s = fake.store();
    for bad in [
        "",
        "../x",
        "a",
        &"A".repeat(64),
        &format!("{}/x", id_of(b"x")),
    ] {
        assert!(s.put(bad, b"x").is_err());
        assert!(s.open(bad).is_err());
        assert!(s.delete(bad).is_err());
    }
    assert_eq!(fake.seen(), 0);
}

#[test]
fn the_check_says_when_the_bucket_keeps_versions() {
    let fake = Fake::start();
    for (status, want) in [
        ("", false),
        ("<Status>Enabled</Status>", true),
        ("<Status>Suspended</Status>", true),
    ] {
        fake.st.lock().unwrap().versioning = status.into();
        let p = fake.store().probe().unwrap();
        assert_eq!((p.place.as_str(), p.versioned), ("files", Some(want)));
    }
    assert!(fake.st.lock().unwrap().objects.is_empty());
}

#[test]
fn the_settings_are_checked_and_never_repeated() {
    let good = |n: &str| {
        Some(
            match n {
                "OBOP_S3_ENDPOINT" => "https://eu-central-2.storage.example",
                "OBOP_S3_ACCESS_KEY_ID" => ACCESS,
                "OBOP_S3_SECRET_ACCESS_KEY" => SECRET,
                "OBOP_BLOB_KEY" => BLOB_KEY,
                _ => return None,
            }
            .to_string(),
        )
    };
    let c = Config::from_vars("files/a/b/", &good).unwrap();
    assert_eq!((c.prefix.as_str(), c.region.as_str()), ("a/b/", "auto"));
    let shown = format!("{c:?}");
    for secret in [ACCESS, SECRET, BLOB_KEY] {
        assert!(!shown.contains(secret), "{shown}");
    }
    let with = |name: &'static str, value: &'static str| {
        Config::from_vars("files", &move |n| {
            if n == name {
                Some(value.to_string())
            } else {
                good(n)
            }
        })
    };
    for name in [
        "OBOP_S3_ENDPOINT",
        "OBOP_S3_ACCESS_KEY_ID",
        "OBOP_S3_SECRET_ACCESS_KEY",
        "OBOP_BLOB_KEY",
    ] {
        assert!(with(name, " ").unwrap_err().contains(name));
    }
    for bad in [
        "http://storage.example",
        "http://localhost:9000",
        "ftp://127.0.0.1",
        "https://user:pw@storage.example",
        "https://storage.example/bucket",
        "https://storage.example/?x=1",
        "storage.example",
    ] {
        let e = with("OBOP_S3_ENDPOINT", bad).unwrap_err();
        assert!(e.contains("OBOP_S3_ENDPOINT") && !e.contains("pw"), "{e}");
    }
    assert!(with("OBOP_S3_ENDPOINT", "http://127.0.0.1:9000/").is_ok());
    assert!(with("OBOP_S3_REGION", "a/b").is_err());
    let e = with("OBOP_BLOB_KEY", "too-short").unwrap_err();
    assert!(
        e.contains("OBOP_BLOB_KEY") && !e.contains("too-short"),
        "{e}"
    );
    for bad in [
        "",
        "ab",
        "Files",
        "-files",
        "a..b",
        "files//x",
        "files/../x",
        "files/a b",
    ] {
        assert!(Config::from_vars(bad, &good).is_err(), "{bad}");
    }
}

#[test]
fn the_catalogue_backup_and_restore_work_over_a_bucket_unchanged() {
    let (fake, other) = (Fake::start(), Fake::start());
    let catalog = |f: &Fake| {
        Catalog::new(
            obop_storage::open("memory:").unwrap(),
            Arc::new(f.store()) as Arc<dyn BlobBytes>,
        )
    };
    let c = catalog(&fake);
    let info = c.put(b"the picture", NewBlob::default()).unwrap();
    let all: Vec<_> = c.export().unwrap().map(|b| b.unwrap()).collect();
    let restored = catalog(&other);
    restored.import(&all[0]).unwrap();
    assert_eq!(
        restored.read_all(&info.id, 1000).unwrap().unwrap(),
        b"the picture"
    );
    // A file nobody holds leaves the bucket.
    assert_eq!(c.gc(0).unwrap(), 1);
    assert!(fake.st.lock().unwrap().objects.is_empty());
}

// ---- a real S3 server -----------------------------------------------------------------------

/// SeaweedFS 4.59, by digest.
const IMAGE: &str =
    "chrislusf/seaweedfs@sha256:99e4fa17c0e5e449e75faa67957a6216b4c342f9c5ab868474c25d5f028c3aef";

struct Container(String);

impl Drop for Container {
    fn drop(&mut self) {
        let _ = docker(&["rm", "-f", &self.0]);
    }
}

fn docker(args: &[&str]) -> String {
    let o = std::process::Command::new("docker")
        .args(args)
        .output()
        .expect("docker runs");
    assert!(
        o.status.success(),
        "docker {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap().trim().to_string()
}

#[test]
fn a_real_s3_server_accepts_the_requests() {
    if std::env::var("OBOP_TEST_DOCKER").as_deref() != Ok("1") {
        eprintln!("skipped: set OBOP_TEST_DOCKER=1 to run against SeaweedFS in Docker");
        return;
    }
    let access = format!("AWS_ACCESS_KEY_ID={ACCESS}");
    let secret = format!("AWS_SECRET_ACCESS_KEY={SECRET}");
    let c = Container(docker(&[
        "run",
        "-d",
        "-p",
        "127.0.0.1::8333",
        "-e",
        &access,
        "-e",
        &secret,
        IMAGE,
        "server",
        "-s3",
        "-dir=/data",
    ]));
    let addr = docker(&["port", &c.0, "8333/tcp"]);
    let addr = addr.lines().next().unwrap();
    let vars = |secret: &str| {
        let (addr, secret) = (addr.to_string(), secret.to_string());
        Config::from_vars("obop-test/instance", &move |n| {
            Some(match n {
                "OBOP_S3_ENDPOINT" => format!("http://{addr}"),
                "OBOP_S3_ACCESS_KEY_ID" => ACCESS.into(),
                "OBOP_S3_SECRET_ACCESS_KEY" => secret.clone(),
                "OBOP_BLOB_KEY" => BLOB_KEY.into(),
                _ => return None,
            })
        })
        .unwrap()
    };
    let s = S3Bytes::new(vars(SECRET)).unwrap();
    // The server is up when it makes the bucket.
    let made = (0..60).any(|_| {
        std::thread::sleep(Duration::from_secs(1));
        s.send("PUT", "/obop-test", "", b"", &sha256_hex(b""))
            .is_ok_and(|r| r.status().as_u16() == 200)
    });
    assert!(made, "{}", docker(&["logs", "--tail", "30", &c.0]));
    exercise(&s);

    // It is the signature that lets a request in.
    let e = S3Bytes::new(vars("a wrong secret"))
        .unwrap()
        .put(&id_of(b"x"), b"x")
        .unwrap_err();
    assert!(e.contains("403"), "{e}");
}
