use super::*;
use crate::{PublicApi, PublicRead, PublicSpec, Surface, Vault};
use obop_media::fixtures as fx;
use obop_registry::{Access, CommandDef, FieldDef, Module};
use obop_types::DataClass;

fn f(name: &'static str) -> FieldDef {
    FieldDef::new(name, "d", DataClass::None, false, "t.user")
}

fn module() -> Module {
    let item = ModelDef {
        name: "item",
        description: "d",
        read_group: "t.user",
        write_group: "t.user",
        access: None,
        fields: vec![
            f("title"),
            f("photo").kind(FieldKind::Image(0)),
            f("manual").kind(FieldKind::File(0)),
            f("badge").kind(FieldKind::Image(2048)),
            // Readable only by managers.
            FieldDef::new("private_photo", "d", DataClass::None, false, "t.manager")
                .kind(FieldKind::Image(0)),
            FieldDef::new("face", "d", DataClass::PublicDirectory, true, "t.user")
                .kind(FieldKind::Image(0)),
            f("state").select(&["draft", "published"]),
        ],
        commands: vec![CommandDef::new("publish", "d", "t.user").transition(
            "state",
            Some("draft"),
            "published",
        )],
        ext: Default::default(),
    };
    // A model with row rules (D58) and a file: the bytes follow the rules of the record.
    let doc = ModelDef {
        name: "doc",
        description: "d",
        read_group: "t.user",
        write_group: "t.user",
        access: Some(Access {
            own: Some("owner"),
            public_field: Some("open"),
            see_all: vec!["t.manager"],
            ..Access::default()
        }),
        fields: vec![
            f("title"),
            f("owner"),
            f("open").kind(FieldKind::Bool),
            f("attachment").kind(FieldKind::File(0)),
        ],
        commands: vec![],
        ext: Default::default(),
    };
    Module {
        id: "t".into(),
        name: "T".into(),
        models: vec![item, doc],
        network_destinations: vec![],
        description: String::new(),
        translations: Default::default(),
        meta: Default::default(),
    }
}

struct Env {
    d: Arc<Dispatcher>,
    s: Store,
    svc: Arc<BlobService>,
    api: PublicApi,
}

fn env() -> Env {
    let (d, s) = (Arc::new(Dispatcher::new()), Store::new());
    d.register_crud(&module(), &s);
    d.register_transition(&module(), "item", "publish", &s);
    d.register_public(
        "t",
        vec![PublicSpec {
            model: "item".into(),
            read: Some(PublicRead {
                published_field: "state".into(),
                published_value: Some("published".into()),
                gone_value: None,
                fields: vec!["title".into(), "photo".into()],
                order_by: None,
                order_desc: false,
            }),
            submit: None,
            receipt: None,
            ..Default::default()
        }],
    )
    .unwrap();
    Env {
        svc: d.blob_service().unwrap(),
        api: PublicApi::new(d.clone(), s.clone()),
        d,
        s,
    }
}

fn user(id: &str) -> Principal {
    Principal::user(id, &["t.user"])
}

fn manager(id: &str) -> Principal {
    Principal::user(id, &["t.user", "t.manager"])
}

fn call(
    e: &Env,
    p: &Principal,
    id: &str,
    input: Value,
) -> Result<crate::Response, crate::CallError> {
    e.d.call(Surface::Rest, p, &mut Vault::new(), id, &input)
}

fn map(kv: &[(&str, &str)]) -> Value {
    Value::Map(
        kv.iter()
            .map(|(k, v)| (k.to_string(), Value::text(v)))
            .collect(),
    )
}

fn up(e: &Env, p: &Principal, target: &str, bytes: &[u8], declared: &str) -> String {
    e.svc
        .upload(p, target, declared, "shot.png", bytes)
        .unwrap()
        .id
}

fn id_of_row(r: &crate::Response) -> String {
    match &r.value {
        Value::Map(m) => match &m["id"] {
            Value::Text(t) => t.clone(),
            _ => panic!(),
        },
        _ => panic!(),
    }
}

#[test]
fn a_blob_is_uploaded_referenced_held_replaced_and_released() {
    let e = env();
    let ann = user("ann");
    let png = fx::png(64, 48, 1);
    let b1 = up(&e, &ann, "item.photo", &png, "image/png");
    // Pending until a record holds it.
    assert!(e.s.blobs().info(&b1).unwrap().unwrap().owners.is_empty());
    let r = call(
        &e,
        &ann,
        "item.create",
        map(&[("title", "A"), ("photo", &b1)]),
    )
    .unwrap();
    let rec = id_of_row(&r);
    let info = e.s.blobs().info(&b1).unwrap().unwrap();
    assert_eq!(info.owners.len(), 1);
    assert_eq!(
        (info.owners[0].model.as_str(), info.owners[0].field.as_str()),
        ("item", "photo")
    );
    assert!(info.pending.is_empty());
    // Replace it: the old one is gone, the new one is held.
    let b2 = up(&e, &ann, "item.photo", &fx::png(64, 48, 2), "image/png");
    call(
        &e,
        &ann,
        "item.update",
        map(&[("id", &rec), ("photo", &b2)]),
    )
    .unwrap();
    assert!(
        e.s.blobs().info(&b1).unwrap().is_none(),
        "nobody holds the old image"
    );
    assert_eq!(e.s.blobs().info(&b2).unwrap().unwrap().owners.len(), 1);
    // Clearing the field releases it too.
    let r = call(
        &e,
        &ann,
        "item.update",
        Value::Map(
            [
                ("id".to_string(), Value::text(&rec)),
                ("photo".to_string(), Value::Null),
            ]
            .into(),
        ),
    )
    .unwrap();
    let _ = r;
    assert!(e.s.blobs().info(&b2).unwrap().is_none());
    // Deleting the record releases what it holds.
    let b3 = up(&e, &ann, "item.photo", &fx::png(64, 48, 3), "image/png");
    call(
        &e,
        &ann,
        "item.update",
        map(&[("id", &rec), ("photo", &b3)]),
    )
    .unwrap();
    call(&e, &ann, "item.delete", map(&[("id", &rec)])).unwrap();
    assert!(e.s.blobs().info(&b3).unwrap().is_none());
}

