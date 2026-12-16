//! Service accounts (D102, A1): machine callers with an account and an expiring key, and no
//! password, no session and no sign-in.
//!
//! An account is a record of `auth_service` keyed by its name; its principal id is
//! `service:<name>` (a user name cannot hold a colon, so the two never clash). A key is
//! `obop_svc_` and 64 hexadecimal digits; what is stored is its SHA-256, as the id of a record of
//! `auth_token` (kind `service`), the table and the hash that session and agent tokens use. Keys
//! are never resolved by [`Authenticator::resolve`](obop_commands::Authenticator::resolve): the one
//! door is [`Auth::resolve_service`], which a route asks for explicitly and tells which contract it
//! serves.

use super::*;
use obop_commands::{ADMIN_GROUP, NewKey, ServiceApi, ServiceError, ServiceLimits, ServiceUse};

/// The table of accounts.
pub const TABLE: &str = "auth_service";
/// What every service key begins with.
pub const KEY_PREFIX: &str = "obop_svc_";
/// The longest life of a key, in days (D102 Decision 3, Q142).
pub const SERVICE_KEY_MAX_DAYS: u64 = 180;
/// How many live keys an account may have, so a key can be replaced without a gap.
pub const MAX_LIVE_KEYS: usize = 2;
/// A key that ends within this many days is shown as expiring.
pub const WARN_DAYS: u64 = 14;
/// The longest name of an account.
pub const NAME_MAX: usize = 48;
/// The longest description of an account, in characters.
pub const DESCRIPTION_MAX: usize = 200;
/// The most contracts a key may be scoped to.
pub const CONTRACTS_MAX: usize = 8;
/// What the tool that hashes a key prints before the hash.
pub const HASH_FORM: &str = "obop-key-hash-v1";

/// `service_key_used` is written for the first use of a key and then at most this often.
const USED_EVERY_MS: u64 = 3_600_000;
/// A refusal of a known key is written at most this often per key and reason.
const REFUSED_EVERY_MS: u64 = 3_600_000;
/// `last_used_at` of a key is stored at most this often.
const LAST_USED_EVERY_SECS: u64 = 300;
const MAX_CALLS_PER_MINUTE: u32 = 100_000;
const MAX_BULK_PER_MINUTE: u32 = 1_000;
const MAX_UPLOADS_PER_10: u32 = obop_commands::blobs::MAX_UPLOADS_PER_WINDOW;

/// The principal id of the account `name`.
pub fn principal_id(name: &str) -> String {
    format!("service:{name}")
}

/// The name of an account from what a user typed: lower case, trimmed, checked.
pub fn clean_name(name: &str) -> Result<String, String> {
    let n = name.trim().to_lowercase();
    let ok = !n.is_empty()
        && n.chars().count() <= NAME_MAX
        && n.starts_with(|c: char| c.is_ascii_alphanumeric())
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if ok {
        Ok(n)
    } else {
        Err(format!(
            "a service account name is 1 to {NAME_MAX} lower case letters, digits, . _ or -, and starts with a letter or a digit"
        ))
    }
}

/// Whether `group` is one a service account may never hold: a group of the platform
/// (`platform.*`) or one named like an administrator (`*.admin`, `*_admin`).
pub fn administrative(group: &str) -> bool {
    group.starts_with("platform.") || group.ends_with(".admin") || group.ends_with("_admin")
}

/// A contract is `name@major`.
fn contract_ok(c: &str) -> bool {
    let Some((name, major)) = c.split_once('@') else {
        return false;
    };
    !name.is_empty()
        && name.len() <= 32
        && name.starts_with(|ch: char| ch.is_ascii_lowercase())
        && name.chars().all(|ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '.' | '_' | '-')
        })
        && (1..=4).contains(&major.len())
        && major.chars().all(|ch| ch.is_ascii_digit())
}

fn clean_contracts(list: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for c in list {
        let c = c.trim();
        if c.is_empty() {
            continue;
        }
        if !contract_ok(c) {
            return Err(format!(
                "{c:?} is not a contract: write name@major, for example reports@1"
            ));
        }
        if !out.iter().any(|x| x == c) {
            out.push(c.to_string());
        }
    }
    if out.len() > CONTRACTS_MAX {
        return Err(format!("a key has at most {CONTRACTS_MAX} contracts"));
    }
    out.sort();
    Ok(out)
}

