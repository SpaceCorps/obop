//! Uploaded files in an S3-compatible bucket: one more implementation of
//! [`obop_storage::blob::BlobBytes`] (D60, D112), made for Sliplane Object Storage. Every image
//! and file field of every module uses it once it is configured; a module never sees the bucket
//! or its credentials, and reading a file goes through the same access rules as before.
//!
//! Select it with `OBOP_BLOB_STORE=s3://<bucket>` or `s3://<bucket>/<prefix>`. Each blob is one
//! object named by its key (`<64 hex>` or `<64 hex>.w<width>`) and sealed before it is sent
//! (`seal.rs`). Requests are signed with Signature Version 4 (`sigv4.rs`) and go over `https`
//! only, never through a redirect. Requests that fail with 429 or 5xx, or on the wire, are
//! retried a bounded number of times with a growing pause. No credential is ever put in a URL, a
//! log line or an error message.

mod seal;
mod sigv4;
#[cfg(test)]
mod tests;

use obop_keys::KeyRing;
use obop_storage::Result;
use obop_storage::blob::{BlobBytes, valid_key};
use sigv4::{Signing, amz_date, authorization, encode, sha256_hex};
use std::io::Read;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The scheme of the `OBOP_BLOB_STORE` setting.
pub const SCHEME: &str = "s3://";

/// Where the store is, who it acts as and what it seals with.
#[derive(Clone)]
pub struct Config {
    pub bucket: String,
    /// Empty, or a path that ends with `/`.
    pub prefix: String,
    /// `https://host` with an optional port and nothing after it.
    pub endpoint: String,
    pub region: String,
    pub access_key: String,
    pub secret_key: String,
    /// The current key seals; every key of the ring opens.
    pub ring: KeyRing,
    /// The first pause between two attempts; it doubles each time.
    pub retry_pause: Duration,
    /// Attempts per request, the first included.
    pub max_attempts: u32,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("bucket", &self.bucket)
            .field("prefix", &self.prefix)
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .field("credentials", &"<redacted>")
            .finish()
    }
}

fn valid_bucket(s: &str) -> bool {
    let edge = |b: Option<&u8>| b.is_some_and(u8::is_ascii_alphanumeric);
    (3..=63).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'.')
        && edge(s.as_bytes().first())
        && edge(s.as_bytes().last())
        && !s.contains("..")
}

/// `a/b` or `a/b/` as `a/b/`; characters that need no encoding only, and no empty, `.` or `..`
/// part, so the path that is signed is the path that is sent.
fn clean_prefix(raw: &str) -> Option<String> {
    let p = raw.strip_suffix('/').unwrap_or(raw);
    if p.is_empty() {
        return Some(String::new());
    }
    let part = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
    };
    (p.len() <= 200 && p.split('/').all(part)).then(|| format!("{p}/"))
}

/// The endpoint without its trailing slash. Plain `http` is for a literal loopback address only
/// (a test server on this machine).
fn clean_endpoint(raw: &str) -> Result<String> {
    let bad = || {
        "OBOP_S3_ENDPOINT must be the https address of the storage, without the bucket name, for example https://eu-central-2.storage.impossibleapi.net"
            .to_string()
    };
    let u = url::Url::parse(raw.trim()).map_err(|_| bad())?;
    let loopback = match u.host() {
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        _ => false,
    };
    let plain = u.username().is_empty()
        && u.password().is_none()
        && u.path() == "/"
        && u.query().is_none()
        && u.fragment().is_none();
    if !plain || !(u.scheme() == "https" || (u.scheme() == "http" && loopback)) {
        return Err(bad());
    }
    Ok(u.as_str().trim_end_matches('/').to_string())
}

/// `bucket` or `bucket/prefix`, what follows `s3://` in the setting.
fn parse_place(place: &str) -> Result<(String, String)> {
    let (bucket, prefix) = place.split_once('/').unwrap_or((place, ""));
    if !valid_bucket(bucket) {
        return Err("OBOP_BLOB_STORE: s3:// must be followed by the name of a bucket (3 to 63 lowercase letters, digits, dots and hyphens)".into());
    }
    let prefix = clean_prefix(prefix).ok_or(
        "OBOP_BLOB_STORE: the prefix after the bucket may have letters, digits, '-', '_', '.' and single '/' only",
    )?;
    Ok((bucket.into(), prefix))
}

