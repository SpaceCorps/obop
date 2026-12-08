//! `OBOP_EXTRA_PUBLIC_URLS` (D107): the further public addresses of one instance, read and checked at
//! the start of `obop serve`. The rule that uses them is `McpState::base_url`, in `mcp.rs`.
//!
//! The text of the refusals names the operator's setting, so this file is not one of the files whose
//! literals the brand scan reads (`brand_scan_tests.rs`): an operator's words, never shown to a person
//! who connects.

use crate::mcp::split_origin;

/// The most addresses `OBOP_EXTRA_PUBLIC_URLS` may declare.
const MAX_EXTRA_PUBLIC_URLS: usize = 16;

/// `OBOP_EXTRA_PUBLIC_URLS`, validated against `OBOP_PUBLIC_URL` (D107). Unset or empty is an
/// empty list.
pub fn from_env() -> Result<Vec<String>, String> {
    parse(
        &std::env::var("OBOP_EXTRA_PUBLIC_URLS").unwrap_or_default(),
        std::env::var("OBOP_PUBLIC_URL").ok().as_deref(),
    )
}

/// A comma separated list of addresses, each `http(s)://host[:port]` with nothing after the
/// host: no path, query, fragment or user name, only the characters a `Host` may carry. They are
/// written in lower case without a closing slash. A list needs the main address (`main`, the
/// value of `OBOP_PUBLIC_URL`), because that is what a request of any other host gets; an entry
/// equal to the main address is dropped; an entry that spells the default port (`:443` on https, `:80`
/// on http) is refused, because a browser leaves it out of `Host`; at most 16 entries. One bad entry refuses the whole list,
/// so a typo is seen at start and not as a sign-in that goes to the wrong place.
pub fn parse(list: &str, main: Option<&str>) -> Result<Vec<String>, String> {
    let main = main
        .map(|m| m.trim().trim_end_matches('/').to_ascii_lowercase())
        .filter(|m| split_origin(m).is_some());
    let mut out: Vec<String> = Vec::new();
    for raw in list.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let e = raw.trim_end_matches('/').to_ascii_lowercase();
        let ok = split_origin(&e).is_some_and(|(_, a)| {
            a.len() <= 255
                && a.chars()
                    .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
        });
        if !ok {
            return Err(format!(
                "OBOP_EXTRA_PUBLIC_URLS has an invalid entry {raw:?}: each entry is http:// or https:// and a host (and a port), with no path, query, user name or wildcard"
            ));
        }
        // A browser leaves the default port out of `Host`, so an entry that spells it never matches: refused at start,
        // not left to be a sign-in that silently goes to the main address.
        if let Some((scheme, a)) = split_origin(&e)
            && ((scheme == "https" && a.ends_with(":443"))
                || (scheme == "http" && a.ends_with(":80")))
        {
            return Err(format!(
                "OBOP_EXTRA_PUBLIC_URLS entry {raw:?} spells the default port of its scheme: write it without the port, because a browser leaves it out of Host and the entry would never match"
            ));
        }
        if main.as_deref() != Some(e.as_str()) && !out.contains(&e) {
            out.push(e);
        }
    }
    if !out.is_empty() && main.is_none() {
        return Err(
            "OBOP_EXTRA_PUBLIC_URLS needs OBOP_PUBLIC_URL: the main address is what a request of any other host gets"
                .into(),
        );
    }
    if out.len() > MAX_EXTRA_PUBLIC_URLS {
        return Err(format!(
            "OBOP_EXTRA_PUBLIC_URLS has {} entries; at most {MAX_EXTRA_PUBLIC_URLS}",
            out.len()
        ));
    }
    Ok(out)
}
