//! D102 part 2, package R4 (binary routes and the limit of open routes) through the whole
//! program: the real router, the real dispatcher with the stock modules and the bundled `documents`
//! and `ecommerce` packages, the real authenticator, service keys, and the blob store. The named
//! acceptance tests are the functions below.

use crate::app::App;
use crate::mfa_tests::{PW, post, token};
use crate::routes_tests::{Got, bearer, call};
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use obop_auth::{Auth, AuthConfig};
use obop_commands::Authenticator;
use obop_http::HttpState;
use obop_http::mcp::McpConfig;
use obop_http::routes::{
    Bind, CorsMode, ErrorShape, Out, Render, Route, RouteError, RouteTree, Shaped, Verb,
};
use obop_media::fixtures as fx;
use obop_pkg::{Bundled, Marketplace};
use serde_json::{Value as J, json};
use std::sync::Arc;
use tower::ServiceExt;

/// The hash of nothing: a well formed id that no blob has.
const NOBODY: &str = "0000000000000000000000000000000000000000000000000000000000000000";

struct Rig {
    r: axum::Router,
    state: Arc<HttpState>,
    app: App,
    root: String,
}

fn make_app(seed_shop: bool) -> (App, Arc<Auth>) {
    let app = App::new();
    app.seed_demo();
    for id in ["website", "ecommerce", "documents"] {
        app.installer
            .install(&Bundled.fetch(id).unwrap(), "marketplace", "test")
            .unwrap();
    }
    if seed_shop {
        obop_site::seed::seed(&app.store, &app.dispatcher).unwrap();
    }
    let auth = Arc::new(Auth::with_test_config(
        app.store.backend(),
        AuthConfig::insecure_dev(),
    ));
    for (name, groups) in [
        ("root", vec!["platform.admin"]),
        ("dora", vec!["documents.user"]),
        ("mia", vec!["documents.manager", "documents.user"]),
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
    (app, auth)
}

fn state_of(app: &App, auth: Arc<Auth>) -> Arc<HttpState> {
    HttpState::with_mcp(app.dispatcher.clone(), auth, McpConfig::default())
}

async fn rig_with(trees: Vec<RouteTree>, seed_shop: bool) -> Result<Rig, RouteError> {
    let (app, auth) = make_app(seed_shop);
    let state = state_of(&app, auth);
    state.set_route_trees(trees)?;
    let r = obop_http::router(state.clone(), None);
    let root = token(&r, "root").await;
    Ok(Rig {
        r,
        state,
        app,
        root,
    })
}

async fn rig(trees: Vec<RouteTree>) -> Rig {
    rig_with(trees, false).await.unwrap()
}

/// A service account with `groups` and one key of the contract `files@1`, made by root over REST.
async fn key_for(g: &Rig, name: &str, groups: &str) -> String {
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
        json!({"account": name, "days": 30, "label": "test", "contracts": "files@1"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    b["value"]["key"].as_str().unwrap().to_string()
}

async fn upload(g: &Rig, field: &str, content_type: &str, bytes: Vec<u8>) -> String {
    upload_named(g, field, content_type, "shot.png", bytes).await
}

async fn upload_named(
    g: &Rig,
    field: &str,
    content_type: &str,
    name: &str,
    bytes: Vec<u8>,
) -> String {
    let req = Request::post(format!("/api/blobs?field={field}&filename={name}"))
        .header("content-type", content_type)
        .header("authorization", format!("Bearer {}", g.root))
        .body(Body::from(bytes))
        .unwrap();
    let resp = g.r.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(status, 201, "{}", String::from_utf8_lossy(&bytes));
    let v: J = serde_json::from_slice(&bytes).unwrap();
    v["id"].as_str().unwrap().to_string()
}

/// A private product that holds a fresh picture; its blob id and the product's id.
async fn product_with_picture(g: &Rig, seed: u8) -> (String, String) {
    let blob = upload(g, "product.image", "image/png", fx::png(16, 16, seed)).await;
    let (s, v) = post(
        &g.r,
        Some(&g.root),
        "/api/product/create",
        json!({"name": format!("Teapot {seed}"), "image": blob}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    (blob, v["value"]["id"].as_str().unwrap().to_string())
}

/// A restricted Document, owned by `dora`, that holds a fresh PDF; the blob id and the record id.
async fn restricted_document(g: &Rig, n: u32) -> (String, String) {
    let blob = upload(
        g,
        "documents_document.attachment",
        "application/pdf",
        crate::sign_tests::pdf(n),
    )
    .await;
    let (s, v) = post(
        &g.r,
        Some(&g.root),
        "/api/documents_document/create",
        json!({"title": "Private", "kind": "contract", "confidentiality": "restricted",
               "state": "draft", "owner": "dora", "attachment": blob}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    (blob, v["value"]["id"].as_str().unwrap().to_string())
}

/// The id of the picture of a published listing of the seeded shop: public.
fn public_picture(g: &Rig) -> String {
    let b = g.app.store.backend();
    let listing = b
        .list("ecommerce_listing")
        .unwrap()
        .into_iter()
        .find(|(_, l)| l["slug"] == "sencha-green-tea")
        .expect("the seeded listing");
    listing.1["image"].as_str().unwrap().to_string()
}

/// The tree of these tests: files by hash for a key, the file of a product's field, and open routes.
fn files() -> RouteTree {
    RouteTree::new("files", "files")
        .route(Route::blob_by_hash(
            "files.product",
            "files@1",
            "/product/{hash}",
            "hash",
            "product.user",
        ))
        .route(Route::blob_by_hash(
            "files.doc",
            "files@1",
            "/doc/{hash}",
            "hash",
            "documents.user",
        ))
        .route(
            Route::blob_of_field(
                "files.pimage",
                "files@1",
                "/products/{id}/image",
                "product.get",
                "product.user",
                "image",
            )
            .bind(Bind::path("id", "id")),
        )
        .route(
            Route::blob_by_hash("files.open", "files@1", "/open/{hash}", "hash", "")
                .open()
                .open_limit_per_day(3),
        )
        .route(Route::blob_by_hash("files.free", "files@1", "/free/{hash}", "hash", "").open())
}

async fn get(g: &Rig, path: &str, key: Option<&str>) -> Got {
    match key {
        Some(k) => {
            let v = bearer(k);
            call(&g.r, "GET", path, &[("authorization", &v)], None).await
        }
        None => call(&g.r, "GET", path, &[], None).await,
    }
}

async fn get_with(g: &Rig, path: &str, headers: &[(&str, &str)]) -> Got {
    call(&g.r, "GET", path, headers, None).await
}

// ---- binary routes ----------------------------------------------------------------------------

#[tokio::test]
async fn a_binary_route_serves_the_file_with_the_type_and_validator_of_the_blob() {
    let g = rig(vec![files()]).await;
    let key = key_for(&g, "reader", "product.user").await;
    let (blob, _) = product_with_picture(&g, 1).await;
    let (blob_doc, _) = restricted_document(&g, 1).await;

    let got = get(&g, &format!("/api/files/product/{blob}"), Some(&key)).await;
    assert_eq!(got.status, 200, "{}", got.text);
    assert_eq!(got.header("content-type"), "image/png");
    assert_eq!(got.header("etag"), format!("\"{blob}\""));
    assert_eq!(got.header("x-obop-contract"), "files@1");
    assert_eq!(got.header("x-content-type-options"), "nosniff");
    assert!(got.header("content-security-policy").contains("sandbox"));
    assert!(got.header("content-disposition").starts_with("inline"));
    assert!(got.text.contains("PNG"), "the bytes of a PNG");
    assert!(got.header("content-length").parse::<usize>().unwrap() > 0);

    // The type is the blob's own, not the route's: a PDF through a route of documents.
    let doc_key = key_for(&g, "keeper", "documents.manager,documents.user").await;
    let pdf = get(&g, &format!("/api/files/doc/{blob_doc}"), Some(&doc_key)).await;
    assert_eq!(pdf.status, 200, "{}", pdf.text);
    assert_eq!(pdf.header("content-type"), "application/pdf");
    assert!(pdf.header("content-disposition").starts_with("attachment"));

    // A HEAD request has the headers and no body; the bytes are not asked for twice by a caller.
    let v = bearer(&key);
    let head = call(
        &g.r,
        "HEAD",
        &format!("/api/files/product/{blob}"),
        &[("authorization", &v)],
        None,
    )
    .await;
    assert_eq!(head.status, 200);
    assert_eq!(head.header("etag"), format!("\"{blob}\""));
    assert!(head.text.is_empty());

    // No key, no file; an id that is not a hash is a 404 and never a path.
    assert_eq!(
        get(&g, &format!("/api/files/product/{blob}"), None)
            .await
            .status,
        401
    );
    for bad in [
        "..%2F..%2Fetc%2Fpasswd",
        "ABCDEF",
        &blob.to_uppercase(),
        &blob[..63],
        NOBODY,
    ] {
        let got = get(&g, &format!("/api/files/product/{bad}"), Some(&key)).await;
        assert_eq!(got.status, 404, "{bad}: {}", got.text);
        assert_eq!(got.json()["code"], "blob_not_found");
        assert_eq!(got.header("cache-control"), "no-store");
    }
}

#[tokio::test]
async fn a_matching_if_none_match_answers_304_only_after_the_read_gate() {
    let g = rig(vec![files()]).await;
    let holder = key_for(&g, "holder", "product.user").await;
    let stranger = key_for(&g, "stranger", "documents.user").await;
    let (blob, product) = product_with_picture(&g, 2).await;
    let path = format!("/api/files/product/{blob}");
    let etag = format!("\"{blob}\"");

    let v = bearer(&holder);
    let again = get_with(
        &g,
        &path,
        &[("authorization", &v), ("if-none-match", &etag)],
    )
    .await;
    assert_eq!((again.status, again.text.len()), (304, 0));
    assert_eq!(again.header("etag"), etag);
    assert_eq!(again.header("cache-control"), "private, no-cache");
    // A list of validators and a weak one match as well.
    let list = format!("\"nope\", W/{etag}");
    let again = get_with(
        &g,
        &path,
        &[("authorization", &v), ("if-none-match", &list)],
    )
    .await;
    assert_eq!(again.status, 304);
    // A validator that is not the blob's gets the file.
    let other = get_with(
        &g,
        &path,
        &[("authorization", &v), ("if-none-match", "\"nope\"")],
    )
    .await;
    assert_eq!(other.status, 200);

    // The gate runs first: a key that may not read the file gets 404 with the validator, never 304.
    let v = bearer(&stranger);
    let no = get_with(
        &g,
        &path,
        &[("authorization", &v), ("if-none-match", &etag)],
    )
    .await;
    assert_eq!(no.status, 404);

    // And a key that lost the file loses it at the next request: delete the product.
    let (s, _) = post(
        &g.r,
        Some(&g.root),
        "/api/product/delete",
        json!({"id": product}),
    )
    .await;
    assert_eq!(s, 200);
    let v = bearer(&holder);
    let gone = get_with(
        &g,
        &path,
        &[("authorization", &v), ("if-none-match", &etag)],
    )
    .await;
    assert_eq!(gone.status, 404);
}

#[tokio::test]
async fn an_authenticated_binary_route_applies_the_groups_and_the_row_rules_of_a_read() {
    let g = rig(vec![files()]).await;
    let (blob, _) = restricted_document(&g, 2).await;
    let path = format!("/api/files/doc/{blob}");
    let user_key = key_for(&g, "plain", "documents.user").await;
    let manager_key = key_for(&g, "manager", "documents.manager,documents.user").await;
    let product_key = key_for(&g, "other", "product.user").await;

    // A row rule: the Document is restricted, so an account that merely holds `documents.user` does
    // not see its record and does not get its file; the group of the route is not enough.
    let plain = get(&g, &path, Some(&user_key)).await;
    assert_eq!(plain.status, 404, "{}", plain.text);
    assert_eq!(plain.json()["code"], "blob_not_found");
    // The manager sees every record.
    assert_eq!(get(&g, &path, Some(&manager_key)).await.status, 200);
    // The group of the route: an account without `documents.user` is refused before the file is
    // looked at, as at every route.
    assert_eq!(get(&g, &path, Some(&product_key)).await.status, 404);

    // The same answers as the other door, by a person with the same groups.
    for (user, want) in [("dora", 200), ("mia", 200)] {
        let t = token(&g.r, user).await;
        let resp = get(&g, &format!("/api/blobs/{blob}"), Some(&t)).await;
        assert_eq!(resp.status, want, "{user}");
    }
    let plain_person = {
        let t = token(&g.r, "pat").await;
        get(&g, &format!("/api/blobs/{blob}"), Some(&t)).await
    };
    assert_eq!(plain_person.status, 404);
}

#[tokio::test]
async fn a_field_route_serves_the_file_a_record_holds_and_the_commands_checks_apply() {
    let g = rig(vec![files()]).await;
    let key = key_for(&g, "reader", "product.user").await;
    let outsider = key_for(&g, "outsider", "documents.user").await;
    let (blob, product) = product_with_picture(&g, 3).await;
    let path = format!("/api/files/products/{product}/image");

    let got = get(&g, &path, Some(&key)).await;
    assert_eq!(got.status, 200, "{}", got.text);
    assert_eq!(got.header("content-type"), "image/png");
    assert_eq!(got.header("etag"), format!("\"{blob}\""));
    // The name is the record's own, and the file is not addressed by a hash: no shared cache.
    assert!(got.header("content-disposition").contains("shot.png"));
    assert_eq!(got.header("cache-control"), "private, no-cache");

    // A key without the group of the route, a record that is not there and a record without a
    // file are answered as a file that is not there.
    assert_eq!(get(&g, &path, Some(&outsider)).await.status, 404);
    let missing = get(&g, "/api/files/products/nope/image", Some(&key)).await;
    assert_eq!(missing.status, 404, "{}", missing.text);
    let (s, v) = post(
        &g.r,
        Some(&g.root),
        "/api/product/create",
        json!({"name": "No picture"}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let bare = v["value"]["id"].as_str().unwrap();
    let none = get(&g, &format!("/api/files/products/{bare}/image"), Some(&key)).await;
    assert_eq!(none.status, 404);
}

#[tokio::test]
async fn the_cache_header_is_sent_only_where_the_content_is_addressed_by_a_hash_and_open() {
    let g = rig_with(vec![files()], true).await.unwrap();
    let key = key_for(&g, "reader", "product.user").await;
    let (blob, product) = product_with_picture(&g, 4).await;
    let public = public_picture(&g);

    // An open route whose content is addressed by a hash in the path: the header of Decision 16.
    let open = get(&g, &format!("/api/files/open/{public}"), None).await;
    assert_eq!(open.status, 200, "{}", open.text);
    assert_eq!(
        open.header("cache-control"),
        "public, max-age=86400, s-maxage=604800, immutable"
    );
    // A route with a key, even by hash: ask again at each use, and never a shared copy.
    let keyed = get(&g, &format!("/api/files/product/{blob}"), Some(&key)).await;
    assert_eq!(keyed.header("cache-control"), "private, no-cache");
    assert!(
        keyed
            .all("vary")
            .to_ascii_lowercase()
            .contains("authorization")
    );
    // A file read from a field is not addressed by a hash.
    let field = get(
        &g,
        &format!("/api/files/products/{product}/image"),
        Some(&key),
    )
    .await;
    assert_eq!(field.header("cache-control"), "private, no-cache");
    // A refusal is never stored whatever the route says.
    let refused = get(&g, &format!("/api/files/open/{NOBODY}"), None).await;
    assert_eq!(refused.status, 404);
    assert_eq!(refused.header("cache-control"), "no-store");

    // A route cannot set its own: the header is obop's to decide.
    let cached = RouteTree::new("files", "files").route(
        Route::blob_by_hash("files.x", "files@1", "/x/{hash}", "hash", "product.user")
            .cache("public, max-age=31536000"),
    );
    let err = rig_with(vec![cached], false).await.err().expect("refused");
    assert!(err.0.contains("cache header of a binary route"), "{err}");
}

#[tokio::test]
async fn range_requests_are_not_answered_and_the_route_says_so() {
    let g = rig_with(vec![files()], true).await.unwrap();
    let key = key_for(&g, "reader", "product.user").await;
    let (blob, _) = product_with_picture(&g, 5).await;
    let whole = get(&g, &format!("/api/files/product/{blob}"), Some(&key)).await;
    let v = bearer(&key);
    let ranged = get_with(
        &g,
        &format!("/api/files/product/{blob}"),
        &[("authorization", &v), ("range", "bytes=0-9")],
    )
    .await;
    // The whole file, 200, and no promise of ranges.
    assert_eq!(ranged.status, 200);
    assert_eq!(ranged.text.len(), whole.text.len());
    assert_eq!(ranged.header("accept-ranges"), "none");
    assert!(!ranged.has("content-range"));
    let public = public_picture(&g);
    let open = get_with(
        &g,
        &format!("/api/files/open/{public}"),
        &[("range", "bytes=0-9")],
    )
    .await;
    assert_eq!(open.status, 200);
    assert_eq!(open.header("accept-ranges"), "none");
}

// ---- open routes ------------------------------------------------------------------------------

#[tokio::test]
async fn an_open_route_never_gives_the_name_another_holder_gave_the_same_bytes() {
    let g = rig_with(vec![files()], true).await.unwrap();
    let public = public_picture(&g);
    // The bytes of the public picture, uploaded again under a telling name and held by a private
    // record: one blob, two holders.
    let resp =
        g.r.clone()
            .oneshot(
                Request::get(format!("/api/files/free/{public}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    let again = upload_named(&g, "product.image", "image/png", "salary-of-ann.png", bytes).await;
    assert_eq!(again, public, "the same bytes are one blob");
    let (s, v) = post(
        &g.r,
        Some(&g.root),
        "/api/product/create",
        json!({"name": "Private", "image": again}),
    )
    .await;
    assert_eq!(s, 200, "{v}");

    let got = get(&g, &format!("/api/files/free/{public}"), None).await;
    assert_eq!(got.status, 200);
    assert_eq!(got.header("content-disposition"), "inline");
    assert!(
        got.h
            .values()
            .all(|v| !String::from_utf8_lossy(v.as_bytes()).contains("salary")),
        "{:?}",
        got.h
    );
}

#[tokio::test]
async fn an_open_route_serves_a_public_file_and_never_a_private_one() {
    let g = rig_with(vec![files()], true).await.unwrap();
    let public = public_picture(&g);
    let (private, _) = product_with_picture(&g, 6).await;
    let (document, _) = restricted_document(&g, 3).await;

    let got = get(&g, &format!("/api/files/free/{public}"), None).await;
    assert_eq!(got.status, 200, "{}", got.text);
    assert_eq!(got.header("content-type"), "image/png");
    assert_eq!(got.header("etag"), format!("\"{public}\""));
    assert_eq!(got.header("x-obop-contract"), "files@1");
    assert_eq!(
        got.header("cache-control"),
        "public, max-age=86400, s-maxage=604800, immutable"
    );
    assert_eq!(got.header("cross-origin-resource-policy"), "cross-origin");
    // Nobody's key is read, and the answer does not depend on one, so a cache may share it.
    assert!(!got.has("vary"), "{}", got.all("vary"));
    let with_key = get(&g, &format!("/api/files/free/{public}"), Some("junk")).await;
    assert_eq!(with_key.status, 200);
    assert_eq!(with_key.text, got.text);

    // Revalidation.
    let etag = format!("\"{public}\"");
    let again = get_with(
        &g,
        &format!("/api/files/free/{public}"),
        &[("if-none-match", &etag)],
    )
    .await;
    assert_eq!((again.status, again.text.len()), (304, 0));

    // A file that no published record holds, in a public field, is not public: not a picture of a
    // private product, not a restricted document, not an id nobody has. All the same 404.
    for id in [private.as_str(), document.as_str(), NOBODY] {
        let r = get(&g, &format!("/api/files/free/{id}"), None).await;
        assert_eq!(r.status, 404, "{id}");
        assert_eq!(r.json()["code"], "blob_not_found");
    }
    // The same file is reachable through the route that has a key when the key may read it.
    let key = key_for(&g, "reader", "product.user").await;
    let (blob, _) = product_with_picture(&g, 7).await;
    assert_eq!(
        get(&g, &format!("/api/files/product/{blob}"), Some(&key))
            .await
            .status,
        200
    );
    assert_eq!(
        get(&g, &format!("/api/files/free/{blob}"), None)
            .await
            .status,
        404
    );

    // The calls are counted, with no address.
    let day = day_today();
    assert!(
        g.state
            .route_calls("files.free", &day, "local", Some("anonymous"))
            >= 6
    );
}

/// `YYYYMMDD` of now (UTC), without a date crate.
fn day_today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let days = (secs / 86_400) as i64;
    // Civil from days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}{m:02}{d:02}")
}

#[tokio::test]
async fn an_open_route_limit_counts_only_behind_trust_proxy() {
    let g = rig_with(vec![files()], true).await.unwrap();
    let public = public_picture(&g);
    let path = format!("/api/files/open/{public}");
    let xff = [("x-forwarded-for", "203.0.113.7")];

    // Not behind a proxy that is trusted: the address cannot be believed, so nothing is counted
    // and nothing is limited, however often it is asked.
    for _ in 0..10 {
        assert_eq!(get_with(&g, &path, &xff).await.status, 200);
    }
    // Behind one: three calls a day for an address, then 429 with the seconds to the end of the day.
    g.state.set_trust_proxy(true);
    for n in 1..=3 {
        assert_eq!(get_with(&g, &path, &xff).await.status, 200, "call {n}");
    }
    let over = get_with(&g, &path, &xff).await;
    assert_eq!(over.status, 429, "{}", over.text);
    let wait: u64 = over.header("retry-after").parse().expect("Retry-After");
    assert!((1..=86_400).contains(&wait), "{wait}");
    assert_eq!(over.json()["code"], "rate_limited");
    assert_eq!(over.header("cache-control"), "no-store");
    assert_eq!(over.header("x-obop-contract"), "files@1");
    // Another address has its own count; the same address on the other (free) route has none.
    assert_eq!(
        get_with(&g, &path, &[("x-forwarded-for", "203.0.113.8")])
            .await
            .status,
        200
    );
    for _ in 0..6 {
        let r = get_with(&g, &format!("/api/files/free/{public}"), &xff).await;
        assert_eq!(r.status, 200);
    }
    // The address is the one the proxy wrote, the last entry; what a client writes before it does
    // not choose a bucket.
    let spoof = get_with(
        &g,
        &path,
        &[("x-forwarded-for", "198.51.100.1, 203.0.113.7")],
    )
    .await;
    assert_eq!(spoof.status, 429);
    let fresh = get_with(
        &g,
        &path,
        &[("x-forwarded-for", "203.0.113.7, 198.51.100.77")],
    )
    .await;
    assert_eq!(fresh.status, 200);
    // A call with no usable address from the proxy is not counted: it would put everybody behind a
    // misconfigured proxy into one bucket.
    for headers in [
        vec![],
        vec![("x-forwarded-for", "not-an-address")],
        vec![("x-forwarded-for", "")],
    ] {
        for _ in 0..6 {
            assert_eq!(
                get_with(&g, &path, &headers).await.status,
                200,
                "{headers:?}"
            );
        }
    }
    // Switched off again, the limit does not count (and a count already made is not read).
    g.state.set_trust_proxy(false);
    assert_eq!(get_with(&g, &path, &xff).await.status, 200);
}

#[tokio::test]
async fn the_open_limit_is_per_address_and_an_ipv6_address_counts_as_its_64() {
    let g = rig_with(vec![files()], true).await.unwrap();
    g.state.set_trust_proxy(true);
    let public = public_picture(&g);
    let path = format!("/api/files/open/{public}");
    // Three calls from three addresses of one /64 are three calls of one caller.
    for a in [
        "2001:db8:1:2::1",
        "2001:db8:1:2:ffff::9",
        "[2001:db8:1:2::77]:5000",
    ] {
        assert_eq!(
            get_with(&g, &path, &[("x-forwarded-for", a)]).await.status,
            200,
            "{a}"
        );
    }
    let over = get_with(&g, &path, &[("x-forwarded-for", "2001:db8:1:2::abcd")]).await;
    assert_eq!(over.status, 429);
    // Another /64 is another caller; so is the IPv4 address of the same number.
    for a in ["2001:db8:1:3::1", "192.0.2.1"] {
        assert_eq!(
            get_with(&g, &path, &[("x-forwarded-for", a)]).await.status,
            200,
            "{a}"
        );
    }
}

#[tokio::test]
async fn the_address_is_hashed_and_never_stored() {
    // A SQLite file, so that everything the instance stores can be read as bytes afterwards.
    let dir = std::env::temp_dir().join(format!("obop-r4-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("open.db");
    let url = format!("sqlite://{}", file.display());
    let raw = ["203.0.113.250", "2001:db8:7:8:1:2:3:4"];
    let pepper_hex;
    let pepper_raw;
    {
        let store = obop_commands::Store::open(&url).unwrap();
        let app = App::with_store(store);
        for id in ["website", "ecommerce", "documents"] {
            app.installer
                .install(&Bundled.fetch(id).unwrap(), "marketplace", "test")
                .unwrap();
        }
        obop_site::seed::seed(&app.store, &app.dispatcher).unwrap();
        let auth = Arc::new(Auth::with_test_config(
            app.store.backend(),
            AuthConfig::insecure_dev(),
        ));
        let state = state_of(&app, auth);
        state.set_route_trees(vec![files()]).unwrap();
        state.set_trust_proxy(true);
        let r = obop_http::router(state.clone(), None);
        let public = app
            .store
            .backend()
            .list("ecommerce_listing")
            .unwrap()
            .into_iter()
            .find(|(_, l)| l["slug"] == "sencha-green-tea")
            .unwrap()
            .1["image"]
            .as_str()
            .unwrap()
            .to_string();
        for a in raw {
            for _ in 0..4 {
                let got = call(
                    &r,
                    "GET",
                    &format!("/api/files/open/{public}"),
                    &[("x-forwarded-for", a)],
                    None,
                )
                .await;
                assert!(matches!(got.status, 200 | 429), "{}", got.status);
            }
        }
        // The pepper is a subkey of the instance's secret key; it is not a stored value.
        let ring = obop_keys::KeyRing::for_backend(&app.store.backend()).unwrap();
        let sub = ring.current().unwrap().subkey("routes.open.address/v1");
        pepper_hex = obop_keys::hex(&sub);
        pepper_raw = sub.to_vec();
        drop(r);
        drop(state);
    }
    let mut all: Vec<u8> = Vec::new();
    for name in ["open.db", "open.db-wal", "open.db-shm"] {
        if let Ok(b) = std::fs::read(dir.join(name)) {
            all.extend(b);
        }
    }
    assert!(all.len() > 4096, "the database was read");
    let has = |needle: &[u8]| all.windows(needle.len()).any(|w| w == needle);
    for a in raw {
        assert!(!has(a.as_bytes()), "the address {a} is in the database");
    }
    // The counters are there, under a tag.
    assert!(
        has(b"routes.open:"),
        "the counters of the open limit are stored"
    );
    // And what hashes them is not.
    assert!(!has(pepper_hex.as_bytes()), "the pepper is stored (hex)");
    assert!(!has(&pepper_raw), "the pepper is stored (bytes)");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_refusal_of_the_open_limit_takes_the_trees_shape() {
    let tree = files().error_shape(ErrorShape::new("contract", |r| {
        Shaped::json(
            r.status,
            &json!({"ok": false, "kind": r.kind.as_str(), "route": r.route}),
        )
    }));
    let g = rig_with(vec![tree], true).await.unwrap();
    g.state.set_trust_proxy(true);
    let public = public_picture(&g);
    let path = format!("/api/files/open/{public}");
    let xff = [("x-forwarded-for", "203.0.113.9")];
    for _ in 0..3 {
        assert_eq!(get_with(&g, &path, &xff).await.status, 200);
    }
    let over = get_with(&g, &path, &xff).await;
    assert_eq!(over.status, 429);
    assert_eq!(
        over.json(),
        json!({"ok": false, "kind": "rate_limited", "route": "files.open"})
    );
    // obop keeps the header that is not about the body, and nothing is stored.
    assert!(over.header("retry-after").parse::<u64>().is_ok());
    assert_eq!(over.header("cache-control"), "no-store");
    // A file that is not there is told as a missing record, in the same shape.
    let gone = get(&g, &format!("/api/files/free/{NOBODY}"), None).await;
    assert_eq!(gone.status, 404);
    assert_eq!(gone.json()["kind"], "not_found");
}

#[tokio::test]
async fn open_routes_are_listed_with_their_limit() {
    let g = rig(vec![files()]).await;
    let by = |name: &str| {
        g.state
            .open_routes()
            .into_iter()
            .find(|o| o.route == name)
            .unwrap_or_else(|| panic!("{name} is not listed"))
    };
    // Routes with a key are not open routes.
    assert_eq!(g.state.open_routes().len(), 2);
    // Without `--trust-proxy` the limit exists and does not count; the route with none says so.
    let limited = by("files.open");
    assert_eq!(
        (
            limited.limit_per_day,
            limited.counting,
            limited.tree.as_str()
        ),
        (Some(3), false, "files")
    );
    assert_eq!(limited.path, "/open/{hash}");
    let free = by("files.free");
    assert_eq!((free.limit_per_day, free.counting), (None, false));
    g.state.set_trust_proxy(true);
    assert!(by("files.open").counting);
    assert_eq!(by("files.free").limit_per_day, None);
    assert!(!by("files.free").counting);
    // A server with no tree lists nothing.
    let (app, auth) = make_app(false);
    assert!(state_of(&app, auth).open_routes().is_empty());
}

// ---- what stops the start ---------------------------------------------------------------------

#[tokio::test]
async fn a_binary_or_open_route_that_breaks_a_rule_stops_the_start() {
    let tree = |r: Route| RouteTree::new("files", "files").route(r);
    let hash =
        |id: &str, group: &str| Route::blob_by_hash(id, "files@1", "/f/{hash}", "hash", group);
    let cases: Vec<(&str, RouteTree, &str)> = vec![
        (
            "an open route that calls a command",
            tree(
                Route::new("x", "files@1", Verb::Get, "/p", "party.search", "base.user")
                    .open()
                    .render(Render::Rows {
                        fields: vec![Out::same("id")],
                        wrap: None,
                        total: None,
                        carry: vec![],
                    }),
            ),
            "serves a stored file and nothing else",
        ),
        (
            "an open route that reads a field of a record",
            tree(
                Route::blob_of_field(
                    "x",
                    "files@1",
                    "/p/{id}",
                    "product.get",
                    "product.user",
                    "image",
                )
                .bind(Bind::path("id", "id"))
                .open(),
            ),
            "needs an account",
        ),
        (
            "a limit on a route with a key",
            tree(hash("x", "product.user").open_limit_per_day(5)),
            "a limit per address is for an open route",
        ),
        (
            "a limit of nothing",
            tree(hash("x", "").open().open_limit_per_day(0)),
            "would close the route",
        ),
        (
            "a rate a minute on an open route",
            tree(hash("x", "").open().rate_per_minute(10)),
            "no account to count a rate for",
        ),
        (
            "a method that is not GET",
            tree(hash("x", "product.user").also(Verb::Post)),
            "GET (and HEAD) only",
        ),
        (
            "a route with a key and a group nobody declares",
            tree(hash("x", "made.up")),
            "is declared by no module",
        ),
        (
            "a hash the path does not have",
            tree(Route::blob_by_hash(
                "x",
                "files@1",
                "/f/{other}",
                "hash",
                "product.user",
            )),
            "which the path does not have",
        ),
        (
            "a hash route that binds",
            tree(hash("x", "product.user").bind(Bind::fixed("limit", json!(1)))),
            "binds nothing",
        ),
        (
            "a field that is not a file",
            tree(
                Route::blob_of_field(
                    "x",
                    "files@1",
                    "/p/{id}",
                    "product.get",
                    "product.user",
                    "name",
                )
                .bind(Bind::path("id", "id")),
            ),
            "has no image or file field",
        ),
        (
            "a list for a file",
            tree(Route::blob_of_field(
                "x",
                "files@1",
                "/p",
                "product.search",
                "product.user",
                "image",
            )),
            "answers a list or a report",
        ),
        (
            "a command that writes",
            tree(
                Route::blob_of_field(
                    "x",
                    "files@1",
                    "/p/{id}",
                    "product.update",
                    "product.user",
                    "image",
                )
                .bind(Bind::path("id", "id")),
            ),
            "changes records",
        ),
        (
            "a command that does not exist",
            tree(
                Route::blob_of_field(
                    "x",
                    "files@1",
                    "/p/{id}",
                    "nothing.get",
                    "product.user",
                    "image",
                )
                .bind(Bind::path("id", "id")),
            ),
            "does not exist",
        ),
        (
            "a render on a file",
            tree(hash("x", "product.user").render(Render::Empty)),
            "no render",
        ),
        (
            "a success status on a file",
            tree(hash("x", "product.user").ok_status(201)),
            "no success status",
        ),
    ];
    for (what, t, expect) in cases {
        let err = rig_with(vec![t], false)
            .await
            .err()
            .unwrap_or_else(|| panic!("{what}: the start was not refused"));
        assert!(err.0.contains(expect), "{what}: {err}");
    }
    // The routes that are allowed start, with every combination of limit and access.
    rig_with(
        vec![
            tree(hash("a", "product.user"))
                .route(Route::blob_by_hash("b", "files@1", "/g/{hash}", "hash", "").open()),
        ],
        false,
    )
    .await
    .map(|_| ())
    .unwrap_or_else(|e| panic!("{e}"));
    // CORS and a binary route: the wildcard is for an open route's mode, as for any route.
    let open = RouteTree::new("files", "files").route(
        hash("c", "")
            .open()
            .open_limit_per_day(10)
            .cors(CorsMode::Open),
    );
    let g = rig_with(vec![open], true).await.unwrap();
    let public = public_picture(&g);
    let got = get_with(
        &g,
        &format!("/api/files/f/{public}"),
        &[("origin", "https://site.example")],
    )
    .await;
    assert_eq!(got.status, 200);
    assert_eq!(got.header("access-control-allow-origin"), "*");
}

#[tokio::test]
async fn a_key_of_another_contract_is_refused_at_a_binary_route_as_at_every_route() {
    let g = rig(vec![files()]).await;
    let (s, b) = post(
        &g.r,
        Some(&g.root),
        "/api/service_account/add",
        json!({"id": "elsewhere", "description": "a test", "groups": "product.user"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let (s, b) = post(
        &g.r,
        Some(&g.root),
        "/api/service_key/issue",
        json!({"account": "elsewhere", "days": 30, "label": "t", "contracts": "other@1"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let key = b["value"]["key"].as_str().unwrap().to_string();
    let (blob, _) = product_with_picture(&g, 8).await;
    let got = get(&g, &format!("/api/files/product/{blob}"), Some(&key)).await;
    assert_eq!(got.status, 403, "{}", got.text);
    assert_eq!(got.json()["code"], "service_account");
    // And an open route is not a way around: the key of no contract opens nothing there but
    // what is public.
    assert_eq!(
        get(&g, &format!("/api/files/free/{blob}"), Some(&key))
            .await
            .status,
        404
    );
}
