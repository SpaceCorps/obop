//! The one outbound HTTP client of the connectors (D33: a single SSRF-hardened egress client).
//!
//! - https only. Plain http is allowed for a literal loopback host and only when the operator
//!   turned loopback on (`OBOP_CONNECTORS_ALLOW_LOOPBACK=1`, for tests and local development).
//! - The host must be on the allow-list of the provider or the connection (and, if the operator
//!   keeps one, of the instance).
//! - The name is resolved once, every address is checked, and the request connects to exactly
//!   those addresses (the resolution is pinned for the request), so a name that answers with a
//!   public address first and a private one later cannot redirect the connection (DNS
//!   rebinding). One non-public address among the answers refuses the request.
//! - Loopback, private, link-local, carrier-grade NAT, documentation, multicast, reserved and
//!   cloud-metadata ranges (IPv4 and IPv6, including IPv4-mapped and NAT64 forms) are refused.
//! - Redirects are never followed: a 3xx is an error, so a redirect cannot lead to another host.
//!   The one 3xx that is not a redirect, 304 Not Modified, is handed to the caller.
//! - Timeouts and size caps on both directions; no URL query, header or body is ever put in an
//!   error or a log line.
//! - A client whose instance may not call out ([`Outbound`], a free trial) refuses every call,
//!   HTTP and mail alike, before it looks up a name.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

pub use crate::switch::{OUTBOUND_ENV, Outbound};

pub const USER_AGENT: &str = concat!("obop-connectors/", env!("CARGO_PKG_VERSION"));

/// Whether an address is one a connector may talk to (a public, routable unicast address).
pub fn ip_is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4_is_public(v4),
        IpAddr::V6(v6) => v6_is_public(v6),
    }
}

fn v4_is_public(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 0 && c == 2)
        || (a == 192 && b == 88 && c == 99)
        || (a == 192 && b == 168)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 224)
}

fn v6_is_public(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return v4_is_public(v4);
    }
    let s = ip.segments();
    // NAT64 (64:ff9b::/96) and 6to4 (2002::/16) embed an IPv4 address: judge that one.
    if s[0] == 0x64 && s[1] == 0xff9b && s[2..6].iter().all(|x| *x == 0) {
        let o = ip.octets();
        return v4_is_public(Ipv4Addr::new(o[12], o[13], o[14], o[15]));
    }
    if s[0] == 0x2002 {
        let o = ip.octets();
        return v4_is_public(Ipv4Addr::new(o[2], o[3], o[4], o[5]));
    }
    !(ip.is_unspecified()
        || ip.is_loopback()
        || (s[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local (includes fd00:ec2::254)
        || (s[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
        || (s[0] & 0xffc0) == 0xfec0 // fec0::/10 site-local (deprecated)
        || (s[0] & 0xff00) == 0xff00 // multicast
        || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
        || (s[0] == 0x2001 && s[1] == 0) // Teredo
        || (s[0] == 0x0100 && s[1..4].iter().all(|x| *x == 0))) // discard-only
}

/// Whether an address is on a business's own network: RFC 1918 (10/8, 172.16/12, 192.168/16)
/// and IPv6 unique-local (fc00::/7), also in their IPv4-mapped form. Never link-local
/// (169.254/16, fe80::/10), loopback, carrier-grade NAT or a cloud-metadata address (the AWS
/// IPv6 one, fd00:ec2::/32, is unique-local in form and stays refused). Only a caller that an
/// administrator switched on per destination asks this (a mail relay on the office network,
/// docs/spec/mail.md 6).
pub fn ip_is_private_network(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4_is_private_network(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return v4_is_private_network(v4);
            }
            let s = v6.segments();
            (s[0] & 0xfe00) == 0xfc00 && !(s[0] == 0xfd00 && s[1] == 0x0ec2)
        }
    }
}

fn v4_is_private_network(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168)
}

fn is_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_loopback(),
        IpAddr::V6(v) => v.is_loopback(),
    }
}

/// Name resolution, replaceable in tests.
pub trait Lookup: Send + Sync {
    fn lookup(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>>;

    /// The deadline and the cap this lookup runs under, when it has limits of ours (N7).
    fn limits(&self) -> Option<(Duration, usize)> {
        None
    }
}

pub struct SystemLookup;

impl Lookup for SystemLookup {
    fn lookup(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        Ok((host, port).to_socket_addrs()?.collect())
    }
}

/// A name resolution under limits of ours (N7): each lookup gets `deadline` and at most `cap`
/// run at once. The system resolver cannot be cancelled, so a lookup runs on a thread of its own
/// and the caller stops waiting at the deadline; a resolver that hangs then holds at most `cap`
/// threads (counted until their lookup really returns), and a caller beyond them is answered at
/// once instead of queueing behind them.
pub struct BoundedLookup {
    inner: Arc<dyn Lookup>,
    deadline: Duration,
    cap: usize,
    in_flight: Arc<std::sync::atomic::AtomicUsize>,
}

impl BoundedLookup {
    /// The limits of the system resolver for every outbound client: five seconds, sixteen at once.
    pub const DEADLINE: Duration = Duration::from_secs(5);
    pub const CAP: usize = 16;

    pub fn new(inner: Arc<dyn Lookup>, deadline: Duration, cap: usize) -> Self {
        Self {
            inner,
            deadline,
            cap,
            in_flight: Arc::default(),
        }
    }

