//! Plain bodies inside a layout, the plain part of a Markdown body, the footers and the limits.

mod support;

use obop_mail_html::{
    Content, Format, Layout, Logo, MAX_FORMATTED_CHARS, footed_html, footed_text, render,
};
use support::{hrefs, html, markdown, tags, template, values};

fn layout() -> Layout<'static> {
    Layout {
        header: "Example <Ltd>",
        logo: Some(Logo {
            src: "cid:logo",
            width: 120,
        }),
        accent: "#0a7f5a",
        footer: "Street 1\nTown",
    }
}

fn none_of(page: &str, elements: &[&str]) {
    let tags = tags(page);
    for e in elements {
        assert!(!tags.iter().any(|t| t == e), "<{e}> in {page}");
    }
}

#[test]
fn a_plain_body_without_a_layout_is_unchanged() {
    let body = "Hi **there** <b>x</b>\r\nline {{two}}\n";
    let content = Content {
        format: Format::Plain,
        body,
        values: None,
    };
    let r = render(&content, None).unwrap();
    assert_eq!(r.html, None);
    assert_eq!(r.text, body);
    assert!(r.links.is_empty());
}

#[test]
fn a_direct_plain_body_in_a_layout_is_escaped_with_its_lines() {
    let content = Content {
        format: Format::Plain,
        body: "Hi **there** <b>x</b>\nline two\r\nline {{three}}",
        values: None,
    };
    let r = render(&content, Some(&layout())).unwrap();
    let page = html(&r);
    assert!(
        page.contains("Hi **there** &lt;b&gt;x&lt;/b&gt;<br>\nline two<br>\nline {{three}}"),
        "{page}"
    );
    none_of(page, &["b", "strong"]);
    assert_eq!(
        r.text,
        "Example <Ltd>\n\nHi **there** <b>x</b>\nline two\r\nline {{three}}\n\nStreet 1\nTown"
    );
}

#[test]
fn a_plain_template_in_a_layout_is_never_read_as_markdown() {
    let vars = values(&[("name", "Ann")]);
    let body = "Dear {{name}},\n**not bold** [not a link](https://example.com)";
    let r = template(Format::Plain, body, &vars, Some(&layout()));
    let page = html(&r);
    assert!(
        page.contains("Dear Ann,<br>\n**not bold** [not a link](https://example.com)"),
        "{page}"
    );
    none_of(page, &["strong", "a"]);
    assert!(r.links.is_empty());
}

#[test]
fn values_of_a_plain_template_are_escaped_in_a_layout() {
    let vars = values(&[("name", "<img src=x> **x**\nsecond")]);
    let r = template(Format::Plain, "Dear {{name}}", &vars, Some(&layout()));
    let page = html(&r);
    assert!(
        page.contains("Dear &lt;img src=x&gt; **x**<br>\nsecond"),
        "{page}"
    );
    // The only picture is the logo.
    assert_eq!(page.matches("<img ").count(), 1, "{page}");
    assert!(page.contains("<img src=\"cid:logo\" width=\"120\" alt=\"Example &lt;Ltd&gt;\""));
}

#[test]
fn a_layout_escapes_its_texts_and_checks_colour_and_logo() {
    let content = Content {
        format: Format::Markdown,
        body: "Hello",
        values: None,
    };
    let r = render(&content, Some(&layout())).unwrap();
    let page = html(&r);
    assert!(page.contains("Example &lt;Ltd&gt;</div>"), "{page}");
    assert!(page.contains("Street 1<br>\nTown</td>"), "{page}");
    assert!(page.contains("border-top:4px solid #0a7f5a"), "{page}");
    assert_eq!(r.text, "Example <Ltd>\n\nHello\n\nStreet 1\nTown");

    for accent in ["red", "#12", "#12345g", "#123456;x:y"] {
        let l = Layout { accent, ..layout() };
        assert!(render(&content, Some(&l)).is_err(), "{accent}");
    }
    for src in [
        "https://example.com/l.png",
        "data:image/svg+xml;base64,AA",
        "cid:a\" onload=\"x",
    ] {
        let l = Layout {
            logo: Some(Logo { src, width: 100 }),
            ..layout()
        };
        assert!(render(&content, Some(&l)).is_err(), "{src}");
    }
    for (asked, given) in [(1, "width=\"40\""), (5000, "width=\"400\"")] {
        let logo = Some(Logo {
            src: "data:image/png;base64,AAAA",
            width: asked,
        });
        let l = Layout { logo, ..layout() };
        let r = render(&content, Some(&l)).unwrap();
        assert!(html(&r).contains(given), "{}", html(&r));
    }
}