fn clean_label(label: &str) -> Result<String, String> {
    let l = match label.trim() {
        "" => "key",
        l => l,
    };
    if l.chars().count() > AGENT_LABEL_MAX || l.chars().any(char::is_control) {
        return Err(format!(
            "the label of a key is at most {AGENT_LABEL_MAX} characters on one line"
        ));
    }
    Ok(l.to_string())
}

fn is_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The first 8 digits of the SHA-256 of `text`: the typo check of the hash form.
fn check_of(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))[..8].to_string()
}

/// What `obop service-key hash` does: refuse a key that is too short or too dull, and print its
/// SHA-256 in the form [`HASH_FORM`]`:<64 hex>:<8 hex>`. The last part is a typo check, not a
/// proof that the tool ran (anyone can compute it); it lets an import tell a hash that was made
/// with the tool, whose key was checked, from a bare hash, which needs `unchecked`.
pub fn hash_key_for_import(key: &str) -> Result<String, String> {
    let key = key.trim_end_matches(['\n', '\r']);
    if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("a key must have no space and no control character".into());
    }
    if key.chars().count() < 32 {
        return Err("a key must have at least 32 characters".into());
    }
    let distinct: std::collections::HashSet<char> = key.chars().collect();
    if distinct.len() < 12 {
        return Err("a key must have at least 12 different characters".into());
    }
    let h = token_hash(key);
    let head = format!("{HASH_FORM}:{h}");
    Ok(format!("{head}:{}", check_of(&head)))
}

/// A hash as an import takes it: the tool's form (checked, and `true`) or a bare SHA-256 (`false`).
fn parse_hash(text: &str) -> Result<(String, bool), String> {
    let t = text.trim();
    if let Some(rest) = t.strip_prefix(&format!("{HASH_FORM}:")) {
        let (h, chk) = rest
            .split_once(':')
            .ok_or("the hash has lost its last part: copy the whole line")?;
        if !is_hash(h) {
            return Err("the hash is not 64 lower case hexadecimal digits".into());
        }
        if check_of(&format!("{HASH_FORM}:{h}")) != chk {
            return Err("the check at the end of the hash does not match: it was mistyped".into());
        }
        return Ok((h.to_string(), true));
    }
    let lower = t.to_ascii_lowercase();
    if is_hash(&lower) {
        return Ok((lower, false));
    }
    Err(
        "not a hash: give the line `obop service-key hash` prints, or 64 hexadecimal digits"
            .to_string(),
    )
}

fn text_of<'a>(f: &'a Fields, k: &str) -> &'a str {
    f.get(k).and_then(J::as_str).unwrap_or_default()
}

fn num(f: &Fields, k: &str, default: u32) -> u32 {
    f.get(k)
        .and_then(J::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(default)
}

fn limits_of(f: &Fields) -> ServiceLimits {
    let d = ServiceLimits::default();
    ServiceLimits {
        per_minute: num(f, "per_minute", d.per_minute),
        bulk_per_minute: num(f, "bulk_per_minute", d.bulk_per_minute),
        uploads_per_10_minutes: num(f, "uploads_per_10_minutes", d.uploads_per_10_minutes),
    }
}

fn check_limits(l: &ServiceLimits) -> Result<(), String> {
    if !(1..=MAX_CALLS_PER_MINUTE).contains(&l.per_minute) {
        return Err(format!(
            "per_minute is 1 to {MAX_CALLS_PER_MINUTE} calls a minute"
        ));
    }
    if l.bulk_per_minute > MAX_BULK_PER_MINUTE {
        return Err(format!(
            "bulk_per_minute is 0 to {MAX_BULK_PER_MINUTE} (0 allows no bulk call)"
        ));
    }
    if l.uploads_per_10_minutes > MAX_UPLOADS_PER_10 {
        return Err(format!(
            "uploads_per_10_minutes is 0 to {MAX_UPLOADS_PER_10} (0 allows no upload)"
        ));
    }
    Ok(())
}

fn clean_groups_of(
    groups: &[String],
    known: &[String],
    held: &[String],
) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for g in groups {
        let g = g.trim();
        if g.is_empty() {
            continue;
        }
        if g == obop_commands::ANY_GROUP {
            return Err("`*` names no group: list the groups the account may use".into());
        }
        if administrative(g) {
            return Err(format!(
                "{g} is an administrative group, which a service account may never hold"
            ));
        }
        // A group the account already holds may stay although a module was removed since.
        if !known.iter().any(|k| k == g) && !held.iter().any(|k| k == g) {
            return Err(format!("{g} is not a registered permission group"));
        }
        if !out.iter().any(|x| x == g) {
            out.push(g.to_string());
        }
    }
    out.sort();
    Ok(out)
}

