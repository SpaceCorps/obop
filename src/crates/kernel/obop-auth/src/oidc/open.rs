//! Open single sign-on (D106, PROPOSED): accounts made at the first sign-in, and groups from a
//! grant list. Off by default; with the provider setting `auto_create` off nothing here runs at a
//! sign-in and the sign-in is D91's, unchanged.
//!
//! - **Admission.** A verified identity (D91's checks: signature, issuer, audience, nonce, the
//!   pinned tenant) that nobody is bound to makes one account and its binding, in one
//!   transaction, only when the provider has `auto_create` on and the token passes every rule of
//!   [`Auth::admit`]: not a guest or external account (`idp`, `acct`, `#EXT#`), a sign-in address
//!   (`preferred_username`) whose domain is on the provider's `allowed_domains` (an empty list
//!   admits nobody), and at least [`Auth::break_glass_min`] break-glass administrators (D91
//!   decision 6: the account is made Microsoft-only; 2 unless `OBOP_SSO_BREAK_GLASS_MIN` says
//!   another number, and 0 asks for none). Everything is checked before anything is written.
//! - **The account.** Microsoft-only (`sso_only`), no password, no obop second factor, the login
//!   `ms.<8 hex of the object id>` (12, 16, ... 32 hex digits when that name is taken). The
//!   binding carries the admitted address (`email`) and the `name` claim, and `open: true`: the
//!   account is governed by the grant list.
//! - **The grant list** (`auth_sso_grant`, one record per address): the groups an address is
//!   given. A governed account holds the provider's `default_groups` and the groups of the entry
//!   of its address. The groups the list or the defaults gave are recorded on the account itself
//!   (`sso_managed_groups`, written in the same write as `groups`), and only those are ever taken
//!   away by the list. A group the account already held by hand is left as a hand grant (no
//!   adopt rule). Accounts without a binding, and bindings that never had an open sign-in, are
//!   never touched.
//! - **Administrators from the list.** `platform.admin` is given only while at least
//!   [`Auth::break_glass_min`] break-glass administrators remain besides the account (it is held
//!   back otherwise, and the log says so). Such an administrator never counts as a local or
//!   break-glass administrator (with a number of 0 the "last administrator" rule counts it). A
//!   Microsoft sign-in is enough for one that is Microsoft-only only when the provider has
//!   `trust_idp_for_admins` on.
//! - **The epoch.** Every change of groups writes a new credential epoch (as `set_groups` does).
//!   At a sign-in the list is applied before the epoch the sign-in compares is read, so a sign-in
//!   that grants `platform.admin` gives a working session at once.

use super::{Found, LINK_TABLE, PROVIDER_ID, PROVIDER_TABLE, link_key};
use crate::admin::clean_groups;
use crate::{Auth, Change, bump_epoch, epoch_of, str_list};
use obop_commands::{ADMIN_GROUP, MfaError, SsoError, SsoGrantRow, SsoIdentity, SsoOpenChange};
use obop_storage::{Fields, Op};
use serde_json::{Value as J, json};

/// The grant list: one record per address (the id is the address, lower case).
pub const GRANT_TABLE: &str = "auth_sso_grant";
/// The field of `auth_user` that records which of its groups the list or the defaults gave.
pub const MANAGED_FIELD: &str = "sso_managed_groups";
/// Who the log names for what a sign-in does by itself. Not a user name (`:` is not allowed in
/// one), so it cannot be mistaken for an account.
pub const SIGN_IN_ACTOR: &str = "sso:sign-in";
/// The most domains a provider admits.
pub const MAX_DOMAINS: usize = 32;
/// The most entries of the grant list.
pub const MAX_GRANTS: usize = 10_000;
/// The longest address (RFC 5321's limit on a path).
pub const MAX_EMAIL_CHARS: usize = 254;
/// The prefix of the login of an account an open sign-in makes.
pub const LOGIN_PREFIX: &str = "ms.";

fn unavailable(e: impl ToString) -> SsoError {
    SsoError::Unavailable(e.to_string())
}

fn invalid(m: impl Into<String>) -> SsoError {
    SsoError::Invalid(m.into())
}

fn mfa_to_sso(e: MfaError) -> SsoError {
    match e {
        MfaError::Invalid(m) | MfaError::Denied(m) | MfaError::Locked(m) => SsoError::Invalid(m),
        MfaError::Unavailable(m) => SsoError::Unavailable(m),
        MfaError::NotFound => SsoError::NotFound,
        other => SsoError::Unavailable(format!("{other:?}")),
    }
}

fn list(items: &[String]) -> String {
    if items.is_empty() {
        "(none)".into()
    } else {
        items.join(", ")
    }
}

/// The open sign-in settings of a provider record (absent keys are the defaults: all off).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Open {
    pub auto_create: bool,
    pub domains: Vec<String>,
    pub default_groups: Vec<String>,
    pub trust_admins: bool,
}

impl Open {
    pub fn of(p: &J) -> Self {
        Self {
            auto_create: p["auto_create"].as_bool() == Some(true),
            domains: str_list(&p["allowed_domains"]),
            default_groups: str_list(&p["default_groups"]),
            trust_admins: p["trust_idp_for_admins"].as_bool() == Some(true),
        }
    }

    pub fn json(&self) -> J {
        json!({
            "auto_create": self.auto_create,
            "allowed_domains": self.domains,
            "default_groups": self.default_groups,
            "trust_idp_for_admins": self.trust_admins,
        })
    }
}

