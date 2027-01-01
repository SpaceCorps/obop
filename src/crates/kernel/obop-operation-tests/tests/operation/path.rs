use obop_operation::{Call, Method, Why};

#[test]
fn a_wildcard_or_traversal_template_is_refused() {
    for path in [
        "",
        "api/Note",
        "/api//Note",
        "/api/Note/",
        "/api/*",
        "/api/Note*",
        "/api/**",
        "/api/../Note",
        "/api/./Note",
        "/api/%2e%2e",
        "/api\\Note",
        "/api/Note?x=1",
        "/api/Note#x",
        "/api/{}",
        "/api/{id}x",
        "/api/x{id}",
        "/api/{id}/{id}",
        "/api/{..}",
        "/api/{id:any}",
        "/api/{id:}",
        "https://api.example.test/api",
    ] {
        let refused = Call::get(path).check().expect_err(path);
        assert_eq!(refused.why, Why::BadDeclaration, "{path}");
        assert!(!Call::get(path).matches(Method::Get, path), "{path}");
    }
    assert!(Call::get("/api/Note").with_query("a b").check().is_err());
    assert!(
        Call::get("/api/Note")
            .with_query("a")
            .with_query("a")
            .check()
            .is_err()
    );
}

fn options() -> Call {
    Call::get("/api/Note/Options/{id}").with_query("Customer")
}

#[test]
fn a_target_is_rendered_from_exactly_what_the_template_names() {
    let target = options()
        .target(&[("id", "12")], &[("Customer", "7")])
        .expect("renders");
    assert_eq!(target, "/api/Note/Options/12?Customer=7");
    assert!(options().matches(Method::Get, &target));
}

#[test]
fn a_value_cannot_name_another_path() {
    let long = "1".repeat(65);
    for value in [
        "",
        "..",
        "1/2",
        "1?x=1",
        "1#",
        "1%2F2",
        "1\\2",
        "1 2",
        "1&y=2",
        "*",
        long.as_str(),
    ] {
        let refused = options()
            .target(&[("id", value)], &[("Customer", "7")])
            .expect_err(value);
        assert_eq!(refused.why, Why::BadValue, "{value}");
        assert!(
            options()
                .target(&[("id", "12")], &[("Customer", value)])
                .is_err(),
            "{value}"
        );
    }
}

#[test]
fn an_id_is_a_number_unless_the_template_says_token() {
    let call = options();
    for value in ["List", "12a", "-1", "1_2"] {
        assert!(
            call.target(&[("id", value)], &[("Customer", "7")]).is_err(),
            "{value}"
        );
        assert!(
            !call.matches(
                Method::Get,
                &format!("/api/Note/Options/{value}?Customer=7")
            ),
            "{value}"
        );
    }
    let named = Call::get("/api/Note/{name:token}");
    assert_eq!(
        named.target(&[("name", "ab-1_c")], &[]).as_deref(),
        Ok("/api/Note/ab-1_c")
    );
    assert!(named.matches(Method::Get, "/api/Note/List"));
    assert!(named.target(&[("name", "..")], &[]).is_err());
}

#[test]
fn a_target_takes_no_more_and_no_less() {
    let call = options();
    assert!(call.target(&[], &[("Customer", "7")]).is_err());
    assert!(call.target(&[("id", "1")], &[]).is_err());
    assert!(
        call.target(&[("id", "1"), ("other", "2")], &[("Customer", "7")])
            .is_err()
    );
    assert!(
        call.target(&[("id", "1")], &[("Customer", "7"), ("Also", "2")])
            .is_err()
    );
    assert!(
        call.target(&[("id", "1"), ("id", "2")], &[("Customer", "7")])
            .is_err()
    );
}

#[test]
fn a_request_matches_only_the_call_it_is() {
    let call = options();
    assert!(!call.matches(Method::Post, "/api/Note/Options/12?Customer=7"));
    for target in [
        "/api/Note/Options/12",
        "/api/Note/Options?Customer=7",
        "/api/Note/Options/12/x?Customer=7",
        "/api/Note/Options/..?Customer=7",
        "/api/Note/Options/%2e%2e?Customer=7",
        "/api/note/Options/12?Customer=7",
        "/api/Note/Options/12?customer=7",
        "/api/Note/Options/12?Customer=7&Customer=8",
        "/api/Note/Options/12?Customer=7&x=1",
        "/api/Note/Options/12?Customer=",
        "//api/Note/Options/12?Customer=7",
    ] {
        assert!(!call.matches(Method::Get, target), "{target}");
    }
    let plain = Call::get("/api/Note/List");
    assert!(plain.matches(Method::Get, "/api/Note/List"));
    assert!(!plain.matches(Method::Get, "/api/Note/List?page=2"));
    assert!(!plain.matches(Method::Get, "/api/Note/List?"));
}
