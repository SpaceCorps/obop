//! The life of module SQL across images, through a real process of a customer's binary (the
//! example `module_lifecycle`) and a real PostgreSQL database (the server `OBOP_TEST_POSTGRES_URL`
//! names; these tests skip without it). Each test is an operator's order of commands:
//!
//! - an optional module that is off has a group role (`obop modules sql provision` covers it, D98
//!   C3), and no process may refuse to start because of it;
//! - a backup taken before `obop migrate run` (the strict order of D73: backup, rehearse, run) of
//!   an image that adds an export lets the export wait for the step that makes it, and still
//!   refuses an export whose step has run and whose view is gone;
//! - a rehearsal keeps the schema of a module whose view a later module's step reads when it is
//!   made, and makes the schema of a module that has no step left to run.
//!
//! The binary is built by `cargo test -p obop` (the examples of the package are built in the same
//! run); a run of this test alone builds it first with `cargo build -p obop --example
//! module_lifecycle`.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const SECRET: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

fn lifecycle_bin() -> PathBuf {
    // Cargo places examples beside the main binary, even with per-crate test directories.
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_obop"))
        .with_file_name("examples")
        .join(format!("module_lifecycle{}", std::env::consts::EXE_SUFFIX));
    assert!(
        bin.exists(),
        "{} is missing: run `cargo test -p obop`, or `cargo build -p obop --example module_lifecycle` first",
        bin.display()
    );
    bin
}

struct Ran {
    out: String,
    err: String,
    code: i32,
}

impl Ran {
    fn text(&self) -> String {
        format!("exit {}\n{}{}", self.code, self.out, self.err)
    }
}

/// One database of the test with its module login, and the commands an operator runs on it.
struct Instance {
    db: obop_storage::testing::TestDb,
    login: String,
    login_url: String,
    dir: PathBuf,
}

impl Instance {
    fn new(tag: &str) -> Option<Instance> {
        if std::env::var("OBOP_MODULE_DATABASE_URL").is_ok() {
            eprintln!("skipped: OBOP_MODULE_DATABASE_URL is set in this environment");
            return None;
        }
        let mut db = obop_storage::testing::TestDb::new()?;
        let login_url = db
            .role(
                "modsql",
                "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
            )
            .unwrap();
        let login = db.role_name("modsql");
        let dir = std::env::temp_dir().join(format!(
            "obop-module-lifecycle-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Some(Instance {
            db,
            login,
            login_url,
            dir,
        })
    }

    fn owner(&self) -> String {
        self.db.url().to_string()
    }

