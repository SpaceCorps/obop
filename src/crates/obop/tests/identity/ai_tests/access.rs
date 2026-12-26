//! Who may use AI and what agents may do (D124): each refusal through the real doors (REST, MCP,
//! the command line, the upload route and the assistant's own loop).

use super::*;
use obop_agent::settings::{AGENTS_OFF, NO_ACCESS};

/// What the refusal of an agent says when a setting, not a permission, stops it.
const HELD: &str = "the settings for AI agents on this instance do not allow";

async fn configure(w: &World, body: J) {
    let (s, b) = w.ask("root", "/api/ai/configure", body).await;
    assert_eq!(s, 200, "{b}");
}

/// A token of `who` for an agent that may sell.
async fn crm_agent(w: &World, who: &str) -> String {
    let person = token(&w.r, who).await;
    agent_token_with(&w.r, &person, &["crm.user", "base.user"]).await
}

/// One `tools/call` of `/mcp` as `token`: the whole answer, as text.
async fn mcp_call(w: &World, token: &str, sid: &str, name: &str, args: J) -> String {
    let msg = json!({"jsonrpc":"2.0","id":3,"method":"tools/call",
        "params":{"name": name, "arguments": args}});
    let (s, b, _) = mcp_raw(&w.r, Some(token), Some(sid), msg).await;
    assert_eq!(s, 200, "{b}");
    b.to_string()
}

async fn create_lead(w: &World, token: &str) -> (u16, J) {
    post(
        &w.r,
        Some(token),
        "/api/lead/create",
        json!({"title": "New lead"}),
    )
    .await
}

fn scripted_create() -> Arc<FakeLlm> {
    FakeLlm::replies(vec![
        LlmReply::tools(&[("c1", "lead__create", json!({"title": "From the assistant"}))]),
        LlmReply::text("done"),
    ])
}

/// What the assistant's call to make a lead became.
async fn assistant_creates(w: &World) -> Vec<String> {
    w.model(&scripted_create());
    let (s, b) = w.say("ada", "add a lead", None).await;
    assert_eq!(s, 200, "{b}");
    statuses(&b)
}

#[tokio::test]
async fn with_nothing_stored_agents_do_what_they_did() {
    let w = world();
    w.model(&FakeLlm::replies(vec![]));
    let agent = crm_agent(&w, "ada").await;
    let (s, b) = create_lead(&w, &agent).await;
    assert_eq!(s, 200, "a token applies what needs no approval: {b}");
    assert_eq!(w.leads(), 1);
    let (_, tools) = mcp_tools(&w.r, Some(&agent)).await.unwrap();
    assert!(tools.contains("lead__create"), "{tools:?}");
    let (_, mine) = w.ask("ada", "/api/ai/status", json!({})).await;
    for key in ["allowed_groups", "module_levels", "external_level"] {
        assert!(mine["value"].get(key).is_none(), "{mine}");
    }
    let (_, all) = w.ask("root", "/api/ai/status", json!({})).await;
    assert!(all["value"]["allowed_groups"].is_null(), "{all}");
    assert_eq!(all["value"]["module_levels"], json!({}), "{all}");
    assert!(all["value"]["external_level"].is_null(), "{all}");
}

