//! Small helpers over `roxmltree`: elements are found by namespace URI and local name, never by
//! prefix, and a term that may appear once is refused when it appears twice (two readers must
//! not be able to pick different values from the same file).

use obop_values::Decimal;
use roxmltree::Node;

use crate::error::ReadError;

/// One namespace of a syntax, for example the CII `ram` namespace.
pub(crate) type Ns = &'static str;

/// The child elements of `node` named `{ns}name`.
pub(crate) fn children<'a, 'i>(
    node: Node<'a, 'i>,
    ns: Ns,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children()
        .filter(move |c| c.is_element() && c.has_tag_name((ns, name)))
}

/// The one child `{ns}name` of `node`, `None` when absent, an error naming `term` when there
/// are several.
pub(crate) fn child<'a, 'i>(
    node: Node<'a, 'i>,
    ns: Ns,
    name: &'static str,
    term: &str,
) -> Result<Option<Node<'a, 'i>>, ReadError> {
    let mut it = children(node, ns, name);
    let first = it.next();
    if it.next().is_some() {
        return Err(ReadError::invalid(term, name, "appears more than once"));
    }
    Ok(first)
}

/// [`child`] of a parent that may itself be absent.
pub(crate) fn child_in<'a, 'i>(
    parent: Option<Node<'a, 'i>>,
    ns: Ns,
    name: &'static str,
    term: &str,
) -> Result<Option<Node<'a, 'i>>, ReadError> {
    match parent {
        Some(p) => child(p, ns, name, term),
        None => Ok(None),
    }
}

/// Follow a path of single children, all in namespace `ns`; `None` when a step is absent.
pub(crate) fn path<'a, 'i>(
    node: Node<'a, 'i>,
    ns: Ns,
    steps: &[&'static str],
    term: &str,
) -> Result<Option<Node<'a, 'i>>, ReadError> {
    let mut at = node;
    for step in steps {
        match child(at, ns, step, term)? {
            Some(next) => at = next,
            None => return Ok(None),
        }
    }
    Ok(Some(at))
}

/// The text of an element with surrounding white space removed; `None` when empty. An element
/// with child elements is not a value and is refused. Comments inside are skipped.
pub(crate) fn text(node: Node<'_, '_>, term: &str) -> Result<Option<String>, ReadError> {
    let mut out = String::new();
    for c in node.children() {
        if c.is_element() {
            return Err(ReadError::invalid(
                term,
                c.tag_name().name(),
                "holds an element where a value is expected",
            ));
        }
        if let Some(t) = c.text().filter(|_| c.is_text()) {
            out.push_str(t);
        }
    }
    let t = out.trim();
    Ok((!t.is_empty()).then(|| t.to_owned()))
}

/// The text of an optional element.
pub(crate) fn opt_text(
    node: Option<Node<'_, '_>>,
    term: &str,
) -> Result<Option<String>, ReadError> {
    match node {
        Some(n) => text(n, term),
        None => Ok(None),
    }
}

/// [`opt_text`] for a term that a rule only asks to be there: an empty element is `Some("")`.
pub(crate) fn opt_text_or_empty(
    node: Option<Node<'_, '_>>,
    term: &str,
) -> Result<Option<String>, ReadError> {
    node.map(|n| text(n, term).map(Option::unwrap_or_default))
        .transpose()
}

/// The text of a required element: absent or empty is [`ReadError::Missing`].
pub(crate) fn req_text(node: Option<Node<'_, '_>>, term: &str) -> Result<String, ReadError> {
    opt_text(node, term)?.ok_or_else(|| ReadError::missing(term))
}

/// An exact decimal in the lexical form of XML Schema `xs:decimal`, which both CII and UBL
/// amounts and quantities are: an optional sign, then digits with an optional point, where
/// either side of the point may be empty but not both (`5`, `5.`, `.5`, `+5.00`, `-0.5`). No
/// thousands separator, decimal comma or exponent. The CEN example `huf_example_cii.xml` writes
/// the quantity `64.`, so the stricter form of [`Decimal::parse`] would refuse a valid invoice.
pub(crate) fn decimal(s: &str, term: &str) -> Result<Decimal, ReadError> {
    let invalid = |reason: String| ReadError::invalid(term, s, reason);
    let (sign, body) = match s.as_bytes().first() {
        Some(b'+') => ("", &s[1..]),
        Some(b'-') => ("-", &s[1..]),
        _ => ("", s),
    };
    if !body.bytes().any(|c| c.is_ascii_digit())
        || !body.starts_with(|c: char| c.is_ascii_digit() || c == '.')
    {
        // Leave the message to the strict parser, which names the first wrong character.
        return Decimal::parse(s).map_err(|e| invalid(e.to_string()));
    }
    // A trailing point is dropped only when it is the only point: `4.0.` is not an xs:decimal
    // and is left for the strict parser to refuse.
    let body = match body.strip_suffix('.') {
        Some(int) if !int.contains('.') => int,
        _ => body,
    };
    let lead = if body.starts_with('.') { "0" } else { "" };
    Decimal::parse(&format!("{sign}{lead}{body}")).map_err(|e| invalid(e.to_string()))
}

/// The decimal of an optional element.
pub(crate) fn opt_decimal(
    node: Option<Node<'_, '_>>,
    term: &str,
) -> Result<Option<Decimal>, ReadError> {
    opt_text(node, term)?.map(|s| decimal(&s, term)).transpose()
}

/// The decimal of a required element.
pub(crate) fn req_decimal(node: Option<Node<'_, '_>>, term: &str) -> Result<Decimal, ReadError> {
    decimal(&req_text(node, term)?, term)
}
