//! Paged and delta pulls with resume (D101, N3).
//!
//! A native module that reads a long list from a provider does it through [`Session::pull`]. The
//! pull follows the provider's pages, hands every page to the module, writes a checkpoint after
//! each page, and ends in one of a few outcomes that a job of the runner (D100) knows what to do
//! with. It never sleeps, never retries by itself and holds nothing of the store while a request
//! is outside: the job owns the work and the module owns the checkpoint.
//!
//! **Pages.** Two kinds are read:
//!
//! - OData ([`Paging::OData`]): `@odata.nextLink` is followed, and `@odata.deltaLink` on the last
//!   page is the token of the next pull.
//! - A plain cursor ([`Paging::Cursor`]): the next page is the first request again with one query
//!   parameter set to the cursor that the last page named, and a watermark on the last page may be
//!   the token of the next pull.
//!
//! **What a link may be.** A link is followed only if it names the same scheme, host and port as
//! the request that returned it, and carries no credentials. The credential of the session goes
//! on a request, so it can only go where the first request went. A page whose link breaks the rule
//! is not used: the module never sees it. A link that was already requested in this call is a
//! loop. The reasons never repeat a link: a link can carry an identifier of the provider.
//!
//! **The checkpoint.** The runtime keeps nothing (D101, Decision 6, Q158). The module keeps one
//! [`PullState`] per pull, through its own [`CursorStore`], in its own table and under the fence of
//! its job (D100): a save that the fence refuses ends the pull as [`PullEnd::Fenced`], with no
//! further call. The state is written after the module has taken a page, so a crash between the
//! two hands the same page over a second time on resume: delivery is at least once, and a module
//! writes pages in a way that a second write of the same page changes nothing.
//!
//! **Resume.** A state with a resume link continues from it, with the page and item counts that
//! were already made. A state with a delta token reads what changed since. An empty state reads
//! everything. A restart of the process, a new session or a new job all start the same way: ask
//! the store, then go.
//!
//! **An expired token.** A 410, or an error body that says the sync state is gone, on a request
//! that carried a token (a delta link or a resume link) means the token is no longer good. That
//! test is [`standard_says_resync`]; a build that reads its provider's answer differently (an
//! expired checkpoint that arrives as a 400 with a word in the text, say) sets its own with
//! [`PullSpec::resync_when`], which replaces the standard test for that pull and is asked only
//! of an answer with a status of 400 or more (a page that arrived is never tested). Under
//! [`Resync::Automatic`] the pull tells the sink ([`PageSink::reset`]), clears the state and reads
//! everything again, up to `max` times in one call; under [`Resync::Report`] it clears the state
//! and ends in [`PullEnd::ResyncRequired`], and the module decides (the end is the module's
//! word, so [`PageSink::reset`] is not called). When `max` is used up the state is cleared with
//! the sink told as well, because the module hears nothing else of it. Either way the next read is a
//! full one, and [`PullEnd::Done`] says so (`full`), so that a module can drop what the full read
//! did not return.
//!
//! **Outcomes.** [`PullEnd`] mirrors the outcomes of the job runner: `Done`, `More` (a budget or a
//! session limit was reached with the checkpoint written), `Retry` (a timeout, a 5xx, a 429 with
//! its `Retry-After` cut to 24 hours, a busy store), `Blocked` (a gate of the session is closed),
//! `Failed` (it will not pass) and, beside them, `ResyncRequired` and `Fenced`.

use serde_json::Value;
use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use url::Url;

use crate::egress::Refusal;
use crate::net::CallLimits;
use crate::session::{CallRequest, Failure, FailureKind, RetryClass, Session, SessionError};

/// The most items a pull asks of the provider in one page, whatever the spec says.
pub const PAGE_SIZE_CEILING: u32 = 1_000;
/// The most pages one call of [`Session::pull`] reads before it ends with [`PullEnd::More`].
pub const MAX_PAGES_CEILING: u32 = 10_000;
/// The most pages a pull may read in all, across calls, before it is taken for a loop.
pub const MAX_TOTAL_PAGES_CEILING: u32 = 1_000_000;
/// The most items a page may hold.
pub const MAX_ITEMS_PER_PAGE_CEILING: u32 = 10_000;
/// The largest page, in bytes (the ceiling of a call, D101).
pub const MAX_PAGE_BYTES_CEILING: usize = 16 * 1024 * 1024;
/// The longest link or cursor that is followed or stored.
pub const MAX_LINK_LEN: usize = 8 * 1024;

