//! The `obop` command as a library (D98): the start-up, the command line and the linked modules
//! of the `obop` binary, so that another Rust crate can build a server from them. The binary
//! (`src/main.rs`) is one call, `run(Build::stock())`. `app` is the composition root.
//!
//! A customer's binary does the same with its own modules:
//! `obop::run(obop::Build::stock().module(MyModule))`, where `MyModule` implements
//! `obop_native::NativeModule`. The public surface is `run`, `Build`, `BuildError`,
//! `ModuleSqlConfig` (the settings of [`Build::module_sql`]) and `app::App`, and with the `testkit`
//! feature (off in every release build) `testkit`, the test kit of a customer build (D98 C4). The
//! native module API itself (the trait, `Ctx` and `NATIVE_API_VERSION`) is in the crate
//! `obop-native`, and the version number counts the breaking changes of both.
//! `docs/CUSTOMER-BUILDS.md` is the guide for the author of a customer crate.

mod modules_cmd;
use modules_cmd::*;
mod admin_cmd;
use admin_cmd::*;
mod industry;
mod serve_cmd;
use serve_cmd::*;
mod site_cmd;
use site_cmd::*;
mod platform_cmd;
use platform_cmd::*;
mod account_end_cmd;
#[cfg(test)]
mod account_end_cmd_tests;
#[cfg(test)]
#[path = "../tests/support/accounts.rs"]
mod accounts;
mod accounts_cmd;
#[cfg(test)]
mod accounts_tests;
pub mod app;
#[cfg(test)]
mod assert_lang_tests;
mod backup_cli;
#[cfg(test)]
mod backup_gate_tests;
mod brand_cmd;
#[cfg(test)]
mod brand_cmd_tests;
#[cfg(test)]
mod brand_commands_tests;
#[cfg(test)]
#[path = "../tests/support/brand_row_tests.rs"]
mod brand_row_tests;
mod build;
mod build_commit;
#[cfg(test)]
mod build_commit_tests;
mod bulk_cmd;
#[cfg(test)]
mod bulk_tests;
#[cfg(test)]
mod bulk_write_tests;
mod business_export;
#[cfg(test)]
mod connectors_tests;
#[cfg(test)]
mod drive_admin_tests;
mod drive_source;
#[cfg(test)]
mod equipment_catalogue_tests;
#[cfg(test)]
mod equipment_history_tests;
#[cfg(test)]
mod equipment_items_tests;
#[cfg(test)]
mod equipment_purchases_tests;
#[cfg(test)]
mod equipment_report_tests;
#[cfg(test)]
mod equipment_seats_tests;
#[cfg(test)]
mod equipment_tests;
mod erase_cmd;
#[cfg(test)]
mod error_seam_tests;
mod import_cmd;
mod import_oas;
mod import_timeline;
mod jobs_host;
#[cfg(test)]
mod kinds_tests;
mod layout_cli;
#[cfg(test)]
#[path = "../tests/support/lead.rs"]
mod lead;
#[cfg(test)]
#[path = "../tests/support/login.rs"]
mod login;
#[cfg(test)]
#[path = "../tests/support/mfa.rs"]
mod mfa;
#[cfg(test)]
mod mfa_tests;
mod migrate_cli;
mod modules_describe;
#[cfg(test)]
mod modules_tests;
#[cfg(test)]
mod open_order_tests;
mod openapi_cmd;
#[cfg(test)]
mod openapi_tests;
mod ops;
#[cfg(test)]
#[path = "../tests/support/pin.rs"]
mod pin;
#[cfg(test)]
mod plans_cli_tests;
#[cfg(test)]
mod platform_cmd_tests;
#[cfg(test)]
mod read_only_tests;
// These route tests inject a key ring through the private App constructor.
#[cfg(test)]
mod binary_routes_tests;
#[cfg(test)]
#[path = "../tests/support/pdf.rs"]
mod pdf;
#[cfg(test)]
#[path = "../tests/support/route_client.rs"]
mod route_client;
#[cfg(test)]
mod route_counters_tests;
mod routes_cmd;
#[cfg(test)]
#[path = "../tests/support/service_account.rs"]
mod service_account;
#[cfg(test)]
mod service_tests;
#[cfg(test)]
mod settings_cmd_tests;
mod sie;
mod storage_cli;
#[cfg(feature = "testkit")]
pub mod testkit;
mod update_cmd;
#[cfg(test)]
mod update_tests;
mod upload_cmd;
#[cfg(test)]
mod upload_cmd_tests;

use app::App;
pub use build::{Build, BuildError};
use obop_auth::Auth;
#[cfg(test)]
use obop_cli::call_failure_line;
use obop_cli::{USAGE, call_failure, refused_answer};
use obop_commands::{Authenticator, Principal, Surface, Value, errors};
/// The settings that [`Build::module_sql`] takes (D99), so that a customer's binary needs no
/// internal crate to give them in code.
pub use obop_storage::modsql::ModuleSqlConfig;
use std::process::ExitCode;
use std::sync::Arc;

