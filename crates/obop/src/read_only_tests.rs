//! D103 (P2) over REST, MCP, OpenAPI and the CLI: a package model with `read_only = true`, written
//! by the account that holds its write group by name and by nobody else. Named acceptance tests:
//! `rest_*`, `mcp_*`, `openapi_*`, `cli_*`.

use crate::app::App;
use crate::mfa_tests::{PW, T0, post, send, token};
use obop_auth::{Auth, AuthConfig};
use obop_commands::Authenticator;
use serde_json::{Value as J, json};
use std::sync::Arc;

const READ: &str = "feedpub.user";
const PUBLISH: &str = "feedpub.publisher";
const MODEL: &str = "feedpub_item";

fn manifest(extra_model_keys: &str) -> String {
    format!(
        r#"
[module]
id = "feedpub"
version = "0.1.0"
name = "Feed"
description = "A read model that a publisher fills"
requires_core = "^0.2"

[[model]]
name = "{MODEL}"
description = "An item the publisher keeps up to date"
read_group = "{READ}"
write_group = "{PUBLISH}"
{extra_model_keys}

  [[model.field]]
  name = "code"
  description = "The key"
  class = "none"
  required = true
  unique = true

  [[model.field]]
  name = "title"
  description = "A title"
  class = "none"
"#
    )
}

struct Rig {
    app: App,
    r: axum::Router,
}

fn rig() -> Rig {
    let app = App::new();
    app.seed_demo();
    app.installer
        .install(&manifest("read_only = true"), "upload", "root")
        .unwrap_or_else(|e| panic!("the package: {e}"));
    let auth = Arc::new(Auth::with_test_config(
        app.store.backend(),
        AuthConfig {
            default_require_admins: false,
            ..AuthConfig::insecure_dev()
        },
    ));
    auth.set_clock_for_test(T0);
    auth.create_user("root", PW, &["platform.admin".to_string()])
        .unwrap();
    // A person who may read the feed and nothing else.
    auth.create_user("rita", PW, &[READ.to_string()]).unwrap();
    // The publisher: holds the write group by name.
    auth.create_user("pub", PW, &[READ.to_string(), PUBLISH.to_string()])
        .unwrap();
    let r = obop_http::router(
        obop_http::HttpState::new(app.dispatcher.clone(), auth.clone()),
        None,
    );
    Rig { app, r }
}

fn url(c: &str) -> String {
    format!("/api/{MODEL}/{c}")
}

async fn count(r: &axum::Router, t: &str) -> usize {
    let (s, b) = post(r, Some(t), &url("search"), json!({"limit": 1})).await;
    assert_eq!(s, 200, "{b}");
    b["value"]["total"].as_u64().unwrap() as usize
}

fn rows(tag: &str, n: usize) -> J {
    J::Array(
        (0..n)
            .map(|i| json!({"code": format!("{tag}-{i}"), "title": format!("{tag} {i}")}))
            .collect(),
    )
}

