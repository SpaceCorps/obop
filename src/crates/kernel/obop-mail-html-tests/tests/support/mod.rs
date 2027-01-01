//! Helpers of the test files; not every file uses every one.
#![allow(dead_code)]

use std::collections::BTreeMap;

use obop_mail_html::{Content, Format, Layout, Rendered, render};

pub fn markdown(body: &str) -> Rendered {
    let content = Content {
        format: Format::Markdown,
        body,
        values: None,
    };
    render(&content, None).unwrap()
}

pub fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

pub fn template(
    format: Format,
    body: &str,
    vars: &BTreeMap<String, String>,
    layout: Option<&Layout<'_>>,
) -> Rendered {
    let content = Content {
        format,
        body,
        values: Some(vars),
    };
    render(&content, layout).unwrap()
}

pub fn html(r: &Rendered) -> &str {
    r.html.as_deref().unwrap()
}

/// The elements of an HTML text in order, as `p` and `/p`. Text is escaped, so a `<` always
/// starts one.
pub fn tags(html: &str) -> Vec<String> {
    html.split('<')
        .skip(1)
        .map(|t| t.split([' ', '>', '\n']).next().unwrap().to_string())
        .collect()
}

/// The attribute names of every element, each once.
pub fn attributes(html: &str) -> Vec<String> {
    let mut names = Vec::new();
    for piece in html.split('<').skip(1) {
        let element = piece.split('>').next().unwrap();
        let mut rest = element;
        while let Some(at) = rest.find("=\"") {
            let name = rest[..at].rsplit(' ').next().unwrap().to_string();
            if !names.contains(&name) {
                names.push(name);
            }
            let value = &rest[at + 2..];
            rest = &value[value.find('"').map_or(value.len(), |q| q + 1)..];
        }
    }
    names.sort();
    names
}

/// The targets of the links, each once, in order.
pub fn hrefs(html: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for piece in html.split(" href=\"").skip(1) {
        let url = piece.split('"').next().unwrap().replace("&amp;", "&");
        if !out.contains(&url) {
            out.push(url);
        }
    }
    out
}
