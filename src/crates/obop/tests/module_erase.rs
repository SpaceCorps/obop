//! D99 Decision 16, S7: `obop modules sql erase`, through a real customer binary
//! (`examples/customer_probe`, started as a process) and a real PostgreSQL database (the one
//! `OBOP_TEST_POSTGRES_URL` names; the tests that need it skip without it). The probe keeps one
//! table, `note`, keyed by its `title`; `PROBE_ERASE` makes it say how a person is erased from it.
//!
//! What the storage layer does (one transaction over several modules, a dry run that is read only,
//! a hook that fails or panics) is in `obop-storage`, `moderase_tests.rs`. Here: the command, what
//! it prints, what it writes to the security log, and the refusals of a build that declares
//! erasure badly.

#[path = "../examples/customer_probe/probe.rs"]
#[allow(dead_code)]
mod probe;

use obop_storage::testing::TestDb;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const SECRET: &str = "abababababababababababababababababababababababababababababababab";

struct Ran {
    out: String,
    err: String,
    code: i32,
}

fn probe_bin() -> PathBuf {
    // Cargo places examples beside the main binary, even with per-crate test directories.
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_obop"))
        .with_file_name("examples")
        .join(format!("customer_probe{}", std::env::consts::EXE_SUFFIX));
    assert!(
        bin.exists(),
        "{} is missing: build it first with `cargo build -p obop --example customer_probe`",
        bin.display()
    );
    bin
}

fn run(dir: &std::path::Path, args: &[&str], env: &[(&str, &str)]) -> Ran {
    let mut cmd = Command::new(probe_bin());
    cmd.args(args)
        .current_dir(dir)
        .env_remove("OBOP_DATABASE_URL")
        .env_remove("OBOP_TOKEN")
        .env_remove("OBOP_OPTIONAL_MODULES")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"").unwrap();
    let o = child.wait_with_output().unwrap();
    Ran {
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
        code: o.status.code().unwrap_or(-1),
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("obop-module-erase-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ---- no database ----------------------------------------------------------------------------

#[test]
fn list_prints_what_each_module_declared_and_connects_to_nothing() {
    let dir = scratch("list");
    let r = run(
        &dir,
        &["modules", "sql", "erase", "--list"],
        &[("PROBE_STEPS", "ok"), ("PROBE_ERASE", "hook")],
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("module probe:"), "{}", r.out);
    assert!(
        r.out.contains("note")
            && r.out.contains("title")
            && r.out
                .contains("rule: anonymise in place: the title is blanked"),
        "{}",
        r.out
    );
    let r = run(
        &dir,
        &["modules", "sql", "erase", "--list"],
        &[("PROBE_STEPS", "ok"), ("PROBE_ERASE", "delete")],
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("rule: delete"), "{}", r.out);
    // A build that keeps no person's rows says so, and an erase of it is a no-op.
    let r = run(&dir, &["modules", "sql", "erase", "--list"], &[]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("no module of this build keeps"), "{}", r.out);
    let r = run(&dir, &["modules", "sql", "erase", "--subject", "p1"], &[]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("nothing to erase"), "{}", r.out);
    assert!(r.out.contains("scope:"), "{}", r.out);
}

#[test]
fn the_command_needs_a_subject_and_refuses_a_list_with_one() {
    let dir = scratch("args");
    let env = [("PROBE_STEPS", "ok"), ("PROBE_ERASE", "delete")];
    let r = run(&dir, &["modules", "sql", "erase"], &env);
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.err.contains("--subject KEY"), "{}", r.err);
    let r = run(
        &dir,
        &["modules", "sql", "erase", "--list", "--subject", "x"],
        &env,
    );
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.err.contains("--list"), "{}", r.err);
    let r = run(&dir, &["modules", "sql", "erase", "--subject", ""], &env);
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.err.contains("subject is empty"), "{}", r.err);
}

#[test]
fn a_declaration_that_does_not_hold_together_refuses_the_build_and_names_the_module() {
    let dir = scratch("refused");
    // Says it holds personal data and names no table.
    let r = run(
        &dir,
        &["modules", "sql", "erase", "--list"],
        &[("PROBE_STEPS", "ok"), ("PROBE_ERASE", "no-tables")],
    );
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.err.contains("module probe") && r.err.contains("declares no table"),
        "{}",
        r.err
    );
    // Holds personal data but does not own SQL.
    let r = run(
        &dir,
        &["modules", "sql", "erase", "--list"],
        &[("PROBE_ERASE", "delete")],
    );
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.err.contains("module probe") && r.err.contains("declares_sql() is false"),
        "{}",
        r.err
    );
    // `modules check` says the same, so a customer finds it before it runs an erase.
    let r = run(
        &dir,
        &["modules", "check"],
        &[("PROBE_STEPS", "ok"), ("PROBE_ERASE", "no-tables")],
    );
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.err.contains("declares no table"), "{}", r.err);
}

