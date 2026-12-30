//! The control plane: sign up, then get your own obop instance. Accounts reuse `obop-auth`;
//! instances are records, and a `Provisioner` makes them real (a local process, a Sliplane
//! service with its own database, or a fake for tests).

pub mod account_end;
#[cfg(test)]
mod account_end_tests;
#[cfg(test)]
mod alert_hook_tests;
mod alerts;
pub mod billing;
#[cfg(test)]
mod billing_events_tests;
pub mod google;
use obop_http::platform_google::{Proof, Provider};
#[cfg(test)]
mod google_tests;
mod keys;
pub mod llmproxy;
pub mod names;
pub mod pay;
#[cfg(test)]
mod pay_tests;
pub mod plans;
pub mod prices;
#[cfg(test)]
mod prices_tests;
pub mod provision;
pub mod recovery;
pub mod settings;
pub mod settle;
#[cfg(test)]
mod settle_tests;
pub mod sliplane;
mod strays;
#[cfg(test)]
mod strays_tests;
pub mod subscribe;
#[cfg(test)]
mod testhttp;
pub mod trial;
pub mod update;
pub mod watch;
#[cfg(test)]
mod watch_tests;

use alerts::told;
use obop_auth::Auth;
use obop_commands::Authenticator;
use obop_http::platform_billing::HookError;
use obop_storage::{Backend, Fields};
use provision::{InstanceSpec, Provisioner};
use serde_json::{Value as J, json};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const TABLE: &str = "platform_instance";

/// An external account needs a direct password when hosted owner login is unavailable.
pub(crate) const NEEDS_INSTANCE_PASSWORD: &str =
    "choose a password for the instance: your account has no password";

/// What a customer is told when Stripe or the llmproxy refuses a call or cannot be reached. What
/// the upstream said goes to the log (it can name a key, a price or a customer) and never to the
/// customer (audit BIL12).
const BILLING_UNAVAILABLE: &str = "Billing is not available right now, try again later";
const PLAN_CHANGE_FAILED: &str = "The plan could not be changed right now; check your payment method in the billing portal and try again later";
/// With billing on, a plan is what is paid for: an instance that has no subscription cannot
/// move to a dearer plan for nothing (audit BIL8).
const PLAN_NEEDS_SUBSCRIPTION: &str = "This instance has no subscription, so its plan cannot be changed. For another plan, create a new instance with it.";
const AI_USAGE_UNAVAILABLE: &str = "The AI allowance is not available right now, try again later";

/// What `provision` answers when the record stopped being `provisioning` while the attempt ran.
pub(crate) const NO_LONGER_SET_UP: &str = "the instance is no longer being set up";

/// What became of a Stripe event that was read (`apply_event`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// Dealt with: applied, or rightly left alone (one that needs nothing, one that is not ours
    /// at all). It is written down as seen.
    Handled,
    /// Not applied because of something outside the event: the other Stripe's mode, or no
    /// instance of ours that it belongs to. It is not written down as seen.
    Unmatched,
}

/// What `Platform::change_if` writes: the fields to set, the fields besides the status that the
/// record must still hold for the write to be made, and the change of the AI key (`update`,
/// `unblock`, `block` or `delete`) that goes with it, written down in the same step.
struct Change {
    patch: Fields,
    expect: Vec<(&'static str, J)>,
    owe: Option<&'static str>,
}

impl Change {
    /// A change of these fields.
    fn of(fields: &[(&str, J)]) -> Change {
        let mut patch = Fields::new();
        for (k, v) in fields {
            patch.insert((*k).into(), v.clone());
        }
        Change {
            patch,
            expect: Vec::new(),
            owe: None,
        }
    }

    /// No change of fields: only what `owing` adds.
    fn keep() -> Change {
        Change::of(&[])
    }

    /// The key is owed `op` along with this change.
    fn owing(mut self, op: &'static str) -> Change {
        self.owe = Some(op);
        self
    }
}

/// The status a record holds.
fn status_of(f: &Fields) -> &str {
    f.get("status").and_then(J::as_str).unwrap_or("")
}

/// What of an instance is to be paid now (`Instance::payment`).
fn payment_of(f: &Fields) -> &'static str {
    let g = |k: &str| f.get(k).and_then(J::as_str).unwrap_or("");
    match (status_of(f), g("pending_pay")) {
        // A payment that failed leaves a subscription to end first, which paying again does.
        ("awaiting_payment", _)
            if g("stripe_subscription").is_empty() || g("billing_sync") == "cancel" =>
        {
            "due"
        }
        ("awaiting_payment", _) => "on_its_way",
        ("running" | "past_due", "due") => "due",
        ("running" | "past_due", "on_its_way") => "on_its_way",
        _ => "",
    }
}

