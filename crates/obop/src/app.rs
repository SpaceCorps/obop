//! Composition root: the linked first-party modules, one dispatcher and one store.

use crate::build::{Build, BuildError};
use obop_commands::{Authenticator, Dispatcher, Principal, Store};
use obop_connectors::{Config as ConnectorConfig, Runtime as Connectors, SecretBox};
use obop_native::{Ctx, NativeModule};
use obop_pkg::{Bundled, Chain, Http, Installer, Marketplace};
use obop_registry::Module;
use std::sync::Arc;

pub struct App {
    pub modules: Vec<Module>,
    pub dispatcher: Arc<Dispatcher>,
    pub store: Store,
    pub installer: Arc<Installer>,
    /// Updating the instance itself (D63).
    pub updater: Arc<obop_update::Updater>,
    pub market: Arc<dyn Marketplace>,
    /// The connectors engines (D54): egress policy, webhooks, OAuth, retention.
    pub connectors: Arc<Connectors>,
    /// Payments for the web shop (D62): bank transfer, Stripe Checkout, the local demo.
    pub payments: Arc<obop_payments::Payments>,
    /// Outbound mail (docs/spec/mail.md): servers, templates, the queue and its worker.
    pub mail: Arc<obop_mail::Mail>,
    /// The job store behind the `schedule`, `queue` and `job` commands (D100). `obop serve`
    /// attaches one (`jobs_host::start`) when the job schema is installed; until then the commands
    /// answer that the store is not started.
    pub jobs: Arc<obop_jobs_module::Jobs>,
    /// The in-app agent (D110): its model and settings; `obop_agent::Agent::set_llm` swaps the
    /// model (tests).
    pub agent: Arc<obop_agent::Agent>,
    /// Installed modules that could not be loaded at start, with the reason. The registry is
    /// incomplete while there are any, so a command that drops what the registry no longer wants
    /// (`obop storage index prune`) refuses to run.
    pub load_failures: Vec<(String, String)>,
    /// The native modules of the build that are on, for their demo data.
    native: Vec<Arc<dyn NativeModule>>,
    /// The job handlers and schedules of the native modules that are on (D100 Decision 12), which
    /// `jobs_host` gives the runner and declares.
    pub(crate) native_jobs: Vec<crate::build::NativeJobs>,
    /// The SQL handles of the modules that declare SQL (D99, S1); empty in an inspected app.
    sql: std::collections::BTreeMap<String, obop_native::ModuleSql>,
    /// The module route trees a build declared (D102 R1), served by `obop serve` once checked.
    route_trees: std::sync::Mutex<Vec<obop_http::routes::RouteTree>>,
}

/// Keep a tree's prefix from every model and make its pass-through targets known (D102 R1, R3).
fn declare_tree(d: &Dispatcher, tree: &obop_http::routes::RouteTree) -> Result<(), String> {
    if d.has_model(&tree.prefix) {
        return Err(format!(
            "route tree {:?}: a model has this name, so the model route would never be reached for it",
            tree.prefix
        ));
    }
    d.reserve_model_names(std::slice::from_ref(&tree.prefix));
    // The routes an upstream service can answer (D102 R3): known in every process of the build,
    // so `route_owner.set` can flip one from the command line as well as from the server.
    d.add_route_targets(obop_http::routes::targets_of(tree));
    // Every route, so `route_owner.status` (`obop routes status`) lists them from any process.
    d.add_route_facts(obop_http::routes::facts_of(tree));
    Ok(())
}

/// Where a module's jobs handle finds the job store: the one the host attaches to the jobs module
/// (D100 Decision 12), asked at each call.
fn job_source(jobs: &Arc<obop_jobs_module::Jobs>) -> obop_jobs::StoreSource {
    let jobs = jobs.clone();
    Arc::new(move || jobs.current())
}

