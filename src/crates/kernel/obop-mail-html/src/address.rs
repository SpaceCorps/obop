//! The one written form of a link's address. What the HTML points at, what the plain part says
//! and what is listed are the same string, so that what a person checks is what a reader opens.

use std::fmt::Write as _;

use url::Url;

/// Only these addresses become links.
const SCHEMES: [&str; 3] = ["http://", "https://", "mailto:"];

/// The address with no space at either end, and everything that is not visible ASCII
/// percent-encoded: a value can hold a space, a line break or a direction override.
pub(crate) fn tidy(address: &str) -> String {
    let mut out = String::with_capacity(address.len());
    for c in address.trim().chars() {
        if c.is_ascii_graphic() {
            out.push(c);
        } else {
            for b in c.encode_utf8(&mut [0u8; 4]).bytes() {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

/// The address a link is made of, as a URL parser writes it (ASCII, an international host as
/// punycode), or `None` for one that no link is made of. `address` is [`tidy`].
pub(crate) fn canonical(address: &str) -> Option<String> {
    let lower = address.to_ascii_lowercase();
    if !SCHEMES
        .iter()
        .any(|s| lower.len() > s.len() && lower.starts_with(s))
    {
        return None;
    }
    // Encoded before it is read. A browser takes a backslash for a slash and so sees another host
    // than others do; as `%5C` it is a letter to all of them, and one before the path leaves a
    // user name or a host that is refused. The rest would end an attribute.
    let written = address
        .replace('\\', "%5C")
        .replace('"', "%22")
        .replace('<', "%3C")
        .replace('>', "%3E");
    let url = Url::parse(&written).ok()?;
    // `https://bank.example@other.example` goes to `other.example`.
    if url.scheme() != "mailto" && (!url.username().is_empty() || url.password().is_some()) {
        return None;
    }
    Some(url.into())
}
