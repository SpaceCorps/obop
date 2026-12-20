//! The control plane: sign up, then get your own obop instance. Accounts reuse `obop-auth`;
//! instances are records, and a `Provisioner` makes them real (a local process, a Sliplane
//! service with its own database, or a fake for tests).

mod alerts;
pub mod billing;
#[cfg(test)]
mod billing_events_tests;
pub mod llmproxy;
pub mod plans;
pub mod provision;
pub mod settings;
pub mod sliplane;
#[cfg(test)]
mod testhttp;
pub mod update;

use obop_auth::Auth;
use obop_commands::Authenticator;
use obop_storage::{Backend, Fields};
use provision::{InstanceSpec, Provisioner};
use serde_json::{Value as J, json};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const TABLE: &str = "platform_instance";

/// What a customer is told when Stripe or the llmproxy refuses a call or cannot be reached. What
/// the upstream said goes to the log (it can name a key, a price or a customer) and never to the
/// customer (audit BIL12).
const BILLING_UNAVAILABLE: &str = "Billing is not available right now, try again later";
const PLAN_CHANGE_FAILED: &str = "The plan could not be changed right now; check your payment method in the billing portal and try again later";
const AI_USAGE_UNAVAILABLE: &str = "The AI allowance is not available right now, try again later";

/// The record fields that keep the time (Stripe's `created`) of the newest event applied to an
/// instance, one for the events that move its status and one for the plan events: Stripe does not
/// keep events in order, and an older one must not undo a newer one (audit BIL5).
const STATUS_EVENT_AT: &str = "stripe_event_at";
const PLAN_EVENT_AT: &str = "stripe_plan_event_at";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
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
}

impl Instance {
    pub fn to_json(&self) -> J {
        json!({"id": self.id, "name": self.name, "slug": self.slug, "status": self.status, "url": self.url, "error": self.error, "phase": self.phase,
            "plan": self.plan, "autonomy": self.autonomy, "paid_until": self.paid_until, "ai": self.ai, "billing": self.billing})
    }