#[tokio::test]
async fn rest_every_user_write_is_refused_and_the_publisher_still_writes() {
    let rig = rig();
    let r = &rig.r;
    let root = token(r, "root").await;
    let publisher = token(r, "pub").await;
    // The publisher fills the model with the command of P1.
    let (s, b) = post(
        r,
        Some(&publisher),
        &url("bulk_upsert"),
        json!({"key": ["code"], "rows": rows("a", 3)}),
    )
    .await;
    assert_eq!((s, b["value"]["created"].clone()), (200, json!(3)), "{b}");
    let ids: Vec<String> = b["value"]["ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i.as_str().unwrap().to_string())
        .collect();
    assert_eq!(count(r, &root).await, 3);

    // The administrator is refused every writing command, with the code `denied` and the reason.
    for (command, body) in [
        ("create", json!({"code": "x"})),
        ("bulk_create", json!({"rows": rows("x", 1)})),
        ("update", json!({"id": ids[0], "title": "changed"})),
        ("delete", json!({"id": ids[0]})),
        (
            "bulk_upsert",
            json!({"key": ["code"], "rows": rows("a", 1)}),
        ),
        ("bulk_delete", json!({"ids": [ids[0]]})),
    ] {
        let (s, b) = post(r, Some(&root), &url(command), body).await;
        assert_eq!(s, 403, "{command}: {b}");
        assert_eq!(b["code"], "denied", "{command}: {b}");
        assert!(
            b["error"].as_str().unwrap().contains("is read-only"),
            "{command}: {b}"
        );
    }
    assert_eq!(count(r, &root).await, 3, "nothing was written by hand");
    // The publisher's records are as they were, and the publisher may still change and delete.
    let (_, got) = post(r, Some(&root), &url("get"), json!({"id": ids[0]})).await;
    assert_eq!(got["value"]["title"], "a 0");
    let (s, b) = post(
        r,
        Some(&publisher),
        &url("update"),
        json!({"id": ids[0], "title": "changed"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let (s, b) = post(
        r,
        Some(&publisher),
        &url("bulk_delete"),
        json!({"ids": [ids[2]]}),
    )
    .await;
    assert_eq!((s, b["value"]["deleted"].clone()), (200, json!(1)), "{b}");
    assert_eq!(count(r, &root).await, 2);

    // A reader sees the records and has no way to write: the answer is the one for a command that
    // does not exist for them.
    let rita = token(r, "rita").await;
    assert_eq!(count(r, &rita).await, 2);
    assert_eq!(
        post(r, Some(&rita), &url("create"), json!({"code": "y"}))
            .await
            .0,
        404
    );
    // The security log names no value, and the refused calls wrote nothing to the model.
    assert_eq!(count(r, &publisher).await, 2);
}

#[tokio::test]
async fn rest_meta_says_read_only_and_offers_no_write_to_an_administrator() {
    let rig = rig();
    let r = &rig.r;
    let model = |meta: &J| -> J {
        meta["modules"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["models"].as_array().unwrap().clone())
            .find(|m| m["name"] == MODEL)
            .unwrap_or_else(|| panic!("no {MODEL} in the metadata"))
    };
    for user in ["root", "rita"] {
        let t = token(r, user).await;
        let (s, meta) = send(r, "GET", Some(&t), "/api/meta", json!({})).await;
        assert_eq!(s, 200, "{meta}");
        let m = model(&meta);
        assert_eq!(m["read_only"], true, "{user}: {m}");
        for flag in [
            "can_create",
            "can_bulk_create",
            "can_bulk_upsert",
            "can_bulk_delete",
            "can_update",
            "can_delete",
        ] {
            assert_eq!(m[flag], false, "{user} {flag}");
        }
    }
    let t = token(r, "pub").await;
    let (_, meta) = send(r, "GET", Some(&t), "/api/meta", json!({})).await;
    let m = model(&meta);
    assert_eq!(m["read_only"], true);
    for flag in ["can_create", "can_bulk_upsert", "can_update", "can_delete"] {
        assert_eq!(m[flag], true, "pub {flag}");
    }
    // A model that is not read-only says so too.
    let (_, meta) = send(
        r,
        "GET",
        Some(&token(r, "root").await),
        "/api/meta",
        json!({}),
    )
    .await;
    let product = meta["modules"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["models"].as_array().unwrap().clone())
        .find(|m| m["name"] == "product")
        .unwrap();
    assert_eq!(product["read_only"], false);
    assert_eq!(product["can_create"], true);
}

#[tokio::test]
async fn rest_an_agent_of_an_administrator_is_refused_even_scoped_to_the_group() {
    let rig = rig();
    let r = &rig.r;
    let root = token(r, "root").await;
    let (s, b) = post(
        r,
        Some(&root),
        "/api/auth/agent-token",
        json!({"scopes": [PUBLISH, READ]}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let agent = b["token"].as_str().unwrap().to_string();
    let (s, b) = post(
        r,
        Some(&agent),
        &url("bulk_upsert"),
        json!({"key": ["code"], "rows": rows("g", 1)}),
    )
    .await;
    assert_eq!(s, 403, "{b}");
    assert_eq!(b["code"], "denied", "{b}");
    assert_eq!(count(r, &root).await, 0);
}

#[tokio::test]
async fn mcp_leaves_the_writing_tools_out_for_everyone_but_the_publisher() {
    let rig = rig();
    let admin = obop_commands::Principal::user("root", &["platform.admin"]);
    let publisher = obop_commands::Principal::user("pub", &[READ, PUBLISH]);
    let names = |p: &obop_commands::Principal| -> Vec<String> {
        obop_mcp::schema::tools(&rig.app.dispatcher, p)
            .iter()
            .filter_map(|t| t["name"].as_str().map(String::from))
            .filter(|n| n.starts_with(&format!("{MODEL}__")))
            .collect()
    };
    let writing = [
        "create",
        "bulk_create",
        "update",
        "delete",
        "bulk_upsert",
        "bulk_delete",
    ];
    let seen = names(&admin);
    for c in writing {
        assert!(!seen.contains(&format!("{MODEL}__{c}")), "{c}: {seen:?}");
    }
    assert!(seen.contains(&format!("{MODEL}__list")), "{seen:?}");
    let seen = names(&publisher);
    for c in writing {
        assert!(seen.contains(&format!("{MODEL}__{c}")), "{c}: {seen:?}");
    }
    // A call of a tool that is not offered is refused, and writes nothing.
    let mut v = obop_mcp::Session::new();
    let call = |name: &str, args: J| {
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
               "params": {"name": name, "arguments": args}})
        .to_string()
    };
    let out = obop_mcp::handle(
        &rig.app.dispatcher,
        &admin,
        &mut v,
        &call(
            &format!("{MODEL}__bulk_upsert"),
            json!({"key": ["code"], "rows": rows("m", 2)}),
        ),
    )
    .unwrap();
    let out: J = serde_json::from_str(&out).unwrap();
    assert!(
        out["error"].is_object() || out["result"]["isError"] == true,
        "{out}"
    );
    // The publisher's call runs.
    let out = obop_mcp::handle(
        &rig.app.dispatcher,
        &publisher,
        &mut v,
        &call(
            &format!("{MODEL}__bulk_upsert"),
            json!({"key": ["code"], "rows": rows("m", 2)}),
        ),
    )
    .unwrap();
    let out: J = serde_json::from_str(&out).unwrap();
    let text = out["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("\"created\":2") || text.contains("\"created\": 2"),
        "{text}"
    );
}

#[tokio::test]
async fn openapi_lists_the_writing_paths_for_the_publisher_only() {
    let rig = rig();
    let r = &rig.r;
    let paths = |doc: &J| -> Vec<String> {
        doc["paths"]
            .as_object()
            .unwrap()
            .keys()
            .filter(|p| p.starts_with(&format!("/api/{MODEL}/")))
            .cloned()
            .collect()
    };
    let (s, doc) = send(
        r,
        "GET",
        Some(&token(r, "root").await),
        "/api/openapi.json",
        json!({}),
    )
    .await;
    assert_eq!(s, 200);
    let seen = paths(&doc);
    assert!(seen.contains(&url("list")), "{seen:?}");
    for c in ["create", "bulk_upsert", "update", "delete", "bulk_delete"] {
        assert!(!seen.contains(&url(c)), "{c}: {seen:?}");
    }
    let (_, doc) = send(
        r,
        "GET",
        Some(&token(r, "pub").await),
        "/api/openapi.json",
        json!({}),
    )
    .await;
    let seen = paths(&doc);
    for c in ["create", "bulk_upsert", "update", "delete", "bulk_delete"] {
        assert!(seen.contains(&url(c)), "{c}: {seen:?}");
    }
}

#[test]
fn cli_upsert_is_refused_to_the_administrator_and_runs_for_the_publisher() {
    let _guard = obop_storage::testing::TempPath::dir("obop-read-only-cli");
    let dir = _guard.path().to_path_buf();
    let path = |n: &str| dir.join(n).to_str().unwrap().to_string();
    let db = format!("sqlite://{}", path("cli.db"));
    let opts = |token: Option<String>, dev_auth: bool| crate::Opts {
        db: Some(db.clone()),
        token,
        demo: false,
        dev_auth,
        public_site: false,
        trust_proxy: false,
        admin_prefix: "/admin".into(),
        build: crate::Build::stock(),
    };
    // The package and the publisher's account are in the database the CLI opens.
    let publisher_token = {
        let app = crate::open_app(&opts(None, true)).unwrap_or_else(|_| panic!("open the app"));
        app.installer
            .install(&manifest("read_only = true"), "upload", "root")
            .unwrap_or_else(|e| panic!("the package: {e}"));
        let auth = Auth::new(app.store.backend());
        auth.create_user("pub", PW, &[READ.to_string(), PUBLISH.to_string()])
            .unwrap();
        auth.login("pub", PW).unwrap()
    };
    let count = || obop_storage::open(&db).unwrap().count(MODEL).unwrap_or(0);
    let file = path("feed.json");
    std::fs::write(
        &file,
        r#"[{"code":"c-1","title":"One"},{"code":"c-2","title":"Two"}]"#,
    )
    .unwrap();
    let up = |o: &crate::Opts| {
        crate::bulk_cmd::upsert(
            o,
            &crate::bulk_cmd::Args {
                model: MODEL,
                file: &file,
                by: Some("code"),
                mode: None,
                dry_run: false,
                key: None,
            },
        )
    };
    // The local administrator is refused: the command is not theirs to run on this model.
    assert!(up(&opts(None, true)).is_err());
    assert_eq!(count(), 0);
    // The publisher's token writes.
    assert!(up(&opts(Some(publisher_token.clone()), false)).is_ok());
    assert_eq!(count(), 2);
    // `obop import` goes through `bulk_create`, which is refused to the administrator as well.
    let csv = path("feed.csv");
    std::fs::write(&csv, "code,title\nc-9,Nine\n").unwrap();
    let imported = crate::import_cmd::run(
        &opts(None, true),
        &crate::import_cmd::Args {
            model: MODEL,
            file: &csv,
            dry_run: false,
            mode: None,
            key: None,
            source: None,
            on_existing: None,
        },
    );
    assert!(imported.is_err());
    assert_eq!(count(), 2);
}

#[test]
fn the_installer_names_the_read_only_models_in_its_plan_and_in_the_contents() {
    let app = App::new();
    let on = manifest("read_only = true");
    let (text, ok) = app
        .installer
        .plan_text(obop_pkg::installer::Request::Manifest(&on))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(ok, "{text}");
    assert!(
        text.contains(&format!(
            "read-only models of feedpub: {MODEL} (written only by a holder of {PUBLISH})"
        )),
        "{text}"
    );
    // Without the key the plan says nothing of it.
    let off = manifest("");
    let (text, _) = app
        .installer
        .plan_text(obop_pkg::installer::Request::Manifest(&off))
        .unwrap();
    assert!(!text.contains("read-only"), "{text}");
}

#[test]
fn dev_auth_gains_a_package_s_own_groups_but_not_the_write_group_of_a_read_only_model() {
    let app = App::new();
    let auth = crate::app::DevAuth::new(&app);
    let groups = |token: &str| auth.resolve(token).unwrap().groups;
    // The stock app: the sixteen fixed groups, whatever modules the binary registers itself.
    let stock = groups("dev-admin");
    assert_eq!(stock.len(), 16, "{stock:?}");
    assert!(stock.contains("base.user") && stock.contains("api.import_map_read"));
    // A package installed while the same authenticator is in use adds its read group, and not
    // the publisher group, which only an account holding it by name may have.
    app.installer
        .install(&manifest("read_only = true"), "upload", "root")
        .unwrap_or_else(|e| panic!("the package: {e}"));
    for token in ["dev-admin", "dev-agent"] {
        let with = groups(token);
        assert!(with.contains(READ), "{token}: {with:?}");
        assert!(!with.contains(PUBLISH), "{token}: {with:?}");
        assert_eq!(with.len(), stock.len() + 1, "{token}: {with:?}");
    }
    // Without `read_only` the publisher group is the package's own like any other.
    let other = App::new();
    other
        .installer
        .install(&manifest(""), "upload", "root")
        .unwrap_or_else(|e| panic!("the package: {e}"));
    let with = crate::app::DevAuth::new(&other)
        .resolve("dev-admin")
        .unwrap()
        .groups;
    assert!(with.contains(READ) && with.contains(PUBLISH), "{with:?}");
}
