use super::*;

async fn approve_step(w: &World, tool: &str, args: J) {
    let llm = FakeLlm::replies(vec![
        LlmReply::tools(&[("a", "call_tool", json!({"name":tool,"arguments":args}))]),
        LlmReply::text("Waiting for review"),
    ]);
    w.model(&llm);
    let (_, response) = w.say("root", "Prepare the reviewed equipment", None).await;
    assert_eq!(statuses(&response), ["proposed"], "{tool}: {response}");
    let id = &response["value"]["plan_ids"][0];
    let (_, plan) = w.ask("root", "/api/plan/get", json!({"id":id})).await;
    let (code, result) = w
        .ask(
            "root",
            "/api/plan/approve",
            json!({"id":id,"seen_version":plan["value"]["seen_version"]}),
        )
        .await;
    assert_eq!(code, 200, "{tool}: {result}");
}

#[tokio::test]
async fn invoice_to_stock_needs_approvals_and_a_validated_receipt() {
    let w = world();
    w.level(2);
    let d = &w.app.dispatcher;
    let admin = Principal::user("root", &["platform.admin"]);
    d.call(
        Surface::Rest,
        &admin,
        &mut Vault::new(),
        "marketplace_listing.install",
        &Value::map([("id", Value::text("inventory"))]),
    )
    .unwrap();
    let cat = catalogue::build(d, &admin, 2, &[]);
    let token = Principal::agent("root/agent", &["platform.admin"], &["connectors.user"]);
    assert!(
        !d.catalog(Surface::Mcp, &token)
            .iter()
            .any(|c| c.id.starts_with("personal_google."))
    );
    assert!(!cat.agent.allows("inventory.manager"));
    assert!(!cat.agent.allows("product.manager"));
    assert!(!cat.offered.contains_key("inventory_item__create"));
    assert!(!cat.offered.contains_key("inventory_warehouse__delete"));
    assert!(
        cat.search("email inbox search messages")["tools"]
            .to_string()
            .contains("personal_google__gmail_search")
    );
    assert!(
        cat.search("inventory warehouse create")["tools"]
            .to_string()
            .contains("inventory_warehouse__create")
    );
    assert!(!cat.offered.contains_key("personal_google__connect"));
    for c in [
        catalogue::build(d, &admin, 0, &[]),
        catalogue::build(d, &admin, 1, &[]),
        catalogue::build(d, &admin, 3, &["inventory".into()]),
        catalogue::build(d, &Principal::user("clerk", &["inventory.user"]), 2, &[]),
    ] {
        assert!(!c.offered.contains_key("inventory_warehouse__create"))
    }
    let b = w.app.store.backend();
    let first = |m: &str| b.list(m).unwrap().into_iter().next().unwrap().0;
    approve_step(
        &w,
        "inventory_warehouse__create",
        json!({"name":"Home office","code":"HOME","address":"Example Street"}),
    )
    .await;
    approve_step(
        &w,
        "inventory_location__create",
        json!({"name":"Office","kind":"internal","warehouse_id":first("inventory_warehouse")}),
    )
    .await;
    approve_step(&w, "product__create", json!({"name":"Test monitor"})).await;
    approve_step(&w,"inventory_move__create",json!({"product_id":first("product"),"kind":"receipt","to_location_id":first("inventory_location"),"quantity":1,"lot":"EX-210","origin":"Supplier invoice 123"})).await;
    assert!(b.list("inventory_item").unwrap().is_empty());
    approve_step(
        &w,
        "inventory_move__validate",
        json!({"id":first("inventory_move")}),
    )
    .await;
    let rows = b.list("inventory_item").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1["quantity"], 1);
    assert_eq!(rows[0].1["lot"], "EX-210");
}

#[tokio::test]
async fn company_devices_are_proposed_without_creating_sale_products() {
    let w = world();
    w.level(3);
    let admin = Principal::user("root", &["platform.admin"]);
    for id in ["hr", "equipment"] {
        w.app
            .dispatcher
            .call(
                Surface::Rest,
                &admin,
                &mut Vault::new(),
                "marketplace_listing.install",
                &Value::map([("id", Value::text(id))]),
            )
            .unwrap();
    }
    approve_step(
        &w,
        "equipment_category__create",
        json!({"name":"Monitor","kind":"device","asset_threshold":50000}),
    )
    .await;
    let b = w.app.store.backend();
    let category = b.list("equipment_category").unwrap()[0].0.clone();
    approve_step(&w,"equipment_item__bulk_create",json!({"rows":[{"name":"Monitor","category_id":category,"serial_number":"SN1","notes":"Office, receipt 27"},{"name":"Monitor","category_id":category,"serial_number":"SN2","notes":"Office, receipt 27"}]})).await;
    assert_eq!(b.list("equipment_item").unwrap().len(), 2);
    assert!(b.list("product").unwrap().is_empty());
}
