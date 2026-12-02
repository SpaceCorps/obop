//! Byte fetch for photos and media (D101, N4).
//!
//! A native module that needs a file of a provider (a person's photo, a media file) gets it with
//! [`Session::fetch_bytes`]. The bytes are read from the provider in chunks, checked as they
//! arrive, and kept in the instance's blob store (D60, content addressed by SHA-256). The call goes
//! through the same session as every other call, so every gate of the session applies: the hosts,
//! the credential that the runtime adds, the limits of calls and bytes, the gates asked again every
//! 30 seconds, the time limit of the call.
//!
//! **The cap.** A download is cut at a cap: 5 MiB unless the purpose of the session declares more
//! ([`crate::session::SessionPurpose::with_fetch_cap`], at most 16 MiB, Q159), and a request can ask
//! for less but never for more. A declared length above the cap is refused before a byte is read.
//! A body that runs past the cap is refused when it does, so a server that never stops sending is
//! stopped at the cap and not at the end of the time limit. The bytes are held in memory up to the
//! cap while they are checked, because the blob store takes a whole object; nothing is kept when a
//! check fails.
//!
//! **What is accepted.** The caller names the media types it accepts, exactly: no `*`, no
//! `image/*`, and never active content (SVG, HTML, XML, JavaScript). The type the provider
//! declares must be one of them (the parameters, such as `charset`, are ignored; the case is). For
//! the types whose first bytes are known (JPEG, PNG, GIF, WebP, PDF, MP4, WebM, AVIF and HEIC) the
//! bytes must also look like what they are declared to be, and a download that does not is
//! stopped as soon as the first bytes have come. For a type without a known signature the declared
//! type is all there is to check; nothing here decodes or re-encodes an image. An empty body is
//! refused.
//!
//! **The checksum.** The SHA-256 of the bytes is made while they stream in. It is the id of the
//! blob. A caller that knows what the bytes should hash to ([`FetchSpec::expect_sha256`]) has the
//! download refused, and nothing stored, when they do not.
//!
//! **Conditional requests.** A caller that kept the `ETag` of an earlier download
//! ([`FetchSpec::if_none_match`]) sends it as `If-None-Match`. A 304 comes back as
//! [`Fetched::NotModified`]: no body was read, nothing was stored. The `ETag` of a stored download
//! comes back with it for the caller to keep. The runtime keeps nothing of it (Q158's rule for
//! the cursor of a pull is the rule here).
//!
//! **A missing file.** A 404 is [`Fetched::Missing`], not an error: a person without a photo is an
//! answer. Every other status that is not 200 is read as in [`Session::call`], by the provider's
//! classifier and then by the standard reading, so a 429 is a retry with its `Retry-After`.
//!
//! **Where the bytes go.** Into [`obop_storage::blob::Blobs`] of the dispatcher the runtime
//! serves, as a pending upload of the principal that the spec names (and for the `model.field` it
//! names), stored the way an upload of the interface is stored (`put_for`): the module attaches it
//! by saving a record, and a download nobody attached is removed by the blob store's own garbage
//! collection. It is not checked the way an upload of the interface is checked. The interface's
//! upload (`BlobService::upload`) looks up the field and refuses one that does not hold a blob,
//! applies the field's own size limit, re-encodes an image and runs the file-type list of
//! `check_file` for any other file, checks the principal's write groups and refuses a write to a
//! read-only model (D103). This path does none of that: the target is only checked to be text of
//! the form `model.field`, the size limit is the cap of the download, and the type is the request's
//! own allow-list. A module that fetches for a field with a smaller limit or a narrower type list
//! has to check that itself. This path does not use the interface's upload limit per principal
//! either (40 in ten minutes, D60, or a service account's own limit); what bounds a run of
//! downloads is the session (calls, bytes, lifetime) and the connection's caps.

use obop_storage::blob::NewBlob;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::time::Duration;

use crate::net::{BodyUse, CALL_RESPONSE_CEILING, CallLimits, Response, Streamed};
use crate::session::{
    CallRequest, Failure, FailureKind, RetryClass, Session, SessionError, failed,
};

