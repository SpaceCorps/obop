//! `obop storage layout status|plan|rehearse|apply|revert` through the real binary (D104 Decision 9,
//! package Q6b): the flag parsing, the plan that is stored, the gates, the refusals, the exit codes,
//! the audit events and the conversion both ways. The refusals run on SQLite, which cannot hold a
//! typed table; the conversion runs on a scratch PostgreSQL database and is skipped unless
//! `OBOP_TEST_POSTGRES_URL` names a server.

use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    run_env(&[], args)
}

fn run_env(env: &[(&str, &str)], args: &[&str]) -> Output {
    // Shown when a test fails: which command it was.
    eprintln!("$ obop {}", args.join(" "));
    Command::new(env!("CARGO_BIN_EXE_obop"))
        .env_remove("OBOP_DATABASE_URL")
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
    assert!(!o.status.success(), "expected a failure: {}", text(o));
    text(o)
}

/// A package with one typed model `tl_item` (a text key, one text field).
fn typed_package() -> String {
    "[module]\nid = \"tl\"\nversion = \"0.1.0\"\nname = \"tl\"\ndescription = \"A typed module\"\nlicense = \"MIT\"\nrequires_core = \"^0.2\"\n\n[[model]]\nname = \"tl_item\"\ndescription = \"An item\"\nread_group = \"tl.user\"\nwrite_group = \"tl.user\"\nlayout = \"typed\"\n[[model.field]]\nname = \"title\"\ndescription = \"Title\"\nclass = \"none\"\n".to_string()
}

