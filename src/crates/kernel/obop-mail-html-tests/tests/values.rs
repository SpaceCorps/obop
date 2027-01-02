//! A template value is text wherever it lands: it makes no markup and no Markdown structure.

mod support;

use obop_mail_html::{Content, Format, render};
use support::{attributes, hrefs, html, markdown, tags, template, values};

/// A placeholder in every kind of place.
const TEMPLATE: &str = "# Hello {{v}}\n\n\
Dear **{{v}}**, see `{{v}}` and [the page](https://example.com/?q={{v}} \"{{v}}\").\n\n\
```\n{{v}}\n```\n\n\
- item {{v}}\n- {{v}}\n\n\
> {{v}}\n\n\
| a | {{v}} |\n|---|---|\n| {{v}} | b |\n\n\
{{v}}\n\n\
[ref {{v}}][r]\n\n\
[r]: https://example.com/{{v}}\n";

const HOSTILE: [&str; 12] = [
    "<script>alert(1)</script>",
    "**bold** _it_ ~~gone~~",
    "](https://other.example.net) [x](https://other.example.net",
    "\n# Heading\n\n- list\n\n> quote\n\n```\ncode",
    "`code` ``",
    "\"><img src=x onerror=alert(1)>",
    "| c | d |\n|---|---|",
    "{{v}} {{w}}",
    "\u{E000}0\u{E001}",
    "<https://other.example.net> https://other.example.net",
    "x\" onmouseover=\"alert(1)",
    "<!--server-footer--> &#x3c;b&#x3e; \\",
];

#[test]
fn a_value_creates_no_element_attribute_or_link() {
    let plain = values(&[("v", "plain")]);
    let quiet = template(Format::Markdown, TEMPLATE, &plain, None);
    for value in HOSTILE {
        let vars = values(&[("v", value)]);
        let r = template(Format::Markdown, TEMPLATE, &vars, None);
        let page = html(&r);
        assert_eq!(tags(page), tags(html(&quiet)), "{value:?}: {page}");
        assert_eq!(
            attributes(page),
            attributes(html(&quiet)),
            "{value:?}: {page}"
        );
        assert_eq!(r.links.len(), quiet.links.len(), "{value:?}: {:?}", r.links);
        for url in hrefs(page) {
            assert!(url.starts_with("https://example.com/"), "{value:?}: {url}");
        }
        assert!(!r.text.contains(['\u{E000}', '\u{E001}']), "{value:?}");
    }
}

#[test]
fn a_value_is_written_as_it_is() {
    let vars = values(&[("name", "*Ann* <ann@example.com>")]);
    let r = template(
        Format::Markdown,
        "Hello {{ name }}, `{{name}}`",
        &vars,
        None,
    );
    assert!(
        html(&r).contains("Hello *Ann* &lt;ann@example.com&gt;, <code>*Ann* &lt;ann@"),
        "{}",
        html(&r)
    );
    assert_eq!(
        r.text,
        "Hello *Ann* <ann@example.com>, *Ann* <ann@example.com>"
    );
}

#[test]
fn a_text_that_is_not_a_template_keeps_its_braces_and_private_characters() {
    let r = markdown("Use {{name}} and \u{E000}.");
    assert_eq!(r.text, "Use {{name}} and \u{E000}.");
}

#[test]
fn a_missing_value_or_open_braces_are_refused_as_for_a_plain_template() {
    let none = values(&[]);
    for format in [Format::Plain, Format::Markdown] {
        let ask = |body: &str| {
            let content = Content {
                format,
                body,
                values: Some(&none),
            };
            render(&content, None).unwrap_err()
        };
        assert_eq!(ask("Hi {{name}}"), "the template needs a value for name");
        assert_eq!(ask("Hi {{name"), "the template has {{ without }}");
    }
}

#[test]
fn a_value_that_is_not_written_out_counts_towards_the_size_too() {
    let big = "x".repeat(400_000);
    let vars = values(&[("v", &big)]);
    // The info of a code fence and an address that no link is made of, three times over.
    for body in [
        "~~~{{v}}\n~~~\n".repeat(3),
        "[a]({{v}}) ".repeat(3),
        format!("{}\n\n[r]: {{{{v}}}}\n", "[a][r] ".repeat(3)),
        "[a](https://example.com/{{v}}/../../x) ".repeat(3),
    ] {
        let content = Content {
            format: Format::Markdown,
            body: &body,
            values: Some(&vars),
        };
        assert_eq!(
            render(&content, None).unwrap_err(),
            "the message is too long",
            "{}",
            &body[..20]
        );
    }
    // Once is within the size.
    for body in ["~~~{{v}}\n~~~\n", "[a]({{v}})"] {
        template(Format::Markdown, body, &vars, None);
    }
}
