//! The remote MCP endpoint (`/mcp`, D51) end to end over HTTP: handshake, sessions, origin and
//! auth checks, limits, tools, masking and the approval loop, against a real `App`.

use crate::app::App;
use axum::{
    body::Body,
    http::{HeaderMap, Request},
};
use http_body_util::BodyExt;
use obop_cli::DevAuth;
use obop_commands::Authenticator;
use obop_http::mcp::McpConfig;
use serde_json::{Value as J, json};
use std::sync::Arc;
use tower::ServiceExt;

const HOST: &str = "inst.test";

fn router_with(cfg: McpConfig) -> axum::Router {
    let app = App::new();
    app.seed_demo();
    obop_http::router(
        obop_http::HttpState::with_mcp(app.dispatcher.clone(), Arc::new(DevAuth::stock()), cfg),
        None,
    )
}

fn router() -> axum::Router {
    router_with(McpConfig::default())
}

struct Resp {
    status: u16,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Resp {
    fn json(&self) -> J {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("not JSON: {}", String::from_utf8_lossy(&self.body)))
    }
    fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }
}

async fn send(r: &axum::Router, req: Request<Body>) -> Resp {
    let resp = r.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let body = resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    Resp {
        status,
        headers,
        body,
    }
}

/// POST to /mcp with the usual client headers. `extra` adds or overrides headers.
async fn post_raw(
    r: &axum::Router,
    token: Option<&str>,
    session: Option<&str>,
    body: String,
    extra: &[(&str, &str)],
) -> Resp {
    let mut hs: Vec<(String, String)> = vec![
        ("host".into(), HOST.into()),
        ("content-type".into(), "application/json".into()),
        (
            "accept".into(),
            "application/json, text/event-stream".into(),
        ),
    ];
    if let Some(t) = token {
        hs.push(("authorization".into(), format!("Bearer {t}")));
    }
    if let Some(s) = session {
        hs.push(("mcp-session-id".into(), s.into()));
    }
    for (k, v) in extra {
        hs.retain(|(name, _)| name != k);
        hs.push((k.to_string(), v.to_string()));
    }
    let mut req = Request::post("/mcp");
    for (k, v) in hs {
        req = req.header(k, v);
    }
    send(r, req.body(Body::from(body)).unwrap()).await
}

async fn rpc(r: &axum::Router, token: &str, session: &str, msg: J) -> Resp {
    post_raw(r, Some(token), Some(session), msg.to_string(), &[]).await
}

pub(crate) async fn initialize(r: &axum::Router, token: &str, version: &str) -> (String, J) {
    let resp = post_raw(
        r,
        Some(token),
        None,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion": version, "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}
        }})
        .to_string(),
        &[],
    )
    .await;
    assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(&resp.body));
    let id = resp.header("mcp-session-id").to_string();
    assert!(!id.is_empty());
    let note = post_raw(
        r,
        Some(token),
        Some(&id),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string(),
        &[],
    )
    .await;
    assert_eq!(note.status, 202);
    assert!(note.body.is_empty());
    (id, resp.json())
}

async fn session(r: &axum::Router, token: &str) -> String {
    initialize(r, token, "2025-11-25").await.0
}

async fn call_tool(r: &axum::Router, token: &str, sid: &str, name: &str, args: J) -> J {
    let resp = rpc(
        r,
        token,
        sid,
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":name,"arguments":args}}),
    )
    .await;
    assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(&resp.body));
    resp.json()
}

/// REST call (for the human side of the approval loop and for checking the outcome).
async fn rest(r: &axum::Router, token: &str, path: &str, body: J) -> (u16, J) {
    let resp = send(
        r,
        Request::post(path)
            .header("host", HOST)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await;
    (resp.status, resp.json())
}

#[tokio::test]
async fn handshake_negotiates_a_supported_revision_and_issues_a_session() {
    let r = router();
    for v in ["2025-11-25", "2025-06-18", "2025-03-26"] {
        let (sid, init) = initialize(&r, "dev-agent", v).await;
        assert_eq!(sid.len(), 64);
        assert_eq!(init["result"]["protocolVersion"], v);
        assert_eq!(init["result"]["serverInfo"]["name"], "obop");
        assert_eq!(
            init["result"]["capabilities"]["tools"]["listChanged"],
            false
        );
        assert!(
            init["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains("approval_required")
        );
    }
    // The stateless 2026-07-28 revision is not spoken: answer with our newest.
    let (_, init) = initialize(&r, "dev-agent", "2026-07-28").await;
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    // initialize needs a version.
    let bad = post_raw(
        &r,
        Some("dev-agent"),
        None,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}).to_string(),
        &[],
    )
    .await;
    assert_eq!(bad.json()["error"]["code"], -32602);
    assert!(bad.header("mcp-session-id").is_empty());
}

#[tokio::test]
async fn ping_and_unknown_methods() {
    let r = router();
    let sid = session(&r, "dev-agent").await;
    let p = rpc(
        &r,
        "dev-agent",
        &sid,
        json!({"jsonrpc":"2.0","id":2,"method":"ping"}),
    )
    .await;
    assert_eq!((p.status, p.json()["result"].clone()), (200, json!({})));
    let m = rpc(
        &r,
        "dev-agent",
        &sid,
        json!({"jsonrpc":"2.0","id":"abc","method":"resources/list"}),
    )
    .await;
    assert_eq!(m.status, 200);
    assert_eq!(m.json()["error"]["code"], -32601);
    assert_eq!(m.json()["id"], "abc");
    // A client response (we send no requests) is accepted and dropped.
    let c = rpc(
        &r,
        "dev-agent",
        &sid,
        json!({"jsonrpc":"2.0","id":9,"result":{}}),
    )
    .await;
    assert_eq!(c.status, 202);
}

#[tokio::test]
async fn missing_or_bad_tokens_get_401_with_resource_metadata() {
    let r = router();
    let body = json!({"jsonrpc":"2.0","id":1,"method":"ping"}).to_string();
    let none = post_raw(&r, None, None, body.clone(), &[]).await;
    assert_eq!(none.status, 401);
    assert_eq!(
        none.header("www-authenticate"),
        "Bearer resource_metadata=\"http://inst.test/.well-known/oauth-protected-resource/mcp\""
    );
    let bad = post_raw(&r, Some("obop_forged"), None, body.clone(), &[]).await;
    assert_eq!(bad.status, 401);
    let w = bad.header("www-authenticate");
    assert!(
        w.starts_with("Bearer error=\"invalid_token\"")
            && w.contains(
                "resource_metadata=\"http://inst.test/.well-known/oauth-protected-resource/mcp\""
            ),
        "{w}"
    );
    // Behind a TLS proxy the challenge names https.
    let https = post_raw(&r, None, None, body, &[("x-forwarded-proto", "https")]).await;
    assert!(
        https
            .header("www-authenticate")
            .contains("https://inst.test/")
    );
    // Every method needs the token, GET and DELETE too.
    for m in ["GET", "DELETE"] {
        let resp = send(
            &r,
            Request::builder()
                .method(m)
                .uri("/mcp")
                .header("host", HOST)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status, 401, "{m}");
    }
}