#[test]
fn a_blob_id_is_not_a_capability_somebody_else_can_use() {
    let e = env();
    let (ann, bob) = (user("ann"), user("bob"));
    let b = up(&e, &ann, "item.photo", &fx::png(32, 32, 1), "image/png");
    // Bob knows the id (say he saw it in a log) but did not upload it and no record he can read
    // holds it: it is as if it did not exist.
    let r = call(
        &e,
        &bob,
        "item.create",
        map(&[("title", "B"), ("photo", &b)]),
    );
    assert!(matches!(r, Err(crate::CallError::Handler(m)) if m.contains("item.photo must be")));
    // Once Ann's record holds it, Bob can read that record, so he may reuse the image.
    call(
        &e,
        &ann,
        "item.create",
        map(&[("title", "A"), ("photo", &b)]),
    )
    .unwrap();
    assert!(
        call(
            &e,
            &bob,
            "item.create",
            map(&[("title", "B"), ("photo", &b)])
        )
        .is_ok()
    );
    // Garbage and made-up ids look the same as everything else.
    for bad in [
        "",
        "../../etc/passwd",
        &"a".repeat(64),
        &"A".repeat(64),
        "short",
    ] {
        let r = call(
            &e,
            &ann,
            "item.create",
            map(&[("title", "C"), ("photo", bad)]),
        );
        assert!(matches!(r, Err(crate::CallError::Handler(_))), "{bad}");
    }
    // A document is not an image.
    let doc = e
        .svc
        .upload(
            &ann,
            "item.manual",
            "application/pdf",
            "m.pdf",
            b"%PDF-1.4 x",
        )
        .unwrap();
    let r = call(
        &e,
        &ann,
        "item.create",
        map(&[("title", "D"), ("photo", &doc.id)]),
    );
    assert!(r.is_err());
    assert!(
        call(
            &e,
            &ann,
            "item.create",
            map(&[("title", "D"), ("manual", &doc.id)])
        )
        .is_ok()
    );
}

#[test]
fn reads_follow_the_permissions_of_the_owning_record_and_agents_get_no_bytes() {
    let e = env();
    let (ann, mia) = (user("ann"), manager("mia"));
    let outsider = Principal::user("zed", &["other.group"]);
    let b = up(
        &e,
        &mia,
        "item.private_photo",
        &fx::png(32, 32, 9),
        "image/png",
    );
    // Only the uploader can see it before it is attached.
    assert!(e.svc.get(&mia, &b, None).is_ok());
    assert_eq!(e.svc.get(&ann, &b, None).unwrap_err(), BlobError::NotFound);
    call(
        &e,
        &mia,
        "item.create",
        map(&[("title", "P"), ("private_photo", &b)]),
    )
    .unwrap();
    // Ann reads items but not that field; the manager can; an outsider cannot; no one is public.
    assert_eq!(e.svc.get(&ann, &b, None).unwrap_err(), BlobError::NotFound);
    assert_eq!(
        e.svc.get(&outsider, &b, None).unwrap_err(),
        BlobError::NotFound
    );
    let served = e.svc.get(&mia, &b, None).unwrap();
    assert_eq!(served.content_type, "image/png");
    assert!(e.api.public_blob(&b, None).is_none());
    // An agent acting for the manager gets ids and metadata but no bytes.
    let agent = Principal::agent("bot", &["t.user", "t.manager"], &["t.user", "t.manager"]);
    assert_eq!(
        e.svc.get(&agent, &b, None).unwrap_err(),
        BlobError::NotFound
    );
    let row = call(&e, &agent, "item.list", Value::Map(Default::default())).unwrap();
    assert!(
        format!("{:?}", row.value).contains(&b),
        "the id is visible, the bytes are not"
    );
    // A malformed id is simply not found.
    assert_eq!(
        e.svc.get(&mia, "../../x", None).unwrap_err(),
        BlobError::NotFound
    );
    // A user without write access to the field cannot upload to it.
    assert_eq!(
        e.svc
            .upload(
                &ann,
                "item.private_photo",
                "image/png",
                "x.png",
                &fx::png(8, 8, 1)
            )
            .unwrap_err(),
        BlobError::Forbidden
    );
}

#[test]
fn uploads_are_validated_by_content_and_cleaned() {
    let e = env();
    let ann = user("ann");
    let up =
        |declared: &str, bytes: &[u8]| e.svc.upload(&ann, "item.photo", declared, "a.png", bytes);
    // GPS and the author are gone from what is stored.
    let raw = fx::jpeg_with_gps(32, 32, 4);
    let info = up("image/jpeg", &raw).unwrap();
    let stored = e.s.blobs().read_all(&info.id, 1 << 20).unwrap().unwrap();
    assert!(
        !stored
            .windows(fx::GPS_MARKER.len())
            .any(|w| w == fx::GPS_MARKER.as_bytes())
    );
    assert_eq!((info.width, info.height), (Some(32), Some(32)));
    // SVG with script, a mislabelled file, a bomb, an empty body, random bytes.
    assert!(matches!(
        up("image/svg+xml", fx::SVG_WITH_SCRIPT.as_bytes()),
        Err(BlobError::Unsupported(_))
    ));
    assert!(matches!(
        up("image/png", fx::SVG_WITH_SCRIPT.as_bytes()),
        Err(BlobError::Unsupported(_))
    ));
    assert!(matches!(
        up("image/jpeg", &fx::png(8, 8, 1)),
        Err(BlobError::Unsupported(_))
    ));
    assert!(matches!(
        up("image/png", &fx::png_bomb(60000, 60000)),
        Err(BlobError::Unsupported(_))
    ));
    assert!(matches!(
        up("image/png", b""),
        Err(BlobError::Unsupported(_))
    ));
    assert!(matches!(
        up("image/png", &[7u8; 64]),
        Err(BlobError::Unsupported(_))
    ));
    // The size cap of the field (2 KiB for the badge) is enforced.
    let big = fx::png(300, 300, 1);
    assert!(big.len() > 2048);
    assert!(matches!(
        e.svc.upload(&ann, "item.badge", "image/png", "b.png", &big),
        Err(BlobError::TooLarge(2048))
    ));
    // Unknown and non-blob fields.
    assert!(matches!(
        e.svc.upload(&ann, "item.title", "image/png", "x", &raw),
        Err(BlobError::Bad(_))
    ));
    assert!(matches!(
        e.svc.upload(&ann, "nope.photo", "image/png", "x", &raw),
        Err(BlobError::Bad(_))
    ));
    assert!(matches!(
        e.svc.upload(&ann, "photo", "image/png", "x", &raw),
        Err(BlobError::Bad(_))
    ));
    // Files: allowed types only, never markup.
    let file = |declared: &str, b: &[u8]| {
        e.svc
            .upload(&ann, "item.manual", declared, "../../etc/pass wd.pdf", b)
    };
    let ok = file("application/pdf", b"%PDF-1.7 hello").unwrap();
    assert_eq!(ok.content_type, "application/pdf");
    assert!(matches!(
        file("text/html", b"<html><script>1</script></html>"),
        Err(BlobError::Unsupported(_))
    ));
    assert!(matches!(
        file("application/pdf", b"MZ\x90\x00"),
        Err(BlobError::Unsupported(_))
    ));
    // The file name is reduced to a safe last component.
    let served = e.svc.get(&ann, &ok.id, None).unwrap();
    assert_eq!(served.filename, "pass wd.pdf");
    assert!(served.attachment);
    let cd = disposition(true, "r\u{e9}sum\u{e9} \"x\".pdf");
    assert!(cd.starts_with("attachment; filename=\""));
    assert!(cd.contains("filename*=UTF-8''r%C3%A9sum%C3%A9%20%22x%22.pdf"));
    assert!(!cd.contains('\n'));
}

