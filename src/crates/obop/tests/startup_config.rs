//! Start-up checks of the settings of D67 and D68 with the real binary: bad values stop the server
//! before it listens, good values take effect over a real socket. No database server is needed.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn obop() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_obop"));
    c.env("OBOP_DEV_INSECURE_KEY", "1")
        .env("OBOP_REQUIRE_MFA_FOR_ADMINS", "0")
        .env_remove("OBOP_DATABASE_URL")
        .env_remove("OBOP_ALLOWED_ORIGINS")
        .env_remove("OBOP_PUBLIC_URL")
        .env_remove("OBOP_EXTRA_PUBLIC_URLS")
        .env_remove("OBOP_DEFAULT_LANGUAGE")
        .env_remove("OBOP_ZONE")
        .env_remove("OBOP_BLOB_UPLOADS_PER_10_MINUTES")
        .env_remove("OBOP_METRICS_TOKEN")
        .env_remove("OBOP_SECRET_KEY")
        .env_remove("OBOP_SECRET_KEY_PREVIOUS");
    c
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Run `obop serve` with these variables; it must exit by itself with a message on stderr.
fn refused(env: &[(&str, &str)]) -> String {
    let out = obop()
        .args(["serve", "--addr", "127.0.0.1:0", "--db", "memory:"])
        .envs(env.iter().copied())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .expect("run obop");
    assert!(!out.status.success(), "the server must refuse {env:?}");
    String::from_utf8_lossy(&out.stderr).to_string()
}

struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(env: &[(&str, &str)]) -> Server {
    let port = free_port();
    let child = obop()
        .args([
            "serve",
            "--addr",
            &format!("127.0.0.1:{port}"),
            "--db",
            "memory:",
        ])
        .envs(env.iter().copied())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn obop serve");
    let s = Server { child, port };
    let deadline = Instant::now() + Duration::from_secs(60);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "obop serve did not come up");
        std::thread::sleep(Duration::from_millis(100));
    }
    s
}

/// One raw HTTP/1.1 request; returns the status and the whole response text.
fn http(port: u16, method: &str, path: &str, headers: &[(&str, &str)]) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut req =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let status = out
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, out)
}

fn has_header(resp: &str, name: &str) -> bool {
    resp.lines().take_while(|l| !l.is_empty()).any(|l| {
        l.to_ascii_lowercase()
            .starts_with(&format!("{}:", name.to_ascii_lowercase()))
    })
}

fn header_value(resp: &str, name: &str) -> String {
    resp.lines()
        .take_while(|l| !l.is_empty())
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
        })
        .unwrap_or_default()
}

#[test]
fn a_wildcard_in_allowed_origins_stops_the_server_with_a_clear_message() {
    for bad in ["*", "https://ok.example,*", "https://*.example.com"] {
        let e = refused(&[("OBOP_ALLOWED_ORIGINS", bad)]);
        assert!(
            e.contains("OBOP_ALLOWED_ORIGINS") && e.contains("wildcards"),
            "{bad}: {e}"
        );
    }
}

#[test]
fn other_invalid_allowed_origins_are_refused_at_startup_too() {
    for bad in [
        "http://app.example.com",
        "https://app.example.com/path",
        "app.example.com",
        "null",
    ] {
        let e = refused(&[("OBOP_ALLOWED_ORIGINS", bad)]);
        assert!(
            e.contains("OBOP_ALLOWED_ORIGINS has an invalid entry"),
            "{bad}: {e}"
        );
    }
}

#[test]
fn a_bad_list_of_extra_public_addresses_stops_the_server_with_a_clear_message() {
    // D107: a typo must be seen at start, not as a sign-in that goes to the wrong address.
    for bad in [
        "admin.example.com",
        "https://admin.example.com/path",
        "https://*.example.com",
        "https://user@admin.example.com",
    ] {
        let e = refused(&[
            ("OBOP_PUBLIC_URL", "https://app.example.com"),
            ("OBOP_EXTRA_PUBLIC_URLS", bad),
        ]);
        assert!(
            e.contains("OBOP_EXTRA_PUBLIC_URLS has an invalid entry"),
            "{bad}: {e}"
        );
    }
    // The extra addresses are what a request of another host does not get: without a main address
    // there is nothing for that request to get.
    let e = refused(&[("OBOP_EXTRA_PUBLIC_URLS", "https://admin.example.com")]);
    assert!(
        e.contains("OBOP_EXTRA_PUBLIC_URLS needs OBOP_PUBLIC_URL"),
        "{e}"
    );
}