/// Limits of a pull. Every one is cut to its ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageLimits {
    /// The page size asked of the provider (`Prefer: odata.maxpagesize` for OData, the size
    /// parameter of a cursor). `None` leaves the provider's own. An explicit `$top` in the start
    /// address is cut to this, or to [`PAGE_SIZE_CEILING`] when this is `None`.
    pub page_size: Option<u32>,
    /// A page with more items than this is refused.
    pub max_items_per_page: u32,
    /// A page larger than this is refused.
    pub max_page_bytes: usize,
    /// Pages read in one call before the pull ends with [`PullEnd::More`].
    pub max_pages: u32,
    /// Pages read in all by one pull, across calls and restarts: more is a loop.
    pub max_total_pages: u32,
}

impl Default for PageLimits {
    fn default() -> Self {
        PageLimits {
            page_size: None,
            max_items_per_page: 2_000,
            max_page_bytes: 8 * 1024 * 1024,
            max_pages: 100,
            max_total_pages: 100_000,
        }
    }
}

impl PageLimits {
    pub fn capped(self) -> PageLimits {
        PageLimits {
            page_size: self.page_size.map(|n| n.clamp(1, PAGE_SIZE_CEILING)),
            max_items_per_page: self.max_items_per_page.clamp(1, MAX_ITEMS_PER_PAGE_CEILING),
            max_page_bytes: self.max_page_bytes.clamp(1024, MAX_PAGE_BYTES_CEILING),
            max_pages: self.max_pages.clamp(1, MAX_PAGES_CEILING),
            max_total_pages: self.max_total_pages.clamp(1, MAX_TOTAL_PAGES_CEILING),
        }
    }
}

/// How the pages of a provider are chained.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Paging {
    /// `value` holds the items, `@odata.nextLink` the next page, `@odata.deltaLink` the token on
    /// the last page.
    OData,
    /// A cursor in the body, sent back as one query parameter.
    Cursor(CursorPaging),
}

/// A cursor-paged provider. Pointers are JSON pointers (RFC 6901) into the body of a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorPaging {
    /// The array of items.
    pub items: String,
    /// The cursor of the next page; missing, null or empty means this was the last page.
    pub next: String,
    /// The query parameter that carries the cursor on the next request.
    pub param: String,
    /// The query parameter that carries the page size, if the provider has one.
    pub size_param: Option<String>,
    /// What the next pull starts from, if the provider offers one: where to find it on the last
    /// page, and the query parameter that carries it on the first request of the next pull.
    pub watermark: Option<Watermark>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watermark {
    pub pointer: String,
    pub param: String,
}

/// What to do when the provider says that a token it gave is no longer good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resync {
    /// Tell the sink, clear the state and read everything again, at most `max` times in one call.
    Automatic { max: u32 },
    /// Clear the state and end with [`PullEnd::ResyncRequired`]; the module reads again.
    Report,
}

/// The test of an answer that means "the token I sent is no longer good: start over". It is given
/// the status and the whole body of the answer and says yes or no. An answer larger than the page
/// limit of the pull is not cut: it fails the call as too large, and the test is not asked.
///
/// It is the build's own code, run in the thread of the pull, between the answer and the page
/// that would follow it: it must not block, must not call out, and keeps nothing of the body. It
/// is asked only for an answer with a status of 400 or more, and only on a request that carried a
/// token (a delta link or a resume link), so it cannot turn a page that arrived, or the first
/// request of a full read, into a resync.
#[derive(Clone)]
pub struct ResyncTest(Arc<TestFn>);

type TestFn = dyn Fn(u16, &[u8]) -> bool + Send + Sync;

impl ResyncTest {
    /// A test of the build's own.
    pub fn new(test: impl Fn(u16, &[u8]) -> bool + Send + Sync + 'static) -> Self {
        ResyncTest(Arc::new(test))
    }

    /// The test a pull has when the build sets none: [`standard_says_resync`].
    pub fn standard() -> Self {
        ResyncTest::new(standard_says_resync)
    }

    fn says(&self, status: u16, body: &[u8]) -> bool {
        status >= 400 && (self.0)(status, body)
    }
}

impl Default for ResyncTest {
    fn default() -> Self {
        ResyncTest::standard()
    }
}

impl fmt::Debug for ResyncTest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ResyncTest(..)")
    }
}