/// The cap of a download that its purpose does not raise.
pub const DEFAULT_MAX_BYTES: usize = 5 * 1024 * 1024;
/// The largest cap a purpose can ask for (the ceiling of a call, D101).
pub const MAX_BYTES_CEILING: usize = CALL_RESPONSE_CEILING;
/// How much of an error answer is read for the provider's classifier.
const ERROR_BODY: usize = 64 * 1024;
/// How many bytes have to be in before the first bytes are compared with the declared type.
const SNIFF: usize = 12;
/// The most media types one request may accept.
const MAX_ACCEPT: usize = 32;
/// The longest `ETag` that is sent or kept.
pub const MAX_ETAG_LEN: usize = 256;

/// Types that carry code or markup. A provider cannot be trusted to send these, and an instance
/// that served them from its own address would run them (D60 refuses SVG for the same reason).
const ACTIVE: [&str; 9] = [
    "image/svg+xml",
    "text/html",
    "application/xhtml+xml",
    "text/xml",
    "application/xml",
    "text/javascript",
    "application/javascript",
    "application/x-javascript",
    "text/css",
];

/// Where a download is kept: the claim of the blob store that the module attaches by saving a
/// record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobTarget {
    /// The principal that will save the record (the blob store remembers it until the blob is
    /// attached): required.
    pub uploader: String,
    /// The `model.field` the blob is for, or empty. A record guard accepts a blob in a field only
    /// when the claim names that field (D60, K55).
    pub target: String,
    /// The name of the file, for a download of it later; cleaned like an upload's. May be empty.
    pub filename: String,
}

impl BlobTarget {
    pub fn new(uploader: &str, target: &str, filename: &str) -> Self {
        Self {
            uploader: uploader.into(),
            target: target.into(),
            filename: filename.into(),
        }
    }
}

/// One download.
#[derive(Debug, Clone)]
pub struct FetchSpec {
    /// An absolute https URL on one of the session's hosts, judged as the URL of a call is.
    pub url: String,
    /// The media types that are accepted, exact and lower case (`image/jpeg`).
    pub accept: Vec<String>,
    /// A cap lower than the purpose's, in bytes. `None` is the purpose's own.
    pub max_bytes: Option<usize>,
    /// The `ETag` of the download that the caller already has.
    pub etag: Option<String>,
    /// The SHA-256 (64 hex characters) that the bytes must have, if the caller knows it.
    pub sha256: Option<String>,
    /// A time limit for the call, cut to 60 seconds.
    pub timeout: Option<Duration>,
    pub store: BlobTarget,
}

impl FetchSpec {
    pub fn new(url: impl Into<String>, accept: &[&str], store: BlobTarget) -> Self {
        Self {
            url: url.into(),
            accept: accept.iter().map(|s| s.to_string()).collect(),
            max_bytes: None,
            etag: None,
            sha256: None,
            timeout: None,
            store,
        }
    }

    pub fn max_bytes(mut self, bytes: usize) -> Self {
        self.max_bytes = Some(bytes);
        self
    }

    /// Ask only if the file changed: the `ETag` of the last download.
    pub fn if_none_match(mut self, etag: &str) -> Self {
        self.etag = Some(etag.to_string());
        self
    }

    pub fn expect_sha256(mut self, hex: &str) -> Self {
        self.sha256 = Some(hex.to_string());
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

/// A download that was kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    /// The id of the blob: the SHA-256 of the bytes, 64 lower case hex characters.
    pub id: String,
    pub size: u64,
    /// The media type the blob store keeps for these bytes. It is the type the provider declared
    /// (without parameters, lower case) unless the same bytes were stored before with another
    /// type: then it is that earlier type, the one the blob is served with.
    pub content_type: String,
    /// The provider's `ETag` for these bytes, if it sent a usable one: the caller keeps it for
    /// the next [`FetchSpec::if_none_match`].
    pub etag: Option<String>,
}

/// What a download came to, when it did not fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// The bytes are in the blob store.
    Stored(Stored),
    /// The provider says the file is the one the caller has (a 304): no body, nothing stored.
    NotModified { etag: Option<String> },
    /// The provider has no such file (a 404).
    Missing,
}