    /// The lookups that have not returned yet (those given up at the deadline included).
    pub fn in_flight(&self) -> usize {
        self.in_flight.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Lookup for BoundedLookup {
    fn limits(&self) -> Option<(Duration, usize)> {
        Some((self.deadline, self.cap))
    }

    fn lookup(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        use std::sync::atomic::Ordering::SeqCst;
        let busy = |what: &str| std::io::Error::new(std::io::ErrorKind::TimedOut, what.to_string());
        if self
            .in_flight
            .try_update(SeqCst, SeqCst, |n| (n < self.cap).then_some(n + 1))
            .is_err()
        {
            return Err(busy("too many name lookups in the air"));
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let (inner, n, host) = (self.inner.clone(), self.in_flight.clone(), host.to_string());
        let spawned = std::thread::Builder::new()
            .name("obop-lookup".into())
            .spawn(move || {
                let got = inner.lookup(&host, port);
                n.fetch_sub(1, SeqCst);
                let _ = tx.send(got);
            });
        if spawned.is_err() {
            self.in_flight.fetch_sub(1, SeqCst);
            return Err(busy("no thread for the name lookup"));
        }
        rx.recv_timeout(self.deadline)
            .unwrap_or_else(|_| Err(busy("the name lookup took too long")))
    }
}

/// The text of the [`NetError::Transport`] that says the operator's host list could not be read
/// (and so nothing was sent), for a caller that must tell it from a failure of the network.
pub const HOSTS_UNREADABLE: &str =
    "the operator's list of allowed hosts could not be read, try again";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    /// The instance may not call out at all; the text says why ([`Outbound::refusal`]).
    HeldBack(&'static str),
    /// The URL is not acceptable (scheme, syntax, credentials in it).
    BadUrl(&'static str),
    /// The host is not on an allow-list.
    HostNotAllowed(String),
    /// A resolved address is not public.
    BlockedAddress(String),
    Resolve(String),
    Redirect(u16),
    TooLarge(&'static str),
    Timeout,
    Transport(String),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HeldBack(why) => f.write_str(why),
            Self::BadUrl(why) => write!(f, "url refused: {why}"),
            Self::HostNotAllowed(h) => write!(f, "host {h} is not on the allow-list"),
            Self::BlockedAddress(h) => {
                write!(f, "host {h} resolves to an address that is not public")
            }
            Self::Resolve(h) => write!(f, "host {h} could not be resolved"),
            Self::Redirect(s) => write!(f, "the server answered {s}; redirects are not followed"),
            Self::TooLarge(what) => write!(f, "{what} is larger than the limit"),
            Self::Timeout => write!(f, "the request timed out"),
            Self::Transport(m) => write!(f, "transport error: {m}"),
        }
    }
}

impl std::error::Error for NetError {}

#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// Whether this client may call out at all (D117).
    pub outbound: Outbound,
    /// Allow a literal loopback host over plain http (tests, local development).
    pub allow_loopback: bool,
    pub timeout: Duration,
    pub max_request: usize,
    pub max_response: usize,
    /// Instance-wide host allow-list kept by the operator; empty means no extra restriction.
    pub instance_hosts: Vec<String>,
    /// How old the operator's list that came from a source may get before the source is asked
    /// again (a save through another server process applies to this one within this time).
    pub hosts_refresh: Duration,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            outbound: Outbound::Open,
            allow_loopback: false,
            timeout: Duration::from_secs(20),
            max_request: 1024 * 1024,
            max_response: 2 * 1024 * 1024,
            instance_hosts: Vec::new(),
            hosts_refresh: Duration::from_secs(5),
        }
    }
}

/// The longest a call may be given when its caller asks for more than the client's own time.
pub const CALL_TIMEOUT_CEILING: Duration = Duration::from_secs(60);
/// The largest response a call may be given room for when its caller asks for more than the
/// client's own cap.
pub const CALL_RESPONSE_CEILING: usize = 16 * 1024 * 1024;
/// The largest request body of [`Client::send_mail`]: a mail message with its attached files, as it
/// is encoded for the provider. Every other call keeps the client's own `max_request`.
pub const MAIL_REQUEST_CEILING: usize = 20 * 1024 * 1024;

/// Limits for one call, opt in: `None` keeps the client's own (see [`Client::send_with`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CallLimits {
    pub timeout: Option<Duration>,
    pub max_response: Option<usize>,
}

pub struct Request<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// Hosts this request may reach: exact names or `*.suffix`.
    pub allowed_hosts: &'a [String],
}

/// What [`Client::send_stream`] does with the body of an answer, decided from its status and
/// headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyUse {
    /// Hand it to the sink chunk by chunk, up to the call's response cap.
    Stream,
    /// Keep its first `n` bytes and drop the rest (an error text that a classifier reads).
    Capture(usize),
    /// Do not read it: the connection is dropped with the body unread.
    Ignore,
}

/// The answer of [`Client::send_stream`].
#[derive(Debug)]
pub struct Streamed {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// The first bytes of a `Capture` body.
    pub captured: Vec<u8>,
    /// The bytes handed to the sink.
    pub streamed: u64,
    /// `false` when the sink stopped the read before the end of the body.
    pub complete: bool,
}

/// What decides the use of a body ([`Client::send_stream`]): the status and the headers in, the
/// use out.
pub type Decide<'a> = dyn FnMut(u16, &[(String, String)]) -> BodyUse + 'a;

/// The head of an answer: the response to read the body from, the status and the headers.
type Opened = (ureq::http::Response<ureq::Body>, u16, Vec<(String, String)>);

/// The size of one read of a streamed body.
const STREAM_CHUNK: usize = 16 * 1024;

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Clone)]
pub struct Client {
    cfg: ClientConfig,
    lookup: Arc<dyn Lookup>,
    /// The operator's host allow-list; replaceable while the server runs.
    hosts: Arc<std::sync::RwLock<OperatorHosts>>,
}

/// Where a source of the operator's host list is asked again when the list is not known.
pub type HostSource = dyn Fn() -> Result<Vec<String>, String> + Send + Sync;

/// What the client knows of the operator's host allow-list. An empty list means "no extra
/// restriction", so a list that could not be read must not be turned into an empty one: it is
/// `Unknown`, nothing is sent while it is, and the source is asked again at every send until it
/// answers (D74: a busy store must not lift the operator's restriction).
///
/// A list that came from a source is `Known` for `ClientConfig::hosts_refresh` and then read again,
/// so that what the operator saved through another server process applies here too (a list kept
/// for the life of the process went on delivering to a host that had been removed, or refusing one
/// that had been added, until a restart). A refresh the store refuses keeps the list known before,
/// which was the operator's restriction a moment ago, and asks again after the same time.
enum OperatorHosts {
    Known {
        list: Vec<String>,
        read_at: std::time::Instant,
        /// Where the list is read again; `None` for a list that was set and is not followed.
        source: Option<Arc<HostSource>>,
    },
    Unknown(Arc<HostSource>),
}

/// A host matches an allow-list entry exactly, or `*.suffix` matches any subdomain of suffix.
pub fn host_matches(host: &str, pattern: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let pattern = pattern.trim().to_ascii_lowercase();
    match pattern.strip_prefix("*.") {
        Some(suffix) => host.len() > suffix.len() + 1 && host.ends_with(&format!(".{suffix}")),
        None => !pattern.is_empty() && host == pattern,
    }
}

/// The result of vetting a URL before any connection: the pinned addresses.
#[derive(Debug)]
pub struct Vetted {
    pub url: url::Url,
    pub host: String,
    pub addrs: Vec<SocketAddr>,
}

impl Client {
    pub fn new(cfg: ClientConfig) -> Self {
        Self::with_lookup(
            cfg,
            Arc::new(BoundedLookup::new(
                Arc::new(SystemLookup),
                BoundedLookup::DEADLINE,
                BoundedLookup::CAP,
            )),
        )
    }