    fn file(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    /// Run the binary of image `stage` with the optional modules `on`, against this database.
    fn run(&self, stage: u32, on: &str, args: &[&str]) -> Ran {
        self.run_with_env(stage, on, args, &[])
    }

    /// As [`Instance::run`], with more environment variables set (for the run only).
    fn run_with_env(&self, stage: u32, on: &str, args: &[&str], env: &[(&str, &str)]) -> Ran {
        let stage = stage.to_string();
        let owner = self.owner();
        let mut cmd = Command::new(lifecycle_bin());
        cmd.args(args)
            .current_dir(&self.dir)
            .env_remove("OBOP_TOKEN")
            .env_remove("OBOP_BACKUP_DIR")
            .env("OBOP_DATABASE_URL", &owner)
            .env("OBOP_MODULE_DATABASE_URL", &self.login_url)
            .env("OBOP_DB_MODULE_ROLE", &self.login)
            .env("OBOP_OPTIONAL_MODULES", on)
            .env("OBOP_SECRET_KEY", SECRET)
            .env("OBOP_UPDATE_FEED", "off")
            .env("LIFECYCLE_STAGE", &stage)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().unwrap();
        child.stdin.take().unwrap().write_all(b"").unwrap();
        let drain = |mut pipe: Box<dyn Read + Send>| {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = pipe.read_to_end(&mut bytes);
                String::from_utf8_lossy(&bytes).into_owned()
            })
        };
        let out = drain(Box::new(child.stdout.take().unwrap()));
        let err = drain(Box::new(child.stderr.take().unwrap()));
        // A process that does not end must fail the test with what it said, not hang it.
        let deadline = Instant::now() + Duration::from_secs(120);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let (out, err) = (out.join().unwrap(), err.join().unwrap());
        let Some(status) = status else {
            panic!(
                "{args:?} (image {stage}, on {on:?}) did not end within 120 s and was killed:\nstdout:\n{out}\nstderr:\n{err}"
            );
        };
        Ran {
            out,
            err,
            code: status.code().unwrap_or(-1),
        }
    }

    /// Run, and fail the test with what the command said unless it ended with status 0.
    fn ok(&self, stage: u32, on: &str, args: &[&str]) -> Ran {
        let r = self.run(stage, on, args);
        assert_eq!(
            r.code,
            0,
            "{args:?} (image {stage}, on {on:?}):\n{}",
            r.text()
        );
        r
    }

    fn provision(&self, stage: u32, on: &str) -> Ran {
        let owner = self.owner();
        self.ok(
            stage,
            on,
            &["modules", "sql", "provision", "--db", owner.as_str()],
        )
    }

    fn migrate_relaxed(&self, stage: u32, on: &str) -> Ran {
        let owner = self.owner();
        self.ok(
            stage,
            on,
            &[
                "migrate",
                "run",
                "--db",
                owner.as_str(),
                "--gates",
                "relaxed",
                "--disk-ok",
            ],
        )
    }

    fn backup(&self, stage: u32, on: &str, name: &str) -> Ran {
        let owner = self.owner();
        let out = self.file(name);
        self.run(
            stage,
            on,
            &["backup", "--db", owner.as_str(), "--out", out.as_str()],
        )
    }

    /// A command that opens the app with the module pool, as `obop serve` does at start.
    fn open_app(&self, stage: u32, on: &str) -> Ran {
        let owner = self.owner();
        self.run(stage, on, &["modules", "list", "--db", owner.as_str()])
    }

    fn sql(&self, statement: &str) {
        self.db.connect().batch_execute(statement).unwrap();
    }

    fn count(&self, query: &str) -> i64 {
        self.db.connect().query_one(query, &[]).unwrap().get(0)
    }

    /// The strict order of an upgrade (D73): store the plan, rehearse the backup `from` on an
    /// empty scratch database, then run with the backup and the receipt.
    fn rehearse_and_run(&self, stage: u32, on: &str, from: &str) {
        let scratch = obop_storage::testing::TestDb::new().unwrap();
        let owner = self.owner();
        self.ok(stage, on, &["migrate", "plan", "--db", owner.as_str()]);
        let from = self.file(from);
        let receipt = self.file("receipt.json");
        let r = self.run(
            stage,
            on,
            &[
                "migrate",
                "rehearse",
                "--db",
                owner.as_str(),
                "--from",
                from.as_str(),
                "--scratch",
                scratch.url(),
                "--out",
                receipt.as_str(),
            ],
        );
        assert!(
            r.code == 0 && r.out.contains("REHEARSAL PASSED"),
            "the rehearsal of image {stage}:\n{}",
            r.text()
        );
        // The rehearsal leaves nothing of the modules in the database it was lent.
        let mut c = scratch.connect();
        let left: i64 = c
            .query_one(
                "SELECT count(*) FROM pg_namespace WHERE nspname LIKE 'mod\\_%'",
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(left, 0, "module schemas left in the scratch database");
        self.ok(
            stage,
            on,
            &[
                "migrate",
                "run",
                "--db",
                owner.as_str(),
                "--backup",
                from.as_str(),
                "--rehearsal",
                receipt.as_str(),
                "--disk-ok",
            ],
        );
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        // The group roles belong to the server, not to the database: drop them once the database
        // and its grants are gone.
        let groups: Vec<String> = ["source", "reader", "extra", "gone"]
            .iter()
            .filter_map(|m| obop_storage::modsql::group_role_of(&self.login, m).ok())
            .collect();
        let admin = self.db.admin_url().to_string();
        let name = self.db.name().to_string();
        if let Ok(mut c) = postgres::Client::connect(&admin, postgres::NoTls) {
            let _ = c.batch_execute(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"));
            for g in groups {
                let _ = c.batch_execute(&format!("DROP ROLE IF EXISTS \"{g}\""));
            }
        }
    }
}

fn assert_mentions(r: &Ran, what: &[&str]) {
    let text = r.text();
    for w in what {
        assert!(text.contains(w), "expected {w:?} in:\n{text}");
    }
}

fn file_exists(p: &str) -> bool {
    Path::new(p).exists()
}

/// D99 module SQL lifecycle, item 2. `provision` makes the group of every module of the build that
/// owns SQL, on or off (D98 C3 says so, so that the operator can make the roles before switching
/// the module on). The group of a module that is off must not stop the start, the backup or the
/// migration of the modules that are on. A group of a module that is not in the build at all
/// still stops them.
#[test]
fn the_group_of_an_optional_module_that_is_off_stops_no_process_and_serves_it_once_switched_on() {
    let Some(i) = Instance::new("off") else {
        return;
    };
    let p = i.provision(1, "");
    assert_mentions(&p, &["module source", "module extra"]);
    i.migrate_relaxed(1, "");
    i.sql("INSERT INTO mod_source.item (title) VALUES ('second')");
    let r = i.open_app(1, "");
    assert_eq!(r.code, 0, "the app with extra off:\n{}", r.text());
    let r = i.backup(1, "", "off.obbk");
    assert_eq!(r.code, 0, "a backup with extra off:\n{}", r.text());
    assert!(file_exists(&i.file("off.obbk")));
    i.migrate_relaxed(1, "");
    // Switched on: provision keeps what it made, the step runs, and every process opens.
    let p = i.provision(1, "extra");
    assert_mentions(&p, &["kept"]);
    let m = i.migrate_relaxed(1, "extra");
    assert_mentions(&m, &["module extra sql step 0001"]);
    let r = i.open_app(1, "extra");
    assert_eq!(r.code, 0, "the app with extra on:\n{}", r.text());
    let r = i.backup(1, "extra", "on.obbk");
    assert_eq!(r.code, 0, "a backup with extra on:\n{}", r.text());
    // Off again: its data stays, and its group (which reaches its own schema only) still stops
    // nothing.
    let r = i.open_app(1, "");
    assert_eq!(r.code, 0, "the app with extra off again:\n{}", r.text());
    let r = i.backup(1, "", "off-again.obbk");
    assert_eq!(r.code, 0, "a backup with extra off again:\n{}", r.text());
    // The protection stays: a group of a module that is not in the build, which the login can
    // become, stops the start.
    let gone = obop_storage::modsql::group_role_of(&i.login, "gone").unwrap();
    i.sql(&format!(
        "CREATE ROLE \"{gone}\" NOLOGIN; GRANT \"{gone}\" TO \"{}\" WITH INHERIT FALSE, SET TRUE",
        i.login
    ));
    let r = i.open_app(1, "extra");
    assert_ne!(r.code, 0, "{}", r.text());
    assert_mentions(&r, &[gone.as_str()]);
}

/// D108. The pool a backup reads the module tables with is opened beside the serving pool, so that
/// the two waits overlap; what it refuses still ends the start. A module that is off and has tables
/// in its schema is part of the backup, and only the backup's pool looks at its group: when the
/// group has lost the use of the schema, the serving pool (which does not name the module) opens,
/// and the start is still refused, by the module's name, as it was when the backup pool was opened
/// after the serving pool.
#[test]
fn what_the_backup_pool_refuses_still_ends_the_start() {
    let Some(i) = Instance::new("backup-pool") else {
        return;
    };
    i.provision(1, "extra");
    i.migrate_relaxed(1, "extra");
    // Off again, with its tables: the start is fine.
    let r = i.open_app(1, "");
    assert_eq!(r.code, 0, "the app with extra off:\n{}", r.text());
    let group = obop_storage::modsql::group_role_of(&i.login, "extra").unwrap();
    i.sql(&format!(
        "REVOKE USAGE ON SCHEMA mod_extra FROM \"{group}\""
    ));
    // The module is on: the serving pool refuses, as before.
    let r = i.open_app(1, "extra");
    assert_ne!(r.code, 0, "{}", r.text());
    assert_mentions(&r, &["extra"]);
    // The module is off: only the backup's pool names it, and refuses: the same way with one
    // connection in the record store's pool (the old order), two (the threshold of the overlap)
    // and eight.
    let mut answers = Vec::new();
    for size in ["1", "2", "8"] {
        let r = list(&i, "", &[("OBOP_DB_POOL_SIZE", size)], &[]);
        assert_ne!(
            r.code,
            0,
            "the app with extra off and its schema unusable, pool of {size}:\n{}",
            r.text()
        );
        assert_mentions(&r, &["extra"]);
        answers.push((size, r.code, r.err));
    }
    for (size, code, err) in &answers[1..] {
        assert_eq!(*code, answers[0].1, "exit status at a pool of {size}");
        assert_eq!(
            *err, answers[0].2,
            "the same words as at a pool of one, at {size}"
        );
    }
}

/// The `host:port` of `url`, and `url` with `hostport` in its place.
fn through(url: &str, hostport: &str) -> (String, String) {
    let at = url
        .find('@')
        .map_or(url.find("://").unwrap() + 3, |i| i + 1);
    let end = at + url[at..].find('/').unwrap();
    (
        format!("{}{hostport}{}", &url[..at], &url[end..]),
        url[at..end].to_string(),
    )
}

/// A gate in front of the database, for the connections of the module login role. The first
/// connection that comes to it waits until a second one has come (or `wait` is over); the second
/// and every later one are passed on at once, and the first after them, byte for byte (the
/// server's protocol is not touched). What it saw: `met`, whether a second connection came while
/// the first was still held, and `arrived`, how many connections came at all. A process that
/// opens its two module pools one after the other has no second connection to offer while the
/// first is held, so it is only slowed down by `wait` and `met` stays false (and `arrived` is 2
/// or more once both pools are open); one that opens them at the same time meets at once. No
/// clock decides the outcome of the second case.
struct Gate {
    addr: String,
    met: Arc<AtomicBool>,
    arrived: Arc<AtomicUsize>,
}

impl Gate {
    fn arrived(&self) -> usize {
        self.arrived.load(Ordering::SeqCst)
    }
}

fn gate(upstream: String, wait: Duration) -> Gate {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let arrived = Arc::new(AtomicUsize::new(0));
    let met = Arc::new(AtomicBool::new(false));
    let (seen_arrived, seen_met) = (arrived.clone(), met.clone());
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(client) = client else { break };
            let (arrived, met, upstream) =
                (seen_arrived.clone(), seen_met.clone(), upstream.clone());
            std::thread::spawn(move || {
                if arrived.fetch_add(1, Ordering::SeqCst) == 0 {
                    let until = Instant::now() + wait;
                    let second = loop {
                        if arrived.load(Ordering::SeqCst) >= 2 {
                            break true;
                        }
                        if Instant::now() >= until {
                            break false;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    };
                    met.store(second, Ordering::SeqCst);
                }
                let Ok(server) = TcpStream::connect(&upstream) else {
                    return;
                };
                let (mut from_client, mut to_server) =
                    (client.try_clone().unwrap(), server.try_clone().unwrap());
                let up = std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from_client, &mut to_server);
                    let _ = to_server.shutdown(Shutdown::Write);
                });
                let (mut from_server, mut to_client) = (server, client);
                let _ = std::io::copy(&mut from_server, &mut to_client);
                let _ = to_client.shutdown(Shutdown::Write);
                let _ = up.join();
            });
        }
    });
    Gate { addr, met, arrived }
}