/// The request after its checks.
struct Plan {
    cap: usize,
    accept: Vec<String>,
    etag: Option<String>,
    sha256: Option<String>,
    filename: String,
    uploader: String,
    target: String,
}

fn bad(why: &str) -> SessionError {
    failed(FailureKind::Request, RetryClass::Permanent, why)
}

/// The media type of a `Content-Type` value: no parameters, lower case, `type/subtype` or empty.
fn media_type(value: &str) -> String {
    let t = value
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if valid_media_type(&t) {
        t
    } else {
        String::new()
    }
}

fn valid_media_type(t: &str) -> bool {
    let token = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&c))
    };
    t.split_once('/')
        .is_some_and(|(a, b)| token(a) && token(b) && !b.contains('/'))
}

/// An `ETag` that can be sent back and kept: printable ASCII, not long.
fn usable_etag(v: &str) -> bool {
    let v = v.trim();
    !v.is_empty() && v.len() <= MAX_ETAG_LEN && v.bytes().all(|c| (0x20..=0x7e).contains(&c))
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn etag_of(headers: &[(String, String)]) -> Option<String> {
    header(headers, "etag")
        .filter(|v| usable_etag(v))
        .map(|v| v.trim().to_string())
}

impl Plan {
    fn of(spec: &FetchSpec, purpose_cap: usize) -> Result<Plan, SessionError> {
        if spec.url.trim().is_empty() {
            return Err(bad("a download needs an address"));
        }
        if spec.accept.is_empty() {
            return Err(bad("a download names the media types it accepts"));
        }
        if spec.accept.len() > MAX_ACCEPT {
            return Err(bad("a download accepts too many media types"));
        }
        let mut accept = Vec::new();
        for a in &spec.accept {
            if a.contains('*') {
                return Err(bad(
                    "a download names its media types exactly, with no wildcard",
                ));
            }
            let t = media_type(a);
            if t.is_empty() || &t != a {
                return Err(bad(
                    "a media type of a download is not type/subtype in lower case",
                ));
            }
            if ACTIVE.contains(&t.as_str()) || t.ends_with("+xml") {
                return Err(bad(
                    "a download does not accept active content (svg, html, xml, scripts)",
                ));
            }
            accept.push(t);
        }
        let cap = match spec.max_bytes {
            Some(0) => return Err(bad("a download needs room for at least one byte")),
            Some(n) => n.min(purpose_cap),
            None => purpose_cap,
        };
        if spec.etag.as_deref().is_some_and(|e| !usable_etag(e)) {
            return Err(bad("the ETag to send is not usable"));
        }
        let sha256 = match spec.sha256.as_deref() {
            None => None,
            Some(h) => {
                let h = h.to_ascii_lowercase();
                if !obop_storage::blob::valid_id(&h) {
                    return Err(bad("the checksum to expect is not 64 hex characters"));
                }
                Some(h)
            }
        };
        let s = &spec.store;
        if s.uploader.trim().is_empty()
            || s.uploader.len() > 128
            || s.uploader.chars().any(char::is_control)
        {
            return Err(bad("a download names the principal that keeps it"));
        }
        if !s.target.is_empty()
            && (s.target.len() > 128
                || s.target.matches('.').count() != 1
                || s.target
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace()))
        {
            return Err(bad("the target of a download is model.field"));
        }
        Ok(Plan {
            cap,
            accept,
            etag: spec.etag.as_ref().map(|e| e.trim().to_string()),
            sha256,
            uploader: s.uploader.trim().to_string(),
            target: s.target.clone(),
            filename: if s.filename.trim().is_empty() {
                String::new()
            } else {
                obop_commands::clean_filename(&s.filename)
            },
        })
    }
}

/// Do the first bytes fit the type? `None` when no signature of the type is known.
fn signature_fits(media: &str, head: &[u8]) -> Option<bool> {
    let ftyp = head.len() >= 8 && &head[4..8] == b"ftyp";
    Some(match media {
        "image/jpeg" => head.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/png" => head.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/gif" => head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a"),
        "image/webp" => head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP",
        "application/pdf" => head.starts_with(b"%PDF-"),
        "video/mp4" | "image/avif" | "image/heic" | "image/heif" => ftyp,
        "video/webm" => head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]),
        _ => return None,
    })
}

