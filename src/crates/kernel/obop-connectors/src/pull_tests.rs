//! Tests of paged and delta pulls (D101, N3). The counterpart is a stand-in on a loopback address
//! that pages, throttles and lets delta tokens expire; the store is in memory, and the PostgreSQL
//! pool check is `tests/pull_pg.rs`.

use super::*;
use crate::catalog::Provider;
use crate::model::*;
use crate::net::testserver;
use crate::runtime::{Config, Runtime};
use crate::secretbox::SecretBox;
use crate::session::SessionPurpose;
use crate::util::str_of;
use obop_commands::Dispatcher;
use obop_storage::{Backend, Fields};
use obop_types::DataClass as C;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const SECRET: &str = "sk_live_NEVERSHOWTHIS_12345";

fn put(b: &Arc<dyn Backend>, model: &str, id: &str, v: Value) {
    b.insert(model, id, v.as_object().unwrap()).unwrap();
}

fn provider() -> Provider {
    let mut p = Provider::native("acme", "Acme", vec!["127.0.0.1"]);
    p.direction = "both";
    p.auth_kind = "api_key";
    p.max_classes = vec![C::None, C::PublicDirectory, C::Internal];
    p.sessions = vec![SessionPurpose::inbound(
        "directory.pull",
        "Read the directory of the operator",
        &[C::PublicDirectory],
        true,
    )];
    p
}

struct Rig {
    rt: Arc<Runtime>,
    b: Arc<dyn Backend>,
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

fn rig_with(p: Provider, reply: impl Fn(&str) -> String + Send + Sync + 'static) -> Rig {
    let b: Arc<dyn Backend> = obop_storage::testing::Flaky::memory().1;
    let srv = testserver::serve(reply);
    let rt = Runtime::with_providers(
        b.clone(),
        Arc::new(Dispatcher::new()),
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
        port: srv.port,
        seen: srv.requests,
    }
}

impl Rig {
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn open(&self) -> Session {
        self.rt.session("c1", "directory.pull").unwrap()
    }

    fn requests(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }

    fn request_lines(&self) -> Vec<String> {
        self.requests()
            .iter()
            .map(|r| r.lines().next().unwrap_or("").to_string())
            .collect()
    }

    /// Five failed runs in a row stop a connection (N1); a test that fails on purpose many times
    /// puts it back.
    fn heal(&self) {
        self.b
            .update(
                CONNECTION,
                "c1",
                json!({"state": "connected"}).as_object().unwrap(),
            )
            .unwrap();
    }

    fn runs(&self) -> Vec<Fields> {
        let mut v: Vec<(String, Fields)> = self.b.list(SYNC_RUN).unwrap();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v.into_iter().map(|x| x.1).collect()
    }

    /// One call of `pull` in a session of its own, ended by `finish_pull`.
    fn run(
        &self,
        spec: &PullSpec,
        cursors: &mut dyn CursorStore,
        sink: &mut dyn PageSink,
    ) -> PullResult {
        let mut s = self.open();
        let res = s.pull(spec, cursors, sink);
        s.finish_pull(&res);
        res
    }
}

fn answer(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n{body}",
        body.len()
    )
}

fn host_of(req: &str) -> String {
    req.lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("host").then(|| v.trim().to_string())
        })
        .unwrap_or_default()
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

fn query_of(target: &str, name: &str) -> Option<String> {
    let (_, q) = target.split_once('?')?;
    q.split('&').find_map(|s| {
        let (k, v) = s.split_once('=')?;
        (k == name).then(|| v.to_string())
    })
}

// ---- the stand-in ---------------------------------------------------------------------------

/// A directory that answers like a delta query of a Graph-like service: items in pages, a next
/// link until the last page, a delta link on the last page, a token that is no longer good once
/// `expired_before` has passed it, and answers that a test scripts by the number of the request.
struct Dir {
    items: Mutex<Vec<u64>>,
    /// The page size of the server when the request names none.
    page: usize,
    /// Tokens of an epoch below this are gone.
    expired_before: Mutex<u32>,
    epoch: Mutex<u32>,
    /// A raw answer for the request with this number (from 1).
    script: Mutex<HashMap<usize, String>>,
    count: Mutex<usize>,
    /// How the server says that a token is gone, when it is not the Graph-like 410.
    gone: Mutex<Option<String>>,
}

impl Dir {
    fn new(n: u64, page: usize) -> Arc<Dir> {
        Arc::new(Dir {
            items: Mutex::new((1..=n).collect()),
            page,
            expired_before: Mutex::new(0),
            epoch: Mutex::new(1),
            script: Mutex::new(HashMap::new()),
            count: Mutex::new(0),
            gone: Mutex::new(None),
        })
    }

    fn add(&self, n: usize) {
        let mut v = self.items.lock().unwrap();
        let last = v.last().copied().unwrap_or(0);
        v.extend(last + 1..=last + n as u64);
    }

    fn at(&self, request: usize, raw: String) {
        self.script.lock().unwrap().insert(request, raw);
    }

    /// Every token that was given so far is gone.
    fn expire_everything(&self) {
        let mut e = self.epoch.lock().unwrap();
        *e += 1;
        *self.expired_before.lock().unwrap() = *e;
    }

    /// From now on a token that is gone is answered with this raw answer instead of the 410 of a
    /// Graph-like service (a provider that says it in its own words).
    fn gone_as(&self, raw: String) {
        *self.gone.lock().unwrap() = Some(raw);
    }

    fn reply(&self, req: &str) -> String {
        let n = {
            let mut c = self.count.lock().unwrap();
            *c += 1;
            *c
        };
        if let Some(raw) = self.script.lock().unwrap().remove(&n) {
            return raw;
        }
        let target = target_of(req);
        let host = host_of(req);
        let token = query_of(&target, "$skiptoken").or_else(|| query_of(&target, "$deltatoken"));
        let (epoch, offset) = match token {
            Some(t) => {
                let (e, o) = t.split_once('.').unwrap_or(("0", "0"));
                (
                    e.parse::<u32>().unwrap_or(0),
                    o.parse::<usize>().unwrap_or(0),
                )
            }
            None => (*self.epoch.lock().unwrap(), 0),
        };
        if epoch < *self.expired_before.lock().unwrap() {
            if let Some(raw) = self.gone.lock().unwrap().clone() {
                return raw;
            }
            return answer(
                "410 Gone",
                "",
                r#"{"error":{"code":"syncStateNotFound","message":"gone"}}"#,
            );
        }
        let size = header_of(req, "prefer")
            .and_then(|p| p.strip_prefix("odata.maxpagesize=").map(str::to_string))
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(self.page)
            .min(self.page);
        let items = self.items.lock().unwrap();
        let end = (offset + size).min(items.len());
        let slice: Vec<Value> = items[offset.min(end)..end]
            .iter()
            .map(|i| json!({"id": i}))
            .collect();
        let base = format!("http://{host}/users/delta");
        let body = if end < items.len() {
            json!({"value": slice, "@odata.nextLink": format!("{base}?$skiptoken={epoch}.{end}")})
        } else {
            json!({"value": slice, "@odata.deltaLink": format!("{base}?$deltatoken={epoch}.{end}")})
        };
        testserver::ok(&body.to_string())
    }
}

fn dir_rig(dir: &Arc<Dir>) -> Rig {
    let d = dir.clone();
    rig_with(provider(), move |req| d.reply(req))
}

fn spec(r: &Rig) -> PullSpec {
    PullSpec::odata("users", r.url("/users/delta"))
}

/// A module's side that keeps what it is given.
#[derive(Default)]
struct Collect {
    ids: Vec<u64>,
    pages: Vec<(u32, bool, usize)>,
    resets: u32,
    /// Fail the page with this index, once.
    fail_page: Option<(u32, SinkError)>,
    /// Called after a page is taken.
    after: Option<Box<dyn FnMut(u32)>>,
}

impl PageSink for Collect {
    fn reset(&mut self) -> Result<(), SinkError> {
        self.resets += 1;
        self.ids.clear();
        Ok(())
    }

    fn page(&mut self, page: Page<'_>) -> Result<(), SinkError> {
        if self
            .fail_page
            .as_ref()
            .is_some_and(|(i, _)| *i == page.index)
        {
            return Err(self.fail_page.take().unwrap().1);
        }
        self.pages.push((page.index, page.full, page.items.len()));
        self.ids
            .extend(page.items.iter().filter_map(|i| i["id"].as_u64()));
        if let Some(f) = self.after.as_mut() {
            f(page.index);
        }
        Ok(())
    }
}

/// A cursor store that can fail a save (busy, or the fence is gone) from the nth save on.
struct Gated {
    inner: MemoryCursors,
    saves: usize,
    busy_at: Option<usize>,
    fenced_at: Option<usize>,
}