/// The bundled catalog, plus a remote one when `OBOP_MARKETPLACE_URL` is set.
fn marketplace() -> Arc<dyn Marketplace> {
    let mut sources: Vec<Box<dyn Marketplace>> = vec![Box::new(Bundled)];
    if let Ok(url) = std::env::var("OBOP_MARKETPLACE_URL") {
        sources.push(Box::new(Http::new(&url)));
    }
    Arc::new(Chain(sources))
}

impl App {
    /// An app over an in-memory store (tests, `modules check`) of the stock build. Not a
    /// `Default`: it builds a whole dispatcher and may end the process on a key-ring error.
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self::with_store(Store::new())
    }

    /// The stock build over `store`. Ends the process with status 2 on a key-ring or secret-box
    /// error, as the command line does; [`App::with_build`] returns the error instead.
    pub fn with_store(store: Store) -> Self {
        Self::with_build(store, &Build::stock()).unwrap_or_else(|e| {
            eprintln!("error: {e}");
            std::process::exit(2);
        })
    }

    /// An app over `store` with the native modules of `build` registered after the built-in
    /// ones and before the installer of packages (D98 C2). Nothing is global: another app made in
    /// the same process from another build shares nothing with this one.
    ///
    /// A module that declares SQL (D99) needs a PostgreSQL database and the module login role:
    /// this refuses a SQLite or memory store with the module's name, opens the module SQL pool and
    /// checks its roles before any module is registered.
    pub fn with_build(store: Store, build: &Build) -> Result<Self, BuildError> {
        build.check()?;
        let sql = build.open_module_sql(&store)?;
        Self::assemble(store, build, sql, None)
    }

    /// The stock build over `store` with `ring` in place of the key ring that the environment and
    /// the database name. For tests of what depends on where the server's secret key comes from: a
    /// test cannot set `OBOP_SECRET_KEY` for itself.
    #[cfg(test)]
    pub(crate) fn with_key_ring(store: Store, ring: obop_keys::KeyRing) -> Self {
        Self::assemble(store, &Build::stock(), Default::default(), Some(ring))
            .expect("the stock build over a test store")
    }

    /// An app over an in-memory store that is only looked at: `modules check`, `modules labels`,
    /// `openapi`. It opens no database, so a module that declares SQL is not refused and finds no
    /// handle in its context; the registry it describes is the same.
    pub(crate) fn inspect(build: &Build) -> Result<Self, BuildError> {
        build.check()?;
        Self::assemble(Store::new(), build, std::collections::BTreeMap::new(), None)
    }

    fn assemble(
        store: Store,
        build: &Build,
        sql: std::collections::BTreeMap<String, obop_native::ModuleSql>,
        ring: Option<obop_keys::KeyRing>,
    ) -> Result<Self, BuildError> {
        let d = Arc::new(Dispatcher::new());
        // Several server processes may share one database (B1): the write lock, proposed plans,
        // sessions and rate limits go through the storage backend.
        let ring = match ring {
            Some(r) => r,
            None => obop_keys::KeyRing::for_backend(&store.backend())
                .map_err(|e| BuildError::new(e.to_string()))?,
        };
        d.set_shared(store.backend(), ring);
        base::register(&d, &store);
        product::register(&d, &store);
        crm::register(&d, &store);
        sales::register(&d, &store);
        invoicing::register(&d, &store);
        mileage::register(&d, &store);
        let secrets =
            SecretBox::open_for(&store.backend()).map_err(|e| BuildError::new(e.to_string()))?;
        // The providers a build adds join the catalogue here, before any module is bound to the
        // runtime (D101 N1): the connectors module offers them and native modules get this runtime
        // in `Ctx::connectors`. A provider that breaks a rule refuses the build, by name.
        let connectors = if build.providers().is_empty() {
            Connectors::new(
                store.backend(),
                d.clone(),
                secrets,
                ConnectorConfig::from_env(),
            )
        } else {
            Connectors::with_extra_providers(
                store.backend(),
                d.clone(),
                secrets,
                ConnectorConfig::from_env(),
                build.providers().to_vec(),
            )
            .map_err(|e| BuildError::new(format!("a provider of the build: {e}")))?
        };
        ::connectors::register(&d, &store, &connectors);
        let mail = obop_mail::Mail::new(connectors.clone(), obop_mail::Config::from_env());
        mail.register(&d, &store);
        let jobs = obop_jobs_module::Jobs::new();
        obop_jobs_module::register(&d, &store, &jobs);
        let agent = obop_agent::Agent::from_env();
        obop_agent::register(&d, &store, &agent);
        crate::sie::command::register(&d, &store);
        crate::vat::register(&d, &store);
        crate::invoice_posting::register(&d, &store);
        crate::invoice_credit::register(&d, &store);
        crate::time_billing::register(&d, &store);
        crate::bank_matching::register(&d, &store);
        crate::stock_count::register(&d, &store);
        crate::expense_policy::register(&d, &store);
        crate::pos_cash::register(&d, &store);
        // The shop's payments reuse the connectors' hardened egress client and read the Stripe
        // keys from the instance's own sealed `stripe` connection.
        let payments = obop_payments::Payments::new(
            store.backend(),
            d.clone(),
            connectors.client.clone(),
            Arc::new(obop_payments::ConnectionKeys(connectors.clone())),
            obop_payments::Config::from_env(),
        );
        payments.install();
        // The module record lists the providers the runtime has, as the commands that
        // `::connectors::register` bound offer them (the same list for the stock build).
        let mut connectors_module = ::connectors::module();
        ::connectors::meta::offer_providers(&mut connectors_module, connectors.providers());
        let mut modules = vec![
            base::module(),
            product::module(),
            crm::module(),
            sales::module(),
            invoicing::module(),
            mileage::module(),
            connectors_module,
            obop_mail::module(),
            obop_jobs_module::module(),
            obop_agent::module(),
            obop_pkg::admin_module(),
        ];
        // The native modules of a customer build: after the built-in ones and before the
        // installer, so that its clash and dependency checks cover them (D98 Decision 4).
        let ctx = Ctx::new(d.clone(), store.clone(), connectors.clone());
        let registered = build.register_native(&ctx, &mut modules, &sql, &job_source(&jobs))?;
        // A module that is off keeps its data, its unique indexes and its names: the prune command
        // does not offer the indexes, and no package may take the id or a model name.
        for m in &registered.off {
            for model in &m.models {
                d.keep_indexes_of(model);
            }
        }
        // The route trees of the build (D102 R1, R3), declared before the installer so that no
        // package takes a tree's prefix as a model name. `obop serve` checks them in full. The
        // tree of a module that is off is not served, and its prefix stays kept.
        build.check_tree_owners(&modules, &registered.off)?;
        let (route_trees, kept_prefixes) = build.trees_by_state(&registered.off);
        for tree in &route_trees {
            declare_tree(&d, tree).map_err(BuildError::new)?;
        }
        for prefix in &kept_prefixes {
            if d.has_model(prefix) {
                return Err(BuildError::new(format!(
                    "route tree {prefix:?}: a model has this name, so the model route would never be reached for it"
                )));
            }
        }
        d.reserve_model_names(&kept_prefixes);
        let market = marketplace();
        let installer = Installer::new_reserving(
            store.clone(),
            &d,
            modules.clone(),
            market.clone(),
            &registered.off,
        );
        obop_pkg::register_admin(&d, &installer);
        let load_failures = installer.load_installed();
        for (id, why) in &load_failures {
            eprintln!("could not load installed module {id}: {why}");
        }
        // Updating the instance from inside it (D63): the release feed, the compatibility of the
        // installed modules, and the request to the control plane.
        let ring = d.shared_parts().map(|(_, ring)| ring).unwrap_or_default();
        let updater = obop_update::Updater::new(
            store.backend(),
            installer.clone(),
            ring,
            obop_update::Config::from_env(),
        );
        obop_update::register(&d, &updater);
        // A module installed through another server process on this database appears here too.
        let syncing = installer.clone();
        d.set_sync_hook(Box::new(move || syncing.sync_modules()));
        Ok(Self {
            modules,
            dispatcher: d,
            store,
            installer,
            updater,
            market,
            connectors,
            payments,
            mail,
            jobs,
            agent,
            load_failures,
            native: registered.on,
            native_jobs: registered.jobs,
            sql,
            route_trees: std::sync::Mutex::new(route_trees),
        })
    }

    /// Declare the routes a module serves under a prefix it owns (D102 R1, Decision 12). The
    /// prefix is kept from every model at once, so no package installed later can take it; the
    /// tree is checked in full, against the commands and groups of this app, when the server
    /// starts (`HttpState::set_route_trees`), and a mistake there stops the start.
    ///
    /// A customer's build declares its trees with `Build::route_tree`, which comes here for each
    /// one when the app is made; this method is for a tree an app is given later (tests).
    pub fn declare_route_tree(&self, tree: obop_http::routes::RouteTree) -> Result<(), String> {
        declare_tree(&self.dispatcher, &tree)?;
        self.route_trees
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(tree);
        Ok(())
    }

    /// The route trees declared so far.
    pub fn route_trees(&self) -> Vec<obop_http::routes::RouteTree> {
        self.route_trees
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Fake demo records so every surface has something to show. Does nothing if the database
    /// already holds parties, so restarting never duplicates data. The native modules of the
    /// build seed after the built-in ones, under the same rule.
    pub fn seed_demo(&self) {
        if self.store.count("party") > 0 {
            return;
        }
        let party = base::seed(&self.store);
        product::seed(&self.store);
        crm::seed(&self.store);
        let order = sales::seed(&self.store, &party);
        invoicing::seed(&self.store, &order);
        if !self.native.is_empty() {
            let ctx = Ctx::new(
                self.dispatcher.clone(),
                self.store.clone(),
                self.connectors.clone(),
            );
            for m in &self.native {
                // Each module is seeded with its own context, as it was registered with.
                let own = Ctx::new(
                    ctx.dispatcher.clone(),
                    ctx.store.clone(),
                    ctx.connectors.clone(),
                )
                .with_sql(self.sql.get(&m.module().id).cloned())
                .with_jobs(Some(obop_jobs::ModuleJobs::new(
                    &m.module().id,
                    job_source(&self.jobs),
                )));
                m.seed_demo(&own);
            }
        }
        // The seeds write straight to the store, so number what has a sequence field (SO-00001).
        let _ = self.dispatcher.backfill_sequences(&self.store, None, None);
    }
}

