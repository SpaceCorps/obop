//! Raw HTML shows as text, a remote picture becomes a link, and links go to `http`, `https`
//! or `mailto` only.

mod support;

use obop_mail_html::Format;
use support::{hrefs, html, markdown, tags, template, values};

#[test]
fn raw_html_shows_as_text() {
    let body = "Before <b>bold</b> after.\n\n<script>alert(1)</script>\n\n\
                <div onclick=\"x()\">\nhello\n</div>\n\nAn <img src=x onerror=alert(1)> here.";
    let r = markdown(body);
    let page = html(&r);
    for written in [
        "&lt;b&gt;bold&lt;/b&gt;",
        "&lt;script&gt;alert(1)",
        "&lt;div onclick=",
    ] {
        assert!(page.contains(written), "{written}: {page}");
    }
    let tags = tags(page);
    for element in ["b", "script", "div", "img"] {
        assert!(!tags.iter().any(|t| t == element), "<{element}> in {page}");
    }
    assert!(r.text.contains("<script>alert(1)</script>"), "{}", r.text);
}

#[test]
fn a_remote_picture_becomes_a_link() {
    let r = markdown("![The chart](https://example.com/c.png) and ![](https://example.com/d.png)");
    let page = html(&r);
    assert!(!tags(page).iter().any(|t| t == "img"), "{page}");
    assert!(page.contains(">The chart</a>"), "{page}");
    assert!(page.contains(">https://example.com/d.png</a>"), "{page}");
    assert_eq!(
        r.links,
        ["https://example.com/c.png", "https://example.com/d.png"]
    );
    assert_eq!(
        r.text,
        "The chart (https://example.com/c.png) and https://example.com/d.png"
    );
}

#[test]
fn a_picture_in_a_link_leaves_one_link() {
    let r = markdown("[![Our site](https://example.com/i.png)](https://example.com/home)");
    assert_eq!(r.links, ["https://example.com/home"]);
    assert_eq!(hrefs(html(&r)), ["https://example.com/home"]);
    assert_eq!(r.text, "Our site (https://example.com/home)");
}

#[test]
fn a_picture_that_is_not_remote_keeps_only_its_description() {
    let r = markdown("![dot](data:image/png;base64,AAAA) ![file](cid:logo)");
    assert!(r.links.is_empty());
    assert_eq!(r.refused_links, ["data:image/png;base64,AAAA", "cid:logo"]);
    assert_eq!(r.text, "dot file");
    assert!(!html(&r).contains("data:"), "{}", html(&r));
}

#[test]
fn only_http_https_and_mailto_become_links() {
    let refused = [
        "javascript:alert(1)",
        "JavaScript:alert(1)",
        "data:text/html,x",
        "ftp://example.com/x",
        "file:///etc/hosts",
        "/relative",
        "//example.com/x",
        "vbscript:x",
        "https:",
        "mailto:",
        "#anchor",
    ];
    for url in refused {
        let r = markdown(&format!("[press]({url})"));
        assert!(r.links.is_empty(), "{url}");
        assert!(hrefs(html(&r)).is_empty(), "{url}: {}", html(&r));
        assert_eq!(r.refused_links, [url], "{url}");
        assert_eq!(r.text, "press", "{url}");
    }
    let r = markdown("<ftp://example.com/x> [a][r]\n\n[r]: javascript:x");
    assert!(r.links.is_empty() && hrefs(html(&r)).is_empty());
    assert_eq!(r.refused_links, ["ftp://example.com/x", "javascript:x"]);

    let r = markdown(
        "[a](http://example.com/a) [b](HTTPS://example.com/b) [c](mailto:c@example.com) \
         <d@example.com> <https://example.com/e>",
    );
    let wanted = [
        "http://example.com/a",
        "https://example.com/b",
        "mailto:c@example.com",
        "mailto:d@example.com",
        "https://example.com/e",
    ];
    assert_eq!(r.links, wanted);
    assert_eq!(hrefs(html(&r)), wanted);
    assert!(r.refused_links.is_empty());
}

