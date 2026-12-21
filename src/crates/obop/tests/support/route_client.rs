use axum::body::Body;
use axum::http::{HeaderMap, Request};
use http_body_util::BodyExt;
use serde_json::Value as J;
use tower::ServiceExt;

pub(crate) struct Got {
    pub(crate) status: u16,
    pub(crate) h: HeaderMap,
    pub(crate) text: String,
}

impl Got {
    pub(crate) fn json(&self) -> J {
        serde_json::from_str(&self.text).unwrap_or(J::Null)
    }
    pub(crate) fn header(&self, name: &str) -> String {
        self.h
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    }
    pub(crate) fn has(&self, name: &str) -> bool {
        self.h.contains_key(name)
    }
    pub(crate) fn all(&self, name: &str) -> String {
        self.h
            .get_all(name)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub(crate) async fn call(
    r: &axum::Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Got {
    let mut req = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = r
        .clone()
        .oneshot(
            req.body(Body::from(body.unwrap_or("").to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let h = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    Got {
        status,
        h,
        text: String::from_utf8_lossy(&bytes).to_string(),
    }
}

pub(crate) fn bearer(key: &str) -> String {
    format!("Bearer {key}")
}
