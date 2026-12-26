//! Sign in with Google on an instance (D125) over HTTP, against a stand-in for Google on loopback
//! (token endpoint, key set, signed id tokens), with the real router, the real identity provider
//! and the hardened egress client. The stand-in is not Google and proves nothing about Google.

use super::*;
use obop_auth::oidc::soft::KID;
use obop_commands::{GoogleSsoChange, NewUser};

const G_CLIENT: &str = "e2e-client-0001.apps.googleusercontent.com";
const G_SECRET: &str = "google-test-client-secret-5b2a";
const DOMAIN: &str = "example.test";

// ---- the stand-in ------------------------------------------------------------------------------

/// Who says yes on Google's page.
#[derive(Clone)]
struct Who {
    sub: &'static str,
    email: &'static str,
    hd: Option<&'static str>,
}

fn who(sub: &'static str, email: &'static str) -> Who {
    Who {
        sub,
        email,
        hd: Some(DOMAIN),
    }
}

struct Pending {
    nonce: String,
    challenge: String,
    who: Who,
}

#[derive(Default)]
struct GState {
    issued: HashMap<String, Pending>,
    n: u32,
    /// Seconds past `T0` of the clock the id tokens are stamped with.
    later: u64,
}

struct Google {
    port: u16,
    st: Arc<Mutex<GState>>,
}

impl Google {
    fn start() -> Google {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let st = Arc::new(Mutex::new(GState::default()));
        let state = st.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { break };
                let state = state.clone();
                std::thread::spawn(move || {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        let n = s.read(&mut chunk).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        let text = String::from_utf8_lossy(&buf).to_string();
                        if let Some((head, body)) = text.split_once("\r\n\r\n") {
                            let want = head
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                                })
                                .unwrap_or(0);
                            if body.len() >= want {
                                break;
                            }
                        }
                    }
                    let req = String::from_utf8_lossy(&buf).to_string();
                    let mut it = req.lines().next().unwrap_or("").split(' ');
                    let (method, path) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
                    let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
                    let (status, out) = Google::answer(&state, method, path, body);
                    let reply = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                        out.len()
                    );
                    let _ = s.write_all(reply.as_bytes());
                });
            }
        });
        Google { port, st }
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn answer(st: &Mutex<GState>, method: &str, path: &str, body: &str) -> (u16, String) {
        let stand = StandIn::new();
        match (method, path) {
            ("GET", "/oauth2/v3/certs") => (200, stand.jwks()),
            ("POST", "/token") => {
                let f = pairs(body);
                let code = f.get("code").cloned().unwrap_or_default();
                let later = st.lock().unwrap().later;
                let Some(p) = st.lock().unwrap().issued.remove(&code) else {
                    return (400, json!({"error": "invalid_grant"}).to_string());
                };
                let ok = f.get("client_id").map(String::as_str) == Some(G_CLIENT)
                    && f.get("client_secret").map(String::as_str) == Some(G_SECRET)
                    && f.get("redirect_uri").map(String::as_str) == Some(CALLBACK)
                    && f.get("code_verifier")
                        .is_some_and(|v| obop_connectors::oauth::challenge_of(v) == p.challenge);
                if !ok {
                    return (400, json!({"error": "invalid_client"}).to_string());
                }
                let mut claims = json!({
                    "iss": "https://accounts.google.com", "aud": G_CLIENT, "sub": p.who.sub,
                    "email": p.who.email, "email_verified": true, "nonce": p.nonce,
                    "iat": T0 + later, "exp": T0 + later + 3600,
                });
                if let Some(hd) = p.who.hd {
                    claims["hd"] = J::from(hd);
                }
                let token = stand.sign(&json!({"alg": "RS256", "typ": "JWT", "kid": KID}), &claims);
                (
                    200,
                    json!({"token_type": "Bearer", "id_token": token}).to_string(),
                )
            }
            _ => (404, json!({"error": "not found"}).to_string()),
        }
    }

    /// The person says yes: checks the authorization request and returns the callback address.
    fn authorize(&self, location: &str, person: &Who) -> String {
        let (base, q) = location.split_once('?').expect("a query");
        assert_eq!(base, format!("{}/o/oauth2/v2/auth", self.base()));
        let p = pairs(q);
        assert_eq!(p["client_id"], G_CLIENT);
        assert_eq!(p["response_type"], "code");
        assert_eq!(p["scope"], "openid email");
        assert_eq!(p["prompt"], "select_account");
        assert_eq!(p["code_challenge_method"], "S256");
        assert_eq!(p["redirect_uri"], CALLBACK);
        let mut s = self.st.lock().unwrap();
        s.n += 1;
        let code = format!("g-code-{}", s.n);
        s.issued.insert(
            code.clone(),
            Pending {
                nonce: p["nonce"].clone(),
                challenge: p["code_challenge"].clone(),
                who: person.clone(),
            },
        );
        format!("/api/auth/oidc/callback?code={code}&state={}", p["state"])
    }
}