struct Dir(std::path::PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("obop-lay-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn s(&self, n: &str) -> String {
        self.0.join(n).display().to_string()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_layout_verbs_refuse_wrong_use_and_a_database_that_cannot_hold_a_table() {
    let dir = Dir::new("refuse");
    let url = format!("sqlite://{}", dir.s("l.db"));
    // A database from before versioning, as `migrate run` expects it.
    drop(obop_storage::open(&url).unwrap());
    ok(&run(&["migrate", "run", "--db", &url]));
    // No verb, an unknown verb, a missing model name and a flag that does not exist.
    fails(&run(&["storage", "layout", "--db", &url]));
    fails(&run(&["storage", "layout", "bogus", "--db", &url]));
    fails(&run(&["storage", "layout", "plan", "--db", &url]));
    fails(&run(&[
        "storage", "layout", "plan", "tl_item", "--nope", "--db", &url,
    ]));
    fails(&run(&[
        "storage", "layout", "status", "extra", "--db", &url,
    ]));
    // `rehearse` needs a scratch PostgreSQL database and says so.
    let t = fails(&run(&[
        "storage", "layout", "rehearse", "tl_item", "--from", "x", "--db", &url,
    ]));
    assert!(t.contains("--scratch"), "{t}");
    // Nothing is typed on a database that declares nothing.
    let t = ok(&run(&["storage", "layout", "status", "--db", &url]));
    assert!(t.contains("no installed model declares"), "{t}");
    // A model that is not declared typed cannot be planned, applied or reverted.
    for verb in ["plan", "apply", "revert"] {
        let t = fails(&run(&["storage", "layout", verb, "tl_item", "--db", &url]));
        assert!(!t.trim().is_empty(), "{verb}: a refusal says why");
    }
}

#[test]
fn a_model_with_documents_is_converted_and_reverted_through_the_command_line() {
    let Ok(base) = std::env::var("OBOP_TEST_POSTGRES_URL") else {
        eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run the conversion through the binary");
        return;
    };
    let name = format!("obop_lay_{}", std::process::id());
    let mut admin = postgres::Client::connect(&base, postgres::NoTls).expect("connect");
    admin
        .batch_execute(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
        .unwrap();
    admin
        .batch_execute(&format!("CREATE DATABASE {name}"))
        .unwrap();
    let (head, _) = base.rsplit_once('/').unwrap();
    let url = format!("{head}/{name}");
    let result = std::panic::catch_unwind(|| convert_both_ways(&url));
    let _ = admin.batch_execute(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"));
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

fn convert_both_ways(url: &str) {
    let dir = Dir::new("convert");
    let b = obop_storage::open(url).unwrap();
    ok(&run_env(
        &[("OBOP_MIGRATION_GATES", "relaxed")],
        &["migrate", "run", "--db", url],
    ));
    // Three documents of a model that the package declares typed, before the package is installed.
    for i in 1..=3 {
        let f = serde_json::json!({"title": format!("t{i}")});
        b.insert("tl_item", &i.to_string(), f.as_object().unwrap())
            .unwrap();
    }
    let pkg = dir.s("tl.toml");
    std::fs::write(&pkg, typed_package()).unwrap();
    ok(&run_env(
        &[("OBOP_MIGRATION_GATES", "relaxed")],
        &["modules", "install", &pkg, "--db", url],
    ));
    // It waits for its conversion: the records stay documents.
    let t = ok(&run(&["storage", "layout", "status", "--db", url]));
    assert!(t.contains("tl_item") && t.contains("pending"), "{t}");
    assert_eq!(b.list("tl_item").unwrap().len(), 3);
    // The plan lists nothing in the way, and a dry run stores nothing.
    let t = ok(&run(&[
        "storage",
        "layout",
        "plan",
        "tl_item",
        "--dry-run",
        "--db",
        url,
    ]));
    assert!(t.contains("not stored"), "{t}");
    // A production run is refused without its gates (a verified backup and a stored plan first),
    // and nothing moved.
    let t = fails(&run(&[
        "storage", "layout", "apply", "tl_item", "--db", url,
    ]));
    assert!(!t.trim().is_empty(), "{t}");
    let t = ok(&run(&["storage", "layout", "status", "--db", url]));
    assert!(t.contains("pending"), "{t}");
    // The plan is stored, then the conversion runs under relaxed gates.
    let t = ok(&run(&["storage", "layout", "plan", "tl_item", "--db", url]));
    assert!(t.contains("stored in the database"), "{t}");
    let t = ok(&run(&[
        "storage",
        "layout",
        "apply",
        "tl_item",
        "--gates",
        "relaxed",
        "--disk-ok",
        "--db",
        url,
    ]));
    assert!(t.contains("converted to its own table"), "{t}");
    assert!(t.contains("3 records"), "{t}");
    let t = ok(&run(&["storage", "layout", "status", "--db", url]));
    assert!(
        t.contains("tl_item") && t.contains("typed") && !t.contains("pending"),
        "{t}"
    );
    let mut c = postgres::Client::connect(url, postgres::NoTls).unwrap();
    let n: i64 = c
        .query_one("SELECT count(*) FROM tl_item", &[])
        .unwrap()
        .get(0);
    assert_eq!(n, 3, "the records are in the table");
    let n: i64 = c
        .query_one(
            "SELECT count(*) FROM obop_record WHERE model = 'tl_item'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(n, 0, "and not among the documents");
    // The conversion is an audit event of its own.
    let n: i64 = c
        .query_one(
            "SELECT count(*) FROM obop_record WHERE model = 'security_event' \
             AND data->>'kind' = 'layout_applied'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(n, 1, "layout_applied is recorded once");
    // And back.
    let t = ok(&run(&[
        "storage", "layout", "plan", "tl_item", "--revert", "--db", url,
    ]));
    assert!(t.contains("stored in the database"), "{t}");
    let t = ok(&run(&[
        "storage",
        "layout",
        "revert",
        "tl_item",
        "--gates",
        "relaxed",
        "--disk-ok",
        "--db",
        url,
    ]));
    assert!(t.contains("reverted to documents"), "{t}");
    let t = ok(&run(&["storage", "layout", "status", "--db", url]));
    assert!(t.contains("pending"), "{t}");
    let n: i64 = c
        .query_one(
            "SELECT count(*) FROM obop_record WHERE model = 'tl_item'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(n, 3, "the documents are back");
    let n: i64 = c
        .query_one(
            "SELECT count(*) FROM obop_record WHERE model = 'security_event'              AND data->>'kind' = 'layout_reverted'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(n, 1, "layout_reverted is recorded once");
}
