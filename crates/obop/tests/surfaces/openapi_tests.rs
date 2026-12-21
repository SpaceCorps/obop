// ---- Golden pins of the anonymous OpenAPI document (S1a-0 of the branding work) ------------------

/// `GET /api/openapi.json` with no token: the document an instance with no brand row sends to
/// anyone (sign-in and the discovery endpoints), on an instance without an OAuth server (`dev`)
/// and on one with it (`auth`). The host is `inst.test`, the protocol https, and the version of
/// this build is written `<CORE_VERSION>` before hashing. (The document of a signed-in account is
/// the committed `openapi.json`, held by `the_committed_openapi_document_is_current`.)
#[tokio::test]
async fn pins_the_anonymous_openapi_document_as_an_instance_with_no_brand_sends_it() {
    use crate::pin;
    let mut now = Vec::new();
    for inst in pin::instances().await {
        now.push((
            format!("{}/openapi", inst.name),
            pin::sha(&pin::document(&inst.router, "/api/openapi.json").await),
        ));
    }
    pin::check("OPENAPI_ANONYMOUS_PINS", OPENAPI_ANONYMOUS_PINS, &now);
}

// Printed by `OBOP_PRINT_PINS=1` and pasted here. First on origin/main 12a59a79; again on
// `feat/agent-token-admin` (the D69 amendment of 2026-11-14), which moved the document on purpose:
// the two paths `/api/auth/agent-tokens` and `/api/auth/agent-tokens/{id}/revoke`, the description
// of the scopes of `issueAgentToken`, and two more kinds in the description of `security_event.kind`.
// Again on `feat/ui-L9` (D95, 2026-11-15), on purpose: `info.version` 0.2.2 and the `message` key of
// the error schema. Again on `fix/w2b-h2` (N18, 2026-11-17), on purpose: the `expires_at` of a row of
// `listAgentTokens`. Again on `fix/issues-w2c` (K55, second review), on purpose: the query parameters
// `model`, `record` and `field` of `downloadBlob` and its description; repinned when main (PR 151)
// was merged in, as the document now carries both changes. Again on `feat/first-admin-setup` (D96,
// 2026-11-16, merged with main on 2026-11-18 twice), on purpose: the path `/api/auth/setup` and
// three more kinds in the description of `security_event.kind`.
// Again on `feat/approvals-inbox` (D97, 2026-11-17; main merged in 2026-11-30), on purpose: the
// description of the `ApprovalRequired` schema names the Approvals page and `/api/plan/*`, and the
// description of `security_event.kind` lists the five `plan_*` kinds.
#[rustfmt::skip]
const OPENAPI_ANONYMOUS_PINS: &[(&str, &str)] = &[
    ("dev/openapi", "ae57110294866382f1fec409cdd94825c6ebe67169306fbc147de3ea18c77974"),
    ("auth/openapi", "0bef639208387c732e9f5c7408e4d311fe12479c84dcb19bbef5d37405c1d55b"),
];

/// With a brand row in the store the anonymous document is the one an instance with no row sends,
/// byte for byte, headers included, but for its title (slice S3: `{name} API`, in place of
/// "obop instance API"; `brand_docs_tests.rs` holds the difference member by member). With the
/// title put back, the digest is the pinned one: nothing else of the document moved.
#[tokio::test]
async fn with_a_brand_row_the_anonymous_openapi_document_is_what_it_was_but_for_its_title() {
    use crate::pin;
    let mut now = Vec::new();
    for inst in pin::instances().await {
        crate::brand_row_tests::set_brand(&inst.app);
        let text = pin::document(&inst.router, "/api/openapi.json").await;
        let put_back = text.replacen(
            "\"title\":\"MOHV API\"",
            "\"title\":\"obop instance API\"",
            1,
        );
        assert_ne!(text, put_back, "{}: the title is the name's", inst.name);
        now.push((format!("{}/openapi", inst.name), pin::sha(&put_back)));
    }
    pin::check("OPENAPI_ANONYMOUS_PINS", OPENAPI_ANONYMOUS_PINS, &now);
}
