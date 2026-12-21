//! D103 over REST, MCP, OpenAPI and the CLI: `bulk_upsert` and `bulk_delete` on a real model of the
//! built-in modules (`product`, written by `product.manager`, with the unique field `sku`). Named
//! acceptance tests: `rest_*`, `mcp_*`, `cli_*`, `openapi_*`.

use crate::mfa_tests::{post, rig, send, token};
use serde_json::{Value as J, json};

async fn root_token(rig: &crate::mfa_tests::Rig) -> String {
    rig.auth
        .create_user(
            "rootbw",
            crate::mfa_tests::PW,
            &["platform.admin".to_string()],
        )
        .unwrap();
    token(&rig.r, "rootbw").await
}

fn products(n: usize, tag: &str) -> J {
    J::Array(
        (0..n)
            .map(|i| json!({"sku": format!("{tag}-{i}"), "name": format!("{tag} product {i}")}))
            .collect(),
    )
}

async fn product_count(r: &axum::Router, t: &str) -> usize {
    let (s, b) = post(r, Some(t), "/api/product/search", json!({"limit": 1})).await;
    assert_eq!(s, 200, "{b}");
    b["value"]["total"].as_u64().unwrap() as usize
}

#[tokio::test]
async fn rest_bulk_upsert_and_bulk_delete() {
    let rig = rig(false);
    let r = &rig.r;
    let root = root_token(&rig).await;
    let before = product_count(r, &root).await;

    // Created, then the same call again: nothing changes and nothing is written.
    let call = json!({"key": ["sku"], "rows": products(3, "up"), "idempotency_key": "up-1"});
    let (s, b) = post(r, Some(&root), "/api/product/bulk_upsert", call.clone()).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(
        (
            b["value"]["created"].clone(),
            b["value"]["updated"].clone(),
            b["value"]["unchanged"].clone()
        ),
        (json!(3), json!(0), json!(0)),
        "{b}"
    );
    assert_eq!(
        b["value"]["outcomes"],
        json!(["created", "created", "created"])
    );
    assert!(b["value"]["batch_id"].is_string());
    let ids: Vec<String> = b["value"]["ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i.as_str().unwrap().to_string())
        .collect();
    assert_eq!(product_count(r, &root).await, before + 3);
    let (_, again) = post(r, Some(&root), "/api/product/bulk_upsert", call).await;
    assert_eq!(again["value"]["replayed"], true);
    assert_eq!(again["value"]["ids"], b["value"]["ids"]);
    // Without the batch key the rows are found by their key and hold what is stored.
    let (_, same) = post(
        r,
        Some(&root),
        "/api/product/bulk_upsert",
        json!({"key": ["sku"], "rows": products(3, "up")}),
    )
    .await;
    assert_eq!(same["value"]["unchanged"], 3, "{same}");
    // One row changes, one is new.
    let (s, b) = post(
        r,
        Some(&root),
        "/api/product/bulk_upsert",
        json!({"key": "sku", "rows": [
            {"sku": "up-1", "name": "Renamed"},
            {"sku": "up-9", "name": "Fresh"}
        ]}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["value"]["outcomes"], json!(["updated", "created"]));
    let (s, b) = post(
        r,
        Some(&root),
        "/api/product/bulk_upsert",
        json!({"key": ["sku"], "rows": [{"sku": "up-2", "name": "Fine"}, {"sku": "up-3"}]}),
    )
    .await;
    // A row that creates is held to what a create requires, and the call is refused whole.
    assert_eq!(s, 400, "{b}");
    assert!(b["error"].as_str().unwrap().contains("row 2"), "{b}");
    // By id: an unknown id is refused and nothing is created.
    let (s, b) = post(
        r,
        Some(&root),
        "/api/product/bulk_upsert",
        json!({"rows": [{"id": uuid::Uuid::now_v7().to_string(), "name": "Ghost"}]}),
    )
    .await;
    assert_eq!(s, 400, "{b}");
    assert!(b["error"].as_str().unwrap().contains("row 1"), "{b}");
    // A file or image cell is not accepted.
    let (s, b) = post(
        r,
        Some(&root),
        "/api/product/bulk_upsert",
        json!({"key": ["sku"], "rows": [{"sku": "up-0", "image": "abc"}]}),
    )
    .await;
    assert_eq!(s, 400, "{b}");
    assert!(
        b["error"].as_str().unwrap().contains("product.image"),
        "{b}"
    );
    // Who may: nobody without a token, and a person without the write group does not see it.
    assert_eq!(
        post(r, None, "/api/product/bulk_upsert", json!({"rows": []}))
            .await
            .0,
        401
    );
    let ada = token(r, "ada").await;
    assert_eq!(
        post(
            r,
            Some(&ada),
            "/api/product/bulk_upsert",
            json!({"rows": []})
        )
        .await
        .0,
        404
    );
    assert_eq!(
        post(
            r,
            Some(&ada),
            "/api/product/bulk_delete",
            json!({"ids": []})
        )
        .await
        .0,
        404
    );

    // Delete by id and by key; a record that is not there is counted, not refused.
    let (s, b) = post(
        r,
        Some(&root),
        "/api/product/bulk_delete",
        json!({"ids": [ids[0], uuid::Uuid::now_v7().to_string()]}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(
        (b["value"]["deleted"].clone(), b["value"]["missing"].clone()),
        (json!(1), json!(1)),
        "{b}"
    );
    let (s, b) = post(
        r,
        Some(&root),
        "/api/product/bulk_delete",
        json!({"key": ["sku"], "rows": [{"sku": "up-1"}, {"sku": "up-9"}, {"sku": "nope"}]}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(
        b["value"]["outcomes"],
        json!(["deleted", "deleted", "missing"])
    );
    // The audit entries: one for every record written or deleted, never a value.
    let (_, ev) = post(
        r,
        Some(&root),
        "/api/security_event/list",
        json!({"limit": 200}),
    )
    .await;
    let kinds: Vec<&str> = ev["value"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["kind"].as_str())
        .filter(|k| k.starts_with("record_bulk_"))
        .collect();
    assert!(kinds.contains(&"record_bulk_created"), "{kinds:?}");
    assert!(kinds.contains(&"record_bulk_updated"), "{kinds:?}");
    assert!(kinds.contains(&"record_bulk_deleted"), "{kinds:?}");
    assert!(!ev.to_string().contains("Renamed"), "no value in the log");
}

#[tokio::test]
async fn rest_agents_only_propose_bulk_delete_and_may_upsert_with_the_scope_of_create() {
    let rig = rig(false);
    let r = &rig.r;
    let root = root_token(&rig).await;
    let (_, b) = post(
        r,
        Some(&root),
        "/api/auth/agent-token",
        json!({"scopes": ["product.manager", "product.user"]}),
    )
    .await;
    let agent = b["token"].as_str().unwrap().to_string();
    let (s, b) = post(
        r,
        Some(&agent),
        "/api/product/bulk_upsert",
        json!({"key": ["sku"], "rows": products(2, "ag")}),
    )
    .await;
    assert_eq!((s, b["value"]["created"].clone()), (200, json!(2)), "{b}");
    let ids = b["value"]["ids"].clone();
    let before = product_count(r, &root).await;
    let (s, b) = post(
        r,
        Some(&agent),
        "/api/product/bulk_delete",
        json!({"ids": ids}),
    )
    .await;
    assert_eq!((s, &b["approval_required"]), (202, &json!(true)), "{b}");
    assert_eq!(product_count(r, &root).await, before, "nothing was deleted");
}

#[tokio::test]
async fn mcp_lists_and_runs_the_bulk_tools() {
    let app = crate::app::App::new();
    app.seed_demo();
    let admin = obop_commands::Principal::user("root", &["platform.admin"]);
    let tools = obop_mcp::schema::tools(&app.dispatcher, &admin);
    let find = |n: &str| {
        tools
            .iter()
            .find(|t| t["name"] == n)
            .unwrap_or_else(|| panic!("no tool {n}"))
    };
    let up = find("product__bulk_upsert");
    let props = &up["inputSchema"]["properties"];
    for k in ["rows", "csv", "key", "mode", "dry_run", "idempotency_key"] {
        assert!(props[k].is_object(), "{k}");
    }
    assert_eq!(props["rows"]["maxItems"], 1000);
    assert!(
        props["key"]["description"]
            .as_str()
            .unwrap()
            .contains("sku"),
        "the unique fields are named"
    );
    assert!(props["rows"]["items"]["properties"]["id"].is_object());
    assert_eq!(up["annotations"]["destructiveHint"], false);
    assert_eq!(up["annotations"]["idempotentHint"], true);
    let del = find("product__bulk_delete");
    for k in ["ids", "rows", "key", "mode", "dry_run", "idempotency_key"] {
        assert!(del["inputSchema"]["properties"][k].is_object(), "{k}");
    }
    assert_eq!(del["annotations"]["destructiveHint"], true);
    assert!(
        del["description"]
            .as_str()
            .unwrap()
            .contains("Needs human approval"),
        "{}",
        del["description"]
    );
    // A person who cannot write sees neither tool.
    let reader = obop_commands::Principal::user("x", &["product.user"]);
    assert!(
        !obop_mcp::schema::tools(&app.dispatcher, &reader)
            .iter()
            .any(|t| t["name"].as_str().unwrap().contains("__bulk_upsert")
                || t["name"].as_str().unwrap().contains("__bulk_delete"))
    );
    // And one runs.
    let mut v = obop_mcp::Session::new();
    let call = |name: &str, args: J| {
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
               "params": {"name": name, "arguments": args}})
        .to_string()
    };
    let out = obop_mcp::handle(
        &app.dispatcher,
        &admin,
        &mut v,
        &call(
            "product__bulk_upsert",
            json!({"key": ["sku"], "rows": products(2, "mcp")}),
        ),
    )
    .unwrap();
    let out: J = serde_json::from_str(&out).unwrap();
    let text = out["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("\"created\":2") || text.contains("\"created\": 2"),
        "{text}"
    );
    let out = obop_mcp::handle(
        &app.dispatcher,
        &admin,
        &mut v,
        &call(
            "product__bulk_upsert",
            json!({"key": ["sku"], "rows": products(2, "mcp")}),
        ),
    )
    .unwrap();
    let out: J = serde_json::from_str(&out).unwrap();
    let text = out["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("\"unchanged\":2") || text.contains("\"unchanged\": 2"),
        "{text}"
    );
}

#[tokio::test]
async fn openapi_describes_the_two_commands() {
    let rig = rig(false);
    let r = &rig.r;
    let root = root_token(&rig).await;
    let (s, doc) = send(r, "GET", Some(&root), "/api/openapi.json", json!({})).await;
    assert_eq!(s, 200);
    let up = &doc["paths"]["/api/product/bulk_upsert"]["post"];
    assert!(up.is_object());
    let body = &up["requestBody"]["content"]["application/json"]["schema"]["properties"];
    assert_eq!(body["rows"]["maxItems"], 1000);
    assert!(body["key"]["description"].as_str().unwrap().contains("sku"));
    assert!(body["rows"]["items"]["properties"]["id"].is_object());
    assert!(
        body["rows"]["items"]["properties"].get("image").is_none(),
        "a blob is not a cell of a row"
    );
    let del = &doc["paths"]["/api/product/bulk_delete"]["post"];
    assert!(del.is_object());
    assert_eq!(
        del["requestBody"]["content"]["application/json"]["schema"]["properties"]["ids"]["maxItems"],
        1000
    );
    // The paths exist for the models the caller may write, and not for a person who cannot.
    let ada = token(r, "ada").await;
    let (_, doc) = send(r, "GET", Some(&ada), "/api/openapi.json", json!({})).await;
    assert!(doc["paths"]["/api/product/bulk_upsert"].is_null());
    let kinds = doc["paths"]["/api/security_event/list"].to_string();
    let _ = kinds;
}

#[test]
fn cli_upsert_and_bulk_delete() {
    let _guard = obop_storage::testing::TempPath::dir("obop-upsert-cli");
    let dir = _guard.path().to_path_buf();
    let path = |n: &str| dir.join(n).to_str().unwrap().to_string();
    let db = format!("sqlite://{}", path("cli.db"));
    let o = crate::Opts {
        db: Some(db.clone()),
        token: None,
        demo: false,
        dev_auth: true,
        public_site: false,
        trust_proxy: false,
        admin_prefix: "/admin".into(),
        build: crate::Build::stock(),
    };
    let count = || {
        obop_storage::open(&db)
            .unwrap()
            .count("product")
            .unwrap_or(0)
    };
    let up = |file: &str, by: Option<&str>, mode: Option<&str>, dry: bool, key: Option<&str>| {
        crate::bulk_cmd::upsert(
            &o,
            &crate::bulk_cmd::Args {
                model: "product",
                file,
                by,
                mode,
                dry_run: dry,
                key,
            },
        )
    };
    let del = |file: &str, by: Option<&str>, mode: Option<&str>, dry: bool| {
        crate::bulk_cmd::delete(
            &o,
            &crate::bulk_cmd::Args {
                model: "product",
                file,
                by,
                mode,
                dry_run: dry,
                key: None,
            },
        )
    };
    let csv = path("p.csv");
    std::fs::write(&csv, "sku,name\nC-1,One\nC-2,Two\n").unwrap();
    assert!(up(&csv, Some("sku"), None, true, None).is_ok());
    let start = count();
    assert!(up(&csv, Some("sku"), None, true, None).is_ok());
    assert_eq!(count(), start, "a dry run writes nothing");
    assert!(up(&csv, Some("sku"), None, false, Some("cli-1")).is_ok());
    assert_eq!(count(), start + 2);
    // The same file again finds its rows by key and changes nothing.
    assert!(up(&csv, Some("sku"), None, false, None).is_ok());
    assert_eq!(count(), start + 2);
    // A JSON file; a bad row fails the whole call.
    let json_file = path("p.json");
    std::fs::write(
        &json_file,
        r#"[{"sku":"C-1","name":"Renamed"},{"sku":"C-3","name":"Three"}]"#,
    )
    .unwrap();
    assert!(up(&json_file, Some("sku"), None, false, None).is_ok());
    assert_eq!(count(), start + 3);
    let bad = path("bad.json");
    std::fs::write(
        &bad,
        r#"[{"sku":"C-4","name":"Four"},{"sku":"C-5","qty":"x"}]"#,
    )
    .unwrap();
    assert!(up(&bad, Some("sku"), None, false, None).is_err());
    assert_eq!(count(), start + 3);
    // By id (the default) refuses an unknown id.
    let ghost = path("ghost.json");
    std::fs::write(&ghost, r#"[{"id":"nothing","name":"Ghost"}]"#).unwrap();
    assert!(up(&ghost, None, None, false, None).is_err());
    assert_eq!(count(), start + 3);
    assert!(up(&path("missing.csv"), None, None, false, None).is_err());

    // Delete by key from a JSON file of keys, then by id from a text file.
    let keys = path("keys.json");
    std::fs::write(&keys, r#"[{"sku":"C-1"},{"sku":"C-9"}]"#).unwrap();
    assert!(del(&keys, Some("sku"), None, true).is_ok());
    assert_eq!(count(), start + 3, "a dry run deletes nothing");
    assert!(del(&keys, Some("sku"), None, false).is_ok());
    assert_eq!(count(), start + 2);
    let b = obop_storage::open(&db).unwrap();
    let ids: Vec<String> = b
        .list("product")
        .unwrap()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let idfile = path("ids.txt");
    std::fs::write(&idfile, ids.join("\n") + "\n\n").unwrap();
    assert!(del(&idfile, None, None, false).is_ok());
    assert_eq!(count(), 0);
    // Again: the records are gone, which is not an error.
    assert!(del(&idfile, None, None, false).is_ok());
}
