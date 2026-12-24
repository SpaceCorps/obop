//! The engines wired together over the dispatcher and the store.
//!
//! `Runtime` is what the `connectors` module, the HTTP routes and the CLI call. Every method
//! returns messages that are safe to show: no credential, token, URL query or payload is ever put
//! in an error.

use obop_commands::{CallError, Dispatcher, Principal, PrincipalKind, Surface, Value, Vault};
use obop_storage::fault::Fault;
use obop_storage::{Backend, Fields};
use serde_json::{Map, Value as J, json};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use crate::catalog::{Engine, Provider, providers};
use crate::egress::{Egress, Refusal};
use crate::ingress::{Ingress, Item, Outcome};
use crate::model::*;
use crate::net::{Client, ClientConfig, NetError, OUTBOUND_ENV, Outbound, Request};
use crate::oauth::{self, OAuthConfig, Tokens};
use crate::queue::{Job, Queue, Requeued};
use crate::secretbox::SecretBox;
use crate::util::{iso, now, obj_of, parse_iso, path, random_hex, str_of};
use crate::webhook::{self, Scheme, Seen, VerifyError};

#[derive(Debug, Clone, Default)]
pub struct Config {
    /// The public origin of the instance (`OBOP_PUBLIC_URL`), for webhook addresses and the
    /// OAuth redirect.
    pub public_url: Option<String>,
    /// Allow plain http to a literal loopback host (`OBOP_CONNECTORS_ALLOW_LOOPBACK=1`): tests
    /// and local development only.
    pub allow_loopback: bool,
    /// Whether the instance may call out (`OBOP_CONNECTORS_OUTBOUND`, D117): not in a free trial.
    pub outbound: Outbound,
}

impl Config {
    pub fn from_env() -> Self {
        Self::from_vars(|name| std::env::var(name).ok())
    }

    /// [`Config::from_env`] with the environment passed in, so that a test can try the read
    /// without the environment of its process. The spelling of the loopback setting is read by
    /// `obop_types::loopback_allowed`, which the Microsoft sign-in uses too.
    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            public_url: get("OBOP_PUBLIC_URL")
                .map(|s| s.trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty()),
            allow_loopback: obop_types::loopback_allowed(
                get(obop_types::ALLOW_LOOPBACK_ENV).as_deref(),
            ),
            outbound: Outbound::parse(get(OUTBOUND_ENV).as_deref()),
        }
    }
}

/// Why an inbound webhook was not accepted; the HTTP layer maps each to a status.
#[derive(Debug, PartialEq, Eq)]
pub enum HookError {
    NotFound,
    TooLarge,
    /// Signature, timestamp or replay: all look the same to the sender.
    Unauthorised,
    Refused(String),
    Rejected(String),
    /// The store was busy or unreachable: nothing was taken, the sender should retry (D74).
    Busy,
}

pub struct Runtime {
    pub backend: Arc<dyn Backend>,
    /// Weak (U41): the dispatcher holds this runtime through the handlers it registers, so a
    /// strong reference here would be a cycle that keeps both, and the store, alive for ever.
    dispatcher: Weak<Dispatcher>,
    pub secrets: SecretBox,
    pub egress: Arc<Egress>,
    pub ingress: Ingress,
    pub client: Client,
    pub queue: Queue,
    pub cfg: Config,
    providers: Vec<Provider>,
    /// One mutex per connection for the renewal of an app-only token (D101, N2).
    pub(crate) renewals: crate::app_only::Renewals,
    /// The worker thread of [`Runtime::start`] runs in this process: it finishes erasures and
    /// delivers events, so a call that erases a party leaves the work to it.
    started: AtomicBool,
    /// The assistant's model service, told once by the app ([`Runtime::describe_assistant`]).
    assistant: std::sync::OnceLock<crate::assistant::Source>,
}

/// Why an OAuth flow of a revoked connection stores nothing.
const REVOKED: &str = "the connection was revoked; start a new one";

/// The key prefix of the notes that an erasure is owed.
const ERASURE_OWED: &str = "connectors.erase:";

/// Purposes the sealed values are bound to (see `secretbox`).
pub const PURPOSE_CREDENTIALS: &str = "connection-credentials";
pub const PURPOSE_OAUTH: &str = "connection-oauth-tokens";
pub const PURPOSE_CLIENT: &str = "provider-oauth-client";

fn j(v: &Value) -> J {
    v.to_json()
}

impl Runtime {
    pub fn new(
        backend: Arc<dyn Backend>,
        dispatcher: Arc<Dispatcher>,
        secrets: SecretBox,
        cfg: Config,
    ) -> Arc<Self> {
        Self::with_providers(backend, dispatcher, secrets, cfg, providers(), None)
    }

    /// As `new`, with the providers that a build contributes added to the catalogue (D101). A
    /// provider that breaks the rules of [`crate::catalog::validate_contributed`] (an id that a
    /// core provider has, an engine other than `native`, a wildcard host, a class it may not
    /// have) is an error that names it, and no runtime is made: a build that carries a mistake
    /// does not start.
    pub fn with_extra_providers(
        backend: Arc<dyn Backend>,
        dispatcher: Arc<Dispatcher>,
        secrets: SecretBox,
        cfg: Config,
        extra: Vec<Provider>,
    ) -> Result<Arc<Self>, String> {
        let all = crate::catalog::with_contributed(extra).map_err(|e| e.to_string())?;
        Ok(Self::with_providers(
            backend, dispatcher, secrets, cfg, all, None,
        ))
    }

    /// As `new`, with a different catalogue and name resolution (tests).
    pub fn with_providers(
        backend: Arc<dyn Backend>,
        dispatcher: Arc<Dispatcher>,
        secrets: SecretBox,
        cfg: Config,
        providers: Vec<Provider>,
        client: Option<Client>,
    ) -> Arc<Self> {
        let client = client.unwrap_or_else(|| {
            let client = Client::new(ClientConfig {
                outbound: cfg.outbound,
                allow_loopback: cfg.allow_loopback,
                timeout: Duration::from_secs(20),
                ..ClientConfig::default()
            });
            // The operator's allow-list is read now, and again at every send while it could not be
            // (a database that is away while the process starts must not leave it lifted).
            let source = backend.clone();
            client.follow_instance_hosts(Arc::new(move || {
                InstancePolicy::try_load(&*source).map(|p| p.hosts)
            }));
            client
        });
        // The gate asks what the client was made with, so the two cannot disagree (D117).
        let egress = Arc::new(
            Egress::new(
                backend.clone(),
                secrets.clone(),
                Arc::new(crate::egress::WeakCatalog(Arc::downgrade(&dispatcher))),
            )
            .with_outbound(client.config().outbound),
        );
        let queue = Queue::new(backend.clone(), secrets.clone());
        Arc::new(Self {
            ingress: Ingress::new(backend.clone(), egress.clone(), Arc::downgrade(&dispatcher)),
            backend,
            dispatcher: Arc::downgrade(&dispatcher),
            secrets,
            egress,
            client,
            queue,
            cfg,
            providers,
            renewals: Default::default(),
            started: AtomicBool::new(false),
            assistant: Default::default(),
        })
    }

    // ---- lookups --------------------------------------------------------------------------

    /// Say how to ask for the assistant's model service (D117). The app does it once; a later call
    /// changes nothing.
    pub fn describe_assistant(&self, source: crate::assistant::Source) {
        let _ = self.assistant.set(source);
    }

    /// The assistant's model service, while the server is set to one.
    pub fn assistant(&self) -> Option<crate::assistant::Service> {
        self.assistant.get().and_then(|ask| ask())
    }

    pub fn providers(&self) -> &[Provider] {
        &self.providers
    }

    pub fn provider(&self, id: &str) -> Option<Provider> {
        self.providers.iter().find(|p| p.id == id).cloned()
    }

    pub fn connection(&self, id: &str) -> Result<(Connection, Provider), String> {
        let c = Connection::load(&*self.backend, id)?;
        let p = self
            .provider(&c.provider)
            .ok_or_else(|| format!("unknown provider {}", c.provider))?;
        Ok((c, p))
    }

    /// The credentials of a connection, opened. Never log or return the result.
    pub fn credentials(&self, c: &Connection) -> Result<Map<String, J>, String> {
        if c.credentials.is_empty() {
            return Ok(Map::new());
        }
        let text = self.secrets.open(PURPOSE_CREDENTIALS, &c.credentials)?;
        match serde_json::from_str::<J>(&text) {
            Ok(J::Object(o)) => Ok(o),
            _ => Err("stored credentials are malformed".into()),
        }
    }

    /// The groups the connection may use: what its owner held when they last changed it, narrowed
    /// to what the owner holds now when the owner is a known user.
    ///
    /// Fails closed (D74): when the owner cannot be looked up, the connection holds no groups
    /// (what it held when it was saved may be more than the owner holds now), and the flow that
    /// asked is refused. Callers that can say "try later" ask [`Runtime::try_owner_groups`] first.
    pub fn owner_groups(&self, c: &Connection) -> Vec<String> {
        self.try_owner_groups(c).unwrap_or_default()
    }

