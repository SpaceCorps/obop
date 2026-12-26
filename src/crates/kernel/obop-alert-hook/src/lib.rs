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
//! - What is raised again in that time is not lost: it is sent once more when the time is over
//!   ([`Hook::tell_what_was_held_back`]). A restart forgets it; the log has every one.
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

/// How long a process may take for its tries (three of at most 25 seconds and the waits between
/// them) before another one may send the sentence: one that was stopped in the middle must not
/// silence it for the whole of [`QUIET`].
const TRIES: Duration = Duration::from_secs(180);

/// The address, and what was sent to it.
pub struct Hook {
    client: Client,
    url: String,
    hosts: [String; 1],
    from: &'static str,
    pauses: Vec<Duration>,
    quiet: Duration,
    sent: Mutex<HashMap<&'static str, Said>>,
}

/// A sentence that this process sent, or knows that another one has sent.
#[derive(Clone, Copy)]
struct Said {
    /// Until when it is not sent again.
    until: Instant,
    /// It was raised in the meantime, and is owed once more after that.
    again: bool,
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
            quiet: QUIET,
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

    /// Send the same sentence again after this long and not after [`QUIET`]. For tests.
    pub fn with_quiet(mut self, quiet: Duration) -> Hook {
        self.quiet = quiet;
        self
    }

    /// Send `what`, unless it was sent within [`QUIET`] by any process that shares `shared`: it is
    /// then sent when that time is over (`tell_what_was_held_back`). Returns at once: a thread
    /// sends it. One that cannot be delivered after three tries is given up with a line in the
    /// log, and the same sentence may be sent again right away.
    pub fn tell(self: &Arc<Self>, shared: &Arc<dyn Backend>, what: &'static str) {
        self.say(shared, what, true);
    }

    /// As `tell`, for a sentence that is worth nothing later: one that was sent within [`QUIET`]
    /// is not sent again.
    pub fn mention(self: &Arc<Self>, shared: &Arc<dyn Backend>, what: &'static str) {
        self.say(shared, what, false);
    }

    /// Send what was raised again while it was not to be sent, now that it may be. For the server
    /// to call every few minutes.
    pub fn tell_what_was_held_back(self: &Arc<Self>, shared: &Arc<dyn Backend>) {
        let now = Instant::now();
        let owed: Vec<&'static str> = self
            .said()
            .iter()
            .filter(|(_, s)| s.again && s.until <= now)
            .map(|(what, _)| *what)
            .collect();
        for what in owed {
            self.tell(shared, what);
        }
    }

    fn said(&self) -> std::sync::MutexGuard<'_, HashMap<&'static str, Said>> {
        self.sent.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn say(self: &Arc<Self>, shared: &Arc<dyn Backend>, what: &'static str, later: bool) {
        {
            let mut said = self.said();
            let now = Instant::now();
            if let Some(s) = said.get_mut(what)
                && s.until > now
            {
                s.again |= later;
                return;
            }
            let until = now + self.quiet;
            let again = false;
            said.insert(what, Said { until, again });
        }
        let (me, shared) = (self.clone(), shared.clone());
        let spawned = std::thread::Builder::new()
            .name("obop-alert".into())
            .spawn(move || me.send_once(&*shared, what, later));
        if spawned.is_err() {
            self.not_sent(what);
        }
    }

    /// Deliver `what`, unless another process has it. The counter in the database lives for the
    /// tries at first, and for the whole quiet time once the sentence has arrived.
    fn send_once(&self, shared: &dyn Backend, what: &'static str, later: bool) {
        let key = self.key(what);
        let ms = |d: Duration| d.as_millis() as u64;
        if let Err(left) = limit::hit(shared, &key, 1, ms(TRIES.min(self.quiet))) {
            // Another process sends it or has sent it: this one is quiet for what is left of that
            // time and not for a time of its own.
            if let Some(s) = self.said().get_mut(what) {
                s.until = Instant::now() + Duration::from_secs(left).min(self.quiet);
                s.again |= later;
            }
            if later {
                eprintln!(
                    "alert-hook: an alert was held back, because the same sentence was sent less than an hour ago; it is sent when the hour is over"
                );
            }
            return;
        }
        match self.deliver(what) {
            Ok(()) => {
                let _ = shared.counter_add(&key, ms(self.quiet), true);
            }
            Err(e) => {
                eprintln!(
                    "alert-hook: an alert could not be delivered ({e}); it is in this log only"
                );
                let _ = shared.counter_reset(&key);
                self.not_sent(what);
            }
        }
    }

    /// The name of the counter of `what` for this address. An address that was changed is another
    /// one that nobody has told anything yet. The address is not in it: a hash of 64 bits says
    /// whether it is the same and nothing else.
    fn key(&self, what: &str) -> String {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        self.url.hash(&mut h);
        format!("alert-hook:{:016x}:{what}", h.finish())
    }

    /// `what` did not arrive: it may be sent again right away. When it was raised a second time
    /// during the tries it is still owed.
    fn not_sent(&self, what: &'static str) {
        let mut said = self.said();
        match said.get_mut(what) {
            Some(s) if s.again => s.until = Instant::now(),
            _ => {
                said.remove(what);
            }
        }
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
