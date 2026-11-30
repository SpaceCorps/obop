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
    router(
        HttpState::with_mcp(d, Arc::new(Tokens), crate::mcp::McpConfig::default()),
        None,
    )
}

async fn post(r: &Router, token: &str, accept: &str, body: J) -> (StatusCode, HeaderMap, Vec<u8>) {
    let req = HttpRequest::builder()
        .method("POST")
        .uri("/api/st_item/search")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("accept", accept)
        .body(Body::from(body.to_string()))
        .unwrap();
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