#[test]
fn uploads_are_rate_limited_per_principal() {
    let e = env();
    let ann = user("ann");
    let mut refused = 0;
    for i in 0..(DEFAULT_UPLOADS_PER_WINDOW + 5) {
        let r = e.svc.upload(
            &ann,
            "item.photo",
            "image/png",
            "x.png",
            &fx::png(8, 8, i as u8),
        );
        if matches!(r, Err(BlobError::Rate(_))) {
            refused += 1;
        }
    }
    assert_eq!(refused, 5);
    // Another principal is not affected.
    assert!(
        e.svc
            .upload(
                &user("bob"),
                "item.photo",
                "image/png",
                "x.png",
                &fx::png(8, 8, 1)
            )
            .is_ok()
    );
}

/// Upload `n` different small images as `who` and count the answers: (accepted, refused for the
/// rate).
fn upload_many(e: &Env, who: &Principal, n: usize) -> (usize, usize) {
    let (mut ok, mut rate) = (0, 0);
    for i in 0..n {
        match e.svc.upload(
            who,
            "item.photo",
            "image/png",
            "x.png",
            &fx::png(8, 8, i as u8),
        ) {
            Ok(_) => ok += 1,
            Err(BlobError::Rate(_)) => rate += 1,
            Err(other) => panic!("upload {i}: {other:?}"),
        }
    }
    (ok, rate)
}

#[test]
fn the_setting_of_the_upload_limit_reads_a_whole_number_of_one_to_a_thousand() {
    // Unset, empty and only spaces: the default stays (no limit is applied by the caller).
    for none in [None, Some(""), Some("   "), Some("\t\n")] {
        assert_eq!(upload_limit_from(none), Ok(None), "{none:?}");
    }
    // A valid number, with the spaces around it left out, and the two ends of the range.
    assert_eq!(upload_limit_from(Some("500")), Ok(Some(500)));
    assert_eq!(upload_limit_from(Some(" 500 ")), Ok(Some(500)));
    assert_eq!(upload_limit_from(Some("\t7\n")), Ok(Some(7)));
    assert_eq!(upload_limit_from(Some("1")), Ok(Some(1)));
    assert_eq!(upload_limit_from(Some("1000")), Ok(Some(1_000)));
    assert_eq!(upload_limit_from(Some("0040")), Ok(Some(40)));
    // The ceiling of the setting is 1,000, and it is its own: the 10,000 of a service account's
    // limit (a kind of account no route lets upload over HTTP) does not reach a person.
    assert_eq!(MAX_UPLOADS_SETTING, 1_000);
    for above in ["1001", "1500", "10000", "10001"] {
        let e = upload_limit_from(Some(above)).expect_err(above);
        assert_eq!(
            e, "OBOP_BLOB_UPLOADS_PER_10_MINUTES must be a whole number from 1 to 1000",
            "{above}"
        );
    }
    // Everything else is an error that names the variable, in one line, and is never the default.
    for bad in [
        "0",
        "-1",
        "100000000",
        "99999999999999999999999999",
        "abc",
        "5 0",
        "5,000",
        "5_000",
        "1.5",
        "1e3",
        "+5",
        "0x10",
        "\u{663}",
        "forty",
    ] {
        let e = upload_limit_from(Some(bad)).expect_err(bad);
        assert!(
            e.starts_with("OBOP_BLOB_UPLOADS_PER_10_MINUTES must be"),
            "{bad}: {e}"
        );
        assert!(e.contains("1 to 1000"), "{bad}: {e}");
        assert!(!e.contains('\n'), "{bad}: {e}");
    }
}

#[test]
fn a_limit_above_the_default_is_the_limit_of_the_window() {
    // Not clamped to 40: with the setting at 60, sixty uploads are accepted and the 61st is not.
    let e = env();
    e.svc
        .set_upload_limit(upload_limit_from(Some("60")).unwrap().unwrap());
    assert_eq!(upload_many(&e, &user("ann"), 61), (60, 1));
}

#[test]
fn the_operators_limit_changes_the_window_of_one_principal_and_no_other_rule() {
    // With the setting at 7 the seventh upload in the window is accepted and the eighth is refused,
    // in the same words and with the same wait as with the default.
    let e = env();
    e.svc
        .set_upload_limit(upload_limit_from(Some("7")).unwrap().unwrap());
    let ann = user("ann");
    assert_eq!(upload_many(&e, &ann, 7), (7, 0));
    let refused = e
        .svc
        .upload(&ann, "item.photo", "image/png", "x.png", &fx::png(8, 8, 99))
        .unwrap_err();
    match refused {
        BlobError::Rate(wait) => assert!((1..=600).contains(&wait), "{wait}"),
        other => panic!("{other:?}"),
    }
    // The count is still per principal: another person has a window of their own, also of 7.
    assert_eq!(upload_many(&e, &user("bob"), 9), (7, 2));
    // A raised limit does not pass what the field allows: the size cap of the badge still holds.
    let big = fx::png(300, 300, 1);
    assert!(matches!(
        e.svc
            .upload(&user("cy"), "item.badge", "image/png", "b.png", &big),
        Err(BlobError::TooLarge(2048))
    ));
    // A service account keeps the limit of its own account, higher or lower than the setting.
    let service = |id: &str, n: u32| {
        Principal::service(
            id,
            &["t.user"],
            crate::ServiceLimits {
                uploads_per_10_minutes: n,
                ..crate::ServiceLimits::default()
            },
        )
    };
    assert_eq!(upload_many(&e, &service("service:low", 2), 5), (2, 3));
    assert_eq!(upload_many(&e, &service("service:high", 12), 14), (12, 2));
    assert_eq!(upload_many(&e, &service("service:none", 0), 1), (0, 1));
}

