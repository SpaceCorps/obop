//! The SpaceCorps llmproxy (LiteLLM) admin client (D110, `docs/spec/hosted-ai.md` section 3).
//!
//! One virtual key per hosted instance: the plan decides the budget, the models and the rate
//! limit. The master key is read from the settings, sent only as a bearer header and never
//! logged or put into an error; a key's secret is returned once by `generate` and goes to the
//! instance as an environment variable, never into a record. The metadata of a key holds the
//! instance slug, the plan and an opaque reference to the owner (a keyed hash under a secret of
//! the control plane, so nobody can recompute it from an email address): no email and no name.
//!
//! The alias of a key is the one of its instance and the proxy refuses a second key with an
//! alias, so a retry after a lost reply replaces the earlier key of that alias (its secret was
//! never handed to anything) instead of failing for good.

use crate::plans::{BUDGET_DURATION, Plan};
use obop_connectors::net::{Client, Request};
use serde_json::{Value as J, json};
use std::sync::Mutex;

/// What a key is made with.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyLimits {
    pub models: Vec<String>,
    pub max_budget_usd: f64,
    pub budget_duration: String,
    pub rpm_limit: u32,
    pub max_parallel_requests: u32,
}

impl KeyLimits {
    pub fn for_plan(p: &Plan) -> KeyLimits {
        KeyLimits {
            models: p.models.iter().map(|m| (*m).to_string()).collect(),
            max_budget_usd: f64::from(p.ai_cap_usd),
            budget_duration: BUDGET_DURATION.into(),
            rpm_limit: p.rpm,
            max_parallel_requests: 4,
        }
    }

    fn body(&self) -> serde_json::Map<String, J> {
        let mut m = serde_json::Map::new();
        m.insert("models".into(), json!(self.models));
        m.insert("max_budget".into(), json!(self.max_budget_usd));
        m.insert("budget_duration".into(), json!(self.budget_duration));
        m.insert("rpm_limit".into(), json!(self.rpm_limit));
        m.insert(
            "max_parallel_requests".into(),
            json!(self.max_parallel_requests),
        );
        m
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewKey {
    pub alias: String,
    pub limits: KeyLimits,
    pub instance: String,
    pub plan: String,
    /// An opaque, keyed reference to the owner: never the email, the name or an unsalted hash.
    pub owner_ref: String,
}

/// The reply of `generate`: the secret (handed on once) and the id kept in the record.
pub struct GeneratedKey {
    pub secret: String,
    /// The proxy's hashed token, which every later call names the key by.
    pub id: String,
}

impl std::fmt::Debug for GeneratedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GeneratedKey {{ id: {:?}, secret: .. }}", self.id)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyInfo {
    pub spend_usd: f64,
    pub max_budget_usd: Option<f64>,
    /// When the budget resets (ISO 8601 as the proxy says it), when known.
    pub resets_at: Option<String>,
}

pub trait LlmProxy: Send + Sync {
    fn generate(&self, key: &NewKey) -> Result<GeneratedKey, String>;
    fn update(&self, key_id: &str, limits: &KeyLimits) -> Result<(), String>;
    fn block(&self, key_id: &str) -> Result<(), String>;
    fn unblock(&self, key_id: &str) -> Result<(), String>;
    fn delete(&self, key_id: &str) -> Result<(), String>;
    fn info(&self, key_id: &str) -> Result<KeyInfo, String>;
    /// The address instances call (`OBOP_AI_BASE_URL`).
    fn base_url(&self) -> String;
}

/// Whether a refusal says that a key with this alias exists already (LiteLLM answers 400 and
/// "Key with alias '...' already exists. Unique key aliases across all keys are required.").
fn is_duplicate_alias(e: &str) -> bool {
    let e = e.to_lowercase();
    e.contains("answered 400") && e.contains("alias") && e.contains("already exists")
}

/// Take anything that looks like a proxy key out of a text before it is shown or logged.
pub fn scrub(s: &str) -> String {
    s.split_whitespace()
        .map(|w| if w.contains("sk-") { "sk-…" } else { w })
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect()
}

pub struct LiteLlm {
    client: Client,
    base: String,
    hosts: Vec<String>,
    master_key: String,
}

impl LiteLlm {
    pub fn new(client: Client, base: &str, master_key: &str) -> Result<LiteLlm, String> {
        let base = base.trim().trim_end_matches('/').to_string();
        let u = url::Url::parse(&base).map_err(|_| "OBOP_LLMPROXY_URL is not a URL".to_string())?;
        let host = u.host_str().ok_or("OBOP_LLMPROXY_URL has no host")?;
        if master_key.trim().is_empty() {
            return Err("OBOP_LLMPROXY_MASTER_KEY is empty".into());
        }
        Ok(LiteLlm {
            client,
            hosts: vec![host.to_string()],
            base,
            master_key: master_key.trim().to_string(),
        })
    }

