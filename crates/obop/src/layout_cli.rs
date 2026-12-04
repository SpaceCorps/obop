//! `obop storage layout status|plan|rehearse|apply|revert` (D104 Decision 9, package Q6b): the
//! conversion of a model between the document layout and its own typed table, and the way back.
//!
//! The commands are CLI-only, as `migrate run` is: they need the credential that may make a table
//! (`--owner-db URL` where the roles are split) and the gates of D73. The dry run needs no gate and
//! writes nothing. No MCP tool and no HTTP route exists for them, on purpose.

use crate::backup_cli::{backup_keys_for, exit_for};
use crate::ops::{Exit, fail, has, operator_name, ring_for, server_info, take, usage};
use obop_keys::KeyRing;
use obop_ops::drill::Scratch;
use obop_ops::gates::{
    self, Gate, LayoutRehearseOptions, Mode, Options, describe_plan, layout_rehearse,
};
use obop_ops::schedule::{Clock, SystemClock};
use obop_storage::LayoutDirection;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

fn mode(flag: Option<String>, kind: &str) -> Result<Mode, ExitCode> {
    let chosen = flag.or_else(|| std::env::var("OBOP_MIGRATION_GATES").ok());
    match chosen.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(Mode::for_backend(kind)),
        Some(s) => Mode::parse(s).ok_or_else(|| {
            fail(&format!(
                "--gates and OBOP_MIGRATION_GATES take strict or relaxed, not {s:?}"
            ))
        }),
    }
}

fn backup_dir(flag: Option<String>) -> Option<PathBuf> {
    flag.or_else(|| std::env::var("OBOP_BACKUP_DIR").ok())
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
}

