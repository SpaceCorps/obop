//! The end of an account of this control plane (D115, AA7; `docs/DEPLOY.md` "Deleting an
//! account"): a person deletes the account they signed up with, or the operator does it for them.
//!
//! What goes: every instance with everything in it, the account with its password and all that is
//! signed in to it, the lines of the security log about it, and what names the person on the
//! records of the instances (the address, the name they gave, the address of the instance). What
//! stays is a record that names nobody: that an instance existed, when, on which plan, whether it
//! was ever set up, and the id of its customer at Stripe.
//!
//! An instance takes minutes to take down, so this is a job. A note ([`ENDING`]) is written first
//! and goes last, in one step with the account itself. From the note on nobody signs in to the
//! account and it makes no instance. Every deletion of an instance and every pass of the reconciler
//! goes on with the notes that are there, so a stop at any point is made good, and doing a step
//! twice changes nothing.

use crate::alerts::told;
use crate::{Instance, Platform, TABLE, status_of, update};
use obop_auth::{Auth, EVENT_TABLE};
use obop_commands::{MfaError, audit};
use obop_storage::{Backend, Fields, Op};
use serde_json::Value as J;
use std::sync::Arc;

/// The accounts that are being deleted, by name.
pub(crate) const ENDING: &str = "platform_account_end";
/// Held while the end of an account is finished. One for all, because the name of a lock is kept
/// for a while and must not be somebody's address.
const LOCK: &str = "platform.account_end";
/// How long the end of an account may take before the operator is told, and then how often.
const SLOW_SECS: u64 = 86_400;

/// Why an account cannot be deleted. The sign-up app has a rule for it (`serverMessage.ts`).
pub const ADMINISTRATOR: &str = "an administrator account cannot be deleted here";
/// What a request says that comes a moment after its account began to go.
pub const BEING_DELETED: &str = "this account is being deleted";
/// The person has none of our passwords and proved to be somebody else at Google.
pub const OTHER_GOOGLE: &str = "that is not the Google account this account signs in with";

/// What names a person on the record of an instance that is gone, or can hold such a name. The
/// provider's handle of the service is among them: a provider may make it from the address, and
/// it is the handle of something that is no more.
const NAMES: [&str; 10] = [
    "owner",
    "name",
    "slug",
    "url",
    "external_id",
    "admin_hash",
    "error",
    "failure",
    "update_error",
    "phase",
];

fn text<'a>(f: &'a Fields, k: &str) -> &'a str {
    f.get(k).and_then(J::as_str).unwrap_or("")
}

fn number(f: &Fields, k: &str) -> u64 {
    f.get(k).and_then(J::as_u64).unwrap_or(0)
}

/// The name of an account as it is kept.
fn clean(name: &str) -> String {
    name.trim().to_lowercase()
}

fn later(e: &str) {
    eprintln!("platform: the deletion of an account goes on at the next pass: {e}");
}

/// What there is of an account.
#[derive(Debug, Clone)]
pub struct Found {
    /// The account is there.
    pub account: bool,
    /// Its deletion has begun.
    pub ending: bool,
    /// Its instances that still stand.
    pub standing: Vec<Instance>,
    /// How many records of instances that are gone still name it.
    pub gone: usize,
}

impl Found {
    /// There is nothing about the account here.
    pub fn is_nothing(&self) -> bool {
        !self.account && !self.ending && self.standing.is_empty() && self.gone == 0
    }
}

/// What there is of the account `name`, for the operator to read before it goes.
pub fn look(b: &dyn Backend, name: &str) -> Result<Found, String> {
    let name = clean(name);
    let mine: Vec<Instance> = b
        .list(TABLE)?
        .iter()
        .filter(|(_, f)| text(f, "owner") == name)
        .map(|(id, f)| Instance::from_fields(id, f))
        .collect();
    let (gone, standing): (Vec<_>, Vec<_>) = mine.into_iter().partition(|i| i.status == "deleted");
    Ok(Found {
        account: b.get("auth_user", &name)?.is_some(),
        ending: b.get(ENDING, &name)?.is_some(),
        standing,
        gone: gone.len(),
    })
}

