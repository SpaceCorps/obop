//! Markdown to a checked tree of events, and the HTML of that tree.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use pulldown_cmark::{CodeBlockKind, CowStr, Event, LinkType, Options, Parser, Tag, TagEnd};
use pulldown_cmark::{TextMergeStream, html as pulldown_html};

use crate::values::{Marks, mark};

/// Deeper nesting than any letter needs; the HTML steps after this recurse.
const MAX_DEPTH: usize = 32;
/// Room for the marks of one event when the size of the tree is added up.
const EVENT_COST: usize = 8;

/// A parsed body: the events the HTML and the plain text are both written from.
pub(crate) struct Tree {
    pub events: Vec<Event<'static>>,
    pub links: Vec<String>,
    pub refused_links: Vec<String>,
}

/// A link or a picture that is open while its content is read.
enum Open {
    Kept { url: String, has_text: bool },
    Dropped,
}

/// The address as it goes into the message: no space at either end, and a space or a control
/// character inside it (a value can hold them) percent-encoded.
fn tidy(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for c in url.trim().chars() {
        if c.is_whitespace() || c.is_control() {
            for b in c.encode_utf8(&mut [0u8; 4]).bytes() {
                let _ = write!(out, "%{b:02X}");
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Only these addresses become links.
fn allowed(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|s| lower.len() > s.len() && lower.starts_with(s))
}

fn remember(list: &mut Vec<String>, url: &str) {
    if !url.is_empty() && !list.iter().any(|u| u == url) {
        list.push(url.to_string());
    }
}

struct Builder {
    marks: Marks,
    tree: Tree,
    open: Vec<Open>,
    size: usize,
}

impl Builder {
    fn fill(&self, s: &str) -> CowStr<'static> {
        CowStr::from(self.marks.fill(s).into_owned())
    }

    fn push(&mut self, event: Event<'static>) -> Result<(), String> {
        let text = match &event {
            Event::Text(t) | Event::Code(t) => t.len(),
            Event::Start(Tag::Link {
                dest_url, title, ..
            }) => dest_url.len() + title.len(),
            _ => 0,
        };
        self.size += EVENT_COST + text;
        if self.size > crate::MAX_PART_CHARS {
            return Err("the message is too long".into());
        }
        if text > 0 && matches!(event, Event::Text(_) | Event::Code(_)) {
            for open in &mut self.open {
                if let Open::Kept { has_text, .. } = open {
                    *has_text = true;
                }
            }
        }
        self.tree.events.push(event);
        Ok(())
    }

    /// A link, or a picture, which is shown as a link to it.
    fn link(&mut self, kind: LinkType, dest: &str, title: &str) -> Result<(), String> {
        let mut url = tidy(&self.marks.fill(dest));
        if kind == LinkType::Email {
            url = format!("mailto:{url}");
        }
        // A link inside a link does not exist in HTML: the outer one stays.
        let nested = self.open.iter().any(|o| matches!(o, Open::Kept { .. }));
        if nested || !allowed(&url) {
            if !nested {
                remember(&mut self.tree.refused_links, &url);
            }
            self.open.push(Open::Dropped);
            return Ok(());
        }
        remember(&mut self.tree.links, &url);
        let title = self.fill(title);
        self.push(Event::Start(Tag::Link {
            link_type: LinkType::Inline,
            dest_url: CowStr::from(url.clone()),
            title,
            id: CowStr::from(""),
        }))?;
        self.open.push(Open::Kept {
            url,
            has_text: false,
        });
        Ok(())
    }

    fn close_link(&mut self) -> Result<(), String> {
        if let Some(Open::Kept { url, has_text }) = self.open.pop() {
            // A picture without a description still shows where it leads.
            if !has_text {
                self.push(Event::Text(CowStr::from(url)))?;
            }
            self.push(Event::End(TagEnd::Link))?;
        }
        Ok(())
    }

    fn take(&mut self, event: Event<'_>) -> Result<(), String> {
        match event {
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                ..
            }) => self.link(link_type, &dest_url, &title),
            Event::Start(Tag::Image {
                dest_url, title, ..
            }) => self.link(LinkType::Inline, &dest_url, &title),
            Event::End(TagEnd::Link | TagEnd::Image) => self.close_link(),
            // Raw HTML is text the reader sees.
            Event::Start(Tag::HtmlBlock) => self.push(Event::Start(Tag::Paragraph)),
            Event::End(TagEnd::HtmlBlock) => {
                if matches!(self.tree.events.last(), Some(Event::SoftBreak)) {
                    self.tree.events.pop();
                }
                self.push(Event::End(TagEnd::Paragraph))
            }
            Event::Html(s) => {
                let line = self.fill(s.strip_suffix('\n').unwrap_or(&s));
                self.push(Event::Text(line))?;
                self.push(Event::SoftBreak)
            }
            Event::InlineHtml(s) | Event::Text(s) => {
                let s = self.fill(&s);
                self.push(Event::Text(s))
            }
            Event::Code(s) => {
                let s = self.fill(&s);
                self.push(Event::Code(s))
            }
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                let info = self.fill(&info);
                self.push(Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))))
            }
            other => self.push(other.into_static()),
        }
    }
}

