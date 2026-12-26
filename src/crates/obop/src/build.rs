//! The `Build` of a customer's binary (D98, C2): which native modules are compiled in, who the
//! build says it is, and the checks that run when an app is made from it. The stock binary is
//! `Build::stock()`, which lists nothing, and goes through the same code with nothing to do.
//!
//! There is no global registry. The `Build` is passed to every place that registers or lists
//! modules (the open of the app, `modules check`, `modules check FILE`, `modules labels`,
//! `openapi`, `--version`), so two apps in one process can have different builds.
//!
//! A module added with [`Build::optional`] is compiled in and off: it exists only where the
//! instance names it in `OBOP_OPTIONAL_MODULES` (D98 C3). A module that is off registers nothing, so
//! no surface shows it; its data stays in the store and is there when it is switched on again.
//!
//! A build also carries what its modules serve and reach that is not a module: the route trees
//! it declares (D102 R1, R3), which `obop serve` mounts, and the providers it adds to the
//! connectors' catalogue (D101 N1). Both are additions to the `Build` (D98 Decision 6: an addition
//! does not bump the native API); the `NativeModule` trait is unchanged.

use obop_commands::{Dispatcher, Store};
use obop_connectors::Provider;
use obop_http::routes::RouteTree;
use obop_jobs::{
    MAX_MODULE_HANDLERS, MAX_MODULE_SCHEDULES, ModuleJobs, StoreSource, check_module_handler,
    check_module_schedule,
};
use obop_native::{Ctx, JobHandler, ModuleSql, NATIVE_API_VERSION, NativeModule, NewSchedule};
use obop_pkg::semver::{Req, Version};
use obop_registry::{Module, Origin};
use obop_storage::moderase::PersonTable;
use obop_storage::modlink::{LinkDecl, Links};
use obop_storage::modsql::{ModuleSqlConfig, ModuleSqlPool, SqlSession};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The module login role the operator named (`OBOP_DB_MODULE_ROLE`), if any.
pub(crate) fn module_login_from_env() -> Option<String> {
    std::env::var("OBOP_DB_MODULE_ROLE")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// The environment variable that names the optional modules an instance switches on (D98 C3):
/// ids separated by commas. It is read when an app is made (so a change needs a restart) and
/// nowhere else.
const OPTIONAL_MODULES_ENV: &str = "OBOP_OPTIONAL_MODULES";

/// What a customer's module is told to do when a name of it is one of obop's own: a new version of
/// obop can bring a module, as 0.2.4 brought `ai` and `files`. Only a build of the version before
/// has both the old name and a new one side by side, which is what copying the records needs.
const TAKEN_REMEDY: &str = "stay on the version of obop you came from until your module has a name of its own and its records are copied (docs/CUSTOMER-BUILDS.md, \"When obop takes a name of yours\")";

/// A compiled-in module and whether it is switched on only by name.
#[derive(Clone)]
struct Entry {
    module: Arc<dyn NativeModule>,
    optional: bool,
}

/// The modules a binary is built with, the name it gives itself, the route trees it serves and
/// the providers it adds to the connectors' catalogue.
#[derive(Clone, Default)]
pub struct Build {
    modules: Vec<Entry>,
    identity: Option<(String, String)>,
    /// A list of optional modules that replaces the environment (a test, a test kit).
    switched_on: Option<String>,
    route_trees: Vec<RouteTree>,
    providers: Vec<Provider>,
    /// The module SQL settings given in code; the environment is read when there are none (D99).
    module_sql: Option<ModuleSqlConfig>,
}

/// A module of the build that keeps a person's rows in tables of its own, with the tables it
/// declared (D99 Decision 16): what `obop modules sql erase` works on.
pub(crate) struct EraseModule {
    pub(crate) id: String,
    pub(crate) tables: Vec<PersonTable>,
    pub(crate) module: Arc<dyn NativeModule>,
}

/// What registering the native modules of a build left: the ones that are on, which the app keeps
/// for their demo data, and the metadata of the optional ones that are off, which the app keeps
/// out of the surfaces and reserves against the package installer.
pub(crate) struct Registered {
    pub(crate) on: Vec<Arc<dyn NativeModule>>,
    pub(crate) off: Vec<Module>,
    /// The job handlers and schedules of the modules that are on (D100 Decision 12), each with
    /// the context its module was registered with.
    pub(crate) jobs: Vec<NativeJobs>,
}

/// What one native module that is on contributes to the job runner (D100 Decision 12): its
/// handlers, which run with `ctx`, and its schedules. Checked against the namespace rule when the
/// app is made.
#[derive(Clone)]
pub(crate) struct NativeJobs {
    pub(crate) module: String,
    pub(crate) ctx: Arc<Ctx>,
    pub(crate) handlers: Vec<JobHandler>,
    pub(crate) schedules: Vec<NewSchedule>,
}

/// The handlers and schedules a module declares, checked: names and namespace, no pair or id
/// twice, the limits. `now` is when the first slot of a schedule is looked for.
fn check_jobs(
    id: &str,
    handlers: &[JobHandler],
    schedules: &[NewSchedule],
    now: u64,
) -> Result<(), String> {
    if handlers.len() > MAX_MODULE_HANDLERS {
        return Err(format!(
            "declares {} job handlers; a module may declare at most {MAX_MODULE_HANDLERS}",
            handlers.len()
        ));
    }
    if schedules.len() > MAX_MODULE_SCHEDULES {
        return Err(format!(
            "declares {} schedules; a module may declare at most {MAX_MODULE_SCHEDULES}",
            schedules.len()
        ));
    }
    let mut pairs = BTreeSet::new();
    for h in handlers {
        check_module_handler(id, h.queue(), h.kind())
            .map_err(|e| format!("job handler {}/{}: {e}", h.queue(), h.kind()))?;
        if !pairs.insert((h.queue(), h.kind())) {
            return Err(format!(
                "names the job handler {}/{} twice",
                h.queue(),
                h.kind()
            ));
        }
        if let Some(account) = h.account() {
            check_job_account(account).map_err(|e| {
                format!(
                    "job handler {}/{}: the account {account:?}: {e}",
                    h.queue(),
                    h.kind()
                )
            })?;
        }
    }
    let mut ids = BTreeSet::new();
    for s in schedules {
        check_module_schedule(id, s, now).map_err(|e| format!("schedule {}: {e}", s.id))?;
        if !ids.insert(s.id.as_str()) {
            return Err(format!("names the schedule {} twice", s.id));
        }
    }
    Ok(())
}

/// The name of an account a job handler acts as (D100 Decision 13): a user name as an account
/// signs in with it, which is stored in lowercase, so that the name in the code is the stored one.
fn check_job_account(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.chars().count() <= 64
        && name.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-' | '@')
        });
    if ok {
        Ok(())
    } else {
        Err("is not the name of a local account (lowercase letters, digits and . _ - @, at most 64 characters)".into())
    }
}