/// The fixed groups that every stock dev-admin and dev-agent hold: covers the built-in modules.
const DEV_GROUPS: &[&str] = &[
    "base.user",
    "privacy.officer",
    "product.user",
    "product.manager",
    "product.cost_viewer",
    "crm.user",
    "sales.user",
    "invoicing.user",
    "invoicing.manager",
    "connectors.user",
    "connectors.admin",
    "jobs.admin",
    "mileage.driver",
    "mileage.reviewer",
    "mileage.admin",
    "api.import_map_read",
];

/// The groups of `dev-admin` and `dev-agent`: the fixed built-in groups plus the own-namespace
/// groups of installed packages and customer modules, read from the dispatcher at call time.
/// A group is in a module's own namespace when it starts with `{module_id}.`, so a group of
/// another module that such a module uses (`platform.admin`, for example) is not granted.
/// Nor is the write group of a read-only model (D103): only the account that holds it by name
/// writes there.
fn dev_groups(dispatcher: &Dispatcher, modules: &[String]) -> Vec<String> {
    let mut g: Vec<String> = DEV_GROUPS.iter().map(|s| s.to_string()).collect();
    if modules.is_empty() {
        return g;
    }
    let mut extra = std::collections::BTreeSet::new();
    for name in dispatcher.model_names() {
        let Some(owner) = dispatcher.model_owner(&name) else {
            continue;
        };
        if !modules.contains(&owner) {
            continue;
        }
        let Some(d) = dispatcher.model_def(&name) else {
            continue;
        };
        let own = format!("{owner}.");
        let held_by_name = d.ext.read_only.then_some(d.write_group);
        extra.extend(
            [d.read_group, d.write_group]
                .into_iter()
                .chain(d.fields.iter().map(|f| f.permission_group))
                .chain(d.commands.iter().map(|c| c.permission_group))
                .chain(d.access.iter().flat_map(|a| a.see_all.iter().copied()))
                .filter(|x| x.starts_with(&own) && Some(*x) != held_by_name)
                .map(String::from),
        );
    }
    for x in extra {
        if !g.contains(&x) {
            g.push(x);
        }
    }
    g
}

