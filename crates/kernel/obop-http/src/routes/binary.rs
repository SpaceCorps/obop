//! Binary routes and the limit of open routes (D102 part 2, package R4, Decision 16).
//!
//! A binary route serves a stored file (a blob, D60) at an address of the customer's own. Its
//! content type, its validator and its name come from the blob. Two things hold the permissions:
//!
//! - an **authenticated** route reads the blob through `BlobService::get_from` as the account of
//!   the key, so the model's read group, the field's group and the row rules of the record that
//!   holds the blob (D58, K53) decide, exactly as for `GET /api/blobs/{id}`; a blob the account
//!   may not read is a 404, the same as one that does not exist;
//! - an **open** route (`auth = none`) has no principal. It serves only what an anonymous visitor
//!   of the public site may fetch (`Dispatcher::public_blob`: held by a published record through a
//!   field its package declared public), so a private blob is a 404 here too.
//!
//! The cache header of Decision 16 (`public, max-age=86400, s-maxage=604800, immutable`) is sent
//! only on an open route, whose content is addressed by its hash in the path and is public. An
//! authenticated route says `private, no-cache`, as `/api/blobs/{id}` does: a revoked group or row
//! rule must stop the file at the next request, which a shared cache could not do.
//!
//! The limit of an open route counts calls per address and per UTC day. It counts only when the
//! server runs with `--trust-proxy` and the proxy wrote a usable address, keeps the count under a
//! hash of the address made with a pepper that is a subkey of the instance's own secret key, and
//! never stores or logs the address or the pepper.

use super::*;
use obop_commands::Served;
use std::sync::atomic::Ordering;

/// The header of Decision 16, for an open route whose content is addressed by a hash in the path.
pub(super) const CACHE_OPEN: &str = "public, max-age=86400, s-maxage=604800, immutable";
/// What an authenticated binary route says: ask again at every use, and never share the copy.
pub(super) const CACHE_PRIVATE: &str = "private, no-cache";

/// The purpose of the pepper of the open limit: a subkey of the current secret key of the
/// instance. Nothing is stored; the day's counts start again when the key is rotated.
const PEPPER_PURPOSE: &str = "routes.open.address/v1";

/// A blob id: the 64 lower case hexadecimal digits of the SHA-256 of the stored bytes (D60).
pub(super) fn blob_id_ok(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The answer for a file that is not there, or that the caller may not read (the two look the
/// same). 404 and `blob_not_found`; a tree's shape sees it as a missing record.
pub(super) fn not_found() -> Response {
    const TEXT: &str = "the file was not found";
    refused(
        api_error(
            StatusCode::NOT_FOUND,
            TEXT,
            "blob_not_found",
            "The file does not exist, or the key may not read it.",
        ),
        RefusalKind::NotFound,
        "blob_not_found",
        TEXT,
    )
}

/// The refusal of an open route over its limit: 429 with the seconds to the end of the UTC day.
fn over_the_limit(wait: u64) -> Response {
    const TEXT: &str = "too many requests from this address today";
    let mut r = api_error(
        StatusCode::TOO_MANY_REQUESTS,
        TEXT,
        "rate_limited",
        "Try again after the time in Retry-After.",
    );
    r.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(wait.max(1)));
    refused(r, RefusalKind::RateLimited, "rate_limited", TEXT)
}

/// The blob as the answer of the route. `blob_response` gives the validator, `304` for a matching
/// `If-None-Match`, the type and the length of the blob and the headers that make a file inert
/// (`nosniff`, a sandboxing policy). Range requests are not answered: the whole file is sent with
/// `200`, and `Accept-Ranges: none` says so (Q221).
///
/// An open route sends no file name. Identical bytes are stored once, so the name that comes with
/// a public blob can be the one another record or another person's upload gave the same bytes,
/// a private one included (K55); an anonymous caller is told only whether the file is shown or
/// downloaded.
pub(super) fn answer(route: &Route, served: Served, h: &HeaderMap) -> Response {
    let open = route.access == Access::Open;
    let attachment = served.attachment;
    let mut r =
        crate::blobs::blob_response(served, h, if open { CACHE_OPEN } else { CACHE_PRIVATE });
    let hs = r.headers_mut();
    hs.insert(header::ACCEPT_RANGES, HeaderValue::from_static("none"));
    if open {
        if hs.contains_key(header::CONTENT_DISPOSITION) {
            hs.insert(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static(if attachment { "attachment" } else { "inline" }),
            );
        }
        // Anybody may show a public file on a page of their own, as the pictures of the public site.
        hs.insert(
            HeaderName::from_static("cross-origin-resource-policy"),
            HeaderValue::from_static("cross-origin"),
        );
    }
    r
}

/// The text a counter of an address is kept under: an IPv4 address as it is, an IPv6 address as its
/// /64 (one household or one device holds a whole /64, so counting the full address would be no
/// limit at all). `None` when it is not an address.
fn counted_address(addr: &str) -> Option<String> {
    match addr.parse::<std::net::IpAddr>().ok()? {
        std::net::IpAddr::V4(a) => Some(a.to_string()),
        // A dual-stack socket or a proxy writes an IPv4 caller as `::ffff:203.0.113.7`: that is
        // the IPv4 address, not a /64 that every IPv4 caller would share.
        std::net::IpAddr::V6(a) if a.to_ipv4_mapped().is_some() => {
            a.to_ipv4_mapped().map(|v4| v4.to_string())
        }
        std::net::IpAddr::V6(a) => {
            let s = a.segments();
            Some(format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3]))
        }
    }
}

