use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use serde_json::{Value as J, json};
use tower::ServiceExt;

/// An app on a fresh in-memory database with real authentication (cheap hashing).
fn real() -> (axum::Router, Arc<Auth>) {
    let app = App::new();
    app.seed_demo();
    let auth = Arc::new(Auth::with_test_params(app.store.backend()));
    auth.create_user("ada", "correct horse battery", &app.all_groups())
        .unwrap();
    auth.create_user(
        "sam",
        "another long password",
        &["base.user".to_string(), "crm.user".to_string()],
    )
    .unwrap();
    (
        obop_http::router(
            obop_http::HttpState::new(app.dispatcher.clone(), auth.clone()),
            None,
        ),
        auth,
    )
}

fn dev() -> axum::Router {
    let app = App::new();
    app.seed_demo();
    obop_http::router(
        obop_http::HttpState::new(app.dispatcher.clone(), Arc::new(app::dev_auth(&app))),
        None,
    )
}

async fn post(r: &axum::Router, token: Option<&str>, path: &str, body: J) -> (u16, J) {
    let mut req = Request::post(path).header("content-type", "application/json");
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

async fn login(r: &axum::Router, user: &str, pw: &str) -> String {
    let (s, b) = post(
        r,
        None,
        "/api/auth/login",
        json!({"username": user, "password": pw}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    b["token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn demo_records_get_their_sequence_numbers() {
    let r = dev();
    let (s, b) = post(&r, Some("dev-admin"), "/api/sale_order/list", json!({})).await;
    assert_eq!(s, 200, "{b}");
    let rows = b["value"].as_array().unwrap();
    assert!(!rows.is_empty());
    for row in rows {
        assert!(
            row["number"].as_str().is_some_and(|n| n.starts_with("SO-")),
            "a seeded order has no number: {row}"
        );
    }
}

#[tokio::test]
async fn no_token_or_bad_login_is_rejected() {
    let (r, _) = real();
    assert_eq!(post(&r, None, "/api/party/list", json!({})).await.0, 401);
    assert_eq!(
        post(&r, Some("obop_forged"), "/api/party/list", json!({}))
            .await
            .0,
        401
    );
    assert_eq!(
        post(
            &r,
            None,
            "/api/auth/login",
            json!({"username": "ada", "password": "wrong"})
        )
        .await
        .0,
        401
    );
    // Dev tokens are not accepted by the real authenticator.
    assert_eq!(
        post(&r, Some("dev-admin"), "/api/party/list", json!({}))
            .await
            .0,
        401
    );
}

#[tokio::test]
async fn human_signs_in_issues_agent_token_and_agent_is_masked() {
    let (r, _) = real();
    let human = login(&r, "ada", "correct horse battery").await;
    let (s, b) = post(&r, Some(&human), "/api/party/list", json!({})).await;
    assert_eq!(s, 200);
    assert_eq!(b["value"][0]["name"], "Ada Example");

    // Scopes must be groups the human holds.
    let (s, _) = post(
        &r,
        Some(&human),
        "/api/auth/agent-token",
        json!({"scopes": ["nonexistent.group"]}),
    )
    .await;
    assert_eq!(s, 400);
    let (s, b) = post(
        &r,
        Some(&human),
        "/api/auth/agent-token",
        json!({"scopes": ["base.user"], "label": "bot"}),
    )
    .await;
    assert_eq!(s, 200);
    let agent = b["token"].as_str().unwrap().to_string();

    let (_, b) = post(&r, Some(&agent), "/api/party/list", json!({})).await;
    assert!(b["value"][0]["name"].as_str().unwrap().starts_with("NAME_"));
    assert_eq!(b["denied"], json!(["party.tax_id"]));
    // The agent's scope is base.user only: sales is out of reach even though ada holds it.
    assert_eq!(
        post(&r, Some(&agent), "/api/sale_order/list", json!({}))
            .await
            .0,
        404
    );
    // An agent cannot mint tokens.
    assert_eq!(
        post(
            &r,
            Some(&agent),
            "/api/auth/agent-token",
            json!({"scopes": ["base.user"]})
        )
        .await
        .0,
        400
    );
}

#[tokio::test]
async fn groups_limit_what_a_user_can_do() {
    let (r, _) = real();
    let sam = login(&r, "sam", "another long password").await;
    assert_eq!(
        post(&r, Some(&sam), "/api/lead/list", json!({})).await.0,
        200
    );
    assert_eq!(
        post(&r, Some(&sam), "/api/invoice/list", json!({})).await.0,
        404
    );
}

#[tokio::test]
async fn dev_auth_agent_is_masked_and_approval_gated() {
    let r = dev();
    let (_, body) = post(&r, Some("dev-agent"), "/api/party/list", json!({})).await;
    let id = body["value"][0]["id"].as_str().unwrap().to_string();
    let (s, body) = post(&r, Some("dev-agent"), "/api/party/erase", json!({"id": id})).await;
    assert_eq!(s, 202);
    let plan = body["plan_id"].as_str().unwrap().to_string();
    assert_eq!(
        post(
            &r,
            Some("dev-agent"),
            &format!("/api/approve/{plan}"),
            json!({})
        )
        .await
        .0,
        404
    );
    assert_eq!(
        post(
            &r,
            Some("dev-admin"),
            &format!("/api/approve/{plan}"),
            json!({})
        )
        .await
        .0,
        200
    );
}

#[tokio::test]
async fn hidden_commands_look_unknown() {
    let r = dev();
    let (a, _) = post(&r, Some("dev-sales"), "/api/invoice/list", json!({})).await;
    let (b, _) = post(&r, Some("dev-sales"), "/api/nothing/list", json!({})).await;
    assert_eq!((a, b), (404, 404));
}

#[test]
fn mcp_lists_and_calls_tools() {
    let app = App::new();
    app.seed_demo();
    let p = app::dev_principal("dev-agent", &app).unwrap();
    let mut v = obop_mcp::Session::new();
    let list = obop_mcp::handle(
        &app.dispatcher,
        &p,
        &mut v,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
    )
    .unwrap();
    let list: J = serde_json::from_str(&list).unwrap();
    let names: Vec<_> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"party__get") && names.contains(&"invoice__post"));
    let call = obop_mcp::handle(&app.dispatcher, &p, &mut v, r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"party__list","arguments":{}}}"#).unwrap();
    let call: J = serde_json::from_str(&call).unwrap();
    let text = call["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("NAME_") && !text.contains("Ada Example") && text.contains("party.tax_id")
    );
    assert!(
        obop_mcp::handle(
            &app.dispatcher,
            &p,
            &mut v,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        )
        .is_none()
    );
}

#[tokio::test]
async fn admin_installs_a_module_over_rest_and_it_appears_everywhere() {
    let (r, auth) = real();
    auth.create_user(
        "root",
        "an admin password!",
        &["platform.admin".to_string()],
    )
    .unwrap();
    let admin = login(&r, "root", "an admin password!").await;
    let sam = login(&r, "sam", "another long password").await;

    // A non-admin cannot even see the command.
    assert_eq!(
        post(&r, Some(&sam), "/api/marketplace_listing/list", json!({}))
            .await
            .0,
        404
    );
    let (s, b) = post(&r, Some(&admin), "/api/marketplace_listing/list", json!({})).await;
    assert_eq!(s, 200);
    assert!(
        b["value"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["id"] == "fleet")
    );

    assert_eq!(
        post(&r, Some(&admin), "/api/fleet_vehicle/list", json!({}))
            .await
            .0,
        404
    );
    assert_eq!(
        post(
            &r,
            Some(&admin),
            "/api/marketplace_listing/install",
            json!({"id": "fleet"})
        )
        .await
        .0,
        200
    );
    let (s, b) = post(
        &r,
        Some(&admin),
        "/api/fleet_vehicle/create",
        json!({"plate": "KLM-42", "driver": "Dana Example", "state": "available"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let id = b["value"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        post(
            &r,
            Some(&admin),
            "/api/fleet_vehicle/dispatch",
            json!({"id": id})
        )
        .await
        .0,
        200
    );
    // sam holds no fleet group, so the new models are invisible to them.
    assert_eq!(
        post(&r, Some(&sam), "/api/fleet_vehicle/list", json!({}))
            .await
            .0,
        404
    );

    // An admin's agent token (scoped to platform.admin) can only propose an uninstall.
    let (_, b) = post(
        &r,
        Some(&admin),
        "/api/auth/agent-token",
        json!({"scopes": ["platform.admin"]}),
    )
    .await;
    let agent = b["token"].as_str().unwrap().to_string();
    assert_eq!(
        post(
            &r,
            Some(&agent),
            "/api/module/uninstall",
            json!({"id": "fleet"})
        )
        .await
        .0,
        202
    );
    assert_eq!(
        post(&r, Some(&admin), "/api/fleet_vehicle/list", json!({}))
            .await
            .0,
        200
    );
    assert_eq!(
        post(
            &r,
            Some(&admin),
            "/api/module/uninstall",
            json!({"id": "fleet"})
        )
        .await
        .0,
        200
    );
    assert_eq!(
        post(&r, Some(&admin), "/api/fleet_vehicle/list", json!({}))
            .await
            .0,
        404
    );
}

/// Regression: the PostgreSQL client panics when used on an async worker thread, which took
/// every deployed instance down on its first login. Needs `OBOP_TEST_POSTGRES_URL`.
#[tokio::test(flavor = "multi_thread")]
async fn postgres_backed_instance_serves_requests_inside_the_runtime() {
    let Ok(url) = std::env::var("OBOP_TEST_POSTGRES_URL") else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL");
        return;
    };
    let user = format!("pg{}@example.test", std::process::id());
    let router = tokio::task::spawn_blocking({
        let user = user.clone();
        move || {
            let app = App::with_store(obop_commands::Store::open(&url).unwrap());
            app.seed_demo();
            let auth = Arc::new(Auth::with_test_params(app.store.backend()));
            auth.create_user(&user, "correct horse battery", &app.all_groups())
                .unwrap();
            obop_http::router(
                obop_http::HttpState::new(app.dispatcher.clone(), auth),
                None,
            )
        }
    })
    .await
    .unwrap();
    let token = login(&router, &user, "correct horse battery").await;
    let (s, b) = post(&router, Some(&token), "/api/party/list", json!({})).await;
    assert_eq!(s, 200, "{b}");
    assert!(b["value"].as_array().is_some_and(|v| !v.is_empty()));
    // Dropping the PostgreSQL client also blocks, so drop it off the async threads too.
    tokio::task::spawn_blocking(move || drop(router))
        .await
        .unwrap();
}

#[tokio::test]
async fn meta_endpoint_describes_what_the_caller_can_see() {
    let (r, auth) = real();
    auth.create_user(
        "root",
        "an admin password!",
        &["platform.admin".to_string()],
    )
    .unwrap();
    let get = |token: String| {
        let r = r.clone();
        async move {
            let resp = r
                .oneshot(
                    Request::get("/api/meta")
                        .header("authorization", format!("Bearer {token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = resp.status().as_u16();
            (
                status,
                serde_json::from_slice::<J>(&resp.into_body().collect().await.unwrap().to_bytes())
                    .unwrap_or(J::Null),
            )
        }
    };
    assert_eq!(get("obop_forged".into()).await.0, 401);
    let sam = login(&r, "sam", "another long password").await;
    let (s, b) = get(sam).await;
    assert_eq!(s, 200);
    let ids: Vec<_> = b["modules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"crm") && ids.contains(&"base"));
    assert!(!ids.contains(&"invoicing"), "sam holds no invoicing group");
    let party = b["modules"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["models"].as_array().unwrap())
        .find(|m| m["name"] == "party")
        .unwrap();
    assert!(
        party["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "tax_id" && f["class"] == "financial")
    );
    let root = login(&r, "root", "an admin password!").await;
    let (_, b) = get(root).await;
    assert!(
        b["modules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == "platform"),
        "admins also get the customize models"
    );
}

async fn get_meta(r: &axum::Router, token: &str) -> J {
    let resp = r
        .clone()
        .oneshot(
            Request::get("/api/meta")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

/// The contract the UI builds on for D48 and D49: `can_delete`, the transition of each
/// action, the shape of `search`, implicit transitions over REST, delete and its errors.
#[tokio::test]
async fn workflow_governance_delete_and_search_over_rest() {
    let r = dev();
    let meta = get_meta(&r, "dev-sales").await;
    let models: Vec<&J> = meta["modules"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["models"].as_array().unwrap())
        .collect();
    let lead = models.iter().find(|m| m["name"] == "lead").unwrap();
    assert_eq!(lead["can_delete"], true);
    let action = |id: &str| {
        lead["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == id)
            .unwrap_or_else(|| panic!("no action {id}"))
            .clone()
    };
    let won = action("lead.mark_won");
    assert_eq!(
        (&won["field"], &won["from"], &won["to"]),
        (&json!("stage"), &J::Null, &json!("won"))
    );
    let q = action("lead.qualify");
    assert_eq!(
        (&q["field"], &q["from"], &q["to"], &q["needs_approval"]),
        (
            &json!("stage"),
            &json!("new"),
            &json!("qualified"),
            &json!(false)
        )
    );
    // The generated commands are not listed as actions.
    assert!(
        lead["actions"].as_array().unwrap().iter().all(|a| !a["id"]
            .as_str()
            .unwrap()
            .ends_with(".delete")
            && !a["id"].as_str().unwrap().ends_with(".search"))
    );
    // A principal that may not write cannot delete: the invoice is not even visible.
    assert!(models.iter().all(|m| m["name"] != "invoice"));

    // A kanban drag is `update` with the new stage; it follows the transitions.
    let (_, rows) = post(&r, Some("dev-sales"), "/api/lead/list", json!({})).await;
    let id = rows["value"][0]["id"].as_str().unwrap().to_string();
    let stage = rows["value"][0]["stage"].as_str().unwrap().to_string();
    assert_eq!(stage, "qualified");
    let (s, b) = post(
        &r,
        Some("dev-sales"),
        "/api/lead/update",
        json!({"id": id, "stage": "qualified", "title": "kept"}),
    )
    .await;
    assert_eq!(s, 200, "unchanged stage is not a transition: {b}");
    let (s, b) = post(
        &r,
        Some("dev-sales"),
        "/api/lead/update",
        json!({"id": id, "stage": "won"}),
    )
    .await;
    assert_eq!((s, &b["value"]["stage"]), (200, &json!("won")), "{b}");
    let (s, b) = post(
        &r,
        Some("dev-sales"),
        "/api/lead/create",
        json!({"title": "x", "stage": "won"}),
    )
    .await;
    assert_eq!(s, 400);
    assert!(
        b["error"].as_str().unwrap().contains("starts as \"new\""),
        "{b}"
    );
    let (s, b) = post(
        &r,
        Some("dev-sales"),
        "/api/lead/update",
        json!({"id": id, "stage": "zzz"}),
    )
    .await;
    assert_eq!(s, 400);
    assert!(
        b["error"]
            .as_str()
            .unwrap()
            .contains("one of: new, qualified, won, lost"),
        "{b}"
    );

    // An agent proposing an implicit post gets the usual 202 plan; an admin approves it.
    let (_, inv) = post(&r, Some("dev-admin"), "/api/invoice/list", json!({})).await;
    let inv_id = inv["value"][0]["id"].as_str().unwrap().to_string();
    let (s, b) = post(
        &r,
        Some("dev-agent"),
        "/api/invoice/update",
        json!({"id": inv_id, "state": "posted"}),
    )
    .await;
    assert_eq!(s, 202, "{b}");
    assert_eq!(b["approval_required"], true);
    let plan = b["plan_id"].as_str().unwrap().to_string();
    let (_, now) = post(
        &r,
        Some("dev-admin"),
        "/api/invoice/get",
        json!({"id": inv_id}),
    )
    .await;
    assert_eq!(now["value"]["state"], "draft");
    let (s, b) = post(
        &r,
        Some("dev-admin"),
        &format!("/api/approve/{plan}"),
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["value"]["state"], "posted");
    let number = b["value"]["number"].as_str().unwrap_or_default();
    assert!(
        number.starts_with("INV-") && number.ends_with("-00001"),
        "the post action ran: {b}"
    );

    // search: {rows, total}; list keeps returning a bare array.
    let (s, b) = post(
            &r,
            Some("dev-sales"),
            "/api/lead/search",
            json!({"filter": [{"field": "title", "op": "contains", "value": "KEP"}], "limit": 1, "order": [{"field": "title", "dir": "desc"}]}),
        )
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["value"]["total"], 1);
    assert_eq!(b["value"]["rows"].as_array().unwrap().len(), 1);
    let (_, l) = post(&r, Some("dev-sales"), "/api/lead/list", json!({"limit": 1})).await;
    assert!(l["value"].is_array());
    // The agent cannot filter on a masked field; the error is the unknown-field one.
    let (s, b) = post(
        &r,
        Some("dev-agent"),
        "/api/party/search",
        json!({"filter": [{"field": "email", "op": "eq", "value": "ada@example.test"}]}),
    )
    .await;
    assert_eq!(s, 400);
    assert_eq!(b["error"], "unknown field party.email");
    let (_, b2) = post(
        &r,
        Some("dev-agent"),
        "/api/party/search",
        json!({"filter": [{"field": "nonexistent", "op": "eq", "value": "x"}]}),
    )
    .await;
    assert_eq!(b2["error"], "unknown field party.nonexistent");

    // delete: referenced records are refused with the referrers named; an agent proposes.
    let (_, ps) = post(&r, Some("dev-admin"), "/api/party/list", json!({})).await;
    let pid = ps["value"][0]["id"].as_str().unwrap().to_string();
    let (s, b) = post(
        &r,
        Some("dev-admin"),
        "/api/party/delete",
        json!({"id": pid}),
    )
    .await;
    assert_eq!(s, 400);
    // The demo order and its draft invoice both name the party.
    let refusal = b["error"].as_str().unwrap();
    assert!(refusal.contains("still referenced by invoice (1)"), "{b}");
    assert!(refusal.contains("sale_order (1)"), "{b}");
    let (_, leads) = post(&r, Some("dev-admin"), "/api/lead/list", json!({})).await;
    let lead_id = leads["value"][0]["id"].as_str().unwrap().to_string();
    let (s, b) = post(
        &r,
        Some("dev-agent"),
        "/api/lead/delete",
        json!({"id": lead_id}),
    )
    .await;
    assert_eq!((s, &b["approval_required"]), (202, &json!(true)));
    let plan = b["plan_id"].as_str().unwrap().to_string();
    let (s, _) = post(
        &r,
        Some("dev-admin"),
        &format!("/api/approve/{plan}"),
        json!({}),
    )
    .await;
    assert_eq!(s, 200);
    let (s, _) = post(
        &r,
        Some("dev-admin"),
        "/api/lead/get",
        json!({"id": lead_id}),
    )
    .await;
    assert_eq!(s, 400, "the lead is gone");
    // sam-like users who cannot write cannot delete: dev-sales has no invoicing groups.
    let (s, _) = post(
        &r,
        Some("dev-sales"),
        "/api/invoice/delete",
        json!({"id": inv_id}),
    )
    .await;
    assert_eq!(s, 404);
}

#[tokio::test]
async fn meta_exposes_field_kinds_and_bad_types_are_http_400() {
    let (r, _) = real();
    let ada = login(&r, "ada", "correct horse battery").await;
    let resp = r
        .clone()
        .oneshot(
            Request::get("/api/meta")
                .header("authorization", format!("Bearer {ada}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let b: J =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let field = |model: &str, name: &str| -> J {
        b["modules"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["models"].as_array().unwrap())
            .find(|m| m["name"] == model)
            .unwrap()["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == name)
            .unwrap_or_else(|| panic!("{model}.{name}"))
            .clone()
    };
    let stage = field("lead", "stage");
    assert_eq!(stage["kind"], "select");
    assert_eq!(stage["options"], json!(["new", "qualified", "won", "lost"]));
    assert_eq!(stage["required"], false);
    assert!(stage["class"].is_string() && stage["personal_data"].is_boolean());
    let party = field("sale_order", "party_id");
    assert_eq!(
        (party["kind"].as_str(), party["to"].as_str()),
        (Some("ref"), Some("party"))
    );
    assert!(party.get("options").is_none());
    let total = field("sale_order", "total_minor");
    assert_eq!(total["kind"], "money");
    assert!(total.get("to").is_none() && total.get("options").is_none());
    assert_eq!(field("party", "name")["required"], true);
    assert_eq!(field("party", "notes")["kind"], "longtext");
    assert_eq!(field("party", "email")["kind"], "text");

    let (s, e) = post(
        &r,
        Some(&ada),
        "/api/lead/create",
        json!({"title": "x", "expected_revenue_minor": 12.5}),
    )
    .await;
    assert_eq!(s, 400, "{e}");
    assert!(
        e.to_string()
            .contains("lead.expected_revenue_minor must be an integer in minor currency units"),
        "{e}"
    );
    // D56/D57/D58 flags: the total of an order is computed, an invoice number is a sequence,
    // the stage of a lead is governed, and every field says so.
    assert_eq!(total["computed"], true);
    assert_eq!(field("sale_order", "number")["sequence"], true);
    assert_eq!(field("sale_order", "number")["unique"], true);
    assert_eq!(field("invoice", "number")["sequence"], true);
    assert_eq!(stage["governed"], true);
    assert_eq!(field("sale_order", "currency")["computed"], false);
    assert_eq!(field("product", "sku")["unique"], true);
    let (s, e) = post(
        &r,
        Some(&ada),
        "/api/sale_order/create",
        json!({"total_minor": 12}),
    )
    .await;
    assert_eq!(s, 400, "{e}");
    assert!(
        e.to_string()
            .contains("total_minor is computed and read-only"),
        "{e}"
    );
    let (s, e) = post(
        &r,
        Some(&ada),
        "/api/lead/create",
        json!({"title": "x", "stage": "maybe"}),
    )
    .await;
    assert_eq!(s, 400);
    assert!(
        e.to_string()
            .contains("lead.stage must be one of: new, qualified, won, lost"),
        "{e}"
    );
    let (s, _) = post(
        &r,
        Some(&ada),
        "/api/sale_order/create",
        json!({"party_id": "ghost"}),
    )
    .await;
    assert_eq!(s, 400);
    let (s, b) = post(
        &r,
        Some(&ada),
        "/api/lead/create",
        json!({"title": "ok", "stage": "new", "expected_revenue_minor": 1000}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
}

#[tokio::test]
async fn openapi_documents_are_served_and_unknown_api_paths_answer_json() {
    let (r, _) = real();
    let get = |r: axum::Router, path: &'static str, token: Option<String>| async move {
        let mut b = Request::get(path).header("host", "inst.test");
        if let Some(t) = token {
            b = b.header("authorization", format!("Bearer {t}"));
        }
        let resp = r.oneshot(b.body(Body::empty()).unwrap()).await.unwrap();
        let status = resp.status().as_u16();
        let ct = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let body: J = serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap_or(J::Null);
        (status, ct, body)
    };
    // Anonymous: only sign-in and discovery; signed in: the commands this token may use.
    let (s, _, anon) = get(r.clone(), "/api/openapi.json", None).await;
    assert_eq!(s, 200);
    assert_eq!(anon["openapi"], "3.1.0");
    assert!(
        anon["paths"]["/api/auth/login"].is_object() && anon["paths"]["/api/party/list"].is_null()
    );
    let sam = login(&r, "sam", "another long password").await;
    let (_, _, doc) = get(r.clone(), "/api/openapi.json", Some(sam)).await;
    assert!(doc["paths"]["/api/party/list"]["post"]["operationId"].is_string());
    assert!(
        doc["paths"]["/api/invoice/list"].is_null(),
        "sam holds no invoicing group"
    );
    assert_eq!(
        doc["components"]["schemas"]["party"]["properties"]["name"]["type"],
        "string"
    );
    // Unknown API paths are JSON with a code and a hint, never the HTML shell.
    let (s, ct, body) = get(r.clone(), "/api/definitely/not/there", None).await;
    assert_eq!((s, ct.as_str()), (404, "application/json"));
    assert_eq!(body["code"], "not_found");
    assert!(body["hint"].is_string());
}

#[tokio::test]
async fn the_control_plane_publishes_openapi_and_structured_errors() {
    let backend = obop_storage::open("memory:").unwrap();
    let platform = obop_platform::Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        Arc::new(obop_platform::provision::Fake::default()),
    );
    let r = obop_http::platform_router(Arc::new(obop_platform::Api(platform)), None);
    let resp = r
        .clone()
        .oneshot(
            Request::get("/openapi.json")
                .header("host", "x.test")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let doc: J =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(
        doc["paths"]["/api/platform/instances"]["post"]["operationId"],
        "createInstance"
    );
    let (s, b) = post(&r, None, "/api/platform/instances", json!({"name": "acme"})).await;
    assert_eq!((s, b["code"].as_str()), (401, Some("unauthorized")));
    assert!(b["hint"].is_string());
}

#[tokio::test]
async fn the_control_plane_answers_503_when_the_store_is_busy_not_401_or_404() {
    use obop_storage::testing::Flaky;
    // D74: the control plane's database is pooled too. A sign-in that meets a full pool is not
    // "invalid username or password", and a release feed that cannot be read is not "none".
    let (flaky, backend) = Flaky::memory();
    let platform = obop_platform::Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        Arc::new(obop_platform::provision::Fake::default()),
    );
    let r = obop_http::platform_router(Arc::new(obop_platform::Api(platform)), None);
    let (s, b) = post(
        &r,
        None,
        "/api/platform/signup",
        json!({"email": "ada@example.test", "password": "correct horse battery"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let login = json!({"email": "ada@example.test", "password": "correct horse battery"});
    let (s, _) = post(&r, None, "/api/platform/login", login.clone()).await;
    assert_eq!(s, 200, "healthy: signed in");
    flaky.refuse_next(1);
    let resp = r
        .clone()
        .oneshot(
            Request::post("/api/platform/login")
                .header("content-type", "application/json")
                .body(Body::from(login.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), 503, "not 401 invalid username or password");
    assert_eq!(resp.headers()["retry-after"], "1");
    let body: J =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["code"], "storage_busy");
}

#[tokio::test]
async fn platform_signup_to_instance_over_http() {
    let backend = obop_storage::open("memory:").unwrap();
    let platform = obop_platform::Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        Arc::new(obop_platform::provision::Fake::default()),
    );
    let r = obop_http::platform_router(Arc::new(obop_platform::Api(platform)), None);
    let (s, b) = post(
        &r,
        None,
        "/api/platform/signup",
        json!({"email": "ada@example.test", "password": "correct horse battery"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let tok = b["token"].as_str().unwrap().to_string();
    assert_eq!(
        post(&r, None, "/api/platform/instances", json!({"name": "acme"}))
            .await
            .0,
        401
    );
    let (s, b) = post(
        &r,
        Some(&tok),
        "/api/platform/instances",
        json!({"name": "Acme Trading"}),
    )
    .await;
    assert_eq!((s, b["slug"].as_str()), (202, Some("acme-trading")));
    let id = b["id"].as_str().unwrap().to_string();
    let mut status = String::new();
    for _ in 0..100 {
        let resp = r
            .clone()
            .oneshot(
                Request::get("/api/platform/instances")
                    .header("authorization", format!("Bearer {tok}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let v: J =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        status = v["instances"][0]["status"].as_str().unwrap().to_string();
        if status == "running" {
            assert_eq!(v["instances"][0]["url"], "https://acme-trading.fake.test");
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(status, "running");
    let path = format!("/api/platform/instances/{id}/delete");
    let (s, b) = post(&r, Some(&tok), &path, json!({})).await;
    assert_eq!((s, b["status"].as_str()), (202, Some("deleting")));
    assert!(
        b.get("phase").is_some(),
        "the live phase is part of the record"
    );
    // Once the background teardown finishes the instance is gone.
    let mut last = 0;
    for _ in 0..100 {
        last = post(&r, Some(&tok), &path, json!({})).await.0;
        if last == 404 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(last, 404);
}

/// The control-plane router with the forum and status page merged in, as `platform serve`
/// builds it: the new routes work and the platform API and static fallback are untouched.
#[tokio::test]
async fn community_and_status_do_not_shadow_the_platform_routes() {
    // A directory of this run's own, removed when the test ends (after the stores are closed).
    let _guard = obop_storage::testing::TempPath::dir("obop-site");
    let dir = _guard.path().to_path_buf();
    std::fs::write(dir.join("index.html"), "<h1>static home</h1>").unwrap();
    let backend = obop_storage::open("memory:").unwrap();
    let auth = Arc::new(Auth::with_test_params(backend.clone()));
    let platform = obop_platform::Platform::new(
        auth.clone(),
        backend.clone(),
        Arc::new(obop_platform::provision::Fake::default()),
    );
    let community =
        obop_community::Community::open(obop_community::Config::default(), auth, backend).unwrap();
    let r = obop_http::platform_router(Arc::new(obop_platform::Api(platform)), dir.to_str())
        .merge(obop_http::community::router(community, false));
    let text = |resp: axum::response::Response| async move {
        let s = resp.status().as_u16();
        let b = resp.into_body().collect().await.unwrap().to_bytes();
        (s, String::from_utf8_lossy(&b).into_owned())
    };
    let (s, b) = text(
        r.clone()
            .oneshot(Request::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap(),
    )
    .await;
    assert_eq!((s, b.as_str()), (200, "<h1>static home</h1>"));
    let (s, b) = text(
        r.clone()
            .oneshot(Request::get("/community").body(Body::empty()).unwrap())
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s, 200);
    assert!(b.contains("obop community") && b.contains("Announcements"));
    let (s, b) = text(
        r.clone()
            .oneshot(
                Request::get("/community/t/1")
                    .header("accept", "text/markdown")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s, 404, "{b}");
    let (s, b) = text(
        r.clone()
            .oneshot(
                Request::get("/status/api/v2/status.json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s, 200);
    assert!(b.contains("\"indicator\":\"none\""), "{b}");
    // A POST body larger than the limit is refused before it reaches the application.
    let big = "x=".to_string() + &"a".repeat(70_000);
    let resp = r
        .clone()
        .oneshot(
            Request::post("/community/login")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(big))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 413);
    // The JSON platform API still works next to it.
    let (s, b) = post(
        &r,
        None,
        "/api/platform/signup",
        json!({"email": "ada@example.test", "password": "correct horse battery"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert!(b["token"].as_str().is_some());
    let (s, _) = post(
        &r,
        None,
        "/api/platform/login",
        json!({"email": "ada@example.test", "password": "wrong wrong wrong"}),
    )
    .await;
    assert_eq!(s, 401);
    // The same account signs in to the forum.
    let resp = r
        .clone()
        .oneshot(
            Request::get("/community/login")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let csrf = resp
        .headers()
        .get_all("set-cookie")
        .iter()
        .find_map(|c| {
            c.to_str()
                .ok()?
                .strip_prefix("obop_csrf=")
                .map(|v| v.split(';').next().unwrap_or("").to_string())
        })
        .expect("csrf cookie");
    let resp = r
        .clone()
        .oneshot(
            Request::post("/community/login")
                .header("cookie", format!("obop_csrf={csrf}"))
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "csrf={csrf}&email=ada%40example.test&password=correct+horse+battery"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 303);
    assert!(
        resp.headers()
            .get_all("set-cookie")
            .iter()
            .any(|c| c.to_str().unwrap().starts_with("obop_session="))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn modules_check_accepts_every_shipped_package_and_fails_on_a_bad_one() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in ["packages", "../docs/modules"] {
        for e in std::fs::read_dir(root.join(dir)).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "toml") {
                files.push(p.to_string_lossy().to_string());
            }
        }
    }
    assert!(files.len() >= 23, "{files:?}");
    let refs: Vec<&str> = files.iter().map(String::as_str).collect();
    assert!(modules_check_files(&refs, false).is_ok());

    let builtin = App::new().modules;
    let fleet = std::fs::read_to_string(root.join("packages/fleet.toml")).unwrap();
    for (broken, want) in [
        (
            fleet.replace("class = \"none\"", "class = \"bogus\""),
            "unknown data class",
        ),
        (
            std::fs::read_to_string(root.join("packages/accounting.toml"))
                .unwrap()
                .replace("base = \"^0.2\"", "ghost = \"^0.2\""),
            "needs module ghost",
        ),
        (format!("{fleet}\nbogus = 1"), "invalid obop.toml"),
    ] {
        let errors = obop_pkg::check_manifest(&broken, &builtin);
        assert!(
            errors.iter().any(|e| e.contains(want)),
            "{want}: {errors:?}"
        );
    }
    // A directory of this run's own, removed when the test ends (after the stores are closed).
    let _guard = obop_storage::testing::TempPath::dir("obop-check");
    let dir = _guard.path().to_path_buf();
    let bad = dir.join("bad.toml");
    let version = fleet
        .lines()
        .find_map(|l| l.strip_prefix("version = \"")?.strip_suffix('"'))
        .expect("the package states its version");
    std::fs::write(&bad, fleet.replacen(version, "2", 1)).unwrap();
    let good = root.join("packages/fleet.toml");
    let (bad_s, good_s) = (
        bad.to_string_lossy().to_string(),
        good.to_string_lossy().to_string(),
    );
    assert!(
        modules_check_files(&[&bad_s], false).is_err(),
        "non-zero exit"
    );
    assert!(
        modules_check_files(&[&good_s, &bad_s], false).is_err(),
        "one bad file fails the run"
    );
    assert!(modules_check_files(&["/no/such/file.toml"], false).is_err());
}

#[test]
fn dev_auth_binds_only_loopback() {
    assert!(is_loopback("127.0.0.1:8080") && is_loopback("localhost:1") && is_loopback("[::1]:9"));
    assert!(!is_loopback("0.0.0.0:8080") && !is_loopback("10.0.0.5:80"));
}

#[test]
fn all_groups_cover_every_module() {
    let g = App::new().all_groups();
    for want in [
        "base.user",
        "privacy.officer",
        "product.cost_viewer",
        "invoicing.manager",
    ] {
        assert!(g.iter().any(|x| x == want), "{want}");
    }
}

#[test]
fn every_linked_module_passes_the_gate() {
    let app = App::new();
    for m in &app.modules {
        let found = obop_registry::check_module(m);
        assert!(found.is_empty(), "{}: {found:?}", m.id);
    }
    // Effects reach across modules (a confirmed order creates an invoice): checked against
    // all the linked modules together, where an unknown model is an error.
    let all: Vec<std::sync::Arc<obop_registry::ModelDef>> = app
        .modules
        .iter()
        .flat_map(|m| m.models.iter().cloned().map(std::sync::Arc::new))
        .collect();
    let look = |n: &str| all.iter().find(|m| m.name == n).cloned();
    for m in &app.modules {
        let v = obop_registry::check_module_in(m, &look);
        assert!(v.is_empty(), "{}: {v:?}", m.id);
    }
}
/// D52 over HTTP: `/api/meta` carries `labels`, `descriptions` and `option_labels` exactly
/// where a translation exists, for built-in modules and for installed packages, and nothing
/// (not even an empty map) where there is none.
#[tokio::test]
async fn meta_endpoint_carries_server_labels_only_where_translated() {
    let (r, auth) = real();
    auth.create_user(
        "root",
        "an admin password!",
        &["platform.admin".to_string()],
    )
    .unwrap();
    let admin = &login(&r, "root", "an admin password!").await;
    let partial = format!(
        "{}\n\n{}",
        include_str!("../../../packages/fleet.toml").replace("0.2.0", "0.3.0"),
        r#"
[labels.de.module]
name = "Fuhrpark"
description = "Fahrzeuge und Fahrer"

[labels.de.model.fleet_vehicle]
name = "Fahrzeug"

[labels.de.model.fleet_vehicle.field.plate]
label = "Kennzeichen"
description = "Amtliches Kennzeichen"

[labels.de.model.fleet_vehicle.field.fuel.options]
diesel = "Diesel"
electric = "Elektro"

[labels.de.model.fleet_vehicle.action.dispatch]
label = "In Betrieb nehmen"
"#
    );
    let (s, b) = post(
        &r,
        Some(admin.as_str()),
        "/api/module/install",
        json!({"manifest": partial}),
    )
    .await;
    assert_eq!(s, 200, "{b}");

    let meta = get_meta(&r, admin.as_str()).await;
    let modules = meta["modules"].as_array().unwrap();
    let fleet = modules.iter().find(|m| m["id"] == "fleet").unwrap();
    assert_eq!(fleet["name"], "Fleet");
    assert_eq!(fleet["labels"], json!({"de": "Fuhrpark"}));
    assert_eq!(fleet["descriptions"], json!({"de": "Fahrzeuge und Fahrer"}));
    assert!(
        fleet["description"]
            .as_str()
            .unwrap()
            .starts_with("Vehicles")
    );
    let vehicle = fleet["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "fleet_vehicle")
        .unwrap();
    assert_eq!(vehicle["labels"], json!({"de": "Fahrzeug"}));
    assert!(
        vehicle.get("descriptions").is_none(),
        "no description translated, so no key"
    );
    let field = |n: &str| {
        vehicle["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == n)
            .unwrap()
            .clone()
    };
    let plate = field("plate");
    assert_eq!(plate["labels"], json!({"de": "Kennzeichen"}));
    assert_eq!(
        plate["descriptions"],
        json!({"de": "Amtliches Kennzeichen"})
    );
    assert!(plate.get("option_labels").is_none());
    let fuel = field("fuel");
    assert!(fuel.get("labels").is_none() && fuel.get("descriptions").is_none());
    assert_eq!(
        fuel["option_labels"],
        json!({"diesel": {"de": "Diesel"}, "electric": {"de": "Elektro"}})
    );
    assert_eq!(
        fuel["options"][0], "petrol",
        "the options themselves stay English"
    );
    let vin = field("vin");
    assert!(vin.get("labels").is_none() && vin.get("option_labels").is_none());
    let action = |id: &str| {
        vehicle["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(
        action("fleet_vehicle.dispatch")["labels"],
        json!({"de": "In Betrieb nehmen"})
    );
    assert!(
        action("fleet_vehicle.return_to_pool")
            .get("labels")
            .is_none()
    );

    // Built-in modules ship all six languages, declared in their registry metadata.
    let crm = modules.iter().find(|m| m["id"] == "crm").unwrap();
    for lang in ["de", "fr", "pl", "fi", "sv", "es"] {
        assert!(crm["labels"][lang].is_string(), "crm module {lang}");
        let lead = &crm["models"][0];
        assert!(lead["labels"][lang].is_string(), "lead {lang}");
        let stage = lead["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == "stage")
            .unwrap();
        assert!(stage["labels"][lang].is_string(), "stage {lang}");
        for o in ["new", "qualified", "won", "lost"] {
            assert!(stage["option_labels"][o][lang].is_string(), "{o} {lang}");
        }
        let qualify = lead["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == "lead.qualify")
            .unwrap();
        assert!(qualify["labels"][lang].is_string(), "qualify {lang}");
    }
    let stage = crm["models"][0]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "stage")
        .unwrap();
    assert_ne!(
        stage["option_labels"]["won"]["de"], "Won",
        "translated, not copied"
    );

    // The admin app itself is translated too.
    let platform = modules.iter().find(|m| m["id"] == "platform").unwrap();
    assert!(platform["labels"]["fi"].is_string());

    // Uninstalling removes the labels with the module.
    let (s, _) = post(
        &r,
        Some(admin.as_str()),
        "/api/module/uninstall",
        json!({"id": "fleet"}),
    )
    .await;
    assert_eq!(s, 200);
    let meta = get_meta(&r, admin.as_str()).await;
    assert!(
        meta["modules"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["id"] != "fleet")
    );
}

/// D52 amendment: a text field that shows the label of an option is described in `/api/meta`
/// for the back office and nowhere else. What the API stores, returns, filters and sorts by is
/// the text itself, and a field without the attribute has no such keys.
#[tokio::test]
async fn a_text_field_that_shows_an_option_changes_only_the_metadata() {
    let (r, auth) = real();
    auth.create_user(
        "root",
        "an admin password!",
        &["platform.admin".to_string()],
    )
    .unwrap();
    let admin = &login(&r, "root", "an admin password!").await;
    let log = r#"
[module]
id = "fleetlog"
version = "0.1.0"
name = "Fleet log"
description = "What happened to a vehicle"
requires_core = "^0.2"

[module.dependencies]
fleet = ">=0.3, <1"

[[model]]
name = "fleetlog_entry"
description = "A log entry"
read_group = "fleetlog.user"
write_group = "fleetlog.manager"

  [[model.field]]
  name = "kind"
  description = "fuel or note"
  class = "none"

  [[model.field]]
  name = "text"
  description = "The fuel as a key, or a free note"
  class = "none"
  kind = "longtext"
  shows_option_of = "fleet_vehicle.fuel"
  when = 'kind == "fuel"'
"#;
    let fleet = format!(
        "{}\n\n{}",
        include_str!("../../../packages/fleet.toml"),
        "[labels.sv.model.fleet_vehicle.field.fuel.options]\nelectric = \"El\"\n"
    );
    for manifest in [fleet.as_str(), log] {
        let (s, b) = post(
            &r,
            Some(admin.as_str()),
            "/api/module/install",
            json!({"manifest": manifest}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
    }

    let meta = get_meta(&r, admin.as_str()).await;
    let fields = |module: &str| -> Vec<J> {
        meta["modules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == module)
            .unwrap()["models"][0]["fields"]
            .as_array()
            .unwrap()
            .clone()
    };
    let field = |module: &str, name: &str| -> J {
        fields(module)
            .into_iter()
            .find(|f| f["name"] == name)
            .unwrap()
    };
    let text = field("fleetlog", "text");
    assert_eq!(text["shows_option_of"], "fleet_vehicle.fuel");
    assert_eq!(text["shows_option_when"], "kind == \"fuel\"");
    assert_eq!(text["kind"], "longtext", "it is still a text field");
    assert!(text.get("option_labels").is_none() && text.get("options").is_none());
    let kind = field("fleetlog", "kind");
    assert!(kind.get("shows_option_of").is_none() && kind.get("shows_option_when").is_none());
    assert!(
        meta["modules"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["models"].as_array().unwrap())
            .flat_map(|m| m["fields"].as_array().unwrap())
            .filter(|f| f.get("shows_option_of").is_some())
            .count()
            == 1,
        "no other field has it"
    );
    // The labels come from the select it names, by its own translations.
    let fuel = field("fleet", "fuel");
    assert_eq!(fuel["option_labels"]["electric"]["sv"], "El");

    // The API keeps the text: the key is stored, returned, filtered by and sorted by as it is.
    for (kind, text) in [
        ("fuel", "electric"),
        ("note", "electric"),
        ("note", "diesel?"),
    ] {
        let (s, b) = post(
            &r,
            Some(admin.as_str()),
            "/api/fleetlog_entry/create",
            json!({"kind": kind, "text": text}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        assert_eq!(b["value"]["text"], text);
    }
    let (s, b) = post(
            &r,
            Some(admin.as_str()),
            "/api/fleetlog_entry/search?lang=sv",
            json!({"filter": [{"field": "text", "op": "eq", "value": "electric"}], "order": [{"field": "kind", "dir": "asc"}]}),
        )
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["value"]["total"], 2);
    let rows = b["value"]["rows"].as_array().unwrap();
    assert!(rows.iter().all(|x| x["text"] == "electric"), "{rows:?}");
    let (_, b) = post(
        &r,
        Some(admin.as_str()),
        "/api/fleetlog_entry/search",
        json!({"filter": [{"field": "text", "op": "eq", "value": "El"}]}),
    )
    .await;
    assert_eq!(b["value"]["total"], 0, "the label is not a value");
    let (_, b) = post(
        &r,
        Some(admin.as_str()),
        "/api/fleetlog_entry/search",
        json!({"order": [{"field": "text", "dir": "asc"}, {"field": "kind", "dir": "asc"}]}),
    )
    .await;
    let order: Vec<&str> = b["value"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["text"].as_str().unwrap())
        .collect();
    assert_eq!(order, ["diesel?", "electric", "electric"]);
}

/// A lead says who is in charge, has a phone number and a place for a note; whoever makes it is
/// in charge unless the input says otherwise (U219).
#[tokio::test]
async fn a_lead_has_a_salesperson_a_phone_number_and_notes() {
    let (r, _) = real();
    let sam = login(&r, "sam", "another long password").await;
    let new = |input: J| {
        let (r, sam) = (r.clone(), sam.clone());
        async move {
            let (s, b) = post(&r, Some(&sam), "/api/lead/create", input).await;
            assert_eq!(s, 200, "{b}");
            let id = b["value"]["id"].clone();
            let (s, b) = post(&r, Some(&sam), "/api/lead/get", json!({"id": id})).await;
            assert_eq!(s, 200, "{b}");
            b["value"].clone()
        }
    };
    let roof = new(json!({
        "title": "Roof",
        "contact_phone": "+46 70 000 00 00",
        "notes": "Call after five."
    }))
    .await;
    assert_eq!(roof["salesperson"], "sam", "{roof}");
    assert_eq!(roof["contact_phone"], "+46 70 000 00 00", "{roof}");
    assert_eq!(roof["notes"], "Call after five.", "{roof}");
    // Only a manager can assign a lead to another login.
    let (s, b) = post(
        &r,
        Some(&sam),
        "/api/lead/create",
        json!({"title": "Shed", "salesperson": "ada"}),
    )
    .await;
    assert_eq!(s, 400, "{b}");
    assert!(b.to_string().contains("creator_blocked"), "{b}");
}