    fn call(&self, method: &str, path: &str, body: Option<J>) -> Result<J, String> {
        let url = format!("{}{path}", self.base);
        let mut headers = vec![
            (
                "authorization".to_string(),
                format!("Bearer {}", self.master_key),
            ),
            ("accept".to_string(), "application/json".to_string()),
        ];
        if body.is_some() {
            headers.push(("content-type".to_string(), "application/json".to_string()));
        }
        let resp = self
            .client
            .send(Request {
                method,
                url: &url,
                headers,
                body: body.map(|b| b.to_string().into_bytes()),
                allowed_hosts: &self.hosts,
            })
            .map_err(|e| {
                format!(
                    "the llmproxy could not be reached: {}",
                    scrub(&e.to_string())
                )
            })?;
        let v: J = serde_json::from_slice(&resp.body).unwrap_or(J::Null);
        if (200..300).contains(&resp.status) {
            return Ok(v);
        }
        let why = v["error"]["message"]
            .as_str()
            .or_else(|| v["detail"].as_str())
            .or_else(|| v["error"].as_str())
            .unwrap_or("the request was refused");
        Err(format!(
            "the llmproxy answered {}: {}",
            resp.status,
            scrub(why)
        ))
    }
}

impl LlmProxy for LiteLlm {
    fn generate(&self, k: &NewKey) -> Result<GeneratedKey, String> {
        let mut b = k.limits.body();
        b.insert("key_alias".into(), json!(k.alias));
        b.insert(
            "metadata".into(),
            json!({"instance": k.instance, "plan": k.plan, "owner_ref": k.owner_ref}),
        );
        let body = J::Object(b);
        let v = match self.call("POST", "/key/generate", Some(body.clone())) {
            // The reply of an earlier attempt was lost: its key is still there under this alias
            // and nothing holds its secret. Replace it, once.
            Err(e) if is_duplicate_alias(&e) => {
                self.call(
                    "POST",
                    "/key/delete",
                    Some(json!({"key_aliases": [k.alias]})),
                )?;
                self.call("POST", "/key/generate", Some(body))?
            }
            other => other?,
        };
        let secret = v["key"].as_str().unwrap_or("");
        // The hashed token names the key in every later call; the secret itself is the fallback.
        let id = v["token_id"]
            .as_str()
            .or_else(|| v["token"].as_str())
            .unwrap_or(secret);
        if secret.is_empty() || id.is_empty() {
            return Err("the llmproxy returned no key".into());
        }
        Ok(GeneratedKey {
            secret: secret.to_string(),
            id: id.to_string(),
        })
    }

    fn update(&self, key_id: &str, limits: &KeyLimits) -> Result<(), String> {
        let mut b = limits.body();
        b.insert("key".into(), json!(key_id));
        self.call("POST", "/key/update", Some(J::Object(b)))
            .map(|_| ())
    }

    fn block(&self, key_id: &str) -> Result<(), String> {
        self.call("POST", "/key/block", Some(json!({"key": key_id})))
            .map(|_| ())
    }

    fn unblock(&self, key_id: &str) -> Result<(), String> {
        self.call("POST", "/key/unblock", Some(json!({"key": key_id})))
            .map(|_| ())
    }

    fn delete(&self, key_id: &str) -> Result<(), String> {
        match self.call("POST", "/key/delete", Some(json!({"keys": [key_id]}))) {
            Ok(_) => Ok(()),
            // Already gone is what a delete wants.
            Err(e) if e.contains("answered 404") => Ok(()),
            Err(e) => Err(e),
        }
    }

    fn info(&self, key_id: &str) -> Result<KeyInfo, String> {
        let q: String = url::form_urlencoded::byte_serialize(key_id.as_bytes()).collect();
        let v = self.call("GET", &format!("/key/info?key={q}"), None)?;
        let i = &v["info"];
        Ok(KeyInfo {
            spend_usd: i["spend"].as_f64().unwrap_or(0.0),
            max_budget_usd: i["max_budget"].as_f64(),
            resets_at: i["budget_reset_at"].as_str().map(String::from),
        })
    }

    fn base_url(&self) -> String {
        self.base.clone()
    }
}

/// One call to the fake proxy, for tests.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    Generate(NewKey),
    Update(String, KeyLimits),
    Block(String),
    Unblock(String),
    Delete(String),
    /// A key replaced by alias: what `LiteLlm` does when the alias is taken (the reply of an
    /// earlier `generate` was lost).
    DeleteAlias(String),
}