type Exit = Result<(), ExitCode>;

/// `obop e_document validate FILE`: check an e-invoice file. It opens no database and needs no
/// token: the file is the caller's own. The exit code is 1 when there are errors.
fn e_document_validate(file: &str) -> Exit {
    let bytes = std::fs::read(file).map_err(|e| fail(&format!("cannot read {file}: {e}")))?;
    let report = obop_finance::e_document::check(&bytes);
    print!("{report}");
    if report.ok() {
        Ok(())
    } else {
        Err(ExitCode::FAILURE)
    }
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("{msg}");
    ExitCode::FAILURE
}

/// `obop login|logout|whoami|remote`: see `obop-remote`.
fn remote(args: &[String]) -> ExitCode {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = obop_remote::config_dir()
        .and_then(|dir| obop_remote::run(&words, &dir, &mut obop_remote::Terminal));
    match done {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn remote_upload(args: &[String], build: Build) -> ExitCode {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let (field, words) = take_opt(&words, "--field");
    let (record, words) = take_opt(&words, "--record");
    let (content_type, words) = take_opt(&words, "--content-type");
    if words.iter().any(|w| w.starts_with("--")) {
        eprintln!("{}", upload_cmd::REMOTE_USAGE);
        return ExitCode::from(2);
    }
    let session = match obop_remote::config_dir().and_then(|dir| obop_remote::Session::load(&dir)) {
        Ok(Some(s)) => s,
        Ok(None) => {
            eprintln!("error: not signed in: run `obop login --url https://HOST` first");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let opts = Opts {
        db: None,
        token: Some(session.token),
        demo: false,
        dev_auth: false,
        public_site: false,
        trust_proxy: false,
        admin_prefix: "/admin".into(),
        build,
    };
    let done = upload_cmd::remote_run(
        &opts,
        &session.url,
        &words,
        &upload_cmd::Args {
            file: "",
            field,
            record,
            content_type,
            url: None,
        },
    );
    done.map_or_else(|c| c, |()| ExitCode::SUCCESS)
}

/// The whole `obop` command line: reads the arguments and the environment of this process, does
/// what `obop <command>` does and returns its exit status. Nothing about the command line, its
/// exit statuses or its environment variables is decided anywhere else: the `obop` binary only
/// calls this, with `Build::stock()`; a customer's binary calls it with the modules it compiles in.
pub fn run(build: Build) -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Operator commands that work on a whole database: migrate, backup, restore, secrets.
    if let Some(code) = ops::dispatch(&args, &build) {
        return code;
    }
    // `obop remote upload` is `obop upload` against the instance of the stored sign-in.
    if args.first().is_some_and(|a| a == "remote") && args.get(1).is_some_and(|a| a == "upload") {
        return remote_upload(&args[2..], build);
    }
    // The commands that are a client of a running instance have their own flags and no database.
    if matches!(
        args.first().map(String::as_str),
        Some("login" | "logout" | "whoami" | "remote")
    ) {
        return remote(&args);
    }
    let args = ops::take_migrate_flags(args);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // `obop admin brand` has repeatable `--title LANG=TEXT` and `--message LANG=TEXT`, where the
    // global options of the same names take one value each for `status incident`: its flags are
    // pulled out first, and only for that command.
    let (brand_flags, args) = match brand_cmd::take_flags(args) {
        Ok(taken) => taken,
        Err(e) => return brand_cmd::misuse(&format!("error: {e}")),
    };
    let (db, args) = take_opt(&args, "--db");
    let (token, args) = take_opt(&args, "--token");
    let (scopes, args) = take_opt(&args, "--scopes");
    let (groups, args) = take_opt(&args, "--groups");
    let (label, args) = take_opt(&args, "--label");
    let (addr, args) = take_opt(&args, "--addr");
    let (static_dir, args) = take_opt(&args, "--static");
    let (roles, args) = take_opt(&args, "--roles");
    let (provisioner, args) = take_opt(&args, "--provisioner");
    let (instance_static, args) = take_opt(&args, "--instance-static");
    let (title, args) = take_opt(&args, "--title");
    let (impact, args) = take_opt(&args, "--impact");
    let (inc_status, args) = take_opt(&args, "--status");
    let (components, args) = take_opt(&args, "--components");
    let (message, args) = take_opt(&args, "--message");
    let (admin_prefix, args) = take_opt(&args, "--admin-prefix");
    let (out_file, args) = take_opt(&args, "--out");
    let (note, args) = take_opt(&args, "--note");
    let (mode, args) = take_opt(&args, "--mode");
    let (idem_key, args) = take_opt(&args, "--key");
    let (by_key, args) = take_opt(&args, "--by");
    let (src_system, args) = take_opt(&args, "--source-system");
    let (src_table, args) = take_opt(&args, "--source-table");
    let (src_ids, args) = take_opt(&args, "--source-ids");
    let (on_existing, args) = take_opt(&args, "--on-existing");
    let (map_model, args) = take_opt(&args, "--model");
    let (map_id, args) = take_opt(&args, "--source-id");
    let (oas_from, args) = take_opt(&args, "--from");
    let (oas_documents, args) = take_opt(&args, "--documents");
    let (oas_types, args) = take_opt(&args, "--account-types");
    // A forgotten list must never turn `--only` into a full import, so that the flag is there is
    // kept apart from its value.
    let only_flags = args.iter().filter(|a| **a == "--only").count();
    let (oas_only, args) = take_opt(&args, "--only");
    let (tl_vehicle, args) = take_opt(&args, "--vehicle");
    let (tl_since, args) = take_opt(&args, "--since");
    let (sie_year, args) = take_opt(&args, "--year");
    let (sso_tenant, args) = take_opt(&args, "--tenant");
    let (sso_client, args) = take_opt(&args, "--client-id");
    let (sso_domains, args) = take_opt(&args, "--domains");
    let (up_field, args) = take_opt(&args, "--field");
    let (up_record, args) = take_opt(&args, "--record");
    let (up_type, args) = take_opt(&args, "--content-type");
    let (up_url, args) = take_opt(&args, "--url");
    let (route_caller, args) = take_opt(&args, "--caller");
    let subject_flag = args.contains(&"--subject");
    let (erase_subject, args) = take_opt(&args, "--subject");
    // `--subject` takes the next word whatever it is, so a forgotten key would swallow `--dry-run`
    // and turn a dry run into a real erase: the erase command refuses a value that is missing or
    // is a flag (a key that begins with two hyphens is not a key).
    let erase_subject_bad = subject_flag && erase_subject.is_none_or(|v| v.starts_with("--"));
    let (flags, args): (Vec<&str>, Vec<&str>) = args.into_iter().partition(|a| {
        matches!(
            *a,
            "--demo"
                | "--dev-auth"
                | "--all-groups"
                | "--public-site"
                | "--trust-proxy"
                | "--complete"
                | "--catalog"
                | "--json"
                | "--dry-run"
                | "--secret-stdin"
                | "--disabled"
                | "--enabled"
                | "--post"
                | "--drafts"
                | "--allow-broken-chain"
                | "--default-account-types"
                | "--allow-straight-line"
                | "--all"
                | "--list"
        )
    });
    let has = |f: &str| flags.contains(&f);
    // An address of the command's own is a direct address, unless the command serves (the rule is
    // in ops.rs). Decided from the parsed command, not from where the words stand: `obop --db URL
    // serve` and `obop serve --db URL` are the same command.
    let serving = matches!(args.as_slice(), ["serve"] | ["platform", "serve"]);
    if !serving && let Some(d) = db {
        ops::apply_address_rule(&[d]);
    }
    let opts = Opts {
        db: db
            .map(String::from)
            .or_else(|| std::env::var("OBOP_DATABASE_URL").ok()),
        token: token
            .map(String::from)
            .or_else(|| std::env::var("OBOP_TOKEN").ok()),
        demo: has("--demo"),
        dev_auth: has("--dev-auth"),
        public_site: has("--public-site") || env_flag("OBOP_PUBLIC_SITE"),
        trust_proxy: has("--trust-proxy") || env_flag("OBOP_TRUST_PROXY"),
        admin_prefix: admin_prefix
            .map(String::from)
            .or_else(|| std::env::var("OBOP_ADMIN_PREFIX").ok())
            .unwrap_or_else(|| "/admin".into()),
        build,
    };
    // Here `--only` belongs to `import oas` alone (`platform upgrade-instances` has one of its own
    // and is handled above).
    if only_flags > 0 && !matches!(args.as_slice(), ["import", "oas"]) {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let result = match args.as_slice() {
        [] | ["--version"] => {
            // The commit is set by build.rs (the environment, else git, else "unknown").
            println!(
                "{}",
                build_commit::version_line(
                    obop_types::NAME,
                    obop_types::CORE_VERSION,
                    env!("OBOP_BUILD_COMMIT")
                )
            );
            // A stock build has no more lines. A customer build names itself and its modules.
            for line in opts.build.version_lines() {
                println!("{line}");
            }
            Ok(())
        }
        ["modules", "check"] => modules_check(&opts.build),
        ["modules", "check", files @ ..] => {
            modules_check_files_for(&opts.build, files, has("--complete"), has("--catalog"))
        }
        ["modules", "describe", files @ ..] => {
            match modules_describe::render(files, has("--json")) {
                Ok(text) => {
                    print!("{text}");
                    Ok(())
                }
                Err(e) => {
                    eprintln!("{e}");
                    Err(ExitCode::FAILURE)
                }
            }
        }
        ["modules", "labels", target, lang] => memory_app(&opts.build).and_then(|app| {
            obop_pkg::files::template_for(target, lang, &app.modules)
                .map(|t| print!("{t}"))
                .map_err(|e| fail(&e))
        }),
        ["modules", "list"] => modules_list(&opts),
        ["modules", "sql", "provision"] => modules_sql_provision(&opts, has("--dry-run")),
        ["modules", "sql", "erase"] if erase_subject_bad => Err(fail(
            "error: --subject needs a value, the key of the person (not a flag): obop modules sql erase --subject KEY [--dry-run]",
        )),
        ["modules", "sql", "erase"] => {
            erase_cmd::modules_sql_erase(&opts, erase_subject, has("--dry-run"), has("--list"))
        }
        ["modules", "tree"] => modules_tree(&opts, None),
        ["modules", "tree", id] => modules_tree(&opts, Some(id)),
        ["modules", "plan", target] => modules_plan(&opts, target),
        ["modules", "market"] => modules_market(&opts),
        ["modules", "install", file] => modules_install(&opts, Some(file), None),
        ["modules", "install-from", id] => modules_install(&opts, None, Some(id)),
        ["modules", "uninstall", id] => modules_uninstall(&opts, id),
        ["modules", "updates"] => modules_updates(&opts),
        ["modules", "update", id] => modules_update(&opts, Some(id)),
        ["modules", "update-all"] => modules_update(&opts, None),
        ["modules", "rollback", id] => modules_rollback(&opts, id),
        ["sequences", "backfill"] => sequences_backfill(&opts, None, None),
        ["sequences", "backfill", model] => sequences_backfill(&opts, Some(model), None),
        ["sequences", "backfill", model, field] => {
            sequences_backfill(&opts, Some(model), Some(field))
        }
        ["admin", "reset-mfa", user] => admin_reset_mfa(&opts, user),
        ["admin", "users"] => accounts_cmd::users(&opts),
        ["admin", "groups", user] => accounts_cmd::groups(&opts, user, groups),
        ["admin", "offboard", user] => accounts_cmd::offboard(&opts, user, note),
        ["admin", "disable", user] => accounts_cmd::disable(&opts, user, true),
        ["admin", "enable", user] => accounts_cmd::disable(&opts, user, false),
        ["admin", "sso", "status"] => accounts_cmd::sso_status(&opts),
        ["admin", "sso", "configure"] => accounts_cmd::sso_configure(
            &opts,
            sso_tenant,
            sso_client,
            has("--secret-stdin"),
            match (has("--enabled"), has("--disabled")) {
                (true, true) => {
                    return fail("give --enabled or --disabled, not both");
                }
                (true, false) => Some(true),
                (false, true) => Some(false),
                (false, false) => None,
            },
        ),
        ["admin", "brand", words @ ..] => {
            // A `--title` or `--message` that reached the global options was not given right after
            // `admin brand`; ignoring it would drop a field of the call without a word.
            if title.is_some() || message.is_some() {
                return brand_cmd::misuse(
                    "error: give --title and --message after `admin brand`, as LANG=TEXT, once for each language",
                );
            }
            brand_cmd::run(
                &opts,
                words,
                brand_flags.unwrap_or_default(),
                oas_from,
                has("--dry-run"),
            )
        }
        ["admin", "sso", "google", "configure"] => accounts_cmd::google_configure(
            &opts,
            sso_client,
            has("--secret-stdin"),
            sso_domains,
            match (has("--enabled"), has("--disabled")) {
                (true, true) => {
                    return fail("give --enabled or --disabled, not both");
                }
                (true, false) => Some(true),
                (false, true) => Some(false),
                (false, false) => None,
            },
        ),
        ["admin", "sso", "google", words @ ..] => accounts_cmd::google(&opts, words),
        ["admin", "sso", "clear"] => accounts_cmd::sso_clear(&opts),
        ["admin", "sso", "set", setting, value] => accounts_cmd::sso_set(&opts, setting, value),
        ["admin", "sso", "grants", words @ ..] => {
            accounts_cmd::sso_grants(&opts, words, has("--dry-run"), out_file)
        }
        ["admin", "sso", verb @ ("bind" | "unbind" | "only"), user] => {
            accounts_cmd::sso_account(&opts, verb, user, None)
        }
        ["admin", "sso", verb @ ("bind" | "only"), user, arg] => {
            accounts_cmd::sso_account(&opts, verb, user, Some(arg))
        }
        ["admin", "import", file] => accounts_cmd::import(&opts, file, has("--dry-run"), out_file),
        ["admin", "create", user] => admin_create(&opts, user, groups, has("--all-groups")),
        ["agent-token", user] => agent_token(&opts, user, scopes, label),
        ["service-key", "hash"] => service_key_hash(),
        ["serve"] => serve(&opts, addr, static_dir, roles),
        ["platform", "serve"] => {
            platform_serve(&opts, addr, static_dir, provisioner, instance_static)
        }
        [
            "status",
            "incident",
            verb @ ("create" | "update" | "resolve" | "list"),
            rest @ ..,
        ] if rest.len() <= 1 => status_incident(
            &opts,
            verb,
            &IncidentArgs {
                id: rest.first().copied(),
                title,
                impact,
                status: inc_status,
                components,
                message,
            },
        ),
        ["connectors", "purge"] => connectors_purge(&opts),
        ["site", "seed"] => site_seed(&opts),
        ["site", "show"] => site_show(&opts),
        ["site", "set", key, value] => site_set(&opts, key, value),
        ["import", "oas"] => match oas_from {
            Some(_) if only_flags > 1 => Err(fail(
                "usage: --only is given once, with its list: --only invoices,drafts",
            )),
            Some(from) => import_oas::run_cli(
                &opts,
                &import_oas::Args {
                    from,
                    documents: oas_documents,
                    dry_run: has("--dry-run"),
                    post: has("--post"),
                    drafts: has("--drafts"),
                    allow_broken_chain: has("--allow-broken-chain"),
                    default_account_types: has("--default-account-types"),
                    account_types: oas_types,
                    only: (only_flags > 0).then(|| oas_only.unwrap_or_default()),
                },
            ),
            None => Err(fail(
                "usage: obop import oas --from OAS.db [--documents DIR] [--dry-run] [--post] [--drafts] [--only invoices,drafts]",
            )),
        },
        ["import", "timeline", file] => import_timeline::run_cli(
            &opts,
            &import_timeline::Args {
                file,
                vehicle: tl_vehicle,
                since: tl_since,
                dry_run: has("--dry-run"),
                allow_straight_line: has("--allow-straight-line"),
            },
        ),
        ["e_document", "validate", file] => e_document_validate(file),
        ["e_document", ..] => Err(fail("usage: obop e_document validate FILE")),
        ["sie", "export"] => match sie_year {
            Some(year) => sie::export_cli(
                &opts,
                &sie::ExportArgs {
                    year,
                    out: out_file,
                },
            ),
            None => Err(fail(
                "usage: obop sie export --year YYYY [--out FILE] [--db URL] [--token TOKEN]",
            )),
        },
        ["sie", "import", file] => sie::import_cli(
            &opts,
            &sie::ImportArgs {
                file,
                dry_run: has("--dry-run"),
                post: has("--post"),
                default_account_types: has("--default-account-types"),
                account_types: oas_types,
            },
        ),
        ["upsert", model, file] => bulk_cmd::upsert(
            &opts,
            &bulk_cmd::Args {
                model,
                file,
                by: by_key,
                mode,
                dry_run: has("--dry-run"),
                key: idem_key,
            },
        ),
        ["bulk-delete", model, file] => bulk_cmd::delete(
            &opts,
            &bulk_cmd::Args {
                model,
                file,
                by: by_key,
                mode,
                dry_run: has("--dry-run"),
                key: idem_key,
            },
        ),
        ["import", model, file] => import_cmd::run(
            &opts,
            &import_cmd::Args {
                model,
                file,
                mode,
                dry_run: has("--dry-run"),
                key: idem_key,
                source: match (src_system, src_table, src_ids) {
                    (None, None, None) => None,
                    (Some(system), Some(table), Some(ids_file)) => Some(import_cmd::Source {
                        system,
                        table,
                        ids_file,
                    }),
                    _ => {
                        return fail(
                            "give --source-system, --source-table and --source-ids together",
                        );
                    }
                },
                on_existing,
            },
        ),
        ["import-map", "search"] => {
            import_map_search(&opts, (src_system, src_table, map_id), map_model)
        }
        ["import-map", "get", model, id] => call(
            &opts,
            "import_map",
            "get",
            &[&format!("model={model}"), &format!("id={id}")],
        ),
        ["routes", "status"] => routes_cmd::status(&opts, None, route_caller, has("--json")),
        ["routes", "openapi", contract] => routes_cmd::openapi(&opts, contract, out_file),
        ["routes", "status", id] => {
            routes_cmd::status(&opts, Some(id), route_caller, has("--json"))
        }
        ["mcp"] => mcp(&opts),
        ["commands"] => commands(&opts),
        ["openapi"] => openapi_cmd::run(&opts.build, out_file),
        ["call", model, "search", kv @ ..] if has("--all") => call_all(&opts, model, kv),
        ["business", args @ ..] => business_export::run(&opts, args),
        ["call", model, command, kv @ ..] => call(&opts, model, command, kv),
        ["upload", file] => {
            let url = up_url.map(String::from).or_else(|| {
                std::env::var("OBOP_URL")
                    .ok()
                    .filter(|u| !u.trim().is_empty())
            });
            upload_cmd::run(
                &opts,
                &upload_cmd::Args {
                    file,
                    field: up_field,
                    record: up_record,
                    content_type: up_type,
                    url: url.as_deref(),
                },
            )
        }
        ["upload", ..] => {
            eprintln!("{}", upload_cmd::USAGE);
            Err(ExitCode::from(2))
        }
        _ => {
            eprintln!("{USAGE}");
            Err(ExitCode::from(2))
        }
    };
    result.map_or_else(|c| c, |()| ExitCode::SUCCESS)
}

#[derive(Clone)]
struct Opts {
    db: Option<String>,
    token: Option<String>,
    demo: bool,
    dev_auth: bool,
    /// Serve the public website and shop at `/` and move the backoffice to `admin_prefix`.
    public_site: bool,
    trust_proxy: bool,
    admin_prefix: String,
    /// The modules this binary is built with (D98): every command that opens an app uses it.
    build: Build,
}

fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.trim(), "1" | "true" | "yes" | "on"))
}

/// Pull `--flag value` out of the argument list.
fn take_opt<'a>(args: &[&'a str], flag: &str) -> (Option<&'a str>, Vec<&'a str>) {
    let mut rest = Vec::new();
    let mut found = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if *a == flag {
            found = it.next().copied();
        } else {
            rest.push(*a);
        }
    }
    (found, rest)
}

