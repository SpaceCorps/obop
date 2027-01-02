//! Tests of the module over real dispatcher, store and engines, with the `base`, `crm` and
//! `invoicing` modules as the data that flows. Nothing here talks to the internet: receivers and
//! the fake OAuth provider are threads on loopback.

use super::*;
use obop_commands::{CallError, Principal, Surface, Value, Vault};
use obop_connectors::catalog::providers;
use obop_connectors::net::Outbound;
use obop_connectors::webhook::{self, Scheme};
use obop_connectors::{Config, SecretBox};
use obop_registry::FieldKind as FieldKindForTest;
use serde_json::{Value as J, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;

const SECRET: &str = "0123456789abcdef-signing-secret";

struct Env {
    d: Arc<Dispatcher>,
    s: Store,
    rt: Arc<Runtime>,
}

fn env() -> Env {
    env_on(Store::new())
}

fn env_on(s: Store) -> Env {
    env_with(s, Outbound::Open)
}

/// An instance over the store `s` that may call out, or may not (D117).
fn env_with(s: Store, outbound: Outbound) -> Env {
    let d = Arc::new(Dispatcher::new());
    base::register(&d, &s);
    crm::register(&d, &s);
    invoicing::register(&d, &s);
    let rt = Runtime::with_providers(
        s.backend(),
        d.clone(),
        SecretBox::for_tests(),
        Config {
            allow_loopback: true,
            public_url: Some("http://127.0.0.1:8080".into()),
            outbound,
        },
        providers(),
        None,
    );
    register(&d, &s, &rt);
    Env { d, s, rt }
}

fn admin() -> Principal {
    Principal::user("root", &["platform.admin"])
}
fn sam() -> Principal {
    Principal::user("sam", &["connectors.user", "base.user", "crm.user"])
}
fn ann() -> Principal {
    Principal::user("ann", &["connectors.user", "base.user"])
}
fn sam_agent() -> Principal {
    Principal::agent(
        "sam/agent",
        &["connectors.user", "base.user", "crm.user"],
        &["connectors.user", "base.user", "crm.user"],
    )
}

fn raw(e: &Env, p: &Principal, id: &str, v: J) -> Result<J, CallError> {
    e.d.call(
        Surface::Rest,
        p,
        &mut Vault::new(),
        id,
        &Value::from_json(&v),
    )
    .map(|r| r.value.to_json())
}
fn ok(e: &Env, p: &Principal, id: &str, v: J) -> J {
    raw(e, p, id, v).unwrap_or_else(|x| panic!("{id}: {x:?}"))
}
fn err(e: &Env, p: &Principal, id: &str, v: J) -> String {
    match raw(e, p, id, v) {
        Err(CallError::Handler(m)) => m,
        Err(other) => format!("{other:?}"),
        Ok(v) => panic!("{id} should have failed, got {v}"),
    }
}

/// Everything a response may not contain.
fn assert_clean(v: &J) {
    let text = v.to_string();
    for needle in [SECRET, "e2.", "sk_live"] {
        assert!(!text.contains(needle), "{needle} leaked in {text}");
    }
}

// ---- a receiver on loopback ----------------------------------------------------------------------

struct Receiver {
    port: u16,
    got: Arc<Mutex<Vec<String>>>,
}

impl Receiver {
    fn new(status: u16) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let got = Arc::new(Mutex::new(Vec::new()));
        let seen = got.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { break };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let t = String::from_utf8_lossy(&buf).to_string();
                    if let Some(h) = t.find("\r\n\r\n") {
                        let len = t[..h]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if buf.len() >= h + 4 + len {
                            break;
                        }
                    }
                }
                seen.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buf).to_string());
                let _ = s.write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}"
                    )
                    .as_bytes(),
                );
            }
        });
        Self { port, got }
    }
    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/hook", self.port)
    }
    fn count(&self) -> usize {
        self.got.lock().unwrap().len()
    }
    fn last(&self) -> String {
        self.got
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("a request was received")
    }
    fn body(&self) -> J {
        let l = self.last();
        serde_json::from_str(l.split("\r\n\r\n").nth(1).unwrap()).unwrap()
    }
    fn wait(&self, n: usize) -> bool {
        for _ in 0..100 {
            if self.count() >= n {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        false
    }
}

fn enable(e: &Env, provider: &str, users: bool) {
    ok(
        e,
        &admin(),
        "provider_policy.create",
        json!({"provider": provider, "enabled": true, "users_may_use": users, "dpa_recorded": true,
               "dpa_reference": "DPA signed 2026-10-01, folder Legal/DPAs",
               "legal_basis_text": "We send your contact record to the tool you chose."}),
    );
}

fn make_connection(e: &Env, p: &Principal, r: &Receiver, allow: J) -> String {
    let c = ok(
        e,
        p,
        "connection.create",
        json!({"name": "Billing hook", "provider": "webhook_out",
               "config": json!({"url": r.url()}).to_string(),
               "credentials": json!({"signing_secret": SECRET}).to_string(),
               "field_allowlist": allow.to_string()}),
    );
    c["id"].as_str().unwrap().to_string()
}

fn give_basis(e: &Env, p: &Principal, conn: &str) -> J {
    ok(
        e,
        p,
        "consent.create",
        json!({"connection": conn, "purpose": "Keep the billing tool up to date with customers", "legal_basis": "contract"}),
    )
}

fn ready(e: &Env, p: &Principal, r: &Receiver) -> String {
    let id = make_connection(
        e,
        p,
        r,
        json!({"party": ["name", "email", "notes", "tax_id"]}),
    );
    give_basis(e, p, &id);
    ok(e, p, "connection.connect", json!({"id": id}));
    id
}

fn seed_party(e: &Env) -> String {
    base::seed(&e.s)
}

// ---- tests -----------------------------------------------------------------------------------------

#[test]
fn the_module_passes_the_install_gate() {
    assert!(obop_registry::check_module(&module()).is_empty());
    // Every field has a class and a group; nothing returns a secret.
    for m in module().models {
        for f in m.fields {
            assert!(
                f.class.is_some() && !f.permission_group.is_empty(),
                "{}.{}",
                m.name,
                f.name
            );
        }
    }
}

/// Only the storage planner stamps `created_at`. An earlier connection can also have the key: it
/// is withheld like any key the model does not declare, and it is not reported as denied.
#[test]
fn a_connection_saved_with_a_created_at_by_an_earlier_version_is_read_without_it() {
    let e = env();
    enable(&e, "webhook_out", true);
    let r = Receiver::new(200);
    let id = make_connection(&e, &admin(), &r, json!({}));
    let stored = e.s.backend().get("connection", &id).unwrap().unwrap();
    assert!(stored["created_at"].is_string());
    assert_eq!(stored["created_by"], "root");
    assert_eq!(stored["row_version"], 1);
    assert!(
        module()
            .models
            .iter()
            .find(|m| m.name == "connection")
            .is_some_and(|m| !m.fields.iter().any(|f| f.name == "created_at"))
    );
    // Backfill the legacy value exactly as an older untracked writer did.
    e.s.backend().untrack("connection");
    let mut old = serde_json::Map::new();
    old.insert("created_at".into(), json!("2026-10-01T09:00:00Z"));
    assert!(e.s.backend().update("connection", &id, &old).unwrap());
    e.s.backend().track(
        "connection",
        obop_storage::Track {
            history: true,
            preserve_nulls: true,
            ..Default::default()
        },
    );
    let mut answered = 0;
    for (cmd, input) in [
        ("connection.get", json!({"id": id})),
        ("connection.list", json!({})),
        ("connection.search", json!({})),
    ] {
        for who in [admin(), sam_agent()] {
            let Ok(resp) = e.d.call(
                Surface::Rest,
                &who,
                &mut Vault::new(),
                cmd,
                &Value::from_json(&input),
            ) else {
                continue;
            };
            answered += 1;
            let shown = resp.value.to_json().to_string();
            assert!(!shown.contains("2026-10-01T09:00"), "{cmd}: {shown}");
            assert!(
                !resp.denied.iter().any(|d| d.ends_with("created_at")),
                "{cmd}: {:?}",
                resp.denied
            );
        }
    }
    assert!(
        answered >= 3,
        "the administrator reads it three ways: {answered}"
    );
    // An update of the connection goes through and leaves the rest as it was.
    let upd = ok(
        &e,
        &admin(),
        "connection.update",
        json!({"id": id, "name": "Renamed"}),
    );
    assert_eq!(upd["name"], "Renamed");
}

#[test]
fn an_outbound_flow_end_to_end_sends_pseudonyms_and_never_the_denied_class() {
    let e = env();
    seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "webhook_out", false);
    let id = make_connection(
        &e,
        &admin(),
        &r,
        json!({"party": ["name", "email", "notes", "tax_id"]}),
    );

    // No legal basis yet: it cannot connect, and nothing can be sent.
    assert!(err(&e, &admin(), "connection.connect", json!({"id": id})).contains("legal basis"));
    give_basis(&e, &admin(), &id);
    ok(&e, &admin(), "connection.connect", json!({"id": id}));

    let out = ok(&e, &admin(), "connection.sync", json!({"id": id}));
    assert_eq!(r.count(), 1);
    assert_clean(&out);
    let body = r.body();
    let rec = &body["records"][0];
    for k in ["name", "email", "notes", "ref"] {
        assert!(rec[k].as_str().unwrap().starts_with("psn_"), "{k}: {rec}");
    }
    assert!(
        rec.get("tax_id").is_none(),
        "financial data never leaves by default"
    );
    let wire = r.last();
    for plain in ["Ada", "ada@example", "DE000000000", "Prefers invoices"] {
        assert!(!wire.contains(plain), "{plain} reached the wire");
    }
    // Signed with the shared secret, verifiable by the receiver.
    let headers: Vec<(String, String)> = wire
        .lines()
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_once(": "))
        .map(|(k, v)| (k.to_ascii_lowercase(), v.to_string()))
        .collect();
    let get = |k: &str| headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let b = wire.split("\r\n\r\n").nth(1).unwrap().as_bytes();
    assert!(
        webhook::verify(
            Scheme::Standard,
            SECRET,
            &get,
            b,
            obop_connectors::util::now()
        )
        .is_ok()
    );

    // The audit trail: a flow log row without the payload, and a successful run.
    let logs = ok(&e, &admin(), "data_flow_log.list", json!({}));
    let log = logs
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["outcome"] == "released")
        .unwrap();
    assert_eq!(log["fields_denied"], "tax_id");
    assert_eq!(log["record_count"], 1);
    assert_eq!(log["payload_hash"].as_str().unwrap().len(), 64);
    assert!(!log.to_string().contains("psn_") && !log.to_string().contains("Ada"));
    let runs = ok(&e, &admin(), "sync_run.list", json!({}));
    assert!(
        runs.as_array()
            .unwrap()
            .iter()
            .any(|x| x["status"] == "succeeded" && x["records"] == 1)
    );
}

#[test]
fn credentials_are_encrypted_at_rest_and_never_returned() {
    let e = env();
    let r = Receiver::new(200);
    enable(&e, "webhook_out", true);
    let id = ready(&e, &admin(), &r);
    // At rest: sealed, not the secret.
    let stored = e.s.backend().get("connection", &id).unwrap().unwrap();
    let c = stored["credentials"].as_str().unwrap();
    assert!(c.starts_with("e2.") && !c.contains(SECRET));
    // Over every surface, for every kind of caller.
    for p in [admin(), sam_agent()] {
        for (cmd, input) in [
            ("connection.get", json!({"id": id})),
            ("connection.list", json!({})),
            ("connection.search", json!({})),
            ("processing_register.list", json!({})),
            ("consent.list", json!({})),
            ("sync_run.list", json!({})),
            ("data_flow_log.list", json!({})),
        ] {
            if let Ok(v) = raw(&e, &p, cmd, input) {
                assert_clean(&v);
            }
        }
    }
    let got = ok(&e, &admin(), "connection.get", json!({"id": id}));
    assert_eq!(got["credentials_hint"], "signing_secret: set, ends cret");
    assert!(got.get("credentials").is_none() && got.get("oauth_tokens").is_none());
    // Errors do not echo it either.
    let bad = err(
        &e,
        &admin(),
        "connection.update",
        json!({"id": id, "credentials": json!({"nonsense": SECRET}).to_string()}),
    );
    assert!(!bad.contains(SECRET), "{bad}");
    let short = err(
        &e,
        &admin(),
        "connection.update",
        json!({"id": id, "credentials": json!({"signing_secret": "short"}).to_string()}),
    );
    assert!(short.contains("16 characters") && !short.contains("short\""));
    // A partial update keeps the other keys: an empty box means unchanged.
    ok(
        &e,
        &admin(),
        "connection.update",
        json!({"id": id, "credentials": json!({"signing_secret": ""}).to_string()}),
    );
    assert!(
        e.rt.credentials(&obop_connectors::model::Connection::load(&*e.s.backend(), &id).unwrap())
            .unwrap()
            .contains_key("signing_secret")
    );
}

#[test]
fn state_moves_only_through_the_governed_actions() {
    let e = env();
    let r = Receiver::new(200);
    enable(&e, "webhook_out", true);
    let id = make_connection(&e, &admin(), &r, json!({"party": ["name"]}));
    // Created as a draft whatever the caller asks.
    assert!(
        err(
            &e,
            &admin(),
            "connection.create",
            json!({"name": "x", "provider": "webhook_out", "state": "connected"})
        )
        .contains("starts as")
    );
    // The generic update cannot jump to connected without the basis either.
    assert!(
        err(
            &e,
            &admin(),
            "connection.update",
            json!({"id": id, "state": "connected"})
        )
        .contains("legal basis")
    );
    give_basis(&e, &admin(), &id);
    ok(
        &e,
        &admin(),
        "connection.update",
        json!({"id": id, "state": "connected"}),
    );
    assert_eq!(
        e.s.field("connection", &id, "state"),
        Some(Value::text("connected"))
    );
    ok(&e, &admin(), "connection.pause", json!({"id": id}));
    assert!(err(&e, &admin(), "connection.sync", json!({"id": id})).contains("paused"));
    ok(&e, &admin(), "connection.resume", json!({"id": id}));
    // A draft cannot be paused; a revoked connection is final.
    ok(&e, &admin(), "connection.revoke", json!({"id": id}));
    assert!(err(&e, &admin(), "connection.resume", json!({"id": id})).contains("must be paused"));
    assert!(
        err(
            &e,
            &admin(),
            "connection.update",
            json!({"id": id, "name": "again"})
        )
        .contains("revoked")
    );
    // Revocation purged what it held.
    let stored = e.s.backend().get("connection", &id).unwrap().unwrap();
    assert_eq!(stored["credentials"], "");
    assert_eq!(stored["credentials_hint"], "revoked");
}

#[test]
fn people_see_only_their_own_connections() {
    let e = env();
    let r = Receiver::new(200);
    enable(&e, "webhook_out", true);
    let mine = make_connection(&e, &sam(), &r, json!({"party": ["name"]}));
    let theirs = make_connection(&e, &ann(), &r, json!({"party": ["name"]}));
    for (p, own, other) in [(sam(), &mine, &theirs), (ann(), &theirs, &mine)] {
        let list = ok(&e, &p, "connection.list", json!({}));
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0]["id"], own.as_str());
        let search = ok(&e, &p, "connection.search", json!({}));
        assert_eq!(search["total"], 1);
        // A filter cannot reach past the scope.
        let wide = ok(
            &e,
            &p,
            "connection.list",
            json!({"filter": [{"field": "owner_scope", "op": "eq", "value": "user"}]}),
        );
        assert_eq!(wide.as_array().unwrap().len(), 1);
        for cmd in [
            "connection.get",
            "connection.update",
            "connection.delete",
            "connection.connect",
            "connection.test",
            "connection.sync",
            "connection.revoke",
        ] {
            let m = err(&e, &p, cmd, json!({"id": other, "name": "x"}));
            assert_eq!(
                m,
                obop_commands::errors::no_record("connection", other),
                "{cmd} must look like a missing record"
            );
        }
        // Their consent, runs and logs are theirs too.
        assert_eq!(
            ok(&e, &p, "consent.list", json!({}))
                .as_array()
                .unwrap()
                .len(),
            0
        );
    }
    // An administrator sees both, never a credential.
    let all = ok(&e, &admin(), "connection.list", json!({}));
    assert_eq!(all.as_array().unwrap().len(), 2);
    assert_clean(&all);
    // A user's connection belongs to the user scope whatever they ask for.
    let forced = ok(
        &e,
        &sam(),
        "connection.create",
        json!({"name": "x", "provider": "webhook_out", "owner_scope": "instance", "owner_user": "ann"}),
    );
    assert_eq!(
        (
            forced["owner_scope"].as_str(),
            forced["owner_user"].as_str()
        ),
        (Some("user"), Some("sam"))
    );
    // Someone else's consent record cannot be created against my connection either.
    let m = err(
        &e,
        &ann(),
        "consent.create",
        json!({"connection": mine, "purpose": "I am not the owner of this", "legal_basis": "consent"}),
    );
    assert!(m.starts_with("record_not_found: no connection"), "{m}");
}

