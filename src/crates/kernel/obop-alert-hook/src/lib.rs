//! Tells one address of the operator's that something needs a look (D116, PROPOSED).
//!
//! The address is a webhook that takes `{"text": "..."}` as JSON, as the incoming webhooks of
//! chat programs do. Everything about it is bounded:
//!
//! - What is sent is a `&'static str`, a sentence that stands in the source code. No name, address,
//!   id or text of another service can be in it: none of them is known when the program is built.
//!   The details are in the log of the server, which the sentence points at.
//! - One sentence is sent at most once in [`QUIET`], counted in the database for all processes of
//!   the server and in each process as well, so neither a database that does not answer nor
//!   somebody who provokes the same refusal all day floods the address.
//! - A thread of its own sends it, so nothing waits for the address, through the one hardened
//!   client (`obop_outbound`): https, the host of the address and no other, public addresses only,
//!   no redirect, limits on time and size.
//! - Whoever has the address can write to it, so it is treated as a secret: no error, log line or
//!   debug text of this crate has more of it than its host.

use obop_outbound::net::{Client, ClientConfig, Request};
use obop_storage::{Backend, limit};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The time in which one sentence is sent at most once.
pub const QUIET: Duration = Duration::from_secs(3600);

/// The waits before the second and the third try to deliver a sentence.
const PAUSES: [Duration; 2] = [Duration::from_secs(10), Duration::from_secs(60)];

/// The address, and what was sent to it.
pub struct Hook {
    client: Client,
    url: String,
    hosts: [String; 1],
    from: &'static str,
    pauses: Vec<Duration>,
    sent: Mutex<HashMap<&'static str, Instant>>,
}

impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hook")
            .field("host", &self.hosts[0])
            .finish_non_exhaustive()
    }
}

impl Hook {
    /// The webhook at `url`, for the sentences of `from` (it stands before each one). `url` is
    /// https; plain http is taken only for a literal loopback address (a stand-in on this
    /// machine). The error says what is wrong with the address and not what it is.
    pub fn new(url: &str, from: &'static str) -> Result<Hook, String> {
        let loopback = url.starts_with("http://127.0.0.1:") || url.starts_with("http://[::1]:");
        let client = Client::new(ClientConfig {
            allow_loopback: loopback,
            max_response: 64 * 1024,
            ..ClientConfig::default()
        });
        // Every host for the look at its shape; from here on only its own.
        let host = match client.check_shape(url, &["*".into()]) {
            Ok((_, host)) => host,
            Err(obop_outbound::net::NetError::HostNotAllowed(host)) => host,
            Err(e) => return Err(e.to_string()),
        };
        Ok(Hook {
            client,
            url: url.to_string(),
            hosts: [host],
            from,
            pauses: PAUSES.to_vec(),
            sent: Mutex::default(),
        })
    }

    /// The host of the address, which may be shown (the rest of the address may not).
    pub fn host(&self) -> &str {
        &self.hosts[0]
    }

    /// Wait this long before the second try and each one after it. For tests.
    pub fn with_pauses(mut self, pauses: &[Duration]) -> Hook {
        self.pauses = pauses.to_vec();
        self
    }

    /// Send `what`, unless it was sent within [`QUIET`] by any process that shares `shared`.
    /// Returns at once: a thread sends it. One that cannot be delivered after three tries is
    /// given up with a line in the log, and the same sentence may be sent again right away.
    pub fn tell(self: &Arc<Self>, shared: &Arc<dyn Backend>, what: &'static str) {
        {
            let mut sent = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
            if sent.get(what).is_some_and(|t| t.elapsed() < QUIET) {
                return;
            }
            sent.insert(what, Instant::now());
        }
        let (me, shared) = (self.clone(), shared.clone());
        let spawned = std::thread::Builder::new()
            .name("obop-alert".into())
            .spawn(move || {
                let key = format!("alert-hook:{what}");
                if limit::hit(&*shared, &key, 1, QUIET.as_millis() as u64).is_err() {
                    // Another process has sent it.
                    return;
                }
                if let Err(e) = me.deliver(what) {
                    eprintln!(
                        "alert-hook: an alert could not be delivered ({e}); it is in this log only"
                    );
                    let _ = shared.counter_reset(&key);
                    me.let_go(what);
                }
            });
        if spawned.is_err() {
            self.let_go(what);
        }
    }

    fn let_go(&self, what: &'static str) {
        self.sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(what);
    }

    fn deliver(&self, what: &'static str) -> Result<(), String> {
        let mut last = self.send(what);
        for pause in &self.pauses {
            if last.is_ok() {
                break;
            }
            std::thread::sleep(*pause);
            last = self.send(what);
        }
        last
    }

    fn send(&self, what: &'static str) -> Result<(), String> {
        let body = serde_json::json!({
            "text": format!("{}: {what} The details are in its log.", self.from)
        });
        let answer = self
            .client
            .send(Request {
                method: "POST",
                url: &self.url,
                headers: vec![("content-type".into(), "application/json".into())],
                body: Some(body.to_string().into_bytes()),
                allowed_hosts: &self.hosts,
            })
            .map_err(|e| e.to_string())?;
        match answer.status {
            200..=299 => Ok(()),
            s => Err(format!("the address answered {s}")),
        }
    }
}