/// `obop serve --dev-auth` with these variables, up and listening.
fn start_dev(env: &[(&str, &str)]) -> Server {
    let port = free_port();
    let child = obop()
        .args([
            "serve",
            "--dev-auth",
            "--addr",
            &format!("127.0.0.1:{port}"),
            "--db",
            "memory:",
        ])
        .envs(env.iter().copied())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn obop serve");
    let s = Server { child, port };
    let deadline = Instant::now() + Duration::from_secs(60);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "obop serve did not come up");
        std::thread::sleep(Duration::from_millis(100));
    }
    s
}

/// The `time` block of `/api/meta` of a running server.
fn time_block(s: &Server) -> serde_json::Value {
    let (st, r) = http(
        s.port,
        "GET",
        "/api/meta",
        &[("Authorization", "Bearer dev-admin")],
    );
    assert_eq!(st, 200, "{r}");
    let body = r.split("\r\n\r\n").nth(1).unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(body).unwrap_or_else(|e| panic!("{e}: {body}"))
        ["time"]
        .clone()
}

#[test]
fn an_unknown_time_zone_stops_the_server_and_a_good_one_is_the_platform_zone() {
    // D72: a typo is found when the server starts, with the variable named.
    for bad in [
        "Mars/Base",
        "../../etc/passwd",
        "UTC+2",
        "localtime",
        "Europe/",
    ] {
        let e = refused(&[("OBOP_ZONE", bad)]);
        assert!(
            e.contains("OBOP_ZONE") && e.contains("not a time zone"),
            "{bad}: {e}"
        );
    }
    // Unset, blank and padded or lower case names work; the zone is the canonical name.
    let utc = start_dev(&[]);
    assert_eq!(time_block(&utc)["zone"], "UTC");
    let blank = start_dev(&[("OBOP_ZONE", "  ")]);
    assert_eq!(time_block(&blank)["zone"], "UTC");
    let berlin = start_dev(&[("OBOP_ZONE", " europe/berlin ")]);
    let t = time_block(&berlin);
    assert_eq!(t["zone"], "Europe/Berlin");
    assert!(t["tzdb_version"].as_str().unwrap().starts_with("20"), "{t}");
}

#[test]
fn every_command_that_opens_the_database_refuses_a_bad_time_zone() {
    // Not only `serve`: `obop commands` opens the database too, and says the same.
    let out = obop()
        .args(["commands", "--dev-auth", "--db", "memory:"])
        .env("OBOP_ZONE", "Mars/Base")
        .output()
        .expect("run obop");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("OBOP_ZONE"));
    // And with a good one it runs.
    let ok = obop()
        .args(["commands", "--dev-auth", "--db", "memory:"])
        .env("OBOP_ZONE", "Asia/Tokyo")
        .output()
        .expect("run obop");
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
}

/// One raw `POST` of a body to a running server; returns the status and the whole response text.
fn post_bytes(port: u16, path: &str, headers: &[(&str, &str)], body: &[u8]) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).unwrap();
    s.write_all(body).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let status = out
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, out)
}

/// The statuses of `n` uploads of different small pictures by the dev administrator.
fn upload_statuses(s: &Server, n: u8) -> Vec<u16> {
    (0..n)
        .map(|i| {
            let png = obop_media::fixtures::png(8, 8, i);
            post_bytes(
                s.port,
                "/api/blobs?field=product.image&filename=p.png",
                &[
                    ("Authorization", "Bearer dev-admin"),
                    ("Content-Type", "image/png"),
                ],
                &png,
            )
            .0
        })
        .collect()
}