#[tokio::test]
async fn only_the_chosen_groups_use_ai() {
    let w = world();
    let llm = FakeLlm::replies(vec![LlmReply::text("Hello."), LlmReply::text("Hello.")]);
    w.model(&llm);
    let ada_agent = crm_agent(&w, "ada").await;
    let person = token(&w.r, "sam").await;
    let sam_agent = agent_token_with(&w.r, &person, &["sales.user", "base.user"]).await;
    configure(&w, json!({"allowed_groups": ["sales.user"]})).await;

    // The assistant: told plainly, and nothing of the model or the spending.
    let (_, b) = w.ask("ada", "/api/ai/status", json!({})).await;
    assert_eq!(b["value"]["enabled"], false, "{b}");
    assert_eq!(b["value"]["reason"], NO_ACCESS, "{b}");
    for key in ["model", "models", "plan", "allowance", "disabled_modules"] {
        assert!(b["value"].get(key).is_none(), "{key}: {b}");
    }
    let (s, b) = w.say("ada", "hello", None).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["value"]["status"], "disabled", "{b}");
    assert_eq!(b["value"]["notice"], NO_ACCESS, "{b}");
    assert!(llm.requests().is_empty(), "no model was asked");
    let (s, b) = w.ask("ada", "/api/ai_session/create", json!({})).await;
    assert_eq!(s, 403, "{b}");

    // Her agent token, on every door.
    let (s, b) = post(&w.r, Some(&ada_agent), "/api/lead/list", json!({})).await;
    assert_eq!(s, 403, "{b}");
    assert!(b["error"].as_str().unwrap().contains(NO_ACCESS), "{b}");
    assert_eq!(create_lead(&w, &ada_agent).await.0, 403);
    assert_eq!(w.leads(), 0);
    let (sid, tools) = mcp_tools(&w.r, Some(&ada_agent)).await.unwrap();
    assert!(!tools.iter().any(|t| t.starts_with("lead__")), "{tools:?}");
    let said = mcp_call(&w, &ada_agent, &sid, "lead__list", json!({})).await;
    assert!(said.contains("error"), "{said}");
    let cli = Principal::agent("ada/agent", &["crm.user", "base.user"], &["crm.user"]);
    let d = &w.app.dispatcher;
    assert!(obop_cli::call_in(d, &cli, "lead", "list", &[]).is_err());
    let upload = axum::http::Request::post("/api/blobs?field=party.photo")
        .header("authorization", format!("Bearer {ada_agent}"))
        .header("content-type", "image/png")
        .body(axum::body::Body::from(vec![0u8; 8]))
        .unwrap();
    let answer = tower::ServiceExt::oneshot(w.r.clone(), upload)
        .await
        .unwrap();
    assert_eq!(answer.status().as_u16(), 403);

    // Ada herself works as before.
    let (s, b) = w.ask("ada", "/api/lead/list", json!({})).await;
    assert_eq!(s, 200, "{b}");
    // Those of the group, and administrators, may.
    let (s, b) = w.say("sam", "hello", None).await;
    assert_eq!((s, &b["value"]["status"]), (200, &json!("ok")), "{b}");
    let (s, b) = post(&w.r, Some(&sam_agent), "/api/sale_order/list", json!({})).await;
    assert_eq!(s, 200, "{b}");
    let (_, b) = w.ask("root", "/api/ai/status", json!({})).await;
    assert_eq!(b["value"]["enabled"], true, "{b}");

    // No group at all: administrators only.
    configure(&w, json!({"allowed_groups": []})).await;
    let (s, _) = post(&w.r, Some(&sam_agent), "/api/sale_order/list", json!({})).await;
    assert_eq!(s, 403);
    let (_, b) = w.ask("sam", "/api/ai/status", json!({})).await;
    assert_eq!(b["value"]["reason"], NO_ACCESS, "{b}");
    let (s, b) = w.say("root", "hello", None).await;
    assert_eq!((s, &b["value"]["status"]), (200, &json!("ok")), "{b}");
    // Everyone again.
    configure(&w, json!({"allowed_groups": null})).await;
    assert_eq!(create_lead(&w, &ada_agent).await.0, 200);
}

