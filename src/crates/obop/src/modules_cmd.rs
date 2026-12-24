use super::{Build, Exit, ExitCode, Opts, fail, memory_app, open_app};

/// The D41 install gate over every linked module: obop's own and the customer's of the build. A
/// customer module may also earn a warning (`warn`), which does not fail the command.
pub(super) fn modules_check(build: &Build) -> Exit {
    let mut failed = false;
    for m in &memory_app(build)?.modules {
        for w in obop_registry::customer::warnings(m) {
            println!("warn  {}: {w}", m.id);
        }
        let violations = obop_registry::check_module(m);
        if violations.is_empty() {
            println!("ok    {}", m.id);
        } else {
            failed = true;
            for v in violations {
                println!("FAIL  {}: {}", v.path, v.problem);
            }
        }
    }
    if failed {
        Err(ExitCode::FAILURE)
    } else {
        Ok(())
    }
}

/// `obop modules check FILE...`: the parser, the D41 gate and the install-time rules that need no
/// database, for package files. Prints `ok` or the exact errors per file.
#[cfg(test)]
pub(super) fn modules_check_files(files: &[&str], complete: bool) -> Exit {
    modules_check_files_with(files, complete, false)
}

#[cfg(test)]
pub(super) fn modules_check_files_with(files: &[&str], complete: bool, catalog: bool) -> Exit {
    modules_check_files_for(&Build::stock(), files, complete, catalog)
}

/// The same, for the modules of `build`: a package may depend on a customer's module, and may not
/// take its id or its model names.
pub(super) fn modules_check_files_for(
    build: &Build,
    files: &[&str],
    complete: bool,
    catalog: bool,
) -> Exit {
    let builtin = memory_app(build)?.modules;
    let mut failed = false;
    for f in files {
        let errors = match obop_pkg::files::read_source(std::path::Path::new(f)) {
            Ok(obop_pkg::files::Source::Package(text)) => {
                let r = obop_pkg::check_package(&text, &builtin, catalog);
                for w in &r.warnings {
                    println!("warn  {f}: {w}");
                }
                r.errors
            }
            Ok(obop_pkg::files::Source::Labels {
                stem,
                text,
                manifest,
                allow,
            }) => obop_pkg::files::check_labels_source(
                &stem,
                &text,
                manifest.as_deref(),
                &allow,
                complete,
                &builtin,
            ),
            Err(e) => vec![format!("cannot read: {e}")],
        };
        if errors.is_empty() {
            println!("ok    {f}");
        } else {
            failed = true;
            for e in errors {
                println!("FAIL  {f}: {e}");
            }
        }
    }
    if failed {
        Err(ExitCode::FAILURE)
    } else {
        Ok(())
    }
}

