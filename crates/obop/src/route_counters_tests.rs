//! D102 part 2, package R5 (the counters of routes, `route_owner.status` and the contract
//! documents) through the whole program: the real router, the real dispatcher with the stock
//! modules, the real authenticator and service keys. The named acceptance tests are the functions
//! below.

use crate::app::App;
use crate::mfa_tests::{PW, post, token};
use crate::routes_tests::{Got, bearer, call};
use obop_auth::{Auth, AuthConfig};
use obop_commands::route_owner::{self, calls_key, day_of};
use obop_commands::{Authenticator, Principal, Store, Surface};
use obop_http::HttpState;
use obop_http::mcp::McpConfig;
use obop_http::routes::{
    Bind, Out, Render, Route, RouteTree, UNKNOWN_CALLERS_PER_DAY, Verb, facts_of,
};
use obop_keys::KeyRing;
use serde_json::{Value as J, json};
use std::collections::BTreeSet;
use std::sync::Arc;

struct Rig {
    r: axum::Router,
    state: Arc<HttpState>,
    app: App,
    ring: KeyRing,
    root: String,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn people() -> Vec<Out> {
    vec![Out::same("id"), Out::new("title", "name")]
}

/// The routes of the contract `parties@1`: two for the group `base.user`, one that changes a record,
/// one for the group `product.user`, and two open routes (one with a limit, one with none).
fn tree() -> RouteTree {
    RouteTree::new("parties", "par")
        .route(
            Route::new(
                "par.list",
                "parties@1",
                Verb::Get,
                "/parties",
                "party.search",
                "base.user",
            )
            .bind(Bind::query("limit", "limit").int().default_to(json!(50)))
            .render(Render::Rows {
                fields: people(),
                wrap: Some("items".into()),
                total: Some("total".into()),
                carry: vec![],
            }),
        )
        .route(
            Route::new(
                "par.get",
                "parties@1",
                Verb::Get,
                "/parties/{id}",
                "party.get",
                "base.user",
            )
            .bind(Bind::path("id", "id"))
            .render(Render::Record(people())),
        )
        .route(
            Route::new(
                "par.rename",
                "parties@1",
                Verb::Put,
                "/parties/{id}",
                "party.update",
                "base.user",
            )
            .bind(Bind::path("id", "id"))
            .bind(Bind::body("name", "title").required())
            .render(Render::Record(people())),
        )
        .route(
            Route::new(
                "par.products",
                "parties@1",
                Verb::Get,
                "/products",
                "product.list",
                "product.user",
            )
            .render(Render::Raw),
        )
        .route(Route::blob_by_hash("par.pub", "parties@1", "/pub/{hash}", "hash", "").open())
        .route(
            Route::blob_by_hash("par.cap", "parties@1", "/cap/{hash}", "hash", "")
                .open()
                .open_limit_per_day(5),
        )
}

/// Another contract, to show that a key of one is not at the document of the other.
fn other_tree() -> RouteTree {
    RouteTree::new("others", "oth").route(
        Route::new(
            "oth.list",
            "others@1",
            Verb::Get,
            "/things",
            "party.search",
            "base.user",
        )
        .render(Render::Raw),
    )
}

/// The server. With `env_key` the key ring is one from the environment, as a deployment's is (the
/// pepper of an unknown key needs it, as the pepper of the open limit does); without, the ring is
/// the one an app makes for itself.
async fn rig(env_key: bool) -> Rig {
    let ring = KeyRing::for_tests();
    let app = if env_key {
        App::with_key_ring(Store::new(), ring.clone())
    } else {
        App::new()
    };
    app.seed_demo();
    let auth = Arc::new(Auth::with_test_config(
        app.store.backend(),
        AuthConfig::insecure_dev(),
    ));
    for (name, groups) in [
        ("root", vec!["platform.admin"]),
        ("ada", vec!["base.user"]),
        ("pat", vec!["product.user"]),
    ] {
        auth.create_user(
            name,
            PW,
            &groups.into_iter().map(String::from).collect::<Vec<_>>(),
        )
        .unwrap();
    }
    app.register_accounts(auth.clone() as Arc<dyn Authenticator>);
    let state = HttpState::with_mcp(app.dispatcher.clone(), auth, McpConfig::default());
    state.set_route_trees(vec![tree(), other_tree()]).unwrap();
    let r = obop_http::router(state.clone(), None);
    let root = token(&r, "root").await;
    Rig {
        r,
        state,
        app,
        ring,
        root,
    }
}

/// A service account with `groups` and one key of `contracts` (empty for a core key).
async fn key_for(g: &Rig, name: &str, groups: &str, contracts: &str) -> String {
    let (s, b) = post(
        &g.r,
        Some(&g.root),
        "/api/service_account/add",
        json!({"id": name, "description": "a test", "groups": groups}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let (s, b) = post(
        &g.r,
        Some(&g.root),
        "/api/service_key/issue",
        json!({"account": name, "days": 30, "label": "test", "contracts": contracts}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    b["value"]["key"].as_str().unwrap().to_string()
}

async fn get_with(g: &Rig, path: &str, key: &str) -> Got {
    call(&g.r, "GET", path, &[("authorization", &bearer(key))], None).await
}

fn today() -> String {
    day_of(now())
}

/// The tag a server with this ring makes of an unknown key: the first 4 bytes of the HMAC-SHA-256,
/// written independently of the code under test.
fn tag_of(ring: &KeyRing, key: &str) -> String {
    let k = ring.current().unwrap();
    let t = ring
        .mac(
            k.id(),
            "routes.open.address/v1",
            format!("route-key:{key}").as_bytes(),
        )
        .unwrap();
    t[..4].iter().map(|b| format!("{b:02x}")).collect()
}

fn calls(g: &Rig, route: &str, who: Option<&str>) -> u64 {
    g.state.route_calls(route, &today(), "local", who)
}

/// Without `OBOP_SECRET_KEY` in the process, an app's key is not from the environment.
fn environment_has_no_key() -> bool {
    std::env::var_os("OBOP_SECRET_KEY").is_none()
        && std::env::var_os("OBOP_SECRET_KEY_PREVIOUS").is_none()
}

// ---- the counters ---------------------------------------------------------------------------

/// Decision 17: a key nobody holds is counted as the first 8 hexadecimal digits of an HMAC-SHA-256
/// of the key under the pepper: the same key the same way, another key another way, and nothing
/// in the shared store holds the key itself.
#[tokio::test]
async fn an_unknown_key_is_counted_as_eight_digits_of_an_hmac_under_the_pepper() {
    let g = rig(true).await;
    let (a, b) = ("outside-key-a-0123456789", "outside-key-b-9876543210");
    for k in [a, a, b] {
        assert_eq!(get_with(&g, "/api/par/parties", k).await.status, 401);
    }
    let (ta, tb) = (tag_of(&g.ring, a), tag_of(&g.ring, b));
    assert_eq!((ta.len(), tb.len()), (8, 8));
    assert_ne!(ta, tb);
    assert_eq!(calls(&g, "par.list", Some(&format!("unknown:{ta}"))), 2);
    assert_eq!(calls(&g, "par.list", Some(&format!("unknown:{tb}"))), 1);
    // The route's own total counts all three, and the bucket of the days before the tags is empty.
    assert_eq!(calls(&g, "par.list", None), 3);
    assert_eq!(calls(&g, "par.list", Some("unknown")), 0);
    // A counter is keyed by the tag and by nothing that could be turned into the key.
    for n in [&ta, &tb] {
        let k = calls_key(&today(), "par.list", "local", Some(&format!("unknown:{n}")));
        assert!(!k.contains("outside-key"), "{k}");
    }
}

/// The pepper is the one of the open limit, a subkey of a secret key from the environment. A key
/// that obop generated into the database, or the development key, hides nothing, so with one the
/// unknown keys are one count, as before R5.
#[tokio::test]
async fn without_a_secret_key_from_the_environment_unknown_keys_are_one_count() {
    if !environment_has_no_key() {
        return;
    }
    let g = rig(false).await;
    for k in ["outside-key-a-0123456789", "outside-key-b-9876543210"] {
        assert_eq!(get_with(&g, "/api/par/parties", k).await.status, 401);
    }
    assert_eq!(calls(&g, "par.list", Some("unknown")), 2);
    assert_eq!(calls(&g, "par.list", None), 2);
}

/// A made-up key costs the caller nothing, and a tag is a row for 28 days, so a route keeps a row
/// for only a number of different unknown callers a day; the rest is counted together.
#[tokio::test]
async fn the_number_of_unknown_callers_a_route_counts_apart_is_bounded() {
    let g = rig(true).await;
    let extra = 3;
    let mut seen = BTreeSet::new();
    for i in 0..(UNKNOWN_CALLERS_PER_DAY + extra) {
        let key = format!("made-up-key-number-{i:04}");
        seen.insert(tag_of(&g.ring, &key));
        assert_eq!(get_with(&g, "/api/par/parties", &key).await.status, 401);
    }
    // Four billion tags make a clash unlikely; if it happened the test would say so by this line.
    assert_eq!(seen.len() as u64, UNKNOWN_CALLERS_PER_DAY + extra);
    assert_eq!(calls(&g, "par.list", Some("unknown:other")), extra);
    assert_eq!(calls(&g, "par.list", None), UNKNOWN_CALLERS_PER_DAY + extra);
    // A caller that has a row goes on being counted in it, also when the day is full.
    let first = format!("made-up-key-number-{:04}", 0);
    assert_eq!(get_with(&g, "/api/par/parties", &first).await.status, 401);
    assert_eq!(
        calls(
            &g,
            "par.list",
            Some(&format!("unknown:{}", tag_of(&g.ring, &first)))
        ),
        2
    );
}

/// Decision 17: a count per route, per day, per principal and per owner. The principal is the id
/// of the service account; a key at a door it is not for is `refused`, no key `anonymous`.
#[tokio::test]
async fn calls_are_counted_per_route_per_day_per_principal_and_per_owner() {
    let g = rig(true).await;
    let key = key_for(&g, "reports", "base.user", "parties@1").await;
    let other = key_for(&g, "audit", "base.user", "parties@1").await;
    for _ in 0..2 {
        assert_eq!(get_with(&g, "/api/par/parties", &key).await.status, 200);
    }
    assert_eq!(get_with(&g, "/api/par/parties", &other).await.status, 200);
    let unrelated = key_for(&g, "elsewhere", "base.user", "others@1").await;
    assert_eq!(
        get_with(&g, "/api/par/parties", &unrelated).await.status,
        403
    );
    assert_eq!(
        call(&g.r, "GET", "/api/par/parties", &[], None)
            .await
            .status,
        401
    );
    let who = |n: &str| format!("service:{n}");
    assert_eq!(calls(&g, "par.list", None), 5);
    assert_eq!(calls(&g, "par.list", Some(&who("reports"))), 2);
    assert_eq!(calls(&g, "par.list", Some(&who("audit"))), 1);
    assert_eq!(calls(&g, "par.list", Some("refused")), 1);
    assert_eq!(calls(&g, "par.list", Some("anonymous")), 1);
    // Another route, another count; another owner, another count (the upstream service's calls are
    // written by the pass-through, `passthrough_tests`).
    assert_eq!(calls(&g, "par.get", None), 0);
    assert_eq!(
        g.state.route_calls("par.list", &today(), "upstream", None),
        0
    );
    // Another day: the day is part of the key.
    assert_eq!(
        g.state
            .route_calls("par.list", &day_of(now() - 86_400 * 2), "local", None),
        0
    );
}

/// Decision 17: a count is kept 28 days after its day ends and then removed. The expiry is on the
/// counter; the row is removed by the sweep that `obop serve` runs at start and every hour (and by
/// the housekeeping of a sign-in), which a server with route trees runs and a server without does
/// not need.
#[tokio::test]
async fn a_count_lives_28_days_after_its_day_and_the_sweep_removes_the_row() {
    let g = rig(true).await;
    let key = key_for(&g, "reports", "base.user", "parties@1").await;
    assert_eq!(get_with(&g, "/api/par/parties", &key).await.status, 200);
    let b = g.app.store.backend();
    let k = calls_key(&today(), "par.list", "local", None);
    let left = b.counter_ttl_ms(&k).unwrap().expect("the count has an end");
    let day = 86_400_000u64;
    assert!(
        left > 28 * day && left <= 29 * day,
        "{left} ms is not between 28 and 29 days"
    );
    assert_eq!(obop_http::routes::COUNTER_DAYS, 28);
    // A count that ran out is read as nothing, and its row stays until something removes it.
    let old = calls_key("20000101", "par.list", "local", None);
    b.counter_add(&old, 1, false).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    assert_eq!(b.counter_get(&old).unwrap(), 0);
    let removed = g.state.sweep_route_counters().expect("trees are mounted");
    assert!(removed >= 1, "the sweep removed {removed}");
    assert_eq!(b.purge_expired().unwrap(), 0, "the sweep left a row");
    // The live count is still there.
    assert_eq!(calls(&g, "par.list", None), 1);
    // A server with no tree has nothing of this kind to sweep.
    let bare = HttpState::with_mcp(
        g.app.dispatcher.clone(),
        Arc::new(Auth::with_test_config(
            g.app.store.backend(),
            AuthConfig::insecure_dev(),
        )),
        McpConfig::default(),
    );
    assert_eq!(bare.sweep_route_counters(), None);
}

// ---- obop routes status ----------------------------------------------------------------------

async fn status(g: &Rig, who: &str, input: J) -> (u16, J) {
    post(&g.r, Some(who), "/api/route_owner/status", input).await
}

fn row<'a>(rows: &'a J, id: &str) -> &'a J {
    rows.as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id)
        .unwrap_or_else(|| panic!("no row {id} in {rows}"))
}

/// Decision 17: per route, its owner, its calls of the last 28 days by owner, and whether an open
/// route has no limit.
#[tokio::test]
async fn routes_status_prints_the_owner_the_calls_by_owner_and_an_open_route_with_no_limit() {
    let g = rig(true).await;
    let key = key_for(&g, "reports", "base.user", "parties@1").await;
    for _ in 0..2 {
        assert_eq!(get_with(&g, "/api/par/parties", &key).await.status, 200);
    }
    assert_eq!(
        get_with(&g, "/api/par/parties", "no-such-key-at-all-0")
            .await
            .status,
        401
    );
    // The calls an upstream service answered are written by the pass-through; here they are put
    // where it puts them: three today, and on the 27th day back (the oldest of the window).
    let b = g.app.store.backend();
    let n = now();
    let put = |day: String, times: u64| {
        for _ in 0..times {
            b.counter_add(
                &calls_key(&day, "par.get", "upstream", None),
                10_000_000,
                false,
            )
            .unwrap();
        }
    };
    put(day_of(n), 3);
    put(day_of(n - 27 * 86_400), 4);
    // Day 28 back is outside the window: it must not be counted.
    put(day_of(n - 28 * 86_400), 100);

    let (s, body) = status(&g, &g.root, json!({})).await;
    assert_eq!(s, 200, "{body}");
    let rows = &body["value"];
    assert_eq!(rows.as_array().unwrap().len(), 7, "{rows}");
    let list = row(rows, "par.list");
    assert_eq!(list["owner"], "local");
    assert_eq!(list["source"], "build");
    assert_eq!(list["calls_local"], 3);
    assert_eq!(list["calls_upstream"], 0);
    assert_eq!(list["calls"], 3);
    assert_eq!(list["idle"], false);
    assert_eq!(list["access"], "key");
    assert_eq!(list["contract"], "parties@1");
    assert_eq!(list["methods"], "GET");
    let get = row(rows, "par.get");
    assert_eq!(get["calls_upstream"], 7, "{get}");
    assert_eq!(get["calls_local"], 0);
    assert_eq!(get["calls"], 7);
    // A route with no call in the window says so.
    let idle = row(rows, "par.products");
    assert_eq!(idle["calls"], 0);
    assert_eq!(idle["idle"], true);
    // An open route says whether it has a limit; a route with a key has no such field to read.
    assert_eq!(row(rows, "par.pub")["no_limit"], true);
    assert_eq!(row(rows, "par.pub")["limit_per_day"], J::Null);
    assert_eq!(row(rows, "par.pub")["access"], "open");
    assert_eq!(row(rows, "par.cap")["no_limit"], false);
    assert_eq!(row(rows, "par.cap")["limit_per_day"], 5);
    assert_eq!(list["no_limit"], false);

    // One route, and one caller.
    let (s, one) = status(
        &g,
        &g.root,
        json!({"id": "par.list", "caller": "service:reports"}),
    )
    .await;
    assert_eq!(s, 200, "{one}");
    assert_eq!(one["value"].as_array().unwrap().len(), 1);
    assert_eq!(one["value"][0]["caller_calls"], 2);
    assert_eq!(one["value"][0]["caller"], "service:reports");
    let (s, _) = status(&g, &g.root, json!({"id": "par.nope"})).await;
    assert_ne!(s, 200);
    let (s, _) = status(&g, &g.root, json!({"caller": "two words"})).await;
    assert_ne!(s, 200);
}

/// The owner of a route an upstream service can answer is read as the pass-through reads it: the
/// operator's record, else the owner the build declared.
#[tokio::test]
async fn routes_status_names_the_owner_a_record_or_the_build_gave() {
    use obop_http::passthrough::{Owner, Upstream};
    let (app, auth) = {
        let app = App::new();
        app.seed_demo();
        let auth = Arc::new(Auth::with_test_config(
            app.store.backend(),
            AuthConfig::insecure_dev(),
        ));
        auth.create_user("root", PW, &["platform.admin".to_string()])
            .unwrap();
        app.register_accounts(auth.clone() as Arc<dyn Authenticator>);
        (app, auth)
    };
    let upstream = RouteTree::new("parties", "par")
        .upstream(Upstream::new("https://upstream.example.test"))
        .route(
            Route::new(
                "par.list",
                "parties@1",
                Verb::Get,
                "/parties",
                "party.search",
                "base.user",
            )
            .pass_through(Owner::Upstream),
        );
    // The command line declares the trees of the build as an app is made, with no server.
    app.dispatcher
        .add_route_targets(obop_http::routes::targets_of(&upstream));
    app.dispatcher.add_route_facts(facts_of(&upstream));
    let state = HttpState::with_mcp(app.dispatcher.clone(), auth, McpConfig::default());
    let r = obop_http::router(state, None);
    let root = token(&r, "root").await;
    let (s, b) = post(&r, Some(&root), "/api/route_owner/status", json!({})).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["value"][0]["owner"], "upstream");
    assert_eq!(b["value"][0]["source"], "start");
    let (s, b) = post(
        &r,
        Some(&root),
        "/api/route_owner/set",
        json!({"id": "par.list", "owner": "local"}),
    )
    .await;
    // The operator group is held by name; an administrator who does not hold it is refused.
    assert_ne!(s, 200, "{b}");
    let mut record = obop_storage::Fields::new();
    record.insert("owner".into(), json!("local"));
    app.store
        .backend()
        .insert(route_owner::MODEL, "par.list", &record)
        .unwrap();
    let (_, b) = post(&r, Some(&root), "/api/route_owner/status", json!({})).await;
    assert_eq!(b["value"][0]["owner"], "local");
    assert_eq!(b["value"][0]["source"], "record");
}

/// The group of the operators reads the status; nobody else does. The same command is on REST, MCP
/// and the command line, as every command of the registry is.
#[tokio::test]
async fn routes_status_is_for_the_operators_and_is_on_every_surface() {
    let g = rig(true).await;
    let (s, _) = status(&g, &token(&g.r, "ada").await, json!({})).await;
    assert_ne!(s, 200, "a person without routes.operator read the status");
    let key = key_for(&g, "reports", "base.user", "parties@1").await;
    let (s, _) = status(&g, &key, json!({})).await;
    assert_ne!(s, 200, "a contract key read the status");
    let operator = Principal::user("op", &["routes.operator"]);
    for surface in [Surface::Rest, Surface::Mcp, Surface::Cli] {
        assert!(
            g.app
                .dispatcher
                .visible(surface, &operator)
                .iter()
                .any(|c| c == "route_owner.status"),
            "{surface:?} has no route_owner.status"
        );
        assert!(
            !g.app
                .dispatcher
                .visible(surface, &Principal::user("ada", &["base.user"]))
                .iter()
                .any(|c| c == "route_owner.status"),
            "{surface:?} shows route_owner.status to a person without the group"
        );
    }
}

// ---- the contract documents ------------------------------------------------------------------

const DOC: &str = "/api/openapi-parties@1.json";

fn paths_of(doc: &J) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    for (path, item) in doc["paths"].as_object().unwrap() {
        for verb in item.as_object().unwrap().keys() {
            out.insert((path.clone(), verb.clone()));
        }
    }
    out
}