fn csv(s: Option<&str>) -> Vec<String> {
    s.map(|s| {
        s.split(',')
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(String::from)
            .collect()
    })
    .unwrap_or_default()
}

/// Open the configured database; default is a local SQLite file. Fake demo data goes into an
/// empty SQLite database, or into any database when `--demo` is given.
fn open_app(o: &Opts) -> Result<App, ExitCode> {
    open_app_with(o, true)
}

/// `seed_allowed` false keeps the demo data out of a SQLite database that is about to receive
/// real records (the importers).
fn open_app_with(o: &Opts, seed_allowed: bool) -> Result<App, ExitCode> {
    // The upload limit of the operator's setting is read and checked first, so that a typo stops
    // the start before the database is opened (or migrated). `open_app_with` is the setting's only
    // reader: the commands that open the database without it (`migrate`, `backup`, `restore`,
    // `platform serve`, ...) never read the setting (D109, decision 2).
    let upload_limit =
        obop_commands::blobs::upload_limit_from_env().map_err(|e| fail(&format!("error: {e}")))?;
    // So is a module of this build whose name obop has taken (Z42): a start that migrates the
    // database and is refused after it leaves one that the version before may not open any more,
    // and that version is where the refusal sends the operator.
    o.build.check_names().map_err(refused_build)?;
    let url = o.db.clone().unwrap_or_else(|| "sqlite://obop.db".into());
    let store = obop_commands::Store::open(&url)
        .map_err(|e| fail(&format!("cannot open database: {e}")))?;
    // An empty database is stamped with the schema version; one from the future is refused; one
    // that needs migration steps gets them (--auto-migrate) or the command to run them.
    ops::guard_database_with(&store.backend(), &url, &o.build)?;
    eprintln!("database: {}", store.backend_kind());
    let seed = seed_allowed && (o.demo || store.backend_kind() == "sqlite");
    // The modules that own SQL, with the module pool, so that the backups taken from here hold
    // their rows (D99, S3a). Opening a pool checks the roles and the links of every module, one
    // statement at a time, and takes as long as the serving pool does; it runs beside the build
    // of the app, which opens the serving pool, so that the two waits overlap instead of adding
    // up (D108). Its refusal is still reported after the build's and the zones', as before.
    // The backup pool's thread reads the module records on the record store's own pool while the
    // build registers the modules on it (indexes, layouts): with one connection in that pool the
    // thread would wait for the build for as long as the build holds it, and the acquire timeout
    // could end the wait in a refusal that the old order never gave. So the overlap is only for a
    // pool of two connections or more that may queue a caller (`OBOP_DB_MAX_WAITERS` above 0:
    // with 0 a call that finds no free connection is refused at once); otherwise the order is
    // the old one (D108, T4).
    let kind = store.backend_kind();
    let backend = store.backend();
    let beside = kind == "postgres" && main_pool_has_a_spare_connection();
    let (app, modules) = if beside {
        std::thread::scope(|scope| {
            let backups = scope.spawn(|| o.build.module_backup(kind, Some(&*backend)));
            // The build's result first, and the thread joined on every path: a refusal of the
            // build wins over a panic of the thread, as it won before (exit 2, not 101); a panic
            // of the thread with a build that went well is raised again here.
            let built = build_app(store, o);
            let joined = backups.join();
            let app = built?;
            let modules = joined
                .unwrap_or_else(|p| std::panic::resume_unwind(p))
                .map_err(|e| fail(&format!("error: {e}")))?;
            Ok::<_, ExitCode>((app, modules))
        })?
    } else {
        let app = build_app(store, o)?;
        let modules = o
            .build
            .module_backup(app.store.backend_kind(), Some(&*app.store.backend()))
            .map_err(|e| fail(&format!("error: {e}")))?;
        (app, modules)
    };
    // The operator's upload limit (`OBOP_BLOB_UPLOADS_PER_10_MINUTES`), once; unset changes nothing.
    app.set_upload_limit_from_setting(upload_limit)
        .map_err(|e| fail(&format!("error: {e}")))?;
    app.updater
        .set_backup(backup_cli::backup_fn(url.clone(), modules.clone()));
    // A module update that rewrites records is preceded by a verified backup (D73).
    let mut gate = backup_cli::GateSettings::from_env(app.store.backend_kind())
        .map_err(|e| fail(&format!("error: {e}")))?;
    gate.modules = modules;
    app.installer.set_gate(Arc::new(backup_cli::ModuleGate::new(
        store_backend_for_gate(&app),
        app.store.blobs(),
        gate,
    )));
    if seed {
        app.seed_demo();
    }
    Ok(app)
}

