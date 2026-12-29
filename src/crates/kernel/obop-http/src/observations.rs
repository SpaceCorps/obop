//! A write-only, credential-free browser beacon and a server hook. This
//! deliberately doesn't change CORS for any authenticated API.
use super::{HttpState, blocking};
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};
use std::sync::Arc;

pub async fn script() -> impl IntoResponse {
    (
        [
            ("content-type", "text/javascript; charset=utf-8"),
            ("cross-origin-resource-policy", "cross-origin"),
        ],
        include_str!("observe.js"),
    )
}

pub async fn receive(
    State(s): State<Arc<HttpState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    // Only the configured origin may see an acknowledgement. CORS mode
    // preserves Origin even with the beacon's no-referrer policy.
    let browser = !headers.contains_key("authorization");
    let site = headers.get("origin").cloned();
    let status = blocking(move || {
        let Some(collect) = s.dispatcher.observation_collector() else {
            return StatusCode::NOT_FOUND;
        };
        let Some(db) = s.dispatcher.shared_backend() else {
            return StatusCode::SERVICE_UNAVAILABLE;
        };
        if !matches!(db.counter_add("obs:hook", 60_000, false), Ok(1..=6000)) {
            return StatusCode::TOO_MANY_REQUESTS;
        }
        let Ok(sample) = serde_json::from_slice(&body) else {
            return StatusCode::BAD_REQUEST;
        };
        let origin = headers.get("origin").and_then(|h| h.to_str().ok());
        let token = match headers.get("authorization") {
            None => None,
            Some(h) => match h.to_str().ok().and_then(|v| v.strip_prefix("Bearer ")) {
                Some(t) => Some(t),
                None => return StatusCode::UNAUTHORIZED,
            },
        };
        match collect(&*db, &id, origin, token, &sample) {
            Ok(()) => StatusCode::NO_CONTENT,
            Err(e) => match e.as_str() {
                "limited" => StatusCode::TOO_MANY_REQUESTS,
                "busy" => StatusCode::SERVICE_UNAVAILABLE,
                "unauthorized" | "invalid source" | "unknown source" | "paused" => {
                    StatusCode::UNAUTHORIZED
                }
                _ => StatusCode::BAD_REQUEST,
            },
        }
    })
    .await;
    let mut reply = status.into_response();
    if browser
        && status == StatusCode::NO_CONTENT
        && let Some(origin) = site
    {
        reply
            .headers_mut()
            .insert("access-control-allow-origin", origin);
        reply
            .headers_mut()
            .insert("vary", axum::http::HeaderValue::from_static("Origin"));
    }
    reply
}
