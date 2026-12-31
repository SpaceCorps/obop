//! Static serving for the marketing site (`web/site`), done properly for people, crawlers and
//! AI agents:
//!
//! - an unknown path answers **404** with the body of `/404.html` (never a soft 404);
//! - `/docs/x` redirects (301) to `/docs/x/` when that is a directory with an `index.html`;
//! - `Accept: text/markdown` gets the page's Markdown mirror (`/docs/x/` -> `/docs/x.md`,
//!   `/` -> `/index.md`, `/de/` -> `/de/index.md`) with `Vary: Accept`;
//! - correct content types with charset, ETag and `304`, long-lived caching for fingerprinted
//!   assets, revalidation for pages, `nosniff`, gzip for text;
//! - `/app/` is the sign-up single-page app and falls back to its own `index.html`.
//! - on an explicitly configured public marketing site, unmounted forum/status landing URLs
//!   redirect to `/about/` and retired forum subpages answer 410, as in `site.nginx.conf`.

use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::any,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tower_http::compression::CompressionLayer;

/// A router whose fallback serves `root`; mount it as the control plane's fallback service.
pub fn service(root: PathBuf) -> Router {
    service_with_retired_routes(root, false)
}

/// The retirement policy comes from trusted operator configuration, never request headers.
/// Private control planes retain their ordinary static-site 404 behavior.
pub fn service_with_retired_routes(root: PathBuf, retired_routes: bool) -> Router {
    Router::new()
        .fallback(any(handle))
        .with_state((Arc::new(root), retired_routes))
        .layer(CompressionLayer::new())
}

/// Decode and normalise a request path into safe segments, or `None` if it tries to escape.
fn segments(uri: &Uri) -> Option<Vec<String>> {
    let raw = uri.path();
    let mut out = Vec::new();
    for part in raw.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        let decoded = percent_decode(part)?;
        if decoded == ".." || decoded.contains(['/', '\\', '\0']) {
            return None;
        }
        out.push(decoded);
    }
    Some(out)
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Whether the client asks for Markdown ahead of HTML (`Accept: text/markdown` with q > 0 and
/// not ranked below `text/html`).
fn wants_markdown(h: &HeaderMap) -> bool {
    let Some(accept) = h.get(header::ACCEPT).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let q = |mime: &str| -> Option<f32> {
        accept.split(',').find_map(|part| {
            let mut it = part.trim().split(';');
            (it.next()?.trim().eq_ignore_ascii_case(mime)).then(|| {
                it.find_map(|p| p.trim().strip_prefix("q=").and_then(|v| v.parse().ok()))
                    .unwrap_or(1.0)
            })
        })
    };
    match (q("text/markdown"), q("text/html")) {
        (Some(m), Some(h)) => {
            m > 0.0 && m >= h && accept.find("text/markdown") < accept.find("text/html")
        }
        (Some(m), None) => m > 0.0,
        _ => false,
    }
}

fn is_file(p: &Path) -> bool {
    p.is_file()
}

fn content_type(path: &Path) -> HeaderValue {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let mut s = mime.essence_str().to_string();
    match path.extension().and_then(|e| e.to_str()) {
        Some("md") => s = "text/markdown".into(),
        Some("xml") => s = "application/xml".into(),
        Some("txt") => s = "text/plain".into(),
        _ => {}
    }
    if s.starts_with("text/")
        || s == "application/xml"
        || s == "application/json"
        || s == "image/svg+xml"
        || s == "application/javascript"
        || s == "text/javascript"
    {
        s.push_str("; charset=utf-8");
    }
    HeaderValue::from_str(&s).unwrap_or(HeaderValue::from_static("application/octet-stream"))
}

fn cache_control(path: &Path) -> &'static str {
    // Windows paths use backslashes; the rules below are written with forward slashes.
    let p = path.to_string_lossy().replace('\\', "/");
    let fingerprinted = p.contains("/assets/")
        && path.file_name().is_some_and(|f| {
            f.to_string_lossy().matches('-').count() >= 1 && f.to_string_lossy().len() > 14
        });
    if fingerprinted || p.contains("/fonts/") {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=300, must-revalidate"
    }
}

fn etag(len: u64, mtime: Option<std::time::SystemTime>) -> String {
    let secs = mtime
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    format!("W/\"{len:x}-{secs:x}\"")
}