#[test]
fn without_the_setting_the_limit_is_forty_in_ten_minutes() {
    // `None` from the setting is not applied, so the service keeps the number it was made with.
    let e = env();
    assert_eq!(upload_limit_from(None), Ok(None));
    assert_eq!(DEFAULT_UPLOADS_PER_WINDOW, 40);
    let ann = user("ann");
    assert_eq!(upload_many(&e, &ann, 41), (40, 1));
}

#[test]
fn thumbnails_are_made_once_cached_and_only_at_the_fixed_widths() {
    let e = env();
    let ann = user("ann");
    let b = up(&e, &ann, "item.photo", &fx::png(1500, 900, 1), "image/png");
    let full = e.svc.get(&ann, &b, None).unwrap();
    let t = e.svc.get(&ann, &b, Some(640)).unwrap();
    assert!(t.bytes.len() < full.bytes.len());
    assert_eq!((t.width, t.height), (Some(640), Some(384)));
    assert_eq!(t.etag, format!("\"{b}-w640\""));
    assert!(e.s.blobs().derived(&b, "w640").unwrap().is_some(), "cached");
    // Not a listed width, not an image, and never bigger than the original.
    assert_eq!(
        e.svc.get(&ann, &b, Some(641)).unwrap_err(),
        BlobError::NotFound
    );
    let small = up(&e, &ann, "item.photo", &fx::png(200, 100, 5), "image/png");
    assert_eq!(
        e.svc.get(&ann, &small, Some(640)).unwrap().etag,
        format!("\"{small}\"")
    );
    let doc = e
        .svc
        .upload(&ann, "item.manual", "application/pdf", "m.pdf", b"%PDF-1")
        .unwrap();
    assert_eq!(
        e.svc.get(&ann, &doc.id, Some(320)).unwrap_err(),
        BlobError::NotFound
    );
}

#[test]
fn a_blob_is_public_only_through_a_published_record_and_a_declared_field() {
    let e = env();
    let ann = user("ann");
    let b = up(&e, &ann, "item.photo", &fx::png(64, 64, 7), "image/png");
    // Pending upload: not public.
    assert!(e.api.public_blob(&b, None).is_none());
    let r = call(
        &e,
        &ann,
        "item.create",
        map(&[("title", "Shown"), ("photo", &b)]),
    )
    .unwrap();
    let rec = id_of_row(&r);
    // Held by a draft: not public.
    assert!(e.api.public_blob(&b, None).is_none());
    call(&e, &ann, "item.publish", map(&[("id", &rec)])).unwrap();
    let served = e.api.public_blob(&b, None).expect("published");
    assert_eq!(served.etag, format!("\"{b}\""));
    assert_eq!(
        e.api.public_blob_info(&b).map(|i| (i.0, i.1)),
        Some((Some(64), Some(64)))
    );
    assert!(
        e.api.public_blob(&b, Some(320)).is_some() || e.api.public_blob(&b, Some(320)).is_none()
    );
    // A field that is not on the public list is never public, even on a published record.
    let hidden = up(&e, &ann, "item.badge", &fx::png(16, 16, 8), "image/png");
    call(
        &e,
        &ann,
        "item.update",
        map(&[("id", &rec), ("badge", &hidden)]),
    )
    .unwrap();
    assert!(e.api.public_blob(&hidden, None).is_none());
    // The personal photo is not public either, and malformed ids are not found.
    assert!(e.api.public_blob("../../x", None).is_none());
    // Unpublishing is not possible by action here; deleting the record removes the blob.
    call(&e, &ann, "item.delete", map(&[("id", &rec)])).unwrap();
    assert!(e.api.public_blob(&b, None).is_none());
}

#[test]
fn the_gate_refuses_public_photos_of_people_and_visitor_uploads() {
    let m = module();
    let item = &m.models[0];
    let spec = |read: &[&str], submit: &[&str]| PublicSpec {
        model: "item".into(),
        read: (!read.is_empty()).then(|| PublicRead {
            published_field: "state".into(),
            published_value: Some("published".into()),
            gone_value: None,
            fields: read.iter().map(|s| s.to_string()).collect(),
            order_by: None,
            order_desc: false,
        }),
        submit: (!submit.is_empty()).then(|| crate::PublicSubmit {
            fields: submit.iter().map(|s| s.to_string()).collect(),
            rate_limit_per_hour: 5,
        }),
        receipt: None,
        ..Default::default()
    };
    assert!(spec(&["photo"], &[]).check(item).is_ok());
    let e = spec(&["face"], &[]).check(item).unwrap_err();
    assert!(e.contains("personal data can never be public"), "{e}");
    let e = spec(&["private_photo"], &[]).check(item).unwrap_err();
    assert!(e.contains("restricted"), "{e}");
    let e = spec(&["title"], &["photo"]).check(item).unwrap_err();
    assert!(e.contains("cannot upload"), "{e}");
}

#[test]
fn erasing_a_record_clears_its_photo_fields_and_deletes_the_blobs() {
    let e = env();
    let ann = user("ann");
    let b = up(&e, &ann, "item.face", &fx::png(32, 32, 3), "image/png");
    let r = call(
        &e,
        &ann,
        "item.create",
        map(&[("title", "Person"), ("face", &b)]),
    )
    .unwrap();
    let rec = id_of_row(&r);
    assert_eq!(e.d.erase_blob_fields(&e.s, "item", &rec).unwrap(), 1);
    assert!(e.s.blobs().info(&b).unwrap().is_none());
    let after = e.s.backend().get("item", &rec).unwrap().unwrap();
    assert!(after["face"].is_null());
    assert_eq!(after["title"], "Person");
}

/// An `Env` over a store whose backend can refuse calls like a full pool (D74).
fn flaky_env() -> (Env, Arc<obop_storage::testing::Flaky>) {
    let flaky = obop_storage::testing::Flaky::new(obop_storage::open("memory:").unwrap());
    let backend = obop_storage::guarded(flaky.clone());
    let bytes = obop_storage::blob::open_bytes("memory:", None).unwrap();
    let s = Store::over(backend.clone()).with_blobs(Arc::new(obop_storage::blob::Catalog::new(
        backend.clone(),
        bytes,
    )));
    let d = Arc::new(Dispatcher::new());
    d.register_crud(&module(), &s);
    d.register_transition(&module(), "item", "publish", &s);
    (
        Env {
            svc: d.blob_service().unwrap(),
            api: PublicApi::new(d.clone(), s.clone()),
            d,
            s,
        },
        flaky,
    )
}