/// A domain as a provider admits it: lower case, ASCII letters, digits and hyphens in labels
/// separated by dots, at least two labels, no label that begins or ends with a hyphen. A domain
/// in Unicode is given in its `xn--` form.
pub fn clean_domain(raw: &str) -> Result<String, String> {
    let d = raw.trim().trim_start_matches('@').to_ascii_lowercase();
    let labels: Vec<&str> = d.split('.').collect();
    let ok = !d.is_empty()
        && d.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        });
    if ok {
        Ok(d)
    } else {
        Err(format!(
            "{:?} is not a domain (letters, digits and hyphens, with a dot, such as example.org; a domain in Unicode in its xn-- form)",
            raw.trim()
        ))
    }
}

/// An address as the grant list and the admission compare it: trimmed, lower case (the whole
/// address; Microsoft treats sign-in names without regard to case), one `@`, a local part with
/// no space or control character, and a domain of [`clean_domain`].
pub fn clean_email(raw: &str) -> Result<String, String> {
    let e = raw.trim().to_lowercase();
    let bad = || format!("{:?} is not an e-mail address", raw.trim());
    if e.chars().count() > MAX_EMAIL_CHARS {
        return Err(bad());
    }
    let Some((local, domain)) = e.split_once('@') else {
        return Err(bad());
    };
    if local.is_empty()
        || local.chars().count() > 64
        || local
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '@' | '"' | ',' | ';'))
    {
        return Err(bad());
    }
    let domain = clean_domain(domain).map_err(|_| bad())?;
    Ok(format!("{local}@{domain}"))
}

/// The domain of a clean address.
fn domain_of(email: &str) -> &str {
    email.rsplit_once('@').map_or("", |(_, d)| d)
}

/// Whether a stored account holds `platform.admin` because the grant list gave it.
pub(crate) fn managed_admin(u: &J) -> bool {
    str_list(&u[MANAGED_FIELD]).iter().any(|g| g == ADMIN_GROUP)
}

/// The groups the list or the defaults gave to a stored account (its `sso_managed_groups`), or
/// `None` when the open sign-in never governed it. (Read by key and value, not by a `get` of the
/// name: the scan of the table names in `crates/obop` takes a `get` of a constant for a table.)
pub(crate) fn managed_of(u: &Fields) -> Option<&J> {
    u.get_key_value(MANAGED_FIELD)
        .map(|(_, v)| v)
        .filter(|v| !v.is_null())
}

/// What one application of the list changed for one account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    pub user: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Groups the list wants that were not given: `platform.admin` while too few break-glass
    /// administrators would remain.
    pub held: Vec<String>,
    /// Groups the list no longer wants that the account keeps: `platform.admin` of the last
    /// enabled administrator, with `OBOP_SSO_BREAK_GLASS_MIN` 0.
    pub kept: Vec<String>,
    pub changed: bool,
}

impl Applied {
    fn json(&self) -> J {
        json!({"user": self.user, "added": self.added, "removed": self.removed, "held": self.held, "kept": self.kept, "changed": self.changed})
    }
}

impl Auth {
    // ---- settings -----------------------------------------------------------------------------

    /// The open sign-in settings of the stored provider (all off when none is stored).
    pub(crate) fn open_settings(&self) -> Result<Open, SsoError> {
        Ok(self
            .backend
            .get(PROVIDER_TABLE, PROVIDER_ID)
            .map_err(unavailable)?
            .map(|p| Open::of(&J::Object(p)))
            .unwrap_or_default())
    }

    /// Whether a Microsoft sign-in is the whole proof for `name`: a Microsoft-only account whose
    /// `platform.admin` the grant list gave, bound, under a provider with `trust_idp_for_admins`.
    pub(crate) fn idp_trusted_admin(&self, name: &str) -> Result<bool, String> {
        let Some(u) = self.backend.get("auth_user", name)? else {
            return Ok(false);
        };
        let u = J::Object(u);
        if u["sso_only"].as_bool() != Some(true) || !managed_admin(&u) {
            return Ok(false);
        }
        if self
            .backend
            .find(LINK_TABLE, "user", &J::from(name))?
            .is_empty()
        {
            return Ok(false);
        }
        Ok(self
            .open_settings()
            .map_err(super::describe_sso)?
            .trust_admins)
    }