/// The 128-bit tag of an address under the pepper, as 32 hexadecimal digits: all that is stored of
/// an address. `None` when the instance has no secret key (a counter must not stop a route).
fn address_tag(state: &HttpState, addr: &str) -> Option<String> {
    let text = counted_address(addr)?;
    let ring = &state.shared.ring;
    let key = ring.current()?;
    let tag = ring.mac(key.id(), PEPPER_PURPOSE, text.as_bytes()).ok()?;
    Some(obop_keys::hex(&tag[..16]))
}

/// Whether the limit of `route` counts on this server: it has one, the server runs with
/// `--trust-proxy` (so that an address can be believed).
pub(super) fn counting(state: &HttpState, route: &Route) -> bool {
    route.open_limit_per_day.is_some() && state.trust_proxy.load(Ordering::Relaxed)
}

/// Count one call of an open route for the address behind it and refuse it when the day's count is
/// over the route's limit. `None` lets the call through: no limit, no `--trust-proxy`, no usable
/// address from the proxy (then it is not counted, as it would put every caller into the bucket of
/// the proxy), no key to make the tag with, or a store that refused the count (a limiter must not
/// close a route, as every limiter of obop).
pub(super) fn limit(state: &HttpState, route: &Route, h: &HeaderMap) -> Option<Response> {
    let n = route.open_limit_per_day?;
    if !counting(state, route) {
        return None;
    }
    let tag = address_tag(state, &crate::addr::forwarded_address(h)?)?;
    let now = now_secs();
    let left_ms = (86_400 - now % 86_400) * 1000;
    let key = format!("routes.open:{}:{}:{tag}", day_of(now), route.id);
    match obop_storage::limit::hit(&*state.shared.backend, &key, u64::from(n), left_ms) {
        Ok(()) => None,
        Err(wait) => Some(over_the_limit(wait)),
    }
}

/// An open route: counted, limited, then the public blob of the hash in the path.
pub(super) fn serve_open(
    state: &HttpState,
    route: &Route,
    params: &[(String, String)],
    h: &HeaderMap,
) -> Response {
    count(state, &route.id, OWNER_LOCAL, "anonymous");
    if let Some(refusal) = limit(state, route, h) {
        return refusal;
    }
    let Some(BlobFrom::Hash(param)) = &route.blob else {
        // `validate` allows nothing else on an open route.
        return not_found();
    };
    let Some(id) = params.iter().find(|(k, _)| k == param).map(|(_, v)| v) else {
        return not_found();
    };
    if !blob_id_ok(id) {
        return not_found();
    }
    match state.dispatcher.public_blob(id) {
        Some(served) => answer(route, served, h),
        None => not_found(),
    }
}

/// The model, record and field a file is held by, as `BlobService::get_from` takes them.
type Held = (String, String, String);

/// Which file an authenticated binary route is asked for.
enum Which {
    /// The file's id and, for a field route, where the record holds it.
    File(String, Option<Held>),
    /// The answer to send instead.
    Refuse(Box<Response>),
}

/// The file the request names: the hash in the path, or the field of the record the route's command
/// answers.
#[allow(clippy::too_many_arguments)]
fn which_file(
    state: &Arc<HttpState>,
    route: &Route,
    p: &Principal,
    key: &str,
    lang: Option<&'static str>,
    h: &HeaderMap,
    uri: &Uri,
    params: &[(String, String)],
) -> Which {
    match &route.blob {
        Some(BlobFrom::Hash(param)) => match params.iter().find(|(k, _)| k == param) {
            Some((_, v)) => Which::File(v.clone(), None),
            None => Which::Refuse(Box::new(not_found())),
        },
        Some(BlobFrom::Field(field)) => {
            let input = match build_input(route, h, uri, params, &[]) {
                Ok(v) => v,
                Err(why) => return Which::Refuse(Box::new(bad_request(&why))),
            };
            let value = match call_command(state, route, p, key, lang, &input) {
                Ok(Ok(r)) => r.value.to_json(),
                // A record that is not there is a file that is not there, whatever status the
                // command's own refusal has on the other surfaces (400).
                Ok(Err(e)) => {
                    let r = command_refusal(e);
                    return Which::Refuse(Box::new(match r.extensions().get::<Refused>() {
                        Some(m) if m.kind == RefusalKind::NotFound => not_found(),
                        _ => r,
                    }));
                }
                Err(unavailable) => return Which::Refuse(Box::new(unavailable)),
            };
            let record = value.get("id").and_then(J::as_str).map(str::to_string);
            let blob = value
                .get(field)
                .and_then(J::as_str)
                .map(str::to_string)
                .filter(|b| !b.is_empty());
            let model = state
                .dispatcher
                .command_facts(&route.command)
                .map(|f| f.model.to_string());
            match (blob, record, model) {
                (Some(b), Some(r), Some(m)) => Which::File(b, Some((m, r, field.clone()))),
                (Some(_), ..) => Which::Refuse(Box::new(shape_error())),
                _ => Which::Refuse(Box::new(not_found())),
            }
        }
        None => Which::Refuse(Box::new(not_found())),
    }
}

