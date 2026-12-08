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
//! server runs with `--trust-proxy`, has a secret key from the environment (`OBOP_SECRET_KEY`) and
//! the proxy wrote a usable address. It keeps the count under a hash of the address made with a
//! pepper that is a subkey of that key, and never stores or logs the address or the pepper. A key
//! that obop generated into the database is not used: whoever holds a copy of the database would
//! hold the pepper too, and could turn a tag back into the address by trying every address.

use super::*;
use obop_commands::Served;
use obop_keys::{Key, KeySource};
use std::sync::atomic::Ordering;

/// The header of Decision 16, for an open route whose content is addressed by a hash in the path.
pub(super) const CACHE_OPEN: &str = "public, max-age=86400, s-maxage=604800, immutable";
/// What an authenticated binary route says: ask again at every use, and never share the copy.
pub(super) const CACHE_PRIVATE: &str = "private, no-cache";

/// The purpose of the pepper of the open limit: a subkey of the current secret key of the
/// instance. Nothing is stored; the day's counts start again when a server starts with another
/// current key.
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

/// The key the pepper is a subkey of: the current key of the ring, and only when it comes from the
/// environment. A key that obop generated is stored in the database beside the counters, and the
/// development key is public: a tag made with either hides nothing.
fn pepper_key(state: &HttpState) -> Option<&Key> {
    state
        .shared
        .ring
        .current()
        .filter(|k| k.source() == KeySource::Environment)
}

/// The 128-bit tag of an address under the pepper, as 32 hexadecimal digits: all that is stored of
/// an address. `None` when there is no key to make a pepper from, or `addr` is not an address.
fn address_tag(state: &HttpState, addr: &str) -> Option<String> {
    let text = counted_address(addr)?;
    let key = pepper_key(state)?;
    let tag = state
        .shared
        .ring
        .mac(key.id(), PEPPER_PURPOSE, text.as_bytes())
        .ok()?;
    Some(obop_keys::hex(&tag[..16]))
}

/// What a request's key is put in front of before it is hashed for a count, so that a tag of a key
/// can never be the tag of an address (the one pepper makes both).
const KEY_DOMAIN: &str = "route-key:";

/// The first 8 hexadecimal digits (32 bits) of the HMAC-SHA-256 of a key that nobody holds, under
/// the pepper of the open limit (D102 Decision 17, Q149, Q220). `None` when the server has no
/// secret key from the environment to make a pepper from.
///
/// 32 bits are enough to say "the same unknown caller again" and too few to find the key by: the
/// tag is one of 4 billion, and every key has an equal share. A key the pepper cannot hide (a key
/// that obop generated into the database, or the development key) is not tagged at all, because
/// whoever has a copy of the database has the pepper and could try the keys they guess.
pub(super) fn key_tag(state: &HttpState, key: &str) -> Option<String> {
    let k = pepper_key(state)?;
    let tag = state
        .shared
        .ring
        .mac(
            k.id(),
            PEPPER_PURPOSE,
            format!("{KEY_DOMAIN}{key}").as_bytes(),
        )
        .ok()?;
    Some(obop_keys::hex(&tag[..4]))
}

/// How many different unknown callers (tags) a route keeps a count for on one day; the callers after
/// them are counted together as `unknown:other`. A tag is a row for 28 days, and anybody can make
/// one by sending a made-up key, so without a bound a flood of made-up keys would fill the store.
pub const UNKNOWN_CALLERS_PER_DAY: u64 = 100;

/// The caller to count a request whose key nobody holds as: `unknown:` and the tag of the key
/// (`key_tag`), `unknown:other` when the route has counted `UNKNOWN_CALLERS_PER_DAY` others today,
/// or `unknown` alone, one count for all of them, when the server cannot tag.
pub(super) fn unknown_caller(state: &HttpState, route: &str, key: &str) -> String {
    let Some(tag) = key_tag(state, key) else {
        return route_owner::CALLER_UNKNOWN.to_string();
    };
    let who = format!("{}:{tag}", route_owner::CALLER_UNKNOWN);
    let now = now_secs();
    let day = day_of(now);
    let b = &state.shared.backend;
    // A caller that has a row is counted again; a new one takes one of the places of the day.
    let held = b
        .counter_get(&route_owner::calls_key(
            &day,
            route,
            OWNER_LOCAL,
            Some(&who),
        ))
        .unwrap_or(0);
    if held == 0 {
        let places = b
            .counter_add(
                &format!("routes.unknown:{day}:{route}"),
                counter_ttl_ms(now),
                false,
            )
            .unwrap_or(0);
        if places > UNKNOWN_CALLERS_PER_DAY {
            return format!("{}:other", route_owner::CALLER_UNKNOWN);
        }
    }
    who
}

/// Whether the limit of `route` counts on this server: it has one, the server runs with
/// `--trust-proxy` (so that an address can be believed) and has a secret key from the environment
/// (so that an address can be hidden).
pub(super) fn counting(state: &HttpState, route: &Route) -> bool {
    route.open_limit_per_day.is_some()
        && state.trust_proxy.load(Ordering::Relaxed)
        && pepper_key(state).is_some()
}