/// The address of the module login role through a new gate.
fn through_a_gate(i: &Instance, wait: Duration) -> (Gate, String) {
    let (_, upstream) = through(&i.login_url, "x");
    let g = gate(upstream, wait);
    let (url, _) = through(&i.login_url, &g.addr);
    (g, url)
}

/// `obop modules list` of image 1 with the optional modules `on`, with the settings of the record
/// store's pool in `pool` (and more variables in `env`).
fn list(i: &Instance, on: &str, pool: &[(&str, &str)], env: &[(&str, &str)]) -> Ran {
    let owner = i.owner();
    let all: Vec<(&str, &str)> = pool.iter().chain(env).copied().collect();
    i.run_with_env(1, on, &["modules", "list", "--db", owner.as_str()], &all)
}

/// D108. The two module pools are opened at the same time, not one after the other, when the
/// record store's pool has two connections or more (the threshold, 2, and the default, 8): this
/// is the test that sees it. The gate holds the first connection of the module login role until
/// a second one comes; a start that opens the backup pool only after the serving pool has opened
/// has no second connection to offer while the first is held, so the gate would give up after its
/// `wait` and the test fails (after that wait, 20 seconds).
#[test]
fn the_backup_pool_is_opened_while_the_serving_pool_is_still_opening() {
    let Some(i) = Instance::new("pools-beside") else {
        return;
    };
    i.provision(1, "");
    i.migrate_relaxed(1, "");
    for size in ["2", "8"] {
        let (g, url) = through_a_gate(&i, Duration::from_secs(20));
        let r = list(
            &i,
            "",
            &[("OBOP_DB_POOL_SIZE", size)],
            &[("OBOP_MODULE_DATABASE_URL", url.as_str())],
        );
        assert_eq!(
            r.code,
            0,
            "the app through the gate at {size}:\n{}",
            r.text()
        );
        assert!(
            g.met.load(Ordering::SeqCst),
            "at a pool of {size} the second module pool was not opened while the first one was still being opened:\n{}",
            r.text()
        );
        assert!(g.arrived() >= 2, "{} connections", g.arrived());
    }
}