    pub(crate) fn set_open_as(
        &self,
        actor: &str,
        change: &SsoOpenChange,
        known: &[String],
    ) -> Result<J, SsoError> {
        let domains = match &change.allowed_domains {
            None => None,
            Some(ds) => {
                let mut out: Vec<String> = Vec::new();
                for d in ds {
                    if d.trim().is_empty() {
                        continue;
                    }
                    let d = clean_domain(d).map_err(invalid)?;
                    if !out.contains(&d) {
                        out.push(d);
                    }
                }
                if out.len() > MAX_DOMAINS {
                    return Err(invalid(format!("at most {MAX_DOMAINS} allowed domains")));
                }
                Some(out)
            }
        };
        let defaults = match &change.default_groups {
            None => None,
            Some(g) => {
                let g = clean_groups(g).map_err(mfa_to_sso)?;
                if g.iter().any(|x| x == ADMIN_GROUP) {
                    return Err(invalid(format!(
                        "{ADMIN_GROUP} is not a default group: the grant list gives it, to named addresses"
                    )));
                }
                Auth::check_known(&g, known, &[]).map_err(mfa_to_sso)?;
                Some(g)
            }
        };
        let _g = self.mfa_guard().map_err(mfa_to_sso)?;
        let Some(p) = self
            .backend
            .get(PROVIDER_TABLE, PROVIDER_ID)
            .map_err(unavailable)?
        else {
            return Err(invalid("configure the provider before its open sign-in"));
        };
        let before = Open::of(&J::Object(p));
        let mut after = before.clone();
        if let Some(v) = change.auto_create {
            after.auto_create = v;
        }
        if let Some(d) = domains {
            after.domains = d;
        }
        if let Some(g) = defaults {
            after.default_groups = g;
        }
        if let Some(v) = change.trust_idp_for_admins {
            after.trust_admins = v;
        }
        // D91 decision 6: the accounts an open sign-in makes are Microsoft-only, so it is switched
        // on only while the break-glass administrators (2, unless the server says another number)
        // keep a local sign-in (and a second factor).
        if after.auto_create && !before.auto_create {
            let bg = self.break_glass(None)?;
            let min = self.break_glass_min();
            if bg.len() < min {
                return Err(invalid(format!(
                    "the open sign-in makes accounts that sign in with Microsoft only, so at least {min} administrators must keep signing in locally (password and an authenticator app or a passkey, not Microsoft-only, not from the grant list) before it is switched on; there are {} now",
                    bg.len()
                )));
            }
        }
        let mut f = Fields::new();
        f.insert("auto_create".into(), J::Bool(after.auto_create));
        f.insert("allowed_domains".into(), json!(after.domains));
        f.insert("default_groups".into(), json!(after.default_groups));
        f.insert("trust_idp_for_admins".into(), J::Bool(after.trust_admins));
        f.insert(
            "updated_at".into(),
            J::from(obop_commands::audit::rfc3339(self.now())),
        );
        f.insert("updated_by".into(), J::from(actor));
        self.backend
            .update(PROVIDER_TABLE, PROVIDER_ID, &f)
            .map_err(unavailable)?;
        let on = |b: bool| if b { "on" } else { "off" };
        self.sso_event(
            "-",
            "oidc_provider_configured",
            actor,
            &format!(
                "open sign-in: auto_create {}; allowed domains {}; default groups {}; trust_idp_for_admins {}",
                on(after.auto_create),
                list(&after.domains),
                list(&after.default_groups),
                on(after.trust_admins)
            ),
        );
        // The defaults and the trust apply at once to every governed account.
        let applied = if after.default_groups != before.default_groups
            || after.trust_admins != before.trust_admins
        {
            self.apply_all_locked(actor, "the open sign-in settings changed", &after)?
        } else {
            Vec::new()
        };
        let mut out = after.json();
        out["applied"] = J::Array(applied.iter().map(Applied::json).collect());
        Ok(out)
    }

    // ---- admission --------------------------------------------------------------------------

    /// The address an open sign-in admits for `identity`, or why it does not. Nothing is read
    /// from the store: the rules are those of the token and of the settings.
    ///
    /// A guest or external account of the tenant is refused when the token says so in any of
    /// the three ways it can with the scope obop asks for: an `idp` claim that is not the issuer
    /// (Microsoft: "identical to the value of the Issuer claim unless the user account isn't in
    /// the same tenant as the issuer, such as guests"), an `acct` claim other than 0 (an optional
    /// claim: 1 is a guest), or a sign-in name with `#EXT#` (the form of a guest's user principal
    /// name). A token without `preferred_username` is refused: the address is what the domain
    /// rule and the grant list read, and without it obop cannot tell.
    pub(crate) fn admit(&self, open: &Open, identity: &SsoIdentity) -> Result<String, String> {
        let p = &identity.profile;
        if let Some(idp) = &p.idp
            && idp != &identity.issuer
        {
            return Err("the token names another identity provider than the tenant (idp): a guest or external account".into());
        }
        if p.acct.is_some_and(|a| a != 0) {
            return Err("the token marks the account as a guest (acct)".into());
        }
        let Some(name) = &p.username else {
            return Err("the token carries no sign-in address (preferred_username; Entra sends it with the profile scope)".into());
        };
        if name.contains("#ext#") {
            return Err(
                "the sign-in address is a guest's (#EXT#): a guest or external account".into(),
            );
        }
        let email =
            clean_email(name).map_err(|_| "the sign-in address is not an e-mail address")?;
        if open.domains.is_empty() {
            return Err(
                "no domain is allowed for the open sign-in (allowed_domains is empty)".into(),
            );
        }
        let d = domain_of(&email);
        if !open.domains.iter().any(|x| x == d) {
            return Err(format!(
                "the domain {d} of the sign-in address is not on the allowed list"
            ));
        }
        Ok(email)
    }

    /// The login for a new account of `oid`: `ms.` and the first 8 hex digits of the object id,
    /// or 12, 16, ... up to all 32 when that name is taken. Deterministic for an object id and
    /// the accounts that exist.
    fn login_for(&self, oid: &str) -> Result<String, SsoError> {
        let hex: String = oid.chars().filter(|c| *c != '-').collect();
        for n in (8..=32).step_by(4) {
            let name = format!("{LOGIN_PREFIX}{}", &hex[..n.min(hex.len())]);
            if self
                .backend
                .get("auth_user", &name)
                .map_err(unavailable)?
                .is_none()
            {
                return Ok(name);
            }
        }
        Err(SsoError::Refused(
            "every login derived from the object id is taken".into(),
        ))
    }

    // ---- the list ---------------------------------------------------------------------------

    fn listed(&self, email: Option<&str>) -> Result<Vec<String>, SsoError> {
        let Some(email) = email else {
            return Ok(Vec::new());
        };
        Ok(self
            .backend
            .get(GRANT_TABLE, email)
            .map_err(unavailable)?
            .map(|f| str_list(&J::Object(f)["groups"]))
            .unwrap_or_default())
    }