/// Build a dev principal for a given token, as `--dev-auth` resolves it for this app.
/// Returns `None` for unknown tokens.
#[cfg(test)]
pub(crate) fn dev_principal(token: &str, app: &App) -> Option<Principal> {
    DevAuth::new(app).resolve(token)
}

/// `--dev-auth`: the development principals, selected by bearer token. Test values only: the
/// server binds to localhost and real authentication (D33) replaces this before any non-local
/// use. Loopback only.
/// `dev-admin` and `dev-agent` hold [`dev_groups`], read from the registry at every `resolve`,
/// so a package installed through the REST or MCP surface while the server runs is picked up
/// immediately. A CLI install in another process still needs a restart. `dev-sales` keeps a
/// fixed list (tests rely on its limited groups).
pub(crate) struct DevAuth {
    /// The registry and the installer the package groups are read from; `None` holds the fixed
    /// groups only.
    registry: Option<(Arc<Dispatcher>, Arc<Installer>)>,
    /// The ids of the build's modules of origin customer (D98), fixed at start.
    customer: Vec<String>,
}

impl DevAuth {
    pub fn new(app: &App) -> Self {
        Self {
            registry: Some((Arc::clone(&app.dispatcher), Arc::clone(&app.installer))),
            customer: app
                .modules
                .iter()
                .filter(|m| m.meta.origin == obop_registry::Origin::Customer)
                .map(|m| m.id.clone())
                .collect(),
        }
    }

