//! `obop drill` and `obop storage check|attest|show` (OBR-DAT-048, 049, 056, D73): the restore
//! drill, the checks of the host's configuration and evidence, and the attestation that storage is
//! encrypted at rest.

use crate::backup_cli::{backup_keys_for, exit_for};
use crate::ops::{
    Exit, db_url, fail, has, open_existing, operator_name, record_event, ring_for, server_info,
    take, usage,
};
use obop_blob_select::Reached;
use obop_ops::catalog::{Attestation, Catalog, DrillCheck, DrillRecord};
use obop_ops::doctor::{self, Level};
use obop_ops::drill::{self, Scratch};
use obop_ops::schedule::{Clock, SystemClock};
use std::path::PathBuf;
use std::process::ExitCode;

/// `obop drill BACKUP [--scratch URL | --scratch-file FILE] [--keep] [--migrate]
/// [--record-in URL | --record-in-file FILE] [--plane NAME] [--allow-plain] [--record-later FILE]`,
/// and `obop drill --record-from FILE --server ok|skipped|failed [--record-in URL |
/// --record-in-file FILE]`.
///
/// An address with a password on the command line is in the machine's process list, so neither
/// address has to be there: without `--scratch` the scratch database is the one
/// `OBOP_SCRATCH_DATABASE_URL` names (else a temporary SQLite file), and without `--record-in` the
/// result goes into the one `OBOP_RECORD_IN_DATABASE_URL` names (not with `--record-later`, which
/// keeps it in a file on purpose). `--scratch-file` and `--record-in-file` read the address from a
/// file instead. The flag wins over the file and the variable; no message prints an address with
/// its password.
///
/// Restores BACKUP into a scratch database, checks the copy and exits non-zero unless every check
/// passed (status 3 when a sealed backup's key is not configured, 4 for a plain backup offered to
/// an instance that seals its own). `--record-in` writes the result (with the measured recovery
/// point and time) into that database, where `obop storage check` and the metrics read it, and
/// is also the database the drill refuses to restore into.
///
/// `--record-later FILE` keeps the result in a file instead of recording it, for a script that
/// has one more check to make (a server on the copy): `--record-from FILE --server ...` then
/// adds that check to the result and records it, so a drill whose last check failed is never in
/// the evidence as a pass.
pub fn drill_cmd(args: &mut Vec<String>, build: &crate::Build) -> Exit {
    if let Some(file) = take(args, "--record-from") {
        return record_from(&file, args);
    }
    let scratch = address(args, "--scratch", "--scratch-file", SCRATCH_VAR)?;
    let keep = has(args, "--keep");
    let migrate = has(args, "--migrate");
    let record_in = given_address(args, "--record-in", "--record-in-file")?;
    let record_later = take(args, "--record-later");
    let plane = take(args, "--plane").unwrap_or_else(|| "main".into());
    let db = take(args, "--db");
    let keys = backup_keys_for(args).map_err(|e| fail(&e))?;
    if args.len() != 1 || (record_later.is_some() && record_in.is_some()) {
        return Err(usage());
    }
    // The variable is the operator's standing choice; `--record-later` is this run's.
    let record_in = match record_later {
        Some(_) => None,
        None => record_in.or_else(|| env_address(RECORD_IN_VAR)),
    };
    // An address from a variable or a file is the operator's own, as one on the command line is
    // (docs/DEPLOY.md "Which address a command uses"): a direct connection.
    let named: Vec<&str> = [scratch.as_deref(), record_in.as_deref()]
        .into_iter()
        .flatten()
        .filter(|a| *a != "temp")
        .collect();
    crate::ops::apply_address_rule(&named);
    let backup = PathBuf::from(&args[0]);
    let production = record_in.clone().or(db);
    let ring = ring_for(production.as_deref());
    // The scratch may now come from the environment, beside the instance's own address: the drill
    // refuses that one too when nothing else names the database it protects.
    let avoid = production
        .clone()
        .or_else(|| env_address("OBOP_DATABASE_URL"));
    // Whatever else names the database to protect, a scratch that is the instance's own database
    // (the one OBOP_DATABASE_URL names) is refused: a variable for the record-in database must not
    // displace this check.
    if let (Some(s), Some(own)) = (scratch.as_deref(), env_address("OBOP_DATABASE_URL"))
        && s != "temp"
        && obop_ops::drill::same_database(&own, s)
    {
        return Err(fail(
            "error: the scratch database is the production database: a drill restores into a copy, never into the database it protects",
        ));
    }
    let secrets: Vec<String> = [scratch.clone(), record_in.clone(), avoid.clone()]
        .into_iter()
        .flatten()
        .collect();
    let scrubbed = |t: &str| scrub_all(t, &secrets);
    let now = SystemClock.now();
    let scratch = match scratch.as_deref() {
        None | Some("temp") => Scratch::TempSqlite,
        Some(u) => Scratch::Url {
            url: u.to_string(),
            keep,
        },
    };
    // The module pool is not opened: its address is the instance's own database, and the drill
    // restores into the scratch database, whose module schemas and roles `obop modules sql
    // provision` made. A scratch database that is not PostgreSQL cannot hold module tables.
    let modules = build
        .module_backup("postgres", None)
        .map_err(|e| fail(&format!("error: {e}")))?;
    let report = drill::run(&drill::Options {
        backup,
        keys,
        ring,
        scratch,
        avoid,
        plane,
        now,
        migrate,
        modules,
    })
    .map_err(|e| fail(&scrubbed(&format!("error: {e}"))))?;
    print!("{}", scrubbed(&report.render()));
    if let Some(file) = record_later {
        let j = serde_json::json!({"id": report.record.id, "fields": report.record.to_fields()});
        std::fs::write(&file, format!("{j:#}\n"))
            .map_err(|e| fail(&format!("cannot write {file}: {e}")))?;
        println!(
            "the result is kept in {file}, not recorded yet: `obop drill --record-from {file} --server ok|skipped|failed` with --record-in URL, --record-in-file FILE or {RECORD_IN_VAR} records it"
        );
    }
    if let Some(url) = record_in {
        record(&url, &report.record)?;
    }
    if report.passed() {
        Ok(())
    } else {
        Err(exit_for(report.error_code()))
    }
}

