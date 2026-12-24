//! Tests of provider sessions (D101, N1). They run against a local counterpart on a loopback
//! address and an in-memory store; the PostgreSQL pool check is `tests/session_pg.rs`.

use super::*;
use crate::catalog::{Provider, validate_contributed, with_contributed};
use crate::model::*;
use crate::net::{Client, ClientConfig, testserver};
use crate::runtime::Config;
use crate::secretbox::SecretBox;
use obop_commands::Dispatcher;
use obop_storage::Backend;
use obop_storage::testing::{Flaky, Mode};
use obop_types::DataClass as C;
use serde_json::{Value as J, json};
use std::sync::Mutex;

const SECRET: &str = "sk_live_NEVERSHOWTHIS_12345";

fn put(b: &Arc<dyn Backend>, model: &str, id: &str, v: J) {
    b.insert(model, id, v.as_object().unwrap()).unwrap();
}

fn provider() -> Provider {
    let mut p = Provider::native("acme", "Acme", vec!["127.0.0.1"]);
    p.direction = "both";
    p.auth_kind = "api_key";
    p.max_classes = vec![C::None, C::PublicDirectory, C::Internal];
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
        SessionPurpose::outbound("ping.send", "Tell the provider that the instance is up"),
    ];
    p
}

struct Rig {
    rt: Arc<Runtime>,
    b: Arc<dyn Backend>,
    flaky: Arc<Flaky>,
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

fn rig_with(p: Provider, reply: impl Fn(&str) -> String + Send + Sync + 'static) -> Rig {
    rig_full(|_| p, json!({"api_key": SECRET}), reply)
}

/// A rig whose provider is made once the port of the counterpart is known, and whose connection
/// holds `creds`.
fn rig_full(
    make: impl FnOnce(u16) -> Provider,
    creds: J,
    reply: impl Fn(&str) -> String + Send + Sync + 'static,
) -> Rig {
    let (flaky, b) = Flaky::memory();
    let srv = testserver::serve(reply);
    let p = make(srv.port);
    let rt = Runtime::with_providers(
        b.clone(),
        Arc::new(Dispatcher::new()),
        SecretBox::for_tests(),
        Config {
            public_url: Some("https://obop.example".into()),
            allow_loopback: true,
            ..Config::default()
        },
        vec![p],
        None,
    );
    let sealed = rt.seal_credentials(creds.as_object().unwrap());
    put(
        &b,
        CONNECTION,
        "c1",
        json!({
            "name": "Acme", "provider": "acme", "state": "connected",
            "owner_scope": "instance", "owner_user": "root", "owner_groups": "",
            "config": "{}", "credentials": sealed, "oauth_tokens": "", "policy": "",
        }),
    );
    put(
        &b,
        CONSENT,
        "k1",
        json!({"connection": "c1", "state": "active", "classes": "public_directory,internal"}),
    );
    put(
        &b,
        PROVIDER_POLICY,
        "pp",
        json!({"provider": "acme", "enabled": true, "dpa_recorded": true}),
    );
    Rig {
        rt,
        b,
        flaky,
        port: srv.port,
        seen: srv.requests,
    }
}

fn rig() -> Rig {
    rig_with(provider(), |_| testserver::ok("{\"value\":[]}"))
}

impl Rig {
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn open(&self, purpose: &str) -> Result<Session, SessionError> {
        self.rt.session("c1", purpose)
    }