/// Whether the account `owner` may hold one more instance, on `plan`: its cap is the largest
/// instance count among the plans it holds, the new one included; every instance has a
/// subscription of its own. A free trial is not one of them: it has its own limits (`trial`), and a
/// person who tries obop can still buy it.
fn room_for(all: &[Instance], owner: &str, plan: &plans::Plan) -> Result<(), String> {
    let mine: Vec<&Instance> = all
        .iter()
        .filter(|i| i.owner == owner && i.status != "deleted" && i.plan != plans::TRIAL)
        .collect();
    let cap = mine
        .iter()
        .filter_map(|i| plans::plan(&i.plan))
        .map(|p| p.instances)
        .chain([plan.instances])
        .max()
        .unwrap_or(1);
    if mine.len() >= cap {
        return Err(format!(
            "the {} plan allows {} instance{}; choose a bigger plan to add more",
            plan.name,
            cap,
            if cap == 1 { "" } else { "s" }
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    pub owner_login: bool,
    pub id: String,
    pub owner: String,
    pub name: String,
    pub slug: String,
    /// `awaiting_payment`, `provisioning`, `running`, `past_due`, `suspended`, `failed`,
    /// `deleting` or `deleted`.
    pub status: String,
    pub url: String,
    pub error: String,
    /// What the background job is doing right now, e.g. "Building the service (1m 20s)".
    pub phase: String,
    /// The image the instance runs, when its provisioner runs images (empty otherwise).
    pub image: String,
    /// `solo`, `team` or `business` (D110); empty on an instance made before the plans.
    pub plan: String,
    /// How much the agent does on its own, 0 to 3.
    pub autonomy: u8,
    /// When the paid period ends (seconds since the epoch); 0 when unknown.
    pub paid_until: u64,
    /// The instance has an AI key. The key itself is never in a record.
    pub ai: bool,
    /// The instance has a Stripe subscription (so a billing portal exists).
    pub billing: bool,
    /// What is to be paid now: `due` (the instance itself, or the change to `pending_plan`; the
    /// person can pay it on Stripe's page, `Platform::pay`), `on_its_way` (it was paid by a way
    /// that takes days), or empty.
    pub payment: &'static str,
    /// The plan the instance moves to when its payment arrives; empty when none waits.
    pub pending_plan: String,
    /// When a free trial ends and the instance is deleted (seconds since the epoch); 0 for an
    /// instance that is not a trial.
    pub trial_ends_at: u64,
}

impl Instance {
    pub fn to_json(&self) -> J {
        json!({"owner_login":self.owner_login,"id": self.id, "name": self.name, "slug": self.slug, "status": self.status, "url": self.url, "error": self.error, "phase": self.phase,
            "plan": self.plan, "autonomy": self.autonomy, "paid_until": self.paid_until, "ai": self.ai, "billing": self.billing,
            "trial_ends_at": self.trial_ends_at, "payment": self.payment, "pending_plan": self.pending_plan})
    }

    fn from_fields(id: &str, f: &Fields) -> Instance {
        let g = |k: &str| f.get(k).and_then(J::as_str).unwrap_or("").to_string();
        Instance {
            owner_login: f.get("owner_login").and_then(J::as_bool) == Some(true),
            id: id.into(),
            owner: g("owner"),
            name: g("name"),
            slug: g("slug"),
            status: g("status"),
            url: g("url"),
            error: g("error"),
            phase: g("phase"),
            image: g("image"),
            plan: g("plan"),
            autonomy: f
                .get("autonomy")
                .and_then(J::as_u64)
                .map_or(plans::DEFAULT_AUTONOMY, |a| a.min(3) as u8),
            paid_until: f.get("paid_until").and_then(J::as_u64).unwrap_or(0),
            ai: !g("ai_key_id").is_empty(),
            billing: !g("stripe_subscription").is_empty(),
            payment: payment_of(f),
            pending_plan: g("pending_plan"),
            trial_ends_at: f.get("trial_ends_at").and_then(J::as_u64).unwrap_or(0),
        }
    }
}

pub struct Platform {
    auth: Arc<Auth>,
    backend: Arc<dyn Backend>,
    provisioner: Arc<dyn Provisioner>,
    /// The address new instances are told to reach this control plane at (D63).
    public_url: std::sync::Mutex<String>,
    /// Stripe, when the operator set it up (D110).
    billing: std::sync::Mutex<Option<Arc<dyn billing::Billing>>>,
    /// The llmproxy, when the operator set it up (D110).
    llm: std::sync::Mutex<Option<Arc<dyn llmproxy::LlmProxy>>>,
    /// Sign in with Google, when the operator set it up (`google`).
    google: std::sync::Mutex<Option<Arc<google::Google>>>,
    microsoft: std::sync::Mutex<Result<Option<Arc<google::HostedClient>>, String>>,
    /// What is wrong with the Google settings, when that is why it is off (`announce` prints it).
    google_problem: std::sync::Mutex<Option<String>>,
    /// Seconds since the epoch the control plane works by; 0 means the real clock (tests set it).
    clock_at: std::sync::atomic::AtomicU64,
    /// When attempts at setting an instance up happen.
    retry: std::sync::Mutex<recovery::RetryPolicy>,
    /// The instances this process is setting up or deleting right now, one thread each.
    active: std::sync::Mutex<std::collections::HashSet<String>>,
    /// The address of a client is read from the proxy's headers (`--trust-proxy`).
    trust_proxy: std::sync::atomic::AtomicBool,
    owner_launch: std::sync::atomic::AtomicBool,
    /// Sign-ups one client address may make in an hour (`OBOP_PLATFORM_SIGNUPS_PER_HOUR`).
    signup_limit: std::sync::atomic::AtomicU64,
    /// The free trial, when the operator switched it on (`OBOP_TRIAL_DAYS`, see `trial`).
    trial: std::sync::Mutex<Option<trial::TrialPolicy>>,
    /// The most the AI allowance of a new key may be, in USD: set while Stripe is in test mode,
    /// so a test sign-up cannot spend the proxy's money (D110, audit PRX3).
    key_cap_usd: std::sync::Mutex<Option<f64>>,
    /// The `ALERT` lines printed so far (see `recovery`).
    alerts: std::sync::Mutex<Vec<String>>,
    /// For each instance, the start of the debt of its key that has been alerted about (see
    /// `keys`).
    key_alerted: std::sync::Mutex<std::collections::HashMap<String, u64>>,
    /// What was said once and is not said again while this process lives (see `pay`).
    alerted: std::sync::Mutex<std::collections::HashSet<String>>,
    /// Days a `past_due` instance keeps its AI (`OBOP_PAST_DUE_AI_DAYS`, see `settle`).
    past_due_days: std::sync::atomic::AtomicU64,
    /// What Stripe said last about the price of each plan (see `prices`).
    prices: prices::Prices,
    /// This process is comparing the services at the provider with the records (see `strays`).
    comparing: std::sync::atomic::AtomicBool,
    /// What this process has seen happen, for `/metrics` (see `watch`).
    counts: watch::Counts,
    /// The address that is told about the alerts (`OBOP_PLATFORM_ALERT_URL`), when there is one.
    alert_hook: std::sync::Mutex<Option<Arc<obop_alert_hook::Hook>>>,
}

/// A keyed hash of `data` for `purpose`, under a secret that never leaves this database: 16 hex
/// digits that nobody can recompute from `data` without the secret (an unsalted hash of an email
/// address or an IP address could be, by trying every candidate), and that still say "the same
/// again". The secret is made on first use.
fn keyed_ref(backend: &Arc<dyn Backend>, purpose: &str, data: &str) -> Result<String, String> {
    Ok(obop_keys::hex(&platform_mac(backend, purpose, data)?[..8]))
}

fn platform_mac(backend: &Arc<dyn Backend>, purpose: &str, data: &str) -> Result<[u8; 32], String> {
    const MODEL: &str = "platform_meta";
    const ID: &str = "owner_ref_key";
    let secret = match backend.get(MODEL, ID)? {
        Some(f) => f
            .get("secret")
            .and_then(J::as_str)
            .ok_or("the reference key is malformed")?
            .to_string(),
        None => {
            let fresh = obop_keys::hex(&obop_keys::random::<32>());
            let mut f = Fields::new();
            f.insert("secret".into(), J::from(fresh.as_str()));
            match backend.insert(MODEL, ID, &f) {
                Ok(()) => fresh,
                // Another process made it first: use theirs.
                Err(_) => backend
                    .get(MODEL, ID)?
                    .and_then(|f| f.get("secret").and_then(J::as_str).map(String::from))
                    .ok_or("the reference key could not be made")?,
            }
        }
    };
    let ring = obop_keys::KeyRing::from_secrets(&secret, &[])?;
    let key = ring.current().ok_or("no key")?.id().to_string();
    let tag = ring
        .mac(&key, purpose, data.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(tag)
}

/// An opaque reference to an owner for the proxy's key metadata: no email, no name, and not an
/// unsalted hash of either (see `keyed_ref`).
fn owner_ref(backend: &Arc<dyn Backend>, owner: &str) -> Result<String, String> {
    keyed_ref(backend, "llmproxy-owner-ref", &owner.trim().to_lowercase())
}

/// The part of an address that one visitor holds: the address of an IPv4 client, the /64 of an
/// IPv6 one (a single home network hands out all of its 2^64 addresses). An IPv4 client that
/// reaches a dual-stack socket (`--addr [::]:8080`) has the peer address `::ffff:a.b.c.d`; that
/// is its IPv4 address, so it is read as one, or the first 64 bits (all zero) would put every
/// IPv4 client of the server into one bucket.
fn address_bucket(addr: &str) -> String {
    match addr.parse::<std::net::IpAddr>().map(|a| a.to_canonical()) {
        Ok(std::net::IpAddr::V6(v6)) => {
            let o = v6.octets();
            format!(
                "{:x}:{:x}:{:x}:{:x}::/64",
                u16::from_be_bytes([o[0], o[1]]),
                u16::from_be_bytes([o[2], o[3]]),
                u16::from_be_bytes([o[4], o[5]]),
                u16::from_be_bytes([o[6], o[7]]),
            )
        }
        Ok(a) => a.to_string(),
        Err(_) => addr.to_string(),
    }
}

/// Sign-ups one address may make in an hour unless the operator sets another number
/// (`OBOP_PLATFORM_SIGNUPS_PER_HOUR`): room for a person who mistypes, not for a script (D110,
/// audit BIL11). A whole office or school behind one address, a workshop, or a test run that
/// signs up many accounts from one machine needs more; the setting is for them.
pub const SIGNUPS_PER_ADDRESS_PER_HOUR: u64 = 5;

/// `Some(slug)` when `name` can be a subdomain: 3 to 30 characters, lowercase letters, digits
/// and single hyphens inside (see `names` for what is folded and what is refused).
pub fn slugify(name: &str) -> Option<String> {
    names::slug_of(name).ok()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

struct InstanceAccess<'a> {
    owner_login: bool,
    password: InstancePassword<'a>,
}

enum InstancePassword<'a> {
    Account,
    Chosen(&'a str),
    Random,
}

impl Platform {
    pub fn new(
        auth: Arc<Auth>,
        backend: Arc<dyn Backend>,
        provisioner: Arc<dyn Provisioner>,
    ) -> Arc<Self> {
        Arc::new(Self {
            auth,
            backend,
            provisioner,
            public_url: std::sync::Mutex::default(),
            billing: std::sync::Mutex::default(),
            llm: std::sync::Mutex::default(),
            google: std::sync::Mutex::default(),
            microsoft: std::sync::Mutex::new(Ok(None)),
            google_problem: std::sync::Mutex::default(),
            clock_at: std::sync::atomic::AtomicU64::new(0),
            retry: std::sync::Mutex::default(),
            active: std::sync::Mutex::default(),
            trust_proxy: std::sync::atomic::AtomicBool::new(false),
            owner_launch: std::sync::atomic::AtomicBool::new(false),
            signup_limit: std::sync::atomic::AtomicU64::new(SIGNUPS_PER_ADDRESS_PER_HOUR),
            trial: std::sync::Mutex::new(None),
            key_cap_usd: std::sync::Mutex::new(None),
            alerts: std::sync::Mutex::default(),
            key_alerted: std::sync::Mutex::default(),
            alerted: std::sync::Mutex::default(),
            past_due_days: std::sync::atomic::AtomicU64::new(settle::PAST_DUE_AI_DAYS),
            prices: prices::Prices::default(),
            comparing: std::sync::atomic::AtomicBool::new(false),
            counts: watch::Counts::default(),
            alert_hook: std::sync::Mutex::default(),
        })
    }

    /// Set how many sign-ups one client address may make in an hour (at least 1).
    pub fn set_signup_limit(&self, per_hour: u64) {
        self.signup_limit
            .store(per_hour.max(1), std::sync::atomic::Ordering::Relaxed);
    }

    /// How many sign-ups one client address may make in an hour.
    pub fn signup_limit(&self) -> u64 {
        self.signup_limit.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Read the address of a client from the proxy's headers (`--trust-proxy`), for the limit
    /// on sign-ups.
    pub fn set_trust_proxy(&self, on: bool) {
        self.trust_proxy
            .store(on, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn trust_proxy(&self) -> bool {
        self.trust_proxy.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Cap the allowance of every AI key made from now on (and of every key a plan change or an
    /// unblock re-applies) at `usd`; `None` lifts the cap.
    pub fn set_key_cap_usd(&self, usd: Option<f64>) {
        *self
            .key_cap_usd
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = usd;
    }

    /// The limits of a key for `plan`, under the cap in force.
    fn key_limits(&self, plan: &plans::Plan) -> llmproxy::KeyLimits {
        let mut l = llmproxy::KeyLimits::for_plan(plan);
        if let Some(cap) = *self
            .key_cap_usd
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            l.max_budget_usd = l.max_budget_usd.min(cap);
        }
        l
    }

    pub fn set_billing(&self, b: Option<Arc<dyn billing::Billing>>) {
        *self.billing.lock().unwrap() = b;
        self.prices.forget();
    }

    pub fn set_llmproxy(&self, l: Option<Arc<dyn llmproxy::LlmProxy>>) {
        *self.llm.lock().unwrap() = l;
    }

    pub fn set_alert_hook(&self, h: Option<Arc<obop_alert_hook::Hook>>) {
        *self
            .alert_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = h;
    }

    fn hook(&self) -> Option<Arc<obop_alert_hook::Hook>> {
        self.alert_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Tell the operator's address `what`, one of the sentences of `alerts::told`. Nothing is
    /// sent when there is none, and nothing waits for it.
    fn tell(&self, what: &'static str) {
        if let Some(h) = self.hook() {
            h.tell(&self.backend, what);
        }
    }

    /// As `tell`, for a sentence that need not follow later when it was sent a short while ago.
    fn mention(&self, what: &'static str) {
        if let Some(h) = self.hook() {
            h.mention(&self.backend, what);
        }
    }

    /// Send the address what was raised again while it was quiet about it, once that time is over
    /// (the reconciler asks at each pass).
    fn say_what_was_held_back(&self) {
        if let Some(h) = self.hook() {
            h.tell_what_was_held_back(&self.backend);
        }
    }

    fn billing(&self) -> Option<Arc<dyn billing::Billing>> {
        self.billing.lock().unwrap().clone()
    }

    fn llm(&self) -> Option<Arc<dyn llmproxy::LlmProxy>> {
        self.llm.lock().unwrap().clone()
    }

    /// What `platform serve` prints at start about money and AI: when billing is not set up,
    /// every instance is made at once and free, which is only for local use.
    pub fn announce(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.billing().is_none() && self.trial_policy().is_none() {
            v.push("WARNING: Stripe is not configured (OBOP_STRIPE_SECRET_KEY, OBOP_STRIPE_WEBHOOK_SECRET, OBOP_STRIPE_PRICE_*): instances are created at once and are not charged. Use this for local development only.".into());
        }
        if self.llm().is_none() {
            v.push("AI is not configured (OBOP_LLMPROXY_URL, OBOP_LLMPROXY_MASTER_KEY): instances get no AI key.".into());
        }
        match self.trial_policy() {
            Some(t) if self.billing().is_none() => v.push(format!(
                "The free trial is on and it is the only thing offered: an instance lasts {} days, at most {} exist at once, one account may start {} a day. No plan can be bought until Stripe is set up.",
                t.days, t.max_instances, t.per_account_per_day
            )),
            Some(t) => v.push(format!(
                "The free trial is on beside the plans: an instance lasts {} days, at most {} exist at once, one account may start {} a day.",
                t.days, t.max_instances, t.per_account_per_day
            )),
            None => {}
        }
        match &*self
            .microsoft
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            Ok(Some(m)) => v.push(format!(
                "Continue with Microsoft is on. Register the web redirect URI {}",
                m.redirect_uri()
            )),
            Ok(None) => {}
            Err(why) => v.push(format!("WARNING: Continue with Microsoft is off: {why}")),
        }
        match (self.google(), self.google_problem()) {
            (Some(g), _) => {
                v.push(format!(
                    "Continue with Google is on. The authorized redirect URI of the Google OAuth client must be exactly {}",
                    g.redirect_uri()
                ));
                if let Some(base) = g.test_base() {
                    v.push(format!("WARNING: OBOP_GOOGLE_TEST_BASE is set: {base} is believed about who a person is, instead of Google. Tests only."));
                }
            }
            (None, Some(why)) => v.push(format!(
                "WARNING: Continue with Google is off because of a setting: {why}. Everything else runs, and people sign up with an email and a password."
            )),
            (None, None) => v.push("Continue with Google is off (OBOP_GOOGLE_CLIENT_ID, OBOP_GOOGLE_CLIENT_SECRET): people sign up with an email and a password.".into()),
        }
        if !self.trust_proxy() {
            v.push(format!("Sign-ups are limited to {} an hour for each client address (OBOP_PLATFORM_SIGNUPS_PER_HOUR). Behind a proxy or a load balancer, set --trust-proxy (OBOP_TRUST_PROXY=1), or every client counts as the proxy's address and they share one limit.", self.signup_limit()));
        }
        if let Some(cap) = *self
            .key_cap_usd
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            v.push(format!("Stripe is in TEST mode: the AI key of every new instance is capped at {cap:.2} USD (OBOP_STRIPE_TEST_FUNDS=1 gives test instances the allowance of their plan)."));
        }
        if let Some(h) = &*self
            .alert_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            v.push(format!("Alerts are also sent to the address in OBOP_PLATFORM_ALERT_URL, at {}: what happened in general words, without ids. The details are in this log.", h.host()));
        }
        v
    }

    pub fn authenticator(&self) -> Arc<dyn Authenticator> {
        self.auth.clone()
    }

    fn owner(&self, token: &str) -> Result<String, String> {
        self.auth
            .resolve(token)
            .map(|p| p.id)
            .ok_or_else(|| "not signed in".to_string())
    }

    fn owner_login_available(&self, provider: &str) -> bool {
        let origin = self.public_url();
        self.owner_launch.load(std::sync::atomic::Ordering::Relaxed)
            && (origin.starts_with("https://") || google::on_this_machine(&origin))
            && matches!(provider, "google" | "microsoft")
    }

    /// Decide once, before spending a trial or starting checkout. The same decision must
    /// authorize skipping a password and cause the instance to receive its launch key.
    fn instance_access<'a>(
        &self,
        owner: &str,
        chosen: Option<&'a str>,
    ) -> Result<InstanceAccess<'a>, String> {
        let owner_login = self
            .auth
            .external_provider(owner)?
            .is_some_and(|provider| self.owner_login_available(&provider));
        let password = if self.auth.has_password(owner)? {
            InstancePassword::Account // Provision with the account's existing hash.
        } else {
            match chosen.filter(|p| !p.is_empty()) {
                Some(p) if p.chars().count() < 12 => {
                    return Err("password must be at least 12 characters".into());
                }
                Some(p) => InstancePassword::Chosen(p),
                None if owner_login => InstancePassword::Random,
                None => return Err(NEEDS_INSTANCE_PASSWORD.into()),
            }
        };
        Ok(InstanceAccess {
            owner_login,
            password,
        })
    }

    /// Hash only after the cheap checks. A hosted-only administrator needs an Argon2id
    /// credential for provisioning. As for an external account, discard the random secret.
    fn record_access(&self, f: &mut Fields, access: InstanceAccess<'_>) -> Result<(), String> {
        if access.owner_login {
            f.insert("owner_login".into(), J::Bool(true));
        }
        let hash = match access.password {
            InstancePassword::Chosen(password) => self.auth.hash_new_password(password)?,
            InstancePassword::Random => self
                .auth
                .hash_new_password(&obop_keys::hex(&obop_keys::random::<32>()))?,
            InstancePassword::Account => return Ok(()),
        };
        f.insert("admin_hash".into(), J::from(hash));
        Ok(())
    }

    /// Whether the account behind `token` has a password of its own (see `Auth::has_password`).
    /// A read the store refused is the error: the sign-up app asks again.
    pub fn account_has_password(&self, token: &str) -> Result<bool, String> {
        self.owner(token).and_then(|o| self.auth.has_password(&o))
    }

    /// Count a sign-up from `client` (an address) against the limit of its address. `Err` is the
    /// seconds until the hour of the first one ends. An empty address (a call that did not come
    /// over a socket) is not counted: there is nothing to key it on. The counter is keyed by a
    /// keyed hash of the address, so the database holds no address, and expires with the hour.
    pub fn signup_allowed(&self, client: &str) -> Result<(), u64> {
        // No key (an empty address, or a database that cannot make one): no limit. A limiter
        // must not take sign-up down with the database.
        let Some(key) = self.signup_key(client) else {
            return Ok(());
        };
        obop_storage::limit::hit(&*self.backend, &key, self.signup_limit(), 3_600_000)
            .inspect_err(|_| self.counts.signup_refused())
    }

    /// The counter of the sign-up limit for `client`: the keyed hash of its address bucket, so
    /// the database holds no address and nobody can read one back from it.
    fn signup_key(&self, client: &str) -> Option<String> {
        if client.is_empty() {
            return None;
        }
        keyed_ref(&self.backend, "signup-limit", &address_bucket(client))
            .ok()
            .map(|tag| format!("platform.signup:{tag}"))
    }

    /// [`Platform::signup`] for a client at `source` (a network address, empty when the call did
    /// not come over a socket). Both the account and its first sign-in cost a password hash, so
    /// it holds a place of the sign-in gate for both (`Auth::sign_up_place`).
    pub fn signup_from(&self, source: &str, email: &str, password: &str) -> Result<String, String> {
        let _place = self.auth.sign_up_place(source)?;
        self.signup(email, password)
    }

    /// Create an account and sign it in.
    pub fn signup(&self, email: &str, password: &str) -> Result<String, String> {
        if !email.contains('@') || email.len() > 120 {
            return Err("enter a valid email address".into());
        }
        self.auth.create_user(email, password, &[])?;
        self.auth.login(email, password)
    }

    pub fn login(&self, email: &str, password: &str) -> Result<String, String> {
        self.auth.login(email, password)
    }

    pub fn me(&self, token: &str) -> Result<String, String> {
        self.owner(token)
    }

    pub fn list(&self, token: &str) -> Result<Vec<Instance>, String> {
        let owner = self.owner(token)?;
        Ok(self
            .backend
            .list(TABLE)?
            .iter()
            .map(|(id, f)| Instance::from_fields(id, f))
            .filter(|i| i.owner == owner && i.status != "deleted")
            .collect())
    }

    /// Start an instance on `plan_id` with the legacy defaults: the Business plan's instance
    /// count, no payment step. Kept for the CLI and the tests that predate the plans (D110).
    pub fn create_instance(self: &Arc<Self>, token: &str, name: &str) -> Result<Instance, String> {
        self.create_instance_with(token, name, "business", plans::DEFAULT_AUTONOMY, false)
            .map(|(i, _)| i)
    }

    /// Create an instance on a plan (D110). With `pay` and billing set up, the record is made
    /// `awaiting_payment`, a Checkout session is made and its URL returned; provisioning starts
    /// when the paid event arrives. Without billing (or `pay` false) it provisions at once,
    /// which is for local use and tests.
    pub fn create_instance_with(
        self: &Arc<Self>,
        token: &str,
        name: &str,
        plan_id: &str,
        autonomy: u8,
        pay: bool,
    ) -> Result<(Instance, Option<String>), String> {
        self.create_instance_as(token, name, plan_id, autonomy, pay, None)
    }

    /// Optional direct login for an external account with hosted owner access.
    /// Without owner access an external account must choose a password. Accounts
    /// with a password always use their own.
    pub fn create_instance_as(
        self: &Arc<Self>,
        token: &str,
        name: &str,
        plan_id: &str,
        autonomy: u8,
        pay: bool,
        admin_password: Option<&str>,
    ) -> Result<(Instance, Option<String>), String> {
        // The free trial is a thing of its own (`trial`): no price, no subscription, no key.
        if plan_id == plans::TRIAL {
            return self
                .create_trial(token, name, autonomy, admin_password, None)
                .map(|i| (i, None));
        }
        // A control plane that offers the trial and has no Stripe has nothing to sell: an
        // instance made here for a plan would be free and would never end (OR-53).
        if self.billing().is_none() && self.trial_policy().is_some() {
            return Err(trial::PAID_NOT_OPEN.into());
        }
        let owner = self.owner(token)?;
        let slug = names::check(name).map_err(|e| e.message().to_string())?;
        let plan = plans::plan(plan_id).ok_or("choose a plan: solo, team or business")?;
        let access = self.instance_access(&owner, admin_password)?;
        let billing = if pay { self.billing() } else { None };
        if billing.is_some() {
            self.may_sell(plan, pay::PAYMENT_NOT_STARTED)?;
        }
        // Several control-plane processes may share the database: the name check and the insert
        // are one step, or two of them could both take the same name (B1).
        let names = self.backend.lock("platform.instances")?;
        let all: Vec<(String, Fields)> = self.backend.list(TABLE)?;
        let all: Vec<Instance> = all
            .iter()
            .map(|(id, f)| Instance::from_fields(id, f))
            .collect();
        if all.iter().any(|i| i.slug == slug && i.status != "deleted") {
            return Err(format!("the name {slug} is taken"));
        }
        room_for(&all, &owner, plan)?;
        self.refuse_an_ending_account(&owner)?;
        self.refuse_a_held_name(&slug)?;
        self.auth.password_hash(&owner).ok_or("account not found")?;
        let id = uuid::Uuid::now_v7().to_string();
        let status = if billing.is_some() {
            "awaiting_payment"
        } else {
            "provisioning"
        };
        let mut f = self.new_record(&owner, name, &slug, plan.id, status, autonomy);
        self.record_access(&mut f, access)?;
        self.backend.insert(TABLE, &id, &f)?;
        drop(names);
        let Some(b) = billing else {
            self.spawn_provision(&id);
            return Ok((Instance::from_fields(&id, &f), None));
        };
        match self.first_page(&*b, &id, &f, plan.id) {
            Ok(url) => Ok((Instance::from_fields(&id, &f), Some(url))),
            Err(e) => {
                // Nothing was charged, and nobody has the address of a page: give the name back.
                let mut p = Fields::new();
                p.insert("status".into(), J::from("deleted"));
                p.insert("deleted_at".into(), J::from(self.clock()));
                p.insert("admin_hash".into(), J::from(""));
                self.finish_record_if(&id, &p, &[("status", J::from("awaiting_payment"))]);
                eprintln!(
                    "platform: no Checkout page could be made for a new instance: {}",
                    recovery::redact(&e)
                );
                Err(pay::PAYMENT_NOT_STARTED.into())
            }
        }
    }

    /// Derive an independent launch key for this instance and this exact outside identity.
    /// A different account subsequently reusing the name cannot sign launches with the same key.
    fn launch_key(
        &self,
        owner: &str,
        id: &str,
    ) -> Result<obop_auth::oidc::hosted::SigningKey, String> {
        let identity = self
            .backend
            .get("auth_user", owner)?
            .and_then(|u| u.get("external")?.as_str().map(String::from))
            .ok_or("no external identity")?;
        let seed = platform_mac(
            &self.backend,
            "hosted-owner-v1",
            &format!("{id}\n{identity}"),
        )?;
        obop_auth::oidc::hosted::SigningKey::from_seed(&seed)
    }

    fn launch(&self, token: &str, id: &str) -> Result<J, String> {
        let principal = self
            .auth
            .resolve(token)
            .filter(|p| p.is_person() && !p.mfa_limited)
            .ok_or("not signed in")?;
        let instance = self.get(token, id)?;
        if !instance.owner_login || instance.status != "running" || instance.owner != principal.id {
            return Err("no such instance".into());
        }
        let target = url::Url::parse(&instance.url).map_err(|_| "invalid instance address")?;
        if target.scheme() != "https"
            && !(target.scheme() == "http" && google::on_this_machine(&instance.url))
        {
            return Err("invalid instance address".into());
        }
        let origin = self.public_url();
        let key = self.launch_key(&instance.owner, id)?;
        let ticket = key.ticket(
            &instance.owner,
            &origin,
            self.clock(),
            &obop_keys::hex(&obop_keys::random::<32>()),
        );
        Ok(
            json!({"action":format!("{}/api/auth/oidc/hosted",target.origin().ascii_serialization()),"ticket":ticket}),
        )
    }

    /// The record of a new instance: every field it starts with, for a paid instance and for a
    /// free trial (which adds `trial_ends_at`).
    fn new_record(
        &self,
        owner: &str,
        name: &str,
        slug: &str,
        plan: &str,
        status: &str,
        autonomy: u8,
    ) -> Fields {
        let mut f = Fields::new();
        for (k, v) in [
            ("owner", owner),
            ("name", name.trim()),
            ("slug", slug),
            ("status", status),
            ("url", ""),
            ("error", ""),
            ("external_id", ""),
            ("plan", plan),
            ("stripe_customer", ""),
            ("stripe_subscription", ""),
            // The subscriptions that ended on this record: a record that has this field says of
            // each payment whether it was for a subscription of its own (`pay`).
            ("ended_subscriptions", ""),
            ("stripe_checkout", ""),
            ("ai_key_id", ""),
        ] {
            f.insert(k.into(), J::from(v));
        }
        f.insert("autonomy".into(), J::from(autonomy));
        f.insert("paid_until".into(), J::from(0u64));
        f.insert(
            "image".into(),
            J::from(self.provisioner.image().unwrap_or_default()),
        );
        f.insert("created_at".into(), J::from(self.clock()));
        f
    }

    /// Refuse a name that is free on the records and held where the instances live, by something
    /// this control plane did not make (an instance from before its records). Asked last, under
    /// the lock of the names, so one call at a time reaches the provisioner. One that cannot
    /// answer refuses nothing: the set-up meets the name, fails, and leaves what holds it alone.
    pub(crate) fn refuse_a_held_name(&self, slug: &str) -> Result<(), String> {
        match self.provisioner.name_taken(slug) {
            Ok(false) => Ok(()),
            Ok(true) => Err(format!("the name {slug} is taken")),
            Err(e) => {
                eprintln!(
                    "platform: could not check whether the name {slug} is free: {}",
                    recovery::redact(&e)
                );
                Ok(())
            }
        }
    }

    /// One attempt at making an instance real: its update token, its AI key, then the
    /// provisioner. The caller (`recovery`) turns the result into `running`, a retry or `failed`
    /// and cleans up after a failure.
    fn provision(&self, id: &str) -> Result<provision::Provisioned, String> {
        let f = self.backend.get(TABLE, id)?.ok_or("no such instance")?;
        let g = |k: &str| f.get(k).and_then(J::as_str).unwrap_or("").to_string();
        let (owner, slug) = (g("owner"), g("slug"));
        // A free trial has no plan row and gets no AI key: the allowance is what a plan sells.
        let plan = match g("plan").as_str() {
            plans::TRIAL => None,
            p => Some(plans::plan(p).ok_or("the plan is unknown")?),
        };
        // The administrator of the instance is made with the account's password hash, or, for an
        // account that has no password (it signs in with Google), with a chosen or random hash
        // held on the record until the instance is running.
        let hash = match g("admin_hash") {
            h if !h.is_empty() => h,
            // What the record of such an account holds is the hash of a secret nobody kept: an
            // instance made with it would run and let nobody in.
            _ if !self.auth.has_password(&owner)? => {
                return Err("the password chosen for the instance is not on its record".into());
            }
            _ => self.auth.password_hash(&owner).ok_or("account not found")?,
        };
        // The instance's own update token (D63): handed to the provisioner once, kept here as
        // a hash.
        let update_token = update::new_token();
        self.store_update_token(id, &update_token)?;
        let mut ai = None;
        if let (Some(llm), Some(plan)) = (self.llm(), plan) {
            self.set_phase(id, "Creating the AI key");
            ai = Some(self.make_key(id, &f, plan, &*llm, &["provisioning"])?);
        }
        let launch_key = if f.get("owner_login").and_then(J::as_bool) == Some(true) {
            Some(self.launch_key(&owner, id)?.public())
        } else {
            None
        };
        let spec = InstanceSpec {
            launch_key,
            id: id.to_string(),
            slug,
            owner_email: owner,
            password_hash: hash,
            update_token,
            control_url: self.public_url(),
            ai,
            state_env: trial::state_env(&f),
        };
        let report = |ph: &str| self.set_phase(id, ph);
        // The provider's id of the service goes on the record the moment the service exists,
        // before the long wait for it to come up. A stop in that wait then leaves the id where
        // the clean-up of the next attempt reads it (`recovery::clean_up_attempt` hands it to the
        // provisioner's `delete`), so the retry never meets a service of its own that no record
        // names (audit PRX5, BIL3).
        let on_service = |ext: &str| {
            let mut p = Fields::new();
            p.insert("external_id".into(), J::from(ext));
            self.finish_record(id, &p);
        };
        self.provisioner.create_noting(&spec, &report, &on_service)
    }

    // ---- the instance's AI key (D110) -----------------------------------------------------

    /// Whether the reconciler must leave the instance alone: a thread of this process works on it,
    /// or the lease on its record has not run out (another process works on it).
    fn is_busy(&self, id: &str, f: &Fields) -> bool {
        self.is_active(id) || f.get("lease_until").and_then(J::as_u64).unwrap_or(0) > self.clock()
    }

    /// Retry every key change and subscription end that was refused. Called by a timer in
    /// `platform serve`. What an instance owes is read again for each one (`settle_key`), and an
    /// instance that something is working on (a set-up or a deletion with a live lease) is left
    /// to that work: a list made a moment ago must not decide what happens to a key that a thread
    /// has replaced since. Returns how many it asked about (those left alone are not counted).
    pub fn reconcile_keys(self: &Arc<Self>) -> usize {
        let owing: Vec<String> = self
            .backend
            .list(TABLE)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, f)| {
                !f.get("ai_sync")
                    .and_then(J::as_str)
                    .unwrap_or("")
                    .is_empty()
            })
            .map(|(id, _)| id)
            .collect();
        let keys = owing.iter().filter(|id| self.settle_key(id)).count();
        let cancels: Vec<String> = self
            .backend
            .list(TABLE)
            .unwrap_or_default()
            .into_iter()
            .filter(|(id, f)| {
                f.get("billing_sync").and_then(J::as_str) == Some("cancel") && !self.is_busy(id, f)
            })
            .map(|(id, _)| id)
            .collect();
        keys + cancels
            .iter()
            .filter(|id| self.end_what_is_owed(id))
            .count()
    }

    /// Run `reconcile` at once (what a restart left is taken up now) and then every `every`,
    /// for the life of the process. A step that panics ends neither the timer nor the other
    /// steps: whatever stops here is not retried by anybody until the next start.
    pub fn spawn_reconciler(self: &Arc<Self>, every: std::time::Duration) {
        let me = self.clone();
        std::thread::spawn(move || {
            let step = |f: &dyn Fn()| {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
            };
            loop {
                step(&|| {
                    me.reconcile();
                });
                step(&|| me.compare_services_when_due());
                step(&|| me.say_what_was_held_back());
                std::thread::sleep(every);
            }
        });
    }

    // ---- billing events (D110) ------------------------------------------------------------

    /// Set fields of a record whatever it holds. For tests.
    #[cfg(test)]
    fn patch(&self, id: &str, items: &[(&str, J)]) -> Result<(), String> {
        let mut p = Fields::new();
        for (k, v) in items {
            p.insert((*k).into(), v.clone());
        }
        self.backend.update(TABLE, id, &p).map(|_| ())
    }

    /// A webhook from Stripe: signature, then the event. The event's id is written down only
    /// after the event was applied, so one that failed (or whose process stopped half way) is
    /// never taken for a replay: Stripe's retry, or a resend from the Dashboard, applies it. An
    /// event that found nothing to apply to (the other Stripe's mode, an instance this control
    /// plane does not know) is answered and not written down either, so a resend after the key or
    /// the record is right applies it (audit BIL7). An event that was applied before is answered
    /// and left alone. Applying reads what Stripe says now (`settle`), so two deliveries of one
    /// event at the same time are harmless, and so is one that comes late. What became of it is
    /// counted for `/metrics` (`watch`).
    pub fn stripe_webhook(
        self: &Arc<Self>,
        header: &dyn Fn(&str) -> Option<String>,
        body: &[u8],
    ) -> Result<(), HookError> {
        // Everything Stripe sends has this header, so a request without it is a stranger's: it is
        // refused and logged like the others, and neither counts as a fault nor wakes anybody.
        let signed = header("stripe-signature").is_some();
        let outcome = self.take_webhook(header, body);
        self.counts.webhook(&outcome, signed);
        match outcome {
            // The refusals of `billing.rs` that write an alert line.
            Err(HookError::Unauthorized | HookError::Malformed) | Ok(watch::Webhook::WrongMode)
                if signed =>
            {
                self.tell(told::WEBHOOK_REFUSED);
            }
            Err(HookError::Failed(_)) => self.tell(told::WEBHOOK_NOT_APPLIED),
            _ => {}
        }
        outcome.map(drop)
    }

    fn take_webhook(
        self: &Arc<Self>,
        header: &dyn Fn(&str) -> Option<String>,
        body: &[u8],
    ) -> Result<watch::Webhook, HookError> {
        use obop_connectors::webhook::{Seen, VerifyError};
        let billing = self.billing().ok_or(HookError::NotConfigured)?;
        let ev = billing.verify(header, body, now())?;
        match Seen::seen(&*self.backend, "platform-stripe", &ev.id) {
            Ok(false) => {}
            Ok(true) => return Ok(watch::Webhook::Repeated),
            Err(_) => return Err(HookError::Unavailable("the database is busy".into())),
        }
        if self.apply_event(&ev).map_err(HookError::Failed)? == Outcome::Unmatched {
            // Answered, but not written down: whatever was missing (the right Stripe key, the
            // instance) may be there when the same event is sent again from the Dashboard.
            return Ok(watch::Webhook::of_event(&ev.kind, false));
        }
        match Seen::claim(&*self.backend, "platform-stripe", &ev.id, now()) {
            // Another delivery of the same event got there first: both applied it, once each.
            Ok(()) | Err(VerifyError::Replay) => {}
            // Not written down: a later delivery applies it again, which changes nothing.
            Err(e) => alerts::info(&format!("could not write down an applied event: {e}")),
        }
        Ok(watch::Webhook::of_event(&ev.kind, true))
    }

    /// Do what an event asks for: look at the page or the subscription it is about.
    fn apply_event(self: &Arc<Self>, ev: &billing::Event) -> Result<Outcome, String> {
        use billing::Kind;
        match &ev.kind {
            Kind::Page {
                instance,
                session,
                customer,
                subscription,
                failed,
            } => self.page_finished(
                instance,
                &pay::Finished {
                    page: session,
                    customer,
                    subscription,
                },
                *failed,
            ),
            Kind::Subscription {
                subscription,
                money_at,
            } => self.subscription_event(subscription, *money_at),
            Kind::Ignored => Ok(Outcome::Handled),
            Kind::WrongMode => Ok(Outcome::Unmatched),
        }
    }

    // ---- what the account holder does -----------------------------------------------------

    fn owned(&self, token: &str, id: &str) -> Result<(Instance, Fields), String> {
        let i = self.get(token, id)?;
        let f = self.backend.get(TABLE, id)?.ok_or("no such instance")?;
        Ok((i, f))
    }

    /// The Stripe customer portal of an instance's subscription.
    pub fn billing_portal(&self, token: &str, id: &str) -> Result<String, String> {
        let (_, f) = self.owned(token, id)?;
        let cus = f.get("stripe_customer").and_then(J::as_str).unwrap_or("");
        let b = self.billing().ok_or("billing is not set up")?;
        if cus.is_empty() {
            return Err("this instance has no subscription yet".into());
        }
        b.portal(cus, &format!("{}/app/", b.public_url()))
            .map_err(|e| {
                eprintln!("platform: Stripe refused the billing portal of instance {id}: {e}");
                BILLING_UNAVAILABLE.to_string()
            })
    }

    /// Move an instance to another plan: the subscription and the AI key follow. The new plan
    /// must allow the account's instance count. Only a running instance whose payments are up
    /// to date can change plan (an instance that is past due, suspended, not yet paid for, still
    /// being made, failed or being deleted cannot). What the instance is given is what Stripe
    /// says afterwards (`settle`): a cheaper plan at once, a dearer one when the difference was
    /// invoiced and paid (audit BIL4, PRX8). A payment that wants the person to do something
    /// leaves the change waiting, and the second value is the address of Stripe's page where it is
    /// paid. With billing on, an instance that has no subscription cannot change plan at all:
    /// there is no price to move, and the allowance would grow for nothing (audit BIL8). With
    /// billing off (a local trial) nothing is charged and the plan changes as before.
    pub fn change_plan_paying(
        self: &Arc<Self>,
        token: &str,
        id: &str,
        plan_id: &str,
    ) -> Result<(Instance, Option<String>), String> {
        let plan = plans::plan(plan_id).ok_or("choose a plan: solo, team or business")?;
        let (i, f) = self.owned(token, id)?;
        // A trial that could move to a plan would be a free instance that never ends: with no
        // Stripe nothing is charged for the move (OR-53).
        if i.plan == plans::TRIAL {
            return Err(trial::NO_PLAN_CHANGE.into());
        }
        if i.status != "running" {
            return Err(format!(
                "the plan can only be changed while the instance is running and its payments are up to date (it is {})",
                i.status.replace('_', " ")
            ));
        }
        // Back to the plan it is on takes back a change that waits for its payment.
        if i.plan == plan.id && i.pending_plan.is_empty() {
            return Ok((i, None));
        }
        let sub = f
            .get("stripe_subscription")
            .and_then(J::as_str)
            .unwrap_or("");
        if sub.is_empty() && self.billing().is_some() {
            return Err(PLAN_NEEDS_SUBSCRIPTION.into());
        }
        // A free trial is none of the instances a plan counts (`room_for`).
        let live = self
            .list(token)?
            .iter()
            .filter(|x| x.plan != plans::TRIAL)
            .count();
        if live > plan.instances {
            return Err(format!(
                "the {} plan allows {} instance{}; you have {live}",
                plan.name,
                plan.instances,
                if plan.instances == 1 { "" } else { "s" }
            ));
        }
        if !sub.is_empty() {
            if i.plan != plan.id {
                self.may_sell(plan, PLAN_CHANGE_FAILED)?;
            }
            self.billing()
                .ok_or("billing is not set up")?
                .change_plan(sub, plan.id)
                .map_err(|e| {
                    eprintln!("platform: Stripe refused a plan change of instance {id}: {e}");
                    PLAN_CHANGE_FAILED.to_string()
                })?;
            // What became of it is read from Stripe, and the instance gets that.
            let read = self.settle(id).map_err(|e| {
                eprintln!(
                    "platform: what became of a plan change of instance {id} could not be read: {e}"
                );
                BILLING_UNAVAILABLE.to_string()
            })?;
            let url = read.and_then(pay::invoice_of_the_change);
            return Ok((self.get(token, id)?, url));
        }
        // The plan and the change of the key's limits are written in one step, and the proxy is
        // asked after it.
        self.change_if(id, |_| {
            Some(Change::of(&[("plan", J::from(plan.id))]).owing("update"))
        })?;
        self.apply_key(id);
        Ok((self.get(token, id)?, None))
    }

    /// [`Platform::change_plan_paying`] without the address.
    pub fn change_plan(
        self: &Arc<Self>,
        token: &str,
        id: &str,
        plan_id: &str,
    ) -> Result<Instance, String> {
        self.change_plan_paying(token, id, plan_id).map(|(i, _)| i)
    }

    /// What the instance has used of this month's AI allowance.
    pub fn ai_usage(&self, token: &str, id: &str) -> Result<J, String> {
        let (i, f) = self.owned(token, id)?;
        let key = f.get("ai_key_id").and_then(J::as_str).unwrap_or("");
        let plan = plans::plan(&i.plan).ok_or("the plan is unknown")?;
        let llm = self.llm().ok_or("AI is not set up")?;
        if key.is_empty() {
            return Err("this instance has no AI key".into());
        }
        let info = llm.info(key).map_err(|e| {
            eprintln!("platform: the llmproxy could not report the AI usage of instance {id}: {e}");
            AI_USAGE_UNAVAILABLE.to_string()
        })?;
        Ok(json!({
            "spend_usd": info.spend_usd,
            "cap_usd": info.max_budget_usd.unwrap_or(f64::from(plan.ai_cap_usd)),
            "approx_tokens_used": plans::approx_tokens(info.spend_usd),
            "approx_tokens_cap": u64::from(plan.approx_tokens_m) * 1_000_000,
            "resets_at": info.resets_at,
        }))
    }

    /// Move every running instance to `image`, one at a time, oldest first, each only after the
    /// previous one answers its health check; the first failure stops the run and leaves the
    /// rest untouched. With `only`, just that instance (for a try-out, or a rollback to an
    /// older image). With `dry_run`, say what would happen and change nothing.
    pub fn upgrade_instances(
        &self,
        image: &str,
        only: Option<&str>,
        dry_run: bool,
        progress: provision::Progress,
    ) -> Result<UpgradeReport, String> {
        if image.is_empty() || image.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(
                "the image must be a reference such as ghcr.io/spacecorps/obop:<commit>".into(),
            );
        }
        let mut all: Vec<(String, u64, Fields)> = self
            .backend
            .list(TABLE)?
            .into_iter()
            .filter(|(_, f)| f.get("status").and_then(J::as_str) != Some("deleted"))
            .map(|(id, f)| {
                let at = f.get("created_at").and_then(J::as_u64).unwrap_or(0);
                (id, at, f)
            })
            .collect();
        all.sort_by_key(|(id, at, _)| (*at, id.clone()));
        if let Some(slug) = only
            && !all
                .iter()
                .any(|(_, _, f)| f.get("slug").and_then(J::as_str) == Some(slug))
        {
            return Err(format!("no instance {slug}"));
        }
        let mut report = UpgradeReport::default();
        for (id, _, f) in all {
            let i = Instance::from_fields(&id, &f);
            if only.is_some_and(|s| s != i.slug) {
                continue;
            }
            let ext = f
                .get("external_id")
                .and_then(J::as_str)
                .unwrap_or("")
                .to_string();
            let step = |outcome| UpgradeStep {
                slug: i.slug.clone(),
                from: i.image.clone(),
                to: image.to_string(),
                outcome,
            };
            if report.stopped {
                report.steps.push(step(UpgradeOutcome::NotAttempted));
            } else if i.status != "running" || ext.is_empty() {
                report
                    .steps
                    .push(step(UpgradeOutcome::Skipped(format!("it is {}", i.status))));
            } else if i.image == image {
                report.steps.push(step(UpgradeOutcome::Skipped(
                    "already on this image".into(),
                )));
            } else if dry_run {
                report.steps.push(step(UpgradeOutcome::WouldUpgrade));
            } else {
                progress(&format!("{}: upgrading to {image}", i.slug));
                let phase = |ph: &str| {
                    self.set_phase(&id, ph);
                    progress(&format!("{}: {ph}", i.slug));
                };
                let state = self.state_env_of(&id);
                let result = self
                    .provisioner
                    .upgrade_with(&i.slug, &ext, image, &state, &phase);
                let mut patch = Fields::new();
                patch.insert("phase".into(), J::from(""));
                match result {
                    Ok(()) => {
                        patch.insert("image".into(), J::from(image));
                        report.steps.push(step(UpgradeOutcome::Upgraded));
                    }
                    Err(e) => {
                        patch.insert(
                            "error".into(),
                            J::from(format!("upgrade to {image} failed: {e}")),
                        );
                        report.steps.push(step(UpgradeOutcome::Failed(e)));
                        report.stopped = true;
                    }
                }
                self.finish_record(&id, &patch);
            }
        }
        Ok(report)
    }

    /// The last write of a provisioning, deletion or upgrade that ran on a thread of its own:
    /// nobody is waiting for an answer, so a refusal by a busy store (D74) is waited out, up to
    /// about a minute, rather than leaving the instance `provisioning` or `deleting` for good.
    pub(crate) fn finish_record(&self, id: &str, patch: &Fields) {
        let r = obop_storage::fault::patiently(60, std::time::Duration::from_secs(1), || {
            self.backend.update(TABLE, id, patch)
        });
        if let Err(e) = r {
            eprintln!("platform: the record of instance {id} could not be updated: {e}");
        }
    }

    /// Apply `patch` to the record only if it still holds the values in `expect`
    /// (compare-and-set; a missing field equals null). `Ok(false)` when the record had moved on
    /// and nothing was written; `Err` when the store refused or failed.
    pub(crate) fn patch_if(
        &self,
        id: &str,
        patch: &Fields,
        expect: &[(&str, J)],
    ) -> Result<bool, String> {
        let step = obop_storage::Op::Patch {
            model: TABLE.into(),
            id: id.into(),
            patch: patch.clone(),
            expect: expect
                .iter()
                .map(|(k, v)| ((*k).to_string(), v.clone()))
                .collect(),
        };
        match self.backend.apply_checked(std::slice::from_ref(&step)) {
            Ok(()) => Ok(true),
            Err(obop_storage::ApplyError::Conflict { .. }) => Ok(false),
            Err(obop_storage::ApplyError::Storage(e)) => Err(e),
        }
    }

    /// Like `finish_record`, for a write that rests on a read taken before a slow call: the patch
    /// is applied only if the record still holds the values in `expect` (compare-and-set). False
    /// when it had moved on, or the write could not be made; nothing is written then.
    pub(crate) fn finish_record_if(&self, id: &str, patch: &Fields, expect: &[(&str, J)]) -> bool {
        let r = obop_storage::fault::patiently(60, std::time::Duration::from_secs(1), || {
            self.patch_if(id, patch, expect)
        });
        r.unwrap_or_else(|e| {
            eprintln!("platform: the record of instance {id} could not be updated: {e}");
            false
        })
    }

    /// Change a record as an event says, on the record as it is *now*. `decide` gets the record
    /// and answers what to write (`None`: nothing is to change); the write is a compare-and-set on
    /// the status `decide` saw, and on whatever else it names in `Change::expect`, so a change
    /// made meanwhile by a thread that does not take the event lock (a delete that has started,
    /// a set-up that has finished) is never written over with a status that came from an older
    /// copy. When the compare loses the record is read again and `decide` asked afresh. Returns
    /// the record as it was before the change, when one was made.
    fn change_if(
        &self,
        id: &str,
        decide: impl Fn(&Fields) -> Option<Change>,
    ) -> Result<Option<Fields>, String> {
        for _ in 0..5 {
            let Some(f) = self.backend.get(TABLE, id)? else {
                return Ok(None);
            };
            let Some(mut change) = decide(&f) else {
                return Ok(None);
            };
            // The change of the key is written in the same step, merged with what the record
            // owes already; the write then also rests on what it was merged with.
            if let Some(op) = change.owe {
                self.owe_key(&f, op, &mut change.patch, &mut change.expect);
            }
            if change.patch.is_empty() {
                return Ok(Some(f));
            }
            let mut expect = vec![("status", f.get("status").cloned().unwrap_or(J::Null))];
            expect.extend(change.expect.iter().map(|(k, v)| (*k, v.clone())));
            if self.patch_if(id, &change.patch, &expect)? {
                return Ok(Some(f));
            }
        }
        // The instance kept changing under the handler: an event is sent again, and a person who
        // asked for the change is told to ask again.
        Err(settle::KEPT_CHANGING.into())
    }

    fn set_phase(&self, id: &str, phase: &str) {
        let mut p = Fields::new();
        p.insert("phase".into(), J::from(phase));
        // A set-up or a deletion that is under way shows it is alive each time it reports.
        if let Ok(Some(f)) = self.backend.get(TABLE, id)
            && f.get("lease_until").and_then(J::as_u64).unwrap_or(0) > 0
        {
            p.insert(
                "lease_until".into(),
                J::from(self.clock() + self.retry_policy().lease),
            );
        }
        let _ = self.backend.update(TABLE, id, &p);
    }

    pub fn get(&self, token: &str, id: &str) -> Result<Instance, String> {
        let owner = self.owner(token)?;
        let f = self.backend.get(TABLE, id)?.ok_or("no such instance")?;
        let i = Instance::from_fields(id, &f);
        // Someone else's instance looks the same as one that does not exist.
        if i.owner != owner || i.status == "deleted" {
            Err("no such instance".into())
        } else {
            Ok(i)
        }
    }

    /// Start tearing an instance down. Returns at once with status `deleting`; the provisioner
    /// (a Sliplane service and a database, which takes a while) runs in the background and the
    /// record turns `deleted`, or `failed` so the delete can be retried. Asking again for a
    /// deletion whose thread is gone (the process stopped) takes it up again.
    pub fn delete_instance(self: &Arc<Self>, token: &str, id: &str) -> Result<Instance, String> {
        // Whose instance it is (and that it exists) is settled first; what it is doing is read
        // again in `start_deletion`, under the lock.
        self.get(token, id)?;
        self.start_deletion(id)
    }

    /// Start tearing the instance `id` down, whoever it belongs to: for its owner
    /// (`delete_instance`) and for an account that goes with all it has (`account_end`).
    pub(crate) fn start_deletion(self: &Arc<Self>, id: &str) -> Result<Instance, String> {
        // From the status that is read to `deleting` is one step under the lock that
        // the start of a set-up and the claims take too. A payment that arrives now either starts
        // the set-up first (the status read here is then `provisioning` and the delete is
        // refused) or finds the instance `deleting` and starts nothing: a set-up that began while
        // the delete was between its read and its write would leave a service running behind a
        // record that says it is gone (integration review F4).
        let guard = self.backend.lock("platform.instances")?;
        let f = self.backend.get(TABLE, id)?.ok_or("no such instance")?;
        let mut i = Instance::from_fields(id, &f);
        match i.status.as_str() {
            "deleted" => return Err("no such instance".into()),
            "deleting" => {
                drop(guard);
                self.spawn_delete(id);
                return Ok(i);
            }
            "provisioning" => return Err("wait until provisioning finishes".into()),
            _ => {}
        }
        // Nothing was ever made for an instance that was never paid for, so there is nothing to
        // tear down; but only when the record says so in every way: a service, a key or an
        // attempt that a set-up left (it ran, or is running) is always torn down.
        let held = |k: &str| f.get(k).and_then(J::as_str).is_some_and(|v| !v.is_empty());
        let num = |k: &str| f.get(k).and_then(J::as_u64).unwrap_or(0);
        let never_started = i.status == "awaiting_payment"
            && !held("external_id")
            && !held("ai_key_id")
            && num("provision_attempts") == 0
            && num("lease_until") == 0;
        let mut p = Fields::new();
        p.insert("status".into(), J::from("deleting"));
        p.insert("error".into(), J::from(""));
        p.insert("failure".into(), J::from(""));
        p.insert("phase".into(), J::from("Queued"));
        p.insert("delete_never_started".into(), J::from(never_started));
        p.insert("lease_until".into(), J::from(0u64));
        self.backend.update(TABLE, id, &p)?;
        drop(guard);
        i.status = "deleting".into();
        self.spawn_delete(id);
        Ok(i)
    }
}

/// What happened to one instance in `upgrade_instances`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpgradeOutcome {
    Upgraded,
    WouldUpgrade,
    Skipped(String),
    Failed(String),
    /// An earlier instance failed, so this one was left alone.
    NotAttempted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeStep {
    pub slug: String,
    pub from: String,
    pub to: String,
    pub outcome: UpgradeOutcome,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpgradeReport {
    pub steps: Vec<UpgradeStep>,
    /// A step failed; the ones after it were not attempted.
    pub stopped: bool,
}

/// The image reference for an upgrade: `arg` as it is when it names a registry path, else the
/// repository of `current` (the image new instances use) with `arg` as the tag.
pub fn resolve_image(arg: &str, current: Option<&str>) -> String {
    if arg.contains('/') {
        return arg.to_string();
    }
    let repo = current
        .map(|c| {
            // Keep a registry port (`host:5000/x`), drop only a trailing tag.
            match c.rsplit_once(':') {
                Some((r, tag)) if !tag.contains('/') => r.to_string(),
                _ => c.to_string(),
            }
        })
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| "ghcr.io/spacecorps/obop".to_string());
    format!("{repo}:{}", arg.trim_start_matches(':'))
}

/// The address of an instance's back office: its address and the provisioner's path
/// (`Provisioner::admin_path`). Empty while the instance has no address.
fn admin_url(url: &str, path: &str) -> String {
    if url.is_empty() {
        return String::new();
    }
    format!("{}{path}", url.trim_end_matches('/'))
}

/// An instance with the address of Stripe's page where something of it is to be paid now, if
/// anything is.
fn with_pay_url(i: &Instance, url: Option<String>) -> J {
    let mut j = i.to_json();
    j["pay_url"] = url.map_or(J::Null, J::from);
    j
}

/// Adapter that lets the HTTP layer drive the platform.
pub struct Api(pub Arc<Platform>);

impl obop_http::PlatformApi for Api {
    fn signup(&self, email: &str, password: &str) -> Result<String, String> {
        Platform::signup(&self.0, email, password)
    }
    fn signup_from(&self, source: &str, email: &str, password: &str) -> Result<String, String> {
        Platform::signup_from(&self.0, source, email, password)
    }
    fn trust_proxy(&self) -> bool {
        self.0.trust_proxy()
    }
    fn signup_allowed(&self, client: &str) -> Result<(), u64> {
        self.0.signup_allowed(client)
    }
    fn login(&self, email: &str, password: &str) -> Result<String, String> {
        Platform::login(&self.0, email, password)
    }
    fn login_step(
        &self,
        email: &str,
        password: &str,
    ) -> Result<obop_commands::LoginOutcome, String> {
        self.0.auth.login_step(email, password)
    }
    fn login_step_from(
        &self,
        source: &str,
        email: &str,
        password: &str,
    ) -> Result<obop_commands::LoginOutcome, String> {
        self.0.auth.login_step_from(source, email, password)
    }
    fn authenticator(&self) -> Option<Arc<dyn Authenticator>> {
        Some(self.0.authenticator())
    }
    fn me(&self, token: &str) -> Result<String, String> {
        Platform::me(&self.0, token)
    }
    fn has_password(&self, token: &str) -> Result<bool, String> {
        self.0.account_has_password(token)
    }
    fn launch(&self, token: &str, id: &str) -> Result<J, String> {
        self.0.launch(token, id)
    }
    fn owner_login_available(&self, provider: &str) -> bool {
        self.0.owner_login_available(provider)
    }
    fn external_provider(&self, email: &str) -> Result<Option<String>, String> {
        self.0.auth.external_provider(email)
    }
    fn external_enabled(&self, provider: Provider) -> bool {
        self.0.provider(provider).is_some()
    }
    fn external_secure(&self, provider: Provider) -> bool {
        self.0.provider(provider).is_some_and(|g| g.secure())
    }
    fn external_home(&self, provider: Provider) -> String {
        self.0
            .provider(provider)
            .map(|g| g.home().to_string())
            .unwrap_or_default()
    }
    fn external_start(
        &self,
        provider: Provider,
        client: &str,
    ) -> Result<obop_http::platform_google::GoogleStart, obop_http::platform_google::GoogleStartError>
    {
        self.0.external_begin(provider, client, false)
    }
    fn external_back(
        &self,
        provider: Provider,
        client: &str,
        q: &obop_http::platform_google::GoogleReturn,
        binder: &str,
    ) -> obop_http::platform_google::GoogleBack {
        self.0.external_back(provider, client, q, binder)
    }
    fn external_exchange(
        &self,
        provider: Provider,
        client: &str,
        code: &str,
        binder: &str,
    ) -> Result<obop_commands::LoginOutcome, obop_commands::MfaError> {
        self.0.external_exchange(provider, client, code, binder)
    }
    fn external_confirm_start(
        &self,
        provider: Provider,
        client: &str,
    ) -> Result<obop_http::platform_google::GoogleStart, obop_http::platform_google::GoogleStartError>
    {
        self.0.external_begin(provider, client, true)
    }
    fn delete_account(
        &self,
        token: &str,
        password: &str,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<usize, obop_commands::MfaError> {
        self.0.delete_account(token, password, code, recovery)
    }
    fn delete_account_external(
        &self,
        token: &str,
        client: &str,
        proof: Proof<'_>,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<usize, obop_commands::MfaError> {
        self.0
            .delete_account_external(token, client, proof, code, recovery)
    }
    fn list(&self, token: &str) -> Result<Vec<J>, String> {
        let path = self.0.provisioner.admin_path();
        Platform::list(&self.0, token).map(|v| {
            v.iter()
                .map(|i| {
                    let mut j = i.to_json();
                    // Where the person signs in to the instance: its back office, which is not
                    // always at the address itself (`Provisioner::admin_path`).
                    j["admin_url"] = J::from(admin_url(&i.url, path));
                    j
                })
                .collect()
        })
    }
    fn create(&self, token: &str, name: &str) -> Result<J, String> {
        Platform::create_instance(&self.0, token, name).map(|i| i.to_json())
    }
    fn delete(&self, token: &str, id: &str) -> Result<J, String> {
        Platform::delete_instance(&self.0, token, id).map(|i| i.to_json())
    }
    fn plans(&self) -> Result<J, String> {
        let mut j = plans::plans_json();
        // A plan whose price at Stripe is not the one of the table is not offered (`prices`).
        for p in j["plans"].as_array_mut().into_iter().flatten() {
            p["offered"] = J::Bool(self.0.offers(p["id"].as_str().unwrap_or("")));
        }
        // Whether a new instance starts with a payment (Stripe configured) or at once.
        let billing = self.0.billing().is_some();
        j["billing"] = J::Bool(billing);
        // The free trial (OR-53): how long it lasts, and whether there is room for one more now.
        j["trial"] = self.0.trial_policy().map_or(
            J::Null,
            |t| json!({"days": t.days, "open": self.0.trial_open()}),
        );
        // With no Stripe a plan cannot be bought: the cards are for the day it can.
        j["plans_open"] = J::Bool(billing || self.0.trial_policy().is_none());
        // Advertise each configured sign-in provider independently.
        j["google"] = J::Bool(self.0.provider(Provider::Google).is_some());
        j["microsoft"] = J::Bool(self.0.provider(Provider::Microsoft).is_some());
        Ok(j)
    }
    fn create_with(&self, token: &str, name: &str, body: &J) -> Result<J, String> {
        // Asked for no plan, a control plane that sells none starts the trial it offers.
        let default = if self.0.billing().is_none() && self.0.trial_policy().is_some() {
            plans::TRIAL
        } else {
            "solo"
        };
        let plan = body["plan"].as_str().unwrap_or(default);
        let autonomy = plans::parse_autonomy(&body["autonomy"])
            .ok_or("autonomy must be 0 (read only), 1 (draft), 2 (assistant) or 3 (full)")?;
        // The password for the instance's administrator, sent by an account that has none of its
        // own (it signs in with Google). An account with a password has no use for it.
        let password = body["admin_password"].as_str();
        let (i, checkout) = if let Some(value) = body.get("industry") {
            if plan != plans::TRIAL {
                return Err("industry presets require a trial".into());
            }
            let slug = value.as_str().ok_or("invalid industry")?;
            (
                self.0
                    .create_trial(token, name, autonomy, password, Some(slug))?,
                None,
            )
        } else {
            self.0
                .create_instance_as(token, name, plan, autonomy, true, password)?
        };
        // The instance fields stay at the top level for the clients that predate the plans;
        // `instance` and `checkout_url` are the D110 shape.
        let mut j = i.to_json();
        j["instance"] = i.to_json();
        j["checkout_url"] = checkout.map_or(J::Null, J::from);
        Ok(j)
    }
    fn stripe_webhook(
        &self,
        header: &dyn Fn(&str) -> Option<String>,
        body: &[u8],
    ) -> Result<(), obop_http::platform_billing::HookError> {
        Platform::stripe_webhook(&self.0, header, body)
    }
    fn billing_portal(&self, token: &str, id: &str) -> Result<J, String> {
        self.0
            .billing_portal(token, id)
            .map(|url| json!({"url": url}))
    }
    fn change_plan(&self, token: &str, id: &str, plan: &str) -> Result<J, String> {
        self.0
            .change_plan_paying(token, id, plan)
            .map(|(i, url)| with_pay_url(&i, url))
    }
    fn pay(&self, token: &str, id: &str) -> Result<J, String> {
        self.0.pay(token, id).map(|(i, url)| with_pay_url(&i, url))
    }
    fn subscribe(&self, token: &str, id: &str, plan: &str) -> Result<J, String> {
        self.0
            .subscribe(token, id, plan)
            .map(|url| json!({"checkout_url": url}))
    }
    fn ai_usage(&self, token: &str, id: &str) -> Result<J, String> {
        self.0.ai_usage(token, id)
    }
    fn releases(&self) -> Result<J, String> {
        Ok(self.0.feed_json())
    }
    fn update_status(&self, t: &str) -> Result<J, String> {
        Platform::update_status(&self.0, t)
    }
    fn update_start(&self, t: &str, version: &str, from: &str) -> Result<J, String> {
        Platform::update_start(&self.0, t, version, from)
    }
    fn update_rollback(&self, t: &str) -> Result<J, String> {
        Platform::update_rollback(&self.0, t)
    }
    fn ready(&self) -> Result<(), String> {
        self.0.backend.counter_get("health.ping").map(|_| ())
    }
    fn counts(&self) -> Option<obop_http::plane_counts::PlaneCounts> {
        Some(self.0.counts())
    }
    fn gauges(&self) -> Option<obop_http::plane_counts::PlaneGauges> {
        self.0.gauges()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use provision::Fake;

    fn platform() -> (Arc<Platform>, Arc<Fake>) {
        let backend = obop_storage::open("memory:").unwrap();
        let fake = Arc::new(Fake::default());
        (
            Platform::new(
                Arc::new(Auth::with_test_params(backend.clone())),
                backend,
                fake.clone(),
            ),
            fake,
        )
    }

    fn wait_for(p: &Platform, tok: &str, id: &str, status: &str) -> Instance {
        for _ in 0..3000 {
            let i = p.get(tok, id).unwrap();
            if i.status == status {
                return i;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("never reached {status}");
    }

    #[test]
    fn a_sign_up_limit_counts_each_address_and_keeps_none() {
        let (p, _) = platform();
        for n in 1..=SIGNUPS_PER_ADDRESS_PER_HOUR {
            assert!(p.signup_allowed("203.0.113.9").is_ok(), "sign-up {n}");
        }
        let wait = p.signup_allowed("203.0.113.9").unwrap_err();
        assert!((1..=3600).contains(&wait), "{wait}");
        // Another address is another visitor.
        assert!(p.signup_allowed("203.0.113.10").is_ok());
        // An IPv6 client holds its whole /64.
        for _ in 0..SIGNUPS_PER_ADDRESS_PER_HOUR {
            assert!(p.signup_allowed("2001:db8:1:2:aaaa::1").is_ok());
        }
        assert!(p.signup_allowed("2001:db8:1:2:bbbb::7").is_err());
        assert!(p.signup_allowed("2001:db8:1:3::1").is_ok());
        // No address, no key to count on: not limited.
        for _ in 0..20 {
            assert!(p.signup_allowed("").is_ok());
        }
        // The counter is keyed by a hash under the database's own secret: it holds no address,
        // is the same for one bucket, and differs between buckets and between databases.
        let a = p.signup_key("203.0.113.9").unwrap();
        // The key is the prefix and 16 hex digits: no dot and no colon, so no address of either
        // kind is in it. A search for a piece of the address ("2001") is not a check: 16 random
        // hex digits contain it by chance about once in 5,000 keys, and this test failed on one.
        let tag = a.strip_prefix("platform.signup:").expect("the prefix");
        assert!(
            tag.len() == 16 && tag.bytes().all(|b| b.is_ascii_hexdigit()),
            "{a}"
        );
        assert_eq!(Some(&a), p.signup_key("203.0.113.9").as_ref());
        assert_ne!(Some(&a), p.signup_key("203.0.113.10").as_ref());
        assert_eq!(
            p.signup_key("2001:db8:1:2:aaaa::1"),
            p.signup_key("2001:db8:1:2:bbbb::7")
        );
        assert!(p.signup_key("").is_none());
        let (other, _) = platform();
        assert_ne!(Some(&a), other.signup_key("203.0.113.9").as_ref());
        // The start says what the limit counts, until the operator says a proxy is in front.
        let said = |p: &Platform| {
            p.announce()
                .iter()
                .any(|l| l.contains("Sign-ups are limited"))
        };
        assert!(said(&p));
        p.set_trust_proxy(true);
        assert!(!said(&p));
    }

    #[test]
    fn an_ipv4_client_of_a_dual_stack_socket_keeps_its_own_bucket() {
        // `--addr [::]:8080` serves IPv4 and IPv6 on one socket, and the peer of an IPv4 client
        // is then its address written as an IPv4-mapped IPv6 one. That is the client's IPv4
        // address, not a member of one /64 that every IPv4 visitor would share.
        assert_eq!(address_bucket("::ffff:203.0.113.9"), "203.0.113.9");
        assert_eq!(
            address_bucket("::ffff:203.0.113.9"),
            address_bucket("203.0.113.9"),
            "one visitor, however its address is written"
        );
        assert_ne!(
            address_bucket("::ffff:203.0.113.9"),
            address_bucket("::ffff:198.51.100.7")
        );
        // An IPv6 address that is not a mapped one still counts by its /64.
        assert_eq!(address_bucket("2001:db8:1:2:aaaa::1"), "2001:db8:1:2::/64");
        assert_ne!(
            address_bucket("::ffff:203.0.113.9"),
            address_bucket("::1"),
            "a mapped address is no member of the bucket of ::/64"
        );
        // What the visitor sees: five sign-ups from one IPv4 client end that client's hour, and
        // nobody else's, whether it comes in over the mapped form or the plain one.
        let (p, _) = platform();
        for n in 1..=SIGNUPS_PER_ADDRESS_PER_HOUR {
            assert!(
                p.signup_allowed("::ffff:203.0.113.9").is_ok(),
                "sign-up {n}"
            );
        }
        assert!(p.signup_allowed("::ffff:203.0.113.9").is_err());
        assert!(p.signup_allowed("203.0.113.9").is_err(), "the same client");
        assert!(
            p.signup_allowed("::ffff:198.51.100.7").is_ok(),
            "another IPv4 client is not held up by the first"
        );
        assert!(p.signup_allowed("::ffff:192.0.2.44").is_ok());
    }

    #[test]
    fn slugs() {
        assert_eq!(
            slugify("  Acme Trading Ltd. ").as_deref(),
            Some("acme-trading-ltd")
        );
        assert_eq!(slugify("ab"), None);
        assert_eq!(slugify(&"x".repeat(31)), None);
        assert_eq!(slugify("a--b").as_deref(), Some("a-b"));
    }

    #[test]
    fn signup_then_instance_becomes_running_with_the_same_credentials() {
        let (p, fake) = platform();
        let tok = p
            .signup("ada@example.test", "correct horse battery")
            .unwrap();
        let i = p.create_instance(&tok, "Acme Trading").unwrap();
        assert_eq!(
            (i.status.as_str(), i.slug.as_str()),
            ("provisioning", "acme-trading")
        );
        let i = wait_for(&p, &tok, &i.id, "running");
        assert_eq!(i.url, "https://acme-trading.fake.test");
        let specs = fake.created.lock().unwrap();
        assert_eq!(specs[0].owner_email, "ada@example.test");
        assert!(
            specs[0].password_hash.starts_with("$argon2id$"),
            "the hash travels, never the password"
        );
    }

    #[test]
    fn delete_does_not_wait_for_the_provisioner() {
        let (p, fake) = platform();
        let t = p.signup("a@example.test", "correct horse battery").unwrap();
        let i = p.create_instance(&t, "alpha-one").unwrap();
        let i = wait_for(&p, &t, &i.id, "running");
        *fake.delete_delay.lock().unwrap() = std::time::Duration::from_millis(400);
        let started = std::time::Instant::now();
        let d = p.delete_instance(&t, &i.id).unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_millis(200),
            "returned before teardown finished"
        );
        assert_eq!(d.status, "deleting");
        // A second delete while it runs is harmless, and the name stays taken until it is done.
        assert_eq!(p.delete_instance(&t, &i.id).unwrap().status, "deleting");
        assert!(
            p.create_instance(&t, "alpha-one")
                .unwrap_err()
                .contains("taken")
        );
        wait_for_gone(&p, &t, &i.id);
        p.create_instance(&t, "alpha-one").unwrap();
    }

    #[test]
    fn a_busy_store_does_not_leave_an_instance_deleting_for_ever() {
        use obop_storage::testing::{Flaky, Mode};
        // D74: the provisioner finishes while the store refuses every call. Its last write is
        // waited out and lands when the store answers again; it is not dropped.
        let (flaky, backend) = Flaky::memory();
        let fake = Arc::new(Fake::default());
        let p = Platform::new(
            Arc::new(Auth::with_test_params(backend.clone())),
            backend,
            fake.clone(),
        );
        let t = p.signup("a@example.test", "correct horse battery").unwrap();
        let i = p.create_instance(&t, "alpha-one").unwrap();
        let i = wait_for(&p, &t, &i.id, "running");
        *fake.delete_delay.lock().unwrap() = std::time::Duration::from_millis(300);
        assert_eq!(p.delete_instance(&t, &i.id).unwrap().status, "deleting");
        flaky.set(Mode::All);
        // The provisioner is done after 300 ms; its final write is refused for a while.
        std::thread::sleep(std::time::Duration::from_millis(1500));
        assert!(flaky.refused() >= 1, "the final write met the busy store");
        flaky.set(Mode::Healthy);
        wait_for_gone(&p, &t, &i.id);
    }

    fn wait_for_gone(p: &Platform, tok: &str, id: &str) {
        for _ in 0..3000 {
            if p.get(tok, id).is_err() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("instance never disappeared");
    }

    #[test]
    fn a_failed_delete_is_reported_and_can_be_retried() {
        let (p, fake) = platform();
        let t = p.signup("a@example.test", "correct horse battery").unwrap();
        let i = p.create_instance(&t, "alpha-one").unwrap();
        wait_for(&p, &t, &i.id, "running");
        *fake.delete_fail.lock().unwrap() = Some("sliplane unreachable".into());
        p.delete_instance(&t, &i.id).unwrap();
        let failed = wait_for(&p, &t, &i.id, "failed");
        // The customer reads a neutral sentence; the provisioner's words stay on the record.
        assert_eq!(failed.error, recovery::DELETE_FAILED);
        let f = p.backend.get(TABLE, &i.id).unwrap().unwrap();
        assert!(
            f["failure"]
                .as_str()
                .unwrap()
                .contains("sliplane unreachable")
        );
        *fake.delete_fail.lock().unwrap() = None;
        p.delete_instance(&t, &i.id).unwrap();
        wait_for_gone(&p, &t, &i.id);
    }

    #[test]
    fn names_are_unique_and_accounts_are_capped() {
        let (p, _) = platform();
        let a = p.signup("a@example.test", "correct horse battery").unwrap();
        let b = p.signup("b@example.test", "another long password").unwrap();
        p.create_instance(&a, "alpha-one").unwrap();
        assert!(
            p.create_instance(&b, "alpha-one")
                .unwrap_err()
                .contains("taken")
        );
        assert!(p.create_instance(&a, "x").is_err());
        p.create_instance(&a, "alpha-two").unwrap();
        p.create_instance(&a, "alpha-three").unwrap();
        assert!(
            p.create_instance(&a, "alpha-four")
                .unwrap_err()
                .contains("instances")
        );
    }

    #[test]
    fn accounts_only_see_their_own_instances() {
        let (p, _) = platform();
        let a = p.signup("a@example.test", "correct horse battery").unwrap();
        let b = p.signup("b@example.test", "another long password").unwrap();
        let i = p.create_instance(&a, "alpha-one").unwrap();
        assert!(p.list(&b).unwrap().is_empty());
        assert_eq!(p.get(&b, &i.id).unwrap_err(), "no such instance");
        assert_eq!(
            p.delete_instance(&b, &i.id).unwrap_err(),
            "no such instance"
        );
        assert!(p.list("obop_forged").is_err());
    }

    #[test]
    fn failures_are_recorded_and_delete_frees_the_name() {
        let (p, fake) = platform();
        let t = p.signup("a@example.test", "correct horse battery").unwrap();
        *fake.fail_with.lock().unwrap() = Some("no capacity".into());
        let i = p.create_instance(&t, "alpha-one").unwrap();
        let i = wait_for(&p, &t, &i.id, "failed");
        assert_eq!(i.error, recovery::SETUP_FAILED);
        let f = p.backend.get(TABLE, &i.id).unwrap().unwrap();
        assert_eq!(f["failure"], "no capacity");
        let d = p.delete_instance(&t, &i.id).unwrap();
        assert_eq!(d.status, "deleting", "delete returns at once");
        for _ in 0..3000 {
            if p.list(&t).unwrap().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(p.list(&t).unwrap().is_empty());
        assert!(
            fake.deleted
                .lock()
                .unwrap()
                .contains(&"alpha-one".to_string())
        );
        *fake.fail_with.lock().unwrap() = None;
        p.create_instance(&t, "alpha-one").unwrap();
    }

    #[test]
    fn weak_passwords_and_duplicate_emails_are_rejected() {
        let (p, _) = platform();
        assert!(p.signup("nobody", "correct horse battery").is_err());
        assert!(p.signup("a@example.test", "short").is_err());
        p.signup("a@example.test", "correct horse battery").unwrap();
        assert!(
            p.signup("A@example.test", "correct horse battery")
                .unwrap_err()
                .contains("exists")
        );
    }
    fn running_instances(p: &Arc<Platform>, names: &[&str]) -> String {
        let tok = p
            .signup("ops@example.test", "correct horse battery")
            .unwrap();
        for name in names {
            let i = p.create_instance(&tok, name).unwrap();
            wait_for(p, &tok, &i.id, "running");
            // Creation order is what the upgrade follows: keep the timestamps apart.
            std::thread::sleep(std::time::Duration::from_millis(1100));
        }
        tok
    }

    #[test]
    fn upgrades_go_one_by_one_oldest_first_and_record_the_image() {
        let (p, fake) = platform();
        *fake.image.lock().unwrap() = Some("ghcr.io/spacecorps/obop:old".into());
        running_instances(&p, &["alpha-one", "alpha-two", "alpha-three"]);
        let seen = std::sync::Mutex::new(Vec::<String>::new());
        let r = p
            .upgrade_instances("ghcr.io/spacecorps/obop:new", None, false, &|l| {
                seen.lock().unwrap().push(l.into())
            })
            .unwrap();
        assert!(!r.stopped);
        let slugs: Vec<_> = r.steps.iter().map(|s| s.slug.as_str()).collect();
        assert_eq!(slugs, ["alpha-one", "alpha-two", "alpha-three"]);
        assert!(
            r.steps.iter().all(|s| s.outcome == UpgradeOutcome::Upgraded
                && s.from == "ghcr.io/spacecorps/obop:old")
        );
        assert_eq!(
            *fake.upgraded.lock().unwrap(),
            [
                (
                    "alpha-one".to_string(),
                    "ghcr.io/spacecorps/obop:new".to_string()
                ),
                ("alpha-two".into(), "ghcr.io/spacecorps/obop:new".into()),
                ("alpha-three".into(), "ghcr.io/spacecorps/obop:new".into()),
            ]
        );
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("alpha-two: upgrading"))
        );
        // A second run has nothing to do: they are on it.
        let again = p
            .upgrade_instances("ghcr.io/spacecorps/obop:new", None, false, &|_| {})
            .unwrap();
        assert!(
            again
                .steps
                .iter()
                .all(|s| matches!(&s.outcome, UpgradeOutcome::Skipped(w) if w.contains("already")))
        );
        assert_eq!(fake.upgraded.lock().unwrap().len(), 3);
    }

    #[test]
    fn the_first_failure_stops_the_run_and_leaves_the_rest_untouched() {
        let (p, fake) = platform();
        *fake.image.lock().unwrap() = Some("ghcr.io/spacecorps/obop:old".into());
        let tok = running_instances(&p, &["alpha-one", "alpha-two", "alpha-three"]);
        *fake.upgrade_fail_for.lock().unwrap() = Some("alpha-two".into());
        let r = p
            .upgrade_instances("ghcr.io/spacecorps/obop:new", None, false, &|_| {})
            .unwrap();
        assert!(r.stopped);
        let outcomes: Vec<_> = r.steps.iter().map(|s| s.outcome.clone()).collect();
        assert_eq!(outcomes[0], UpgradeOutcome::Upgraded);
        assert!(matches!(&outcomes[1], UpgradeOutcome::Failed(e) if e.contains("health check")));
        assert_eq!(outcomes[2], UpgradeOutcome::NotAttempted);
        assert_eq!(
            fake.upgraded.lock().unwrap().len(),
            1,
            "alpha-three was not touched"
        );
        // The record keeps what each instance runs, and says what failed.
        let list = p.list(&tok).unwrap();
        let img = |slug: &str| list.iter().find(|i| i.slug == slug).unwrap().image.clone();
        assert_eq!(img("alpha-one"), "ghcr.io/spacecorps/obop:new");
        assert_eq!(img("alpha-two"), "ghcr.io/spacecorps/obop:old");
        assert_eq!(img("alpha-three"), "ghcr.io/spacecorps/obop:old");
        assert!(
            list.iter()
                .find(|i| i.slug == "alpha-two")
                .unwrap()
                .error
                .contains("upgrade to")
        );
        // After the fault is fixed, the same command carries on where it stopped.
        *fake.upgrade_fail_for.lock().unwrap() = None;
        let r = p
            .upgrade_instances("ghcr.io/spacecorps/obop:new", None, false, &|_| {})
            .unwrap();
        assert!(!r.stopped);
        assert!(matches!(&r.steps[0].outcome, UpgradeOutcome::Skipped(_)));
        assert_eq!(fake.upgraded.lock().unwrap().len(), 3);
    }

    #[test]
    fn a_dry_run_changes_nothing_and_only_picks_one_instance() {
        let (p, fake) = platform();
        *fake.image.lock().unwrap() = Some("ghcr.io/spacecorps/obop:old".into());
        running_instances(&p, &["alpha-one", "alpha-two"]);
        let r = p
            .upgrade_instances("ghcr.io/spacecorps/obop:new", None, true, &|_| {})
            .unwrap();
        assert!(
            r.steps
                .iter()
                .all(|s| s.outcome == UpgradeOutcome::WouldUpgrade)
        );
        assert!(fake.upgraded.lock().unwrap().is_empty());
        let r = p
            .upgrade_instances(
                "ghcr.io/spacecorps/obop:old2",
                Some("alpha-two"),
                false,
                &|_| {},
            )
            .unwrap();
        assert_eq!(r.steps.len(), 1);
        assert_eq!(r.steps[0].slug, "alpha-two");
        assert_eq!(fake.upgraded.lock().unwrap().len(), 1);
        assert!(
            p.upgrade_instances("x:y", Some("nobody"), false, &|_| {})
                .unwrap_err()
                .contains("no instance")
        );
        assert!(
            p.upgrade_instances("bad image", None, false, &|_| {})
                .is_err()
        );
    }

    #[test]
    fn instances_that_are_not_running_are_skipped_and_a_provisioner_without_upgrades_says_so() {
        let (p, fake) = platform();
        let tok = running_instances(&p, &["alpha-one"]);
        let id = p.list(&tok).unwrap()[0].id.clone();
        *fake.delete_delay.lock().unwrap() = std::time::Duration::from_millis(800);
        p.delete_instance(&tok, &id).unwrap();
        let r = p.upgrade_instances("x/y:z", None, false, &|_| {}).unwrap();
        assert!(
            matches!(&r.steps[0].outcome, UpgradeOutcome::Skipped(w) if w.contains("deleting")),
            "{r:?}"
        );
        // The default provisioner cannot upgrade in place.
        struct Bare;
        impl Provisioner for Bare {
            fn create(
                &self,
                _: &InstanceSpec,
                _: provision::Progress,
            ) -> Result<provision::Provisioned, String> {
                Ok(provision::Provisioned {
                    external_id: "1".into(),
                    url: "u".into(),
                })
            }
            fn delete(
                &self,
                _: &str,
                _: &str,
                _: &str,
                _: provision::Progress,
            ) -> Result<(), String> {
                Ok(())
            }
        }
        assert!(
            Bare.upgrade("a", "1", "i", &|_| {})
                .unwrap_err()
                .contains("cannot upgrade")
        );
    }

    #[test]
    fn a_short_tag_is_resolved_against_the_repository_of_the_current_image() {
        assert_eq!(
            resolve_image("abc123", Some("ghcr.io/spacecorps/obop:old")),
            "ghcr.io/spacecorps/obop:abc123"
        );
        assert_eq!(
            resolve_image("abc123", Some("ghcr.io/spacecorps/obop")),
            "ghcr.io/spacecorps/obop:abc123"
        );
        assert_eq!(
            resolve_image("abc123", Some("localhost:5000/obop")),
            "localhost:5000/obop:abc123"
        );
        assert_eq!(
            resolve_image("abc123", None),
            "ghcr.io/spacecorps/obop:abc123"
        );
        assert_eq!(
            resolve_image("ghcr.io/other/obop:1", Some("ghcr.io/x/y:2")),
            "ghcr.io/other/obop:1"
        );
    }
}

#[cfg(test)]
mod update_tests;

#[cfg(test)]
mod hosted_tests;

#[cfg(test)]
mod recovery_tests;

#[cfg(test)]
mod subscribe_tests;

#[cfg(test)]
mod trial_tests;