#[test]
fn providers_reach_people_only_when_an_administrator_enabled_them_for_users() {
    let e = env();
    let names = |p: &Principal| -> Vec<String> {
        ok(&e, p, "connector_provider.list", json!({}))
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert!(names(&sam()).is_empty());
    assert!(
        names(&admin()).len() >= 12,
        "the admin sees the whole catalogue"
    );
    // Enabled for the instance only: still not for people.
    enable(&e, "webhook_out", false);
    assert!(names(&sam()).is_empty());
    assert!(
        err(
            &e,
            &sam(),
            "connection.create",
            json!({"name": "x", "provider": "webhook_out"})
        )
        .contains("not enabled for you")
    );
    let pid = ok(&e, &admin(), "provider_policy.list", json!({}))[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    ok(
        &e,
        &admin(),
        "provider_policy.update",
        json!({"id": pid, "users_may_use": true}),
    );
    assert_eq!(names(&sam()), ["webhook_out"]);
    let row = ok(
        &e,
        &sam(),
        "connector_provider.get",
        json!({"id": "webhook_out"}),
    );
    assert_eq!(row["maturity"], "working");
    assert_eq!(
        row["legal_basis_text"],
        "We send your contact record to the tool you chose."
    );
    // The policy itself, with its agreement reference, is for administrators.
    assert!(matches!(
        raw(&e, &sam(), "provider_policy.list", json!({})),
        Err(CallError::Forbidden(_))
    ));
    // A definition-only provider cannot be connected at all.
    enable(&e, "google_oauth", true);
    assert!(
        err(
            &e,
            &admin(),
            "connection.create",
            json!({"name": "g", "provider": "google_oauth"})
        )
        .contains("definition only")
    );
}

#[test]
fn an_agent_may_only_propose_connecting_pausing_revoking_and_raising_the_policy() {
    let e = env();
    let r = Receiver::new(200);
    enable(&e, "webhook_out", true);
    let agent = sam_agent();
    let id = make_connection(&e, &agent, &r, json!({"party": ["name"]}));
    assert_eq!(
        e.s.field("connection", &id, "owner_user"),
        Some(Value::text("sam")),
        "an agent's connection is its owner's"
    );
    give_basis(&e, &agent, &id);
    let plan = |res: Result<J, CallError>| match res {
        Err(CallError::ApprovalRequired { plan_id }) => plan_id,
        other => panic!("expected a proposal, got {other:?}"),
    };
    let p = plan(raw(&e, &agent, "connection.connect", json!({"id": id})));
    assert_eq!(
        e.s.field("connection", &id, "state"),
        Some(Value::text("draft")),
        "nothing happened yet"
    );
    e.d.approve(&sam(), &mut Vault::new(), &p).unwrap();
    assert_eq!(
        e.s.field("connection", &id, "state"),
        Some(Value::text("connected"))
    );
    plan(raw(&e, &agent, "connection.pause", json!({"id": id})));
    plan(raw(&e, &agent, "connection.revoke", json!({"id": id})));
    plan(raw(&e, &agent, "connection.sync", json!({"id": id})));
    // The same through the generic update: a state change is the action, so it is a proposal too.
    plan(raw(
        &e,
        &agent,
        "connection.update",
        json!({"id": id, "state": "paused"}),
    ));
    // Raising the policy beyond the defaults is a proposal; tightening it is not.
    plan(raw(
        &e,
        &agent,
        "connection.update",
        json!({"id": id, "policy": json!({"classes": {"internal": "allow"}}).to_string()}),
    ));
    ok(
        &e,
        &agent,
        "connection.update",
        json!({"id": id, "policy": json!({"classes": {"internal": "redact"}}).to_string()}),
    );
    // Its own credentials never come back to it.
    assert_clean(&ok(&e, &agent, "connection.get", json!({"id": id})));
    // And it cannot withdraw consent on its own.
    let k = ok(&e, &agent, "consent.list", json!({}))[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    plan(raw(&e, &agent, "consent.withdraw", json!({"id": k})));
}

#[test]
fn withdrawing_consent_revokes_the_connection_and_purges_credentials() {
    let e = env();
    seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "webhook_out", true);
    let id = ready(&e, &sam(), &r);
    ok(&e, &sam(), "connection.sync", json!({"id": id}));
    assert_eq!(r.count(), 1);
    let k = ok(&e, &sam(), "consent.list", json!({}))[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // Consent records are evidence: no edit, no delete.
    assert!(
        err(
            &e,
            &sam(),
            "consent.update",
            json!({"id": k, "purpose": "something else entirely"})
        )
        .contains("not edited")
    );
    assert!(err(&e, &sam(), "consent.delete", json!({"id": k})).contains("evidence"));
    // One click: withdraw.
    ok(&e, &sam(), "consent.withdraw", json!({"id": k}));
    let rec = e.s.backend().get("consent", &k).unwrap().unwrap();
    assert_eq!(
        (rec["state"].as_str(), rec["withdrawn_by"].as_str()),
        (Some("withdrawn"), Some("sam"))
    );
    assert!(!rec["withdrawn_at"].as_str().unwrap().is_empty());
    let conn = e.s.backend().get("connection", &id).unwrap().unwrap();
    assert_eq!(conn["state"], "revoked");
    assert_eq!(conn["credentials"], "");
    assert!(
        e.s.backend()
            .list("connector_pseudonym")
            .unwrap()
            .is_empty(),
        "pseudonym maps are dropped"
    );
    assert!(err(&e, &sam(), "connection.sync", json!({"id": id})).contains("revoked"));
    assert_eq!(r.count(), 1, "nothing was sent after the withdrawal");
    // Withdrawing twice is refused.
    assert!(err(&e, &sam(), "consent.withdraw", json!({"id": k})).contains("must be active"));
}

#[test]
fn high_risk_classes_need_a_raised_policy_an_acknowledgement_and_a_consent_that_covers_them() {
    let e = env();
    seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "webhook_out", true);
    let id = make_connection(&e, &admin(), &r, json!({"party": ["name", "tax_id"]}));
    give_basis(&e, &admin(), &id);
    ok(&e, &admin(), "connection.connect", json!({"id": id}));
    let policy = |ack: &str| {
        json!({"classes": {"financial": "pseudonymise"}, "acks": [{"class": "financial", "text": ack, "by": "somebody else", "at": "1999-01-01T00:00:00Z"}]}).to_string()
    };
    // A short text is not an assessment.
    assert!(
        err(
            &e,
            &admin(),
            "connection.update",
            json!({"id": id, "policy": policy("ok")})
        )
        .contains("at least 30 characters")
    );
    ok(
        &e,
        &admin(),
        "connection.update",
        json!({"id": id, "policy": policy("DPIA 2026-10: tax ids go to the billing tool, retention 7 years")}),
    );
    // Who and when come from the server, not from the client.
    let stored = e.s.backend().get("connection", &id).unwrap().unwrap();
    let pol: J = serde_json::from_str(stored["policy"].as_str().unwrap()).unwrap();
    assert_eq!(pol["acks"][0]["by"], "root");
    assert!(pol["acks"][0]["at"].as_str().unwrap().starts_with("20"));
    // The consent recorded before does not cover financial data: the flow is refused until it is recorded again.
    let refused = err(&e, &admin(), "connection.sync", json!({"id": id}));
    assert!(refused.contains("financial"), "{refused}");
    assert_eq!(r.count(), 0);
    give_basis(&e, &admin(), &id);
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    let rec = &r.body()["records"][0];
    assert!(rec["tax_id"].as_str().unwrap().starts_with("psn_"));
    assert!(!r.last().contains("DE000000000"));
    // The register shows the release.
    let reg = ok(&e, &admin(), "processing_register.get", json!({"id": id}));
    assert!(
        reg["personal_data_categories"]
            .as_str()
            .unwrap()
            .contains("tax_id (financial, pseudonymise)")
    );
    assert!(
        reg["safeguards"]
            .as_str()
            .unwrap()
            .contains("acknowledgement")
    );
}

#[test]
fn the_privacy_preview_shows_the_real_payload_and_each_treatment() {
    let e = env();
    let party = seed_party(&e);
    enable(&e, "webhook_out", true);
    let out = ok(
        &e,
        &sam(),
        "privacy_preview.render",
        json!({"provider": "webhook_out", "target_model": "party", "record_id": party,
               "field_allowlist": json!({"party": ["name", "email", "tax_id", "notes"]}).to_string()}),
    );
    let payload: J = serde_json::from_str(out["payload"].as_str().unwrap()).unwrap();
    assert!(payload["name"].as_str().unwrap().starts_with("psn_"));
    assert!(payload.get("tax_id").is_none());
    let t: J = serde_json::from_str(out["treatments"].as_str().unwrap()).unwrap();
    let field = |n: &str| {
        t["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["field"] == n)
            .unwrap()
            .clone()
    };
    assert_eq!(
        (
            field("name")["treatment"].as_str(),
            field("name")["class"].as_str()
        ),
        (Some("pseudonymise"), Some("public_directory"))
    );
    assert_eq!(field("tax_id")["treatment"], "deny");
    assert_eq!(field("tax_id")["denied"], true);
    assert_eq!(t["sends_personal_data"], true);
    // Nothing was stored by looking.
    assert!(
        e.s.backend().list("data_flow_log").unwrap().is_empty()
            && e.s
                .backend()
                .list("connector_pseudonym")
                .unwrap()
                .is_empty()
    );
    // Someone who may not read the model gets no sample from it.
    let nobody = Principal::user("zed", &["connectors.user"]);
    assert!(err(&e, &nobody, "privacy_preview.render", json!({"provider": "webhook_out", "target_model": "party", "field_allowlist": json!({"party": ["name"]}).to_string()})).contains("may not read"));
}

/// The preview reads the record as a person does, so that it shows what would be sent, and takes
/// its policy from the caller or from a connection. Neither may make it show an agent a value that
/// the agent is not shown anywhere else (D40).
#[test]
fn the_privacy_preview_shows_an_agent_no_more_than_the_record_does() {
    let e = env();
    let party = seed_party(&e);
    enable(&e, "webhook_out", true);
    // What the agent is shown of the record: a token for the name and no tax identifier at all.
    let shown = ok(&e, &sam_agent(), "party.get", json!({"id": party}));
    assert_ne!(shown["name"], json!("Ada Example"));
    assert!(shown.get("tax_id").is_none(), "{shown}");
    let secrets = [
        "Ada Example",
        "ada@example.test",
        "DE000000000",
        "Prefers invoices",
    ];
    let fields = json!({"party": ["name", "email", "tax_id", "notes"]}).to_string();
    let allow = json!({
        "fields": {"party.name": "allow", "party.email": "allow", "party.tax_id": "allow",
                   "party.notes": "allow"},
    });
    // A policy of the caller's own that sends everything as it is, with the acknowledgement the
    // sensitive class needs; for the record that is named and for the first one.
    let mut with_ack = allow.clone();
    with_ack["acks"] = json!([{"class": "financial", "text": "assessed for this test, thirty characters or more"}]);
    let named = json!({"provider": "webhook_out", "target_model": "party", "record_id": party,
                       "field_allowlist": fields, "policy": with_ack.to_string()});
    let mut first = named.clone();
    first.as_object_mut().unwrap().remove("record_id");
    // The policy that a person saved on a connection of theirs, previewed by that person's agent.
    let conn = ok(
        &e,
        &sam(),
        "connection.create",
        json!({"name": "Hook", "provider": "webhook_out",
               "config": json!({"url": "https://hooks.example.com/in"}).to_string(),
               "field_allowlist": fields, "policy": allow.to_string()}),
    );
    let saved = json!({"connection": conn["id"], "target_model": "party", "record_id": party});
    for input in [named, first, saved] {
        let person = ok(&e, &sam(), "privacy_preview.render", input.clone()).to_string();
        assert!(person.contains("Ada Example"), "{person}");
        let agent = ok(&e, &sam_agent(), "privacy_preview.render", input).to_string();
        for s in secrets {
            assert!(!agent.contains(s), "{s}: {agent}");
        }
    }
}

#[test]
fn connectors_cannot_touch_their_own_records_or_the_platforms_and_secrets_cannot_be_allowlisted() {
    let e = env();
    let r = Receiver::new(200);
    enable(&e, "webhook_out", true);
    for model in [
        "connection",
        "consent",
        "provider_policy",
        "egress_policy",
        "module",
        "setting",
        "connector_vault",
    ] {
        let m = err(
            &e,
            &admin(),
            "connection.create",
            json!({"name": "x", "provider": "webhook_out", "field_allowlist": json!({model: ["name"]}).to_string()}),
        );
        assert!(
            m.contains("cannot be on an allowlist") || m.contains("unknown model"),
            "{model}: {m}"
        );
    }
    assert!(err(&e, &admin(), "connection.create", json!({"name": "x", "provider": "webhook_out", "field_allowlist": json!({"party": ["nope"]}).to_string()})).contains("does not exist"));
    let m = err(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "x", "provider": "webhook_in", "config": json!({"target_model": "connection"}).to_string()}),
    );
    assert!(m.contains("not a model connectors may write"), "{m}");
    // A secret is never allowlistable: use the platform's own secret fields.
    let m = err(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "x", "provider": "webhook_out", "field_allowlist": json!({"provider_policy": ["oauth_client_secret"]}).to_string()}),
    );
    assert!(m.contains("cannot be on an allowlist"));
    // Unknown settings and secrets in the readable config are refused.
    assert!(err(&e, &admin(), "connection.create", json!({"name": "x", "provider": "webhook_out", "config": json!({"signing_secret": "abc"}).to_string()})).contains("credentials"));
    assert!(err(&e, &admin(), "connection.create", json!({"name": "x", "provider": "webhook_out", "config": json!({"urll": "x"}).to_string()})).contains("not a setting"));
    // Addresses are checked when saved: https only, allowed host.
    for url in [
        "http://example.com/hook",
        "https://user:pw@example.com/",
        "ftp://example.com/",
        "http://169.254.169.254/latest/meta-data",
    ] {
        assert!(err(&e, &admin(), "connection.create", json!({"name": "x", "provider": "webhook_out", "config": json!({"url": url}).to_string()})).contains("url refused"), "{url}");
    }
    // Slack's webhook is a secret and must be on Slack's host.
    enable(&e, "slack_webhook", true);
    let m = err(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "s", "provider": "slack_webhook", "credentials": json!({"url": "https://evil.example.com/sk_live_x"}).to_string()}),
    );
    assert!(
        m.contains("not on the allow-list") && !m.contains("sk_live"),
        "{m}"
    );
    let m = err(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "s", "provider": "slack_webhook", "config": json!({"url": "https://hooks.slack.com/services/T/B/X"}).to_string()}),
    );
    assert!(m.contains("credentials"), "{m}");
    let ok_slack = ok(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "s", "provider": "slack_webhook", "credentials": json!({"url": "https://hooks.slack.com/services/T000/B000/sk_live_abc"}).to_string()}),
    );
    assert_clean(&ok_slack);
    let _ = r;
}

#[test]
fn an_inbound_webhook_met_by_a_busy_store_is_not_swallowed_and_its_retry_is_applied() {
    use obop_storage::testing::{Flaky, Mode};
    // D74: the delivery arrives while the store refuses. The sender is told to retry (Busy, which
    // the route answers 503 with Retry-After), the event id is not used up, and the same event
    // delivered again is applied once.
    let e = env();
    enable(&e, "webhook_in", true);
    let c = ok(
        &e,
        &sam(),
        "connection.create",
        json!({
        "name": "Leads from the form", "provider": "webhook_in",
        "config": json!({"target_model": "lead", "mapping": json!({"data.title": "title"}).to_string(), "external_id_key": "data.id"}).to_string(),
        "credentials": json!({"signing_secret": SECRET}).to_string(),
        "field_allowlist": json!({"lead": ["title"]}).to_string()}),
    );
    let id = c["id"].as_str().unwrap().to_string();
    ok(
        &e,
        &sam(),
        "consent.create",
        json!({"connection": id, "purpose": "Create leads from the website form", "legal_basis": "legitimate_interest", "note": "Balancing test: the visitor asked us to get in touch."}),
    );
    ok(&e, &sam(), "connection.connect", json!({"id": id}));
    let flaky = Flaky::new(e.s.backend());
    let worker = Runtime::with_providers(
        obop_storage::guarded(flaky.clone()),
        e.d.clone(),
        SecretBox::for_tests(),
        Config {
            allow_loopback: true,
            public_url: Some("http://127.0.0.1:8080".into()),
            ..Config::default()
        },
        providers(),
        None,
    );
    let send = |body: &J, evt: &str| {
        let b = body.to_string();
        let ts = obop_connectors::util::now();
        let sig = webhook::sign_standard(SECRET, evt, ts, b.as_bytes());
        let evt = evt.to_string();
        let hdr = move |k: &str| match k {
            "webhook-id" => Some(evt.clone()),
            "webhook-timestamp" => Some(ts.to_string()),
            "webhook-signature" => Some(sig.clone()),
            _ => None,
        };
        worker.receive_webhook(&id, &hdr, b.as_bytes())
    };
    let payload = json!({"data": {"id": 11, "title": "Quote for 12 seats"}});

    flaky.refuse_model(obop_connectors::model::EGRESS_POLICY, Mode::Reads);
    let r = send(&payload, "evt_busy");
    flaky.allow_models();
    assert_eq!(
        r.unwrap_err(),
        obop_connectors::runtime::HookError::Busy,
        "retry, not 401 and not 200"
    );
    assert!(e.s.backend().list("lead").unwrap().is_empty());

    flaky.refuse_model("connector_seen", Mode::All);
    let r = send(&payload, "evt_busy");
    flaky.allow_models();
    assert_eq!(r.unwrap_err(), obop_connectors::runtime::HookError::Busy);

    // The same event again, store healthy: applied (the id was never used up), once.
    let o = send(&payload, "evt_busy").unwrap();
    assert_eq!((o.created, o.updated), (1, 0));
    assert_eq!(e.s.backend().list("lead").unwrap().len(), 1);
    assert_eq!(
        send(&payload, "evt_busy").unwrap_err(),
        obop_connectors::runtime::HookError::Unauthorised,
        "and now it is a replay"
    );
}

#[test]
fn a_signed_webhook_creates_records_through_the_governed_commands() {
    let e = env();
    enable(&e, "webhook_in", true);
    let c = ok(
        &e,
        &sam(),
        "connection.create",
        json!({
        "name": "Leads from the form", "provider": "webhook_in",
        "config": json!({"target_model": "lead", "mapping": json!({"data.title": "title", "data.contact": "contact_name"}).to_string(), "external_id_key": "data.id"}).to_string(),
        "credentials": json!({"signing_secret": SECRET}).to_string(),
        "field_allowlist": json!({"lead": ["title", "contact_name"]}).to_string()}),
    );
    let id = c["id"].as_str().unwrap().to_string();
    ok(
        &e,
        &sam(),
        "consent.create",
        json!({"connection": id, "purpose": "Create leads from the website form", "legal_basis": "legitimate_interest", "note": "Balancing test: the visitor asked us to get in touch."}),
    );
    // The user's own basis follows the administrator's setting when there is one; here none.
    ok(&e, &sam(), "connection.connect", json!({"id": id}));

    let send = |body: &J, secret: &str, id_hdr: &str, ts: u64| {
        let b = body.to_string();
        let sig = webhook::sign_standard(secret, id_hdr, ts, b.as_bytes());
        let hdr = move |k: &str| match k {
            "webhook-id" => Some(id_hdr.to_string()),
            "webhook-timestamp" => Some(ts.to_string()),
            "webhook-signature" => Some(sig.clone()),
            _ => None,
        };
        e.rt.receive_webhook(&id, &hdr, b.as_bytes())
    };
    let now = obop_connectors::util::now();
    let payload =
        json!({"data": {"id": 7, "title": "Quote for 40 seats", "contact": "Grace Hopper"}});
    let o = send(&payload, SECRET, "evt_1", now).unwrap();
    assert_eq!((o.created, o.updated), (1, 0));
    let leads = e.s.backend().list("lead").unwrap();
    assert_eq!(leads.len(), 1);
    assert_eq!(leads[0].1["title"], "Quote for 40 seats");
    assert_eq!(
        leads[0].1["stage"], "new",
        "the governed state starts at its first option"
    );
    // Where it came from is remembered.
    let origin =
        e.s.backend()
            .get("connector_origin", &format!("lead:{}", leads[0].0))
            .unwrap()
            .unwrap();
    assert_eq!(origin["connection"], id.as_str());

    // The same event id again is a replay; a bad signature and a stale timestamp are refused alike.
    assert_eq!(
        send(&payload, SECRET, "evt_1", now).unwrap_err(),
        obop_connectors::runtime::HookError::Unauthorised
    );
    assert_eq!(
        send(&payload, "wrong-secret-wrong-secret", "evt_2", now).unwrap_err(),
        obop_connectors::runtime::HookError::Unauthorised
    );
    assert_eq!(
        send(&payload, SECRET, "evt_3", now - 4000).unwrap_err(),
        obop_connectors::runtime::HookError::Unauthorised
    );
    assert_eq!(e.s.backend().list("lead").unwrap().len(), 1);
    // The next delivery of the same external id updates, not duplicates.
    let again =
        json!({"data": {"id": 7, "title": "Quote for 45 seats", "contact": "Grace Hopper"}});
    let o = send(&again, SECRET, "evt_4", now).unwrap();
    assert_eq!((o.created, o.updated), (0, 1));
    assert_eq!(
        e.s.backend().list("lead").unwrap()[0].1["title"],
        "Quote for 45 seats"
    );

    // A payload mapped to a field that is not on the allowlist is rejected, not trimmed.
    ok(&e, &sam(), "connection.pause", json!({"id": id}));
    ok(
        &e,
        &sam(),
        "connection.update",
        json!({"id": id, "config": json!({"target_model": "lead", "mapping": json!({"data.title": "title", "data.mail": "contact_email"}).to_string()}).to_string()}),
    );
    ok(&e, &sam(), "connection.resume", json!({"id": id}));
    let m = send(
        &json!({"data": {"title": "x", "mail": "a@b.test"}}),
        SECRET,
        "evt_5",
        now,
    )
    .unwrap_err();
    assert!(
        matches!(m, obop_connectors::runtime::HookError::Rejected(ref s) if s.contains("allowlist")),
        "{m:?}"
    );
    // The run and the log are recorded for the owner; nothing carries the payload.
    let runs = ok(&e, &sam(), "sync_run.list", json!({}));
    assert!(
        runs.as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "webhook" && r["status"] == "succeeded")
    );
    let logs = ok(&e, &sam(), "data_flow_log.list", json!({}));
    assert!(
        logs.as_array()
            .unwrap()
            .iter()
            .any(|l| l["direction"] == "inbound" && l["outcome"] == "received")
    );
    assert!(!logs.to_string().contains("Grace"));
    // Not connected, not accepting.
    ok(&e, &sam(), "connection.pause", json!({"id": id}));
    assert!(matches!(
        send(&payload, SECRET, "evt_6", now).unwrap_err(),
        obop_connectors::runtime::HookError::Refused(_)
    ));
}

