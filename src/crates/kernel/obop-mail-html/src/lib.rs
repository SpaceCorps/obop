//! The two bodies of one mail: the HTML and the plain text, from a plain or a Markdown source,
//! with or without a layout around them.
//!
//! Nobody hands in HTML. Raw HTML in Markdown shows as text, a remote picture becomes a link,
//! a link goes to `http`, `https` or `mailto` only, and the plain text is written from the same
//! parsed tree as the HTML. A link's address is written one way, as a URL parser reads it, and one
//! with a user name, a password or a backslash before its path makes no link. A template's `{{name}}` values are put into that tree after it was
//! parsed, so a value is text wherever it lands and never makes Markdown or markup of its own.

mod address;
mod markdown;
mod plain;
mod shell;
mod values;

use std::collections::BTreeMap;

pub use shell::{Layout, Logo, footed_html, footed_text};

/// The longest Markdown source, in characters.
pub const MAX_FORMATTED_CHARS: usize = 200_000;
/// The longest HTML or plain text that is written, in characters.
pub const MAX_PART_CHARS: usize = 1_000_000;

/// How a body is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Format {
    /// Text as it is: nothing in it is markup.
    #[default]
    Plain,
    Markdown,
}

/// What one body holds.
#[derive(Debug, Clone, Copy)]
pub struct Content<'a> {
    pub format: Format,
    pub body: &'a str,
    /// The values of the `{{name}}` placeholders of a template; `None` for a text that is not a
    /// template, where braces are braces.
    pub values: Option<&'a BTreeMap<String, String>>,
}

/// One mail body, ready to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rendered {
    /// `None` for a plain body without a layout.
    pub html: Option<String>,
    pub text: String,
    /// Every address the HTML links to, once each, in the order of first appearance, written as
    /// in the `href`.
    pub links: Vec<String>,
    /// Addresses that a link or a picture named and that no link was made of, with everything
    /// that is not visible ASCII percent-encoded.
    pub refused_links: Vec<String>,
}

/// Write the bodies. The error is a sentence for the person who asked.
pub fn render(content: &Content<'_>, layout: Option<&Layout<'_>>) -> Result<Rendered, String> {
    let (out, inner) = match content.format {
        Format::Plain => {
            let text = match content.values {
                Some(vars) => values::fill_plain(content.body, vars)?,
                None => content.body.to_string(),
            };
            let inner = layout.map(|_| shell::text_as_html(&text));
            let out = Rendered {
                text,
                ..Rendered::default()
            };
            (out, inner)
        }
        Format::Markdown => {
            if content.body.chars().count() > MAX_FORMATTED_CHARS {
                return Err(format!(
                    "formatted text is limited to {MAX_FORMATTED_CHARS} characters"
                ));
            }
            let tree = markdown::parse(content.body, content.values)?;
            let out = Rendered {
                html: None,
                text: plain::write(&tree.events),
                links: tree.links,
                refused_links: tree.refused_links,
            };
            let accent = layout.map_or("", |l| l.accent);
            (out, Some(markdown::html(tree.events, accent)?))
        }
    };
    let mut out = out;
    if let Some(inner) = inner {
        out.html = Some(match layout {
            Some(l) => shell::around(l, &inner)?,
            None => shell::bare(&inner),
        });
    }
    if let Some(l) = layout {
        out.text = shell::text_around(l, &out.text);
    }
    let longest = out
        .html
        .iter()
        .chain([&out.text])
        .map(|s| s.chars().count())
        .max();
    if longest.unwrap_or(0) > MAX_PART_CHARS {
        return Err("the message is too long".into());
    }
    Ok(out)
}