#[test]
fn the_scheme_is_checked_after_the_values_are_in() {
    let body = "[Reset]({{url}}) [up](http{{s}}://example.com/up)";
    let good = values(&[("url", "https://example.com/r?t=1&u=2"), ("s", "s")]);
    let r = template(Format::Markdown, body, &good, None);
    assert_eq!(
        r.links,
        ["https://example.com/r?t=1&u=2", "https://example.com/up"]
    );
    assert_eq!(hrefs(html(&r)), r.links);

    for bad in [
        "javascript:alert(1)",
        " javascript:alert(1)",
        "data:text/html,x",
        "",
    ] {
        let vars = values(&[("url", bad), ("s", "x")]);
        let r = template(Format::Markdown, body, &vars, None);
        assert!(r.links.is_empty(), "{bad:?}: {:?}", r.links);
        assert!(hrefs(html(&r)).is_empty(), "{bad:?}: {}", html(&r));
        assert!(r.text.starts_with("Reset up"), "{}", r.text);
    }
    // Spaces in a value do not end the address.
    let vars = values(&[("url", " https://example.com/?q=John Smith\n"), ("s", "")]);
    let r = template(Format::Markdown, body, &vars, None);
    assert_eq!(r.links[0], "https://example.com/?q=John%20Smith");
}

#[test]
fn an_address_that_two_readers_would_take_for_different_hosts_makes_no_link() {
    for url in [
        r"https://bank.example\@evil.example/pay",
        r"https://bank.example\.evil.example/pay",
        r"https://evil.example\bank.example",
        r"HTTP://bank.example\@evil.example",
        "https://bank.example@evil.example/pay",
        "https://user:secret@example.com/",
        "https://bank.example%2F.evil.example/",
        "https://exa\u{202E}mple.com/",
    ] {
        let vars = values(&[("u", url)]);
        let r = template(Format::Markdown, "[Pay]({{u}})", &vars, None);
        assert!(r.links.is_empty(), "{url:?}: {:?}", r.links);
        assert!(hrefs(html(&r)).is_empty(), "{url:?}: {}", html(&r));
        assert_eq!(r.refused_links.len(), 1, "{url:?}");
        assert!(r.refused_links[0].is_ascii(), "{url:?}");
        assert_eq!(r.text, "Pay", "{url:?}");
    }
    // The same written straight into the Markdown, where "\\" is one backslash.
    for body in [
        r"[Pay](https://bank.example\\@evil.example/pay)",
        r"<https://bank.example\@evil.example/pay>",
    ] {
        let r = markdown(body);
        assert!(r.links.is_empty(), "{body}: {:?}", r.links);
        assert!(hrefs(html(&r)).is_empty(), "{body}: {}", html(&r));
        assert_eq!(
            r.refused_links,
            [r"https://bank.example\@evil.example/pay"],
            "{body}"
        );
    }
}

#[test]
fn the_href_the_list_and_the_plain_part_hold_the_same_address() {
    for (given, written) in [
        ("https://example.com", "https://example.com/"),
        ("HTTPS://EXAMPLE.com:443/A", "https://example.com/A"),
        (
            r"https://example.com/a\b?c=d\e",
            "https://example.com/a%5Cb?c=d%5Ce",
        ),
        (
            "https://[::1]:8080/x[1]|{y}",
            "https://[::1]:8080/x[1]|%7By%7D",
        ),
        (
            "https://example.com/?a=[1]&b='2'#{3}",
            "https://example.com/?a=[1]&b=%272%27#{3}",
        ),
        (
            "https://b\u{FC}cher.example/\u{FC}",
            "https://xn--bcher-kva.example/%C3%BC",
        ),
        (
            "https://example.com/x\u{202E}gpj.exe",
            "https://example.com/x%E2%80%AEgpj.exe",
        ),
        (
            "mailto:a@example.com?subject=\"<x>\" y",
            "mailto:a@example.com?subject=%22%3Cx%3E%22%20y",
        ),
        (
            r#"mailto:"a\b"@example.com"#,
            "mailto:%22a%5Cb%22@example.com",
        ),
    ] {
        let vars = values(&[("u", given)]);
        let r = template(Format::Markdown, "[Pay]({{u}})", &vars, None);
        assert_eq!(r.links, [written], "{given:?}");
        assert_eq!(hrefs(html(&r)), r.links, "{given:?}: {}", html(&r));
        assert_eq!(r.text, format!("Pay ({written})"), "{given:?}");
        assert!(r.refused_links.is_empty(), "{given:?}");
    }
    // An address written as itself is not said twice for the "/" after a site.
    let r =
        markdown("See <https://example.com> and [https://example.com/a](https://example.com/b).");
    assert_eq!(hrefs(html(&r)), r.links);
    assert_eq!(
        r.text,
        "See https://example.com and https://example.com/a (https://example.com/b)."
    );
}