impl Config {
    /// The bucket and prefix from `place` (what follows `s3://`), the rest from the environment.
    pub fn from_env(place: &str) -> Result<Self> {
        Self::from_vars(place, &|name| std::env::var(name).ok())
    }

    /// [`Config::from_env`] with the variables given by a function.
    pub fn from_vars(place: &str, var: &dyn Fn(&str) -> Option<String>) -> Result<Self> {
        let get = |name: &str| {
            var(name)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let need = |name: &str| {
            get(name).ok_or_else(|| {
                format!(
                    "{name} is not set: file storage in a bucket needs OBOP_S3_ENDPOINT, OBOP_S3_ACCESS_KEY_ID, OBOP_S3_SECRET_ACCESS_KEY and OBOP_BLOB_KEY (see docs/DEPLOY.md, File storage)"
                )
            })
        };
        let (bucket, prefix) = parse_place(place)?;
        let endpoint = clean_endpoint(&need("OBOP_S3_ENDPOINT")?)?;
        let region = get("OBOP_S3_REGION").unwrap_or_else(|| "auto".into());
        if !region
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err("OBOP_S3_REGION may have letters, digits and '-' only".into());
        }
        let access_key = need("OBOP_S3_ACCESS_KEY_ID")?;
        if !access_key
            .bytes()
            .all(|c| c.is_ascii_graphic() && c != b'/' && c != b',')
        {
            return Err("OBOP_S3_ACCESS_KEY_ID has characters an access key never has".into());
        }
        let secret_key = need("OBOP_S3_SECRET_ACCESS_KEY")?;
        let blob_key = need("OBOP_BLOB_KEY")?;
        let previous = get("OBOP_BLOB_KEY_PREVIOUS").unwrap_or_default();
        let previous: Vec<&str> = previous
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        let ring = KeyRing::from_secrets(&blob_key, &previous)
            .map_err(|e| format!("OBOP_BLOB_KEY or OBOP_BLOB_KEY_PREVIOUS: {e}"))?;
        Ok(Self {
            bucket,
            prefix,
            endpoint,
            region,
            access_key,
            secret_key,
            ring,
            retry_pause: Duration::from_millis(500),
            max_attempts: 5,
        })
    }
}

type Response = ureq::http::Response<ureq::Body>;

/// What [`S3Bytes::probe`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// `bucket` or `bucket/prefix`.
    pub place: String,
    /// The bucket keeps old versions, so a deleted file is not gone. `None` when the storage
    /// does not say.
    pub versioned: Option<bool>,
}

/// The blob store over one bucket (or one prefix of it).
pub struct S3Bytes {
    cfg: Config,
    host: String,
    agent: ureq::Agent,
}

