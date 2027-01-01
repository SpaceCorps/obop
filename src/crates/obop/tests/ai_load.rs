//! Many people ask the assistant at once (D118, docs/ISSUES.md Z39): how long do ordinary requests
//! take meanwhile? A measurement and not a check, so it is ignored by default:
//!
//! ```text
//! cargo test -p obop --test ai_load -- --ignored --nocapture
//! ```
//!
//! It starts a real `obop serve` on a new database, the scripted model of
//! `crates/kernel/obop-agent/examples/fake_anthropic.rs` with two seconds for each answer, and signs
//! in fifty people. Then nobody, 1, 10 and 50 of them ask the assistant to list the leads at the same
//! moment (each turn is two calls to the model), while four others go on working: they list leads and
//! read the catalogue, one request after the other with a short pause. `OBOP_LOAD_BIN` names another
//! build of the server, to compare two; with `OBOP_TEST_POSTGRES_URL` set, PostgreSQL is measured too.

#[allow(dead_code)]
#[path = "../../kernel/obop-agent/examples/fake_anthropic.rs"]
mod model;

use obop_auth::Auth;
use obop_commands::Authenticator as _;
use obop_storage::testing::{TempPath, TestDb};
use serde_json::{Value as J, json};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const KEY: &str = "7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a";
const PEOPLE: usize = 50;
const LEADS: usize = 200;
const ANSWER_TAKES: Duration = Duration::from_secs(2);

/// The server process; it ends with the measurement.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Make the accounts and the leads, and return the sign-ins.
fn prepare(db: &str) -> Vec<String> {
    let backend = obop_storage::open(db).expect("open the database");
    let auth = Auth::with_test_params(backend.clone());
    let groups = [
        "crm.user".to_string(),
        "crm.manager".to_string(),
        "base.user".to_string(),
    ];
    for n in 0..LEADS {
        let mut f = obop_storage::Fields::new();
        f.insert("title".into(), json!(format!("Lead number {n}")));
        f.insert("stage".into(), json!("new"));
        backend.insert("lead", &format!("lead-{n:04}"), &f).unwrap();
    }
    (0..PEOPLE + 4)
        .map(|n| {
            let (name, pw) = (format!("person{n}"), "correct horse battery");
            auth.create_user(&name, pw, &groups).unwrap();
            auth.login(&name, pw).expect("sign in")
        })
        .collect()
}

fn start(db: &str, model_port: u16) -> (Server, u16) {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let bin =
        std::env::var("OBOP_LOAD_BIN").unwrap_or_else(|_| env!("CARGO_BIN_EXE_obop").to_string());
    let child = Command::new(bin)
        .args(["serve", "--addr", &format!("127.0.0.1:{port}"), "--db", db])
        .env("OBOP_SECRET_KEY", KEY)
        .env("OBOP_REQUIRE_MFA_FOR_ADMINS", "0")
        .env("OBOP_AI_BASE_URL", format!("http://127.0.0.1:{model_port}"))
        .env("OBOP_AI_KEY", "anything")
        .env("OBOP_CONNECTORS_ALLOW_LOOPBACK", "1")
        .env_remove("OBOP_ROLES")
        .env_remove("OBOP_BACKUP_DIR")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start obop serve");
    let server = Server(child);
    let until = Instant::now() + Duration::from_secs(120);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < until, "obop serve did not come up");
        std::thread::sleep(Duration::from_millis(100));
    }
    (server, port)
}

/// One person's browser: it keeps its connection from one request to the next.
struct Browser {
    agent: ureq::Agent,
    port: u16,
    auth: String,
}