async fn respond(
    path: &Path,
    status: StatusCode,
    req_headers: &HeaderMap,
    head: bool,
    vary_accept: bool,
) -> Option<Response> {
    let meta = tokio::fs::metadata(path).await.ok()?;
    let tag = etag(meta.len(), meta.modified().ok());
    let mut resp = if status == StatusCode::OK
        && req_headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            == Some(tag.as_str())
    {
        let mut r = Response::new(Body::empty());
        *r.status_mut() = StatusCode::NOT_MODIFIED;
        r
    } else {
        let bytes = tokio::fs::read(path).await.ok()?;
        let mut r = Response::new(if head {
            Body::empty()
        } else {
            Body::from(bytes)
        });
        *r.status_mut() = status;
        r
    };
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, content_type(path));
    h.insert(header::ETAG, HeaderValue::from_str(&tag).ok()?);
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if status == StatusCode::OK {
            cache_control(path)
        } else {
            "no-store"
        }),
    );
    if vary_accept {
        h.insert(header::VARY, HeaderValue::from_static("Accept"));
    }
    Some(resp)
}

async fn handle(
    State((root, retired_routes)): State<(Arc<PathBuf>, bool)>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let head = method == Method::HEAD;
    if method != Method::GET && !head {
        let mut r = StatusCode::METHOD_NOT_ALLOWED.into_response();
        r.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return r;
    }
    let Some(segs) = segments(&uri) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    // The API never answers with the site's HTML pages.
    if segs.first().is_some_and(|s| s == "api") {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(serde_json::json!({
                "error": "not found",
                "code": "not_found",
                "hint": "The control plane API is described at /openapi.json."
            })),
        )
            .into_response();
    }
    // Real forum/status routes take precedence over this static fallback when enabled.
    // Only on a configured public marketing site, match nginx retirement rules. Old forum language
    // queries no longer select content; the about pages have one English canonical.
    let retired_destination = match uri.path() {
        "/community" | "/community/" => Some("/about/community/"),
        "/status" | "/status/" => Some("/about/status/"),
        _ => None,
    };
    if retired_routes && let Some(destination) = retired_destination {
        let mut r = StatusCode::MOVED_PERMANENTLY.into_response();
        r.headers_mut()
            .insert(header::LOCATION, HeaderValue::from_static(destination));
        return r;
    }
    if retired_routes && uri.path().starts_with("/community/") {
        // Unlike the forum landing page, removed categories and threads do not have a
        // one-to-one replacement. A redirect to a generic page would be a soft 404.
        let error_page = if wants_markdown(&headers) {
            "404.md"
        } else {
            "404.html"
        };
        if let Some(r) = respond(
            &root.join(error_page),
            StatusCode::GONE,
            &headers,
            head,
            true,
        )
        .await
        {
            return r;
        }
        let mut r = (
            StatusCode::GONE,
            if head {
                ""
            } else {
                "This community page no longer exists."
            },
        )
            .into_response();
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return r;
    }
    let trailing = uri.path().ends_with('/') || segs.is_empty();
    let mut base = root.as_ref().clone();
    for s in &segs {
        base.push(s);
    }

    // Markdown for agents.
    if wants_markdown(&headers) && (trailing || base.extension().is_none()) {
        let candidates: Vec<PathBuf> = if segs.is_empty() {
            vec![root.join("index.md")]
        } else {
            vec![base.with_extension("md"), base.join("index.md")]
        };
        for c in candidates {
            if is_file(&c)
                && let Some(r) = respond(&c, StatusCode::OK, &headers, head, true).await
            {
                return r;
            }
        }
    }

    // A file that exists.
    if !trailing && is_file(&base) {
        let vary = base.extension().is_some_and(|e| e == "html");
        if let Some(r) = respond(&base, StatusCode::OK, &headers, head, vary).await {
            return r;
        }
    }
    // A directory: redirect to the slash form, or serve its index.
    let index = base.join("index.html");
    if is_file(&index) {
        if !trailing {
            let mut loc = format!("{}/", uri.path());
            if let Some(q) = uri.query() {
                loc.push('?');
                loc.push_str(q);
            }
            let mut r = StatusCode::MOVED_PERMANENTLY.into_response();
            if let Ok(v) = HeaderValue::from_str(&loc) {
                r.headers_mut().insert(header::LOCATION, v);
            }
            return r;
        }
        if let Some(r) = respond(&index, StatusCode::OK, &headers, head, true).await {
            return r;
        }
    }
    // The sign-up single-page app falls back to its own shell.
    if segs.first().is_some_and(|s| s == "app")
        && let Some(r) = respond(
            &root.join("app").join("index.html"),
            StatusCode::OK,
            &headers,
            head,
            false,
        )
        .await
    {
        return r;
    }
    // Not found. Agents asking for Markdown get a Markdown error that says what to do next.
    if wants_markdown(&headers) {
        let body = format!(
            "# Page not found\n\nNo page exists at `{}`. This is a real 404.\n\nWhere to go next:\n\n- [Documentation](/docs/): getting started, concepts, the agent setup guides and the API reference\n- [llms.txt](/llms.txt): the site map for AI agents, with a link to the Markdown version of every page\n- [Sitemap](/sitemap.xml): every page\n- [OpenAPI description of the control plane API](/openapi.json)\n",
            uri.path().replace('`', "")
        );
        let mut r = (
            StatusCode::NOT_FOUND,
            if head { String::new() } else { body },
        )
            .into_response();
        let h = r.headers_mut();
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/markdown; charset=utf-8"),
        );
        h.insert(header::VARY, HeaderValue::from_static("Accept"));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return r;
    }
    // Not found: a real 404 with the site's own page.
    if let Some(r) = respond(
        &root.join("404.html"),
        StatusCode::NOT_FOUND,
        &headers,
        head,
        true,
    )
    .await
    {
        return r;
    }
    (StatusCode::NOT_FOUND, "Not found").into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn site() -> (tempfile_dir::Dir, Router) {
        let d = tempfile_dir::Dir::new();
        let w = |p: &str, c: &str| {
            let f = d.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, c).unwrap();
        };
        w("index.html", "<h1>home</h1>");
        w("index.md", "# home md");
        w("docs/start/index.html", "<h1>start</h1>");
        w("docs/start.md", "# start md");
        w("de/index.html", "<h1>hallo</h1>");
        w("de/index.md", "# hallo md");
        w("404.html", "<h1>nothing here</h1>");
        w("app/index.html", "<div id=root></div>");
        w("assets/app-abcdef123456.js", "console.log(1)");
        w("robots.txt", "User-agent: *");
        w("sitemap.xml", "<urlset/>");
        let r = service(d.path().to_path_buf());
        (d, r)
    }

    async fn get(r: &Router, path: &str, accept: Option<&str>) -> (StatusCode, HeaderMap, String) {
        let mut b = Request::get(path);
        if let Some(a) = accept {
            b = b.header("accept", a);
        }
        let resp = r
            .clone()
            .oneshot(b.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let (s, h) = (resp.status(), resp.headers().clone());
        (
            s,
            h,
            String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes())
                .into_owned(),
        )
    }

    #[tokio::test]
    async fn pages_files_and_real_404s() {
        let (_d, r) = site();
        assert_eq!(get(&r, "/", None).await.2, "<h1>home</h1>");
        assert_eq!(get(&r, "/docs/start/", None).await.2, "<h1>start</h1>");
        let (s, h, body) = get(&r, "/nope/", None).await;
        assert_eq!(
            (s, body.as_str()),
            (StatusCode::NOT_FOUND, "<h1>nothing here</h1>")
        );
        assert_eq!(h[header::CACHE_CONTROL], "no-store");
        assert_eq!(get(&r, "/docs/nope", None).await.0, StatusCode::NOT_FOUND);
        let (s, h, _) = get(&r, "/robots.txt", None).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(h[header::CONTENT_TYPE], "text/plain; charset=utf-8");
        assert_eq!(
            get(&r, "/sitemap.xml", None).await.1[header::CONTENT_TYPE],
            "application/xml; charset=utf-8"
        );
    }

    #[tokio::test]
    async fn slashless_directories_redirect_and_keep_the_query() {
        let (_d, r) = site();
        let (s, h, _) = get(&r, "/docs/start?x=1", None).await;
        assert_eq!(
            (s, h[header::LOCATION].to_str().unwrap()),
            (StatusCode::MOVED_PERMANENTLY, "/docs/start/?x=1")
        );
    }

    #[tokio::test]
    async fn private_site_does_not_redirect_retired_addresses_even_with_public_host_header() {
        let (_d, r) = site();
        for path in [
            "/community",
            "/community/",
            "/community/c/help",
            "/status",
            "/status/",
        ] {
            for accept in [None, Some("text/markdown")] {
                let (status, headers, _) = get(&r, path, accept).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
                assert!(!headers.contains_key(header::LOCATION));
            }
            let response = r
                .clone()
                .oneshot(
                    Request::get(path)
                        .header("host", "obop.dev")
                        .header("x-forwarded-host", "obop.dev")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
            assert!(!response.headers().contains_key(header::LOCATION));
        }
    }

    #[tokio::test]
    async fn retired_forum_and_status_addresses_match_the_static_site() {
        let (d, _) = site();
        let r = service_with_retired_routes(d.path().to_path_buf(), true);
        for (old, canonical) in [
            ("/community?lang=sv", "/about/community/"),
            ("/community/", "/about/community/"),
            ("/status?lang=sv", "/about/status/"),
            ("/status/", "/about/status/"),
        ] {
            let (s, h, _) = get(&r, old, None).await;
            assert_eq!(s, StatusCode::MOVED_PERMANENTLY);
            assert_eq!(h[header::LOCATION], canonical);
        }
        for accept in [None, Some("text/markdown")] {
            let (s, h, _) = get(&r, "/community/c/help?lang=pl", accept).await;
            assert_eq!(s, StatusCode::GONE);
            assert_eq!(h[header::CACHE_CONTROL], "no-store");
            assert!(!h.contains_key(header::LOCATION));
        }
        assert_eq!(
            get(&r, "/status/unknown", None).await.0,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn mounted_forum_and_status_routes_override_retirement_fallback() {
        let (d, _) = site();
        let r = service_with_retired_routes(d.path().to_path_buf(), true);
        let r = r
            .route("/community", axum::routing::get(|| async { "forum" }))
            .route(
                "/community/{*rest}",
                axum::routing::get(|| async { "category" }),
            )
            .route("/status", axum::routing::get(|| async { "status" }));
        for (path, body) in [
            ("/community?lang=sv", "forum"),
            ("/community/c/help?lang=pl", "category"),
            ("/status?lang=sv", "status"),
        ] {
            let (s, _, actual) = get(&r, path, None).await;
            assert_eq!((s, actual.as_str()), (StatusCode::OK, body));
        }
    }

    #[tokio::test]
    async fn markdown_is_negotiated_for_agents() {
        let (_d, r) = site();
        for (path, want) in [
            ("/", "# home md"),
            ("/docs/start/", "# start md"),
            ("/de/", "# hallo md"),
        ] {
            let (s, h, body) = get(&r, path, Some("text/markdown")).await;
            assert_eq!((s, body.as_str()), (StatusCode::OK, want), "{path}");
            assert_eq!(h[header::CONTENT_TYPE], "text/markdown; charset=utf-8");
            assert_eq!(h[header::VARY], "Accept");
        }
        // Browsers asking for HTML first keep getting HTML; a page without a mirror falls back.
        assert_eq!(
            get(&r, "/", Some("text/html,text/markdown;q=0.5")).await.2,
            "<h1>home</h1>"
        );
        assert_eq!(get(&r, "/", Some("text/html")).await.2, "<h1>home</h1>");
        assert_eq!(
            get(&r, "/docs/start/", Some("text/markdown;q=0")).await.2,
            "<h1>start</h1>"
        );
        assert_eq!(
            get(&r, "/app/", Some("text/markdown")).await.2,
            "<div id=root></div>"
        );
    }

    #[tokio::test]
    async fn the_app_falls_back_to_its_shell_and_assets_are_immutable() {
        let (_d, r) = site();
        assert_eq!(
            get(&r, "/app/anything/deep", None).await,
            get(&r, "/app/anything/deep", None).await
        );
        let (s, _, body) = get(&r, "/app/anything/deep", None).await;
        assert_eq!((s, body.as_str()), (StatusCode::OK, "<div id=root></div>"));
        let (_, h, _) = get(&r, "/assets/app-abcdef123456.js", None).await;
        assert_eq!(
            h[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    }

    #[tokio::test]
    async fn not_found_is_markdown_for_agents_and_json_under_api() {
        let (_d, r) = site();
        let (s, h, body) = get(&r, "/nope/", Some("text/markdown")).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(h[header::CONTENT_TYPE], "text/markdown; charset=utf-8");
        assert!(body.contains("/llms.txt") && body.contains("/docs/") && body.len() > 60);
        let (s, h, body) = get(&r, "/api/whatever", None).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(h[header::CONTENT_TYPE], "application/json");
        assert!(body.contains("\"code\":\"not_found\""));
    }

    #[tokio::test]
    async fn etags_give_304_and_traversal_is_refused() {
        let (_d, r) = site();
        let (_, h, _) = get(&r, "/robots.txt", None).await;
        let tag = h[header::ETAG].to_str().unwrap().to_string();
        let resp = r
            .clone()
            .oneshot(
                Request::get("/robots.txt")
                    .header("if-none-match", tag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_MODIFIED);
        for bad in [
            "/../etc/passwd",
            "/%2e%2e/etc/passwd",
            "/docs/%2e%2e/%2e%2e/x",
            "/a%5cb",
            "/%00",
        ] {
            let s = get(&r, bad, None).await.0;
            assert!(
                s == StatusCode::BAD_REQUEST || s == StatusCode::NOT_FOUND,
                "{bad} -> {s}"
            );
        }
        let post = r
            .clone()
            .oneshot(Request::post("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(post.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    /// A self-cleaning temp directory of one test's own: `TempPath` gives it a name no other run
    /// used (a process id alone can be recycled), clears it when it is made and removes it when
    /// it is dropped.
    mod tempfile_dir {
        pub struct Dir(obop_storage::testing::TempPath);
        impl Dir {
            pub fn new() -> Self {
                Dir(obop_storage::testing::TempPath::dir("obop-site-test"))
            }
            pub fn path(&self) -> &std::path::Path {
                self.0.path()
            }
        }
    }
}
