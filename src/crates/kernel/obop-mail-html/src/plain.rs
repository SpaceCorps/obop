//! The plain text of a parsed body: a link is `text (address)`, a quote keeps its `>`.

use pulldown_cmark::{Event, Tag, TagEnd};

/// What each line of an open list item or quote starts with.
struct Prefix {
    first: Option<String>,
    rest: String,
}

#[derive(Default)]
struct Writer {
    out: String,
    prefixes: Vec<Prefix>,
    /// Line breaks owed before the next text.
    breaks: usize,
    /// A list item or quote was opened and holds nothing yet.
    fresh: bool,
}

impl Writer {
    fn gap(&mut self, breaks: usize) {
        if !self.fresh && !self.out.is_empty() {
            self.breaks = self.breaks.max(breaks);
        }
    }

    fn start_line(&mut self) {
        for p in &mut self.prefixes {
            match p.first.take() {
                Some(first) => self.out.push_str(&first),
                None => self.out.push_str(&p.rest),
            }
        }
    }

    fn write(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        for i in 0..self.breaks {
            self.out.push('\n');
            // An empty line inside a quote is still quoted.
            if i + 1 < self.breaks {
                for p in &self.prefixes {
                    if p.first.is_none() {
                        self.out.push_str(p.rest.trim_end());
                    }
                }
            }
        }
        self.breaks = 0;
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.out.push('\n');
            }
            if self.out.is_empty() || self.out.ends_with('\n') {
                self.start_line();
            }
            self.out.push_str(line);
        }
        self.fresh = false;
    }

    fn open(&mut self, first: String, rest: String) {
        self.prefixes.push(Prefix {
            first: Some(first),
            rest,
        });
        self.fresh = true;
    }

    fn close(&mut self) {
        self.prefixes.pop();
        self.fresh = false;
    }
}

/// Whether the text of a link already says where it goes: the address itself, the mail address
/// of a `mailto:`, or a site without the `/` that a URL parser writes after it.
fn says(text: &str, url: &str) -> bool {
    text == url
        || url.strip_prefix("mailto:") == Some(text)
        || (url.strip_suffix('/') == Some(text) && url.matches('/').count() == 3)
}

pub(crate) fn write(events: &[Event<'_>]) -> String {
    let mut w = Writer::default();
    // The next number of each open list; `None` for bullets.
    let mut lists: Vec<Option<u64>> = Vec::new();
    // The open links: the address and the text read so far.
    let mut links: Vec<(&str, String)> = Vec::new();
    let mut cell = 0usize;
    for event in events {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph | Tag::Heading { .. } | Tag::CodeBlock(_) | Tag::Table(_) => {
                    w.gap(2)
                }
                Tag::BlockQuote(_) => {
                    w.gap(2);
                    w.open("> ".into(), "> ".into());
                }
                Tag::List(start) => {
                    w.gap(if lists.is_empty() { 2 } else { 1 });
                    lists.push(*start);
                }
                Tag::Item => {
                    w.fresh = false;
                    w.gap(1);
                    let marker = match lists.last_mut() {
                        Some(Some(n)) => {
                            let m = format!("{n}. ");
                            *n += 1;
                            m
                        }
                        _ => "- ".into(),
                    };
                    let indent = " ".repeat(marker.len());
                    w.open(marker, indent);
                }
                Tag::TableHead | Tag::TableRow => {
                    w.gap(1);
                    cell = 0;
                }
                Tag::TableCell => {
                    if cell > 0 {
                        w.write(" | ");
                    }
                    cell += 1;
                }
                Tag::Link { dest_url, .. } => links.push((dest_url, String::new())),
                _ => {}
            },
            Event::End(end) => match end {
                TagEnd::BlockQuote(_) | TagEnd::Item => w.close(),
                TagEnd::List(_) => {
                    lists.pop();
                }
                TagEnd::CodeBlock => {
                    while w.out.ends_with('\n') {
                        w.out.pop();
                    }
                }
                TagEnd::Link => {
                    if let Some((url, text)) = links.pop()
                        && !says(&text, url)
                    {
                        w.write(&format!(" ({url})"));
                    }
                }
                _ => {}
            },
            Event::Text(t) | Event::Code(t) => {
                if let Some((_, text)) = links.last_mut() {
                    text.push_str(t);
                }
                w.write(t);
            }
            Event::SoftBreak | Event::HardBreak => w.write("\n"),
            Event::Rule => {
                w.gap(2);
                w.write("----");
            }
            _ => {}
        }
    }
    while w.out.ends_with('\n') {
        w.out.pop();
    }
    w.out
}