/// One pull: where it starts and how it is read.
#[derive(Debug, Clone)]
pub struct PullSpec {
    /// Names the pull in the cursor store: `users`, `news.items`. 1 to 64 characters of
    /// `a-z 0-9 . _ : -`.
    pub key: String,
    /// The first request of a full read: an absolute address on one of the session's hosts.
    pub start: String,
    pub paging: Paging,
    pub limits: PageLimits,
    pub resync: Resync,
    /// What an answer must be to mean that the token is gone. The standard test unless the build
    /// sets its own with [`PullSpec::resync_when`].
    pub resync_test: ResyncTest,
    /// A pull that must end with a delta token (a delta query of Graph always does): a last page
    /// without one is a failure rather than a pull that will read everything next time.
    pub expect_delta: bool,
    /// Headers of every request. The credential and the transport's own are not allowed here,
    /// as for any call of a session.
    pub headers: Vec<(String, String)>,
}

impl PullSpec {
    pub fn odata(key: &str, start: impl Into<String>) -> Self {
        Self::new(key, start, Paging::OData)
    }

    pub fn cursor(key: &str, start: impl Into<String>, paging: CursorPaging) -> Self {
        Self::new(key, start, Paging::Cursor(paging))
    }

    fn new(key: &str, start: impl Into<String>, paging: Paging) -> Self {
        PullSpec {
            key: key.into(),
            start: start.into(),
            paging,
            limits: PageLimits::default(),
            resync: Resync::Automatic { max: 1 },
            resync_test: ResyncTest::standard(),
            expect_delta: false,
            headers: Vec::new(),
        }
    }

    pub fn limits(mut self, limits: PageLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn resync(mut self, resync: Resync) -> Self {
        self.resync = resync;
        self
    }

    /// Replace the test of an expired token (see [`ResyncTest`]): `test(status, body)` says whether
    /// the answer to a request that carried a token means "start over". It replaces the standard
    /// test and does not add to it; a build that wants both calls [`standard_says_resync`] in its
    /// own.
    pub fn resync_when(
        mut self,
        test: impl Fn(u16, &[u8]) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.resync_test = ResyncTest::new(test);
        self
    }

    pub fn expect_delta(mut self) -> Self {
        self.expect_delta = true;
        self
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

/// A pull in progress: where to go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resume {
    /// The next request.
    pub next: String,
    /// Whether the pull that is under way reads everything (as against what changed).
    pub full: bool,
    /// Pages and items taken so far by this pull, across calls.
    pub pages: u32,
    pub items: u64,
}

/// What the module keeps for one pull.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullState {
    /// The token of the next incremental read: the delta link (OData) or the watermark (cursor).
    /// Kept while a pull is under way, so that a pull that stops does not lose it, and replaced
    /// when the pull ends.
    pub delta: Option<String>,
    /// A pull that stopped part-way.
    pub resume: Option<Resume>,
}

const STATE_VERSION: u64 = 1;

impl PullState {
    /// The text a module stores. It holds provider links: it is the module's data, and not for a
    /// log.
    pub fn to_json(&self) -> String {
        let resume = match &self.resume {
            Some(r) => serde_json::json!({
                "next": r.next, "full": r.full, "pages": r.pages, "items": r.items,
            }),
            None => Value::Null,
        };
        serde_json::json!({"v": STATE_VERSION, "delta": self.delta, "resume": resume}).to_string()
    }

    /// The state from the text [`PullState::to_json`] wrote; anything else is an error that does
    /// not repeat the text.
    pub fn from_json(text: &str) -> Result<PullState, String> {
        let bad = || "the stored state of the pull is not one this build wrote".to_string();
        let v: Value = serde_json::from_str(text).map_err(|_| bad())?;
        if v["v"].as_u64() != Some(STATE_VERSION) {
            return Err(bad());
        }
        let delta = match &v["delta"] {
            Value::Null => None,
            Value::String(s) if s.len() <= MAX_LINK_LEN => Some(s.clone()),
            _ => return Err(bad()),
        };
        let resume = match &v["resume"] {
            Value::Null => None,
            r => Some(Resume {
                next: match &r["next"] {
                    Value::String(s) if s.len() <= MAX_LINK_LEN => s.clone(),
                    _ => return Err(bad()),
                },
                full: r["full"].as_bool().ok_or_else(bad)?,
                pages: u32::try_from(r["pages"].as_u64().ok_or_else(bad)?).map_err(|_| bad())?,
                items: r["items"].as_u64().ok_or_else(bad)?,
            }),
        };
        Ok(PullState { delta, resume })
    }
}

/// Why a cursor store did not answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorError {
    /// The job that holds the pull lost its lease (its fence is stale): nothing more may be
    /// written, and the pull stops with no further call.
    Fenced,
    /// The store was busy: a later try may pass.
    Busy,
    /// The store failed in a way that will not pass; the text is shown, so it holds no secret.
    Failed(String),
}