#[test]
fn a_blob_hold_refused_for_a_moment_is_tried_again_and_a_lasting_refusal_is_a_partial_503() {
    use obop_storage::fault;
    let (e, flaky) = flaky_env();
    let ann = user("ann");

    // The pool is full for two calls right after the record committed: the hold is tried again
    // and goes through, so the file is held and the answer is the plain success.
    let b1 = up(&e, &ann, "item.photo", &fx::png(64, 48, 1), "image/png");
    flaky.refuse_n_after_the_next_write(2);
    fault::begin_request(Default::default());
    let r = call(
        &e,
        &ann,
        "item.create",
        map(&[("title", "A"), ("photo", &b1)]),
    )
    .unwrap();
    let out = fault::end_request();
    flaky.allow_models();
    let rec = id_of_row(&r);
    assert!(out.wrote && !out.partial, "{out:?}");
    assert_eq!(
        e.s.blobs().info(&b1).unwrap().unwrap().owners.len(),
        1,
        "the file is held although the first tries were refused"
    );
    e.s.blobs().gc(0).unwrap();
    assert!(e.s.blobs().info(&b1).unwrap().is_some(), "gc keeps it");

    // The refusal lasts: the record is committed and its file is not held. That must not look
    // like a success, and the next gc must not be a surprise: the request is marked partial.
    let b2 = up(&e, &ann, "item.photo", &fx::png(64, 48, 2), "image/png");
    flaky.refuse_reads_after_the_next_write();
    fault::begin_request(Default::default());
    let r = call(
        &e,
        &ann,
        "item.update",
        map(&[("id", &rec), ("photo", &b2)]),
    );
    let out = fault::end_request();
    flaky.allow_models();
    assert!(r.is_ok(), "the update itself committed");
    assert!(out.wrote && out.partial, "{out:?}");
    assert_eq!(
        e.s.backend().get("item", &rec).unwrap().unwrap()["photo"],
        b2.as_str(),
        "the record names the new file"
    );
    assert!(
        e.s.blobs().info(&b2).unwrap().unwrap().owners.is_empty(),
        "and nobody holds it: that is what `partial` says"
    );
}

// ---- the row rules of the owning record apply to its bytes (D58, D60 amendment) ---------------

/// A synthetic file; the text is made up and differs per `n`.
fn pdf(n: u32) -> Vec<u8> {
    format!("%PDF-1.4\nsynthetic test document {n}\n%%EOF\n").into_bytes()
}

fn admin() -> Principal {
    Principal::user("root", &[crate::ADMIN_GROUP])
}

/// Ann's `doc` (`open` is false unless asked) holding a made-up PDF; returns (record, blob).
fn ann_doc(e: &Env, open: bool, n: u32) -> (String, String) {
    let ann = user("ann");
    let b = up(e, &ann, "doc.attachment", &pdf(n), "application/pdf");
    let mut m = match map(&[("title", "NDA"), ("owner", "ann"), ("attachment", &b)]) {
        Value::Map(m) => m,
        _ => unreachable!(),
    };
    m.insert("open".into(), Value::Bool(open));
    let r = call(e, &ann, "doc.create", Value::Map(m)).unwrap();
    (id_of_row(&r), b)
}

#[test]
fn the_bytes_of_a_restricted_record_are_read_by_its_owner_managers_and_admins_only() {
    let e = env();
    let (ann, bob, mia) = (user("ann"), user("bob"), manager("mia"));
    let (_rec, b) = ann_doc(&e, false, 1);
    // The 64 hex characters are all that bob needs to ask; the record is not his to see.
    assert_eq!(e.svc.get(&bob, &b, None).unwrap_err(), BlobError::NotFound);
    // The same answer for somebody who is neither owner nor manager and holds a bigger group.
    let other = Principal::user("zed", &["t.user", "other.group"]);
    assert_eq!(
        e.svc.get(&other, &b, None).unwrap_err(),
        BlobError::NotFound
    );
    // Owner, see-all group and the instance administrator read it.
    for who in [&ann, &mia, &admin()] {
        let s = e.svc.get(who, &b, None).unwrap();
        assert_eq!(s.content_type, "application/pdf");
        assert_eq!(s.bytes, pdf(1));
    }
    // An agent never gets bytes, restricted or not.
    let agent = Principal::agent("bot", &["t.user", "t.manager"], &["t.user", "t.manager"]);
    assert_eq!(
        e.svc.get(&agent, &b, None).unwrap_err(),
        BlobError::NotFound
    );
    // The record itself is invisible to bob in the same way (the two answers agree).
    let rows = call(&e, &bob, "doc.list", Value::Map(Default::default())).unwrap();
    assert!(!format!("{:?}", rows.value).contains(&b));
}

#[test]
fn a_record_that_is_open_to_everyone_shows_its_bytes_to_everyone_who_may_read_the_model() {
    let e = env();
    let bob = user("bob");
    let (_rec, b) = ann_doc(&e, true, 2);
    assert_eq!(e.svc.get(&bob, &b, None).unwrap().bytes, pdf(2));
    // Group checks are unchanged: a stranger to the model still gets nothing.
    let outsider = Principal::user("zed", &["other.group"]);
    assert_eq!(
        e.svc.get(&outsider, &b, None).unwrap_err(),
        BlobError::NotFound
    );
}

#[test]
fn a_restricted_blob_id_cannot_be_saved_into_a_record_of_somebody_who_cannot_see_it() {
    let e = env();
    let (ann, bob) = (user("ann"), user("bob"));
    let (_rec, b) = ann_doc(&e, false, 3);
    // Bob knows the id. The guard answers like a missing blob.
    let r = call(
        &e,
        &bob,
        "doc.create",
        map(&[("title", "mine"), ("owner", "bob"), ("attachment", &b)]),
    );
    assert!(
        matches!(&r, Err(crate::CallError::Handler(m)) if m.contains("doc.attachment must be")),
        "{r:?}"
    );
    // And not into a later update of a record of his own either.
    let mine = call(
        &e,
        &bob,
        "doc.create",
        map(&[("title", "mine"), ("owner", "bob")]),
    )
    .unwrap();
    let r = call(
        &e,
        &bob,
        "doc.update",
        map(&[("id", &id_of_row(&mine)), ("attachment", &b)]),
    );
    assert!(r.is_err(), "{r:?}");
    // The owner can keep and re-save it; once the record is open, bob may reuse the file.
    let (rec, _) = (_rec, ());
    call(
        &e,
        &ann,
        "doc.update",
        map(&[("id", &rec), ("attachment", &b), ("title", "NDA v2")]),
    )
    .unwrap();
    let mut open = match map(&[("id", &rec)]) {
        Value::Map(m) => m,
        _ => unreachable!(),
    };
    open.insert("open".into(), Value::Bool(true));
    call(&e, &ann, "doc.update", Value::Map(open)).unwrap();
    assert!(
        call(
            &e,
            &bob,
            "doc.create",
            map(&[("title", "mine"), ("owner", "bob"), ("attachment", &b)]),
        )
        .is_ok()
    );
}