/// The end of a command whose build is refused: the reason, and status 2.
fn refused_build(e: BuildError) -> ExitCode {
    eprintln!("error: {e}");
    ExitCode::from(2)
}

/// Build the app on the store, and apply the zones of the environment: the two steps of a start
/// whose refusals come before the backup pool's (D108).
fn build_app(store: obop_commands::Store, o: &Opts) -> Result<App, ExitCode> {
    let app = App::with_build(store, &o.build).map_err(refused_build)?;
    app.set_zones_from_env()
        .map_err(|e| fail(&format!("error: {e}")))?;
    Ok(app)
}

/// Does the record store's pool have a second connection, and may it queue a caller for it? Size
/// (`OBOP_DB_POOL_SIZE`, 1 to 64, default 8) above 1 and `OBOP_DB_MAX_WAITERS` (default 256)
/// above 0: with 0 a call that finds no free connection is refused at once, so the build and the
/// backup pool's thread could refuse each other (D108, T4).
fn pools_may_open_beside(cfg: &obop_storage::PgPoolConfig) -> bool {
    cfg.size > 1 && cfg.max_waiters > 0
}

/// [`pools_may_open_beside`] for the settings of the environment. The store was opened with the
/// same settings a moment ago, so a value that does not read is not met here; it counts as no,
/// which is the old order (D108, T4).
fn main_pool_has_a_spare_connection() -> bool {
    obop_storage::PgPoolConfig::from_env().is_ok_and(|c| pools_may_open_beside(&c))
}