/// The accounts the handlers of the modules act as (D100 Decision 13): one module per account, so
/// that a module cannot act as the account another module of the build acts as.
fn check_job_accounts(modules: &[NativeJobs]) -> Result<(), BuildError> {
    let mut owner: BTreeMap<&str, &str> = BTreeMap::new();
    for m in modules {
        for account in m.handlers.iter().filter_map(JobHandler::account) {
            if let Some(other) = owner.insert(account, &m.module)
                && other != m.module
            {
                return Err(BuildError::new(format!(
                    "module {}: a job handler acts as the account {account}, which a job handler of the module {other} acts as; an account is acted as by one module",
                    m.module
                )));
            }
        }
    }
    Ok(())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Why an app could not be made: the instance's key ring or secret box could not be opened, or a
/// native module was refused. The text is for the operator and names the module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildError(String);

impl BuildError {
    pub(crate) fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BuildError {}

impl Build {
    /// What the `obop` binary is: obop's own modules and no customer module.
    pub fn stock() -> Self {
        Self::default()
    }

    /// Compile a native module into this build. Modules register in the order they are added,
    /// after every module of obop's own. Nothing is checked here: when an app is made from the
    /// build, a module whose metadata claims first-party origin is refused, and the origin of every
    /// other module is then set to "customer" (an undeclared origin becomes customer too).
    pub fn module(mut self, module: impl NativeModule) -> Self {
        self.modules.push(Entry {
            module: Arc::new(module),
            optional: false,
        });
        self
    }

    /// Compile in a native module that is off unless the instance names it (D98 C3): its id is
    /// listed in `OBOP_OPTIONAL_MODULES`. Registration order and every check are those of
    /// [`Build::module`]. A module that is off has no model, command, permission group or route
    /// and is not in `modules`, `/api/meta` or the OpenAPI document; its stored records stay.
    pub fn optional(mut self, module: impl NativeModule) -> Self {
        self.modules.push(Entry {
            module: Arc::new(module),
            optional: true,
        });
        self
    }

    /// Name the optional modules that are on, as the value of `OBOP_OPTIONAL_MODULES` would (ids
    /// separated by commas; an empty text switches none on), and do not read the environment. For
    /// tests and test kits: an operator's instance is switched by the environment alone, which no
    /// request, record or administrator can change.
    ///
    /// Part of the native API (D98 Decision 6; owner's ruling of 2026-12-02, OR-49): removing it
    /// or changing its signature or its meaning bumps `NATIVE_API_VERSION`.
    pub fn with_optional_modules(mut self, list: &str) -> Self {
        self.switched_on = Some(list.to_string());
        self
    }

    /// The name and revision this build gives itself, shown by `--version` (for example the
    /// customer's name and its own commit). Plain text of at most 64 characters each, so that a
    /// line of output stays one line.
    pub fn identity(mut self, name: &str, revision: &str) -> Self {
        self.identity = Some((name.to_string(), revision.to_string()));
        self
    }

    /// Give the module SQL pool its settings in code (the address of the module login role, the
    /// pool size and the time limits) instead of reading them from `OBOP_MODULE_DATABASE_URL` and
    /// the `OBOP_MODULE_DB_*` variables. For tests and for a binary that gets them elsewhere. It
    /// changes nothing for a build whose modules declare no SQL.
    pub fn module_sql(mut self, config: ModuleSqlConfig) -> Self {
        self.module_sql = Some(config);
        self
    }

    /// Serve a module route tree (D102 R1), with the key reader and the upstream service
    /// (D102 R3) the tree carries, at `/api/<prefix>/`. The tree's `module` is the id of one of
    /// this build's own modules. When an app is made from the build, the prefix is kept from
    /// every model and the tree's pass-through targets become known to `route_owner` in every
    /// process of the build; a prefix that a model already has, or a module that is not one of the
    /// build's, refuses the build. `obop serve` then checks the trees in full against the commands
    /// and groups of the instance (`obop_http::routes::validate`) and does not start when that
    /// check fails. Trees are declared in the order they are added.
    pub fn route_tree(mut self, tree: RouteTree) -> Self {
        self.route_trees.push(tree);
        self
    }

    /// Add a provider to the connectors' catalogue of this build (D101 N1), after the core
    /// providers. The connectors runtime of every app made from the build, the one that `obop
    /// serve` runs and that native modules get in `Ctx::connectors`, lists it. A provider that
    /// breaks the rules of `obop_connectors::catalog::validate_contributed` (a taken id, an engine
    /// other than `native`, a wildcard host, a class it may not carry) refuses the build, by name.
    pub fn provider(mut self, provider: Provider) -> Self {
        self.providers.push(provider);
        self
    }

    /// The build that lists no module, gives no identity, declares no route tree and adds no
    /// provider.
    pub fn is_stock(&self) -> bool {
        self.modules.is_empty()
            && self.identity.is_none()
            && self.route_trees.is_empty()
            && self.providers.is_empty()
    }

    /// The optional modules that are on: the names in the list of the build, else in
    /// `OBOP_OPTIONAL_MODULES`. A name that is not the id of an optional module of this build is
    /// refused, so that a typo never leaves a module off without a word. `built_in` holds the ids
    /// of the modules that are always on, to say so when one of them is named.
    fn switched_on(&self, built_in: &[String]) -> Result<BTreeSet<String>, BuildError> {
        let (source, text) = match &self.switched_on {
            Some(list) => (
                "the list of optional modules of this build".to_string(),
                list.clone(),
            ),
            None => (
                OPTIONAL_MODULES_ENV.to_string(),
                match std::env::var(OPTIONAL_MODULES_ENV) {
                    Ok(v) => v,
                    Err(std::env::VarError::NotPresent) => String::new(),
                    Err(std::env::VarError::NotUnicode(_)) => {
                        return Err(BuildError::new(format!(
                            "{OPTIONAL_MODULES_ENV} is not valid text; list module ids separated by commas"
                        )));
                    }
                },
            ),
        };
        let ids = |optional: bool| -> BTreeSet<String> {
            self.modules
                .iter()
                .filter(|e| e.optional == optional)
                .map(|e| e.module.module().id)
                .collect()
        };
        let (optional, always) = (ids(true), ids(false));
        let mut on = BTreeSet::new();
        for name in text.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            if optional.contains(name) {
                on.insert(name.to_string());
                continue;
            }
            let shown: String = name
                .chars()
                .take(64)
                .map(|c| if c.is_control() { '?' } else { c })
                .collect();
            let why = if always.contains(name) || built_in.iter().any(|b| b == name) {
                "that module is not optional and is always on"
            } else if built_in.is_empty() {
                // `obop migrate` has no list of obop's own modules to tell the two apart.
                "no optional module of this build has that id"
            } else {
                "no module of this build has that id"
            };
            let known = if optional.is_empty() {
                "this build has no optional module".to_string()
            } else {
                format!(
                    "the optional modules of this build are {}",
                    optional.iter().cloned().collect::<Vec<_>>().join(", ")
                )
            };
            return Err(BuildError::new(format!(
                "{source} names {shown:?}: {why}; {known}"
            )));
        }
        Ok(on)
    }

    /// The route trees whose module is on, and the prefixes of those whose module is switched off
    /// (D98 C3): a module that is off serves nothing, but its prefix stays kept from every model,
    /// so that no package takes it while the module is off and the start does not fail when it is
    /// switched on again.
    pub(crate) fn trees_by_state(&self, off: &[Module]) -> (Vec<RouteTree>, Vec<String>) {
        let (mut served, mut kept) = (Vec::new(), Vec::new());
        for t in &self.route_trees {
            if off.iter().any(|m| m.id == t.module) {
                kept.push(t.prefix.clone());
            } else {
                served.push(t.clone());
            }
        }
        (served, kept)
    }

    pub(crate) fn providers(&self) -> &[Provider] {
        &self.providers
    }

    /// The module of each route tree is one of this build's own modules, registered (`modules`
    /// after `register_native`) or compiled in and switched off (`off`, D98 C3). A tree speaks
    /// for the module it names (its counters, the log of a key's use), so a build does not
    /// declare one in the name of a module of obop's own.
    pub(crate) fn check_tree_owners(
        &self,
        modules: &[Module],
        off: &[Module],
    ) -> Result<(), BuildError> {
        for t in &self.route_trees {
            // This runs before the installer loads any package, so the modules with the origin
            // customer are the build's own: `register_native` set it.
            let own = modules
                .iter()
                .chain(off)
                .any(|m| m.id == t.module && m.meta.origin == Origin::Customer);
            if !own {
                return Err(BuildError::new(format!(
                    "route tree {:?}: the module {:?} is not a module of this build; a tree belongs to one of the build's own modules",
                    t.prefix, t.module
                )));
            }
        }
        Ok(())
    }

    /// The ids of the modules that declare SQL of their own (D99), in the order of the build, on or
    /// off: the provision command covers a module that is off, so that its roles can be made
    /// before it is switched on.
    pub(crate) fn sql_module_ids(&self) -> Vec<String> {
        self.modules
            .iter()
            .filter(|e| e.module.declares_sql())
            .map(|e| e.module.module().id)
            .collect()
    }

    /// The modules that declare SQL and are on (D98 C3): an optional module that the instance
    /// does not name gets no pool and no role check, like everything else of a module that is
    /// off. A list that cannot be read counts as naming nothing here; `register_native` refuses
    /// it, with the reason, before the app is made.
    fn sql_module_ids_on(&self) -> Vec<String> {
        let on = self.switched_on(&[]).unwrap_or_default();
        self.modules
            .iter()
            .filter(|e| e.module.declares_sql())
            .map(|e| e.module.module().id)
            .filter(|id| !self.is_optional(id) || on.contains(id))
            .collect()
    }

    /// What the modules of this build that own SQL and are on export and import (D99 Decision 17),
    /// with the ids of those that are off. Needs no database. A module that returns exports or
    /// imports without declaring SQL is refused, by name; whether the declarations hold together
    /// (an exporter that is in the build, on, and exports that name and version) is
    /// [`Links::problems`], which [`Build::check`] asks.
    pub(crate) fn links(&self) -> Result<Links, BuildError> {
        let on = self.switched_on(&[]).unwrap_or_default();
        let (mut mods, mut off) = (Vec::new(), Vec::new());
        for e in &self.modules {
            let m = &e.module;
            let id = m.module().id;
            let (exports, imports, reads) = (m.sql_exports(), m.sql_imports(), m.sql_reads());
            if !m.declares_sql() {
                if !exports.is_empty() || !imports.is_empty() || !reads.is_empty() {
                    return Err(BuildError::new(format!(
                        "module {id}: declares SQL exports, imports or reads, but declares_sql() is false: a module that owns SQL says so"
                    )));
                }
                continue;
            }
            if e.optional && !on.contains(&id) {
                off.push(id);
            } else {
                mods.push(LinkDecl {
                    module: id,
                    exports,
                    imports,
                    reads,
                });
            }
        }
        Ok(Links::new(mods, off))
    }

    /// The declarations of exports and imports hold together (see [`Build::links`]).
    pub(crate) fn check_links(&self) -> Result<(), BuildError> {
        let mut problems = self.links()?.problems();
        // D99 Decision 18: what a module reads of its own typed models is checked against the
        // models it declares, which `Links` does not know.
        for e in &self.modules {
            let reads = e.module.sql_reads();
            if !reads.is_empty() {
                problems.extend(obop_registry::ext::read_problems(
                    &e.module.module(),
                    &reads,
                ));
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(BuildError::new(format!(
                "SQL exports, imports and reads refused (D99 Decisions 17 and 18):
{}",
                problems.join(
                    "
"
                )
            )))
        }
    }

    fn is_optional(&self, id: &str) -> bool {
        self.modules
            .iter()
            .any(|e| e.optional && e.module.module().id == id)
    }

    /// What each of the modules `ids` that declares SQL declared its statements run under, in the
    /// order of the build (D99 Decision 5).
    pub(crate) fn sql_sessions(&self, ids: &[String]) -> Vec<(String, SqlSession)> {
        self.modules
            .iter()
            .filter(|e| e.module.declares_sql())
            .map(|e| (e.module.module().id, e.module.sql_session()))
            .filter(|(id, _)| ids.contains(id))
            .collect()
    }

    /// The handles of the modules that declare SQL and are on, for an app over `store` (D99, S1).
    /// Nothing is opened for a build with no such module, so the stock path never reads
    /// `OBOP_MODULE_DATABASE_URL`. A module that declares SQL is refused, by name, when the
    /// database is SQLite or memory (module SQL needs PostgreSQL, D44 as amended by D99), when no
    /// module login is configured, and when the roles are not as D99 says
    /// (`ModuleSqlPool::open`).
    pub(crate) fn open_module_sql(
        &self,
        store: &Store,
    ) -> Result<BTreeMap<String, ModuleSql>, BuildError> {
        let ids = self.sql_module_ids_on();
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let names = ids.join(", ");
        let kind = store.backend_kind();
        if kind != "postgres" {
            return Err(BuildError::new(format!(
                "module {names}: declares SQL of its own, and module SQL needs PostgreSQL (D99); this instance's database is {kind}. Give the instance a postgres:// address (OBOP_DATABASE_URL), or take the module out of the build"
            )));
        }
        for id in &ids {
            obop_storage::modsql::check_module_id(id)
                .map_err(|e| BuildError::new(format!("module {id}: {e}")))?;
        }
        let cfg = match &self.module_sql {
            Some(c) => c.clone(),
            None => ModuleSqlConfig::from_env()
                .map_err(BuildError::new)?
                .ok_or_else(|| {
                    BuildError::new(format!(
                        "module {names}: declares SQL of its own, and OBOP_MODULE_DATABASE_URL is not set: it is the address of the database logged in as the module login role (docs/DEPLOY.md, \"Module SQL\")"
                    ))
                })?,
        };
        let pool = ModuleSqlPool::open_linked(&cfg, &self.sql_sessions(&ids), &self.links()?)
            .map_err(|e| BuildError::new(format!("module {names}: {e}")))?;
        Ok(ids
            .iter()
            .filter_map(|id| pool.handle(id).map(|h| (id.clone(), h)))
            .collect())
    }

    /// The SQL migration steps of every module of this build (D99, S2), on or off, linted and
    /// numbered, each with whether its module is optional. A module that returns steps without
    /// declaring SQL is refused, and so is a step the lint refuses: the text names the module, the
    /// step, the line and the rule. Needs no database and does not read the list of optional
    /// modules, so a step is refused whether or not its module is switched on (D98 C3).
    fn linted_steps(&self) -> Result<Vec<(bool, obop_migrate::ModuleSteps)>, BuildError> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for e in &self.modules {
            let m = &e.module;
            let migrations = m.migrations();
            let id = m.module().id;
            if migrations.is_empty() {
                continue;
            }
            if !m.declares_sql() {
                return Err(BuildError::new(format!(
                    "module {id}: lists SQL migration steps, but declares_sql() is false: a module that owns SQL says so"
                )));
            }
            if !seen.insert(id.clone()) {
                return Err(BuildError::new(format!(
                    "module {id}: two modules of the build have this id"
                )));
            }
            // The views of other modules this module declared it imports may be named in its steps
            // (D99 Decision 17), and nothing else of another module's schema.
            let mut imports: Vec<(String, String)> = m
                .sql_imports()
                .iter()
                .map(|i| (format!("mod_{}", i.module()), i.view()))
                .collect();
            // And the views of its own typed models that it declared it reads (D99 Decision 18).
            imports.extend(
                m.sql_reads()
                    .iter()
                    .map(|r| (obop_migrate::SELF_SCHEMA.to_string(), r.view())),
            );
            let steps = obop_migrate::ModuleSteps::new_linked(&id, &migrations, &imports)
                .map_err(|err| {
                    BuildError::new(format!(
                        "module {id}: SQL migration steps refused:
{err}"
                    ))
                })?
                .with_session(m.sql_session());
            out.push((e.optional, steps));
        }
        Ok(out)
    }

    /// The SQL migration steps that `obop migrate` runs and that a start waits for: those of the
    /// modules that are on. An optional module that the instance does not name has no migration
    /// step (D98 C3): nothing of its schema is made or changed while it is off, and no step of it
    /// holds a start back. As in `sql_module_ids_on`, a list that cannot be read counts as naming
    /// nothing here; the app refuses it, and `obop migrate`, which makes no app, asks
    /// [`Build::check_optional_list`] first.
    pub(crate) fn module_steps(&self) -> Result<Vec<obop_migrate::ModuleSteps>, BuildError> {
        let linted = self.linted_steps()?;
        // Only a build with an optional module that has steps needs the list.
        let on = if linted.iter().any(|(optional, _)| *optional) {
            self.switched_on(&[]).unwrap_or_default()
        } else {
            BTreeSet::new()
        };
        Ok(linted
            .into_iter()
            .filter(|(optional, s)| !optional || on.contains(&s.module))
            .map(|(_, s)| s)
            .collect())
    }

    /// Refuse a list of optional modules that names something else, for a command that makes no
    /// app (`obop migrate`): a typo must not leave a module's steps out without a word. A build
    /// with no optional module does not read the list here, so the stock `obop migrate` is as it
    /// was.
    pub(crate) fn check_optional_list(&self) -> Result<(), BuildError> {
        if self.modules.iter().any(|e| e.optional) {
            self.switched_on(&[])?;
        }
        Ok(())
    }

    /// The modules of this build that own SQL, with their steps and the class each declared for its
    /// tables, for backup and restore (D99, S3a). Needs no database. A module that is off is here
    /// too (D98 C3): its schema and its rows stay when it is switched off, so a backup that holds
    /// them restores into a build where the module is off as well.
    pub(crate) fn module_defs(&self) -> Result<Vec<obop_ops::modbackup::ModuleDef>, BuildError> {
        Ok(self
            .linted_steps()?
            .into_iter()
            .map(|(_, steps)| {
                let classes = self
                    .modules
                    .iter()
                    .find(|e| e.module.module().id == steps.module)
                    .map(|e| {
                        e.module
                            .sql_table_classes()
                            .into_iter()
                            .map(|(t, c)| (t.to_string(), c))
                            .collect()
                    })
                    .unwrap_or_default();
                obop_ops::modbackup::ModuleDef { steps, classes }
            })
            .collect())
    }

    /// What `obop backup` and `obop restore` need to know of this build's modules (D99, S3a):
    /// `None` when no module owns SQL or the database is not PostgreSQL (nothing to back up).
    /// With `export_from` (the instance's database), the module pool is opened too, because a
    /// backup reads the modules' rows with it; a restore does not need it and never opens it,
    /// because the address in `OBOP_MODULE_DATABASE_URL` names the instance's own database, which a
    /// restore into another database must not touch.
    ///
    /// A backup reads the modules that are on, and a module that is off only when its schema holds
    /// tables (D98 C3): the data of a module that was switched off stays and must be in the
    /// backup, and a module that never ran has no schema and no role to open a pool for. A restore
    /// knows every module of the build.
    pub(crate) fn module_backup(
        &self,
        backend_kind: &str,
        export_from: Option<&dyn obop_storage::Backend>,
    ) -> Result<Option<obop_ops::modbackup::ModuleBackup>, String> {
        if backend_kind != "postgres" {
            return Ok(None);
        }
        let mut defs = self.module_defs().map_err(|e| e.to_string())?;
        if let Some(backend) = export_from {
            let on = self.sql_module_ids_on();
            let mut kept = Vec::new();
            for d in defs {
                let keep = on.contains(&d.steps.module)
                    || backend
                        .module_tables(&d.steps.schema)
                        .map_err(|e| {
                            format!(
                                "module {}: its schema could not be read: {e}",
                                d.steps.module
                            )
                        })?
                        .iter()
                        .any(|t| matches!(t.kind, 'r' | 'p'));
                if keep {
                    kept.push(d);
                }
            }
            defs = kept;
        }
        if defs.is_empty() {
            return Ok(None);
        }
        let ids: Vec<String> = defs.iter().map(|d| d.steps.module.clone()).collect();
        let mut mb = obop_ops::modbackup::ModuleBackup::new(defs, module_login_from_env())
            .with_links(self.links().map_err(|e| e.to_string())?);
        if export_from.is_some() {
            let cfg = match &self.module_sql {
                Some(c) => c.clone(),
                None => ModuleSqlConfig::from_env()?.ok_or_else(|| {
                    format!(
                        "module {}: owns SQL of its own, and OBOP_MODULE_DATABASE_URL is not set: a backup reads its tables with the module login role (docs/DEPLOY.md, \"Module SQL\")",
                        ids.join(", ")
                    )
                })?,
            };
            // A module whose steps have not all run on this database (a backup before `obop
            // migrate run`, by the operator or by the run itself) may still wait for the step
            // that makes its export; a module at its latest step keeps the strict check (item 3 of
            // the module SQL lifecycle).
            let mut pending = Vec::new();
            if let Some(backend) = export_from {
                for d in mb.modules() {
                    let stored = backend
                        .get(obop_migrate::META_MODEL, &format!("sql-{}", d.steps.module))
                        .map_err(|e| {
                            format!(
                                "module {}: its version could not be read: {e}",
                                d.steps.module
                            )
                        })?
                        .and_then(|f| f.get("version").and_then(serde_json::Value::as_u64))
                        .unwrap_or(0);
                    if stored < u64::from(d.steps.latest()) {
                        pending.push(d.steps.module.clone());
                    }
                }
            }
            // The sessions the modules declare, as the serving pool opens it: a database of a
            // locale a module did not declare is refused here too.
            let pool = ModuleSqlPool::open_linked(
                &cfg,
                &self.sql_sessions(&ids),
                &self
                    .links()
                    .map_err(|e| e.to_string())?
                    .with_pending(pending),
            )
            .map_err(|e| format!("module {}: {e}", ids.join(", ")))?;
            mb = mb.with_pool(pool);
        }
        Ok(Some(mb))
    }

    /// The modules that keep a person's rows in SQL tables of their own (D99 Decision 16), in the
    /// order of the build, on or off: a module that is off keeps its rows (D98 C3), so an erase
    /// reaches them too. Needs no database.
    pub(crate) fn erase_modules(&self) -> Vec<EraseModule> {
        self.modules
            .iter()
            .filter(|e| e.module.holds_personal_data())
            .map(|e| EraseModule {
                id: e.module.module().id,
                tables: e.module.person_tables(),
                module: e.module.clone(),
            })
            .collect()
    }

    /// What a module declares about erasing a person holds together (D99 Decision 16): tables
    /// only with `holds_personal_data()`, only with `declares_sql()`, and each declaration is a
    /// well-formed one. Whether the database has the tables is asked by the erase itself, in a dry
    /// run too, before it changes a row. Needs no database.
    pub(crate) fn check_erase(&self) -> Result<(), BuildError> {
        for e in &self.modules {
            let m = &e.module;
            let id = m.module().id;
            let tables = m.person_tables();
            if !m.holds_personal_data() {
                if !tables.is_empty() {
                    return Err(BuildError::new(format!(
                        "module {id}: declares person tables (person_tables), but holds_personal_data() is false: a module that keeps a person's rows says so"
                    )));
                }
                continue;
            }
            if !m.declares_sql() {
                return Err(BuildError::new(format!(
                    "module {id}: holds_personal_data() is true, but declares_sql() is false: person tables are tables of the module's own SQL schema"
                )));
            }
            let problems = obop_storage::moderase::declaration_problems(&tables);
            if !problems.is_empty() {
                return Err(BuildError::new(format!(
                    "module {id}: the declaration of its person tables is refused (D99 Decision 16): {}",
                    problems.join("; ")
                )));
            }
        }
        Ok(())
    }

    /// The module pool an erase runs on, opened for every module that is on or has tables in its
    /// schema (as a backup does, so the login's group memberships are all known to the check) and
    /// the ids of the modules it was opened for. `None` when no module owns SQL. The database
    /// must be PostgreSQL and the module login configured, as for a backup.
    pub(crate) fn erase_pool(
        &self,
        backend: &dyn obop_storage::Backend,
    ) -> Result<Option<(ModuleSqlPool, Vec<String>)>, String> {
        if backend.kind() != "postgres" {
            return Err(format!(
                "module SQL needs PostgreSQL (D99); this instance's database is {}",
                backend.kind()
            ));
        }
        let on = self.sql_module_ids_on();
        let mut ids = Vec::new();
        for id in self.sql_module_ids() {
            let keep = on.contains(&id)
                || backend
                    .module_tables(&obop_storage::modsql::schema_of(&id))
                    .map_err(|e| format!("module {id}: its schema could not be read: {e}"))?
                    .iter()
                    .any(|t| matches!(t.kind, 'r' | 'p'));
            if keep {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            return Ok(None);
        }
        let cfg = match &self.module_sql {
            Some(c) => c.clone(),
            None => ModuleSqlConfig::from_env()?.ok_or_else(|| {
                format!(
                    "module {}: owns SQL of its own, and OBOP_MODULE_DATABASE_URL is not set: an erase runs on the module pool, with the module login role (docs/DEPLOY.md, \"Module SQL\")",
                    ids.join(", ")
                )
            })?,
        };
        let pool = ModuleSqlPool::open_linked(
            &cfg,
            &self.sql_sessions(&ids),
            &self.links().map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("module {}: {e}", ids.join(", ")))?;
        Ok(Some((pool, ids)))
    }

    /// A migrator for `backend` that also runs the SQL steps of this build's modules, with the
    /// module login role of `OBOP_DB_MODULE_ROLE` (its group roles receive the grants after each
    /// step).
    pub(crate) fn migrator(
        &self,
        backend: Arc<dyn obop_storage::Backend>,
        ring: obop_keys::KeyRing,
    ) -> Result<obop_migrate::Migrator, BuildError> {
        Ok(obop_migrate::Migrator::new(backend, ring)
            .with_module_steps(self.module_steps()?)
            .with_module_links(self.links()?)
            .with_module_login(module_login_from_env()))
    }

    /// The session each module declares for its SQL is one that can be written into a statement,
    /// and only a module that owns SQL declares one. Needs no database. `obop modules sql
    /// provision --dry-run` asks only this before it prints the declarations, so that a defect of
    /// something else in the build (a step the lint refuses) does not hide the script.
    pub(crate) fn check_sessions(&self) -> Result<(), BuildError> {
        for e in &self.modules {
            let m = &e.module;
            let session = m.sql_session();
            let refuse =
                |why: String| Err(BuildError::new(format!("module {}: {why}", m.module().id)));
            if session != SqlSession::new() && !m.declares_sql() {
                return refuse(
                    "declares session settings for SQL (sql_session), but declares_sql() is false: a module that owns SQL says so"
                        .into(),
                );
            }
            if let Err(e) = session.check() {
                return refuse(format!("sql_session: {e}"));
            }
        }
        Ok(())
    }

    /// The checks that need no app: the identity, the native API each module states, and the SQL
    /// steps and session settings of the modules.
    pub(crate) fn check(&self) -> Result<(), BuildError> {
        if let Some((name, revision)) = &self.identity {
            for (what, text, min) in [("name", name, 1), ("revision", revision, 0)] {
                if text.chars().count() < min
                    || text.chars().count() > 64
                    || text.chars().any(char::is_control)
                {
                    return Err(BuildError::new(format!(
                        "the build identity has a {what} that is {}: use plain text of at most 64 characters",
                        if text.is_empty() {
                            "empty"
                        } else {
                            "too long or holds a control character"
                        }
                    )));
                }
            }
        }
        self.linted_steps()?;
        self.check_sessions()?;
        self.check_links()?;
        self.check_erase()?;
        for e in &self.modules {
            let m = &e.module;
            let wrote = m.native_api();
            if wrote != NATIVE_API_VERSION {
                return Err(BuildError::new(format!(
                    "module {}: written for native API {wrote}, but this obop is native API {NATIVE_API_VERSION}; \
                     read the release notes of the commit this build is pinned to, adapt the module and state \
                     obop_native::NATIVE_API_VERSION",
                    m.module().id
                )));
            }
        }
        Ok(())
    }

    /// No module of this build, on or off, has the id or a model name of one of obop's own
    /// modules or a name the program keeps. [`Build::register_native`] finds a clash too, but it
    /// runs late: a start opens the module SQL pool before it, and `obop migrate` and `obop
    /// modules sql provision` make no app at all, so without this they made the schema and ran the
    /// steps of a module that no start would accept. Needs no database.
    pub(crate) fn check_names(&self) -> Result<(), BuildError> {
        if self.modules.is_empty() {
            return Ok(());
        }
        let own = crate::app::own_modules();
        let names: BTreeSet<&str> = own
            .iter()
            .flat_map(|m| m.models.iter().map(|x| x.name))
            .chain(obop_registry::RESERVED_MODELS)
            .chain(obop_registry::INTERNAL_TABLES)
            .collect();
        for e in &self.modules {
            let m = e.module.module();
            if m.meta.origin == Origin::FirstParty {
                // `register_native` says why that is refused.
                continue;
            }
            let why = if own.iter().any(|o| o.id == m.id) {
                format!(
                    "another module already has this id: it is a built-in module of this version of obop; {TAKEN_REMEDY}"
                )
            } else if let Some(x) = m.models.iter().find(|x| names.contains(x.name)) {
                format!(
                    "the model {} is already taken by another module or by the program: this version of obop has it; {TAKEN_REMEDY}",
                    x.name
                )
            } else {
                continue;
            };
            return Err(BuildError::new(format!("module {}: {why}", m.id)));
        }
        Ok(())
    }

    /// The lines of `--version` after the first one. A stock build has none, so its output is what
    /// it always was. A customer build names itself, the native API of this obop, and each module
    /// with its version, origin, author and licence.
    pub(crate) fn version_lines(&self) -> Vec<String> {
        if self.is_stock() {
            return Vec::new();
        }
        let clean = |t: &str| -> String {
            t.chars()
                .map(|c| if c.is_control() { '?' } else { c })
                .collect()
        };
        let mut lines = Vec::new();
        if let Some((name, revision)) = &self.identity {
            lines.push(
                format!("build: {} {}", clean(name), clean(revision))
                    .trim_end()
                    .to_string(),
            );
        }
        lines.push(format!("native api: {NATIVE_API_VERSION}"));
        // `Err` when the list is refused at start: the line then says so instead of guessing.
        let on = self.switched_on(&[]);
        for e in &self.modules {
            let module = e.module.module();
            let wrote = e.module.native_api();
            let state = match (&on, e.optional) {
                (_, false) => "",
                (Ok(on), true) if on.contains(&module.id) => "; optional, on",
                (Ok(_), true) => "; optional, off",
                (Err(_), true) => "; optional, state unknown (the list is refused at start)",
            };
            lines.push(format!(
                "module: {} {} (customer; author {}; licence {}{}{})",
                clean(&module.id),
                clean(&module.meta.version),
                clean(&module.meta.author),
                clean(&module.meta.license),
                state,
                if wrote == NATIVE_API_VERSION {
                    String::new()
                } else {
                    format!("; written for native API {wrote}, refused at start")
                }
            ));
        }
        lines
    }

    /// Register the native modules after the built-in ones, with the checks of D98 Decision 4:
    /// `modules` holds the modules registered so far and gets the customer's; `ctx` is what the
    /// built-in modules were bound to. Nothing is registered when a module is refused before its
    /// `register` call; a module that is refused after it (a model it declared and did not
    /// register) leaves the app unusable, and the caller drops it.
    ///
    /// An optional module that the instance did not name (D98 C3) gets the checks that need no
    /// other module (its metadata, its id and model names against everything else, so that a
    /// clash is found whether or not it is switched on) and is then left out: it is not
    /// registered and not in `modules`. The dependency and group checks and `register` are only
    /// for a module that is on.
    pub(crate) fn register_native(
        &self,
        ctx: &Ctx,
        modules: &mut Vec<Module>,
        sql: &BTreeMap<String, ModuleSql>,
        jobs: &StoreSource,
    ) -> Result<Registered, BuildError> {
        self.check()?;
        self.check_names()?;
        let built_in: Vec<String> = modules.iter().map(|m| m.id.clone()).collect();
        let on_ids = self.switched_on(&built_in)?;
        let d: &Arc<Dispatcher> = &ctx.dispatcher;
        let mut on: Vec<Arc<dyn NativeModule>> = Vec::new();
        let mut off: Vec<Module> = Vec::new();
        let mut native_jobs: Vec<NativeJobs> = Vec::new();
        for entry in &self.modules {
            let native = &entry.module;
            let mut m = native.module();
            let id = m.id.clone();
            let is_off = entry.optional && !on_ids.contains(&id);
            let refuse = |why: String| Err(BuildError::new(format!("module {id}: {why}")));
            if m.meta.origin == Origin::FirstParty {
                return refuse(
                    "claims first-party origin; a module of a customer build is never first-party"
                        .into(),
                );
            }
            m.meta.origin = Origin::Customer;
            let problems = obop_registry::customer::check_meta(&m);
            if !problems.is_empty() {
                let text: Vec<String> = problems.iter().map(|p| p.problem.clone()).collect();
                return refuse(text.join("; "));
            }
            let id_ok = id.len() <= 40
                && id.starts_with(|c: char| c.is_ascii_lowercase())
                && id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            if !id_ok {
                return refuse("the id is lowercase letters, digits and underscores, starts with a letter and has at most 40 characters".into());
            }
            if modules.iter().chain(&off).any(|x| x.id == id) || d.module_ids().contains(&id) {
                return refuse("another module already has this id".into());
            }
            let taken: BTreeSet<String> = modules
                .iter()
                .chain(&off)
                .flat_map(|x| x.models.iter().map(|y| y.name.to_string()))
                .chain(d.model_names())
                .chain(obop_registry::RESERVED_MODELS.map(String::from))
                .chain(obop_registry::INTERNAL_TABLES.map(String::from))
                .collect();
            if let Some(x) = m.models.iter().find(|x| taken.contains(x.name)) {
                return refuse(format!(
                    "the model {} is already taken by another module or by the program",
                    x.name
                ));
            }
            // Core and dependencies: a module is not started against a core or a module it does
            // not support.
            let core = Version::parse(obop_types::CORE_VERSION)
                .map_err(|e| BuildError::new(format!("the core version is not semantic: {e}")))?;
            let version_ok = Version::parse(&m.meta.version);
            if version_ok.is_err() {
                return refuse(format!(
                    "the version {:?} is not a semantic version (for example 0.1.0)",
                    m.meta.version
                ));
            }
            if !m.meta.requires_core.is_empty() {
                match Req::parse(&m.meta.requires_core) {
                    Ok(r) if r.matches(&core) => {}
                    Ok(_) => {
                        return refuse(format!(
                            "needs core {}, but this obop is {}",
                            m.meta.requires_core,
                            obop_types::CORE_VERSION
                        ));
                    }
                    Err(e) => return refuse(format!("requires_core: {e}")),
                }
            }
            if is_off {
                off.push(m);
                continue;
            }
            for (dep, req) in &m.meta.dependencies {
                let have = modules.iter().find(|x| &x.id == dep);
                let Some(have) = have else {
                    if off.iter().any(|x| &x.id == dep) {
                        return refuse(format!(
                            "needs the module {dep}, which is optional and switched off; add {dep} to {OPTIONAL_MODULES_ENV} or switch this module off too"
                        ));
                    }
                    return refuse(format!(
                        "needs the module {dep}, which is not registered before it (built-in modules, then the customer's in the order of the build)"
                    ));
                };
                let want = Req::parse(req)
                    .map_err(|e| BuildError::new(format!("module {id}: dependency {dep}: {e}")))?;
                let version = if have.meta.version.is_empty() {
                    obop_types::CORE_VERSION
                } else {
                    &have.meta.version
                };
                let ok = Version::parse(version).is_ok_and(|v| want.matches(&v));
                if !ok {
                    return refuse(format!("needs {dep} {req}, but {dep} is {version}"));
                }
            }
            // A group of another module's namespace that module does not use is an invention
            // of this module: a new meaning for a name that the other module owns. Using a group
            // that exists (`platform.admin`, `base.user`) is how a module says who may call it.
            let mut known: BTreeSet<String> = d.known_groups().into_iter().collect();
            for x in modules.iter() {
                known.extend(x.permission_groups().into_iter().map(String::from));
            }
            let namespaces: BTreeSet<String> = modules
                .iter()
                .chain(&off)
                .map(|x| x.id.clone())
                .chain(d.module_ids())
                .collect();
            for g in m.permission_groups() {
                if let Some((ns, _)) = g.split_once('.')
                    && ns != id
                    && namespaces.contains(ns)
                    && !known.contains(g)
                {
                    if off.iter().any(|x| x.id == ns) {
                        return refuse(format!(
                            "the permission group {g} is in the namespace of the optional module {ns}, which is switched off; name a group of this module's own namespace ({id}.<name>)"
                        ));
                    }
                    return refuse(format!(
                        "the permission group {g} is in the namespace of the module {ns}, which does not use it; name a group of this module's own namespace ({id}.<name>)"
                    ));
                }
            }
            let before: BTreeMap<String, Option<String>> = d
                .model_names()
                .into_iter()
                .map(|n| {
                    let owner = d.model_owner(&n);
                    (n, owner)
                })
                .collect();
            // The module is handed its own context: the same dispatcher, store and connectors,
            // and the handle of its own SQL and of its own jobs, which no other module is given.
            let own = Arc::new(
                Ctx::new(
                    ctx.dispatcher.clone(),
                    ctx.store.clone(),
                    ctx.connectors.clone(),
                )
                .with_sql(sql.get(&id).cloned())
                .with_jobs(Some(ModuleJobs::new(&id, jobs.clone()))),
            );
            native.register(&own);
            // What `register` did, read back: it bound every model it declared, it did not take
            // over a model of another module, and it added no model that `module()` does not name.
            for model in &m.models {
                if d.model_owner(model.name).as_deref() != Some(id.as_str()) {
                    return refuse(format!(
                        "declares the model {} and does not register it (register_crud or register_read_only_models in register())",
                        model.name
                    ));
                }
            }
            for (name, owner) in &before {
                if d.model_owner(name) != *owner {
                    return refuse(format!(
                        "register() replaced the model {name} of another module"
                    ));
                }
            }
            if let Some(extra) = d
                .model_names()
                .into_iter()
                .find(|n| !before.contains_key(n) && !m.models.iter().any(|x| x.name == n))
            {
                return refuse(format!(
                    "register() added the model {extra}, which module() does not declare"
                ));
            }
            // Its jobs (D100 Decision 12): asked once, after `register`, and only of a module that
            // is on, so a module that is off has neither handlers nor schedules.
            let handlers = native.job_handlers();
            let schedules = native.schedules();
            if let Err(why) = check_jobs(&id, &handlers, &schedules, now_ms()) {
                return refuse(why);
            }
            if !handlers.is_empty() || !schedules.is_empty() {
                native_jobs.push(NativeJobs {
                    module: id.clone(),
                    ctx: own,
                    handlers,
                    schedules,
                });
            }
            modules.push(m);
            on.push(native.clone());
        }
        check_job_accounts(&native_jobs)?;
        Ok(Registered {
            on,
            off,
            jobs: native_jobs,
        })
    }
}