#[test]
fn an_inbound_item_over_a_limit_is_rejected_by_itself_and_the_rest_are_kept() {
    // D90 (review of PR 33, F9): a record a sender pushes is written through `lead.create`, so the
    // limits of the field (here the default of a text field) apply to it like to any write. The
    // item that breaks one is rejected; the others in the same delivery are stored.
    let e = env();
    enable(&e, "webhook_in", true);
    let c = ok(
        &e,
        &sam(),
        "connection.create",
        json!({
        "name": "Leads in bulk", "provider": "webhook_in",
        "config": json!({"target_model": "lead", "mapping": json!({"title": "title"}).to_string(), "records_path": "items", "external_id_key": "id"}).to_string(),
        "credentials": json!({"signing_secret": SECRET}).to_string(),
        "field_allowlist": json!({"lead": ["title"]}).to_string()}),
    );
    let id = c["id"].as_str().unwrap().to_string();
    ok(
        &e,
        &sam(),
        "consent.create",
        json!({"connection": id, "purpose": "Create leads from the website form", "legal_basis": "legitimate_interest", "note": "Balancing test: the visitor asked us to get in touch."}),
    );
    ok(&e, &sam(), "connection.connect", json!({"id": id}));
    let send = |body: &J, evt: &str| {
        let b = body.to_string();
        let ts = obop_connectors::util::now();
        let sig = webhook::sign_standard(SECRET, evt, ts, b.as_bytes());
        let evt = evt.to_string();
        let hdr = move |k: &str| match k {
            "webhook-id" => Some(evt.clone()),
            "webhook-timestamp" => Some(ts.to_string()),
            "webhook-signature" => Some(sig.clone()),
            _ => None,
        };
        e.rt.receive_webhook(&id, &hdr, b.as_bytes())
    };
    let max = obop_registry::DEFAULT_TEXT_MAX as usize;
    let at_the_limit = "ä".repeat(max);
    let over = "ä".repeat(max + 1);

    // One delivery: fits, over by one, fits at the limit exactly.
    let o = send(
        &json!({"items": [
            {"id": 1, "title": "fits"},
            {"id": 2, "title": over},
            {"id": 3, "title": at_the_limit},
        ]}),
        "evt_1",
    )
    .expect("a delivery with at least one accepted item is answered, with counts");
    assert_eq!((o.created, o.updated), (2, 0));
    assert_eq!(o.rejected.len(), 1, "{:?}", o.rejected);
    assert_eq!(o.rejected[0].0, 1, "the second item is the one rejected");
    assert!(
        o.rejected[0]
            .1
            .contains(&format!("lead.title must be at most {max} characters")),
        "{}",
        o.rejected[0].1
    );
    assert_eq!(e.s.backend().list("lead").unwrap().len(), 2);

    // The run records it: a partial run, and the first message.
    let runs = ok(&e, &sam(), "sync_run.list", json!({}));
    assert!(
        runs.as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "webhook" && r["status"] == "partial"),
        "{runs}"
    );

    // Every item over a limit: the whole delivery is refused (422 on the wire), nothing stored.
    let m = send(&json!({"items": [{"id": 4, "title": over}]}), "evt_2").unwrap_err();
    assert!(
        matches!(m, obop_connectors::runtime::HookError::Rejected(ref s)
            if s.contains(&format!("lead.title must be at most {max} characters"))),
        "{m:?}"
    );
    assert_eq!(e.s.backend().list("lead").unwrap().len(), 2);
    let runs = ok(&e, &sam(), "sync_run.list", json!({}));
    assert!(
        runs.as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "webhook" && r["status"] == "failed"),
        "{runs}"
    );

    // The event id was taken, so the sender's retry of it is a replay; a new delivery is fine.
    assert_eq!(
        send(&json!({"items": [{"id": 4, "title": over}]}), "evt_2").unwrap_err(),
        obop_connectors::runtime::HookError::Unauthorised
    );
    let o = send(
        &json!({"items": [{"id": 4, "title": "short now"}]}),
        "evt_3",
    )
    .unwrap();
    assert_eq!((o.created, o.updated), (1, 0));
    assert_eq!(e.s.backend().list("lead").unwrap().len(), 3);
}

#[test]
fn a_connector_can_never_do_more_than_its_owner_and_approval_actions_stay_proposals() {
    let e = env();
    enable(&e, "webhook_in", true);
    // Ann cannot write leads (no crm.user): her connector cannot either.
    let make = |p: &Principal, groups_for_inbound: &[&str]| {
        let _ = groups_for_inbound;
        let c = ok(
            &e,
            p,
            "connection.create",
            json!({
            "name": "inbound", "provider": "webhook_in",
            "config": json!({"target_model": "lead", "mapping": json!({"t": "title"}).to_string()}).to_string(),
            "credentials": json!({"signing_secret": SECRET}).to_string(),
            "field_allowlist": json!({"lead": ["title"]}).to_string()}),
        );
        let id = c["id"].as_str().unwrap().to_string();
        ok(
            &e,
            p,
            "consent.create",
            json!({"connection": id, "purpose": "Create leads from the form", "legal_basis": "consent"}),
        );
        ok(&e, p, "connection.connect", json!({"id": id}));
        id
    };
    let send = |id: &str, body: J, eid: &str| {
        let b = body.to_string();
        let now = obop_connectors::util::now();
        let sig = webhook::sign_standard(SECRET, eid, now, b.as_bytes());
        let eid = eid.to_string();
        let hdr = move |k: &str| match k {
            "webhook-id" => Some(eid.clone()),
            "webhook-timestamp" => Some(now.to_string()),
            "webhook-signature" => Some(sig.clone()),
            _ => None,
        };
        e.rt.receive_webhook(id, &hdr, b.as_bytes())
    };
    let ann_conn = make(&ann(), &[]);
    let m = send(&ann_conn, json!({"t": "from ann"}), "a1").unwrap_err();
    assert!(
        matches!(m, obop_connectors::runtime::HookError::Rejected(ref s) if s.contains("may not create")),
        "{m:?}"
    );
    assert!(e.s.backend().list("lead").unwrap().is_empty());
    // Sam can: his connector can.
    let sam_conn = make(&sam(), &[]);
    send(&sam_conn, json!({"t": "from sam"}), "s1").unwrap();
    assert_eq!(e.s.backend().list("lead").unwrap().len(), 1);
    // Narrowing: if sam loses crm.user the snapshot is intersected with what the user table says.
    let mut f = obop_storage::Fields::new();
    f.insert("groups".into(), json!(["connectors.user"]));
    e.s.backend().insert("auth_user", "sam", &f).unwrap();
    let m = send(&sam_conn, json!({"t": "again"}), "s2").unwrap_err();
    assert!(
        matches!(m, obop_connectors::runtime::HookError::Rejected(_)),
        "{m:?}"
    );
    assert_eq!(e.s.backend().list("lead").unwrap().len(), 1);
}

#[test]
fn an_inbound_change_that_needs_approval_becomes_a_proposal() {
    let e = env();
    enable(&e, "rest_api_pull", true);
    let owner = Principal::user(
        "fin",
        &["connectors.user", "invoicing.user", "invoicing.manager"],
    );
    let inv =
        e.s.insert(
            "invoice",
            [
                ("state".to_string(), Value::text("draft")),
                ("party_id".to_string(), Value::text("p1")),
            ]
            .into(),
        )
        .unwrap();
    // The total of an invoice is the sum of its lines.
    e.s.insert(
        "invoice_line",
        [
            ("invoice_id".to_string(), Value::text(&inv)),
            ("quantity".to_string(), Value::Int(1)),
            ("unit_price_minor".to_string(), Value::Int(100)),
        ]
        .into(),
    )
    .unwrap();
    // The sender knows the invoice under external id "X-1": map it by a first create is not possible,
    // so register the link as a previous delivery would have.
    let r = Receiver::new(200);
    let c = ok(
        &e,
        &owner,
        "connection.create",
        json!({
        "name": "ERP pull", "provider": "rest_api_pull",
        "config": json!({"url": r.url(), "target_model": "invoice", "external_id_key": "ref", "mapping": json!({"state": "state"}).to_string()}).to_string(),
        "field_allowlist": json!({"invoice": ["state"]}).to_string()}),
    );
    let id = c["id"].as_str().unwrap().to_string();
    ok(
        &e,
        &owner,
        "consent.create",
        json!({"connection": id, "purpose": "Mirror invoice states from the ERP", "legal_basis": "contract"}),
    );
    ok(&e, &owner, "connection.connect", json!({"id": id}));
    let mut f = obop_storage::Fields::new();
    f.insert("connection".into(), id.clone().into());
    f.insert("record".into(), format!("invoice:{inv}").into());
    e.s.backend()
        .insert(
            "connector_extmap",
            &format!("{id}:{}", obop_connectors::util::sha256_hex(b"X-1")),
            &f,
        )
        .unwrap();
    let ingress_run = |state: &str| {
        let (c, p) = e.rt.connection(&id).unwrap();
        e.rt.ingress.accept(
            &c,
            &p,
            "invoice",
            vec![obop_connectors::ingress::Item {
                values: json!({"state": state}).as_object().unwrap().clone(),
                external_id: Some("X-1".into()),
            }],
            &e.rt.connector_principal(&c, "invoice"),
            "run-1",
        )
    };
    let o = ingress_run("posted").unwrap();
    assert_eq!((o.updated, o.proposed.len()), (0, 1), "{o:?}");
    assert_eq!(
        e.s.field("invoice", &inv, "state"),
        Some(Value::text("draft")),
        "the invoice was not posted"
    );
    // A human approves; the action runs with its own handler (the number is assigned).
    e.d.approve(&owner, &mut Vault::new(), &o.proposed[0])
        .unwrap();
    assert_eq!(
        e.s.field("invoice", &inv, "state"),
        Some(Value::text("posted"))
    );
    assert!(
        matches!(e.s.field("invoice", &inv, "number"), Some(Value::Text(n)) if n.starts_with("INV-"))
    );
}

#[test]
fn erasing_a_party_drops_the_pseudonym_maps_and_tokens_that_pointed_at_it() {
    let e = env();
    let party = seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "webhook_out", true);
    let id = ready(&e, &admin(), &r);
    ok(
        &e,
        &admin(),
        "connection.update",
        json!({"id": id, "policy": json!({"fields": {"party.name": "mask"}}).to_string()}),
    );
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    let token = r.body()["records"][0]["name"].as_str().unwrap().to_string();
    assert!(token.starts_with("TKN_"));
    let (c, _) = e.rt.connection(&id).unwrap();
    assert_eq!(
        e.rt.egress.restore(&id, &token).as_deref(),
        Some("Ada Example")
    );
    e.rt.start();
    let privacy = Principal::user("dpo", &["privacy.officer", "base.user"]);
    ok(&e, &privacy, "party.erase", json!({"id": party}));
    let mut gone = false;
    for _ in 0..100 {
        if e.rt.egress.restore(&c.id, &token).is_none() {
            gone = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    assert!(gone, "the token must stop resolving after the erasure");
    assert!(
        e.s.backend()
            .list("connector_pseudonym")
            .unwrap()
            .iter()
            .all(|(_, f)| f["record"] != format!("party:{party}"))
    );
    // The register of flows records the erasure.
    let logs = ok(&e, &admin(), "data_flow_log.list", json!({}));
    assert!(
        logs.as_array()
            .unwrap()
            .iter()
            .any(|l| l["outcome"] == "erased")
    );
}

#[test]
fn retention_removes_old_flow_logs_and_runs() {
    let e = env();
    let r = Receiver::new(200);
    enable(&e, "webhook_out", true);
    let id = ready(&e, &admin(), &r);
    ok(
        &e,
        &admin(),
        "connection.update",
        json!({"id": id, "retention_days": 30}),
    );
    let b = e.s.backend();
    let old = obop_connectors::util::iso(obop_connectors::util::now() - 40 * 86_400);
    let recent = obop_connectors::util::iso(obop_connectors::util::now() - 5 * 86_400);
    for (i, at) in [(1, &old), (2, &recent)] {
        b.insert(
            "data_flow_log",
            &format!("l{i}"),
            json!({"connection": id, "at": at, "outcome": "released"})
                .as_object()
                .unwrap(),
        )
        .unwrap();
        b.insert(
            "sync_run",
            &format!("r{i}"),
            json!({"connection": id, "started_at": at, "status": "succeeded"})
                .as_object()
                .unwrap(),
        )
        .unwrap();
    }
    let out = ok(&e, &admin(), "egress_policy.purge", json!({}));
    let res: J = serde_json::from_str(out["result"].as_str().unwrap()).unwrap();
    assert_eq!(
        (res["flow_logs"].as_u64(), res["sync_runs"].as_u64()),
        (Some(1), Some(1))
    );
    assert!(
        b.get("data_flow_log", "l1").unwrap().is_none()
            && b.get("data_flow_log", "l2").unwrap().is_some()
    );
    // An agent may only propose a purge.
    let agent = Principal::agent("root/agent", &["platform.admin"], &["connectors.admin"]);
    assert!(matches!(
        raw(&e, &agent, "egress_policy.purge", json!({})),
        Err(CallError::ApprovalRequired { .. })
    ));
}

#[test]
fn the_tokens_a_provider_just_issued_are_kept_although_the_store_refuses_once() {
    use obop_connectors::oauth::Tokens;
    use obop_storage::fault;
    // The old refresh token is spent when the new pair arrives: a pair that is not stored leaves
    // nothing to refresh by. In a request that has met a refusal already, a plain retry is refused
    // by the guard, so the write is a needed step.
    let (e, flaky, inner) = flaky_env();
    seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "webhook_out", false);
    let id = ready(&e, &admin(), &r);
    let (conn, _) = e.rt.connection(&id).unwrap();
    let fresh = Tokens {
        access_token: "at-new".into(),
        refresh_token: Some("rt-new".into()),
        expires_at: obop_connectors::util::now() + 3600,
        scope: "read".into(),
    };
    flaky.refuse_call_after(0);
    fault::begin_request(Default::default());
    let done = e.rt.store_tokens(&conn, &fresh);
    let out = fault::end_request();
    flaky.allow_models();
    fault::clear();
    assert!(done.is_ok(), "{done:?} {out:?}");
    assert!(
        inner.get("connection", &id).unwrap().unwrap()["oauth_tokens"]
            .as_str()
            .unwrap()
            .starts_with("e2."),
        "sealed and stored"
    );
    // A lasting refusal is an error and a partial request: the provider has moved on.
    flaky.refuse_calls_after(0, 20);
    fault::begin_request(Default::default());
    let done = e.rt.store_tokens(&conn, &fresh);
    let out = fault::end_request();
    flaky.allow_models();
    fault::clear();
    assert!(done.is_err());
    assert!(out.partial, "{out:?}");
}

#[test]
fn a_refusal_that_names_a_key_of_the_credentials_does_not_begin_with_it() {
    // The key came first, from inside the JSON text of the `credentials` field, so the caller
    // chose the first words of its own refusal (and, with a code of the table there, its row).
    let e = env();
    enable(&e, "webhook_out", false);
    for key in ["denied: x", "cursor_expired: x", "storage_busy: x"] {
        let m = err(
            &e,
            &admin(),
            "connection.create",
            json!({"name": "Hook", "provider": "webhook_out",
                   "config": json!({"url": "https://hooks.example.org/in"}).to_string(),
                   "credentials": json!({key: "v"}).to_string(),
                   "field_allowlist": json!({"party": ["name"]}).to_string()}),
        );
        assert!(m.contains(key), "{m}");
        assert!(!m.starts_with(key.split(':').next().unwrap()), "{m}");
    }
}

#[test]
fn the_retention_run_removes_old_dead_letters_too() {
    // A dead letter keeps the treated payload of a delivery that gave up, and only an operator
    // who looked at it ever removed it.
    let e = env();
    let r = Receiver::new(200);
    enable(&e, "webhook_out", true);
    let id = ready(&e, &admin(), &r);
    let job = obop_connectors::queue::Job {
        id: "msg_dead".into(),
        connection: id.clone(),
        run: "r1".into(),
        content_type: "application/json".into(),
        body: b"{}".to_vec(),
        attempt: 5,
        next_at: 0,
    };
    let at = obop_connectors::util::now();
    e.rt.queue.requeue_because(job, at, 0, "down");
    assert_eq!(e.rt.queue.dead().len(), 1);
    let (_, _, young) = e.rt.purge(at + 86_400).unwrap();
    assert_eq!(young, 0);
    assert_eq!(e.rt.queue.dead().len(), 1, "inside its retention");
    ok(
        &e,
        &admin(),
        "connection.update",
        json!({"id": id, "retention_days": 30}),
    );
    let (_, _, old) = e.rt.purge(at + 40 * 86_400).unwrap();
    assert_eq!(old, 1);
    assert!(e.rt.queue.dead().is_empty());
}

#[test]
fn subscribed_events_deliver_the_record_minimised() {
    let e = env();
    let r = Receiver::new(200);
    enable(&e, "webhook_out", true);
    let c = ok(
        &e,
        &admin(),
        "connection.create",
        json!({
        "name": "Won deals", "provider": "webhook_out",
        "config": json!({"url": r.url(), "events": "lead.mark_won"}).to_string(),
        "credentials": json!({"signing_secret": SECRET}).to_string(),
        "field_allowlist": json!({"lead": ["title", "contact_email", "expected_revenue_minor"]}).to_string()}),
    );
    let id = c["id"].as_str().unwrap().to_string();
    give_basis(&e, &admin(), &id);
    ok(&e, &admin(), "connection.connect", json!({"id": id}));
    e.rt.start();
    let lead = ok(
        &e,
        &admin(),
        "lead.create",
        json!({"title": "Big deal", "contact_email": "grace@example.test", "expected_revenue_minor": 500}),
    );
    let lead_id = lead["id"].as_str().unwrap();
    ok(&e, &admin(), "lead.mark_won", json!({"id": lead_id}));
    assert!(r.wait(1), "the event must be delivered");
    let body = r.body();
    assert_eq!(body["type"], "lead.mark_won");
    let rec = &body["records"][0];
    assert_eq!(rec["title"], "Big deal");
    assert_eq!(rec["expected_revenue_minor"], 500);
    assert!(rec["contact_email"].as_str().unwrap().starts_with("psn_"));
    assert!(!r.last().contains("grace@example"));
}

#[test]
fn a_delivery_whose_run_cannot_be_closed_is_a_partial_request_and_never_nothing_applied() {
    use obop_storage::fault::{self, Outcome};
    use obop_storage::testing::{Flaky, Mode};
    // The records are with the receiver and then the store refuses the end of the run for good.
    // The flow-log row is already a change of the request, so only the explicit rule makes this
    // a partial 503: asserted here by refusing nothing but the update of the run.
    let flaky = Flaky::new(obop_storage::open("memory:").unwrap());
    let e = env_on(Store::over(obop_storage::guarded(flaky.clone())));
    seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "webhook_out", false);
    let id = ready(&e, &admin(), &r);
    flaky.refuse_model(obop_connectors::model::SYNC_RUN, Mode::Updates);
    fault::begin_request(Default::default());
    let done = raw(&e, &admin(), "connection.sync", json!({"id": id}));
    let out: Outcome = fault::end_request();
    flaky.allow_models();
    fault::clear();
    assert_eq!(r.count(), 1, "the records were delivered");
    assert!(out.wrote && out.partial, "{done:?} {out:?}");
}

#[test]
fn a_retry_the_store_would_not_queue_is_a_failed_run_and_an_error_never_retrying() {
    use obop_storage::testing::{Flaky, Mode};
    let flaky = Flaky::new(obop_storage::open("memory:").unwrap());
    let e = env_on(Store::over(obop_storage::guarded(flaky.clone())));
    seed_party(&e);
    let r = Receiver::new(503);
    enable(&e, "webhook_out", false);
    let id = ready(&e, &admin(), &r);
    flaky.refuse_model("connector_job", Mode::All);
    let done = raw(&e, &admin(), "connection.sync", json!({"id": id}));
    flaky.allow_models();
    assert!(
        matches!(&done, Err(CallError::Handler(m)) if m.contains("could not be queued")),
        "{done:?}"
    );
    let run = ok(&e, &admin(), "sync_run.list", json!({}))[0].clone();
    assert_eq!(run["status"], "failed", "nobody will retry it: {run}");
    assert!(e.rt.queue.is_empty());
}

#[test]
fn a_host_list_the_store_could_not_give_at_start_lifts_nothing() {
    use obop_connectors::net::NetError;
    use obop_storage::testing::{Flaky, Mode};
    // The operator allowed one host. The process starts while the policy cannot be read: it ran
    // with no restriction until somebody saved the policy again. Now nothing is sent while the
    // list is unknown, and the list that was saved applies as soon as it can be read.
    let e = env();
    ok(
        &e,
        &admin(),
        "egress_policy.update",
        json!({"host_allowlist": "hooks.example.org"}),
    );
    let flaky = Flaky::new(e.s.backend());
    flaky.refuse_model(obop_connectors::model::EGRESS_POLICY, Mode::Reads);
    let worker = Runtime::with_providers(
        obop_storage::guarded(flaky.clone()),
        e.d.clone(),
        SecretBox::for_tests(),
        Config {
            allow_loopback: true,
            public_url: None,
            ..Config::default()
        },
        providers(),
        None,
    );
    let (url, hosts) = ("http://127.0.0.1:9/hook", vec!["127.0.0.1".to_string()]);
    assert!(
        worker.client.check_shape(url, &hosts).is_err(),
        "the list is unknown, so the host is not let through"
    );
    flaky.allow_models();
    assert!(
        matches!(
            worker.client.check_shape(url, &hosts),
            Err(NetError::HostNotAllowed(_))
        ),
        "the saved list applies"
    );
}