/// The start of image 1, with the pool settings `pool` of the record store, opens the two module
/// pools one after the other (no second connection while the first is held, and both pools
/// opened: two connections at least) and gives the same output and the same words on stderr as
/// the start with a pool of eight.
fn in_turn_with_the_same_answer(tag: &str, pool: &[(&str, &str)]) {
    let Some(i) = Instance::new(tag) else {
        return;
    };
    i.provision(1, "");
    i.migrate_relaxed(1, "");
    let beside = list(&i, "", &[("OBOP_DB_POOL_SIZE", "8")], &[]);
    assert_eq!(
        beside.code,
        0,
        "the app with a pool of 8:\n{}",
        beside.text()
    );
    let (g, url) = through_a_gate(&i, Duration::from_secs(3));
    let in_turn = list(&i, "", pool, &[("OBOP_MODULE_DATABASE_URL", url.as_str())]);
    assert_eq!(
        in_turn.code,
        0,
        "the app with {pool:?}:\n{}",
        in_turn.text()
    );
    assert!(
        !g.met.load(Ordering::SeqCst),
        "{pool:?} must open the module pools in turn:\n{}",
        in_turn.text()
    );
    assert!(
        g.arrived() >= 2,
        "both pools must have been opened: {} connection(s) came",
        g.arrived()
    );
    assert_eq!(in_turn.out, beside.out, "the same answer in either order");
    assert_eq!(in_turn.err, beside.err, "the same words in either order");
}