/// Begin the end of the account `name`: write the note, and let nobody in any more. `by` is
/// `person` or `operator`. Its instances are for the control plane that runs to take down, and
/// [`finish`] does the rest. An error says that nothing has begun.
pub fn begin(
    b: &Arc<dyn Backend>,
    auth: &Auth,
    name: &str,
    by: &str,
    at: u64,
) -> Result<(), String> {
    let name = clean(name);
    if b.get(ENDING, &name)?.is_none() {
        // Whoever runs this control plane is not offered to lock themselves out of it.
        if auth.is_administrator(&name)? {
            return Err(ADMINISTRATOR.into());
        }
        let mut note = Fields::new();
        note.insert("by".into(), J::from(by));
        note.insert("at".into(), J::from(at));
        note.insert("told_at".into(), J::from(at));
        if let Err(e) = b.insert(ENDING, &name, &note)
            && b.get(ENDING, &name)?.is_none()
        {
            return Err(e);
        }
    }
    // The note is there, so the account goes: what the store refuses now, the next pass does.
    if let Err(e) = auth.close_account(&name) {
        later(&e);
    }
    Ok(())
}

/// Finish the end of the account `name` when none of its instances stands any more: true when the
/// account is gone, false while something still stands.
pub fn finish(b: &Arc<dyn Backend>, auth: &Auth, name: &str, at: u64) -> Result<bool, String> {
    let name = clean(name);
    let _held = b.lock(LOCK)?;
    let Some(note) = b.get(ENDING, &name)? else {
        return Ok(true);
    };
    // Read under the lock an instance is made under: one that was on its way when the note was
    // written is in the list by now, and none comes after it.
    let all = {
        let _names = b.lock("platform.instances")?;
        b.list(TABLE)?
    };
    let mine: Vec<&(String, Fields)> = all
        .iter()
        .filter(|(_, f)| text(f, "owner") == name)
        .collect();
    if mine.iter().any(|(_, f)| status_of(f) != "deleted") {
        return Ok(false);
    }
    // Once more: a stop right after the note was written left the account open.
    auth.close_account(&name)?;
    for (id, f) in &mine {
        forget(&**b, &all, id, f)?;
    }
    auth.erase_account(
        &name,
        vec![
            Op::Delete {
                model: ENDING.into(),
                id: name.clone(),
            },
            audit::event_op(
                at,
                "-",
                "account_deleted",
                text(&note, "by"),
                "an account and its instances were deleted",
            ),
        ],
    )?;
    eprintln!("platform: an account was deleted, with its instances");
    Ok(true)
}

/// Take what names the person off the record of an instance that is gone, and out of what goes with
/// it. The record itself is last: until then a repeat finds the instance by its owner.
fn forget(b: &dyn Backend, all: &[(String, Fields)], id: &str, f: &Fields) -> Result<(), String> {
    let token = text(f, "update_token_hash");
    if !token.is_empty() {
        b.delete(update::TOKENS, token)?;
    }
    let slug = text(f, "slug");
    if !slug.is_empty() {
        // The security log knows an instance by its address, which is free again when the instance
        // is gone: only the lines from the time that it was this one's are about this one.
        let from = number(f, "created_at");
        let until = all
            .iter()
            .filter(|(other, o)| other != id && text(o, "slug") == slug)
            .map(|(_, o)| number(o, "created_at"))
            .filter(|c| *c > from)
            .min()
            .unwrap_or(u64::MAX);
        for (line, l) in b.find(EVENT_TABLE, "user", &J::from(slug))? {
            // The id of a line begins with the time it was written (`audit::event_op`).
            let at = line
                .split('-')
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            if at < from || at >= until {
                continue;
            }
            let mut p = Fields::new();
            p.insert("user".into(), J::from(id));
            p.insert(
                "detail".into(),
                J::from(text(&l, "detail").replace(slug, id)),
            );
            b.update(EVENT_TABLE, &line, &p)?;
        }
    }
    let mut p = Fields::new();
    for k in NAMES {
        p.insert(k.into(), J::from(""));
    }
    // The address said that the instance was set up, which tells money that paid for something
    // from money for nothing (`pay`). The mark `was_made`, which names nobody, says it from now on.
    if !text(f, "url").is_empty() {
        p.insert("was_made".into(), J::from(true));
    }
    b.update(TABLE, id, &p)?;
    Ok(())
}