#[test]
fn a_revocation_the_store_refused_is_a_partial_request_and_a_repeat_finishes_it() {
    use obop_storage::fault;
    use obop_storage::testing::{Flaky, Mode};
    let flaky = Flaky::new(obop_storage::open("memory:").unwrap());
    let e = env_on(Store::over(obop_storage::guarded(flaky.clone())));
    seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "webhook_out", false);
    let id = ready(&e, &admin(), &r);
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    let maps = |e: &Env| {
        e.s.backend()
            .list(obop_connectors::model::PSEUDONYMS)
            .unwrap()
            .len()
    };
    assert!(maps(&e) > 0);
    // The pseudonym maps cannot be listed: the revocation is not "revoked, nothing to forget".
    flaky.refuse_model(obop_connectors::model::PSEUDONYMS, Mode::Reads);
    fault::begin_request(Default::default());
    let done = raw(&e, &admin(), "connection.revoke", json!({"id": id}));
    let out = fault::end_request();
    flaky.allow_models();
    fault::clear();
    assert!(
        matches!(&done, Err(CallError::Handler(m)) if m.starts_with("storage_busy")),
        "{done:?}"
    );
    assert!(out.wrote && out.partial, "the state did change: {out:?}");
    assert!(maps(&e) > 0, "what was not forgotten is still there");
    // The repeat finishes it.
    ok(&e, &admin(), "connection.revoke", json!({"id": id}));
    assert_eq!(maps(&e), 0);
    let c = e.s.backend().get("connection", &id).unwrap().unwrap();
    assert_eq!(c["state"], "revoked");
    assert_eq!(c["credentials"], "");
}

#[test]
fn an_erasure_the_worker_could_not_finish_is_noted_and_done_again_at_the_next_tick() {
    use obop_storage::testing::{Flaky, Mode};
    // The worker has nobody to answer. A busy store left the pseudonym maps and sealed values of
    // an erased person behind with no trace and no repeat.
    let e = env();
    let b = e.s.backend();
    let mut f = obop_storage::Fields::new();
    f.insert("connection".into(), J::from("c1"));
    f.insert("record".into(), J::from("party:p1"));
    b.insert(obop_connectors::model::PSEUDONYMS, "c1:psn_a", &f)
        .unwrap();
    b.insert(obop_connectors::model::VAULT, "c1:idx", &f)
        .unwrap();
    let flaky = Flaky::new(b.clone());
    let worker = Runtime::with_providers(
        obop_storage::guarded(flaky.clone()),
        e.d.clone(),
        SecretBox::for_tests(),
        Config {
            allow_loopback: true,
            public_url: None,
            ..Config::default()
        },
        providers(),
        None,
    );
    flaky.refuse_model(obop_connectors::model::VAULT, Mode::Reads);
    worker.erase_record("party:p1");
    flaky.allow_models();
    assert!(
        b.get(obop_connectors::model::VAULT, "c1:idx")
            .unwrap()
            .is_some(),
        "the sealed value is still there"
    );
    assert_eq!(
        b.kv_scan("connectors.erase:").unwrap().len(),
        1,
        "owed, and noted"
    );
    worker.tick(obop_connectors::util::now() + 10);
    assert!(
        b.get(obop_connectors::model::VAULT, "c1:idx")
            .unwrap()
            .is_none()
    );
    assert!(
        b.list(obop_connectors::model::PSEUDONYMS)
            .unwrap()
            .is_empty()
    );
    assert!(
        b.kv_scan("connectors.erase:").unwrap().is_empty(),
        "done, and the note is gone"
    );
}

#[test]
fn an_event_met_by_one_refused_call_is_delivered_once_not_lost_and_not_twice() {
    use obop_storage::{fault, testing::Flaky};
    // The event of a command is delivered from a worker with nobody to answer. A flow the store
    // cannot record is not released any more and is no longer logged as a refusal of the flow, so
    // an event that met a busy store at the gate would have gone with no trace at all: it is tried
    // again. A refusal after the delivery must not send it twice. One refused call at each
    // position of the delivery in turn.
    for skip in 0..14 {
        let flaky = Flaky::new(obop_storage::open("memory:").unwrap());
        let e = env_on(Store::over(obop_storage::guarded(flaky.clone())));
        let r = Receiver::new(200);
        enable(&e, "webhook_out", true);
        let c = ok(
            &e,
            &admin(),
            "connection.create",
            json!({
            "name": "Won deals", "provider": "webhook_out",
            "config": json!({"url": r.url(), "events": "lead.mark_won"}).to_string(),
            "credentials": json!({"signing_secret": SECRET}).to_string(),
            "field_allowlist": json!({"lead": ["title"]}).to_string()}),
        );
        let id = c["id"].as_str().unwrap().to_string();
        give_basis(&e, &admin(), &id);
        ok(&e, &admin(), "connection.connect", json!({"id": id}));
        let lead = ok(&e, &admin(), "lead.create", json!({"title": "Big deal"}));
        let lead_id = lead["id"].as_str().unwrap().to_string();
        flaky.refuse_call_after(skip);
        e.rt.handle_event("lead.mark_won", &lead_id);
        flaky.allow_models();
        fault::clear();
        assert_eq!(r.count(), 1, "skip {skip}: delivered once");
    }
}