#[tokio::test]
async fn agents_outside_the_app_are_held_to_their_own_level() {
    let w = world();
    let agent = crm_agent(&w, "ada").await;
    w.lead("l1", "Acme renewal", "Erika Example");
    let list = async |w: &World| post(&w.r, Some(&agent), "/api/lead/list", json!({})).await;

    // The assistant's level says nothing about them.
    w.level(0);
    assert_eq!(create_lead(&w, &agent).await.0, 200);
    assert_eq!(w.leads(), 2);

    configure(&w, json!({"external_level": "off"})).await;
    let (s, b) = list(&w).await;
    assert_eq!(s, 403, "{b}");
    assert!(b["error"].as_str().unwrap().contains(AGENTS_OFF), "{b}");
    let (_, tools) = mcp_tools(&w.r, Some(&agent)).await.unwrap();
    assert!(!tools.iter().any(|t| t.starts_with("lead__")), "{tools:?}");
    // The assistant is another thing, and ada another.
    w.level(2);
    assert_eq!(assistant_creates(&w).await, ["proposed"]);
    assert_eq!(w.ask("ada", "/api/lead/list", json!({})).await.0, 200);

    configure(&w, json!({"external_level": 0})).await;
    assert_eq!(list(&w).await.0, 200);
    let (s, b) = create_lead(&w, &agent).await;
    assert_eq!(s, 403, "{b}");
    assert!(b["error"].as_str().unwrap().contains(HELD), "{b}");
    let (sid, tools) = mcp_tools(&w.r, Some(&agent)).await.unwrap();
    assert!(tools.contains("lead__list"), "{tools:?}");
    assert!(!tools.contains("lead__create"), "{tools:?}");
    let said = mcp_call(&w, &agent, &sid, "lead__create", json!({"title": "x"})).await;
    assert!(said.contains("error"), "{said}");
    assert_eq!(w.leads(), 2);

    configure(&w, json!({"external_level": "1"})).await;
    assert_eq!(create_lead(&w, &agent).await.0, 200);
    let (s, b) = post(&w.r, Some(&agent), "/api/lead/delete", json!({"id": "l1"})).await;
    assert_eq!(s, 403, "{b}");
    assert_eq!(w.leads(), 3);

    configure(&w, json!({"external_level": 2})).await;
    let (s, b) = create_lead(&w, &agent).await;
    assert_eq!(s, 202, "{b}");
    assert_eq!(b["approval_required"], true, "{b}");
    assert_eq!(w.leads(), 3, "a proposal changes nothing");
    // An update that moves a status is its action, whatever level lets drafts through.
    configure(&w, json!({"external_level": 1})).await;
    let won = json!({"id": "l1", "stage": "won"});
    let (s, b) = post(&w.r, Some(&agent), "/api/lead/update", won).await;
    assert_eq!(s, 403, "{b}");
    assert_eq!(w.field("lead", "l1", "stage"), "new");

    configure(&w, json!({"external_level": "token"})).await;
    assert_eq!(create_lead(&w, &agent).await.0, 200);
}

/// An app's level can only make the answer stricter. Levels 1 and 2 are not one above the other,
/// so the two are combined answer by answer and never by the smaller number.
#[tokio::test]
async fn an_app_only_restricts() {
    for (level, app, want) in [
        (1u8, 2u8, "proposed"),
        (2, 1, "proposed"),
        (3, 2, "proposed"),
        (3, 0, "refused"),
        (2, 3, "proposed"),
        (0, 3, "refused"),
    ] {
        let w = world();
        w.level(level);
        configure(&w, json!({"module_levels": {"crm": app}})).await;
        assert_eq!(assistant_creates(&w).await, [want], "{level} and {app}");
        assert_eq!(w.leads(), 0, "{level} and {app}");
    }

    // Agents outside the app too, and only in that app.
    let w = world();
    let agent = crm_agent(&w, "ada").await;
    configure(&w, json!({"module_levels": {"crm": 2}})).await;
    let (s, b) = create_lead(&w, &agent).await;
    assert_eq!(s, 202, "{b}");
    assert_eq!(w.leads(), 0);
    let party = json!({"name": "Acme AB"});
    let (s, b) = post(&w.r, Some(&agent), "/api/party/create", party).await;
    assert_eq!(s, 200, "{b}");

    // "Full" for an app is no restriction, under "as each token allows" too.
    w.lead("l1", "Acme renewal", "Erika Example");
    configure(&w, json!({"module_levels": {"crm": 3}})).await;
    let won = json!({"id": "l1", "stage": "won"});
    let (s, b) = post(&w.r, Some(&agent), "/api/lead/update", won).await;
    assert_eq!(
        s, 200,
        "a move of a status is not turned into a proposal: {b}"
    );
    assert_eq!(w.field("lead", "l1", "stage"), "won");

    // An app that is off is closed to them, and their catalogue says so.
    configure(
        &w,
        json!({"disabled_modules": ["crm"], "module_levels": null}),
    )
    .await;
    let (s, b) = post(&w.r, Some(&agent), "/api/lead/list", json!({})).await;
    assert_eq!(s, 403, "{b}");
    let (_, tools) = mcp_tools(&w.r, Some(&agent)).await.unwrap();
    assert!(!tools.iter().any(|t| t.starts_with("lead__")), "{tools:?}");
    assert!(tools.contains("party__list"), "{tools:?}");
    assert_eq!(w.ask("ada", "/api/lead/list", json!({})).await.0, 200);
}

