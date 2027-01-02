use super::{Arc, Auth, Exit, ExitCode, Opts, csv, fail, is_loopback, ops};

/// Build the provisioner named on the command line. Sliplane settings come from the
/// environment so no secret appears in the process list.
pub(crate) fn make_provisioner(
    kind: &str,
    instance_static: Option<&str>,
) -> Result<Arc<dyn obop_platform::provision::Provisioner>, String> {
    use obop_platform::{provision, sliplane};
    let env = |k: &str| std::env::var(k).map_err(|_| format!("{k} is not set"));
    match kind {
        "fake" => {
            let f = provision::Fake::default();
            // Knobs for the end-to-end tests: a slow upgrade shows its progress, a failing one
            // shows the rollback.
            if let Some(ms) = std::env::var("OBOP_FAKE_UPGRADE_DELAY_MS")
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
            {
                *f.upgrade_delay.lock().unwrap() = std::time::Duration::from_millis(ms);
            }
            if let Ok(img) = std::env::var("OBOP_FAKE_UPGRADE_FAIL_IMAGE") {
                *f.upgrade_fail_image.lock().unwrap() = Some(img);
            }
            Ok(Arc::new(f))
        }
        "local" => {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let dir = std::env::var("OBOP_DATA_DIR").unwrap_or_else(|_| "obop-instances".into());
            let mut local =
                provision::Local::new(exe, dir.into(), instance_static.map(String::from));
            let (root, schedule) = backup_policy()?;
            if let Some(root) = root {
                local = local.with_backups(root.into(), schedule);
            }
            Ok(Arc::new(local))
        }
        "sliplane" => {
            let image = if std::env::var("OBOP_USE_CONTROL_IMAGE").as_deref() == Ok("1") {
                let tag = option_env!("OBOP_IMAGE_COMMIT")
                    .ok_or("OBOP_USE_CONTROL_IMAGE requires a build with a full commit tag")?;
                Ok(format!("ghcr.io/spacecorps/obop:{tag}"))
            } else {
                std::env::var("OBOP_IMAGE")
            };
            let source = match (image, std::env::var("OBOP_REPO")) {
                (Ok(i), _) => sliplane::Source::Image(i),
                (_, Ok(url)) => sliplane::Source::Repo {
                    url,
                    branch: std::env::var("OBOP_BRANCH").unwrap_or_else(|_| "main".into()),
                },
                _ => return Err("set OBOP_IMAGE or OBOP_REPO".into()),
            };
            let (backup_dir, backup_schedule) = backup_policy()?;
            let cfg = sliplane::Config {
                account: env("SLIPLANE_ACCOUNT")?,
                project_id: env("OBOP_SLIPLANE_PROJECT")?,
                server_id: env("OBOP_SLIPLANE_SERVER")?,
                source,
                marketplace_url: std::env::var("OBOP_MARKETPLACE_URL").ok(),
                backup_dir,
                backup_schedule,
                poll: sliplane::Config::DEFAULT_POLL,
                timeout: sliplane::Config::DEFAULT_TIMEOUT,
                check_reachable: true,
                // A private image needs a registry credential made with `sliplane credentials`.
                registry_credential: std::env::var("OBOP_REGISTRY_CREDENTIAL")
                    .ok()
                    .filter(|c| !c.trim().is_empty()),
                settle: std::time::Duration::from_secs(
                    std::env::var("OBOP_UPGRADE_SETTLE_SECS")
                        .ok()
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(30),
                ),
                instance_domain: std::env::var("OBOP_INSTANCE_DOMAIN")
                    .ok()
                    .filter(|d| !d.trim().is_empty()),
                other_services: std::env::var("OBOP_SLIPLANE_OTHER_SERVICES")
                    .unwrap_or_default()
                    .split(',')
                    .map(|id| id.trim().to_string())
                    .filter(|id| !id.is_empty())
                    .collect(),
            };
            let cell = sliplane::PgCell {
                admin_url: env("OBOP_CELL_ADMIN_URL")?,
                instance_host: std::env::var("OBOP_CELL_INSTANCE_HOST").ok(),
            };
            Ok(Arc::new(sliplane::Sliplane::new(
                cfg,
                Arc::new(sliplane::Cli),
                Arc::new(cell),
            )))
        }
        other => Err(format!("unknown provisioner {other}")),
    }
}

fn backup_policy() -> Result<(Option<String>, String), String> {
    let backup_dir = std::env::var("OBOP_INSTANCE_BACKUP_DIR")
        .ok()
        .filter(|d| !d.trim().is_empty());
    let backup_schedule = instance_schedule(
        backup_dir.as_deref(),
        std::env::var("OBOP_INSTANCE_BACKUP_SCHEDULE")
            .ok()
            .as_deref(),
    )?;
    Ok((backup_dir, backup_schedule))
}