    /// The deadline and the cap of this client's name lookups (`None`: the lookup has none).
    pub fn lookup_limits(&self) -> Option<(Duration, usize)> {
        self.lookup.limits()
    }

    pub fn with_lookup(cfg: ClientConfig, lookup: Arc<dyn Lookup>) -> Self {
        let hosts = Arc::new(std::sync::RwLock::new(OperatorHosts::Known {
            list: cfg.instance_hosts.clone(),
            read_at: std::time::Instant::now(),
            source: None,
        }));
        Self { cfg, lookup, hosts }
    }

    /// Whether plain http to a literal loopback host is allowed (tests and local development).
    pub fn allows_loopback(&self) -> bool {
        self.cfg.allow_loopback
    }

    /// Replace the operator's host allow-list (empty means no extra restriction) with one that is
    /// not followed any more.
    pub fn set_instance_hosts(&self, hosts: Vec<String>) {
        *self.hosts.write().unwrap() = OperatorHosts::Known {
            list: hosts,
            read_at: std::time::Instant::now(),
            source: None,
        };
    }

    /// The operator's host list is not known (it could not be read): nothing is sent until
    /// `source` answers, and it is asked again at every send.
    pub fn instance_hosts_from(&self, source: Arc<HostSource>) {
        *self.hosts.write().unwrap() = OperatorHosts::Unknown(source);
    }

    /// Know the operator's list from `source` now if it answers, ask it again when it does not,
    /// and read it again whenever the list known has aged `hosts_refresh`.
    pub fn follow_instance_hosts(&self, source: Arc<HostSource>) {
        match source() {
            Ok(list) => {
                *self.hosts.write().unwrap() = OperatorHosts::Known {
                    list,
                    read_at: std::time::Instant::now(),
                    source: Some(source),
                };
            }
            Err(_) => self.instance_hosts_from(source),
        }
    }

    /// The operator's list for one send: what is known, or what the source says now; an
    /// unknown list is an error ("later"), never "no restriction".
    fn operator_hosts(&self) -> Result<Vec<String>, NetError> {
        let (source, known) = match &*self.hosts.read().unwrap() {
            OperatorHosts::Known {
                list,
                read_at,
                source,
            } => match source {
                Some(s) if read_at.elapsed() >= self.cfg.hosts_refresh => {
                    (s.clone(), Some(list.clone()))
                }
                _ => return Ok(list.clone()),
            },
            OperatorHosts::Unknown(source) => (source.clone(), None),
        };
        match source() {
            Ok(list) => {
                *self.hosts.write().unwrap() = OperatorHosts::Known {
                    list: list.clone(),
                    read_at: std::time::Instant::now(),
                    source: Some(source),
                };
                Ok(list)
            }
            // The list known a moment ago is still the operator's restriction; ask again later.
            Err(_) if known.is_some() => {
                let list = known.unwrap_or_default();
                *self.hosts.write().unwrap() = OperatorHosts::Known {
                    list: list.clone(),
                    read_at: std::time::Instant::now(),
                    source: Some(source),
                };
                Ok(list)
            }
            Err(_) => Err(NetError::Transport(HOSTS_UNREADABLE.into())),
        }
    }

    pub fn config(&self) -> &ClientConfig {
        &self.cfg
    }

    /// The checks that need no network: syntax, no credentials in the URL, the scheme rule, and
    /// the host against the allow-lists. Returns the lowercase host.
    pub fn check_shape(
        &self,
        url: &str,
        allowed_hosts: &[String],
    ) -> Result<(url::Url, String), NetError> {
        let u = url::Url::parse(url).map_err(|_| NetError::BadUrl("not a valid URL"))?;
        if !u.username().is_empty() || u.password().is_some() {
            return Err(NetError::BadUrl("credentials in the URL are not accepted"));
        }
        let host = u
            .host_str()
            .ok_or(NetError::BadUrl("no host"))?
            .trim_matches(['[', ']'])
            .to_ascii_lowercase();
        let literal: Option<IpAddr> = host.parse().ok();
        match u.scheme() {
            "https" => {}
            "http" if self.cfg.allow_loopback && literal.is_some_and(is_loopback) => {}
            _ => return Err(NetError::BadUrl("only https is accepted")),
        }
        if allowed_hosts.is_empty() || !allowed_hosts.iter().any(|p| host_matches(&host, p)) {
            return Err(NetError::HostNotAllowed(host));
        }
        let operator = self.operator_hosts()?;
        if !operator.is_empty() && !operator.iter().any(|p| host_matches(&host, p)) {
            return Err(NetError::HostNotAllowed(host));
        }
        Ok((u, host))
    }

    /// Check a URL against the rules and resolve it once. Used by `send` and by the connection
    /// test, which reports why a URL would be refused without sending anything. Every call to the
    /// outside passes here, mail included, so this is where a client that may not call out says
    /// so ([`ClientConfig::outbound`]). [`Client::check_shape`] does not: an address can be
    /// entered and kept while nothing may leave.
    pub fn vet(&self, url: &str, allowed_hosts: &[String]) -> Result<Vetted, NetError> {
        self.vet_with(url, allowed_hosts, false)
    }

    /// [`Client::vet`], and with `private_network` an address of the business's own network
    /// ([`ip_is_private_network`]) is accepted too. Every other rule stays: link-local and
    /// cloud-metadata addresses are refused, loopback needs the operator's switch.
    pub fn vet_with(
        &self,
        url: &str,
        allowed_hosts: &[String],
        private_network: bool,
    ) -> Result<Vetted, NetError> {
        if let Some(why) = self.cfg.outbound.refusal() {
            return Err(NetError::HeldBack(why));
        }
        let (u, host) = self.check_shape(url, allowed_hosts)?;
        let literal: Option<IpAddr> = host.parse().ok();
        let port = u
            .port_or_known_default()
            .ok_or(NetError::BadUrl("no port"))?;
        let addrs: Vec<SocketAddr> = match literal {
            Some(ip) => vec![SocketAddr::new(ip, port)],
            None => self
                .lookup
                .lookup(&host, port)
                .map_err(|_| NetError::Resolve(host.clone()))?,
        };
        if addrs.is_empty() {
            return Err(NetError::Resolve(host));
        }
        for a in &addrs {
            let ok = ip_is_public(a.ip())
                || (self.cfg.allow_loopback && is_loopback(a.ip()))
                || (private_network && ip_is_private_network(a.ip()));
            if !ok {
                return Err(NetError::BlockedAddress(host));
            }
        }
        Ok(Vetted {
            url: u,
            host,
            addrs,
        })
    }