impl S3Bytes {
    pub fn new(cfg: Config) -> Result<Self> {
        if cfg.ring.is_empty() {
            return Err("file storage in a bucket needs a key to seal the files with".into());
        }
        let host = cfg
            .endpoint
            .split_once("://")
            .map(|(_, h)| h.to_string())
            .ok_or("the storage endpoint is not an address")?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            // A signed request is for this host; an answer that points elsewhere is an error.
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(300)))
            .build()
            .into();
        Ok(Self { cfg, host, agent })
    }

    fn object(&self, key: &str) -> String {
        format!("/{}/{}{key}", self.cfg.bucket, self.cfg.prefix)
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        query: &str,
        body: &[u8],
        body_sha256: &str,
    ) -> std::result::Result<Response, ureq::Error> {
        // The time is read for every attempt: a signature is good for some minutes only.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let date = amz_date(now);
        let auth = authorization(&Signing {
            method,
            host: &self.host,
            path,
            query,
            body_sha256,
            date: &date,
            region: &self.cfg.region,
            access_key: &self.cfg.access_key,
            secret_key: &self.cfg.secret_key,
        });
        let mark = if query.is_empty() { "" } else { "?" };
        let req = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}{mark}{query}", self.cfg.endpoint))
            .header("Authorization", auth)
            .header("x-amz-content-sha256", body_sha256)
            .header("x-amz-date", &date);
        if method == "PUT" {
            let req = req
                .header("Content-Type", "application/octet-stream")
                .body(body)?;
            self.agent.run(req)
        } else {
            self.agent.run(req.body(())?)
        }
    }

    /// Send one request, retrying what is worth retrying; returns the first reply that is not a
    /// transient failure (the caller decides what a 4xx means).
    fn call(&self, method: &str, path: &str, query: &str, body: &[u8]) -> Result<Response> {
        let sha = sha256_hex(body);
        let mut pause = self.cfg.retry_pause;
        let mut last = String::new();
        let attempts = self.cfg.max_attempts.max(1);
        for attempt in 1..=attempts {
            match self.send(method, path, query, body, &sha) {
                Err(e) => last = format!("the file storage is unreachable: {}", transport(&e)),
                Ok(r) => {
                    let status = r.status().as_u16();
                    if status != 429 && status < 500 {
                        return Ok(r);
                    }
                    last = format!("the file storage answered HTTP {status}");
                }
            }
            if attempt < attempts {
                std::thread::sleep(pause);
                pause = pause.saturating_mul(2);
            }
        }
        Err(format!("{last}; gave up after {attempts} attempts"))
    }

    /// The reply if it is a success, else the storage's own error code.
    fn ok(mut r: Response) -> Result<Response> {
        let status = r.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(r);
        }
        Err(refusal(status, &error_code(&mut r)))
    }

    /// Store a small file, read it back and delete it, and ask whether the bucket keeps versions:
    /// for `obop storage check`.
    pub fn probe(&self) -> Result<Probe> {
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
        // The name is not the hash of the content, so it is never the name of a real file.
        let name = sigv4::hex(&raw);
        self.put(&name, b"obop storage check")
            .map_err(|e| format!("a test file cannot be stored: {e}"))?;
        let back = self.open(&name).and_then(|r| {
            let mut out = Vec::new();
            r.ok_or("it is not there")?
                .read_to_end(&mut out)
                .map_err(|e| e.to_string())?;
            Ok(out)
        });
        let gone = self.delete(&name);
        if back.map_err(|e| format!("a test file cannot be read back: {e}"))?
            != b"obop storage check"
        {
            return Err("a test file came back changed".into());
        }
        gone.map_err(|e| format!("a test file cannot be deleted: {e}"))?;
        Ok(Probe {
            place: format!("{}/{}", self.cfg.bucket, self.cfg.prefix)
                .trim_end_matches('/')
                .to_string(),
            versioned: self.versioned(),
        })
    }

    fn versioned(&self) -> Option<bool> {
        let mut r = self
            .call("GET", &format!("/{}", self.cfg.bucket), "versioning=", b"")
            .ok()
            .filter(|r| r.status().as_u16() == 200)?;
        let body = r.body_mut().read_to_string().ok()?;
        let doc = roxmltree::Document::parse(&body).ok()?;
        (doc.root_element().tag_name().name() == "VersioningConfiguration")
            // Suspended keeps the versions it made and marks a deletion instead of doing it.
            .then(|| child(doc.root_element(), "Status").is_some())
    }
}

impl BlobBytes for S3Bytes {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<()> {
        check_key(key)?;
        let sealed = seal::seal(&self.cfg.ring, key, bytes)?;
        Self::ok(self.call("PUT", &self.object(key), "", &sealed)?).map(|_| ())
    }

    fn open(&self, key: &str) -> Result<Option<Box<dyn Read + Send>>> {
        check_key(key)?;
        let mut r = self.call("GET", &self.object(key), "", b"")?;
        if r.status().as_u16() == 404 {
            // A missing bucket is not a missing file.
            let code = error_code(&mut r);
            return if code.is_empty() || code == "NoSuchKey" {
                Ok(None)
            } else {
                Err(refusal(404, &code))
            };
        }
        let body = Self::ok(r)?.into_body().into_reader();
        seal::open(&self.cfg.ring, key, Box::new(body)).map(Some)
    }