/// `obop modules sql provision` (D99, S1): the roles, schemas and grants of the modules of this
/// build that declare SQL, made with the owner role (`--db`) for the module login role that
/// `OBOP_DB_MODULE_ROLE` names. The login role is made by the operator beforehand. `--dry-run`
/// prints the statements and connects to nothing, for an operator who runs them by hand.
pub(super) fn modules_sql_provision(o: &Opts, dry_run: bool) -> Exit {
    use obop_storage::modsql::{
        check_login_role, check_module_id, provision_linked, provision_sql_repeatable,
    };
    let ids = o.build.sql_module_ids();
    if ids.is_empty() {
        println!("no module of this build declares SQL of its own: nothing to provision");
        return Ok(());
    }
    // No schema and no role for a module that no start would accept.
    o.build.check_names().map_err(crate::refused_build)?;
    let login = std::env::var("OBOP_DB_MODULE_ROLE")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            fail("error: OBOP_DB_MODULE_ROLE names the login role of the module pool (the user of OBOP_MODULE_DATABASE_URL); set it")
        })?;
    check_login_role(&login).map_err(|e| fail(&format!("error: OBOP_DB_MODULE_ROLE: {e}")))?;
    for id in &ids {
        check_module_id(id).map_err(|e| fail(&format!("error: module {id}: {e}")))?;
    }
    if dry_run {
        // The only place the binary says what its modules declare, and it connects to nothing:
        // the locale of a database is fixed when it is made. The values must pass the build's
        // own check first, so that none of them can end its comment line.
        o.build
            .check_sessions()
            .map_err(|e| fail(&format!("error: {e}")))?;
        for (id, session) in o.build.sql_sessions(&ids) {
            println!("-- Module {id} declares: {session}.");
        }
        println!(
            "-- Run as the owner role of the database. The login role {login} must exist already."
        );
        println!(
            "-- It can be run again: a group that exists is kept. It does not check the result; the module pool does that at start-up."
        );
        println!("BEGIN;");
        for id in &ids {
            for s in
                provision_sql_repeatable(&login, id).map_err(|e| fail(&format!("error: {e}")))?
            {
                println!("{s};");
            }
        }
        // Reads between modules (D99 Decision 17): the grant of each declared import, guarded by
        // the view's existence. It does not revoke what is no longer declared: the command
        // without --dry-run does.
        o.build
            .check_links()
            .map_err(|e| fail(&format!("error: {e}")))?;
        let links = o.build.links().map_err(|e| fail(&format!("error: {e}")))?;
        let plan = links
            .plan(&login)
            .map_err(|e| fail(&format!("error: {e}")))?;
        let grants = obop_storage::modlink::sync_sql_repeatable(&plan);
        if !grants.is_empty() {
            println!(
                "-- Reads between modules: SELECT on each declared import, once the exporting module's steps have made the view."
            );
        }
        for s in grants {
            println!("{s};");
        }
        // D99 Decision 18: the reads of a module's own typed models are made by obop, from the
        // catalogue of typed tables, which a script that connects to nothing cannot read.
        for m in plan.modules.iter().filter(|m| !m.reads.is_empty()) {
            for r in &m.reads {
                println!(
                    "-- Module {}: reads the typed table of its model {} ({}). `obop modules sql provision` and `obop migrate run` make the view {}.{} and grant SELECT on those columns to {}, once the model is on the typed layout; this script does not.",
                    m.module,
                    r.model,
                    r.columns.join(", "),
                    m.schema,
                    r.view,
                    m.group
                );
            }
        }
        println!("COMMIT;");
        return Ok(());
    }
    let Some(url) = o.db.as_deref() else {
        return Err(fail(
            "error: give the address of the database as its owner role with --db URL",
        ));
    };
    if !(url.starts_with("postgres://") || url.starts_with("postgresql://")) {
        return Err(fail(
            "error: module SQL needs PostgreSQL: --db must be a postgres:// address",
        ));
    }
    o.build
        .check_links()
        .map_err(|e| fail(&format!("error: {e}")))?;
    let links = o.build.links().map_err(|e| fail(&format!("error: {e}")))?;
    let lines = provision_linked(url, &login, &ids, Some(&links))
        .map_err(|e| fail(&format!("error: {e}")))?;
    for l in lines {
        println!("{l}");
    }
    println!(
        "done: the login role {login} reaches the schemas of these modules only; put its address in OBOP_MODULE_DATABASE_URL"
    );
    Ok(())
}

pub(super) fn modules_list(o: &Opts) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..o.clone()
    })?;
    let core = obop_types::CORE_VERSION;
    println!(
        "{:<16} {:<10} {:<20} {:<12} {:<12} NAME",
        "ID", "VERSION", "LICENSE", "NEEDS CORE", "SOURCE"
    );
    for p in app.installer.list() {
        let req = if p.meta.requires_core.is_empty() {
            "*"
        } else {
            &p.meta.requires_core
        };
        let ok = obop_pkg::semver::Req::parse(req)
            .ok()
            .zip(obop_pkg::semver::Version::parse(core).ok())
            .is_none_or(|(r, v)| r.matches(&v));
        println!(
            "{:<16} {:<10} {:<20} {:<12} {:<12} {}{}",
            p.id,
            p.version,
            if p.meta.license.is_empty() {
                "-"
            } else {
                &p.meta.license
            },
            req,
            // A module of a customer's own crate is compiled in like a built-in one, and says so
            // (D98 Decision 5); every other module shows its source as before.
            if p.meta.origin == obop_registry::Origin::Customer {
                "customer"
            } else {
                &p.source
            },
            p.name,
            if ok { "" } else { "  (needs another core)" }
        );
    }
    println!("core {core}");
    Ok(())
}