/// D108, T4. With one connection in the record store's pool the backup pool is not opened beside
/// the build (its reads of the module records would wait for the one connection the build uses to
/// register the modules): the old order, same answer.
#[test]
fn a_main_pool_of_one_connection_opens_the_pools_one_after_the_other_with_the_same_answer() {
    in_turn_with_the_same_answer("pool-of-one", &[("OBOP_DB_POOL_SIZE", "1")]);
}

/// D108, T4. With `OBOP_DB_MAX_WAITERS=0` a call that finds no free connection is refused at
/// once, so the build and the backup pool's thread could refuse each other at any pool size: the
/// old order, same answer.
#[test]
fn a_main_pool_that_never_queues_a_caller_opens_the_pools_in_turn_with_the_same_answer() {
    in_turn_with_the_same_answer(
        "no-waiters",
        &[("OBOP_DB_POOL_SIZE", "8"), ("OBOP_DB_MAX_WAITERS", "0")],
    );
}

/// D108, T3. When both pools refuse, the start prints the build's refusal only and ends the way
/// it did: the backup pool's refusal, found beside it, is not printed (the old order never
/// opened that pool), and the answer is the same with a record store pool of one connection
/// (the old order), of two and of eight (beside). A gate for each size shows that the second pool
/// was opened beside the first one, so there was a second refusal to leave out.
#[test]
fn when_both_pools_refuse_only_the_builds_line_is_printed_in_either_order() {
    let Some(i) = Instance::new("both-refuse") else {
        return;
    };
    i.provision(1, "extra");
    i.migrate_relaxed(1, "extra");
    let group = obop_storage::modsql::group_role_of(&i.login, "extra").unwrap();
    i.sql(&format!(
        "REVOKE USAGE ON SCHEMA mod_extra FROM \"{group}\""
    ));
    let one = list(&i, "extra", &[("OBOP_DB_POOL_SIZE", "1")], &[]);
    assert_ne!(one.code, 0, "the app with a pool of 1:\n{}", one.text());
    assert_mentions(&one, &["extra"]);
    let lines = |r: &Ran| r.err.lines().filter(|l| l.starts_with("error:")).count();
    assert_eq!(lines(&one), 1, "one refusal line:\n{}", one.text());
    for size in ["2", "8"] {
        let (g, url) = through_a_gate(&i, Duration::from_secs(20));
        let beside = list(
            &i,
            "extra",
            &[("OBOP_DB_POOL_SIZE", size)],
            &[("OBOP_MODULE_DATABASE_URL", url.as_str())],
        );
        assert_eq!(beside.code, one.code, "{}\n{}", beside.text(), one.text());
        assert_eq!(lines(&beside), 1, "one refusal line:\n{}", beside.text());
        assert_eq!(
            beside.err, one.err,
            "the same words in either order, at {size}"
        );
        assert!(
            g.met.load(Ordering::SeqCst),
            "at a pool of {size} the backup pool was not opened beside the serving pool, so it had no refusal to leave out:\n{}",
            beside.text()
        );
    }
}