    /// A `DevAuth` with only the fixed built-in groups: for tests that build a bare
    /// `Dispatcher` without installing packages.
    #[cfg(test)]
    pub fn stock() -> Self {
        Self {
            registry: None,
            customer: Vec::new(),
        }
    }

    fn groups(&self) -> Vec<String> {
        match &self.registry {
            None => DEV_GROUPS.iter().map(|s| s.to_string()).collect(),
            Some((dispatcher, installer)) => {
                let mut modules = installer.package_ids();
                modules.extend(self.customer.iter().cloned());
                dev_groups(dispatcher, &modules)
            }
        }
    }
}

impl Authenticator for DevAuth {
    fn resolve(&self, token: &str) -> Option<Principal> {
        match token {
            "dev-admin" | "dev-agent" => {
                let g = self.groups();
                let refs: Vec<&str> = g.iter().map(|s| s.as_str()).collect();
                Some(if token == "dev-admin" {
                    Principal::user(token, &refs)
                } else {
                    Principal::agent(token, &refs, &refs)
                })
            }
            "dev-sales" => Some(Principal::user(
                "dev-sales",
                &[
                    "base.user",
                    "crm.user",
                    "sales.user",
                    "product.user",
                    "connectors.user",
                ],
            )),
            _ => None,
        }
    }
    fn login(&self, _: &str, _: &str) -> Result<String, String> {
        Err("login is disabled with --dev-auth; use a dev token".into())
    }
    fn issue_agent_token(&self, _: &Principal, _: &[String], _: &str) -> Result<String, String> {
        Err("agent tokens are disabled with --dev-auth".into())
    }
}