/// [`open_app`] for a command that runs a caller's own commands (`obop call`, `obop mcp`): with
/// the job store, when this database has it, as a web node has (D100).
fn open_app_for_calls(o: &Opts) -> Result<App, ExitCode> {
    let app = open_app(o)?;
    industry::defaults(&app).map_err(|e| fail(&format!("default packages: {e}")))?;
    let url = o.db.clone().unwrap_or_else(|| "sqlite://obop.db".into());
    jobs_host::attach(&app, &url).map_err(|e| fail(&format!("error: {e}")))?;
    Ok(app)
}

fn authenticator(app: &App, o: &Opts) -> Arc<dyn Authenticator> {
    if o.dev_auth {
        Arc::new(app::dev_auth(app))
    } else {
        let a = Auth::new(app.store.backend());
        // The set-up page (D96): the first administrator gets what `obop admin create NAME
        // --all-groups` gives, and nothing is turned on if that list has no administrator group.
        if let Err(e) = a.enable_setup(app.all_groups()) {
            eprintln!("the set-up page is off: {e}");
        }
        let auth: Arc<dyn Authenticator> = Arc::new(a);
        // The account administration commands (D69) run as the identity provider the instance
        // serves with.
        app.register_accounts(auth.clone());
        auth
    }
}

fn store_backend_for_gate(app: &App) -> Arc<dyn obop_storage::Backend> {
    app.store.backend()
}