/// `obop storage layout VERB ...`; `url` is the database named by `--db` or the environment.
pub fn layout_cmd(args: &mut Vec<String>, url: &str, db_given: bool, build: &crate::Build) -> Exit {
    let verb = args.first().cloned().ok_or_else(usage)?;
    args.remove(0);
    // Where the roles are split the conversion runs as the owner of the tables (D77 Decision 6).
    let owner = take(args, "--owner-db");
    let db_given = db_given || owner.is_some();
    let url = owner.unwrap_or_else(|| url.to_string());
    match verb.as_str() {
        "status" => {
            if !args.is_empty() {
                return Err(usage());
            }
            let app = open(&url, build)?;
            let rows = app
                .store
                .backend()
                .layout_status()
                .map_err(|e| fail(&format!("error: {e}")))?;
            if rows.is_empty() {
                println!("no installed model declares layout = \"typed\"");
            }
            for r in rows {
                println!(
                    "{:<32} {:<10} module {}",
                    r.model,
                    if r.typed {
                        "typed"
                    } else {
                        "pending (documents until `obop storage layout apply`)"
                    },
                    r.module
                );
            }
            Ok(())
        }
        "plan" => {
            let dry = has(args, "--dry-run");
            let revert = has(args, "--revert");
            let model = one_model(args)?;
            let app = open(&url, build)?;
            let backend = app.store.backend();
            let plan = backend
                .layout_plan(&model, direction(revert))
                .map_err(|e| fail(&format!("error: {e}")))?;
            print!("{}", describe_plan(&plan));
            if !plan.clean() {
                return Err(ExitCode::FAILURE);
            }
            if dry {
                println!(
                    "plan {} (not stored: --dry-run writes nothing; run without it to store the plan a production run needs)",
                    plan.plan_id
                );
                return Ok(());
            }
            let gate = gate_for(&app, &url, true)?;
            gate.layout_store_plan(&plan)
                .map_err(|e| fail(&format!("error: {e}")))?;
            println!(
                "plan {} stored in the database: a production run needs this exact plan (take a backup, run `obop storage layout rehearse {model} --from BACKUP --scratch URL --out receipt.json`, then `obop storage layout {} {model} --backup FILE --rehearsal receipt.json --disk-ok`)",
                plan.plan_id,
                if revert { "revert" } else { "apply" }
            );
            Ok(())
        }
        "rehearse" => {
            let from = take(args, "--from").ok_or_else(usage)?;
            let scratch = take(args, "--scratch").ok_or_else(|| {
                fail("error: --scratch URL is required: a conversion is rehearsed on a scratch PostgreSQL database")
            })?;
            let out = take(args, "--out");
            let revert = has(args, "--revert");
            let keys = backup_keys_for(args).map_err(|e| fail(&e))?;
            let model = one_model(args)?;
            let ring = ring_for(db_given.then_some(url.as_str()));
            if ring.current().is_none() {
                return Err(fail(
                    "error: a rehearsal receipt is signed with the server key: set OBOP_SECRET_KEY (the one the database uses)",
                ));
            }
            let app = open(&url, build)?;
            let backend = app.store.backend();
            let rows = backend
                .layout_status()
                .map_err(|e| fail(&format!("error: {e}")))?;
            let row = rows.into_iter().find(|r| r.model == model).ok_or_else(|| {
                fail(&format!(
                    "error: {model} does not declare layout = \"typed\""
                ))
            })?;
            let plan = backend
                .layout_plan(&model, direction(revert))
                .map_err(|e| fail(&format!("error: {e}")))?;
            let now = SystemClock.now();
            let r = layout_rehearse(&LayoutRehearseOptions {
                model: model.clone(),
                spec: row.spec,
                module: row.module,
                backup: PathBuf::from(&from),
                keys,
                scratch: Scratch::Url {
                    url: scratch,
                    keep: false,
                },
                avoid: Some(url.clone()),
                plan,
            })
            .map_err(|e| crate::backup_cli::failure_of("error", &e))?;
            print!("{}", r.render());
            if let Some(out) = out {
                let j = r
                    .receipt(now)
                    .sign(&ring)
                    .map_err(|e| fail(&format!("error: {e}")))?;
                std::fs::write(&out, format!("{j:#}\n"))
                    .map_err(|e| fail(&format!("cannot write {out}: {e}")))?;
                println!(
                    "receipt written to {out}: pass it to `obop storage layout {} {model} --rehearsal {out}`",
                    if revert { "revert" } else { "apply" }
                );
            }
            if r.passed {
                Ok(())
            } else {
                Err(ExitCode::FAILURE)
            }
        }
        "apply" | "revert" => run(&verb, &url, args, build),
        _ => Err(usage()),
    }
}

fn direction(revert: bool) -> LayoutDirection {
    if revert {
        LayoutDirection::Revert
    } else {
        LayoutDirection::Apply
    }
}

fn one_model(args: &mut Vec<String>) -> Result<String, ExitCode> {
    if args.len() != 1 || args[0].starts_with("--") {
        return Err(usage());
    }
    Ok(args.remove(0))
}

fn open(url: &str, build: &crate::Build) -> Result<crate::app::App, ExitCode> {
    crate::open_app_with(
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
    )
}

fn gate_for(app: &crate::app::App, url: &str, plan_only: bool) -> Result<Gate, ExitCode> {
    let backend = app.store.backend();
    let ring = KeyRing::for_backend_read_only(&backend).map_err(|e| fail(&e))?;
    Ok(Gate {
        backend: backend.clone(),
        ring,
        blobs: None,
        server: if plan_only {
            None
        } else {
            server_info(url, backend.kind())
        },
        clock: Arc::new(SystemClock),
        options: Options {
            mode: Mode::for_backend(backend.kind()),
            actor: operator_name(),
            backup_dir: None,
            backup_file: None,
            keys: Default::default(),
            receipt: None,
            window: false,
            disk_attested: false,
            url: url.to_string(),
            lock_wait: gates::LOCK_WAIT,
            window_rows: None,
        },
        steps: None,
        module_steps: Vec::new(),
        module_login: None,
        module_backup: None,
    })
}