impl App {
    /// The platform time zone of this process (D72): `OBOP_ZONE`, any IANA name, UTC when it is
    /// unset or blank. An app built in code (tests, `modules check`) is in UTC and reads no
    /// environment; the commands that open the database call this, so a name the pinned
    /// database does not know stops them before they touch anything.
    pub fn set_zones_from_env(&self) -> Result<(), String> {
        let zones = obop_values::Zones::from_env().map_err(|e| e.to_string())?;
        // Under the database's rules (D105 Decision 4 (c), Q185) the database must list the zone.
        self.dispatcher
            .query_pushdown()
            .check_platform_zone(self.store.backend().as_ref(), zones.platform().name())?;
        self.dispatcher.set_zones(zones);
        // The instance currency (D95 `$instance.currency`); EUR when unset.
        if let Ok(c) = std::env::var("OBOP_CURRENCY")
            && !c.trim().is_empty()
        {
            self.dispatcher
                .set_currency(c.trim())
                .map_err(|e| format!("OBOP_CURRENCY: {e}"))?;
        }
        Ok(())
    }

    /// The upload limit of ordinary accounts, from the operator's setting
    /// (`OBOP_BLOB_UPLOADS_PER_10_MINUTES`, read and checked by
    /// `obop_commands::blobs::upload_limit_from_env` before anything is opened): how many uploads
    /// one person, or the agent tokens of one person together (`{owner}/agent`), may make in ten
    /// minutes. `None` leaves the default (40) and changes nothing. A service account keeps the
    /// limit of its own account. Called once at start, by `open_app_with`, so by the commands that
    /// open the app; the commands that open the database without it (`migrate`, `backup`,
    /// `restore`, `platform serve`, ...) never read the setting. The limit does not change while
    /// the process runs.
    pub fn set_upload_limit_from_setting(&self, limit: Option<usize>) -> Result<(), String> {
        apply_upload_limit(&self.dispatcher, limit)
    }

    /// Bind the commands that need the identity provider that serves this instance: the
    /// `user_account` commands (D69), and the `device` commands of mobile apps (the D64
    /// amendment), which end a device through the authorization server of the same provider. Not
    /// done with `--dev-auth`: the fixed dev principals are not accounts and there is no
    /// authorization server.
    pub fn register_accounts(&self, auth: Arc<dyn Authenticator>) {
        obop_pkg::register_accounts(&self.dispatcher, auth.clone());
        if let Some(oauth) = obop_oauth::OAuth::new(
            self.store.backend(),
            auth,
            obop_oauth::OAuthConfig::default(),
        ) {
            obop_pkg::register_devices(&self.dispatcher, &self.store, oauth);
        }
    }

    /// Every permission group the linked modules declare.
    pub fn all_groups(&self) -> Vec<String> {
        let mut g: Vec<String> = self
            .modules
            .iter()
            .flat_map(|m| m.permission_groups())
            .map(String::from)
            .collect();
        g.sort();
        g.dedup();
        g
    }
}

/// The body of [`App::set_upload_limit_from_setting`], over the dispatcher: a setting that is
/// given and cannot be applied is an error, never a silent default (a dispatcher with no file
/// store has no blob service).
fn apply_upload_limit(d: &Dispatcher, limit: Option<usize>) -> Result<(), String> {
    let Some(n) = limit else {
        return Ok(());
    };
    let svc = d.blob_service().ok_or_else(|| {
        format!(
            "{} is set, but this build has no file store",
            obop_commands::blobs::UPLOADS_SETTING
        )
    })?;
    svc.set_upload_limit(n);
    Ok(())
}

#[cfg(test)]
mod upload_limit_tests {
    use super::*;