fn admin_ok(admin: &Principal) -> Result<(), String> {
    if admin.kind == PrincipalKind::User && !admin.mfa_limited && admin.groups.contains(ADMIN_GROUP)
    {
        Ok(())
    } else {
        Err("service accounts are administered by an enabled administrator".into())
    }
}

impl Auth {
    fn svc_get(&self, name: &str) -> Result<Option<Fields>, String> {
        self.backend.get(TABLE, name)
    }

    /// An account that exists and can still be changed (not retired).
    fn svc_open(&self, name: &str) -> Result<Fields, String> {
        let f = self
            .svc_get(name)?
            .ok_or_else(|| format!("no service account {name}"))?;
        if f.get("retired").and_then(J::as_bool) == Some(true) {
            return Err(format!("service account {name} is retired for good"));
        }
        Ok(f)
    }

    fn svc_keys_of(&self, name: &str) -> Result<Vec<(String, Fields)>, String> {
        Ok(self
            .backend
            .find("auth_token", "owner", &J::from(principal_id(name)))?
            .into_iter()
            .filter(|(_, t)| t.get("kind").and_then(J::as_str) == Some("service"))
            .collect())
    }

    fn live(&self, t: &Fields) -> bool {
        t.get("revoked").and_then(J::as_bool) != Some(true)
            && t.get("expires_at")
                .and_then(J::as_u64)
                .is_some_and(|e| e > self.now())
    }

    fn svc_principal(&self, name: &str, f: &Fields) -> Option<Principal> {
        if f.get("disabled").and_then(J::as_bool) == Some(true)
            || f.get("retired").and_then(J::as_bool) == Some(true)
        {
            return None;
        }
        let groups = str_list(&f.get("groups").cloned().unwrap_or(J::Null));
        Some(Principal::service(
            &principal_id(name),
            &groups.iter().map(String::as_str).collect::<Vec<_>>(),
            limits_of(f),
        ))
    }

    /// The principal of an account for work inside the process (D102): no key, no token.
    pub fn service_principal(&self, name: &str) -> Option<Principal> {
        let name = name.trim().to_lowercase();
        let f = self.svc_get(&name).ok()??;
        self.svc_principal(&name, &f)
    }

    fn account_row(&self, name: &str, f: &Fields) -> Result<J, String> {
        let keys = self.svc_keys_of(name)?;
        let live = keys.iter().filter(|(_, t)| self.live(t)).count();
        let last = keys
            .iter()
            .filter_map(|(_, t)| t.get("last_used_at").and_then(J::as_u64))
            .max();
        let l = limits_of(f);
        let mut groups = str_list(&f.get("groups").cloned().unwrap_or(J::Null));
        groups.sort();
        Ok(json!({
            "name": name,
            "description": text_of(f, "description"),
            "groups": groups,
            "disabled": f.get("disabled").and_then(J::as_bool) == Some(true),
            "retired": f.get("retired").and_then(J::as_bool) == Some(true),
            "per_minute": l.per_minute,
            "bulk_per_minute": l.bulk_per_minute,
            "uploads_per_10_minutes": l.uploads_per_10_minutes,
            "live_keys": live,
            "last_used_at": last,
            "made_at": f.get("created_at").and_then(J::as_u64).unwrap_or(0),
            "made_by": text_of(f, "created_by"),
        }))
    }