impl Gated {
    fn new(inner: MemoryCursors) -> Self {
        Gated {
            inner,
            saves: 0,
            busy_at: None,
            fenced_at: None,
        }
    }
}

impl CursorStore for Gated {
    fn load(&mut self, key: &str) -> Result<Option<PullState>, CursorError> {
        self.inner.load(key)
    }

    fn save(&mut self, key: &str, state: &PullState) -> Result<(), CursorError> {
        self.saves += 1;
        if self.fenced_at.is_some_and(|n| self.saves >= n) {
            return Err(CursorError::Fenced);
        }
        if self.busy_at == Some(self.saves) {
            return Err(CursorError::Busy);
        }
        self.inner.save(key, state)
    }
}

fn error_of(end: &PullEnd) -> &SessionError {
    match end {
        PullEnd::Retry { error, .. } | PullEnd::Blocked { error } | PullEnd::Failed { error } => {
            error
        }
        other => panic!("expected an error end, got {other:?}"),
    }
}

// ---- pages and delta --------------------------------------------------------------------------

#[test]
fn a_full_read_follows_next_links_and_the_next_pull_reads_only_what_changed() {
    let dir = Dir::new(5, 2);
    let r = dir_rig(&dir);
    let mut cur = MemoryCursors::default();
    let mut sink = Collect::default();

    let first = r.run(&spec(&r).expect_delta(), &mut cur, &mut sink);
    assert_eq!(
        first.end,
        PullEnd::Done {
            full: true,
            delta: true
        }
    );
    assert_eq!(sink.ids, vec![1, 2, 3, 4, 5]);
    assert_eq!(sink.pages, vec![(0, true, 2), (1, true, 2), (2, true, 1)]);
    assert_eq!(
        first.progress,
        Progress {
            pages: 3,
            items: 5,
            total_pages: 3,
            total_items: 5
        }
    );
    let state = cur.load("users").unwrap().unwrap();
    assert!(
        state.resume.is_none(),
        "a pull that is done leaves no resume link"
    );
    assert!(state.delta.as_deref().unwrap().contains("$deltatoken="));
    assert_eq!(r.requests().len(), 3);

    // Three more people: the next pull asks the delta link and reads those only.
    dir.add(3);
    let mut sink2 = Collect::default();
    let second = r.run(&spec(&r).expect_delta(), &mut cur, &mut sink2);
    assert_eq!(
        second.end,
        PullEnd::Done {
            full: false,
            delta: true
        }
    );
    assert_eq!(sink2.ids, vec![6, 7, 8]);
    assert_eq!(sink2.pages, vec![(0, false, 2), (1, false, 1)]);
    assert_eq!(sink2.resets, 0);
    assert_eq!(r.requests().len(), 5);
    assert!(r.request_lines()[3].contains("$deltatoken=1.5"));

    // Nothing changed: one request, one empty page.
    let mut sink3 = Collect::default();
    let third = r.run(&spec(&r), &mut cur, &mut sink3);
    assert!(matches!(third.end, PullEnd::Done { full: false, .. }));
    assert!(sink3.ids.is_empty());
    assert_eq!(r.requests().len(), 6);

    // Every request carried the credential once, and the runs say what was done.
    for q in r.requests() {
        let auth: Vec<&str> = q
            .lines()
            .filter(|l| l.to_ascii_lowercase().starts_with("authorization:"))
            .collect();
        assert_eq!(auth.len(), 1, "one credential per request");
    }
    let runs = r.runs();
    assert_eq!(runs.len(), 3);
    assert!(runs.iter().all(|x| str_of(x, "status") == "succeeded"));
    assert_eq!(runs[0]["records"], 5);
    assert_eq!(runs[1]["records"], 3);
}