fn instance_schedule(dir: Option<&str>, setting: Option<&str>) -> Result<String, String> {
    let every = setting
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(if dir.is_some() { "24h" } else { "off" });
    if every != "off" {
        if dir.is_none() {
            return Err("OBOP_INSTANCE_BACKUP_SCHEDULE needs OBOP_INSTANCE_BACKUP_DIR on persistent storage".into());
        }
        crate::backup_cli::parse_every(every)
            .map_err(|why| format!("OBOP_INSTANCE_BACKUP_SCHEDULE: {why}"))?;
    }
    Ok(every.to_owned())
}

#[test]
fn managed_backups_need_storage_and_have_an_independent_timer() {
    let dir = Some("/persistent/backups");
    assert_eq!(instance_schedule(dir, None).unwrap(), "24h");
    assert_eq!(instance_schedule(None, None).unwrap(), "off");
    assert_eq!(instance_schedule(dir, Some("off")).unwrap(), "off");
    assert_eq!(instance_schedule(dir, Some(" 90m ")).unwrap(), "90m");
    assert!(instance_schedule(dir, Some("1s")).is_err());
    assert!(instance_schedule(None, Some("12h")).is_err());
}

pub(super) fn platform_serve(
    o: &Opts,
    addr: Option<&str>,
    static_dir: Option<&str>,
    provisioner: Option<&str>,
    instance_static: Option<&str>,
) -> Exit {
    let addr = addr.unwrap_or("127.0.0.1:8090");
    let url =
        o.db.clone()
            .unwrap_or_else(|| "sqlite://obop-platform.db".into());
    let backend =
        obop_storage::open(&url).map_err(|e| fail(&format!("cannot open database: {e}")))?;
    ops::guard_database(&backend, &url)?;
    let prov =
        make_provisioner(provisioner.unwrap_or("local"), instance_static).map_err(|e| fail(&e))?;
    let auth = Arc::new(Auth::new(backend.clone()));
    let platform = obop_platform::Platform::new(auth.clone(), backend.clone(), prov);
    // The address of a client (for the limit on sign-ups) is the one the proxy in front of this
    // process names, when the operator says there is one. Set before the start lines are
    // printed, which say what the limit counts.
    platform.set_trust_proxy(o.trust_proxy);
    // Stripe and the llmproxy (D110): both optional, a half-given setting stops the start, and
    // so does an AI proxy without Stripe on an address other than this machine's. This also sets
    // the address instances are told to reach this control plane at (OBOP_CONTROL_URL, else
    // OBOP_PUBLIC_URL; their update token and OBOP_UPDATE_URL, D63), before the timer that
    // recovers half-made instances starts: its first pass already needs it.
    platform.configure_from_env(addr).map_err(|e| fail(&e))?;
    // The public forum (/community) and status page (/status), with their background checker.
    // `OBOP_COMMUNITY=0` leaves both out: a forum is an open sign-up of its own to moderate, and
    // the status page names the instances that do not answer (OR-53).
    let community = if community_on(std::env::var("OBOP_COMMUNITY").ok().as_deref()) {
        let community = obop_community::Community::open(
            obop_community::Config::from_env(),
            auth,
            backend.clone(),
        )
        .map_err(|e| fail(&format!("cannot open the community data: {e}")))?;
        let interval = std::env::var("OBOP_STATUS_INTERVAL_SECS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(60)
            .max(5);
        community.spawn_checker(
            status_probes(
                backend,
                addr,
                static_dir.is_some(),
                provisioner.unwrap_or("local"),
            ),
            std::time::Duration::from_secs(interval),
        );
        obop_http::community::router(community, o.trust_proxy)
    } else {
        eprintln!("platform: the forum and the status page are off (OBOP_COMMUNITY=0)");
        obop_http::community::off()
    };
    // /metrics of the control plane: the same rule as an instance (I6, D67).
    let metrics =
        obop_http::ops::MetricsAccess::from_env(is_loopback(addr)).map_err(|e| fail(&e))?;
    let router = obop_http::platform_router_with_site_policy(
        Arc::new(obop_platform::Api(platform)),
        static_dir,
        metrics,
        community,
        retired_site_routes(std::env::var("OBOP_SITE_RETIRED_REDIRECTS").ok().as_deref()),
    );
    eprintln!("obop platform listening on http://{addr}");
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    rt.block_on(obop_http::serve(addr, router))
        .map_err(|e| fail(&format!("error: {e}")))
}

/// Only an explicit operator opt-in enables public marketing retirement redirects.
pub(crate) fn retired_site_routes(setting: Option<&str>) -> bool {
    setting == Some("1")
}

/// Whether `platform serve` runs the forum and the status page: yes unless `OBOP_COMMUNITY` is
/// `0`, `off`, `false` or `no` (any case). Anything else, and not set, leaves them on, as before.
pub(crate) fn community_on(setting: Option<&str>) -> bool {
    !setting.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

/// The status page's checks for `platform serve`: website (only when a static site is served),
/// control plane API, community, provisioning, the cell database (only when
/// `OBOP_CELL_ADMIN_URL` is set) and the customer instances.
fn status_probes(
    backend: Arc<dyn obop_storage::Backend>,
    addr: &str,
    has_static: bool,
    provisioner: &str,
) -> Vec<obop_community::status::Probe> {
    use obop_community::status::{self as st, UreqHttp};
    let mut probes = vec![
        st::probe_storage("api", backend.clone(), "status_probe_api"),
        st::probe_storage("community", backend.clone(), "community_probe"),
        st::probe_provisioning(provisioner.into(), Arc::new(st::sliplane_version)),
        st::probe_instances(backend, Arc::new(UreqHttp { hardened: true })),
    ];
    if has_static && let Some(port) = addr.rsplit(':').next().filter(|p| p.parse::<u16>().is_ok()) {
        probes.push(st::probe_website(
            format!("http://127.0.0.1:{port}/"),
            Arc::new(UreqHttp { hardened: false }),
        ));
    }
    if let Ok(url) = std::env::var("OBOP_CELL_ADMIN_URL") {
        probes.push(st::probe_celldb(url));
    }
    probes
}

/// Arguments of `obop status incident ...`.
pub(super) struct IncidentArgs<'a> {
    pub(super) id: Option<&'a str>,
    pub(super) title: Option<&'a str>,
    pub(super) impact: Option<&'a str>,
    pub(super) status: Option<&'a str>,
    pub(super) components: Option<&'a str>,
    pub(super) message: Option<&'a str>,
}

/// `obop status incident create|update|resolve|list`: manage status-page incidents from the
/// command line, directly in the control plane's database.
pub(super) fn status_incident(o: &Opts, verb: &str, a: &IncidentArgs) -> Exit {
    use obop_community::status::{Impact, IncStatus, Status};
    let url =
        o.db.clone()
            .unwrap_or_else(|| "sqlite://obop-platform.db".into());
    let backend =
        obop_storage::open(&url).map_err(|e| fail(&format!("cannot open database: {e}")))?;
    let st = Status::open(backend).map_err(|e| fail(&format!("cannot read status data: {e}")))?;
    let now = obop_community::util::now();
    let bad = |what: &str, v: &str| fail(&format!("invalid {what}: {v}"));
    let impact = match a.impact {
        Some(i) => {
            Some(Impact::parse(i).ok_or_else(|| bad("impact (none|minor|major|critical)", i))?)
        }
        None => None,
    };
    let status = match a.status {
        Some(s) => Some(
            IncStatus::parse(s)
                .ok_or_else(|| bad("status (investigating|identified|monitoring|resolved)", s))?,
        ),
        None => None,
    };
    let need_id = || -> Result<u64, ExitCode> {
        a.id.and_then(|i| i.parse().ok())
            .ok_or_else(|| fail("an incident id is required"))
    };
    let msg = a.message.unwrap_or("");
    match verb {
        "create" => {
            let title = a.title.ok_or_else(|| fail("--title is required"))?;
            let id = st
                .create_incident(
                    title,
                    impact.unwrap_or(Impact::Minor),
                    status.unwrap_or(IncStatus::Investigating),
                    &csv(a.components),
                    msg,
                    now,
                )
                .map_err(|e| fail(&format!("error: {e}")))?;
            println!("incident {id} created");
        }
        "update" => {
            let id = need_id()?;
            st.update_incident(id, status, impact, msg, now)
                .map_err(|e| fail(&format!("error: {e}")))?;
            println!("incident {id} updated");
        }
        "resolve" => {
            let id = need_id()?;
            st.resolve_incident(id, if msg.is_empty() { "Resolved." } else { msg }, now)
                .map_err(|e| fail(&format!("error: {e}")))?;
            println!("incident {id} resolved");
        }
        _ => {
            for i in st.incidents() {
                println!(
                    "{}\t{}\t{}\t{}\t{}",
                    i.id,
                    i.status.code(),
                    i.impact.code(),
                    i.components.join(","),
                    i.title
                );
            }
        }
    }
    Ok(())
}