#[tokio::test]
async fn sessions_are_required_validated_ended_and_bound_to_the_token() {
    let r = router();
    let sid = session(&r, "dev-agent").await;
    let list = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
    // No session header: 400. Unknown: 404.
    let none = post_raw(&r, Some("dev-agent"), None, list.to_string(), &[]).await;
    assert_eq!(none.status, 400);
    let unknown = rpc(&r, "dev-agent", "nope", list.clone()).await;
    assert_eq!(unknown.status, 404);
    // Another token cannot use (or learn about) the session.
    let other = rpc(&r, "dev-admin", &sid, list.clone()).await;
    assert_eq!(other.status, 404);
    assert_eq!(rpc(&r, "dev-agent", &sid, list.clone()).await.status, 200);
    // DELETE ends it; later requests are 404; ending twice is 404.
    let del = |token: &'static str, sid: String| {
        let r = r.clone();
        async move {
            send(
                &r,
                Request::delete("/mcp")
                    .header("host", HOST)
                    .header("authorization", format!("Bearer {token}"))
                    .header("mcp-session-id", sid)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
        }
    };
    assert_eq!(del("dev-admin", sid.clone()).await.status, 404);
    assert_eq!(del("dev-agent", sid.clone()).await.status, 204);
    assert_eq!(rpc(&r, "dev-agent", &sid, list).await.status, 404);
    assert_eq!(del("dev-agent", sid).await.status, 404);
}

#[tokio::test]
async fn expired_sessions_are_404() {
    // U44: no wall-clock race. The session is made with the default lifetime, then its stored
    // entry is rewritten through the store with a lifetime that is already over.
    let app = App::new();
    app.seed_demo();
    let r = obop_http::router(
        obop_http::HttpState::with_mcp(
            app.dispatcher.clone(),
            Arc::new(DevAuth::stock()),
            McpConfig::default(),
        ),
        None,
    );
    let sid = session(&r, "dev-agent").await;
    let backend = app
        .dispatcher
        .shared_backend()
        .expect("the HTTP state shares its backend");
    let key = format!("mcp:s:{sid}");
    let alive = rpc(
        &r,
        "dev-agent",
        &sid,
        json!({"jsonrpc":"2.0","id":2,"method":"ping"}),
    )
    .await;
    assert_eq!(alive.status, 200, "the session is alive before it expires");
    let sealed = backend
        .kv_get(&key)
        .unwrap()
        .expect("the session is stored");
    backend.kv_put(&key, &sealed, Some(1)).unwrap();
    // The entry expired one millisecond after it was written; a short pause makes that certain
    // whatever the clock's resolution.
    std::thread::sleep(std::time::Duration::from_millis(20));
    let resp = rpc(
        &r,
        "dev-agent",
        &sid,
        json!({"jsonrpc":"2.0","id":3,"method":"ping"}),
    )
    .await;
    assert_eq!(resp.status, 404);
}

#[tokio::test]
async fn origins_that_are_not_allowed_get_403_before_anything_else() {
    let r = router_with(McpConfig {
        allowed_origins: vec!["https://client.example".into()],
        ..McpConfig::default()
    });
    let ping = json!({"jsonrpc":"2.0","id":1,"method":"ping"}).to_string();
    // A rebound page: Origin and Host are the attacker's name.
    let evil = post_raw(
        &r,
        Some("dev-agent"),
        None,
        ping.clone(),
        &[("origin", "http://evil.test"), ("host", "evil.test")],
    )
    .await;
    assert_eq!(evil.status, 403);
    // 403 comes before 401: nothing is learned without an allowed origin.
    let evil_no_token = post_raw(
        &r,
        None,
        None,
        ping.clone(),
        &[("origin", "http://evil.test")],
    )
    .await;
    assert_eq!(evil_no_token.status, 403);
    let null = post_raw(
        &r,
        Some("dev-agent"),
        None,
        ping.clone(),
        &[("origin", "null")],
    )
    .await;
    assert_eq!(null.status, 403);
    // Listed origin: passes and gets CORS headers; no Origin header: passes (not a browser).
    let ok = post_raw(
        &r,
        Some("dev-agent"),
        None,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}).to_string(),
        &[("origin", "https://client.example")],
    )
    .await;
    assert_eq!(ok.status, 200);
    assert_eq!(
        ok.header("access-control-allow-origin"),
        "https://client.example"
    );
    let exposed = ok.header("access-control-expose-headers");
    for name in ["Mcp-Session-Id", "Retry-After", "X-Obop-Applied"] {
        assert!(exposed.contains(name), "{name} in {exposed}");
    }
    // Same-origin on a loopback host is fine.
    let local = post_raw(
        &r,
        Some("dev-agent"),
        None,
        ping,
        &[
            ("origin", "http://localhost:8080"),
            ("host", "localhost:8080"),
        ],
    )
    .await;
    assert_ne!(local.status, 403);
    // Preflight.
    let pre = send(
        &r,
        Request::builder()
            .method("OPTIONS")
            .uri("/mcp")
            .header("host", HOST)
            .header("origin", "https://client.example")
            .header("access-control-request-method", "POST")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(pre.status, 204);
    assert!(
        pre.header("access-control-allow-headers")
            .contains("Mcp-Session-Id")
    );
    let pre_evil = send(
        &r,
        Request::builder()
            .method("OPTIONS")
            .uri("/mcp")
            .header("host", HOST)
            .header("origin", "https://evil.example")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(pre_evil.status, 403);
}

#[tokio::test]
async fn content_negotiation_and_unsupported_methods() {
    let r = router();
    let ping = json!({"jsonrpc":"2.0","id":1,"method":"ping"}).to_string();
    let sse_only = post_raw(
        &r,
        Some("dev-agent"),
        None,
        ping.clone(),
        &[("accept", "text/event-stream")],
    )
    .await;
    assert_eq!(sse_only.status, 406);
    let text = post_raw(
        &r,
        Some("dev-agent"),
        None,
        ping.clone(),
        &[("content-type", "text/plain")],
    )
    .await;
    assert_eq!(text.status, 415);
    let get = send(
        &r,
        Request::get("/mcp")
            .header("host", HOST)
            .header("authorization", "Bearer dev-agent")
            .header("accept", "text/event-stream")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(get.status, 405);
    assert_eq!(get.header("allow"), "POST, DELETE, OPTIONS");
    // An unsupported protocol version header on a later request is a 400.
    let sid = session(&r, "dev-agent").await;
    let bad = post_raw(
        &r,
        Some("dev-agent"),
        Some(&sid),
        ping,
        &[("mcp-protocol-version", "1999-01-01")],
    )
    .await;
    assert_eq!(bad.status, 400);
    assert!(
        bad.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("2025-11-25")
    );
}

#[tokio::test]
async fn malformed_json_and_invalid_requests_are_400_with_json_rpc_errors() {
    let r = router();
    let sid = session(&r, "dev-agent").await;
    let post = |body: &str| {
        let (r, sid, body) = (r.clone(), sid.clone(), body.to_string());
        async move { post_raw(&r, Some("dev-agent"), Some(&sid), body, &[]).await }
    };
    let broken = post("{not json").await;
    assert_eq!(broken.status, 400);
    assert_eq!(broken.json()["error"]["code"], -32700);
    assert_eq!(broken.json()["jsonrpc"], "2.0");
    for bad in [
        "42",
        "\"x\"",
        "{}",
        r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
        r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
        r#"{"jsonrpc":"2.0","id":{"a":1},"method":"ping"}"#,
    ] {
        let resp = post(bad).await;
        assert_eq!(resp.status, 400, "{bad}");
        assert_eq!(resp.json()["error"]["code"], -32600, "{bad}");
    }
    // Missing arguments / wrong shapes are invalid params, a normal 200 JSON-RPC error.
    let no_name = post(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{}}"#).await;
    assert_eq!(
        (no_name.status, no_name.json()["error"]["code"].clone()),
        (200, json!(-32602))
    );
    let bad_args = post(
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"party__list","arguments":[1]}}"#,
    )
    .await;
    assert_eq!(bad_args.json()["error"]["code"], -32602);
    let cursor =
        post(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"cursor":"zzz"}}"#).await;
    assert_eq!(cursor.json()["error"]["code"], -32602);
}