    fn requests(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    fn logs(&self) -> Vec<Fields> {
        let mut v: Vec<(String, Fields)> = self.b.list(FLOW_LOG).unwrap();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v.into_iter().map(|x| x.1).collect()
    }

    fn runs(&self) -> Vec<Fields> {
        self.b
            .list(SYNC_RUN)
            .unwrap()
            .into_iter()
            .map(|x| x.1)
            .collect()
    }

    fn set(&self, model: &str, id: &str, v: J) {
        self.b.update(model, id, v.as_object().unwrap()).unwrap();
    }

    fn refused_with(&self, purpose: &str) -> Refusal {
        match self.open(purpose) {
            Err(SessionError::Refused(r)) => r,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
}

use obop_storage::Fields;

fn answer(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n{body}",
        body.len()
    )
}

// ---- opening ------------------------------------------------------------------------------

#[test]
fn a_session_opens_when_every_gate_holds_and_leaves_one_log_row_and_one_run() {
    let r = rig();
    let mut s = r.open("notices.read").unwrap();
    assert_eq!((s.connection(), s.purpose()), ("c1", "notices.read"));
    // Written before the first call.
    assert_eq!(r.logs().len(), 1);
    assert_eq!(r.runs().len(), 1);
    assert_eq!(r.requests(), 0);
    s.call(CallRequest::get(r.url("/notices"))).unwrap();
    s.call(CallRequest::get(r.url("/notices?page=2"))).unwrap();
    s.finish(2);
    let logs = r.logs();
    assert_eq!(logs.len(), 1, "one row per session, not per call");
    let log = &logs[0];
    assert_eq!(str_of(log, "connection"), "c1");
    assert_eq!(str_of(log, "direction"), "inbound");
    assert_eq!(str_of(log, "model"), "session:notices.read");
    assert_eq!(str_of(log, "outcome"), "released");
    assert_eq!(str_of(log, "masking_mode"), "session");
    // No payload, no URL, no field: nothing of what was called is in the row.
    assert_eq!(str_of(log, "payload_hash"), "");
    let text = serde_json::to_string(log).unwrap();
    assert!(!text.contains("127.0.0.1") && !text.contains("page=2"));
    let runs = r.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(str_of(&runs[0], "kind"), "session");
    assert_eq!(str_of(&runs[0], "status"), "succeeded");
    assert_eq!(runs[0]["records"], 2);
}

#[test]
fn a_session_that_is_dropped_without_a_result_is_a_failed_run() {
    let r = rig();
    drop(r.open("health.check").unwrap());
    let runs = r.runs();
    assert_eq!(str_of(&runs[0], "status"), "failed");
    assert!(str_of(&runs[0], "error_summary").contains("without a result"));
}

#[test]
fn a_session_that_cannot_be_recorded_does_not_start() {
    let r = rig();
    r.flaky.fail_inserts_into(FLOW_LOG, "storage_busy: test");
    assert_eq!(r.refused_with("health.check"), Refusal::StoreBusy);
    assert!(r.runs().is_empty(), "no run without its log row");
    assert_eq!(r.requests(), 0);
}

#[test]
fn a_session_whose_run_cannot_be_recorded_leaves_no_released_log_row() {
    let r = rig();
    r.flaky.fail_inserts_into(SYNC_RUN, "storage_busy: test");
    assert_eq!(r.refused_with("health.check"), Refusal::StoreBusy);
    assert!(
        r.logs().is_empty(),
        "a released row that no session follows would count against the rate cap"
    );
    assert_eq!(r.requests(), 0);
}

#[test]
fn an_unknown_purpose_is_refused_and_logged() {
    let r = rig();
    assert_eq!(
        r.refused_with("anything.else"),
        Refusal::UnknownPurpose("anything.else".into())
    );
    let logs = r.logs();
    assert_eq!(str_of(&logs[0], "outcome"), "refused");
    assert!(str_of(&logs[0], "reason").contains("anything.else"));
    assert!(r.runs().is_empty());
}

#[test]
fn each_gate_refuses_with_its_reason_and_the_refusal_is_logged() {
    // (what is changed, the refusal that follows)
    type Change = Box<dyn Fn(&Rig)>;
    let cases: Vec<(&str, Change, Refusal)> = vec![
        (
            "the master switch",
            Box::new(|r| {
                put(
                    &r.b,
                    EGRESS_POLICY,
                    INSTANCE,
                    json!({"flows_enabled": false}),
                );
            }),
            Refusal::FlowsDisabled,
        ),
        (
            "the provider is not enabled",
            Box::new(|r| r.set(PROVIDER_POLICY, "pp", json!({"enabled": false}))),
            Refusal::ProviderNotEnabled("Acme".into()),
        ),
        (
            "the connection is paused",
            Box::new(|r| r.set(CONNECTION, "c1", json!({"state": "paused"}))),
            Refusal::NotConnected("paused".into()),
        ),
        (
            "the consent is withdrawn",
            Box::new(|r| r.set(CONSENT, "k1", json!({"state": "withdrawn"}))),
            Refusal::ConsentWithdrawn,
        ),
        (
            "the consent does not cover the class",
            Box::new(|r| r.set(CONSENT, "k1", json!({"classes": "internal"}))),
            Refusal::ConsentClasses(vec!["public_directory".into()]),
        ),
        (
            "the agreement is not recorded and the purpose carries personal data",
            Box::new(|r| r.set(PROVIDER_POLICY, "pp", json!({"dpa_recorded": false}))),
            Refusal::NoDpa("Acme".into()),
        ),
        (
            "the instance is EU only and the provider is a verify one",
            Box::new(|r| {
                put(&r.b, EGRESS_POLICY, INSTANCE, json!({"eu_only": true}));
            }),
            Refusal::NotEuAdequate("Acme".into()),
        ),
        (
            "the policy of the connection denies the class",
            Box::new(|r| {
                r.set(
                    CONNECTION,
                    "c1",
                    json!({"policy": "{\"classes\":{\"public_directory\":\"deny\"}}"}),
                );
            }),
            Refusal::ClassDenied(vec!["public_directory".into()]),
        ),
    ];
    for (what, change, want) in cases {
        let r = rig();
        change(&r);
        assert_eq!(r.refused_with("notices.read"), want, "{what}");
        let logs = r.logs();
        assert_eq!(logs.len(), 1, "{what}");
        assert_eq!(str_of(&logs[0], "outcome"), "refused", "{what}");
        assert_eq!(str_of(&logs[0], "reason"), want.to_string(), "{what}");
        assert!(r.runs().is_empty(), "{what}: no run for a refusal");
        assert_eq!(r.requests(), 0, "{what}");
    }
}

#[test]
fn a_purpose_without_personal_data_passes_the_gates_that_only_personal_data_meets() {
    // The agreement and the EU rule are asked of personal data only, as for a record flow.
    let r = rig();
    r.set(PROVIDER_POLICY, "pp", json!({"dpa_recorded": false}));
    put(&r.b, EGRESS_POLICY, INSTANCE, json!({"eu_only": true}));
    r.open("health.check").unwrap().finish(0);
    assert_eq!(
        r.refused_with("notices.read"),
        Refusal::NoDpa("Acme".into())
    );
}

#[test]
fn a_provider_the_instance_knows_as_adequate_may_carry_personal_data_when_the_instance_is_eu_only()
{
    let mut p = provider();
    p.eu_adequate = "yes";
    let r = rig_with(p, |_| testserver::ok("{}"));
    put(&r.b, EGRESS_POLICY, INSTANCE, json!({"eu_only": true}));
    r.open("notices.read").unwrap().finish(0);
}

#[test]
fn a_high_risk_class_needs_the_recorded_acknowledgement_as_for_a_field() {
    let mut p = provider();
    p.max_classes.push(C::ConfidentialHr);
    p.sessions = vec![SessionPurpose::inbound(
        "hr.read",
        "Read the staff list of the operator",
        &[C::ConfidentialHr],
        true,
    )];
    let r = rig_with(p, |_| testserver::ok("{}"));
    r.set(CONSENT, "k1", json!({"classes": "confidential_hr"}));
    assert_eq!(
        r.refused_with("hr.read"),
        Refusal::ClassDenied(vec!["confidential_hr".into()])
    );
    // An override that lets it through still needs the acknowledgement.
    r.set(
        CONNECTION,
        "c1",
        json!({"policy": "{\"classes\":{\"confidential_hr\":\"allow\"}}"}),
    );
    assert!(matches!(r.refused_with("hr.read"), Refusal::ClassDenied(_)));
    let ack = json!({
        "classes": {"confidential_hr": "allow"},
        "acks": [{"class": "confidential_hr", "by": "root", "at": "2026-11-29T10:00:00Z",
                  "text": "Impact assessment 2026-11 covers the staff list."}]
    });
    r.set(CONNECTION, "c1", json!({"policy": ack.to_string()}));
    r.open("hr.read").unwrap().finish(0);
}

#[test]
fn a_class_outside_the_providers_maximum_is_refused_at_the_gate() {
    // The build's registration refuses this (below); a provider made by hand, as a test does,
    // still meets the gate.
    let mut p = provider();
    p.max_classes = vec![C::None];
    let r = rig_with(p, |_| testserver::ok("{}"));
    assert_eq!(
        r.refused_with("notices.read"),
        Refusal::ClassNotAllowed(vec!["public_directory".into()])
    );
}

#[test]
fn an_outbound_session_that_would_carry_personal_data_is_refused_at_the_gate() {
    let mut p = provider();
    p.sessions = vec![{
        let mut s = SessionPurpose::outbound("push.names", "Send the names of the people");
        s.personal_data = true;
        s
    }];
    let r = rig_with(p, |_| testserver::ok("{}"));
    assert_eq!(r.refused_with("push.names"), Refusal::OutboundPersonalData);
}

#[test]
fn the_direction_of_the_provider_decides() {
    let mut p = provider();
    p.direction = "inbound";
    let r = rig_with(p, |_| testserver::ok("{}"));
    assert_eq!(r.refused_with("ping.send"), Refusal::DirectionNotAllowed);
    r.open("health.check").unwrap().finish(0);
}

#[test]
fn a_provider_of_the_catalogue_takes_no_session() {
    let (_, b) = Flaky::memory();
    let rt = Runtime::with_providers(
        b.clone(),
        Arc::new(Dispatcher::new()),
        SecretBox::for_tests(),
        Config::default(),
        crate::catalog::providers(),
        None,
    );
    put(
        &b,
        CONNECTION,
        "c9",
        json!({"name": "H", "provider": "webhook_out", "state": "connected"}),
    );
    match rt.session("c9", "anything") {
        Err(SessionError::Refused(Refusal::UnknownPurpose(_))) => {}
        other => panic!("{other:?}"),
    }
    let p = crate::catalog::provider("webhook_out").unwrap();
    let conn = Connection::load(&*b, "c9").unwrap();
    let purpose = SessionPurpose::inbound("x.read", "A purpose of no provider", &[C::None], false);
    assert_eq!(
        rt.egress
            .authorise_session(&conn, &p, &purpose, false, now()),
        Err(Refusal::NotNative("Webhook (send)".into()))
    );
}

#[test]
fn the_rate_cap_counts_sessions_and_the_volume_cap_counts_the_records_they_reported() {
    let r = rig();
    r.set(
        CONNECTION,
        "c1",
        json!({"rate_limit_per_hour": 2, "volume_cap_per_day": 5}),
    );
    r.open("health.check").unwrap().finish(3);
    r.open("health.check").unwrap().finish(3);
    // Two sessions in the hour, and 6 records against a cap of 5: the rate cap is met first
    // only when it is lower; here the order of the checks says which.
    assert_eq!(r.refused_with("health.check"), Refusal::RateLimited(2));
    // A cap clears by itself as the hour or the day moves on: it is retriable, with the length of
    // its window as the delay, and it is not a gate that waits for a person.
    let capped = r.open("health.check").unwrap_err();
    assert_eq!(capped.class(), RetryClass::Retriable);
    assert!(!capped.is_blocked());
    assert_eq!(capped.retry_after(), Some(Duration::from_secs(3600)));
    r.set(CONNECTION, "c1", json!({"rate_limit_per_hour": 100}));
    assert_eq!(r.refused_with("health.check"), Refusal::VolumeCap(5));
    let capped = r.open("health.check").unwrap_err();
    assert_eq!(capped.class(), RetryClass::Retriable);
    assert!(!capped.is_blocked());
    assert_eq!(capped.retry_after(), Some(RETRY_AFTER_CEILING));
    // A refused open writes a row that does not count as a released session.
    r.set(CONNECTION, "c1", json!({"volume_cap_per_day": 100}));
    r.open("health.check").unwrap().finish(0);
}

// ---- hosts --------------------------------------------------------------------------------

fn pinned() -> Provider {
    let mut p = Provider::native("tenanted", "Tenanted", vec!["login.example.test"]);
    p.pinned_host = Some(HostPin {
        config_key: "site_host",
        suffixes: vec!["docs.example.test"],
    });
    p
}

fn conn_with(host: &str) -> Connection {
    Connection::from_fields(
        "c",
        json!({"config": json!({"site_host": host}).to_string(), "state": "connected"})
            .as_object()
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn a_host_the_connection_pins_must_be_an_exact_name_below_a_domain_the_provider_names() {
    let p = pinned();
    assert_eq!(
        session_hosts(&conn_with("contoso.docs.example.test"), &p).unwrap(),
        ["login.example.test", "contoso.docs.example.test"]
    );
    // Uppercase is the same name.
    assert!(session_hosts(&conn_with("Contoso.Docs.Example.Test"), &p).is_ok());
    for bad in [
        "evil.example",
        "docs.example.test.evil.example",
        "xdocs.example.test",
        "docs.example.test",
        "*.docs.example.test",
        "a.docs.example.test/path",
        "a@b.docs.example.test",
        "127.0.0.1",
        "a..docs.example.test",
    ] {
        assert!(
            matches!(
                session_hosts(&conn_with(bad), &p),
                Err(Refusal::HostNotPinned(_))
            ),
            "{bad}"
        );
    }
    // No value: the provider's own hosts, when it has some.
    assert_eq!(
        session_hosts(&conn_with(""), &p).unwrap(),
        ["login.example.test"]
    );
    let mut only = pinned();
    only.allowed_hosts.clear();
    assert!(matches!(
        session_hosts(&conn_with(""), &only),
        Err(Refusal::HostNotPinned(_))
    ));
}

#[test]
fn a_request_to_another_host_is_refused_before_anything_is_sent() {
    let r = rig();
    let mut s = r.open("health.check").unwrap();
    for url in [
        "http://localhost/x",
        "https://evil.example/x",
        "http://127.0.0.2/x",
        "https://user:pass@127.0.0.1/x",
    ] {
        let e = s.call(CallRequest::get(url)).unwrap_err();
        assert_eq!(e.class(), RetryClass::Permanent, "{url}: {e}");
        assert!(!e.reason().contains("pass"), "{url}");
    }
    assert_eq!(r.requests(), 0);
}

// ---- the credential ----------------------------------------------------------------------

#[test]
fn the_runtime_adds_the_credential_and_the_module_cannot_set_one() {
    let r = rig();
    let mut s = r.open("notices.read").unwrap();
    s.call(CallRequest::get(r.url("/a"))).unwrap();
    let first = r.seen.lock().unwrap()[0].to_ascii_lowercase();
    assert!(
        first.contains(&format!(
            "authorization: bearer {}",
            SECRET.to_ascii_lowercase()
        )),
        "{first}"
    );
    for name in [
        "Authorization",
        "authorization",
        "Proxy-Authorization",
        "Cookie",
        "Host",
        "Content-Length",
    ] {
        let e = s
            .call(CallRequest::get(r.url("/b")).header(name, "x"))
            .unwrap_err();
        assert_eq!(e.class(), RetryClass::Permanent, "{name}");
    }
    let e = s
        .call(CallRequest::get(r.url("/c")).header("x-ok", "a\r\nx-evil: 1"))
        .unwrap_err();
    assert_eq!(e.class(), RetryClass::Permanent);
    assert_eq!(r.requests(), 1, "nothing else was sent");
}

#[test]
fn the_credential_goes_in_the_header_the_provider_names() {
    let mut p = provider();
    p.api_key_header = "x-api-key";
    let r = rig_with(p, |_| testserver::ok("{}"));
    let mut s = r.open("health.check").unwrap();
    s.call(CallRequest::get(r.url("/a"))).unwrap();
    let req = r.seen.lock().unwrap()[0].to_ascii_lowercase();
    assert!(req.contains(&format!("x-api-key: {}", SECRET.to_ascii_lowercase())));
    assert!(!req.contains("authorization:"));
    // And that header is the session's too.
    let e = s
        .call(CallRequest::get(r.url("/b")).header("X-Api-Key", "mine"))
        .unwrap_err();
    assert_eq!(e.class(), RetryClass::Permanent);
}

#[test]
fn a_connection_without_a_credential_fails_the_call_and_names_none() {
    let r = rig();
    r.set(CONNECTION, "c1", json!({"credentials": ""}));
    let mut s = r.open("health.check").unwrap();
    let e = s.call(CallRequest::get(r.url("/a"))).unwrap_err();
    assert_eq!(e.class(), RetryClass::Permanent);
    assert_eq!(r.requests(), 0);
}

fn echo_the_secret(_: &str) -> String {
    answer(
        "500 Internal Server Error",
        "",
        &format!("{{\"error\":\"bad key {SECRET}\"}}"),
    )
}

/// A provider whose classifier writes the body into the reason, as a careless module could.
fn leaky_classifier(status: u16, _h: &[(String, String)], body: &[u8]) -> Option<Classified> {
    (status >= 500).then(|| Classified {
        class: RetryClass::Retriable,
        reason: format!("the provider said {}", String::from_utf8_lossy(body)),
        retry_after: None,
    })
}

#[test]
fn the_credential_never_appears_in_an_error_a_log_or_a_run_row() {
    let mut p = provider();
    p.classifier = Some(leaky_classifier);
    let r = rig_with(p, echo_the_secret);
    let mut s = r.open("notices.read").unwrap();
    let e = s.call(CallRequest::get(r.url("/a"))).unwrap_err();
    for text in [
        e.to_string(),
        e.reason(),
        format!("{e:?}"),
        format!("{s:?}"),
    ] {
        assert!(!text.contains(SECRET), "{text}");
    }
    assert!(e.reason().contains("[secret]"), "{}", e.reason());
    s.fail(&e);
    let mut all = String::new();
    for model in [FLOW_LOG, SYNC_RUN, CONNECTION, CONSENT] {
        for (_, f) in r.b.list(model).unwrap() {
            all.push_str(&serde_json::to_string(&f).unwrap());
        }
    }
    assert!(!all.contains(SECRET), "a stored row holds the secret");
    // The failed run says what happened, cleaned.
    let run = &r.runs()[0];
    assert_eq!(str_of(run, "status"), "retrying");
    assert!(str_of(run, "error_summary").contains("[secret]"));
}

/// The line of the request that carries the credential, as a server that echoes it back.
fn auth_line(req: &str) -> String {
    req.lines()
        .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
        .unwrap_or("")
        .to_string()
}

#[test]
fn the_base64_of_a_user_name_and_password_never_appears_in_a_reason_a_log_or_a_run_row() {
    use base64::Engine as _;
    let mut p = provider();
    p.auth_kind = "basic";
    p.classifier = Some(leaky_classifier);
    let r = rig_full(
        |_| p,
        json!({"username": "alice_user", "password": "hunter2hunter2"}),
        |req| {
            answer(
                "500 Internal Server Error",
                "",
                &format!("{{\"echo\":\"{}\"}}", auth_line(req)),
            )
        },
    );
    let wire = base64::engine::general_purpose::STANDARD.encode("alice_user:hunter2hunter2");
    let mut s = r.open("notices.read").unwrap();
    let e = s.call(CallRequest::get(r.url("/a"))).unwrap_err();
    assert!(r.seen.lock().unwrap()[0].contains(&wire), "it was sent");
    assert!(!e.reason().contains(&wire), "{}", e.reason());
    assert!(e.reason().contains("[secret]"), "{}", e.reason());
    s.fail(&e);
    let mut all = String::new();
    for model in [FLOW_LOG, SYNC_RUN, CONNECTION] {
        for (_, f) in r.b.list(model).unwrap() {
            all.push_str(&serde_json::to_string(&f).unwrap());
        }
    }
    assert!(!all.contains(&wire), "a stored row holds the credential");
}

// ---- OAuth: the token is read again, a refresh has a class ---------------------------------

/// The access token the counterpart hands out (a function, not a constant, so the scan of table
/// names does not take it for a model).
fn new_access() -> String {
    "newaccesstoken5678".to_string()
}

/// An OAuth provider whose token endpoint is on the counterpart, a connection whose stored token
/// has expired, and a counterpart that answers `/token` with `token_reply` and anything else by
/// echoing the request's credential in a 500.
fn oauth_rig(token_reply: impl Fn() -> String + Send + Sync + 'static) -> Rig {
    let mut p = provider();
    p.auth_kind = "oauth2";
    p.classifier = Some(leaky_classifier);
    let r = rig_full(
        move |port| {
            p.oauth = Some(crate::catalog::OAuthDef {
                auth_url: "https://acme.example/auth",
                token_url: Box::leak(format!("http://127.0.0.1:{port}/token").into_boxed_str()),
                scopes: "read",
                extra: &[],
            });
            p
        },
        json!({}),
        move |req| {
            if req.starts_with("POST /token") {
                token_reply()
            } else {
                answer(
                    "500 Internal Server Error",
                    "",
                    &format!("{{\"echo\":\"{}\"}}", auth_line(req)),
                )
            }
        },
    );
    r.set(
        PROVIDER_POLICY,
        "pp",
        json!({
            "oauth_client_id": "client-1",
            "oauth_client_secret": r.rt.seal_client_secret("client-secret-xyz"),
        }),
    );
    let conn = Connection::load(&*r.b, "c1").unwrap();
    r.rt.store_tokens(
        &conn,
        &crate::oauth::Tokens {
            access_token: "oldaccesstoken1234".into(),
            refresh_token: Some("oldrefreshtoken1234".into()),
            expires_at: 1,
            scope: "read".into(),
        },
    )
    .unwrap();
    r
}

fn token_hits(r: &Rig) -> usize {
    r.seen
        .lock()
        .unwrap()
        .iter()
        .filter(|q| q.starts_with("POST /token"))
        .count()
}

#[test]
fn an_oauth_token_is_refreshed_once_and_the_new_one_is_never_in_a_reason() {
    let r = oauth_rig(|| {
        testserver::ok(&format!(
            "{{\"access_token\":\"{}\",\"refresh_token\":\"newrefreshtoken9999\",\"expires_in\":3600}}",
            new_access()
        ))
    });
    let mut s = r.open("notices.read").unwrap();
    for _ in 0..3 {
        let e = s.call(CallRequest::get(r.url("/a"))).unwrap_err();
        assert!(!e.reason().contains(&new_access()), "{}", e.reason());
        assert!(e.reason().contains("[secret]"), "{}", e.reason());
    }
    assert_eq!(
        token_hits(&r),
        1,
        "the refresh token is spent once, not at every call"
    );
    let api: Vec<String> = r
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter(|q| !q.starts_with("POST /token"))
        .cloned()
        .collect();
    assert_eq!(api.len(), 3);
    assert!(
        api.iter()
            .all(|q| q.contains(&format!("Bearer {}", new_access())))
    );
    let e = s.call(CallRequest::get(r.url("/a"))).unwrap_err();
    s.fail(&e);
    let mut all = String::new();
    for model in [FLOW_LOG, SYNC_RUN, CONNECTION] {
        for (_, f) in r.b.list(model).unwrap() {
            all.push_str(&serde_json::to_string(&f).unwrap());
        }
    }
    assert!(
        !all.contains(&new_access()),
        "a stored row holds the new token"
    );
}

#[test]
fn a_token_endpoint_that_is_busy_is_retriable_and_one_that_refuses_is_not() {
    let busy = oauth_rig(|| {
        answer(
            "503 Service Unavailable",
            "retry-after: 5\r\n",
            "{\"error\":\"temporarily_unavailable\"}",
        )
    });
    let mut s = busy.open("notices.read").unwrap();
    let e = s.call(CallRequest::get(busy.url("/a"))).unwrap_err();
    assert_eq!(e.class(), RetryClass::Retriable, "{}", e.reason());
    assert_eq!(e.retry_after(), Some(Duration::from_secs(5)));
    assert!(e.reason().contains("temporarily_unavailable"));
    assert!(!e.is_blocked());
    s.fail(&e);
    assert_eq!(str_of(&busy.runs()[0], "status"), "retrying");
    assert_eq!(token_hits(&busy), 1);
    assert_eq!(busy.requests(), 1, "nothing was sent to the provider");

    // An error code that says the same under a status that does not.
    let sick = oauth_rig(|| answer("400 Bad Request", "", "{\"error\":\"server_error\"}"));
    let mut s = sick.open("notices.read").unwrap();
    let e = s.call(CallRequest::get(sick.url("/a"))).unwrap_err();
    assert_eq!(e.class(), RetryClass::Retriable);
    drop(s);

    let gone = oauth_rig(|| answer("400 Bad Request", "", "{\"error\":\"invalid_grant\"}"));
    let mut s = gone.open("notices.read").unwrap();
    let e = s.call(CallRequest::get(gone.url("/a"))).unwrap_err();
    assert_eq!(e.class(), RetryClass::Permanent);
    assert_eq!(e.retry_after(), None);
    assert!(e.reason().contains("invalid_grant"));
}

#[test]
fn a_revocation_stops_an_oauth_session_at_the_next_call() {
    let r = oauth_rig(|| {
        testserver::ok(&format!(
            "{{\"access_token\":\"{}\",\"expires_in\":3600}}",
            new_access()
        ))
    });
    let mut s = r.open("notices.read").unwrap();
    let _ = s.call(CallRequest::get(r.url("/a")));
    // What a revocation does to the connection: the state, and no tokens.
    r.set(
        CONNECTION,
        "c1",
        json!({"state": "revoked", "oauth_tokens": ""}),
    );
    let e = s.call(CallRequest::get(r.url("/a"))).unwrap_err();
    assert_eq!(e.class(), RetryClass::Permanent);
    assert_eq!(
        r.requests(),
        2,
        "one token request and one call; nothing after"
    );
}

// ---- retry classes ------------------------------------------------------------------------

fn failure_of(status: &str, headers: &str) -> SessionError {
    let (status, headers) = (status.to_string(), headers.to_string());
    let r = rig_with(provider(), move |_| answer(&status, &headers, "{}"));
    let mut s = r.open("health.check").unwrap();
    let e = s.call(CallRequest::get(r.url("/a"))).unwrap_err();
    s.fail(&e);
    e
}

#[test]
fn a_429_with_retry_after_is_retriable_with_that_delay() {
    let e = failure_of("429 Too Many Requests", "retry-after: 7\r\n");
    assert_eq!(e.class(), RetryClass::Retriable);
    assert_eq!(e.retry_after(), Some(Duration::from_secs(7)));
    assert!(!e.is_blocked());
    let SessionError::Failed(f) = &e else {
        panic!()
    };
    assert_eq!((f.kind, f.status), (FailureKind::Status, Some(429)));
}

#[test]
fn retry_after_may_be_a_date_and_is_cut_to_a_day() {
    let soon = crate::util::iso(now() + 120);
    // Build the HTTP date of a time two minutes ahead from the ISO form.
    let t = crate::util::parse_iso(&soon).unwrap();
    let days = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (y, mo, d) = (
        &soon[0..4],
        soon[5..7].parse::<usize>().unwrap(),
        &soon[8..10],
    );
    let date = format!(
        "{}, {d} {} {y} {} GMT",
        days[((t / 86_400) % 7) as usize],
        months[mo - 1],
        &soon[11..19]
    );
    let e = failure_of(
        "503 Service Unavailable",
        &format!("retry-after: {date}\r\n"),
    );
    let wait = e.retry_after().expect("a delay");
    assert!((100..=121).contains(&wait.as_secs()), "{wait:?}");
    let e = failure_of("429 Too Many Requests", "retry-after: 99999999\r\n");
    assert_eq!(e.retry_after(), Some(RETRY_AFTER_CEILING));
    // A header that is neither is no delay.
    let e = failure_of("429 Too Many Requests", "retry-after: soon\r\n");
    assert_eq!((e.class(), e.retry_after()), (RetryClass::Retriable, None));
}

#[test]
fn the_standard_classes() {
    for (status, class) in [
        ("500 Internal Server Error", RetryClass::Retriable),
        ("502 Bad Gateway", RetryClass::Retriable),
        ("503 Service Unavailable", RetryClass::Retriable),
        ("504 Gateway Timeout", RetryClass::Retriable),
        ("408 Request Timeout", RetryClass::Retriable),
        ("425 Too Early", RetryClass::Retriable),
        ("400 Bad Request", RetryClass::Permanent),
        ("401 Unauthorized", RetryClass::Permanent),
        ("403 Forbidden", RetryClass::Permanent),
        ("404 Not Found", RetryClass::Permanent),
        ("409 Conflict", RetryClass::Permanent),
        ("422 Unprocessable Content", RetryClass::Permanent),
    ] {
        let e = failure_of(status, "");
        assert_eq!(e.class(), class, "{status}");
        assert!(!e.is_blocked());
        // A delay the server did not ask for is not made up.
        assert_eq!(e.retry_after(), None, "{status}");
    }
}

#[test]
fn a_redirect_is_permanent_and_is_never_followed() {
    let r = rig_with(provider(), |_| {
        answer("302 Found", "location: https://evil.example/\r\n", "")
    });
    let mut s = r.open("health.check").unwrap();
    let e = s.call(CallRequest::get(r.url("/a"))).unwrap_err();
    assert_eq!(e.class(), RetryClass::Permanent);
    assert_eq!(r.requests(), 1);
}

#[test]
fn a_provider_that_cannot_be_reached_is_retriable() {
    let r = rig();
    let mut s = r.open("health.check").unwrap();
    // A port nobody listens on.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let e = s
        .call(CallRequest::get(format!("http://127.0.0.1:{port}/a")))
        .unwrap_err();
    let SessionError::Failed(f) = &e else {
        panic!()
    };
    assert_eq!(
        (f.kind, f.class),
        (FailureKind::Network, RetryClass::Retriable)
    );
    // An answer that does not come in the time asked for.
    let slow = rig_with(provider(), |_| {
        std::thread::sleep(Duration::from_millis(1500));
        testserver::ok("{}")
    });
    let mut s = slow.open("health.check").unwrap();
    let e = s
        .call(CallRequest::get(slow.url("/a")).limits(CallLimits {
            timeout: Some(Duration::from_millis(300)),
            max_response: None,
        }))
        .unwrap_err();
    let SessionError::Failed(f) = &e else {
        panic!()
    };
    assert_eq!(
        (f.kind, f.class),
        (FailureKind::Network, RetryClass::Retriable)
    );
}

fn error_in_a_200(status: u16, _h: &[(String, String)], body: &[u8]) -> Option<Classified> {
    (status == 200 && body.starts_with(b"ERR"))
        .then(|| Classified {
            class: RetryClass::Permanent,
            reason: "the provider reported an error".into(),
            retry_after: Some(Duration::from_secs(3)),
        })
        .or_else(|| {
            (status == 404).then(|| Classified {
                class: RetryClass::Retriable,
                reason: "not there yet".into(),
                retry_after: None,
            })
        })
}

#[test]
fn the_providers_classifier_reads_first_and_may_call_a_200_a_failure() {
    let mut p = provider();
    p.classifier = Some(error_in_a_200);
    let r = rig_with(p, |req| {
        if req.contains("/err") {
            testserver::ok("ERR bad")
        } else if req.contains("/gone") {
            answer("404 Not Found", "", "")
        } else {
            testserver::ok("fine")
        }
    });
    let mut s = r.open("health.check").unwrap();
    s.call(CallRequest::get(r.url("/fine"))).unwrap();
    let e = s.call(CallRequest::get(r.url("/err"))).unwrap_err();
    assert_eq!(
        (e.class(), e.retry_after()),
        (RetryClass::Permanent, Some(Duration::from_secs(3)))
    );
    // A status the classifier reads differently from the standard rule.
    let e = s.call(CallRequest::get(r.url("/gone"))).unwrap_err();
    assert_eq!(e.class(), RetryClass::Retriable);
}

#[test]
fn exchange_hands_the_module_a_304_and_call_reads_it_as_a_failure() {
    let r = rig_with(provider(), |_| {
        answer("304 Not Modified", "etag: \"v1\"\r\n", "")
    });
    let mut s = r.open("health.check").unwrap();
    let reply = s
        .exchange(CallRequest::get(r.url("/photo")).header("if-none-match", "\"v1\""))
        .unwrap();
    assert_eq!(reply.status, 304);
    assert_eq!(reply.header("etag"), Some("\"v1\""));
    // `call` is for answers that are wanted: a 304 there is not one.
    let e = s.call(CallRequest::get(r.url("/photo"))).unwrap_err();
    assert_eq!(e.class(), RetryClass::Permanent);
}

#[test]
fn a_gate_that_closes_during_a_session_ends_the_run_as_retrying_and_never_trips_the_connection() {
    let r = rig();
    for _ in 0..6 {
        let mut s = r.open("health.check").unwrap();
        s.recheck_every(Duration::ZERO);
        r.set(CONSENT, "k1", json!({"state": "withdrawn"}));
        let e = s.call(CallRequest::get(r.url("/a"))).unwrap_err();
        assert!(e.is_blocked());
        s.fail(&e);
        r.set(CONSENT, "k1", json!({"state": "active"}));
    }
    assert!(r.runs().iter().all(|x| str_of(x, "status") == "retrying"));
    let c = r.b.get(CONNECTION, "c1").unwrap().unwrap();
    assert_eq!(
        str_of(&c, "state"),
        "connected",
        "six blocked runs are not six failures"
    );
}

#[test]
fn exchange_hands_the_module_every_status() {
    let r = rig_with(provider(), |_| {
        answer("404 Not Found", "etag: \"v1\"\r\n", "none")
    });
    let mut s = r.open("health.check").unwrap();
    let reply = s.exchange(CallRequest::get(r.url("/photo"))).unwrap();
    assert_eq!(reply.status, 404);
    assert_eq!(reply.header("etag"), Some("\"v1\""));
    assert_eq!(reply.body, b"none");
}

#[test]
fn a_gate_that_is_closed_is_blocked_and_a_busy_store_is_retriable() {
    let blocked = SessionError::Refused(Refusal::ConsentWithdrawn);
    assert!(blocked.is_blocked());
    assert_eq!(blocked.class(), RetryClass::Permanent);
    let busy = SessionError::Refused(Refusal::StoreBusy);
    assert!(!busy.is_blocked());
    assert_eq!(busy.class(), RetryClass::Retriable);
}

// ---- limits -------------------------------------------------------------------------------

#[test]
fn per_call_limits_are_opt_in_and_stop_at_their_ceilings() {
    let c = Client::new(ClientConfig::default());
    let none = CallLimits::default();
    assert_eq!(
        c.effective(none),
        (Duration::from_secs(20), 2 * 1024 * 1024)
    );
    let more = CallLimits {
        timeout: Some(Duration::from_secs(45)),
        max_response: Some(8 * 1024 * 1024),
    };
    assert_eq!(
        c.effective(more),
        (Duration::from_secs(45), 8 * 1024 * 1024)
    );
    let too_much = CallLimits {
        timeout: Some(Duration::from_secs(3600)),
        max_response: Some(usize::MAX),
    };
    assert_eq!(
        c.effective(too_much),
        (Duration::from_secs(60), 16 * 1024 * 1024)
    );
}

#[test]
fn an_answer_above_the_global_cap_needs_the_opt_in() {
    let body = "x".repeat(3 * 1024 * 1024);
    let r = rig_with(provider(), move |_| testserver::ok(&body));
    let mut s = r.open("health.check").unwrap();
    let e = s.call(CallRequest::get(r.url("/big"))).unwrap_err();
    let SessionError::Failed(f) = &e else {
        panic!()
    };
    assert_eq!(
        (f.kind, f.class),
        (FailureKind::Limit, RetryClass::Permanent)
    );
    let reply = s
        .call(CallRequest::get(r.url("/big")).limits(CallLimits {
            timeout: None,
            max_response: Some(4 * 1024 * 1024),
        }))
        .unwrap();
    assert_eq!(reply.body.len(), 3 * 1024 * 1024);
}

#[test]
fn a_session_stops_at_its_calls_its_bytes_and_its_lifetime() {
    let mut p = provider();
    p.sessions[1] = SessionPurpose::inbound(
        "health.check",
        "Check that the provider answers",
        &[C::None],
        false,
    )
    .with_limits(SessionLimits {
        max_calls: 2,
        ..SessionLimits::default()
    });
    p.sessions[0] = SessionPurpose::inbound(
        "notices.read",
        "Read the notices of the operator",
        &[C::PublicDirectory],
        true,
    )
    .with_limits(SessionLimits {
        max_bytes: 10,
        ..SessionLimits::default()
    });
    p.sessions[2] =
        SessionPurpose::outbound("ping.send", "Tell the provider that the instance is up")
            .with_limits(SessionLimits {
                lifetime: Duration::ZERO,
                ..SessionLimits::default()
            });
    let r = rig_with(p, |_| testserver::ok("{\"value\":\"0123456789\"}"));
    let mut s = r.open("health.check").unwrap();
    s.call(CallRequest::get(r.url("/1"))).unwrap();
    s.call(CallRequest::get(r.url("/2"))).unwrap();
    let e = s.call(CallRequest::get(r.url("/3"))).unwrap_err();
    assert_eq!(e.class(), RetryClass::Permanent);
    assert!(e.reason().contains("calls"), "{e}");
    assert_eq!(r.requests(), 2);
    let mut s = r.open("notices.read").unwrap();
    s.call(CallRequest::get(r.url("/4"))).unwrap();
    assert!(
        s.call(CallRequest::get(r.url("/5")))
            .unwrap_err()
            .reason()
            .contains("bytes")
    );
    let mut s = r.open("ping.send").unwrap();
    assert!(
        s.call(CallRequest::get(r.url("/6")))
            .unwrap_err()
            .reason()
            .contains("lifetime")
    );
    // The ceilings cut what a purpose asks for.
    let asked = SessionLimits {
        max_calls: u32::MAX,
        max_bytes: u64::MAX,
        lifetime: Duration::from_secs(86_400),
    }
    .capped();
    assert_eq!(asked, SessionLimits::CEILING);
}

#[test]
fn a_session_that_has_ended_makes_no_call() {
    let r = rig();
    let mut s = r.open("health.check").unwrap();
    s.call(CallRequest::get(r.url("/1"))).unwrap();
    // `finish` takes the session, so the only way to see the guard is a failed run's drop;
    // the field is what `exchange` reads.
    s.ended = true;
    assert!(s.call(CallRequest::get(r.url("/2"))).is_err());
    s.ended = false;
}

#[test]
fn methods_follow_the_direction() {
    let r = rig();
    let mut s = r.open("health.check").unwrap();
    let mut put_req = CallRequest::get(r.url("/x"));
    put_req.method = "PUT";
    assert_eq!(s.call(put_req).unwrap_err().class(), RetryClass::Permanent);
    let mut del = CallRequest::get(r.url("/x"));
    del.method = "DELETE";
    assert!(s.call(del).is_err());
    s.call(CallRequest::post(
        r.url("/query"),
        "application/json",
        b"{}".to_vec(),
    ))
    .unwrap();
    let mut s = r.open("ping.send").unwrap();
    let mut d = CallRequest::get(r.url("/x"));
    d.method = "DELETE";
    s.call(d).unwrap();
    let mut bad = CallRequest::get(r.url("/x"));
    bad.method = "TRACE";
    assert!(s.call(bad).is_err());
}

// ---- the gates again, and the store ----------------------------------------------------

#[test]
fn a_withdrawn_consent_ends_the_session_at_the_next_check() {
    let r = rig();
    let mut s = r.open("notices.read").unwrap();
    s.recheck_every(Duration::ZERO);
    s.call(CallRequest::get(r.url("/1"))).unwrap();
    r.set(CONSENT, "k1", json!({"state": "withdrawn"}));
    let e = s.call(CallRequest::get(r.url("/2"))).unwrap_err();
    assert_eq!(e, SessionError::Refused(Refusal::ConsentWithdrawn));
    assert!(e.is_blocked());
    // It stays closed, even if the consent were recorded again, and the refusal is in the log.
    assert!(
        s.call(CallRequest::get(r.url("/3")))
            .unwrap_err()
            .is_blocked()
    );
    assert_eq!(r.requests(), 1);
    let logs = r.logs();
    assert_eq!(logs.len(), 2);
    assert_eq!(
        logs.iter()
            .filter(|l| str_of(l, "outcome") == "refused")
            .count(),
        1
    );
    s.fail(&e);
}

#[test]
fn a_revoked_connection_a_new_pinned_host_and_a_closed_switch_stop_a_running_session() {
    for change in [
        (CONNECTION, "c1", json!({"state": "revoked"})),
        (CONNECTION, "c1", json!({"state": "error"})),
        (PROVIDER_POLICY, "pp", json!({"enabled": false})),
    ] {
        let r = rig();
        let mut s = r.open("health.check").unwrap();
        s.recheck_every(Duration::ZERO);
        s.call(CallRequest::get(r.url("/1"))).unwrap();
        r.set(change.0, change.1, change.2.clone());
        assert!(
            s.call(CallRequest::get(r.url("/2")))
                .unwrap_err()
                .is_blocked(),
            "{change:?}"
        );
    }
    let r = rig();
    let mut s = r.open("health.check").unwrap();
    s.recheck_every(Duration::ZERO);
    put(
        &r.b,
        EGRESS_POLICY,
        INSTANCE,
        json!({"flows_enabled": false}),
    );
    assert_eq!(
        s.call(CallRequest::get(r.url("/1"))).unwrap_err(),
        SessionError::Refused(Refusal::FlowsDisabled)
    );
}

#[test]
fn within_thirty_seconds_the_gates_are_not_asked_again() {
    let r = rig();
    let mut s = r.open("health.check").unwrap();
    r.set(CONSENT, "k1", json!({"state": "withdrawn"}));
    // The default interval is 30 seconds: the next call runs without asking.
    s.call(CallRequest::get(r.url("/1"))).unwrap();
    assert_eq!(RECHECK, Duration::from_secs(30));
    // The interval can be made shorter, never longer.
    s.recheck_every(Duration::from_secs(3600));
    assert_eq!(s.recheck, RECHECK);
}

#[test]
fn a_busy_store_at_the_check_is_retriable_and_leaves_the_session_open() {
    let r = rig();
    let mut s = r.open("health.check").unwrap();
    s.recheck_every(Duration::ZERO);
    r.flaky.set(Mode::Reads);
    let e = s.call(CallRequest::get(r.url("/1"))).unwrap_err();
    assert_eq!(e, SessionError::Refused(Refusal::StoreBusy));
    assert_eq!(e.class(), RetryClass::Retriable);
    assert!(!e.is_blocked());
    assert_eq!(r.requests(), 0, "nothing leaves on a guess");
    r.flaky.set(Mode::Healthy);
    s.call(CallRequest::get(r.url("/1"))).unwrap();
    assert_eq!(r.requests(), 1);
}

#[test]
fn the_store_is_not_touched_while_a_request_is_outside() {
    // The store is switched off the moment the request arrives at the counterpart, and the call
    // must end without having asked it anything (a busy answer would be counted and would fail
    // the session's own bookkeeping).
    let (flaky_slot, hit) = (
        Arc::new(Mutex::new(None::<Arc<Flaky>>)),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    );
    let (slot, hit2) = (flaky_slot.clone(), hit.clone());
    let r = rig_with(provider(), move |_| {
        if let Some(f) = slot.lock().unwrap().as_ref() {
            f.set(Mode::All);
            hit2.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        std::thread::sleep(Duration::from_millis(100));
        testserver::ok("{}")
    });
    *flaky_slot.lock().unwrap() = Some(r.flaky.clone());
    let mut s = r.open("health.check").unwrap();
    // Not due: the call needs the store for nothing at all, and the one that is due has finished
    // with it before the request leaves.
    s.call(CallRequest::get(r.url("/1"))).unwrap();
    assert!(hit.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(
        r.flaky.refused(),
        0,
        "the store was asked while the request was outside"
    );
    r.flaky.set(Mode::Healthy);
    s.finish(1);
    assert_eq!(str_of(&r.runs()[0], "status"), "succeeded");
}

// ---- registration -------------------------------------------------------------------------

fn good() -> Provider {
    let mut p = Provider::native("docstore", "A document service", vec!["files.example.test"]);
    p.direction = "inbound";
    p.max_classes = vec![C::None, C::PublicDirectory];
    p.sessions = vec![SessionPurpose::inbound(
        "notices.read",
        "Read the notices of the operator",
        &[C::PublicDirectory],
        true,
    )];
    p
}

#[test]
fn a_provider_a_build_contributes_joins_the_catalogue_after_the_core_ones() {
    let all = with_contributed(vec![good()]).unwrap();
    assert_eq!(all.last().unwrap().id, "docstore");
    assert_eq!(all.len(), crate::catalog::providers().len() + 1);
    assert_eq!(all[0].id, crate::catalog::providers()[0].id);
    let rt = Runtime::with_extra_providers(
        obop_storage::open("memory:").unwrap(),
        Arc::new(Dispatcher::new()),
        SecretBox::for_tests(),
        Config::default(),
        vec![good()],
    )
    .unwrap();
    assert!(rt.provider("docstore").is_some());
    assert!(rt.provider("webhook_out").is_some());
}

#[test]
fn a_provider_that_breaks_a_rule_is_refused_by_name() {
    let core = ["webhook_out"];
    let ok = |p: &Provider| validate_contributed(p, &core);
    assert!(ok(&good()).is_ok());
    let mut cases: Vec<(&str, Provider)> = Vec::new();
    let mut p = good();
    p.id = "webhook_out";
    cases.push(("taken", p));
    let mut p = good();
    p.id = "Bad-Id";
    cases.push(("id form", p));
    let mut p = good();
    p.engine = crate::catalog::Engine::WebhookOut;
    cases.push(("engine", p));
    for host in [
        "*.example.test",
        "127.0.0.1",
        "Files.Example.Test",
        "files",
        "files.example.test/x",
        "",
    ] {
        let mut p = good();
        p.allowed_hosts = vec![Box::leak(host.to_string().into_boxed_str())];
        cases.push(("host", p));
    }
    let mut p = good();
    p.allowed_hosts.clear();
    cases.push(("no host and no pin", p));
    let mut p = good();
    p.max_classes.push(C::Secret);
    cases.push(("secret in the maximum", p));
    let mut p = good();
    p.sessions.clear();
    cases.push(("no purpose", p));
    let mut p = good();
    p.sessions[0].classes = vec![C::Internal];
    cases.push(("class beyond the maximum", p));
    let mut p = good();
    p.sessions[0].classes = vec![];
    cases.push(("no class", p));
    let mut p = good();
    p.sessions[0].classes = vec![C::Secret];
    cases.push(("a secret class", p));
    let mut p = good();
    p.sessions.push(p.sessions[0].clone());
    cases.push(("two purposes with one id", p));
    let mut p = good();
    p.sessions[0].id = "Bad Id";
    cases.push(("purpose id form", p));
    let mut p = good();
    p.sessions[0].description = "short";
    cases.push(("no description", p));
    let mut p = good();
    p.sessions.push(SessionPurpose::outbound(
        "ping.send",
        "Tell the provider that we are up",
    ));
    cases.push(("outbound on an inbound provider", p));
    let mut p = good();
    p.direction = "both";
    p.sessions.push({
        let mut s = SessionPurpose::outbound("push.names", "Send the names of the people");
        s.personal_data = true;
        s
    });
    cases.push(("outbound with personal data", p));
    let mut p = good();
    p.direction = "both";
    p.max_classes.push(C::Internal);
    p.sessions.push({
        let mut s = SessionPurpose::outbound("push.notes", "Send notes of the operator");
        s.classes = vec![C::Internal];
        s
    });
    cases.push(("outbound with a class above none", p));
    let mut p = good();
    p.pinned_host = Some(HostPin {
        config_key: "",
        suffixes: vec!["a.example.test"],
    });
    cases.push(("a pin without a key", p));
    let mut p = good();
    p.pinned_host = Some(HostPin {
        config_key: "h",
        suffixes: vec!["*.a.example.test"],
    });
    cases.push(("a wildcard suffix", p));
    let mut p = good();
    p.eu_adequate = "maybe";
    cases.push(("eu_adequate", p));
    for (what, p) in cases {
        let e = ok(&p).expect_err(what);
        assert!(e.0.contains(p.id), "{what}: {e}");
    }
    // The runtime refuses a build that carries one, and names it.
    let mut p = good();
    p.id = "webhook_out";
    let e = Runtime::with_extra_providers(
        obop_storage::open("memory:").unwrap(),
        Arc::new(Dispatcher::new()),
        SecretBox::for_tests(),
        Config::default(),
        vec![p],
    )
    .err()
    .expect("refused");
    assert!(e.contains("webhook_out") && e.contains("taken"), "{e}");
    // Two providers of one build with one id.
    let e = with_contributed(vec![good(), good()]).unwrap_err();
    assert!(e.0.contains("taken"));
}

#[test]
fn the_engine_has_a_name_that_parses_back() {
    assert_eq!(
        crate::catalog::Engine::parse("native"),
        Some(crate::catalog::Engine::Native)
    );
    assert_eq!(crate::catalog::Engine::Native.as_str(), "native");
}

#[test]
fn a_native_provider_is_tested_without_a_request_and_sends_nothing_by_hand() {
    let r = rig();
    // The test of a connection settles the hosts and vets them; the loopback host passes with
    // the switch the rig turned on, and no request is made.
    let out = r.rt.test("c1").unwrap();
    assert!(out["checks"].to_string().contains("no request was sent"));
    assert_eq!(r.requests(), 0);
    assert!(r.rt.send_all("c1").unwrap_err().contains("nothing to send"));
}

#[test]
fn the_register_names_the_purposes_of_a_native_provider() {
    let r = rig();
    let rows = r.rt.register_rows();
    let cats = str_of(&rows[0], "personal_data_categories");
    assert!(
        cats.contains("session notices.read (inbound, personal data): public_directory"),
        "{cats}"
    );
    assert!(
        cats.contains("session ping.send (outbound, no personal data): none"),
        "{cats}"
    );
}