/// An authenticated binary route, after the key, the group and the rate: the blob of the hash in the
/// path, or the one a field of the command's answer holds, read as `p`.
#[allow(clippy::too_many_arguments)]
pub(super) fn serve_blob(
    state: &Arc<HttpState>,
    tree: &RouteTree,
    idx: usize,
    p: Principal,
    key: &str,
    lang: Option<&'static str>,
    h: &HeaderMap,
    uri: &Uri,
    params: &[(String, String)],
) -> Response {
    let route = &tree.routes[idx];
    let Some(svc) = state.dispatcher.blob_service() else {
        return not_found();
    };
    let (id, held) = match which_file(state, route, &p, key, lang, h, uri, params) {
        Which::File(id, held) => (id, held),
        Which::Refuse(r) => return *r,
    };
    if !blob_id_ok(&id) {
        return not_found();
    }
    let from = held
        .as_ref()
        .map(|(m, r, f)| (m.as_str(), r.as_str(), f.as_str()));
    match svc.get_from(&p, &id, None, from) {
        Ok(served) => answer(route, served, h),
        Err(obop_commands::BlobError::Storage(why)) => store_unavailable(&why),
        // Missing, hidden by a group or a row rule: one answer.
        Err(_) => not_found(),
    }
}

/// One open route, for `obop routes status` (R5) and the line at the start of the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRoute {
    /// The prefix of the tree.
    pub tree: String,
    pub route: String,
    /// The path below the prefix.
    pub path: String,
    /// Calls an address may make in a UTC day; `None` is a route with no limit at all (allowed,
    /// never the default, and named here: Q148).
    pub limit_per_day: Option<u32>,
    /// The limit counts on this server now: it has one and the server runs with `--trust-proxy`.
    /// A route with a limit and `false` here is not limited.
    pub counting: bool,
}

impl HttpState {
    /// Every open route of the mounted trees, with whether it is limited. Read at the time of the
    /// call: `--trust-proxy` is set after the trees are mounted.
    pub fn open_routes(&self) -> Vec<OpenRoute> {
        let Some(m) = self.routes.get() else {
            return Vec::new();
        };
        m.trees
            .iter()
            .flat_map(|t| {
                t.routes
                    .iter()
                    .filter(|r| r.access == Access::Open)
                    .map(|r| OpenRoute {
                        tree: t.prefix.clone(),
                        route: r.id.clone(),
                        path: r.path.clone(),
                        limit_per_day: r.open_limit_per_day,
                        counting: counting(self, r),
                    })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blob_id_is_64_lower_case_hexadecimal_digits() {
        let ok = "0123456789abcdef".repeat(4);
        assert!(blob_id_ok(&ok));
        assert!(!blob_id_ok(&ok.to_uppercase()), "upper case");
        assert!(!blob_id_ok(&ok[..63]), "short");
        assert!(!blob_id_ok(&format!("{ok}0")), "long");
        assert!(!blob_id_ok(&format!("{}g", &ok[..63])), "not hexadecimal");
        assert!(!blob_id_ok(&format!("../{}", &ok[..61])), "a path");
        assert!(!blob_id_ok(""), "nothing");
    }

    #[test]
    fn an_ipv6_address_is_counted_as_its_64_and_a_name_is_not_an_address() {
        assert_eq!(
            counted_address("203.0.113.7").as_deref(),
            Some("203.0.113.7")
        );
        let a = counted_address("2001:db8:1:2::1");
        assert_eq!(
            a,
            counted_address("2001:0db8:0001:0002:ffff:ffff:ffff:ffff")
        );
        assert_eq!(a.as_deref(), Some("2001:db8:1:2::/64"));
        assert_ne!(a, counted_address("2001:db8:1:3::1"));
        // An IPv4 caller that a dual-stack socket writes as an IPv6 address is the IPv4 address:
        // not one /64 that every IPv4 caller would share.
        assert_eq!(
            counted_address("::ffff:203.0.113.7").as_deref(),
            Some("203.0.113.7")
        );
        assert_ne!(
            counted_address("::ffff:203.0.113.7"),
            counted_address("::ffff:203.0.113.8")
        );
        for bad in ["", "client-a", "203.0.113.7:51000", "fe80::1%eth0", "1.2.3"] {
            assert_eq!(counted_address(bad), None, "{bad:?}");
        }
    }
}