    /// The groups a governed account should hold from the list: the defaults and its entry.
    fn desired(&self, open: &Open, email: Option<&str>) -> Result<Vec<String>, SsoError> {
        let mut d = open.default_groups.clone();
        for g in self.listed(email)? {
            if !d.contains(&g) {
                d.push(g);
            }
        }
        Ok(d)
    }

    /// Whether `platform.admin` may be given to `user` by the list: at least
    /// [`Auth::break_glass_min`] break-glass administrators other than the account remain (D91
    /// decision 6 for an administrator who signs in with Microsoft). Always with a number of 0.
    fn admin_grant_ok(&self, user: &str) -> Result<bool, SsoError> {
        Ok(self.break_glass(Some(user))?.len() >= self.break_glass_min())
    }

    /// Make the groups of `user` agree with `desired` (call with the lock held). Only groups the
    /// list or the defaults gave are removed; a group held by hand is never touched, and a
    /// wanted group the account already holds by hand stays a hand grant. A change writes the
    /// groups, the record of the managed ones and a new credential epoch in one write, relimits
    /// the sessions of the account and writes one `user_groups` line that names the account.
    fn apply_to(
        &self,
        user: &str,
        desired: &[String],
        actor: &str,
        why: &str,
    ) -> Result<Applied, SsoError> {
        let mut out = Applied {
            user: user.to_string(),
            ..Default::default()
        };
        let u = match self.user_record(user) {
            Ok(u) => u,
            // The account of a binding that is gone: nothing to apply.
            Err(MfaError::NotFound) => return Ok(out),
            Err(e) => return Err(mfa_to_sso(e)),
        };
        let held = str_list(&u["groups"]);
        let stored_managed = str_list(&u[MANAGED_FIELD]);
        let managed: Vec<String> = stored_managed
            .iter()
            .filter(|g| held.contains(g))
            .cloned()
            .collect();
        for g in desired {
            if held.contains(g) {
                continue;
            }
            if g == ADMIN_GROUP && !self.admin_grant_ok(user)? {
                out.held.push(g.clone());
            } else {
                out.added.push(g.clone());
            }
        }
        out.removed = managed
            .iter()
            .filter(|g| !desired.contains(g))
            .cloned()
            .collect();
        // With no break-glass administrator asked for, nothing else keeps an administrator: the
        // list (an entry removed or replaced, a file imported, an address no longer admitted)
        // does not take platform.admin from the last enabled one.
        let kept_admin = self.break_glass_min() == 0
            && out.removed.iter().any(|g| g == ADMIN_GROUP)
            && u["disabled"].as_bool() != Some(true)
            && self.other_admins(user).map_err(mfa_to_sso)? == 0;
        if kept_admin {
            out.removed.retain(|g| g != ADMIN_GROUP);
            out.kept.push(ADMIN_GROUP.to_string());
        }
        let mut groups: Vec<String> = held
            .iter()
            .filter(|g| !out.removed.contains(g))
            .cloned()
            .collect();
        groups.extend(out.added.iter().cloned());
        let mut new_managed: Vec<String> = managed
            .iter()
            .filter(|g| !out.removed.contains(g))
            .cloned()
            .collect();
        new_managed.extend(out.added.iter().cloned());
        let mut detail = String::new();
        if out.added.is_empty() && out.removed.is_empty() {
            // Nothing changes hands; a record of a managed group the account no longer holds
            // (taken away by hand) is dropped without a new epoch.
            if new_managed != stored_managed {
                let mut p = Fields::new();
                p.insert(MANAGED_FIELD.into(), json!(new_managed));
                self.put(user, &p).map_err(mfa_to_sso)?;
            }
        } else {
            let mut p = Fields::new();
            p.insert("groups".into(), json!(groups));
            p.insert(MANAGED_FIELD.into(), json!(new_managed));
            bump_epoch(&mut p, self.now());
            self.put(user, &p).map_err(mfa_to_sso)?;
            out.changed = true;
            detail = format!(
                "groups changed by the grant list of the Microsoft sign-in ({why}): added {}; removed {}; now {}",
                list(&out.added),
                list(&out.removed),
                list(&groups)
            );
            let ch = Change::new(user, "user_groups", actor, &detail);
            let n = self.resync_limits(user, &groups, &ch).map_err(mfa_to_sso)?;
            if n > 0 {
                detail.push_str(&format!(
                    "; {n} session(s) now follow the two-factor policy for the new groups"
                ));
            }
        }
        if !out.held.is_empty() {
            if detail.is_empty() {
                detail = format!("the grant list of the Microsoft sign-in ({why})");
            }
            let min = self.break_glass_min();
            detail.push_str(&format!(
                "; held back: {} (it is given only while at least {min} administrators who sign in locally with a second factor remain besides this account)",
                list(&out.held)
            ));
        }
        if kept_admin {
            if detail.is_empty() {
                detail = format!("the grant list of the Microsoft sign-in ({why})");
            }
            detail.push_str(&format!(
                "; kept: {ADMIN_GROUP} (the last enabled administrator keeps it)"
            ));
        }
        if !detail.is_empty() {
            self.event(user, "user_groups", actor, &detail);
        }
        Ok(out)
    }

    /// The governed bindings: `(link id, record)` of every binding an open sign-in governs.
    fn governed(&self) -> Result<Vec<(String, J)>, SsoError> {
        Ok(self
            .backend
            .list(LINK_TABLE)
            .map_err(unavailable)?
            .into_iter()
            .map(|(k, f)| (k, J::Object(f)))
            .filter(|(_, l)| l["open"].as_bool() == Some(true))
            .collect())
    }