/// D99 module SQL lifecycle, item 3. An image adds a step that makes a declared export, onto a
/// database that holds data. The backup taken before `obop migrate run` (by the operator, or by
/// the run itself) must not refuse because the export's view is not there yet: the step that makes
/// it is still pending. Once the steps have run, a view that is gone is still refused (the
/// protection of D99 Decision 17).
#[test]
fn a_backup_lets_a_declared_export_wait_for_its_pending_step_and_refuses_one_whose_step_ran() {
    let Some(i) = Instance::new("export") else {
        return;
    };
    i.provision(1, "extra");
    i.migrate_relaxed(1, "extra");
    i.sql("INSERT INTO mod_source.item (title) VALUES ('second')");
    // Image 2 adds the export.
    i.provision(2, "extra");
    let r = i.backup(2, "extra", "pre2.obbk");
    assert_eq!(
        r.code,
        0,
        "the backup before the run of image 2:\n{}",
        r.text()
    );
    // Image 3 adds an importer too, whose step is pending as well.
    i.provision(3, "extra");
    let r = i.backup(3, "extra", "pre3.obbk");
    assert_eq!(
        r.code,
        0,
        "the backup before the run of image 3:\n{}",
        r.text()
    );
    i.migrate_relaxed(3, "extra");
    assert_eq!(i.count("SELECT count(*) FROM mod_reader.titles"), 2);
    let r = i.backup(3, "extra", "after.obbk");
    assert_eq!(r.code, 0, "the backup after the run:\n{}", r.text());
    // The step that makes the view has run; the view is gone: refused, by name.
    i.sql("DROP VIEW mod_source._v1_items CASCADE");
    let r = i.backup(3, "extra", "gone.obbk");
    assert_ne!(r.code, 0, "{}", r.text());
    assert_mentions(&r, &["mod_source._v1_items does not exist"]);
}