    fn key_row(&self, name: &str, t: &Fields) -> J {
        let now = self.now();
        let ends = t.get("expires_at").and_then(J::as_u64).unwrap_or(0);
        let revoked = t.get("revoked").and_then(J::as_bool) == Some(true);
        let status = if revoked {
            "revoked"
        } else if ends <= now {
            "ended"
        } else {
            "live"
        };
        let days_left = if status == "live" {
            (ends - now).div_ceil(86_400)
        } else {
            0
        };
        json!({
            "id": text_of(t, "key_id"),
            "account": name,
            "label": text_of(t, "label"),
            "contracts": str_list(&t.get("contracts").cloned().unwrap_or(J::Null)),
            "imported": t.get("imported").and_then(J::as_bool) == Some(true),
            "made_at": t.get("created_at").and_then(J::as_u64).unwrap_or(0),
            "made_by": text_of(t, "created_by"),
            "expires_at": ends,
            "days_left": days_left,
            "status": status,
            "expiring_soon": status == "live" && days_left <= WARN_DAYS,
            "last_used_at": t.get("last_used_at").and_then(J::as_u64),
        })
    }

    /// Write one line of the security log about an account.
    fn svc_event(&self, name: &str, kind: &str, actor: &str, detail: &str) {
        self.event(&principal_id(name), kind, actor, detail);
    }

    /// Write the entry once in `every_ms` for `key`, whichever process sees it first.
    fn svc_event_throttled(&self, name: &str, kind: &str, key: &str, every_ms: u64, detail: &str) {
        let first = self
            .backend
            .counter_add(&format!("auth.svc:{kind}:{key}"), every_ms, false)
            .map_or(true, |n| n == 1);
        if first {
            self.svc_event(name, kind, &principal_id(name), detail);
        }
    }

    /// A known key was refused: say so in the log, once an hour per key and reason.
    fn svc_refused(&self, name: &str, key_id: &str, reason: &str, via: &str) {
        self.svc_event_throttled(
            name,
            "service_key_refused",
            &format!("{key_id}:{reason}"),
            REFUSED_EVERY_MS,
            &format!("key {key_id}: {reason}; at {via}"),
        );
    }

    /// The log line of a retirement that the store stopped half way: the account is retired, some
    /// keys may still be unrevoked (they cannot be used, the account is refused), and the call
    /// fails so that an administrator repeats it.
    fn retire_incomplete(
        &self,
        name: &str,
        actor: &str,
        revoked: u64,
        note_part: &str,
        e: String,
    ) -> String {
        obop_storage::fault::mark_partial();
        self.svc_event(
            name,
            "service_account_retired",
            actor,
            &format!(
                "{revoked} live key(s) revoked so far{note_part}; INCOMPLETE: ending the keys was refused by the store ({e}); repeat the request"
            ),
        );
        e
    }