fn record(url: &str, rec: &DrillRecord) -> Exit {
    let b = open_record_in(url)?;
    Catalog::new(&*b)
        .record_drill(rec)
        .map_err(|e| fail(&scrub(&format!("could not record the drill: {e}"), url)))?;
    record_event(
        &b,
        "drill_recorded",
        &format!(
            "restore drill of {} recorded as {}: {}",
            rec.backup_id,
            rec.id,
            if rec.passed { "passed" } else { "FAILED" }
        ),
    );
    println!("recorded as {} in {}", rec.id, scrub(url, url));
    Ok(())
}

/// As `open_existing`, for an address that may have come from the environment or a file: a
/// failure names the database without its password (the storage layer quotes an address it does
/// not support whole).
fn open_record_in(url: &str) -> Result<std::sync::Arc<dyn obop_storage::Backend>, ExitCode> {
    // The storage layer quotes an address it does not support, whole. A value that is not one of
    // the forms it opens (a `host=... password=...` text, a typo) is refused here, by the names
    // of the flag, the file flag and the variable only, never by the value.
    let lower = url.to_ascii_lowercase();
    if !(lower == "memory:"
        || lower.starts_with("sqlite:")
        || lower.starts_with("postgres://")
        || lower.starts_with("postgresql://"))
    {
        return Err(fail(&format!(
            "error: the record-in database must be a postgres:// or sqlite: address (from --record-in, --record-in-file or {RECORD_IN_VAR})"
        )));
    }
    if let Some(path) = url
        .strip_prefix("sqlite://")
        .or_else(|| url.strip_prefix("sqlite:"))
        && !path.is_empty()
        && path != ":memory:"
        && !std::path::Path::new(path).exists()
    {
        return Err(fail(&scrub(&format!("no database at {path}"), url)));
    }
    obop_storage::open(url)
        .map_err(|e| fail(&scrub(&format!("cannot open the database: {e}"), url)))
}

/// The variable that names the scratch database of `obop migrate rehearse` and `obop drill` when
/// `--scratch` is not given.
pub(crate) const SCRATCH_VAR: &str = "OBOP_SCRATCH_DATABASE_URL";
/// The variable that names the database `obop drill` records its result in when `--record-in` is
/// not given.
pub(crate) const RECORD_IN_VAR: &str = "OBOP_RECORD_IN_DATABASE_URL";

