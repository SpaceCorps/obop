//! A linear pass over the text before it is parsed, for limits the parser does not keep.
//!
//! roxmltree compares each attribute of an element with the ones before it, so one element
//! with very many attributes takes quadratic time (a 1 MB element took tens of seconds), and
//! [`NODES_LIMIT`](crate::NODES_LIMIT) does not count attributes. [`check`] counts them first.

use crate::ReadError;

/// The most attributes (namespace declarations included) one element may have. The real
/// samples have at most 6; it bounds the parser's time on hostile input.
pub const ATTRIBUTES_LIMIT: usize = 64;

/// Refuse a start tag with more than [`ATTRIBUTES_LIMIT`] attributes, in one pass over `text`.
///
/// An attribute is counted by its `=` outside a quoted value (`"..."` or `'...'`). Comments,
/// CDATA sections, processing instructions, end tags and `<!DOCTYPE ...>` are skipped whole.
/// Anything malformed or cut off returns `Ok`: the parser reports it.
pub(crate) fn check(text: &str) -> Result<(), ReadError> {
    let b = text.as_bytes();
    let mut i = 0;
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
            after(rest, 2, b">")
        } else {
            after_start_tag(rest)?
        };
        match skip {
            Some(len) => i += len,
            None => return Ok(()),
        }
    }
    Ok(())
}

/// The length of a start tag, counting its attributes; `None` when it is cut off.
fn after_start_tag(tag: &[u8]) -> Result<Option<usize>, ReadError> {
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
            (None, b'>') => return Ok(Some(at + 1)),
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