#[test]
fn a_link_that_leaves_the_origin_is_refused_and_its_page_is_not_used() {
    // The other server is on an address that the provider names, so that only the rule of the
    // pull (same scheme, host and port) stands in the way, not the host list of the session.
    let other = testserver::serve(|_| testserver::ok(r#"{"value":[{"id":99}]}"#));
    let cases = [
        ("another port", format!("http://127.0.0.1:{}/x", other.port)),
        ("another scheme", "https://127.0.0.1/x".to_string()),
        ("another host", "http://localhost/x".to_string()),
        (
            "credentials in the link",
            "http://user:pw@127.0.0.1/x".to_string(),
        ),
        ("not a link", "/users/delta?$skiptoken=1.2".to_string()),
    ];
    for (what, link) in cases {
        let l = link.clone();
        let r = rig_with(provider(), move |_| {
            testserver::ok(&json!({"value": [{"id": 1}], "@odata.nextLink": l}).to_string())
        });
        let mut cur = MemoryCursors::default();
        let mut sink = Collect::default();
        let res = r.run(&spec(&r), &mut cur, &mut sink);
        let PullEnd::Failed { error } = &res.end else {
            panic!("{what}: expected a failure, got {:?}", res.end);
        };
        assert_eq!(error.class(), RetryClass::Permanent, "{what}");
        assert!(error.reason().contains("leaves the host"), "{what}");
        assert!(
            !error.reason().contains("127.0.0.1"),
            "{what}: no link in a reason"
        );
        assert!(
            sink.pages.is_empty(),
            "{what}: the page that carried it is not used"
        );
        assert!(cur.texts.is_empty(), "{what}: nothing was checkpointed");
        assert_eq!(r.requests().len(), 1, "{what}: no second request");
    }
    assert!(
        other.requests.lock().unwrap().is_empty(),
        "the credential was never sent to the other server"
    );
}

#[test]
fn a_repeated_link_is_a_loop_and_stops_the_read() {
    // A page that names itself: refused before the module sees it.
    let r = rig_with(provider(), |req| {
        let me = format!("http://{}{}", host_of(req), target_of(req));
        testserver::ok(&json!({"value": [{"id": 1}], "@odata.nextLink": me}).to_string())
    });
    let mut cur = MemoryCursors::default();
    let mut sink = Collect::default();
    let res = r.run(&spec(&r), &mut cur, &mut sink);
    assert!(matches!(res.end, PullEnd::Failed { .. }));
    assert!(error_of(&res.end).reason().contains("already read"));
    assert!(sink.pages.is_empty());
    assert_eq!(r.requests().len(), 1);

    // A chain that comes back on itself: A, B, then A again. A is taken, B is refused.
    let r = rig_with(provider(), |req| {
        let host = host_of(req);
        let t = target_of(req);
        let (id, next) = if t.contains("page=b") {
            (2, "a")
        } else {
            (1, "b")
        };
        testserver::ok(
            &json!({"value": [{"id": id}], "@odata.nextLink": format!("http://{host}/users/delta?page={next}")}).to_string(),
        )
    });
    let mut cur = MemoryCursors::default();
    let mut sink = Collect::default();
    let res = r.run(
        &PullSpec::odata("users", r.url("/users/delta?page=a")),
        &mut cur,
        &mut sink,
    );
    assert!(matches!(res.end, PullEnd::Failed { .. }));
    assert_eq!(
        sink.ids,
        vec![1],
        "the page that closed the chain is not used"
    );
    assert_eq!(r.requests().len(), 2);
}

#[test]
fn a_pull_that_goes_on_for_ever_is_stopped_by_max_total_pages() {
    // Every page names a new link: no repeat, no end.
    let n = Arc::new(Mutex::new(0u32));
    let r = rig_with(provider(), move |req| {
        let mut c = n.lock().unwrap();
        *c += 1;
        testserver::ok(
            &json!({"value": [], "@odata.nextLink": format!("http://{}/p?n={}", host_of(req), *c)})
                .to_string(),
        )
    });
    let mut cur = MemoryCursors::default();
    let mut sink = Collect::default();
    let mut s = spec(&r);
    s.limits.max_total_pages = 4;
    s.limits.max_pages = 100;
    let res = r.run(&s, &mut cur, &mut sink);
    assert!(matches!(res.end, PullEnd::Failed { .. }));
    assert!(error_of(&res.end).reason().contains("taken for a loop"));
    assert_eq!(sink.pages.len(), 4);
    assert_eq!(res.progress.total_pages, 4);
}

#[test]
fn max_pages_ends_a_call_with_more_and_the_next_call_goes_on_from_the_link() {
    let dir = Dir::new(10, 2);
    let r = dir_rig(&dir);
    let mut cur = MemoryCursors::default();
    let mut sink = Collect::default();
    let mut s = spec(&r);
    s.limits.max_pages = 2;

    let a = r.run(&s, &mut cur, &mut sink);
    assert_eq!(
        a.end,
        PullEnd::More {
            why: MoreWhy::PageBudget
        }
    );
    assert_eq!(sink.ids, vec![1, 2, 3, 4]);
    let state = cur.load("users").unwrap().unwrap();
    let resume = state.resume.expect("a link to go on from");
    assert_eq!((resume.pages, resume.items, resume.full), (2, 4, true));

    let b = r.run(&s, &mut cur, &mut sink);
    assert_eq!(
        b.end,
        PullEnd::More {
            why: MoreWhy::PageBudget
        }
    );
    assert_eq!(b.progress.total_pages, 4, "the count goes on across calls");
    let c = r.run(&s, &mut cur, &mut sink);
    assert_eq!(
        c.end,
        PullEnd::Done {
            full: true,
            delta: true
        }
    );
    assert_eq!(
        sink.ids,
        (1..=10).collect::<Vec<u64>>(),
        "each item once, in order"
    );
    assert_eq!(
        sink.pages.iter().map(|p| p.0).collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 4],
        "the page numbers go on"
    );
    assert_eq!(r.requests().len(), 5, "no page was read twice");
    // The runs: two partial, one succeeded.
    let status: Vec<String> = r
        .runs()
        .iter()
        .map(|x| str_of(x, "status").to_string())
        .collect();
    assert_eq!(status, vec!["partial", "partial", "succeeded"]);
}

#[test]
fn a_restart_resumes_from_the_stored_state_and_not_from_the_start() {
    let dir = Dir::new(8, 2);
    let r = dir_rig(&dir);
    let mut cur = MemoryCursors::default();
    // The module cannot take page 2 (a restart, a deploy): the first two pages are checkpointed.
    let mut sink = Collect {
        fail_page: Some((2, SinkError::Retry("the process is going down".into()))),
        ..Default::default()
    };
    let res = r.run(&spec(&r), &mut cur, &mut sink);
    assert!(matches!(res.end, PullEnd::Retry { .. }));
    assert_eq!(sink.ids, vec![1, 2, 3, 4]);
    let before = r.requests().len();
    assert_eq!(before, 3);

    // A new process: a store loaded from the text, a new sink, a new session.
    let saved = cur.texts.clone();
    drop(cur);
    let mut cur = MemoryCursors { texts: saved };
    let mut sink = Collect::default();
    let res = r.run(&spec(&r), &mut cur, &mut sink);
    assert_eq!(
        res.end,
        PullEnd::Done {
            full: true,
            delta: true
        }
    );
    assert_eq!(sink.ids, vec![5, 6, 7, 8], "page 2 on, nothing before it");
    assert_eq!(
        sink.pages[0].0, 2,
        "the page number is the pull's, not the call's"
    );
    // The first request after the restart is the stored link, not the start address.
    assert!(r.request_lines()[before].contains("$skiptoken=1.4"));
    assert_eq!(res.progress.total_items, 8);
    assert_eq!(res.progress.items, 4);
}

#[test]
fn a_page_may_come_twice_after_a_crash_between_the_module_and_the_checkpoint() {
    let dir = Dir::new(6, 2);
    let r = dir_rig(&dir);
    let mut cur = Gated::new(MemoryCursors::default());
    cur.busy_at = Some(2);
    let mut sink = Collect::default();
    let res = r.run(&spec(&r), &mut cur, &mut sink);
    // Page 1 is taken and its checkpoint is written; page 2 is taken and its checkpoint is not.
    assert!(
        matches!(
            &res.end,
            PullEnd::Retry {
                error: SessionError::Refused(Refusal::StoreBusy),
                ..
            }
        ),
        "{:?}",
        res.end
    );
    assert_eq!(sink.ids, vec![1, 2, 3, 4]);
    let mut sink2 = Collect::default();
    let res = r.run(&spec(&r), &mut cur, &mut sink2);
    assert!(matches!(res.end, PullEnd::Done { .. }));
    assert_eq!(
        sink2.ids,
        vec![3, 4, 5, 6],
        "page 2 again, then the rest: at least once"
    );
}

#[test]
fn a_lost_fence_stops_the_pull_with_no_further_call() {
    let dir = Dir::new(10, 2);
    let r = dir_rig(&dir);
    let mut cur = Gated::new(MemoryCursors::default());
    cur.fenced_at = Some(2);
    let mut sink = Collect::default();
    let res = r.run(&spec(&r), &mut cur, &mut sink);
    assert_eq!(res.end, PullEnd::Fenced);
    assert_eq!(
        r.requests().len(),
        2,
        "no request after the fence was refused"
    );
    assert_eq!(
        cur.inner
            .load("users")
            .unwrap()
            .unwrap()
            .resume
            .unwrap()
            .pages,
        1,
        "the refused save wrote nothing"
    );
    // A fence that is gone at the first read stops before any request.
    struct Gone;
    impl CursorStore for Gone {
        fn load(&mut self, _: &str) -> Result<Option<PullState>, CursorError> {
            Err(CursorError::Fenced)
        }
        fn save(&mut self, _: &str, _: &PullState) -> Result<(), CursorError> {
            panic!("a pull whose fence is gone writes nothing")
        }
    }
    let n = r.requests().len();
    let res = r.run(&spec(&r), &mut Gone, &mut Collect::default());
    assert_eq!(res.end, PullEnd::Fenced);
    assert_eq!(r.requests().len(), n);
    // The sink may also say it: a module whose own write was refused by the fence.
    let mut sink = Collect {
        fail_page: Some((0, SinkError::Fenced)),
        ..Default::default()
    };
    let res = r.run(&spec(&r), &mut MemoryCursors::default(), &mut sink);
    assert_eq!(res.end, PullEnd::Fenced);
    assert_eq!(str_of(r.runs().last().unwrap(), "status"), "partial");
}

#[test]
fn a_busy_store_and_a_broken_state_are_not_the_same() {
    struct Busy;
    impl CursorStore for Busy {
        fn load(&mut self, _: &str) -> Result<Option<PullState>, CursorError> {
            Err(CursorError::Busy)
        }
        fn save(&mut self, _: &str, _: &PullState) -> Result<(), CursorError> {
            Ok(())
        }
    }
    let dir = Dir::new(2, 2);
    let r = dir_rig(&dir);
    let res = r.run(&spec(&r), &mut Busy, &mut Collect::default());
    assert!(matches!(res.end, PullEnd::Retry { .. }));
    assert_eq!(error_of(&res.end).class(), RetryClass::Retriable);
    // A stored text that this build did not write: a failure that will not pass, and no echo.
    let mut cur = MemoryCursors::default();
    cur.texts.insert(
        "users".into(),
        "{\"v\":7,\"secret\":\"hunter2hunter2\"}".into(),
    );
    let res = r.run(&spec(&r), &mut cur, &mut Collect::default());
    assert!(matches!(res.end, PullEnd::Failed { .. }));
    assert!(!error_of(&res.end).reason().contains("hunter2"));
    assert_eq!(r.requests().len(), 0, "nothing was asked");
}

// ---- throttling ----------------------------------------------------------------------------------

#[test]
fn a_429_or_503_is_a_retry_with_the_delay_the_provider_asked_and_the_progress_is_kept() {
    for (status, header, want) in [
        ("429 Too Many Requests", "retry-after: 7\r\n", Some(7)),
        ("503 Service Unavailable", "retry-after: 120\r\n", Some(120)),
        ("503 Service Unavailable", "", None),
        // A server that asks for more than a day is read as asking for a day.
        (
            "429 Too Many Requests",
            "retry-after: 999999999\r\n",
            Some(86_400),
        ),
        // Not a number or a date: no delay.
        ("429 Too Many Requests", "retry-after: soon\r\n", None),
    ] {
        let dir = Dir::new(6, 2);
        dir.at(2, answer(status, header, "{}"));
        let r = dir_rig(&dir);
        let mut cur = MemoryCursors::default();
        let mut sink = Collect::default();
        let res = r.run(&spec(&r), &mut cur, &mut sink);
        let PullEnd::Retry { after, error } = &res.end else {
            panic!("{status}: expected a retry, got {:?}", res.end);
        };
        assert_eq!(*after, want.map(Duration::from_secs), "{status} {header}");
        assert_eq!(error.class(), RetryClass::Retriable);
        assert_eq!(
            sink.ids,
            vec![1, 2],
            "the page before the throttle was taken"
        );
        assert_eq!(
            cur.load("users").unwrap().unwrap().resume.unwrap().pages,
            1,
            "and checkpointed"
        );
        assert_eq!(str_of(r.runs().last().unwrap(), "status"), "retrying");
        // The job tries again; the pull goes on from the throttled page.
        let res = r.run(&spec(&r), &mut cur, &mut sink);
        assert!(matches!(res.end, PullEnd::Done { .. }), "{status}");
        assert_eq!(
            sink.ids,
            vec![1, 2, 3, 4, 5, 6],
            "{status}: nothing twice, nothing lost"
        );
    }
}

#[test]
fn a_5xx_on_the_first_request_leaves_no_state_and_has_no_delay_without_a_header() {
    let dir = Dir::new(3, 2);
    dir.at(1, answer("500 Internal Server Error", "", "oops"));
    let r = dir_rig(&dir);
    let mut cur = MemoryCursors::default();
    let res = r.run(&spec(&r), &mut cur, &mut Collect::default());
    assert!(matches!(res.end, PullEnd::Retry { after: None, .. }));
    assert!(cur.texts.is_empty());
}

#[test]
fn a_404_or_401_is_a_failure_that_will_not_pass() {
    for status in [
        "404 Not Found",
        "403 Forbidden",
        "401 Unauthorized",
        "400 Bad Request",
    ] {
        let dir = Dir::new(3, 2);
        dir.at(1, answer(status, "retry-after: 5\r\n", "{}"));
        dir.at(2, answer(status, "retry-after: 5\r\n", "{}"));
        let r = dir_rig(&dir);
        let res = r.run(
            &spec(&r),
            &mut MemoryCursors::default(),
            &mut Collect::default(),
        );
        let PullEnd::Failed { error } = &res.end else {
            panic!("{status}: {:?}", res.end);
        };
        assert_eq!(
            error.retry_after(),
            None,
            "{status}: no delay with a status that will not pass"
        );
    }
}

// ---- expired delta tokens ---------------------------------------------------------------------------

fn full_then_expire(dir: &Arc<Dir>, r: &Rig) -> (MemoryCursors, Collect) {
    let mut cur = MemoryCursors::default();
    let mut sink = Collect::default();
    let res = r.run(&spec(r).expect_delta(), &mut cur, &mut sink);
    assert!(matches!(res.end, PullEnd::Done { full: true, .. }));
    dir.expire_everything();
    (cur, sink)
}

#[test]
fn an_expired_delta_token_leads_to_a_full_resync_with_one_reset() {
    let dir = Dir::new(5, 2);
    let r = dir_rig(&dir);
    let (mut cur, mut sink) = full_then_expire(&dir, &r);
    let used = r.requests().len();
    dir.add(2);
    sink.pages.clear();

    let res = r.run(&spec(&r).expect_delta(), &mut cur, &mut sink);
    assert_eq!(
        res.end,
        PullEnd::Done {
            full: true,
            delta: true
        }
    );
    assert_eq!(sink.resets, 1, "the module is told once");
    assert_eq!(
        sink.ids,
        vec![1, 2, 3, 4, 5, 6, 7],
        "the full read, from nothing"
    );
    assert!(
        sink.pages.iter().all(|p| p.1),
        "its pages say that they are full"
    );
    assert_eq!(sink.pages[0].0, 0);
    let lines = r.request_lines();
    assert!(lines[used].contains("$deltatoken="), "first the delta link");
    assert!(lines[used + 1].contains("/users/delta") && !lines[used + 1].contains("token"));
    // The delta link of the full read is the one that is kept, and it works.
    let state = cur.load("users").unwrap().unwrap();
    assert!(state.delta.unwrap().contains("$deltatoken=2."));
    let mut sink2 = Collect::default();
    let res = r.run(&spec(&r), &mut cur, &mut sink2);
    assert!(matches!(res.end, PullEnd::Done { full: false, .. }));
    assert_eq!(sink2.resets, 0);
}

#[test]
fn an_error_body_that_says_the_sync_state_is_gone_is_taken_like_a_410() {
    for code in ["resyncRequired", "syncStateNotFound", "SyncStateInvalid"] {
        let dir = Dir::new(3, 2);
        let r = dir_rig(&dir);
        let (mut cur, mut sink) = full_then_expire(&dir, &r);
        let n = r.requests().len();
        dir.at(
            n + 1,
            answer(
                "400 Bad Request",
                "",
                &json!({"error": {"code": code}}).to_string(),
            ),
        );
        let res = r.run(&spec(&r), &mut cur, &mut sink);
        assert!(
            matches!(res.end, PullEnd::Done { full: true, .. }),
            "{code}: {:?}",
            res.end
        );
        assert_eq!(sink.resets, 1, "{code}");
    }
    // Any other 400 is a request that was wrong, not an expired token.
    let dir = Dir::new(3, 2);
    let r = dir_rig(&dir);
    let (mut cur, mut sink) = full_then_expire(&dir, &r);
    let n = r.requests().len();
    dir.at(
        n + 1,
        answer("400 Bad Request", "", r#"{"error":{"code":"badRequest"}}"#),
    );
    let res = r.run(&spec(&r), &mut cur, &mut sink);
    assert!(matches!(res.end, PullEnd::Failed { .. }));
    assert_eq!(sink.resets, 0);
}

#[test]
fn a_token_that_expires_in_the_middle_of_a_full_read_is_tried_again_only_max_times() {
    // The 410 comes on request 3 (page 3 of the first read) and again on request 6 (page 3 of
    // the second read).
    for (max, want_done, want_resets) in [(0u32, false, 1u32), (1, false, 2), (2, true, 2)] {
        let dir = Dir::new(8, 2);
        let gone = || answer("410 Gone", "", r#"{"error":{"code":"syncStateNotFound"}}"#);
        dir.at(3, gone());
        dir.at(6, gone());
        let r = dir_rig(&dir);
        let mut cur = MemoryCursors::default();
        let mut sink = Collect::default();
        let s = spec(&r).resync(Resync::Automatic { max });
        let res = r.run(&s, &mut cur, &mut sink);
        if want_done {
            assert!(
                matches!(res.end, PullEnd::Done { full: true, .. }),
                "{:?}",
                res.end
            );
            assert_eq!(sink.ids, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        } else {
            let PullEnd::Retry { error, .. } = &res.end else {
                panic!("{:?}", res.end);
            };
            assert_eq!(error.class(), RetryClass::Retriable);
            assert_eq!(
                cur.load("users").unwrap().unwrap(),
                PullState::default(),
                "cleared, so the next call reads everything"
            );
        }
        assert_eq!(sink.resets, want_resets, "max {max}");
    }
}

#[test]
fn with_resync_report_the_module_decides_and_the_state_is_cleared() {
    let dir = Dir::new(5, 2);
    let r = dir_rig(&dir);
    let (mut cur, mut sink) = full_then_expire(&dir, &r);
    let n = r.requests().len();
    let s = spec(&r).resync(Resync::Report);
    let res = r.run(&s, &mut cur, &mut sink);
    assert_eq!(res.end, PullEnd::ResyncRequired);
    assert_eq!(r.requests().len(), n + 1, "one request, no automatic read");
    assert_eq!(sink.resets, 0, "the pull does not touch the module's data");
    assert_eq!(cur.load("users").unwrap().unwrap(), PullState::default());
    assert_eq!(str_of(r.runs().last().unwrap(), "status"), "partial");
    // The module's own full read follows: an empty state reads everything.
    let mut sink = Collect::default();
    let res = r.run(&s, &mut cur, &mut sink);
    assert!(matches!(
        res.end,
        PullEnd::Done {
            full: true,
            delta: true
        }
    ));
    assert_eq!(sink.ids.len(), 5);
}

#[test]
fn a_410_on_the_first_request_of_a_full_read_is_a_failure_and_not_a_resync() {
    let dir = Dir::new(3, 2);
    dir.at(1, answer("410 Gone", "", "{}"));
    let r = dir_rig(&dir);
    let mut sink = Collect::default();
    let res = r.run(&spec(&r), &mut MemoryCursors::default(), &mut sink);
    assert!(matches!(res.end, PullEnd::Failed { .. }));
    assert_eq!(sink.resets, 0);
    assert_eq!(r.requests().len(), 1);
}

// ---- a resync test that the build sets ------------------------------------------------------------

/// How a provider that has its own words says that a checkpoint is gone: a 400 and a sentence.
fn gone_in_words() -> String {
    answer(
        "400 Bad Request",
        "",
        r#"{"error":{"code":"invalidRequest","message":"The delta Token is expired, please Resync"}}"#,
    )
}

/// The rule of a provider that says it in words: a 410, or a 400 whose text names the token or a
/// resync, in any case. The build's own code, as a module would write it.
fn words_rule(status: u16, body: &[u8]) -> bool {
    status == 410 || {
        let text = String::from_utf8_lossy(body).to_ascii_lowercase();
        status == 400 && (text.contains("resync") || text.contains("token"))
    }
}

type Asked = Arc<Mutex<Vec<u16>>>;

/// A test of the build that says yes to `yes` and notes every status it was asked about.
fn noting(
    yes: impl Fn(u16) -> bool + Send + Sync + 'static,
) -> (Asked, impl Fn(u16, &[u8]) -> bool) {
    let seen: Asked = Arc::default();
    let log = seen.clone();
    (seen, move |status, _| {
        log.lock().unwrap().push(status);
        yes(status)
    })
}

#[test]
fn the_standard_test_is_the_rule_that_was_built_before_the_hook() {
    let code = |c: &str| json!({"error": {"code": c}}).to_string().into_bytes();
    for status in [400u16, 404, 409] {
        for c in ["resyncRequired", "SYNCSTATENOTFOUND", "syncStateInvalid"] {
            assert!(standard_says_resync(status, &code(c)), "{status} {c}");
        }
        assert!(
            !standard_says_resync(status, &code("badRequest")),
            "{status}"
        );
    }
    assert!(standard_says_resync(410, b""), "a 410 needs no body");
    assert!(standard_says_resync(410, b"not json at all"));
    // A word in a sentence is not enough for the standard test: the build's test says that.
    let words = br#"{"error":{"code":"invalidRequest","message":"token expired, resync"}}"#;
    assert!(!standard_says_resync(400, words));
    for status in [200u16, 304, 401, 403, 429, 500, 503] {
        assert!(
            !standard_says_resync(status, &code("resyncRequired")),
            "{status}"
        );
    }
    assert!(!standard_says_resync(400, b"not json"));
    // The test of a spec that sets none is that rule, and so is `ResyncTest::standard()`.
    let spec = PullSpec::odata("users", "http://127.0.0.1:1/users/delta");
    assert!(spec.resync_test.says(410, b""));
    assert!(spec.resync_test.says(409, &code("resyncRequired")));
    assert!(!spec.resync_test.says(400, &code("badRequest")));
    assert!(ResyncTest::default().says(410, b""));
    assert_eq!(format!("{:?}", spec.resync_test), "ResyncTest(..)");
    // A test of the build is never asked, and never believed, below 400.
    let all = ResyncTest::new(|_, _| true);
    assert!(all.says(400, b"") && all.says(503, b""));
    assert!(!all.says(200, b"") && !all.says(304, b"") && !all.says(399, b""));
}

#[test]
fn a_400_with_a_word_in_the_text_is_a_failure_until_the_build_says_it_is_a_resync() {
    // Without a test of the build's own the answer is a request that was wrong.
    let dir = Dir::new(5, 2);
    dir.gone_as(gone_in_words());
    let r = dir_rig(&dir);
    let (mut cur, mut sink) = full_then_expire(&dir, &r);
    let n = r.requests().len();
    let res = r.run(&spec(&r), &mut cur, &mut sink);
    assert!(matches!(res.end, PullEnd::Failed { .. }), "{:?}", res.end);
    assert_eq!(sink.resets, 0);
    assert_eq!(r.requests().len(), n + 1);

    // With it, the same answer clears the state and reads everything, as a 410 does.
    let dir = Dir::new(5, 2);
    dir.gone_as(gone_in_words());
    let r = dir_rig(&dir);
    let (mut cur, mut sink) = full_then_expire(&dir, &r);
    dir.add(2);
    let seen: Arc<Mutex<Vec<(u16, String)>>> = Arc::default();
    let log = seen.clone();
    let s = spec(&r).expect_delta().resync_when(move |status, body| {
        log.lock()
            .unwrap()
            .push((status, String::from_utf8_lossy(body).into_owned()));
        words_rule(status, body)
    });
    let res = r.run(&s, &mut cur, &mut sink);
    assert_eq!(
        res.end,
        PullEnd::Done {
            full: true,
            delta: true
        }
    );
    assert_eq!(sink.resets, 1, "the module is told once");
    assert_eq!(sink.ids, vec![1, 2, 3, 4, 5, 6, 7]);
    // The test was given the status and the whole body of the one answer that was an error.
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].0, 400);
    assert!(
        seen[0].1.contains("delta Token is expired"),
        "{}",
        seen[0].1
    );
    drop(seen);
    // The delta link of the full read was kept, and the next pull is incremental.
    let mut sink2 = Collect::default();
    let res = r.run(&spec(&r), &mut cur, &mut sink2);
    assert!(matches!(res.end, PullEnd::Done { full: false, .. }));
    assert_eq!(sink2.resets, 0);
}

#[test]
fn an_expired_token_answer_larger_than_the_page_limit_is_a_failure_and_the_test_is_not_asked() {
    // The body is never cut for the test: an answer over the limit fails the call as too large.
    let dir = Dir::new(5, 2);
    let pad = "x".repeat(4000);
    dir.gone_as(answer(
        "400 Bad Request",
        "",
        &format!(r#"{{"error":{{"message":"The delta Token is expired, please Resync {pad}"}}}}"#),
    ));
    let r = dir_rig(&dir);
    let (mut cur, mut sink) = full_then_expire(&dir, &r);
    let asked: Arc<Mutex<u32>> = Arc::default();
    let log = asked.clone();
    let mut s = spec(&r).expect_delta().resync_when(move |status, body| {
        *log.lock().unwrap() += 1;
        words_rule(status, body)
    });
    s.limits.max_page_bytes = 2048;
    let res = r.run(&s, &mut cur, &mut sink);
    assert!(matches!(res.end, PullEnd::Failed { .. }), "{:?}", res.end);
    assert_eq!(*asked.lock().unwrap(), 0, "the test was not asked");
    assert_eq!(sink.resets, 0);
}

#[test]
fn the_build_test_replaces_the_standard_one() {
    // A 410 is not a resync for a build that says it is not.
    let dir = Dir::new(5, 2);
    let r = dir_rig(&dir);
    let (mut cur, mut sink) = full_then_expire(&dir, &r);
    let s = spec(&r).resync_when(|_, _| false);
    let res = r.run(&s, &mut cur, &mut sink);
    assert!(matches!(res.end, PullEnd::Failed { .. }), "{:?}", res.end);
    assert_eq!(sink.resets, 0);
    // A build that wants both says so in its own code.
    let dir = Dir::new(5, 2);
    let r = dir_rig(&dir);
    let (mut cur, mut sink) = full_then_expire(&dir, &r);
    let s = spec(&r)
        .resync_when(|status, body| standard_says_resync(status, body) || words_rule(status, body));
    let res = r.run(&s, &mut cur, &mut sink);
    assert!(
        matches!(res.end, PullEnd::Done { full: true, .. }),
        "{:?}",
        res.end
    );
    assert_eq!(sink.resets, 1);
}

#[test]
fn the_build_test_is_asked_only_of_an_error_on_a_request_that_carried_a_token() {
    // A test that says yes to everything it is asked, on a full read of three pages: every
    // answer is a 200 and the first request carries no token, so it is never asked.
    let dir = Dir::new(6, 2);
    let r = dir_rig(&dir);
    let (seen, test) = noting(|_| true);
    let s = spec(&r).expect_delta().resync_when(test);
    let mut sink = Collect::default();
    let res = r.run(&s, &mut MemoryCursors::default(), &mut sink);
    assert!(
        matches!(res.end, PullEnd::Done { full: true, .. }),
        "{:?}",
        res.end
    );
    assert_eq!(sink.ids.len(), 6);
    assert_eq!(sink.resets, 0);
    assert!(seen.lock().unwrap().is_empty(), "a page is never tested");

    // An error on the first request of a full read is an ordinary failure, test or no test.
    let dir = Dir::new(6, 2);
    dir.at(
        1,
        answer("400 Bad Request", "", r#"{"error":{"code":"x"}}"#),
    );
    let r = dir_rig(&dir);
    let (seen, test) = noting(|_| true);
    let s = spec(&r).resync_when(test);
    let mut sink = Collect::default();
    let res = r.run(&s, &mut MemoryCursors::default(), &mut sink);
    assert!(matches!(res.end, PullEnd::Failed { .. }), "{:?}", res.end);
    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(sink.resets, 0);
    assert_eq!(r.requests().len(), 1);

    // An error on a request that carried a token is asked, with its status, and the build's
    // word is taken even for a status that the standard rule would not (a 503 here).
    let dir = Dir::new(6, 2);
    let r = dir_rig(&dir);
    let (mut cur, mut sink) = full_then_expire(&dir, &r);
    let n = r.requests().len();
    dir.at(n + 1, answer("503 Service Unavailable", "", "{}"));
    let (seen, test) = noting(|status| status == 503);
    let s = spec(&r).resync_when(test);
    let res = r.run(&s, &mut cur, &mut sink);
    assert!(
        matches!(res.end, PullEnd::Done { full: true, .. }),
        "{:?}",
        res.end
    );
    assert_eq!(*seen.lock().unwrap(), vec![503]);
    assert_eq!(sink.resets, 1);

    // The same 503 with a test that says no keeps its class: it will be tried again.
    let dir = Dir::new(6, 2);
    let r = dir_rig(&dir);
    let (mut cur, mut sink) = full_then_expire(&dir, &r);
    let n = r.requests().len();
    dir.at(n + 1, answer("503 Service Unavailable", "", "{}"));
    let s = spec(&r).resync_when(|_, _| false);
    let res = r.run(&s, &mut cur, &mut sink);
    assert!(matches!(res.end, PullEnd::Retry { .. }), "{:?}", res.end);
    assert_eq!(sink.resets, 0);
}

#[test]
fn a_token_that_expires_on_a_resume_link_is_read_by_the_build_test_too() {
    // A full read of four pages that stops after two (a page budget), then the provider says in
    // words that the link of the third page is gone.
    let dir = Dir::new(8, 2);
    let r = dir_rig(&dir);
    let mut cur = MemoryCursors::default();
    let mut sink = Collect::default();
    let limits = PageLimits {
        max_pages: 2,
        ..PageLimits::default()
    };
    let s = spec(&r).expect_delta().limits(limits);
    let res = r.run(&s, &mut cur, &mut sink);
    assert_eq!(
        res.end,
        PullEnd::More {
            why: MoreWhy::PageBudget
        }
    );
    assert!(cur.load("users").unwrap().unwrap().resume.is_some());
    dir.expire_everything();
    dir.gone_as(gone_in_words());
    let s = spec(&r)
        .expect_delta()
        .resync_when(words_rule)
        .resync(Resync::Report);
    let n = r.requests().len();
    let res = r.run(&s, &mut cur, &mut sink);
    assert_eq!(res.end, PullEnd::ResyncRequired);
    assert_eq!(r.requests().len(), n + 1);
    assert_eq!(sink.resets, 0, "under Report the module is told by the end");
    assert_eq!(cur.load("users").unwrap().unwrap(), PullState::default());
    // The module reads everything again with the same spec, and the new token works.
    let res = r.run(&s, &mut cur, &mut sink);
    assert!(
        matches!(
            res.end,
            PullEnd::Done {
                full: true,
                delta: true
            }
        ),
        "{:?}",
        res.end
    );
}

#[test]
fn a_build_test_that_says_yes_again_is_stopped_by_max_like_any_other() {
    // The provider says it in words on the third request (page 3 of the first read) and on the
    // sixth (page 3 of the second read), as the 410 test above does. With max 1 the call ends in
    // a retry with the state cleared and the module told twice; with max 2 it gets through.
    for (max, done, resets) in [(1u32, false, 2u32), (2, true, 2)] {
        let dir = Dir::new(8, 2);
        dir.at(3, gone_in_words());
        dir.at(6, gone_in_words());
        let r = dir_rig(&dir);
        let mut cur = MemoryCursors::default();
        let mut sink = Collect::default();
        let s = spec(&r)
            .resync_when(words_rule)
            .resync(Resync::Automatic { max });
        let res = r.run(&s, &mut cur, &mut sink);
        if done {
            assert!(
                matches!(res.end, PullEnd::Done { full: true, .. }),
                "{:?}",
                res.end
            );
            assert_eq!(sink.ids, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        } else {
            let PullEnd::Retry { error, .. } = &res.end else {
                panic!("{:?}", res.end);
            };
            assert_eq!(error.class(), RetryClass::Retriable);
            assert_eq!(cur.load("users").unwrap().unwrap(), PullState::default());
        }
        assert_eq!(sink.resets, resets, "max {max}");
    }
}

// ---- limits -------------------------------------------------------------------------------------------

#[test]
fn the_start_address_is_cut_to_the_page_size_limit_and_nothing_else_of_it_changes() {
    let l = PageLimits::default().capped();
    let mut s = PullSpec::odata(
        "users",
        "https://graph.example/v1.0/users/delta?$select=id&$top=5000&$filter=startswith(displayName,'a%20b')",
    );
    let u = first_url(&s, &l).unwrap();
    assert_eq!(
        u,
        "https://graph.example/v1.0/users/delta?$select=id&$filter=startswith(displayName,'a%20b')&$top=1000",
        "{u}"
    );
    // Within the limit it is left exactly as written.
    s.start = "https://graph.example/x?$top=50&a=b%20c".into();
    assert_eq!(first_url(&s, &l).unwrap(), s.start);
    // An unreadable value is cut.
    s.start = "https://graph.example/x?%24top=abc".into();
    assert_eq!(
        first_url(&s, &l).unwrap(),
        "https://graph.example/x?$top=1000"
    );
    // A limit of the spec is the lower.
    let small = PageLimits {
        page_size: Some(25),
        ..PageLimits::default()
    }
    .capped();
    s.start = "https://graph.example/x?$top=100".into();
    assert_eq!(
        first_url(&s, &small).unwrap(),
        "https://graph.example/x?$top=25"
    );
    // No `$top` in an OData start: none is added (the header carries the size).
    s.start = "https://graph.example/x?a=1".into();
    assert_eq!(first_url(&s, &small).unwrap(), s.start);
    // The ceilings.
    let big = PageLimits {
        page_size: Some(u32::MAX),
        max_items_per_page: u32::MAX,
        max_page_bytes: usize::MAX,
        max_pages: u32::MAX,
        max_total_pages: u32::MAX,
    }
    .capped();
    assert_eq!(big.page_size, Some(PAGE_SIZE_CEILING));
    assert_eq!(big.max_items_per_page, MAX_ITEMS_PER_PAGE_CEILING);
    assert_eq!(big.max_page_bytes, MAX_PAGE_BYTES_CEILING);
    assert_eq!(big.max_pages, MAX_PAGES_CEILING);
    assert_eq!(big.max_total_pages, MAX_TOTAL_PAGES_CEILING);
    let zero = PageLimits {
        page_size: Some(0),
        max_items_per_page: 0,
        max_page_bytes: 0,
        max_pages: 0,
        max_total_pages: 0,
    }
    .capped();
    assert!(zero.max_pages >= 1 && zero.page_size == Some(1));
}

#[test]
fn the_page_size_is_asked_in_a_header_on_every_request_and_the_server_obeys_it() {
    let dir = Dir::new(7, 100);
    let r = dir_rig(&dir);
    let mut s = PullSpec::odata("users", r.url("/users/delta?$top=5000"));
    s.limits.page_size = Some(3);
    let mut sink = Collect::default();
    let res = r.run(&s, &mut MemoryCursors::default(), &mut sink);
    assert!(matches!(res.end, PullEnd::Done { .. }));
    assert_eq!(
        sink.pages.iter().map(|p| p.2).collect::<Vec<_>>(),
        vec![3, 3, 1]
    );
    for q in r.requests() {
        assert_eq!(
            header_of(&q, "prefer").as_deref(),
            Some("odata.maxpagesize=3")
        );
    }
    assert!(r.request_lines()[0].contains("$top=3"));
}

#[test]
fn a_page_that_is_too_big_not_json_or_without_items_is_refused_and_never_echoed() {
    let many: Vec<Value> = (0..5).map(|i| json!({"id": i})).collect();
    type Reply = Box<dyn Fn(&str) -> String + Send + Sync>;
    let cases: Vec<(&str, Reply)> = vec![
        (
            "more items than allowed",
            Box::new(move |_| testserver::ok(&json!({"value": many}).to_string())),
        ),
        (
            "not JSON",
            Box::new(|_| testserver::ok(&format!("<html>{SECRET}</html>"))),
        ),
        ("no list", Box::new(|_| testserver::ok(r#"{"other": []}"#))),
        (
            "a link that is not text",
            Box::new(|_| testserver::ok(r#"{"value":[],"@odata.nextLink":5}"#)),
        ),
        (
            "both links",
            Box::new(|req| {
                let h = host_of(req);
                testserver::ok(
                    &json!({"value": [], "@odata.nextLink": format!("http://{h}/a"), "@odata.deltaLink": format!("http://{h}/b")})
                        .to_string(),
                )
            }),
        ),
        (
            "a page larger than the byte limit",
            Box::new(|_| {
                testserver::ok(&json!({"value": [{"pad": "x".repeat(3000)}]}).to_string())
            }),
        ),
    ];
    for (what, reply) in cases {
        let r = rig_with(provider(), reply);
        let mut s = spec(&r);
        s.limits.max_items_per_page = 3;
        s.limits.max_page_bytes = 2048;
        let mut sink = Collect::default();
        let mut cur = MemoryCursors::default();
        let res = r.run(&s, &mut cur, &mut sink);
        let PullEnd::Failed { error } = &res.end else {
            panic!("{what}: {:?}", res.end);
        };
        assert!(!error.reason().contains(SECRET), "{what}");
        assert!(!error.reason().contains("<html>"), "{what}");
        assert!(sink.pages.is_empty(), "{what}: the module saw nothing");
        assert!(cur.texts.is_empty(), "{what}");
    }
}

#[test]
fn a_last_page_without_a_delta_link_is_a_failure_when_one_is_expected() {
    let r = rig_with(provider(), |_| testserver::ok(r#"{"value":[{"id":1}]}"#));
    let mut cur = MemoryCursors::default();
    let mut sink = Collect::default();
    let res = r.run(&spec(&r).expect_delta(), &mut cur, &mut sink);
    assert!(matches!(res.end, PullEnd::Failed { .. }));
    assert!(sink.pages.is_empty());
    // Not expected: a plain paged read ends and keeps no token.
    let res = r.run(&spec(&r), &mut cur, &mut sink);
    assert_eq!(
        res.end,
        PullEnd::Done {
            full: true,
            delta: false
        }
    );
    assert_eq!(cur.load("users").unwrap().unwrap(), PullState::default());
}

#[test]
fn a_malformed_spec_makes_no_request() {
    let r = rig_with(provider(), |_| testserver::ok(r#"{"value":[]}"#));
    for key in ["", "Users", "a b", &"k".repeat(65)] {
        let res = r.run(
            &PullSpec::odata(key, r.url("/x")),
            &mut MemoryCursors::default(),
            &mut Collect::default(),
        );
        assert!(matches!(res.end, PullEnd::Failed { .. }), "{key:?}");
        r.heal();
    }
    let ok = cursor_paging();
    for c in [
        CursorPaging {
            items: "data".into(),
            ..ok.clone()
        },
        CursorPaging {
            next: "".into(),
            ..ok.clone()
        },
        CursorPaging {
            param: "".into(),
            ..ok.clone()
        },
        CursorPaging {
            watermark: Some(Watermark {
                pointer: "meta".into(),
                param: "since".into(),
            }),
            ..ok.clone()
        },
    ] {
        let res = r.run(
            &PullSpec::cursor("users", r.url("/x"), c),
            &mut MemoryCursors::default(),
            &mut Collect::default(),
        );
        assert!(matches!(res.end, PullEnd::Failed { .. }));
        r.heal();
    }
    let res = r.run(
        &PullSpec::odata("users", "not an address"),
        &mut MemoryCursors::default(),
        &mut Collect::default(),
    );
    assert!(matches!(res.end, PullEnd::Failed { .. }));
    assert_eq!(r.requests().len(), 0);
}

// ---- the session ------------------------------------------------------------------------------------------

#[test]
fn a_session_that_reaches_its_own_limit_ends_the_call_with_more_and_a_new_session_goes_on() {
    let mut p = provider();
    p.sessions = vec![
        SessionPurpose::inbound(
            "directory.pull",
            "Read the directory of the operator",
            &[C::PublicDirectory],
            true,
        )
        .with_limits(crate::session::SessionLimits {
            max_calls: 2,
            ..Default::default()
        }),
    ];
    let dir = Dir::new(10, 2);
    let d = dir.clone();
    let r = rig_with(p, move |req| d.reply(req));
    let mut cur = MemoryCursors::default();
    let mut sink = Collect::default();
    let res = r.run(&spec(&r), &mut cur, &mut sink);
    assert_eq!(
        res.end,
        PullEnd::More {
            why: MoreWhy::SessionLimit
        }
    );
    assert_eq!(sink.ids, vec![1, 2, 3, 4]);
    let res = r.run(&spec(&r), &mut cur, &mut sink);
    assert_eq!(
        res.end,
        PullEnd::More {
            why: MoreWhy::SessionLimit
        }
    );
    let res = r.run(&spec(&r), &mut cur, &mut sink);
    assert!(matches!(res.end, PullEnd::Done { .. }));
    assert_eq!(sink.ids, (1..=10).collect::<Vec<u64>>());
}

#[test]
fn a_gate_that_closes_between_pages_blocks_the_pull_and_the_checkpoint_holds() {
    let dir = Dir::new(8, 2);
    let r = dir_rig(&dir);
    let b = r.b.clone();
    let mut sink = Collect {
        after: Some(Box::new(move |i| {
            if i == 0 {
                b.update(
                    CONSENT,
                    "k1",
                    json!({"state": "withdrawn"}).as_object().unwrap(),
                )
                .unwrap();
            }
        })),
        ..Default::default()
    };
    let mut cur = MemoryCursors::default();
    let mut s = r.open();
    s.recheck_every(Duration::ZERO);
    let res = s.pull(&spec(&r), &mut cur, &mut sink);
    assert!(matches!(res.end, PullEnd::Blocked { .. }), "{:?}", res.end);
    assert!(error_of(&res.end).is_blocked());
    // A session whose gate closed says so again; it is not mistaken for one that is full.
    let again = s.pull(&spec(&r), &mut cur, &mut sink);
    assert!(
        matches!(again.end, PullEnd::Blocked { .. }),
        "{:?}",
        again.end
    );
    s.finish_pull(&res);
    assert_eq!(sink.ids, vec![1, 2]);
    assert_eq!(r.requests().len(), 1, "no request after the gate closed");
    assert_eq!(cur.load("users").unwrap().unwrap().resume.unwrap().pages, 1);
    // A blocked run is `retrying`: it does not count towards the five failures of a connection.
    assert_eq!(str_of(r.runs().last().unwrap(), "status"), "retrying");
}

#[test]
fn the_end_of_a_pull_is_the_end_of_the_run() {
    let dir = Dir::new(4, 2);
    dir.at(
        2,
        answer("429 Too Many Requests", "retry-after: 1\r\n", "{}"),
    );
    let r = dir_rig(&dir);
    let mut cur = MemoryCursors::default();
    r.run(&spec(&r), &mut cur, &mut Collect::default()); // retry
    r.run(&spec(&r), &mut cur, &mut Collect::default()); // done
    let mut sink = Collect {
        fail_page: Some((0, SinkError::Fail("the module cannot take it".into()))),
        ..Default::default()
    };
    r.run(&spec(&r), &mut cur, &mut sink); // failed
    let status: Vec<String> = r
        .runs()
        .iter()
        .map(|x| str_of(x, "status").to_string())
        .collect();
    assert_eq!(status, vec!["retrying", "succeeded", "failed"]);
    // The first run took page 1 (two items) before the 429: those items count, for the volume cap.
    assert_eq!(r.runs()[0]["records"], 2);
    assert_eq!(
        r.runs()[2]["records"],
        0,
        "a failure on the first page took nothing"
    );
}

#[test]
fn a_sink_error_is_an_end_in_its_own_class() {
    let dir = Dir::new(4, 2);
    let r = dir_rig(&dir);
    let mut sink = Collect {
        fail_page: Some((1, SinkError::Retry("a lock timed out".into()))),
        ..Default::default()
    };
    let res = r.run(&spec(&r), &mut MemoryCursors::default(), &mut sink);
    assert!(
        matches!(&res.end, PullEnd::Retry { after: None, error } if error.reason() == "a lock timed out")
    );
    let mut sink = Collect {
        fail_page: Some((0, SinkError::Fail("a row is wrong".into()))),
        ..Default::default()
    };
    let res = r.run(&spec(&r), &mut MemoryCursors::default(), &mut sink);
    assert!(
        matches!(&res.end, PullEnd::Failed { error } if error.class() == RetryClass::Permanent)
    );
}

// ---- state -----------------------------------------------------------------------------------------------------

#[test]
fn the_state_text_round_trips_and_anything_else_is_refused_without_an_echo() {
    let s = PullState {
        delta: Some("https://graph.example/d?$deltatoken=abc".into()),
        resume: Some(Resume {
            next: "https://graph.example/n?$skiptoken=1".into(),
            full: false,
            pages: 3,
            items: 600,
        }),
    };
    assert_eq!(PullState::from_json(&s.to_json()).unwrap(), s);
    assert_eq!(
        PullState::from_json(&PullState::default().to_json()).unwrap(),
        PullState::default()
    );
    for bad in [
        "",
        "null",
        "[]",
        r#"{"v":2,"delta":null,"resume":null}"#,
        r#"{"v":1,"delta":5,"resume":null}"#,
        r#"{"v":1,"delta":null,"resume":{"next":"x","full":"yes","pages":1,"items":1}}"#,
        r#"{"v":1,"delta":null,"resume":{"next":"x","full":true,"pages":-1,"items":1}}"#,
        r#"{"v":1,"delta":null,"resume":{"next":"x","full":true,"pages":4294967296,"items":1}}"#,
    ] {
        let e = PullState::from_json(bad).unwrap_err();
        assert!(!e.contains('{'), "{e}");
    }
    let long = format!(
        r#"{{"v":1,"delta":"{}","resume":null}}"#,
        "x".repeat(MAX_LINK_LEN + 1)
    );
    assert!(PullState::from_json(&long).is_err());
}

#[test]
fn a_stored_link_for_another_origin_is_not_followed_the_pull_reads_everything_again() {
    let other = testserver::serve(|_| testserver::ok(r#"{"value":[{"id":99}]}"#));
    let dir = Dir::new(3, 2);
    let r = dir_rig(&dir);
    for (what, state) in [
        (
            "a resume link",
            PullState {
                delta: None,
                resume: Some(Resume {
                    next: format!("http://127.0.0.1:{}/users/delta?$skiptoken=1.2", other.port),
                    full: true,
                    pages: 1,
                    items: 2,
                }),
            },
        ),
        (
            "a delta link",
            PullState {
                delta: Some(format!("http://127.0.0.1:{}/d", other.port)),
                resume: None,
            },
        ),
    ] {
        let mut cur = MemoryCursors::default();
        cur.save("users", &state).unwrap();
        let mut sink = Collect::default();
        let res = r.run(&spec(&r), &mut cur, &mut sink);
        assert!(
            matches!(res.end, PullEnd::Done { full: true, .. }),
            "{what}: {:?}",
            res.end
        );
        assert_eq!(sink.resets, 1, "{what}");
        assert_eq!(sink.ids, vec![1, 2, 3], "{what}");
    }
    assert!(
        other.requests.lock().unwrap().is_empty(),
        "the credential did not go to the host a stored link named"
    );
}

#[test]
fn two_pulls_keep_their_own_state() {
    let dir = Dir::new(4, 2);
    let r = dir_rig(&dir);
    let mut cur = MemoryCursors::default();
    let a = PullSpec::odata("users", r.url("/users/delta"));
    let b = PullSpec::odata("groups", r.url("/users/delta"));
    let mut sa = Collect::default();
    let mut sb = Collect::default();
    r.run(&a, &mut cur, &mut sa);
    assert!(cur.texts.contains_key("users") && !cur.texts.contains_key("groups"));
    let res = r.run(&b, &mut cur, &mut sb);
    assert!(
        matches!(res.end, PullEnd::Done { full: true, .. }),
        "the other pull starts full"
    );
    assert_eq!(sb.ids.len(), 4);
}

// ---- cursor paging --------------------------------------------------------------------------------------------------

fn cursor_paging() -> CursorPaging {
    CursorPaging {
        items: "/data".into(),
        next: "/meta/next".into(),
        param: "cursor".into(),
        size_param: Some("limit".into()),
        watermark: Some(Watermark {
            pointer: "/meta/as_of".into(),
            param: "since".into(),
        }),
    }
}

/// A provider with a plain cursor: `limit`, `cursor`, `since`. Items have ids 1..=n and the
/// service stamps its last page with `as_of`.
fn cursor_reply(items: Arc<Mutex<u64>>) -> impl Fn(&str) -> String {
    move |req| {
        let t = target_of(req);
        let n = *items.lock().unwrap();
        let since: u64 = query_of(&t, "since")
            .and_then(|s| s.strip_prefix('W').and_then(|v| v.parse().ok()))
            .unwrap_or(0);
        let from: u64 = query_of(&t, "cursor")
            .and_then(|c| c.strip_prefix('c').and_then(|v| v.parse().ok()))
            .unwrap_or(since);
        let to = (from + 2).min(n);
        let data: Vec<Value> = (from + 1..=to).map(|i| json!({"id": i})).collect();
        let body = if to < n {
            json!({"data": data, "meta": {"next": format!("c{to}")}})
        } else {
            json!({"data": data, "meta": {"next": null, "as_of": format!("W{n}")}})
        };
        testserver::ok(&body.to_string())
    }
}

#[test]
fn cursor_paging_reads_every_page_and_the_next_pull_starts_from_the_watermark() {
    let n = Arc::new(Mutex::new(5u64));
    let r = rig_with(provider(), cursor_reply(n.clone()));
    let s = PullSpec::cursor(
        "items",
        r.url("/items?kind=a%20b&limit=500"),
        cursor_paging(),
    );
    let mut cur = MemoryCursors::default();
    let mut sink = Collect::default();
    let res = r.run(&s, &mut cur, &mut sink);
    assert_eq!(
        res.end,
        PullEnd::Done {
            full: true,
            delta: true
        }
    );
    assert_eq!(sink.ids, vec![1, 2, 3, 4, 5]);
    let lines = r.request_lines();
    assert!(lines[0].contains("limit=500"), "{lines:?}");
    assert!(lines[1].contains("cursor=c2") && lines[1].contains("kind=a%20b"));
    assert_eq!(
        cur.load("items").unwrap().unwrap().delta.as_deref(),
        Some("W5")
    );

    // The next pull asks for what is after the watermark, and its own pages keep that parameter.
    *n.lock().unwrap() = 8;
    let mut sink2 = Collect::default();
    let res = r.run(&s, &mut cur, &mut sink2);
    assert_eq!(
        res.end,
        PullEnd::Done {
            full: false,
            delta: true
        }
    );
    assert_eq!(sink2.ids, vec![6, 7, 8]);
    let lines = r.request_lines();
    let after = &lines[lines.len() - 2..];
    assert!(after[0].contains("since=W5"), "{after:?}");
    assert!(
        after[1].contains("since=W5") && after[1].contains("cursor=c7"),
        "{after:?}"
    );
}

#[test]
fn a_cursor_that_repeats_a_hostile_cursor_or_an_oversize_one_is_refused() {
    // Always the same cursor: a loop.
    let r = rig_with(provider(), |_| {
        testserver::ok(r#"{"data":[{"id":1}],"meta":{"next":"same"}}"#)
    });
    let s = PullSpec::cursor("items", r.url("/items"), cursor_paging());
    let mut sink = Collect::default();
    let res = r.run(&s, &mut MemoryCursors::default(), &mut sink);
    assert!(matches!(res.end, PullEnd::Failed { .. }));
    assert_eq!(
        sink.ids,
        vec![1],
        "the first page is taken, the page that repeats a cursor is not"
    );
    // A cursor with a line break, one that is far too long.
    for bad in ["a\r\nb".to_string(), "x".repeat(MAX_LINK_LEN + 1)] {
        let body = json!({"data": [{"id": 1}], "meta": {"next": bad}}).to_string();
        let r = rig_with(provider(), move |_| testserver::ok(&body));
        let s = PullSpec::cursor("items", r.url("/items"), cursor_paging());
        let mut sink = Collect::default();
        let res = r.run(&s, &mut MemoryCursors::default(), &mut sink);
        assert!(matches!(res.end, PullEnd::Failed { .. }));
        assert!(sink.pages.is_empty());
    }
    // A cursor is put on the address as one query value, whatever it holds.
    let r = rig_with(provider(), |req| {
        if target_of(req).contains("cursor=") {
            testserver::ok(r#"{"data":[{"id":2}],"meta":{"next":null}}"#)
        } else {
            testserver::ok(r#"{"data":[{"id":1}],"meta":{"next":"a&evil=1#x y"}}"#)
        }
    });
    let s = PullSpec::cursor("items", r.url("/items"), cursor_paging());
    let res = r.run(&s, &mut MemoryCursors::default(), &mut Collect::default());
    assert!(matches!(res.end, PullEnd::Done { .. }));
    let t = r.request_lines()[1].clone();
    assert!(t.contains("cursor=a%26evil%3D1%23x+y"), "{t}");
    assert!(!t.contains("evil=1&") && !t.contains("&evil"), "{t}");
}

#[test]
fn a_cursor_provider_with_a_number_as_its_cursor_works() {
    let r = rig_with(provider(), |req| {
        if target_of(req).contains("cursor=7") {
            testserver::ok(r#"{"data":[{"id":2}],"meta":{"next":null}}"#)
        } else {
            testserver::ok(r#"{"data":[{"id":1}],"meta":{"next":7}}"#)
        }
    });
    let s = PullSpec::cursor("items", r.url("/items"), cursor_paging());
    let mut sink = Collect::default();
    let res = r.run(&s, &mut MemoryCursors::default(), &mut sink);
    assert_eq!(
        res.end,
        PullEnd::Done {
            full: true,
            delta: false
        }
    );
    assert_eq!(sink.ids, vec![1, 2]);
}

#[test]
fn same_origin_is_scheme_host_and_port_and_no_credentials() {
    for (a, b, want) in [
        (
            "https://graph.example/a",
            "https://graph.example/b?x=1",
            true,
        ),
        (
            "https://GRAPH.example/a",
            "https://graph.example:443/b",
            true,
        ),
        ("https://graph.example/a", "http://graph.example/b", false),
        (
            "https://graph.example/a",
            "https://graph.example.evil.test/b",
            false,
        ),
        (
            "https://graph.example/a",
            "https://graph.example:8443/b",
            false,
        ),
        (
            "https://graph.example/a",
            "https://u:p@graph.example/b",
            false,
        ),
        (
            "https://graph.example/a",
            "https://u@graph.example/b",
            false,
        ),
        ("https://graph.example/a", "//graph.example/b", false),
        ("https://graph.example/a", "", false),
        ("not a url", "https://graph.example/b", false),
    ] {
        assert_eq!(same_origin(a, b), want, "{a} -> {b}");
    }
}