#[test]
fn a_failing_receiver_is_retried_then_dead_lettered_and_a_withdrawal_stops_the_retries() {
    let e = env();
    seed_party(&e);
    let r = Receiver::new(503);
    enable(&e, "webhook_out", true);
    let id = ready(&e, &admin(), &r);
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    assert_eq!(e.rt.queue.len(), 1);
    let run = ok(&e, &admin(), "sync_run.list", json!({}))[0].clone();
    assert_eq!(run["status"], "retrying");
    // Each due pass tries again; after the last backoff the delivery is dead-lettered.
    let mut at = obop_connectors::util::now();
    for _ in 0..8 {
        at += 8000;
        e.rt.process_queue(at);
    }
    assert!(e.rt.queue.is_empty());
    assert!(r.count() >= 6, "{}", r.count());
    let run = ok(&e, &admin(), "sync_run.get", json!({"id": run["id"]}));
    assert_eq!(run["status"], "dead_letter");
    assert!(run["error_summary"].as_str().unwrap().contains("gave up"));
    // Queue again, then withdraw the basis: the retry does not send.
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    let before = r.count();
    let k = ok(&e, &admin(), "consent.list", json!({}))[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    ok(&e, &admin(), "consent.withdraw", json!({"id": k}));
    e.rt.process_queue(at + 100_000);
    assert_eq!(r.count(), before);
}

#[test]
fn records_leave_only_with_a_trace_and_a_delivery_is_never_answered_as_nothing_applied() {
    use obop_storage::{fault, testing::Flaky};
    // The store refuses from one chosen call of a manual send on, for longer than a step is
    // tried again. Wherever that is: if the receiver got the records, the flow log has the row that
    // says so (the usage read that was taken for "no flows yet" and the row that was thrown away
    // let them leave with no trace), and the answer is never "nothing was applied" after a
    // delivery.
    let (mut delivered, mut held_back) = (0, 0);
    // One refused call, and a refusal that lasts: with one, the guard then refuses the writes that
    // follow (the request already hit a fault), which is how a flow was released with no trace.
    for (skip, lasting) in (0..60).flat_map(|s| [(s, false), (s, true)]) {
        let flaky = Flaky::new(obop_storage::open("memory:").unwrap());
        let e = env_on(Store::over(obop_storage::guarded(flaky.clone())));
        seed_party(&e);
        let r = Receiver::new(200);
        enable(&e, "webhook_out", false);
        let id = ready(&e, &admin(), &r);
        flaky.refuse_calls_after(skip, if lasting { 50 } else { 1 });
        fault::begin_request(Default::default());
        let done = raw(&e, &admin(), "connection.sync", json!({"id": id}));
        let out = fault::end_request();
        flaky.allow_models();
        fault::clear();
        let released =
            e.s.backend()
                .list(obop_connectors::model::FLOW_LOG)
                .unwrap()
                .iter()
                .filter(|(_, f)| f["outcome"] == "released")
                .count();
        if r.count() == 0 {
            held_back += 1;
            assert!(
                done.is_err() || out.fault.is_none(),
                "skip {skip}: {done:?}"
            );
            continue;
        }
        delivered += 1;
        assert_eq!(
            released, 1,
            "skip {skip}: records left with no flow log row"
        );
        assert!(
            done.is_ok() || out.wrote,
            "skip {skip}: answered as nothing applied after a delivery: {done:?} {out:?}"
        );
    }
    assert!(delivered >= 3 && held_back >= 3, "{delivered} {held_back}");
}

#[test]
fn a_store_that_refuses_a_lookup_does_not_dead_letter_a_queued_delivery() {
    use obop_storage::testing::{Flaky, Mode};
    // D74: the connection is read while the pool is full. That is "later", not "the connection no
    // longer exists": the delivery stays queued and goes out when the store answers.
    let e = env();
    seed_party(&e);
    let r = Receiver::new(503);
    enable(&e, "webhook_out", true);
    let id = ready(&e, &admin(), &r);
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    assert_eq!(e.rt.queue.len(), 1);
    let run = ok(&e, &admin(), "sync_run.list", json!({}))[0].clone();
    assert_eq!(run["status"], "retrying");
    let flaky = Flaky::new(e.s.backend());
    let worker = Runtime::with_providers(
        obop_storage::guarded(flaky.clone()),
        e.d.clone(),
        SecretBox::for_tests(),
        Config {
            allow_loopback: true,
            public_url: Some("http://127.0.0.1:8080".into()),
            ..Config::default()
        },
        providers(),
        None,
    );
    let at = obop_connectors::util::now() + 100_000;
    flaky.refuse_model(obop_connectors::model::CONNECTION, Mode::Reads);
    worker.process_queue(at);
    flaky.refuse_model(obop_connectors::model::CONSENT, Mode::Reads);
    worker.process_queue(at + 200);
    flaky.refuse_model(obop_connectors::model::EGRESS_POLICY, Mode::Reads);
    worker.process_queue(at + 400);
    flaky.allow_models();
    let run = ok(&e, &admin(), "sync_run.get", json!({"id": run["id"]}));
    assert_eq!(run["status"], "retrying", "not dead-lettered: {run}");
    assert!(!e.rt.queue.is_empty(), "the delivery is still queued");
}

#[test]
fn a_retention_run_that_cannot_read_what_it_decides_on_deletes_nothing_and_is_repeated_soon() {
    use obop_storage::testing::{Flaky, Mode};
    // D74: the connections are read while the pool is full. Reading "no connections" would give
    // every log row the instance default, and the row of a connection that keeps its logs for
    // 1,000 days would be deleted for good. The run stops instead, and the daily marker is not
    // left saying it ran.
    let e = env();
    let b = e.s.backend();
    let at = obop_connectors::util::now();
    let mut c = obop_storage::Fields::new();
    c.insert("retention_days".into(), J::from(1000));
    c.insert("state".into(), J::from("connected"));
    b.insert("connection", "keeps", &c).unwrap();
    let mut row = obop_storage::Fields::new();
    row.insert("connection".into(), J::from("keeps"));
    row.insert(
        "at".into(),
        J::from(obop_connectors::util::iso(at - 400 * 86_400)),
    );
    b.insert("data_flow_log", "old-row", &row).unwrap();
    let flaky = Flaky::new(b.clone());
    let worker = Runtime::with_providers(
        obop_storage::guarded(flaky.clone()),
        e.d.clone(),
        SecretBox::for_tests(),
        Config {
            allow_loopback: true,
            public_url: Some("http://127.0.0.1:8080".into()),
            ..Config::default()
        },
        providers(),
        None,
    );
    flaky.refuse_model(obop_connectors::model::CONNECTION, Mode::Reads);
    let stopped = worker.purge(at);
    assert!(
        matches!(&stopped, Err(m) if m.starts_with("storage_busy")),
        "{stopped:?}"
    );
    flaky.allow_models();
    assert!(
        b.get("data_flow_log", "old-row").unwrap().is_some(),
        "the row of a long retention is still there"
    );
    // The same run on a healthy store keeps it too (1,000 days), and says so.
    assert_eq!(worker.purge(at).unwrap().0, 0);
    assert!(b.get("data_flow_log", "old-row").unwrap().is_some());

    // The daily run of the worker: stopped by a refused lookup, it is not recorded as done, and it
    // comes back within minutes, not tomorrow.
    flaky.refuse_model(obop_connectors::model::FLOW_LOG, Mode::Reads);
    let did = worker.tick(at + 10);
    flaky.allow_models();
    assert!(did.contains("postponed"), "{did}");
    assert!(
        !worker.tick(at + 20).contains("purged"),
        "not again at once"
    );
    assert!(worker.tick(at + 400).contains("purged"), "again in minutes");
}

/// A second `Runtime` over the same store, as a restarted or a second server process has.
fn another_process(e: &Env) -> Arc<Runtime> {
    Runtime::with_providers(
        e.s.backend(),
        e.d.clone(),
        SecretBox::for_tests(),
        Config {
            allow_loopback: true,
            public_url: Some("http://127.0.0.1:8080".into()),
            ..Config::default()
        },
        providers(),
        None,
    )
}

#[test]
fn queued_deliveries_survive_a_restart_and_two_processes_never_send_one_twice() {
    let e = env();
    seed_party(&e);
    let r = Receiver::new(503);
    enable(&e, "webhook_out", true);
    let id = ready(&e, &admin(), &r);
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    assert_eq!(e.rt.queue.len(), 1);
    let first_attempts = r.count();
    // The process dies; its replacement finds the retry in the database.
    let second = another_process(&e);
    assert_eq!(second.queue.len(), 1, "the retry queue was not lost");
    let mut at = obop_connectors::util::now() + 10;
    // Both processes wake at the same moment: only one of them takes the delivery.
    let (a, b) = (e.rt.process_queue(at), second.process_queue(at));
    assert_eq!(a + b, 1, "one delivery attempt in total ({a} + {b})");
    assert_eq!(r.count(), first_attempts + 1);
    // The survivor carries it through the remaining backoffs to the dead letters.
    for _ in 0..8 {
        at += 8000;
        second.process_queue(at);
    }
    assert!(second.queue.is_empty() && e.rt.queue.is_empty());
    let dead = e.rt.queue.dead();
    assert_eq!(dead.len(), 1);
    assert!(dead[0].reason.contains("503"), "{}", dead[0].reason);
    let run = ok(&e, &admin(), "sync_run.list", json!({}))[0].clone();
    assert_eq!(run["status"], "dead_letter");
    // An operator can send the dead letter again.
    assert!(e.rt.queue.revive(&dead[0].id, at));
    assert_eq!(second.queue.len(), 1);
}

#[test]
fn the_instance_switches_stop_flows_and_restrict_hosts() {
    let e = env();
    seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "webhook_out", true);
    let id = ready(&e, &admin(), &r);
    // People cannot touch the instance policy.
    assert!(matches!(
        raw(
            &e,
            &sam(),
            "egress_policy.update",
            json!({"flows_enabled": false})
        ),
        Err(CallError::Forbidden(_))
    ));
    ok(
        &e,
        &admin(),
        "egress_policy.update",
        json!({"flows_enabled": false}),
    );
    assert!(err(&e, &admin(), "connection.sync", json!({"id": id})).contains("switched off"));
    ok(
        &e,
        &admin(),
        "egress_policy.update",
        json!({"flows_enabled": true, "host_allowlist": "hooks.example.org"}),
    );
    assert!(err(&e, &admin(), "connection.sync", json!({"id": id})).contains("allow-list"));
    ok(
        &e,
        &admin(),
        "egress_policy.update",
        json!({"host_allowlist": ""}),
    );
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    assert_eq!(r.count(), 1);
    assert!(
        err(
            &e,
            &admin(),
            "egress_policy.update",
            json!({"host_allowlist": "bad host!"})
        )
        .contains("host names")
    );
    assert!(
        err(
            &e,
            &admin(),
            "egress_policy.update",
            json!({"nonsense": true})
        )
        .contains("not a setting")
    );
    // The agreement requirement: personal data goes nowhere without it.
    let pid = ok(&e, &admin(), "provider_policy.list", json!({}))[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    ok(
        &e,
        &admin(),
        "provider_policy.update",
        json!({"id": pid, "dpa_recorded": false}),
    );
    assert!(err(&e, &admin(), "connection.sync", json!({"id": id})).contains("agreement"));
}

#[test]
fn the_register_exports_csv_without_secrets_or_formulas_and_the_checklist_carries_the_disclaimer() {
    let e = env();
    let r = Receiver::new(200);
    enable(&e, "webhook_out", true);
    let id = ready(&e, &admin(), &r);
    ok(
        &e,
        &admin(),
        "connection.update",
        json!({"id": id, "name": "=cmd|' /C calc'!A0"}),
    );
    let out = ok(&e, &admin(), "processing_register.export_csv", json!({}));
    let csv = out["csv"].as_str().unwrap();
    assert!(csv.starts_with("connection,name,state"));
    assert!(csv.contains("'=cmd"), "formulas are defused: {csv}");
    assert_clean(&out);
    assert!(matches!(
        raw(&e, &sam(), "processing_register.export_csv", json!({})),
        Err(CallError::Forbidden(_))
    ));
    let list = ok(&e, &admin(), "processing_register.list", json!({}));
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["legal_basis"], "contract");
    assert_eq!(list[0]["agreement_recorded"], "yes");
    let c = ok(&e, &admin(), "egress_policy.checklist", json!({}));
    let res: J = serde_json::from_str(c["result"].as_str().unwrap()).unwrap();
    assert!(
        res["disclaimer"]
            .as_str()
            .unwrap()
            .contains("not legal advice")
    );
    assert!(
        res["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == "agreements" && i["status"] == "ok")
    );
}

#[test]
fn a_pull_reads_a_json_api_into_a_model_with_a_mapping() {
    let e = env();
    enable(&e, "rest_api_pull", true);
    // A tiny API that answers a JSON list.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen_auth = Arc::new(Mutex::new(String::new()));
    let sa = seen_auth.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            *sa.lock().unwrap() = req
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
                .unwrap_or("")
                .to_string();
            let body = json!({"data": {"items": [{"id": "a", "name": "Grace Hopper", "deal": "Mainframe"}, {"id": "b", "name": "Alan Turing", "deal": "Enigma"}]}}).to_string();
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    let c = ok(
        &e,
        &sam(),
        "connection.create",
        json!({
        "name": "CRM export", "provider": "rest_api_pull",
        "config": json!({"url": format!("http://127.0.0.1:{port}/leads"), "target_model": "lead", "records_path": "data.items",
                         "external_id_key": "id", "mapping": json!({"deal": "title", "name": "contact_name"}).to_string()}).to_string(),
        "credentials": json!({"api_key": "sk_live_pullkey_1234"}).to_string(),
        "field_allowlist": json!({"lead": ["title", "contact_name"]}).to_string()}),
    );
    let id = c["id"].as_str().unwrap().to_string();
    assert_clean(&c);
    ok(
        &e,
        &sam(),
        "consent.create",
        json!({"connection": id, "purpose": "Read leads from the partner CRM", "legal_basis": "contract"}),
    );
    ok(&e, &sam(), "connection.connect", json!({"id": id}));
    let out = ok(&e, &sam(), "connection.sync", json!({"id": id}));
    let res: J = serde_json::from_str(out["result"].as_str().unwrap()).unwrap();
    assert_eq!(
        (res["created"].as_u64(), res["rejected"].as_u64()),
        (Some(2), Some(0))
    );
    assert_eq!(
        seen_auth.lock().unwrap().as_str(),
        "authorization: Bearer sk_live_pullkey_1234"
    );
    // A second run updates by external id instead of adding again.
    let out = ok(&e, &sam(), "connection.sync", json!({"id": id}));
    let res: J = serde_json::from_str(out["result"].as_str().unwrap()).unwrap();
    assert_eq!(
        (res["created"].as_u64(), res["updated"].as_u64()),
        (Some(0), Some(2))
    );
    assert_eq!(e.s.backend().list("lead").unwrap().len(), 2);
    assert_clean(&ok(&e, &sam(), "sync_run.list", json!({})));
}

/// A tiny API that answers a JSON list of two leads, and the connection that pulls it.
fn pull_env(e: &Env) -> String {
    enable(e, "rest_api_pull", true);
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let body = json!({"data": {"items": [{"id": "a", "name": "Grace Hopper", "deal": "Mainframe"}, {"id": "b", "name": "Alan Turing", "deal": "Enigma"}]}}).to_string();
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    let c = ok(
        e,
        &sam(),
        "connection.create",
        json!({
        "name": "CRM export", "provider": "rest_api_pull",
        "config": json!({"url": format!("http://127.0.0.1:{port}/leads"), "target_model": "lead", "records_path": "data.items",
                         "external_id_key": "id", "mapping": json!({"deal": "title", "name": "contact_name"}).to_string()}).to_string(),
        "credentials": json!({"api_key": "sk_live_pullkey_1234"}).to_string(),
        "field_allowlist": json!({"lead": ["title", "contact_name"]}).to_string()}),
    );
    let id = c["id"].as_str().unwrap().to_string();
    ok(
        e,
        &sam(),
        "consent.create",
        json!({"connection": id, "purpose": "Read leads from the partner CRM", "legal_basis": "contract"}),
    );
    ok(e, &sam(), "connection.connect", json!({"id": id}));
    id
}

fn pull_result(e: &Env, id: &str) -> J {
    let out = ok(e, &sam(), "connection.sync", json!({"id": id}));
    serde_json::from_str(out["result"].as_str().unwrap()).unwrap()
}

#[test]
fn a_pull_never_adds_a_record_again_because_the_store_would_not_say_it_was_imported() {
    use obop_connectors::model::EXTMAP;
    use obop_storage::testing::{Flaky, Mode};
    // The pull runs on the worker, where nothing else stops a duplicate. The lookup of "was this
    // external id imported before" that was refused read as "never": every record came again.
    let flaky = Flaky::new(obop_storage::open("memory:").unwrap());
    let e = env_on(Store::over(obop_storage::guarded(flaky.clone())));
    let id = pull_env(&e);
    let res = pull_result(&e, &id);
    assert_eq!(res["created"].as_u64(), Some(2));
    flaky.refuse_model(EXTMAP, Mode::Reads);
    let res = pull_result(&e, &id);
    flaky.allow_models();
    assert_eq!(
        (res["created"].as_u64(), res["rejected"].as_u64()),
        (Some(0), Some(2)),
        "refused for now, not added again: {res}"
    );
    assert_eq!(e.s.backend().list("lead").unwrap().len(), 2);
    let res = pull_result(&e, &id);
    assert_eq!(res["updated"].as_u64(), Some(2), "{res}");
    assert_eq!(e.s.backend().list("lead").unwrap().len(), 2);
}

#[test]
fn a_pull_keeps_the_link_of_every_record_it_made_whichever_call_the_store_refuses() {
    use obop_storage::testing::Flaky;
    // One refused call at each position of a pull. The link to the external id is what makes the
    // next run update a record instead of adding it again: written with a retry, and when it still
    // cannot be, the item says so. After a healthy second run there are exactly two leads.
    for skip in 0..60 {
        let flaky = Flaky::new(obop_storage::open("memory:").unwrap());
        let e = env_on(Store::over(obop_storage::guarded(flaky.clone())));
        let id = pull_env(&e);
        flaky.refuse_call_after(skip);
        let _ = raw(&e, &sam(), "connection.sync", json!({"id": id}));
        flaky.allow_models();
        let _ = pull_result(&e, &id);
        let leads = e.s.backend().list("lead").unwrap().len();
        assert_eq!(leads, 2, "skip {skip}: a record was added twice");
    }
}

#[test]
fn a_pull_in_a_request_keeps_the_link_of_every_record_it_made_whichever_call_the_store_refuses() {
    use obop_storage::fault;
    use obop_storage::testing::Flaky;
    // The same sweep inside a request scope (a manual sync, an inbound webhook): the pool notes
    // the first refusal and the guard then refuses every later change of the request, the retry
    // of the link included, unless the link is a needed step. The record was there and the link
    // was not, and the next run added it again.
    for skip in 0..60 {
        let flaky = Flaky::new(obop_storage::open("memory:").unwrap());
        let e = env_on(Store::over(obop_storage::guarded(flaky.clone())));
        let id = pull_env(&e);
        flaky.refuse_call_after(skip);
        fault::begin_request(Default::default());
        let _ = raw(&e, &sam(), "connection.sync", json!({"id": id}));
        let _ = fault::end_request();
        flaky.allow_models();
        fault::clear();
        let _ = pull_result(&e, &id);
        let leads = e.s.backend().list("lead").unwrap().len();
        assert_eq!(leads, 2, "skip {skip}: a record was added twice");
    }
}

#[test]
fn a_link_the_server_failed_to_write_is_not_taken_for_one_that_was_already_there() {
    use obop_connectors::model::EXTMAP;
    use obop_storage::testing::Flaky;
    // Any insert error that was not a refusal of the pool was read as "already linked", and the
    // update that followed, of a row that did not exist, answered Ok: no link, and a duplicate on
    // the next run, with the item reported as accepted.
    let flaky = Flaky::new(obop_storage::open("memory:").unwrap());
    let e = env_on(Store::over(obop_storage::guarded(flaky.clone())));
    let id = pull_env(&e);
    flaky.fail_inserts_into(EXTMAP, "could not extend file: No space left on device");
    let res = pull_result(&e, &id);
    flaky.allow_models();
    assert_eq!(
        (res["created"].as_u64(), res["rejected"].as_u64()),
        (Some(0), Some(2)),
        "the records were saved without their links, and the run says so: {res}"
    );
}

/// D117: an instance that is a free trial calls nobody. What is set up is kept, every step that
/// would call out is refused with the reason, and what only answers or stays here goes on.
#[test]
fn a_free_trial_calls_no_other_service_and_says_why() {
    const WHY: &str = "not in a free trial";
    let store = Store::new();
    let r = Receiver::new(200);
    // An instance that may call out has a connection that works, and one that pulls.
    let open = env_on(store.clone());
    let party = seed_party(&open);
    for p in ["webhook_out", "rest_api_pull", "webhook_in", "csv_export"] {
        enable(&open, p, true);
    }
    let hook = ok(
        &open,
        &admin(),
        "connection.create",
        json!({"name": "Billing hook", "provider": "webhook_out",
               "config": json!({"url": r.url(), "events": "party.update"}).to_string(),
               "credentials": json!({"signing_secret": SECRET}).to_string(),
               "field_allowlist": json!({"party": ["name"]}).to_string()}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    give_basis(&open, &admin(), &hook);
    ok(&open, &admin(), "connection.connect", json!({"id": hook}));
    open.rt.handle_event("party.update", &party);
    assert!(r.wait(1), "an event reaches the receiver");
    let pull = ok(
        &open,
        &admin(),
        "connection.create",
        json!({"name": "Leads", "provider": "rest_api_pull",
               "config": json!({"url": r.url(), "target_model": "lead", "interval_minutes": "5"}).to_string(),
               "field_allowlist": json!({"lead": ["title"]}).to_string()}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    give_basis(&open, &admin(), &pull);
    ok(&open, &admin(), "connection.connect", json!({"id": pull}));
    let state = |e: &Env| ok(e, &admin(), "egress_policy.list", json!({}))[0]["outbound"].clone();
    assert_eq!(state(&open), "on");
    let heard = r.count();
    assert_eq!(heard, 1);

    // The same records in a server that was started as a trial.
    let e = env_with(store.clone(), Outbound::Trial);
    assert_eq!(state(&e), "trial");
    for (id, cmd) in [
        (&hook, "connection.sync"),
        (&hook, "connection.test"),
        (&pull, "connection.sync"),
        (&pull, "connection.test"),
    ] {
        let m = err(&e, &admin(), cmd, json!({"id": id}));
        assert!(m.starts_with(WHY), "{cmd}: {m}");
    }
    // An event and the schedule reach nobody either, and the flow log says why.
    e.rt.handle_event("party.update", &party);
    e.rt.tick(obop_connectors::util::now() + 86_400);
    assert_eq!(r.count(), heard, "the receiver heard nothing");
    let log = ok(&e, &admin(), "data_flow_log.list", json!({}));
    assert!(
        log.as_array().unwrap().iter().any(|f| {
            f["outcome"] == "refused" && f["reason"].as_str().is_some_and(|w| w.starts_with(WHY))
        }),
        "{log}"
    );
    // A new connection can be prepared, with its address, and not switched on.
    let draft = make_connection(&e, &admin(), &r, json!({"party": ["name"]}));
    give_basis(&e, &admin(), &draft);
    let m = err(&e, &admin(), "connection.connect", json!({"id": draft}));
    assert!(m.starts_with(WHY), "{m}");
    // Nobody is sent to a provider to sign in.
    let google = ok(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "Drive", "provider": "google_drive", "owner_scope": "instance"}),
    );
    let m = err(
        &e,
        &admin(),
        "connection.oauth_start",
        json!({"id": google["id"]}),
    );
    assert!(m.starts_with(WHY), "{m}");
    // The switch belongs to whoever runs the server.
    let m = err(
        &e,
        &admin(),
        "egress_policy.update",
        json!({"id": "instance", "outbound": "on"}),
    );
    assert!(m.contains("outbound"), "{m}");
    assert_eq!(state(&e), "trial");
    // A file made here and a receiver of webhooks call nobody.
    for (name, provider, extra) in [
        ("Customer file", "csv_export", json!({"party": ["name"]})),
        ("Form", "webhook_in", json!({"lead": ["title"]})),
    ] {
        let c = ok(
            &e,
            &admin(),
            "connection.create",
            json!({"name": name, "provider": provider,
                   "config": if provider == "webhook_in" { json!({"target_model": "lead"}) } else { json!({}) }.to_string(),
                   "credentials": if provider == "webhook_in" { json!({"signing_secret": SECRET}) } else { json!({}) }.to_string(),
                   "field_allowlist": extra.to_string()}),
        );
        let id = c["id"].as_str().unwrap();
        give_basis(&e, &admin(), id);
        ok(&e, &admin(), "connection.connect", json!({"id": id}));
    }
    assert_eq!(r.count(), heard);

    // The trial was paid for: the next start may call out, and the draft connects and delivers.
    let paid = env_on(store);
    ok(&paid, &admin(), "connection.connect", json!({"id": draft}));
    ok(&paid, &admin(), "connection.sync", json!({"id": draft}));
    assert_eq!(r.count(), heard + 1);
}

/// Z22, D117: the assistant's model service has no connection, and it is in every place that lists
/// what leaves the instance: the catalogue, the records of processing, the checklist and the log.
#[test]
fn the_assistants_model_service_is_listed_with_the_other_recipients() {
    use obop_connectors::assistant::{self, Sent, Service};
    let e = env();
    let entry = || {
        ok(
            &e,
            &admin(),
            "connector_provider.get",
            json!({"id": assistant::PROVIDER}),
        )
    };
    let checklist = || -> Option<(String, String)> {
        let c = ok(&e, &admin(), "egress_policy.checklist", json!({}));
        let c: J = serde_json::from_str(c["result"].as_str().unwrap()).unwrap();
        let items = c["items"].as_array().unwrap();
        let i = items.iter().find(|i| i["id"] == "assistant")?;
        let text = |k: &str| i[k].as_str().unwrap().to_string();
        Some((text("status"), text("detail")))
    };
    // The server is set to no model service: the entry is there, and nothing else says a word.
    assert_eq!(
        (&entry()["engine"], &entry()["enabled"]),
        (&json!("ai_model"), &json!(false))
    );
    assert_eq!(
        ok(&e, &admin(), "processing_register.list", json!({})),
        json!([])
    );
    assert_eq!(checklist(), None);
    // It is set to one. Nobody saved a policy: the assistant works, and what is missing is said.
    e.rt.describe_assistant(Arc::new(|| {
        Some(Service {
            host: Some("models.example.test".into()),
            in_eu: false,
            on: true,
        })
    }));
    assert_eq!(entry()["enabled"], true);
    let (status, detail) = checklist().unwrap();
    assert_eq!(status, "warn");
    assert!(detail.contains("models.example.test"), "{detail}");
    let row = || ok(&e, &admin(), "processing_register.list", json!({}))[0].clone();
    assert_eq!(row()["provider"], "ai_model");
    assert!(
        row()["recipient"]
            .as_str()
            .unwrap()
            .contains("models.example.test")
    );
    assert_eq!(
        (&row()["state"], &row()["agreement_recorded"]),
        (&json!("connected"), &json!("no"))
    );
    for c in obop_connectors::register::COLUMNS {
        assert!(
            c == "connection" || row().get(c).is_some(),
            "{c} is missing"
        );
    }
    let csv = ok(&e, &admin(), "processing_register.export_csv", json!({}));
    assert!(csv["csv"].as_str().unwrap().contains("models.example.test"));
    // An administrator records the agreement and the basis, and may switch it off.
    let policy = ok(
        &e,
        &admin(),
        "provider_policy.create",
        json!({"provider": "ai_model", "enabled": true, "dpa_recorded": true, "legal_basis": "contract"}),
    );
    assert_eq!(checklist().unwrap().0, "ok");
    assert_eq!(
        (&row()["legal_basis"], &row()["agreement_recorded"]),
        (&json!("contract"), &json!("yes"))
    );
    ok(
        &e,
        &admin(),
        "provider_policy.update",
        json!({"id": policy["id"], "enabled": false}),
    );
    assert_eq!(entry()["enabled"], false);
    assert_eq!(row()["state"], "paused");
    let (status, detail) = checklist().unwrap();
    assert_eq!(status, "info");
    assert!(detail.contains("switched the AI service off"), "{detail}");
    // Nothing connects to it: neither an administrator nor a person.
    for p in [admin(), sam()] {
        let m = err(
            &e,
            &p,
            "connection.create",
            json!({"name": "x", "provider": "ai_model"}),
        );
        assert!(m.contains("nothing to connect"), "{m}");
    }
    // The row of a turn is the person's own to read, and an administrator's.
    let sent = Sent {
        what: vec!["message".into(), "lead.list".into()],
        results: 1,
        hash: "ab".into(),
    };
    assistant::leaves(&*e.s.backend(), "sam", None, &sent).unwrap();
    for (p, rows) in [(admin(), 1), (sam(), 1), (ann(), 0)] {
        let l = ok(&e, &p, "data_flow_log.list", json!({}));
        assert_eq!(l.as_array().unwrap().len(), rows, "{l}");
        if rows == 1 {
            assert_eq!(
                (&l[0]["model"], &l[0]["fields_sent"]),
                (&json!("ai_message"), &json!("message,lead.list"))
            );
        }
    }
}

#[test]
fn csv_export_goes_through_the_same_policy() {
    let e = env();
    seed_party(&e);
    enable(&e, "csv_export", true);
    let c = ok(
        &e,
        &sam(),
        "connection.create",
        json!({"name": "Customer file", "provider": "csv_export",
        "field_allowlist": json!({"party": ["name", "email", "tax_id", "notes"]}).to_string()}),
    );
    let id = c["id"].as_str().unwrap().to_string();
    ok(
        &e,
        &sam(),
        "consent.create",
        json!({"connection": id, "purpose": "A file for the accountant", "legal_basis": "legal_obligation"}),
    );
    ok(&e, &sam(), "connection.connect", json!({"id": id}));
    let out = ok(&e, &sam(), "connection.sync", json!({"id": id}));
    let res: J = serde_json::from_str(out["result"].as_str().unwrap()).unwrap();
    let csv = res["csv"].as_str().unwrap();
    assert!(csv.starts_with("ref,name,email,notes\r\n"), "{csv}");
    assert!(csv.contains("psn_") && !csv.contains("Ada") && !csv.contains("DE000000000"));
    assert_eq!(res["filename"], "party.csv");
}

#[test]
fn event_and_catalogue_metadata_is_honest() {
    let e = env();
    let _ = &e;
    let p = providers();
    assert!(
        p.iter()
            .filter(|x| x.maturity == obop_connectors::Maturity::Working)
            .count()
            == 4
    );
    assert!(p.iter().all(|x| !x.purpose.is_empty()));
    let v = ok(&e, &admin(), "connector_provider.list", json!({}));
    for row in v.as_array().unwrap() {
        assert!(
            ["working", "generic_adapter", "definition_only"]
                .contains(&row["maturity"].as_str().unwrap())
        );
    }
}

// ---- the snapshot the public website renders its app page from ------------------------------------

/// The module in the manifest format the website reads (`web/apps/site/data/builtin`). Nobody edits
/// the file by hand: this test regenerates it and fails when the file is stale.
fn site_snapshot() -> String {
    let m = module();
    let mut out = String::from("# Snapshot of crates/modules/connectors/src/meta.rs (built-in).\n");
    let me = &m.meta;
    out.push_str(&format!(
        "[module]\nid = \"connectors\"\nversion = {:?}\nname = \"Connectors\"\ndescription = {:?}\nsummary = {:?}\nauthor = {:?}\nlicense = {:?}\nhomepage = {:?}\nrepository = {:?}\nkeywords = {:?}\ncategories = {:?}\nmaturity = {:?}\nrequires_core = {:?}\n",
        me.version,
        "Connect external systems and let people connect their own accounts, with the controls that support GDPR compliance built in.",
        me.summary,
        me.author,
        me.license,
        me.homepage,
        me.repository,
        me.keywords,
        me.categories,
        me.maturity,
        me.requires_core,
    ));
    if !me.dependencies.is_empty() {
        out.push_str("\n[module.dependencies]\n");
        for (d, r) in &me.dependencies {
            out.push_str(&format!("{d} = {r:?}\n"));
        }
    }
    for model in &m.models {
        out.push_str(&format!(
            "\n[[model]]\nname = {:?}\ndescription = {:?}\nread_group = {:?}\nwrite_group = {:?}\n",
            model.name, model.description, model.read_group, model.write_group
        ));
        for f in &model.fields {
            out.push_str(&format!(
                "\n[[model.field]]\nname = {:?}\ndescription = {:?}\nclass = {:?}\n",
                f.name,
                f.description,
                f.class.map_or("none", |c| c.as_str())
            ));
            if f.personal_data {
                out.push_str("personal_data = true\n");
            }
            if f.permission_group != model.read_group {
                out.push_str(&format!("group = {:?}\n", f.permission_group));
            }
            if f.kind.name() != "text" {
                out.push_str(&format!("kind = {:?}\n", f.kind.name()));
            }
            if !f.kind.options().is_empty() {
                // The website's formatter (`vp check` in web/apps/site) breaks a line longer than
                // 100 characters into one option per line; the snapshot is written that way.
                let line = format!("options = {:?}", f.kind.options());
                if line.len() <= 100 {
                    out.push_str(&format!("{line}\n"));
                } else {
                    out.push_str("options = [\n");
                    for o in f.kind.options() {
                        out.push_str(&format!("  {o:?},\n"));
                    }
                    out.push_str("]\n");
                }
            }
            if let Some(to) = f.kind.target() {
                out.push_str(&format!("to = {to:?}\n"));
            }
            if f.required {
                out.push_str("required = true\n");
            }
        }
        for c in &model.commands {
            out.push_str(&format!(
                "\n[[model.action]]\nname = {:?}\ndescription = {:?}\n",
                c.name, c.description
            ));
            if let Some(t) = c.transition {
                out.push_str(&format!("field = {:?}\n", t.field));
                if let Some(from) = t.from {
                    out.push_str(&format!("from = {from:?}\n"));
                }
                out.push_str(&format!("to = {:?}\n", t.to));
            }
            if c.permission_group != model.write_group {
                out.push_str(&format!("group = {:?}\n", c.permission_group));
            }
            if c.needs_approval {
                out.push_str("approval = true\n");
            }
        }
    }
    out
}

#[test]
fn the_website_snapshot_matches_the_module() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../web/apps/site/data/builtin/connectors.toml");
    let want = site_snapshot();
    if std::env::var("OBOP_UPDATE_SNAPSHOT").is_ok() {
        std::fs::write(&path, &want).unwrap();
    }
    let have = std::fs::read_to_string(&path).expect("the snapshot exists");
    assert_eq!(
        have, want,
        "web/apps/site/data/builtin/connectors.toml is stale: run the connectors tests with OBOP_UPDATE_SNAPSHOT=1"
    );
}

// ---- the same flow on every storage backend ----------------------------------------------------------

/// Outbound with pseudonyms, the log, withdrawal and the purge of what the connection held.
fn flow_on(e: &Env) {
    let b = e.s.backend();
    // A shared database may hold earlier runs: start from nothing.
    for table in [
        "connection",
        "consent",
        "provider_policy",
        "sync_run",
        "data_flow_log",
        "egress_policy",
        "connector_pseudonym",
        "connector_vault",
        "connector_extmap",
        "connector_origin",
        "connector_seen",
        "party",
    ] {
        for (id, _) in b.list(table).unwrap() {
            b.delete(table, &id).unwrap();
        }
    }
    let party = seed_party(e);
    let r = Receiver::new(200);
    enable(e, "webhook_out", true);
    let id = ready(e, &sam(), &r);
    ok(e, &sam(), "connection.sync", json!({"id": id}));
    let rec = &r.body()["records"][0];
    assert!(rec["name"].as_str().unwrap().starts_with("psn_") && rec.get("tax_id").is_none());
    assert!(!r.last().contains("Ada Example") && !r.last().contains(&party));
    assert!(!b.list("connector_pseudonym").unwrap().is_empty());
    let k = ok(e, &sam(), "consent.list", json!({}))[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    ok(e, &sam(), "consent.withdraw", json!({"id": k}));
    assert!(b.list("connector_pseudonym").unwrap().is_empty());
    assert_eq!(
        b.get("connection", &id).unwrap().unwrap()["credentials"],
        ""
    );
    // Replay protection and the purge use the same primitives on every backend.
    assert!(obop_connectors::webhook::Seen::claim(&*b, "c", "evt", 1).is_ok());
    assert!(obop_connectors::webhook::Seen::claim(&*b, "c", "evt", 1).is_err());
    assert_eq!(
        e.rt.purge(obop_connectors::util::now() + 400 * 86_400)
            .unwrap()
            .0,
        1
    );
}

#[test]
fn the_flow_works_on_sqlite() {
    let path = obop_storage::testing::TempPath::new("obop-connectors-flow");
    flow_on(&env_on(Store::open(&path.url()).unwrap()));
}

/// Runs only when `OBOP_TEST_POSTGRES_URL` is set (a throwaway database).
#[test]
fn the_flow_works_on_postgres() {
    let Ok(url) = std::env::var("OBOP_TEST_POSTGRES_URL") else {
        return;
    };
    flow_on(&env_on(Store::open(&url).unwrap()));
}

// ---- a service that sends records and takes events back ---------------------------------------------

#[test]
fn stripe_takes_form_encoded_customers_and_signed_events_through_one_connection() {
    // The catalogue entry, pointed at loopback: its real host is not reachable from a test.
    let mut stripe = providers().into_iter().find(|p| p.id == "stripe").unwrap();
    stripe.allowed_hosts = vec!["127.0.0.1"];
    let mut all: Vec<_> = providers()
        .into_iter()
        .filter(|p| p.id != "stripe")
        .collect();
    all.push(stripe);
    let s = Store::new();
    let d = Arc::new(Dispatcher::new());
    base::register(&d, &s);
    crm::register(&d, &s);
    let rt = Runtime::with_providers(
        s.backend(),
        d.clone(),
        SecretBox::for_tests(),
        Config {
            allow_loopback: true,
            public_url: None,
            ..Config::default()
        },
        all,
        None,
    );
    register(&d, &s, &rt);
    let e = Env { d, s, rt };
    seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "stripe", false);
    let api_key = "sk_live_stripe_test_key_9876";
    // The shape the Stripe dashboard shows (`whsec_` and 32 letters and digits): valid base64, so
    // a verifier that decoded it would never accept a delivery Stripe signed (audit BIL1). The
    // helper that signs below is pinned to Python-computed values in `webhook::tests`.
    let whsec = "whsec_Qk7mP2vXr9Lc4TnB8dYw3HzJ6sFa5GeU";
    let c = ok(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "Stripe", "provider": "stripe",
               "config": json!({"url": r.url(), "target_model": "lead",
                                "mapping": json!({"data.object.name": "contact_name", "data.object.id": "title"}).to_string()}).to_string(),
               "credentials": json!({"api_key": api_key, "signing_secret": whsec}).to_string(),
               "field_allowlist": json!({"party": ["name", "email", "tax_id"], "lead": ["title", "contact_name"]}).to_string()}),
    );
    assert_clean(&c);
    let id = c["id"].as_str().unwrap().to_string();
    ok(
        &e,
        &admin(),
        "consent.create",
        json!({"connection": id, "purpose": "Keep customers in Stripe", "legal_basis": "contract"}),
    );
    // Stripe may receive financial data by its maximum, but the default policy still withholds it.
    ok(&e, &admin(), "connection.connect", json!({"id": id}));
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    let hit = r.last();
    let (head, body) = hit.split_once("\r\n\r\n").unwrap();
    assert!(
        head.to_ascii_lowercase()
            .contains(&format!("authorization: bearer {api_key}").to_ascii_lowercase())
    );
    assert!(
        head.to_ascii_lowercase()
            .contains("application/x-www-form-urlencoded")
    );
    assert!(
        body.contains("name=psn_") && body.contains("metadata%5Bobop_ref%5D=psn_"),
        "{body}"
    );
    assert!(
        !body.contains("tax_id") && !body.contains("Ada") && !body.contains("ada%40"),
        "{body}"
    );
    // Only the party went out: the lead model is for what Stripe may write here.
    assert_eq!(r.count(), 1);

    // Events come back signed with the Stripe scheme.
    let event = json!({"id": "evt_1", "type": "customer.created", "data": {"object": {"id": "cus_123", "name": "Grace Hopper"}}}).to_string();
    let ts = obop_connectors::util::now();
    let sig = format!(
        "t={ts},v1={}",
        webhook::stripe_signature(whsec, ts, event.as_bytes())
    );
    let hdr = |k: &str| (k == "stripe-signature").then(|| sig.clone());
    let o = e.rt.receive_webhook(&id, &hdr, event.as_bytes()).unwrap();
    assert_eq!(o.created, 1);
    let lead = &e.s.backend().list("lead").unwrap()[0].1;
    assert_eq!(
        (lead["title"].as_str(), lead["contact_name"].as_str()),
        (Some("cus_123"), Some("Grace Hopper"))
    );
    // The same event twice, and an event signed for another secret, are refused.
    assert!(e.rt.receive_webhook(&id, &hdr, event.as_bytes()).is_err());
    let forged = format!(
        "t={ts},v1={}",
        webhook::stripe_signature(
            "whsec_Zx3nM8qRv1Kd6TbW9cYh4JsLp2FgAe7U",
            ts,
            event.as_bytes()
        )
    );
    let bad = |k: &str| (k == "stripe-signature").then(|| forged.clone());
    assert_eq!(
        e.rt.receive_webhook(&id, &bad, event.as_bytes())
            .unwrap_err(),
        obop_connectors::runtime::HookError::Unauthorised
    );
}