#[tokio::test]
async fn a_stored_setting_that_cannot_be_read_stops_every_agent() {
    let w = world();
    w.model(&FakeLlm::replies(vec![]));
    let agent = crm_agent(&w, "ada").await;
    let mut row = obop_storage::Fields::new();
    let broken = json!({"allowed_groups": "everyone"}).to_string();
    row.insert("value".into(), json!(broken));
    let be = w.app.store.backend();
    be.insert("obop_setting", "ai", &row).unwrap();

    let (s, b) = post(&w.r, Some(&agent), "/api/lead/list", json!({})).await;
    assert_eq!(s, 403, "{b}");
    assert_eq!(create_lead(&w, &agent).await.0, 403);
    assert!(w.say("ada", "hello", None).await.0 >= 400);
    assert!(w.ask("ada", "/api/ai/status", json!({})).await.0 >= 400);
    assert_eq!(w.ask("ada", "/api/lead/list", json!({})).await.0, 200);
    // The administrator is told, and setting it again puts it right.
    let (s, b) = w.ask("root", "/api/ai/status", json!({})).await;
    assert_eq!(s, 200, "{b}");
    let told = b["value"]["settings_error"].as_str().unwrap();
    assert!(told.contains("allowed_groups"), "{b}");
    configure(&w, json!({"allowed_groups": null})).await;
    assert_eq!(create_lead(&w, &agent).await.0, 200);
    let (_, b) = w.ask("root", "/api/ai/status", json!({})).await;
    assert!(b["value"].get("settings_error").is_none(), "{b}");
}

/// What was said in the security log of each change of the settings.
fn configured(w: &World) -> Vec<String> {
    w.app
        .store
        .backend()
        .list("security_event")
        .unwrap()
        .into_iter()
        .filter(|(_, f)| f["kind"] == "ai_configured")
        .map(|(_, f)| f["detail"].as_str().unwrap().to_string())
        .collect()
}

/// One value that cannot be read hides only itself: what else is closed is still shown, stays
/// closed through the repair, and the repair is written to the security log.
#[tokio::test]
async fn repairing_one_setting_keeps_the_others_and_is_logged() {
    let w = world();
    let mut row = obop_storage::Fields::new();
    let broken = json!({"disabled_modules": ["crm"], "module_levels": {"base": 0},
        "external_level": "bogus"})
    .to_string();
    row.insert("value".into(), json!(broken));
    let be = w.app.store.backend();
    be.insert("obop_setting", "ai", &row).unwrap();

    let (s, b) = w.ask("root", "/api/ai/status", json!({})).await;
    assert_eq!(s, 200, "{b}");
    let told = b["value"]["settings_error"].as_str().unwrap();
    assert!(told.contains("external_level"), "{b}");
    assert_eq!(b["value"]["disabled_modules"], json!(["crm"]), "{b}");
    assert_eq!(b["value"]["module_levels"], json!({"base": 0}), "{b}");

    // The stored value and the value that replaces it read the same ("not set"), and it is said.
    configure(&w, json!({"external_level": null})).await;
    assert_eq!(
        configured(&w),
        ["external agents from a value that could not be read to as each token allows"]
    );
    let (_, b) = w.ask("root", "/api/ai/status", json!({})).await;
    assert!(b["value"].get("settings_error").is_none(), "{b}");
    assert_eq!(b["value"]["disabled_modules"], json!(["crm"]), "{b}");
    assert_eq!(b["value"]["module_levels"], json!({"base": 0}), "{b}");
}