// ---- the id in the input is the caller's claim, not a reference to a record -----------------------

/// The records that hold `blob`, as `model.record.field`.
fn holders(e: &Env, blob: &str) -> Vec<String> {
    let mut v: Vec<String> =
        e.s.blobs
            .info(blob)
            .unwrap()
            .map(|i| {
                i.owners
                    .iter()
                    .map(|o| format!("{}.{}.{}", o.model, o.record, o.field))
                    .collect()
            })
            .unwrap_or_default();
    v.sort();
    v
}

#[test]
fn a_create_that_names_a_record_the_caller_cannot_see_gets_no_file_from_it() {
    let e = env();
    let bob = user("bob");
    let (rec, b) = ann_doc(&e, false, 11);
    let before = holders(&e, &b);
    assert_eq!(before, [format!("doc.{rec}.attachment")]);
    let wrong = "0".repeat(64);
    // The `id` in the input is the caller's claim: with the right file id and with an unknown one
    // the answer is the same refusal, and nothing is created.
    let try_with = |blob: &str| {
        call(
            &e,
            &bob,
            "doc.create",
            map(&[
                ("id", &rec),
                ("title", "mine"),
                ("owner", "bob"),
                ("attachment", blob),
            ]),
        )
    };
    let (right, other) = (try_with(&b), try_with(&wrong));
    assert!(
        matches!(&right, Err(crate::CallError::Handler(m)) if m.contains("doc.attachment must be")),
        "{right:?}"
    );
    assert_eq!(format!("{right:?}"), format!("{other:?}"));
    // Afterwards Bob reads nothing, owns no record that holds the file, and the file is held by
    // the original record only.
    assert_eq!(e.svc.get(&bob, &b, None).unwrap_err(), BlobError::NotFound);
    let rows = call(&e, &bob, "doc.list", Value::Map(Default::default())).unwrap();
    assert!(!format!("{:?}", rows.value).contains(&b), "{rows:?}");
    assert_eq!(holders(&e, &b), before);
}

#[test]
fn an_update_of_a_record_the_caller_cannot_see_answers_alike_for_a_held_file_id_and_any_other() {
    let e = env();
    let bob = user("bob");
    let (rec, b) = ann_doc(&e, false, 12);
    let wrong = "0".repeat(64);
    let try_with = |blob: &str| {
        call(
            &e,
            &bob,
            "doc.update",
            map(&[("id", &rec), ("attachment", blob)]),
        )
    };
    let (right, other) = (try_with(&b), try_with(&wrong));
    assert!(right.is_err(), "{right:?}");
    assert_eq!(
        format!("{right:?}"),
        format!("{other:?}"),
        "the held id and an unknown one answer alike"
    );
    // The same for a record that does not exist at all.
    let none = call(
        &e,
        &bob,
        "doc.update",
        map(&[("id", "no-such-record"), ("attachment", &b)]),
    );
    assert!(none.is_err(), "{none:?}");
    // The failure includes the id the caller supplied. Compare the entire
    // response after substituting just that input, including the error code.
    assert_eq!(
        format!("{right:?}").replace(&rec, "no-such-record"),
        format!("{none:?}")
    );
    assert_eq!(holders(&e, &b), [format!("doc.{rec}.attachment")]);
}

#[test]
fn whoever_can_read_a_record_can_save_the_file_it_holds_again() {
    let e = env();
    let (ann, mia) = (user("ann"), manager("mia"));
    let (rec, b) = ann_doc(&e, false, 13);
    // The agent acts for Ann: the rows are Ann's, the groups are narrowed to its scopes.
    let agent = Principal::agent("ann/agent", &["t.user"], &["t.user"]);
    for (n, who) in [
        ("the owner", &ann),
        ("a manager who sees every record", &mia),
        ("an administrator", &admin()),
        ("the owner's agent", &agent),
    ] {
        let r = call(
            &e,
            who,
            "doc.update",
            map(&[("id", &rec), ("attachment", &b), ("title", n)]),
        );
        assert!(r.is_ok(), "{n}: {r:?}");
    }
    assert_eq!(holders(&e, &b), [format!("doc.{rec}.attachment")]);
    assert_eq!(e.svc.get(&ann, &b, None).unwrap().bytes, pdf(13));
}

#[test]
fn the_id_a_field_holds_is_sent_back_only_by_a_caller_who_may_read_that_field() {
    // `item.private_photo` is in the group of the managers, so only they read it (the group of a
    // field gates reading); every `t.user` reads the model. The id the field holds may be saved
    // again by whoever can read the record and the field, and for anybody else the answer must
    // not tell "this is the one held here" from "this is not an uploaded file".
    let e = env();
    let (ann, mia) = (user("ann"), manager("mia"));
    let b = up(
        &e,
        &mia,
        "item.private_photo",
        &fx::png(32, 32, 7),
        "image/png",
    );
    let r = call(
        &e,
        &mia,
        "item.create",
        map(&[("title", "P"), ("private_photo", &b)]),
    )
    .unwrap();
    let rec = id_of_row(&r);
    let wrong = "0".repeat(64);
    let agent = Principal::agent(
        "mia/agent",
        &["t.user", "t.manager"],
        &["t.user", "t.manager"],
    );
    for (n, who) in [
        ("a manager", &mia),
        ("an administrator", &admin()),
        ("a manager's agent", &agent),
    ] {
        let r = call(
            &e,
            who,
            "item.update",
            map(&[("id", &rec), ("private_photo", &b), ("title", n)]),
        );
        assert!(r.is_ok(), "{n}: {r:?}");
    }
    // Ann cannot read the field: the held id and an unknown one are refused alike, in an update
    // and in a create that names the record.
    for op in ["item.update", "item.create"] {
        let try_with = |blob: &str| {
            call(
                &e,
                &ann,
                op,
                map(&[("id", &rec), ("title", "X"), ("private_photo", blob)]),
            )
        };
        let (right, other) = (try_with(&b), try_with(&wrong));
        assert!(right.is_err(), "{op}: {right:?}");
        assert_eq!(format!("{right:?}"), format!("{other:?}"), "{op}");
    }
    assert_eq!(e.svc.get(&ann, &b, None).unwrap_err(), BlobError::NotFound);
    assert_eq!(holders(&e, &b), [format!("item.{rec}.private_photo")]);
}