// ---- a database -----------------------------------------------------------------------------

/// A database with the probe's schema made by `migrate run`, its module login provisioned and
/// three notes of two people.
struct Pg {
    db: Option<TestDb>,
    dir: PathBuf,
    login: String,
    login_url: String,
    group: String,
}

impl Pg {
    fn new(name: &str) -> Option<Pg> {
        if std::env::var("OBOP_MODULE_DATABASE_URL").is_ok() {
            eprintln!("skipped: OBOP_MODULE_DATABASE_URL is set in this environment");
            return None;
        }
        let mut db = TestDb::new()?;
        let login_url = db
            .role(
                "modsql",
                "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
            )
            .unwrap();
        let login = db.role_name("modsql");
        let group = obop_storage::modsql::group_role_of(&login, "probe").unwrap();
        let pg = Pg {
            dir: scratch(name),
            db: Some(db),
            login,
            login_url,
            group,
        };
        let owner = pg.db().url().to_string();
        let env = pg.env("");
        let r = run(
            &pg.dir,
            &["modules", "sql", "provision", "--db", &owner],
            &env,
        );
        assert_eq!(r.code, 0, "{}{}", r.out, r.err);
        let r = run(
            &pg.dir,
            &["migrate", "run", "--db", &owner, "--gates", "relaxed"],
            &env,
        );
        assert_eq!(r.code, 0, "{}{}", r.out, r.err);
        pg.db()
            .connect()
            .batch_execute(
                "INSERT INTO mod_probe.note (title) VALUES ('alice'), ('alice'), ('bob')",
            )
            .unwrap();
        Some(pg)
    }

    fn db(&self) -> &TestDb {
        self.db.as_ref().unwrap()
    }

    fn env<'a>(&'a self, erase: &'a str) -> Vec<(&'a str, &'a str)> {
        let mut e = vec![
            ("PROBE_STEPS", "ok"),
            ("OBOP_DB_MODULE_ROLE", self.login.as_str()),
            ("OBOP_MODULE_DATABASE_URL", self.login_url.as_str()),
            ("OBOP_SECRET_KEY", SECRET),
        ];
        if !erase.is_empty() {
            e.push(("PROBE_ERASE", erase));
        }
        e
    }

    fn erase(&self, mode: &str, extra: &[&str]) -> Ran {
        let owner = self.db().url().to_string();
        let mut args = vec!["modules", "sql", "erase", "--db", owner.as_str()];
        args.extend_from_slice(extra);
        run(&self.dir, &args, &self.env(mode))
    }

    fn titles(&self) -> Vec<String> {
        self.db()
            .connect()
            .query("SELECT title FROM mod_probe.note ORDER BY id", &[])
            .unwrap()
            .iter()
            .map(|r| r.get(0))
            .collect()
    }

    /// The details of the `module_erase` lines of the security log, sorted by their text (the log's
    /// own order is by second, which two lines of one run share): a test that cares which line
    /// is new reads the log before and after the run.
    fn log(&self) -> Vec<String> {
        let b = obop_storage::open(self.db().url()).unwrap();
        let mut all: Vec<(String, String)> = b
            .list("security_event")
            .unwrap()
            .into_iter()
            .map(|(_, f)| {
                let get = |k: &str| f.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                (get("kind"), get("detail"))
            })
            .filter(|(k, _)| k == "module_erase")
            .collect();
        all.sort();
        all.into_iter().map(|(_, d)| d).collect()
    }
}

impl Drop for Pg {
    fn drop(&mut self) {
        let admin = self.db.as_ref().map(|d| d.admin_url().to_string());
        // The database and the login role go first (TestDb), then the group, which belongs to the
        // server and not to the database.
        self.db.take();
        if let Some(url) = admin
            && let Ok(mut c) = obop_storage::tls::connect(&url)
        {
            let _ = c.batch_execute(&format!("DROP ROLE IF EXISTS \"{}\"", self.group));
        }
    }
}