#[test]
fn a_bad_upload_limit_stops_the_start_before_the_database_is_opened() {
    // The upload limit of ordinary accounts (`OBOP_BLOB_UPLOADS_PER_10_MINUTES`): a typo is seen at
    // start, with the variable named, and never read as the default.
    for bad in [
        "0", "1001", "10000", "10001", "abc", "-3", "1.5", "5 0", "5,000", "+5", "1e3",
    ] {
        let e = refused(&[("OBOP_BLOB_UPLOADS_PER_10_MINUTES", bad)]);
        assert!(
            e.contains("OBOP_BLOB_UPLOADS_PER_10_MINUTES must be a whole number from 1 to 1000"),
            "{bad}: {e}"
        );
        assert_eq!(
            e.trim().lines().filter(|l| l.starts_with("error:")).count(),
            1,
            "{bad}: {e}"
        );
    }
    // Another command that opens the app (`open_app_with`, here `obop commands`) says the same and
    // does not touch the database: with a bad value no database file is made, and without one the
    // same command makes it. (`migrate`, `backup`, `restore` and the other commands that open the
    // database without `open_app_with` never read the setting; D109, decision 2.)
    let path = obop_storage::testing::TempPath::new("obop-upload-limit");
    let bad = obop()
        .args(["commands", "--dev-auth", "--db", &path.url()])
        .env("OBOP_BLOB_UPLOADS_PER_10_MINUTES", "0")
        .output()
        .expect("run obop");
    assert!(!bad.status.success());
    assert!(
        String::from_utf8_lossy(&bad.stderr).contains("OBOP_BLOB_UPLOADS_PER_10_MINUTES"),
        "{}",
        String::from_utf8_lossy(&bad.stderr)
    );
    assert!(
        !path.path().exists(),
        "the refused start opened the database"
    );
    let good = obop()
        .args(["commands", "--dev-auth", "--db", &path.url()])
        .output()
        .expect("run obop");
    assert!(
        good.status.success(),
        "{}",
        String::from_utf8_lossy(&good.stderr)
    );
    assert!(path.path().exists(), "the control run made no database");
}

/// A value that is not text: one byte that is not UTF-8 on Unix, a lone surrogate on Windows.
#[cfg(unix)]
fn not_text() -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(vec![0xff, 0xfe])
}

#[cfg(windows)]
fn not_text() -> std::ffi::OsString {
    use std::os::windows::ffi::OsStringExt;
    std::ffi::OsString::from_wide(&[0xD800])
}