    fn make_key(
        &self,
        admin: &Principal,
        name: &str,
        id_hash: Option<String>,
        new: &NewKey<'_>,
        kind_of_event: &'static str,
    ) -> Result<(Option<String>, J), String> {
        admin_ok(admin)?;
        let name = clean_name(name)?;
        let label = clean_label(new.label)?;
        if !(1..=SERVICE_KEY_MAX_DAYS).contains(&new.days) {
            return Err(format!(
                "a key must end: give days, from 1 to {SERVICE_KEY_MAX_DAYS}"
            ));
        }
        let contracts = clean_contracts(new.contracts)?;
        // The count and the write happen under one lock, so two requests cannot both see one
        // live key and both make a second.
        let _lock = self.backend.lock(&format!("auth.service:{name}"))?;
        self.svc_open(&name)?;
        let live: Vec<String> = self
            .svc_keys_of(&name)?
            .iter()
            .filter(|(_, t)| self.live(t))
            .map(|(_, t)| text_of(t, "key_id").to_string())
            .collect();
        if live.len() >= MAX_LIVE_KEYS {
            return Err(format!(
                "two_keys_live: {name} already has {} live keys ({}); revoke one first, or wait until one ends",
                live.len(),
                live.join(", ")
            ));
        }
        let (key, hash) = match id_hash {
            Some(h) => (None, h),
            None => {
                let k = format!("{KEY_PREFIX}{}", hex(&random_bytes::<32>()));
                let h = token_hash(&k);
                (Some(k), h)
            }
        };
        let key_id = hex(&random_bytes::<6>());
        let now = self.now();
        let mut f = Fields::new();
        f.insert("owner".into(), J::from(principal_id(&name)));
        f.insert("kind".into(), J::from("service"));
        f.insert("scopes".into(), json!([]));
        f.insert("label".into(), J::from(label.as_str()));
        f.insert("expires_at".into(), J::from(now + new.days * 86_400));
        f.insert("revoked".into(), J::Bool(false));
        f.insert("limited".into(), J::Bool(false));
        f.insert("created_at".into(), J::from(now));
        f.insert("created_by".into(), J::from(admin.id.as_str()));
        f.insert("key_id".into(), J::from(key_id.as_str()));
        f.insert("contracts".into(), json!(contracts));
        f.insert(
            "imported".into(),
            J::Bool(kind_of_event == "service_key_imported"),
        );
        f.insert("last_used_at".into(), J::Null);
        self.backend.insert("auth_token", &hash, &f).map_err(|e| {
            if e.contains("duplicate") || e.contains("UNIQUE") || e.contains("unique") {
                "that key is already stored".to_string()
            } else {
                e
            }
        })?;
        // The account is read once more after the write: a retire that ran in between has
        // revoked the keys it listed, and this one was not among them.
        let after = self.svc_get(&name);
        let still = matches!(
            &after,
            Ok(Some(a)) if a.get("retired").and_then(J::as_bool) != Some(true)
        );
        if !still {
            let mut p = Fields::new();
            p.insert("revoked".into(), J::Bool(true));
            let _ = self.backend.update("auth_token", &hash, &p);
            after?;
            return Err(format!(
                "service account {name} was retired while the key was being made; no key was issued"
            ));
        }
        let row = self.key_row(&name, &f);
        // The line says which key, how long and for what; never the key and never its hash.
        self.svc_event(
            &name,
            kind_of_event,
            &admin.id,
            &format!(
                "key {key_id}; label {label:?}; ends in {} days; contracts {}",
                new.days,
                if contracts.is_empty() {
                    "none (a core key)".to_string()
                } else {
                    contracts.join(", ")
                }
            ),
        );
        Ok((key, row))
    }

    /// Turn a service key into the principal of its account (D102 Decision 7).
    pub fn resolve_service(
        &self,
        key: &str,
        door: ServiceUse<'_>,
    ) -> Result<Principal, ServiceError> {
        let hash = token_hash(key);
        let t = match self.backend.get("auth_token", &hash) {
            Ok(Some(t)) if t.get("kind").and_then(J::as_str) == Some("service") => t,
            Ok(_) => return Err(ServiceError::Unknown),
            Err(e) => return Err(ServiceError::Unavailable(e)),
        };
        let Some(name) = t
            .get("owner")
            .and_then(J::as_str)
            .and_then(|o| o.strip_prefix("service:"))
        else {
            return Err(ServiceError::Unknown);
        };
        let key_id = text_of(&t, "key_id").to_string();
        let refuse = |reason: &str, e: ServiceError| {
            self.svc_refused(name, &key_id, reason, door.via);
            Err(e)
        };
        if t.get("revoked").and_then(J::as_bool) == Some(true) {
            return refuse("revoked", ServiceError::Unknown);
        }
        if t.get("expires_at")
            .and_then(J::as_u64)
            .is_none_or(|e| e <= self.now())
        {
            return refuse("ended", ServiceError::Unknown);
        }
        let account = match self.svc_get(name) {
            Ok(Some(a)) => a,
            Ok(None) => return refuse("no account", ServiceError::Unknown),
            Err(e) => return Err(ServiceError::Unavailable(e)),
        };
        let Some(principal) = self.svc_principal(name, &account) else {
            return refuse("account disabled or retired", ServiceError::Unknown);
        };
        // Every call of a live key counts, at the door it is for and at one it is not, so a key
        // that is tried against the wrong routes is limited like any other use.
        let limit = principal.service.map_or(600, |l| u64::from(l.per_minute));
        if let Err(wait) = obop_storage::limit::hit(
            &*self.backend,
            &format!("auth.svc.rate:{name}"),
            limit,
            60_000,
        ) {
            return Err(ServiceError::RateLimited { retry_after: wait });
        }
        let contracts = str_list(&t.get("contracts").cloned().unwrap_or(J::Null));
        let fits = match door.contract {
            None => contracts.is_empty(),
            Some("") => false,
            Some(c) => contracts.iter().any(|x| x == c),
        };
        if !fits {
            return refuse("wrong door", ServiceError::WrongSurface);
        }
        // The use is visible: the first one, and then once an hour.
        self.svc_event_throttled(
            name,
            "service_key_used",
            &key_id,
            USED_EVERY_MS,
            &format!("key {key_id}; at {}", door.via),
        );
        let now = self.now();
        let stale = t
            .get("last_used_at")
            .and_then(J::as_u64)
            .is_none_or(|u| now.saturating_sub(u) >= LAST_USED_EVERY_SECS);
        if stale {
            let mut p = Fields::new();
            p.insert("last_used_at".into(), J::from(now));
            let _ = self.backend.update("auth_token", &hash, &p);
        }
        Ok(principal)
    }
}