    pub fn send(&self, req: Request) -> Result<Response, NetError> {
        self.send_timed(req, self.cfg.timeout, self.cfg.max_response)
    }

    /// Like [`Client::send`] with limits that the caller asked for, one call at a time. A limit
    /// the caller leaves out is the client's own; a limit it names is cut to
    /// [`CALL_TIMEOUT_CEILING`] and [`CALL_RESPONSE_CEILING`], so that nothing a module asks for
    /// can hold a thread for longer than a minute or a response of more than 16 MiB in memory.
    /// The client's own limits (20 seconds, 2 MiB) are what every other caller still gets.
    pub fn send_with(&self, req: Request, limits: CallLimits) -> Result<Response, NetError> {
        let (timeout, max_response) = self.effective(limits);
        self.send_timed(req, timeout, max_response)
    }

    /// The time and the response size a call with `limits` gets.
    pub fn effective(&self, limits: CallLimits) -> (Duration, usize) {
        (
            limits
                .timeout
                .map_or(self.cfg.timeout, |t| t.min(CALL_TIMEOUT_CEILING)),
            limits
                .max_response
                .map_or(self.cfg.max_response, |m| m.min(CALL_RESPONSE_CEILING)),
        )
    }

    /// Like [`Client::send`] with a limit of its own for the whole call, never longer than the
    /// client's (a caller that must not hold a thread for twenty seconds). The resolution of the
    /// host name is not part of the limit.
    pub fn send_within(&self, req: Request, limit: Duration) -> Result<Response, NetError> {
        self.send_timed(req, limit.min(self.cfg.timeout), self.cfg.max_response)
    }

    /// Send a mail message to a provider. Only this call takes a request body of up to
    /// [`MAIL_REQUEST_CEILING`] (20 MiB) and has [`CALL_TIMEOUT_CEILING`] (a minute) to move it; the
    /// response cap and every rule about the address are those of [`Client::send`]. It is for mail
    /// alone: a caller with another kind of request uses [`Client::send`].
    pub fn send_mail(&self, req: Request) -> Result<Response, NetError> {
        self.send_capped(
            req,
            CALL_TIMEOUT_CEILING,
            MAIL_REQUEST_CEILING,
            self.cfg.max_response,
        )
    }

    fn send_timed(
        &self,
        req: Request,
        timeout: Duration,
        max_response: usize,
    ) -> Result<Response, NetError> {
        self.send_capped(req, timeout, self.cfg.max_request, max_response)
    }

    fn send_capped(
        &self,
        req: Request,
        timeout: Duration,
        max_request: usize,
        max_response: usize,
    ) -> Result<Response, NetError> {
        use std::io::Read as _;
        let (mut resp, status, headers) = self.open_call(req, timeout, max_request)?;
        // ureq's limit counts the bytes that arrive. A compressed body unpacks to more, so what
        // is read from it is counted too.
        let mut body = Vec::new();
        resp.body_mut()
            .with_config()
            .limit(max_response as u64)
            .reader()
            .take((max_response as u64).saturating_add(1))
            .read_to_end(&mut body)
            .map_err(map_io)?;
        if body.len() > max_response {
            return Err(NetError::TooLarge("the response"));
        }
        Ok(Response {
            status,
            headers,
            body,
        })
    }

    /// Like [`Client::send_with`], but the body is read in chunks and handed on as it arrives,
    /// so that a download that is not wanted is stopped at once and one that is too large is
    /// never held beyond the cap (D101, N4). The status and the headers come first, and
    /// `decide` says from them what to do with the body ([`BodyUse`]). A `Stream` body is cut at
    /// the call's response cap (the client's own, or the one the caller opted in to, never above
    /// [`CALL_RESPONSE_CEILING`]): a declared length above the cap is refused before a byte is
    /// read, and a body that runs past it is refused when it does. The time limit covers the
    /// whole call, the reading of the body included, so a server that drips bytes is given up on
    /// at the limit.
    pub fn send_stream(
        &self,
        req: Request,
        limits: CallLimits,
        decide: &mut Decide<'_>,
        sink: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<Streamed, NetError> {
        use std::io::Read as _;
        let (timeout, max_response) = self.effective(limits);
        let (mut resp, status, headers) = self.open_call(req, timeout, self.cfg.max_request)?;
        let mut out = Streamed {
            status,
            headers,
            captured: Vec::new(),
            streamed: 0,
            complete: true,
        };
        let declared = out
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.trim().parse::<u64>().ok());
        let use_of = decide(status, &out.headers);
        let keep = match use_of {
            BodyUse::Ignore => return Ok(out),
            BodyUse::Stream => {
                if declared.is_some_and(|n| n > max_response as u64) {
                    return Err(NetError::TooLarge("the response"));
                }
                max_response
            }
            BodyUse::Capture(n) => n,
        };
        let mut reader = resp.body_mut().as_reader();
        let mut chunk = [0u8; STREAM_CHUNK];
        loop {
            let n = reader.read(&mut chunk).map_err(map_io)?;
            if n == 0 {
                break;
            }
            if use_of == BodyUse::Stream {
                out.streamed += n as u64;
                if out.streamed > keep as u64 {
                    return Err(NetError::TooLarge("the response"));
                }
                if !sink(&chunk[..n]) {
                    out.complete = false;
                    break;
                }
            } else {
                let room = keep.saturating_sub(out.captured.len());
                out.captured.extend_from_slice(&chunk[..n.min(room)]);
                if out.captured.len() >= keep {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Everything of a call up to the first byte of the body: the vetting of the URL and the
    /// host, the one pinned connection, the status and the headers. A redirect is an error.
    fn open_call(
        &self,
        req: Request,
        timeout: Duration,
        max_request: usize,
    ) -> Result<Opened, NetError> {
        if req.body.as_ref().is_some_and(|b| b.len() > max_request) {
            return Err(NetError::TooLarge("the request body"));
        }
        let v = self.vet(req.url, req.allowed_hosts)?;
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .https_only(false)
            .timeout_global(Some(timeout))
            .user_agent(USER_AGENT)
            .build();
        let agent = ureq::Agent::with_parts(
            config,
            ureq::unversioned::transport::DefaultConnector::default(),
            Pinned(v.addrs.clone()),
        );
        let mut b = ureq::http::Request::builder()
            .method(req.method)
            .uri(v.url.as_str());
        for (k, val) in &req.headers {
            if val.contains(['\r', '\n']) || k.contains(['\r', '\n', ':']) {
                return Err(NetError::BadUrl("header contains a line break"));
            }
            b = b.header(k.as_str(), val.as_str());
        }
        let request = b
            .body(req.body.unwrap_or_default())
            .map_err(|_| NetError::BadUrl("request could not be built"))?;
        let resp = agent.run(request).map_err(map_err)?;
        let status = resp.status().as_u16();
        // 304 is not a redirect: it names no other place, and only a request that asked a
        // question with `If-None-Match` or `If-Modified-Since` meets it. Its caller reads it.
        if (300..400).contains(&status) && status != 304 {
            return Err(NetError::Redirect(status));
        }
        let headers = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.to_string())))
            .collect();
        Ok((resp, status, headers))
    }
}

/// The error of a read of a body that has begun: the call's time, or the transport's.
fn map_io(e: std::io::Error) -> NetError {
    if e.kind() == std::io::ErrorKind::TimedOut {
        return NetError::Timeout;
    }
    match e.into_inner().map(|i| i.downcast::<ureq::Error>()) {
        Some(Ok(u)) => map_err(*u),
        _ => NetError::Transport("read".to_string()),
    }
}

fn map_err(e: ureq::Error) -> NetError {
    match e {
        ureq::Error::Timeout(_) => NetError::Timeout,
        ureq::Error::BodyExceedsLimit(_) => NetError::TooLarge("the response"),
        // The text of a transport error can carry the URL; keep only the kind.
        other => NetError::Transport(
            format!("{other:?}")
                .split(['(', '{', ' '])
                .next()
                .unwrap_or("error")
                .to_string(),
        ),
    }
}

/// A resolver that hands out only the addresses vetted for this request.
#[derive(Debug)]
struct Pinned(Vec<SocketAddr>);

impl ureq::unversioned::resolver::Resolver for Pinned {
    fn resolve(
        &self,
        _uri: &ureq::http::Uri,
        _config: &ureq::config::Config,
        _timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let mut out = self.empty();
        for a in self.0.iter().take(16) {
            out.push(*a);
        }
        if out.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(out)
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod testserver {
    //! A tiny one-shot HTTP server on loopback for tests: it answers each connection with the
    //! canned reply and records the raw request.
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    pub struct Server {
        pub port: u16,
        pub requests: Arc<Mutex<Vec<String>>>,
    }

    pub fn serve(reply: impl Fn(&str) -> String + Send + Sync + 'static) -> Server {
        serve_bytes(move |req| reply(req).into_bytes())
    }

    /// As [`serve`], for a reply that is not text (a compressed body).
    pub fn serve_bytes(reply: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { break };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                // Read headers, then as much body as Content-Length says.
                loop {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(h) = text.find("\r\n\r\n") {
                        let len = text[..h]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if buf.len() >= h + 4 + len {
                            break;
                        }
                    }
                }
                let req = String::from_utf8_lossy(&buf).to_string();
                let out = reply(&req);
                seen.lock().unwrap().push(req);
                let _ = s.write_all(&out);
            }
        });
        Server { port, requests }
    }