    /// Apply the list to the governed accounts whose address is `email` (lock held).
    fn apply_email_locked(
        &self,
        actor: &str,
        why: &str,
        email: &str,
        open: &Open,
    ) -> Result<Vec<Applied>, SsoError> {
        let mut out = Vec::new();
        for (_, l) in self.governed()? {
            if l["email"].as_str() == Some(email)
                && let Some(user) = l["user"].as_str()
            {
                let want = self.desired(open, Some(email))?;
                out.push(self.apply_to(user, &want, actor, why)?);
            }
        }
        Ok(out)
    }

    /// Apply the list and the defaults to every governed account (lock held).
    fn apply_all_locked(
        &self,
        actor: &str,
        why: &str,
        open: &Open,
    ) -> Result<Vec<Applied>, SsoError> {
        let mut out = Vec::new();
        let mut todo = Vec::new();
        for (_, l) in self.governed()? {
            let Some(user) = l["user"].as_str() else {
                continue;
            };
            let want = self.desired(open, l["email"].as_str())?;
            todo.push((user.to_string(), want));
        }
        // With no break-glass number the last administrator keeps the role (apply_to), so the
        // accounts that are to have it come first: a role that moves does not stay behind.
        if self.break_glass_min() == 0 {
            todo.sort_by_key(|(_, want)| !want.iter().any(|g| g == ADMIN_GROUP));
        }
        for (user, want) in todo {
            let user = user.as_str();
            let a = self.apply_to(user, &want, actor, why)?;
            if !a.changed {
                // A change of the trust alone changes no group, but it changes what the sessions
                // of an administrator from the list may do.
                if let Ok(u) = self.user_record(user)
                    && managed_admin(&u)
                {
                    let ch = Change::new(user, "user_groups", actor, why);
                    self.resync_limits(user, &str_list(&u["groups"]), &ch)
                        .map_err(mfa_to_sso)?;
                }
            }
            out.push(a);
        }
        Ok(out)
    }

    /// The address belongs to one binding: when `email` is recorded on `link_id`, the other
    /// bindings that carried it lose it (a sign-in name moved to another person in the
    /// directory), and what the list gave them by it is applied away (lock held).
    fn take_address(
        &self,
        email: &str,
        link_id: &str,
        open: &Open,
    ) -> Result<Vec<Applied>, SsoError> {
        let mut out = Vec::new();
        for (lid, l) in self
            .backend
            .find(LINK_TABLE, "email", &J::from(email))
            .map_err(unavailable)?
        {
            if lid == link_id {
                continue;
            }
            let mut p = Fields::new();
            p.insert("email".into(), J::Null);
            self.backend
                .update(LINK_TABLE, &lid, &p)
                .map_err(unavailable)?;
            if let Some(user) = l.get("user").and_then(J::as_str) {
                let want = self.desired(open, None)?;
                out.push(self.apply_to(
                    user,
                    &want,
                    SIGN_IN_ACTOR,
                    "its sign-in address was taken by another Microsoft identity",
                )?);
            }
        }
        Ok(out)
    }

    /// With no break-glass number an account may still hold `platform.admin` that the list no
    /// longer gives it, because it was kept as the last administrator. When another
    /// administrator signs in, the list is applied to such an account again (lock held).
    fn release_kept_admins(&self, signed_in: &str, open: &Open) -> Result<(), SsoError> {
        if self.break_glass_min() != 0
            || !super::enabled_admin(&self.user_record(signed_in).map_err(mfa_to_sso)?)
        {
            return Ok(());
        }
        for (_, l) in self.governed()? {
            let Some(user) = l["user"].as_str().filter(|n| *n != signed_in) else {
                continue;
            };
            let want = self.desired(open, l["email"].as_str())?;
            if want.iter().any(|g| g == ADMIN_GROUP) {
                continue;
            }
            match self.user_record(user) {
                Ok(other) if managed_admin(&other) => {
                    self.apply_to(
                        user,
                        &want,
                        SIGN_IN_ACTOR,
                        "another administrator signed in",
                    )?;
                }
                Ok(_) | Err(MfaError::NotFound) => {}
                Err(e) => return Err(mfa_to_sso(e)),
            }
        }
        Ok(())
    }

    // ---- at a sign-in ------------------------------------------------------------------------

    /// A sign-in of a bound identity while the provider's open sign-in is on: record the address
    /// the token admits (or forget it when the token no longer admits one) and apply the list.
    /// Called before the credential epoch the sign-in compares is read. A binding that has never
    /// been governed and whose token is not admitted is left as it is.
    pub(super) fn sync_at_sign_in(
        &self,
        open: &Open,
        identity: &SsoIdentity,
        link_id: &str,
    ) -> Result<(), SsoError> {
        let _g = self.mfa_guard().map_err(mfa_to_sso)?;
        let Some(link) = self
            .backend
            .get(LINK_TABLE, link_id)
            .map_err(unavailable)?
            .map(J::Object)
        else {
            return Ok(());
        };
        let Some(user) = link["user"].as_str().map(String::from) else {
            return Ok(());
        };
        let was_governed = link["open"].as_bool() == Some(true);
        let email = match self.admit(open, identity) {
            Ok(email) => Some(email),
            Err(why) => {
                if !was_governed {
                    return Ok(());
                }
                self.sso_event(
                    &user,
                    "oidc_login",
                    SIGN_IN_ACTOR,
                    &format!("the token no longer admits an address for the grant list: {why}"),
                );
                None
            }
        };
        let mut p = Fields::new();
        p.insert("open".into(), J::Bool(true));
        p.insert("email".into(), email.clone().map_or(J::Null, J::from));
        if let Some(n) = &identity.profile.name {
            p.insert("name".into(), J::from(n.as_str()));
        }
        if link["email"].as_str() != email.as_deref()
            || link["name"].as_str() != identity.profile.name.as_deref()
            || !was_governed
        {
            self.backend
                .update(LINK_TABLE, link_id, &p)
                .map_err(unavailable)?;
        }
        let want = self.desired(open, email.as_deref())?;
        // With no break-glass number the last administrator keeps the role (apply_to): the account
        // signing in gets it before another binding of the address loses it.
        let admin_first = self.break_glass_min() == 0 && want.iter().any(|g| g == ADMIN_GROUP);
        if admin_first {
            self.apply_to(&user, &want, SIGN_IN_ACTOR, "a sign-in")?;
        }
        if let Some(e) = &email {
            self.take_address(e, link_id, open)?;
        }
        if !admin_first {
            self.apply_to(&user, &want, SIGN_IN_ACTOR, "a sign-in")?;
        }
        self.release_kept_admins(&user, open)
    }