impl ServiceApi for Auth {
    fn list_accounts(&self, admin: &Principal) -> Result<Vec<J>, String> {
        admin_ok(admin)?;
        let mut rows = Vec::new();
        for (name, f) in self.backend.list(TABLE)? {
            rows.push(self.account_row(&name, &f)?);
        }
        rows.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        Ok(rows)
    }

    fn get_account(&self, admin: &Principal, name: &str) -> Result<J, String> {
        admin_ok(admin)?;
        let name = clean_name(name)?;
        let f = self
            .svc_get(&name)?
            .ok_or_else(|| format!("no service account {name}"))?;
        self.account_row(&name, &f)
    }

    fn create(
        &self,
        admin: &Principal,
        name: &str,
        description: &str,
        groups: &[String],
        limits: ServiceLimits,
        known: &[String],
    ) -> Result<J, String> {
        admin_ok(admin)?;
        let name = clean_name(name)?;
        let description = description.trim();
        if description.chars().count() > DESCRIPTION_MAX
            || description.chars().any(char::is_control)
        {
            return Err(format!(
                "the description is at most {DESCRIPTION_MAX} characters on one line"
            ));
        }
        check_limits(&limits)?;
        let groups = clean_groups_of(groups, known, &[])?;
        let mut f = Fields::new();
        f.insert("description".into(), J::from(description));
        f.insert("groups".into(), json!(groups));
        f.insert("disabled".into(), J::Bool(false));
        f.insert("retired".into(), J::Bool(false));
        f.insert("per_minute".into(), J::from(limits.per_minute));
        f.insert("bulk_per_minute".into(), J::from(limits.bulk_per_minute));
        f.insert(
            "uploads_per_10_minutes".into(),
            J::from(limits.uploads_per_10_minutes),
        );
        f.insert("created_at".into(), J::from(self.now()));
        f.insert("created_by".into(), J::from(admin.id.as_str()));
        self.backend.insert(TABLE, &name, &f).map_err(|e| {
            if e.contains("duplicate") || e.contains("UNIQUE") || e.contains("unique") {
                format!("service account {name} exists")
            } else {
                e
            }
        })?;
        self.svc_event(
            &name,
            "service_account_created",
            &admin.id,
            &format!("groups {}", groups.join(", ")),
        );
        self.account_row(&name, &f)
    }