    pub fn ok(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::testserver::*;
    use super::*;
    use std::sync::Mutex;

    struct Fake(Mutex<Vec<Vec<SocketAddr>>>, Mutex<usize>);
    impl Lookup for Fake {
        fn lookup(&self, _: &str, _: u16) -> std::io::Result<Vec<SocketAddr>> {
            *self.1.lock().unwrap() += 1;
            let mut q = self.0.lock().unwrap();
            Ok(if q.len() > 1 {
                q.remove(0)
            } else {
                q[0].clone()
            })
        }
    }

    fn sa(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    fn hosts() -> Vec<String> {
        vec!["hooks.example.com".into(), "*.example.org".into()]
    }

    #[test]
    fn private_and_special_ranges_are_not_public() {
        for ip in [
            "0.0.0.0",
            "10.1.2.3",
            "127.0.0.1",
            "127.255.255.254",
            "100.64.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.0.2.5",
            "192.168.1.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.9",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fe80::1",
            "fc00::1",
            "fd00:ec2::254",
            "ff02::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "64:ff9b::7f00:1",
            "2002:7f00:1::1",
            "fec0::1",
        ] {
            assert!(!ip_is_public(ip.parse().unwrap()), "{ip} must be refused");
        }
        for ip in [
            "8.8.8.8",
            "93.184.216.34",
            "172.32.0.1",
            "100.63.0.1",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
        ] {
            assert!(ip_is_public(ip.parse().unwrap()), "{ip} must be allowed");
        }
    }

    #[test]
    fn schemes_credentials_and_hosts_are_vetted() {
        let c = Client::with_lookup(
            ClientConfig::default(),
            Arc::new(Fake(
                Mutex::new(vec![vec![sa("93.184.216.34:443")]]),
                Mutex::new(0),
            )),
        );
        let h = hosts();
        assert!(c.vet("https://hooks.example.com/x", &h).is_ok());
        assert!(c.vet("https://a.example.org/x", &h).is_ok());
        for (url, want) in [
            (
                "http://hooks.example.com/x",
                NetError::BadUrl("only https is accepted"),
            ),
            (
                "ftp://hooks.example.com/x",
                NetError::BadUrl("only https is accepted"),
            ),
            ("file:///etc/passwd", NetError::BadUrl("no host")),
            (
                "https://user:pw@hooks.example.com/x",
                NetError::BadUrl("credentials in the URL are not accepted"),
            ),
            (
                "https://evil.com/x",
                NetError::HostNotAllowed("evil.com".into()),
            ),
            (
                "https://example.org/x",
                NetError::HostNotAllowed("example.org".into()),
            ),
            (
                "https://hooks.example.com.evil.com/x",
                NetError::HostNotAllowed("hooks.example.com.evil.com".into()),
            ),
        ] {
            assert_eq!(c.vet(url, &h).unwrap_err(), want, "{url}");
        }
        // No allow-list means nothing is reachable.
        assert!(matches!(
            c.vet("https://hooks.example.com/x", &[]),
            Err(NetError::HostNotAllowed(_))
        ));
    }

    #[test]
    fn literal_addresses_in_odd_notations_are_judged_after_parsing() {
        let c = Client::new(ClientConfig::default());
        let any = vec!["*".to_string()];
        // The allow-list matches by name, so a literal needs to be listed to get as far as the range check.
        for lit in [
            "127.0.0.1",
            "2130706433",
            "0x7f.1",
            "[::1]",
            "169.254.169.254",
            "[::ffff:7f00:1]",
        ] {
            let url = format!("https://{lit}/");
            let host = url::Url::parse(&url)
                .unwrap()
                .host_str()
                .unwrap()
                .trim_matches(['[', ']'])
                .to_string();
            let e = c.vet(&url, &[host]).unwrap_err();
            assert!(matches!(e, NetError::BlockedAddress(_)), "{lit}: {e:?}");
        }
        assert!(c.vet("https://127.0.0.1/", &any).is_err());
    }

    #[test]
    fn dns_answers_are_all_checked_and_resolved_once() {
        let h = hosts();
        // A public answer mixed with a private one refuses the request.
        let mixed = Fake(
            Mutex::new(vec![vec![sa("93.184.216.34:443"), sa("10.0.0.7:443")]]),
            Mutex::new(0),
        );
        let c = Client::with_lookup(ClientConfig::default(), Arc::new(mixed));
        assert!(matches!(
            c.vet("https://hooks.example.com/", &h),
            Err(NetError::BlockedAddress(_))
        ));
        // Rebinding: the first answer is public, the next one private. One vetting resolves once
        // and pins that answer; a second vetting sees the private one and is refused.
        let rebind = Arc::new(Fake(
            Mutex::new(vec![
                vec![sa("93.184.216.34:443")],
                vec![sa("127.0.0.1:443")],
            ]),
            Mutex::new(0),
        ));
        let c = Client::with_lookup(ClientConfig::default(), rebind.clone());
        let v = c.vet("https://hooks.example.com/", &h).unwrap();
        assert_eq!(v.addrs, vec![sa("93.184.216.34:443")]);
        assert_eq!(*rebind.1.lock().unwrap(), 1, "one lookup per request");
        assert!(matches!(
            c.vet("https://hooks.example.com/", &h),
            Err(NetError::BlockedAddress(_))
        ));
        // A name that does not resolve.
        struct None_;
        impl Lookup for None_ {
            fn lookup(&self, _: &str, _: u16) -> std::io::Result<Vec<SocketAddr>> {
                Ok(vec![])
            }
        }
        let c = Client::with_lookup(ClientConfig::default(), Arc::new(None_));
        assert!(matches!(
            c.vet("https://hooks.example.com/", &h),
            Err(NetError::Resolve(_))
        ));
    }

    #[test]
    fn an_operator_list_that_cannot_be_read_lifts_nothing_and_is_asked_again() {
        use std::sync::atomic::{AtomicBool, Ordering};
        // An empty list means "no restriction", so a list the store would not give must not
        // turn into one. While it is unknown nothing is sent (and the refusal is a "later"), and
        // the source is asked again at every send until it answers.
        let c = Client::new(ClientConfig {
            allow_loopback: true,
            ..ClientConfig::default()
        });
        let allowed = vec!["127.0.0.1".to_string()];
        let url = "http://127.0.0.1:9/hook";
        let busy = Arc::new(AtomicBool::new(true));
        let source = {
            let busy = busy.clone();
            Arc::new(move || {
                if busy.load(Ordering::SeqCst) {
                    Err("storage_busy: the pool is full".to_string())
                } else {
                    Ok(vec!["other.example".to_string()])
                }
            })
        };
        c.follow_instance_hosts(source);
        for _ in 0..2 {
            assert!(
                matches!(c.check_shape(url, &allowed), Err(NetError::Transport(_))),
                "an unknown list is not an open one"
            );
        }
        busy.store(false, Ordering::SeqCst);
        assert!(
            matches!(
                c.check_shape(url, &allowed),
                Err(NetError::HostNotAllowed(_))
            ),
            "the restriction the operator saved applies"
        );
        c.set_instance_hosts(vec![]);
        assert!(
            c.check_shape(url, &allowed).is_ok(),
            "an empty list is open"
        );
    }

    #[test]
    fn a_list_the_operator_saved_elsewhere_applies_within_the_refresh_time() {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};
        // Two server processes on one database: the other one saved a new list. This one went on
        // with the list it had read at start, for as long as it ran.
        let stored = Arc::new(Mutex::new(vec!["a.example".to_string()]));
        let reads = Arc::new(AtomicUsize::new(0));
        let source = {
            let (stored, reads) = (stored.clone(), reads.clone());
            Arc::new(move || {
                reads.fetch_add(1, Ordering::SeqCst);
                Ok(stored.lock().unwrap().clone())
            })
        };
        let url = |h: &str| format!("https://{h}/hook");
        let both = vec!["a.example".to_string(), "b.example".to_string()];
        let make = |refresh: Duration| {
            let c = Client::new(ClientConfig {
                hosts_refresh: refresh,
                ..ClientConfig::default()
            });
            c.follow_instance_hosts(source.clone());
            c
        };
        // Refreshed at every send: the save applies at once, and so does the removal.
        let c = make(Duration::ZERO);
        assert!(c.check_shape(&url("a.example"), &both).is_ok());
        assert!(c.check_shape(&url("b.example"), &both).is_err());
        *stored.lock().unwrap() = vec!["b.example".to_string()];
        assert!(c.check_shape(&url("b.example"), &both).is_ok());
        assert!(
            c.check_shape(&url("a.example"), &both).is_err(),
            "a host the operator removed is no longer reached"
        );
        // A refresh the store refuses keeps the list known before (and does not lift it).
        let down = Arc::new(Mutex::new(false));
        let flaky = {
            let (stored, down) = (stored.clone(), down.clone());
            Arc::new(move || {
                if *down.lock().unwrap() {
                    Err("storage_busy: the pool is full".to_string())
                } else {
                    Ok(stored.lock().unwrap().clone())
                }
            })
        };
        let c = Client::new(ClientConfig {
            hosts_refresh: Duration::ZERO,
            ..ClientConfig::default()
        });
        c.follow_instance_hosts(flaky);
        *down.lock().unwrap() = true;
        assert!(c.check_shape(&url("b.example"), &both).is_ok());
        assert!(
            c.check_shape(&url("a.example"), &both).is_err(),
            "the restriction stands while the store is away"
        );
        // Within the refresh time the source is not asked again.
        let c = make(Duration::from_secs(3600));
        let after_start = reads.load(Ordering::SeqCst);
        for _ in 0..5 {
            let _ = c.check_shape(&url("b.example"), &both);
        }
        assert_eq!(reads.load(Ordering::SeqCst), after_start);
    }

    #[test]
    fn a_client_that_may_not_call_out_looks_up_nothing_and_connects_to_nothing() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Counting(AtomicUsize);
        impl Lookup for Counting {
            fn lookup(&self, _: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(vec![SocketAddr::new(
                    "93.184.216.34".parse().unwrap(),
                    port,
                )])
            }
        }
        let hosts = vec!["hooks.example.com".to_string(), "127.0.0.1".to_string()];
        // A receiver on this machine that must never hear from the client.
        let receiver = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        receiver.set_nonblocking(true).unwrap();
        let local = format!("http://{}/hook", receiver.local_addr().unwrap());
        for outbound in [Outbound::Trial, Outbound::Off] {
            let lookups = Arc::new(Counting(AtomicUsize::new(0)));
            let c = Client::with_lookup(
                ClientConfig {
                    outbound,
                    allow_loopback: true,
                    ..ClientConfig::default()
                },
                lookups.clone(),
            );
            let why = outbound.refusal().unwrap();
            let post = |url| Request {
                method: "POST",
                url,
                headers: vec![],
                body: Some(b"{}".to_vec()),
                allowed_hosts: &hosts,
            };
            for url in ["https://hooks.example.com/in", local.as_str()] {
                assert_eq!(c.send(post(url)).unwrap_err(), NetError::HeldBack(why));
                assert_eq!(
                    c.send_within(post(url), Duration::from_secs(1))
                        .unwrap_err(),
                    NetError::HeldBack(why)
                );
                assert_eq!(
                    c.send_stream(
                        post(url),
                        CallLimits::default(),
                        &mut |_, _| BodyUse::Stream,
                        &mut |_| true
                    )
                    .unwrap_err(),
                    NetError::HeldBack(why)
                );
                // The way of the mail client, which opens its own connection to what it is told.
                assert_eq!(
                    c.vet_with(url, &hosts, true).unwrap_err(),
                    NetError::HeldBack(why)
                );
                // An address can still be entered and kept.
                assert!(c.check_shape(url, &hosts).is_ok());
            }
            assert_eq!(lookups.0.load(Ordering::SeqCst), 0, "no name was looked up");
            assert_eq!(NetError::HeldBack(why).to_string(), why);
        }
        assert!(receiver.accept().is_err(), "nothing connected");
        // The same client without the switch does both.
        let lookups = Arc::new(Counting(AtomicUsize::new(0)));
        let open = Client::with_lookup(ClientConfig::default(), lookups.clone());
        assert!(open.vet("https://hooks.example.com/in", &hosts).is_ok());
        assert_eq!(lookups.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn loopback_needs_the_operator_switch_and_only_allows_loopback() {
        let h = vec!["127.0.0.1".to_string()];
        let off = Client::new(ClientConfig::default());
        assert!(off.vet("http://127.0.0.1:9/", &h).is_err());
        let on = Client::new(ClientConfig {
            allow_loopback: true,
            ..ClientConfig::default()
        });
        assert!(on.vet("http://127.0.0.1:9/", &h).is_ok());
        // Plain http to a name is still refused, and other private ranges stay blocked.
        assert!(
            on.vet("http://localhost:9/", &["localhost".to_string()])
                .is_err()
        );
        assert!(
            on.vet("http://10.0.0.1:9/", &["10.0.0.1".to_string()])
                .is_err()
        );
        assert!(
            on.vet("http://169.254.169.254/", &["169.254.169.254".to_string()])
                .is_err()
        );
    }

    fn local() -> Client {
        Client::new(ClientConfig {
            allow_loopback: true,
            timeout: Duration::from_secs(5),
            ..ClientConfig::default()
        })
    }

    #[test]
    fn a_call_with_its_own_limit_gives_up_at_that_limit_and_never_waits_longer_than_the_client() {
        // A server that takes its time: the one limit is the caller's, the other the client's.
        let s = serve(|_| {
            std::thread::sleep(Duration::from_millis(2500));
            ok("{}")
        });
        let allowed = vec!["127.0.0.1".to_string()];
        let url = format!("http://127.0.0.1:{}/slow", s.port);
        let req = || Request {
            method: "GET",
            url: &url,
            headers: vec![],
            body: None,
            allowed_hosts: &allowed,
        };
        let began = std::time::Instant::now();
        let r = local().send_within(req(), Duration::from_millis(300));
        assert!(matches!(r, Err(NetError::Timeout)), "{r:?}");
        assert!(
            began.elapsed() < Duration::from_millis(2000),
            "gave up at its own limit, not the client's five seconds: {:?}",
            began.elapsed()
        );
        // A caller cannot ask for more than the client allows.
        let short = Client::new(ClientConfig {
            allow_loopback: true,
            timeout: Duration::from_millis(300),
            ..ClientConfig::default()
        });
        let began = std::time::Instant::now();
        let r = short.send_within(req(), Duration::from_secs(30));
        assert!(matches!(r, Err(NetError::Timeout)), "{r:?}");
        assert!(began.elapsed() < Duration::from_millis(2000));
    }

    #[test]
    fn a_304_is_an_answer_not_a_redirect() {
        let s = serve(|_| {
            "HTTP/1.1 304 Not Modified\r\netag: \"v1\"\r\nconnection: close\r\n\r\n".into()
        });
        let c = local();
        let allowed = vec!["127.0.0.1".to_string()];
        let r = c
            .send(Request {
                method: "GET",
                url: &format!("http://127.0.0.1:{}/photo", s.port),
                headers: vec![("if-none-match".into(), "\"v1\"".into())],
                body: None,
                allowed_hosts: &allowed,
            })
            .unwrap();
        assert_eq!((r.status, r.header("etag")), (304, Some("\"v1\"")));
        assert!(r.body.is_empty());
    }

    #[test]
    fn sends_and_reads_a_response_and_never_follows_redirects() {
        let s = serve(|req| {
            if req.starts_with("POST /redirect") {
                "HTTP/1.1 302 Found\r\nlocation: http://169.254.169.254/latest\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into()
            } else {
                ok("{\"ok\":true}")
            }
        });
        let c = local();
        let allowed = vec!["127.0.0.1".to_string()];
        let r = c
            .send(Request {
                method: "POST",
                url: &format!("http://127.0.0.1:{}/hook?token=abc", s.port),
                headers: vec![("content-type".into(), "application/json".into())],
                body: Some(b"{\"a\":1}".to_vec()),
                allowed_hosts: &allowed,
            })
            .unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &b"{\"ok\":true}"[..]));
        let seen = s.requests.lock().unwrap()[0].clone();
        assert!(seen.contains("obop-connectors/") && seen.ends_with("{\"a\":1}"));
        let e = c
            .send(Request {
                method: "POST",
                url: &format!("http://127.0.0.1:{}/redirect", s.port),
                headers: vec![],
                body: Some(vec![]),
                allowed_hosts: &allowed,
            })
            .unwrap_err();
        assert_eq!(e, NetError::Redirect(302));
        assert_eq!(
            s.requests.lock().unwrap().len(),
            2,
            "the redirect target was never contacted"
        );
    }