/// The principal for CLI and MCP use: a real token, or a dev token with `--dev-auth`.
fn principal(app: &App, o: &Opts) -> Result<Principal, ExitCode> {
    let token = o
        .token
        .as_deref()
        .unwrap_or(if o.dev_auth { "dev-admin" } else { "" });
    // The lookup is a request of its own, so that a refusal of the store is told from a token that
    // is not valid: "no valid token", exit 1, sent a script that repeats on 75 away for ever, and
    // told the person that a good token was bad.
    let (found, seen) = errors::requested(|| authenticator(app, o).resolve(token));
    match found {
        Some(p) => Ok(p),
        None => match errors::storage_outcome(&seen, false) {
            Some(c) => {
                eprintln!("error: {}", c.cli);
                Err(ExitCode::from(c.exit))
            }
            None => Err(fail(
                "no valid token: pass --token (or OBOP_TOKEN); see `obop admin create` and `obop agent-token`",
            )),
        },
    }
}

/// An app of `build` over an in-memory store, for the commands that need the modules and no
/// database. A build that is refused ends the command as the open of a database does: the line
/// `error: ...` and status 2.
fn memory_app(build: &Build) -> Result<App, ExitCode> {
    App::inspect(build).map_err(|e| {
        eprintln!("error: {e}");
        ExitCode::from(2)
    })
}