    fn set_groups(
        &self,
        admin: &Principal,
        name: &str,
        groups: &[String],
        known: &[String],
    ) -> Result<J, String> {
        admin_ok(admin)?;
        let name = clean_name(name)?;
        let _lock = self.backend.lock(&format!("auth.service:{name}"))?;
        let f = self.svc_open(&name)?;
        let before = {
            let mut b = str_list(&f.get("groups").cloned().unwrap_or(J::Null));
            b.sort();
            b
        };
        let after = clean_groups_of(groups, known, &before)?;
        let mut p = Fields::new();
        p.insert("groups".into(), json!(after));
        self.backend.update(TABLE, &name, &p)?;
        self.svc_event(
            &name,
            "service_account_groups",
            &admin.id,
            &format!("from [{}] to [{}]", before.join(", "), after.join(", ")),
        );
        let row = self.account_row(&name, &self.svc_open(&name)?)?;
        Ok(json!({"name": name, "before": before, "after": after, "account": row}))
    }

    fn set_limits(
        &self,
        admin: &Principal,
        name: &str,
        per_minute: Option<u32>,
        bulk_per_minute: Option<u32>,
        uploads_per_10_minutes: Option<u32>,
    ) -> Result<J, String> {
        admin_ok(admin)?;
        let name = clean_name(name)?;
        let _lock = self.backend.lock(&format!("auth.service:{name}"))?;
        let f = self.svc_open(&name)?;
        let was = limits_of(&f);
        let now = ServiceLimits {
            per_minute: per_minute.unwrap_or(was.per_minute),
            bulk_per_minute: bulk_per_minute.unwrap_or(was.bulk_per_minute),
            uploads_per_10_minutes: uploads_per_10_minutes.unwrap_or(was.uploads_per_10_minutes),
        };
        check_limits(&now)?;
        let mut p = Fields::new();
        p.insert("per_minute".into(), J::from(now.per_minute));
        p.insert("bulk_per_minute".into(), J::from(now.bulk_per_minute));
        p.insert(
            "uploads_per_10_minutes".into(),
            J::from(now.uploads_per_10_minutes),
        );
        self.backend.update(TABLE, &name, &p)?;
        self.svc_event(
            &name,
            "service_account_limits",
            &admin.id,
            &format!(
                "calls a minute {} (was {}), bulk calls a minute {} (was {}), uploads in 10 minutes {} (was {})",
                now.per_minute,
                was.per_minute,
                now.bulk_per_minute,
                was.bulk_per_minute,
                now.uploads_per_10_minutes,
                was.uploads_per_10_minutes
            ),
        );
        self.account_row(&name, &self.svc_open(&name)?)
    }

    fn set_disabled(&self, admin: &Principal, name: &str, disabled: bool) -> Result<J, String> {
        admin_ok(admin)?;
        let name = clean_name(name)?;
        let _lock = self.backend.lock(&format!("auth.service:{name}"))?;
        self.svc_open(&name)?;
        let mut p = Fields::new();
        p.insert("disabled".into(), J::Bool(disabled));
        self.backend.update(TABLE, &name, &p)?;
        if disabled {
            self.svc_event(
                &name,
                "service_account_disabled",
                &admin.id,
                "its keys stop working until it is enabled",
            );
        } else {
            self.svc_event(
                &name,
                "service_account_enabled",
                &admin.id,
                "its keys that have not ended work again",
            );
        }
        self.account_row(&name, &self.svc_open(&name)?)
    }

    fn retire(&self, admin: &Principal, name: &str, note: &str) -> Result<J, String> {
        admin_ok(admin)?;
        let name = clean_name(name)?;
        let note = note.trim();
        if note.chars().count() > 200 || note.chars().any(char::is_control) {
            return Err("the note is at most 200 characters on one line".into());
        }
        let _lock = self.backend.lock(&format!("auth.service:{name}"))?;
        self.svc_get(&name)?
            .ok_or_else(|| format!("no service account {name}"))?;
        // Disable first, so that nothing new authenticates while the keys are listed and ended.
        let mut p = Fields::new();
        p.insert("disabled".into(), J::Bool(true));
        p.insert("retired".into(), J::Bool(true));
        self.backend.update(TABLE, &name, &p)?;
        let note_part = if note.is_empty() {
            String::new()
        } else {
            format!("; {note}")
        };
        // The account is already retired and cannot sign in. If ending a key is refused by the
        // store, the retirement is still logged, with what is missing, and the call fails so that
        // it is repeated (a repeat ends the keys that are left).
        let mut revoked = 0u64;
        let keys = match self.svc_keys_of(&name) {
            Ok(k) => k,
            Err(e) => return Err(self.retire_incomplete(&name, &admin.id, revoked, &note_part, e)),
        };
        for (hash, t) in keys {
            if t.get("revoked").and_then(J::as_bool) == Some(true) {
                continue;
            }
            let was_live = self.live(&t);
            let mut r = Fields::new();
            r.insert("revoked".into(), J::Bool(true));
            match self.backend.update("auth_token", &hash, &r) {
                Ok(true) => revoked += u64::from(was_live),
                Ok(false) => {}
                Err(e) => {
                    return Err(self.retire_incomplete(&name, &admin.id, revoked, &note_part, e));
                }
            }
        }
        self.svc_event(
            &name,
            "service_account_retired",
            &admin.id,
            &format!("{revoked} live key(s) revoked for good{note_part}"),
        );
        let row = self.account_row(&name, &self.svc_get(&name)?.unwrap_or_default())?;
        Ok(json!({"account": row, "revoked_keys": revoked}))
    }