enum Verdict {
    /// The provider declared a type that is not on the list.
    WrongType(String),
    /// The bytes are not what the declared type says.
    WrongBytes,
    /// A success status that is not 200.
    Status(u16),
}

/// What is known of the body while it comes in.
struct Take {
    accept: Vec<String>,
    content_type: String,
    hasher: Sha256,
    buf: Vec<u8>,
    sniffed: bool,
    /// The bytes handed on so far, kept when the read fails part-way.
    seen: u64,
    verdict: Option<Verdict>,
}

impl Take {
    fn new(accept: &[String]) -> Self {
        Self {
            accept: accept.to_vec(),
            content_type: String::new(),
            hasher: Sha256::new(),
            buf: Vec::new(),
            sniffed: false,
            seen: 0,
            verdict: None,
        }
    }

    /// From the status and the headers: is this a body to take, an error text to read, or
    /// nothing to read at all?
    fn decide(&mut self, status: u16, headers: &[(String, String)]) -> BodyUse {
        match status {
            200 => {
                let ct = media_type(header(headers, "content-type").unwrap_or(""));
                if self.accept.contains(&ct) {
                    self.content_type = ct;
                    BodyUse::Stream
                } else {
                    self.verdict = Some(Verdict::WrongType(ct));
                    BodyUse::Ignore
                }
            }
            304 => BodyUse::Ignore,
            s if (200..300).contains(&s) => {
                self.verdict = Some(Verdict::Status(s));
                BodyUse::Ignore
            }
            _ => BodyUse::Capture(ERROR_BODY),
        }
    }

    /// One chunk of the body. `false` stops the read.
    fn feed(&mut self, chunk: &[u8]) -> bool {
        self.seen += chunk.len() as u64;
        self.hasher.update(chunk);
        self.buf.extend_from_slice(chunk);
        if !self.sniffed && self.buf.len() >= SNIFF {
            self.sniffed = true;
            if signature_fits(&self.content_type, &self.buf) == Some(false) {
                self.verdict = Some(Verdict::WrongBytes);
                return false;
            }
        }
        true
    }
}

fn hex(bytes: impl IntoIterator<Item = u8>) -> String {
    bytes.into_iter().map(|b| format!("{b:02x}")).collect()
}

impl Session {
    /// Download one file and keep it in the blob store: see the module's text for the rules. The
    /// session counts the bytes against its own limit, one call against its calls, and asks the
    /// gates again when their time has come, like every call.
    ///
    /// `Ok` is [`Fetched::Stored`], [`Fetched::NotModified`] or [`Fetched::Missing`]. Everything
    /// that stops the file from being kept is an error of the session, in a retry class: a
    /// closed gate, a limit, a provider that was away or throttled (retriable, with its
    /// `Retry-After`), a type, a size, a checksum or a status that will not change (permanent).
    pub fn fetch_bytes(&mut self, spec: &FetchSpec) -> Result<Fetched, SessionError> {
        if !self.is_inbound() {
            return Err(bad("a download belongs to a purpose that brings data in"));
        }
        let plan = Plan::of(spec, self.fetch_cap())?;
        // Before anything is asked of the provider: a download with nowhere to go is not made.
        let blobs = self.blob_store()?;

        let mut req = CallRequest::get(&spec.url)
            .header("accept", &plan.accept.join(", "))
            .limits(CallLimits {
                timeout: spec.timeout,
                max_response: Some(plan.cap),
            });
        if let Some(e) = &plan.etag {
            req = req.header("if-none-match", e);
        }
        let take = RefCell::new(Take::new(&plan.accept));
        let streamed = self.exchange_via(
            req,
            &mut |client, request, limits| {
                // A fresh reading for every attempt (a 401 may cause one repeat).
                *take.borrow_mut() = Take::new(&plan.accept);
                client.send_stream(
                    request,
                    limits,
                    &mut |s, h| take.borrow_mut().decide(s, h),
                    &mut |c| take.borrow_mut().feed(c),
                )
            },
            &|s: &Streamed| (s.status, s.streamed + s.captured.len() as u64),
            // A body that failed part-way still cost the bytes that were read (the chunk that
            // crossed the cap is not among them).
            &|| take.borrow().seen,
        )?;
        let take = take.into_inner();

        match streamed.status {
            200 => self.keep(&plan, take, streamed, &*blobs),
            304 if plan.etag.is_some() => Ok(Fetched::NotModified {
                etag: etag_of(&streamed.headers),
            }),
            s if (200..300).contains(&s) => Err(self.unexpected(s)),
            404 => {
                let reply = Response {
                    status: 404,
                    headers: streamed.headers,
                    body: streamed.captured,
                };
                if self.classifier_fails(&reply) {
                    // The provider says this 404 is a failure (an error body of its own).
                    Err(self
                        .judge(reply)
                        .err()
                        .unwrap_or_else(|| self.unexpected(404)))
                } else {
                    Ok(Fetched::Missing)
                }
            }
            s => {
                let reply = Response {
                    status: s,
                    headers: streamed.headers,
                    body: streamed.captured,
                };
                Err(self
                    .judge(reply)
                    .err()
                    .unwrap_or_else(|| self.unexpected(s)))
            }
        }
    }

