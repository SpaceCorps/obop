//! A linear pass over the text before it is parsed, for limits the parser does not keep.
//!
//! roxmltree compares each attribute of an element with the ones before it, so one element
//! with very many attributes takes quadratic time (a 1 MB element took tens of seconds), and
//! [`NODES_LIMIT`](crate::NODES_LIMIT) does not count attributes. Each nested element that
//! declares a namespace prefix also adds to the prefixes every deeper element is resolved
//! against, so deep nesting grows faster than quadratically (4,000 levels of one `xmlns:pN`
//! each took 47 s, 8,000 levels 7.5 minutes). [`check`] counts both first.

use crate::ReadError;

/// The most attributes (namespace declarations included) one element may have. The real
/// samples have at most 6; it bounds the parser's time on hostile input.
pub const ATTRIBUTES_LIMIT: usize = 64;

/// The deepest elements may be nested (the root is depth 1). The real samples are at most 7
/// deep; it bounds the parser's time on hostile input.
pub const DEPTH_LIMIT: usize = 100;

/// Refuse a start tag with more than [`ATTRIBUTES_LIMIT`] attributes, or elements nested more
/// than [`DEPTH_LIMIT`] deep, in one pass over `text`.
///
/// An attribute is counted by its `=` outside a quoted value (`"..."` or `'...'`). Every start
/// tag is one deeper than the tags still open; it stays open unless it ends in `/>`, until its
/// end tag.
/// Comments, CDATA sections, processing instructions and `<!DOCTYPE ...>` are skipped whole.
/// Anything malformed or cut off returns `Ok`: the parser reports it.
pub(crate) fn check(text: &str) -> Result<(), ReadError> {
    let b = text.as_bytes();
    let (mut i, mut depth) = (0, 0usize);
    while let Some(at) = find(&b[i..], b"<") {
        i += at;
        let rest = &b[i..];
        let skip = if rest.starts_with(b"<!--") {
            after(rest, 4, b"-->")
        } else if rest.starts_with(b"<![CDATA[") {
            after(rest, 9, b"]]>")
        } else if rest.starts_with(b"<?") {
            after(rest, 2, b"?>")
        } else if rest.starts_with(b"<!") {
            after_declaration(rest)
        } else if rest.starts_with(b"</") {
            depth = depth.saturating_sub(1);
            after(rest, 2, b">")
        } else {
            let tag = after_start_tag(rest)?;
            if tag.is_some() && depth == DEPTH_LIMIT {
                return Err(ReadError::NotXml(format!(
                    "elements are nested more than {DEPTH_LIMIT} deep"
                )));
            }
            if let Some((_, false)) = tag {
                depth += 1;
            }
            tag.map(|(len, _)| len)
        };
        match skip {
            Some(len) => i += len,
            None => return Ok(()),
        }
    }
    Ok(())
}

/// The length of a start tag and whether it ends in `/>`, counting its attributes; `None` when
/// it is cut off.
fn after_start_tag(tag: &[u8]) -> Result<Option<(usize, bool)>, ReadError> {
    let mut count = 0;
    let mut quote = None;
    for (at, &c) in tag.iter().enumerate().skip(1) {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(c),
            (None, b'=') => {
                count += 1;
                if count > ATTRIBUTES_LIMIT {
                    return Err(ReadError::NotXml(format!(
                        "an element has more than {ATTRIBUTES_LIMIT} attributes"
                    )));
                }
            }
            (None, b'>') => return Ok(Some((at + 1, tag[at - 1] == b'/'))),
            (None, _) => {}
        }
    }
    Ok(None)
}

/// The length of `<!DOCTYPE ...>`, which may hold quoted text and a `[...]` internal subset
/// with `>` inside; `None` when it is cut off.
fn after_declaration(decl: &[u8]) -> Option<usize> {
    let (mut depth, mut quote) = (0usize, None);
    for (at, &c) in decl.iter().enumerate().skip(2) {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(c),
            (None, b'[') => depth += 1,
            (None, b']') => depth = depth.saturating_sub(1),
            (None, b'>') if depth == 0 => return Some(at + 1),
            (None, _) => {}
        }
    }
    None
}

/// The length up to and including the first `end` at or after `from`.
fn after(s: &[u8], from: usize, end: &[u8]) -> Option<usize> {
    find(&s[from..], end).map(|at| from + at + end.len())
}

/// Where `needle` (a few bytes) first occurs in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}
