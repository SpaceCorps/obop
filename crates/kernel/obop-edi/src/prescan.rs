//! A linear pass over the text before it is parsed, for limits the parser does not keep.
//!
//! roxmltree compares each attribute of an element with the ones before it, so one element
//! with very many attributes takes quadratic time (a 1 MB element took tens of seconds), and
//! [`NODES_LIMIT`](crate::NODES_LIMIT) does not count attributes. Each nested element that
//! declares a namespace prefix also adds to the prefixes every deeper element is resolved
//! against, so deep nesting grows faster than quadratically (4,000 levels of one `xmlns:pN`
//! each took 47 s, 8,000 levels 7.5 minutes). And every element that declares a namespace gets
//! a copy of all the namespaces in scope, so shallow nesting with many declarations followed by
//! many small declaring elements cost about 800 times the input in memory (a 1.7 MB file took
//! 1 GB). [`check`] counts all three first.

use crate::ReadError;

/// The most attributes (namespace declarations included) one element may have. The real
/// samples have at most 6; it bounds the parser's time on hostile input.
pub const ATTRIBUTES_LIMIT: usize = 64;

/// The most namespace declarations (`xmlns` and `xmlns:p`) in scope at one element: its own
/// and those of every open ancestor. The real samples have at most 9; it bounds the copy of the
/// namespaces in scope that the parser keeps for each element that declares one.
pub const NAMESPACES_LIMIT: usize = 64;

/// The deepest elements may be nested (the root is depth 1). The real samples are at most 7
/// deep; it bounds the parser's time on hostile input.
pub const DEPTH_LIMIT: usize = 100;

/// Refuse a start tag with more than [`ATTRIBUTES_LIMIT`] attributes or more than
/// [`NAMESPACES_LIMIT`] namespace declarations in scope, or elements nested more than
/// [`DEPTH_LIMIT`] deep, in one pass over `text`.
///
/// An attribute is counted by its `=` outside a quoted value (`"..."` or `'...'`). Every start
/// tag is one deeper than the tags still open; it stays open unless it ends in `/>`, until its
/// end tag. A namespace declaration is an attribute named `xmlns` or `xmlns:...`; it is in scope
/// from its start tag to the matching end tag.
/// Comments, CDATA sections, processing instructions and `<!DOCTYPE ...>` are skipped whole.
/// Anything malformed or cut off returns `Ok`: the parser reports it.
pub(crate) fn check(text: &str) -> Result<(), ReadError> {
    let b = text.as_bytes();
    let (mut i, mut depth) = (0, 0usize);
    // The namespace declarations of each open element, and their sum.
    let (mut declared, mut in_scope) = (Vec::new(), 0usize);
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
            in_scope -= declared.pop().unwrap_or(0);
            after(rest, 2, b">")
        } else {
            let tag = after_start_tag(rest)?;
            if tag.is_some() && depth == DEPTH_LIMIT {
                return Err(ReadError::NotXml(format!(
                    "elements are nested more than {DEPTH_LIMIT} deep"
                )));
            }
            if let Some(tag) = tag {
                if in_scope + tag.namespaces > NAMESPACES_LIMIT {
                    return Err(ReadError::NotXml(format!(
                        "more than {NAMESPACES_LIMIT} namespace declarations are in scope"
                    )));
                }
                if !tag.self_closing {
                    depth += 1;
                    declared.push(tag.namespaces);
                    in_scope += tag.namespaces;
                }
            }
            tag.map(|t| t.len)
        };
        match skip {
            Some(len) => i += len,
            None => return Ok(()),
        }
    }
    Ok(())
}

/// A start tag, as [`after_start_tag`] measures it.
#[derive(Clone, Copy)]
struct StartTag {
    /// Its length in bytes, `<` to `>`.
    len: usize,
    /// Whether it ends in `/>`.
    self_closing: bool,
    /// How many of its attributes are namespace declarations.
    namespaces: usize,
}

/// The start tag at the start of `tag`, counting its attributes; `None` when it is cut off.
fn after_start_tag(tag: &[u8]) -> Result<Option<StartTag>, ReadError> {
    let (mut count, mut namespaces) = (0, 0);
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
                if is_namespace_declaration(attribute_name(&tag[..at])) {
                    namespaces += 1;
                }
            }
            (None, b'>') => {
                return Ok(Some(StartTag {
                    len: at + 1,
                    self_closing: tag[at - 1] == b'/',
                    namespaces,
                }));
            }
            (None, _) => {}
        }
    }
    Ok(None)
}

/// The attribute name that ends just before an `=` at the end of `before` (white space may stand
/// between them, as `Eq` allows).
fn attribute_name(before: &[u8]) -> &[u8] {
    let end = before
        .iter()
        .rposition(|c| !c.is_ascii_whitespace())
        .map_or(0, |at| at + 1);
    let start = before[..end]
        .iter()
        .rposition(|c| c.is_ascii_whitespace())
        .map_or(0, |at| at + 1);
    &before[start..end]
}

/// `xmlns` or `xmlns:prefix`.
fn is_namespace_declaration(name: &[u8]) -> bool {
    name == b"xmlns" || name.starts_with(b"xmlns:")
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
