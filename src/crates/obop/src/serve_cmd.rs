use super::{
    Arc, Auth, Exit, Opts, authenticator, backup_cli, drive_source, fail, jobs_host, open_app, ops,
};

pub(super) fn is_loopback(addr: &str) -> bool {
    addr.rsplit_once(':')
        .is_some_and(|(host, _)| matches!(host, "127.0.0.1" | "localhost" | "[::1]"))
}

/// At the start of `obop serve` with no account: make a set-up code and print it with the two ways
/// to make the first administrator (D96). The code is printed here and nowhere else.
fn announce_setup(auth: &Auth) {
    const SHELL: &str = "From a shell: obop admin create NAME --all-groups";
    match auth.open_setup() {
        Ok(obop_auth::SetupOpened::Closed) => {}
        Ok(obop_auth::SetupOpened::Code(code)) => {
            eprintln!("Set-up code: {code}");
            eprintln!(
                "No users yet. Open this instance in a browser and enter the set-up code to create the first administrator. The code works once and for 60 minutes; restart the server to get a new one. {SHELL}"
            );
        }
        Ok(obop_auth::SetupOpened::NeedsSecretKey) => eprintln!(
            "No users yet, and OBOP_SECRET_KEY is not set, so the set-up page cannot create the first administrator: set it and restart the server to get a set-up code. {SHELL} (or try --dev-auth on localhost)"
        ),
        Err(e) => eprintln!(
            "could not tell whether any account exists ({e}); no set-up code was made. {SHELL}"
        ),
    }
}

/// Resolves when the process is told to stop: SIGTERM or SIGINT (Ctrl-C on Windows).
async fn told_to_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn report_shutdown(r: &obop_jobs::Shutdown) {
    eprintln!(
        "jobs: stopped: {} handler(s) finished while waiting, {} lease(s) given back, {} not given back",
        r.finished, r.released, r.left
    );
}