/// Decision 17: the document is generated from the data the router is built from. Every route of
/// the contract is in it, with its method and path, and nothing else is.
#[tokio::test]
async fn the_contract_document_lists_exactly_the_routes_of_the_contract() {
    let g = rig(true).await;
    let r = call(
        &g.r,
        "GET",
        DOC,
        &[("authorization", &bearer(&g.root))],
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.header("x-obop-contract"), "parties@1");
    assert_eq!(r.header("cache-control"), "private, no-store");
    let doc = r.json();
    assert_eq!(doc["openapi"], "3.1.0");
    assert_eq!(doc["info"]["x-obop-contract"], "parties@1");
    let want: BTreeSet<(String, String)> = tree()
        .routes
        .iter()
        .flat_map(|route| {
            route
                .verbs
                .iter()
                .map(move |v| (format!("/api/par{}", route.path), v.as_str().to_lowercase()))
        })
        .collect();
    assert_eq!(paths_of(&doc), want);
    // The other contract's route is not in it.
    assert!(!doc.to_string().contains("/api/oth/"), "{doc}");
    // What the routes read: the path part, the query, the body, and the success status.
    let get = &doc["paths"]["/api/par/parties/{id}"]["get"];
    assert_eq!(get["parameters"][0]["name"], "id");
    assert_eq!(get["parameters"][0]["in"], "path");
    assert_eq!(get["parameters"][0]["required"], true);
    let list = &doc["paths"]["/api/par/parties"]["get"];
    assert_eq!(list["parameters"][0]["in"], "query");
    assert_eq!(list["parameters"][0]["schema"]["type"], "integer");
    assert_eq!(list["parameters"][0]["schema"]["default"], 50);
    assert!(
        list["responses"]["200"]["content"]["application/json"]["schema"]["properties"]["items"]
            .is_object()
    );
    let put = &doc["paths"]["/api/par/parties/{id}"]["put"];
    assert_eq!(put["requestBody"]["required"], true);
    assert_eq!(
        put["requestBody"]["content"]["application/json"]["schema"]["required"],
        json!(["title"])
    );
    // A route with a key says how it is read; an open one asks for none and cannot answer 401.
    assert_eq!(list["security"], json!([{"bearer": []}]));
    assert_eq!(
        doc["components"]["securitySchemes"]["bearer"]["scheme"],
        "bearer"
    );
    let open = &doc["paths"]["/api/par/pub/{hash}"]["get"];
    assert_eq!(open["security"], json!([]));
    assert!(open["responses"].get("401").is_none());
    assert!(open["responses"].get("429").is_none());
    assert!(
        doc["paths"]["/api/par/cap/{hash}"]["get"]["responses"]
            .get("429")
            .is_some()
    );
    // It names no command, no model, no group and no operator tool.
    let text = doc.to_string();
    for banned in [
        "party.",
        "product.",
        "base.user",
        "product.user",
        "route_owner",
        "upstream",
    ] {
        assert!(!text.contains(banned), "the document says {banned:?}");
    }
}

