//! Streaming a `search` (D78 Decision 12): `POST /api/{model}/search` with
//! `Accept: application/x-ndjson` answers every matching row in one response, one JSON object per
//! line, with no 5,000 cap.
//!
//! The server reads the pages itself, by cursor, and each page is a full call of the command: the
//! row rules, the masking of the caller's token and the checks run on every page exactly as they
//! do for a client that follows `next`. A page holds `limit` rows (1 to 5,000, default 1,000) and
//! is written as soon as it is read, so the server holds one page, not the result.
//!
//! The lines are the rows, as `search` answers them, and one last line that says how the stream
//! ended: `{"_stream_end": N, "denied": [..]}` after N rows (with `"next_since": T` when the
//! search was an incremental read: the watermark to start the next one from), or
//! `{"_stream_error": {..}, "resume": CURSOR}` when a page failed (pass the cursor as `after` to a search with the same
//! filter, order and lang to go on). A stream without a last line was cut and is incomplete. A
//! call that fails before the first row is answered as any other call is, with its status.

use super::{HttpState, blocking, respond, shared, unavailable};
use axum::Json;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use obop_commands::{CallError, Principal, Surface, Value, errors};
use serde_json::{Value as J, json};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

/// Rows per page when the request names no `limit`.
const DEFAULT_PAGE: u64 = 1000;
/// Pages that wait for a slow reader before the server stops reading.
const PAGES_IN_FLIGHT: usize = 2;

/// Does the request ask for a stream?
pub(crate) fn wanted(h: &HeaderMap) -> bool {
    h.get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',').any(|t| {
                t.split(';')
                    .next()
                    .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/x-ndjson"))
            })
        })
}

/// The body of a stream: the lines that the producer sends as it reads pages.
struct Lines(tokio::sync::mpsc::Receiver<axum::body::Bytes>);

impl http_body::Body for Lines {
    type Data = axum::body::Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        self.0
            .poll_recv(cx)
            .map(|o| o.map(|b| Ok(http_body::Frame::data(b))))
    }
}

/// One page of a stream.
struct Page {
    rows: Vec<J>,
    next: Option<String>,
    /// The watermark of an incremental read; only its last page carries one (Decision 9).
    next_since: Option<String>,
    denied: Vec<String>,
}

/// Why a page was not read.
enum Fail {
    Call(CallError),
    /// The shared store did not answer.
    Unavailable(String),
    /// The command answered something that is not a page of rows.
    Shape,
}

fn page(
    s: &HttpState,
    ctx: &(Principal, shared::VaultRef),
    lang: Option<&'static str>,
    model: &str,
    input: &J,
) -> Result<Page, Fail> {
    let _lang = obop_commands::locale::scope(lang);
    let id = format!("{model}.search");
    let (p, session) = ctx;
    let out = session
        .with(|vault| {
            s.dispatcher
                .call(Surface::Rest, p, vault, &id, &Value::from_json(input))
        })
        .map_err(Fail::Unavailable)?
        .map_err(Fail::Call)?;
    let v = out.value.to_json();
    let rows = v
        .get("rows")
        .and_then(J::as_array)
        .cloned()
        .ok_or(Fail::Shape)?;
    let next = v.get("next").and_then(J::as_str).map(String::from);
    let next_since = v.get("next_since").and_then(J::as_str).map(String::from);
    Ok(Page {
        rows,
        next,
        next_since,
        denied: out.denied.clone(),
    })
}

fn lines(rows: &[J]) -> axum::body::Bytes {
    let mut out = Vec::new();
    for r in rows {
        // `to_writer` into a vector cannot fail.
        let _ = serde_json::to_writer(&mut out, r);
        out.push(b'\n');
    }
    axum::body::Bytes::from(out)
}

fn trailer(j: J) -> axum::body::Bytes {
    let mut out = j.to_string().into_bytes();
    out.push(b'\n');
    axum::body::Bytes::from(out)
}

