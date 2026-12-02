//! The stream of a search (D78 Decision 12): every matching row in one response, past the 5,000
//! of a page, with the row rules of every page.

use super::*;
use axum::body::Body;
use axum::http::Request as HttpRequest;
use obop_commands::{ADMIN_GROUP, Store};
use obop_registry::{Access, FieldDef, FieldKind, ModelDef, Module, intern};
use obop_storage::Op;
use obop_types::DataClass;
use tower::ServiceExt;

const TOKEN: &str = "root-token";
const ANN: &str = "ann-token";
const GROUP: &str = "st.user";

struct Tokens;

impl Authenticator for Tokens {
    fn resolve(&self, token: &str) -> Option<Principal> {
        match token {
            TOKEN => Some(Principal::user("root", &[GROUP, ADMIN_GROUP])),
            ANN => Some(Principal::user("ann", &[GROUP])),
            _ => None,
        }
    }
    fn login(&self, _: &str, _: &str) -> Result<String, String> {
        Err("no login in this test".into())
    }
    fn issue_agent_token(&self, _: &Principal, _: &[String], _: &str) -> Result<String, String> {
        Err("no agent tokens in this test".into())
    }
}

fn app(rows: usize) -> Router {
    app_and_dispatcher(rows).0
}

fn state(d: Arc<Dispatcher>) -> Router {
    router(
        HttpState::with_mcp(d, Arc::new(Tokens), crate::mcp::McpConfig::default()),
        None,
    )
}

/// A model that keeps `updated_at` (D75), with five records changed on known days, and its store.
fn tracked_app() -> (Router, Arc<Dispatcher>, Store) {
    let model = ModelDef {
        name: intern("st_log"),
        description: "d",
        read_group: GROUP,
        write_group: GROUP,
        access: None,
        fields: vec![FieldDef::new("title", "d", DataClass::None, false, GROUP)],
        commands: vec![],
        ext: Default::default(),
    }
    .with_system_fields();
    let module = Module {
        id: "stl".into(),
        name: "Tracked stream".into(),
        models: vec![model],
        ..Module::default()
    };
    let store = Store::open("memory:").unwrap();
    let d = Arc::new(Dispatcher::new());
    d.register_crud(&module, &store);
    d.query_pushdown().set_sync_overlap_ms(1_000);
    let ops: Vec<Op> = [("c", "3"), ("a", "1"), ("b", "2"), ("d", "2"), ("e", "4")]
        .iter()
        .map(|(id, day)| Op::Insert {
            model: "st_log".into(),
            id: (*id).into(),
            fields: [
                ("title".to_string(), J::from(*id)),
                (
                    "updated_at".to_string(),
                    J::from(format!("2026-03-0{day}T10:00:00.000000Z")),
                ),
            ]
            .into_iter()
            .collect(),
        })
        .collect();
    store.backend().apply(&ops).unwrap();
    (state(d.clone()), d, store)
}

fn app_and_dispatcher(rows: usize) -> (Router, Arc<Dispatcher>) {
    let model = ModelDef {
        name: intern("st_item"),
        description: "d",
        read_group: GROUP,
        write_group: GROUP,
        access: Some(Access {
            own: Some("owner"),
            ..Access::default()
        }),
        fields: vec![
            FieldDef::new("title", "d", DataClass::None, false, GROUP),
            FieldDef::new("owner", "d", DataClass::None, false, GROUP),
            FieldDef::new("n", "d", DataClass::None, false, GROUP).kind(FieldKind::Number),
        ],
        commands: vec![],
        ext: Default::default(),
    };
    let module = Module {
        id: "st".into(),
        name: "Stream".into(),
        models: vec![model],
        ..Module::default()
    };
    let store = Store::open("memory:").unwrap();
    let d = Arc::new(Dispatcher::new());
    d.register_crud(&module, &store);
    let ops: Vec<Op> = (0..rows)
        .map(|i| Op::Insert {
            model: "st_item".into(),
            id: format!("r{:06}", (i * 7919) % rows),
            fields: [
                ("title".to_string(), J::from(format!("t{i}"))),
                // Every third row is ann's; the rest are nobody's she can see.
                (
                    "owner".to_string(),
                    J::from(if i % 3 == 0 { "ann" } else { "bob" }),
                ),
                ("n".to_string(), J::from((i % 10) as i64)),
            ]
            .into_iter()
            .collect(),
        })
        .collect();
    for chunk in ops.chunks(1000) {
        store.backend().apply(chunk).unwrap();
    }
    (state(d.clone()), d)
}

