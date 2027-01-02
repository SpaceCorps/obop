//! What an update does to an instance that is in use (Z42). `testdata/upgrade` holds databases that
//! obop 0.2.3 left behind, the last release before the assistant (`ai`) and the file places
//! (`files`), filled with real use by the script beside them; this program is started on a copy of
//! each, as an operator starts the new version, and asked over HTTP. No old program is needed.
//!
//! Held here: the start says nothing is wrong and runs no schema step; people, their rights, their
//! second factor, records, settings and packages are as they were; the assistant is offered to
//! people and to nobody else, and is not set up until the operator gives it a model; a backup of
//! the old version restores; packages whose names the new version took are held back, say why, and
//! can be taken out. Going back was tried by hand (docs/DEPLOY.md); what it rests on is held here:
//! the schema version and the ledger do not move.
//!
//! What ends with time is not asked: sessions (12 hours), proposals (7 days) and the service key
//! (180 days) of the stored databases. They were checked by hand on the day they were made.

use serde_json::{Value as J, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/upgrade")
        .join(name)
}

fn facts(name: &str) -> J {
    serde_json::from_str(&std::fs::read_to_string(data(name)).unwrap()).unwrap()
}

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("obop-upgrade-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn sqlite(&self, name: &str) -> String {
        format!("sqlite://{}", self.0.join(name).display())
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// This program with the key of the stored databases and nothing else of the caller's environment.
fn obop(args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_obop"));
    c.env_clear();
    for keep in ["SystemRoot", "SYSTEMROOT", "PATH", "TEMP", "TMP", "HOME"] {
        if let Ok(v) = std::env::var(keep) {
            c.env(keep, v);
        }
    }
    c.env(
        "OBOP_SECRET_KEY",
        facts("v0.2.3-sqlite.json")["secret_key"].as_str().unwrap(),
    )
    .args(args);
    c
}

fn said(args: &[&str]) -> (bool, String) {
    let o = obop(args).output().unwrap();
    let text = [&o.stdout[..], &o.stderr[..]].concat();
    (
        o.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

struct Server {
    child: Child,
    port: u16,
    log: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(dir: &Dir, url: &str) -> Server {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let log = dir.0.join(format!("serve-{port}.log"));
        let addr = format!("127.0.0.1:{port}");
        let child = obop(&["serve", "--addr", &addr, "--db", url])
            .stdout(Stdio::null())
            .stderr(Stdio::from(std::fs::File::create(&log).unwrap()))
            .spawn()
            .unwrap();
        let mut s = Server { child, port, log };
        let deadline = Instant::now() + Duration::from_secs(120);
        while s.send("GET", "/readyz", "", &J::Null).0 != 200 {
            if let Some(status) = s.child.try_wait().unwrap() {
                panic!("obop serve exited ({status}):\n{}", s.log());
            }
            assert!(Instant::now() < deadline, "no start:\n{}", s.log());
            std::thread::sleep(Duration::from_millis(100));
        }
        s
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// One request; a server that says it is busy (503) changed nothing and is asked again.
    fn send(&self, method: &str, path: &str, token: &str, body: &J) -> (u16, String) {
        let mut answer = (0, String::new());
        for _ in 0..20 {
            answer = self.once(method, path, token, body).unwrap_or_default();
            if answer.0 != 503 || path == "/readyz" {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        answer
    }

    fn once(
        &self,
        method: &str,
        path: &str,
        token: &str,
        body: &J,
    ) -> std::io::Result<(u16, String)> {
        let mut s = TcpStream::connect(("127.0.0.1", self.port))?;
        s.set_read_timeout(Some(Duration::from_secs(60)))?;
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        // HTTP/1.0: the answer is not chunked, and the server closes after it.
        s.write_all(
            format!(
                "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                self.port,
                body.len()
            )
            .as_bytes(),
        )?;
        let mut out = Vec::new();
        s.read_to_end(&mut out)?;
        let out = String::from_utf8_lossy(&out).into_owned();
        let status = out
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let body = out.split_once("\r\n\r\n").map_or("", |(_, b)| b);
        Ok((status, body.to_string()))
    }

    fn call(&self, token: &str, path: &str, body: J) -> (u16, J) {
        let (code, text) = self.send("POST", &format!("/api/{path}"), token, &body);
        (code, serde_json::from_str(&text).unwrap_or(J::Null))
    }

    /// The value of a call that must succeed.
    fn ok(&self, token: &str, path: &str, body: J) -> J {
        let (code, b) = self.call(token, path, body);
        assert_eq!(code, 200, "{path}: {b}\n{}", self.log());
        b["value"].clone()
    }

    fn sign_in(&self, user: &str, password: &str) -> (u16, J) {
        self.call(
            "",
            "auth/login",
            json!({"username": user, "password": password}),
        )
    }

    fn token(&self, user: &str, facts: &J) -> String {
        let (code, b) = self.sign_in(user, facts["password"].as_str().unwrap());
        assert_eq!(code, 200, "{user}: {b}");
        b["token"].as_str().unwrap().to_string()
    }

    /// The administrator signs in with the password and the second factor of before.
    fn root(&self, facts: &J) -> String {
        let (code, first) = self.sign_in("root", facts["password"].as_str().unwrap());
        assert_eq!(
            (code, &first["mfa_required"]),
            (200, &json!(true)),
            "{first}"
        );
        let secret =
            obop_auth::totp::base32_decode(facts["root"]["totp_secret"].as_str().unwrap()).unwrap();
        let code = obop_auth::totp::code_for_step(&secret, obop_auth::totp::step_at(now_secs()));
        let (status, second) = self.call(
            "",
            "auth/login/mfa",
            json!({"mfa_token": first["mfa_token"], "code": code}),
        );
        assert_eq!(status, 200, "{second}");
        second["token"].as_str().unwrap().to_string()
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Everything a person who updates would look at, on an instance that `facts` describes. Ends with
/// the administrator having set the autonomy level.
fn as_it_was(s: &Server, facts: &J) {
    // The log says that it started, and nothing else.
    let log = s.log();
    for word in ["could not", "error", "warning", "refused", "panicked"] {
        assert!(!log.contains(word), "{word:?} in the log:\n{log}");
    }

    let root = s.root(facts);

    // Who may come in, and with which rights.
    for gone in ["dora", "emil"] {
        let (code, b) = s.sign_in(gone, facts["password"].as_str().unwrap());
        assert_eq!(code, 401, "{gone}: {b}");
    }
    let (_, fay) = s.sign_in("fay", "first password 01");
    assert_eq!(fay["password_change_required"], json!(true), "{fay}");
    let people = s.ok(&root, "user_account/list", json!({}));
    let of = |id: &str| {
        people
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id)
            .unwrap_or_else(|| panic!("{id} is missing: {people}"))
            .clone()
    };
    assert_eq!(of("carl")["groups"], "base.user");
    assert_eq!(of("ben")["groups"], "base.user, hr.user, hr.manager");
    assert_eq!(of("dora")["disabled"], json!(true));
    assert_eq!(of("emil")["offboarded"], json!(true));
    assert_eq!(of("root")["mfa_enabled"], json!(true));

    // Records of the built-in apps, of bundled packages and of the customer's own package.
    let anna = s.token("anna", facts);
    let ids = &facts["ids"];
    // The old release stored no owner on these rows. The migration must not guess
    // who the salesperson was. An administrator can restore access by assigning
    // the lead, while the confirmed order remains protected against edits.
    for (path, key) in [("lead/get", "lead"), ("sale_order/get", "order")] {
        let (status, answer) = s.call(&anna, path, json!({"id": ids[key]}));
        assert_eq!(status, 400, "{path}: {answer}");
        assert_eq!(answer["code"], "record_not_found", "{path}: {answer}");
    }
    s.ok(
        &root,
        "lead/update",
        json!({"id": ids["lead"], "salesperson": "anna"}),
    );
    for (who, model, id, field, was) in [
        (&anna, "party", "party", "name", "Ada Lovelace"),
        (&anna, "lead", "lead", "stage", "qualified"),
        (&root, "sale_order", "order", "state", "confirmed"),
        (&anna, "invoice", "invoice", "number", "INV-2026-00001"),
        (
            &anna,
            "documents_document",
            "document",
            "title",
            "Milling head, instructions",
        ),
        (
            &anna,
            "projects_project",
            "project",
            "name",
            "Refit of the old mill",
        ),
        (
            &root,
            "helpdesk_ticket",
            "ticket",
            "subject",
            "The gate squeaks",
        ),
        (&root, "hr_employee", "employee", "name", "Carl Carpenter"),
        (
            &anna,
            "dashboards_dashboard",
            "dashboard",
            "title",
            "My week",
        ),
        (&root, "toolbox_tool", "tool", "name", "Torque wrench"),
    ] {
        let row = s.ok(who, &format!("{model}/get"), json!({"id": ids[id]}));
        assert_eq!(row[field], was, "{model}: {row}");
    }
    assert_eq!(
        s.ok(&root, "module/not_loaded", json!({}))["not_loaded"],
        json!([])
    );

    // The assistant is there for every person, whatever their rights, and says that it is not set
    // up. An agent's token and the key of a service account never reach it (the key answers 401
    // once its 180 days are over).
    let gus = s.token("gus", facts);
    for who in [&root, &anna, &gus] {
        let ai = s.ok(who, "ai/status", json!({}));
        assert_eq!(
            (
                &ai["enabled"],
                &ai["configured"],
                &ai["level"],
                &ai["stored"]
            ),
            (&json!(true), &json!(false), &json!(2), &json!(false)),
            "{ai}"
        );
        assert_eq!(s.ok(who, "ai_session/list", json!({})), json!([]));
    }
    let tokens = &facts["tokens"];
    for (what, answers) in [
        ("anna_agent", &[404][..]),
        ("root_agent", &[404]),
        ("service_key", &[404, 401]),
    ] {
        let t = tokens[what].as_str().unwrap();
        for path in ["ai/status", "ai/send", "ai/autonomy_set", "ai_session/list"] {
            let (code, b) = s.call(t, path, json!({"text": "hello", "level": 3}));
            assert!(answers.contains(&code), "{what} {path}: {code} {b}");
        }
    }
    // The agent's token still does what it could, and still gets no personal name.
    let b = s.ok(
        tokens["anna_agent"].as_str().unwrap(),
        "party/get",
        json!({"id": ids["party"]}),
    );
    assert_eq!(b["id"], ids["party"], "{b}");
    assert!(b["name"].as_str().unwrap().starts_with("NAME_"), "{b}");

    // The settings are the ones of before, and the first setting of the assistant leaves the
    // others alone. Only an administrator makes it.
    let settings = |t: &str| -> J {
        let row = s.ok(t, "setting/get", json!({"id": "instance"}));
        serde_json::from_str(row["value"].as_str().unwrap()).unwrap()
    };
    assert_eq!(settings(&root), facts["settings"]);
    let (code, b) = s.call(&anna, "ai/autonomy_set", json!({"level": 3}));
    assert!((400..500).contains(&code), "{code} {b}");
    s.ok(&root, "ai/autonomy_set", json!({"level": 1}));
    // The assistant's settings have a row of their own (D118): the instance settings are as before.
    assert_eq!(s.ok(&root, "ai/status", json!({}))["level"], 1);
    assert_eq!(settings(&root), facts["settings"]);
}

/// The update from 0.2.3 changes nothing that the old program would refuse: the schema version and
/// the ledger are those it wrote. When this fails, a schema step was added, and the way back from
/// such an update is a backup: docs/DEPLOY.md, "Coming from 0.2.3 or older", says so then.
fn the_way_back_is_open(url: &str) {
    let (ok, text) = said(&["migrate", "status", "--db", url]);
    assert!(ok, "{text}");
    assert!(text.starts_with("schema version 2;"), "{text}");
    assert!(text.contains("up to date"), "{text}");
    assert!(text.contains("ledger (3 rows)"), "{text}");
}

#[test]
fn a_sqlite_database_of_the_last_release_before_the_assistant_opens_as_it_was() {
    let dir = Dir::new("sqlite");
    std::fs::copy(data("v0.2.3-sqlite.dat"), dir.0.join("i.db")).unwrap();
    let url = dir.sqlite("i.db");
    let facts = facts("v0.2.3-sqlite.json");
    the_way_back_is_open(&url);
    let s = Server::start(&dir, &url);
    as_it_was(&s, &facts);
    drop(s);
    the_way_back_is_open(&url);
}

#[test]
fn a_postgres_database_of_the_last_release_before_the_assistant_opens_as_it_was() {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        return;
    };
    let dir = Dir::new("postgres");
    postgres::Client::connect(db.url(), postgres::NoTls)
        .unwrap()
        .batch_execute(&std::fs::read_to_string(data("v0.2.3-postgres.sql")).unwrap())
        .unwrap();
    let facts = facts("v0.2.3-postgres.json");
    the_way_back_is_open(db.url());
    // No `--auto-migrate`: a server on PostgreSQL refuses to start when a step waits.
    let s = Server::start(&dir, db.url());
    as_it_was(&s, &facts);
    drop(s);
    the_way_back_is_open(db.url());
}

#[test]
fn a_backup_of_the_last_release_before_the_assistant_restores() {
    let dir = Dir::new("restore");
    let url = dir.sqlite("restored.db");
    let from = data("v0.2.3-backup.obbk");
    let (ok, text) = said(&["restore", "--from", from.to_str().unwrap(), "--db", &url]);
    assert!(ok, "{text}");
    assert!(
        text.contains("restored 89 records") && text.contains("the backup is from obop 0.2.3"),
        "{text}"
    );
    let facts = facts("v0.2.3-sqlite.json");
    let s = Server::start(&dir, &url);
    as_it_was(&s, &facts);
    // The uploaded file came with it.
    let ids = &facts["ids"];
    let (code, file) = s.send(
        "GET",
        &format!(
            "/api/blobs/{}?model=documents_document&id={}&field=attachment",
            ids["blob"].as_str().unwrap(),
            ids["document"].as_str().unwrap()
        ),
        &s.token("anna", &facts),
        &J::Null,
    );
    assert_eq!(code, 200, "{file}");
    assert!(
        file.starts_with("Instructions of the milling head"),
        "{file}"
    );
}

/// The packages of `v0.2.3-ai-packages.sql` on the same instance. Not one of them is half there:
/// the two whose names the new version took are not loaded, the one that needs `ai` is held back
/// with them, each says why, and the assistant does not take their records for chats. The rest
/// runs, and they can be uninstalled in the new version, the one that needs another first.
#[test]
fn packages_whose_names_the_new_version_took_are_held_back_and_say_why() {
    let dir = Dir::new("names");
    std::fs::copy(data("v0.2.3-sqlite.dat"), dir.0.join("i.db")).unwrap();
    rusqlite::Connection::open(dir.0.join("i.db"))
        .unwrap()
        .execute_batch(&std::fs::read_to_string(data("v0.2.3-ai-packages.sql")).unwrap())
        .unwrap();
    let facts = facts("v0.2.3-sqlite.json");
    let s = Server::start(&dir, &dir.sqlite("i.db"));
    let root = s.root(&facts);

    let held_back = || -> Vec<(String, String)> {
        s.ok(&root, "module/not_loaded", json!({}))["not_loaded"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["id"].to_string(), p["reason"].to_string()))
            .collect()
    };
    let log = s.log();
    let now = held_back();
    for (i, (id, why)) in [
        ("ai", "its id `ai` is the id of a built-in module"),
        ("ai_message", "it declares a model named `ai_message`"),
        ("stable", "it needs the package ai, which is not loaded"),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(
            now[i].0.contains(id) && now[i].1.contains(why),
            "{id}: {now:?}"
        );
        assert!(
            log.contains(&format!("could not load installed module {id}: {why}")),
            "{id} in the log:\n{log}"
        );
    }
    assert_eq!(now.len(), 3, "{now:?}");
    let way_out = "When a new version takes a name of yours";
    assert!(now[0].1.contains(way_out), "{now:?}");
    assert!(
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/DEPLOY.md")
        )
        .unwrap()
        .contains(&format!("### {way_out}\n")),
        "the section that the message names"
    );

    // Nothing of them answers, the assistant has no chat that nobody had with it, and the rest of
    // the instance is there.
    assert_eq!(s.call(&root, "stable_box/list", json!({})).0, 404);
    assert_eq!(s.ok(&root, "ai/status", json!({}))["enabled"], json!(true));
    assert_eq!(s.ok(&root, "ai_session/list", json!({})), json!([]));
    let tool = s.ok(
        &root,
        "toolbox_tool/get",
        json!({"id": facts["ids"]["tool"]}),
    );
    assert_eq!(tool["name"], "Torque wrench");

    // Taken out in the new version: the one that needs another first.
    let (code, b) = s.call(&root, "module/uninstall", json!({"id": "ai"}));
    assert_eq!(code, 400, "{b}");
    assert!(b["error"].as_str().unwrap().contains("stable"), "{b}");
    for id in ["stable", "ai", "ai_message"] {
        s.ok(&root, "module/uninstall", json!({"id": id}));
    }
    assert_eq!(held_back(), []);
    assert_eq!(s.ok(&root, "ai/status", json!({}))["enabled"], json!(true));
}