// ---- helpers ------------------------------------------------------------------------------------

async fn google_world(microsoft: bool, domains: &[&str]) -> (World, Google) {
    with_google(world(microsoft).await, domains)
}

fn with_google(w: World, domains: &[&str]) -> (World, Google) {
    let g = Google::start();
    w.auth.set_google_base_for_test(&g.base());
    let mut change = GoogleSsoChange::of(G_CLIENT);
    change.client_secret = Some(G_SECRET.into());
    change.allowed_domains = Some(domains.iter().map(|d| d.to_string()).collect());
    w.auth.operator_google_configure(&change).unwrap();
    (w, g)
}

/// Start at Google, say yes as `person`, come back.
async fn google_back(w: &World, g: &Google, jar: &mut Jar, person: &Who) -> Raw {
    w.forget_throttle();
    let s = w
        .send("GET", "/api/auth/oidc/start?provider=google", jar, None)
        .await;
    jar.absorb(&s);
    let uri = g.authorize(&s.location(), person);
    w.callback(jar, &uri).await
}

/// The whole sign-in: the answer of the exchange.
async fn google_in(w: &World, g: &Google, person: &Who) -> J {
    let mut jar = Jar::default();
    let back = google_back(w, g, &mut jar, person).await;
    let ex = w.exchange(&mut jar, &code_of(&back)).await;
    assert_eq!(ex.status, 200, "{}", ex.body);
    ex.json()
}

async fn google_refused(w: &World, g: &Google, person: &Who, why: &str) {
    let mut jar = Jar::default();
    let back = google_back(w, g, &mut jar, person).await;
    failed(&back, "failed");
    let lines = w.events("oidc_refused");
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Google: ") && l.contains(why)),
        "no refusal saying {why:?}: {lines:?}"
    );
}

async fn password_status(w: &World, user: &str, password: &str) -> (u16, J) {
    post(
        &w.router,
        None,
        "/api/auth/login",
        json!({"username": user, "password": password}),
    )
    .await
}

/// An account whose temporary password nobody changed.
fn add_newcomer(w: &World, name: &str, temporary: &str) {
    let groups = ["base.user".to_string()];
    w.auth
        .operator_create_user(
            &NewUser {
                name,
                password: Some(temporary),
                groups: &groups,
                must_change_password: true,
            },
            &groups,
        )
        .unwrap();
}

fn account(w: &World, name: &str) -> J {
    J::Object(
        w.app
            .store
            .backend()
            .get("auth_user", name)
            .unwrap()
            .unwrap(),
    )
}

// ---- the tests -------------------------------------------------------------------------------