/// `search` as a stream. A request that cannot be streamed (not an object, or an aggregate) is
/// answered as an ordinary call.
pub(crate) async fn search(
    s: Arc<HttpState>,
    h: HeaderMap,
    lang: Option<&'static str>,
    model: String,
    body: Option<Json<J>>,
) -> Response {
    let mut input = body.map_or(json!({}), |Json(j)| j);
    let streamable = input
        .as_object()
        .is_some_and(|m| m.get("aggregate").is_none_or(J::is_null));
    if !streamable {
        let command = "search".to_string();
        return blocking(move || {
            super::call_blocking(s, h, lang, model, command, Some(Json(input)))
        })
        .await;
    }
    if let Some(m) = input.as_object_mut() {
        let limit_given = m.get("limit").is_some_and(|l| !l.is_null());
        if !limit_given {
            m.insert("limit".into(), json!(DEFAULT_PAGE));
        }
        // The pages are read by cursor, which needs an order that ends at a place to continue
        // from; the id is one, and it is what a page without an order is read in anyway.
        let ordered = m
            .get("order")
            .and_then(J::as_array)
            .is_some_and(|o| !o.is_empty());
        if !ordered && m.get("updated_since").is_none_or(J::is_null) {
            m.insert("order".into(), json!([{"field": "id"}]));
        }
        // Nobody counts the rows of a stream.
        m.insert("total".into(), json!("none"));
    }
    let first = {
        let (s, input, model) = (s.clone(), input.clone(), model.clone());
        #[allow(clippy::result_large_err)] // a response is the error: it is returned as it is
        let run = move || {
            let ctx = match s.auth_api(&h) {
                Ok(x) => x,
                Err(c) => return Err(c.into_response()),
            };
            match page(&s, &ctx, lang, &model, &input) {
                Ok(p) => Ok((ctx, p)),
                Err(Fail::Call(e)) => Err(respond(Err(e))),
                Err(Fail::Unavailable(e)) => Err(unavailable(&e)),
                Err(Fail::Shape) => Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error": "this search answers no rows to stream"})),
                )
                    .into_response()),
            }
        };
        blocking(run).await
    };
    let (ctx, first) = match first {
        Ok(x) => x,
        Err(r) => return r,
    };
    let ctx = Arc::new(ctx);
    let (tx, rx) = tokio::sync::mpsc::channel::<axum::body::Bytes>(PAGES_IN_FLIGHT);
    tokio::spawn(async move {
        let mut sent = 0usize;
        let mut denied: Vec<String> = Vec::new();
        let mut since: Option<String> = None;
        let mut current = first;
        loop {
            sent += current.rows.len();
            for d in &current.denied {
                if !denied.contains(d) {
                    denied.push(d.clone());
                }
            }
            if !current.rows.is_empty() && tx.send(lines(&current.rows)).await.is_err() {
                return;
            }
            let Some(cursor) = current.next.take() else {
                since = current.next_since.take();
                break;
            };
            if let Some(m) = input.as_object_mut() {
                m.insert("after".into(), json!(cursor));
                m.remove("offset");
            }
            let read = {
                let (s, ctx, model, input) = (s.clone(), ctx.clone(), model.clone(), input.clone());
                blocking(move || page(&s, &ctx, lang, &model, &input)).await
            };
            current = match read {
                Ok(p) => p,
                Err(fail) => {
                    let why = match fail {
                        Fail::Call(e) => {
                            let c = errors::classify(&e);
                            json!({"code": c.code, "status": c.status, "body": c.body})
                        }
                        Fail::Unavailable(_) => {
                            json!({"code": "unavailable", "status": 503, "body": {"error": "the server is busy, try again"}})
                        }
                        Fail::Shape => json!({"code": "bad_request", "status": 400, "body": {}}),
                    };
                    let _ = tx
                        .send(trailer(json!({"_stream_error": why, "resume": cursor})))
                        .await;
                    return;
                }
            };
        }
        let mut end = json!({"_stream_end": sent, "denied": denied});
        if let (Some(t), Some(m)) = (since, end.as_object_mut()) {
            m.insert("next_since".into(), json!(t));
        }
        let _ = tx.send(trailer(end)).await;
    });
    let mut r = Response::new(axum::body::Body::new(Lines(rx)));
    *r.status_mut() = StatusCode::OK;
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-ndjson"),
    );
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}