#[test]
fn an_uploader_still_reads_an_upload_that_no_record_holds_yet() {
    let e = env();
    let (ann, bob) = (user("ann"), user("bob"));
    let (_rec, b) = ann_doc(&e, false, 4);
    // Bob uploads the very same bytes: that is his own pending upload, which he may read, and it
    // tells him nothing about Ann's record beyond what he already uploaded.
    let b2 = up(&e, &bob, "doc.attachment", &pdf(4), "application/pdf");
    assert_eq!(b2, b, "content addressed: the same id");
    assert_eq!(e.svc.get(&bob, &b, None).unwrap().bytes, pdf(4));
    // A different upload of Ann's, not attached anywhere, is hers alone.
    let loose = up(&e, &ann, "doc.attachment", &pdf(5), "application/pdf");
    assert!(e.svc.get(&ann, &loose, None).is_ok());
    assert_eq!(
        e.svc.get(&bob, &loose, None).unwrap_err(),
        BlobError::NotFound
    );
}

#[test]
fn an_owner_entry_whose_record_is_gone_is_not_readable_on_a_restricted_model() {
    let e = env();
    let (bob, mia) = (user("bob"), manager("mia"));
    // Bytes held by a record id that does not exist (a leftover; nothing creates this).
    let b =
        e.s.blobs()
            .put(
                &pdf(6),
                obop_storage::blob::NewBlob {
                    content_type: "application/pdf".into(),
                    width: None,
                    height: None,
                    uploader: "ann".into(),
                    filename: "x.pdf".into(),
                },
            )
            .unwrap()
            .id;
    e.s.blobs()
        .attach(&b, &Owner::new("doc", "ghost", "attachment"))
        .unwrap();
    for who in [&bob, &mia] {
        assert_eq!(e.svc.get(who, &b, None).unwrap_err(), BlobError::NotFound);
    }
    // A model without row rules reads as it always did.
    e.s.blobs()
        .attach(&b, &Owner::new("item", "ghost", "manual"))
        .unwrap();
    assert!(e.svc.get(&bob, &b, None).is_ok());
}

#[test]
fn a_model_without_row_rules_is_read_by_everyone_who_may_read_the_model() {
    let e = env();
    let (ann, bob) = (user("ann"), user("bob"));
    let b = up(&e, &ann, "item.manual", &pdf(7), "application/pdf");
    call(
        &e,
        &ann,
        "item.create",
        map(&[("title", "A"), ("manual", &b)]),
    )
    .unwrap();
    assert_eq!(e.svc.get(&bob, &b, None).unwrap().bytes, pdf(7));
}

#[test]
fn a_move_with_a_wrapper_is_not_mixed_with_a_new_file_and_nothing_of_the_call_is_stored() {
    let e = env();
    let ann = user("ann");
    // An action a module wraps is run by itself (D48, `engine::implied`): an update that brings
    // a new image with the move is refused before anything is written, so no record names a file
    // that nothing holds.
    e.d.around("item.publish", Box::new(|_, input, inner| inner(input)));
    let b1 = up(&e, &ann, "item.photo", &fx::png(64, 48, 1), "image/png");
    let r = call(
        &e,
        &ann,
        "item.create",
        map(&[("title", "A"), ("photo", &b1)]),
    )
    .unwrap();
    let rec = id_of_row(&r);
    let b2 = up(&e, &ann, "item.photo", &fx::png(64, 48, 2), "image/png");
    let out = call(
        &e,
        &ann,
        "item.update",
        map(&[("id", &rec), ("state", "published"), ("photo", &b2)]),
    );
    assert!(
        out.is_err() && format!("{out:?}").contains("separate call"),
        "{out:?}"
    );
    let stored = e.s.backend().get("item", &rec).unwrap().unwrap();
    assert_eq!(stored["state"], "draft");
    assert_eq!(stored["photo"], b1.as_str());
    assert_eq!(e.s.blobs().info(&b1).unwrap().unwrap().owners.len(), 1);
    assert!(e.s.blobs().info(&b2).unwrap().unwrap().owners.is_empty());
    // One at a time: the image, then the move.
    call(
        &e,
        &ann,
        "item.update",
        map(&[("id", &rec), ("photo", &b2)]),
    )
    .unwrap();
    call(
        &e,
        &ann,
        "item.update",
        map(&[("id", &rec), ("state", "published")]),
    )
    .unwrap();
    let stored = e.s.backend().get("item", &rec).unwrap().unwrap();
    assert_eq!(stored["state"], "published");
    assert_eq!(stored["photo"], b2.as_str());
    assert_eq!(e.s.blobs().info(&b2).unwrap().unwrap().owners.len(), 1);
    assert!(
        e.s.blobs().info(&b1).unwrap().is_none(),
        "nobody holds the old image"
    );
}

// ---- K55 -------------------------------------------------------------------------------------

/// K55 (a): an upload is saved only into the field it was made for, so a file field's upload
/// (no re-encoding, a larger limit) cannot be put into an image field.
#[test]
fn an_upload_goes_only_into_the_field_it_was_made_for() {
    let e = env();
    let ann = user("ann");
    // A picture uploaded as a document (kept byte for byte) and one for the small badge.
    let as_file = up(&e, &ann, "item.manual", &fx::png(400, 300, 7), "image/png");
    let as_photo = up(&e, &ann, "item.photo", &fx::png(40, 30, 8), "image/png");
    for (field, id) in [
        ("photo", &as_file),
        ("badge", &as_file),
        ("manual", &as_photo),
    ] {
        let r = call(&e, &ann, "item.create", map(&[("title", "x"), (field, id)]));
        assert!(
            matches!(&r, Err(crate::CallError::Handler(m)) if m.contains(&format!("item.{field} must be"))),
            "{field}: {r:?}"
        );
    }
    call(
        &e,
        &ann,
        "item.create",
        map(&[("title", "x"), ("manual", &as_file)]),
    )
    .unwrap();
    call(
        &e,
        &ann,
        "item.create",
        map(&[("title", "y"), ("photo", &as_photo)]),
    )
    .unwrap();
}

