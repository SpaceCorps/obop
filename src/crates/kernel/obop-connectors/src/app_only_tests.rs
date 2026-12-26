//! Tests of the app-only sign-in (D101, N2). The sign-in service and the API are one stand-in on a
//! loopback address that the test starts; nothing here calls Microsoft.

use super::*;
use crate::catalog::{ConfigField, validate_contributed};
use crate::egress::Refusal;
use crate::model::*;
use crate::net::{Client, ClientConfig, Response, testserver};
use crate::runtime::Config;
use crate::secretbox::SecretBox;
use crate::session::{
    CallRequest, FailureKind, RetryClass, Session, SessionError, SessionPurpose, session_hosts,
};
use obop_commands::Dispatcher;
use obop_storage::Backend;
use obop_types::DataClass as C;

fn secret() -> String {
    "cs~Sealed-Client-Secret-4711".to_string()
}
const TENANT: &str = "11111111-2222-3333-4444-555555555555";
const OTHER_TENANT: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

fn put(b: &Arc<dyn Backend>, model: &str, id: &str, v: J) {
    b.insert(model, id, v.as_object().unwrap()).unwrap();
}

/// A token of the stand-in: a JWT of three parts that names the tenant, when it ends and which
/// one it is (`jti`).
fn jwt(tid: &str, exp: u64, n: usize) -> String {
    let head = B64URL.encode(r#"{"alg":"RS256","typ":"JWT"}"#);
    let body = B64URL.encode(json!({"tid": tid, "exp": exp, "jti": n}).to_string());
    format!("{head}.{body}.c2lnbmF0dXJl")
}

fn jti_of(token: &str) -> usize {
    let payload = token.split('.').nth(1).unwrap_or("");
    B64URL
        .decode(payload)
        .ok()
        .and_then(|b| serde_json::from_slice::<J>(&b).ok())
        .and_then(|v| v["jti"].as_u64())
        .unwrap_or(0) as usize
}

/// What the stand-in does, changed by a test while it runs.
struct Behaviour {
    /// The `tid` of every token, whatever the address says; `None` takes it from the address.
    tid: Option<String>,
    /// An answer that is not a token (status and body), instead of one.
    token_answer: Option<(u16, String)>,
    /// An opaque token (not a JWT) instead of the JWT.
    opaque: bool,
    expires_in: u64,
    /// Seconds from now that the `exp` of the token says.
    exp_in: u64,
    token_delay_ms: u64,
    /// The API takes tokens numbered this or higher; the earlier ones get a 401.
    graph_accepts_from: usize,
    issued: usize,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self {
            tid: None,
            token_answer: None,
            opaque: false,
            expires_in: 3600,
            exp_in: 3600,
            token_delay_ms: 0,
            graph_accepts_from: 1,
            issued: 0,
        }
    }
}

fn header(req: &str, name: &str) -> Option<String> {
    req.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
    })
}

fn form(req: &str) -> std::collections::HashMap<String, String> {
    let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
    url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect()
}