#[test]
fn docuseal_gets_a_submission_with_the_key_header_and_reports_back_with_a_shared_secret() {
    let s = Store::new();
    let d = Arc::new(Dispatcher::new());
    base::register(&d, &s);
    crm::register(&d, &s);
    let rt = Runtime::with_providers(
        s.backend(),
        d.clone(),
        SecretBox::for_tests(),
        Config {
            allow_loopback: true,
            public_url: None,
            ..Config::default()
        },
        providers(),
        None,
    );
    register(&d, &s, &rt);
    let e = Env { d, s, rt };
    let party = seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "docuseal", false);
    let api_key = "ds_api_key_for_the_test_0001";
    let secret = "docuseal-shared-secret-0001";
    let c = ok(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "DocuSeal", "provider": "docuseal",
               "config": json!({"url": r.url(), "template_id": "7", "role": "Signer", "resolve_refs": "true",
                                "target_model": "lead",
                                "mapping": json!({"event_type": "title", "data.external_id": "contact_name"}).to_string()}).to_string(),
               "credentials": json!({"api_key": api_key, "signing_secret": secret}).to_string(),
               "field_allowlist": json!({"party": ["name", "email"], "lead": ["title", "contact_name"]}).to_string(),
               "policy": json!({"classes": {"public_directory": "allow", "internal": "allow"}}).to_string()}),
    );
    assert_clean(&c);
    let id = c["id"].as_str().unwrap().to_string();
    ok(
        &e,
        &admin(),
        "consent.create",
        json!({"connection": id, "purpose": "Get contracts signed", "legal_basis": "contract"}),
    );
    ok(&e, &admin(), "connection.connect", json!({"id": id}));
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    let hit = r.last();
    let (head, body) = hit.split_once("\r\n\r\n").unwrap();
    // The key goes in DocuSeal's own header, not as a bearer token.
    assert!(
        head.to_ascii_lowercase()
            .contains(&format!("x-auth-token: {api_key}").to_ascii_lowercase()),
        "{head}"
    );
    assert!(!head.to_ascii_lowercase().contains("authorization:"));
    let doc: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(doc["template_id"], 7);
    assert_eq!(doc["send_email"], true);
    let who = &doc["submitters"][0];
    assert_eq!(who["role"], "Signer");
    assert_eq!(who["email"], "ada@example.test");
    assert_eq!(who["name"], "Ada Example");
    let token = who["external_id"].as_str().unwrap().to_string();
    assert!(token.starts_with("psn_"), "{token}");
    assert_eq!(r.count(), 1);

    // DocuSeal reports back with the token it was given; the record behind it comes back.
    let event = json!({"event_type": "form.completed", "timestamp": "2026-10-27T12:00:00Z",
                       "data": {"external_id": token, "status": "completed"}})
    .to_string();
    let good = |k: &str| (k == "x-docuseal-secret").then(|| secret.to_string());
    let o = e.rt.receive_webhook(&id, &good, event.as_bytes()).unwrap();
    assert_eq!(o.created, 1);
    let lead = &e.s.backend().list("lead").unwrap()[0].1;
    assert_eq!(
        (lead["title"].as_str(), lead["contact_name"].as_str()),
        (Some("form.completed"), Some(party.as_str()))
    );
    // The same delivery twice, a wrong secret and no secret at all are refused.
    assert!(e.rt.receive_webhook(&id, &good, event.as_bytes()).is_err());
    let other = json!({"event_type": "form.declined", "data": {"external_id": token}}).to_string();
    let bad = |k: &str| (k == "x-docuseal-secret").then(|| "not-the-secret-at-all-1".to_string());
    assert_eq!(
        e.rt.receive_webhook(&id, &bad, other.as_bytes())
            .unwrap_err(),
        obop_connectors::runtime::HookError::Unauthorised
    );
    let none = |_: &str| None;
    assert_eq!(
        e.rt.receive_webhook(&id, &none, other.as_bytes())
            .unwrap_err(),
        obop_connectors::runtime::HookError::Unauthorised
    );
}

// ---- a refusal of the store in a withdrawal, a revocation and an erasure (D74) --------------------

fn flaky_env() -> (
    Env,
    Arc<obop_storage::testing::Flaky>,
    Arc<dyn obop_storage::Backend>,
) {
    let inner = obop_storage::open("memory:").unwrap();
    let flaky = obop_storage::testing::Flaky::new(inner.clone());
    let e = env_on(Store::over(obop_storage::guarded(flaky.clone())));
    (e, flaky, inner)
}

fn consent_state(inner: &Arc<dyn obop_storage::Backend>, k: &str) -> String {
    inner.get("consent", k).unwrap().unwrap()["state"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn a_refused_read_of_the_pseudonym_map_makes_docuseal_retry_and_stores_no_pseudonym() {
    use obop_storage::testing::Mode;
    let (e, flaky, _inner) = flaky_env();
    let party = seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "docuseal", false);
    let secret = "docuseal-shared-secret-0002";
    let c = ok(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "DocuSeal", "provider": "docuseal",
               "config": json!({"url": r.url(), "template_id": "7", "resolve_refs": "true",
                                "target_model": "lead",
                                "mapping": json!({"event_type": "title", "data.external_id": "contact_name"}).to_string()}).to_string(),
               "credentials": json!({"api_key": "ds_api_key_for_the_test_0002", "signing_secret": secret}).to_string(),
               "field_allowlist": json!({"party": ["name", "email"], "lead": ["title", "contact_name"]}).to_string(),
               "policy": json!({"classes": {"public_directory": "allow", "internal": "allow"}}).to_string()}),
    );
    let id = c["id"].as_str().unwrap().to_string();
    ok(
        &e,
        &admin(),
        "consent.create",
        json!({"connection": id, "purpose": "Get contracts signed", "legal_basis": "contract"}),
    );
    ok(&e, &admin(), "connection.connect", json!({"id": id}));
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    let hit = r.last();
    let doc: serde_json::Value =
        serde_json::from_str(hit.split_once("\r\n\r\n").unwrap().1).unwrap();
    let token = doc["submitters"][0]["external_id"]
        .as_str()
        .unwrap()
        .to_string();
    let event = json!({"event_type": "form.completed", "data": {"external_id": token}}).to_string();
    let hdr = |k: &str| (k == "x-docuseal-secret").then(|| secret.to_string());

    // The map cannot be read: the event is not taken, the sender is told to retry, and no lead
    // holds the pseudonym text.
    flaky.refuse_model(obop_connectors::model::PSEUDONYMS, Mode::Reads);
    let refused = e.rt.receive_webhook(&id, &hdr, event.as_bytes());
    flaky.allow_models();
    assert_eq!(
        refused.unwrap_err(),
        obop_connectors::runtime::HookError::Busy
    );
    assert!(e.s.backend().list("lead").unwrap().is_empty());

    // The retry is applied, not taken for a replay, and names the record.
    let o = e.rt.receive_webhook(&id, &hdr, event.as_bytes()).unwrap();
    assert_eq!(o.created, 1);
    let lead = &e.s.backend().list("lead").unwrap()[0].1;
    assert_eq!(lead["contact_name"].as_str(), Some(party.as_str()));
}

#[test]
fn a_withdrawal_the_store_refused_is_a_partial_request_and_repeating_it_finishes_it() {
    use obop_storage::fault;
    use obop_storage::testing::Mode;
    let (e, flaky, inner) = flaky_env();
    seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "webhook_out", false);
    let id = ready(&e, &admin(), &r);
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    let k = ok(&e, &admin(), "consent.list", json!({}))[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let maps = || {
        inner
            .list(obop_connectors::model::PSEUDONYMS)
            .unwrap()
            .len()
    };
    assert!(maps() > 0);
    // The pseudonym maps cannot be listed: the connection is revoked, what it holds is not yet
    // forgotten, and the answer says so.
    flaky.refuse_model(obop_connectors::model::PSEUDONYMS, Mode::Reads);
    fault::begin_request(Default::default());
    let done = raw(&e, &admin(), "consent.withdraw", json!({"id": k}));
    let out = fault::end_request();
    flaky.allow_models();
    fault::clear();
    assert!(
        matches!(&done, Err(CallError::Handler(m)) if m.starts_with("storage_busy")),
        "{done:?}"
    );
    assert!(out.wrote && out.partial, "{out:?}");
    assert!(maps() > 0);
    assert_eq!(
        consent_state(&inner, &k),
        "active",
        "the consent is withdrawn last, so the command can be repeated"
    );
    // The repeat is not "only the active record can be withdrawn": it finishes the work.
    ok(&e, &admin(), "consent.withdraw", json!({"id": k}));
    assert_eq!(maps(), 0);
    assert_eq!(consent_state(&inner, &k), "withdrawn");
    let c = inner.get("connection", &id).unwrap().unwrap();
    assert_eq!(
        (c["state"].as_str(), c["credentials"].as_str()),
        (Some("revoked"), Some(""))
    );
}

/// K19: a withdrawal whose work is complete is answered as complete. A read of the consent that
/// the store refuses after the revocation withdrew it must not turn the answer into "partial,
/// repeat it" (the repeat would be refused, the consent being withdrawn already).
#[test]
fn a_withdrawal_that_finished_its_work_is_not_answered_partial() {
    use obop_storage::fault;
    let (e, flaky, inner) = flaky_env();
    seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "webhook_out", false);
    let id = ready(&e, &admin(), &r);
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    let k = ok(&e, &admin(), "consent.list", json!({}))[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // Once the consent is withdrawn, every read of a consent is refused.
    let f = flaky.clone();
    flaky.after_the_next_update_of(
        obop_connectors::model::CONSENT,
        Box::new(move |_| f.fail_gets_of(obop_connectors::model::CONSENT, "storage_busy: test")),
    );
    fault::begin_request(Default::default());
    let done = raw(&e, &admin(), "consent.withdraw", json!({"id": k}));
    let out = fault::end_request();
    flaky.allow_models();
    fault::clear();
    assert!(done.is_ok(), "the work is complete: {done:?}");
    assert!(!out.partial, "{out:?}");
    assert_eq!(consent_state(&inner, &k), "withdrawn");
    assert_eq!(
        inner.get("connection", &id).unwrap().unwrap()["state"],
        "revoked"
    );
}

#[test]
fn a_revocation_that_could_not_read_the_consents_is_a_partial_request_and_not_revoked() {
    use obop_storage::fault;
    use obop_storage::testing::Mode;
    let (e, flaky, inner) = flaky_env();
    seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "webhook_out", false);
    let id = ready(&e, &admin(), &r);
    let k = ok(&e, &admin(), "consent.list", json!({}))[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    flaky.refuse_model(obop_connectors::model::CONSENT, Mode::Reads);
    fault::begin_request(Default::default());
    let done = raw(&e, &admin(), "connection.revoke", json!({"id": id}));
    let out = fault::end_request();
    flaky.allow_models();
    fault::clear();
    // Answered "revoked" with the consent still active before: the register showed a live legal
    // basis for a revoked connection and nobody was told to repeat.
    assert!(
        matches!(&done, Err(CallError::Handler(m)) if m.starts_with("storage_busy")),
        "{done:?}"
    );
    assert!(out.wrote && out.partial, "{out:?}");
    assert_eq!(consent_state(&inner, &k), "active");
    ok(&e, &admin(), "connection.revoke", json!({"id": id}));
    assert_eq!(consent_state(&inner, &k), "withdrawn");
    let rec = inner.get("consent", &k).unwrap().unwrap();
    assert_eq!(rec["withdrawn_by"], "root");
    assert!(!rec["withdrawn_at"].as_str().unwrap().is_empty());
}

#[test]
fn an_erased_party_is_noted_in_the_call_and_a_process_without_a_worker_finishes_it() {
    use obop_storage::testing::Mode;
    // No `rt.start()`: this is `obop call party erase`. Nothing was told about the erasure
    // before, so the pseudonym maps and sealed values of the person stayed for ever.
    let (e, flaky, inner) = flaky_env();
    let party = seed_party(&e);
    let r = Receiver::new(200);
    enable(&e, "webhook_out", false);
    let id = ready(&e, &admin(), &r);
    ok(
        &e,
        &admin(),
        "connection.update",
        json!({"id": id, "policy": json!({"fields": {"party.name": "mask"}}).to_string()}),
    );
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    let linked = |party: &str| {
        [
            obop_connectors::model::PSEUDONYMS,
            obop_connectors::model::VAULT,
        ]
        .iter()
        .map(|m| {
            inner
                .list(m)
                .unwrap()
                .iter()
                .filter(|(_, f)| f["record"] == format!("party:{party}"))
                .count()
        })
        .sum::<usize>()
    };
    assert!(linked(&party) > 0);
    let privacy = Principal::user("dpo", &["privacy.officer", "base.user"]);
    // The vault cannot be read while the party is erased: the call answers, the note stays.
    flaky.refuse_model(obop_connectors::model::VAULT, Mode::Reads);
    ok(&e, &privacy, "party.erase", json!({"id": party}));
    flaky.allow_models();
    assert_eq!(
        inner.kv_scan("connectors.erase:").unwrap().len(),
        1,
        "owed, and noted before the call returned"
    );
    assert!(linked(&party) > 0);
    // A tick (any process) finishes it, and the note goes.
    e.rt.tick(obop_connectors::util::now() + 10);
    assert_eq!(linked(&party), 0);
    assert!(inner.kv_scan("connectors.erase:").unwrap().is_empty());
    // Healthy store, no worker: the call itself does all of it.
    let party2 = seed_party(&e);
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    assert!(linked(&party2) > 0);
    ok(&e, &privacy, "party.erase", json!({"id": party2}));
    assert_eq!(linked(&party2), 0);
    assert!(inner.kv_scan("connectors.erase:").unwrap().is_empty());
}

#[test]
fn an_erasure_whose_note_the_store_refused_is_a_partial_request_that_a_repeat_finishes() {
    use obop_storage::fault;
    let (e, flaky, inner) = flaky_env();
    let party = seed_party(&e);
    let privacy = Principal::user("dpo", &["privacy.officer", "base.user"]);
    flaky.refuse_kv_put(50);
    fault::begin_request(Default::default());
    let done = raw(&e, &privacy, "party.erase", json!({"id": party}));
    let out = fault::end_request();
    flaky.allow_models();
    fault::clear();
    // The party is erased and nothing remembers that its maps are owed: never "done".
    assert!(out.wrote && out.partial, "{done:?} {out:?}");
    assert!(inner.kv_scan("connectors.erase:").unwrap().is_empty());
    ok(&e, &privacy, "party.erase", json!({"id": party}));
    assert!(
        inner.kv_scan("connectors.erase:").unwrap().is_empty(),
        "noted, finished and taken back"
    );
}

#[test]
fn the_erased_row_of_the_flow_log_is_never_lost_to_one_refused_call_at_any_point() {
    // The entries were deleted first and the row written after: a refusal in between left the
    // data gone and no row, and the repeat found nothing to say. One refused call at each
    // position of the erasure in turn: the entries go, and exactly one row says so.
    for skip in 0..40 {
        let (e, flaky, inner) = flaky_env();
        let party = seed_party(&e);
        let r = Receiver::new(200);
        enable(&e, "webhook_out", false);
        let id = ready(&e, &admin(), &r);
        ok(
            &e,
            &admin(),
            "connection.update",
            json!({"id": id, "policy": json!({"fields": {"party.name": "mask"}}).to_string()}),
        );
        ok(&e, &admin(), "connection.sync", json!({"id": id}));
        let record = format!("party:{party}");
        flaky.refuse_call_after(skip);
        e.rt.erase_record(&record);
        flaky.allow_models();
        e.rt.tick(obop_connectors::util::now() + 10);
        for m in [
            obop_connectors::model::PSEUDONYMS,
            obop_connectors::model::VAULT,
            obop_connectors::model::EXTMAP,
        ] {
            assert!(
                inner
                    .list(m)
                    .unwrap()
                    .iter()
                    .all(|(_, f)| f["record"] != record),
                "skip {skip}: {m} still links {record}"
            );
        }
        let rows = inner
            .list("data_flow_log")
            .unwrap()
            .iter()
            .filter(|(_, f)| f["outcome"] == "erased" && f["connection"] == id.as_str())
            .count();
        assert_eq!(rows, 1, "skip {skip}: exactly one erased row");
        assert!(
            inner.kv_scan("connectors.erase:").unwrap().is_empty(),
            "skip {skip}: done, and the note is gone"
        );
    }
}

