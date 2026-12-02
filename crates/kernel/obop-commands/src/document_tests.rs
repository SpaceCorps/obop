//! D102 Decision 19 (RT1): the document a command answers with, and what it may not say. The names
//! of the tests are the acceptance tests of the record.

use crate::Value;
use crate::document::{
    Document, HEADER_VALUE_MAX, HEADERS_MAX, header_value_ok, looks_like_document, refused_header,
};

fn map(pairs: Vec<(&str, Value)>) -> Value {
    Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn doc(pairs: Vec<(&str, Value)>) -> Result<Document, String> {
    Document::from_value(&map(pairs)).map_err(|e| e.0)
}

#[test]
fn a_document_keeps_its_body_text_exactly_through_the_value() {
    // Key order, a number with its scale, an exponent, spaces and a line break: all as written.
    let text = "{\"z\": 1.50,\"a\":[10.0, 2e3, 0.10],\"m\":\"\u{e5}\u{e4}\u{f6}\"}\n";
    let v = Document::new(200, text).into_value();
    let back = Document::from_value(&v).unwrap();
    assert_eq!(back.body, text);
    assert_eq!(back.status, 200);
    assert_eq!(back.content_type, None);
}

#[test]
fn a_document_has_exactly_these_keys() {
    assert!(
        doc(vec![
            ("status", Value::Int(200)),
            ("body", Value::text("x"))
        ])
        .is_ok()
    );
    let e = doc(vec![
        ("status", Value::Int(200)),
        ("body", Value::text("x")),
        ("header", Value::Null),
    ])
    .unwrap_err();
    assert!(e.contains("a key that a document does not"), "{e}");
    assert!(doc(vec![("body", Value::text("x"))]).is_err());
    assert!(doc(vec![("status", Value::Int(200))]).is_err());
    // A body is text and nothing else: a map would be sorted and a number re-printed.
    assert!(doc(vec![("status", Value::Int(200)), ("body", Value::map([]))]).is_err());
    assert!(
        doc(vec![
            ("status", Value::Int(200)),
            ("body", Value::Num("1.50".into()))
        ])
        .is_err()
    );
    assert!(
        doc(vec![
            ("status", Value::text("200")),
            ("body", Value::text("x"))
        ])
        .is_err()
    );
    assert!(Document::from_value(&Value::text("x")).is_err());
}

#[test]
fn the_status_is_200_to_599_and_a_body_stays_off_204_205_and_304() {
    for s in [0, 99, 100, 101, 199, 600, 999, -1, 70_000] {
        assert!(
            doc(vec![("status", Value::Int(s)), ("body", Value::text(""))]).is_err(),
            "{s}"
        );
    }
    for s in [200, 201, 204, 301, 304, 400, 404, 429, 500, 503, 599] {
        assert!(
            doc(vec![("status", Value::Int(s)), ("body", Value::text(""))]).is_ok(),
            "{s}"
        );
    }
    for s in [204, 205, 304] {
        assert!(doc(vec![("status", Value::Int(s)), ("body", Value::text("x"))]).is_err());
    }
}

#[test]
fn a_header_with_a_line_break_or_a_control_character_is_refused() {
    for bad in [
        "a\r\nSet-Cookie: x=1",
        "a\nb",
        "a\rb",
        "a\0b",
        "a\u{7f}b",
        "caf\u{e9}",
        "a\u{2028}b",
    ] {
        let d = Document::new(200, "x").header("x-note", bad);
        assert!(d.checked().is_err(), "{bad:?}");
    }
    // A name that could carry a line break or a colon is not a name.
    for bad in ["x-a\r\nx-b", "x a", "x:a", "", "x-\u{e9}"] {
        assert!(
            Document::new(200, "x").header(bad, "1").checked().is_err(),
            "{bad:?}"
        );
    }
    let ok = Document::new(200, "x")
        .header("X-Note", "one\ttab and spaces")
        .checked()
        .unwrap();
    assert_eq!(ok.headers[0].0, "x-note");
}

#[test]
fn a_hop_by_hop_or_framing_header_is_refused_and_so_is_a_header_obop_sets() {
    let refused = [
        // The connection and the framing of the message.
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
        "host",
        "content-length",
        "content-encoding",
        "content-range",
        "expect",
        "date",
        "server",
        "via",
        "alt-svc",
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-proto",
        // Cookies.
        "set-cookie",
        "cookie",
        // What obop sets on every answer of a route.
        "x-obop-contract",
        "x-obop-anything",
        "vary",
        "access-control-allow-origin",
        "access-control-allow-credentials",
        "access-control-expose-headers",
        "cross-origin-resource-policy",
        "cross-origin-opener-policy",
        // The type of the body.
        "content-type",
        "x-content-type-options",
        // The security headers of the instance.
        "content-security-policy",
        "content-security-policy-report-only",
        "strict-transport-security",
        "x-frame-options",
        "referrer-policy",
        "permissions-policy",
        "clear-site-data",
        "service-worker-allowed",
        "reporting-endpoints",
        "report-to",
        "nel",
        "origin-agent-cluster",
        "timing-allow-origin",
        "x-permitted-cross-domain-policies",
        "sec-fetch-site",
        "refresh",
        "pragma",
    ];
    for n in refused {
        assert!(refused_header(n).is_some(), "{n} must be refused");
        // And in any case, through a document.
        let d = Document::new(200, "x").header(&n.to_ascii_uppercase(), "1");
        assert!(d.checked().is_err(), "{n}");
    }
    // What a contract needs stays possible.
    for n in [
        "cache-control",
        "etag",
        "last-modified",
        "retry-after",
        "location",
        "content-disposition",
        "content-language",
        "www-authenticate",
        "allow",
        "link",
        "expires",
        "x-request-id",
        "x-ratelimit-remaining",
    ] {
        assert!(refused_header(n).is_none(), "{n} must be allowed");
        assert!(Document::new(200, "x").header(n, "1").checked().is_ok());
    }
}

#[test]
fn a_header_is_given_once_whatever_its_case_and_there_are_at_most_so_many() {
    let twice = Document::new(200, "x")
        .header("X-A", "1")
        .header("x-a", "2");
    assert!(twice.checked().is_err());
    let mut many = Document::new(200, "x");
    for i in 0..=HEADERS_MAX {
        many = many.header(&format!("x-n{i}"), "1");
    }
    assert!(many.checked().is_err());
    let mut ok = Document::new(200, "x");
    for i in 0..HEADERS_MAX {
        ok = ok.header(&format!("x-n{i}"), "1");
    }
    assert!(ok.checked().is_ok());
}

#[test]
fn a_content_type_is_data_text_and_never_a_page() {
    for ok in [
        "application/json",
        "application/json; charset=utf-8",
        "Application/JSON;charset=UTF-8",
        "application/problem+json",
        "application/vnd.api+json; charset=utf-8",
        "application/x-ndjson",
        "text/plain",
        "text/plain; charset=utf-8",
        "text/csv; charset=utf-8",
    ] {
        assert!(
            Document::new(200, "x").content_type(ok).checked().is_ok(),
            "{ok}"
        );
    }
    for bad in [
        "text/html",
        "text/html; charset=utf-8",
        "application/xhtml+xml",
        "image/svg+xml",
        "application/xml",
        "text/xml",
        "text/javascript",
        "application/javascript",
        "application/pdf",
        "multipart/form-data; boundary=x",
        "application/json; charset=latin1",
        "application/json; boundary=x",
        "application/json; charset",
        "application/+json",
        "application/json\r\nx-a: b",
        "",
        "json",
    ] {
        assert!(
            Document::new(200, "x").content_type(bad).checked().is_err(),
            "{bad:?}"
        );
    }
}

#[test]
fn an_empty_header_value_is_allowed_and_a_map_of_the_four_keys_looks_like_a_document() {
    // A header with no value is legal HTTP, and an outside contract may send one.
    let d = Document::new(200, "x")
        .header("x-empty", "")
        .checked()
        .unwrap();
    assert_eq!(d.headers, vec![("x-empty".to_string(), String::new())]);
    assert!(header_value_ok(""));
    assert!(!header_value_ok(&"a".repeat(HEADER_VALUE_MAX + 1)));
    assert!(header_value_ok(&"a".repeat(HEADER_VALUE_MAX)));
    // The dispatcher leaves a map of the four keys whole, valid or not (the route names the rule),
    // and shapes every other map.
    let bad = Document::new(200, "x")
        .header("set-cookie", "a=b")
        .into_value();
    assert!(looks_like_document(&bad));
    assert!(Document::from_value(&bad).is_err());
    assert!(looks_like_document(&Document::new(200, "").into_value()));
    assert!(!looks_like_document(&map(vec![])));
    assert!(!looks_like_document(&map(vec![
        ("status", Value::Int(200)),
        ("body", Value::text("x")),
        ("name", Value::text("y")),
    ])));
    assert!(!looks_like_document(&Value::text("x")));
}