    fn delete(&self, key: &str) -> Result<bool> {
        check_key(key)?;
        // S3 answers a DELETE of an unknown object like that of a known one, so ask first.
        let path = self.object(key);
        let head = self.call("HEAD", &path, "", b"")?;
        if head.status().as_u16() == 404 {
            return Ok(false);
        }
        Self::ok(head)?;
        Self::ok(self.call("DELETE", &path, "", b"")?).map(|_| true)
    }

    fn keys(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        loop {
            // The pairs are in the order the signature needs.
            let query = format!(
                "{}list-type=2&max-keys=1000&prefix={}",
                token
                    .as_ref()
                    .map(|t| format!("continuation-token={}&", encode(t)))
                    .unwrap_or_default(),
                encode(&self.cfg.prefix)
            );
            let r = self.call("GET", &format!("/{}", self.cfg.bucket), &query, b"")?;
            let body = Self::ok(r)?
                .body_mut()
                .read_to_string()
                .map_err(|e| transport(&e))?;
            let next = list_page(&body, &self.cfg.prefix, &mut out)?;
            if next.is_some() && next == token {
                return Err("the file storage repeats a page of its list".into());
            }
            match next {
                Some(t) => token = Some(t),
                None => return Ok(out),
            }
        }
    }
}

fn check_key(key: &str) -> Result<()> {
    if valid_key(key) {
        Ok(())
    } else {
        Err("invalid blob key".into())
    }
}

fn child<'a>(n: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    n.children()
        .find(|c| c.tag_name().name() == name)
        .and_then(|c| c.text())
}

/// Add the blob keys of one page of a list to `out`; returns the token of the next page.
fn list_page(xml: &str, prefix: &str, out: &mut Vec<String>) -> Result<Option<String>> {
    let bad = || "the file storage sent a list that cannot be read".to_string();
    let doc = roxmltree::Document::parse(xml).map_err(|_| bad())?;
    let root = doc.root_element();
    if root.tag_name().name() != "ListBucketResult" {
        return Err(bad());
    }
    out.extend(
        root.children()
            .filter(|c| c.tag_name().name() == "Contents")
            .filter_map(|c| child(c, "Key")?.strip_prefix(prefix))
            .filter(|k| valid_key(k))
            .map(String::from),
    );
    if child(root, "IsTruncated") != Some("true") {
        return Ok(None);
    }
    child(root, "NextContinuationToken")
        .map(|t| Some(t.to_string()))
        .ok_or_else(bad)
}

/// The `Code` of an S3 error document, letters and digits only; empty when there is none. The
/// rest of the document is never shown: it can repeat the request.
fn error_code(r: &mut Response) -> String {
    let body = r.body_mut().read_to_string().unwrap_or_default();
    roxmltree::Document::parse(&body)
        .ok()
        .and_then(|d| {
            child(d.root_element(), "Code").map(|c| {
                c.chars()
                    .filter(char::is_ascii_alphanumeric)
                    .take(60)
                    .collect()
            })
        })
        .unwrap_or_default()
}

fn refusal(status: u16, code: &str) -> String {
    let hint = match code {
        "InvalidAccessKeyId" | "SignatureDoesNotMatch" => {
            ": check OBOP_S3_ACCESS_KEY_ID and OBOP_S3_SECRET_ACCESS_KEY"
        }
        "AccessDenied" => ": the access key has no right to this bucket",
        "NoSuchBucket" => ": there is no such bucket at OBOP_S3_ENDPOINT",
        "AuthorizationHeaderMalformed" => ": check OBOP_S3_REGION",
        "RequestTimeTooSkewed" => ": the clock of this server is wrong",
        _ => "",
    };
    let code = if code.is_empty() {
        String::new()
    } else {
        format!(" ({code})")
    };
    format!("the file storage answered HTTP {status}{code}{hint}")
}

/// What went wrong on the wire, without the address or any header.
fn transport(e: &ureq::Error) -> &'static str {
    match e {
        ureq::Error::Timeout(_) => "timed out",
        ureq::Error::HostNotFound => "host not found",
        ureq::Error::ConnectionFailed => "connection failed",
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => "the TLS connection failed",
        _ => "network error",
    }
}