/// Where a module keeps the state of its pulls: its own table, written under the fence of its job.
/// The runtime keeps none (Q158).
pub trait CursorStore {
    fn load(&mut self, key: &str) -> Result<Option<PullState>, CursorError>;
    fn save(&mut self, key: &str, state: &PullState) -> Result<(), CursorError>;
}

/// A store in memory: for tests, and for a pull that is not resumed.
#[derive(Debug, Default, Clone)]
pub struct MemoryCursors {
    /// The text of each state, as a module would store it.
    pub texts: std::collections::BTreeMap<String, String>,
}

impl CursorStore for MemoryCursors {
    fn load(&mut self, key: &str) -> Result<Option<PullState>, CursorError> {
        match self.texts.get(key) {
            None => Ok(None),
            Some(t) => PullState::from_json(t)
                .map(Some)
                .map_err(CursorError::Failed),
        }
    }

    fn save(&mut self, key: &str, state: &PullState) -> Result<(), CursorError> {
        self.texts.insert(key.to_string(), state.to_json());
        Ok(())
    }
}

/// One page, as the module sees it.
#[derive(Debug)]
pub struct Page<'a> {
    /// The number of the page within its pull, across calls, from 0.
    pub index: u32,
    /// Whether the pull reads everything (as against what changed since the last pull).
    pub full: bool,
    pub items: &'a [Value],
}

/// Why the module did not take a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SinkError {
    /// The job lost its fence: stop.
    Fenced,
    /// Later may pass. The text is shown and stored: no secret, no data of a person.
    Retry(String),
    /// It will not pass.
    Fail(String),
}

/// The module's side of a pull.
pub trait PageSink {
    /// A full read begins where a delta or a part-read pull had been: what the module built from
    /// the old token is no longer a base to apply changes to. It may be called again after a
    /// crash, so it must do the same the second time.
    fn reset(&mut self) -> Result<(), SinkError>;
    /// Take one page. A page may come a second time after a crash (at least once).
    fn page(&mut self, page: Page<'_>) -> Result<(), SinkError>;
}

/// Why a pull ended with [`PullEnd::More`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoreWhy {
    /// `max_pages` of this call were read.
    PageBudget,
    /// The session had no room for another call (calls, bytes or lifetime).
    SessionLimit,
}

/// How a pull ended. The checkpoint is written for every end but `Fenced` and a failed save.
#[derive(Debug, Clone, PartialEq)]
pub enum PullEnd {
    /// The last page was taken and the token of the next pull was kept. `full` says that the pull
    /// read everything; `delta` that a token was kept.
    Done { full: bool, delta: bool },
    /// Progress was made and more remains: run again, with a new session if the old one is full.
    More { why: MoreWhy },
    /// A token expired and the policy is [`Resync::Report`]: the state is cleared, and the next
    /// pull reads everything. The module drops what it built from the old token.
    ResyncRequired,
    /// A failure that may pass: the checkpoint is kept, and the job tries again after `after`
    /// (what the provider asked, cut to 24 hours) or by its own backoff.
    Retry {
        after: Option<Duration>,
        error: SessionError,
    },
    /// A gate of the session is closed (consent withdrawn, the connection revoked, the master
    /// switch): the job waits for a person.
    Blocked { error: SessionError },
    /// It will not pass.
    Failed { error: SessionError },
    /// The job lost its fence: another holder has the pull, and this one wrote nothing more.
    Fenced,
}

/// What one call read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    /// Pages and items taken by this call: the count for the run and the volume cap.
    pub pages: u32,
    pub items: u64,
    /// Pages and items taken by the pull so far, across calls.
    pub total_pages: u32,
    pub total_items: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PullResult {
    pub end: PullEnd,
    pub progress: Progress,
}

fn failure(
    kind: FailureKind,
    class: RetryClass,
    reason: &str,
    status: Option<u16>,
) -> SessionError {
    SessionError::Failed(Failure {
        kind,
        class,
        reason: reason.to_string(),
        retry_after: None,
        status,
    })
}

fn permanent(reason: &str) -> PullEnd {
    PullEnd::Failed {
        error: failure(FailureKind::Status, RetryClass::Permanent, reason, None),
    }
}

/// A session error as the end of a pull.
fn end_of(error: SessionError) -> PullEnd {
    if error.is_blocked() {
        PullEnd::Blocked { error }
    } else if error.class() == RetryClass::Retriable {
        PullEnd::Retry {
            after: error.retry_after(),
            error,
        }
    } else {
        PullEnd::Failed { error }
    }
}