/// Count one call of an open route for the address behind it and refuse it when the day's count is
/// over the route's limit. `None` lets the call through: no limit, no `--trust-proxy`, no secret
/// key from the environment, no usable address from the proxy (then it is not counted, as it would
/// put every caller into the bucket of the proxy), or a store that refused the count (a limiter
/// must not close a route, as every limiter of obop).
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
        Ok(Some(served)) => answer(route, served, h),
        Ok(None) => not_found(),
        // A store that cannot be read is not a file that is not there.
        Err(why) => store_unavailable(&why),
    }
}

/// The answer of a field route whose command refused. An account that may not call the command,
/// because it may not read the record's model, and a record that is not there, or that the row
/// rules hide, are a file that is not there: the one 404 `blob_not_found`, whatever status and body
/// the command's own refusal has on the other surfaces. Any other refusal (a value the command does
/// not take, a limit, a busy store) is the command's.
fn command_gave_no_file(e: CallError) -> Response {
    let may_not_call = matches!(e, CallError::Forbidden(_));
    let r = command_refusal(e);
    let missing = r
        .extensions()
        .get::<Refused>()
        .is_some_and(|m| m.kind == RefusalKind::NotFound);
    if may_not_call || missing {
        not_found()
    } else {
        r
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
                Ok(Err(e)) => return Which::Refuse(Box::new(command_gave_no_file(e))),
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
    /// Calls an address may make in a UTC day; `None` is a route with no limit at all. The limit
    /// is opt-in (Decision 16), so that is what `Route::open` alone gives; it is allowed and named
    /// here (Q148).
    pub limit_per_day: Option<u32>,
    /// The server runs with `--trust-proxy`.
    pub trust_proxy: bool,
    /// The server's current secret key comes from the environment (`OBOP_SECRET_KEY`).
    pub environment_key: bool,
    /// The limit counts on this server now: it has one, and `trust_proxy` and `environment_key`
    /// are both true. A route with a limit and `false` here is not limited.
    pub counting: bool,
}

impl OpenRoute {
    /// The line `obop serve` prints at the start for a route that limits nothing: it has no limit,
    /// or its limit cannot count and the line says what is missing. `None` for a limit that counts.
    pub fn start_line(&self) -> Option<String> {
        let head = format!("open route {} (under {})", self.route, self.tree);
        let Some(n) = self.limit_per_day else {
            return Some(format!("{head}: no limit per address"));
        };
        if self.counting {
            return None;
        }
        let missing = match (self.trust_proxy, self.environment_key) {
            (false, true) => "--trust-proxy",
            (true, false) => "OBOP_SECRET_KEY",
            _ => "--trust-proxy and OBOP_SECRET_KEY",
        };
        Some(format!(
            "{head}: the limit of {n} calls per address and day does not count without {missing}"
        ))
    }
}

impl HttpState {
    /// Remove the expired entries of the shared store when a build serves route trees: what is
    /// removed is the rows of the counts of the routes (Decision 17), which are read as new once
    /// they ran out (28 days after their day ends for a count of calls, the end of the day for the
    /// count of an address of an open limit) and stay as rows until something removes them. `obop
    /// serve` calls this at start and every hour; the housekeeping of a sign-in (`maybe_purge`)
    /// does the same, but a server that nobody signs in to would keep them. Returns `None` and
    /// does nothing when no tree is mounted, and else how many entries were removed (`Some(0)`
    /// too when the store did not answer: it is asked again at the next sweep).
    pub fn sweep_route_counters(&self) -> Option<usize> {
        self.routes.get().filter(|m| !m.trees.is_empty())?;
        Some(self.shared.backend.purge_expired().unwrap_or(0))
    }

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
                        trust_proxy: self.trust_proxy.load(Ordering::Relaxed),
                        environment_key: pepper_key(self).is_some(),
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

    /// Neither the address nor the pepper is logged: the two files that handle them write no line
    /// at all. It reads the source, so it says nothing about a line a caller of theirs might write.
    /// It looks for the print and log macros and for `log_line`, the function this crate writes
    /// its own lines with.
    #[test]
    fn the_code_of_the_open_limit_and_of_the_address_writes_no_line_to_a_log() {
        const MACROS: [&str; 10] = [
            "print", "println", "eprint", "eprintln", "dbg", "info", "warn", "error", "debug",
            "trace",
        ];
        const FUNCTIONS: [&str; 1] = ["log_line"];
        for (name, source) in [
            ("routes/binary.rs", include_str!("binary.rs")),
            ("addr.rs", include_str!("../addr.rs")),
        ] {
            // `api_error(` is a response, not a line of a log: only these writers are looked for.
            let calls = MACROS
                .iter()
                .map(|writer| format!("{writer}!("))
                .chain(FUNCTIONS.iter().map(|writer| format!("{writer}(")));
            for call in calls {
                assert!(!source.contains(&call), "{name} holds {call}");
            }
        }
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