#[tokio::test]
async fn batches_follow_the_negotiated_revision() {
    let r = router();
    let batch = json!([
        {"jsonrpc":"2.0","id":1,"method":"ping"},
        {"jsonrpc":"2.0","method":"notifications/cancelled"},
        {"jsonrpc":"2.0","id":2,"method":"tools/list"}
    ]);
    // 2025-06-18 and later removed batching.
    let (new, _) = initialize(&r, "dev-agent", "2025-06-18").await;
    let rejected = rpc(&r, "dev-agent", &new, batch.clone()).await;
    assert_eq!(rejected.status, 400);
    assert_eq!(rejected.json()["error"]["code"], -32600);
    // 2025-03-26 has them: one answer per request, none for the notification.
    let (old, _) = initialize(&r, "dev-agent", "2025-03-26").await;
    let ok = rpc(&r, "dev-agent", &old, batch).await;
    assert_eq!(ok.status, 200);
    let arr = ok.json();
    let arr = arr.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["id"], 1);
    assert!(arr[1]["result"]["tools"].is_array());
    // A batch of notifications is accepted with no body; an empty one or one with initialize is not.
    let notes = rpc(
        &r,
        "dev-agent",
        &old,
        json!([{"jsonrpc":"2.0","method":"notifications/cancelled"}]),
    )
    .await;
    assert_eq!(notes.status, 202);
    assert_eq!(rpc(&r, "dev-agent", &old, json!([])).await.status, 400);
    let with_init = rpc(
        &r,
        "dev-agent",
        &old,
        json!([{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}]),
    )
    .await;
    assert_eq!(with_init.status, 400);
    // initialize itself inside a batch cannot open a session.
    let open = post_raw(
        &r,
        Some("dev-agent"),
        None,
        json!([{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}]).to_string(),
        &[],
    )
    .await;
    assert_eq!(open.status, 400);
}

#[tokio::test]
async fn request_size_and_rate_are_limited() {
    let r = router_with(McpConfig {
        max_body_bytes: 2048,
        rate_per_minute: 6,
        ..McpConfig::default()
    });
    let sid = session(&r, "dev-agent").await; // 2 requests
    let big = json!({"jsonrpc":"2.0","id":1,"method":"ping","params":{"pad":"x".repeat(4000)}});
    let too_big = rpc(&r, "dev-agent", &sid, big).await; // 3rd
    assert_eq!(too_big.status, 413);
    for _ in 0..3 {
        // 4th to 6th
        let ok = rpc(
            &r,
            "dev-agent",
            &sid,
            json!({"jsonrpc":"2.0","id":1,"method":"ping"}),
        )
        .await;
        assert_eq!(ok.status, 200);
    }
    let limited = rpc(
        &r,
        "dev-agent",
        &sid,
        json!({"jsonrpc":"2.0","id":1,"method":"ping"}),
    )
    .await;
    assert_eq!(limited.status, 429);
    assert!(limited.header("retry-after").parse::<u32>().unwrap() >= 1);
    // The limit is per token.
    let other = post_raw(
        &r,
        Some("dev-admin"),
        None,
        json!({"jsonrpc":"2.0","id":1,"method":"ping"}).to_string(),
        &[],
    )
    .await;
    assert_ne!(other.status, 429);
}

#[tokio::test]
async fn session_count_is_capped_per_token() {
    let r = router_with(McpConfig {
        max_sessions_per_token: 2,
        ..McpConfig::default()
    });
    let a = session(&r, "dev-agent").await;
    let b = session(&r, "dev-agent").await;
    let c = session(&r, "dev-agent").await;
    let ping = json!({"jsonrpc":"2.0","id":1,"method":"ping"});
    // The oldest was dropped to make room.
    assert_eq!(rpc(&r, "dev-agent", &a, ping.clone()).await.status, 404);
    assert_eq!(rpc(&r, "dev-agent", &b, ping.clone()).await.status, 200);
    assert_eq!(rpc(&r, "dev-agent", &c, ping).await.status, 200);
}

async fn tools_of(r: &axum::Router, token: &str, sid: &str) -> Vec<J> {
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let params = cursor.as_ref().map_or(json!({}), |c| json!({"cursor": c}));
        let resp = rpc(
            r,
            token,
            sid,
            json!({"jsonrpc":"2.0","id":3,"method":"tools/list","params":params}),
        )
        .await
        .json();
        out.extend(resp["result"]["tools"].as_array().unwrap().clone());
        match resp["result"]["nextCursor"].as_str() {
            Some(c) => cursor = Some(c.to_string()),
            None => return out,
        }
    }
}

