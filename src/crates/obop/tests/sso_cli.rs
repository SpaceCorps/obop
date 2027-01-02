//! `obop admin sso ...` through the real binary (D91): the provider is configured, bound, shown and
//! removed from the command line, and the rules that guard it hold there as they do for an
//! administrator at the screen. The sign-in itself is in `src/sso_tests.rs`.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const TENANT: &str = "11111111-2222-3333-4444-555555555555";
const OTHER: &str = "99999999-2222-3333-4444-555555555555";
const CLIENT: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const OID: &str = "0f0f0f0f-1111-2222-3333-444444444444";
const SECRET: &str = "cli-test-client-secret-5d2e";

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("obop-sso-cli-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn url(&self) -> String {
        format!("sqlite://{}", self.0.join("sso.sqlite").display())
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn obop(url: &str, args: &[&str], stdin: Option<&str>) -> Output {
    obop_with(url, args, stdin, &[])
}

/// [`obop`] with more settings in the environment of the process.
fn obop_with(url: &str, args: &[&str], stdin: Option<&str>, env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_obop"));
    c.env_clear();
    for keep in ["SystemRoot", "SYSTEMROOT", "PATH", "TEMP", "TMP", "HOME"] {
        if let Ok(v) = std::env::var(keep) {
            c.env(keep, v);
        }
    }
    c.env("OBOP_SECRET_KEY", KEY)
        .env("OBOP_REQUIRE_MFA_FOR_ADMINS", "0")
        .envs(env.iter().copied())
        .args(args)
        .args(["--db", url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    let mut pipe = child.stdin.take().unwrap();
    if let Some(s) = stdin {
        pipe.write_all(s.as_bytes()).unwrap();
    }
    drop(pipe);
    child.wait_with_output().unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn ok(o: Output) -> String {
    assert!(o.status.success(), "{}", text(&o));
    text(&o)
}

fn refused(o: Output) -> String {
    assert!(!o.status.success(), "expected a refusal, got: {}", text(&o));
    text(&o)
}

#[test]
fn the_provider_is_configured_shown_kept_and_removed_from_the_command_line() {
    let dir = Dir::new("provider");
    let url = dir.url();
    ok(obop(
        &url,
        &["admin", "create", "ada", "--groups", "base.user"],
        Some("a long enough password 1\n"),
    ));
    assert!(
        ok(obop(&url, &["admin", "sso", "status"], None)).contains("provider: none configured")
    );

    // The input is checked.
    assert!(refused(obop(&url, &["admin", "sso", "configure"], None)).contains("--tenant"));
    assert!(
        refused(obop(
            &url,
            &["admin", "sso", "configure", "--tenant", TENANT],
            None
        ))
        .contains("--client-id")
    );
    let bad = refused(obop(
        &url,
        &[
            "admin",
            "sso",
            "configure",
            "--tenant",
            "common",
            "--client-id",
            CLIENT,
            "--secret-stdin",
        ],
        Some(&format!("{SECRET}\n")),
    ));
    assert!(bad.contains("multi-tenant"), "{bad}");
    assert!(
        refused(obop(
            &url,
            &[
                "admin",
                "sso",
                "configure",
                "--tenant",
                TENANT,
                "--client-id",
                CLIENT,
                "--enabled",
                "--disabled",
            ],
            None
        ))
        .contains("not both")
    );

    // The first configuration is on, and the secret is stored and never printed.
    let done = ok(obop(
        &url,
        &[
            "admin",
            "sso",
            "configure",
            "--tenant",
            TENANT,
            "--client-id",
            CLIENT,
            "--secret-stdin",
        ],
        Some(&format!("{SECRET}\n")),
    ));
    assert!(
        done.contains("enabled") && !done.contains("not enabled"),
        "{done}"
    );
    assert!(!done.contains(SECRET));
    let status = ok(obop(&url, &["admin", "sso", "status"], None));
    assert!(
        status.contains(TENANT)
            && status.contains(", enabled,")
            && !status.contains("not enabled")
            && status.contains("client secret stored"),
        "{status}"
    );
    assert!(!status.contains(SECRET));

    // Switched off on purpose, and a later configuration without the switch keeps it off.
    let off = ok(obop(
        &url,
        &[
            "admin",
            "sso",
            "configure",
            "--tenant",
            TENANT,
            "--client-id",
            CLIENT,
            "--disabled",
        ],
        None,
    ));
    assert!(off.contains("not enabled"), "{off}");
    let status = ok(obop(&url, &["admin", "sso", "status"], None));
    assert!(status.contains(", not enabled,"), "{status}");
    let kept = ok(obop(
        &url,
        &[
            "admin",
            "sso",
            "configure",
            "--tenant",
            TENANT,
            "--client-id",
            CLIENT,
        ],
        None,
    ));
    assert!(kept.contains("not enabled"), "{kept}");
    let on = ok(obop(
        &url,
        &[
            "admin",
            "sso",
            "configure",
            "--tenant",
            TENANT,
            "--client-id",
            CLIENT,
            "--enabled",
        ],
        None,
    ));
    assert!(
        on.contains("enabled") && !on.contains("not enabled"),
        "{on}"
    );
}

/// D91 Decision 1 on the real binary: `OBOP_OIDC_TEST_AUTHORITY` is read from the process
/// environment, it is honoured only together with `OBOP_CONNECTORS_ALLOW_LOOPBACK` in the spelling
/// the outbound client reads, and each case says so on standard error in one line.
#[test]
fn the_test_authority_of_the_process_is_ignored_without_the_loopback_setting_and_says_so() {
    let dir = Dir::new("authority");
    let url = dir.url();
    ok(obop(
        &url,
        &["admin", "create", "ada", "--groups", "base.user"],
        Some(
            "a long enough password 1
",
        ),
    ));
    const LO: &str = "http://127.0.0.1:4455";
    let stderr = |env: &[(&str, &str)]| {
        let o = obop_with(&url, &["admin", "sso", "status"], None, env);
        assert!(o.status.success(), "{}", text(&o));
        String::from_utf8_lossy(&o.stderr).to_string()
    };
    let ignored = "OBOP_OIDC_TEST_AUTHORITY is ignored: it works only together with OBOP_CONNECTORS_ALLOW_LOOPBACK=1";
    // How many lines of standard error are about the variable (a case says it once).
    let about = |e: &str| {
        e.lines()
            .filter(|l| l.contains("OBOP_OIDC_TEST_AUTHORITY"))
            .count()
    };
    // Nothing set, or the flag alone: nothing to say.
    assert!(!stderr(&[]).contains("OBOP_OIDC_TEST_AUTHORITY"));
    assert!(
        !stderr(&[("OBOP_CONNECTORS_ALLOW_LOOPBACK", "1")]).contains("OBOP_OIDC_TEST_AUTHORITY")
    );
    // The variable alone, or with a flag the outbound client does not read: ignored, and said.
    let alone = stderr(&[("OBOP_OIDC_TEST_AUTHORITY", LO)]);
    assert!(
        alone.contains(ignored) && !alone.contains("WARNING"),
        "{alone}"
    );
    assert_eq!(about(&alone), 1, "{alone}");
    for flag in ["yes", "0", "", "TRUE", "on"] {
        let e = stderr(&[
            ("OBOP_OIDC_TEST_AUTHORITY", LO),
            ("OBOP_CONNECTORS_ALLOW_LOOPBACK", flag),
        ]);
        assert!(
            e.contains(ignored) && !e.contains("WARNING"),
            "flag {flag:?}: {e}"
        );
        assert_eq!(about(&e), 1, "flag {flag:?}: {e}");
    }
    // Both, in either of the two spellings: honoured, with the warning that says what is trusted.
    for flag in ["1", "true"] {
        let e = stderr(&[
            ("OBOP_OIDC_TEST_AUTHORITY", LO),
            ("OBOP_CONNECTORS_ALLOW_LOOPBACK", flag),
        ]);
        assert!(
            e.contains(&format!(
                "WARNING: OBOP_OIDC_TEST_AUTHORITY is set: Microsoft sign-in trusts {LO} as the authority"
            )) && !e.contains("is ignored"),
            "flag {flag:?}: {e}"
        );
        assert_eq!(about(&e), 1, "flag {flag:?}: {e}");
    }
    // With the flag, a value that is not a loopback address is ignored, and said.
    let e = stderr(&[
        ("OBOP_OIDC_TEST_AUTHORITY", "http://localhost:4455"),
        ("OBOP_CONNECTORS_ALLOW_LOOPBACK", "1"),
    ]);
    assert!(e.contains("it must be http://127.0.0.1:<port>"), "{e}");
    assert_eq!(about(&e), 1, "{e}");
}

#[test]
fn a_binding_pins_the_tenant_even_after_the_provider_was_removed() {
    let dir = Dir::new("pin");
    let url = dir.url();
    ok(obop(
        &url,
        &["admin", "create", "ada", "--groups", "base.user"],
        Some("a long enough password 1\n"),
    ));
    ok(obop(
        &url,
        &[
            "admin",
            "sso",
            "configure",
            "--tenant",
            TENANT,
            "--client-id",
            CLIENT,
            "--secret-stdin",
        ],
        Some(&format!("{SECRET}\n")),
    ));
    // Not bound to a malformed id; bound to a good one; shown.
    assert!(
        refused(obop(
            &url,
            &["admin", "sso", "bind", "ada", "not-a-guid"],
            None
        ))
        .contains("GUID")
    );
    ok(obop(&url, &["admin", "sso", "bind", "ada", OID], None));
    let status = ok(obop(&url, &["admin", "sso", "status"], None));
    assert!(status.contains(OID) && status.contains("bound"), "{status}");
    // Bound is not tried: Microsoft-only needs a sign-in on the binding first.
    let early = refused(obop(&url, &["admin", "sso", "only", "ada", "on"], None));
    assert!(early.contains("never signed in"), "{early}");
    // The tenant cannot change under a binding, with the provider there or removed.
    let change = |url: &str| {
        refused(obop(
            url,
            &[
                "admin",
                "sso",
                "configure",
                "--tenant",
                OTHER,
                "--client-id",
                CLIENT,
                "--secret-stdin",
            ],
            Some(&format!("{SECRET}\n")),
        ))
    };
    assert!(change(&url).contains("unbind"));
    ok(obop(&url, &["admin", "sso", "clear"], None));
    assert!(
        ok(obop(&url, &["admin", "sso", "status"], None)).contains("provider: none configured")
    );
    assert!(
        change(&url).contains("unbind"),
        "the pin holds without a provider"
    );
    // Unbound, the tenant can change.
    let gone = ok(obop(&url, &["admin", "sso", "unbind", "ada"], None));
    assert!(gone.contains("sessions_ended"), "{gone}");
    ok(obop(
        &url,
        &[
            "admin",
            "sso",
            "configure",
            "--tenant",
            OTHER,
            "--client-id",
            CLIENT,
            "--secret-stdin",
        ],
        Some(&format!("{SECRET}\n")),
    ));
    assert!(ok(obop(&url, &["admin", "sso", "status"], None)).contains(OTHER));
    // A verb nobody knows.
    assert!(refused(obop(&url, &["admin", "sso", "only", "ada", "maybe"], None)).contains("usage"));
}

/// The data-protection checklist of the connectors lists the test authority of the Microsoft
/// sign-in when the process has it, through the command an administrator runs (N20 f: the item
/// itself is unit-tested, this is the call that adds it to the list).
#[test]
fn the_checklist_warns_about_the_test_authority_of_the_process() {
    let dir = Dir::new("checklist");
    let url = dir.url();
    ok(obop(
        &url,
        &["admin", "create", "boss", "--all-groups"],
        Some("a long enough password 1\n"),
    ));
    let out = ok(obop(
        &url,
        &["agent-token", "boss", "--scopes", "connectors.admin"],
        None,
    ));
    let token = out
        .lines()
        .find(|l| l.starts_with("obop_"))
        .expect("a token")
        .trim()
        .to_string();
    let checklist = |env: &[(&str, &str)]| {
        ok(obop_with(
            &url,
            &["call", "egress_policy", "checklist", "--token", &token],
            None,
            env,
        ))
    };
    assert!(!checklist(&[]).contains("oidc_test_authority"));
    let set = checklist(&[("OBOP_OIDC_TEST_AUTHORITY", "http://127.0.0.1:4455")]);
    assert!(set.contains("oidc_test_authority"), "{set}");
    assert!(set.contains("ignores it"), "{set}");
}

/// D106 on the command line: the four settings of the open sign-in, the grant list (add, remove,
/// import with a dry run, export, apply, list), and the list and the settings after a backup and
/// a restore, where an import applies at once. Synthetic addresses only.
#[test]
fn the_open_sign_in_and_the_grant_list_on_the_command_line_and_after_a_restore() {
    let dir = Dir::new("open");
    let url = dir.url();
    ok(obop(
        &url,
        &["admin", "create", "root", "--groups", "platform.admin"],
        Some("a long enough password 1\n"),
    ));
    // No provider yet.
    assert!(
        refused(obop(
            &url,
            &["admin", "sso", "set", "allowed_domains", "example.test"],
            None
        ))
        .contains("configure the provider")
    );
    ok(obop(
        &url,
        &[
            "admin",
            "sso",
            "configure",
            "--tenant",
            TENANT,
            "--client-id",
            CLIENT,
            "--secret-stdin",
        ],
        Some(&format!("{SECRET}\n")),
    ));
    // Off by default, and shown.
    let s = ok(obop(&url, &["admin", "sso", "status"], None));
    assert!(
        s.contains("open sign-in: auto_create off, allowed_domains none, default_groups none, trust_idp_for_admins off"),
        "{s}"
    );
    // The switch needs two break-glass administrators; one without a second factor is none.
    let e = refused(obop(
        &url,
        &["admin", "sso", "set", "auto_create", "on"],
        None,
    ));
    assert!(e.contains("at least 2 administrators"), "{e}");
    assert!(
        refused(obop(
            &url,
            &["admin", "sso", "set", "auto_create", "maybe"],
            None
        ))
        .contains("on or off")
    );
    assert!(refused(obop(&url, &["admin", "sso", "set", "colour", "red"], None)).contains("usage"));
    ok(obop(
        &url,
        &[
            "admin",
            "sso",
            "set",
            "allowed_domains",
            "example.test,Example.ORG",
        ],
        None,
    ));
    ok(obop(
        &url,
        &["admin", "sso", "set", "default_groups", "base.user"],
        None,
    ));
    assert!(
        refused(obop(
            &url,
            &["admin", "sso", "set", "default_groups", "platform.admin"],
            None
        ))
        .contains("not a default group")
    );
    let s = ok(obop(
        &url,
        &["admin", "sso", "set", "trust_idp_for_admins", "on"],
        None,
    ));
    assert!(
        s.contains("auto_create off, allowed_domains example.test, example.org, default_groups base.user, trust_idp_for_admins on"),
        "{s}"
    );
    // The list.
    assert!(ok(obop(&url, &["admin", "sso", "grants"], None)).contains("the grant list is empty"));
    ok(obop(
        &url,
        &[
            "admin",
            "sso",
            "grants",
            "add",
            "Ada@Example.test",
            "base.user",
        ],
        None,
    ));
    assert!(
        refused(obop(
            &url,
            &[
                "admin",
                "sso",
                "grants",
                "add",
                "bob@example.test",
                "no.such"
            ],
            None
        ))
        .contains("not a registered permission group")
    );
    assert!(
        refused(obop(
            &url,
            &["admin", "sso", "grants", "add", "nobody", "base.user"],
            None
        ))
        .contains("address")
    );
    let l = ok(obop(&url, &["admin", "sso", "grants", "list"], None));
    assert!(
        l.contains("ada@example.test") && l.contains("base.user"),
        "{l}"
    );
    let one = ok(obop(
        &url,
        &["admin", "sso", "grants", "get", "ADA@example.test"],
        None,
    ));
    assert!(
        one.contains("email: ada@example.test") && one.contains("groups: base.user"),
        "{one}"
    );
    assert!(
        refused(obop(
            &url,
            &["admin", "sso", "grants", "get", "bob@example.test"],
            None
        ))
        .contains("not on the grant list")
    );
    let csv = ok(obop(&url, &["admin", "sso", "grants", "export"], None));
    assert!(
        csv.starts_with("email,groups\nada@example.test,base.user\n"),
        "{csv}"
    );
    // Import: a dry run changes nothing, a bad row changes nothing, the real run replaces.
    let file = dir.0.join("grants.csv");
    std::fs::write(
        &file,
        "email,groups\nbob@example.test,base.user\ncat@example.test,\n",
    )
    .unwrap();
    let f = file.to_str().unwrap();
    let d = ok(obop(
        &url,
        &["admin", "sso", "grants", "import", f, "--dry-run"],
        None,
    ));
    assert!(
        d.contains("dry run") && d.contains("removed ada@example.test"),
        "{d}"
    );
    assert!(ok(obop(&url, &["admin", "sso", "grants"], None)).contains("ada@example.test"));
    let bad = dir.0.join("bad.csv");
    std::fs::write(
        &bad,
        "email,groups\nbob@example.test,base.user\nbob@example.test,base.user\n",
    )
    .unwrap();
    let e = refused(obop(
        &url,
        &["admin", "sso", "grants", "import", bad.to_str().unwrap()],
        None,
    ));
    assert!(e.contains("nothing was changed"), "{e}");
    ok(obop(&url, &["admin", "sso", "grants", "import", f], None));
    let l = ok(obop(&url, &["admin", "sso", "grants"], None));
    assert!(
        l.contains("bob@example.test") && !l.contains("ada@example.test"),
        "{l}"
    );
    // Export to a private file, never over one.
    let out = dir.0.join("out.csv");
    let o = out.to_str().unwrap();
    ok(obop(
        &url,
        &["admin", "sso", "grants", "export", "--out", o],
        None,
    ));
    assert!(
        std::fs::read_to_string(&out)
            .unwrap()
            .contains("bob@example.test,base.user")
    );
    refused(obop(
        &url,
        &["admin", "sso", "grants", "export", "--out", o],
        None,
    ));
    ok(obop(&url, &["admin", "sso", "grants", "apply"], None));
    // A backup and a restore bring the list and the settings back as they were.
    let backups = dir.0.join("backups");
    ok(obop(
        &url,
        &["backup", "--out", backups.to_str().unwrap()],
        None,
    ));
    let file = std::fs::read_dir(&backups)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.to_string_lossy().ends_with(".obbk"))
        .expect("a backup file");
    let copy = format!("sqlite://{}", dir.0.join("copy.sqlite").display());
    ok(obop(
        &copy,
        &["restore", "--from", file.to_str().unwrap()],
        None,
    ));
    let l = ok(obop(&copy, &["admin", "sso", "grants"], None));
    assert!(
        l.contains("bob@example.test")
            && l.contains("cat@example.test")
            && l.contains("allowed_domains example.test, example.org")
            && l.contains("trust_idp_for_admins on"),
        "{l}"
    );
    // On the restored copy an import applies at once, and the original is not touched.
    let again = dir.0.join("again.csv");
    std::fs::write(&again, "email,groups\nada@example.test,base.user\n").unwrap();
    ok(obop(
        &copy,
        &["admin", "sso", "grants", "import", again.to_str().unwrap()],
        None,
    ));
    assert!(ok(obop(&copy, &["admin", "sso", "grants"], None)).contains("ada@example.test"));
    assert!(!ok(obop(&url, &["admin", "sso", "grants"], None)).contains("ada@example.test"));
    // Remove, and a second remove is refused.
    ok(obop(
        &url,
        &["admin", "sso", "grants", "remove", "bob@example.test"],
        None,
    ));
    refused(obop(
        &url,
        &["admin", "sso", "grants", "remove", "bob@example.test"],
        None,
    ));
    let s = ok(obop(&url, &["admin", "sso", "status"], None));
    assert!(s.contains("break-glass administrators"), "{s}");
}

#[test]
fn google_is_configured_connected_shown_and_removed_from_the_command_line() {
    const ID: &str = "e2e-client-0001.apps.googleusercontent.com";
    let dir = Dir::new("google");
    let url = dir.url();
    ok(obop(
        &url,
        &["admin", "create", "ada", "--groups", "base.user"],
        Some("a long enough password 1\n"),
    ));
    assert!(ok(obop(&url, &["admin", "sso", "google", "status"], None)).contains("not configured"));
    assert!(
        refused(obop(&url, &["admin", "sso", "google", "configure"], None)).contains("--client-id")
    );
    let out = ok(obop(
        &url,
        &[
            "admin",
            "sso",
            "google",
            "configure",
            "--client-id",
            ID,
            "--domains",
            "example.test",
            "--secret-stdin",
        ],
        Some(&format!("{SECRET}\n")),
    ));
    assert!(
        out.contains("enabled") && out.contains("example.test"),
        "{out}"
    );
    assert!(!out.contains(SECRET), "{out}");
    ok(obop(
        &url,
        &["admin", "sso", "google", "bind", "ada", "ada@example.test"],
        None,
    ));
    let status = ok(obop(&url, &["admin", "sso", "google", "status"], None));
    for want in [ID, "secret stored", "waiting", "ada@example.test"] {
        assert!(status.contains(want), "{want}: {status}");
    }
    assert!(!status.contains(SECRET), "{status}");
    ok(obop(
        &url,
        &["admin", "sso", "google", "unbind", "ada"],
        None,
    ));
    ok(obop(&url, &["admin", "sso", "google", "clear"], None));
    assert!(ok(obop(&url, &["admin", "sso", "google", "status"], None)).contains("not configured"));
    assert!(refused(obop(&url, &["admin", "sso", "google", "nonsense"], None)).contains("usage"));
}

/// `OBOP_SSO_BREAK_GLASS_MIN` reaches the command line as it reaches the server: with 0 the open
/// sign-in is switched on with no local administrator; unset, or set to what is no whole number,
/// two are asked for.
#[test]
fn the_break_glass_number_of_the_environment_reaches_the_command_line() {
    let dir = Dir::new("breakglass");
    let url = dir.url();
    ok(obop(
        &url,
        &[
            "admin",
            "sso",
            "configure",
            "--tenant",
            TENANT,
            "--client-id",
            CLIENT,
            "--secret-stdin",
        ],
        Some(&format!("{SECRET}\n")),
    ));
    let status = ["admin", "sso", "status"];
    let switch_on = ["admin", "sso", "set", "auto_create", "on"];
    let number = |v| [("OBOP_SSO_BREAK_GLASS_MIN", v)];
    // Unset: the words that the scripts of a deployment match.
    let s = ok(obop(&url, &status, None));
    assert!(
        s.contains(
            "break-glass administrators (password and a second factor): none  (fewer than two: no account can be made SSO-only yet)"
        ),
        "{s}"
    );
    let e = refused(obop(&url, &switch_on, None));
    assert!(e.contains("at least 2 administrators"), "{e}");
    // A value that is no whole number is named, and two are asked for.
    let e = refused(obop_with(&url, &switch_on, None, &number("-1")));
    assert!(
        e.contains("OBOP_SSO_BREAK_GLASS_MIN is not a whole number")
            && e.contains("at least 2 administrators"),
        "{e}"
    );
    let s = ok(obop_with(&url, &status, None, &number("3")));
    assert!(s.contains("(fewer than 3: no account"), "{s}");
    // 0: no local administrator is asked for.
    let s = ok(obop_with(&url, &switch_on, None, &number("0")));
    assert!(s.contains("auto_create on"), "{s}");
    let s = ok(obop_with(&url, &status, None, &number("0")));
    assert!(
        s.contains("break-glass administrators (password and a second factor): none")
            && !s.contains("fewer than"),
        "{s}"
    );
}

/// With `OBOP_SSO_BREAK_GLASS_MIN` 0 the list leaves `platform.admin` on the last enabled
/// administrator, and the command says so.
#[test]
fn a_kept_administrator_is_named_by_the_command_that_would_have_taken_the_role() {
    let dir = Dir::new("kept");
    let url = dir.url();
    ok(obop(
        &url,
        &[
            "admin",
            "sso",
            "configure",
            "--tenant",
            TENANT,
            "--client-id",
            CLIENT,
            "--secret-stdin",
        ],
        Some(&format!("{SECRET}\n")),
    ));
    // An account as the open sign-in leaves one that the list made an administrator.
    {
        let store = obop_storage::open(&url).unwrap();
        let record = |v: serde_json::Value| v.as_object().unwrap().clone();
        store
            .insert(
                "auth_user",
                "ms.0f0f0f0f",
                &record(serde_json::json!({
                    "groups": ["platform.admin"],
                    "sso_managed_groups": ["platform.admin"],
                    "sso_only": true,
                })),
            )
            .unwrap();
        store
            .insert(
                "auth_sso_link",
                "link-of-ada",
                &record(serde_json::json!({
                    "user": "ms.0f0f0f0f",
                    "tid": TENANT,
                    "oid": OID,
                    "open": true,
                    "email": "ada@example.test",
                })),
            )
            .unwrap();
    }
    let zero = [("OBOP_SSO_BREAK_GLASS_MIN", "0")];
    ok(obop_with(
        &url,
        &[
            "admin",
            "sso",
            "grants",
            "add",
            "ada@example.test",
            "platform.admin",
        ],
        None,
        &zero,
    ));
    let s = ok(obop_with(
        &url,
        &["admin", "sso", "grants", "remove", "ada@example.test"],
        None,
        &zero,
    ));
    assert!(
        s.contains("removed (none); kept platform.admin (last enabled administrator)"),
        "{s}"
    );
}
