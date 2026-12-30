use obop_remote::{Prompt, input_of, instance_url, run};
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

struct Answers(Vec<&'static str>);

impl Prompt for Answers {
    fn line(&mut self, _: &str) -> Result<String, String> {
        Ok(self.0.remove(0).to_string())
    }
    fn secret(&mut self, q: &str) -> Result<String, String> {
        self.line(q)
    }
}

/// Answers each request by its path and remembers what it was sent.
fn instance() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let (mut auth, mut length) = (String::new(), 0);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let lower = line.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if lower.starts_with("authorization:") {
                    auth = line.trim().to_string();
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body = String::from_utf8(body).unwrap();
            let path = first.split(' ').nth(1).unwrap().to_string();
            log.lock().unwrap().push(format!("{path} [{auth}] {body}"));
            let (status, answer) = match path.as_str() {
                "/api/auth/login" if body.contains("right") => {
                    (200, json!({"mfa_required": true, "mfa_token": "m1"}))
                }
                "/api/auth/login" => (401, json!({"error": "wrong user name or password"})),
                "/api/auth/login/mfa" => (200, json!({"token": "sess"})),
                "/api/auth/agent-tokens" => (200, json!({"delegable": ["base.user"]})),
                "/api/auth/agent-token" => (200, json!({"token": "agt"})),
                "/api/commands" => (
                    200,
                    json!({"commands": [
                        {"id": "party.list", "description": "List parties", "needs_approval": false},
                        {"id": "invoice.post", "description": "Post", "needs_approval": true},
                    ]}),
                ),
                "/api/party/create" => (200, json!({"id": "p1"})),
                _ => (404, json!({"error": "not found"})),
            };
            let answer = answer.to_string();
            write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            )
            .unwrap();
        }
    });
    (url, seen)
}

fn temp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("obop-remote-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn chat_access_is_explicit_and_never_asks_for_business_groups() {
    for (mode, grants) in [
        ("read", json!(["chat:read"])),
        ("continue", json!(["chat:read", "chat:continue"])),
    ] {
        let (url, seen) = instance();
        let dir = temp(mode);
        let mut answers = Answers(vec!["right", "123456"]);
        run(
            &[
                "login",
                "--url",
                &url,
                "--user",
                "ada",
                "--chat-access",
                mode,
            ],
            &dir,
            &mut answers,
        )
        .unwrap();
        let log = seen.lock().unwrap().join("\n");
        assert!(log.contains(&format!(r#""scopes":{grants}"#)), "{log}");
        assert!(!log.contains("/api/auth/agent-tokens") && !log.contains("base.user"));
        std::fs::remove_dir_all(dir).unwrap();
    }
    for flags in [
        &["--chat-access", "continue", "--as-me"][..],
        &["--chat-access", "read", "--token-stdin"],
        &["--chat-access", "all"],
    ] {
        let mut args = vec!["login", "--url", "http://localhost"];
        args.extend_from_slice(flags);
        assert!(run(&args, &temp("bad-flags"), &mut Answers(vec![])).is_err());
    }
}

#[test]
fn signs_in_stores_an_agent_token_and_calls_with_it() {
    let (url, seen) = instance();
    let dir = temp("agent");
    let mut answers = Answers(vec!["right", "123456"]);
    let out = run(
        &["login", "--url", &url, "--user", "ada"],
        &dir,
        &mut answers,
    )
    .unwrap();
    assert!(out.contains("agent token"), "{out}");
    let stored = std::fs::read_to_string(dir.join("session.json")).unwrap();
    assert!(stored.contains("agt") && !stored.contains("right") && !stored.contains("sess"));

    let who = run(&["whoami"], &dir, &mut answers).unwrap();
    assert!(
        who.contains("user: ada") && who.contains("models: invoice, party"),
        "{who}"
    );
    let list = run(&["remote", "commands", "invoice"], &dir, &mut answers).unwrap();
    assert_eq!(list, "invoice.post (needs approval)  Post");
    let made = run(
        &["remote", "call", "party", "create", "name=MOHV", "n:=2"],
        &dir,
        &mut answers,
    )
    .unwrap();
    assert!(made.contains("p1"));
    let log = seen.lock().unwrap().join("\n");
    assert!(log.contains(r#""scopes":["base.user"]"#), "{log}");
    assert!(
        log.contains("/api/party/create [authorization: Bearer agt]") || log.contains("Bearer agt")
    );

    run(&["logout"], &dir, &mut answers).unwrap();
    assert!(
        run(&["whoami"], &dir, &mut answers)
            .unwrap_err()
            .contains("not signed in")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_wrong_password_stores_nothing() {
    let (url, _) = instance();
    let dir = temp("wrong");
    let e = run(
        &["login", "--url", &url, "--user", "ada"],
        &dir,
        &mut Answers(vec!["nope"]),
    )
    .unwrap_err();
    assert!(e.contains("wrong user name or password"), "{e}");
    assert!(!dir.join("session.json").exists());
}

#[test]
fn the_token_never_goes_in_the_clear() {
    assert!(instance_url("http://example.com").is_err());
    assert!(instance_url("https://user@example.com").is_err());
    assert_eq!(
        instance_url("https://x.example/").unwrap(),
        "https://x.example"
    );
    assert!(instance_url("http://localhost:8080").is_ok());
}

#[test]
fn reads_text_and_json_values() {
    let v = input_of(&["a=1", "b:=1", "--data", r#"{"c":true}"#]).unwrap();
    assert_eq!(v, json!({"a": "1", "b": 1, "c": true}));
    assert!(input_of(&["novalue"]).is_err());
    let file = temp("rows");
    std::fs::write(&file, "[1]").unwrap();
    let (json_arg, text_arg) = (
        format!("rows:=@{}", file.display()),
        format!("body=@{}", file.display()),
    );
    let v = input_of(&[&json_arg, &text_arg]).unwrap();
    assert_eq!(v, json!({"rows": [1], "body": "[1]"}));
    let _ = std::fs::remove_file(&file);
}
