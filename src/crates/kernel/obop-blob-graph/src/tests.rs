use super::fake::{W, World, serve};
use super::*;

fn store() -> (GraphBytes, W) {
    let w: W = Arc::new(Mutex::new(World {
        good_token: "t1".into(),
        ..World::default()
    }));
    let base = serve(w.clone());
    let cfg = Config {
        site: Site::parse("https://contoso.sharepoint.com/sites/Team").unwrap(),
        token: Arc::new(|refused| Ok(if refused.is_some() { "t2" } else { "t1" }.into())),
        api_base: base,
        retry_pause: Duration::from_millis(1),
        max_attempts: 3,
    };
    (GraphBytes::new(cfg), w)
}

fn key(c: char) -> String {
    c.to_string().repeat(64)
}

fn read(s: &GraphBytes, k: &str) -> Option<Vec<u8>> {
    s.open(k).unwrap().map(|mut r| {
        let mut v = Vec::new();
        r.read_to_end(&mut v).unwrap();
        v
    })
}

#[test]
fn a_file_goes_in_comes_back_and_goes_away() {
    let (s, w) = store();
    let k = key('a');
    assert_eq!(read(&s, &k), None);
    assert_eq!(s.keys().unwrap(), Vec::<String>::new());
    let named = Named {
        name: "Table 100% ä.png",
        content_type: "image/png",
    };
    s.put_named(&k, b"picture", named).unwrap();
    assert_eq!(read(&s, &k).unwrap(), b"picture");
    let at = format!("obop files/{k}/Table 100_ ä.png");
    let kept = w.lock().unwrap().files.get(&at).cloned();
    assert_eq!(kept, Some(Some((b"picture".to_vec(), "image/png".into()))));
    assert!(s.delete(&k).unwrap());
    assert!(!s.delete(&k).unwrap());
    assert_eq!(read(&s, &k), None);
}

#[test]
fn an_office_file_reads_back_exactly_although_sharepoint_changes_it() {
    let (s, w) = store();
    let k = key('b');
    let named = Named {
        name: "Offer.DOCX",
        content_type: "application/x",
    };
    s.put_named(&k, b"document", named).unwrap();
    assert_eq!(read(&s, &k).unwrap(), b"document");
    assert_eq!(
        w.lock().unwrap().files.len(),
        4,
        "two folders, the file and its exact copy"
    );
    s.delete(&k).unwrap();
    assert_eq!(w.lock().unwrap().files.len(), 1, "both copies are gone");
}

#[test]
fn storing_the_same_content_again_under_another_name_keeps_one_file() {
    let (s, w) = store();
    let k = key('c');
    for name in ["one.txt", "two.txt"] {
        let named = Named {
            name,
            content_type: "text/plain",
        };
        s.put_named(&k, b"same", named).unwrap();
    }
    let n = w
        .lock()
        .unwrap()
        .files
        .keys()
        .filter(|p| p.ends_with(".txt"))
        .count();
    assert_eq!(n, 1);
}

#[test]
fn a_renamed_file_is_still_found() {
    let (s, w) = store();
    let k = key('d');
    s.put(&k, b"x").unwrap();
    {
        let mut w = w.lock().unwrap();
        let old = w.files.keys().last().unwrap().clone();
        let v = w.files.remove(&old).unwrap();
        w.files
            .insert(format!("obop files/{k}/renamed by hand.bin"), v);
    }
    assert_eq!(read(&s, &k).unwrap(), b"x");
}

#[test]
fn every_page_of_keys_is_read_and_other_folders_are_left_out() {
    let (s, w) = store();
    for c in ['1', '2', '3', '4', '5'] {
        s.put(&key(c), b"x").unwrap();
    }
    w.lock()
        .unwrap()
        .files
        .insert("obop files/holiday".into(), None);
    assert_eq!(s.keys().unwrap().len(), 5);
}

#[test]
fn the_token_never_goes_to_the_download_address() {
    let (s, w) = store();
    let k = key('e');
    s.put(&k, b"x").unwrap();
    read(&s, &k).unwrap();
    let w = w.lock().unwrap();
    let d: Vec<_> = w
        .log
        .iter()
        .filter(|l| l.1.starts_with("/download/"))
        .collect();
    assert_eq!(d.len(), 1);
    assert!(!d[0].2);
}

#[test]
fn a_refused_token_is_renewed_once_and_a_busy_service_is_asked_again() {
    let (s, w) = store();
    w.lock().unwrap().good_token = "t2".into();
    w.lock().unwrap().first = vec![(503, ""), (429, "retry-after: 0\r\n")];
    s.put(&key('f'), b"x").unwrap();
    w.lock().unwrap().good_token = "neither".into();
    let e = s.put(&key('f'), b"x").unwrap_err().to_string();
    assert!(
        e.contains("401") && e.contains("application permission"),
        "{e}"
    );
    w.lock().unwrap().good_token = "t1".into();
    w.lock().unwrap().first = vec![(500, ""), (500, ""), (500, "")];
    let e = s.keys().unwrap_err().to_string();
    assert!(e.contains("gave up after 3"), "{e}");
}

#[test]
fn a_service_in_trouble_is_an_error_and_not_a_missing_file() {
    let (s, w) = store();
    let k = key('a');
    s.put(&k, b"x").unwrap();
    w.lock().unwrap().first = vec![(403, "")];
    assert!(s.open(&k).is_err());
}

#[test]
fn a_site_address_is_read_strictly() {
    let site = |s: &str| Site::parse(s).map(|s| format!("{}{}", s.host, s.path));
    assert_eq!(
        site(
            " https://Contoso.sharepoint.com/sites/Team/Shared%20Documents/Forms/AllItems.aspx?x=1 "
        )
        .unwrap(),
        "contoso.sharepoint.com/sites/Team"
    );
    assert_eq!(
        site("https://contoso.sharepoint.com").unwrap(),
        "contoso.sharepoint.com"
    );
    assert_eq!(
        site("https://contoso-my.sharepoint.com/personal/ada_contoso_com/").unwrap(),
        "contoso-my.sharepoint.com/personal/ada_contoso_com"
    );
    for bad in [
        "",
        "contoso",
        "http://contoso.sharepoint.com/sites/T",
        "https://sharepoint.com.evil.test/sites/T",
        "https://evil.test/sites/T",
        "https://a@contoso.sharepoint.com/sites/T",
        "https://contoso.sharepoint.com:444/sites/T",
        "https://contoso.sharepoint.com/sites",
        "https://contoso.sharepoint.com/other/T",
    ] {
        assert!(site(bad).is_err(), "{bad}");
    }
}

#[test]
fn names_are_made_fit_for_sharepoint() {
    let k = key('9');
    for (given, want) in [
        ("a:b*c?.txt", "a_b_c_.txt"),
        ("~$lock.docx", "file $lock.docx"),
        ("CON.txt", "file CON.txt"),
        ("trail. ", "trail"),
        ("", "file 999999999999"),
        ("..", "file 999999999999"),
    ] {
        assert_eq!(file_name(given, &k), want, "{given}");
    }
    assert!(file_name(&"x".repeat(500), &k).len() <= 100);
}