/// It cannot drift: every method and path of the document reaches a route of the contract (the
/// answer carries the contract's header, which only a matched route sends).
#[tokio::test]
async fn every_operation_of_the_contract_document_is_a_route_the_server_answers() {
    let g = rig(true).await;
    let key = key_for(&g, "reports", "base.user,product.user", "parties@1").await;
    let doc = get_with(&g, DOC, &key).await;
    assert_eq!(doc.status, 200, "{}", doc.text);
    let doc = doc.json();
    let hash = "0".repeat(64);
    for (path, verb) in paths_of(&doc) {
        let at = path.replace("{id}", "someone").replace("{hash}", &hash);
        let got = call(
            &g.r,
            &verb.to_uppercase(),
            &at,
            &[
                ("authorization", &bearer(&key)),
                ("content-type", "application/json"),
            ],
            Some("{}"),
        )
        .await;
        assert_eq!(
            got.header("x-obop-contract"),
            "parties@1",
            "{verb} {path} reached no route: {} {}",
            got.status,
            got.text
        );
    }
}

/// Decision 17: only a principal that holds the group of the contract's routes reads it, and it
/// sees the routes of the groups it holds.
#[tokio::test]
async fn the_contract_document_is_served_only_to_a_principal_that_holds_the_group() {
    let g = rig(true).await;
    // No key: 401, whether or not the contract exists.
    for at in [DOC, "/api/openapi-nothing@1.json"] {
        let r = call(&g.r, "GET", at, &[], None).await;
        assert_eq!(r.status, 401, "{at}: {}", r.text);
    }
    // A key nobody holds.
    assert_eq!(get_with(&g, DOC, "no-such-key-at-all-0").await.status, 401);
    // A person without the group, and a contract key whose account lacks it, are told what a
    // stranger is told of a contract that does not exist: one 404, with one body.
    let nothing = get_with(&g, "/api/openapi-nothing@1.json", &g.root).await;
    assert_eq!(nothing.status, 404);
    let stranger = call(
        &g.r,
        "GET",
        DOC,
        &[("authorization", &bearer(&token(&g.r, "pat").await))],
        None,
    )
    .await;
    // `pat` holds `product.user`, a group of one route of the contract, so `pat` reads the part
    // of the contract that group holds, and not the routes of `base.user`.
    assert_eq!(stranger.status, 200, "{}", stranger.text);
    let seen = paths_of(&stranger.json());
    assert!(seen.contains(&("/api/par/products".to_string(), "get".to_string())));
    assert!(!seen.contains(&("/api/par/parties".to_string(), "get".to_string())));
    // The open routes of the contract are public, so they are in it.
    assert!(seen.contains(&("/api/par/pub/{hash}".to_string(), "get".to_string())));
    let nobody = key_for(&g, "empty", "sales.user", "parties@1").await;
    let r = get_with(&g, DOC, &nobody).await;
    assert_eq!(r.status, 404, "{}", r.text);
    assert_eq!(
        r.text, nothing.text,
        "a hidden contract and a missing one differ"
    );
    // A contract key of the account that holds the group reads its own contract.
    let reports = key_for(&g, "reports", "base.user", "parties@1").await;
    let mine = get_with(&g, DOC, &reports).await;
    assert_eq!(mine.status, 200, "{}", mine.text);
    let seen = paths_of(&mine.json());
    assert!(seen.contains(&("/api/par/parties".to_string(), "get".to_string())));
    assert!(!seen.contains(&("/api/par/products".to_string(), "get".to_string())));
    // A key of another contract, and a core key, are at a door they are not for.
    let elsewhere = key_for(&g, "elsewhere", "base.user", "others@1").await;
    let r = get_with(&g, DOC, &elsewhere).await;
    assert_eq!(r.status, 403, "{}", r.text);
    assert_eq!(r.json()["code"], "service_account");
    let core = key_for(&g, "core", "base.user", "").await;
    assert_eq!(get_with(&g, DOC, &core).await.status, 403);
    // The administrator holds every group.
    assert_eq!(get_with(&g, DOC, &g.root).await.status, 200);
}

