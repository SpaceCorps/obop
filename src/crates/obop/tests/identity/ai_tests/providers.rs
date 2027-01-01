//! The AI service an administrator connects, the models that are on, who may use which and which
//! apps a model may work with, against a stand-in for a LiteLLM proxy.

use super::*;
use std::sync::Mutex;

const KEY: &str = "sk-stand-in-key";

/// What the stand-in was asked to answer: the model and the tool names of each call.
type Asked = Arc<Mutex<Vec<(String, Vec<String>)>>>;

/// A LiteLLM-like proxy on a loopback port. A message that says "leads" is answered by a call of
/// `lead__list` first.
async fn stand_in() -> (String, Asked) {
    use axum::extract::Json;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{get, post};

    let ok = |h: &HeaderMap| h.get("x-api-key").is_some_and(|v| v == KEY);
    let asked: Asked = Default::default();
    let seen = asked.clone();
    let app = axum::Router::new()
        .route(
            "/v1/models",
            get(move |h: HeaderMap| async move {
                if !ok(&h) {
                    return (StatusCode::UNAUTHORIZED, Json(json!({})));
                }
                let ids = ["gpt-6-luna", "claude-sonnet-5-6", "text-embedding-3-small", "gpt-live-transcribe"];
                let data: Vec<J> = ids.iter().map(|id| json!({ "id": id })).collect();
                (StatusCode::OK, Json(json!({ "data": data })))
            }),
        )
        .route(
            "/model/info",
            get(|| async {
                Json(json!({"data": [
                    {"model_name": "text-embedding-3-small", "model_info": {"mode": "embedding"}},
                    {"model_name": "gpt-6-luna", "model_info": {"mode": "chat"}},
                ]}))
            }),
        )
        .route(
            "/v1/messages",
            post(move |Json(body): Json<J>| {
                let seen = seen.clone();
                async move {
                    let tools = body["tools"].as_array().cloned().unwrap_or_default();
                    let names = tools.iter().filter_map(|t| t["name"].as_str());
                    let model = body["model"].as_str().unwrap_or("").to_string();
                    seen.lock()
                        .unwrap()
                        .push((model, names.map(String::from).collect()));
                    let last = body["messages"].as_array().and_then(|m| m.last()).cloned();
                    let last = last.unwrap_or_default().to_string();
                    let reply = if last.contains("leads") && !last.contains("tool_result") {
                        json!({"content": [{"type": "tool_use", "id": "t1", "name": "lead__list", "input": {}}],
                               "stop_reason": "tool_use"})
                    } else {
                        json!({"content": [{"type": "text", "text": "Done."}], "stop_reason": "end_turn"})
                    };
                    Json(reply)
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, asked)
}

/// A world whose agent has no model service of its own.
fn bare() -> World {
    let w = world();
    let agent = obop_agent::Agent::new(obop_agent::Config::default());
    agent.allow_loopback();
    obop_agent::register(&w.app.dispatcher, &w.app.store, &agent);
    w
}

impl World {
    async fn status(&self, who: &str) -> J {
        let (code, b) = self.ask(who, "/api/ai/status", json!({})).await;
        assert_eq!(code, 200, "{b}");
        b["value"].clone()
    }

    async fn configure(&self, patch: J) -> (u16, J) {
        self.ask("root", "/api/ai/configure", patch).await
    }

    async fn send_with(&self, who: &str, body: J) -> (u16, J) {
        self.ask(who, "/api/ai/send", body).await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connected_service_gives_the_models_and_its_key_is_never_answered() {
    let (url, asked) = stand_in().await;
    let w = bare();
    assert_eq!(w.status("root").await["provider"]["source"], "none");
    let connect = |key: &str| json!({"base_url": format!("{url}/v1/"), "api_key": key});
    // Only an administrator.
    let (code, _) = w.ask("ada", "/api/ai/connect", connect(KEY)).await;
    assert!(code >= 400);
    // A key the service refuses keeps nothing.
    let (code, b) = w.ask("root", "/api/ai/connect", connect("sk-wrong")).await;
    assert!(
        code >= 400 && b.to_string().contains("refused the key"),
        "{b}"
    );
    assert_eq!(w.status("root").await["provider"]["source"], "none");

    let (code, b) = w.ask("root", "/api/ai/connect", connect(KEY)).await;
    assert_eq!(code, 200, "{b}");
    assert!(!b.to_string().contains(KEY), "{b}");
    let p = &b["value"]["provider"];
    assert_eq!(p["source"], "screen");
    assert_eq!(p["base_url"], url);
    assert_eq!(p["catalogue"], json!(["claude-sonnet-5-6", "gpt-6-luna"]));
    // Only what was on before and is there still: the default model.
    assert_eq!(b["value"]["models"], json!(["claude-sonnet-5-6"]));
    let (code, b) = w.configure(json!({"enabled_models": []})).await;
    assert_eq!(code, 200, "{b}");
    assert_eq!(b["value"]["configured"], false);
    let row = w.app.store.backend().get("obop_setting", "ai_provider");
    assert!(!format!("{:?}", row.unwrap().unwrap()).contains(KEY));
    let (_, sent) = w.say("ada", "hello", None).await;
    assert_eq!(sent["value"]["status"], "not_configured", "{sent}");

    // The stored key does not go to another address.
    let elsewhere = json!({"base_url": "https://elsewhere.example"});
    let (code, b) = w.ask("root", "/api/ai/connect", elsewhere).await;
    assert!(code >= 400 && b.to_string().contains("give the key"), "{b}");

    let (code, b) = w.configure(json!({"enabled_models": ["nope"]})).await;
    assert!(code >= 400, "{b}");
    let (code, b) = w
        .configure(json!({
            "enabled_models": ["claude-sonnet-5-6", "gpt-6-luna"],
            "model": "gpt-6-luna",
        }))
        .await;
    assert_eq!(code, 200, "{b}");
    let (_, sent) = w.say("ada", "hello", None).await;
    assert_eq!(sent["value"]["status"], "ok", "{sent}");
    assert_eq!(asked.lock().unwrap().last().unwrap().0, "gpt-6-luna");

    let (code, b) = w.ask("root", "/api/ai/disconnect", json!({})).await;
    assert_eq!(code, 200, "{b}");
    assert_eq!(b["value"]["provider"]["source"], "none");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_is_for_the_groups_named_and_works_with_the_apps_it_may() {
    let (url, asked) = stand_in().await;
    let w = bare();
    let body = json!({"base_url": url, "api_key": KEY});
    let (code, b) = w.ask("root", "/api/ai/connect", body).await;
    assert_eq!(code, 200, "{b}");
    w.lead("l1", "Acme renewal", "Erika Example");
    let (code, b) = w
        .configure(json!({
            "enabled_models": ["gpt-6-luna", "claude-sonnet-5-6"],
            "model_groups": {"claude-sonnet-5-6": ["sales.user"]},
        }))
        .await;
    assert_eq!(code, 200, "{b}");
    assert_eq!(w.status("ada").await["models"], json!(["gpt-6-luna"]));
    assert_eq!(
        w.status("sam").await["models"],
        json!(["gpt-6-luna", "claude-sonnet-5-6"])
    );
    let body = json!({"text": "hello", "model": "claude-sonnet-5-6"});
    let (code, b) = w.send_with("ada", body).await;
    assert!(code >= 400, "{b}");

    // CRM is for Claude alone: the other model is not offered its tools.
    let (code, b) = w
        .configure(json!({"model_groups": null, "module_models": {"crm": ["claude-sonnet-5-6"]}}))
        .await;
    assert_eq!(code, 200, "{b}");
    let has_leads = |asked: &Asked| {
        let a = asked.lock().unwrap();
        a.last().unwrap().1.iter().any(|t| t.starts_with("lead__"))
    };
    let body = json!({"text": "hello", "model": "gpt-6-luna"});
    let (_, sent) = w.send_with("ada", body).await;
    assert_eq!(sent["value"]["status"], "ok", "{sent}");
    assert!(!has_leads(&asked));
    let body = json!({"text": "show my leads", "model": "claude-sonnet-5-6"});
    let (_, sent) = w.send_with("ada", body).await;
    assert_eq!(sent["value"]["status"], "ok", "{sent}");
    assert!(has_leads(&asked));
    // What that chat read does not go to the other model.
    let session = sent["value"]["session"].clone();
    let before = asked.lock().unwrap().len();
    let body = json!({"text": "and now?", "session": session, "model": "gpt-6-luna"});
    let (_, sent) = w.send_with("ada", body).await;
    assert_eq!(sent["value"]["status"], "model_not_allowed", "{sent}");
    assert_eq!(asked.lock().unwrap().len(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn transcription_choices_are_scoped_and_admin_only() {
    let w = bare();
    let choices = json!({"assistant":"browser","meeting":"gpt-live-transcribe","voice_chat":"off"});
    let patch = json!({"transcription":choices});
    assert!(w.ask("ada", "/api/ai/configure", patch.clone()).await.0 >= 400);
    let (code, b) = w.configure(patch).await;
    assert_eq!(code, 200, "{b}");
    assert_eq!(w.status("ada").await["transcription"], choices);
    for bad in [
        json!({"meeting":"browser"}),
        json!({"assistant":"gpt-chat"}),
        json!({"other":"off"}),
    ] {
        assert!(w.configure(json!({"transcription":bad})).await.0 >= 400);
    }
    assert_eq!(w.status("root").await["transcription"], choices);
    assert_eq!(w.configure(json!({"transcription":null})).await.0, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn named_proxies_keep_separate_routes_for_the_same_model() {
    let (a, first) = stand_in().await;
    let (b, other) = stand_in().await;
    let w = bare();
    let primary = json!({"base_url":a,"api_key":KEY});
    let studio = json!({"proxy":"studio","base_url":b,"api_key":KEY});
    assert_eq!(w.ask("root", "/api/ai/connect", primary).await.0, 200);
    assert!(w.ask("ada", "/api/ai/connect", studio.clone()).await.0 >= 400);
    let (code, connected) = w.ask("root", "/api/ai/connect", studio).await;
    assert_eq!(code, 200, "{connected}");
    let provider = &connected["value"]["provider"];
    assert_eq!(provider["base_url"], a);
    assert_eq!(provider["proxies"][0]["base_url"], b);
    assert_eq!(
        provider["proxies"][0]["available"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        provider["proxies"][0]["catalogue"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(!connected.to_string().contains(KEY));
    assert!(w.status("ada").await.get("provider").is_none());
    assert!(
        w.configure(json!({"transcription":{"meeting":"missing#gpt-live-transcribe"}}))
            .await
            .0
            >= 400
    );
    assert!(
        w.configure(json!({"model":"studio#text-embedding-3-small"}))
            .await
            .0
            >= 400
    );
    let route = "studio#claude-sonnet-5-6";
    let config = json!({"model":route,"enabled_models":["claude-sonnet-5-6",route],"transcription":{"meeting":"studio#gpt-live-transcribe","voice_chat":"primary#gpt-live-transcribe"}});
    let (code, r) = w.configure(config).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(
        r["value"]["transcription"]["meeting"],
        "studio#gpt-live-transcribe"
    );
    assert_eq!(
        w.ask("root", "/api/ai/refresh_models", json!({"proxy":"studio"}))
            .await
            .0,
        200
    );
    let (_, reply) = w.send_with("ada", json!({"text":"hello"})).await;
    assert_eq!(reply["value"]["status"], "ok", "{reply}");
    assert!(first.lock().unwrap().is_empty());
    assert_eq!(other.lock().unwrap()[0].0, "claude-sonnet-5-6");
    let (_, reply) = w
        .send_with("ada", json!({"text":"hello","model":"claude-sonnet-5-6"}))
        .await;
    assert_eq!(reply["value"]["status"], "ok", "{reply}");
    assert_eq!(first.lock().unwrap().len(), 1);
    let (code, r) = w
        .ask("root", "/api/ai/disconnect", json!({"proxy":"studio"}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["value"]["transcription"]["meeting"], "off");
    assert_eq!(
        r["value"]["transcription"]["voice_chat"],
        "primary#gpt-live-transcribe"
    );
    assert_eq!(r["value"]["provider"]["base_url"], a);
    assert_eq!(r["value"]["models"], json!(["claude-sonnet-5-6"]));
    assert!(
        w.send_with("ada", json!({"text":"hello","model":route}))
            .await
            .0
            >= 400
    );
    assert_eq!(first.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_named_proxy_can_be_the_only_service() {
    let (base, asked) = stand_in().await;
    let w = bare();
    let id = "work#gpt-6-luna";
    let named = json!({"proxy":"work","base_url":base,"api_key":KEY});
    let (code, r) = w.ask("root", "/api/ai/connect", named).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["value"]["enabled_models"], json!([]));
    let (code, r) = w.configure(json!({"enabled_models":[id]})).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["value"]["model"], id);
    assert_eq!(r["value"]["configured"], true);
    let (_, reply) = w.send_with("ada", json!({"text":"hello"})).await;
    assert_eq!(reply["value"]["status"], "ok", "{reply}");
    assert_eq!(asked.lock().unwrap()[0].0, "gpt-6-luna");
    for bad in ["", "primary", "two words", "work#x"] {
        assert!(
            w.ask("root", "/api/ai/disconnect", json!({"proxy":bad}))
                .await
                .0
                >= 400
        );
    }
    assert_eq!(w.status("ada").await["model"], id);
}