#[tokio::test]
async fn google_pins_the_identity_once_and_leaves_the_microsoft_binding_alone() {
    let (w, g) = google_world(true, &[DOMAIN]).await;
    let s = w.send("GET", "/api/auth/sso", &Jar::default(), None).await;
    assert_eq!(s.json(), json!({"enabled": true, "google": true}));
    let bob = who("sub-bob", "bob@example.test");
    // Nobody is connected yet: no account is matched by its name or made.
    google_refused(&w, &g, &bob, "no account waits").await;
    w.auth
        .operator_google_bind("bob", "Bob@Example.test")
        .unwrap();
    let ex = google_in(&w, &g, &bob).await;
    let token = ex["token"].as_str().unwrap().to_string();
    let (s, _) = send(&w.router, "GET", Some(&token), "/api/meta", json!({})).await;
    assert_eq!(s, 200);
    assert!(
        w.events("oidc_bind")
            .iter()
            .any(|l| l.starts_with("Google: connected to bob@example.test"))
    );
    assert!(
        w.events("oidc_login")
            .iter()
            .any(|l| l.starts_with("signed in with Google"))
    );
    // Google's `sub` is what is matched now: a new address of the same account still signs in,
    // and the old address on another account at Google does not.
    google_in(&w, &g, &who("sub-bob", "robert@example.test")).await;
    google_refused(
        &w,
        &g,
        &who("sub-other", "bob@example.test"),
        "no account waits",
    )
    .await;
    let status = w.auth.operator_google_status().unwrap();
    assert_eq!(status["accounts"][0]["state"], "connected");
    assert_eq!(status["accounts"][0]["email"], "robert@example.test");
    // A Google sign-in is no proof of the Microsoft binding.
    let ms = w.auth.operator_sso_status().unwrap();
    let row = ms["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "bob")
        .unwrap();
    assert!(row["last_login_at"].is_null(), "{row}");
    // Microsoft signs in as before, and the password works as before.
    let mut jar = Jar::default();
    let back = w.sign_in(&mut jar, BOB_OID).await;
    assert_eq!(w.exchange(&mut jar, &code_of(&back)).await.status, 200);
    assert_eq!(password_status(&w, "bob", PW).await.0, 200);
    w.assert_nowhere(G_SECRET);
}

#[tokio::test]
async fn google_refuses_the_domain_the_address_the_wait_and_the_account() {
    let (w, g) = google_world(true, &[DOMAIN]).await;
    w.auth
        .operator_google_bind("bob", "bob@example.test")
        .unwrap();
    let other = Who {
        sub: "sub-bob",
        email: "bob@example.test",
        hd: Some("other.test"),
    };
    google_refused(&w, &g, &other, "allowed Google Workspace domain").await;
    let none = Who { hd: None, ..other };
    google_refused(&w, &g, &none, "allowed Google Workspace domain").await;

    // With every account allowed, an address Google does not own is still not believed.
    let mut change = GoogleSsoChange::of(G_CLIENT);
    change.allowed_domains = Some(Vec::new());
    w.auth.operator_google_configure(&change).unwrap();
    google_refused(&w, &g, &none, "not the authority").await;

    // A disabled account.
    w.auth.operator_set_disabled("bob", true).unwrap();
    google_refused(&w, &g, &who("sub-bob", "bob@example.test"), "disabled").await;
    w.auth.operator_set_disabled("bob", false).unwrap();

    // Microsoft only refuses Google, at the pin and at connecting.
    w.auth
        .operator_google_bind("ada", "ada@example.test")
        .unwrap();
    ada_sso_only(&w).await;
    google_refused(
        &w,
        &g,
        &who("sub-ada", "ada@example.test"),
        "Microsoft only",
    )
    .await;
    let e = w
        .auth
        .operator_google_bind("ada", "ada@example.test")
        .unwrap_err();
    assert!(e.contains("Microsoft only"), "{e}");

    // One address waits for one account.
    let e = w
        .auth
        .operator_google_bind("root2", "bob@example.test")
        .unwrap_err();
    assert!(e.contains("another account"), "{e}");

    // A connection waits 14 days.
    w.auth.set_clock_for_test(T0 + 15 * 86_400);
    g.st.lock().unwrap().later = 15 * 86_400;
    google_refused(
        &w,
        &g,
        &who("sub-bob", "bob@example.test"),
        "waited too long",
    )
    .await;
    let status = w.auth.operator_google_status().unwrap();
    let bob = status["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "bob")
        .unwrap();
    assert_eq!(bob["state"], "expired");
}

#[tokio::test]
async fn google_asks_an_administrator_for_the_second_factor() {
    let (w, g) = google_world(false, &[]).await;
    // boss has no second factor: whoever held the address could enrol one of their own.
    w.auth
        .operator_google_bind("boss", "boss@example.test")
        .unwrap();
    google_refused(
        &w,
        &g,
        &who("sub-boss", "boss@example.test"),
        "needs a second factor",
    )
    .await;
    // root1 has one: the pin works and the second step is still asked.
    w.auth
        .operator_google_bind("root1", "root1@example.test")
        .unwrap();
    let ex = google_in(&w, &g, &who("sub-root1", "root1@example.test")).await;
    assert_eq!(ex["mfa_required"], true, "{ex}");
    assert!(ex.get("token").is_none(), "{ex}");
    // A gmail address needs no Workspace domain while every account is allowed.
    w.auth
        .operator_google_bind("bob", "bob.example@gmail.com")
        .unwrap();
    let gmail = Who {
        sub: "sub-bob",
        email: "bob.example@gmail.com",
        hd: None,
    };
    assert!(google_in(&w, &g, &gmail).await["token"].is_string());
}

#[tokio::test]
async fn google_takes_away_a_temporary_password_nobody_changed_and_a_reset_gives_one_back() {
    const TEMP: &str = "a temporary password 1";
    let (w, g) = google_world(false, &[DOMAIN]).await;
    let groups = ["base.user".to_string()];
    w.auth
        .operator_create_user(
            &NewUser {
                name: "nina",
                password: Some(TEMP),
                groups: &groups,
                must_change_password: true,
            },
            &groups,
        )
        .unwrap();
    // Whoever has the temporary password is signed in (to choose one of their own).
    let (s, b) = password_status(&w, "nina", TEMP).await;
    assert_eq!(s, 200, "{b}");
    let early = b["token"].as_str().unwrap().to_string();
    w.auth
        .operator_google_bind("nina", "nina@example.test")
        .unwrap();
    let nina = who("sub-nina", "nina@example.test");
    let ex = google_in(&w, &g, &nina).await;
    assert!(ex.get("password_change_required").is_none(), "{ex}");
    let token = ex["token"].as_str().unwrap().to_string();
    let (s, meta) = send(&w.router, "GET", Some(&token), "/api/meta", json!({})).await;
    assert_eq!(s, 200, "{meta}");
    // The temporary password and the session made with it are gone.
    assert_eq!(password_status(&w, "nina", TEMP).await.0, 401);
    let (s, _) = send(&w.router, "GET", Some(&early), "/api/meta", json!({})).await;
    assert_eq!(s, 401);
    let u = account(&w, "nina");
    assert_eq!(u["passwordless"], true);
    assert!(u["password_hash"].is_null(), "{u}");
    // Changing a password that is not there says so.
    let (s, b) = post(
        &w.router,
        Some(&token),
        "/api/auth/password",
        json!({"current_password": TEMP, "new_password": "another long password"}),
    )
    .await;
    assert_ne!(s, 200, "{b}");
    assert!(b.to_string().contains("signs in with Google"), "{b}");
    // They can still turn on a second factor.
    let (s, b) = post(&w.router, Some(&token), "/api/auth/mfa/begin", json!({})).await;
    assert_eq!(s, 200, "{b}");

    // The way back: an administrator sets a temporary password.
    let boss = first_step(&w.router, "boss").await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, b) = post(
        &w.router,
        Some(&boss),
        "/api/auth/users/nina/reset-password",
        json!({"password": "a second temporary one"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(
        password_status(&w, "nina", "a second temporary one")
            .await
            .0,
        200
    );
    // Google still signs in, and does not take this one away: it is connected already.
    google_in(&w, &g, &nina).await;
    assert_eq!(
        password_status(&w, "nina", "a second temporary one")
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn google_commands_are_an_administrators_and_disconnecting_ends_sessions() {
    let (w, g) = google_world(false, &[DOMAIN]).await;
    let r = &w.router;
    let boss = first_step(r, "boss").await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, b) = post(r, Some(&boss), "/api/google_sign_in/list", json!({})).await;
    assert_eq!(s, 200, "{b}");
    assert!(
        b.to_string().contains(G_CLIENT) && !b.to_string().contains(G_SECRET),
        "{b}"
    );
    // An agent may not change who can sign in, not even as a proposal that is approved.
    let (_, t) = post(
        r,
        Some(&boss),
        "/api/auth/agent-token",
        json!({"scopes": ["platform.admin"]}),
    )
    .await;
    let agent = t["token"].as_str().unwrap().to_string();
    let (s, b) = post(
        r,
        Some(&agent),
        "/api/google_sign_in/configure",
        json!({"client_id": G_CLIENT}),
    )
    .await;
    assert_ne!(s, 200, "{b}");
    let (s, b) = post(
        r,
        Some(&boss),
        "/api/user_account/bind_google",
        json!({"id": "bob", "email": "bob@example.test"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["value"]["google_state"], "waiting", "{b}");
    let ex = google_in(&w, &g, &who("sub-bob", "bob@example.test")).await;
    let token = ex["token"].as_str().unwrap().to_string();
    let (s, b) = post(
        r,
        Some(&boss),
        "/api/user_account/unbind_google",
        json!({"id": "bob"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["value"]["google_state"], "", "{b}");
    let (s, _) = send(r, "GET", Some(&token), "/api/meta", json!({})).await;
    assert_eq!(s, 401, "disconnecting ends the sessions");
    google_refused(
        &w,
        &g,
        &who("sub-bob", "bob@example.test"),
        "no account waits",
    )
    .await;

    // Switched off: no button and no round trip.
    let (s, b) = post(
        r,
        Some(&boss),
        "/api/google_sign_in/configure",
        json!({"client_id": G_CLIENT, "enabled": false}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let s = w.send("GET", "/api/auth/sso", &Jar::default(), None).await;
    assert_eq!(s.json(), json!({"enabled": false}));
    let start = w
        .send(
            "GET",
            "/api/auth/oidc/start?provider=google",
            &Jar::default(),
            None,
        )
        .await;
    failed(&start, "unavailable");
    let (s, b) = post(r, Some(&boss), "/api/google_sign_in/clear", json!({})).await;
    assert_eq!(s, 200, "{b}");
}

#[tokio::test]
async fn google_follows_an_account_that_moves_to_another_domain() {
    let (w, g) = google_world(false, &["old.test"]).await;
    w.auth.operator_google_bind("bob", "bob@old.test").unwrap();
    let mut bob = Who {
        sub: "sub-bob",
        email: "bob@old.test",
        hd: Some("old.test"),
    };
    google_in(&w, &g, &bob).await;
    let mut change = GoogleSsoChange::of(G_CLIENT);
    change.allowed_domains = Some(vec!["new.test".into()]);
    w.auth.operator_google_configure(&change).unwrap();
    google_refused(&w, &g, &bob, "allowed Google Workspace domain").await;
    bob.email = "bob@new.test";
    bob.hd = Some("new.test");
    assert!(google_in(&w, &g, &bob).await["token"].is_string());
    // With every account allowed again, one that left the Workspace signs in too.
    change.allowed_domains = Some(Vec::new());
    w.auth.operator_google_configure(&change).unwrap();
    bob.hd = None;
    assert!(google_in(&w, &g, &bob).await["token"].is_string());
}

#[tokio::test]
async fn google_writes_the_refusals_of_strangers_once_in_a_while() {
    let (w, g) = google_world(false, &[DOMAIN]).await;
    w.keep_throttle();
    for (sub, email) in [
        ("sub-1", "first@example.test"),
        ("sub-2", "second@example.test"),
        ("sub-3", "third@example.test"),
    ] {
        let mut jar = Jar::default();
        let back = google_back(&w, &g, &mut jar, &who(sub, email)).await;
        failed(&back, "failed");
    }
    let lines = w.events("oidc_refused");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("Google: no account waits for the Google address first@example.test"),
        "{lines:?}"
    );
}

#[tokio::test]
async fn google_names_itself_in_every_refusal_of_its_sign_in() {
    let (w, g) = google_world(false, &[DOMAIN]).await;
    w.auth
        .operator_google_bind("bob", "bob@example.test")
        .unwrap();
    let bob = who("sub-bob", "bob@example.test");
    let google = |why: &str| {
        let lines = w.events("oidc_refused");
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("Google: ") && l.contains(why)),
            "no line saying {why:?}: {lines:?}"
        );
    };

    // Another browser comes back, and one comes back with neither a code nor an error.
    let mut jar = Jar::default();
    w.forget_throttle();
    let s = w
        .send("GET", "/api/auth/oidc/start?provider=google", &jar, None)
        .await;
    jar.absorb(&s);
    let uri = g.authorize(&s.location(), &bob);
    failed(&w.callback(&mut Jar::default(), &uri).await, "failed");
    google("the browser that came back");
    let s = w
        .send("GET", "/api/auth/oidc/start?provider=google", &jar, None)
        .await;
    jar.absorb(&s);
    let state = pairs(s.location().split_once('?').unwrap().1)["state"].clone();
    let uri = format!("/api/auth/oidc/callback?state={state}");
    failed(&w.callback(&mut jar, &uri).await, "failed");
    google("carried no code");

    // Another browser spends the one-time code.
    let back = google_back(&w, &g, &mut jar, &bob).await;
    let ex = w.exchange(&mut Jar::default(), &code_of(&back)).await;
    assert_eq!(ex.status, 401, "{}", ex.body);
    google("another browser than the one that signed in");

    // Disabled between the callback and the exchange.
    let back = google_back(&w, &g, &mut jar, &bob).await;
    w.auth.operator_set_disabled("bob", true).unwrap();
    let ex = w.exchange(&mut jar, &code_of(&back)).await;
    assert_eq!(ex.status, 401, "{}", ex.body);
    google("disabled before the sign-in finished");
    w.auth.operator_set_disabled("bob", false).unwrap();

    // The credentials changed between the callback and the exchange.
    let back = google_back(&w, &g, &mut jar, &bob).await;
    w.auth
        .operator_set_groups(
            "bob",
            &["base.user".to_string(), "platform.admin".to_string()],
            &["base.user".to_string(), "platform.admin".to_string()],
        )
        .unwrap();
    let ex = w.exchange(&mut jar, &code_of(&back)).await;
    assert_eq!(ex.status, 401, "{}", ex.body);
    google("credentials of the account changed");

    assert!(
        w.events("oidc_refused")
            .iter()
            .all(|l| l.starts_with("Google: ")),
        "{:?}",
        w.events("oidc_refused")
    );
}

#[tokio::test]
async fn google_ends_at_the_next_sign_in_the_sessions_the_first_one_could_not() {
    use obop_storage::testing::{Flaky, Mode};
    const TEMP: &str = "a temporary password 1";
    let (flaky, backend) = Flaky::memory();
    let app = App::with_store(obop_commands::Store::over(backend));
    let w = world_on(app, false, AuthConfig::insecure_dev(), None).await;
    let (w, g) = with_google(w, &[DOMAIN]);
    add_newcomer(&w, "nina", TEMP);
    let (s, b) = password_status(&w, "nina", TEMP).await;
    assert_eq!(s, 200, "{b}");
    let early = b["token"].as_str().unwrap().to_string();
    w.auth
        .operator_google_bind("nina", "nina@example.test")
        .unwrap();
    let nina = who("sub-nina", "nina@example.test");

    // The pin is written and ending the old session is refused.
    flaky.refuse_model("auth_token", Mode::Updates);
    let mut jar = Jar::default();
    let back = google_back(&w, &g, &mut jar, &nina).await;
    assert!(
        back.location().starts_with("/#oidc_error="),
        "{}",
        back.location()
    );
    flaky.allow_models();
    assert_eq!(account(&w, "nina")["passwordless"], true);
    assert!(account(&w, "nina")["sessions_owed"]["google_pin"].is_object());

    let token = google_in(&w, &g, &nina).await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, _) = send(&w.router, "GET", Some(&early), "/api/meta", json!({})).await;
    assert_eq!(s, 401, "the session of the temporary password is ended");
    let (s, _) = send(&w.router, "GET", Some(&token), "/api/meta", json!({})).await;
    assert_eq!(s, 200);
    assert!(account(&w, "nina")["sessions_owed"].is_null());
}

#[tokio::test]
async fn google_guards_keep_a_way_in_for_administrators() {
    const TEMP: &str = "a temporary password 1";
    let (w, g) = google_world(true, &[DOMAIN]).await;
    ada_sso_only(&w).await;
    add_newcomer(&w, "nina", TEMP);
    w.auth
        .operator_google_bind("nina", "nina@example.test")
        .unwrap();
    let nina = who("sub-nina", "nina@example.test");
    let token = google_in(&w, &g, &nina).await["token"]
        .as_str()
        .unwrap()
        .to_string();
    // nina gets a second factor and becomes an administrator, without a password.
    let (s, b) = post(&w.router, Some(&token), "/api/auth/mfa/begin", json!({})).await;
    assert_eq!(s, 200, "{b}");
    let secret = obop_auth::totp::base32_decode(b["secret"].as_str().unwrap()).unwrap();
    let (s, b) = post(
        &w.router,
        Some(&token),
        "/api/auth/mfa/confirm",
        json!({"code": obop_auth::totp::code_for_step(&secret, obop_auth::totp::step_at(T0))}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let known = ["base.user".to_string(), "platform.admin".to_string()];
    w.auth
        .operator_set_groups("nina", &known[1..], &known)
        .unwrap();
    let mut jar = Jar::default();
    let back = google_back(&w, &g, &mut jar, &nina).await;
    let ex = w.exchange(&mut jar, &code_of(&back)).await;
    assert_eq!(ex.json()["mfa_required"], true, "{}", ex.body);
    let (s, b) = post(
        &w.router,
        None,
        "/api/auth/login/mfa",
        json!({
            "mfa_token": ex.json()["mfa_token"],
            "code": obop_auth::totp::code_for_step(&secret, obop_auth::totp::step_at(T0) + 1),
        }),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let admin = b["token"].as_str().unwrap().to_string();

    // nina cannot take away her own way in.
    for (uri, body) in [
        (
            "/api/google_sign_in/configure",
            json!({"client_id": G_CLIENT, "enabled": false}),
        ),
        ("/api/google_sign_in/clear", json!({})),
        ("/api/user_account/unbind_google", json!({"id": "nina"})),
    ] {
        let (s, b) = post(&w.router, Some(&admin), uri, body).await;
        assert_eq!(s, 400, "{uri}: {b}");
        assert!(b.to_string().contains("no password"), "{uri}: {b}");
    }

    // She does not count as an administrator who can sign in without Google: with root3 gone,
    // root1 is the only other one beside root2.
    let boss = first_step(&w.router, "boss").await["token"]
        .as_str()
        .unwrap()
        .to_string();
    w.auth.operator_set_disabled("root3", true).unwrap();
    let (s, b) = post(
        &w.router,
        Some(&boss),
        "/api/auth/users/root2/disable",
        json!({}),
    )
    .await;
    assert_ne!(s, 200, "{b}");
    assert!(b.to_string().contains("fewer than 2"), "{b}");

    // Nor as the last administrator.
    for name in ["root1", "root2"] {
        w.auth.operator_set_disabled(name, true).unwrap();
    }
    let e = w.auth.operator_set_disabled("boss", true).unwrap_err();
    assert!(e.contains("last enabled administrator"), "{e}");
    assert!(e.contains("sign in with Google"), "{e}");
}

#[tokio::test]
async fn google_refuses_the_first_sign_in_of_an_administrator_with_a_temporary_password() {
    let (w, g) = google_world(false, &[DOMAIN]).await;
    let boss = first_step(&w.router, "boss").await["token"]
        .as_str()
        .unwrap()
        .to_string();
    // root1 has a second factor; its password is now one an administrator handed out.
    let (s, b) = post(
        &w.router,
        Some(&boss),
        "/api/auth/users/root1/reset-password",
        json!({"password": "a temporary password 1"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    w.auth
        .operator_google_bind("root1", "root1@example.test")
        .unwrap();
    google_refused(
        &w,
        &g,
        &who("sub-root1", "root1@example.test"),
        "choose their own password",
    )
    .await;
    assert_ne!(account(&w, "root1")["passwordless"], true);
}

#[tokio::test]
async fn google_commands_are_not_a_members() {
    let (w, _g) = google_world(false, &[DOMAIN]).await;
    let bob = first_step(&w.router, "bob").await["token"]
        .as_str()
        .unwrap()
        .to_string();
    for (uri, body) in [
        ("/api/google_sign_in/list", json!({})),
        (
            "/api/google_sign_in/configure",
            json!({"client_id": G_CLIENT, "enabled": false}),
        ),
        ("/api/google_sign_in/clear", json!({})),
        (
            "/api/user_account/bind_google",
            json!({"id": "ada", "email": "bob@example.test"}),
        ),
        ("/api/user_account/unbind_google", json!({"id": "ada"})),
    ] {
        let (s, b) = post(&w.router, Some(&bob), uri, body).await;
        assert_eq!(s, 404, "{uri}: {b}");
    }
    let status = w.auth.operator_google_status().unwrap();
    assert_eq!(status["provider"]["enabled"], true, "{status}");
}