#[tokio::test]
async fn the_new_settings_are_checked_and_logged() {
    let w = world();
    for (body, says) in [
        (json!({"allowed_groups": 5}), "a list of permission groups"),
        (
            json!({"allowed_groups": ["no.such"]}),
            "no permission group",
        ),
        (json!({"module_levels": {"cmr": 1}}), "no module \"cmr\""),
        (json!({"module_levels": {"crm": 4}}), "from 0 to 3"),
        (json!({"module_levels": [1]}), "from 0 to 3"),
        (json!({"external_level": 4}), "from 0 to 3"),
        (json!({"external_level": "on"}), "from 0 to 3"),
    ] {
        let (s, b) = w.ask("root", "/api/ai/configure", body.clone()).await;
        assert_eq!(s, 400, "{body}: {b}");
        assert!(b["error"].as_str().unwrap().contains(says), "{body}: {b}");
    }
    configure(
        &w,
        json!({"allowed_groups": "crm.user, sales.user", "module_levels": {"crm": 1},
            "external_level": "off"}),
    )
    .await;
    let be = w.app.store.backend();
    let said: Vec<String> = be
        .list("security_event")
        .unwrap()
        .into_iter()
        .filter(|(_, f)| f["kind"] == "ai_configured")
        .map(|(_, f)| f["detail"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        said,
        [
            "who may use AI from everyone to crm.user, sales.user; levels of apps from none to \
          crm=1; external agents from as each token allows to off"
        ]
    );
    // The same from the command line, as docs/DEPLOY.md writes it.
    let root = Principal::user("root", &["platform.admin"]);
    let d = &w.app.dispatcher;
    let args = [
        "allowed_groups=[]",
        "module_levels={\"crm\":2}",
        "external_level=3",
    ];
    obop_cli::call_in(d, &root, "ai", "configure", &args).unwrap();
    let (now, _) = obop_cli::call_in(d, &root, "ai", "status", &[]).unwrap();
    assert_eq!(now["allowed_groups"], json!([]), "{now}");
    assert_eq!(now["module_levels"], json!({"crm": 2}), "{now}");
    assert_eq!(now["external_level"], 3, "{now}");
    obop_cli::call_in(d, &root, "ai", "configure", &["allowed_groups="]).unwrap();
    let (now, _) = obop_cli::call_in(d, &root, "ai", "status", &[]).unwrap();
    assert!(now["allowed_groups"].is_null(), "{now}");
    // Neither a person without the right nor an agent with it changes or reads them.
    let (s, _) = w
        .ask("ada", "/api/ai/configure", json!({"external_level": null}))
        .await;
    assert_eq!(s, 404);
    let root = token(&w.r, "root").await;
    let admin_agent = agent_token_with(&w.r, &root, &["platform.admin"]).await;
    configure(&w, json!({"external_level": null})).await;
    for path in ["/api/ai/configure", "/api/ai/reach"] {
        let body = json!({"allowed_groups": null});
        let (s, b) = post(&w.r, Some(&admin_agent), path, body).await;
        assert_eq!(s, 404, "{path}: {b}");
    }
}

#[tokio::test]
async fn reach_says_what_each_app_holds_and_what_the_assistant_never_gets() {
    let w = world();
    let (s, b) = w.ask("root", "/api/ai/reach", json!({})).await;
    assert_eq!(s, 200, "{b}");
    let apps = b["value"]["apps"].as_array().unwrap();
    let app = |id: &str| apps.iter().find(|a| a["id"] == id);
    let crm = app("crm").unwrap();
    let all = json!({"read": true, "edit": true, "act": true});
    assert_eq!(crm["assistant"], all, "{b}");
    assert_eq!(crm["agents"], all, "{b}");
    assert!(app("ai").is_none(), "its own chats are a person's: {b}");
    assert!(
        b["value"]["never"]["models"]
            .as_array()
            .unwrap()
            .contains(&json!("user_account")),
        "{b}"
    );
    // The settings page closes every app with these ids, so each has to be taken.
    let every: Vec<&J> = apps
        .iter()
        .map(|a| &a["id"])
        .filter(|id| *id != "")
        .collect();
    configure(&w, json!({"disabled_modules": every})).await;
    assert_eq!(w.ask("ada", "/api/ai/reach", json!({})).await.0, 404);
}
