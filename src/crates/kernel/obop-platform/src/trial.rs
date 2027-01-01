//! The free trial of the hosted service (OR-53, `docs/DEPLOY.md` "The free trial").
//!
//! A trial is an instance that nobody pays for. A signed-in account asks for it, it is made at
//! once, and the control plane deletes it when its time is up. It exists so that a stranger can
//! try obop before there is anything to buy, and on a control plane that has no Stripe it is the
//! only kind of instance a person can make (`Platform::create_instance_with`). Free hosting that
//! never ends would be a different thing, and it would be paid for by whoever runs the server, so
//! three limits come with it, all read from the environment:
//!
//! * `OBOP_TRIAL_DAYS` is how long a trial lives, and switching it on is what makes the control
//!   plane offer trials at all;
//! * `OBOP_TRIAL_MAX_INSTANCES` is how many trial instances may exist at once (default 10), which
//!   is what keeps the trials from filling the server they share with everything else; 0 closes
//!   the trial to new starts while the ones that run go on to their end (the only way to stop new
//!   instances without leaving trial mode: a control plane with no trial and no Stripe makes free
//!   instances for anyone, as in local development);
//! * `OBOP_TRIAL_PER_ACCOUNT_PER_DAY` is how many trials one account may start in a day
//!   (default 5), so that making and deleting one in a loop is not a way to keep the provisioner
//!   busy.
//!
//! An account holds one live trial at a time. A set-up that failed holds no place: it was cleaned
//! up before it was marked `failed` and never had an address, so nothing of it is left to take
//! down, and a provider that is down cannot fill the places of the server with trials that never
//! ran. A trial has no AI key and no plan to
//! change; its record says `plan = "trial"` and `trial_ends_at` (seconds since the epoch). The
//! reconciler (`recover`) starts the deletion of a trial that has run out, with the same
//! teardown as a deletion the person asked for. With Stripe set up a trial can become a paid plan
//! in place (`subscribe`), and then it has no end any more.

use crate::alerts::told;
use crate::provision::StateEnv;
use crate::{Instance, Platform, TABLE, names, owner_ref, plans, recovery, status_of, subscribe};
use obop_connectors::net::{OUTBOUND_ENV, Outbound};
use obop_storage::Fields;
use serde_json::Value as J;
use std::sync::Arc;

/// Shared with the public directory and the sign-up form. Only the key crosses the API.
pub const INDUSTRY_ENV: &str = "OBOP_TRIAL_INDUSTRY";

pub fn industry_apps(slug: &str) -> Result<Vec<String>, String> {
    static CATALOG: std::sync::LazyLock<J> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../../packages/industries.json"))
            .expect("industry catalog")
    });
    serde_json::from_value(CATALOG[slug]["apps"].clone()).map_err(|_| "unknown industry".into())
}

/// The longest a trial may be set to live, in days.
pub const MAX_DAYS: u64 = 90;
/// How many trial instances may exist at once unless the operator says otherwise.
pub const DEFAULT_MAX_INSTANCES: usize = 10;
/// The most `OBOP_TRIAL_MAX_INSTANCES` may be. Its least is 0: no new trial.
pub const MAX_MAX_INSTANCES: usize = 1_000;
/// How many trials one account may start in a day unless the operator says otherwise.
pub const DEFAULT_PER_ACCOUNT_PER_DAY: u64 = 5;
/// The most `OBOP_TRIAL_PER_ACCOUNT_PER_DAY` may be.
pub const MAX_PER_ACCOUNT_PER_DAY: u64 = 100;

/// What a customer reads when a trial is refused. They are sentences the sign-up app has a rule
/// for (`web/apps/platform/src/serverMessage.ts`), so a change here is a change there.
pub const NOT_OFFERED: &str = "free trials are not offered here";
pub const ALREADY_HAVE: &str = "you already have a free trial; delete it to start another";
pub const FULL: &str = "free trials are full right now, try again later";
pub const TOO_MANY_TODAY: &str = "you have started too many trials today, try again tomorrow";
pub const PAID_NOT_OPEN: &str = "paid plans are not open yet, start the free trial";
pub const NO_PLAN_CHANGE: &str = "a free trial has no plan to change";