#[test]
fn an_upload_limit_that_is_not_text_stops_the_start_and_is_not_read_as_the_default() {
    let value = not_text();
    assert!(value.to_str().is_none(), "the value must not be UTF-8");
    for args in [
        &["serve", "--addr", "127.0.0.1:0", "--db", "memory:"][..],
        &["commands", "--dev-auth", "--db", "memory:"][..],
    ] {
        // A start that does not refuse would serve for ever: wait for the refusal at most a minute,
        // then stop the process and fail.
        let mut child = obop()
            .args(args)
            .env("OBOP_BLOB_UPLOADS_PER_10_MINUTES", &value)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run obop");
        let deadline = Instant::now() + Duration::from_secs(60);
        let status = loop {
            if let Some(status) = child.try_wait().expect("wait for obop") {
                break Some(status);
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                break None;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut e = String::new();
        let _ = child.stderr.take().unwrap().read_to_string(&mut e);
        let _ = child.wait();
        let status = status.unwrap_or_else(|| panic!("{args:?} did not refuse the start: {e}"));
        assert_eq!(status.code(), Some(1), "{args:?}: {e}");
        assert_eq!(
            e.trim(),
            "error: OBOP_BLOB_UPLOADS_PER_10_MINUTES must be a whole number from 1 to 1000",
            "{args:?}"
        );
    }
}

#[test]
fn the_upload_limit_setting_is_the_limit_of_a_running_server() {
    // At 3 the third upload of the window is accepted and the fourth is refused with 429.
    let three = start_dev(&[("OBOP_BLOB_UPLOADS_PER_10_MINUTES", " 3 ")]);
    assert_eq!(upload_statuses(&three, 5), [201, 201, 201, 429, 429]);
    // Above the default it is a raised limit, not a clamp to 40: at 45 the 41st to 45th upload are
    // accepted and the 46th is refused.
    let raised = start_dev(&[("OBOP_BLOB_UPLOADS_PER_10_MINUTES", "45")]);
    let statuses = upload_statuses(&raised, 47);
    assert!(statuses[..45].iter().all(|c| *c == 201), "{statuses:?}");
    assert_eq!(&statuses[45..], [429, 429], "{statuses:?}");
    // The ceiling itself is a good value at start.
    let ceiling = start_dev(&[("OBOP_BLOB_UPLOADS_PER_10_MINUTES", "1000")]);
    assert_eq!(upload_statuses(&ceiling, 1), [201]);
    // Empty is the same as unset: 40 uploads are accepted and the 41st is refused.
    for env in [&[][..], &[("OBOP_BLOB_UPLOADS_PER_10_MINUTES", "  ")][..]] {
        let default = start_dev(env);
        let statuses = upload_statuses(&default, 42);
        assert_eq!(
            statuses.iter().filter(|c| **c == 201).count(),
            40,
            "{env:?}"
        );
        assert_eq!(&statuses[40..], [429, 429], "{env:?}");
    }
}

#[test]
fn a_short_metrics_token_stops_the_server() {
    let e = refused(&[("OBOP_METRICS_TOKEN", "short")]);
    assert!(e.contains("OBOP_METRICS_TOKEN must be at least"), "{e}");
}

#[test]
fn a_running_server_answers_cors_health_and_metrics_as_configured() {
    let s = start(&[
        (
            "OBOP_ALLOWED_ORIGINS",
            "https://app.example.com, http://localhost:5173",
        ),
        ("OBOP_METRICS_TOKEN", "scrape-token-0123456789"),
    ]);
    // Preflight over the wire.
    let (st, r) = http(
        s.port,
        "OPTIONS",
        "/api/commands",
        &[
            ("Origin", "https://app.example.com"),
            ("Access-Control-Request-Method", "GET"),
            ("Access-Control-Request-Headers", "authorization"),
        ],
    );
    assert_eq!(st, 204, "{r}");
    assert_eq!(
        header_value(&r, "access-control-allow-origin"),
        "https://app.example.com"
    );
    assert!(!has_header(&r, "access-control-allow-credentials"));
    let (st, r) = http(
        s.port,
        "OPTIONS",
        "/api/commands",
        &[
            ("Origin", "https://evil.example"),
            ("Access-Control-Request-Method", "GET"),
        ],
    );
    assert_eq!(st, 403);
    assert!(!has_header(&r, "access-control-allow-origin"));
    // Actual request from an allowed origin.
    let (_, r) = http(
        s.port,
        "GET",
        "/healthz",
        &[("Origin", "https://app.example.com")],
    );
    assert!(
        !has_header(&r, "access-control-allow-origin"),
        "only /api has CORS"
    );
    let (st, r) = http(
        s.port,
        "GET",
        "/api/commands",
        &[("Origin", "https://app.example.com")],
    );
    assert_eq!(st, 401, "{r}");
    assert_eq!(
        header_value(&r, "access-control-allow-origin"),
        "https://app.example.com"
    );
    // Health is open; metrics wants the token even from loopback.
    assert_eq!(http(s.port, "GET", "/healthz", &[]).0, 200);
    assert_eq!(http(s.port, "GET", "/readyz", &[]).0, 200);
    assert_eq!(http(s.port, "GET", "/metrics", &[]).0, 401);
    let (st, r) = http(
        s.port,
        "GET",
        "/metrics",
        &[("Authorization", "Bearer scrape-token-0123456789")],
    );
    assert_eq!(st, 200, "{r}");
    assert!(r.contains("obop_build_info"));
}

#[test]
fn a_loopback_server_without_a_token_serves_metrics_to_a_direct_caller_only() {
    let s = start(&[]);
    assert_eq!(http(s.port, "GET", "/metrics", &[]).0, 200);
    assert_eq!(
        http(
            s.port,
            "GET",
            "/metrics",
            &[("X-Forwarded-For", "203.0.113.7")]
        )
        .0,
        404
    );
    // No allowed origins: no CORS headers at all, as before.
    let (_, r) = http(
        s.port,
        "GET",
        "/api/commands",
        &[("Origin", "https://app.example.com")],
    );
    assert!(!has_header(&r, "access-control-allow-origin"));
    assert!(!has_header(&r, "vary") || !header_value(&r, "vary").to_lowercase().contains("origin"));
}

/// U74: the control plane (`platform serve`) applies the same rule to `/metrics` as an instance,
/// over a real socket: 401 without the token, 200 with it, and open to a direct loopback caller
/// when no token is set. The community and status routes are merged in as `main.rs` does.
#[test]
fn the_control_plane_serves_metrics_with_and_without_a_token() {
    let start_platform = |env: &[(&str, &str)]| {
        let port = free_port();
        let child = obop()
            .args([
                "platform",
                "serve",
                "--provisioner",
                "fake",
                "--addr",
                &format!("127.0.0.1:{port}"),
                "--db",
                "memory:",
            ])
            .env("OBOP_STATUS_INTERVAL_SECS", "3600")
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn obop platform serve");
        let s = Server { child, port };
        let deadline = Instant::now() + Duration::from_secs(60);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(
                Instant::now() < deadline,
                "obop platform serve did not come up"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        s
    };
    let s = start_platform(&[("OBOP_METRICS_TOKEN", "scrape-token-0123456789")]);
    assert_eq!(http(s.port, "GET", "/metrics", &[]).0, 401);
    assert_eq!(
        http(
            s.port,
            "GET",
            "/metrics",
            &[("Authorization", "Bearer not-the-token-0123456789")]
        )
        .0,
        401
    );
    let (st, r) = http(
        s.port,
        "GET",
        "/metrics",
        &[("Authorization", "Bearer scrape-token-0123456789")],
    );
    assert_eq!(st, 200, "{r}");
    assert!(r.contains("obop_build_info"), "{r}");
    // What the control plane counts and what it reads from its records come through its real
    // `PlatformApi`, which compiles without the two methods as well.
    for line in [
        "obop_platform_webhooks_total{result=\"applied\"} 0",
        "obop_platform_instances{status=\"running\"} 0",
    ] {
        assert!(r.contains(line), "{line} is missing in:\n{r}");
    }
    // The merged routes still answer next to it.
    assert_eq!(http(s.port, "GET", "/status", &[]).0, 200);
    drop(s);
    let s = start_platform(&[]);
    let (st, r) = http(s.port, "GET", "/metrics", &[]);
    assert_eq!(st, 200, "{r}");
    assert!(r.contains("obop_build_info"), "{r}");
}

/// A typo in the backup timer's settings stops the start before the database is opened: an old
/// database that would be migrated (and, without OBOP_BACKUP_DIR, without a backup) is left as it
/// was, and the message names the setting.
#[test]
fn bad_backup_schedule_settings_stop_the_start_before_anything_is_migrated() {
    // A directory of this run's own, removed when the test ends, by a failed assertion too.
    let guard = obop_storage::testing::TempPath::dir("obop-startup-sched");
    let dir = guard.path().to_path_buf();
    let db = dir.join("old.db");
    let url = format!("sqlite://{}", db.display());
    {
        let b = obop_storage::open(&url).unwrap();
        b.insert("party", "p1", &serde_json::Map::new()).unwrap();
    }
    let ran = |env: &[(&str, &str)]| {
        let out = obop()
            .args(["serve", "--addr", "127.0.0.1:0", "--db", &url])
            .env_remove("OBOP_BACKUP_SCHEDULE")
            .env_remove("OBOP_BACKUP_DIR")
            .env_remove("OBOP_BACKUP_KEEP_DAILY")
            .env_remove("OBOP_BACKUP_MAX_AGE_DAYS")
            .env("OBOP_AUTO_MIGRATE", "1")
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .expect("run obop");
        assert!(!out.status.success(), "must refuse {env:?}");
        String::from_utf8_lossy(&out.stderr).to_string()
    };
    let bk = dir.join("bk").display().to_string();
    for (env, names) in [
        (vec![("OBOP_BACKUP_SCHEDULE", "24h")], "OBOP_BACKUP_DIR"),
        (
            vec![
                ("OBOP_BACKUP_SCHEDULE", "soon"),
                ("OBOP_BACKUP_DIR", bk.as_str()),
            ],
            "OBOP_BACKUP_SCHEDULE",
        ),
        (
            vec![
                ("OBOP_BACKUP_SCHEDULE", "24h"),
                ("OBOP_BACKUP_DIR", bk.as_str()),
                ("OBOP_BACKUP_KEEP_DAILY", "many"),
            ],
            "OBOP_BACKUP_KEEP_DAILY",
        ),
        (
            vec![
                ("OBOP_BACKUP_SCHEDULE", "24h"),
                ("OBOP_BACKUP_DIR", bk.as_str()),
                ("OBOP_BACKUP_MAX_AGE_DAYS", "a year"),
            ],
            "OBOP_BACKUP_MAX_AGE_DAYS",
        ),
    ] {
        let err = ran(&env);
        assert!(err.contains(names), "{names}: {err}");
        assert!(
            !err.contains("migrated to") && !err.contains("database:"),
            "nothing was migrated or opened: {err}"
        );
        let b = obop_storage::open(&url).unwrap();
        assert!(
            b.get("obop_meta", "schema").unwrap().is_none(),
            "the database is as it was"
        );
    }
}

/// A back office build in a directory of its own, removed again when the guard is dropped.
struct Build(std::path::PathBuf);

impl Build {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("obop-startup-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("index.html"), SHELL).unwrap();
        std::fs::write(dir.join("assets/app.js"), "console.log('<head>')").unwrap();
        Build(dir)
    }
}

impl Drop for Build {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const SHELL: &str = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>obop</title></head><body><div id=\"root\"></div></body></html>";
const TAG: &str = "<meta name=\"obop-default-language\" content=\"sv\">";

/// `obop serve --static DIR` with these variables, up and listening.
fn start_static(build: &Build, env: &[(&str, &str)]) -> Server {
    let port = free_port();
    let child = obop()
        .args([
            "serve",
            "--static",
            build.0.to_str().unwrap(),
            "--addr",
            &format!("127.0.0.1:{port}"),
            "--db",
            "memory:",
        ])
        .envs(env.iter().copied())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn obop serve");
    let s = Server { child, port };
    let deadline = Instant::now() + Duration::from_secs(60);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "obop serve did not come up");
        std::thread::sleep(Duration::from_millis(100));
    }
    s
}

fn body_of(resp: &str) -> &str {
    resp.split("\r\n\r\n").nth(1).unwrap_or_default()
}

#[test]
fn an_unknown_default_language_stops_the_server_and_names_the_variable() {
    // The seven languages the interface ships; anything else is a typo found at start.
    for bad in ["xx", "ja", "swedish", "sv_SE", "pt-BR", "sv,fi", "-sv"] {
        let e = refused(&[("OBOP_DEFAULT_LANGUAGE", bad)]);
        assert!(
            e.contains("OBOP_DEFAULT_LANGUAGE") && e.contains("en, de, fr, pl, fi, sv, es"),
            "{bad}: {e}"
        );
    }
}

#[test]
fn the_served_back_office_carries_the_default_language_for_the_screens_before_sign_in() {
    let build = Build::new("language");
    // A tag with a region names its language; case and padding do not matter.
    for value in ["sv", " SV-se "] {
        let s = start_static(&build, &[("OBOP_DEFAULT_LANGUAGE", value)]);
        for path in ["/", "/index.html", "/crm/lead/42"] {
            let (st, r) = http(s.port, "GET", path, &[]);
            assert_eq!(st, 200, "{value:?} {path}: {r}");
            assert_eq!(body_of(&r).matches(TAG).count(), 1, "{value:?} {path}: {r}");
            assert_eq!(body_of(&r).matches("obop-default-language").count(), 1);
            assert_eq!(header_value(&r, "cache-control"), "no-cache", "{path}");
            assert_eq!(
                header_value(&r, "content-length"),
                body_of(&r).len().to_string(),
                "{path}"
            );
        }
        // A file that is not the shell is served as it is.
        let (st, r) = http(s.port, "GET", "/assets/app.js", &[]);
        assert_eq!((st, body_of(&r)), (200, "console.log('<head>')"));
        // The API is not the shell and carries no tag.
        let (st, r) = http(s.port, "GET", "/api/nothing-here", &[]);
        assert_eq!(st, 404, "{r}");
        assert!(!r.contains("obop-default-language"));
    }
}

#[test]
fn without_a_default_language_the_served_shell_is_the_build_as_it_is() {
    let build = Build::new("plain");
    // Not set, and set to nothing: the same, and no error.
    for env in [
        vec![],
        vec![("OBOP_DEFAULT_LANGUAGE", "")],
        vec![("OBOP_DEFAULT_LANGUAGE", "   ")],
    ] {
        let s = start_static(&build, &env);
        for path in ["/", "/index.html", "/crm/lead/42"] {
            let (st, r) = http(s.port, "GET", path, &[]);
            assert_eq!(st, 200, "{env:?} {path}: {r}");
            assert_eq!(body_of(&r), SHELL, "{env:?} {path}");
            assert_eq!(header_value(&r, "cache-control"), "no-cache");
        }
    }
}