#[tokio::test]
async fn tools_mirror_the_rest_surface_for_the_caller() {
    let r = router();
    let sid = session(&r, "dev-agent").await;
    let tools = tools_of(&r, "dev-agent", &sid).await;
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names[0], "obop__meta");
    // One tool per command REST lists for the same token, named model__command.
    let (_, cmds) = {
        let resp = send(
            &r,
            Request::get("/api/commands")
                .header("host", HOST)
                .header("authorization", "Bearer dev-agent")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        (resp.status, resp.json())
    };
    let mut expected: Vec<String> = cmds["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().replacen('.', "__", 1))
        .collect();
    expected.push("obop__meta".into());
    expected.sort();
    let mut got: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    got.sort();
    assert_eq!(got, expected);
    for t in &tools {
        assert_eq!(t["inputSchema"]["type"], "object", "{}", t["name"]);
        assert!(t["annotations"]["title"].is_string(), "{}", t["name"]);
        assert!(t["description"].as_str().unwrap().len() > 3);
    }
    let tool = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap().clone();
    // Reads, deletes and approval wording.
    assert_eq!(tool("party__list")["annotations"]["readOnlyHint"], true);
    assert_eq!(tool("party__search")["annotations"]["readOnlyHint"], true);
    assert_eq!(tool("party__get")["annotations"]["idempotentHint"], true);
    assert_eq!(
        tool("party__delete")["annotations"]["destructiveHint"],
        true
    );
    assert_eq!(tool("party__create")["annotations"]["readOnlyHint"], false);
    assert_eq!(
        tool("party__create")["annotations"]["destructiveHint"],
        false
    );
    assert!(
        tool("party__delete")["description"]
            .as_str()
            .unwrap()
            .contains("approval")
    );
    assert!(
        tool("invoice__post")["description"]
            .as_str()
            .unwrap()
            .contains("approval_required")
    );
    // Search takes filter, order, limit, offset; get/delete take a required id.
    let s = &tool("lead__search")["inputSchema"]["properties"];
    for k in ["filter", "order", "limit", "offset"] {
        assert!(s[k].is_object(), "{k}");
    }
    assert_eq!(s["filter"]["items"]["properties"]["op"]["enum"][0], "eq");
    assert_eq!(tool("lead__get")["inputSchema"]["required"], json!(["id"]));
    assert_eq!(
        tool("lead__delete")["inputSchema"]["required"],
        json!(["id"])
    );
    // Field kinds: money is an integer, select an enum, ref a string naming its target.
    let create = &tool("lead__create")["inputSchema"];
    assert_eq!(
        create["properties"]["expected_revenue_minor"]["type"],
        "integer"
    );
    assert_eq!(
        create["properties"]["stage"],
        J::Null,
        "the governed stage is not settable on create"
    );
    let upd = &tool("lead__update")["inputSchema"];
    assert_eq!(upd["required"], json!(["id"]));
    let order = &tool("sale_order__create")["inputSchema"];
    assert_eq!(order["properties"]["party_id"]["type"], "string");
    assert!(
        order["properties"]["party_id"]["description"]
            .as_str()
            .unwrap()
            .contains("party")
    );
    // A tool the token cannot use is absent, for a user with fewer groups too.
    let sales = session(&r, "dev-sales").await;
    let sales_names: Vec<String> = tools_of(&r, "dev-sales", &sales)
        .await
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert!(!sales_names.iter().any(|n| n.starts_with("invoice__")));
    assert!(sales_names.contains(&"lead__list".to_string()));
}

#[tokio::test]
async fn stdio_and_http_list_the_same_tools() {
    let app = App::new();
    app.seed_demo();
    let r = obop_http::router(
        obop_http::HttpState::with_mcp(
            app.dispatcher.clone(),
            Arc::new(DevAuth::stock()),
            McpConfig::default(),
        ),
        None,
    );
    for token in ["dev-agent", "dev-sales", "dev-admin"] {
        let sid = session(&r, token).await;
        let http = tools_of(&r, token, &sid).await;
        let p = DevAuth::new(&app.dispatcher, &app.installer, &app.modules)
            .resolve(token)
            .unwrap();
        let mut s = obop_mcp::Session::new();
        // The list is paged on both surfaces: follow the cursor, as `tools_of` does.
        let mut stdio: Vec<J> = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = cursor.as_ref().map_or(json!({}), |c| json!({"cursor": c}));
            let req = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":params});
            let line = obop_mcp::handle(&app.dispatcher, &p, &mut s, &req.to_string()).unwrap();
            let resp: J = serde_json::from_str(&line).unwrap();
            stdio.extend(resp["result"]["tools"].as_array().unwrap().clone());
            match resp["result"]["nextCursor"].as_str() {
                Some(c) => cursor = Some(c.to_string()),
                None => break,
            }
        }
        assert_eq!(stdio, http, "{token}");
    }
}

#[tokio::test]
async fn unknown_and_hidden_tools_are_the_same_protocol_error() {
    let r = router();
    let sid = session(&r, "dev-sales").await;
    let hidden = rpc(
        &r,
        "dev-sales",
        &sid,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"invoice__list","arguments":{}}}),
    )
    .await
    .json();
    let missing = rpc(
        &r,
        "dev-sales",
        &sid,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"nothing__list","arguments":{}}}),
    )
    .await
    .json();
    assert_eq!(hidden["error"]["code"], -32602);
    assert_eq!(
        hidden["error"]["message"]
            .as_str()
            .unwrap()
            .replace("invoice__list", "X"),
        missing["error"]["message"]
            .as_str()
            .unwrap()
            .replace("nothing__list", "X")
    );
    let no_sep = rpc(
        &r,
        "dev-sales",
        &sid,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"plain","arguments":{}}}),
    )
    .await
    .json();
    assert_eq!(no_sep["error"]["code"], -32602);
}

