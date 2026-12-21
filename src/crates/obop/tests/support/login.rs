use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use serde_json::{Value as J, json};
use tower::ServiceExt;

pub(crate) const PW: &str = "correct horse battery";

pub(crate) async fn send(
    r: &axum::Router,
    method: &str,
    token: Option<&str>,
    path: &str,
    body: J,
) -> (u16, J) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let resp = r
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(J::Null))
}

pub(crate) async fn post(r: &axum::Router, t: Option<&str>, path: &str, body: J) -> (u16, J) {
    send(r, "POST", t, path, body).await
}

pub(crate) async fn first_step(r: &axum::Router, user: &str) -> J {
    let (s, b) = post(
        r,
        None,
        "/api/auth/login",
        json!({"username": user, "password": PW}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    b
}

pub(crate) async fn token(r: &axum::Router, user: &str) -> String {
    first_step(r, user).await["token"]
        .as_str()
        .unwrap()
        .to_string()
}