#[test]
fn every_link_is_listed_and_the_plain_part_says_where_it_goes() {
    let body = "# News\n\nRead [the report](https://example.com/report) today.\n\n\
- [first](https://example.com/1)\n- second, <https://example.com/2>\n\n\
> ask <help@example.com>\n> or [again](https://example.com/report)\n\n\
| what | where |\n|---|---|\n| map | [here][m] |\n\n\
1. one\n2. two\n\n---\n\n```\nkept   as is\n```\n\n[m]: https://example.com/map";
    let r = markdown(body);
    let wanted = [
        "https://example.com/report",
        "https://example.com/1",
        "https://example.com/2",
        "mailto:help@example.com",
        "https://example.com/map",
    ];
    assert_eq!(r.links, wanted);
    assert_eq!(hrefs(html(&r)), wanted);
    assert_eq!(
        r.text,
        "News\n\nRead the report (https://example.com/report) today.\n\n\
- first (https://example.com/1)\n- second, https://example.com/2\n\n\
> ask help@example.com\n> or again (https://example.com/report)\n\n\
what | where\nmap | here (https://example.com/map)\n\n\
1. one\n2. two\n\n----\n\nkept   as is"
    );
}

#[test]
fn quotes_and_nested_lists_keep_their_marks() {
    let r = markdown("> one\n>\n> two\n\n- a\n  - b\n- c");
    assert_eq!(r.text, "> one\n>\n> two\n\n- a\n  - b\n- c");
}

#[test]
fn the_server_footer_goes_under_both_parts() {
    assert_eq!(footed_text("Body", " Footer \n"), "Body\n\n-- \nFooter");
    assert_eq!(footed_text("Body", "  "), "Body");

    let content = Content {
        format: Format::Markdown,
        body: "Body [x](https://example.com/<!--server-footer-->)",
        values: None,
    };
    let footer = "<b>Sent by</b> <!--server-footer-->";
    let bare = render(&content, None).unwrap();
    let wrapped = render(&content, Some(&layout())).unwrap();
    for r in [bare, wrapped] {
        let page = footed_html(html(&r), footer);
        let at = page.find("-- <br>\n&lt;b&gt;Sent by").expect("footer");
        assert!(at > page.find(">x</a>").unwrap(), "{page}");
        assert!(!page.contains("<!--"), "{page}");
        assert!(!footed_html(html(&r), "").contains("<!--"));
    }
}

#[test]
fn sizes_and_depth_are_bounded() {
    let refused = |body: &str| {
        let content = Content {
            format: Format::Markdown,
            body,
            values: None,
        };
        render(&content, None).unwrap_err()
    };
    assert_eq!(
        refused(&"a".repeat(MAX_FORMATTED_CHARS + 1)),
        "formatted text is limited to 200000 characters"
    );
    assert_eq!(
        refused(&">".repeat(100_000)),
        "the text is nested too deeply"
    );
    // A wide table of short rows writes far more cells than it has characters.
    let wide = format!(
        "{}|\n{}|\n{}",
        "|a".repeat(5_000),
        "|-".repeat(5_000),
        "|b|\n".repeat(20_000)
    );
    assert_eq!(refused(&wide), "the message is too long");
    // Values repeated past the size of a message.
    let big = "x".repeat(10_000);
    let vars = values(&[("v", &big)]);
    for format in [Format::Plain, Format::Markdown] {
        let body = "{{v}} ".repeat(1_000);
        let content = Content {
            format,
            body: &body,
            values: Some(&vars),
        };
        assert_eq!(
            render(&content, None).unwrap_err(),
            "the message is too long"
        );
    }
}