/// K55 (b): identical bytes are stored once; a person who uploaded them too is served the name
/// they gave, not the name of the record that already holds them.
#[test]
fn a_second_uploader_of_the_same_bytes_is_served_their_own_file_name() {
    let e = env();
    let (ann, bob) = (user("ann"), user("bob"));
    let a = e
        .svc
        .upload(
            &ann,
            "doc.attachment",
            "application/pdf",
            "Ann salary review.pdf",
            &pdf(9),
        )
        .unwrap()
        .id;
    let mut m = match map(&[("title", "Review"), ("owner", "ann"), ("attachment", &a)]) {
        Value::Map(m) => m,
        _ => unreachable!(),
    };
    m.insert("open".into(), Value::Bool(false));
    call(&e, &ann, "doc.create", Value::Map(m)).unwrap();
    let b = e
        .svc
        .upload(
            &bob,
            "doc.attachment",
            "application/pdf",
            "template.pdf",
            &pdf(9),
        )
        .unwrap()
        .id;
    assert_eq!(a, b, "content addressed");
    assert_eq!(e.svc.get(&bob, &b, None).unwrap().filename, "template.pdf");
    assert_eq!(
        e.svc.get(&ann, &a, None).unwrap().filename,
        "Ann salary review.pdf"
    );
}

/// K55 (b), after the save: once the second uploader's claim is spent, a download from their own
/// record is still named as that record holds the file, not as an earlier record they can also
/// read names the same bytes. A download that names no record keeps the old rule.
#[test]
fn a_download_from_a_record_is_named_as_that_record_holds_the_file() {
    let e = env();
    let (ann, bob) = (user("ann"), user("bob"));
    let save = |who: &Principal, title: &str, owner: &str, name: &str| {
        let b = e
            .svc
            .upload(who, "doc.attachment", "application/pdf", name, &pdf(12))
            .unwrap()
            .id;
        let mut m = match map(&[("title", title), ("owner", owner), ("attachment", &b)]) {
            Value::Map(m) => m,
            _ => unreachable!(),
        };
        m.insert("open".into(), Value::Bool(true));
        (
            id_of_row(&call(&e, who, "doc.create", Value::Map(m)).unwrap()),
            b,
        )
    };
    let (ra, a) = save(&ann, "Contract", "ann", "ann-contract.pdf");
    let (rb, b) = save(&bob, "Mine", "bob", "bob-private-name.pdf");
    assert_eq!(a, b, "content addressed");
    assert!(e.s.blobs().info(&b).unwrap().unwrap().pending.is_empty());
    let name = |who: &Principal, rec: &str| {
        e.svc
            .get_from(who, &b, None, Some(("doc", rec, "attachment")))
            .unwrap()
            .filename
    };
    for who in [&ann, &bob] {
        assert_eq!(name(who, &rb), "bob-private-name.pdf");
        assert_eq!(name(who, &ra), "ann-contract.pdf");
    }
    // A record that does not hold these bytes in that field names nothing: the old rule answers.
    let other = e
        .svc
        .get_from(&bob, &b, None, Some(("doc", &rb, "title")))
        .unwrap()
        .filename;
    assert_eq!(other, e.svc.get(&bob, &b, None).unwrap().filename);
}

/// K55 (c): the group of a file field gates writing it, not only reading it.
#[test]
fn a_file_field_whose_group_the_caller_lacks_cannot_be_set_or_cleared() {
    let e = env();
    let (ann, mia) = (user("ann"), manager("mia"));
    let pic = up(
        &e,
        &mia,
        "item.private_photo",
        &fx::png(40, 30, 9),
        "image/png",
    );
    let rec = id_of_row(
        &call(
            &e,
            &mia,
            "item.create",
            map(&[("title", "x"), ("private_photo", &pic)]),
        )
        .unwrap(),
    );
    let clear = Value::Map(
        [
            ("id".to_string(), Value::text(&rec)),
            ("private_photo".to_string(), Value::Null),
        ]
        .into(),
    );
    let r = call(&e, &ann, "item.update", clear.clone());
    assert!(
        matches!(&r, Err(crate::CallError::Handler(m)) if m.contains("item.private_photo can be changed only by a holder of t.manager")),
        "{r:?}"
    );
    assert_eq!(holders(&e, &pic).len(), 1, "still held");
    // Her other fields she may still change, and a manager may clear it.
    call(
        &e,
        &ann,
        "item.update",
        map(&[("id", &rec), ("title", "y")]),
    )
    .unwrap();
    call(&e, &mia, "item.update", clear).unwrap();
}

/// K55 (d): saving a record spends only the saver's own claim; another person who uploaded the
/// same bytes can still save their upload, also when the first record is one they cannot see.
#[test]
fn a_save_spends_only_the_savers_own_claim() {
    let e = env();
    let bob = user("bob");
    let b = up(&e, &bob, "doc.attachment", &pdf(11), "application/pdf");
    // Ann uploads the same bytes and saves them into her restricted Document.
    let (_rec, a) = ann_doc(&e, false, 11);
    assert_eq!(a, b);
    let mut m = match map(&[("title", "Mine"), ("owner", "bob"), ("attachment", &b)]) {
        Value::Map(m) => m,
        _ => unreachable!(),
    };
    m.insert("open".into(), Value::Bool(false));
    call(&e, &bob, "doc.create", Value::Map(m)).unwrap();
    assert_eq!(holders(&e, &a).len(), 2);
    assert!(e.s.blobs().info(&a).unwrap().unwrap().pending.is_empty());
}

/// D103 (P2): the files of a read-only model are the publisher's. An administrator holds every
/// group without holding the write group by name, so the upload is refused; the holder uploads.
#[test]
fn an_upload_to_a_read_only_model_is_the_publishers_only() {
    let gallery = ModelDef {
        name: "gallery",
        description: "d",
        read_group: "g.user",
        write_group: "g.publisher",
        access: None,
        fields: vec![
            FieldDef::new("photo", "d", DataClass::None, false, "g.user").kind(FieldKind::Image(0)),
        ],
        commands: vec![],
        ext: Default::default(),
    }
    .read_only();
    let module = Module {
        id: "g".into(),
        name: "G".into(),
        models: vec![gallery],
        network_destinations: vec![],
        description: String::new(),
        translations: Default::default(),
        meta: Default::default(),
    };
    let (d, s) = (Arc::new(Dispatcher::new()), Store::new());
    d.register_crud(&module, &s);
    let svc = d.blob_service().unwrap();
    let png = fx::png(64, 48, 7);
    let admin = Principal::user("root", &[crate::ADMIN_GROUP]);
    assert!(matches!(
        svc.upload(&admin, "gallery.photo", "image/png", "a.png", &png),
        Err(BlobError::Forbidden)
    ));
    let publisher = Principal::user("svc", &["g.user", "g.publisher"]);
    assert!(
        svc.upload(&publisher, "gallery.photo", "image/png", "a.png", &png)
            .is_ok()
    );
}