/// Parse `source`; with `values` it is a template.
pub(crate) fn parse(
    source: &str,
    values: Option<&BTreeMap<String, String>>,
) -> Result<Tree, String> {
    let (marked, marks) = match values {
        Some(vars) => mark(source, vars)?,
        None => (source.to_string(), Marks::default()),
    };
    let mut b = Builder {
        marks,
        tree: Tree {
            events: Vec::new(),
            links: Vec::new(),
            refused_links: Vec::new(),
        },
        open: Vec::new(),
        size: 0,
    };
    let mut depth = 0usize;
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    for event in TextMergeStream::new(Parser::new_ext(&marked, options)) {
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth > MAX_DEPTH {
            return Err("the text is nested too deeply".into());
        }
        b.take(event)?;
    }
    Ok(b.tree)
}

/// The HTML of a tree. The sanitiser is the second guard: whatever it was handed, only these
/// elements and addresses come out.
pub(crate) fn html(events: Vec<Event<'static>>, accent: &str) -> Result<String, String> {
    let mut raw = String::new();
    pulldown_html::push_html(&mut raw, events.into_iter());
    let link = format!("color:{}", crate::shell::accent(accent)?);
    let mut cleaner = ammonia::Builder::empty();
    cleaner
        .add_tags([
            "p",
            "br",
            "strong",
            "em",
            "del",
            "code",
            "pre",
            "blockquote",
            "ul",
            "ol",
            "li",
            "h1",
            "h2",
            "h3",
            "h4",
            "h5",
            "h6",
            "a",
            "hr",
            "table",
            "thead",
            "tbody",
            "tr",
            "th",
            "td",
        ])
        .add_tag_attributes("a", ["href", "title"])
        .add_tag_attributes("ol", ["start"])
        .url_schemes(["http", "https", "mailto"].into())
        .url_relative(ammonia::UrlRelative::Deny)
        .link_rel(Some("noopener noreferrer"))
        .set_tag_attribute_value("a", "style", link.as_str())
        .set_tag_attribute_value(
            "pre",
            "style",
            "white-space:pre-wrap;background:#f6f6f6;padding:12px",
        )
        .set_tag_attribute_value(
            "blockquote",
            "style",
            "margin:0 0 12px;padding-left:12px;border-left:3px solid #dddddd;color:#555555",
        )
        .set_tag_attribute_value("table", "style", "border-collapse:collapse")
        .set_tag_attribute_value("th", "style", "border:1px solid #dddddd;padding:6px 10px")
        .set_tag_attribute_value("td", "style", "border:1px solid #dddddd;padding:6px 10px");
    Ok(cleaner.clean(&raw).to_string())
}
