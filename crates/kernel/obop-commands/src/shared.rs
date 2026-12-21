//! State the dispatcher shares between server processes (B1, D59): the lock that serialises
//! guarded writes and the store of proposed plans.
//!
//! With a shared backend set (`Dispatcher::set_shared`) the write lock is the backend's
//! cross-process lock (a PostgreSQL advisory lock, a SQLite file lock) and a proposed plan is a
//! sealed, expiring record any process can approve. Without one (tests, embedding) both are
//! process-local, as before.

use crate::{Principal, PrincipalKind, Value};
use obop_keys::KeyRing;
use obop_storage::{Backend, LockGuard};
use serde_json::{Value as J, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

/// The lock every guarded write takes (and the signer door of `sign`, around its batch).
pub(crate) const TXN_KEY: &str = "dispatcher.txn";
/// How long a proposed plan waits for a human.
pub(crate) const PLAN_TTL_MS: u64 = 7 * 24 * 3600 * 1000;

/// The backend and key ring a dispatcher shares with other processes.
#[derive(Clone)]
pub struct Shared {
    pub backend: Arc<dyn Backend>,
    pub(crate) ring: KeyRing,
}

impl Shared {
    pub fn new(backend: Arc<dyn Backend>, ring: KeyRing) -> Self {
        Self { backend, ring }
    }
}

/// A proposed call waiting for approval.
#[derive(Clone)]
pub(crate) struct Pending {
    pub principal: Principal,
    pub id: String,
    pub input: Value,
    /// The fields (`model.field`) the agent sent in clear although it is shown them masked: they
    /// count as changed when a person approves the plan, as in the call itself (K63).
    pub clear: Vec<String>,
}

impl Pending {
    fn to_json(&self) -> J {
        let list = |s: &HashSet<String>| {
            let mut v: Vec<&String> = s.iter().collect();
            v.sort();
            json!(v)
        };
        json!({
            "principal": {
                "id": self.principal.id,
                "kind": match self.principal.kind {
                    PrincipalKind::User => "user",
                    PrincipalKind::Agent => "agent",
                    PrincipalKind::Service => "service",
                },
                "groups": list(&self.principal.groups),
                "scopes": self.principal.scopes.as_ref().map(list),
                "mfa_limited": self.principal.mfa_limited,
            },
            "command": self.id,
            "input": self.input.to_json(),
            "clear": self.clear,
        })
    }

    pub(crate) fn from_json(j: &J) -> Option<Pending> {
        let p = &j["principal"];
        let set = |v: &J| -> Option<HashSet<String>> {
            v.as_array().map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
        };
        let kind = match p["kind"].as_str()? {
            "user" => PrincipalKind::User,
            "agent" => PrincipalKind::Agent,
            // A service is never given a plan (the dispatcher refuses an approval for it), so a
            // stored plan that says it was one is not one of ours.
            _ => return None,
        };
        // An agent always carries scopes (`Principal::agent` sets them), and `None` means
        // unrestricted. A stored plan of an agent with no scopes list would otherwise rebuild a
        // principal that has every group of its owner; it gets the empty set, which allows
        // nothing, so a plan that cannot say what the agent was narrowed to runs as an agent
        // narrowed to nothing.
        let scopes = match (kind, set(&p["scopes"])) {
            (PrincipalKind::Agent, None) => Some(HashSet::new()),
            (_, scopes) => scopes,
        };
        Some(Pending {
            principal: Principal {
                id: p["id"].as_str()?.to_string(),
                kind,
                groups: set(&p["groups"])?,
                scopes,
                mfa_limited: p["mfa_limited"].as_bool().unwrap_or(false),
                // A mobile app's token is never refused for approval, so it is never in a plan.
                device: None,
                service: None,
            },
            id: j["command"].as_str()?.to_string(),
            input: Value::from_json(&j["input"]),
            clear: j["clear"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default(),
        })
    }
}

/// Held for the duration of one guarded write. A call made on the thread that already holds the
/// lock of the same dispatcher (a command that runs others under `Dispatcher::serialized`, Q12)
/// gets an empty guard instead of waiting for itself.
#[allow(dead_code)]
pub(crate) enum TxnGuard<'a> {
    Local(MutexGuard<'a, ()>, Holder),
    Shared(LockGuard, Holder),
    Nested,
}

thread_local! {
    /// The lock (by the address of the dispatcher's mutex) this thread holds, 0 for none.
    static HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Marks the thread as the holder of the lock until it is released.
pub(crate) struct Holder;

impl Drop for Holder {
    fn drop(&mut self) {
        HELD.with(|h| h.set(0));
    }
}

/// Pending plans, in memory or in the shared backend.
#[derive(Default)]
pub(crate) struct Plans {
    local: Mutex<HashMap<String, Pending>>,
}

fn purpose(plan_id: &str) -> String {
    format!("plan:{plan_id}")
}

impl Plans {
    pub fn put(&self, shared: Option<&Shared>, plan_id: &str, p: &Pending) -> Result<(), String> {
        match shared {
            Some(s) => {
                let sealed = s
                    .ring
                    .seal_str(&purpose(plan_id), &p.to_json().to_string())
                    .map_err(String::from)?;
                s.backend
                    .kv_put(&format!("plan:{plan_id}"), &sealed, Some(PLAN_TTL_MS))
            }
            None => {
                self.local
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(plan_id.to_string(), p.clone());
                Ok(())
            }
        }
    }

    pub fn get(&self, shared: Option<&Shared>, plan_id: &str) -> Option<Pending> {
        match shared {
            Some(s) => {
                let sealed = s.backend.kv_get(&format!("plan:{plan_id}")).ok()??;
                let text = s.ring.open_str(&purpose(plan_id), &sealed).ok()?;
                Pending::from_json(&serde_json::from_str(&text).ok()?)
            }
            None => self
                .local
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(plan_id)
                .cloned(),
        }
    }

    /// Take the plan out, so it runs once. A refusal of the store is an error: a plan that is
    /// still there would run again.
    pub fn remove(&self, shared: Option<&Shared>, plan_id: &str) -> Result<(), String> {
        match shared {
            Some(s) => s.backend.kv_delete(&format!("plan:{plan_id}")).map(|_| ()),
            None => {
                self.local
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(plan_id);
                Ok(())
            }
        }
    }
}

/// The key of the receipt of a plan (D97): `planrec:` does not start with `plan:`, so a scan of
/// the plans never returns a receipt.
fn receipt_key(plan_id: &str) -> String {
    format!("planrec:{plan_id}")
}

/// The marker that the expiry of a plan was written to the log once (`kv_put_new`).
fn expired_key(plan_id: &str) -> String {
    format!("planexp:{plan_id}")
}

/// Receipts of plans (D97): small, non-secret facts about a plan (who proposed which command on
/// which record, when, and what became of it), sealed like the plan and kept longer than it. The
/// text is the JSON of `plans::Receipt`; this layer only stores it.
#[derive(Default)]
pub(crate) struct Receipts {
    local: Mutex<HashMap<String, String>>,
    expired: Mutex<HashSet<String>>,
}

impl Receipts {
    pub fn put(
        &self,
        shared: Option<&Shared>,
        plan_id: &str,
        json: &str,
        ttl_ms: u64,
    ) -> Result<(), String> {
        match shared {
            Some(s) => {
                let key = receipt_key(plan_id);
                let sealed = s.ring.seal_str(&key, json).map_err(String::from)?;
                s.backend.kv_put(&key, &sealed, Some(ttl_ms))
            }
            None => {
                self.local
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(plan_id.to_string(), json.to_string());
                Ok(())
            }
        }
    }

    pub fn get(&self, shared: Option<&Shared>, plan_id: &str) -> Option<String> {
        match shared {
            Some(s) => {
                let key = receipt_key(plan_id);
                let sealed = s.backend.kv_get(&key).ok()??;
                s.ring.open_str(&key, &sealed).ok()
            }
            None => self
                .local
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(plan_id)
                .cloned(),
        }
    }

    /// Every receipt that has not run out, by plan id. A receipt that cannot be opened is left
    /// out (it belongs to no plan anyone can act on).
    pub fn all(&self, shared: Option<&Shared>) -> Result<Vec<(String, String)>, String> {
        match shared {
            Some(s) => Ok(s
                .backend
                .kv_scan("planrec:")?
                .into_iter()
                .filter_map(|(key, sealed)| {
                    let id = key.strip_prefix("planrec:")?.to_string();
                    let text = s.ring.open_str(&key, &sealed).ok()?;
                    Some((id, text))
                })
                .collect()),
            None => Ok(self
                .local
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()),
        }
    }

    /// True for the first caller only, in every process: the one that writes `plan_expired`.
    pub fn first_to_expire(&self, shared: Option<&Shared>, plan_id: &str) -> bool {
        match shared {
            Some(s) => s
                .backend
                .kv_put_new(&expired_key(plan_id), "1", Some(40 * 24 * 3600 * 1000))
                .unwrap_or(false),
            None => self
                .expired
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(plan_id.to_string()),
        }
    }
}

impl Plans {
    /// Every plan waiting, by id. A plan that cannot be opened or read is left out.
    pub fn all(&self, shared: Option<&Shared>) -> Result<Vec<(String, Pending)>, String> {
        match shared {
            Some(s) => Ok(s
                .backend
                .kv_scan("plan:")?
                .into_iter()
                .filter_map(|(key, sealed)| {
                    let id = key.strip_prefix("plan:")?.to_string();
                    let text = s.ring.open_str(&purpose(&id), &sealed).ok()?;
                    let p = Pending::from_json(&serde_json::from_str(&text).ok()?)?;
                    Some((id, p))
                })
                .collect()),
            None => Ok(self
                .local
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()),
        }
    }
}

/// The refusal of a write whose lock could not be taken: a wait that ran out (the exact words
/// every backend uses, "timed out waiting for lock dispatcher.txn") is `lock_timeout` with the
/// lock and the wait (J6), which the surfaces answer as "retry later"; any other error (a refused
/// connection, a storage fault the pool noted) is passed on as it is.
fn lock_refusal(e: String) -> String {
    if e == format!("timed out waiting for lock {TXN_KEY}") {
        let wait = obop_storage::lock_wait(TXN_KEY).unwrap_or(obop_storage::LOCK_WAIT);
        crate::errors::lock_timeout_refusal(TXN_KEY, wait)
    } else {
        e
    }
}

pub(crate) fn txn_lock<'a>(
    shared: Option<&Shared>,
    local: &'a Mutex<()>,
) -> Result<TxnGuard<'a>, String> {
    let key = local as *const Mutex<()> as usize;
    if HELD.with(|h| h.get()) == key {
        return Ok(TxnGuard::Nested);
    }
    let g = match shared {
        Some(s) => TxnGuard::Shared(s.backend.lock(TXN_KEY).map_err(lock_refusal)?, Holder),
        None => TxnGuard::Local(local.lock().unwrap_or_else(|e| e.into_inner()), Holder),
    };
    HELD.with(|h| h.set(key));
    Ok(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending() -> Pending {
        Pending {
            principal: Principal::agent("ada/agent", &["sales.user", "base.user"], &["sales.user"]),
            id: "sales.order.confirm".into(),
            input: Value::map([
                ("id", Value::text("o1")),
                ("n", Value::Int(3)),
                ("tags", Value::List(vec![Value::text("a"), Value::Null])),
            ]),
            clear: vec!["sales_order.note".into()],
        }
    }

    #[test]
    fn a_plan_survives_a_round_trip_through_json() {
        let p = pending();
        let back = Pending::from_json(&p.to_json()).unwrap();
        assert_eq!(back.id, p.id);
        assert_eq!(back.clear, p.clear);
        assert_eq!(back.input, p.input);
        assert_eq!(back.principal.id, p.principal.id);
        assert_eq!(back.principal.kind, PrincipalKind::Agent);
        assert_eq!(back.principal.groups, p.principal.groups);
        assert_eq!(back.principal.scopes, p.principal.scopes);
    }

    /// Only a user who is not narrowed is a person. An agent whose scopes are `None` (no
    /// constructor makes one; a stored plan could describe one) is not a person, so the checks that
    /// are for a person alone (the branding commands, the approval, the account routes) refuse it.
    #[test]
    fn an_agent_with_no_scopes_is_not_a_person() {
        let mut agent = Principal::agent("ada/agent", &["platform.admin"], &["platform.admin"]);
        assert!(!agent.is_person());
        agent.scopes = None;
        assert!(
            !agent.is_person(),
            "an unrestricted agent is still an agent"
        );
        assert!(Principal::user("ada", &["platform.admin"]).is_person());
        let mut narrowed = Principal::user("ada", &["platform.admin"]);
        narrowed.scopes = Some(HashSet::new());
        assert!(
            !narrowed.is_person(),
            "a narrowed user is not a person either"
        );
    }

    /// A stored plan of an agent with no scopes list is rebuilt as an agent narrowed to nothing,
    /// never as a principal that holds everything its owner holds and looks like a person.
    #[test]
    fn a_stored_plan_of_an_agent_without_scopes_is_rebuilt_narrowed_to_nothing() {
        for scopes in [Some(J::Null), Some(json!("sales.user")), None] {
            let mut j = pending().to_json();
            match scopes {
                Some(v) => j["principal"]["scopes"] = v,
                None => {
                    j["principal"].as_object_mut().unwrap().remove("scopes");
                }
            }
            let back = Pending::from_json(&j).unwrap();
            assert_eq!(back.principal.kind, PrincipalKind::Agent);
            assert_eq!(back.principal.scopes, Some(HashSet::new()), "{j}");
            assert!(!back.principal.is_person());
            assert!(!back.principal.allows("sales.user"), "holds nothing: {j}");
        }
        // A user's plan keeps the scopes it has: none, and a list.
        let user = Pending {
            principal: Principal::user("ada", &["sales.user"]),
            ..pending()
        };
        let back = Pending::from_json(&user.to_json()).unwrap();
        assert_eq!(back.principal.scopes, None);
        assert!(back.principal.is_person());
        let mut scoped = user.clone();
        scoped.principal.scopes = Some(["sales.user".to_string()].into_iter().collect());
        let back = Pending::from_json(&scoped.to_json()).unwrap();
        assert_eq!(back.principal.scopes, scoped.principal.scopes);
    }

    #[test]
    fn plans_are_sealed_and_visible_to_a_second_handle() {
        let backend = obop_storage::open("memory:").unwrap();
        let ring = KeyRing::for_tests();
        let a = Shared::new(backend.clone(), ring.clone());
        let b = Shared::new(backend.clone(), ring);
        let (pa, pb) = (Plans::default(), Plans::default());
        pa.put(Some(&a), "p1", &pending()).unwrap();
        let raw = backend.kv_get("plan:p1").unwrap().unwrap();
        assert!(raw.starts_with("e2.") && !raw.contains("sales.order"));
        assert_eq!(pb.get(Some(&b), "p1").unwrap().id, "sales.order.confirm");
        pb.remove(Some(&b), "p1").unwrap();
        assert!(
            pa.get(Some(&a), "p1").is_none(),
            "approved or withdrawn once, everywhere"
        );
        // Another plan id cannot read a copied record: the id is bound in.
        pa.put(Some(&a), "p2", &pending()).unwrap();
        backend
            .kv_put(
                "plan:p3",
                &backend.kv_get("plan:p2").unwrap().unwrap(),
                None,
            )
            .unwrap();
        assert!(pa.get(Some(&a), "p3").is_none());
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