/// A database address given with `flag`, or read from the file `file_flag` names (trimmed; the
/// file's text is never printed). Both at once is refused: one of them would be ignored.
pub(crate) fn given_address(
    args: &mut Vec<String>,
    flag: &str,
    file_flag: &str,
) -> Result<Option<String>, ExitCode> {
    match (take(args, flag), take(args, file_flag)) {
        (Some(_), Some(_)) => Err(fail(&format!(
            "error: give {flag} or {file_flag}, not both"
        ))),
        (Some(v), None) => Ok(Some(v)),
        (None, Some(path)) => {
            let text = std::fs::read_to_string(&path).map_err(|e| {
                fail(&format!(
                    "error: cannot read {path}, the file {file_flag} names: {}",
                    e.kind()
                ))
            })?;
            let v = text.trim();
            if v.is_empty() {
                return Err(fail(&format!(
                    "error: {path}, the file {file_flag} names, holds no address"
                )));
            }
            Ok(Some(v.to_string()))
        }
        (None, None) => Ok(None),
    }
}

/// The address an environment variable names; an empty one counts as not set.
pub(crate) fn env_address(var: &str) -> Option<String> {
    std::env::var(var)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// The address of `flag`, else of the file `file_flag` names, else of the variable `var`.
pub(crate) fn address(
    args: &mut Vec<String>,
    flag: &str,
    file_flag: &str,
    var: &str,
) -> Result<Option<String>, ExitCode> {
    Ok(given_address(args, flag, file_flag)?.or_else(|| env_address(var)))
}

/// `text` with the address `url` and its secret parts taken out: the address is shown without
/// its password, and the password (of the login, or a `password=` parameter) nowhere.
pub(crate) fn scrub(text: &str, url: &str) -> String {
    if url.is_empty() {
        return text.to_string();
    }
    let mut t = text.replace(url, &crate::ops::redact(url));
    for secret in secret_parts(url) {
        // A very short "secret" would blank out ordinary words; it is no secret either.
        if secret.len() >= 4 {
            t = t.replace(&secret, "***");
        }
    }
    t
}

/// [`scrub`] for each of `urls`.
pub(crate) fn scrub_all(text: &str, urls: &[String]) -> String {
    urls.iter().fold(text.to_string(), |t, u| scrub(&t, u))
}

/// The password of the login of `url` (`scheme://user:password@host`) and of its `password=`
/// parameters.
fn secret_parts(url: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some((_, rest)) = url.split_once("://") else {
        // The keyword form (`host=h user=u password=pw`): the value of each `password` key.
        for kv in url.split_whitespace() {
            if let Some((k, v)) = kv.split_once('=')
                && k.eq_ignore_ascii_case("password")
            {
                out.push(v.trim_matches('\'').to_string());
            }
        }
        return out;
    };
    if let Some((userinfo, _)) = rest.rsplit_once('@')
        && let Some((_, password)) = userinfo.split_once(':')
    {
        out.push(password.to_string());
    }
    if let Some((_, query)) = rest.split_once('?') {
        for kv in query.split('&') {
            if let Some((k, v)) = kv.split_once('=')
                && k.eq_ignore_ascii_case("password")
            {
                out.push(v.to_string());
            }
        }
    }
    out
}

/// `obop drill --record-from FILE --server ok|skipped|failed [--record-in URL | --record-in-file
/// FILE]` (else `OBOP_RECORD_IN_DATABASE_URL`).
fn record_from(file: &str, args: &mut Vec<String>) -> Exit {
    let server = take(args, "--server").ok_or_else(usage)?;
    let url = address(args, "--record-in", "--record-in-file", RECORD_IN_VAR)?.ok_or_else(usage)?;
    crate::ops::apply_address_rule(&[&url]);
    let detail = take(args, "--detail").unwrap_or_default();
    if !args.is_empty() || !matches!(server.as_str(), "ok" | "skipped" | "failed") {
        return Err(usage());
    }
    let text =
        std::fs::read_to_string(file).map_err(|e| fail(&format!("cannot read {file}: {e}")))?;
    let j: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| fail(&format!("{file} is not a drill result: {e}")))?;
    let id = j["id"].as_str().unwrap_or_default();
    let fields = j["fields"].as_object().cloned().unwrap_or_default();
    let mut rec = DrillRecord::from_fields(id, &fields)
        .ok_or_else(|| fail(&format!("{file} is not a drill result")))?;
    rec.checks.push(DrillCheck {
        name: "server".into(),
        ok: server != "failed",
        detail: match (server.as_str(), detail.is_empty()) {
            ("ok", _) => "a server started on the copy and answered".to_string(),
            ("skipped", _) => "not checked: the server check was skipped".to_string(),
            (_, true) => "a server on the copy did not start or did not answer".to_string(),
            (_, false) => detail,
        },
    });
    rec.passed = rec.checks.iter().all(|c| c.ok);
    record(&url, &rec)?;
    if rec.passed {
        Ok(())
    } else {
        Err(ExitCode::FAILURE)
    }
}