fn valid_key(key: &str) -> bool {
    (1..=64).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._:-".contains(&b))
}

/// The same scheme, host and port, and no credentials: where the credential of a request may go
/// on from.
pub fn same_origin(from: &str, to: &str) -> bool {
    let (Ok(a), Ok(b)) = (Url::parse(from), Url::parse(to)) else {
        return false;
    };
    a.scheme() == b.scheme()
        && a.host_str().map(str::to_ascii_lowercase) == b.host_str().map(str::to_ascii_lowercase)
        && a.port_or_known_default() == b.port_or_known_default()
        && b.username().is_empty()
        && b.password().is_none()
        && b.host_str().is_some()
}

/// `query` with the segments named `name` taken out (`name` and its `%24` spelling, any case).
fn drop_param(query: &str, name: &str) -> Vec<String> {
    let enc = name.replace('$', "%24");
    query
        .split('&')
        .filter(|seg| {
            let key = seg.split('=').next().unwrap_or("");
            !(key.eq_ignore_ascii_case(name) || key.eq_ignore_ascii_case(&enc))
        })
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .collect()
}

/// `url` with the parameter `name` set to `value` (replacing any of the same name), the other
/// parameters left exactly as written: the text is cut and joined, not parsed and written out
/// again, so that nothing of the provider's own spelling of a filter changes.
fn with_param(url: &str, name: &str, value: &str) -> Result<String, ()> {
    Url::parse(url).map_err(|_| ())?;
    let (rest, fragment) = match url.split_once('#') {
        Some((r, f)) => (r, Some(f)),
        None => (url, None),
    };
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut segs = drop_param(query, name);
    let enc: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
    segs.push(format!("{name}={enc}"));
    let mut out = format!("{path}?{}", segs.join("&"));
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    Ok(out)
}

/// The value of the parameter `name` of an address, if it has one (`$top` may also be written
/// `%24top`).
fn param_of(url: &str) -> impl Fn(&str) -> Option<String> + '_ {
    move |name| {
        let rest = url.split_once('#').map_or(url, |x| x.0);
        let query = rest.split_once('?')?.1;
        let enc = name.replace('$', "%24");
        query.split('&').find_map(|seg| {
            let (k, v) = seg.split_once('=')?;
            (k.eq_ignore_ascii_case(name) || k.eq_ignore_ascii_case(&enc)).then(|| v.to_string())
        })
    }
}

/// The first request of a full read: an explicit `$top` or size parameter above the limit is cut.
fn first_url(spec: &PullSpec, limits: &PageLimits) -> Result<String, ()> {
    let cut = limits.page_size.unwrap_or(PAGE_SIZE_CEILING);
    let name = match &spec.paging {
        Paging::OData => Some("$top"),
        Paging::Cursor(c) => c.size_param.as_deref(),
    };
    let Some(name) = name else {
        return Ok(spec.start.clone());
    };
    match param_of(&spec.start)(name) {
        Some(v) => {
            let n = v.parse::<u64>().unwrap_or(u64::MAX);
            if n <= u64::from(cut) && n >= 1 {
                Ok(spec.start.clone())
            } else {
                with_param(&spec.start, name, &cut.to_string())
            }
        }
        // Asked for a size and the start names none: a cursor provider gets its size parameter;
        // OData gets the `Prefer` header on every request instead (nextLinks do not repeat `$top`
        // on every service, and delta queries often refuse it).
        None => match (&spec.paging, limits.page_size) {
            (Paging::Cursor(_), Some(n)) => with_param(&spec.start, name, &n.to_string()),
            _ => Ok(spec.start.clone()),
        },
    }
}

fn cursor_paging_ok(c: &CursorPaging) -> bool {
    let pointer = |p: &str| p.starts_with('/') && p.len() <= 256;
    pointer(&c.items)
        && pointer(&c.next)
        && !c.param.is_empty()
        && c.size_param.as_ref().is_none_or(|p| !p.is_empty())
        && c.watermark
            .as_ref()
            .is_none_or(|w| pointer(&w.pointer) && !w.param.is_empty())
}

fn cursor_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_LINK_LEN && !s.chars().any(char::is_control)
}