    #[test]
    fn a_limit_that_cannot_be_applied_stops_the_start_and_names_the_setting() {
        // A dispatcher that never registered a module has no blob service: the setting must be
        // refused, in one line that names it, and not dropped.
        let bare = Dispatcher::new();
        assert!(bare.blob_service().is_none());
        let e = apply_upload_limit(&bare, Some(500)).unwrap_err();
        assert_eq!(
            e,
            "OBOP_BLOB_UPLOADS_PER_10_MINUTES is set, but this build has no file store"
        );
        // Nothing to apply is not an error, with or without a file store.
        assert_eq!(apply_upload_limit(&bare, None), Ok(()));
        // With the bundled modules the same call is applied (and the app's own method says so).
        let app = App::new();
        assert_eq!(apply_upload_limit(&app.dispatcher, Some(500)), Ok(()));
        assert_eq!(app.set_upload_limit_from_setting(Some(500)), Ok(()));
        assert_eq!(app.set_upload_limit_from_setting(None), Ok(()));
    }
}

#[cfg(test)]
mod drop_tests {
    use super::*;

    /// U41, K52 (a): dropping an `App` lets go of its dispatcher and so of its store. Before the
    /// connectors runtime held the dispatcher weakly, a cycle (dispatcher, its handlers, the
    /// runtime, the dispatcher) kept the SQLite file open, and on Windows it could not be removed.
    #[test]
    fn a_dropped_app_releases_its_dispatcher_and_its_database_file() {
        let path = obop_storage::testing::TempPath::new("obop-app-drop");
        let url = path.url();
        let app = App::with_store(Store::open(&url).unwrap());
        app.seed_demo();
        let dispatcher = Arc::downgrade(&app.dispatcher);
        let runtime = Arc::downgrade(&app.connectors);
        drop(app);
        assert!(
            dispatcher.upgrade().is_none(),
            "{} strong references to the dispatcher are left",
            dispatcher.strong_count()
        );
        assert!(
            runtime.upgrade().is_none(),
            "the connectors runtime is left"
        );
        std::fs::remove_file(path.path()).expect("the database file is closed and can be removed");
    }
}

#[cfg(test)]
mod dev_auth_tests {
    use super::*;
    use obop_commands::{Surface, Value, Vault};

    /// #257: installing a package at runtime makes its commands reachable by dev-admin and
    /// dev-agent, whose groups are read dynamically from the registry.
    #[test]
    fn dev_admin_reaches_a_package_installed_at_runtime() {
        let app = App::new();
        let fleet = include_str!("../../../packages/fleet.toml");
        app.installer
            .install_outcome(fleet, "upload", "test")
            .expect("fleet installs");

        let auth = DevAuth::new(&app);
        let admin = auth.resolve("dev-admin").expect("dev-admin resolves");
        assert!(
            admin.groups.iter().any(|g| g == "fleet.user"),
            "dev-admin should hold fleet.user after installing fleet; groups: {:?}",
            admin.groups
        );
        assert!(
            admin.groups.iter().any(|g| g == "fleet.manager"),
            "dev-admin should hold fleet.manager"
        );

        // The command actually succeeds.
        let result = app.dispatcher.call(
            Surface::Rest,
            &admin,
            &mut Vault::new(),
            "fleet_vehicle.list",
            &Value::map([]),
        );
        assert!(result.is_ok(), "fleet_vehicle/list failed: {result:?}");
    }

    /// dev-sales keeps its fixed groups and does not pick up installed package groups.
    #[test]
    fn dev_sales_does_not_gain_package_groups() {
        let app = App::new();
        let fleet = include_str!("../../../packages/fleet.toml");
        app.installer
            .install_outcome(fleet, "upload", "test")
            .expect("fleet installs");

        let auth = DevAuth::new(&app);
        let sales = auth.resolve("dev-sales").expect("dev-sales resolves");
        assert!(
            !sales.groups.iter().any(|g| g == "fleet.user"),
            "dev-sales should not hold fleet.user"
        );
    }
}