fn sequences_backfill(o: &Opts, model: Option<&str>, field: Option<&str>) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..o.clone()
    })?;
    let done = app
        .dispatcher
        .backfill_sequences(&app.store, model, field)
        .map_err(|e| fail(&e))?;
    for (m, f, n) in &done {
        println!("{m}.{f}: numbered {n} record(s)");
    }
    if done.is_empty() {
        println!("no sequence field matches");
    }
    Ok(())
}

/// `obop import-map search --source-system S --source-table T --source-id ID [--model M]`: the
/// record(s) a source key became, as the JSON of `import_map.search`.
fn import_map_search(
    o: &Opts,
    (system, table, id): (Option<&str>, Option<&str>, Option<&str>),
    model: Option<&str>,
) -> Exit {
    let (Some(system), Some(table), Some(id)) = (system, table, id) else {
        return Err(fail(
            "usage: obop import-map search --source-system S --source-table T --source-id ID [--model M]",
        ));
    };
    let mut kv = vec![
        format!("source_system={system}"),
        format!("source_table={table}"),
        format!("source_id={id}"),
    ];
    if let Some(m) = model {
        kv.push(format!("model={m}"));
    }
    let kv: Vec<&str> = kv.iter().map(String::as_str).collect();
    call(o, "import_map", "search", &kv)
}