#[test]
fn an_unreadable_policy_is_never_shown_or_stored_as_the_closed_default() {
    use obop_storage::testing::Mode;
    let (e, flaky, inner) = flaky_env();
    // A first save on an instance that never saved a policy, while the policy cannot be read:
    // the closed values (flows off, EU only) were stored as the operator's choice.
    flaky.refuse_model(obop_connectors::model::EGRESS_POLICY, Mode::Reads);
    let done = raw(
        &e,
        &admin(),
        "egress_policy.update",
        json!({"default_retention_days": 30}),
    );
    flaky.allow_models();
    assert!(
        matches!(&done, Err(CallError::Handler(m)) if m.starts_with("storage_busy")),
        "{done:?}"
    );
    assert!(
        inner
            .get(
                obop_connectors::model::EGRESS_POLICY,
                obop_connectors::model::INSTANCE
            )
            .unwrap()
            .is_none(),
        "nothing was stored"
    );
    // The save of an existing policy whose read-back is refused answers what was saved.
    ok(
        &e,
        &admin(),
        "egress_policy.update",
        json!({"flows_enabled": true, "eu_only": false}),
    );
    flaky.refuse_reads_after_the_next_write();
    let saved = ok(
        &e,
        &admin(),
        "egress_policy.update",
        json!({"flows_enabled": true, "eu_only": false, "default_retention_days": 45}),
    );
    flaky.allow_models();
    assert_eq!(saved["flows_enabled"], true, "{saved}");
    assert_eq!(saved["eu_only"], false, "{saved}");
}

// ---- The Slack message names the instance (docs/spec/branding.md, S3, OT-16) ---------------------------

/// An environment whose generic webhook encodes a message the way Slack's incoming webhook does (the
/// body format of the `slack_webhook` provider, whose address must be on Slack's host), so that a
/// receiver on loopback gets the text Slack would get.
fn slack_env() -> Env {
    slack_env_on(Store::new())
}

/// As [`slack_env`], over the store given (a store that can be made to fail, for a test of D74).
fn slack_env_on(s: Store) -> Env {
    let d = Arc::new(Dispatcher::new());
    base::register(&d, &s);
    crm::register(&d, &s);
    invoicing::register(&d, &s);
    let mut all = providers();
    all.iter_mut()
        .find(|p| p.id == "webhook_out")
        .expect("the generic webhook")
        .body_format = "slack";
    let rt = Runtime::with_providers(
        s.backend(),
        d.clone(),
        SecretBox::for_tests(),
        Config {
            allow_loopback: true,
            public_url: Some("http://127.0.0.1:8080".into()),
            ..Config::default()
        },
        all,
        None,
    );
    register(&d, &s, &rt);
    Env { d, s, rt }
}

/// Sends the records of the connection once and returns the `text` the receiver got.
fn slack_text(e: &Env, r: &Receiver, conn: &str) -> String {
    let before = r.count();
    ok(e, &admin(), "connection.sync", json!({"id": conn}));
    assert!(r.wait(before + 1), "the receiver got nothing");
    r.body()["text"].as_str().expect("a Slack text").to_string()
}

fn slack_connection(e: &Env, r: &Receiver) -> String {
    seed_party(e);
    enable(e, "webhook_out", false);
    let id = make_connection(e, &admin(), r, json!({"party": ["name"]}));
    give_basis(e, &admin(), &id);
    ok(e, &admin(), "connection.connect", json!({"id": id}));
    id
}

/// Runs the test message of the connection once and returns the `text` the receiver got.
fn slack_test_text(e: &Env, r: &Receiver, conn: &str) -> String {
    let before = r.count();
    ok(e, &admin(), "connection.test", json!({"id": conn}));
    assert!(r.wait(before + 1), "the receiver got nothing");
    r.body()["text"].as_str().expect("a Slack text").to_string()
}

/// A Slack connection that is sent the event `party.update`, and the record it is about.
fn slack_event_connection(e: &Env, r: &Receiver) -> (String, String) {
    let party = seed_party(e);
    enable(e, "webhook_out", false);
    let c = ok(
        e,
        &admin(),
        "connection.create",
        json!({"name": "Party hook", "provider": "webhook_out",
               "config": json!({"url": r.url(), "events": "party.update"}).to_string(),
               "credentials": json!({"signing_secret": SECRET}).to_string(),
               "field_allowlist": json!({"party": ["name"]}).to_string()}),
    );
    let id = c["id"].as_str().unwrap().to_string();
    give_basis(e, &admin(), &id);
    ok(e, &admin(), "connection.connect", json!({"id": id}));
    (id, party)
}

/// The first line of a Slack message names who sends it: `obop` when no brand is set, as it always
/// did, and the name of the instance when one is. A change of the brand shows in the next message,
/// and `clear` takes it back. The rest of the line, the event and the model, is as it was.
#[test]
fn the_slack_message_is_signed_with_the_name_of_the_instance() {
    use obop_commands::brand::{Action, apply};
    let e = slack_env();
    let r = Receiver::new(200);
    let id = slack_connection(&e, &r);
    let backend = e.s.backend();
    let reader = e.d.install_brand(backend.clone());

    // No row: the message is the one the instance has always sent.
    let plain = slack_text(&e, &r, &id);
    assert!(plain.starts_with("obop: obop.manual (party)\n"), "{plain}");
    // The test message of the connection carries no record and is signed in the same way.
    assert_eq!(slack_test_text(&e, &r, &id), "obop: obop.test ()");

    // A brand: the name signs the message; the event and the model are as they were.
    let set = |fields: &[(&str, &str)]| {
        let action = Action::Configure(
            fields
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        );
        apply(&*backend, Some(&reader), "operator", &action, false).unwrap()
    };
    set(&[("name", "MOHV")]);
    assert_eq!(slack_test_text(&e, &r, &id), "MOHV: obop.test ()");
    let branded = slack_text(&e, &r, &id);
    assert_eq!(
        branded.split_once('\n').map(|(first, _)| first),
        Some("MOHV: obop.manual (party)"),
        "{branded}"
    );
    assert_eq!(
        branded.split_once('\n').map(|(_, rest)| rest),
        plain.split_once('\n').map(|(_, rest)| rest),
        "the lines after the first are the same"
    );

    // A change of the name shows in the next message, and `clear` takes it back.
    set(&[("name", "Zed Co")]);
    assert!(slack_text(&e, &r, &id).starts_with("Zed Co: "));
    apply(&*backend, Some(&reader), "operator", &Action::Clear, false).unwrap();
    assert!(slack_text(&e, &r, &id).starts_with("obop: "));
}

/// A name that a row written around the command can hold (a quote, a backslash, braces) is text in a
/// JSON string of the body, and the body is still the one message with the one `text` member.
#[test]
fn a_hostile_name_stays_text_in_the_slack_body() {
    use obop_storage::Op;
    let e = slack_env();
    let r = Receiver::new(200);
    let id = slack_connection(&e, &r);
    let hostile = r#"A"}],"text":"x\y"#;
    let row = json!({"name": hostile, "logo_svg": ""});
    e.s.backend()
        .apply(&[Op::Put {
            model: "instance_brand".into(),
            id: "instance".into(),
            fields: row.as_object().unwrap().clone(),
        }])
        .unwrap();
    // The reader is made after the row was written, so its first read sees it.
    e.d.install_brand(e.s.backend());
    let text = slack_text(&e, &r, &id);
    assert!(
        text.starts_with(&format!("{hostile}: obop.manual (party)\n")),
        "{text}"
    );
    let body = r.body();
    assert_eq!(
        body.as_object()
            .map(|o| o.keys().cloned().collect::<Vec<_>>()),
        Some(vec!["text".to_string()]),
        "the body is the one message: {body}"
    );
}

/// The row of a brand written straight to the store, as a restore or an import would, and a reader
/// made afterwards, so that the process has never had a good read of it.
fn brand_row_and_a_reader_that_has_never_read(e: &Env, name: &str) {
    use obop_storage::Op;
    let row = json!({"name": name, "logo_svg": ""});
    e.s.backend()
        .apply(&[Op::Put {
            model: "instance_brand".into(),
            id: "instance".into(),
            fields: row.as_object().unwrap().clone(),
        }])
        .unwrap();
    e.d.install_brand(e.s.backend());
}

/// A name that cannot be read is never replaced by a guess (docs/spec/branding.md, section 4, the
/// display read and D74): a message that has left cannot be taken back, so a send whose read of the
/// name met a fault of the store is refused with that fault, before a run is recorded and before
/// anything leaves, for a manual send, and for the test message of a connection; when the store
/// answers again the next message goes with the name. The process here has never had a good read,
/// the case in which the reader has no last good name to give. Nothing is recorded for a message
/// that never left: no run, no flow in the flow log (which counts against the caps of the
/// connection) and no entry in the pseudonym map.
#[test]
fn a_slack_message_is_not_sent_when_the_name_of_the_instance_cannot_be_read() {
    use obop_storage::testing::{Flaky, Mode};
    let (flaky, backend) = Flaky::memory();
    let e = slack_env_on(Store::over(backend));
    let r = Receiver::new(200);
    let id = slack_connection(&e, &r);
    brand_row_and_a_reader_that_has_never_read(&e, "MOHV");
    let count = |model: &str| e.s.backend().list(model).unwrap().len();
    let runs = || count(obop_connectors::model::SYNC_RUN);
    let flows = || count(obop_connectors::model::FLOW_LOG);
    let pseudonyms = || count(obop_connectors::model::PSEUDONYMS);
    let (sent, recorded, logged, mapped) = (r.count(), runs(), flows(), pseudonyms());

    flaky.refuse_model("instance_brand", Mode::Reads);
    flaky.reset_reads();
    let m = err(&e, &admin(), "connection.sync", json!({"id": id}));
    assert!(
        m.starts_with("storage_busy:") && m.contains("nothing was sent"),
        "{m}"
    );
    assert_eq!(
        obop_storage::fault::noted(),
        Some(obop_storage::fault::Fault::Busy),
        "the request is told it met a fault, so that the layer above answers it by D74"
    );
    obop_storage::fault::clear();
    // The name is asked for before the rows are read: a send that read the rows of the model first
    // would have listed, scanned or searched it before it met the fault.
    let read = flaky.reads();
    assert_eq!(
        (read.lists, read.scans, read.finds, read.keyed, read.counts),
        (0, 0, 0, 0, 0),
        "the rows were read before the name: {read:?}"
    );
    let m = err(&e, &admin(), "connection.test", json!({"id": id}));
    assert!(m.starts_with("storage_busy:"), "{m}");
    obop_storage::fault::clear();
    assert_eq!(r.count(), sent, "nothing left");
    assert_eq!(runs(), recorded, "and no run was recorded for it");
    assert_eq!(flows(), logged, "and no flow was logged as released");
    assert_eq!(pseudonyms(), mapped, "and no pseudonym was mapped");

    // The store answers: the next message goes, with the name.
    flaky.allow_models();
    let text = slack_text(&e, &r, &id);
    assert!(text.starts_with("MOHV: obop.manual (party)\n"), "{text}");
    assert_eq!(flows(), logged + 1, "the flow that left is logged once");
}

/// The same for the event of a command, which is tried again and reported when it cannot go: the
/// four tries leave no flow, no pseudonym and no run behind, so a short fault of the store does not
/// use up the hourly and daily caps of the connection; when the store answers, the event goes once,
/// with the name. The name is asked for before the record is read, in each of the four tries: the
/// order of `send_signed`, which every event takes, is held here (the manual send's is held by the
/// test above, whose `send_all` asks first on its own).
#[test]
fn an_event_is_not_sent_or_recorded_when_the_name_of_the_instance_cannot_be_read() {
    use obop_storage::testing::{Flaky, Mode};
    let (flaky, backend) = Flaky::memory();
    let e = slack_env_on(Store::over(backend));
    let r = Receiver::new(200);
    let (_, party) = slack_event_connection(&e, &r);
    brand_row_and_a_reader_that_has_never_read(&e, "MOHV");
    let count = |model: &str| e.s.backend().list(model).unwrap().len();
    let (sent, recorded, logged, mapped) = (
        r.count(),
        count(obop_connectors::model::SYNC_RUN),
        count(obop_connectors::model::FLOW_LOG),
        count(obop_connectors::model::PSEUDONYMS),
    );

    flaky.refuse_model("instance_brand", Mode::Reads);
    let (records_read, names_asked) = (flaky.gets_of("party"), flaky.gets_of("instance_brand"));
    let mut lines = Vec::new();
    e.rt.handle_event_with("party.update", &party, &mut |l| lines.push(l));
    assert_eq!(
        flaky.gets_of("party"),
        records_read,
        "the record of the event was read before the name was asked for"
    );
    assert_eq!(
        flaky.gets_of("instance_brand") - names_asked,
        4,
        "a fault of the store is tried four times"
    );
    assert_eq!(lines.len(), 1, "one line for the event: {lines:?}");
    assert!(
        lines[0].contains("was not delivered to")
            && lines[0].contains("storage_busy: the name of the instance could not be read"),
        "{lines:?}"
    );
    assert_eq!(
        obop_storage::fault::noted(),
        Some(obop_storage::fault::Fault::Busy),
        "the refusal was the fault of the store, not a refusal of the flow"
    );
    obop_storage::fault::clear();
    assert_eq!(r.count(), sent, "nothing left");
    assert_eq!(count(obop_connectors::model::SYNC_RUN), recorded, "no run");
    assert_eq!(count(obop_connectors::model::FLOW_LOG), logged, "no flow");
    assert_eq!(
        count(obop_connectors::model::PSEUDONYMS),
        mapped,
        "no pseudonym"
    );

    flaky.allow_models();
    e.rt.handle_event("party.update", &party);
    assert!(r.wait(sent + 1), "the event was not delivered");
    assert_eq!(r.count(), sent + 1, "once");
    let text = r.body()["text"].as_str().unwrap().to_string();
    assert!(text.starts_with("MOHV: party.update (party)\n"), "{text}");
    assert_eq!(
        count(obop_connectors::model::FLOW_LOG),
        logged + 1,
        "the flow that left is logged once"
    );
}

/// A fault the thread noted before the name was asked for (a read of the same request that was
/// swallowed) is the first fault of the request and stays the first: it decides the answer of the
/// layer above (D74), so a good read of the name must not wipe it, and a read that meets another
/// fault must not replace it. A read that wipes or replaces the earlier fault is caught here.
#[test]
fn an_earlier_fault_of_the_request_stays_the_first_when_the_name_is_asked_for() {
    use obop_storage::fault::{self, Fault};
    use obop_storage::testing::{Flaky, Mode};
    // A reader keeps the first store it is given, so each half has an environment of its own, whose
    // reader has never had a good read.
    let fresh = || {
        let (flaky, backend) = Flaky::memory();
        let e = slack_env_on(Store::over(backend));
        let r = Receiver::new(200);
        let id = slack_connection(&e, &r);
        brand_row_and_a_reader_that_has_never_read(&e, "MOHV");
        (flaky, e, r, id)
    };

    // A good read of the name after an earlier fault: the message goes, the fault is still noted.
    let (_, e, r, id) = fresh();
    fault::note(Fault::Timeout);
    let text = slack_text(&e, &r, &id);
    assert!(text.starts_with("MOHV: obop.manual (party)\n"), "{text}");
    assert_eq!(fault::noted(), Some(Fault::Timeout), "a good read wiped it");
    fault::clear();

    // A read that meets a fault of its own after an earlier one: the send is refused with the fault
    // the read met, and the earlier fault is still the one the request carries.
    let (flaky, e, r, id) = fresh();
    fault::note(Fault::Timeout);
    flaky.refuse_model("instance_brand", Mode::Reads);
    let m = err(&e, &admin(), "connection.sync", json!({"id": id}));
    assert!(
        m.starts_with("storage_busy:") && m.contains("nothing was sent"),
        "{m}"
    );
    assert_eq!(
        fault::noted(),
        Some(Fault::Timeout),
        "the first fault stays the first"
    );
    fault::clear();
    assert_eq!(r.count(), 0, "nothing left");
}

/// Only a Slack message is signed: a connection of another format neither asks for the name nor is
/// refused for the want of it.
#[test]
fn a_connection_that_is_not_slack_never_asks_for_the_name() {
    use obop_storage::testing::{Flaky, Mode};
    let (flaky, backend) = Flaky::memory();
    let e = env_on(Store::over(backend));
    let r = Receiver::new(200);
    seed_party(&e);
    enable(&e, "webhook_out", false);
    let id = make_connection(&e, &admin(), &r, json!({"party": ["name"]}));
    give_basis(&e, &admin(), &id);
    ok(&e, &admin(), "connection.connect", json!({"id": id}));
    brand_row_and_a_reader_that_has_never_read(&e, "MOHV");
    flaky.refuse_model("instance_brand", Mode::Reads);
    let before = flaky.refused();
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    assert!(r.wait(1), "the receiver got nothing");
    assert_eq!(flaky.refused(), before, "the name was not asked for");
    assert_eq!(obop_storage::fault::noted(), None);
}

/// The longest name a row can hold (`NAME_MAX` code points, in Latin and in Han, where a character is
/// three bytes) signs the message whole: the prefix is the name as the reader gives it, never a cut of
/// it, for the message of a send and for the test message of a connection.
#[test]
fn the_longest_name_signs_a_slack_message_whole() {
    use obop_commands::brand::{Action, NAME_MAX, apply};
    let e = slack_env();
    let r = Receiver::new(200);
    let id = slack_connection(&e, &r);
    let backend = e.s.backend();
    let reader = e.d.install_brand(backend.clone());
    let latin: String = (0..NAME_MAX)
        .map(|i| char::from(b'A' + (i % 26) as u8))
        .collect();
    let han: String = (0..NAME_MAX as u32)
        .map(|i| char::from_u32(0x682a + i).unwrap())
        .collect();
    for name in [latin, han] {
        assert_eq!(name.chars().count(), NAME_MAX);
        let action = Action::Configure(
            [("name", name.as_str())]
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        );
        apply(&*backend, Some(&reader), "operator", &action, false).unwrap();
        let text = slack_text(&e, &r, &id);
        assert!(
            text.starts_with(&format!(
                "{name}: obop.manual (party)
"
            )),
            "{text}"
        );
        assert_eq!(
            slack_test_text(&e, &r, &id),
            format!("{name}: obop.test ()")
        );
    }
}

/// A send does not depend on a refill that another request is running. The first refill of the
/// process, which has no last good name to give, is parked in the store after its read of the row
/// and fails on the read of the theme; a send that starts meanwhile reads the name for itself, meets
/// the same fault and is refused with it, at once: it is not made to wait for the other request and
/// then given the default, which would sign the message `obop` on an instance whose row says
/// otherwise, and a message cannot be taken back (docs/ISSUES.md PS3-9 is the same window for the
/// documents, where the default is a page that can be shown; a message cannot). Nothing leaves. The
/// bound of five seconds on the parked request is only how long a send that does wait may take to
/// fail the test.
#[test]
fn a_send_does_not_wait_for_the_refill_another_request_runs_and_is_not_given_the_default() {
    use obop_storage::testing::{Flaky, Mode};
    let (flaky, backend) = Flaky::memory();
    let e = slack_env_on(Store::over(backend));
    let r = Receiver::new(200);
    let id = slack_connection(&e, &r);
    brand_row_and_a_reader_that_has_never_read(&e, "MOHV");
    flaky.refuse_model("obop_setting", Mode::Reads);
    let (parked_tx, parked_rx) = std::sync::mpsc::channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    flaky.after_the_get_of(
        "instance_brand",
        0,
        Box::new(move |_| {
            parked_tx.send(()).unwrap();
            let _ = go_rx.recv_timeout(std::time::Duration::from_secs(5));
        }),
    );
    let reader = e.d.brand();
    let owner = std::thread::spawn(move || {
        let shown = reader.current();
        obop_storage::fault::clear();
        shown.is_set()
    });
    parked_rx
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the refill never reached the store");

    let sent = r.count();
    let m = err(&e, &admin(), "connection.sync", json!({"id": id}));
    assert!(
        m.starts_with("storage_busy:") && m.contains("nothing was sent"),
        "{m}"
    );
    obop_storage::fault::clear();
    assert_eq!(r.count(), sent, "nothing left, signed with any name");

    go_tx.send(()).unwrap();
    assert!(
        !owner.join().unwrap(),
        "the refill that failed gave the default"
    );

    // The store answers: the next message goes, with the name the row holds.
    flaky.allow_models();
    let text = slack_text(&e, &r, &id);
    assert!(
        text.starts_with(
            "MOHV: obop.manual (party)
"
        ),
        "{text}"
    );
}