/// Records what it was asked and answers from a table of keys. For tests. Like the real proxy
/// it holds one key per alias.
#[derive(Default)]
pub struct FakeProxy {
    pub calls: Mutex<Vec<Call>>,
    /// Fail every call of this kind with this message: `generate`, `update`, `block`,
    /// `unblock` or `delete`.
    pub fail: Mutex<Vec<(String, String)>>,
    /// Fail the next `n` calls of this kind with this message, then work again.
    pub fail_next: Mutex<Vec<(String, u32, String)>>,
    /// The next `n` `generate` calls make their key, but the reply is lost: the caller sees an
    /// error and holds no id.
    pub lose_replies: Mutex<u32>,
    pub spend: Mutex<f64>,
    counter: Mutex<u32>,
    /// The keys that exist: (alias, id).
    keys: Mutex<Vec<(String, String)>>,
}

impl FakeProxy {
    fn check(&self, what: &str) -> Result<(), String> {
        if let Some((_, n, e)) = self
            .fail_next
            .lock()
            .unwrap()
            .iter_mut()
            .find(|(w, n, _)| w == what && *n > 0)
        {
            *n -= 1;
            return Err(e.clone());
        }
        let f = self.fail.lock().unwrap();
        match f.iter().find(|(w, _)| w == what) {
            Some((_, e)) => Err(e.clone()),
            None => Ok(()),
        }
    }

