//! The scratch and record-in databases of `obop migrate rehearse` and `obop drill` without their
//! address on the command line, where the machine's process list would show its password:
//! `OBOP_SCRATCH_DATABASE_URL`, `OBOP_RECORD_IN_DATABASE_URL`, `--scratch-file` and
//! `--record-in-file`, through the real binary. The flag still wins, and no output names an
//! address with its password, also when the command refuses. The scratch database on PostgreSQL
//! is the one `OBOP_TEST_POSTGRES_URL` names (those tests skip without it); the rest run on SQLite.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const KEY: &str = "abababababababababababababababababababababababababababababababab";
const SCRATCH: &str = "OBOP_SCRATCH_DATABASE_URL";
const RECORD_IN: &str = "OBOP_RECORD_IN_DATABASE_URL";

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("obop-scr-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn p(&self, n: &str) -> PathBuf {
        self.0.join(n)
    }
    fn s(&self, n: &str) -> String {
        self.p(n).display().to_string()
    }
    fn url(&self, n: &str) -> String {
        format!("sqlite://{}", self.p(n).display())
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(env: &[(&str, &str)], args: &[&str]) -> Output {
    eprintln!("$ obop {}", args.join(" "));
    Command::new(env!("CARGO_BIN_EXE_obop"))
        .env_remove("OBOP_DATABASE_URL")
        .env_remove(SCRATCH)
        .env_remove(RECORD_IN)
        .env_remove("OBOP_SECRET_KEY")
        .env_remove("OBOP_SECRET_KEY_PREVIOUS")
        .env_remove("OBOP_BACKUP_KEY")
        .env_remove("OBOP_BACKUP_KEY_PREVIOUS")
        .env_remove("OBOP_BACKUP_DIR")
        .env_remove("OBOP_BACKUP_COPY_DIR")
        .env_remove("OBOP_BACKUP_SCHEDULE")
        .env_remove("OBOP_MIGRATION_GATES")
        .env_remove("OBOP_AUTO_MIGRATE")
        .env_remove("OBOP_DEV_INSECURE_KEY")
        .env("OBOP_REQUIRE_MFA_FOR_ADMINS", "0")
        .envs(env.iter().copied())
        .args(args)
        .output()
        .expect("run obop")
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}", text(o));
    text(o)
}

fn fails(o: &Output) -> String {
    assert!(!o.status.success(), "expected a refusal: {}", text(o));
    text(o)
}

/// A current SQLite database with two records, and a sealed backup of it.
fn source(dir: &Dir) -> (String, String) {
    let url = dir.url("src.db");
    let b = obop_storage::open(&url).unwrap();
    let f = |v: serde_json::Value| v.as_object().unwrap().clone();
    b.insert(
        "auth_user",
        "ada",
        &f(serde_json::json!({"groups": ["base.user"]})),
    )
    .unwrap();
    b.insert(
        "party",
        "p1",
        &f(serde_json::json!({"name": "Ada Lovelace"})),
    )
    .unwrap();
    drop(b);
    let keys = [("OBOP_BACKUP_KEY", KEY), ("OBOP_SECRET_KEY", KEY)];
    ok(&run(&keys, &["migrate", "run", "--db", &url]));
    let out = dir.s("b");
    ok(&run(&keys, &["backup", "--db", &url, "--out", &out]));
    let backup = only_file(&dir.p("b"), ".obbk");
    (url, backup.display().to_string())
}

fn only_file(dir: &Path, ext: &str) -> PathBuf {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(ext))
        .collect();
    assert_eq!(v.len(), 1, "{v:?}");
    v.remove(0)
}

/// How many drills the database holds as evidence.
fn drills(url: &str) -> usize {
    ok(&run(&[], &["storage", "show", "--db", url]))
        .matches("drill 20")
        .count()
}