    #[test]
    fn size_caps_and_header_injection() {
        let big = "x".repeat(5000);
        let s = serve(move |_| ok(&big));
        let c = Client::new(ClientConfig {
            allow_loopback: true,
            max_response: 1000,
            max_request: 10,
            ..ClientConfig::default()
        });
        let allowed = vec!["127.0.0.1".to_string()];
        let url = format!("http://127.0.0.1:{}/", s.port);
        let e = c
            .send(Request {
                method: "GET",
                url: &url,
                headers: vec![],
                body: None,
                allowed_hosts: &allowed,
            })
            .unwrap_err();
        assert!(matches!(e, NetError::TooLarge(_)), "{e:?}");
        let e = c
            .send(Request {
                method: "POST",
                url: &url,
                headers: vec![],
                body: Some(vec![0; 11]),
                allowed_hosts: &allowed,
            })
            .unwrap_err();
        assert!(matches!(e, NetError::TooLarge(_)));
        let e = c
            .send(Request {
                method: "GET",
                url: &url,
                headers: vec![("x".into(), "a\r\nb: c".into())],
                body: None,
                allowed_hosts: &allowed,
            })
            .unwrap_err();
        assert!(matches!(e, NetError::BadUrl(_)));
    }

    /// 100,000 bytes of `x` in 132 bytes of gzip.
    fn gzipped() -> Vec<u8> {
        let mut b = vec![
            0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0xff, 0xed, 0xc1, 0x31, 0x01,
            0x00, 0x00, 0x00, 0xc2, 0xa0, 0xda, 0x8b, 0x6f, 0x0d, 0x0f, 0xa0,
        ];
        b.resize(121, 0);
        b.extend([
            0x80, 0x57, 0x03, 0x71, 0x11, 0x07, 0xfe, 0xa0, 0x86, 0x01, 0x00,
        ]);
        b
    }