#[tokio::test]
async fn tool_results_carry_structured_content_and_errors_are_tool_errors() {
    let r = router();
    let sid = session(&r, "dev-admin").await;
    let ok = call_tool(&r, "dev-admin", &sid, "party__list", json!({})).await;
    let res = &ok["result"];
    assert_eq!(res["isError"], false);
    assert_eq!(res["structuredContent"]["status"], "ok");
    assert!(
        !res["structuredContent"]["value"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let text: J = serde_json::from_str(res["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(&text, &res["structuredContent"]);
    // A validation error is a tool error with the server's message, not a protocol error.
    let bad = call_tool(&r, "dev-admin", &sid, "lead__create", json!({"title": 5})).await;
    assert!(bad["error"].is_null(), "{bad}");
    assert_eq!(bad["result"]["isError"], true);
    assert!(
        !bad["result"]["structuredContent"]["error"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    // obop__meta returns what /api/meta returns.
    let meta = call_tool(&r, "dev-admin", &sid, "obop__meta", json!({})).await;
    let (s, rest_meta) = {
        let resp = send(
            &r,
            Request::get("/api/meta")
                .header("host", HOST)
                .header("authorization", "Bearer dev-admin")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        (resp.status, resp.json())
    };
    assert_eq!(s, 200);
    assert_eq!(meta["result"]["structuredContent"], rest_meta);
    // Both carry each module's catalogue data (D55) and keep its declared model order.
    let crm = rest_meta["modules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "crm")
        .unwrap();
    assert!(!crm["summary"].as_str().unwrap().is_empty(), "{crm}");
    assert!(!crm["categories"].as_array().unwrap().is_empty(), "{crm}");
    assert_eq!(crm["maturity"], "stable");
}

#[tokio::test]
async fn mask_tokens_are_stable_and_restorable_within_a_session_and_isolated_between_sessions() {
    let r = router();
    let (_, parties) = rest(&r, "dev-admin", "/api/party/list", json!({})).await;
    let real_name = parties["value"][0]["name"].as_str().unwrap().to_string();
    let first_id = parties["value"][0]["id"].as_str().unwrap().to_string();

    let s1 = session(&r, "dev-agent").await;
    let a = call_tool(&r, "dev-agent", &s1, "party__list", json!({})).await;
    let b = call_tool(&r, "dev-agent", &s1, "party__list", json!({})).await;
    let rows_a = a["result"]["structuredContent"]["value"].clone();
    assert_eq!(
        rows_a, b["result"]["structuredContent"]["value"],
        "tokens differ between calls"
    );
    let token = rows_a[0]["name"].as_str().unwrap().to_string();
    assert_ne!(token, real_name);
    assert!(token.starts_with("NAME_"), "{token}");
    // get returns the same token for the same record.
    let got = call_tool(&r, "dev-agent", &s1, "party__get", json!({"id": first_id})).await;
    assert_eq!(got["result"]["structuredContent"]["value"]["name"], token);
    // Restorable: send the token back in input and the real value is stored.
    let made = call_tool(
        &r,
        "dev-agent",
        &s1,
        "party__create",
        json!({"name": token}),
    )
    .await;
    let new_id = made["result"]["structuredContent"]["value"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, stored) = rest(&r, "dev-admin", "/api/party/get", json!({"id": new_id})).await;
    assert_eq!(stored["value"]["name"], real_name);

    // Another session of the same token does not know that token: it stays literal text.
    let s2 = session(&r, "dev-agent").await;
    let made2 = call_tool(
        &r,
        "dev-agent",
        &s2,
        "party__create",
        json!({"name": token}),
    )
    .await;
    let id2 = made2["result"]["structuredContent"]["value"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, stored2) = rest(&r, "dev-admin", "/api/party/get", json!({"id": id2})).await;
    assert_eq!(stored2["value"]["name"], token);
}

#[tokio::test]
async fn an_agent_proposes_a_delete_a_human_approves_once() {
    let r = router();
    let (s, lead) = rest(
        &r,
        "dev-admin",
        "/api/lead/create",
        json!({"title": "Throwaway lead"}),
    )
    .await;
    assert_eq!(s, 200, "{lead}");
    let lead_id = lead["value"]["id"].as_str().unwrap().to_string();

    let sid = session(&r, "dev-agent").await;
    let proposed = call_tool(
        &r,
        "dev-agent",
        &sid,
        "lead__delete",
        json!({"id": lead_id}),
    )
    .await;
    let res = &proposed["result"];
    assert_eq!(res["isError"], false);
    assert_eq!(res["structuredContent"]["status"], "approval_required");
    assert!(
        res["structuredContent"]["instruction"]
            .as_str()
            .unwrap()
            .contains("A person must approve")
    );
    let plan = res["structuredContent"]["plan_id"]
        .as_str()
        .unwrap()
        .to_string();
    // Nothing ran yet.
    let (s, _) = rest(&r, "dev-admin", "/api/lead/get", json!({"id": lead_id})).await;
    assert_eq!(s, 200);
    // The agent cannot approve its own plan (REST: 404, same as unknown).
    assert_eq!(
        rest(&r, "dev-agent", &format!("/api/approve/{plan}"), json!({}))
            .await
            .0,
        404
    );
    // A human approves through REST: it runs, once.
    let (s, b) = rest(&r, "dev-admin", &format!("/api/approve/{plan}"), json!({})).await;
    assert_eq!(s, 200, "{b}");
    let (s, _) = rest(&r, "dev-admin", "/api/lead/get", json!({"id": lead_id})).await;
    assert_eq!(s, 400, "the record is gone");
    assert_eq!(
        rest(&r, "dev-admin", &format!("/api/approve/{plan}"), json!({}))
            .await
            .0,
        404
    );
}

/// A server whose store can be made to refuse calls, behind the guard, as PostgreSQL is.
fn flaky_router() -> (Arc<obop_storage::testing::Flaky>, axum::Router) {
    flaky_router_with(false)
}

/// `two_batches`: `lead.update` stores a second batch after its own
/// (`error_seam_tests::lead_update_in_two_batches`).
fn flaky_router_with(two_batches: bool) -> (Arc<obop_storage::testing::Flaky>, axum::Router) {
    let (flaky, backend) = obop_storage::testing::Flaky::memory();
    let app = App::with_store(obop_commands::Store::over(backend));
    app.seed_demo();
    if two_batches {
        crate::lead::lead_update_in_two_batches(&app);
    }
    let r = obop_http::router(
        obop_http::HttpState::with_mcp(
            app.dispatcher.clone(),
            Arc::new(DevAuth::stock()),
            McpConfig::default(),
        ),
        None,
    );
    (flaky, r)
}

#[tokio::test]
async fn a_tool_call_the_store_refused_is_a_503_that_says_what_was_applied_never_a_200_tool_error()
{
    // D74: wherever in a tool call the store starts refusing (after the first of its two
    // batches committed, or before anything did), /mcp answers like REST: 503 with Retry-After
    // and the applied marker, and the marker is true.
    let (flaky, r) = flaky_router_with(true);
    let sid = session(&r, "dev-admin").await;
    let (mut none, mut partial) = (0, 0);
    for k in 1..=10 {
        let (s, lead) = rest(
            &r,
            "dev-admin",
            "/api/lead/create",
            json!({"title": format!("Lead {k}")}),
        )
        .await;
        assert_eq!(s, 200, "{lead}");
        let id = lead["value"]["id"].as_str().unwrap().to_string();
        // The implicit action commits, the update that follows meets a refusal. (k = 0: the
        // action's own batch is the one refused.)
        flaky.refuse_nth_apply(k - 1);
        let resp = rpc(
            &r,
            "dev-admin",
            &sid,
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{
                "name": "lead__update",
                "arguments": {"id": id, "stage": "won", "contact_name": "Zed Changed"}}}),
        )
        .await;
        flaky.allow_models();
        let (_, now) = rest(&r, "dev-admin", "/api/lead/get", json!({"id": id})).await;
        let stage = now["value"]["stage"].as_str().unwrap_or("").to_string();
        let body = String::from_utf8_lossy(&resp.body).to_string();
        if resp.status == 200 {
            assert!(
                !(resp.json()["result"]["isError"] == true && body.contains("storage_")),
                "k={k}: a refusal of the store as a 200 tool error: {body}"
            );
            continue;
        }
        assert_eq!(resp.status, 503, "k={k}: {body}");
        assert!(!resp.header("retry-after").is_empty(), "k={k}");
        let applied = resp.header("x-obop-applied").to_string();
        assert_eq!(
            resp.json()["error"]["data"]["applied"],
            applied.as_str(),
            "k={k}"
        );
        // The rest of the JSON-RPC error is what `errors::storage_fault` says for REST as well.
        let err = &resp.json()["error"];
        assert_eq!(err["message"], "storage_busy", "k={k}");
        assert_eq!(
            err["data"]["retry_after"].to_string(),
            resp.header("retry-after"),
            "k={k}"
        );
        assert!(
            err["data"]["hint"].as_str().is_some_and(|h| !h.is_empty()),
            "k={k}"
        );
        match applied.as_str() {
            "none" => {
                none += 1;
                assert_ne!(stage, "won", "k={k}: said nothing was changed: {body}");
            }
            "partial" => {
                partial += 1;
                assert_eq!(stage, "won", "k={k}: said part was applied: {body}");
            }
            other => panic!("k={k}: applied {other}: {body}"),
        }
    }
    assert!(
        none >= 1 && partial >= 1,
        "the sweep saw {none} none and {partial} partial"
    );
}

#[tokio::test]
async fn a_batch_of_tool_calls_that_met_a_refusal_after_a_commit_is_a_partial_503_too() {
    // A JSON-RPC batch (protocol 2025-03-26) is answered as a list; a refusal in it was a 200 with
    // a tool error in the list and no marker. The rule goes by the state of the request: a fault
    // was noted and a tool answered with an error.
    let (flaky, r) = flaky_router_with(true);
    let (sid, _) = initialize(&r, "dev-admin", "2025-03-26").await;
    let (s, lead) = rest(
        &r,
        "dev-admin",
        "/api/lead/create",
        json!({"title": "Batch"}),
    )
    .await;
    assert_eq!(s, 200, "{lead}");
    let id = lead["value"]["id"].as_str().unwrap().to_string();
    // The update commits (the move and the edit, one batch), the batch after it is refused.
    flaky.refuse_nth_apply(1);
    let resp = rpc(
        &r,
        "dev-admin",
        &sid,
        json!([{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{
            "name": "lead__update",
            "arguments": {"id": id, "stage": "won", "contact_name": "Zed Changed"}}}]),
    )
    .await;
    flaky.allow_models();
    let body = String::from_utf8_lossy(&resp.body).to_string();
    assert_eq!(resp.status, 503, "{body}");
    assert_eq!(resp.header("x-obop-applied"), "partial", "{body}");
    assert!(!resp.header("retry-after").is_empty());
    let (_, now) = rest(&r, "dev-admin", "/api/lead/get", json!({"id": id})).await;
    assert_eq!(
        now["value"]["stage"], "won",
        "part of it was applied, as said"
    );
}

#[tokio::test]
async fn an_approval_whose_plan_cannot_be_put_back_says_the_proposal_is_lost_and_logs_it() {
    let (flaky, backend) = obop_storage::testing::Flaky::memory();
    let app = App::with_store(obop_commands::Store::over(backend.clone()));
    app.seed_demo();
    let r = obop_http::router(
        obop_http::HttpState::with_mcp(
            app.dispatcher.clone(),
            Arc::new(DevAuth::stock()),
            McpConfig::default(),
        ),
        None,
    );
    let sid = session(&r, "dev-agent").await;
    let mut lost = 0;
    for k in 0..24 {
        let (_, lead) = rest(
            &r,
            "dev-admin",
            "/api/lead/create",
            json!({"title": "Doomed"}),
        )
        .await;
        let id = lead["value"]["id"].as_str().unwrap().to_string();
        let proposed = call_tool(&r, "dev-agent", &sid, "lead__delete", json!({"id": id})).await;
        let plan = proposed["result"]["structuredContent"]["plan_id"]
            .as_str()
            .unwrap()
            .to_string();
        // A refusal inside the run, and the short-lived values refused for good: the plan cannot
        // go back.
        flaky.refuse_call_after(k);
        flaky.refuse_kv_put(1000);
        let resp = send(
            &r,
            Request::post(format!("/api/approve/{plan}"))
                .header("host", HOST)
                .header("authorization", "Bearer dev-admin")
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await;
        flaky.allow_models();
        if resp.status != 503 || resp.header("x-obop-applied") != "partial" {
            continue;
        }
        lost += 1;
        let (s, _) = rest(&r, "dev-admin", &format!("/api/approve/{plan}"), json!({})).await;
        assert_eq!(s, 404, "k={k}: the proposal is gone, as the answer says");
        let (s, _) = rest(&r, "dev-admin", "/api/lead/get", json!({"id": id})).await;
        assert_eq!(s, 200, "k={k}: and nothing else was done");
        let entries = backend.list("security_event").unwrap();
        assert!(
            entries
                .iter()
                .any(|(_, e)| e["kind"] == "plan_lost"
                    && e["detail"].as_str().unwrap().contains(&plan)),
            "k={k}: the log names the plan"
        );
    }
    assert!(lost >= 1, "the sweep never lost a plan");
}

#[tokio::test]
async fn an_approval_the_store_refused_before_it_changed_anything_can_be_repeated() {
    // D74: the plan is taken out before it runs. If the run is refused before any change, the plan
    // goes back, or the approver's retry (the 503 says to retry) would be a 404 and the agent's
    // proposal would be lost.
    let (flaky, r) = flaky_router();
    let sid = session(&r, "dev-agent").await;
    let mut repeated = 0;
    for k in 1..=8 {
        let (_, lead) = rest(
            &r,
            "dev-admin",
            "/api/lead/create",
            json!({"title": "Throwaway"}),
        )
        .await;
        let id = lead["value"]["id"].as_str().unwrap().to_string();
        let proposed = call_tool(&r, "dev-agent", &sid, "lead__delete", json!({"id": id})).await;
        let plan = proposed["result"]["structuredContent"]["plan_id"]
            .as_str()
            .unwrap()
            .to_string();
        flaky.refuse_n_after_the_next_write(k);
        let resp = send(
            &r,
            Request::post(format!("/api/approve/{plan}"))
                .header("host", HOST)
                .header("authorization", "Bearer dev-admin")
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await;
        flaky.allow_models();
        if resp.status == 200 {
            continue;
        }
        assert_eq!(
            resp.status,
            503,
            "k={k}: {}",
            String::from_utf8_lossy(&resp.body)
        );
        if resp.header("x-obop-applied") != "none" {
            continue;
        }
        repeated += 1;
        let (s, b) = rest(&r, "dev-admin", &format!("/api/approve/{plan}"), json!({})).await;
        assert_eq!(s, 200, "k={k}: the retry finds the plan: {b}");
        let (s, _) = rest(&r, "dev-admin", "/api/lead/get", json!({"id": id})).await;
        assert_eq!(s, 400, "k={k}: the record is gone after the retry");
    }
    assert!(
        repeated >= 1,
        "the sweep never refused an approval before it changed anything"
    );
}

#[tokio::test]
async fn every_generated_operation_of_a_real_instance_document_declares_the_503() {
    // The unit test of the document builder has no modules; this one has all of them, so it covers
    // the generated list, search, get, create, update, delete, bulk_create and action operations
    // (nearly all of a real document), not just the fixed ones.
    let r = router();
    let resp = send(
        &r,
        Request::get("/api/openapi.json")
            .header("host", HOST)
            .header("authorization", "Bearer dev-admin")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status, 200);
    let doc = resp.json();
    let (mut generated, mut checked) = (0, 0);
    for (path, item) in doc["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            if op.get("operationId").is_none() {
                continue;
            }
            checked += 1;
            let r503 = &op["responses"]["503"];
            assert!(r503.is_object(), "{method} {path} has no 503");
            assert!(
                r503["headers"]["Retry-After"].is_object()
                    && r503["headers"]["X-Obop-Applied"].is_object(),
                "{method} {path}"
            );
            if path.ends_with("/create")
                || path.ends_with("/bulk_create")
                || path.ends_with("/update")
                || path.ends_with("/list")
            {
                generated += 1;
            }
        }
    }
    assert!(
        checked > 100 && generated > 40,
        "{checked} checked, {generated} generated"
    );
}

async fn get_public(r: &axum::Router, path: &str) -> Resp {
    send(
        r,
        Request::get(path)
            .header("host", HOST)
            .header("x-forwarded-proto", "https")
            .body(Body::empty())
            .unwrap(),
    )
    .await
}

#[tokio::test]
async fn discovery_documents_are_public_honest_and_consistent() {
    let r = router();
    // RFC 9728 metadata: no authorization server is claimed.
    let prm = get_public(&r, "/.well-known/oauth-protected-resource").await;
    assert_eq!(prm.status, 200);
    assert_eq!(prm.header("access-control-allow-origin"), "*");
    let prm = prm.json();
    assert_eq!(prm["resource"], "https://inst.test");
    assert!(prm.get("authorization_servers").is_none());
    assert_eq!(prm["bearer_methods_supported"], json!(["header"]));
    assert_eq!(
        prm["x-obop-token-endpoints"]["agent_token"],
        "https://inst.test/api/auth/agent-token"
    );
    let path = get_public(&r, "/.well-known/oauth-protected-resource/mcp")
        .await
        .json();
    assert_eq!(path["resource"], "https://inst.test/mcp");

    // Server card, at the well-known path and at the canonical one.
    let card = get_public(&r, "/.well-known/mcp/server-card.json").await;
    assert_eq!(card.status, 200);
    let card = card.json();
    assert_eq!(card["name"], "inst.test/obop");
    assert_eq!(card["remotes"][0]["type"], "streamable-http");
    assert_eq!(card["remotes"][0]["url"], "https://inst.test/mcp");
    assert_eq!(
        card["remotes"][0]["supportedProtocolVersions"],
        json!(["2025-11-25", "2025-06-18", "2025-03-26"])
    );
    assert!(card["$comment"].as_str().unwrap().contains("incubation"));
    assert_eq!(card["endpoint"], "https://inst.test/mcp");
    assert_eq!(card["capabilities"]["tools"]["listChanged"], false);
    let canonical = get_public(&r, "/mcp/server-card").await;
    assert_eq!(
        canonical.header("content-type"),
        "application/mcp-server-card+json"
    );
    assert_eq!(canonical.json(), card);
    let catalog = get_public(&r, "/.well-known/ai-catalog.json").await.json();
    assert_eq!(
        catalog["entries"][0]["url"],
        "https://inst.test/mcp/server-card"
    );

    // The OpenAPI document and the /api/meta Link header advertise the endpoint.
    let api = get_public(&r, "/api/openapi.json").await.json();
    assert_eq!(api["x-mcp"]["url"], "https://inst.test/mcp");
    assert_eq!(api["x-mcp"]["transport"], "streamable-http");
    let meta = send(
        &r,
        Request::get("/api/meta")
            .header("host", HOST)
            .header("authorization", "Bearer dev-agent")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let link = meta.header("link");
    assert!(
        link.contains("<http://inst.test/mcp>; rel=\"mcp\""),
        "{link}"
    );
    assert!(link.contains("server-card.json>; rel=\"mcp-server-card\""));
}

#[tokio::test]
async fn the_public_url_setting_wins_over_the_host_header() {
    let r = router_with(McpConfig {
        public_url: Some("https://acme.example.com".into()),
        ..McpConfig::default()
    });
    let card = get_public(&r, "/.well-known/mcp/server-card.json")
        .await
        .json();
    assert_eq!(card["remotes"][0]["url"], "https://acme.example.com/mcp");
    let none = post_raw(&r, None, None, "{}".into(), &[]).await;
    assert!(
        none.header("www-authenticate")
            .contains("https://acme.example.com/.well-known/oauth-protected-resource")
    );
}

// ---- Golden pins of the anonymous documents (S1a-0 of the branding work) -------------------------

/// What an instance with no brand row sends to a client that has no token, and the answer to
/// `initialize`: the protected-resource documents, the server card (at both of its addresses), the
/// catalogue, the authorization server's metadata and the MCP `initialize` result, on an instance
/// without an OAuth server (`dev`) and on one with it (`auth`). The host is `inst.test`, the
/// protocol https, and the version of this build is written `<CORE_VERSION>` before hashing.
#[tokio::test]
async fn pins_the_anonymous_documents_and_initialize_as_an_instance_with_no_brand_sends_them() {
    use crate::pin;
    let mut now = Vec::new();
    for inst in pin::instances().await {
        now.extend(document_table(&inst).await);
    }
    pin::check("DOCUMENT_PINS", DOCUMENT_PINS, &now);
}

/// The rows of `DOCUMENT_PINS` for one instance: the `initialize` result and the six anonymous
/// documents. (With a brand row in the store the documents that name nothing are held to the same
/// table by `with_a_brand_row_the_documents_that_name_nothing_are_what_they_were`; `initialize` and
/// the documents that name the instance read the row from slice S3 on and are held to the branded
/// words, member by member, in `brand_docs_tests.rs`.)
pub(crate) async fn document_table(inst: &crate::pin::Instance) -> Vec<(String, String)> {
    use crate::pin;
    let mut now = Vec::new();
    let (_, init) = initialize(&inst.router, &inst.token, "2025-11-25").await;
    now.push((
        format!("{}/initialize", inst.name),
        pin::sha(&pin::unversioned(&init.to_string())),
    ));
    for (name, path) in [
        (
            "protected_resource",
            "/.well-known/oauth-protected-resource",
        ),
        (
            "protected_resource_mcp",
            "/.well-known/oauth-protected-resource/mcp",
        ),
        (
            "server_card_well_known",
            "/.well-known/mcp/server-card.json",
        ),
        ("server_card", "/mcp/server-card"),
        ("ai_catalog", "/.well-known/ai-catalog.json"),
        (
            "authorization_server",
            "/.well-known/oauth-authorization-server",
        ),
    ] {
        now.push((
            format!("{}/{name}", inst.name),
            pin::sha(&pin::document(&inst.router, path).await),
        ));
    }
    now
}

/// With a brand row in the store, the documents that name nothing of the instance are what they
/// were, byte for byte: the catalogue (it has no human field and never asks the reader) and the
/// refusal that an instance without an OAuth server sends for the authorization server's metadata.
/// The other rows of the table are what slice S3 changes on purpose: with a row, `initialize` and
/// the server card carry the name, the protected-resource documents carry the name and lose their
/// link, and the metadata of the authorization server carries no name and only loses its link;
/// `brand_docs_tests.rs` holds each of those differences, member by member, against the same
/// documents without the row. (Until S3 this test held every row of the table to its digest: the
/// surfaces did not read the row yet.)
#[tokio::test]
async fn with_a_brand_row_the_documents_that_name_nothing_are_what_they_were() {
    use crate::pin;
    const UNMOVED: [&str; 3] = [
        "dev/ai_catalog",
        "dev/authorization_server",
        "auth/ai_catalog",
    ];
    let mut now = Vec::new();
    for inst in pin::instances().await {
        crate::brand_row_tests::set_brand(&inst.app);
        now.extend(document_table(&inst).await);
    }
    now.retain(|(name, _)| UNMOVED.contains(&name.as_str()));
    let pinned: Vec<(&str, &str)> = DOCUMENT_PINS
        .iter()
        .copied()
        .filter(|(name, _)| UNMOVED.contains(name))
        .collect();
    pin::check("DOCUMENT_PINS_UNMOVED", &pinned, &now);
}

// Printed by `OBOP_PRINT_PINS=1` on origin/main 12a59a79 and pasted here. Again on
// `feat/approvals-inbox` (D97, 2026-11-17), on purpose: the two `initialize` rows, whose
// instructions now say that a person decides on the Approvals page and that plan__get tells the
// agent what became of its plan.
// Again on 2026-12-25, on purpose: the two `initialize` rows, whose instructions say that a mask
// token is put back only in a call that changes records.
#[rustfmt::skip]
pub(crate) const DOCUMENT_PINS: &[(&str, &str)] = &[
    ("dev/initialize", "9313a174e721c80e5e921dbef0857163b8746110b3de5ecba6895fc63974859a"),
    ("dev/protected_resource", "e3e57b571ff64b0181b39e754bfb08de13fd750617d8ddac25c5c27802695f7d"),
    ("dev/protected_resource_mcp", "926657cda56f9be9a4b624ab9bac92342d9a517a269790fa85048c69d327091f"),
    ("dev/server_card_well_known", "5250a8129ea0a45f48397d565a091ece41bfe9ef556f5d9c7e2c48657b1a40b6"),
    ("dev/server_card", "c34818d586218d5ae34764d7051d44aea7290bf336d99840436a8921c0aa7772"),
    ("dev/ai_catalog", "d109573687505810bfb7f85dec1a83df3468e2a893bf1fd8d926ccc23ee342d1"),
    ("dev/authorization_server", "1a2b1763741896338d5e9c00d0d87022021e95588f0d6cb49fc954ba87f1acbf"),
    ("auth/initialize", "9313a174e721c80e5e921dbef0857163b8746110b3de5ecba6895fc63974859a"),
    ("auth/protected_resource", "d7db74c6cf3b25a26eea951a1be0e93df1327fec0702cc89fc6507e84a5b2e90"),
    ("auth/protected_resource_mcp", "9691f5d13e591152c01115d55b42eeafd99f2ebec921ecb7498358d1f8c322e6"),
    ("auth/server_card_well_known", "4d2e0e2a45e427581785d30b719aae7536949437a50f43049ebba18489f5e2fe"),
    ("auth/server_card", "87f0718ee73335a3671a538d90717150a8fc963bc96e54139f72c0a6daaf5bc1"),
    ("auth/ai_catalog", "d109573687505810bfb7f85dec1a83df3468e2a893bf1fd8d926ccc23ee342d1"),
    ("auth/authorization_server", "10b2cd971816fd42215e16b9bdc96cf35b78e78e9c5f2adb79b8f04f5808ac55"),
];

/// `initialize` names the server `obop` (as its name and as its title), with the version of this
/// build: the literals an instance with no brand row sends, read from the result. (The result as a
/// whole, instructions included, is hashed in `pins_the_anonymous_documents_and_initialize_...`.)
#[tokio::test]
async fn pins_the_server_name_of_initialize() {
    let r = router();
    let (_, init) = initialize(&r, "dev-agent", "2025-11-25").await;
    assert_eq!(
        init["result"]["serverInfo"],
        json!({"name": "obop", "title": "obop", "version": obop_types::CORE_VERSION}),
        "the server is described by a name, a title and a version"
    );
}

/// `/api/brand/logo.svg` with no brand row, in the layout with the API alone (the back office and
/// public site layouts are pinned in `public_site_tests`). Slice S1b added the route, a literal
/// `GET` route (`HEAD` comes with it), and moved these rows on purpose; the first commit of the work
/// held the answers of the path while no route owned it:
///
/// - `GET`: the generic command route (`/api/{model}/{command}`) matches the path for a `POST` only,
///   so a `GET` was refused with `405` and `Allow: POST` (digest 75580546...); it is now the `404`
///   JSON of an unknown path of the API (digest fd0f798e...), since there is no brand row (a `200`
///   with the logo when there is one, `brand_http_tests`).
/// - `POST` with no token was a `401` (31f8cb6f...) and with a token the `404` of a command that
///   does not exist (23fee73b...); both are now the `405` of the route that owns the path, with
///   `Allow: GET,HEAD` and no body (39252dd2...). A `POST` no longer reaches the command route.
#[tokio::test]
async fn pins_what_the_logo_address_answers_with_no_brand_in_the_api_layout() {
    use crate::pin;
    let r = router();
    let mut now = Vec::new();
    for (name, method, token) in [
        ("api_only/get", "GET", None),
        ("api_only/post", "POST", None),
        ("api_only/post_with_token", "POST", Some("dev-admin")),
    ] {
        now.push((
            name.to_string(),
            pin::sha(&pin::exchange_as(&r, method, "/api/brand/logo.svg", token).await),
        ));
    }
    pin::check("LOGO_ADDRESS_API_PINS", LOGO_ADDRESS_API_PINS, &now);
}

// Printed by `OBOP_PRINT_PINS=1` on origin/main 12a59a79 and pasted here; the three rows were
// printed again on the branch of slice S1b (the route exists, no brand row), the digests they had are
// in the comment above.
#[rustfmt::skip]
const LOGO_ADDRESS_API_PINS: &[(&str, &str)] = &[
    ("api_only/get", "fd0f798e1d7f498e3d2d38a0c65f7cfbf2875753e6387a380404fdc9f0ca69b4"),
    ("api_only/post", "39252dd2a34eca81eb92a358f89d76949b1d25f4060f41e7ee88ab4477df73e1"),
    ("api_only/post_with_token", "39252dd2a34eca81eb92a358f89d76949b1d25f4060f41e7ee88ab4477df73e1"),
];

#[tokio::test]
async fn person_only_ai_commands_are_not_listed_to_an_agent_token() {
    let r = router();
    for (token, listed) in [("dev-agent", false), ("dev-admin", true)] {
        let sid = session(&r, token).await;
        let names: Vec<String> = tools_of(&r, token, &sid)
            .await
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        // autonomy_set also needs platform.admin, which the dev tokens do not hold.
        for n in ["ai__send", "ai__stop", "ai__status", "ai__autonomy_get"] {
            assert_eq!(names.iter().any(|x| x == n), listed, "{token}: {n}");
        }
        assert!(!names.iter().any(|x| x == "ai__autonomy_set"), "{token}");
    }
}

/// B6 of the wave-2 review of the agent (audit API6): `tools/list` shows a person the three chat
/// commands that are written by hand with the fields their handlers take (`obop_commands::shapes`,
/// the table the OpenAPI document reads too) and says they are for a person, not the generic text
/// of the model engine ("needs human approval", "a status field only moves through its action").
#[tokio::test]
async fn the_chat_tools_of_a_person_list_what_their_handlers_take() {
    use std::collections::BTreeSet;
    let r = router();
    let sid = session(&r, "dev-admin").await;
    let tools = tools_of(&r, "dev-admin", &sid).await;
    let tool = |name: &str| -> J {
        tools
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("no tool {name}"))
            .clone()
    };
    let keys = |t: &J| -> BTreeSet<String> {
        t["inputSchema"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect()
    };
    let set =
        |names: &[&str]| -> BTreeSet<String> { names.iter().map(|s| s.to_string()).collect() };
    let create = tool("ai_session__create");
    let update = tool("ai_session__update");
    let delete = tool("ai_session__delete");
    assert_eq!(keys(&create), set(&["title"]), "{create}");
    assert!(create["inputSchema"]["required"].is_null(), "{create}");
    assert_eq!(keys(&update), set(&["id", "title", "archived"]), "{update}");
    assert_eq!(update["inputSchema"]["required"], json!(["id"]), "{update}");
    assert_eq!(keys(&delete), set(&["id"]), "{delete}");
    for t in [&create, &update, &delete] {
        let d = t["description"].as_str().unwrap();
        assert!(d.contains("a person only"), "{d}");
        for generic in ["Needs human approval", "A status field only moves"] {
            assert!(!d.contains(generic), "{d}");
        }
    }
    // Every row of the table is what the tool says.
    for s in obop_commands::shapes::SHAPES {
        let t = tool(&format!("{}__{}", s.model, s.command));
        assert_eq!(t["description"], s.summary, "{}", s.command);
        let want: BTreeSet<String> = s.takes.iter().map(|k| k.to_string()).collect();
        assert_eq!(keys(&t), want, "{}", s.command);
        for (field, fewest, most) in s.lengths {
            let p = &t["inputSchema"]["properties"][*field];
            assert_eq!(p["maxLength"], json!(most), "{}.{field}: {p}", s.command);
            if *fewest > 0 {
                assert_eq!(p["minLength"], json!(fewest), "{}.{field}: {p}", s.command);
            } else {
                assert!(p["minLength"].is_null(), "{}.{field}: {p}", s.command);
            }
        }
    }
    assert_eq!(
        create["inputSchema"]["properties"]["title"]["maxLength"],
        120
    );
}