fn query_param<'a>(url: &'a str, name: &str) -> Option<&'a str> {
    let q = url.split_once('?')?.1;
    q.split('&')
        .find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))
}

/// Whether the host of a database URL is this machine or a name that does not leave a private
/// network.
fn host_is_local(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.rsplit_once('@').map_or(rest, |(_, r)| r);
    let host = rest.split(['/', '?']).next().unwrap_or("");
    let host = if let Some(h) = host.strip_prefix('[') {
        h.split(']').next().unwrap_or("")
    } else {
        host.rsplit_once(':').map_or(host, |(h, _)| h)
    };
    // A file or memory database has no network path.
    url.starts_with("sqlite:")
        || url.starts_with("memory:")
        || host.is_empty()
        || matches!(host, "localhost" | "127.0.0.1" | "::1")
        || host.ends_with(".localhost")
        || host.ends_with(".internal")
        || host.ends_with(".local")
        || host.ends_with(".svc")
        || !host.contains('.')
}

pub fn storage_cmd(args: &mut Vec<String>, build: &crate::Build) -> Exit {
    let verb = args.first().cloned();
    if verb.is_none() {
        return Err(usage());
    }
    args.remove(0);
    let db_flag = take(args, "--db");
    let db_given = db_flag.is_some() || std::env::var("OBOP_DATABASE_URL").is_ok();
    let url = db_url(db_flag.as_deref());
    match verb.as_deref() {
        Some("layout") => crate::layout_cli::layout_cmd(args, &url, db_given, build),
        Some("check") => {
            let strict = has(args, "--strict");
            let plane = take(args, "--plane").unwrap_or_else(|| "main".into());
            if !args.is_empty() {
                return Err(usage());
            }
            let backend = open_existing(&url)?;
            let server = server_info(&url, backend.kind());
            let strays = obop_ops::schedule::sink_strays(&crate::backup_cli::configured_sinks());
            let report = doctor::check(&doctor::Inputs {
                backend: &*backend,
                production: backend.kind() == "postgres",
                server: server.as_deref(),
                sslmode: query_param(&url, "sslmode"),
                host_is_local: host_is_local(&url),
                plane: &plane,
                now: SystemClock.now(),
                sink_strays: &strays,
            })
            .map_err(|e| fail(&format!("error: {e}")))?;
            print!("{}", report.render());
            let mut worst = report.worst();
            // Uploaded files in a bucket or on Google Drive, when `OBOP_BLOB_STORE` names one.
            let files = match obop_blob_select::probe_configured() {
                Ok(None) => None,
                Ok(Some(Reached::Drive(name))) => Some((
                    Level::Pass,
                    format!("Google Drive folder \"{name}\" is reachable"),
                )),
                Ok(Some(Reached::S3(p))) if p.versioned == Some(true) => Some((
                    Level::Warn,
                    format!(
                        "bucket \"{}\" works, but it keeps old versions: a deleted file stays in it (docs/DEPLOY.md, File storage)",
                        p.place
                    ),
                )),
                Ok(Some(Reached::S3(p))) => Some((
                    Level::Pass,
                    format!(
                        "bucket \"{}\": a sealed test file was stored, read back and deleted",
                        p.place
                    ),
                )),
                Err(e) => Some((Level::Fail, e)),
            };
            if let Some((level, text)) = files {
                println!("{:>5}  {:<22} {text}", level.as_str(), "uploaded files");
                worst = worst.max(level);
            }
            // The Drive browser, when `OBOP_GDRIVE_BROWSE_REFRESH_TOKEN` is set.
            match obop_blob_gdrive::DriveBrowser::from_env().and_then(|b| match b {
                Some(b) => b.probe().map(Some),
                None => Ok(None),
            }) {
                Ok(None) => {}
                Ok(Some(who)) => println!(
                    "{:>5}  {:<22} Google Drive browser signs in as {who}",
                    Level::Pass.as_str(),
                    "drive browser"
                ),
                Err(e) => {
                    println!("{:>5}  {:<22} {e}", Level::Fail.as_str(), "drive browser");
                    worst = Level::Fail;
                }
            }
            println!(
                "{}",
                match worst {
                    Level::Pass => "every check passed",
                    Level::Warn => "passed, with warnings",
                    Level::Fail =>
                        "FAILED: a promise of docs/DEPLOY.md cannot be kept as configured",
                }
            );
            if worst == Level::Fail || (strict && worst == Level::Warn) {
                Err(ExitCode::FAILURE)
            } else {
                Ok(())
            }
        }
        Some("drive-authorize") => {
            let scope = take(args, "--scope").unwrap_or_else(|| "drive.file".into());
            if !args.is_empty() {
                return Err(usage());
            }
            let var = |name: &str| {
                std::env::var(name)
                    .ok()
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| fail(&format!("error: {name} is not set")))
            };
            let opts = obop_blob_gdrive::AuthorizeOptions::new(
                var("OBOP_GDRIVE_CLIENT_ID")?,
                var("OBOP_GDRIVE_CLIENT_SECRET")?,
                &scope,
            );
            let token = obop_blob_gdrive::authorize(&opts, &mut |link| {
                eprintln!(
                    "Open this link in a browser on this machine and allow access:

{link}

Waiting for the browser (5 minutes)..."
                );
            })
            .map_err(|e| fail(&format!("error: {e}")))?;
            let var_name = if scope == "drive.readonly" {
                "OBOP_GDRIVE_BROWSE_REFRESH_TOKEN"
            } else {
                "OBOP_GDRIVE_REFRESH_TOKEN"
            };
            eprintln!("Set this as the secret {var_name} (it is shown once):");
            println!("{token}");
            Ok(())
        }
        Some("drive-folder") => {
            let parent = take(args, "--parent");
            let [name] = args.as_slice() else {
                return Err(usage());
            };
            let store = obop_blob_gdrive::Config::from_env("root")
                .and_then(obop_blob_gdrive::DriveBytes::new)
                .map_err(|e| fail(&format!("error: {e}")))?;
            let id = store
                .create_folder(name, parent.as_deref())
                .map_err(|e| fail(&format!("error: {e}")))?;
            println!("{id}");
            eprintln!("Set OBOP_BLOB_STORE=gdrive://{id}");
            Ok(())
        }
        Some("attest") => {
            fn need(args: &mut Vec<String>, flag: &str) -> Result<String, ExitCode> {
                take(args, flag).ok_or_else(|| {
                    fail(&format!(
                        "error: {flag} is required; see `obop storage attest` in docs/DEPLOY.md"
                    ))
                })
            }
            let plane = take(args, "--plane").unwrap_or_else(|| "main".into());
            let attested_by = take(args, "--by").unwrap_or_else(operator_name);
            let a = Attestation {
                plane,
                host: need(args, "--host")?,
                provider: need(args, "--provider")?,
                mechanism: need(args, "--mechanism")?,
                key_custody: need(args, "--custody")?,
                key_readers: need(args, "--readers")?,
                evidence: need(args, "--evidence")?,
                attested_by,
                at: SystemClock.now(),
            };
            if !args.is_empty() {
                return Err(usage());
            }
            for (name, v) in [
                ("--host", &a.host),
                ("--provider", &a.provider),
                ("--mechanism", &a.mechanism),
                ("--custody", &a.key_custody),
                ("--readers", &a.key_readers),
                ("--evidence", &a.evidence),
                ("--by", &a.attested_by),
            ] {
                if v.trim().is_empty() || v.len() > 300 || v.chars().any(char::is_control) {
                    return Err(fail(&format!(
                        "error: {name} must be 1 to 300 characters on one line"
                    )));
                }
            }
            if !a.mechanism.contains("256") && !a.mechanism.to_ascii_lowercase().contains("chacha")
            {
                return Err(fail(
                    "error: --mechanism must name the cipher and key size (AES-256 or stronger), for example \"provider-managed volume encryption, AES-256\"",
                ));
            }
            let backend = open_existing(&url)?;
            Catalog::new(&*backend)
                .attest(&a)
                .map_err(|e| fail(&format!("error: {e}")))?;
            record_event(
                &backend,
                "storage_attested",
                &format!(
                    "plane {} on {}: {}; keys held by {}; attested by {}",
                    a.plane, a.host, a.mechanism, a.key_custody, a.attested_by
                ),
            );
            println!(
                "attested by {}: plane {} on {} ({}) is encrypted at rest with {}; keys held by {}, readable by {}; evidence: {}. This is an attestation, not a verification: obop does not look. Renew within 12 months and after any host change.",
                a.attested_by,
                a.plane,
                a.host,
                a.provider,
                a.mechanism,
                a.key_custody,
                a.key_readers,
                a.evidence
            );
            Ok(())
        }
        Some("prune-indexes") => {
            // K41 (D78 index prune, PROPOSED): the unique indexes no registered model declares.
            // A dry run unless --yes; never run by a start or an install.
            let yes = has(args, "--yes");
            if !args.is_empty() {
                return Err(usage());
            }
            let app = crate::open_app_with(
                &crate::Opts {
                    db: Some(url.clone()),
                    token: None,
                    demo: false,
                    dev_auth: false,
                    public_site: false,
                    trust_proxy: false,
                    admin_prefix: "/admin".into(),
                    build: build.clone(),
                },
                false,
            )?;
            let backend = app.store.backend();
            let orphans = app
                .dispatcher
                .orphaned_unique_indexes(&*backend)
                .map_err(|e| fail(&format!("error: {e}")))?;
            if orphans.is_empty() {
                println!("no orphaned unique index: every obop_uq_ index belongs to a model");
                return Ok(());
            }
            for name in &orphans {
                if yes {
                    backend
                        .drop_unique_index(name)
                        .map_err(|e| fail(&format!("error: could not drop {name}: {e}")))?;
                    record_event(&backend, "storage_index_dropped", name);
                    println!("dropped {name}");
                } else {
                    println!("would drop {name}");
                }
            }
            if !yes {
                println!(
                    "{} orphaned unique index(es); nothing was changed. Run again with --yes to drop them (each is logged)",
                    orphans.len()
                );
            }
            Ok(())
        }
        Some("indexes") => {
            let json = has(args, "--json");
            if !args.is_empty() {
                return Err(usage());
            }
            let (app, backend) = open_for_indexes(&url, build)?;
            let desired = app.dispatcher.desired_indexes();
            let mut rep = obop_ops::indexes::report(&*backend, &desired)
                .map_err(|e| fail(&format!("error: {e}")))?;
            // The indexes of a module that is switched off are kept, not orphaned (D98 C3).
            let kept: Vec<String> = app
                .dispatcher
                .kept_desired_indexes()
                .iter()
                .map(|d| d.spec.name())
                .collect();
            rep.orphans.retain(|o| !kept.contains(&o.name));
            print_indexes(&rep, backend.kind(), json);
            Ok(())
        }
        Some("index") => {
            let sub = args.first().cloned();
            if sub.is_some() {
                args.remove(0);
            }
            let owner_db = has(args, "--owner-db");
            match sub.as_deref() {
                Some("build") => {
                    if !args.is_empty() {
                        return Err(usage());
                    }
                    let (app, backend) = open_for_indexes(&url, build)?;
                    let desired = app.dispatcher.desired_indexes();
                    let pass =
                        obop_ops::indexes::reconcile(&*backend, &desired, owner_db, "operator")
                            .map_err(|e| fail(&format!("error: {e}")))?;
                    println!(
                        "built {}, already valid {}, busy {}, failed {}{}",
                        pass.built.len(),
                        pass.valid,
                        pass.busy.len(),
                        pass.failed.len(),
                        if pass.analyzed { ", analyzed" } else { "" }
                    );
                    for n in &pass.built {
                        println!("built {n}");
                    }
                    for n in &pass.busy {
                        println!(
                            "skipped {n}: another process is building or holds the index lock"
                        );
                    }
                    for (n, why) in &pass.failed {
                        println!("failed {n}: {why}");
                    }
                    for (n, why) in &pass.unsupported {
                        println!("unsupported {n}: {why}");
                    }
                    match &pass.stopped {
                        Some(obop_storage::IndexOutcome::NeedsOwner) => {
                            return Err(fail(
                                "needs_owner: this role does not own the records table; run the same command with --owner-db and OBOP_DATABASE_OWNER_URL set to the owner's address",
                            ));
                        }
                        Some(obop_storage::IndexOutcome::NeedsDirect) => {
                            return Err(fail(
                                "needs_direct: a pooler in transaction mode cannot run a concurrent build; set OBOP_LOCK_DATABASE_URL to a direct address, or run with --owner-db and OBOP_DATABASE_OWNER_URL set to one",
                            ));
                        }
                        Some(obop_storage::IndexOutcome::Unsupported(why)) => {
                            return Err(fail(&format!("unsupported: {why}")));
                        }
                        Some(other) => return Err(fail(&format!("error: {other:?}"))),
                        None => {}
                    }
                    if pass.failed.is_empty() && pass.unsupported.is_empty() {
                        Ok(())
                    } else {
                        Err(ExitCode::FAILURE)
                    }
                }
                Some("prune") => {
                    let yes = has(args, "--yes");
                    if !args.is_empty() {
                        return Err(usage());
                    }
                    let (app, backend) = open_for_indexes(&url, build)?;
                    // With a module that did not load, the registry is incomplete and every index
                    // of that module would look like an orphan.
                    if yes && !app.load_failures.is_empty() {
                        let ids: Vec<&str> = app
                            .load_failures
                            .iter()
                            .map(|(id, _)| id.as_str())
                            .collect();
                        return Err(fail(&format!(
                            "error: not dropping anything, because the installed module(s) {} did not load and their indexes would look orphaned; fix the module first (the reasons were printed at start)",
                            ids.join(", ")
                        )));
                    }
                    // What a module that is switched off wants is kept too (D98 C3): its data
                    // stays, and so do its indexes.
                    let mut wanted = app.dispatcher.desired_indexes();
                    wanted.extend(app.dispatcher.kept_desired_indexes());
                    let done = obop_ops::indexes::prune(&*backend, &wanted, owner_db, !yes)
                        .map_err(|e| fail(&format!("error: {e}")))?;
                    if done.is_empty() {
                        println!("no orphaned index: every obop_ix_ index is wanted by a model");
                    }
                    for (name, outcome) in &done {
                        match outcome {
                            None => println!("would drop {name}"),
                            Some(obop_storage::IndexOutcome::Dropped) => {
                                record_event(&backend, "storage_index_dropped", name);
                                println!("dropped {name}");
                            }
                            Some(other) => println!("not dropped {name}: {other:?}"),
                        }
                    }
                    if !yes && !done.is_empty() {
                        println!(
                            "{} orphaned index(es); nothing was changed. Run again with --yes to drop them (each is logged)",
                            done.len()
                        );
                    }
                    Ok(())
                }
                _ => Err(usage()),
            }
        }
        Some("show") => {
            if !args.is_empty() {
                return Err(usage());
            }
            let backend = open_existing(&url)?;
            let c = Catalog::new(&*backend);
            let atts = c.attestations().map_err(|e| fail(&e))?;
            if atts.is_empty() {
                println!("attestations: none (obop storage attest ...)");
            }
            for a in atts {
                println!(
                    "attestation {}: {} on {} ({}), keys {}, readable by {}, {}, by {}, evidence {}",
                    a.plane,
                    a.mechanism,
                    a.host,
                    a.provider,
                    a.key_custody,
                    a.key_readers,
                    obop_ops::backup::rfc3339(a.at),
                    a.attested_by,
                    a.evidence
                );
            }
            let drills = c.drills().map_err(|e| fail(&e))?;
            if drills.is_empty() {
                println!("restore drills: none (obop drill BACKUP --record-in URL)");
            }
            for d in drills {
                println!(
                    "drill {} {}: backup {}, measured recovery point {}, recovery time {}: {}",
                    obop_ops::backup::rfc3339(d.at),
                    d.plane,
                    d.backup_id,
                    doctor::human(d.rpo_seconds),
                    doctor::human(d.rto_seconds),
                    if d.passed { "passed" } else { "FAILED" }
                );
            }
            Ok(())
        }
        _ => Err(usage()),
    }
}