fn request(model: &str, token: &str, accept: &str, body: &J) -> HttpRequest<Body> {
    HttpRequest::builder()
        .method("POST")
        .uri(format!("/api/{model}/search"))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("accept", accept)
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn post(r: &Router, token: &str, accept: &str, body: J) -> (StatusCode, HeaderMap, Vec<u8>) {
    post_to(r, "st_item", token, accept, body).await
}

async fn post_to(
    r: &Router,
    model: &str,
    token: &str,
    accept: &str,
    body: J,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let req = request(model, token, accept, &body);
    let resp = r.clone().oneshot(req).await.unwrap();
    let (parts, body) = resp.into_parts();
    let bytes = axum::body::to_bytes(body, 64 << 20).await.unwrap();
    (parts.status, parts.headers, bytes.to_vec())
}

fn lines(bytes: &[u8]) -> Vec<J> {
    String::from_utf8(bytes.to_vec())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[tokio::test]
async fn a_stream_reads_more_than_5000_rows_in_one_request() {
    let r = app(6_200);
    // Without the header the call is as it was: one page, at most 5,000 rows.
    let (s, _, b) = post(
        &r,
        TOKEN,
        "application/json",
        json!({"limit": 5000, "order": [{"field": "id"}]}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let v: J = serde_json::from_slice(&b).unwrap();
    assert_eq!(v["value"]["rows"].as_array().unwrap().len(), 5000);
    assert!(v["value"]["next"].is_string());

    let (s, h, b) = post(
        &r,
        TOKEN,
        "application/x-ndjson",
        json!({"limit": 1000, "filter": [{"field": "n", "op": "gte", "value": 0}]}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h.get("content-type").unwrap(), "application/x-ndjson");
    let all = lines(&b);
    let (rows, end) = all.split_at(all.len() - 1);
    assert_eq!(rows.len(), 6_200);
    assert_eq!(end[0]["_stream_end"], 6_200);
    // Every row once, in id order: the stream reads by cursor and ends at the id.
    let ids: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(ids, sorted);
    assert!(rows[0]["title"].is_string());
}

#[tokio::test]
async fn every_page_of_a_stream_keeps_the_row_rules_of_the_caller() {
    let r = app(3_000);
    let (s, _, b) = post(&r, ANN, "application/x-ndjson", json!({"limit": 100})).await;
    assert_eq!(s, StatusCode::OK);
    let all = lines(&b);
    let (rows, end) = all.split_at(all.len() - 1);
    assert_eq!(rows.len(), 1_000, "ann owns every third row of 3,000");
    assert!(rows.iter().all(|r| r["owner"] == "ann"));
    assert_eq!(end[0]["_stream_end"], 1_000);
}

#[tokio::test]
async fn a_call_that_fails_before_its_first_row_is_an_ordinary_error() {
    let r = app(10);
    let (s, h, b) = post(
        &r,
        TOKEN,
        "application/x-ndjson",
        json!({"filter": [{"field": "nope", "op": "eq", "value": 1}]}),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(h.get("content-type").unwrap(), "application/json");
    assert!(String::from_utf8_lossy(&b).contains("unknown field"));
    let (s, _, _) = post(&r, "no-token", "application/x-ndjson", json!({})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // An aggregate is not rows: it is answered as the ordinary call.
    let (s, h, b) = post(
        &r,
        TOKEN,
        "application/x-ndjson",
        json!({"aggregate": {"measures": [{"op": "count"}]}}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h.get("content-type").unwrap(), "application/json");
    let v: J = serde_json::from_slice(&b).unwrap();
    assert_eq!(v["value"]["total"], 10);
}

/// 2026-03-10T10:00:00Z, in seconds.
const NOON: i64 = 1_773_136_800;

#[tokio::test]
async fn an_incremental_stream_ends_with_the_watermark_of_its_last_page() {
    let (r, d, store) = tracked_app();
    // The engine clock is pinned far from the store's: `next_since` must not follow it (D78
    // Decision 9 reads the store's clock, `Backend::clock_micros`).
    d.set_clock(Arc::new(|| NOON));
    let since = "2026-03-02T00:00:00.000000Z";
    let micros = |t: &str| obop_storage::sysfields::parse_micros(t).expect("an instant");
    let before = store.backend().clock_micros().unwrap();
    // Paged by hand: the last page carries `next_since`, the store's clock at the first page
    // minus the overlap (1 s here).
    let page = |after: Option<&str>| {
        let mut b = json!({"updated_since": since, "limit": 2});
        if let Some(a) = after {
            b["after"] = json!(a);
        }
        b
    };
    let (s, _, b) = post_to(&r, "st_log", TOKEN, "application/json", page(None)).await;
    assert_eq!(s, StatusCode::OK);
    let first: J = serde_json::from_slice(&b).unwrap();
    // The memory store's clock is strictly monotonic, so its tick at the first page lies
    // between `before` and `mid`.
    let mid = store.backend().clock_micros().unwrap();
    let cursor = first["value"]["next"]
        .as_str()
        .expect("two more")
        .to_string();
    let (_, _, b) = post_to(&r, "st_log", TOKEN, "application/json", page(Some(&cursor))).await;
    let last: J = serde_json::from_slice(&b).unwrap();
    let by_hand = last["value"]["next_since"]
        .as_str()
        .expect("a last page says it");
    let by_hand = by_hand.to_string();
    assert_ne!(
        by_hand, "2026-03-10T09:59:59.000000Z",
        "the engine's clock minus 1 s is not the watermark"
    );
    assert_eq!(
        obop_storage::sysfields::fmt_micros(micros(&by_hand)),
        by_hand,
        "the watermark is written as a stamp is"
    );
    assert!(
        before - 1_000_000 < micros(&by_hand) && micros(&by_hand) < mid - 1_000_000,
        "{before} - 1 s < {by_hand} < {mid} - 1 s: the store's clock at the first page minus 1 s"
    );

    // Streamed: the same rows in the same fixed order, and the same watermark in the last line.
    let (s, _, b) = post_to(
        &r,
        "st_log",
        TOKEN,
        "application/x-ndjson",
        json!({"updated_since": since, "limit": 2}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let all = lines(&b);
    let (rows, end) = all.split_at(all.len() - 1);
    let ids: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["b", "d", "c", "e"], "a is older than the instant");
    assert_eq!(end[0]["_stream_end"], 4);
    // The stream is an iteration of its own: its watermark is the store's clock at its first
    // page minus the overlap, after the one paged by hand and before the clock read now.
    let streamed = end[0]["next_since"]
        .as_str()
        .expect("a watermark")
        .to_string();
    let after = store.backend().clock_micros().unwrap();
    assert_eq!(
        obop_storage::sysfields::fmt_micros(micros(&streamed)),
        streamed,
        "the stream writes its watermark as the paged read does"
    );
    assert!(
        micros(&by_hand) < micros(&streamed) && micros(&streamed) < after - 1_000_000,
        "{by_hand} < {streamed} < {after} - 1 s"
    );
    // A read that is not incremental has no watermark.
    let (_, _, b) = post_to(&r, "st_log", TOKEN, "application/x-ndjson", json!({})).await;
    let all = lines(&b);
    assert_eq!(all.last().unwrap()["_stream_end"], 5);
    assert!(all.last().unwrap().get("next_since").is_none());
}

/// The next chunk of a response body, frame by frame.
async fn frame(body: &mut Body) -> Option<Vec<u8>> {
    use http_body_util::BodyExt;
    loop {
        let f = body.frame().await?.unwrap();
        if let Ok(d) = f.into_data() {
            return Some(d.to_vec());
        }
    }
}

#[tokio::test]
async fn a_page_that_fails_ends_the_stream_with_a_cursor_that_goes_on() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    let (r, d) = app_and_dispatcher(200);
    // The clock is moved by the reads of the server, not by the test, so the page that fails
    // does not depend on how fast the runner is. A page reads the clock to open the cursor it
    // continues from and to seal the next one. The first reads say noon. From read
    // `STEADY + 1` on, every read is a day and an hour after the one before: whichever read that
    // is, the next cursor to open was sealed at least a day and an hour earlier and is past its
    // time. So the stream fails a page or two after the change, far from its end.
    const STEADY: usize = 6;
    let reads = Arc::new(AtomicUsize::new(0));
    let moving = Arc::new(AtomicBool::new(true));
    let (counter, on) = (reads.clone(), moving.clone());
    d.set_clock(Arc::new(move || {
        let n = counter.fetch_add(1, SeqCst) + 1;
        if !on.load(SeqCst) || n <= STEADY {
            return NOON;
        }
        NOON + 25 * 3600 * (n - STEADY) as i64
    }));
    let ask = json!({"limit": 10});
    let req = request("st_item", TOKEN, "application/x-ndjson", &ask);
    let resp = r.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let mut body = resp.into_body();
    let mut got = Vec::new();
    while let Some(more) = frame(&mut body).await {
        got.extend(more);
    }
    let all = lines(&got);
    let (rows, end) = all.split_at(all.len() - 1);
    assert!(
        !rows.is_empty() && rows.len() < 200,
        "{} rows before the failure",
        rows.len()
    );
    assert!(
        end[0].get("_stream_end").is_none(),
        "a failed stream does not say it ended well: {}",
        end[0]
    );
    assert_eq!(end[0]["_stream_error"]["code"], "cursor_expired");
    assert_eq!(end[0]["_stream_error"]["status"], 410);
    let resume = end[0]["resume"].as_str().expect("a cursor to go on from");

    // The cursor goes on where the stream stopped: a search with the same filter and order and
    // `after` = the cursor reads the rest, each row once. The clock says noon again, no later
    // than the time the cursor was sealed at.
    moving.store(false, SeqCst);
    let (s, _, b) = post(
        &r,
        TOKEN,
        "application/x-ndjson",
        json!({"limit": 10, "after": resume}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let rest = lines(&b);
    let (more, done) = rest.split_at(rest.len() - 1);
    assert_eq!(done[0]["_stream_end"], more.len());
    let ids: Vec<&str> = rows
        .iter()
        .chain(more)
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 200, "every row, none twice");
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(ids, sorted, "in id order");
}

/// An app whose clock counts how often it is read: every page of a search reads it (to seal the
/// cursor), so the count says how many pages were read.
fn counted_app(rows: usize) -> (Router, Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let (r, d) = app_and_dispatcher(rows);
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = reads.clone();
    d.set_clock(Arc::new(move || {
        counter.fetch_add(1, SeqCst);
        NOON
    }));
    (r, reads)
}

#[tokio::test]
async fn a_client_that_goes_away_ends_the_reading() {
    use std::sync::atomic::Ordering::SeqCst;
    let ask = json!({"limit": 5});
    // A client that reads it all: 80 pages.
    let (r, reads) = counted_app(400);
    let (s, _, _) = post(&r, TOKEN, "application/x-ndjson", ask.clone()).await;
    assert_eq!(s, StatusCode::OK);
    let whole = reads.load(SeqCst);
    // A client that reads one page and goes: the server stops a few pages ahead, not at the end.
    let (r, reads) = counted_app(400);
    let req = request("st_item", TOKEN, "application/x-ndjson", &ask);
    let resp = r.clone().oneshot(req).await.unwrap();
    let mut body = resp.into_body();
    assert!(frame(&mut body).await.is_some());
    drop(body);
    let mut last = usize::MAX;
    let mut steady = 0;
    let until = std::time::Instant::now() + obop_storage::testing::time_budget(10);
    while steady < 3 {
        assert!(
            std::time::Instant::now() < until,
            "the reading did not stop after the client went"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let now = reads.load(SeqCst);
        steady = if now == last { steady + 1 } else { 0 };
        last = now;
    }
    assert!(
        last * 2 < whole,
        "{last} reads after the client went, {whole} for the whole stream"
    );
}