fn commands(o: &Opts) -> Exit {
    let app = open_app(o)?;
    let p = principal(&app, o)?;
    for c in app.dispatcher.catalog(Surface::Cli, &p) {
        let note = if c.needs_approval {
            "  [needs approval for agents]"
        } else {
            ""
        };
        println!("{:<24} {}{note}", c.id, c.description);
    }
    Ok(())
}

fn call(o: &Opts, model: &str, command: &str, kv: &[&str]) -> Exit {
    let (value, denied) = call_json(o, model, command, kv)?;
    println!("{}", serde_json::to_string_pretty(&value).unwrap());
    if !denied.is_empty() {
        println!("withheld: {}", denied.join(", "));
    }
    Ok(())
}

/// `obop call`: the answer as JSON and the names of the fields withheld from it.
fn call_json(
    o: &Opts,
    model: &str,
    command: &str,
    kv: &[&str],
) -> Result<(serde_json::Value, Vec<String>), ExitCode> {
    let app = open_app_for_calls(o)?;
    let p = principal(&app, o)?;
    obop_commands::session::with_token(o.token.as_deref().unwrap_or_default(), || {
        obop_cli::call_in(&app.dispatcher, &p, model, command, kv)
    })
}

/// `obop call MODEL search [k=v...] --all` (D78 Decision 12): every row that matches, one JSON
/// object per line, read page by page by the cursor with the row rules of every page, and a last
/// line that says how many rows there were and what was withheld (`{"_stream_end": N, "denied":
/// [..]}`, plus `"next_since"` for an `updated_since` read: the watermark to start the next one
/// from). `limit` is the size of a page (1 to 5000, default 1000); the order is the id unless an
/// order is given. A page that fails ends the command with its error on stderr and a non-zero
/// exit, and no last line: output without `_stream_end` is incomplete (REST says the same in a
/// `_stream_error` line that carries a `resume` cursor; the command line leaves the cursor out).
fn call_all(o: &Opts, model: &str, kv: &[&str]) -> Exit {
    let read = read_all(o, model, kv, &mut |row| {
        println!("{}", serde_json::to_string(row).unwrap());
    })?;
    let mut end = serde_json::json!({"_stream_end": read.sent, "denied": read.denied});
    if let (Some(t), Some(m)) = (read.next_since, end.as_object_mut()) {
        m.insert("next_since".into(), serde_json::json!(t));
    }
    println!("{end}");
    Ok(())
}

fn read_all(
    o: &Opts,
    model: &str,
    kv: &[&str],
    each: &mut dyn FnMut(&serde_json::Value),
) -> Result<obop_cli::Read, ExitCode> {
    let app = open_app_for_calls(o)?;
    let p = principal(&app, o)?;
    obop_cli::read_all(&app.dispatcher, &p, model, kv, each)
}

fn dispatch_call(
    app: &App,
    p: &Principal,
    id: &str,
    input: &Value,
) -> Result<(serde_json::Value, Vec<String>), (String, u8)> {
    obop_cli::dispatch_call(&app.dispatcher, p, id, input)
}

/// `obop connectors purge`: retention for flow logs, runs and expired webhook and OAuth entries.
fn connectors_purge(o: &Opts) -> Exit {
    let app = open_app(o)?;
    let (logs, runs, other) = app
        .connectors
        .purge(obop_connectors::util::now())
        .map_err(|e| {
            fail(&format!(
                "the retention run stopped, nothing more was removed: {e}"
            ))
        })?;
    println!("removed {logs} flow log rows, {runs} runs and {other} expired entries");
    Ok(())
}

fn mcp(o: &Opts) -> Exit {
    let app = open_app_for_calls(o)?;
    let p = principal(&app, o)?;
    obop_commands::session::with_token(o.token.as_deref().unwrap_or_default(), || {
        obop_mcp::serve_stdio(&app.dispatcher, &p).map_err(|e| fail(&format!("error: {e}")))
    })
}

#[cfg(test)]
mod bundled_packages;
#[cfg(test)]
mod tests;