/// Open the application for an index command: the registry holds the models, so it knows what
/// is wanted.
fn open_for_indexes(
    url: &str,
    build: &crate::Build,
) -> Result<(crate::App, std::sync::Arc<dyn obop_storage::Backend>), ExitCode> {
    let app = crate::open_app_with(
        &crate::Opts {
            db: Some(url.to_string()),
            token: None,
            demo: false,
            dev_auth: false,
            public_site: false,
            trust_proxy: false,
            admin_prefix: "/admin".into(),
            build: build.clone(),
        },
        false,
    )?;
    let backend = app.store.backend();
    Ok((app, backend))
}

/// The text and JSON forms of `obop storage indexes`.
fn print_indexes(rep: &obop_storage::IndexReport, kind: &str, json: bool) {
    use obop_storage::{Health, Origin};
    if json {
        let rows: Vec<serde_json::Value> = rep
            .rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "name": r.name,
                    "model": r.model,
                    "kind": r.kind.name(),
                    "origin": r.origin.name(),
                    "state": r.health.name(),
                    "protected": r.protected,
                    "scans": r.scans,
                    "size_bytes": r.size_bytes,
                })
            })
            .collect();
        let names = |v: &[obop_storage::IndexFound]| -> Vec<String> {
            v.iter().map(|f| f.name.clone()).collect()
        };
        let j = serde_json::json!({
            "store": kind,
            "declared": rep.count(Origin::Declared),
            "automatic": rep.count(Origin::Automatic),
            "valid": rep.health(Health::Valid),
            "invalid": rep.health(Health::Invalid),
            "building": rep.health(Health::Building),
            "missing": rep.health(Health::Missing),
            "orphan": names(&rep.orphans),
            "unmanaged": names(&rep.unmanaged),
            "indexes": rows,
        });
        println!("{j:#}");
        return;
    }
    if kind != "postgres" {
        println!(
            "this store ({kind}) keeps no declared or automatic indexes; they are built on PostgreSQL only"
        );
    }
    println!(
        "declared {}, automatic {}, valid {}, invalid {}, building {}, missing {}, orphan {}, unmanaged {}",
        rep.count(Origin::Declared),
        rep.count(Origin::Automatic),
        rep.health(Health::Valid),
        rep.health(Health::Invalid),
        rep.health(Health::Building),
        rep.health(Health::Missing),
        rep.orphans.len(),
        rep.unmanaged.len()
    );
    for r in &rep.rows {
        println!(
            "{:<9} {:<8} {:<9} {}  {}{}",
            r.health.name(),
            r.origin.name(),
            r.kind.name(),
            r.name,
            if r.model.is_empty() {
                "(all models)"
            } else {
                &r.model
            },
            if r.protected { "  protected" } else { "" }
        );
    }
    for o in &rep.orphans {
        println!(
            "orphan    {}  (dropped only by `storage index prune --yes`)",
            o.name
        );
    }
    for u in &rep.unmanaged {
        println!("unmanaged {}", u.name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_read_for_their_host_and_sslmode() {
        for (u, local) in [
            ("postgres://u:p@localhost:5432/db", true),
            ("postgres://u@127.0.0.1/db", true),
            ("postgres://u@[::1]:5432/db", true),
            ("postgres://u@obop-postgres.internal:5432/db", true),
            ("postgres://u@db/obop", true),
            (
                "postgres://u@db.example.com/obop?sslmode=verify-full",
                false,
            ),
            ("postgres://u:p@10.0.0.5/obop", false),
            ("sqlite://obop.db", true),
        ] {
            assert_eq!(host_is_local(u), local, "{u}");
        }
        assert_eq!(
            query_param("postgres://h/db?sslmode=require&x=1", "sslmode"),
            Some("require")
        );
        assert_eq!(
            query_param("postgres://h/db?a=1&sslmode=verify-ca", "sslmode"),
            Some("verify-ca")
        );
        assert_eq!(query_param("postgres://h/db", "sslmode"), None);
    }

    #[test]
    fn a_scrubbed_text_names_the_database_without_its_password() {
        let url = "postgres://ops:s3cret-pw@db.example:5432/scratch?sslmode=require";
        let t = scrub(
            &format!("error: cannot open {url}; password s3cret-pw"),
            url,
        );
        assert!(!t.contains("s3cret-pw"), "{t}");
        assert!(t.contains("db.example:5432/scratch"), "{t}");
        let url = "postgres://db/scratch?user=ops&password=s3cret-pw";
        let t = scrub(&format!("unsupported database url: {url}"), url);
        assert!(!t.contains("s3cret-pw"), "{t}");
        let kw = "host=db.example user=ops password=s3cret-pw dbname=scratch";
        let t = scrub(&format!("unsupported database url: {kw}"), kw);
        assert!(!t.contains("s3cret-pw"), "{t}");
        // A text without the address is left alone, and so is an address without a password.
        assert_eq!(scrub("all well", url), "all well");
        assert_eq!(
            scrub("in sqlite://x.db", "sqlite://x.db"),
            "in sqlite://x.db"
        );
        let all = scrub_all(
            "a postgres://a:pw-one-x@h/1 b postgres://b:pw-two-x@h/2",
            &[
                "postgres://a:pw-one-x@h/1".into(),
                "postgres://b:pw-two-x@h/2".into(),
            ],
        );
        assert!(
            !all.contains("pw-one-x") && !all.contains("pw-two-x"),
            "{all}"
        );
    }
}
