//! The port of service accounts (D102): machine callers with an account and an expiring key, and
//! no password, no session and no sign-in. `obop-auth` implements it; `obop-pkg` binds the
//! commands of the models `service_account` and `service_key` to it; `obop-http` asks
//! [`Authenticator::resolve_service`](crate::Authenticator::resolve_service) for a key that no
//! person or agent owns.

use crate::{Principal, ServiceLimits};
use serde_json::Value as J;

/// What the caller of [`resolve_service`](crate::Authenticator::resolve_service) says about the
/// door the key was presented at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceUse<'a> {
    /// The contract the route serves (`name@major`); `None` for the core routes, which take only a
    /// key that has no contract.
    pub contract: Option<&'a str>,
    /// A short label of the route, for the security log (never a key, never a query string).
    pub via: &'a str,
}

impl<'a> ServiceUse<'a> {
    /// A door no service key is made for (the account, approval, file and drive routes). The key
    /// is looked up as at any door: an unknown, ended or revoked key is answered as unknown and
    /// logged, a live one counts against the account's calls a minute and is refused as at a
    /// wrong door. `via` labels the route family for the security log.
    pub const fn nowhere(via: &'a str) -> Self {
        Self {
            contract: Some(""),
            via,
        }
    }

    /// The core REST routes.
    pub const CORE: ServiceUse<'static> = ServiceUse {
        contract: None,
        via: "rest",
    };
}

/// Why a service key did not become a principal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceError {
    /// No such key, or a revoked or ended one, or an account that is disabled or retired. One
    /// answer for all of them (401), so a caller cannot tell which.
    Unknown,
    /// A valid key at a door it is not made for: a contract key on a core route, a core key on a
    /// contract route, another contract (403).
    WrongSurface,
    /// The account's own limit of calls a minute is spent (429); the number is the seconds to wait.
    RateLimited { retry_after: u64 },
    /// The store would not answer (503); the text is the store's own.
    Unavailable(String),
}

/// What a new key is made with: a label, how long it lives and the contracts it is scoped to.
#[derive(Debug, Clone, Copy)]
pub struct NewKey<'a> {
    pub label: &'a str,
    pub days: u64,
    pub contracts: &'a [String],
}

/// The administration of service accounts and their keys. Every method that changes or lists
/// takes the administrator the call runs as (read again from the stored account by the command, as
/// `AccountsApi::administrator` does) and refuses anyone else. Errors are the text of the refusal;
/// a text that is a refused store read says so in the way `Fault::is_transient` reads.
pub trait ServiceApi: Send + Sync {
    /// The service accounts, by name. Each row: `name`, `description`, `groups`, `disabled`,
    /// `retired`, `per_minute`, `bulk_per_minute`, `uploads_per_10_minutes`, `live_keys`,
    /// `last_used_at`, `made_at`, `made_by`.
    fn list_accounts(&self, admin: &Principal) -> Result<Vec<J>, String>;
    /// One account as `accounts` shows it.
    fn get_account(&self, admin: &Principal, name: &str) -> Result<J, String>;
    /// Make an account. `known` lists the registered permission groups.
    fn create(
        &self,
        admin: &Principal,
        name: &str,
        description: &str,
        groups: &[String],
        limits: ServiceLimits,
        known: &[String],
    ) -> Result<J, String>;
    /// Replace the groups. Returns `{name, before, after}`.
    fn set_groups(
        &self,
        admin: &Principal,
        name: &str,
        groups: &[String],
        known: &[String],
    ) -> Result<J, String>;
    /// Change the limits an account is given (the others stay).
    fn set_limits(
        &self,
        admin: &Principal,
        name: &str,
        per_minute: Option<u32>,
        bulk_per_minute: Option<u32>,
        uploads_per_10_minutes: Option<u32>,
    ) -> Result<J, String>;
    /// Disable or enable an account. A retired account cannot be enabled.
    fn set_disabled(&self, admin: &Principal, name: &str, disabled: bool) -> Result<J, String>;
    /// Disable an account for good and revoke every key it has. Returns the account and
    /// `revoked_keys`.
    fn retire(&self, admin: &Principal, name: &str, note: &str) -> Result<J, String>;
    /// The keys of one account, or of all, newest first, never a key and never a hash. Each row:
    /// `id`, `account`, `label`, `contracts`, `imported`, `made_at`, `made_by`, `expires_at`,
    /// `days_left`, `status` (`live`, `ended` or `revoked`), `expiring_soon`, `last_used_at`.
    fn list_keys(&self, admin: &Principal, account: Option<&str>) -> Result<Vec<J>, String>;
    /// Make a key that ends in `days` days (1 to 180). Returns the key row and `key`, the only
    /// time the key is ever seen.
    fn issue_key(&self, admin: &Principal, account: &str, new: &NewKey<'_>) -> Result<J, String>;
    /// Take over a key that already exists, by its hash (the answer of `obop service-key hash`, or
    /// a bare 64-digit SHA-256 with `unchecked`). Returns the key row.
    fn import_key(
        &self,
        admin: &Principal,
        account: &str,
        hash: &str,
        new: &NewKey<'_>,
        unchecked: bool,
    ) -> Result<J, String>;
    /// End a key for good.
    fn revoke_key(&self, admin: &Principal, account: &str, key_id: &str) -> Result<J, String>;
    /// The principal of an account for work inside the process (a job, a publisher): no key, no
    /// token. `None` when the account does not exist, is disabled or is retired.
    fn account_principal(&self, name: &str) -> Option<Principal>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Actor;
    use crate::{PrincipalKind, Value};
    use obop_masking::mode_for;
    use obop_types::{DataClass, MaskMode};

    fn svc() -> Principal {
        Principal::service(
            "service:report",
            &["reports.read"],
            ServiceLimits {
                per_minute: 5,
                bulk_per_minute: 3,
                uploads_per_10_minutes: 0,
            },
        )
    }

    #[test]
    fn a_service_principal_is_not_a_person_an_agent_or_masked() {
        let p = svc();
        assert_eq!(p.kind, PrincipalKind::Service);
        assert!(!p.is_person(), "it is nobody's session");
        assert!(p.scopes.is_none());
        assert!(p.allows("reports.read") && !p.allows("sales.user"));
        assert!(!p.allows("platform.admin"));
        // It reads under the rules of a user, and a secret is never shown.
        assert_eq!(
            mode_for(p.kind, DataClass::Financial, true),
            mode_for(PrincipalKind::User, DataClass::Financial, true)
        );
        assert_eq!(mode_for(p.kind, DataClass::Secret, false), MaskMode::Deny);
        // The actor an engine sees is not an agent, and carries the account's bulk number.
        let a = Actor::of(&p);
        assert!(!a.agent);
        assert_eq!(a.id, "service:report");
        assert_eq!(a.bulk_limit, Some(3));
        assert_eq!(Actor::of(&Principal::user("ada", &[])).bulk_limit, None);
    }

    #[test]
    fn the_bulk_limit_of_a_service_is_its_accounts_own() {
        let mut m = std::collections::BTreeMap::new();
        Actor::of(&svc()).stamp(&mut m);
        let back = Actor::from_input(&Value::Map(m));
        assert_eq!(back.bulk_limit, Some(3));
    }

    #[test]
    fn a_service_kind_is_never_rebuilt_from_a_stored_plan() {
        let stored = serde_json::json!({
            "principal": {"id": "service:x", "kind": "service", "groups": ["a"], "scopes": null},
            "command": "party.erase", "input": {}, "clear": [],
        });
        assert!(crate::shared::Pending::from_json(&stored).is_none());
    }
}