/// `obop storage layout apply|revert MODEL [--dry-run] [--gates strict|relaxed] [--backup FILE]
/// [--backup-dir DIR] [--rehearsal FILE] [--window] [--disk-ok] [--allow-plain]`.
fn run(verb: &str, url: &str, args: &mut Vec<String>, build: &crate::Build) -> Exit {
    let dry = has(args, "--dry-run");
    let gates_flag = take(args, "--gates");
    let backup_file = take(args, "--backup");
    let backup_dir_flag = take(args, "--backup-dir");
    let receipt = take(args, "--rehearsal");
    let window = has(args, "--window");
    let disk_ok = has(args, "--disk-ok");
    let keys = backup_keys_for(args).map_err(|e| fail(&e))?;
    let model = one_model(args)?;
    let revert = verb == "revert";
    let app = open(url, build)?;
    let backend = app.store.backend();
    let backup_dir = backup_dir(backup_dir_flag);
    // The uploaded files are opened for the run that takes the backup itself.
    let takes_backup = !dry && backup_file.is_none() && backup_dir.is_some();
    let blobs = if takes_backup {
        Some(Arc::new(crate::ops::blob_catalog(&backend, url)?)
            as Arc<dyn obop_storage::blob::Blobs>)
    } else {
        None
    };
    let mut gate = gate_for(&app, url, false)?;
    gate.blobs = blobs;
    // A backup that this run takes holds the rows of the modules that own SQL too (D99, S3a), as
    // the backup of `obop migrate run` does.
    if takes_backup {
        gate.module_backup = build
            .module_backup(backend.kind(), Some(&*backend))
            .map_err(|e| fail(&format!("error: {e}")))?;
    }
    gate.options = Options {
        mode: mode(gates_flag, backend.kind())?,
        actor: operator_name(),
        backup_dir,
        backup_file: backup_file.map(PathBuf::from),
        keys,
        receipt: receipt.map(PathBuf::from),
        window,
        disk_attested: disk_ok,
        url: url.to_string(),
        lock_wait: gates::LOCK_WAIT,
        window_rows: None,
    };
    let gate_mode = gate.options.mode;
    let ran = gate
        .layout_run(&model, direction(revert), dry, &mut |l| eprintln!("{l}"))
        .map_err(|e| {
            eprintln!("error: {e}");
            exit_for(obop_ops::backup::code_in(&e))
        })?;
    for c in &ran.checks {
        if c.level != obop_ops::doctor::Level::Pass {
            eprintln!("{:>5}  {}: {}", c.level.as_str(), c.name, c.detail);
        }
    }
    if dry {
        print!("{}", describe_plan(&ran.plan));
        if ran.would_refuse.is_empty() {
            println!("dry run: every gate passed or only warned; nothing was taken or run");
        } else {
            println!(
                "dry run: a real run would be REFUSED by these checks (nothing was taken or run):"
            );
            for l in &ran.would_refuse {
                println!("{l}");
            }
        }
        return Ok(());
    }
    let done = ran
        .done
        .as_ref()
        .ok_or_else(|| fail("error: the conversion did not run"))?;
    crate::ops::record_event(
        &backend,
        if revert {
            "layout_reverted"
        } else {
            "layout_applied"
        },
        &format!(
            "{model}: {} records, writes paused {} ms, under gates {}; backup {}; restore point {}",
            done.records,
            done.held_ms,
            if gate_mode == Mode::Strict {
                "strict"
            } else {
                "relaxed"
            },
            ran.backup.as_ref().map_or("none", |b| b.id.as_str()),
            ran.restore_point.as_deref().unwrap_or("none")
        ),
    );
    println!(
        "{} {model}: {} records, the writes of the model were paused for {} ms ({} ms in all); the ledger row is in the same transaction",
        if revert {
            "reverted to documents"
        } else {
            "converted to its own table"
        },
        done.records,
        done.held_ms,
        done.total_ms
    );
    if let Some(b) = &ran.backup {
        println!("backup before the run: {}", b.path.display());
    }
    if let Some(p) = &ran.restore_point {
        println!("restore point: {p}");
    }
    println!(
        "every process that serves {model} finds the new place before its next write; a read may still see the old one for up to a second"
    );
    Ok(())
}