    #[test]
    fn a_compressed_answer_is_capped_by_the_size_it_unpacks_to() {
        let s = serve_bytes(|_| {
            let body = gzipped();
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-encoding: gzip\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            [head.into_bytes(), body].concat()
        });
        let capped = |max_response: usize| {
            Client::new(ClientConfig {
                allow_loopback: true,
                max_response,
                ..ClientConfig::default()
            })
        };
        let allowed = vec!["127.0.0.1".to_string()];
        let url = format!("http://127.0.0.1:{}/", s.port);
        let get = || Request {
            method: "GET",
            url: &url,
            headers: vec![],
            body: None,
            allowed_hosts: &allowed,
        };
        // The 132 bytes that arrive are under the cap, what they unpack to is not.
        for max in [1000, 99_999] {
            let r = capped(max).send(get()).map(|r| r.body.len());
            assert_eq!(r, Err(NetError::TooLarge("the response")), "cap {max}");
        }
        let limits = CallLimits {
            max_response: Some(1000),
            ..CallLimits::default()
        };
        let r = capped(200_000)
            .send_with(get(), limits)
            .map(|r| r.body.len());
        assert_eq!(r, Err(NetError::TooLarge("the response")));
        // Under the cap it is unpacked as before.
        let r = capped(100_000).send(get()).unwrap();
        assert_eq!(r.body, vec![b'x'; 100_000]);
    }