    /// The keys that exist now, as (alias, id).
    pub fn live_keys(&self) -> Vec<(String, String)> {
        self.keys.lock().unwrap().clone()
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    /// The secret the fake issued for key number `n` (1-based).
    pub fn secret_of(n: u32) -> String {
        format!("sk-fake-secret-{n}")
    }
}

impl LlmProxy for FakeProxy {
    fn generate(&self, key: &NewKey) -> Result<GeneratedKey, String> {
        self.check("generate")?;
        self.calls.lock().unwrap().push(Call::Generate(key.clone()));
        let mut keys = self.keys.lock().unwrap();
        if keys.iter().any(|(a, _)| *a == key.alias) {
            // What `LiteLlm` does with a refused duplicate: replace the key of that alias.
            keys.retain(|(a, _)| *a != key.alias);
            self.calls
                .lock()
                .unwrap()
                .push(Call::DeleteAlias(key.alias.clone()));
        }
        let mut c = self.counter.lock().unwrap();
        *c += 1;
        let id = format!("hash-{}", *c);
        keys.push((key.alias.clone(), id.clone()));
        let mut lost = self.lose_replies.lock().unwrap();
        if *lost > 0 {
            *lost -= 1;
            return Err("the llmproxy could not be reached: the reply was lost".into());
        }
        Ok(GeneratedKey {
            secret: Self::secret_of(*c),
            id,
        })
    }
    fn update(&self, id: &str, l: &KeyLimits) -> Result<(), String> {
        self.check("update")?;
        self.calls
            .lock()
            .unwrap()
            .push(Call::Update(id.into(), l.clone()));
        Ok(())
    }
    fn block(&self, id: &str) -> Result<(), String> {
        self.check("block")?;
        self.calls.lock().unwrap().push(Call::Block(id.into()));
        Ok(())
    }
    fn unblock(&self, id: &str) -> Result<(), String> {
        self.check("unblock")?;
        self.calls.lock().unwrap().push(Call::Unblock(id.into()));
        Ok(())
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        self.check("delete")?;
        self.calls.lock().unwrap().push(Call::Delete(id.into()));
        self.keys.lock().unwrap().retain(|(_, k)| k != id);
        Ok(())
    }
    fn info(&self, _: &str) -> Result<KeyInfo, String> {
        Ok(KeyInfo {
            spend_usd: *self.spend.lock().unwrap(),
            max_budget_usd: None,
            resets_at: Some("2027-01-18T00:00:00Z".into()),
        })
    }
    fn base_url(&self) -> String {
        "https://proxy.fake.test".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plans::plan;
    use crate::testhttp::serve;
    use obop_connectors::net::ClientConfig;

    fn client() -> Client {
        Client::new(ClientConfig {
            allow_loopback: true,
            ..ClientConfig::default()
        })
    }

    #[test]
    fn a_key_is_made_with_the_budget_models_and_rate_of_its_plan() {
        let (port, seen) = serve(|req| {
            if req.starts_with("POST /key/generate") {
                (
                    200,
                    r#"{"key":"sk-secret-1","token_id":"hash-1"}"#.to_string(),
                )
            } else {
                (200, r#"{"info":{"spend":1.5,"max_budget":12.0,"budget_reset_at":"2027-01-01T00:00:00Z"}}"#.to_string())
            }
        });
        let p = LiteLlm::new(client(), &format!("http://127.0.0.1:{port}/"), "master-1").unwrap();
        let team = plan("team").unwrap();
        let k = p
            .generate(&NewKey {
                alias: "obop-acme".into(),
                limits: KeyLimits::for_plan(team),
                instance: "acme".into(),
                plan: "team".into(),
                owner_ref: "abc".into(),
            })
            .unwrap();
        assert_eq!(
            (k.secret.as_str(), k.id.as_str()),
            ("sk-secret-1", "hash-1")
        );
        let req = seen.lock().unwrap()[0].clone();
        assert!(
            req.to_lowercase()
                .contains("authorization: bearer master-1")
        );
        let body: J = serde_json::from_str(req.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["key_alias"], "obop-acme");
        assert_eq!(body["max_budget"], 12.0);
        assert_eq!(body["budget_duration"], "30d");
        assert_eq!(body["rpm_limit"], 60);
        assert_eq!(body["max_parallel_requests"], 4);
        assert_eq!(
            body["models"],
            json!(["claude-haiku-5-5", "claude-sonnet-5-5"])
        );
        assert_eq!(body["metadata"]["owner_ref"], "abc");
        assert!(
            body["metadata"].get("owner_hash").is_none(),
            "the old unsalted hash is gone"
        );
        assert!(!req.split("\r\n\r\n").nth(1).unwrap().contains('@'));
        let i = p.info("hash-1").unwrap();
        assert_eq!(i.spend_usd, 1.5);
        assert_eq!(i.resets_at.as_deref(), Some("2027-01-01T00:00:00Z"));
        assert!(seen.lock().unwrap()[1].starts_with("GET /key/info?key=hash-1"));
    }

    #[test]
    fn errors_never_carry_a_secret() {
        let (port, _) = serve(|_| {
            (
                401,
                r#"{"error":{"message":"bad key sk-live-abcdef used"}}"#.to_string(),
            )
        });
        let p = LiteLlm::new(client(), &format!("http://127.0.0.1:{port}"), "master-1").unwrap();
        let e = p.block("hash-1").unwrap_err();
        assert!(
            e.contains("401") && !e.contains("abcdef") && !e.contains("master-1"),
            "{e}"
        );
        assert!(LiteLlm::new(client(), "not a url", "m").is_err());
        assert!(LiteLlm::new(client(), "https://p.example", " ").is_err());
    }

    #[test]
    fn a_taken_alias_is_replaced_once_and_nothing_else_is_retried() {
        // The first reply of an earlier attempt was lost: the proxy still holds that alias.
        let taken = std::sync::atomic::AtomicBool::new(true);
        let (port, seen) = serve(move |req| {
            if req.starts_with("POST /key/generate")
                && taken.load(std::sync::atomic::Ordering::SeqCst)
            {
                (
                    400,
                    r#"{"error":{"message":"Key with alias 'obop-i1' already exists. Unique key aliases across all keys are required."}}"#.to_string(),
                )
            } else if req.starts_with("POST /key/delete") {
                taken.store(false, std::sync::atomic::Ordering::SeqCst);
                (200, r#"{"deleted_keys":["obop-i1"]}"#.to_string())
            } else {
                (
                    200,
                    r#"{"key":"sk-secret-2","token_id":"hash-2"}"#.to_string(),
                )
            }
        });
        let p = LiteLlm::new(client(), &format!("http://127.0.0.1:{port}"), "m").unwrap();
        let new = NewKey {
            alias: "obop-i1".into(),
            limits: KeyLimits::for_plan(plan("solo").unwrap()),
            instance: "acme".into(),
            plan: "solo".into(),
            owner_ref: "ref".into(),
        };
        let k = p.generate(&new).unwrap();
        assert_eq!(k.id, "hash-2");
        let seen = seen.lock().unwrap().clone();
        let paths: Vec<&str> = seen
            .iter()
            .map(|r| r.split(' ').nth(1).unwrap_or(""))
            .collect();
        assert_eq!(paths, ["/key/generate", "/key/delete", "/key/generate"]);
        let del: J = serde_json::from_str(seen[1].split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(del, json!({"key_aliases": ["obop-i1"]}));

        // Any other refusal is not retried and is not a replacement of anything.
        let (port, seen) = serve(|_| (400, r#"{"error":{"message":"budget too high"}}"#.into()));
        let p = LiteLlm::new(client(), &format!("http://127.0.0.1:{port}"), "m").unwrap();
        assert!(p.generate(&new).unwrap_err().contains("budget too high"));
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn deleting_a_missing_key_is_fine() {
        let (port, _) = serve(|_| (404, r#"{"detail":"no such key"}"#.to_string()));
        let p = LiteLlm::new(client(), &format!("http://127.0.0.1:{port}"), "m").unwrap();
        assert!(p.delete("gone").is_ok());
        assert!(
            p.update("gone", &KeyLimits::for_plan(plan("solo").unwrap()))
                .is_err()
        );
    }
}