    fn list_keys(&self, admin: &Principal, account: Option<&str>) -> Result<Vec<J>, String> {
        admin_ok(admin)?;
        let names: Vec<String> = match account {
            Some(a) => {
                let a = clean_name(a)?;
                self.svc_get(&a)?
                    .ok_or_else(|| format!("no service account {a}"))?;
                vec![a]
            }
            None => self
                .backend
                .list(TABLE)?
                .into_iter()
                .map(|(n, _)| n)
                .collect(),
        };
        let mut rows: Vec<(u64, J)> = Vec::new();
        for n in names {
            for (_, t) in self.svc_keys_of(&n)? {
                let made = t.get("created_at").and_then(J::as_u64).unwrap_or(0);
                rows.push((made, self.key_row(&n, &t)));
            }
        }
        rows.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1["id"].as_str().cmp(&b.1["id"].as_str()))
        });
        Ok(rows.into_iter().map(|(_, r)| r).collect())
    }

    fn issue_key(&self, admin: &Principal, account: &str, new: &NewKey<'_>) -> Result<J, String> {
        let (key, mut row) = self.make_key(admin, account, None, new, "service_key_issued")?;
        row["key"] = J::from(key.unwrap_or_default());
        Ok(row)
    }

    fn import_key(
        &self,
        admin: &Principal,
        account: &str,
        hash: &str,
        new: &NewKey<'_>,
        unchecked: bool,
    ) -> Result<J, String> {
        admin_ok(admin)?;
        let (h, by_tool) = parse_hash(hash)?;
        if !by_tool && !unchecked {
            return Err(
                "this is a bare hash: nobody checked that its key is long enough. Hash the key with `obop service-key hash` and give that line, or say unchecked = true if you vouch for the key"
                    .into(),
            );
        }
        let (_, row) = self.make_key(admin, account, Some(h), new, "service_key_imported")?;
        Ok(row)
    }

    fn revoke_key(&self, admin: &Principal, account: &str, key_id: &str) -> Result<J, String> {
        admin_ok(admin)?;
        let name = clean_name(account)?;
        let key_id = key_id.trim();
        let found = self
            .svc_keys_of(&name)?
            .into_iter()
            .find(|(_, t)| text_of(t, "key_id") == key_id)
            .ok_or_else(|| format!("{name} has no key {key_id}"))?;
        let (hash, t) = found;
        if t.get("revoked").and_then(J::as_bool) == Some(true) {
            return Err(format!("key {key_id} is revoked already"));
        }
        let mut p = Fields::new();
        p.insert("revoked".into(), J::Bool(true));
        if !self.backend.update("auth_token", &hash, &p)? {
            return Err(format!("{name} has no key {key_id}"));
        }
        self.svc_event(
            &name,
            "service_key_revoked",
            &admin.id,
            &format!("key {key_id}; label {:?}", text_of(&t, "label")),
        );
        let mut t = t;
        t.insert("revoked".into(), J::Bool(true));
        Ok(self.key_row(&name, &t))
    }

    fn account_principal(&self, name: &str) -> Option<Principal> {
        self.service_principal(name)
    }
}