/// The standard test of an expired token: a 410, or a 400, 404 or 409 whose JSON error code
/// (`error.code`, any case) is `resyncRequired`, `syncStateNotFound` or `syncStateInvalid`, the
/// words of a Graph-like service. A pull that sets no test of its own uses this one.
pub fn standard_says_resync(status: u16, body: &[u8]) -> bool {
    if status == 410 {
        return true;
    }
    if !matches!(status, 400 | 404 | 409) {
        return false;
    }
    let Ok(v) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    let code = v
        .pointer("/error/code")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        code.as_str(),
        "resyncrequired" | "syncstatenotfound" | "syncstateinvalid"
    )
}

/// Where the next request goes.
struct Pos {
    url: String,
    /// Reads everything.
    full: bool,
    /// The request carries a token that the provider may have let expire.
    token: bool,
    /// Pages and items taken by the pull so far, across calls.
    pages: u32,
    items: u64,
}

impl Session {
    /// Read one pull as far as the limits go (see the module's text). The session is not ended:
    /// the module reads the end and calls [`Session::finish_pull`], or goes on with the session.
    pub fn pull(
        &mut self,
        spec: &PullSpec,
        cursors: &mut dyn CursorStore,
        sink: &mut dyn PageSink,
    ) -> PullResult {
        let mut progress = Progress::default();
        let end = self.pull_inner(spec, cursors, sink, &mut progress);
        PullResult { end, progress }
    }