    fn unexpected(&self, status: u16) -> SessionError {
        SessionError::Failed(Failure {
            kind: FailureKind::Status,
            class: RetryClass::Permanent,
            reason: format!("the provider answered HTTP {status}, not the file"),
            retry_after: None,
            status: Some(status),
        })
    }

    /// The body of a 200 is in: judge it and keep it.
    fn keep(
        &self,
        plan: &Plan,
        take: Take,
        streamed: Streamed,
        blobs: &dyn obop_storage::blob::Blobs,
    ) -> Result<Fetched, SessionError> {
        let refuse = |why: String| -> Result<Fetched, SessionError> {
            Err(SessionError::Failed(Failure {
                kind: FailureKind::Status,
                class: RetryClass::Permanent,
                reason: self.clean_text(&why),
                retry_after: None,
                status: Some(200),
            }))
        };
        match &take.verdict {
            Some(Verdict::WrongType(t)) => {
                let shown: String = t.chars().take(80).collect();
                return refuse(if shown.is_empty() {
                    "the provider declared no usable media type".to_string()
                } else {
                    format!("the provider sent a type that is not accepted ({shown})")
                });
            }
            Some(Verdict::WrongBytes) => {
                return refuse("the bytes are not what the declared type says".to_string());
            }
            Some(Verdict::Status(s)) => return Err(self.unexpected(*s)),
            None => {}
        }
        if !streamed.complete {
            return refuse("the download was stopped".to_string());
        }
        if take.buf.is_empty() {
            return refuse("the provider sent no bytes".to_string());
        }
        if !take.sniffed && signature_fits(&take.content_type, &take.buf) == Some(false) {
            return refuse("the bytes are not what the declared type says".to_string());
        }
        let id = hex(take.hasher.finalize());
        if plan.sha256.as_deref().is_some_and(|want| want != id) {
            return refuse("the bytes do not match the checksum that was expected".to_string());
        }
        let stored = blobs.put_for(
            &take.buf,
            NewBlob {
                content_type: take.content_type.clone(),
                width: None,
                height: None,
                uploader: plan.uploader.clone(),
                filename: plan.filename.clone(),
            },
            &plan.target,
        );
        match stored {
            // The type of the blob is the store's: the same bytes may have been kept before with
            // another type, and that is the one the blob is served with.
            Ok(info) if info.id == id => Ok(Fetched::Stored(Stored {
                id,
                size: take.buf.len() as u64,
                content_type: info.content_type,
                etag: etag_of(&streamed.headers),
            })),
            Ok(_) => refuse("the blob store gave the bytes another id".to_string()),
            Err(e) if obop_storage::fault::Fault::is_transient(&e) => {
                Err(SessionError::Refused(crate::egress::Refusal::StoreBusy))
            }
            Err(e) => refuse(format!("the blob store refused the bytes: {e}")),
        }
    }
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;
