use crate::login::post;
use serde_json::json;

/// A service account with `groups` and one key, made by `root` over REST. Returns the key.
pub(crate) async fn account_with_key(
    r: &axum::Router,
    root: &str,
    name: &str,
    groups: &str,
) -> String {
    let (s, b) = post(
        r,
        Some(root),
        "/api/service_account/add",
        json!({"id": name, "description": "a test", "groups": groups}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let (s, b) = post(
        r,
        Some(root),
        "/api/service_key/issue",
        json!({"account": name, "days": 30, "label": "test"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    b["value"]["key"].as_str().unwrap().to_string()
}