#[test]
fn a_dry_run_counts_and_changes_nothing_and_an_erase_deletes_and_both_leave_a_line_of_counts() {
    let Some(pg) = Pg::new("delete") else {
        return;
    };
    let before = pg.titles();
    assert_eq!(before, ["first", "alice", "alice", "bob"]);
    let r = pg.erase("delete", &["--subject", "alice", "--dry-run"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("dry run: nothing was changed")
            && r.out.contains("2 row(s)")
            && r.out.contains("total 2 row(s) in 1 table(s)")
            && r.out.contains("scope:"),
        "{}",
        r.out
    );
    assert_eq!(pg.titles(), before, "a dry run changed a row");
    let after_dry = pg.log();
    assert_eq!(after_dry.len(), 1, "{after_dry:?}");
    assert!(
        after_dry[0].contains("dry run, nothing changed")
            && after_dry[0].contains("2 row(s) in 1 table(s)"),
        "{after_dry:?}"
    );
    let r = pg.erase("delete", &["--subject", "alice"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("erased, in one transaction:") && r.out.contains("total 2 row(s)"),
        "{}",
        r.out
    );
    assert_eq!(pg.titles(), ["first", "bob"]);
    // Run again: the rows are gone and that is zero rows, not an error.
    let r = pg.erase("delete", &["--subject", "alice"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.contains("total 0 row(s)"), "{}", r.out);
    // The security log has a line per run, counts only: not the key, not a row.
    let log = pg.log();
    assert_eq!(log.len(), 3, "{log:?}");
    assert!(
        log.iter()
            .any(|l| l.contains("erased:") && l.contains("module probe")),
        "{log:?}"
    );
    assert_eq!(
        log.iter().filter(|l| l.contains("dry run")).count(),
        1,
        "{log:?}"
    );
    for l in &log {
        assert!(!l.contains("alice"), "{l}");
    }
    for text in [&r.out, &r.err] {
        assert!(!text.contains("alice"), "{text}");
    }
}

#[test]
fn an_erase_whose_log_line_cannot_be_written_says_it_is_committed_and_does_not_exit_zero() {
    let Some(pg) = Pg::new("nolog") else {
        return;
    };
    // The security log refuses new lines (a constraint that checks new rows only).
    pg.db()
        .connect()
        .batch_execute(
            "ALTER TABLE obop_record ADD CONSTRAINT no_new_log CHECK (model <> 'security_event') NOT VALID",
        )
        .unwrap();
    let r = pg.erase("delete", &["--subject", "alice"]);
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.err.contains("COMMITTED") && r.err.contains("security-log line could not be written"),
        "{}",
        r.err
    );
    assert!(r.out.contains("erased, in one transaction:"), "{}", r.out);
    assert_eq!(pg.titles(), ["first", "bob"], "the erase was committed");
    assert!(!r.err.contains("alice") && !r.out.contains("alice"));
    // A dry run says the same, with its own words.
    let r = pg.erase("delete", &["--subject", "bob", "--dry-run"]);
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.err.contains("the dry run changed nothing"), "{}", r.err);
    assert_eq!(pg.titles(), ["first", "bob"]);
}

#[test]
fn a_subject_flag_with_no_value_is_refused_and_never_runs_an_erase() {
    let Some(pg) = Pg::new("noval") else {
        return;
    };
    for args in [
        &["--subject", "--dry-run"][..],
        &["--dry-run", "--subject"][..],
        &["--subject"][..],
    ] {
        let r = pg.erase("delete", args);
        assert_ne!(r.code, 0, "{args:?}: {}{}", r.out, r.err);
        assert!(r.err.contains("--subject needs a value"), "{}", r.err);
    }
    assert_eq!(pg.titles(), ["first", "alice", "alice", "bob"]);
    assert!(pg.log().is_empty());
}

#[test]
fn a_module_with_a_hook_rule_erases_with_its_own_code_and_counts_the_same_in_a_dry_run() {
    let Some(pg) = Pg::new("hook") else {
        return;
    };
    let r = pg.erase("hook", &["--subject", "alice", "--dry-run"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("2 row(s)") && r.out.contains("rule: anonymise in place"),
        "{}",
        r.out
    );
    assert_eq!(pg.titles(), ["first", "alice", "alice", "bob"]);
    let r = pg.erase("hook", &["--subject", "alice"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_eq!(pg.titles(), ["first", "erased", "erased", "bob"]);
}

#[test]
fn a_hook_that_fails_rolls_back_and_the_failure_is_in_the_log_without_the_modules_words() {
    let Some(pg) = Pg::new("fails") else {
        return;
    };
    let r = pg.erase("hook-fails", &["--subject", "alice"]);
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.err.contains("rolled back and nothing was changed")
            && r.err.contains("module probe, table note")
            && r.err.contains("the module refused to finish"),
        "{}",
        r.err
    );
    // The hook had deleted the rows before it failed: they are back.
    assert_eq!(pg.titles(), ["first", "alice", "alice", "bob"]);
    let log = pg.log();
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(
        log[0].contains("failed and rolled back")
            && log[0].contains("module probe")
            && log[0].contains("table note"),
        "{log:?}"
    );
    // What the module said is for the operator's screen; the log keeps the names only.
    assert!(!log[0].contains("refused"), "{log:?}");
}

#[test]
fn a_hook_rule_without_a_hook_fails_the_dry_run_before_anything_changes() {
    let Some(pg) = Pg::new("forgot") else {
        return;
    };
    let r = pg.erase("forgot", &["--subject", "alice", "--dry-run"]);
    assert_ne!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.err.contains("the module does not implement erase_sql"),
        "{}",
        r.err
    );
    assert_eq!(pg.titles(), ["first", "alice", "alice", "bob"]);
}