/// The document is at one address and answers as the API does everywhere else: another name under
/// `/api/` is the same 404 as before, the percent-encoded form of the contract's `@` works, and
/// only GET reads it.
#[tokio::test]
async fn the_contract_document_address_changes_no_other_answer_of_the_api() {
    let g = rig(true).await;
    let auth = [("authorization", bearer(&g.root))];
    let h = [("authorization", auth[0].1.as_str())];
    for at in [
        "/api/zzz",
        "/api/openapi-parties.json",
        "/api/openapi-x@1",
        "/api/openapi-.json",
    ] {
        let r = call(&g.r, "GET", at, &h, None).await;
        assert_eq!(r.status, 404, "{at}: {}", r.text);
        assert_eq!(r.json()["code"], "not_found", "{at}");
    }
    let plain = call(&g.r, "POST", "/api/zzz", &h, Some("{}")).await;
    assert_eq!(plain.status, 404);
    let r = call(&g.r, "GET", "/api/openapi-parties%401.json", &h, None).await;
    assert_eq!(r.status, 200, "{}", r.text);
    let r = call(&g.r, "POST", DOC, &h, Some("{}")).await;
    assert_eq!(r.status, 405, "{}", r.text);
    // The instance's own description is where it was.
    let r = call(&g.r, "GET", "/api/openapi.json", &h, None).await;
    assert_eq!(r.status, 200);
    // A tree's own path under its prefix is still the tree's.
    let r = call(&g.r, "GET", "/api/par/zzz", &h, None).await;
    assert_eq!(r.status, 404);
}