pub(super) fn serve(
    o: &Opts,
    addr: Option<&str>,
    static_dir: Option<&str>,
    roles: Option<&str>,
) -> Exit {
    // The roles and the runner's settings are read before anything is opened, so that a typo
    // stops the start with nothing written (D100, J3).
    let roles = jobs_host::Roles::from_args_env(roles).map_err(|e| fail(&e))?;
    let job_settings = jobs_host::settings(&roles).map_err(|e| fail(&format!("error: {e}")))?;
    let addr = addr.unwrap_or("127.0.0.1:8080");
    // The fixed dev tokens are public knowledge: they never leave this machine.
    if o.dev_auth && !is_loopback(addr) {
        return Err(fail(&format!(
            "refusing to bind {addr} with --dev-auth: dev tokens are localhost-only"
        )));
    }
    // A bad OBOP_ALLOWED_ORIGINS stops the server here, before it listens (D68).
    let allowed = obop_http::cors::from_env().map_err(|e| fail(&format!("error: {e}")))?;
    if !allowed.is_empty() {
        eprintln!(
            "browser origins allowed for /api and /mcp: {}",
            allowed.join(", ")
        );
    }
    // So is a bad OBOP_EXTRA_PUBLIC_URLS (D107): a typo there would send a sign-in to the main
    // address instead of the one that was meant, so it is refused here and not at the first sign-in.
    let extra_addresses =
        obop_http::public_urls::from_env().map_err(|e| fail(&format!("error: {e}")))?;
    if !extra_addresses.is_empty() {
        eprintln!(
            "further public addresses of this instance: {}",
            extra_addresses.join(", ")
        );
    }
    // The settings of the backup timer are read and checked here too, before the database is
    // opened (and migrated): a typo in them stops the start with nothing written.
    let scheduler = backup_cli::scheduler_plan().map_err(|e| fail(&format!("error: {e}")))?;
    // So is a bad OBOP_DEFAULT_LANGUAGE, the language of the screens before sign-in.
    let default_language =
        obop_http::shell::from_env().map_err(|e| fail(&format!("error: {e}")))?;
    // So is OBOP_INDEX_BUILD (D78): `on` builds the declared and automatic indexes on a timer.
    let index_build =
        obop_ops::indexes::build_enabled_from(std::env::var("OBOP_INDEX_BUILD").ok().as_deref())
            .map_err(|e| fail(&format!("error: {e}")))?;
    let app = open_app(o)?;
    super::industry::defaults(&app).map_err(|e| fail(&format!("default packages: {e}")))?;
    if let Ok(slug) = std::env::var(obop_platform::trial::INDUSTRY_ENV) {
        super::industry::start(&app, &slug).map_err(|e| fail(&format!("industry setup: {e}")))?;
    }
    // The job store, and the scheduler and the workers when this process has those roles.
    let jobs_url = o.db.clone().unwrap_or_else(|| "sqlite://obop.db".into());
    let host = jobs_host::start(
        &app,
        &jobs_url,
        &roles,
        job_settings,
        ops::auto_migrate(app.store.backend_kind()),
    )
    .map_err(|e| fail(&e))?;
    if !roles.http {
        // No listener: the process waits to be told to stop, then drains.
        eprintln!(
            "obop is running with the roles {} (no HTTP server)",
            roles.describe()
        );
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        rt.block_on(told_to_stop());
        if let Some(r) = host.shutdown() {
            report_shutdown(&r);
        }
        return Ok(());
    }
    // With `sign` installed and no OBOP_PUBLIC_URL the signer page may refuse every post behind
    // a TLS proxy (docs/ISSUES.md O29).
    if let Some(note) = app
        .dispatcher
        .sign_service()
        .and_then(|s| s.start_up_note())
    {
        eprintln!("{note}");
    }
    let auth = authenticator(&app, o);
    // No code where the routes are off (`--dev-auth`, or a set-up that could not be turned on).
    if auth.setup().is_some() {
        announce_setup(&Auth::new(app.store.backend()));
    }
    // The agent tokens of accounts bound to Microsoft end within 90 days (N18); a binding made by
    // an older build left them without an end. A store that refuses this stops the start, as a
    // token that should end is not left working on a guess.
    if !o.dev_auth {
        let n = Auth::new(app.store.backend())
            .end_agent_tokens_of_bound_accounts()
            .map_err(|e| fail(&format!("cannot read the agent tokens: {e}")))?;
        if n > 0 {
            eprintln!(
                "{n} agent token(s) of accounts bound to Microsoft now end within 90 days (N18)"
            );
        }
    }
    let state = obop_http::HttpState::from_env(app.dispatcher.clone(), auth);
    // The connectors first: a tree's upstream service calls out through their egress gates (D102
    // Decision 18), and `set_route_trees` takes them from here.
    state.set_connectors(app.connectors.clone());
    // The route trees a build declared (D102 R1): a mistake in one stops the start.
    let trees = app.route_trees();
    if !trees.is_empty() {
        let n = trees.len();
        state
            .set_route_trees(trees)
            .map_err(|e| fail(&format!("error: {e}")))?;
        eprintln!(
            "module route trees: {n} (under {})",
            state.route_tree_paths().join(" ")
        );
    }
    state.set_payments(app.payments.clone());
    match obop_blob_gdrive::DriveBrowser::from_env() {
        Ok(env) => {
            let from_env = env.is_some();
            state.set_drive(std::sync::Arc::new(drive_source::Source::new(
                app.connectors.clone(),
                env,
            )));
            if from_env {
                eprintln!("Google Drive browser: on (OBOP_GDRIVE_BROWSE_REFRESH_TOKEN is set)");
            }
        }
        Err(e) => return Err(fail(&format!("error: {e}"))),
    }
    state.set_trust_proxy(o.trust_proxy);
    // The open routes a build declared (D102 R4, Q148): say which are not limited, and which have a
    // limit that cannot count, because the server does not run behind a proxy it trusts or has no
    // secret key from the environment.
    for line in state.open_routes().iter().filter_map(|o| o.start_line()) {
        eprintln!("{line}");
    }
    // The counts of the routes (D102 Decision 17: 28 days after their day, and the count of an
    // address of an open limit after its day) are removed: at start, then every hour.
    if state.sweep_route_counters().is_some() {
        let state = state.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
                state.sweep_route_counters();
            }
        });
    }
    state.set_back_office_path(if o.public_site { &o.admin_prefix } else { "/" });
    state.set_default_language(default_language);
    if let Some(l) = default_language {
        eprintln!(
            "default language of the sign-in screens: {l} (OBOP_DEFAULT_LANGUAGE){}",
            if static_dir.is_some() {
                ""
            } else {
                "; no --static directory, so no back office is served here"
            }
        );
    }
    // /metrics is closed unless OBOP_METRICS_TOKEN is set or the server listens on loopback (D67).
    let metrics =
        obop_http::ops::MetricsAccess::from_env(is_loopback(addr)).map_err(|e| fail(&e))?;
    eprintln!(
        "/metrics: {}",
        match &metrics {
            obop_http::ops::MetricsAccess::Disabled => "off (set OBOP_METRICS_TOKEN to open it)",
            obop_http::ops::MetricsAccess::Loopback => "open to direct loopback callers",
            obop_http::ops::MetricsAccess::Token(_) =>
                "open with the bearer token OBOP_METRICS_TOKEN",
        }
    );
    state.set_metrics_access(metrics);
    // On PostgreSQL the WAL archiver's lag and failures are metrics too (D73).
    if app.store.backend_kind() == "postgres" {
        let url = o.db.clone().unwrap_or_else(|| "sqlite://obop.db".into());
        state.set_server_info(Arc::new(obop_ops::pgadmin::Reconnecting::new(&url)));
    }
    app.connectors.start();
    app.mail.start();
    if std::env::var("OBOP_AUTO_UPDATE").as_deref() == Ok("1") {
        let updater = app.updater.clone();
        std::thread::spawn(move || {
            // Let the server come up and pass its health checks first.
            std::thread::sleep(std::time::Duration::from_secs(300));
            loop {
                if let Err(e) = updater.auto_update() {
                    eprintln!("automatic update: {e}");
                }
                std::thread::sleep(std::time::Duration::from_secs(86400));
            }
        });
    }
    // A private trip keeps no route (docs/spec/mobile.md 5.6): those stored before that rule lose
    // it, once per database (recorded in the migration ledger as `mileage/0001`, U81).
    match mileage::drop_private_routes_once(&app.store) {
        Ok(None | Some(0)) => {}
        Ok(Some(n)) => eprintln!("mileage: removed the route of {n} private trips"),
        Err(e) => eprintln!("mileage: the routes of private trips were not removed: {e}"),
    }
    // Scheduled backups with an off-host copy and retention, when OBOP_BACKUP_SCHEDULE is set.
    // The module pool it needs is opened only when a schedule is set.
    let scheduled_modules = if scheduler.is_some() {
        o.build
            .module_backup(app.store.backend_kind(), Some(&*app.store.backend()))
            .map_err(|e| fail(&format!("error: {e}")))?
    } else {
        None
    };
    backup_cli::start_scheduler(
        scheduler,
        app.store.backend(),
        app.store.blobs(),
        scheduled_modules,
    );
    // The indexes the models want, at start and every 30 s, when OBOP_INDEX_BUILD=on (default
    // off). A role that does not own the records table is told `needs_owner` and the worker ends.
    if index_build {
        let d = app.dispatcher.clone();
        obop_ops::indexes::spawn_worker(
            app.store.backend(),
            std::sync::Arc::new(move || d.desired_indexes()),
        );
    }
    // Uploads that no record ever claimed, and bytes without metadata, are removed after a day.
    let blobs = app.store.blobs();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
            if let Err(e) = blobs.gc(24 * 3600) {
                eprintln!("blob housekeeping: {e}");
            }
        }
    });
    let router = if o.public_site {
        if !obop_http::public::admin_prefix_ok(&o.admin_prefix) {
            return Err(fail(&format!(
                "--admin-prefix {:?} must be one path segment such as /admin (lowercase letters, digits, - and _)",
                o.admin_prefix
            )));
        }
        // The browser comes back from Microsoft to the back office, which is not at `/` here.
        state.set_sso_return_prefix(&o.admin_prefix);
        let site = Arc::new(
            obop_site::Site::new(
                obop_commands::PublicApi::new(app.dispatcher.clone(), app.store.clone()),
                obop_site::Config {
                    admin_prefix: Some(o.admin_prefix.clone()),
                    ..obop_site::Config::from_env()
                },
            )
            .with_payments(app.payments.clone()),
        );
        if !site.has_public_models() {
            eprintln!(
                "the public site is on but no public content is installed yet: obop modules install-from website, install-from ecommerce, then obop site seed"
            );
        }
        eprintln!(
            "public site at http://{addr}/ ; backoffice at http://{addr}{}/",
            o.admin_prefix
        );
        obop_http::public::router(
            state,
            static_dir,
            site,
            obop_http::public::PublicConfig {
                admin_prefix: o.admin_prefix.clone(),
                trust_proxy: o.trust_proxy,
            },
        )
    } else {
        obop_http::router(state, static_dir)
    };
    eprintln!(
        "obop listening on http://{addr}{}",
        if o.dev_auth {
            " (dev tokens: dev-admin, dev-agent, dev-sales)"
        } else {
            ""
        }
    );
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    if !host.has_runner() {
        return rt
            .block_on(obop_http::serve(addr, router))
            .map_err(|e| fail(&format!("error: {e}")));
    }
    // With a runner the process stops in order (D100, Decision 9): on SIGTERM the workers stop
    // claiming and finish their jobs or give the leases back, while the server keeps answering;
    // only then does the process end.
    let host = Arc::new(host);
    let result = rt.block_on(async {
        let server = obop_http::serve(addr, router);
        tokio::pin!(server);
        tokio::select! {
            r = &mut server => r,
            () = async {
                told_to_stop().await;
                eprintln!("obop: told to stop; draining the job runner");
                let h = host.clone();
                if let Ok(Some(r)) = tokio::task::spawn_blocking(move || h.shutdown()).await {
                    report_shutdown(&r);
                }
            } => Ok(()),
        }
    });
    // What is being answered finishes: the runtime waits for its own blocking threads when it
    // ends, and this for the commands that have a thread of their own.
    drop(rt);
    obop_http::apart::wait_until_done();
    result.map_err(|e| fail(&format!("error: {e}")))
}