    /// As [`Runtime::owner_groups`], but a lookup the store refused is an error ("later"), not
    /// an answer.
    pub fn try_owner_groups(&self, c: &Connection) -> Result<Vec<String>, String> {
        let now_groups: Option<Vec<String>> =
            self.backend.get("auth_user", &c.owner_user)?.map(|u| {
                u.get("groups")
                    .and_then(J::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default()
            });
        Ok(match now_groups {
            // A deleted or demoted owner narrows the connection; platform.admin keeps its meaning.
            Some(now_groups) => c
                .owner_groups
                .iter()
                .filter(|g| now_groups.contains(g))
                .cloned()
                .collect(),
            None => c.owner_groups.clone(),
        })
    }

    fn groups_for(&self, c: &Connection, model: &str) -> (Vec<String>, Vec<String>) {
        let held = self.owner_groups(c);
        // What a connector may use: the groups of this one model (read, write and its actions).
        let scopes = self
            .dispatcher
            .upgrade()
            .and_then(|d| d.model_def(model))
            .map(|d| {
                let mut g = vec![d.read_group.to_string(), d.write_group.to_string()];
                g.extend(d.commands.iter().map(|c| c.permission_group.to_string()));
                g.sort();
                g.dedup();
                g
            })
            .unwrap_or_default();
        (held, scopes)
    }

    /// The principal that reads for an outbound flow: the owner's groups, scoped to the model's
    /// read group, so a connection can read nothing its owner could not.
    pub fn reader(&self, c: &Connection, model: &str) -> Principal {
        let (held, _) = self.groups_for(c, model);
        self.reader_for(&c.id, &held, model)
    }

    /// A reading principal for `groups`, scoped to the read group of `model` and to the read
    /// groups of the parents its `[model.access] via` rule reads (a `sign_link` is visible through
    /// its request and that request through its Document, D58), with the `see_all` groups of each:
    /// without them no record behind such a rule could be read. The owner must still hold each
    /// group, so nothing more is readable than the owner could read.
    pub fn reader_for(&self, id: &str, groups: &[String], model: &str) -> Principal {
        let mut scopes: Vec<&str> = Vec::new();
        // Without a dispatcher (the server is going away) the principal is scoped to nothing.
        let disp = self.dispatcher.upgrade();
        let mut next = disp.as_ref().and_then(|x| x.model_def(model));
        // The access rule follows at most four parents (`engine::access::MAX_HOPS`).
        for _ in 0..=4 {
            let Some(d) = next.take() else { break };
            let see_all = d
                .access
                .as_ref()
                .map(|a| a.see_all.clone())
                .unwrap_or_default();
            for g in std::iter::once(d.read_group).chain(see_all) {
                if !scopes.contains(&g) {
                    scopes.push(g);
                }
            }
            next = d
                .access
                .as_ref()
                .and_then(|a| a.via)
                .and_then(|f| d.fields.iter().find(|x| x.name == f))
                .and_then(|x| x.kind.target())
                .and_then(|t| disp.as_ref().and_then(|x| x.model_def(t)));
        }
        let refs: Vec<&str> = groups.iter().map(String::as_str).collect();
        let mut p = Principal::agent(&format!("connector:{id}"), &refs, &scopes);
        p.kind = PrincipalKind::User;
        p
    }

    /// The connector principal of inbound flows: agent kind, owner's groups, scoped to the
    /// model's groups. An action that needs approval stays a proposal.
    pub fn connector_principal(&self, c: &Connection, model: &str) -> Principal {
        let (held, scopes) = self.groups_for(c, model);
        let refs: Vec<&str> = held.iter().map(String::as_str).collect();
        let scopes: Vec<&str> = scopes.iter().map(String::as_str).collect();
        Principal::agent(&format!("connector:{}", c.id), &refs, &scopes)
    }

    /// Rows of `model` as the connection's owner may read them (secrets withheld), each with its
    /// `id`. `ids` limits the read to those records.
    pub fn read_rows(
        &self,
        c: &Connection,
        model: &str,
        ids: Option<&[String]>,
    ) -> Result<Vec<Map<String, J>>, String> {
        // "Later" when the owner cannot be looked up, not "the owner may not read": and the groups
        // that were just looked up are the ones that read (a second, lenient lookup that is
        // refused would read as "no groups" and as a refusal of the owner).
        let held = self.try_owner_groups(c)?;
        let p = self.reader_for(&c.id, &held, model);
        // A read the store refused is "later" as well, whatever the call wrapped it in.
        let refused = |e: CallError| match e {
            CallError::Handler(m) if Fault::is_transient(&m) => m,
            _ => format!("the owner of this connection may not read {model}"),
        };
        let d = self.dispatcher()?;
        let mut out = Vec::new();
        let mut v = Vault::new();
        match ids {
            Some(ids) => {
                for id in ids.iter().take(MAX_ROWS_PER_FLOW) {
                    let r = d
                        .call(
                            Surface::Rest,
                            &p,
                            &mut v,
                            &format!("{model}.get"),
                            &Value::map([("id", Value::text(id))]),
                        )
                        .map_err(refused)?;
                    if let J::Object(o) = j(&r.value) {
                        out.push(o);
                    }
                }
            }
            None => {
                let input = Value::map([("limit", Value::Int(MAX_ROWS_PER_FLOW as i64))]);
                let r = d
                    .call(Surface::Rest, &p, &mut v, &format!("{model}.list"), &input)
                    .map_err(refused)?;
                if let J::Array(a) = j(&r.value) {
                    out.extend(a.into_iter().filter_map(|x| x.as_object().cloned()));
                }
            }
        }
        Ok(out)
    }

    /// The dispatcher, while the application that made this runtime is alive (U41). A call after
    /// it is gone is refused: the server is shutting down.
    pub fn dispatcher(&self) -> Result<Arc<Dispatcher>, String> {
        self.dispatcher
            .upgrade()
            .ok_or_else(|| "the server is shutting down; try again".to_string())
    }

    /// Seal a credentials object for storage.
    pub fn seal_credentials(&self, creds: &Map<String, J>) -> String {
        self.secrets
            .seal(PURPOSE_CREDENTIALS, &J::Object(creds.clone()).to_string())
    }

    pub fn seal_client_secret(&self, secret: &str) -> String {
        self.secrets.seal(PURPOSE_CLIENT, secret)
    }

    /// The processing register rows (Article 30 support).
    pub fn register_rows(&self) -> Vec<Map<String, J>> {
        let mut rows = crate::register::rows(&*self.backend, &self.egress, &|id| self.provider(id));
        // The assistant has no connection: its entry stands beside theirs (D117).
        if let (Some(s), Some(p)) = (self.assistant(), self.provider(crate::assistant::PROVIDER)) {
            let (name, country, purpose) = (p.legal_name, p.country, p.purpose);
            rows.push(crate::assistant::register_row(
                &*self.backend,
                &s,
                name,
                country,
                purpose,
            ));
        }
        rows
    }

    // ---- runs -----------------------------------------------------------------------------

    fn start_run(&self, c: &Connection, direction: &str, kind: &str) -> String {
        let id = uuid::Uuid::now_v7().to_string();
        if let Err(e) = self.record_run_start(&id, c, direction, kind) {
            eprintln!("connectors: a run could not be recorded: {e}");
        }
        id
    }

    /// As [`Runtime::start_run`], for a run that sends records out: one that cannot be recorded
    /// does not start, so that nothing leaves without a trace (D74).
    pub(crate) fn try_start_run(
        &self,
        c: &Connection,
        direction: &str,
        kind: &str,
    ) -> Result<String, String> {
        let id = uuid::Uuid::now_v7().to_string();
        self.record_run_start(&id, c, direction, kind)?;
        Ok(id)
    }

    fn record_run_start(
        &self,
        id: &str,
        c: &Connection,
        direction: &str,
        kind: &str,
    ) -> Result<(), String> {
        let f = json!({
            "connection": c.id, "owner_user": c.owner_user, "direction": direction, "kind": kind,
            "started_at": iso(now()), "finished_at": "", "status": "running",
            "records": 0, "rejected": 0, "proposed": 0, "error_summary": "",
        });
        // The record of a run is not lost to a busy moment: a few more tries, then it is reported.
        obop_storage::fault::patiently(4, Duration::from_millis(250), || {
            self.backend
                .insert(SYNC_RUN, id, f.as_object().expect("object"))
        })
    }

    /// Take back a run that was started for a session that then did not open (its log row could
    /// not be written). A run that cannot be taken back is closed as `retrying` with the reason,
    /// so it never stays `running` and never counts as a failure.
    pub(crate) fn discard_run(&self, id: &str) {
        let gone = obop_storage::fault::patiently(4, Duration::from_millis(250), || {
            obop_storage::fault::bookkeeping(|| self.backend.delete(SYNC_RUN, id))
        });
        if gone.is_err() {
            self.finish_run(
                id,
                "retrying",
                0,
                0,
                0,
                "the session could not be recorded and did not start",
            );
        }
    }

    pub(crate) fn finish_run(
        &self,
        id: &str,
        status: &str,
        records: usize,
        rejected: usize,
        proposed: usize,
        error: &str,
    ) {
        let f = json!({
            "finished_at": iso(now()), "status": status, "records": records,
            "rejected": rejected, "proposed": proposed,
            "error_summary": error.chars().take(300).collect::<String>(),
        });
        // A run that stays "running" for ever because its last update met a busy store would hide
        // the failure it is about: a few more tries (the write rests on the run this request
        // started, so it is allowed after an earlier refusal), then it is reported, and a request
        // that delivered records and cannot say so is a partial one (D74).
        if let Err(e) = obop_storage::fault::patiently(4, Duration::from_millis(250), || {
            obop_storage::fault::allow(|| {
                self.backend
                    .update(SYNC_RUN, id, f.as_object().expect("object"))
            })
        }) {
            eprintln!("connectors: the end of a run could not be recorded: {e}");
            obop_storage::fault::mark_partial();
        }
        // The connection shows its last run and its last error.
        if let Ok(Some(run)) = self.backend.get(SYNC_RUN, id) {
            let conn = str_of(&run, "connection").to_string();
            let mut p = Fields::new();
            p.insert("last_sync_at".into(), iso(now()).into());
            p.insert(
                "last_error".into(),
                if status == "failed" || status == "dead_letter" {
                    error.chars().take(200).collect::<String>()
                } else {
                    String::new()
                }
                .into(),
            );
            let _ = self.backend.update(CONNECTION, &conn, &p);
            self.maybe_error(&conn);
        }
    }

    /// Five failed runs in a row put a connected connection into `error`, so it stops sending
    /// until someone has looked (`retry`).
    fn maybe_error(&self, connection: &str) {
        let mut runs: Vec<(String, Fields)> = self
            .backend
            .list(SYNC_RUN)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, f)| {
                str_of(f, "connection") == connection
                    && str_of(f, "status") != "running"
                    && str_of(f, "kind") != "test"
            })
            .collect();
        runs.sort_by(|a, b| b.0.cmp(&a.0));
        let failed = |f: &Fields| matches!(str_of(f, "status"), "failed" | "dead_letter");
        if runs.len() >= 5 && runs.iter().take(5).all(|(_, f)| failed(f)) {
            let still = self.backend.get(CONNECTION, connection).ok().flatten();
            if still.is_some_and(|f| str_of(&f, "state") == "connected") {
                let mut p = Fields::new();
                p.insert("state".into(), "error".into());
                let _ = self.backend.update(CONNECTION, connection, &p);
            }
        }
    }

    // ---- outbound -------------------------------------------------------------------------

    fn hosts_for(&self, c: &Connection, p: &Provider, url: &str) -> Vec<String> {
        if !p.allowed_hosts.is_empty() {
            return p.allowed_hosts.iter().map(|s| s.to_string()).collect();
        }
        let own = c.own_hosts();
        if !own.is_empty() {
            return own;
        }
        url::Url::parse(url)
            .ok()
            .and_then(|u| {
                u.host_str()
                    .map(|h| vec![h.trim_matches(['[', ']']).to_string()])
            })
            .unwrap_or_default()
    }

    fn target_url(&self, c: &Connection, creds: &Map<String, J>) -> Result<String, String> {
        let u = str_of(creds, "url");
        let u = if u.is_empty() { c.cfg("url") } else { u };
        if u.is_empty() {
            Err("the connection has no URL".into())
        } else {
            Ok(u.to_string())
        }
    }

    /// The name that signs a Slack message: the name of the instance, which is `obop` when no brand
    /// is set (docs/spec/branding.md, OT-16). A message that has left cannot be taken back, so the
    /// name is asked for here, once for a send (once for a manual send of several models too, in
    /// `send_all`) and before anything is recorded or sent: before the
    /// flow is written to the flow log (which counts against the caps of the connection), before the
    /// pseudonym map and before the run (section 4: a handler asks the reader first).
    ///
    /// The read is the uncached one (`Reader::fresh`), not the cell of `current()`. A caller of
    /// `current()` that finds the first refill of a process running, and has no last good name, waits
    /// for that refill and is given the default when it failed, with no fault noted on its thread
    /// (docs/ISSUES.md PS3-9): a page can show that default, a message that has left cannot be taken
    /// back. `fresh()` answers a store that cannot be read with the error, so the send is refused
    /// with the fault (`storage_busy: ...`): the person who started it is told to try again, an event
    /// is tried again, nothing leaves signed with a name the instance did not choose, and nothing is
    /// recorded for a message that never left. A read that fails for a reason that is no fault of
    /// the store (no code word: SQLite gives none) refuses the send with the same text and no code
    /// word; an event is not tried again for it, since nothing says the next read will pass, and is
    /// reported on stderr by [`Runtime::handle_event`], as an event that met a fault is. A stored
    /// name that fails the read check is read as the default, by the one rule of section 4 for every
    /// surface. The other providers sign nothing and ask nothing.
    ///
    /// Each call costs the two uncached reads of `fresh()`, the row and the theme setting, where the
    /// cell of `current()` would have cost at most two in two seconds; a fault on the theme read
    /// alone refuses the send (docs/ISSUES.md PS3-10).
    fn signer(&self, p: &Provider) -> Result<String, String> {
        if p.body_format != "slack" {
            return Ok(String::new());
        }
        let Some(d) = self.dispatcher.upgrade() else {
            return Err(Self::NAME_REFUSED.to_string());
        };
        match d.brand().fresh() {
            Ok(read) => Ok(read.shown().brand().name().to_string()),
            // The pool has noted the fault on this thread, so the layer above answers a request by
            // D74 and an earlier fault of the request stays the first; the text keeps the code word
            // of the fault. An error that is not a fault of the store has no code word, and its text
            // is not echoed.
            Err(e) => Err(match obop_storage::fault::Fault::of_message(&e) {
                Some(fault) => fault.message(Self::NAME_REFUSED),
                None => Self::NAME_REFUSED.to_string(),
            }),
        }
    }

    /// What a send says when the name that signs a Slack message could not be read.
    const NAME_REFUSED: &'static str =
        "the name of the instance could not be read, so nothing was sent";

    /// Is this refusal of an event one to report on stderr? An event has nobody to tell, and a
    /// refusal of the flow is already in the flow log, so those are not. A fault of the store is
    /// (the event is tried again before), and so is a name that could not be read for another
    /// reason, which has no code word and would otherwise leave an event that went nowhere with no
    /// trace anywhere.
    fn event_refusal_is_reported(e: &str) -> bool {
        Fault::is_transient(e) || e == Self::NAME_REFUSED
    }

    /// Encode prepared rows for the provider: one body per request. `signer` is the name that signs
    /// a Slack message (see [`Runtime::signer`]); the other formats do not use it.
    #[allow(clippy::too_many_arguments)]
    fn encode(
        &self,
        c: &Connection,
        p: &Provider,
        event: &str,
        id: &str,
        prepared: &[Map<String, J>],
        model: &str,
        signer: &str,
    ) -> Vec<(String, Vec<u8>)> {
        match p.body_format {
            // One DocuSeal submission per record. The reference travels as the submitter's
            // external_id, so the event that comes back names the record it belongs to.
            "docuseal" => prepared
                .iter()
                .map(|r| {
                    let text = |keys: &[&str]| {
                        keys.iter()
                            .find_map(|k| r.get(*k).and_then(J::as_str))
                            .unwrap_or_default()
                            .to_string()
                    };
                    let template = c.cfg("template_id");
                    let template: J = template
                        .parse::<u64>()
                        .map_or_else(|_| J::from(template), J::from);
                    let role = match c.cfg("role") {
                        "" => "First Party",
                        role => role,
                    };
                    let doc = json!({
                        "template_id": template,
                        "send_email": c.cfg("send_email") != "false",
                        "submitters": [{
                            "role": role,
                            "email": text(&["signer_email", "email"]),
                            "name": text(&["signer_name", "name"]),
                            "external_id": text(&["ref"]),
                        }],
                    });
                    ("application/json".to_string(), doc.to_string().into_bytes())
                })
                .collect(),
            "form" => prepared
                .iter()
                .map(|r| {
                    let mut ser = url::form_urlencoded::Serializer::new(String::new());
                    for (k, v) in r {
                        let text = match v {
                            J::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        if k == "ref" {
                            ser.append_pair("metadata[obop_ref]", &text);
                        } else {
                            ser.append_pair(k, &text);
                        }
                    }
                    (
                        "application/x-www-form-urlencoded".to_string(),
                        ser.finish().into_bytes(),
                    )
                })
                .collect(),
            "slack" => {
                // The message is signed with the name of the instance (`signer`, asked for before
                // anything was recorded or sent): the prefix is fixed in the body, so a retry of the
                // delivery sends the text it was made with.
                let mut text = format!("{signer}: {event} ({model})");
                for r in prepared.iter().take(10) {
                    let line = r
                        .iter()
                        .map(|(k, v)| {
                            format!(
                                "{k}: {}",
                                v.as_str().map_or_else(|| v.to_string(), String::from)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    text.push_str(&format!("\n• {line}"));
                }
                vec![(
                    "application/json".into(),
                    json!({"text": text}).to_string().into_bytes(),
                )]
            }
            _ => {
                let doc = json!({
                    "id": id, "type": event, "created": iso(now()), "model": model,
                    "records": prepared,
                });
                vec![("application/json".into(), doc.to_string().into_bytes())]
            }
        }
    }

    /// One delivery attempt. `Ok(status)` for any HTTP answer, `Err` for a failure to deliver.
    fn deliver(&self, c: &Connection, p: &Provider, job: &Job) -> Result<u16, NetError> {
        let creds = self
            .credentials(c)
            .map_err(|_| NetError::BadUrl("credentials cannot be opened"))?;
        let url = self
            .target_url(c, &creds)
            .map_err(|_| NetError::BadUrl("no url"))?;
        let hosts = self.hosts_for(c, p, &url);
        let mut headers = vec![("content-type".to_string(), job.content_type.clone())];
        let secret = str_of(&creds, "signing_secret");
        if !secret.is_empty() {
            headers.extend(webhook::outgoing_headers(secret, &job.id, now(), &job.body));
        }
        let key = str_of(&creds, "api_key");
        if !key.is_empty() {
            let name = match c.cfg("header_name") {
                "" => p.api_key_header,
                name => name,
            };
            if name.is_empty() {
                headers.push(("authorization".into(), format!("Bearer {key}")));
            } else {
                headers.push((name.to_string(), key.to_string()));
            }
        }
        let r = self.client.send(Request {
            method: "POST",
            url: &url,
            headers,
            body: Some(job.body.clone()),
            allowed_hosts: &hosts,
        })?;
        Ok(r.status)
    }

    fn retryable(status: u16) -> bool {
        status == 408 || status == 425 || status == 429 || status >= 500
    }

    /// Send prepared rows through the provider's engine. Records the outcome in `run`. `signer` is
    /// the name that signs a Slack message ([`Runtime::signer`], asked for before the run began).
    #[allow(clippy::too_many_arguments)]
    fn send_prepared(
        &self,
        c: &Connection,
        p: &Provider,
        run: &str,
        event: &str,
        model: &str,
        prepared: &[Map<String, J>],
        signer: &str,
    ) -> (usize, String) {
        let id = format!("msg_{}", random_hex(12));
        let bodies = self.encode(c, p, event, &id, prepared, model, signer);
        let mut failed = String::new();
        let mut sent = 0;
        let n = bodies.len();
        for (i, (content_type, body)) in bodies.into_iter().enumerate() {
            let job = Job {
                id: if n > 1 {
                    format!("{id}_{i}")
                } else {
                    id.clone()
                },
                connection: c.id.clone(),
                run: run.into(),
                content_type,
                body,
                attempt: 1,
                next_at: 0,
            };
            match self.deliver(c, p, &job) {
                Ok(s) if (200..300).contains(&s) => {
                    sent += 1;
                    // The records are with the receiver and cannot be taken back: a step of this
                    // request that the store then refuses makes it a partial one, never "none".
                    obop_storage::fault::external_change();
                }
                Ok(s) if Self::retryable(s) => {
                    failed = format!("the receiver answered {s}; will retry");
                    if let Err(e) = self.queue.push(Job {
                        next_at: now() + crate::queue::backoff(1, 100).unwrap_or(5),
                        ..job
                    }) {
                        // Nobody will make the retry: the run is not "retrying", it failed.
                        failed = format!(
                            "the receiver answered {s} and the retry could not be queued: {e}"
                        );
                    }
                }
                Ok(s) => failed = format!("the receiver refused the delivery with status {s}"),
                Err(NetError::Timeout | NetError::Transport(_)) => {
                    failed = "the receiver could not be reached; will retry".into();
                    if let Err(e) = self.queue.push(Job {
                        next_at: now() + crate::queue::backoff(1, 100).unwrap_or(5),
                        ..job
                    }) {
                        failed = format!(
                            "the receiver could not be reached and the retry could not be queued: {e}"
                        );
                    }
                }
                Err(e) => failed = e.to_string(),
            }
        }
        (sent, failed)
    }

    /// Send the records of `model` (all, or `ids`) now. Used by the manual send and by events.
    pub fn send(
        &self,
        connection: &str,
        model: &str,
        ids: Option<&[String]>,
        event: &str,
        kind: &str,
    ) -> Result<J, String> {
        self.send_signed(connection, model, ids, event, kind, None)
    }

    /// [`Runtime::send`] with the name that signs a Slack message already asked for (`Some`), as the
    /// manual send of several models does, or asked for here (`None`). A send that asked again for
    /// each model could meet a fault of the store after the first message had left, and would then
    /// report "nothing was sent" for a send of which part had been (and a retry would send that part
    /// again).
    fn send_signed(
        &self,
        connection: &str,
        model: &str,
        ids: Option<&[String]>,
        event: &str,
        kind: &str,
        asked: Option<&str>,
    ) -> Result<J, String> {
        let (c, p) = self.connection(connection)?;
        if !matches!(p.engine, Engine::WebhookOut | Engine::CsvExport) {
            return Err(format!("{} does not send records", p.name));
        }
        // The name that signs a Slack message is asked for first (section 4): `prepare` writes the
        // flow to the log, and the flow of a message that never left would count against the caps
        // of the connection. The other providers ask nothing.
        let own;
        let signer = match asked {
            Some(name) => name,
            None => {
                own = self.signer(&p)?;
                own.as_str()
            }
        };
        let rows = self.read_rows(&c, model, ids)?;
        let prepared = self
            .egress
            .prepare(&c, &p, model, rows)
            .map_err(|r| r.to_string())?;
        if p.engine == Engine::CsvExport {
            let run = self.try_start_run(&c, "outbound", kind)?;
            let csv = rows_to_csv(&prepared.rows, &prepared.report.fields_sent);
            self.finish_run(&run, "succeeded", prepared.report.record_count, 0, 0, "");
            let name = if c.cfg("filename").is_empty() {
                model
            } else {
                c.cfg("filename")
            };
            return Ok(
                json!({"filename": format!("{}.csv", sanitize_name(name)), "csv": csv, "records": prepared.report.record_count}),
            );
        }
        let run = self.try_start_run(&c, "outbound", kind)?;
        let (sent, failed) = self.send_prepared(&c, &p, &run, event, model, &prepared.rows, signer);
        let status = if failed.is_empty() {
            "succeeded"
        } else if failed.contains("will retry") {
            "retrying"
        } else {
            "failed"
        };
        self.finish_run(
            &run,
            status,
            if failed.is_empty() {
                prepared.report.record_count
            } else {
                0
            },
            0,
            0,
            &failed,
        );
        if status == "failed" {
            return Err(failed);
        }
        Ok(
            json!({"run": run, "status": status, "records": prepared.report.record_count, "deliveries": sent}),
        )
    }

    /// Manual send: every model on the allowlist.
    pub fn send_all(&self, connection: &str) -> Result<J, String> {
        let (c, p) = self.connection(connection)?;
        match p.engine {
            Engine::RestPull => return self.pull(connection),
            Engine::WebhookIn
            | Engine::Browse
            | Engine::Mail
            | Engine::Native
            | Engine::Storage
            | Engine::Assistant
            | Engine::None => {
                return Err(format!("{} has nothing to send", p.name));
            }
            _ => {}
        }
        let mut results = Vec::new();
        // The model that receives events is on the allowlist for what may be written; it is not
        // something this connection sends.
        let receives = if p.can_receive() {
            c.cfg("target_model")
        } else {
            ""
        };
        let models: Vec<&String> = c
            .allowlist
            .keys()
            .filter(|m| m.as_str() != receives)
            .collect();
        if models.is_empty() {
            return Err("there is nothing on the allowlist to send".into());
        }
        // The name that signs a Slack message is asked for once for the whole send, before the first
        // message leaves: a read per model could be refused after the first message had gone.
        let signer = self.signer(&p)?;
        for model in models {
            results.push(self.send_signed(
                connection,
                model,
                None,
                "obop.manual",
                "manual",
                Some(&signer),
            )?);
        }
        if results.len() == 1 {
            return Ok(results.remove(0));
        }
        Ok(json!({"results": results}))
    }

    /// A command succeeded: deliver the record to the connections that subscribe to it. What could
    /// not be delivered and is worth a line (see [`Runtime::handle_event_with`]) is written to
    /// stderr.
    pub fn handle_event(&self, command: &str, record: &str) {
        self.handle_event_with(command, record, &mut |line| eprintln!("{line}"));
    }

    /// [`Runtime::handle_event`] that hands each line it would write to stderr to `report` instead,
    /// at the moment it is made, so that a test can see them. A line is made for an event whose
    /// connections could not be read, for a refusal that is a fault of the store (tried again
    /// first) and for a name that could not be read for another reason (not tried again;
    /// [`Runtime::event_refusal_is_reported`]); a refusal of the flow, which the flow log holds,
    /// makes none.
    pub fn handle_event_with(&self, command: &str, record: &str, report: &mut dyn FnMut(String)) {
        let Some((model, _)) = command.split_once('.') else {
            return;
        };
        // The event must not be lost to a busy moment: a few more tries, then it is reported.
        let all = match obop_storage::fault::patiently(
            4,
            std::time::Duration::from_millis(250),
            || self.backend.list(CONNECTION),
        ) {
            Ok(all) => all,
            Err(e) => {
                report(format!(
                    "connectors: the event {command} was not delivered, the connections could not be read: {e}"
                ));
                return;
            }
        };
        let conns: Vec<String> = all
            .into_iter()
            .filter(|(_, f)| str_of(f, "state") == "connected")
            .filter(|(_, f)| {
                obj_of(f, "config")
                    .get("events")
                    .and_then(J::as_str)
                    .is_some_and(|e| e.split(',').any(|x| x.trim() == command))
            })
            .map(|(id, _)| id)
            .collect();
        for id in conns {
            // A refusal of the flow is already in the flow log; an event has nobody to tell. A
            // busy store is not a refusal of the flow and is not logged as one: the event is tried
            // again (nothing was sent: the gate fails closed), and reported when it still cannot go.
            // A name that could not be read for another reason is reported too, and not tried again.
            if let Err(e) = obop_storage::fault::patiently(4, Duration::from_millis(250), || {
                self.send(&id, model, Some(&[record.to_string()]), command, "event")
            }) && Self::event_refusal_is_reported(&e)
            {
                report(format!(
                    "connectors: the event {command} was not delivered to {id}: {e}"
                ));
            }
        }
    }

    /// Try the deliveries that are due. Returns how many were attempted.
    pub fn process_queue(&self, at: u64) -> usize {
        // The queue lives in the database: this claims the jobs that are due and leased to no
        // other process, so several server processes share the work (B2).
        let jobs = self.queue.take_due(at);
        let n = jobs.len();
        for job in jobs {
            // A lookup the store refused (a full pool, a database that is away) is "later", not
            // "no" (D74): the job stays leased and is taken again when the lease ends. Only an
            // answer decides that the connection is gone or the basis withdrawn.
            let (c, p) = match self.connection(&job.connection) {
                Ok(x) => x,
                Err(e) if Fault::is_transient(&e) => continue,
                Err(_) => {
                    self.finish_run(
                        &job.run,
                        "dead_letter",
                        0,
                        0,
                        0,
                        "the connection no longer exists",
                    );
                    self.queue.complete(&job);
                    continue;
                }
            };
            let (consents, policy) = match (
                try_consents_of(&*self.backend, &c.id),
                InstancePolicy::try_load(&*self.backend),
            ) {
                (Ok(k), Ok(p)) => (k, p),
                _ => continue,
            };
            // An instance that may not call out sends no delivery that waited (D117): it ends here
            // with the reason, and is not tried again and again until it is given up.
            if let Err(why) = self.egress.may_call(&p) {
                self.finish_run(&job.run, "dead_letter", 0, 0, 0, &why.to_string());
                self.queue.complete(&job);
                continue;
            }
            let allowed =
                c.is_connected() && consents.iter().any(|k| k.is_active()) && policy.flows_enabled;
            if !allowed {
                self.finish_run(&job.run, "dead_letter", 0, 0, 0, "delivery stopped: the connection is no longer connected or its legal basis was withdrawn");
                self.queue.complete(&job);
                continue;
            }
            let err = match self.deliver(&c, &p, &job) {
                Ok(s) if (200..300).contains(&s) => {
                    self.finish_run(&job.run, "succeeded", 1, 0, 0, "");
                    self.queue.complete(&job);
                    continue;
                }
                Ok(s) if !Self::retryable(s) => {
                    self.finish_run(
                        &job.run,
                        "failed",
                        0,
                        0,
                        0,
                        &format!("the receiver refused the delivery with status {s}"),
                    );
                    self.queue.complete(&job);
                    continue;
                }
                Ok(s) => format!("the receiver answered {s}"),
                Err(e) => e.to_string(),
            };
            match self.queue.requeue_because(job.clone(), at, 100, &err) {
                Requeued::At(_) => {}
                Requeued::Dead => self.finish_run(
                    &job.run,
                    "dead_letter",
                    0,
                    0,
                    0,
                    &format!("gave up after {} attempts: {err}", job.attempt + 1),
                ),
            }
        }
        n
    }

    // ---- inbound --------------------------------------------------------------------------

    fn map_record(&self, c: &Connection, payload: &J) -> Map<String, J> {
        let mapping = obj_of(&c.config, "mapping");
        if mapping.is_empty() {
            return payload.as_object().cloned().unwrap_or_default();
        }
        let mut out = Map::new();
        for (from, to) in &mapping {
            if let (Some(to), Some(v)) = (to.as_str(), path(payload, from)) {
                out.insert(to.to_string(), v.clone());
            }
        }
        out
    }

    fn items_of(&self, c: &Connection, doc: &J) -> Vec<Item> {
        let list: Vec<&J> = match path(doc, c.cfg("records_path")) {
            Some(J::Array(a)) => a.iter().collect(),
            Some(other) => vec![other],
            None => vec![],
        };
        let ext = c.cfg("external_id_key");
        list.into_iter()
            .map(|r| Item {
                values: self.map_record(c, r),
                external_id: (!ext.is_empty())
                    .then(|| path(r, ext))
                    .flatten()
                    .map(|v| v.as_str().map_or_else(|| v.to_string(), String::from)),
            })
            .collect()
    }

    fn accept(
        &self,
        c: &Connection,
        p: &Provider,
        kind: &str,
        items: Vec<Item>,
    ) -> Result<(Outcome, String), String> {
        let model = c.cfg("target_model").to_string();
        if model.is_empty() {
            return Err("the connection has no target model".into());
        }
        self.try_owner_groups(c)?;
        let run = self.start_run(c, "inbound", kind);
        let principal = self.connector_principal(c, &model);
        match self.ingress.accept(c, p, &model, items, &principal, &run) {
            Ok(o) => {
                let status = if o.rejected.is_empty() {
                    "succeeded"
                } else if o.accepted() + o.proposed.len() > 0 {
                    "partial"
                } else {
                    "failed"
                };
                let why = o
                    .rejected
                    .first()
                    .map(|(_, w)| w.clone())
                    .unwrap_or_default();
                self.finish_run(
                    &run,
                    status,
                    o.accepted(),
                    o.rejected.len(),
                    o.proposed.len(),
                    &why,
                );
                Ok((o, run))
            }
            Err(r) => {
                self.finish_run(&run, "failed", 0, 0, 0, &r.to_string());
                Err(r.to_string())
            }
        }
    }

    /// An inbound webhook for `connection`.
    pub fn receive_webhook(
        &self,
        connection: &str,
        header: &dyn Fn(&str) -> Option<String>,
        body: &[u8],
    ) -> Result<Outcome, HookError> {
        let (c, p) = self
            .connection(connection)
            .map_err(|_| HookError::NotFound)?;
        // A webhook receiver, or a service that both sends records and posts events back (Stripe).
        let receives = p.engine == Engine::WebhookIn
            || (p.engine == Engine::WebhookOut
                && p.can_receive()
                && !c.cfg("target_model").is_empty());
        if !receives {
            return Err(HookError::NotFound);
        }
        if body.len() > webhook::MAX_BODY {
            return Err(HookError::TooLarge);
        }
        let creds = self.credentials(&c).map_err(|_| HookError::Unauthorised)?;
        let secret = str_of(&creds, "signing_secret");
        if secret.is_empty() {
            return Err(HookError::Unauthorised);
        }
        let scheme = Scheme::parse(p.webhook_scheme).unwrap_or(Scheme::Standard);
        let v = webhook::verify(scheme, secret, header, body, now())
            .map_err(|_| HookError::Unauthorised)?;
        // A request that cannot be accepted now (paused, no basis) does not use up its id, so the
        // sender's retry after the connection is back is not taken for a replay.
        self.ingress
            .authorise(&c, &p, c.cfg("target_model"))
            .map_err(|r| {
                if matches!(r, Refusal::StoreBusy) {
                    // Not a refusal of the flow: nothing is logged, the sender retries.
                    return HookError::Busy;
                }
                let why = r.to_string();
                self.egress.log(
                    &c,
                    "inbound",
                    c.cfg("target_model"),
                    0,
                    &[],
                    &[],
                    "",
                    "",
                    "refused",
                    &why,
                );
                HookError::Refused(why)
            })?;
        match Seen::claim(&*self.backend, &c.id, &v.event_id, now()) {
            Ok(()) => {}
            Err(VerifyError::Storage) => return Err(HookError::Busy),
            Err(_) => return Err(HookError::Unauthorised),
        }
        // From here on the id is spent. If the event is not taken because the store was busy, the
        // claim is given back, so that the sender's retry is applied and not taken for a replay;
        // if part of it was applied the request is answered "partial" (D74).
        let result = self.apply_webhook(&c, &p, header, body);
        if let Err(HookError::Busy) = result {
            if obop_storage::fault::state().wrote {
                obop_storage::fault::mark_partial();
            } else {
                Seen::release(&*self.backend, &c.id, &v.event_id);
            }
        }
        result
    }

    /// The part of an inbound webhook that runs after its id was claimed.
    fn apply_webhook(
        &self,
        c: &Connection,
        p: &Provider,
        header: &dyn Fn(&str) -> Option<String>,
        body: &[u8],
    ) -> Result<Outcome, HookError> {
        let filter = c.cfg("event_types");
        if !filter.is_empty() {
            let ev = header("x-github-event").unwrap_or_default();
            if !filter.split(',').any(|x| x.trim() == ev) {
                return Ok(Outcome::default());
            }
        }
        let doc: J = serde_json::from_slice(body)
            .map_err(|_| HookError::Rejected("the body is not JSON".into()))?;
        let items = self.items_of(c, &doc);
        let (o, _) = match self.accept(c, p, "webhook", items) {
            Ok(x) => x,
            Err(e) if Fault::is_transient(&e) => return Err(HookError::Busy),
            Err(e) => return Err(HookError::Refused(e)),
        };
        // A refusal by a busy store inside the delivery is not the sender's fault and not final.
        if obop_storage::fault::noted().is_some() && !o.rejected.is_empty() {
            return Err(HookError::Busy);
        }
        if o.accepted() + o.proposed.len() == 0 && !o.rejected.is_empty() {
            return Err(HookError::Rejected(o.rejected[0].1.clone()));
        }
        Ok(o)
    }

    /// Pull from a REST API now.
    pub fn pull(&self, connection: &str) -> Result<J, String> {
        let (c, p) = self.connection(connection)?;
        if p.engine != Engine::RestPull {
            return Err(format!("{} does not pull", p.name));
        }
        // Before the token, which may be asked for over the network too.
        if let Err(r) = self.egress.may_call(&p) {
            let run = self.start_run(&c, "inbound", "pull");
            self.finish_run(&run, "failed", 0, 0, 0, &r.to_string());
            return Err(r.to_string());
        }
        let creds = self.credentials(&c)?;
        let url = self.target_url(&c, &creds)?;
        let hosts = self.hosts_for(&c, &p, &url);
        let mut headers = vec![("accept".to_string(), "application/json".to_string())];
        let key = str_of(&creds, "api_key");
        if !key.is_empty() {
            match c.cfg("header_name") {
                "" => headers.push(("authorization".into(), format!("Bearer {key}"))),
                name => headers.push((name.to_string(), key.to_string())),
            }
        } else if !c.oauth_tokens.is_empty() {
            headers.push((
                "authorization".into(),
                format!("Bearer {}", self.access_token(&c)?),
            ));
        }
        // Authorise before touching the network: no basis, no pull.
        if let Err(r) = self.ingress.authorise(&c, &p, c.cfg("target_model")) {
            let run = self.start_run(&c, "inbound", "pull");
            self.finish_run(&run, "failed", 0, 0, 0, &r.to_string());
            return Err(r.to_string());
        }
        let resp = self
            .client
            .send(Request {
                method: "GET",
                url: &url,
                headers,
                body: None,
                allowed_hosts: &hosts,
            })
            .map_err(|e| {
                let run = self.start_run(&c, "inbound", "pull");
                self.finish_run(&run, "failed", 0, 0, 0, &e.to_string());
                e.to_string()
            })?;
        if !(200..300).contains(&resp.status) {
            let run = self.start_run(&c, "inbound", "pull");
            let why = format!("the API answered {}", resp.status);
            self.finish_run(&run, "failed", 0, 0, 0, &why);
            return Err(why);
        }
        let doc: J = serde_json::from_slice(&resp.body)
            .map_err(|_| "the API did not answer JSON".to_string())?;
        let items = self.items_of(&c, &doc);
        let (o, run) = self.accept(&c, &p, "pull", items)?;
        Ok(
            json!({"run": run, "created": o.created, "updated": o.updated, "proposed": o.proposed.len(), "rejected": o.rejected.len()}),
        )
    }

    // ---- oauth ----------------------------------------------------------------------------

    fn oauth_config(&self, c: &Connection, p: &Provider) -> Result<OAuthConfig, String> {
        let def = p.oauth.as_ref().ok_or("this provider does not use OAuth")?;
        let pp = provider_policy(&*self.backend, p.id)
            .filter(|x| !x.oauth_client_id.is_empty())
            .ok_or("an administrator must first enter the OAuth client id and secret for this provider (obop ships none)")?;
        let secret = self
            .secrets
            .open(PURPOSE_CLIENT, &pp.oauth_client_secret)
            .map_err(|_| "the OAuth client secret is not set")?;
        let base =
            self.cfg.public_url.clone().ok_or(
                "OBOP_PUBLIC_URL is not set, so there is no address for the OAuth redirect",
            )?;
        let _ = c;
        let (mut auth_url, mut token_url) = (def.auth_url.to_string(), def.token_url.to_string());
        if p.id == crate::drive::PROVIDER {
            // Google's own addresses, or a fake on a loopback address for tests.
            let e = crate::drive::endpoints();
            (auth_url, token_url) = (e.auth_url, e.token_url);
        }
        Ok(OAuthConfig {
            auth_url,
            token_url,
            client_id: pp.oauth_client_id,
            client_secret: secret,
            scopes: def.scopes.into(),
            redirect_uri: format!("{base}/oauth/callback"),
            extra: def
                .extra
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        })
    }

    /// The hosts the token endpoint may be: the provider's, and the loopback fake of a test.
    fn oauth_hosts(&self, p: &Provider, cfg: &OAuthConfig) -> Vec<String> {
        let mut hosts: Vec<String> = p.allowed_hosts.iter().map(|s| s.to_string()).collect();
        if let Some(h) = url::Url::parse(&cfg.token_url)
            .ok()
            .and_then(|u| u.host_str().map(String::from))
            && !hosts.contains(&h)
            && self.client.allows_loopback()
        {
            hosts.push(h);
        }
        hosts
    }

    pub fn oauth_begin(&self, connection: &str, actor: &str) -> Result<String, String> {
        let (c, p) = self.connection(connection)?;
        // Nobody is sent to a provider whose answer this instance may not exchange (D117).
        self.egress.may_call(&p).map_err(|r| r.to_string())?;
        let cfg = self.oauth_config(&c, &p)?;
        oauth::begin(&*self.backend, &self.secrets, &cfg, &c.id, actor)
    }

    /// The redirect back from the provider. Returns the connection that is now authorised.
    pub fn oauth_callback(&self, state: &str, code: &str) -> Result<String, String> {
        let (pending, verifier) = oauth::take_state(&*self.backend, &self.secrets, state)?;
        let (c, p) = self.connection(&pending.connection)?;
        // A connection revoked while its flow was open gets no tokens (K19): the code is not
        // even exchanged.
        if c.state == "revoked" {
            return Err(REVOKED.into());
        }
        let cfg = self.oauth_config(&c, &p)?;
        let hosts = self.oauth_hosts(&p, &cfg);
        let tokens = oauth::exchange_code(&self.client, &cfg, code, &verifier, &hosts)?;
        self.store_tokens(&c, &tokens)?;
        if p.id == crate::drive::PROVIDER {
            let at = now();
            let who = pending.actor.as_str();
            match self.drive_authorized(&c, &tokens) {
                Ok(()) => obop_commands::audit::record_event(
                    &*self.backend,
                    at,
                    who,
                    "drive_connected",
                    who,
                    &format!("connection {}", c.id),
                ),
                Err(why) => {
                    obop_commands::audit::record_event(
                        &*self.backend,
                        at,
                        who,
                        "drive_connect_failed",
                        who,
                        &why,
                    );
                    return Err(why);
                }
            }
        }
        Ok(c.id)
    }

    /// Keep the tokens the provider has just issued. Needed, not best effort: for a provider that
    /// rotates the refresh token the old one is spent, so a pair that is not stored leaves the
    /// connection with nothing to refresh by until a person authorises it again. Tried again
    /// while the store refuses (also in a request that has met a refusal already), a lasting
    /// refusal makes the request a partial one, and a connection that is gone is an error.
    pub fn store_tokens(&self, c: &Connection, t: &Tokens) -> Result<(), String> {
        self.store_tokens_text(c, &t.to_json().to_string())
    }

    /// As [`Runtime::store_tokens`], for the JSON text of the tokens (an app-only token carries
    /// what it is bound to, D101 N2).
    pub(crate) fn store_tokens_text(&self, c: &Connection, tokens: &str) -> Result<(), String> {
        let sealed = self.secrets.seal(PURPOSE_OAUTH, tokens);
        let mut f = Fields::new();
        f.insert("oauth_tokens".into(), sealed.into());
        // What the provider did cannot be taken back.
        obop_storage::fault::external_change();
        obop_storage::fault::needed(|| {
            // Asked again right before the write: the connection may have been revoked while the
            // provider answered (K19), and a revoked connection keeps no tokens.
            match self.backend.get(CONNECTION, &c.id)? {
                None => return Err(format!("no connection {}", c.id)),
                Some(now) if now.get("state").and_then(J::as_str) == Some("revoked") => {
                    return Err(REVOKED.into());
                }
                Some(_) => {}
            }
            if !self.backend.update(CONNECTION, &c.id, &f)? {
                return Err(format!("no connection {}", c.id));
            }
            // And after it: a revocation that came between the check and the write set the state
            // before it cleared the tokens, so a revoked state here means the tokens just written
            // may have outlived its clearing. They are cleared again.
            match self.backend.get(CONNECTION, &c.id)? {
                Some(now) if now.get("state").and_then(J::as_str) == Some("revoked") => {
                    let mut clear = Fields::new();
                    clear.insert("oauth_tokens".into(), "".into());
                    self.backend.update(CONNECTION, &c.id, &clear)?;
                    Err(REVOKED.into())
                }
                _ => Ok(()),
            }
        })
    }

    /// A usable access token, refreshed when it is about to expire.
    pub fn access_token(&self, c: &Connection) -> Result<String, String> {
        self.access_token_typed(c).map_err(|e| e.to_string())
    }

    /// As [`Runtime::access_token`], with the kind of a failed refresh kept: a provider sessions
    /// tells a token endpoint that is busy from one that refused (D101, N1).
    pub(crate) fn access_token_typed(&self, c: &Connection) -> Result<String, oauth::TokenError> {
        if c.oauth_tokens.is_empty() {
            return Err("the connection is not authorised yet".into());
        }
        let text = self.secrets.open(PURPOSE_OAUTH, &c.oauth_tokens)?;
        let t = Tokens::from_json(
            &serde_json::from_str(&text).map_err(|_| "stored tokens are malformed")?,
        )
        .ok_or("stored tokens are malformed")?;
        if !oauth::needs_refresh(&t, now()) {
            return Ok(t.access_token);
        }
        let p = self.provider(&c.provider).ok_or("unknown provider")?;
        let cfg = self.oauth_config(c, &p)?;
        let rt = t
            .refresh_token
            .as_deref()
            .ok_or("the access token expired and there is no refresh token; authorise again")?;
        let hosts = self.oauth_hosts(&p, &cfg);
        let fresh = oauth::refresh_typed(&self.client, &cfg, rt, &hosts)?;
        self.store_tokens(c, &fresh)?;
        Ok(fresh.access_token)
    }

    // ---- lifecycle ------------------------------------------------------------------------

    /// The first required setting or credential a connection lacks, by its label.
    pub fn missing_setting(
        &self,
        c: &Connection,
        p: &Provider,
    ) -> Result<Option<&'static str>, String> {
        let creds = self.credentials(c)?;
        for f in p.config.iter().filter(|f| f.required) {
            let in_creds = !str_of(&creds, f.key).is_empty();
            let have = if f.secret {
                in_creds
            } else {
                !c.cfg(f.key).is_empty() || in_creds
            };
            if !have {
                return Ok(Some(f.label));
            }
        }
        Ok(None)
    }

    /// Check a connection without sending personal data. Returns what was checked.
    pub fn test(&self, connection: &str) -> Result<J, String> {
        let (c, p) = self.connection(connection)?;
        self.egress.may_call(&p).map_err(|r| r.to_string())?;
        let mut notes = Vec::new();
        let creds = self.credentials(&c)?;
        if let Some(label) = self.missing_setting(&c, &p)? {
            return Err(format!("{label} is missing"));
        }
        notes.push("required settings are present".to_string());
        match p.engine {
            Engine::WebhookOut | Engine::RestPull => {
                let url = self.target_url(&c, &creds)?;
                let hosts = self.hosts_for(&c, &p, &url);
                self.client.vet(&url, &hosts).map_err(|e| e.to_string())?;
                notes.push(
                    "the address passed the egress checks (https, allowed host, public address)"
                        .into(),
                );
                if p.engine == Engine::WebhookOut && matches!(p.body_format, "form" | "docuseal") {
                    notes.push("no test request is sent: this service takes records only".into());
                } else if p.engine == Engine::WebhookOut {
                    // A test event carries no record and no personal data.
                    let signer = self.signer(&p)?;
                    let run = self.start_run(&c, "outbound", "test");
                    let (sent, failed) =
                        self.send_prepared(&c, &p, &run, "obop.test", "", &[], &signer);
                    let (status, why) = if failed.is_empty() && sent > 0 {
                        ("succeeded", String::new())
                    } else {
                        ("failed", failed.clone())
                    };
                    self.finish_run(&run, status, 0, 0, 0, &why);
                    if status == "failed" {
                        return Err(if failed.is_empty() {
                            "nothing was delivered".into()
                        } else {
                            failed
                        });
                    }
                    notes.push("a test event without data was delivered".into());
                }
            }
            Engine::WebhookIn => {
                let sc = str_of(&creds, "signing_secret");
                if sc.chars().count() < 16 {
                    return Err("the signing secret must be at least 16 characters".into());
                }
                notes.push("the signing secret is set".into());
            }
            Engine::CsvExport => notes.push("nothing to reach: the file is produced here".into()),
            Engine::Browse => {
                if c.oauth_tokens.is_empty() {
                    return Err("the connection is not authorised yet".into());
                }
                notes.push("the account is authorised".into());
            }
            Engine::Mail => {
                if p.auth_kind == "oauth2" && c.oauth_tokens.is_empty() {
                    return Err("the connection is not authorised yet".into());
                }
                notes.push(
                    "send a test message from the mail server in Customize, Mail: this check sends nothing"
                        .into(),
                );
            }
            Engine::Storage => notes.push(
                "check and choose this storage under File storage: this check sends nothing".into(),
            ),
            Engine::Native => {
                // Nothing is sent: the hosts are settled and vetted, and the credential is
                // opened to see that one is there. A native module makes the calls.
                let hosts = crate::session::session_hosts(&c, &p).map_err(|r| r.to_string())?;
                for h in &hosts {
                    self.client
                        .vet(&format!("https://{h}/"), std::slice::from_ref(h))
                        .map_err(|e| e.to_string())?;
                }
                notes.push(
                    "the hosts passed the egress checks (https, allowed host, public address); no request was sent"
                        .into(),
                );
                if p.auth_kind == "oauth2" && c.oauth_tokens.is_empty() {
                    return Err("the connection is not authorised yet".into());
                }
                if p.app_only.is_some() {
                    crate::app_only::pin_tenant(c.cfg("tenant_id")).map_err(|e| e.to_string())?;
                    if str_of(&creds, "client_secret").is_empty() {
                        return Err("the client secret is missing".into());
                    }
                    notes.push(
                        "the tenant is one GUID and the client secret is sealed in the connection; no token was requested"
                            .into(),
                    );
                }
                notes.push(format!(
                    "{} session purpose(s) are declared; a native module of this build runs them",
                    p.sessions.len()
                ));
            }
            Engine::Assistant => return Err("the assistant has no connection to test".into()),
            Engine::None => return Err("this provider is a definition only; nothing runs".into()),
        }
        Ok(json!({"ok": true, "checks": notes}))
    }

    /// The address a sender posts to, relative if no public URL is configured.
    pub fn webhook_path(&self, connection: &str) -> String {
        format!(
            "{}/hooks/in/{connection}",
            self.cfg.public_url.clone().unwrap_or_default()
        )
    }

    /// Revocation: forget credentials, tokens, pseudonym maps and queued deliveries.
    ///
    /// Each step is tried again while the store refuses, and a lasting refusal is an error that
    /// makes the request a partial one: a revocation answered "done" while the sealed credentials
    /// or the pseudonym maps are still stored would be a lie about personal data. Repeating the
    /// revocation finishes what is left.
    pub fn revoke(&self, connection: &str) -> Result<usize, String> {
        use obop_storage::fault::needed;
        let mut f = Fields::new();
        f.insert("credentials".into(), "".into());
        f.insert("credentials_hint".into(), "revoked".into());
        f.insert("oauth_tokens".into(), "".into());
        needed(|| self.backend.update(CONNECTION, connection, &f).map(|_| ()))?;
        // A flow started before the revocation cannot finish after it (K19).
        needed(|| oauth::end_flows(&*self.backend, connection))?;
        needed(|| self.queue.drop_connection(connection))?;
        needed(|| self.egress.forget_connection(connection))
    }

    /// The erasure hook, durable: a note that the erasure of `record` is owed is written first
    /// and taken back when it is done, and a tick that finds a note does the erasure again, so a
    /// store that is busy for a moment (the worker has nobody to answer) never leaves the pseudonym
    /// maps, links and sealed values of an erased person behind in silence (D74).
    ///
    /// The note is first written in the call that erased the party ([`Runtime::observe_erasures`]),
    /// before anything is queued in memory; this writes it again (a restart or a crash between the
    /// call and the worker cannot lose it) and does the erasure.
    pub fn erase_record(&self, record: &str) {
        if let Err(e) = self.note_erasure(record) {
            eprintln!("connectors: the erasure of {record} could not be noted: {e}");
        }
        self.finish_erasure(record);
    }

    /// Write the note that the erasure of `record` is owed. A lasting refusal is an error and,
    /// in a request, makes it a partial one (the party is erased, nothing remembers that the
    /// pseudonym maps are owed): erasing again is safe and writes the note.
    fn note_erasure(&self, record: &str) -> Result<(), String> {
        let key = format!("{ERASURE_OWED}{record}");
        obop_storage::fault::needed(|| self.backend.kv_put(&key, "owed", None))
    }

    /// Be told of an erased party in the very call that erased it, whether or not this process
    /// runs the worker (`obop call party erase` does not): the note that the erasure is owed is
    /// written to the store before the call returns, and a process that has no worker finishes the
    /// erasure itself. Without the note a restart between the call and the worker, a worker busy
    /// with slow receivers, or a command line that never started one, left the pseudonym maps,
    /// sealed values and external-id links of the person for ever with no trace.
    pub fn observe_erasures(self: &Arc<Self>) {
        let this = Arc::downgrade(self);
        let Some(d) = self.dispatcher.upgrade() else {
            return;
        };
        d.observe(
            "connectors",
            Box::new(move |command, _p, input, out| {
                if command != "party.erase" {
                    return;
                }
                let Some(Value::Text(id)) = event_id(input, out) else {
                    return;
                };
                let Some(rt) = this.upgrade() else {
                    return;
                };
                let record = format!("party:{id}");
                if let Err(e) = rt.note_erasure(&record) {
                    eprintln!("connectors: the erasure of {record} could not be noted: {e}");
                    return;
                }
                if !rt.started.load(Ordering::SeqCst) {
                    // Nobody else will do it soon. What this leaves undone is on the note.
                    obop_storage::fault::detached(|| rt.finish_erasure(&record));
                }
            }),
        );
    }

    fn finish_erasure(&self, record: &str) {
        let key = format!("{ERASURE_OWED}{record}");
        match obop_storage::fault::patiently(4, Duration::from_millis(250), || {
            self.egress.erase_subject(record)
        }) {
            Ok(_) => {
                let _ = obop_storage::fault::patiently(4, Duration::from_millis(250), || {
                    self.backend.kv_delete(&key)
                });
            }
            Err(e) => eprintln!(
                "connectors: the erasure of {record} is not complete ({e}); it is repeated at the next tick"
            ),
        }
    }

    /// The erasures that are owed (a note exists): done again.
    fn finish_owed_erasures(&self) {
        let Ok(owed) = self.backend.kv_scan(ERASURE_OWED) else {
            return;
        };
        for (key, _) in owed {
            if let Some(record) = key.strip_prefix(ERASURE_OWED) {
                self.finish_erasure(record);
            }
        }
    }

    /// Retention: remove flow-log and sync-run rows older than their connection's retention
    /// (the instance default for a connection that is gone), and expired webhook ids and OAuth
    /// states. Returns `(flow_logs, sync_runs, other)`.
    ///
    /// **Fails closed** (D74): a retention run decides what to delete from the connections and the
    /// instance policy, so a lookup the store refused (a busy pool) stops the run with an error;
    /// reading "no connections" would apply the instance default to every row, and deleting data a
    /// connection keeps longer cannot be undone. A run that stops is repeated, so the data is kept
    /// a little longer, never shorter. Deleting what has expired is safe to repeat.
    pub fn purge(&self, at: u64) -> Result<(usize, usize, usize), String> {
        let inst = InstancePolicy::try_load(&*self.backend)?;
        let days: std::collections::HashMap<String, i64> = self
            .backend
            .list(CONNECTION)?
            .into_iter()
            .map(|(id, f)| {
                (
                    id,
                    crate::util::int_of(&f, "retention_days", DEFAULT_RETENTION_DAYS),
                )
            })
            .collect();
        let mut counts = [0usize; 2];
        for (i, table) in [FLOW_LOG, SYNC_RUN].into_iter().enumerate() {
            for (id, f) in self.backend.list(table)? {
                let keep = days
                    .get(str_of(&f, "connection"))
                    .copied()
                    .unwrap_or(inst.default_retention_days);
                let stamp = if table == FLOW_LOG {
                    "at"
                } else {
                    "started_at"
                };
                let Some(t) = parse_iso(str_of(&f, stamp)) else {
                    continue;
                };
                if t + (keep.max(1) as u64) * 86_400 < at && self.backend.delete(table, &id)? {
                    counts[i] += 1;
                }
            }
        }
        let dead = self.queue.purge_dead(at, |c| {
            days.get(c).copied().unwrap_or(inst.default_retention_days)
        })?;
        let other = Seen::sweep(&*self.backend, at) + oauth::sweep(&*self.backend) + dead;
        Ok((counts[0], counts[1], other))
    }

    /// Periodic work: due pulls, due retries, the daily purge. Returns a short description.
    pub fn tick(&self, at: u64) -> String {
        let mut did = Vec::new();
        self.finish_owed_erasures();
        let retried = self.process_queue(at);
        if retried > 0 {
            did.push(format!("{retried} retried"));
        }
        // Which pulls and the daily purge are due is decided under a lock and recorded in the
        // database, so with several server processes each pull and purge happens once.
        let Ok(_tick) = self.backend.lock("connectors.tick") else {
            return did.join("; ");
        };
        // A marker the store refused to give is "later", not "never ran": reading 0 would make
        // every pull and the retention run due at once, on every tick, while the store is busy.
        let last_of = |key: &str| -> Option<u64> {
            match self.backend.kv_get(key) {
                Ok(v) => Some(v.and_then(|v| v.parse().ok()).unwrap_or(0)),
                Err(_) => None,
            }
        };
        let Ok(connections) = self.backend.list(CONNECTION) else {
            return did.join("; ");
        };
        let due: Vec<String> = connections
            .into_iter()
            .filter(|(_, f)| str_of(f, "state") == "connected")
            .filter_map(|(id, f)| {
                let cfg = obj_of(&f, "config");
                let mins = match cfg.get("interval_minutes") {
                    Some(J::Number(n)) => n.as_u64().unwrap_or(0),
                    Some(J::String(s)) => s.trim().parse().unwrap_or(0),
                    _ => 0,
                };
                let engine = self.provider(str_of(&f, "provider")).map(|p| p.engine);
                (mins > 0 && engine == Some(Engine::RestPull)).then_some((id, mins))
            })
            .filter(|(id, mins)| {
                last_of(&format!("connectors.pull:{id}")).is_some_and(|l| l + mins * 60 <= at)
            })
            .map(|(id, _)| id)
            // Due only once it is recorded: a pull whose marker could not be written would be
            // due again at the next tick, and the next.
            .filter(|id| {
                self.backend
                    .kv_put(&format!("connectors.pull:{id}"), &at.to_string(), None)
                    .is_ok()
            })
            .collect();
        let purge_due = last_of("connectors.purge").is_some_and(|l| l + 86_400 <= at)
            && self
                .backend
                .kv_put("connectors.purge", &at.to_string(), None)
                .is_ok();
        drop(_tick);
        for id in due {
            let _ = self.pull(&id);
            did.push(format!("pulled {id}"));
        }
        if purge_due {
            match self.purge(at) {
                Ok((a, b, c)) => did.push(format!(
                    "purged {a} flow logs, {b} runs, {c} expired entries"
                )),
                Err(e) => {
                    // Not done, so not recorded as done: try again in a few minutes, not tomorrow.
                    eprintln!("connectors: the retention run stopped, it is repeated soon: {e}");
                    let _ = obop_storage::fault::patiently(
                        4,
                        std::time::Duration::from_millis(250),
                        || {
                            self.backend.kv_put(
                                "connectors.purge",
                                &at.saturating_sub(86_400 - 300).to_string(),
                                None,
                            )
                        },
                    );
                    did.push("retention run postponed".into());
                }
            }
        }
        did.join("; ")
    }

    /// Wire the runtime to the dispatcher (events for subscribed connections, the erasure hook)
    /// and start the worker thread that delivers events and runs `tick`.
    pub fn start(self: &Arc<Self>) {
        self.started.store(true, Ordering::SeqCst);
        let (tx, rx) = std::sync::mpsc::channel::<(String, String)>();
        let tx = Mutex::new(tx);
        let Some(d) = self.dispatcher.upgrade() else {
            return;
        };
        d.observe(
            "connectors",
            Box::new(move |command, _p, input, out| {
                // A bulk create (D70) is one `create` event per record it made.
                if let Some(model) = command.strip_suffix(".bulk_create") {
                    if let Value::Map(m) = out
                        && let Some(Value::List(ids)) = m.get("ids")
                        && let Ok(t) = tx.lock()
                    {
                        for id in ids {
                            if let Value::Text(id) = id {
                                let _ = t.send((format!("{model}.create"), id.clone()));
                            }
                        }
                    }
                    return;
                }
                // A bulk upsert or delete (D103) is one event per record it changed.
                if let Some(events) = bulk_write_events(command, out) {
                    if let Ok(t) = tx.lock() {
                        for e in events {
                            let _ = t.send(e);
                        }
                    }
                    return;
                }
                if let Some(Value::Text(id)) = event_id(input, out) {
                    let _ = tx.lock().map(|t| t.send((command.to_string(), id.clone())));
                }
            }),
        );
        let this = self.clone();
        std::thread::spawn(move || {
            loop {
                match rx.recv_timeout(Duration::from_secs(5)) {
                    Ok((command, id)) => {
                        // Erasure first: a party that was erased must not be sent anywhere.
                        if command == "party.erase" {
                            this.erase_record(&format!("party:{id}"));
                        } else {
                            this.handle_event(&command, &id);
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        this.tick(now());
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
    }
}

/// The events of a bulk upsert or bulk delete (D103): `model.create`, `model.update` or
/// `model.delete` with the id, one for each record the call changed, in row order. A row that
/// changed nothing, was missing or failed is no event. `None` for any other command.
fn bulk_write_events(command: &str, out: &Value) -> Option<Vec<(String, String)>> {
    let model = command
        .strip_suffix(".bulk_upsert")
        .or_else(|| command.strip_suffix(".bulk_delete"))?;
    let mut events = Vec::new();
    if let Value::Map(m) = out
        && let (Some(Value::List(ids)), Some(Value::List(how))) = (m.get("ids"), m.get("outcomes"))
        // A dry run changed nothing, and a replayed answer changed nothing this time: its events
        // were sent when the call first ran.
        && m.get("dry_run") != Some(&Value::Bool(true))
        && m.get("replayed") != Some(&Value::Bool(true))
    {
        for (id, how) in ids.iter().zip(how) {
            let kind = match how {
                Value::Text(h) if h == "created" => "create",
                Value::Text(h) if h == "updated" => "update",
                Value::Text(h) if h == "deleted" => "delete",
                _ => continue,
            };
            if let Value::Text(id) = id {
                events.push((format!("{model}.{kind}"), id.clone()));
            }
        }
    }
    Some(events)
}

/// The id a command's event is about: the one it answered, else the one it was given.
fn event_id<'a>(input: &'a Value, out: &'a Value) -> Option<&'a Value> {
    match out {
        Value::Map(m) => m.get("id"),
        _ => None,
    }
    .or(match input {
        Value::Map(m) => m.get("id"),
        _ => None,
    })
}

fn sanitize_name(s: &str) -> String {
    let n: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if n.is_empty() { "export".into() } else { n }
}

/// CSV of treated rows: `ref` first, then the sent fields in allowlist order.
pub fn rows_to_csv(rows: &[Map<String, J>], fields: &[String]) -> String {
    let mut cols: Vec<String> = vec!["ref".into()];
    let wanted: BTreeSet<&String> = fields.iter().collect();
    cols.extend(fields.iter().filter(|f| wanted.contains(f)).cloned());
    let mut lines = vec![crate::util::csv_row(&cols)];
    for r in rows {
        let cells: Vec<String> = cols
            .iter()
            .map(|c| match r.get(c) {
                Some(J::String(s)) => s.clone(),
                Some(J::Null) | None => String::new(),
                Some(other) => other.to_string(),
            })
            .collect();
        lines.push(crate::util::csv_row(&cells));
    }
    lines.join("\r\n") + "\r\n"
}

impl From<Refusal> for String {
    fn from(r: Refusal) -> String {
        r.to_string()
    }
}

#[cfg(test)]
mod bulk_event_tests {
    use super::*;

    fn list(items: &[&str]) -> Value {
        Value::List(
            items
                .iter()
                .map(|i| {
                    if *i == "null" {
                        Value::Null
                    } else {
                        Value::text(i)
                    }
                })
                .collect(),
        )
    }

    #[test]
    fn the_connectors_get_one_event_per_record_a_bulk_call_changed() {
        let out = Value::map([
            ("ids", list(&["a", "b", "c", "null", "d"])),
            (
                "outcomes",
                list(&["created", "updated", "unchanged", "failed", "created"]),
            ),
        ]);
        assert_eq!(
            bulk_write_events("deal.bulk_upsert", &out).unwrap(),
            [
                ("deal.create".to_string(), "a".to_string()),
                ("deal.update".to_string(), "b".to_string()),
                ("deal.create".to_string(), "d".to_string()),
            ]
        );
        let out = Value::map([
            ("ids", list(&["a", "null", "c"])),
            ("outcomes", list(&["deleted", "missing", "deleted"])),
        ]);
        assert_eq!(
            bulk_write_events("deal.bulk_delete", &out).unwrap(),
            [
                ("deal.delete".to_string(), "a".to_string()),
                ("deal.delete".to_string(), "c".to_string()),
            ]
        );
        // A dry run and a replayed answer are no event; another command is not a bulk write.
        for flag in ["dry_run", "replayed"] {
            let Value::Map(mut m) = out.clone() else {
                unreachable!()
            };
            m.insert(flag.to_string(), Value::Bool(true));
            assert_eq!(
                bulk_write_events("deal.bulk_delete", &Value::Map(m)).unwrap(),
                [],
                "{flag}"
            );
        }
        let dry = Value::map([("outcomes", list(&["created"]))]);
        assert_eq!(bulk_write_events("deal.bulk_upsert", &dry).unwrap(), []);
        assert!(bulk_write_events("deal.bulk_create", &out).is_none());
        assert!(bulk_write_events("deal.update", &out).is_none());
    }
}

#[cfg(test)]
mod config_tests {
    use super::Config;

    fn with(pairs: &[(&str, &str)]) -> Config {
        Config::from_vars(|name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        })
    }

    /// The Microsoft sign-in reads the same setting through the same function
    /// (`obop_types::loopback_allowed`): what turns loopback on here is what turns its test
    /// authority on there.
    #[test]
    fn loopback_is_allowed_by_the_setting_named_for_it_and_by_one_and_true_only() {
        assert!(!with(&[]).allow_loopback);
        assert!(with(&[("OBOP_CONNECTORS_ALLOW_LOOPBACK", "1")]).allow_loopback);
        assert!(with(&[("OBOP_CONNECTORS_ALLOW_LOOPBACK", "true")]).allow_loopback);
        for v in ["", "0", "yes", "on", "TRUE", " 1"] {
            assert!(
                !with(&[("OBOP_CONNECTORS_ALLOW_LOOPBACK", v)]).allow_loopback,
                "{v:?}"
            );
        }
        // Another setting does not turn it on.
        assert!(!with(&[("OBOP_OIDC_TEST_AUTHORITY", "1")]).allow_loopback);
        let c = with(&[("OBOP_PUBLIC_URL", "https://obop.example/"), ("X", "1")]);
        assert_eq!(c.public_url.as_deref(), Some("https://obop.example"));
        assert_eq!(with(&[("OBOP_PUBLIC_URL", "")]).public_url, None);
    }

    /// D117: what the provisioner gives a free trial is what the server reads, and nothing set is
    /// what every other server had before.
    #[test]
    fn the_switch_for_calls_to_the_outside_is_read_from_its_setting() {
        use crate::net::Outbound;
        assert_eq!(with(&[]).outbound, Outbound::Open);
        for (v, want) in [
            ("on", Outbound::Open),
            ("trial", Outbound::Trial),
            ("off", Outbound::Off),
            ("nonsense", Outbound::Off),
        ] {
            assert_eq!(with(&[("OBOP_CONNECTORS_OUTBOUND", v)]).outbound, want);
        }
    }
}

#[cfg(test)]
mod revoke_race_tests {
    use super::*;
    use obop_storage::testing::Flaky;

    /// K19: a revocation that lands between the re-check of `store_tokens` and its write leaves
    /// no tokens on the revoked connection.
    #[test]
    fn a_revocation_between_the_check_and_the_write_leaves_no_tokens() {
        let b = obop_storage::open("memory:").unwrap();
        let flaky = Flaky::new(b.clone());
        let rt = Runtime::with_providers(
            flaky.clone(),
            Arc::new(Dispatcher::new()),
            SecretBox::for_tests(),
            Config::default(),
            providers(),
            Some(Client::new(ClientConfig::default())),
        );
        let row = json!({"name": "Hook", "provider": "webhook_out", "state": "connected",
            "retention_days": 30, "oauth_tokens": ""});
        b.insert(CONNECTION, "c1", row.as_object().unwrap())
            .unwrap();
        let c = Connection::load(&*b, "c1").unwrap();
        let tokens = Tokens::from_json(&json!({
            "access_token": "a", "refresh_token": "r", "expires_at": 4_000_000_000u64
        }))
        .unwrap();
        // The revocation, as `connection.revoke` does it: the state first, then the tokens.
        flaky.after_the_get_of(
            CONNECTION,
            0,
            Box::new(|b| {
                let mut f = Fields::new();
                f.insert("state".into(), "revoked".into());
                b.update(CONNECTION, "c1", &f).unwrap();
                let mut f = Fields::new();
                f.insert("oauth_tokens".into(), "".into());
                b.update(CONNECTION, "c1", &f).unwrap();
            }),
        );
        let e = rt.store_tokens(&c, &tokens).unwrap_err();
        assert!(e.contains("revoked"), "{e}");
        let now = b.get(CONNECTION, "c1").unwrap().unwrap();
        assert_eq!(now["state"], "revoked");
        assert_eq!(now["oauth_tokens"], "", "no tokens on a revoked connection");
    }
}