    /// A verified identity nobody is bound to, under a provider with `auto_create` on: admit it,
    /// make the account and its binding in one transaction, and give it the groups of the list.
    /// Every refusal is written (`oidc_refused`, naming the object id, the tenant and the reason,
    /// never the token) before anything is written to the accounts.
    pub(super) fn create_at_sign_in(
        &self,
        open: &Open,
        identity: &SsoIdentity,
    ) -> Result<Found, SsoError> {
        let refuse = |why: &str| -> SsoError {
            let line = format!(
                "no account is bound to object id {} in tenant {}, and the open sign-in did not make one: {why}",
                identity.oid, identity.tenant
            );
            self.sso_event("-", "oidc_refused", "-", &line);
            SsoError::Refused(line)
        };
        let email = self.admit(open, identity).map_err(|why| refuse(&why))?;
        let _g = self.mfa_guard().map_err(mfa_to_sso)?;
        let id = link_key(&identity.issuer, &identity.tenant, &identity.oid);
        // Another server made it while this one waited for the lock.
        if let Some(link) = self.backend.get(LINK_TABLE, &id).map_err(unavailable)? {
            let user = J::Object(link)["user"].as_str().unwrap_or("").to_string();
            let u = self.user_record(&user).map_err(mfa_to_sso)?;
            return Ok(Found {
                user,
                link: id,
                epoch: epoch_of(&u),
            });
        }
        // D91 decision 6: an account is made Microsoft-only only while the break-glass
        // administrators (2, unless the server says another number) keep a local sign-in. Checked
        // here as well as when the switch is turned on.
        let bg = self.break_glass(None)?;
        let min = self.break_glass_min();
        if bg.len() < min {
            return Err(refuse(&format!(
                "fewer than {min} administrators sign in locally with a second factor ({} now), and the account would sign in with Microsoft only",
                bg.len()
            )));
        }
        let user = self.login_for(&identity.oid).map_err(|e| match e {
            SsoError::Refused(why) => refuse(&why),
            other => other,
        })?;
        let mut groups: Vec<String> = Vec::new();
        let mut held: Vec<String> = Vec::new();
        for g in self.desired(open, Some(&email))? {
            // The account does not exist yet, so every break-glass administrator is another one.
            if g == ADMIN_GROUP && bg.len() < min {
                held.push(g);
            } else {
                groups.push(g);
            }
        }
        let now = self.now();
        let mut u = Fields::new();
        u.insert("groups".into(), json!(groups));
        u.insert(MANAGED_FIELD.into(), json!(groups));
        u.insert("sso_only".into(), J::Bool(true));
        u.insert("must_change_password".into(), J::Bool(false));
        u.insert("created_at".into(), J::from(now));
        u.insert("created_by".into(), J::from(SIGN_IN_ACTOR));
        bump_epoch(&mut u, now);
        let mut l = Fields::new();
        l.insert("user".into(), J::from(user.as_str()));
        l.insert("issuer".into(), J::from(identity.issuer.as_str()));
        l.insert("tid".into(), J::from(identity.tenant.as_str()));
        l.insert("oid".into(), J::from(identity.oid.as_str()));
        l.insert(
            "bound_at".into(),
            J::from(obop_commands::audit::rfc3339(now)),
        );
        l.insert("bound_by".into(), J::from(SIGN_IN_ACTOR));
        l.insert("open".into(), J::Bool(true));
        l.insert("auto_created".into(), J::Bool(true));
        l.insert("email".into(), J::from(email.as_str()));
        if let Some(n) = &identity.profile.name {
            l.insert("name".into(), J::from(n.as_str()));
        }
        let epoch = epoch_of(&J::Object(u.clone()));
        self.backend
            .insert_many(&[
                ("auth_user".to_string(), user.clone(), u),
                (LINK_TABLE.to_string(), id.clone(), l),
            ])
            .map_err(unavailable)?;
        self.event(
            &user,
            "user_create",
            SIGN_IN_ACTOR,
            &format!(
                "account created at the first Microsoft sign-in (open sign-in); signs in with Microsoft only; groups: {}{}",
                list(&groups),
                if held.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; held back: {} (fewer than {min} administrators sign in locally with a second factor)",
                        list(&held)
                    )
                }
            ),
        );
        self.sso_event(
            &user,
            "oidc_bind",
            SIGN_IN_ACTOR,
            &format!(
                "bound at the first sign-in to object id {} in tenant {}; the account was made by the open sign-in",
                identity.oid, identity.tenant
            ),
        );
        self.take_address(&email, &id, open)?;
        self.release_kept_admins(&user, open)?;
        Ok(Found {
            user,
            link: id,
            epoch,
        })
    }

    // ---- administration of the list ---------------------------------------------------------

    pub(crate) fn grant_set_as(
        &self,
        actor: &str,
        email: &str,
        groups: &[String],
        known: &[String],
    ) -> Result<J, SsoError> {
        let email = clean_email(email).map_err(invalid)?;
        let groups = clean_groups(groups).map_err(mfa_to_sso)?;
        Auth::check_known(&groups, known, &[]).map_err(mfa_to_sso)?;
        let _g = self.mfa_guard().map_err(mfa_to_sso)?;
        let before = self
            .backend
            .get(GRANT_TABLE, &email)
            .map_err(unavailable)?
            .map(|f| str_list(&J::Object(f)["groups"]));
        let mut f = Fields::new();
        f.insert("email".into(), J::from(email.as_str()));
        f.insert("groups".into(), json!(groups));
        f.insert(
            "updated_at".into(),
            J::from(obop_commands::audit::rfc3339(self.now())),
        );
        f.insert("updated_by".into(), J::from(actor));
        if before.is_some() {
            self.backend
                .update(GRANT_TABLE, &email, &f)
                .map_err(unavailable)?;
        } else {
            if self.backend.count(GRANT_TABLE).map_err(unavailable)? >= MAX_GRANTS {
                return Err(invalid(format!(
                    "the grant list holds at most {MAX_GRANTS} addresses"
                )));
            }
            self.backend
                .insert(GRANT_TABLE, &email, &f)
                .map_err(unavailable)?;
        }
        let open = self.open_settings()?;
        let applied = self.apply_email_locked(actor, "its entry changed", &email, &open)?;
        self.grant_line(
            actor,
            &format!(
                "grant list: {email} grants {} (was {})",
                list(&groups),
                before.as_deref().map_or("no entry".to_string(), list)
            ),
            &applied,
        );
        Ok(json!({
            "email": email,
            "groups": groups,
            "before": before,
            "applied": applied.iter().map(Applied::json).collect::<Vec<_>>(),
        }))
    }

    pub(crate) fn grant_remove_as(&self, actor: &str, email: &str) -> Result<J, SsoError> {
        let email = clean_email(email).map_err(invalid)?;
        let _g = self.mfa_guard().map_err(mfa_to_sso)?;
        let Some(before) = self.backend.get(GRANT_TABLE, &email).map_err(unavailable)? else {
            return Err(invalid(format!("{email} is not on the grant list")));
        };
        let before = str_list(&J::Object(before)["groups"]);
        self.backend
            .delete(GRANT_TABLE, &email)
            .map_err(unavailable)?;
        let open = self.open_settings()?;
        let applied = self.apply_email_locked(actor, "its entry was removed", &email, &open)?;
        self.grant_line(
            actor,
            &format!(
                "grant list: the entry of {email} was removed (it granted {})",
                list(&before)
            ),
            &applied,
        );
        Ok(json!({
            "email": email,
            "before": before,
            "applied": applied.iter().map(Applied::json).collect::<Vec<_>>(),
        }))
    }

    /// Replace the whole list by the rows of a file. Every row is checked first; one bad row,
    /// or an address twice, changes nothing.
    pub(crate) fn grants_import_as(
        &self,
        actor: &str,
        rows: &[SsoGrantRow],
        known: &[String],
        dry_run: bool,
    ) -> Result<J, SsoError> {
        let mut clean: Vec<(String, Vec<String>)> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        for r in rows {
            let email = match clean_email(&r.email) {
                Ok(e) => e,
                Err(e) => {
                    errors.push(format!("line {}: {e}", r.line));
                    continue;
                }
            };
            let groups = match clean_groups(&r.groups)
                .and_then(|g| Auth::check_known(&g, known, &[]).map(|()| g))
            {
                Ok(g) => g,
                Err(e) => {
                    errors.push(format!(
                        "line {}: {}",
                        r.line,
                        super::describe_sso(mfa_to_sso(e))
                    ));
                    continue;
                }
            };
            if clean.iter().any(|(e, _)| *e == email) {
                errors.push(format!(
                    "line {}: {email} appears twice in the file",
                    r.line
                ));
                continue;
            }
            clean.push((email, groups));
        }
        if clean.len() > MAX_GRANTS {
            errors.push(format!(
                "the grant list holds at most {MAX_GRANTS} addresses"
            ));
        }
        if !errors.is_empty() {
            return Err(invalid(format!(
                "{} row(s) refused, nothing was changed: {}",
                errors.len(),
                errors.join("; ")
            )));
        }
        let _g = self.mfa_guard().map_err(mfa_to_sso)?;
        let current: Vec<(String, Vec<String>)> = self
            .backend
            .list(GRANT_TABLE)
            .map_err(unavailable)?
            .into_iter()
            .map(|(k, f)| (k, str_list(&J::Object(f)["groups"])))
            .collect();
        let added: Vec<&String> = clean
            .iter()
            .filter(|(e, _)| !current.iter().any(|(c, _)| c == e))
            .map(|(e, _)| e)
            .collect();
        let changed: Vec<&String> = clean
            .iter()
            .filter(|(e, g)| current.iter().any(|(c, cg)| c == e && cg != g))
            .map(|(e, _)| e)
            .collect();
        let removed: Vec<&String> = current
            .iter()
            .filter(|(c, _)| !clean.iter().any(|(e, _)| e == c))
            .map(|(c, _)| c)
            .collect();
        let summary = json!({
            "entries": clean.len(),
            "added": added,
            "changed": changed,
            "removed": removed,
            "dry_run": dry_run,
        });
        if dry_run {
            return Ok(summary);
        }
        // The list is replaced in one batch: a store that fails half-way leaves the old list
        // whole, never a half-replaced one.
        let stamp = obop_commands::audit::rfc3339(self.now());
        let mut ops: Vec<Op> = Vec::new();
        for (c, _) in &current {
            if !clean.iter().any(|(e, _)| e == c) {
                ops.push(Op::Delete {
                    model: GRANT_TABLE.into(),
                    id: c.clone(),
                });
            }
        }
        for (e, g) in &clean {
            let mut f = Fields::new();
            f.insert("email".into(), J::from(e.as_str()));
            f.insert("groups".into(), json!(g));
            f.insert("updated_at".into(), J::from(stamp.as_str()));
            f.insert("updated_by".into(), J::from(actor));
            match current.iter().find(|(c, _)| c == e) {
                Some((_, cg)) if cg == g => {}
                Some(_) => ops.push(Op::Merge {
                    model: GRANT_TABLE.into(),
                    id: e.clone(),
                    patch: f,
                }),
                None => ops.push(Op::Insert {
                    model: GRANT_TABLE.into(),
                    id: e.clone(),
                    fields: f,
                }),
            }
        }
        if !ops.is_empty() {
            self.backend.apply(&ops).map_err(unavailable)?;
        }
        let open = self.open_settings()?;
        let applied = self.apply_all_locked(actor, "the grant list was imported", &open)?;
        self.grant_line(
            actor,
            &format!(
                "grant list replaced from a file: {} entries ({} added, {} changed, {} removed)",
                clean.len(),
                added.len(),
                changed.len(),
                removed.len()
            ),
            &applied,
        );
        let mut out = summary;
        out["applied"] = J::Array(applied.iter().map(Applied::json).collect());
        Ok(out)
    }

    pub(crate) fn grants_apply_as(&self, actor: &str) -> Result<J, SsoError> {
        let _g = self.mfa_guard().map_err(mfa_to_sso)?;
        let open = self.open_settings()?;
        let applied = self.apply_all_locked(actor, "applied on request", &open)?;
        self.grant_line(
            actor,
            "grant list applied to every governed account",
            &applied,
        );
        Ok(json!({"applied": applied.iter().map(Applied::json).collect::<Vec<_>>()}))
    }

    /// One line of the security log for a change of the list: who, what, and which accounts
    /// changed (named by their login; the address is the entry's own).
    fn grant_line(&self, actor: &str, what: &str, applied: &[Applied]) {
        let changed: Vec<String> = applied
            .iter()
            .filter(|a| a.changed)
            .map(|a| a.user.clone())
            .collect();
        self.sso_event(
            "-",
            "oidc_provider_configured",
            actor,
            &format!("{what}; accounts changed: {}", list(&changed)),
        );
    }

    /// The list, the settings and the governed accounts, for an administrator.
    pub(crate) fn grants_impl(&self) -> Result<J, SsoError> {
        let governed = self.governed()?;
        let mut entries: Vec<J> = self
            .backend
            .list(GRANT_TABLE)
            .map_err(unavailable)?
            .into_iter()
            .map(|(email, f)| {
                let accounts: Vec<&str> = governed
                    .iter()
                    .filter(|(_, l)| l["email"].as_str() == Some(email.as_str()))
                    .filter_map(|(_, l)| l["user"].as_str())
                    .collect();
                json!({
                    "email": email,
                    "groups": str_list(&J::Object(f.clone())["groups"]),
                    "accounts": accounts,
                    "updated_at": f.get("updated_at"),
                    "updated_by": f.get("updated_by"),
                })
            })
            .collect();
        entries.sort_by(|a, b| a["email"].as_str().cmp(&b["email"].as_str()));
        let mut accounts: Vec<J> = Vec::new();
        for (_, l) in &governed {
            let Some(user) = l["user"].as_str() else {
                continue;
            };
            let u = self.user_record(user).ok();
            accounts.push(json!({
                "user": user,
                "email": l["email"],
                "name": l["name"],
                "auto_created": l["auto_created"].as_bool() == Some(true),
                "managed_groups": u.as_ref().map(|u| str_list(&u[MANAGED_FIELD])).unwrap_or_default(),
                "groups": u.as_ref().map(|u| str_list(&u["groups"])).unwrap_or_default(),
            }));
        }
        accounts.sort_by(|a, b| a["user"].as_str().cmp(&b["user"].as_str()));
        Ok(json!({
            "settings": self.open_settings()?.json(),
            "entries": entries,
            "accounts": accounts,
        }))
    }

    // ---- the operator's own tools ------------------------------------------------------------

    pub fn operator_sso_set_open(
        &self,
        change: &SsoOpenChange,
        known: &[String],
    ) -> Result<J, String> {
        self.set_open_as("operator", change, known)
            .map_err(super::describe_sso)
    }

    pub fn operator_grants(&self) -> Result<J, String> {
        self.grants_impl().map_err(super::describe_sso)
    }

    pub fn operator_grant_set(
        &self,
        email: &str,
        groups: &[String],
        known: &[String],
    ) -> Result<J, String> {
        self.grant_set_as("operator", email, groups, known)
            .map_err(super::describe_sso)
    }

    pub fn operator_grant_remove(&self, email: &str) -> Result<J, String> {
        self.grant_remove_as("operator", email)
            .map_err(super::describe_sso)
    }

    pub fn operator_grants_import(
        &self,
        rows: &[SsoGrantRow],
        known: &[String],
        dry_run: bool,
    ) -> Result<J, String> {
        self.grants_import_as("operator", rows, known, dry_run)
            .map_err(super::describe_sso)
    }

    pub fn operator_grants_apply(&self) -> Result<J, String> {
        self.grants_apply_as("operator")
            .map_err(super::describe_sso)
    }
}