    fn pull_inner(
        &mut self,
        spec: &PullSpec,
        cursors: &mut dyn CursorStore,
        sink: &mut dyn PageSink,
        progress: &mut Progress,
    ) -> PullEnd {
        let limits = spec.limits.capped();
        if !valid_key(&spec.key) {
            return permanent("the pull has no valid name");
        }
        if let Paging::Cursor(c) = &spec.paging
            && !cursor_paging_ok(c)
        {
            return permanent("the cursor paging is not well formed");
        }
        let Ok(first) = first_url(spec, &limits) else {
            return permanent("the start address of the pull is not an address");
        };
        let mut state = match cursors.load(&spec.key) {
            Ok(s) => s.unwrap_or_default(),
            Err(e) => return cursor_end(e),
        };

        // Where to begin. A stored link that is not on the host of the start address is not
        // followed: the state is taken for one that is no longer good, and everything is read
        // again (with the sink told) from the start address.
        let mut resyncs = 0u32;
        let stale = state
            .resume
            .as_ref()
            .is_some_and(|r| !link_ok(&first, &r.next))
            || state
                .delta
                .as_ref()
                .is_some_and(|d| matches!(spec.paging, Paging::OData) && !same_origin(&first, d));
        if stale && let Some(end) = Self::clear_state(spec, cursors, sink, &mut state) {
            return end;
        }
        let mut pos = match (&state.resume, &state.delta) {
            (Some(r), _) => Pos {
                url: r.next.clone(),
                full: r.full,
                token: true,
                pages: r.pages,
                items: r.items,
            },
            (None, Some(d)) => Pos {
                url: delta_url(spec, &first, d),
                full: false,
                token: true,
                pages: 0,
                items: 0,
            },
            (None, None) => Pos {
                url: first.clone(),
                full: true,
                token: false,
                pages: 0,
                items: 0,
            },
        };
        progress.total_pages = pos.pages;
        progress.total_items = pos.items;
        let mut seen: HashSet<String> = HashSet::new();

        loop {
            if progress.pages >= limits.max_pages {
                return PullEnd::More {
                    why: MoreWhy::PageBudget,
                };
            }
            if pos.pages >= limits.max_total_pages {
                return permanent("the pull read more pages than a pull may: taken for a loop");
            }
            if !self.has_room() {
                return PullEnd::More {
                    why: MoreWhy::SessionLimit,
                };
            }
            if !seen.insert(pos.url.clone()) {
                return permanent("the provider named a page that this call had already read");
            }
            let mut req = CallRequest::get(pos.url.clone()).limits(CallLimits {
                timeout: None,
                max_response: Some(limits.max_page_bytes),
            });
            for (k, v) in &spec.headers {
                req = req.header(k, v);
            }
            if matches!(spec.paging, Paging::OData)
                && let Some(n) = limits.page_size
            {
                req = req.header("Prefer", &format!("odata.maxpagesize={n}"));
            }
            let reply = match self.exchange(req) {
                Ok(r) => r,
                Err(e) => return end_of(e),
            };

            // A token that the provider no longer knows.
            if pos.token && spec.resync_test.says(reply.status, &reply.body) {
                match spec.resync {
                    Resync::Automatic { max } if resyncs < max => {
                        resyncs += 1;
                        if let Some(end) = Self::clear_state(spec, cursors, sink, &mut state) {
                            return end;
                        }
                        pos = Pos {
                            url: first.clone(),
                            full: true,
                            token: false,
                            pages: 0,
                            items: 0,
                        };
                        progress.total_pages = 0;
                        progress.total_items = 0;
                        seen.clear();
                        continue;
                    }
                    Resync::Automatic { .. } => {
                        // Cleared, so that the next call reads everything; the job tries later.
                        // The sink is told now, as for any clear: what it holds was built from
                        // a token that is gone.
                        if let Some(end) = Self::clear_state(spec, cursors, sink, &mut state) {
                            return end;
                        }
                        return PullEnd::Retry {
                            after: None,
                            error: failure(
                                FailureKind::Status,
                                RetryClass::Retriable,
                                "the provider let the token of a full read expire again",
                                Some(reply.status),
                            ),
                        };
                    }
                    Resync::Report => {
                        // The module is told by the end itself, and it decides what to drop.
                        state = PullState::default();
                        return match cursors.save(&spec.key, &state) {
                            Ok(()) => PullEnd::ResyncRequired,
                            Err(e) => cursor_end(e),
                        };
                    }
                }
            }
            let reply = match self.judge(reply) {
                Ok(r) => r,
                Err(e) => return end_of(e),
            };

            // The page.
            let Ok(body) = serde_json::from_slice::<Value>(&reply.body) else {
                return permanent("a page is not JSON");
            };
            let (items_ptr, next_ptr) = match &spec.paging {
                Paging::OData => ("/value", "/@odata.nextLink"),
                Paging::Cursor(c) => (c.items.as_str(), c.next.as_str()),
            };
            let Some(items) = body.pointer(items_ptr).and_then(Value::as_array) else {
                return permanent("a page has no list of items where the pull expects it");
            };
            if items.len() > limits.max_items_per_page as usize {
                return permanent("a page holds more items than the pull allows");
            }
            let next: Option<String> = match body.pointer(next_ptr) {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if s.is_empty() => None,
                Some(Value::String(s)) => Some(s.clone()),
                Some(Value::Number(n)) if matches!(spec.paging, Paging::Cursor(_)) => {
                    Some(n.to_string())
                }
                Some(_) => return permanent("the link to the next page is not text"),
            };
            let mut delta: Option<String> = None;
            let next_url: Option<String> = match (&spec.paging, next) {
                (_, None) => None,
                (Paging::OData, Some(link)) => {
                    if link.len() > MAX_LINK_LEN || !same_origin(&pos.url, &link) {
                        return permanent(
                            "the link to the next page leaves the host of the request",
                        );
                    }
                    Some(link)
                }
                (Paging::Cursor(c), Some(cursor)) => {
                    if !cursor_ok(&cursor) {
                        return permanent("the cursor of the next page is not acceptable");
                    }
                    match with_param(&pos.url, &c.param, &cursor) {
                        Ok(u) => Some(u),
                        Err(()) => return permanent("the cursor could not be put on an address"),
                    }
                }
            };
            if next_url.is_none() {
                match &spec.paging {
                    Paging::OData => match body.pointer("/@odata.deltaLink") {
                        None | Some(Value::Null) => {}
                        Some(Value::String(l))
                            if l.len() <= MAX_LINK_LEN && same_origin(&pos.url, l) =>
                        {
                            delta = Some(l.clone());
                        }
                        Some(_) => {
                            return permanent("the delta link leaves the host of the request");
                        }
                    },
                    Paging::Cursor(c) => {
                        if let Some(w) = &c.watermark {
                            match body.pointer(&w.pointer) {
                                None | Some(Value::Null) => {}
                                Some(Value::String(s)) if cursor_ok(s) => delta = Some(s.clone()),
                                Some(Value::Number(n)) => delta = Some(n.to_string()),
                                Some(_) => {
                                    return permanent(
                                        "the watermark of the last page is not usable",
                                    );
                                }
                            }
                        }
                    }
                }
                if spec.expect_delta && delta.is_none() {
                    return permanent("the last page carries no token for the next pull");
                }
            } else {
                if next_url.as_ref().is_some_and(|u| seen.contains(u)) {
                    // Checked before the page is taken: a chain that comes back on itself gives
                    // the module nothing more.
                    return permanent("the provider named a page that this call had already read");
                }
                if matches!(spec.paging, Paging::OData)
                    && body
                        .pointer("/@odata.deltaLink")
                        .is_some_and(|l| l.as_str() != Some("") && !l.is_null())
                {
                    return permanent("a page carries both a next link and a delta link");
                }
            }

            // The module takes the page, and then the checkpoint is written.
            let n = items.len() as u64;
            match sink.page(Page {
                index: pos.pages,
                full: pos.full,
                items,
            }) {
                Ok(()) => {}
                Err(e) => return sink_end(e),
            }
            pos.pages += 1;
            pos.items += n;
            progress.pages += 1;
            progress.items += n;
            progress.total_pages = pos.pages;
            progress.total_items = pos.items;

            match next_url {
                Some(url) => {
                    state.resume = Some(Resume {
                        next: url.clone(),
                        full: pos.full,
                        pages: pos.pages,
                        items: pos.items,
                    });
                    if let Err(e) = cursors.save(&spec.key, &state) {
                        return cursor_end(e);
                    }
                    pos.url = url;
                    pos.token = true;
                }
                None => {
                    let full = pos.full;
                    state = PullState {
                        delta: delta.clone(),
                        resume: None,
                    };
                    if let Err(e) = cursors.save(&spec.key, &state) {
                        return cursor_end(e);
                    }
                    return PullEnd::Done {
                        full,
                        delta: delta.is_some(),
                    };
                }
            }
        }
    }