/// D99 module SQL lifecycle, item 3, the path of `obop migrate run`: the run takes the backup
/// itself when `OBOP_BACKUP_DIR` is set, before it runs the steps. Image 2 adds an export to a
/// database at image 1, so the export's view waits for its step when that backup is taken, and
/// the backup must not refuse.
#[test]
fn the_backup_a_migrate_run_takes_itself_lets_a_declared_export_wait_for_its_pending_step() {
    let Some(i) = Instance::new("run-backup") else {
        return;
    };
    i.provision(1, "extra");
    i.migrate_relaxed(1, "extra");
    i.provision(2, "extra");
    let dir = i.file("own-backups");
    std::fs::create_dir_all(&dir).unwrap();
    let owner = i.owner();
    let r = i.run_with_env(
        2,
        "extra",
        &[
            "migrate",
            "run",
            "--db",
            owner.as_str(),
            "--gates",
            "relaxed",
            "--disk-ok",
        ],
        &[("OBOP_BACKUP_DIR", dir.as_str())],
    );
    assert_eq!(
        r.code,
        0,
        "the run with its own backup:
{}",
        r.text()
    );
    let taken = std::fs::read_dir(&dir).unwrap().count();
    assert!(
        taken > 0,
        "the run took no backup:
{}",
        r.text()
    );
    assert_eq!(
        i.count("SELECT count(*) FROM pg_views WHERE schemaname = 'mod_source' AND viewname = '_v1_items'"),
        1
    );
}

/// D99 module SQL lifecycle, item 1. The strict order (backup, rehearse, run) of an image whose new
/// module reads another module's export in a view it makes: the rehearsal must keep the
/// exporter's schema while it runs the importer's step.
#[test]
fn a_rehearsal_keeps_the_schema_of_a_module_whose_view_a_later_module_reads_when_its_step_runs() {
    let Some(i) = Instance::new("rehearse-both") else {
        return;
    };
    i.provision(1, "extra");
    i.migrate_relaxed(1, "extra");
    let r = i.backup(1, "extra", "pre.obbk");
    assert_eq!(r.code, 0, "{}", r.text());
    // Image 3: source has a step to run (the export) and reader is new.
    i.provision(3, "extra");
    i.rehearse_and_run(3, "extra", "pre.obbk");
    assert_eq!(i.count("SELECT count(*) FROM mod_reader.titles"), 1);
}

/// D99 module SQL lifecycle, item 1, the second shape. The exporter has no step left to run (its
/// export is there already) and a new module reads the export when its step runs: the rehearsal
/// must make the exporter's schema as the copy's version says it is.
#[test]
fn a_rehearsal_makes_the_schema_of_a_module_with_no_pending_step_when_a_pending_step_reads_its_view()
 {
    let Some(i) = Instance::new("rehearse-one") else {
        return;
    };
    i.provision(2, "extra");
    i.migrate_relaxed(2, "extra");
    let r = i.backup(2, "extra", "pre.obbk");
    assert_eq!(r.code, 0, "{}", r.text());
    i.provision(3, "extra");
    i.rehearse_and_run(3, "extra", "pre.obbk");
    assert_eq!(i.count("SELECT count(*) FROM mod_reader.titles"), 1);
}