pub(super) fn modules_tree(o: &Opts, id: Option<&str>) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..o.clone()
    })?;
    print!("{}", app.installer.tree(id).map_err(|e| fail(&e))?);
    Ok(())
}

/// `obop modules plan FILE|ID`: the install plan, nothing installed. A target that is a file on
/// disk is an upload; anything else is a marketplace id.
pub(super) fn modules_plan(o: &Opts, target: &str) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..o.clone()
    })?;
    let (text, ok) = if std::path::Path::new(target).is_file() {
        let manifest =
            obop_pkg::files::read_package(std::path::Path::new(target)).map_err(|e| fail(&e))?;
        app.installer
            .plan_text(obop_pkg::installer::Request::Manifest(&manifest))
    } else {
        app.installer
            .plan_text(obop_pkg::installer::Request::Market(target))
    }
    .map_err(|e| fail(&e))?;
    print!("{text}");
    if ok { Ok(()) } else { Err(ExitCode::FAILURE) }
}

pub(super) fn modules_market(o: &Opts) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..o.clone()
    })?;
    let items = app.market.list().map_err(|e| fail(&e))?;
    for l in items {
        println!("{:<14} {:<10} {}", l.id, l.version, l.description);
    }
    Ok(())
}

pub(super) fn modules_install(o: &Opts, file: Option<&str>, market_id: Option<&str>) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..o.clone()
    })?;
    let by = "operator";
    let r = match (file, market_id) {
        (Some(f), _) => app.installer.install_outcome(
            &obop_pkg::files::read_package(std::path::Path::new(f)).map_err(|e| fail(&e))?,
            "upload",
            by,
        ),
        (_, Some(id)) => app.installer.install_from_marketplace_outcome(id, by),
        _ => unreachable!(),
    };
    let o = r.map_err(|e| fail(&e))?;
    for (p, action) in o.applied.iter().filter(|(p, _)| p.id != o.root.id) {
        println!("{} {} {} (dependency)", action.as_str(), p.id, p.version);
    }
    let p = &o.root;
    println!(
        "installed {} {} (models: {}; groups: {})",
        p.id,
        p.version,
        p.models.join(", "),
        p.groups.join(", ")
    );
    for w in &o.warnings {
        println!("warning: {w}");
    }
    Ok(())
}

pub(super) fn modules_uninstall(o: &Opts, id: &str) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..o.clone()
    })?;
    app.installer.uninstall(id).map_err(|e| fail(&e))?;
    println!("uninstalled {id}; its data stays in the database");
    Ok(())
}

pub(super) fn modules_updates(o: &Opts) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..o.clone()
    })?;
    let ups = app.installer.updates();
    if ups.is_empty() {
        println!("every installed package is up to date");
    }
    for u in &ups {
        println!(
            "{:<16} {} -> {}  {}",
            u.id,
            u.installed,
            u.available,
            if u.ok { "can update" } else { "BLOCKED" }
        );
        for b in &u.blockers {
            println!("    {b}");
        }
        if let Some(first) = u.changelog.trim().lines().next() {
            println!("    notes: {first}");
        }
    }
    Ok(())
}

pub(super) fn modules_update(o: &Opts, id: Option<&str>) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..o.clone()
    })?;
    let by = "operator";
    match id {
        Some(id) => {
            let out = app.installer.update_outcome(id, by).map_err(|e| fail(&e))?;
            for (p, action) in &out.applied {
                println!("{} {} {}", action.as_str(), p.id, p.version);
            }
            for w in &out.warnings {
                println!("warning: {w}");
            }
        }
        None => {
            let r = app.installer.update_all(by).map_err(|e| fail(&e))?;
            for (p, action) in &r.applied {
                println!("{} {} {}", action.as_str(), p.id, p.version);
            }
            for (id, why) in &r.skipped {
                println!("skipped {id}: {why}");
            }
            if r.applied.is_empty() && r.skipped.is_empty() {
                println!("every installed package is up to date");
            }
        }
    }
    Ok(())
}

pub(super) fn modules_rollback(o: &Opts, id: &str) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..o.clone()
    })?;
    let p = app
        .installer
        .rollback(id, "operator")
        .map_err(|e| fail(&e))?;
    println!("rolled {} back to {}", p.id, p.version);
    Ok(())
}