/// What a trial is on this control plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrialPolicy {
    /// How long a trial instance lives, in days.
    pub days: u64,
    /// How many trial instances may exist at once on this control plane.
    pub max_instances: usize,
    /// How many trials one account may start in a day.
    pub per_account_per_day: u64,
}

impl TrialPolicy {
    /// How long a trial lives, in seconds.
    pub fn lifetime_secs(&self) -> u64 {
        self.days * 86_400
    }
}

/// The trial from the settings: `Ok(None)` when `OBOP_TRIAL_DAYS` is not set (no trials), an error
/// naming the setting when a number is not a whole number in its range, or when a limit is given
/// without the trial it limits.
pub fn policy_from(env: &dyn Fn(&str) -> Option<String>) -> Result<Option<TrialPolicy>, String> {
    let get = |k: &str| {
        env(k)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let number = |k: &str, lo: u64, hi: u64| -> Result<Option<u64>, String> {
        match get(k) {
            None => Ok(None),
            Some(v) => match v.parse::<u64>() {
                Ok(n) if (lo..=hi).contains(&n) => Ok(Some(n)),
                _ => Err(format!("{k} must be a whole number from {lo} to {hi}")),
            },
        }
    };
    let days = number("OBOP_TRIAL_DAYS", 1, MAX_DAYS)?;
    let max = number("OBOP_TRIAL_MAX_INSTANCES", 0, MAX_MAX_INSTANCES as u64)?;
    let per_day = number("OBOP_TRIAL_PER_ACCOUNT_PER_DAY", 1, MAX_PER_ACCOUNT_PER_DAY)?;
    let Some(days) = days else {
        if max.is_some() || per_day.is_some() {
            return Err("OBOP_TRIAL_MAX_INSTANCES and OBOP_TRIAL_PER_ACCOUNT_PER_DAY need OBOP_TRIAL_DAYS (without it there are no trials to limit)".into());
        }
        return Ok(None);
    };
    Ok(Some(TrialPolicy {
        days,
        max_instances: max.map_or(DEFAULT_MAX_INSTANCES, |n| n as usize),
        per_account_per_day: per_day.unwrap_or(DEFAULT_PER_ACCOUNT_PER_DAY),
    }))
}

impl Platform {
    /// Switch the free trial on (`Some`) or off. It is read from the settings by
    /// `configure_with`; tests set it directly.
    pub fn set_trial(&self, policy: Option<TrialPolicy>) {
        *self
            .trial
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = policy;
    }

    /// The trial this control plane offers, if any.
    pub fn trial_policy(&self) -> Option<TrialPolicy> {
        *self
            .trial
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether a new trial could be started now: the trial is on and there is room for one more.
    /// What the sign-up app asks before it shows the form.
    pub fn trial_open(&self) -> bool {
        let Some(p) = self.trial_policy() else {
            return false;
        };
        self.backend
            .list(TABLE)
            .is_ok_and(|all| all.iter().filter(|(_, f)| is_live_trial(f)).count() < p.max_instances)
    }

    /// Start a free trial instance for the signed-in account: `name` is the one it will be known
    /// by, and `autonomy` how much the agent does on its own (0 to 3). It is made at once and
    /// ends `trial_days` later. Refused when trials are off, when the account already holds one
    /// that is not deleted, when the server holds as many as it may, or when the account has
    /// started too many today.
    pub(crate) fn create_trial(
        self: &Arc<Self>,
        token: &str,
        name: &str,
        autonomy: u8,
        admin_password: Option<&str>,
        industry: Option<&str>,
    ) -> Result<Instance, String> {
        let policy = self.trial_policy().ok_or(NOT_OFFERED)?;
        if let Some(key) = industry {
            industry_apps(key)?;
        }
        let owner = self.owner(token)?;
        let slug = names::check(name).map_err(|e| e.message().to_string())?;
        self.auth.password_hash(&owner).ok_or("account not found")?;
        let access = self.instance_access(&owner, admin_password)?;
        // The name, the two caps and the insert are one step, or two processes could both take
        // the last place (B1).
        let held = self.backend.lock("platform.instances")?;
        let all = self.backend.list(TABLE)?;
        if all.iter().any(|(_, f)| {
            f.get("slug").and_then(J::as_str) == Some(slug.as_str()) && status_of(f) != "deleted"
        }) {
            return Err(format!("the name {slug} is taken"));
        }
        let trials: Vec<&Fields> = all
            .iter()
            .map(|(_, f)| f)
            .filter(|f| is_live_trial(f))
            .collect();
        if trials
            .iter()
            .any(|f| f.get("owner").and_then(J::as_str) == Some(owner.as_str()))
        {
            return Err(ALREADY_HAVE.into());
        }
        if trials.len() >= policy.max_instances {
            return Err(FULL.into());
        }
        self.refuse_an_ending_account(&owner)?;
        self.refuse_a_held_name(&slug)?;
        // The day's count comes last: it is the only check that spends something, so a refusal
        // above leaves the person their tries.
        let counter = format!("platform.trial:{}", owner_ref(&self.backend, &owner)?);
        obop_storage::limit::hit(
            &*self.backend,
            &counter,
            policy.per_account_per_day,
            86_400_000,
        )
        .map_err(|_| TOO_MANY_TODAY.to_string())?;
        let id = uuid::Uuid::now_v7().to_string();
        let mut f = self.new_record(&owner, name, &slug, plans::TRIAL, "provisioning", autonomy);
        f.insert(
            "trial_ends_at".into(),
            J::from(self.clock() + policy.lifetime_secs()),
        );
        if let Some(key) = industry {
            f.insert("industry".into(), J::from(key));
        }
        self.record_access(&mut f, access)?;
        self.backend.insert(TABLE, &id, &f)?;
        drop(held);
        self.spawn_provision(&id);
        Ok(Instance::from_fields(&id, &f))
    }

    /// Start the deletion of a trial whose time is up, with the teardown a deletion the person
    /// asked for has. Only a trial that is `running` or `failed` is taken (one that is being set up
    /// is let finish, and one that is being deleted is already on its way); what is read here is
    /// read again under the lock, so a trial that was just deleted or paid for is left alone, and
    /// so is one whose payment may still come (`subscribe::kept_until`). When somebody opened a
    /// payment page for it, or a payment is on its way, Stripe is asked first, with no lock held: a
    /// payment whose event never came makes it a plan instead. While Stripe does not answer such a
    /// trial waits for the next pass, for as long as it would wait for a payment on its way.
    /// True when the deletion was started.
    pub(crate) fn expire_trial(self: &Arc<Self>, id: &str, at: u64) -> bool {
        let due = |f: &Fields| {
            let ends = subscribe::kept_until(f);
            ends > 0 && at >= ends && matches!(status_of(f), "running" | "failed")
        };
        let text = |f: &Fields, k: &str| -> String {
            f.get(k).and_then(J::as_str).unwrap_or("").to_string()
        };
        let Ok(Some(f)) = self.backend.get(TABLE, id) else {
            return false;
        };
        if !due(&f) {
            return false;
        }
        let asked =
            !text(&f, "stripe_subscription").is_empty() || !text(&f, "stripe_checkout").is_empty();
        if asked
            && self.billing().is_some()
            && let Err(e) = self.look(id)
        {
            eprintln!(
                "platform: the trial of instance {id} has ended and Stripe cannot be asked about its payment: {}",
                recovery::redact(&e)
            );
            let ends = f.get("trial_ends_at").and_then(J::as_u64).unwrap_or(0);
            if at < ends + subscribe::PAYMENT_ON_ITS_WAY_SECS {
                return false;
            }
        }
        // A trial becomes a plan, and a deletion begins, under this lock.
        let Ok(held) = self.backend.lock("platform.instances") else {
            return false;
        };
        let Ok(Some(f)) = self.backend.get(TABLE, id) else {
            return false;
        };
        if !due(&f) {
            return false;
        }
        let mut p = Fields::new();
        p.insert("status".into(), J::from("deleting"));
        p.insert("error".into(), J::from(""));
        p.insert("failure".into(), J::from(""));
        p.insert("phase".into(), J::from("Queued"));
        p.insert("delete_never_started".into(), J::from(false));
        p.insert("lease_until".into(), J::from(0u64));
        // A page that was opened, or finished, since the record was read is written without the
        // lock: it makes this lose, and the next pass decides with it in view.
        let seen = |k: &'static str| (k, f.get(k).cloned().unwrap_or(J::Null));
        let expect = [
            seen("status"),
            seen("plan"),
            seen("stripe_subscription"),
            seen("stripe_checkout"),
        ];
        if !matches!(self.patch_if(id, &p, &expect), Ok(true)) {
            return false;
        }
        drop(held);
        eprintln!("platform: the trial of instance {id} has ended; it is being deleted");
        let sub = text(&f, "stripe_subscription");
        if !sub.is_empty() {
            // The money did not come in all this time, or Stripe could not be asked, or it was
            // paid at a price that is none of ours: the end of the subscription looks once more,
            // and a payment that arrives later has to be found there by hand.
            self.alert(told::UNPAID_EXPIRED, format!(
                "the trial of instance {id} ended while a payment for it was open; its subscription ({sub}) ends with it; check Stripe for a payment that needs a refund"
            ));
        }
        self.spawn_delete(id);
        true
    }
}

/// Whether the instance of this record may send mail, call webhooks and connect to other services
/// (D117): a free trial may not, because anybody can start one with a mail address. `None` for an
/// instance with no plan: an operator registered it, and its settings are the operator's.
fn outbound(f: &Fields) -> Option<Outbound> {
    match f.get("plan").and_then(J::as_str).unwrap_or("") {
        "" => None,
        plans::TRIAL => Some(Outbound::Trial),
        _ => Some(Outbound::Open),
    }
}

/// The settings of an instance that follow from the state of its record. The one place that
/// decides them: whatever gives an instance its settings (the set-up, an upgrade, a change of its
/// plan) hands these over with them, and each is written out, "on" too, because a change of
/// settings adds to the ones there are and takes none away.
pub(crate) fn state_env(f: &Fields) -> StateEnv {
    outbound(f)
        .into_iter()
        .flat_map(|o| {
            // The stored security policy still takes precedence. Restore the
            // normal admin default on conversion to a paid plan.
            let admins = if matches!(o, Outbound::Trial) {
                "0"
            } else {
                "1"
            };
            [
                (OUTBOUND_ENV, o.as_str().to_string()),
                ("OBOP_REQUIRE_MFA_FOR_ADMINS", admins.to_string()),
            ]
        })
        .chain(
            f.get("industry")
                .and_then(J::as_str)
                .map(|key| (INDUSTRY_ENV, key.to_owned())),
        )
        .collect()
}

impl Platform {
    /// [`state_env`] of the instance `id` as its record is now. None when the record cannot be
    /// read: the settings the instance has stay as they are.
    pub(crate) fn state_env_of(&self, id: &str) -> StateEnv {
        self.backend
            .get(TABLE, id)
            .ok()
            .flatten()
            .map(|f| state_env(&f))
            .unwrap_or_default()
    }
}

/// A trial that still holds its place: any record of a trial that is not `deleted`, except a
/// set-up that failed. That one was cleaned up before it was marked `failed` and has no address
/// (`url` is empty), so it holds no service and no database; the person is told to delete it, and
/// until then it holds only its name. A trial whose deletion failed keeps its address and counts,
/// and so does one that is being deleted: its service or its database may still be there.
pub(crate) fn is_live_trial(f: &Fields) -> bool {
    if f.get("plan").and_then(J::as_str) != Some(plans::TRIAL) {
        return false;
    }
    match status_of(f) {
        "deleted" => false,
        "failed" => f
            .get("url")
            .and_then(J::as_str)
            .is_some_and(|u| !u.is_empty()),
        _ => true,
    }
}