    #[test]
    fn errors_never_contain_the_url_query_or_secrets() {
        let c = local();
        let allowed = vec!["127.0.0.1".to_string()];
        // Nothing listens on port 1.
        let e = c
            .send(Request {
                method: "GET",
                url: "http://127.0.0.1:1/path?token=SECRET123",
                headers: vec![("authorization".into(), "Bearer SECRET456".into())],
                body: None,
                allowed_hosts: &allowed,
            })
            .unwrap_err();
        let text = format!("{e} {e:?}");
        assert!(!text.contains("SECRET"), "{text}");
    }

    #[test]
    fn host_patterns() {
        assert!(host_matches("a.example.com", "*.example.com"));
        assert!(!host_matches("example.com", "*.example.com"));
        assert!(!host_matches("badexample.com", "*.example.com"));
        assert!(host_matches("EXAMPLE.com", "example.COM"));
        assert!(!host_matches("x", ""));
    }

    /// N7: a resolver that hangs holds a caller for the deadline only, and at most `cap` threads.
    #[test]
    fn a_hanging_resolver_is_given_up_at_the_deadline_and_capped() {
        struct Hang(std::sync::mpsc::Receiver<()>);
        // The receiver is behind a mutex so the double is Sync; it returns when the test lets it.
        struct Gate(Mutex<Hang>);
        impl Lookup for Gate {
            fn lookup(&self, _: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
                let _ = self
                    .0
                    .lock()
                    .unwrap()
                    .0
                    .recv_timeout(Duration::from_secs(10));
                Ok(vec![SocketAddr::from(([93, 184, 216, 34], port))])
            }
        }
        let (release, rx) = std::sync::mpsc::channel::<()>();
        let b = BoundedLookup::new(
            Arc::new(Gate(Mutex::new(Hang(rx)))),
            Duration::from_millis(100),
            2,
        );
        let t = std::time::Instant::now();
        assert!(b.lookup("hangs.example", 443).is_err());
        assert!(b.lookup("hangs.example", 443).is_err());
        assert!(
            t.elapsed() < Duration::from_secs(2),
            "each caller waits the deadline only"
        );
        assert_eq!(b.in_flight(), 2, "both lookups still hold their thread");
        // The third is refused at once: the cap, not another thread.
        let t = std::time::Instant::now();
        let e = b.lookup("hangs.example", 443).unwrap_err();
        assert!(t.elapsed() < Duration::from_millis(50), "{e}");
        assert!(e.to_string().contains("too many"), "{e}");
        // The resolver comes back: the places are free again and a quick answer goes through.
        drop(release);
        let t = std::time::Instant::now();
        while b.in_flight() > 0 && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(b.in_flight(), 0);
        let one = vec![SocketAddr::from(([93, 184, 216, 34], 443))];
        let fake = Fake(Mutex::new(vec![one]), Mutex::new(0));
        let quick = BoundedLookup::new(Arc::new(fake), Duration::from_secs(1), 1);
        assert!(quick.lookup("example.com", 443).is_ok());
        assert_eq!(quick.in_flight(), 0);
    }

    /// N7: every outbound client of the server resolves under the limits, not the bare resolver.
    #[test]
    fn a_new_client_resolves_under_the_deadline_and_the_cap() {
        let c = Client::new(ClientConfig::default());
        assert_eq!(
            c.lookup_limits(),
            Some((BoundedLookup::DEADLINE, BoundedLookup::CAP))
        );
        assert_eq!(BoundedLookup::DEADLINE, Duration::from_secs(5));
        assert_eq!(BoundedLookup::CAP, 16);
    }
}