/// An empty SQLite database for a scratch copy.
fn empty_sqlite(dir: &Dir, name: &str) -> String {
    let url = dir.url(name);
    drop(obop_storage::open(&url).unwrap());
    url
}

/// A fresh, empty PostgreSQL database on the test server, dropped again with the guard.
struct PgDb {
    admin: postgres::Client,
    name: String,
    url: String,
}

impl PgDb {
    fn new(tag: &str) -> Option<PgDb> {
        let Ok(base) = std::env::var("OBOP_TEST_POSTGRES_URL") else {
            eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run the PostgreSQL scratch cases");
            return None;
        };
        let name = format!("obop_scr_{tag}_{}", std::process::id());
        let mut admin = postgres::Client::connect(&base, postgres::NoTls).expect("connect");
        admin
            .batch_execute(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
            .unwrap();
        admin
            .batch_execute(&format!("CREATE DATABASE {name}"))
            .unwrap();
        let (head, _) = base.rsplit_once('/').unwrap();
        let url = format!("{head}/{name}");
        Some(PgDb { admin, name, url })
    }
    fn records(&self) -> usize {
        obop_storage::open(&self.url).unwrap().total().unwrap()
    }
    /// The test server's password, to show it never reaches the output.
    fn password(&self) -> Option<String> {
        let rest = self.url.split_once("://")?.1;
        let (login, _) = rest.rsplit_once('@')?;
        Some(login.split_once(':')?.1.to_string())
    }
    /// The same address with another password.
    fn with_password(&self, pw: &str) -> String {
        let (scheme, rest) = self.url.split_once("://").unwrap();
        let (login, host) = rest.rsplit_once('@').unwrap();
        let user = login.split_once(':').map_or(login, |(u, _)| u);
        format!("{scheme}://{user}:{pw}@{host}")
    }
}

impl Drop for PgDb {
    fn drop(&mut self) {
        let _ = self.admin.batch_execute(&format!(
            "DROP DATABASE IF EXISTS {} WITH (FORCE)",
            self.name
        ));
    }
}

/// No password of the test server, and no marker, in what the command printed.
fn no_secret(t: &str, secrets: &[&str]) {
    for s in secrets.iter().filter(|s| !s.is_empty()) {
        assert!(!t.contains(s), "the output names a password: {t}");
    }
}

#[test]
fn rehearse_takes_its_scratch_database_from_the_variable() {
    let Some(scratch) = PgDb::new("rh") else {
        return;
    };
    let dir = Dir::new("rh");
    let (src, backup) = source(&dir);
    let t = ok(&run(
        &[
            ("OBOP_BACKUP_KEY", KEY),
            ("OBOP_SECRET_KEY", KEY),
            (SCRATCH, &scratch.url),
        ],
        &["migrate", "rehearse", "--from", &backup, "--db", &src],
    ));
    // It ran on the PostgreSQL database the variable names, not on a temporary SQLite file.
    assert!(t.contains(" in postgres:"), "{t}");
    assert!(t.contains("REHEARSAL PASSED"), "{t}");
    let pw = scratch.password().unwrap_or_default();
    no_secret(&t, &[&pw]);
    // A rehearsal leaves its scratch database empty again.
    assert_eq!(scratch.records(), 0);
}

#[test]
fn a_drill_restores_into_the_scratch_and_records_into_the_database_the_variables_name() {
    let Some(scratch) = PgDb::new("dr") else {
        return;
    };
    let dir = Dir::new("dr");
    let (src, backup) = source(&dir);
    let before = drills(&src);
    let t = ok(&run(
        &[
            ("OBOP_BACKUP_KEY", KEY),
            ("OBOP_SECRET_KEY", KEY),
            (SCRATCH, &scratch.url),
            (RECORD_IN, &src),
        ],
        &["drill", &backup, "--keep"],
    ));
    assert!(
        t.contains("DRILL PASSED") && t.contains("recorded as drill-"),
        "{t}"
    );
    // The copy is in the PostgreSQL scratch database (kept with --keep) ...
    assert!(scratch.records() > 0, "the drill restored into the scratch");
    // ... and the result is the evidence in the record-in database.
    assert_eq!(drills(&src), before + 1);
    let pw = scratch.password().unwrap_or_default();
    no_secret(&t, &[&pw]);
    // An address from the variable is the operator's own, as one on the command line is: a
    // direct connection, which the server's transaction-pooler layout does not refuse.
    let Some(scratch2) = PgDb::new("dp") else {
        return;
    };
    let t = ok(&run(
        &[
            ("OBOP_BACKUP_KEY", KEY),
            ("OBOP_SECRET_KEY", KEY),
            ("OBOP_DB_POOLER", "transaction"),
            (SCRATCH, &scratch2.url),
        ],
        &["drill", &backup],
    ));
    assert!(t.contains("DRILL PASSED"), "{t}");
}

#[test]
fn the_addresses_can_come_from_files_and_the_flag_wins_over_the_variable() {
    let dir = Dir::new("files");
    let (src, backup) = source(&dir);
    let keys = [("OBOP_BACKUP_KEY", KEY), ("OBOP_SECRET_KEY", KEY)];
    // From files, with the white space an editor leaves around a line.
    let scratch = empty_sqlite(&dir, "scratch1.db");
    std::fs::write(dir.p("scratch.addr"), format!("  {scratch}\n")).unwrap();
    std::fs::write(dir.p("record.addr"), format!("{src}\r\n")).unwrap();
    let before = drills(&src);
    let t = ok(&run(
        &keys,
        &[
            "drill",
            &backup,
            "--keep",
            "--scratch-file",
            &dir.s("scratch.addr"),
            "--record-in-file",
            &dir.s("record.addr"),
        ],
    ));
    assert!(t.contains("DRILL PASSED"), "{t}");
    assert!(obop_storage::open(&scratch).unwrap().total().unwrap() > 0);
    assert_eq!(drills(&src), before + 1);
    // The rehearsal reads its scratch from a file too (a SQLite one, so it says sqlite).
    let scratch2 = empty_sqlite(&dir, "scratch2.db");
    std::fs::write(dir.p("scratch2.addr"), &scratch2).unwrap();
    let t = ok(&run(
        &keys,
        &[
            "migrate",
            "rehearse",
            "--from",
            &backup,
            "--db",
            &src,
            "--scratch-file",
            &dir.s("scratch2.addr"),
        ],
    ));
    assert!(t.contains("REHEARSAL PASSED"), "{t}");
    // An empty file and a missing one are refused, and so are a flag and its file together.
    std::fs::write(dir.p("empty.addr"), "\n").unwrap();
    fails(&run(
        &keys,
        &["drill", &backup, "--scratch-file", &dir.s("empty.addr")],
    ));
    fails(&run(
        &keys,
        &["drill", &backup, "--scratch-file", &dir.s("missing.addr")],
    ));
    fails(&run(
        &keys,
        &[
            "drill",
            &backup,
            "--scratch",
            "temp",
            "--scratch-file",
            &dir.s("scratch.addr"),
        ],
    ));
    // The flag wins over a variable that would refuse.
    let bad = "mysql://nobody:nothing@nowhere/db";
    let scratch3 = empty_sqlite(&dir, "scratch3.db");
    let before = drills(&src);
    let t = ok(&run(
        &[
            ("OBOP_BACKUP_KEY", KEY),
            ("OBOP_SECRET_KEY", KEY),
            (SCRATCH, bad),
            (RECORD_IN, bad),
        ],
        &[
            "drill",
            &backup,
            "--scratch",
            &scratch3,
            "--record-in",
            &src,
        ],
    ));
    assert!(t.contains("DRILL PASSED"), "{t}");
    assert_eq!(drills(&src), before + 1);
    let scratch4 = empty_sqlite(&dir, "scratch4.db");
    let t = ok(&run(
        &[
            ("OBOP_SECRET_KEY", KEY),
            ("OBOP_BACKUP_KEY", KEY),
            (SCRATCH, bad),
        ],
        &[
            "migrate",
            "rehearse",
            "--from",
            &backup,
            "--db",
            &src,
            "--scratch",
            &scratch4,
        ],
    ));
    assert!(t.contains("REHEARSAL PASSED"), "{t}");
    // `--record-later` keeps the result in a file even where the variable names a database, and
    // `--record-from` then records it there.
    let kept = dir.s("kept.json");
    let env = [
        ("OBOP_BACKUP_KEY", KEY),
        ("OBOP_SECRET_KEY", KEY),
        (RECORD_IN, src.as_str()),
    ];
    let before = drills(&src);
    ok(&run(&env, &["drill", &backup, "--record-later", &kept]));
    assert_eq!(drills(&src), before, "kept, not recorded");
    ok(&run(
        &env,
        &["drill", "--record-from", &kept, "--server", "ok"],
    ));
    assert_eq!(drills(&src), before + 1);
}

#[test]
fn no_output_names_an_address_with_its_password_also_when_the_command_refuses() {
    let dir = Dir::new("secret");
    let (src, backup) = source(&dir);
    let mark = format!("Zq9pw{}", std::process::id());
    let bad = format!("mysql://ops:{mark}@db.example/scratch");
    let keys = [("OBOP_BACKUP_KEY", KEY), ("OBOP_SECRET_KEY", KEY)];
    let with = |var: &'static str, v: &str| -> Vec<(&'static str, String)> {
        vec![
            ("OBOP_BACKUP_KEY", KEY.to_string()),
            ("OBOP_SECRET_KEY", KEY.to_string()),
            (var, v.to_string()),
        ]
    };
    let run_with = |env: &[(&'static str, String)], args: &[&str]| -> Output {
        let e: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        run(&e, args)
    };
    // The variable is used, so a scratch the drill cannot use is a refusal that names no password.
    let t = fails(&run_with(&with(SCRATCH, &bad), &["drill", &backup]));
    no_secret(&t, &[&mark]);
    let t = fails(&run_with(
        &with(SCRATCH, &bad),
        &["migrate", "rehearse", "--from", &backup, "--db", &src],
    ));
    no_secret(&t, &[&mark]);
    // A record-in database the storage layer does not know: the storage layer quotes the address
    // it refuses, so the command refuses it first, naming the variable and not the value.
    let t = fails(&run_with(&with(RECORD_IN, &bad), &["drill", &backup]));
    assert!(t.contains(RECORD_IN), "the refusal names the variable: {t}");
    no_secret(&t, &[&mark, "db.example"]);
    // Forms that are no URL at all, such as the keyword form with a password, are no exception.
    let kept = dir.s("kept.json");
    ok(&run(&keys, &["drill", &backup, "--record-later", &kept]));
    let keyword = format!("host=db.example user=ops password={mark} dbname=scratch");
    let typo = format!("postgres:ops:{mark}@db.example/scratch");
    for odd in [&keyword, &typo] {
        let t = fails(&run_with(&with(RECORD_IN, odd), &["drill", &backup]));
        no_secret(&t, &[&mark, "db.example"]);
        let t = fails(&run_with(
            &with(RECORD_IN, odd),
            &["drill", "--record-from", &kept, "--server", "ok"],
        ));
        no_secret(&t, &[&mark, "db.example"]);
        std::fs::write(dir.p("odd.addr"), odd).unwrap();
        let t = fails(&run(
            &keys,
            &["drill", &backup, "--record-in-file", &dir.s("odd.addr")],
        ));
        no_secret(&t, &[&mark, "db.example"]);
        let t = fails(&run(&keys, &["drill", &backup, "--record-in", odd]));
        no_secret(&t, &[&mark, "db.example"]);
    }
    // The same from files, and on the command line (the flag is still allowed).
    std::fs::write(dir.p("bad.addr"), &bad).unwrap();
    let t = fails(&run(
        &keys,
        &["drill", &backup, "--record-in-file", &dir.s("bad.addr")],
    ));
    no_secret(&t, &[&mark]);
    let t = fails(&run(
        &keys,
        &["drill", &backup, "--scratch-file", &dir.s("bad.addr")],
    ));
    no_secret(&t, &[&mark]);
    let t = fails(&run(&keys, &["drill", &backup, "--record-in", &bad]));
    no_secret(&t, &[&mark]);
    let t = fails(&run_with(
        &with(RECORD_IN, &bad),
        &["drill", "--record-from", &kept, "--server", "ok"],
    ));
    no_secret(&t, &[&mark]);
    // A password in a parameter of the address is a password too.
    let param = format!("mysql://db.example/scratch?user=ops&password={mark}");
    let t = fails(&run_with(&with(RECORD_IN, &param), &["drill", &backup]));
    no_secret(&t, &[&mark]);

    // On the test PostgreSQL server: a wrong password is refused without being printed, and a
    // drill and a rehearsal that work print neither address's password.
    let Some(scratch) = PgDb::new("sec") else {
        return;
    };
    let wrong = scratch.with_password(&mark);
    let t = fails(&run_with(&with(SCRATCH, &wrong), &["drill", &backup]));
    no_secret(&t, &[&mark]);
    let t = fails(&run_with(
        &with(SCRATCH, &wrong),
        &["migrate", "rehearse", "--from", &backup, "--db", &src],
    ));
    no_secret(&t, &[&mark]);
    let t = fails(&run_with(&with(RECORD_IN, &wrong), &["drill", &backup]));
    no_secret(&t, &[&mark]);
    let pw = scratch.password().unwrap_or_default();
    let t = ok(&run_with(&with(SCRATCH, &scratch.url), &["drill", &backup]));
    assert!(t.contains("DRILL PASSED"), "{t}");
    no_secret(&t, &[&pw]);
}

#[test]
fn the_instances_own_database_is_never_the_scratch_also_when_a_variable_names_the_record_in() {
    let dir = Dir::new("own");
    let (_src, backup) = source(&dir);
    let own = empty_sqlite(&dir, "own.db");
    let other = empty_sqlite(&dir, "other.db");
    let env = [
        ("OBOP_BACKUP_KEY", KEY),
        ("OBOP_SECRET_KEY", KEY),
        ("OBOP_DATABASE_URL", own.as_str()),
        (SCRATCH, own.as_str()),
    ];
    let t = fails(&run(&env, &["drill", &backup]));
    assert!(t.contains("production database"), "{t}");
    // A variable for the record-in database does not displace the check.
    let mut with_record_in = env.to_vec();
    with_record_in.push((RECORD_IN, other.as_str()));
    let t = fails(&run(&with_record_in, &["drill", &backup]));
    assert!(t.contains("production database"), "{t}");
    assert_eq!(
        obop_storage::open(&own).unwrap().total().unwrap(),
        0,
        "nothing was restored into the instance's own database"
    );
}

#[test]
fn a_sqlite_record_in_that_holds_a_password_text_is_refused_without_it() {
    let dir = Dir::new("sqlpw");
    let (_src, backup) = source(&dir);
    let mark = format!("Zq9pw{}", std::process::id());
    let odd = format!("sqlite:host=x password={mark}");
    let keys = [("OBOP_BACKUP_KEY", KEY), ("OBOP_SECRET_KEY", KEY)];
    let mut env = keys.to_vec();
    env.push((RECORD_IN, odd.as_str()));
    let t = fails(&run(&env, &["drill", &backup]));
    no_secret(&t, &[&mark]);
    let t = fails(&run(&keys, &["drill", &backup, "--record-in", &odd]));
    no_secret(&t, &[&mark]);
}
