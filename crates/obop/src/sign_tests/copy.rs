//! The signed copy of a Document (`sign_copy_link`, `/signed/{document}/{token}`; docs/SIGN.md
//! "The signed copy"): made only when every request about the Document is signed, shown once,
//! served with a certificate page appended to the unchanged signed file, revoked and ended like a
//! signing link.

use super::*;

/// A real one-page PDF (the fixture's made-up file has no page tree to add a page to).
fn real_pdf() -> Vec<u8> {
    use lopdf::{Dictionary, Object, Stream};
    let mut doc = lopdf::Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let content = doc.add_object(Stream::new(
        Dictionary::new(),
        b"BT /F1 12 Tf 72 720 Td (Made-up agreement) Tj ET".to_vec(),
    ));
    let mut font = Dictionary::new();
    font.set("Type", Object::Name(b"Font".to_vec()));
    font.set("Subtype", Object::Name(b"Type1".to_vec()));
    font.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
    let font = doc.add_object(font);
    let mut fonts = Dictionary::new();
    fonts.set("F1", Object::Reference(font));
    let mut res = Dictionary::new();
    res.set("Font", Object::Dictionary(fonts));
    let mut page = Dictionary::new();
    page.set("Type", Object::Name(b"Page".to_vec()));
    page.set("Parent", Object::Reference(pages_id));
    page.set("Contents", Object::Reference(content));
    page.set("Resources", Object::Dictionary(res));
    page.set(
        "MediaBox",
        Object::Array(vec![0.into(), 0.into(), 612.into(), 792.into()]),
    );
    let page = doc.add_object(page);
    let mut pages = Dictionary::new();
    pages.set("Type", Object::Name(b"Pages".to_vec()));
    pages.set("Kids", Object::Array(vec![Object::Reference(page)]));
    pages.set("Count", Object::Integer(1));
    doc.objects.insert(pages_id, Object::Dictionary(pages));
    let mut cat = Dictionary::new();
    cat.set("Type", Object::Name(b"Catalog".to_vec()));
    cat.set("Pages", Object::Reference(pages_id));
    let cat = doc.add_object(cat);
    doc.trailer.set("Root", Object::Reference(cat));
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// A Document with a real PDF and two requests about it, both sent and each with its link:
/// (fixture, Document id, file hash, the original bytes, [(request id, path)]).
async fn two_sent() -> (Fx, String, String, Vec<u8>, Vec<(String, String)>) {
    let f = fixture().await;
    let bytes = real_pdf();
    let (s, v) = f
        .upload(
            "ann",
            "documents_document.attachment",
            "application/pdf",
            bytes.clone(),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let file = v["id"].as_str().unwrap().to_string();
    let (s, v) = f
        .api(
            "ann",
            "/api/documents_document/create",
            json!({"title": "Made-up agreement", "kind": "contract", "confidentiality": "restricted",
                   "state": "draft", "owner": "ann", "attachment": file}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let doc = v["value"]["id"].as_str().unwrap().to_string();
    let mut reqs = Vec::new();
    for (title, name) in [
        ("Made-up agreement (company signature)", "Ann Company"),
        ("Made-up agreement (developer signature)", "Dev Eloper"),
    ] {
        let (s, v) = f
            .api(
                "mia",
                "/api/sign_request/create",
                json!({"title": title, "signer_name": name, "document_id": doc, "state": "draft"}),
            )
            .await;
        assert_eq!(s, 200, "{v}");
        let rid = v["value"]["id"].as_str().unwrap().to_string();
        let (s, v) = f
            .api("mia", "/api/sign_request/send_document", json!({"id": rid}))
            .await;
        assert_eq!(s, 200, "{v}");
        let (_, path) = f.mint("mia", &rid).await;
        reqs.push((rid, path));
    }
    (f, doc, file, bytes, reqs)
}

async fn sign_at(f: &Fx, path: &str, file: &str, name: &str, n: u8) {
    let done = f
        .post(
            path,
            &ip(n),
            &[
                ("name", name),
                ("agree", "1"),
                ("doc", file),
                ("lang", "en"),
            ],
        )
        .await;
    assert!(
        matches!(done.status, 200 | 303),
        "{} {}",
        done.status,
        done.text()
    );
}

async fn copy_link(f: &Fx, who: &str, doc: &str) -> (u16, J) {
    f.api(
        who,
        "/api/sign_copy_link/create",
        json!({"document_id": doc}),
    )
    .await
}

#[tokio::test]
async fn a_copy_is_refused_while_a_request_waits_and_made_when_all_are_signed() {
    let (f, doc, file, original, reqs) = two_sent().await;
    let (s, v) = copy_link(&f, "mia", &doc).await;
    assert_ne!(s, 200, "{v}");
    assert!(
        v.to_string()
            .contains("no request about this document is signed")
            || v.to_string().contains("not signed yet"),
        "{v}"
    );

    sign_at(&f, &reqs[0].1, &file, "Ann Company", 10).await;
    let (s, v) = copy_link(&f, "mia", &doc).await;
    assert_ne!(s, 200, "{v}");
    assert!(
        v.to_string()
            .contains("1 request(s) about this document are not signed yet"),
        "{v}"
    );

    sign_at(&f, &reqs[1].1, &file, "Dev Eloper", 11).await;
    let (s, v) = copy_link(&f, "mia", &doc).await;
    assert_eq!(s, 200, "{v}");
    let link = v["value"]["link"].as_str().unwrap().to_string();
    let id = v["value"]["id"].as_str().unwrap().to_string();
    assert!(link.starts_with(&format!("/signed/{doc}/")), "{link}");
    assert_eq!(v["value"]["document_hash"], file);
    // Only the hash of the secret is kept: the record holds no link and no token.
    let stored = f.record("sign_copy_link", &id);
    let token = link.rsplit('/').next().unwrap();
    assert!(
        !f.everything_stored().contains(token),
        "the token is not stored"
    );
    assert!(stored.get("link").is_none(), "{stored:?}");
    assert_eq!(f.events_of("sign_copy_link_issued").len(), 1);

    // The copy: the signed bytes first, unchanged, then a certificate that names both.
    let r = f.get(&link, &ip(20)).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.h("content-type"), "application/pdf");
    assert_eq!(r.h("cache-control"), "private, no-store");
    assert!(r.h("x-robots-tag").contains("noindex"));
    assert!(
        r.h("content-disposition")
            .contains("Made-up agreement (signed).pdf"),
        "{}",
        r.h("content-disposition")
    );
    assert!(
        r.body.starts_with(&original),
        "the signed file is the start of the copy"
    );
    assert_eq!(
        obop_commands::sign::sha256_hex(&r.body[..original.len()]),
        file
    );
    let pdf = lopdf::Document::load_mem(&r.body).unwrap();
    assert_eq!(pdf.get_pages().len(), 2);
    let cert = pdf.extract_text(&[2]).unwrap();
    for want in [
        "Signature certificate",
        "Ann Company",
        "Dev Eloper",
        &file[..16],
        "Signature 2 of 2",
    ] {
        assert!(cert.contains(want), "{want} in {cert}");
    }
    // Neither address is on the page: the copy goes to whoever holds the link.
    assert!(!cert.contains(&ip(10)) && !cert.contains(&ip(11)), "{cert}");
    // The link is not used up, and the same signatures give the same bytes.
    let again = f.get(&link, &ip(20)).await;
    assert_eq!(again.status, 200);
    assert_eq!(again.body, r.body);
    assert_eq!(again.h("etag"), r.h("etag"));
}

#[tokio::test]
async fn only_a_person_with_the_manager_role_makes_a_copy_link() {
    use obop_commands::{Principal, Surface, Value, Vault};
    let (f, doc, file, _, reqs) = two_sent().await;
    sign_at(&f, &reqs[0].1, &file, "Ann Company", 10).await;
    sign_at(&f, &reqs[1].1, &file, "Dev Eloper", 11).await;
    // A reader of requests without the manager role.
    let (s, v) = copy_link(&f, "sam", &doc).await;
    assert_ne!(s, 200, "{v}");
    // A manager who cannot see the restricted Document is told nothing about it.
    let (s, v) = copy_link(&f, "noc", &doc).await;
    assert_ne!(s, 200, "{v}");
    assert!(
        v.to_string()
            .contains("was not found, or you may not see it"),
        "{v}"
    );
    // A token of an agent with every group it needs.
    let groups = [
        "sign.user",
        "sign.manager",
        "documents.user",
        "documents.manager",
    ];
    let mut scoped = Principal::user("mia", &groups);
    scoped.scopes = Some(groups.iter().map(|g| g.to_string()).collect());
    let e = f
        .app
        .dispatcher
        .call(
            Surface::Rest,
            &scoped,
            &mut Vault::new(),
            "sign_copy_link.create",
            &Value::map([("document_id", Value::text(&doc))]),
        )
        .unwrap_err();
    assert!(format!("{e:?}").contains("ask a person"), "{e:?}");
    // Fields the server sets are not taken from the caller.
    let (s, v) = f
        .api(
            "mia",
            "/api/sign_copy_link/create",
            json!({"document_id": doc, "document_hash": "0".repeat(64)}),
        )
        .await;
    assert_ne!(s, 200, "{v}");
    assert_eq!(f.app.store.backend().count("sign_copy_link").unwrap(), 0);
}

#[tokio::test]
async fn a_wrong_token_is_404_and_a_revoked_or_ended_link_is_410() {
    let (f, doc, file, _, reqs) = two_sent().await;
    sign_at(&f, &reqs[0].1, &file, "Ann Company", 10).await;
    sign_at(&f, &reqs[1].1, &file, "Dev Eloper", 11).await;
    let (s, v) = copy_link(&f, "mia", &doc).await;
    assert_eq!(s, 200, "{v}");
    let link = v["value"]["link"].as_str().unwrap().to_string();
    let id = v["value"]["id"].as_str().unwrap().to_string();
    let wrong = format!("/signed/{doc}/{}", "a".repeat(64));
    assert_eq!(f.get(&wrong, &ip(30)).await.status, 404);
    // The token of this Document does not open another one.
    assert_eq!(
        f.get(&link.replace(&doc, &f.doc), &ip(30)).await.status,
        404
    );

    // It ends: the service's clock moves past 30 days.
    let svc = f.service();
    let later = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as i64
        + 31 * 86_400 * 1_000_000;
    svc.set_clock(Arc::new(move || later));
    assert_eq!(f.get(&link, &ip(31)).await.status, 410);
    svc.set_clock(Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros() as i64
    }));
    assert_eq!(f.get(&link, &ip(31)).await.status, 200);

    // A person revokes it; it does not come back.
    let (s, v) = f
        .api(
            "mia",
            "/api/sign_copy_link/update",
            json!({"id": id, "revoked_at": "2030-01-01T00:00:00Z"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(f.get(&link, &ip(32)).await.status, 410);
    assert_eq!(f.events_of("sign_copy_link_revoked").len(), 1);
    let (s, v) = f
        .api(
            "mia",
            "/api/sign_copy_link/update",
            json!({"id": id, "revoked_at": null}),
        )
        .await;
    assert_ne!(s, 200, "{v}");
    // Only an administrator deletes the record of what was issued.
    let (s, v) = f
        .api("mia", "/api/sign_copy_link/delete", json!({"id": id}))
        .await;
    assert_ne!(s, 200, "{v}");
}