fn answer(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

struct Rig {
    rt: Arc<Runtime>,
    b: Arc<dyn Backend>,
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
    how: Arc<Mutex<Behaviour>>,
}

fn provider(port: u16) -> Provider {
    let authority: &'static str = Box::leak(format!("http://127.0.0.1:{port}").into_boxed_str());
    let mut p = Provider::native("graphtest", "Graph stand-in", vec!["127.0.0.1"]);
    p.direction = "inbound";
    p.auth_kind = "oauth2_app";
    p.max_classes = vec![C::None, C::Internal];
    p.app_only = Some(AppOnlyDef {
        authority,
        scope: "https://graph.example/.default",
    });
    let field = |key, secret| ConfigField {
        key,
        label: key,
        secret,
        required: true,
        help: "",
    };
    p.config = vec![
        field("tenant_id", false),
        field("client_id", false),
        field("client_secret", true),
    ];
    p.sessions = vec![SessionPurpose::inbound(
        "graph.read",
        "Read the directory of the tenant",
        &[C::Internal],
        true,
    )];
    p
}

fn rig() -> Rig {
    rig_with(Behaviour::default())
}

fn rig_with(how: Behaviour) -> Rig {
    let how = Arc::new(Mutex::new(how));
    let state = how.clone();
    let srv = testserver::serve(move |req| {
        let line = req.lines().next().unwrap_or("");
        if line.starts_with("POST ") && line.contains("/oauth2/v2.0/token") {
            let (delay, forced) = {
                let h = state.lock().unwrap();
                (h.token_delay_ms, h.token_answer.clone())
            };
            if delay > 0 {
                std::thread::sleep(Duration::from_millis(delay));
            }
            if let Some((status, body)) = forced {
                return answer(&format!("{status} Refused"), &body);
            }
            let f = form(req);
            let secret_ok = f.get("client_secret").map(String::as_str) == Some(secret().as_str());
            if f.get("grant_type").map(String::as_str) != Some("client_credentials") || !secret_ok {
                return answer("400 Bad Request", r#"{"error":"invalid_client"}"#);
            }
            let mut h = state.lock().unwrap();
            h.issued += 1;
            let at = now();
            let path_tenant = line.split('/').nth(1).unwrap_or("").to_string();
            let tid = h.tid.clone().unwrap_or(path_tenant);
            let token = if h.opaque {
                format!("opaque-token-{}", h.issued)
            } else {
                jwt(&tid, at + h.exp_in, h.issued)
            };
            return answer(
                "200 OK",
                &json!({"token_type": "Bearer", "expires_in": h.expires_in, "access_token": token})
                    .to_string(),
            );
        }
        // The API: it takes the tokens of the numbers it accepts.
        let bearer = header(req, "authorization").unwrap_or_default();
        let token = bearer.strip_prefix("Bearer ").unwrap_or("");
        if jti_of(token) >= state.lock().unwrap().graph_accepts_from {
            answer("200 OK", r#"{"value":[]}"#)
        } else {
            answer(
                "401 Unauthorized",
                r#"{"error":{"code":"InvalidAuthenticationToken"}}"#,
            )
        }
    });
    let (_, b) = obop_storage::testing::Flaky::memory();
    let rt = Runtime::with_providers(
        b.clone(),
        Arc::new(Dispatcher::new()),
        SecretBox::for_tests(),
        Config {
            public_url: Some("https://obop.example".into()),
            allow_loopback: true,
            ..Config::default()
        },
        vec![provider(srv.port)],
        None,
    );
    let sealed = rt.seal_credentials(json!({"client_secret": secret()}).as_object().unwrap());
    put(
        &b,
        CONNECTION,
        "c1",
        json!({
            "name": "Graph", "provider": "graphtest", "state": "connected",
            "owner_scope": "instance", "owner_user": "root", "owner_groups": "",
            "config": json!({"tenant_id": TENANT, "client_id": "app-1"}).to_string(),
            "credentials": sealed, "oauth_tokens": "", "policy": "",
        }),
    );
    put(
        &b,
        CONSENT,
        "k1",
        json!({"connection": "c1", "state": "active", "classes": "internal"}),
    );
    put(
        &b,
        PROVIDER_POLICY,
        "pp",
        json!({"provider": "graphtest", "enabled": true, "dpa_recorded": true}),
    );
    Rig {
        rt,
        b,
        port: srv.port,
        seen: srv.requests,
        how,
    }
}

impl Rig {
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn open(&self) -> Result<Session, SessionError> {
        self.rt.session("c1", "graph.read")
    }

    fn token_requests(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|q| q.starts_with("POST ") && q.contains("/oauth2/v2.0/token"))
            .cloned()
            .collect()
    }

    fn api_requests(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|q| !q.contains("/oauth2/v2.0/token"))
            .cloned()
            .collect()
    }

    fn set_config(&self, v: J) {
        let mut f = obop_storage::Fields::new();
        f.insert("config".into(), v.to_string().into());
        self.b.update(CONNECTION, "c1", &f).unwrap();
    }

    fn set_tenant(&self, tenant: &str) {
        self.set_config(json!({"tenant_id": tenant, "client_id": "app-1"}));
    }

    fn set_state(&self, state: &str) {
        let mut f = obop_storage::Fields::new();
        f.insert("state".into(), state.into());
        self.b.update(CONNECTION, "c1", &f).unwrap();
    }

    fn stored(&self) -> String {
        Connection::load(&*self.b, "c1").unwrap().oauth_tokens
    }

    fn settings(&self) -> Settings {
        let c = Connection::load(&*self.b, "c1").unwrap();
        settings(&c, &self.rt.provider("graphtest").unwrap()).unwrap()
    }

    /// One call of a fresh session, which is ended again.
    fn get(&self, path: &str) -> Result<Response, SessionError> {
        let mut s = self.open()?;
        let r = s.call(CallRequest::get(self.url(path)));
        s.finish(1);
        r
    }

    fn everything_stored(&self) -> String {
        let mut all = String::new();
        for model in [CONNECTION, FLOW_LOG, SYNC_RUN] {
            for (_, f) in self.b.list(model).unwrap() {
                all.push_str(&serde_json::to_string(&f).unwrap());
            }
        }
        all
    }
}

// ---- the tenant -----------------------------------------------------------------------------

#[test]
fn a_tenant_that_is_not_a_guid_is_refused() {
    let with_suffix = format!("{TENANT}x");
    let with_prefix = format!("x{TENANT}");
    let with_space = format!(" {TENANT}");
    let with_newline = format!("{TENANT}\n");
    let with_braces = format!("{{{TENANT}}}");
    let with_domain = format!("{TENANT}.evil.example");
    let cases: Vec<(&str, TenantError)> = vec![
        ("", TenantError::Missing),
        ("common", TenantError::Alias),
        ("organizations", TenantError::Alias),
        ("consumers", TenantError::Alias),
        ("Common", TenantError::Alias),
        ("ORGANIZATIONS", TenantError::Alias),
        ("contoso.onmicrosoft.com", TenantError::NotAGuid),
        ("contoso.com", TenantError::NotAGuid),
        (&with_suffix, TenantError::NotAGuid),
        (&with_prefix, TenantError::NotAGuid),
        (&with_space, TenantError::NotAGuid),
        (&with_newline, TenantError::NotAGuid),
        (&with_braces, TenantError::NotAGuid),
        (&with_domain, TenantError::NotAGuid),
        ("11111111222233334444555555555555", TenantError::NotAGuid),
        (
            "1111111-2222-3333-4444-5555555555555",
            TenantError::NotAGuid,
        ),
        (
            "gggggggg-2222-3333-4444-555555555555",
            TenantError::NotAGuid,
        ),
        (
            "../1111111-2222-3333-4444-5555555555",
            TenantError::NotAGuid,
        ),
        (
            "00000000-0000-0000-0000-000000000000",
            TenantError::Reserved,
        ),
        (
            "9188040D-6C67-4C5B-B112-36A304B66DAD",
            TenantError::Reserved,
        ),
    ];
    for (raw, want) in &cases {
        assert_eq!(pin_tenant(raw), Err(*want), "{raw:?}");
        // No text of a refusal repeats what was typed (the three words are named in the text of
        // their own refusal, as words that are not accepted, whatever was typed).
        if !raw.is_empty() && *want != TenantError::Alias {
            assert!(!want.to_string().contains(raw), "{want}");
        }
    }
    // A GUID is accepted in either case and used in lower case.
    assert_eq!(pin_tenant(TENANT).as_deref(), Ok(TENANT));
    assert_eq!(
        pin_tenant(&OTHER_TENANT.to_ascii_uppercase()).as_deref(),
        Ok(OTHER_TENANT)
    );
}

#[test]
fn a_session_does_not_open_for_a_tenant_that_is_not_a_guid_and_nothing_is_sent() {
    for bad in [
        "common",
        "organizations",
        "consumers",
        "contoso.onmicrosoft.com",
        "11111111-2222-3333-4444-555555555555.evil.example",
        "",
    ] {
        let r = rig();
        r.set_tenant(bad);
        match r.open() {
            Err(SessionError::Refused(Refusal::TenantNotPinned(_))) => {}
            other => panic!("{bad:?}: {other:?}"),
        }
        assert!(r.seen.lock().unwrap().is_empty(), "{bad:?}: a request left");
        let logs = r.b.list(FLOW_LOG).unwrap();
        assert_eq!(logs.len(), 1, "{bad:?}: a refusal is a log row");
        assert_eq!(logs[0].1["outcome"], "refused");
        if !bad.is_empty() && pin_tenant(bad) != Err(TenantError::Alias) {
            assert!(
                !serde_json::to_string(&logs[0].1).unwrap().contains(bad),
                "{bad:?}: the value is in the log"
            );
        }
        assert!(
            r.b.list(SYNC_RUN).unwrap().is_empty(),
            "no run for a refusal"
        );
    }
}

#[test]
fn a_tenant_changed_during_a_session_stops_it_at_the_next_check() {
    let r = rig();
    let mut s = r.open().unwrap();
    s.recheck_every(Duration::ZERO);
    assert_eq!(
        s.call(CallRequest::get(r.url("/v1.0/users")))
            .unwrap()
            .status,
        200
    );
    r.set_tenant("common");
    match s.call(CallRequest::get(r.url("/v1.0/users"))) {
        Err(SessionError::Refused(Refusal::TenantNotPinned(TenantError::Alias))) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(r.api_requests().len(), 1, "no call after the change");
    assert_eq!(r.token_requests().len(), 1);
}

#[test]
fn the_connection_test_names_a_tenant_that_is_not_one_guid_and_sends_nothing() {
    let r = rig();
    assert!(r.rt.test("c1").is_ok());
    r.set_tenant("organizations");
    let e = r.rt.test("c1").unwrap_err();
    assert!(e.contains("not one tenant"), "{e}");
    assert!(r.seen.lock().unwrap().is_empty());
}

#[test]
fn a_token_for_any_other_tenant_is_refused_and_not_kept() {
    let r = rig();
    r.how.lock().unwrap().tid = Some(OTHER_TENANT.into());
    let e = r.get("/v1.0/users").unwrap_err();
    assert_eq!(e.class(), RetryClass::Permanent);
    assert!(e.reason().contains("another tenant"), "{}", e.reason());
    assert_eq!(r.token_requests().len(), 1);
    assert!(r.api_requests().is_empty(), "the refused token was sent on");
    assert!(r.stored().is_empty(), "the refused token was kept");
    // A token that names no tenant is refused the same way.
    {
        let mut h = r.how.lock().unwrap();
        h.tid = None;
        h.opaque = true;
    }
    let e = r.get("/v1.0/users").unwrap_err();
    assert!(
        e.reason().contains("does not name its tenant"),
        "{}",
        e.reason()
    );
    assert!(r.api_requests().is_empty() && r.stored().is_empty());
    // With the right tenant it works.
    r.how.lock().unwrap().opaque = false;
    assert_eq!(r.get("/v1.0/users").unwrap().status, 200);
}

#[test]
fn a_token_cached_under_another_tenant_or_application_is_not_used() {
    let r = rig();
    r.get("/v1.0/users").unwrap();
    assert_eq!(r.token_requests().len(), 1);
    // Another application: the cache is bound to the one it was made for.
    r.set_config(json!({"tenant_id": TENANT, "client_id": "app-2"}));
    r.get("/v1.0/users").unwrap();
    let asks = r.token_requests();
    assert_eq!(asks.len(), 2);
    assert_eq!(form(&asks[1])["client_id"], "app-2");
    // Another tenant: the token of the first is not sent to the API again.
    r.set_tenant(OTHER_TENANT);
    r.get("/v1.0/users").unwrap();
    let asks = r.token_requests();
    assert_eq!(asks.len(), 3);
    assert!(asks[2].starts_with(&format!("POST /{OTHER_TENANT}/oauth2/v2.0/token")));
    // A stored token that carries the binding of these settings but names another tenant is
    // not used either.
    let c = Connection::load(&*r.b, "c1").unwrap();
    let wrong = json!({
        "access_token": jwt(TENANT, now() + 3600, 77), "refresh_token": null,
        "expires_at": now() + 3600, "scope": "x", "binding": r.settings().bind,
    });
    r.rt.store_tokens_text(&c, &wrong.to_string()).unwrap();
    r.get("/v1.0/users").unwrap();
    assert_eq!(
        r.token_requests().len(),
        4,
        "a token of the wrong tenant was used"
    );
}

// ---- the request ----------------------------------------------------------------------------

#[test]
fn the_token_request_is_the_client_credentials_grant_to_the_tenants_address() {
    let r = rig();
    assert_eq!(r.get("/v1.0/users").unwrap().status, 200);
    let asks = r.token_requests();
    assert_eq!(asks.len(), 1);
    let ask = &asks[0];
    assert!(
        ask.starts_with(&format!("POST /{TENANT}/oauth2/v2.0/token HTTP/1.1")),
        "{ask}"
    );
    assert_eq!(
        header(ask, "content-type").as_deref(),
        Some("application/x-www-form-urlencoded")
    );
    let f = form(ask);
    assert_eq!(f["grant_type"], "client_credentials");
    assert_eq!(f["client_id"], "app-1");
    assert_eq!(f["client_secret"], secret());
    assert_eq!(f["scope"], "https://graph.example/.default");
    assert!(!f.contains_key("refresh_token") && !f.contains_key("code"));
    // The call carries the token the service issued, and the module set none.
    let api = r.api_requests();
    assert_eq!(api.len(), 1);
    let bearer = header(&api[0], "authorization").unwrap();
    assert_eq!(jti_of(bearer.strip_prefix("Bearer ").unwrap()), 1);
    // The token is kept sealed.
    let sealed = r.stored();
    assert!(sealed.starts_with("e2."), "{sealed}");
}

#[test]
fn the_grant_keeps_no_refresh_token_and_reads_expiry_as_a_number_or_as_text() {
    let srv = testserver::serve(|_| {
        answer(
            "200 OK",
            r#"{"access_token":"at-1","refresh_token":"must-not-be-kept","expires_in":"120"}"#,
        )
    });
    let client = Client::new(ClientConfig {
        allow_loopback: true,
        ..ClientConfig::default()
    });
    let cfg = OAuthConfig {
        auth_url: String::new(),
        token_url: format!("http://127.0.0.1:{}/t/oauth2/v2.0/token", srv.port),
        client_id: "app-1".into(),
        client_secret: secret(),
        scopes: "s".into(),
        redirect_uri: String::new(),
        extra: vec![],
    };
    let t = oauth::client_credentials(&client, &cfg, &["127.0.0.1".to_string()]).unwrap();
    assert_eq!(t.refresh_token, None);
    let left = t.expires_at.saturating_sub(now());
    assert!((118..=120).contains(&left), "{left}");
}

// ---- the cache and its expiry ---------------------------------------------------------------

#[test]
fn a_token_is_renewed_sixty_seconds_before_it_ends() {
    let r = rig();
    let s = r.settings();
    let at = 1_000_000;
    let seal = |expires_at: u64| {
        let v = json!({
            "access_token": jwt(TENANT, expires_at, 1), "refresh_token": null,
            "expires_at": expires_at, "scope": "x", "binding": s.bind,
        });
        r.rt.secrets.seal(PURPOSE_OAUTH, &v.to_string())
    };
    // 61 seconds left: used. 60 seconds left: renewed. Less, or ended: renewed.
    assert!(usable(&r.rt, &seal(at + 61), &s, None, at).is_some());
    assert!(usable(&r.rt, &seal(at + 60), &s, None, at).is_none());
    assert!(usable(&r.rt, &seal(at + 59), &s, None, at).is_none());
    assert!(usable(&r.rt, &seal(at), &s, None, at).is_none());
    assert!(usable(&r.rt, &seal(at - 5), &s, None, at).is_none());
    // The token a call was just refused with is not used again, however long it has left.
    let good = seal(at + 3600);
    let token = jwt(TENANT, at + 3600, 1);
    assert!(usable(&r.rt, &good, &s, None, at).is_some());
    assert!(usable(&r.rt, &good, &s, Some(&token), at).is_none());
    // Nothing, or something that is not ours, is no token.
    assert!(usable(&r.rt, "", &s, None, at).is_none());
    assert!(usable(&r.rt, "e2.not-a-sealed-value", &s, None, at).is_none());
}

#[test]
fn a_token_is_reused_until_it_is_inside_the_margin() {
    let r = rig();
    for _ in 0..3 {
        r.get("/v1.0/users").unwrap();
    }
    assert_eq!(r.token_requests().len(), 1, "one token for three calls");
    assert_eq!(r.api_requests().len(), 3);
    // A token that lives 30 seconds is inside the margin when it arrives: every call asks.
    let r = rig_with(Behaviour {
        expires_in: 30,
        ..Behaviour::default()
    });
    for _ in 0..3 {
        r.get("/v1.0/users").unwrap();
    }
    assert_eq!(r.token_requests().len(), 3);
}

#[test]
fn a_token_that_lives_just_over_the_margin_is_renewed_when_the_margin_comes() {
    let r = rig_with(Behaviour {
        expires_in: 62,
        ..Behaviour::default()
    });
    r.get("/v1.0/users").unwrap();
    r.get("/v1.0/users").unwrap();
    assert_eq!(r.token_requests().len(), 1, "62 seconds left is used");
    std::thread::sleep(Duration::from_millis(2200));
    r.get("/v1.0/users").unwrap();
    assert_eq!(
        r.token_requests().len(),
        2,
        "under 60 seconds left is renewed"
    );
}

#[test]
fn a_token_ends_by_the_exp_it_names_when_the_service_says_longer() {
    let r = rig_with(Behaviour {
        expires_in: 3600,
        exp_in: 30,
        ..Behaviour::default()
    });
    r.get("/v1.0/users").unwrap();
    r.get("/v1.0/users").unwrap();
    assert_eq!(r.token_requests().len(), 2);
}

#[test]
fn a_resealed_token_is_read_like_the_first() {
    // The token is a sealed value of the connection like the credentials, opened by its
    // purpose, so a copy that `obop secrets rotate` re-sealed is read the same (the rotation
    // itself is tested in obop-ops).
    let r = rig();
    r.get("/v1.0/users").unwrap();
    let sealed = r.stored();
    let text = r.rt.secrets.open(PURPOSE_OAUTH, &sealed).unwrap();
    let again = r.rt.secrets.seal(PURPOSE_OAUTH, &text);
    assert_ne!(again, sealed, "a seal is never the same twice");
    let mut f = obop_storage::Fields::new();
    f.insert("oauth_tokens".into(), again.into());
    r.b.update(CONNECTION, "c1", &f).unwrap();
    r.get("/v1.0/users").unwrap();
    assert_eq!(
        r.token_requests().len(),
        1,
        "a re-sealed token was not read"
    );
}

// ---- one request for many callers ------------------------------------------------------------

#[test]
fn twenty_four_threads_make_one_token_request() {
    let r = rig_with(Behaviour {
        token_delay_ms: 200,
        ..Behaviour::default()
    });
    let mut threads = Vec::new();
    for _ in 0..24 {
        let rt = r.rt.clone();
        let url = r.url("/v1.0/users");
        threads.push(std::thread::spawn(move || {
            let mut s = rt.session("c1", "graph.read").expect("the session opens");
            let reply = s.call(CallRequest::get(url)).expect("the call is answered");
            s.finish(1);
            reply.status
        }));
    }
    for t in threads {
        assert_eq!(t.join().unwrap(), 200);
    }
    assert_eq!(r.token_requests().len(), 1);
    assert_eq!(r.api_requests().len(), 24);
}

#[test]
fn eight_threads_whose_sign_in_is_refused_make_one_failing_request() {
    // The service refuses the client secret. The callers that wait for the one that fetches get
    // its failure; they do not each send a failing request of their own.
    let r = rig_with(Behaviour {
        token_delay_ms: 300,
        token_answer: Some((400, r#"{"error":"invalid_client"}"#.to_string())),
        ..Behaviour::default()
    });
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let mut threads = Vec::new();
    for _ in 0..8 {
        let rt = r.rt.clone();
        let url = r.url("/v1.0/users");
        let barrier = barrier.clone();
        threads.push(std::thread::spawn(move || {
            barrier.wait();
            match rt.session("c1", "graph.read") {
                Err(e) => e.reason().to_string(),
                Ok(mut s) => {
                    let e = s.call(CallRequest::get(url)).unwrap_err();
                    s.fail(&e);
                    e.reason().to_string()
                }
            }
        }));
    }
    for t in threads {
        let reason = t.join().unwrap();
        assert!(!reason.contains(&secret()), "{reason}");
    }
    assert_eq!(
        r.token_requests().len(),
        1,
        "each waiting caller sent its own failing request"
    );
    assert!(r.api_requests().is_empty());
    // Eight failed runs in a row put the connection in "error" until someone has looked; the
    // operator looks and connects it again.
    assert_eq!(Connection::load(&*r.b, "c1").unwrap().state, "error");
    r.set_state("connected");
    // A later caller, after the failure, asks again: the failure is not remembered for good.
    r.how.lock().unwrap().token_answer = None;
    assert_eq!(r.get("/v1.0/users").unwrap().status, 200);
    assert_eq!(r.token_requests().len(), 2);
}

#[test]
fn a_caller_that_waited_across_a_failure_takes_the_token_stored_after_it() {
    // B waits for its turn. Meanwhile a fetch fails, and then a later caller stores a good token
    // before B gets its turn (the mutex is not fair). B takes that token, not the old failure.
    let r = rig();
    let gate = r.rt.renewals.of("c1");
    let turn = gate.turn.lock().unwrap();
    let rt = r.rt.clone();
    let url = r.url("/v1.0/users");
    let waiter = std::thread::spawn(move || {
        let mut s = rt.session("c1", "graph.read").expect("the session opens");
        let reply = s.call(CallRequest::get(url));
        s.finish(1);
        reply.map(|x| x.status).map_err(|e| e.reason().to_string())
    });
    std::thread::sleep(Duration::from_millis(500));
    *gate.last.lock().unwrap() = Some(TokenError::Other("the sign-in failed".into()));
    gate.failures.fetch_add(1, Ordering::SeqCst);
    let c = Connection::load(&*r.b, "c1").unwrap();
    let v = json!({
        "access_token": jwt(TENANT, now() + 3600, 7), "refresh_token": null,
        "expires_at": now() + 3600, "scope": "x", "binding": r.settings().bind,
    });
    r.rt.store_tokens_text(&c, &v.to_string()).unwrap();
    drop(turn);
    assert_eq!(waiter.join().unwrap(), Ok(200));
    assert!(r.token_requests().is_empty(), "the waiter fetched again");
    let api = r.api_requests();
    let bearer = header(&api[0], "authorization").unwrap();
    assert_eq!(jti_of(bearer.strip_prefix("Bearer ").unwrap()), 7);
}

#[test]
fn a_caller_that_waited_across_a_failure_and_finds_no_token_gets_that_failure() {
    let r = rig();
    let gate = r.rt.renewals.of("c1");
    let turn = gate.turn.lock().unwrap();
    let rt = r.rt.clone();
    let url = r.url("/v1.0/users");
    let waiter = std::thread::spawn(move || {
        let mut s = rt.session("c1", "graph.read").expect("the session opens");
        let reply = s.call(CallRequest::get(url));
        s.finish(1);
        reply.map(|x| x.status).map_err(|e| e.reason().to_string())
    });
    std::thread::sleep(Duration::from_millis(500));
    *gate.last.lock().unwrap() = Some(TokenError::Other("the sign-in failed".into()));
    gate.failures.fetch_add(1, Ordering::SeqCst);
    drop(turn);
    let reason = waiter.join().unwrap().unwrap_err();
    assert!(reason.contains("the sign-in failed"), "{reason}");
    assert!(r.token_requests().is_empty(), "the waiter fetched again");
}

#[test]
fn a_lease_that_is_never_released_ends_by_its_expiry() {
    let r = rig();
    // A process that died while it was fetching: its lease is still there, and ends in 400 ms.
    r.b.kv_put("connectors.token:c1", "a-dead-process", Some(400))
        .unwrap();
    let started = Instant::now();
    assert_eq!(r.get("/v1.0/users").unwrap().status, 200);
    assert!(
        started.elapsed() >= Duration::from_millis(300),
        "the caller did not wait for the lease: {:?}",
        started.elapsed()
    );
    assert_eq!(r.token_requests().len(), 1);
    assert_eq!(
        r.b.kv_get("connectors.token:c1").unwrap(),
        None,
        "the lease of the one that fetched is let go"
    );
}

#[test]
fn a_caller_that_does_not_get_the_lease_reads_the_token_the_holder_stored() {
    let r = rig();
    // Another process is fetching.
    r.b.kv_put("connectors.token:c1", "another-process", Some(30_000))
        .unwrap();
    let c = Connection::load(&*r.b, "c1").unwrap();
    let bind = r.settings().bind;
    let rt = r.rt.clone();
    let holder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(250));
        let v = json!({
            "access_token": jwt(TENANT, now() + 3600, 42), "refresh_token": null,
            "expires_at": now() + 3600, "scope": "x", "binding": bind,
        });
        rt.store_tokens_text(&c, &v.to_string()).unwrap();
    });
    assert_eq!(r.get("/v1.0/users").unwrap().status, 200);
    holder.join().unwrap();
    assert!(r.token_requests().is_empty(), "the waiter fetched as well");
    let api = r.api_requests();
    let bearer = header(&api[0], "authorization").unwrap();
    assert_eq!(jti_of(bearer.strip_prefix("Bearer ").unwrap()), 42);
    // The lease is not ours and is left alone.
    assert!(r.b.kv_get("connectors.token:c1").unwrap().is_some());
}

// ---- a 401 -----------------------------------------------------------------------------------

#[test]
fn one_401_fetches_one_new_token_and_repeats_once() {
    let r = rig_with(Behaviour {
        graph_accepts_from: 2,
        ..Behaviour::default()
    });
    let mut s = r.open().unwrap();
    let reply = s
        .call(CallRequest::post(
            r.url("/v1.0/$batch"),
            "application/json",
            br#"{"requests":[]}"#.to_vec(),
        ))
        .unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(r.token_requests().len(), 2);
    let api = r.api_requests();
    assert_eq!(api.len(), 2);
    let used: Vec<usize> = api
        .iter()
        .map(|q| {
            jti_of(
                header(q, "authorization")
                    .unwrap()
                    .strip_prefix("Bearer ")
                    .unwrap(),
            )
        })
        .collect();
    assert_eq!(used, vec![1, 2]);
    assert!(
        api[1].ends_with(r#"{"requests":[]}"#),
        "the body is sent again"
    );
    // The new token is kept: the next call does not ask again.
    s.call(CallRequest::get(r.url("/v1.0/users"))).unwrap();
    assert_eq!(r.token_requests().len(), 2);
    s.finish(2);
}

#[test]
fn a_second_401_is_handed_back_and_no_third_request_is_made() {
    let r = rig_with(Behaviour {
        graph_accepts_from: 99,
        ..Behaviour::default()
    });
    let mut s = r.open().unwrap();
    let e = s.call(CallRequest::get(r.url("/v1.0/users"))).unwrap_err();
    match &e {
        SessionError::Failed(f) => {
            assert_eq!(f.status, Some(401));
            assert_eq!(f.class, RetryClass::Permanent);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(r.token_requests().len(), 2);
    assert_eq!(r.api_requests().len(), 2);
    // Read through `exchange`, the 401 is the module's to see.
    let reply = s.exchange(CallRequest::get(r.url("/v1.0/users"))).unwrap();
    assert_eq!(reply.status, 401);
    s.fail(&e);
}

#[test]
fn eight_threads_refused_with_one_token_ask_for_one_new_token() {
    let r = rig_with(Behaviour {
        graph_accepts_from: 2,
        token_delay_ms: 100,
        ..Behaviour::default()
    });
    let mut threads = Vec::new();
    for _ in 0..8 {
        let rt = r.rt.clone();
        let url = r.url("/v1.0/users");
        threads.push(std::thread::spawn(move || {
            let mut s = rt.session("c1", "graph.read").unwrap();
            let status = s.call(CallRequest::get(url)).unwrap().status;
            s.finish(1);
            status
        }));
    }
    for t in threads {
        assert_eq!(t.join().unwrap(), 200);
    }
    assert_eq!(
        r.token_requests().len(),
        2,
        "one token that was refused, one that replaced it"
    );
}

// ---- hosts -----------------------------------------------------------------------------------

#[test]
fn only_the_sign_in_host_and_the_graph_host_can_be_reached() {
    let p = crate::catalog::provider(GRAPH_APP).unwrap();
    assert_eq!(
        p.allowed_hosts,
        vec!["login.microsoftonline.com", "graph.microsoft.com"]
    );
    assert_eq!(p.auth_kind, "oauth2_app");
    assert_eq!(p.engine, crate::catalog::Engine::Native);
    let def = p.app_only.clone().unwrap();
    assert_eq!(def.authority, "https://login.microsoftonline.com");
    assert_eq!(
        token_url(&def, TENANT),
        format!("https://login.microsoftonline.com/{TENANT}/oauth2/v2.0/token")
    );
    assert_eq!(
        authority_host(&def).as_deref(),
        Some("login.microsoftonline.com")
    );
    let hosts: Vec<String> = p.allowed_hosts.iter().map(|h| h.to_string()).collect();
    let client = Client::new(ClientConfig::default());
    for ok in [
        "https://graph.microsoft.com/v1.0/users",
        "https://login.microsoftonline.com/x/oauth2/v2.0/token",
        "https://GRAPH.microsoft.com/v1.0/me",
    ] {
        assert!(client.check_shape(ok, &hosts).is_ok(), "{ok}");
    }
    for bad in [
        "https://evil.example.net/v1.0/users",
        "https://graph.microsoft.com.evil.example/v1.0/users",
        "https://evilgraph.microsoft.com/v1.0/users",
        "https://graph.microsoft.com@evil.example/v1.0/users",
        "https://login.microsoftonline.us/x/oauth2/v2.0/token",
        "http://graph.microsoft.com/v1.0/users",
        "https://127.0.0.1/",
    ] {
        assert!(client.check_shape(bad, &hosts).is_err(), "{bad}");
    }
    // The provider passes the rules a build's provider has to pass.
    assert!(validate_contributed(&p, &[]).is_ok());
}

#[test]
fn a_call_to_another_host_is_refused_before_a_token_is_asked_for() {
    // The real catalogue and a client that does not allow loopback: a request that left would be
    // a request to Microsoft, and none may.
    let (_, b) = obop_storage::testing::Flaky::memory();
    let rt = Runtime::with_providers(
        b.clone(),
        Arc::new(Dispatcher::new()),
        SecretBox::for_tests(),
        Config::default(),
        crate::catalog::providers(),
        None,
    );
    let sealed = rt.seal_credentials(json!({"client_secret": secret()}).as_object().unwrap());
    put(
        &b,
        CONNECTION,
        "g1",
        json!({
            "name": "Graph", "provider": GRAPH_APP, "state": "connected",
            "owner_scope": "instance", "owner_user": "root", "owner_groups": "",
            "config": json!({"tenant_id": TENANT, "client_id": "app-1"}).to_string(),
            "credentials": sealed, "oauth_tokens": "", "policy": "",
        }),
    );
    put(
        &b,
        CONSENT,
        "k1",
        json!({"connection": "g1", "state": "active", "classes": "internal,public_directory"}),
    );
    put(
        &b,
        PROVIDER_POLICY,
        "pp",
        json!({"provider": GRAPH_APP, "enabled": true, "dpa_recorded": true}),
    );
    let mut s = rt.session("g1", "graph.read").expect("the session opens");
    assert_eq!(
        s.hosts().to_vec(),
        vec![
            "login.microsoftonline.com".to_string(),
            "graph.microsoft.com".to_string()
        ]
    );
    for url in [
        "https://evil.example.net/v1.0/users",
        "https://graph.microsoft.com.evil.example/v1.0/users",
        "http://graph.microsoft.com/v1.0/users",
        "https://graph.microsoft.com:8443@evil.example/",
    ] {
        match s.call(CallRequest::get(url)) {
            Err(SessionError::Failed(f)) => {
                assert_eq!(f.kind, FailureKind::Request, "{url}");
                assert_eq!(f.class, RetryClass::Permanent, "{url}");
            }
            other => panic!("{url}: {other:?}"),
        }
    }
    // No token was asked for: nothing is stored, and a request would have gone to the network.
    let c = Connection::load(&*b, "g1").unwrap();
    assert!(c.oauth_tokens.is_empty());
    s.finish(0);
}

#[test]
fn a_build_that_brings_an_app_only_provider_must_name_its_sign_in_host_among_its_hosts() {
    let mut p = provider(1);
    p.allowed_hosts = vec!["login.example.net"];
    p.app_only = Some(AppOnlyDef {
        authority: "https://other.example.net",
        scope: "x/.default",
    });
    let e = validate_contributed(&p, &[]).unwrap_err().to_string();
    assert!(
        e.contains("graphtest") && e.contains("sign-in service"),
        "{e}"
    );
    // The address is https with no path, and the host is one of the provider's.
    for authority in [
        "http://login.example.net",
        "https://login.example.net/tenant",
        "https://login.example.net//",
        "login.example.net",
    ] {
        let mut p = provider(1);
        p.allowed_hosts = vec!["login.example.net"];
        p.app_only = Some(AppOnlyDef {
            authority,
            scope: "x/.default",
        });
        assert!(validate_contributed(&p, &[]).is_err(), "{authority}");
    }
    let mut good = provider(1);
    good.allowed_hosts = vec!["login.example.net"];
    good.app_only = Some(AppOnlyDef {
        authority: "https://login.example.net",
        scope: "x/.default",
    });
    assert!(validate_contributed(&good, &[]).is_ok());
    let mut no_def = good.clone();
    no_def.app_only = None;
    assert!(validate_contributed(&no_def, &[]).is_err());
    let mut stray = good.clone();
    stray.auth_kind = "api_key";
    assert!(validate_contributed(&stray, &[]).is_err());
    let mut no_secret = good.clone();
    no_secret.config.retain(|f| f.key != "client_secret");
    assert!(validate_contributed(&no_secret, &[]).is_err());
}

// ---- the client secret -----------------------------------------------------------------------

#[test]
fn the_client_secret_is_read_from_the_sealed_credentials_only() {
    let r = rig();
    // Nothing sealed; the name is in the readable settings: it is not used.
    let mut f = obop_storage::Fields::new();
    f.insert("credentials".into(), "".into());
    f.insert(
        "config".into(),
        json!({"tenant_id": TENANT, "client_id": "app-1", "client_secret": secret()})
            .to_string()
            .into(),
    );
    r.b.update(CONNECTION, "c1", &f).unwrap();
    let e = r.get("/v1.0/users").unwrap_err();
    assert!(e.reason().contains("no client secret"), "{}", e.reason());
    assert!(r.token_requests().is_empty(), "a token was asked for");
}

#[test]
fn the_client_secret_is_in_no_error_and_no_log() {
    let r = rig();
    // The sign-in service echoes the secret it was given, in the shapes of an error.
    for (status, body) in [
        (
            401,
            format!(
                r#"{{"error":"invalid_client","error_description":"bad {}"}}"#,
                secret()
            ),
        ),
        (500, format!("<html>the secret {} failed</html>", secret())),
        (200, format!(r#"{{"note":"{}"}}"#, secret())),
    ] {
        r.how.lock().unwrap().token_answer = Some((status, body));
        let e = r.get("/v1.0/users").unwrap_err();
        assert!(!e.reason().contains(&secret()), "{}", e.reason());
        assert!(!e.to_string().contains(&secret()));
    }
    // A failed sign-in is not a call: the API saw nothing.
    assert!(r.api_requests().is_empty());
    // A session that opened and failed is in the run, and the secret is in no row.
    let mut s = r.open().unwrap();
    let e = s.call(CallRequest::get(r.url("/v1.0/users"))).unwrap_err();
    s.fail(&e);
    let all = r.everything_stored();
    assert!(
        !all.contains(&secret()),
        "the client secret is stored in the clear"
    );
}

#[test]
fn a_refused_sign_in_says_whether_it_may_pass() {
    let r = rig();
    let cases: [(u16, &str, RetryClass); 4] = [
        (400, r#"{"error":"invalid_client"}"#, RetryClass::Permanent),
        (401, r#"{"error":"invalid_client"}"#, RetryClass::Permanent),
        (503, "<html>gateway</html>", RetryClass::Retriable),
        (
            429,
            r#"{"error":"temporarily_unavailable"}"#,
            RetryClass::Retriable,
        ),
    ];
    for (status, body, class) in cases {
        r.how.lock().unwrap().token_answer = Some((status, body.to_string()));
        let e = r.get("/v1.0/users").unwrap_err();
        assert_eq!(e.class(), class, "{status}: {}", e.reason());
    }
    assert!(r.stored().is_empty());
}

#[test]
fn a_revoked_connection_gets_no_new_token() {
    let r = rig();
    r.get("/v1.0/users").unwrap();
    assert_eq!(r.token_requests().len(), 1);
    // A revocation forgets the credentials and the token: the open session cannot ask again.
    let mut s = r.open().unwrap();
    r.rt.revoke("c1").unwrap();
    let e = s.call(CallRequest::get(r.url("/v1.0/users"))).unwrap_err();
    assert!(e.reason().contains("no client secret"), "{}", e.reason());
    // And once the connection is marked revoked, it is not connected.
    r.set_state("revoked");
    let e = s.call(CallRequest::get(r.url("/v1.0/users"))).unwrap_err();
    assert!(e.reason().contains("not connected"), "{}", e.reason());
    assert_eq!(r.token_requests().len(), 1);
    assert!(r.stored().is_empty());
    s.finish(0);
}

#[test]
fn the_hosts_of_an_app_only_session_are_the_providers_own() {
    let r = rig();
    let c = Connection::load(&*r.b, "c1").unwrap();
    let p = r.rt.provider("graphtest").unwrap();
    assert_eq!(
        session_hosts(&c, &p).unwrap(),
        vec!["127.0.0.1".to_string()]
    );
}