impl Browser {
    fn new(port: u16, token: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(300)))
            .build()
            .into();
        let auth = format!("Bearer {token}");
        Self { agent, port, auth }
    }

    /// One request: the status, the body, and how long it took.
    fn ask(&self, path: &str, body: Option<&J>) -> (u16, J, Duration) {
        let (agent, auth) = (&self.agent, &self.auth);
        let url = format!("http://127.0.0.1:{}{path}", self.port);
        let began = Instant::now();
        let sent = match body {
            Some(b) => agent
                .post(&url)
                .header("authorization", auth)
                .header("content-type", "application/json")
                .send(b.to_string()),
            None => agent.get(&url).header("authorization", auth).call(),
        };
        let mut r = sent.expect("an answer");
        let text = r
            .body_mut()
            .with_config()
            .limit(64 << 20)
            .read_to_string()
            .expect("a body");
        (
            r.status().as_u16(),
            serde_json::from_str(&text).unwrap_or(J::Null),
            began.elapsed(),
        )
    }
}

fn ms(sorted: &[Duration], part: f64) -> f64 {
    let n = ((sorted.len() as f64 * part) as usize).min(sorted.len() - 1);
    sorted[n].as_secs_f64() * 1000.0
}

/// `people` ask the assistant at once while four others work. One line of the table.
fn measure(browsers: &[Browser], people: usize) {
    let over = AtomicBool::new(false);
    let (mut ordinary, mut turns, mut answered) = (Vec::new(), Vec::new(), 0);
    std::thread::scope(|s| {
        let workers: Vec<_> = browsers[PEOPLE..]
            .iter()
            .map(|who| {
                let over = &over;
                s.spawn(move || {
                    let mut took = Vec::new();
                    while !over.load(Ordering::Relaxed) {
                        let (code, _, d) = who.ask("/api/lead/list", Some(&json!({"limit": 50})));
                        assert_eq!(code, 200);
                        took.push(d);
                        let (code, _, d) = who.ask("/api/commands", None);
                        assert_eq!(code, 200);
                        took.push(d);
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    took
                })
            })
            .collect();
        let sends: Vec<_> = browsers[..people]
            .iter()
            .map(|who| {
                s.spawn(move || who.ask("/api/ai/send", Some(&json!({"text": "list the leads"}))))
            })
            .collect();
        for h in sends {
            let (code, b, d) = h.join().unwrap();
            assert_eq!(code, 200, "{b}");
            answered += usize::from(b["value"]["status"] == "ok");
            turns.push(d);
        }
        if people == 0 {
            std::thread::sleep(Duration::from_secs(5));
        }
        over.store(true, Ordering::Relaxed);
        for w in workers {
            ordinary.extend(w.join().unwrap());
        }
    });
    ordinary.sort();
    turns.sort();
    let (first, last) = match (turns.first(), turns.last()) {
        (Some(a), Some(b)) => (
            format!("{:.1} s", a.as_secs_f64()),
            format!("{:.1} s", b.as_secs_f64()),
        ),
        _ => ("-".into(), "-".into()),
    };
    println!(
        "| {people} | {answered} | {first} | {last} | {} | {:.1} ms | {:.1} ms | {:.1} ms |",
        ordinary.len(),
        ms(&ordinary, 0.5),
        ms(&ordinary, 0.95),
        ms(&ordinary, 1.0),
    );
}

fn run(what: &str, db: &str) {
    let tokens = prepare(db);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let model_port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || model::serve(listener, ANSWER_TAKES, |_| {}));
    let (_server, port) = start(db, model_port);
    let browsers: Vec<Browser> = tokens.iter().map(|t| Browser::new(port, t)).collect();
    // The first requests of a new process fill its caches; they are not what is measured.
    for who in &browsers[PEOPLE..] {
        who.ask("/api/lead/list", Some(&json!({"limit": 50})));
        who.ask("/api/commands", None);
    }
    println!("\n{what}\n");
    println!(
        "| People asking at once | Answered | First answer | Last answer | Ordinary requests meanwhile | Median | 95 % under | Slowest |"
    );
    println!("| --- | --- | --- | --- | --- | --- | --- | --- |");
    for people in [0, 1, 10, 50] {
        measure(&browsers, people);
    }
}

#[test]
#[ignore = "a measurement of about a minute: see the head of the file"]
fn many_people_ask_the_assistant_at_once() {
    let file = TempPath::new("obop-ai-load");
    run("SQLite", &file.url());
    if let Some(t) = TestDb::new() {
        run("PostgreSQL", t.url());
    }
}