    fn from_fields(id: &str, f: &Fields) -> Instance {
        let g = |k: &str| f.get(k).and_then(J::as_str).unwrap_or("").to_string();
        Instance {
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
}

/// A hash of the owner for the proxy's key metadata: no email, no name.
fn owner_hash(owner: &str) -> String {
    use sha2::{Digest, Sha256};
    obop_keys::hex(&Sha256::digest(owner.as_bytes())[..8])
}

/// `Some(slug)` when `name` can be a subdomain: 3 to 30 characters, lowercase letters, digits
/// and single hyphens inside.
pub fn slugify(name: &str) -> Option<String> {
    let s: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let s = s
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    (3..=30).contains(&s.len()).then_some(s)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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
        })
    }

    pub fn set_billing(&self, b: Option<Arc<dyn billing::Billing>>) {
        *self.billing.lock().unwrap() = b;
    }

    pub fn set_llmproxy(&self, l: Option<Arc<dyn llmproxy::LlmProxy>>) {
        *self.llm.lock().unwrap() = l;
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
        if self.billing().is_none() {
            v.push("WARNING: Stripe is not configured (OBOP_STRIPE_SECRET_KEY, OBOP_STRIPE_WEBHOOK_SECRET, OBOP_STRIPE_PRICE_*): instances are created at once and are not charged. Use this for local development only.".into());
        }
        if self.llm().is_none() {
            v.push("AI is not configured (OBOP_LLMPROXY_URL, OBOP_LLMPROXY_MASTER_KEY): instances get no AI key.".into());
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
        let owner = self.owner(token)?;
        let slug = slugify(name).ok_or("name must be 3 to 30 letters, digits or hyphens")?;
        let plan = plans::plan(plan_id).ok_or("choose a plan: solo, team or business")?;
        let billing = if pay { self.billing() } else { None };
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
        // The account's cap is the largest instance count among the plans it holds, the new one
        // included; every instance has a subscription of its own.
        let mine: Vec<&Instance> = all
            .iter()
            .filter(|i| i.owner == owner && i.status != "deleted")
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
        self.auth.password_hash(&owner).ok_or("account not found")?;
        let id = uuid::Uuid::now_v7().to_string();
        let status = if billing.is_some() {
            "awaiting_payment"
        } else {
            "provisioning"
        };
        let mut f = Fields::new();
        for (k, v) in [
            ("owner", owner.as_str()),
            ("name", name.trim()),
            ("slug", &slug),
            ("status", status),
            ("url", ""),
            ("error", ""),
            ("external_id", ""),
            ("plan", plan.id),
            ("stripe_customer", ""),
            ("stripe_subscription", ""),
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
        f.insert("created_at".into(), J::from(now()));
        self.backend.insert(TABLE, &id, &f)?;
        drop(names);
        let Some(b) = billing else {
            self.spawn_provision(&id);
            return Ok((Instance::from_fields(&id, &f), None));
        };
        let back = b.public_url();
        let made = b.checkout(&billing::CheckoutRequest {
            instance_id: id.clone(),
            plan: plan.id,
            success_url: format!("{back}/app/?checkout=success&instance={id}"),
            cancel_url: format!("{back}/app/?checkout=cancelled&instance={id}"),
        });
        match made {
            Ok(c) => Ok((Instance::from_fields(&id, &f), Some(c.url))),
            Err(e) => {
                // Nothing was charged: give the name back.
                let mut p = Fields::new();
                p.insert("status".into(), J::from("deleted"));
                self.finish_record(&id, &p);
                eprintln!("platform: Stripe refused a Checkout session: {e}");
                Err("payment could not be started, try again in a minute".into())
            }
        }
    }

    /// `awaiting_payment` to `provisioning`, once: two events (the checkout and the first
    /// invoice) arrive for one payment, and only the first starts the work.
    fn begin_provisioning(self: &Arc<Self>, id: &str) -> Result<bool, String> {
        let _g = self.backend.lock("platform.instances")?;
        let f = self.backend.get(TABLE, id)?.ok_or("no such instance")?;
        if f.get("status").and_then(J::as_str) != Some("awaiting_payment") {
            return Ok(false);
        }
        let mut p = Fields::new();
        p.insert("status".into(), J::from("provisioning"));
        self.backend.update(TABLE, id, &p)?;
        drop(_g);
        self.spawn_provision(id);
        Ok(true)
    }

    /// The background work of making an instance real: its update token, its AI key, then the
    /// provisioner. The record turns `running` or `failed`; a key made for an instance that did
    /// not start is deleted again.
    fn spawn_provision(self: &Arc<Self>, id: &str) {
        let (me, rec) = (self.clone(), id.to_string());
        std::thread::spawn(move || {
            let mut patch = Fields::new();
            let result = me.provision(&rec);
            match result {
                Ok(p) => {
                    patch.insert("status".into(), J::from("running"));
                    patch.insert("phase".into(), J::from(""));
                    patch.insert("url".into(), J::from(p.url));
                    patch.insert("external_id".into(), J::from(p.external_id));
                }
                Err(e) => {
                    patch.insert("status".into(), J::from("failed"));
                    patch.insert("phase".into(), J::from(""));
                    patch.insert("error".into(), J::from(e));
                    me.drop_key(&rec);
                }
            }
            me.finish_record(&rec, &patch);
        });
    }

    fn provision(&self, id: &str) -> Result<provision::Provisioned, String> {
        let f = self.backend.get(TABLE, id)?.ok_or("no such instance")?;
        let g = |k: &str| f.get(k).and_then(J::as_str).unwrap_or("").to_string();
        let (owner, slug) = (g("owner"), g("slug"));
        let plan = plans::plan(&g("plan")).ok_or("the plan is unknown")?;
        let autonomy = f
            .get("autonomy")
            .and_then(J::as_u64)
            .map_or(plans::DEFAULT_AUTONOMY, |a| a.min(3) as u8);
        let hash = self.auth.password_hash(&owner).ok_or("account not found")?;
        // The instance's own update token (D63): handed to the provisioner once, kept here as
        // a hash.
        let update_token = update::new_token();
        self.store_update_token(id, &update_token)?;
        let mut ai = None;
        if let Some(llm) = self.llm() {
            self.set_phase(id, "Creating the AI key");
            let k = llm
                .generate(&llmproxy::NewKey {
                    alias: format!("obop-{slug}"),
                    limits: llmproxy::KeyLimits::for_plan(plan),
                    instance: slug.clone(),
                    plan: plan.id.into(),
                    owner_hash: owner_hash(&owner),
                })
                .map_err(|e| format!("the AI key could not be made: {e}"))?;
            let mut p = Fields::new();
            p.insert("ai_key_id".into(), J::from(k.id.as_str()));
            self.backend.update(TABLE, id, &p)?;
            ai = Some(provision::AiEnv {
                base_url: llm.base_url(),
                key: k.secret,
                model: plan.default_model().into(),
                models: plan.models.iter().map(|m| (*m).to_string()).collect(),
                plan: plan.id.into(),
                autonomy,
            });
        }
        let spec = InstanceSpec {
            slug,
            owner_email: owner,
            password_hash: hash,
            update_token,
            control_url: self.public_url(),
            ai,
        };
        let report = |ph: &str| self.set_phase(id, ph);
        self.provisioner.create(&spec, &report)
    }

    // ---- the instance's AI key (D110) -----------------------------------------------------

    /// Delete the key of an instance that did not start, and forget it.
    fn drop_key(&self, id: &str) {
        self.sync_key(id, "delete");
    }

    /// Apply `op` (`update`, `unblock`, `block` or `delete`) to the instance's key. A refusal
    /// is remembered on the record (`ai_sync`) and retried by `reconcile_keys`, so a failed call
    /// never leaves a key that outlives its subscription for good.
    fn sync_key(&self, id: &str, op: &str) {
        let Ok(Some(f)) = self.backend.get(TABLE, id) else {
            return;
        };
        let key = f.get("ai_key_id").and_then(J::as_str).unwrap_or("");
        let mut p = Fields::new();
        if key.is_empty() {
            if !f
                .get("ai_sync")
                .and_then(J::as_str)
                .unwrap_or("")
                .is_empty()
            {
                p.insert("ai_sync".into(), J::from(""));
                self.finish_record(id, &p);
            }
            return;
        }
        let Some(llm) = self.llm() else {
            p.insert("ai_sync".into(), J::from(op));
            self.finish_record(id, &p);
            return;
        };
        let limits = plans::plan(f.get("plan").and_then(J::as_str).unwrap_or(""))
            .map(llmproxy::KeyLimits::for_plan);
        let r = match (op, limits) {
            ("block", _) => llm.block(key),
            ("delete", _) => llm.delete(key),
            ("unblock", Some(l)) => llm.update(key, &l).and_then(|()| llm.unblock(key)),
            ("update", Some(l)) => llm.update(key, &l),
            _ => Err("the plan is unknown".into()),
        };
        match r {
            Ok(()) => {
                p.insert("ai_sync".into(), J::from(""));
                if op == "delete" {
                    p.insert("ai_key_id".into(), J::from(""));
                }
            }
            Err(e) => {
                eprintln!("platform: the AI key of instance {id} could not be changed ({op}): {e}");
                p.insert("ai_sync".into(), J::from(op));
            }
        }
        self.finish_record(id, &p);
    }

    /// End the instance's Stripe subscription; a refusal is remembered and retried.
    fn cancel_subscription(&self, id: &str) {
        let Ok(Some(f)) = self.backend.get(TABLE, id) else {
            return;
        };
        let sub = f
            .get("stripe_subscription")
            .and_then(J::as_str)
            .unwrap_or("");
        if sub.is_empty() {
            return;
        }
        let mut p = Fields::new();
        match self
            .billing()
            .ok_or("billing is not set up".to_string())
            .and_then(|b| b.cancel(sub))
        {
            Ok(()) => {
                p.insert("billing_sync".into(), J::from(""));
                p.insert("stripe_subscription".into(), J::from(""));
            }
            Err(e) => {
                eprintln!("platform: the subscription of instance {id} could not be ended: {e}");
                p.insert("billing_sync".into(), J::from("cancel"));
            }
        }
        self.finish_record(id, &p);
    }

    /// Retry every key change and subscription end that was refused. Called by a timer in
    /// `platform serve`.
    pub fn reconcile_keys(&self) -> usize {
        let todo: Vec<(String, String)> = self
            .backend
            .list(TABLE)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(id, f)| {
                let op = f
                    .get("ai_sync")
                    .and_then(J::as_str)
                    .unwrap_or("")
                    .to_string();
                (!op.is_empty()).then_some((id, op))
            })
            .collect();
        for (id, op) in &todo {
            self.sync_key(id, op);
        }
        let cancels: Vec<String> = self
            .backend
            .list(TABLE)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, f)| f.get("billing_sync").and_then(J::as_str) == Some("cancel"))
            .map(|(id, _)| id)
            .collect();
        for id in &cancels {
            self.cancel_subscription(id);
        }
        todo.len() + cancels.len()
    }

    /// Run `reconcile_keys` every `every`, for the life of the process.
    pub fn spawn_reconciler(self: &Arc<Self>, every: std::time::Duration) {
        let me = self.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(every);
                me.reconcile_keys();
            }
        });
    }

    // ---- billing events (D110) ------------------------------------------------------------

    fn find_by(&self, field: &str, value: &str) -> Option<(String, Fields)> {
        if value.is_empty() {
            return None;
        }
        self.backend.list(TABLE).ok()?.into_iter().find(|(_, f)| {
            f.get(field).and_then(J::as_str) == Some(value)
                && f.get("status").and_then(J::as_str) != Some("deleted")
        })
    }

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
    /// event that was applied before is answered and left alone. Applying is idempotent, so two
    /// deliveries of one event at the same time are harmless: provisioning starts once (the
    /// status check under the instance lock in `begin_provisioning`), the rest sets what is
    /// already set.
    pub fn stripe_webhook(
        self: &Arc<Self>,
        header: &dyn Fn(&str) -> Option<String>,
        body: &[u8],
    ) -> Result<(), obop_http::platform_billing::HookError> {
        use obop_connectors::webhook::{Seen, VerifyError};
        use obop_http::platform_billing::HookError;
        let billing = self.billing().ok_or(HookError::NotConfigured)?;
        let ev = billing.verify(header, body, now())?;
        match Seen::seen(&*self.backend, "platform-stripe", &ev.id) {
            Ok(false) => {}
            Ok(true) => return Ok(()),
            Err(_) => return Err(HookError::Unavailable("the database is busy".into())),
        }
        self.apply_event(&ev).map_err(HookError::Failed)?;
        match Seen::claim(&*self.backend, "platform-stripe", &ev.id, now()) {
            // Another delivery of the same event got there first: both applied it, once each.
            Ok(()) | Err(VerifyError::Replay) => {}
            // Not written down: a later delivery applies it again, which changes nothing.
            Err(e) => alerts::info(&format!("could not write down an applied event: {e}")),
        }
        Ok(())
    }

    /// Hold the lock of one instance's events: no other delivery, in this process or another,
    /// changes the instance until the guard is dropped, so the check of an event's age and the
    /// change it makes are one step.
    fn event_lock(&self, id: &str) -> Result<obop_storage::LockGuard, String> {
        self.backend.lock(&format!("platform.event.{id}"))
    }

    /// Whether the event made at `created` may change instance `id` (record `f`): not when a
    /// newer event of the same kind of change was applied to it already. Events arrive in any
    /// order, and an old `invoice.paid` must not undo a newer cancellation. The time of the
    /// newest one is kept on the record in the field `marker`: [`STATUS_EVENT_AT`] orders the
    /// events that move the status (`invoice.paid`, `invoice.payment_failed`,
    /// `customer.subscription.deleted`) among themselves and [`PLAN_EVENT_AT`] orders
    /// `customer.subscription.updated` among itself, so that a payment event made a second later
    /// never shuts a plan change out. An event without a time is always taken.
    fn is_current(
        &self,
        id: &str,
        f: &Fields,
        created: Option<u64>,
        marker: &str,
    ) -> Result<bool, String> {
        let Some(t) = created else {
            return Ok(true);
        };
        let newest = f.get(marker).and_then(J::as_u64).unwrap_or(0);
        if t < newest {
            alerts::info("ignored a Stripe event that is older than one already applied");
            return Ok(false);
        }
        if t > newest {
            self.patch(id, &[(marker, J::from(t))])?;
        }
        Ok(true)
    }

    /// `paid_until` only moves forward: a late or repeated invoice cannot set it back.
    fn paid_until_to(&self, id: &str, f: &Fields, t: u64) -> Result<(), String> {
        if t > f.get("paid_until").and_then(J::as_u64).unwrap_or(0) {
            self.patch(id, &[("paid_until", J::from(t))])?;
        }
        Ok(())
    }

    /// The record of the instance a subscription belongs to, read again under its event lock;
    /// `None` when there is none (or it was deleted meanwhile).
    fn locked_by_subscription(
        &self,
        subscription: &str,
    ) -> Result<Option<(String, Fields, obop_storage::LockGuard)>, String> {
        let Some((id, _)) = self.find_by("stripe_subscription", subscription) else {
            return Ok(None);
        };
        let held = self.event_lock(&id)?;
        Ok(self
            .backend
            .get(TABLE, &id)?
            .filter(|f| f.get("status").and_then(J::as_str) != Some("deleted"))
            .map(|f| (id, f, held)))
    }

    fn apply_event(self: &Arc<Self>, ev: &billing::Event) -> Result<(), String> {
        use billing::Kind;
        match &ev.kind {
            Kind::CheckoutCompleted {
                instance,
                customer,
                subscription,
                paid,
            } => {
                let _held = self.event_lock(instance)?;
                let Some(f) = self.backend.get(TABLE, instance)? else {
                    alerts::info(
                        "ignored a Checkout Session for an instance this control plane does not know",
                    );
                    return Ok(());
                };
                if f.get("status").and_then(J::as_str) == Some("deleted") {
                    // Paid for an instance that was deleted meanwhile (its Checkout page stayed
                    // open): the subscription ends, but ending a subscription refunds nothing.
                    // Refunds stay manual, in Stripe's Dashboard, until one has been rehearsed in
                    // Stripe's test mode: this line is what tells the operator to make it.
                    if let Some(b) = self.billing() {
                        b.cancel(subscription)?;
                    }
                    alerts::alert(&format!(
                        "late payment for deleted instance, subscription cancelled, refund due (subscription {subscription})"
                    ));
                    return Ok(());
                }
                // The ids are kept whatever the payment says, so the later events find it.
                self.patch(
                    instance,
                    &[
                        ("stripe_customer", J::from(customer.as_str())),
                        ("stripe_subscription", J::from(subscription.as_str())),
                    ],
                )?;
                if *paid {
                    self.begin_provisioning(instance)?;
                } else {
                    // A bank debit takes days: nothing is made until the money is, which
                    // `checkout.session.async_payment_succeeded` or `invoice.paid` says.
                    alerts::info(
                        "a Checkout Session completed with its payment still open: waiting",
                    );
                }
            }
            Kind::CheckoutPaymentFailed { instance } => {
                alerts::alert(&format!(
                    "a delayed payment failed, the instance stays awaiting payment and nothing is provisioned (instance {instance})"
                ));
            }
            Kind::InvoicePaid {
                subscription,
                period_end,
            } => {
                let Some((id, f, _held)) = self.locked_by_subscription(subscription)? else {
                    return Ok(());
                };
                if let Some(t) = period_end {
                    self.paid_until_to(&id, &f, *t)?;
                }
                if !self.is_current(&id, &f, ev.created, STATUS_EVENT_AT)? {
                    return Ok(());
                }
                match f.get("status").and_then(J::as_str).unwrap_or("") {
                    "awaiting_payment" => {
                        self.begin_provisioning(&id)?;
                    }
                    s @ ("past_due" | "suspended") => {
                        let back = if f.get("url").and_then(J::as_str).unwrap_or("").is_empty() {
                            "failed"
                        } else {
                            "running"
                        };
                        self.patch(&id, &[("status", J::from(back))])?;
                        if s == "suspended" {
                            self.sync_key(&id, "unblock");
                        }
                    }
                    _ => {}
                }
            }
            Kind::PaymentFailed { subscription } => {
                let Some((id, f, _held)) = self.locked_by_subscription(subscription)? else {
                    return Ok(());
                };
                if self.is_current(&id, &f, ev.created, STATUS_EVENT_AT)?
                    && f.get("status").and_then(J::as_str) == Some("running")
                {
                    self.patch(&id, &[("status", J::from("past_due"))])?;
                }
            }
            Kind::SubscriptionDeleted { subscription } => {
                let Some((id, f, _held)) = self.locked_by_subscription(subscription)? else {
                    return Ok(());
                };
                if self.is_current(&id, &f, ev.created, STATUS_EVENT_AT)?
                    && !matches!(
                        f.get("status").and_then(J::as_str).unwrap_or(""),
                        "deleting" | "suspended"
                    )
                {
                    self.patch(
                        &id,
                        &[
                            ("status", J::from("suspended")),
                            ("suspended_at", J::from(now())),
                        ],
                    )?;
                    self.sync_key(&id, "block");
                }
            }
            Kind::SubscriptionUpdated {
                subscription,
                plan,
                period_end,
            } => {
                let Some((id, f, _held)) = self.locked_by_subscription(subscription)? else {
                    return Ok(());
                };
                if let Some(t) = period_end {
                    self.paid_until_to(&id, &f, *t)?;
                }
                if !self.is_current(&id, &f, ev.created, PLAN_EVENT_AT)? {
                    return Ok(());
                }
                if let Some(p) = plan.as_deref().filter(|p| {
                    plans::plan(p).is_some() && f.get("plan").and_then(J::as_str) != Some(*p)
                }) {
                    self.patch(&id, &[("plan", J::from(p))])?;
                    self.sync_key(&id, "update");
                }
            }
            Kind::Ignored => {}
        }
        Ok(())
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

    /// Move an instance to another plan: the subscription (when there is one) and the AI key
    /// follow. The new plan must allow the account's instance count. Only a running instance
    /// whose payments are up to date can change plan (an instance that is past due, suspended,
    /// not yet paid for, still being made, failed or being deleted cannot), and the new allowance
    /// is put on the key only after Stripe has confirmed the new price, which for a dearer plan
    /// means the difference was invoiced and paid (audit BIL4, PRX8).
    pub fn change_plan(&self, token: &str, id: &str, plan_id: &str) -> Result<Instance, String> {
        let plan = plans::plan(plan_id).ok_or("choose a plan: solo, team or business")?;
        let (i, f) = self.owned(token, id)?;
        if i.status != "running" {
            return Err(format!(
                "the plan can only be changed while the instance is running and its payments are up to date (it is {})",
                i.status.replace('_', " ")
            ));
        }
        if i.plan == plan.id {
            return Ok(i);
        }
        let live = self
            .list(token)?
            .iter()
            .filter(|x| x.status != "deleted")
            .count();
        if live > plan.instances {
            return Err(format!(
                "the {} plan allows {} instance{}; you have {live}",
                plan.name,
                plan.instances,
                if plan.instances == 1 { "" } else { "s" }
            ));
        }
        let sub = f
            .get("stripe_subscription")
            .and_then(J::as_str)
            .unwrap_or("");
        if !sub.is_empty() {
            self.billing()
                .ok_or("billing is not set up")?
                .change_plan(sub, plan.id)
                .map_err(|e| {
                    eprintln!("platform: Stripe refused a plan change of instance {id}: {e}");
                    PLAN_CHANGE_FAILED.to_string()
                })?;
        }
        self.patch(id, &[("plan", J::from(plan.id))])?;
        self.sync_key(id, "update");
        self.get(token, id)
    }

    /// What the instance has used of its AI allowance this period.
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
                let result = self.provisioner.upgrade(&i.slug, &ext, image, &phase);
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

    fn set_phase(&self, id: &str, phase: &str) {
        let mut p = Fields::new();
        p.insert("phase".into(), J::from(phase));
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
    /// record turns `deleted`, or `failed` with the reason so the delete can be retried.
    pub fn delete_instance(self: &Arc<Self>, token: &str, id: &str) -> Result<Instance, String> {
        let mut i = self.get(token, id)?;
        let never_started = i.status == "awaiting_payment";
        match i.status.as_str() {
            "deleting" => return Ok(i),
            "provisioning" => return Err("wait until provisioning finishes".into()),
            _ => {}
        }
        let f = self.backend.get(TABLE, id)?.ok_or("no such instance")?;
        let ext = f
            .get("external_id")
            .and_then(J::as_str)
            .unwrap_or("")
            .to_string();
        let mut p = Fields::new();
        p.insert("status".into(), J::from("deleting"));
        p.insert("error".into(), J::from(""));
        p.insert("phase".into(), J::from("Queued"));
        self.backend.update(TABLE, id, &p)?;
        i.status = "deleting".into();
        let (me, slug, rec) = (self.clone(), i.slug.clone(), id.to_string());
        std::thread::spawn(move || {
            let report = |ph: &str| me.set_phase(&rec, ph);
            let mut patch = Fields::new();
            patch.insert("phase".into(), J::from(""));
            let torn = if never_started {
                Ok(())
            } else {
                me.provisioner.delete(&slug, &ext, &report)
            };
            match torn {
                Ok(()) => {
                    patch.insert("status".into(), J::from("deleted"));
                }
                Err(e) => {
                    patch.insert("status".into(), J::from("failed"));
                    patch.insert("error".into(), J::from(format!("delete failed: {e}")));
                }
            }
            let deleted = patch.get("status").and_then(J::as_str) == Some("deleted");
            me.finish_record(&rec, &patch);
            if deleted {
                // The key and the subscription end with the instance (D110).
                me.sync_key(&rec, "delete");
                me.cancel_subscription(&rec);
            }
        });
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

/// Adapter that lets the HTTP layer drive the platform.
pub struct Api(pub Arc<Platform>);

impl obop_http::PlatformApi for Api {
    fn signup(&self, email: &str, password: &str) -> Result<String, String> {
        Platform::signup(&self.0, email, password)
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
    fn authenticator(&self) -> Option<Arc<dyn Authenticator>> {
        Some(self.0.authenticator())
    }
    fn me(&self, token: &str) -> Result<String, String> {
        Platform::me(&self.0, token)
    }
    fn list(&self, token: &str) -> Result<Vec<J>, String> {
        Platform::list(&self.0, token).map(|v| v.iter().map(Instance::to_json).collect())
    }
    fn create(&self, token: &str, name: &str) -> Result<J, String> {
        Platform::create_instance(&self.0, token, name).map(|i| i.to_json())
    }
    fn delete(&self, token: &str, id: &str) -> Result<J, String> {
        Platform::delete_instance(&self.0, token, id).map(|i| i.to_json())
    }
    fn plans(&self) -> Result<J, String> {
        let mut j = plans::plans_json();
        // Whether a new instance starts with a payment (Stripe configured) or at once.
        j["billing"] = J::Bool(self.0.billing().is_some());
        Ok(j)
    }
    fn create_with(&self, token: &str, name: &str, body: &J) -> Result<J, String> {
        let plan = body["plan"].as_str().unwrap_or("solo");
        let autonomy = plans::parse_autonomy(&body["autonomy"])
            .ok_or("autonomy must be 0 (read only), 1 (draft), 2 (assistant) or 3 (full)")?;
        let (i, checkout) = self
            .0
            .create_instance_with(token, name, plan, autonomy, true)?;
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
        self.0.change_plan(token, id, plan).map(|i| i.to_json())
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
        for _ in 0..200 {
            let i = p.get(tok, id).unwrap();
            if i.status == status {
                return i;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("never reached {status}");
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
        for _ in 0..300 {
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
        assert!(failed.error.contains("sliplane unreachable"));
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
        assert_eq!(i.error, "no capacity");
        let d = p.delete_instance(&t, &i.id).unwrap();
        assert_eq!(d.status, "deleting", "delete returns at once");
        for _ in 0..200 {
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
            fn delete(&self, _: &str, _: &str, _: provision::Progress) -> Result<(), String> {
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