impl Platform {
    /// The signed-in person deletes their account, with their password (and their second factor,
    /// when the account has one). Everything is signed out at once. The answer is how many
    /// instances have to be taken down first; with none, the account is gone already.
    pub fn delete_account(
        self: &Arc<Self>,
        token: &str,
        password: &str,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<usize, MfaError> {
        let name = self.owner(token).map_err(|_| MfaError::Expired)?;
        self.auth.confirm_person(&name, password, code, recovery)?;
        self.end_account(&name)
    }

    /// The same for a person who signs in with Google and has no password here: they have been at
    /// Google again, and `proof` is what the browser came back with (`Platform::google_confirmed`).
    pub fn delete_account_with_google(
        self: &Arc<Self>,
        token: &str,
        client: &str,
        proof: &str,
        binder: &str,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<usize, MfaError> {
        self.delete_account_external(
            token,
            client,
            crate::Proof {
                provider: crate::Provider::Google,
                code: proof,
                binder,
            },
            code,
            recovery,
        )
    }

    pub(crate) fn delete_account_external(
        self: &Arc<Self>,
        token: &str,
        client: &str,
        proof: crate::Proof<'_>,
        code: Option<&str>,
        recovery: Option<&str>,
    ) -> Result<usize, MfaError> {
        let name = self.owner(token).map_err(|_| MfaError::Expired)?;
        // A provider proof is good for one try.
        self.auth.confirm_second_factor(&name, code, recovery)?;
        self.external_confirmed(client, proof, &name)?;
        self.end_account(&name)
    }

    fn end_account(self: &Arc<Self>, name: &str) -> Result<usize, MfaError> {
        begin(&self.backend, &self.auth, name, "person", self.clock()).map_err(|e| {
            if e == ADMINISTRATOR {
                MfaError::Invalid(e)
            } else {
                MfaError::Unavailable(e)
            }
        })?;
        Ok(self.go_on_with(name).unwrap_or_else(|e| {
            later(&e);
            1
        }))
    }

    /// Refuse a new instance to an account that is being deleted. Asked under the lock of the
    /// names: the list that decides whether anything still stands is read under it too.
    pub(crate) fn refuse_an_ending_account(&self, owner: &str) -> Result<(), String> {
        match self.backend.get(ENDING, owner)? {
            Some(_) => Err(BEING_DELETED.into()),
            None => Ok(()),
        }
    }

    /// The next step for an account that is being deleted: take down what still stands (one that
    /// is being set up is let finish first), and when nothing does, finish. How many still stand.
    fn go_on_with(self: &Arc<Self>, name: &str) -> Result<usize, String> {
        let standing = look(&*self.backend, name)?.standing;
        if standing.is_empty() && finish(&self.backend, &self.auth, name, self.clock())? {
            return Ok(0);
        }
        for i in &standing {
            self.stop_paying(&i.id);
            if !matches!(i.status.as_str(), "provisioning" | "deleting")
                && let Err(e) = self.start_deletion(&i.id)
            {
                eprintln!(
                    "platform: instance {} of an account that is being deleted: {e}",
                    i.id
                );
            }
        }
        Ok(standing.len().max(1))
    }

    /// End the subscription of an instance that was set up, of an account that is being deleted,
    /// ahead of its teardown: the person cannot sign in any more to stop the payments, and a
    /// teardown can fail for a long time. An instance that was never set up keeps it until what
    /// becomes of it is decided: a set-up that is given up ends it itself and flags the money for a
    /// refund, which it can only while the record holds it. An end that Stripe refuses is tried
    /// again at every pass like any other.
    fn stop_paying(&self, id: &str) {
        let Ok(Some(f)) = self.backend.get(TABLE, id) else {
            return;
        };
        if !text(&f, "url").is_empty()
            && !text(&f, "stripe_subscription").is_empty()
            && text(&f, "billing_sync") != "cancel"
        {
            self.cancel_subscription(id);
        }
    }

    /// An instance of `owner` is gone: go on with the account when it is being deleted.
    pub(crate) fn after_deletion(self: &Arc<Self>, owner: &str) {
        if let Ok(Some(_)) = self.backend.get(ENDING, owner)
            && let Err(e) = self.go_on_with(owner)
        {
            later(&e);
        }
    }

    /// The share of the reconciler: go on with every account that is being deleted, also one whose
    /// deletion was begun on the command line. How many there were.
    pub(crate) fn go_on_with_account_ends(self: &Arc<Self>) -> usize {
        let Ok(all) = self.backend.list(ENDING) else {
            return 0;
        };
        let at = self.clock();
        for (name, note) in &all {
            let left = self
                .auth
                .close_account(name)
                .and_then(|()| self.go_on_with(name));
            if let Err(e) = &left {
                later(e);
            }
            if matches!(left, Ok(0)) || at < number(note, "told_at") + SLOW_SECS {
                continue;
            }
            let ids: Vec<String> = look(&*self.backend, name)
                .map(|f| f.standing.into_iter().map(|i| i.id).collect())
                .unwrap_or_default();
            self.alert(told::ACCOUNT_DELETION_WAITS, format!(
                "an account that was to be deleted more than a day ago is still there; its instances {ids:?} have to go first"
            ));
            let mut p = Fields::new();
            p.insert("told_at".into(), J::from(at));
            let _ = self.backend.update(ENDING, name, &p);
        }
        all.len()
    }
}