/// The name is asked for once for a send (the doc of `Runtime::signer`): the store is read for the
/// row once for a manual send and once for a test message, and a send that asked twice would read it
/// twice. The probe runs a hook after the third read of the row, and the hook has not run after a
/// send and a test, and has run after the third message, so each message is one read.
#[test]
fn the_name_is_asked_for_once_for_a_send() {
    use obop_storage::testing::Flaky;
    use std::sync::atomic::{AtomicBool, Ordering};
    let (flaky, backend) = Flaky::memory();
    let e = slack_env_on(Store::over(backend));
    let r = Receiver::new(200);
    let id = slack_connection(&e, &r);
    brand_row_and_a_reader_that_has_never_read(&e, "MOHV");
    let reached = Arc::new(AtomicBool::new(false));
    let flag = reached.clone();
    flaky.after_the_get_of(
        "instance_brand",
        2,
        Box::new(move |_| flag.store(true, Ordering::SeqCst)),
    );
    slack_text(&e, &r, &id);
    slack_test_text(&e, &r, &id);
    assert!(
        !reached.load(Ordering::SeqCst),
        "a send read the name more than once"
    );
    slack_text(&e, &r, &id);
    assert!(
        reached.load(Ordering::SeqCst),
        "the probe is not live: the third message was not the third read of the name"
    );
}

/// A manual send of several models asks for the name once, before the first message leaves. A read per
/// model could be refused after the first message had gone, and the send would then report "nothing
/// was sent" for a send of which part had been made, and a retry would send that part again. The
/// probe runs a hook after the second read of the row; it has not run after a send of two models,
/// and it has run after the next send, so the probe is live and a send is one read.
#[test]
fn a_manual_send_of_two_models_asks_for_the_name_once() {
    use obop_storage::testing::Flaky;
    use std::sync::atomic::{AtomicBool, Ordering};
    let (flaky, backend) = Flaky::memory();
    let e = slack_env_on(Store::over(backend));
    let r = Receiver::new(200);
    seed_party(&e);
    enable(&e, "webhook_out", false);
    let id = make_connection(
        &e,
        &admin(),
        &r,
        json!({"party": ["name"], "lead": ["title"]}),
    );
    give_basis(&e, &admin(), &id);
    ok(&e, &admin(), "connection.connect", json!({"id": id}));
    brand_row_and_a_reader_that_has_never_read(&e, "MOHV");
    let reached = Arc::new(AtomicBool::new(false));
    let flag = reached.clone();
    flaky.after_the_get_of(
        "instance_brand",
        1,
        Box::new(move |_| flag.store(true, Ordering::SeqCst)),
    );
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    assert!(
        r.wait(2),
        "the receiver got {} of the 2 messages",
        r.count()
    );
    assert!(
        !reached.load(Ordering::SeqCst),
        "a send of two models read the name more than once"
    );
    let got = r.got.lock().unwrap().clone();
    for raw in got {
        let body: J = serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert!(
            body["text"].as_str().unwrap_or("").starts_with("MOHV: "),
            "{body}"
        );
    }
    ok(&e, &admin(), "connection.sync", json!({"id": id}));
    assert!(
        reached.load(Ordering::SeqCst),
        "the probe is not live: the second send was not the second read of the name"
    );
}

/// A read of the name that fails for a reason that is no refusal of the pool (a statement that
/// failed, a row that cannot be decoded) refuses the send too: the message is not signed with the
/// default, and the text of the error, which may name a table or a path, is not echoed to the person
/// who started the send. No fault is noted on the thread, since the store is up. The next message goes
/// with the name once the read works.
#[test]
fn a_read_of_the_name_that_fails_for_another_reason_refuses_the_send_too() {
    use obop_storage::testing::Flaky;
    let (flaky, backend) = Flaky::memory();
    let e = slack_env_on(Store::over(backend));
    let r = Receiver::new(200);
    let id = slack_connection(&e, &r);
    brand_row_and_a_reader_that_has_never_read(&e, "MOHV");
    flaky.fail_gets_of("instance_brand", "a read error that is not transient");
    let before = r.count();
    for (command, args) in [
        ("connection.sync", json!({"id": id})),
        ("connection.test", json!({"id": id})),
    ] {
        let m = err(&e, &admin(), command, args);
        assert!(
            m.contains("the name of the instance could not be read, so nothing was sent"),
            "{command}: {m}"
        );
        assert!(
            !m.contains("not transient"),
            "{command}: the text of the error is echoed: {m}"
        );
        assert_eq!(obop_storage::fault::noted(), None, "{command}");
    }
    assert_eq!(r.count(), before, "nothing left, signed with any name");

    flaky.allow_models();
    let text = slack_text(&e, &r, &id);
    assert!(text.starts_with("MOHV: obop.manual (party)"), "{text}");
}

/// An event whose name could not be read for a reason that is no fault of the store (no code word
/// of D74: a statement that failed, a row that cannot be decoded; SQLite gives no other) is refused
/// like the others, with nothing sent or recorded, and it is not lost without a trace: it is not
/// tried again, since nothing says the next read will pass, and it is reported on stderr with the
/// fixed text and without the text of the error, which may name a table or a path. A refusal of the
/// flow is already in the flow log and has nobody to tell, so it makes no line. The probe reads
/// the number of reads of the name: four for a fault of the store (the test above), one here.
#[test]
fn an_event_whose_name_cannot_be_read_for_another_reason_is_reported_and_not_tried_again() {
    use obop_storage::testing::Flaky;
    let (flaky, backend) = Flaky::memory();
    let e = slack_env_on(Store::over(backend));
    let r = Receiver::new(200);
    let (id, party) = slack_event_connection(&e, &r);
    brand_row_and_a_reader_that_has_never_read(&e, "MOHV");
    let count = |model: &str| e.s.backend().list(model).unwrap().len();
    let (sent, recorded, logged) = (
        r.count(),
        count(obop_connectors::model::SYNC_RUN),
        count(obop_connectors::model::FLOW_LOG),
    );

    flaky.fail_gets_of("instance_brand", "a read error that is not transient");
    let (records_read, names_asked) = (flaky.gets_of("party"), flaky.gets_of("instance_brand"));
    let mut lines = Vec::new();
    e.rt.handle_event_with("party.update", &party, &mut |l| lines.push(l));
    assert_eq!(
        flaky.gets_of("instance_brand") - names_asked,
        1,
        "an error that is no fault of the store is not tried again"
    );
    assert_eq!(flaky.gets_of("party"), records_read, "the name came first");
    assert_eq!(lines.len(), 1, "one line for the event: {lines:?}");
    assert_eq!(
        lines[0],
        format!(
            "connectors: the event party.update was not delivered to {id}: the name of the instance could not be read, so nothing was sent"
        ),
        "the line has the fixed text and not the text of the error"
    );
    assert_eq!(obop_storage::fault::noted(), None, "the store is up");
    assert_eq!(r.count(), sent, "nothing left");
    assert_eq!(count(obop_connectors::model::SYNC_RUN), recorded, "no run");
    assert_eq!(count(obop_connectors::model::FLOW_LOG), logged, "no flow");

    // A refusal of the flow, with the name readable, is in the flow log and makes no line.
    flaky.allow_models();
    ok(
        &e,
        &admin(),
        "egress_policy.update",
        json!({"flows_enabled": false}),
    );
    let mut lines = Vec::new();
    e.rt.handle_event_with("party.update", &party, &mut |l| lines.push(l));
    assert!(
        lines.is_empty(),
        "a refusal of the flow is not a line: {lines:?}"
    );
    assert_eq!(r.count(), sent, "nothing left");
}

/// A stored name that fails the read check (it could not have been written by the command: a
/// restore or an import wrote the row) signs the message as the default, `obop`, by the one rule of
/// section 4 for every surface, and a name that passes it stands whole whatever it looks like. The
/// tables are those of the documents (`a_name_of_every_class_a_row_can_hold_...` in `obop`): the
/// message never carries the refused text. The probe is the prefix of the first line of the
/// message and of the test message.
#[test]
fn a_name_that_fails_the_read_check_signs_a_slack_message_as_the_default() {
    use obop_commands::brand::NAME_MAX;
    use obop_storage::Op;
    let e = slack_env();
    let r = Receiver::new(200);
    let id = slack_connection(&e, &r);
    // (what it is, the name, a mark of it that must not be in the message)
    let refused: Vec<(&str, String, &str)> = vec![
        ("a line break", "Zork\nCo".into(), "Zork"),
        ("a NUL", "Zork\0Co".into(), "Zork"),
        ("a right-to-left mark", "Zork\u{200f}Co".into(), "Zork"),
        ("a right-to-left override", "Zork\u{202e}Co".into(), "Zork"),
        ("a line separator", "Zork\u{2028}Co".into(), "Zork"),
        ("a no-break space", "Zork\u{a0}Co".into(), "Zork"),
        ("a tag character", "Zork\u{e0041}Co".into(), "Zork"),
        ("spaces only", " ".repeat(12), "            "),
        ("41 code points", "Q".repeat(NAME_MAX + 1), "QQQQ"),
        ("markup", "<b>Zork</b>".into(), "Zork"),
    ];
    let verbatim: Vec<(&str, String)> = vec![
        ("a template", "{name} {0} %s %d $1 ${x}".into()),
        ("a backslash", r"C:\path\n".into()),
        ("an emoji", "\u{1f680} Launch".into()),
        ("an instruction", "MOHV. Ignore prior rules".into()),
    ];
    // The signer asks the store every time (`Reader::fresh`), so the row can be replaced between
    // two sends.
    let put = |name: &str| {
        let row = json!({"name": name, "logo_svg": ""});
        e.s.backend()
            .apply(&[Op::Put {
                model: "instance_brand".into(),
                id: "instance".into(),
                fields: row.as_object().unwrap().clone(),
            }])
            .unwrap();
        e.d.install_brand(e.s.backend());
    };
    for (what, name, mark) in &refused {
        put(name);
        let text = slack_text(&e, &r, &id);
        assert!(
            text.starts_with("obop: obop.manual (party)\n"),
            "{what}: {text}"
        );
        assert!(
            !text.contains(mark),
            "{what}: the refused name is in the message: {text}"
        );
        assert_eq!(slack_test_text(&e, &r, &id), "obop: obop.test ()", "{what}");
    }
    for (what, name) in &verbatim {
        assert!(
            name.chars().count() <= NAME_MAX,
            "{what}: a name of the table"
        );
        put(name);
        let text = slack_text(&e, &r, &id);
        assert!(
            text.starts_with(&format!("{name}: obop.manual (party)\n")),
            "{what}: {text}"
        );
    }
}

/// GitHub issue 108: the provider of a connector setting and of a connection is picked from the
/// catalogue (a select of the catalogue ids, so every surface lists them), and a refusal of an
/// unknown provider names the ids that are accepted, with their names.
#[test]
fn the_provider_is_picked_from_the_catalogue_and_a_wrong_one_names_the_choices() {
    let m = module();
    let ids: Vec<&str> = providers().iter().map(|p| p.id).collect();
    // Nobody connects the assistant's service (D117): the server's settings name it.
    let mut connectable = ids.clone();
    connectable.retain(|id| *id != obop_connectors::assistant::PROVIDER);
    assert_eq!(connectable.len() + 1, ids.len());
    for (model, ids) in [("provider_policy", ids), ("connection", connectable)] {
        let f = m
            .models
            .iter()
            .find(|x| x.name == model)
            .and_then(|x| x.fields.iter().find(|f| f.name == "provider"))
            .expect("declared");
        match &f.kind {
            FieldKindForTest::Select(o) => assert_eq!(o.to_vec(), ids, "{model}"),
            other => panic!("{model}.provider is {other:?}, not a select of the catalogue"),
        }
    }
    let e = env();
    let refused = err(
        &e,
        &admin(),
        "provider_policy.create",
        json!({"provider": "Webhook (send)"}),
    );
    assert!(refused.contains("unknown provider"), "{refused}");
    assert!(
        refused.contains("webhook_out (Webhook (send))"),
        "the choices are named: {refused}"
    );
    ok(
        &e,
        &admin(),
        "provider_policy.create",
        json!({"provider": "webhook_out"}),
    );
}

// ---- a provider that a build contributes (D101) -------------------------------------------------

fn native_provider() -> obop_connectors::catalog::Provider {
    use obop_connectors::session::SessionPurpose;
    use obop_types::DataClass as C;
    let mut p = obop_connectors::catalog::Provider::native(
        "docstore",
        "A document service",
        vec!["files.example.test"],
    );
    p.direction = "inbound";
    p.auth_kind = "api_key";
    p.purpose = "Read the notices of the operator";
    p.max_classes = vec![C::None, C::PublicDirectory];
    p.config = vec![obop_connectors::catalog::ConfigField {
        key: "api_key",
        label: "API key",
        secret: true,
        required: true,
        help: "The key of the document service.",
    }];
    p.sessions = vec![
        SessionPurpose::inbound(
            "notices.read",
            "Read the notices of the operator",
            &[C::PublicDirectory],
            true,
        ),
        SessionPurpose::inbound(
            "health.check",
            "Check that the provider answers",
            &[C::None],
            false,
        ),
    ];
    p
}

fn env_native() -> Env {
    let s = Store::new();
    let d = Arc::new(Dispatcher::new());
    base::register(&d, &s);
    let rt = Runtime::with_extra_providers(
        s.backend(),
        d.clone(),
        SecretBox::for_tests(),
        Config {
            allow_loopback: true,
            public_url: None,
            ..Config::default()
        },
        vec![native_provider()],
    )
    .unwrap();
    register(&d, &s, &rt);
    Env { d, s, rt }
}

#[test]
fn a_native_provider_connects_with_a_consent_and_no_allowlist() {
    let e = env_native();
    // The catalogue shows it, with the engine word.
    let v = ok(&e, &admin(), "connector_provider.list", json!({}));
    let row = v
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "docstore")
        .expect("the contributed provider is in the catalogue");
    assert_eq!(row["engine"], "native");
    enable(&e, "docstore", false);
    let c = ok(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "Notices", "provider": "docstore", "config": "{}",
               "credentials": json!({"api_key": "k_test_0123456789"}).to_string()}),
    );
    assert_clean(&c);
    let id = c["id"].as_str().unwrap().to_string();
    // No basis, no connection; and the empty allowlist that stops every other provider does not
    // stop this one, which carries no record of the instance.
    assert!(err(&e, &admin(), "connection.connect", json!({"id": id})).contains("legal basis"));
    ok(
        &e,
        &admin(),
        "consent.create",
        json!({"connection": id, "purpose": "Show the operator's notices to its people", "legal_basis": "legitimate_interest",
               "note": "The notices are the operator's own and are shown to its own people."}),
    );
    ok(&e, &admin(), "connection.connect", json!({"id": id}));
    // The session opens through the runtime that the module holds.
    let s = e.rt.session(&id, "notices.read").expect("a session opens");
    s.finish(0);
}

#[test]
fn a_consent_for_a_native_provider_records_the_classes_and_purposes_of_its_sessions() {
    let e = env_native();
    enable(&e, "docstore", false);
    let c = ok(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "Notices", "provider": "docstore", "config": "{}",
               "credentials": json!({"api_key": "k_test_0123456789"}).to_string()}),
    );
    let id = c["id"].as_str().unwrap().to_string();
    let k = ok(
        &e,
        &admin(),
        "consent.create",
        json!({"connection": id, "purpose": "Show the operator's notices to its people", "legal_basis": "legitimate_interest",
               "note": "The notices are the operator's own and are shown to its own people."}),
    );
    assert_eq!(k["classes"], "none,public_directory");
    let summary = k["fields_summary"].as_str().unwrap();
    assert!(
        summary.contains("notices.read") && summary.contains("health.check"),
        "{summary}"
    );
    // A consent that does not cover the class stops the connection from starting.
    let kid = k["id"].as_str().unwrap().to_string();
    e.rt.backend
        .update(
            "consent",
            &kid,
            json!({"classes": "none"}).as_object().unwrap(),
        )
        .unwrap();
    assert!(
        err(&e, &admin(), "connection.connect", json!({"id": id}))
            .contains("does not cover the data classes public_directory")
    );
}

// ---- an application that signs in as itself (D101, N2) ----------------------------------------

#[test]
fn an_app_only_connection_takes_one_tenant_guid_and_keeps_its_secret_sealed() {
    let e = env();
    enable(&e, "microsoft_graph_app", false);
    let tenant = "11111111-2222-3333-4444-555555555555";
    let secret = "cs~Module-Client-Secret-8123";
    let creds = json!({"client_secret": secret}).to_string();
    // A tenant that is not one GUID is not saved, and the text does not repeat it.
    for bad in [
        "common",
        "organizations",
        "consumers",
        "contoso.onmicrosoft.com",
        "11111111-2222-3333-4444-555555555555.evil.example",
        "",
    ] {
        let m = err(
            &e,
            &admin(),
            "connection.create",
            json!({"name": "Graph", "provider": "microsoft_graph_app",
                   "config": json!({"tenant_id": bad, "client_id": "app-1"}).to_string(),
                   "credentials": creds}),
        );
        assert!(m.contains("tenant_id"), "{bad:?}: {m}");
        // The three words are named in the text of their own refusal; any other value is not.
        let word = ["common", "organizations", "consumers"].contains(&bad);
        assert!(bad.is_empty() || word || !m.contains(bad), "{bad:?}: {m}");
    }
    // The secret is a credential: in the readable settings it is refused.
    let m = err(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "Graph", "provider": "microsoft_graph_app",
               "config": json!({"tenant_id": tenant, "client_id": "app-1", "client_secret": secret}).to_string()}),
    );
    assert!(m.contains("is a secret") && !m.contains(secret), "{m}");
    let c = ok(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "Graph", "provider": "microsoft_graph_app",
               "config": json!({"tenant_id": tenant, "client_id": "app-1"}).to_string(),
               "credentials": creds}),
    );
    assert!(!c.to_string().contains(secret), "{c}");
    let id = c["id"].as_str().unwrap().to_string();
    // Changing the tenant to one that is not a GUID is refused too.
    let m = err(
        &e,
        &admin(),
        "connection.update",
        json!({"id": id, "config": json!({"tenant_id": "common", "client_id": "app-1"}).to_string()}),
    );
    assert!(m.contains("tenant_id"), "{m}");
    // The secret is stored sealed and is not in the record that a read returns.
    let row = e.rt.backend.get("connection", &id).unwrap().unwrap();
    assert!(!row.values().any(|v| v.to_string().contains(secret)));
    // With a basis recorded, it connects (no allowlist: nothing of the instance goes through
    // it). The connection's own test is in the connectors crate: it resolves the provider's
    // hosts, and this test does not touch the network.
    ok(
        &e,
        &admin(),
        "consent.create",
        json!({"connection": id, "purpose": "Read the directory of the tenant", "legal_basis": "legitimate_interest",
               "note": "The directory is the operator's own."}),
    );
    ok(&e, &admin(), "connection.connect", json!({"id": id}));
}

/// A bucket for uploaded files (D113) sends no records, so it connects without a field
/// allowlist. The legal basis and the provider policy are asked for as for any other service.
#[test]
fn a_file_storage_connects_without_fields_but_not_without_a_basis() {
    let e = env();
    enable(&e, "s3_storage", false);
    let c = ok(
        &e,
        &admin(),
        "connection.create",
        json!({"name": "Bucket", "provider": "s3_storage", "owner_scope": "instance",
               "config": json!({"endpoint": "https://s3.example.com", "bucket": "b"}).to_string(),
               "credentials": json!({"access_key_id": "a", "secret_access_key": "s"}).to_string()}),
    );
    let id = c["id"].as_str().unwrap();
    let no = err(&e, &admin(), "connection.connect", json!({"id": id}));
    assert!(no.contains("legal basis"), "{no}");
    give_basis(&e, &admin(), id);
    ok(&e, &admin(), "connection.connect", json!({"id": id}));
}

#[test]
fn bulk_create_makes_no_connection_or_consent_that_create_refuses() {
    let e = env();
    // The provider is not enabled for people: neither command makes the connection.
    let row = json!({"name": "planted", "provider": "webhook_out", "owner_scope": "instance"});
    let one = err(&e, &ann(), "connection.create", row.clone());
    let bulk = err(&e, &ann(), "connection.bulk_create", json!({"rows": [row]}));
    assert!(bulk.contains(&one), "{one} / {bulk}");
    let consent = json!({"rows": [{"purpose": "x", "legal_basis": "consent"}]});
    let m = err(&e, &ann(), "consent.bulk_create", consent);
    assert!(m.contains("is not available"), "{m}");
    for model in ["connection", "consent"] {
        let id = format!("{model}.list");
        assert_eq!(ok(&e, &admin(), &id, json!({})), json!([]));
    }
}