    /// Tell the sink that a full read begins, and clear the state. The sink first, so that a crash
    /// between the two leaves a state that reads again and tells the sink again.
    fn clear_state(
        spec: &PullSpec,
        cursors: &mut dyn CursorStore,
        sink: &mut dyn PageSink,
        state: &mut PullState,
    ) -> Option<PullEnd> {
        if let Err(e) = sink.reset() {
            return Some(sink_end(e));
        }
        *state = PullState::default();
        match cursors.save(&spec.key, state) {
            Ok(()) => None,
            Err(e) => Some(cursor_end(e)),
        }
    }

    /// End the session by what a pull returned: a pull that is done is a run that succeeded, one
    /// that is under way is partial, one that will be tried again is `retrying`, one that will not
    /// pass is `failed`. The count is the items this call took, for every end: pages taken before a
    /// failure count against the volume cap of the connection like any others.
    pub fn finish_pull(self, result: &PullResult) {
        let items = usize::try_from(result.progress.items).unwrap_or(usize::MAX);
        match &result.end {
            PullEnd::Done { .. } => self.finish(items),
            PullEnd::More { why } => self.finish_partial(
                items,
                match why {
                    MoreWhy::PageBudget => "the pull reached its page budget",
                    MoreWhy::SessionLimit => "the pull reached the limit of its session",
                },
            ),
            PullEnd::ResyncRequired => {
                self.finish_partial(items, "the provider let the token expire")
            }
            PullEnd::Fenced => self.finish_partial(items, "the job lost its lease"),
            PullEnd::Retry { error, .. }
            | PullEnd::Blocked { error }
            | PullEnd::Failed { error } => self.fail_after(error, items),
        }
    }
}

/// Is a stored link one that a pull may follow?
fn link_ok(first: &str, link: &str) -> bool {
    link.len() <= MAX_LINK_LEN && same_origin(first, link)
}

/// The first request of an incremental read from the token that the last pull kept.
fn delta_url(spec: &PullSpec, first: &str, token: &str) -> String {
    match &spec.paging {
        Paging::OData => token.to_string(),
        Paging::Cursor(c) => match &c.watermark {
            Some(w) => with_param(first, &w.param, token).unwrap_or_else(|()| first.into()),
            None => first.to_string(),
        },
    }
}

fn cursor_end(e: CursorError) -> PullEnd {
    match e {
        CursorError::Fenced => PullEnd::Fenced,
        CursorError::Busy => PullEnd::Retry {
            after: None,
            error: SessionError::Refused(Refusal::StoreBusy),
        },
        CursorError::Failed(text) => PullEnd::Failed {
            error: failure(
                FailureKind::Request,
                RetryClass::Permanent,
                &text.chars().take(200).collect::<String>(),
                None,
            ),
        },
    }
}

fn sink_end(e: SinkError) -> PullEnd {
    match e {
        SinkError::Fenced => PullEnd::Fenced,
        SinkError::Retry(text) => PullEnd::Retry {
            after: None,
            error: failure(
                FailureKind::Request,
                RetryClass::Retriable,
                &text.chars().take(200).collect::<String>(),
                None,
            ),
        },
        SinkError::Fail(text) => PullEnd::Failed {
            error: failure(
                FailureKind::Request,
                RetryClass::Permanent,
                &text.chars().take(200).collect::<String>(),
                None,
            ),
        },
    }
}

#[cfg(test)]
#[path = "pull_tests.rs"]
mod tests;
