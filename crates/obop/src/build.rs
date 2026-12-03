//! The `Build` of a customer's binary (D98, C2): which native modules are compiled in, who the
//! build says it is, and the checks that run when an app is made from it. The stock binary is
//! `Build::stock()`, which lists nothing, and goes through the same code with nothing to do.
//!
//! There is no global registry. The `Build` is passed to every place that registers or lists
//! modules (the open of the app, `modules check`, `modules check FILE`, `modules labels`,
//! `openapi`, `--version`), so two apps in one process can have different builds.
//!
//! A build also carries what its modules serve and reach that is not a module: the route trees
//! it declares (D102 R1, R3), which `obop serve` mounts, and the providers it adds to the
//! connectors' catalogue (D101 N1). Both are additions to the `Build` (D98 Decision 6: an addition
//! does not bump the native API); the `NativeModule` trait is unchanged.

use obop_commands::{Dispatcher, Store};
use obop_connectors::Provider;
use obop_http::routes::RouteTree;
use obop_native::{Ctx, ModuleSql, NATIVE_API_VERSION, NativeModule};
use obop_pkg::semver::{Req, Version};
use obop_registry::{Module, Origin};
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

/// The modules a binary is built with, the name it gives itself, the route trees it serves and
/// the providers it adds to the connectors' catalogue.
#[derive(Clone, Default)]
pub struct Build {
    modules: Vec<Arc<dyn NativeModule>>,
    identity: Option<(String, String)>,
    route_trees: Vec<RouteTree>,
    providers: Vec<Provider>,
    /// The module SQL settings given in code; the environment is read when there are none (D99).
    module_sql: Option<ModuleSqlConfig>,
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
        self.modules.push(Arc::new(module));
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

    pub(crate) fn native(&self) -> &[Arc<dyn NativeModule>] {
        &self.modules
    }

    pub(crate) fn route_trees(&self) -> &[RouteTree] {
        &self.route_trees
    }

    pub(crate) fn providers(&self) -> &[Provider] {
        &self.providers
    }

    /// The module of each route tree is one of this build's own modules, registered (`modules`
    /// after `register_native`). A tree speaks for the module it names (its counters, the log of
    /// a key's use), so a build does not declare one in the name of a module of obop's own.
    pub(crate) fn check_tree_owners(&self, modules: &[Module]) -> Result<(), BuildError> {
        for t in &self.route_trees {
            // This runs before the installer loads any package, so the modules with the origin
            // customer are the build's own: `register_native` set it.
            let own = modules
                .iter()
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

    /// The ids of the modules that declare SQL of their own (D99), in the order of the build.
    pub(crate) fn sql_module_ids(&self) -> Vec<String> {
        self.modules
            .iter()
            .filter(|m| m.declares_sql())
            .map(|m| m.module().id)
            .collect()
    }

    /// What each module that declares SQL declared its statements run under, in the order of the
    /// build (D99 Decision 5).
    pub(crate) fn sql_sessions(&self) -> Vec<(String, SqlSession)> {
        self.modules
            .iter()
            .filter(|m| m.declares_sql())
            .map(|m| (m.module().id, m.sql_session()))
            .collect()
    }

    /// The handles of the modules that declare SQL, for an app over `store` (D99, S1). Nothing is
    /// opened for a build with no such module, so the stock path never reads
    /// `OBOP_MODULE_DATABASE_URL`. A module that declares SQL is refused, by name, when the
    /// database is SQLite or memory (module SQL needs PostgreSQL, D44 as amended by D99), when no
    /// module login is configured, and when the roles are not as D99 says
    /// (`ModuleSqlPool::open`).
    pub(crate) fn open_module_sql(
        &self,
        store: &Store,
    ) -> Result<BTreeMap<String, ModuleSql>, BuildError> {
        let ids = self.sql_module_ids();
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
        let pool = ModuleSqlPool::open_with(&cfg, &self.sql_sessions())
            .map_err(|e| BuildError::new(format!("module {names}: {e}")))?;
        Ok(ids
            .iter()
            .filter_map(|id| pool.handle(id).map(|h| (id.clone(), h)))
            .collect())
    }

    /// The SQL migration steps of the modules of this build (D99, S2), linted and numbered. A module
    /// that returns steps without declaring SQL is refused, and so is a step the lint refuses: the
    /// text names the module, the step, the line and the rule. Needs no database.
    pub(crate) fn module_steps(&self) -> Result<Vec<obop_migrate::ModuleSteps>, BuildError> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for m in &self.modules {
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
            out.push(
                obop_migrate::ModuleSteps::new(&id, &migrations)
                    .map_err(|e| {
                        BuildError::new(format!(
                            "module {id}: SQL migration steps refused:
{e}"
                        ))
                    })?
                    .with_session(m.sql_session()),
            );
        }
        Ok(out)
    }

    /// The modules of this build that own SQL, with their steps and the class each declared for its
    /// tables, for backup and restore (D99, S3a). Needs no database.
    pub(crate) fn module_defs(&self) -> Result<Vec<obop_ops::modbackup::ModuleDef>, BuildError> {
        Ok(self
            .module_steps()?
            .into_iter()
            .map(|steps| {
                let classes = self
                    .modules
                    .iter()
                    .find(|m| m.module().id == steps.module)
                    .map(|m| {
                        m.sql_table_classes()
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
    /// With `pool`, the module pool is opened too (a backup reads the modules' rows with it); a
    /// restore does not need it and never opens it, because the address in
    /// `OBOP_MODULE_DATABASE_URL` names the instance's own database, which a restore into another
    /// database must not touch.
    pub(crate) fn module_backup(
        &self,
        backend_kind: &str,
        pool: bool,
    ) -> Result<Option<obop_ops::modbackup::ModuleBackup>, String> {
        if backend_kind != "postgres" {
            return Ok(None);
        }
        let defs = self.module_defs().map_err(|e| e.to_string())?;
        if defs.is_empty() {
            return Ok(None);
        }
        let ids: Vec<String> = defs.iter().map(|d| d.steps.module.clone()).collect();
        let mut mb = obop_ops::modbackup::ModuleBackup::new(defs, module_login_from_env());
        if pool {
            let cfg = match &self.module_sql {
                Some(c) => c.clone(),
                None => ModuleSqlConfig::from_env()?.ok_or_else(|| {
                    format!(
                        "module {}: owns SQL of its own, and OBOP_MODULE_DATABASE_URL is not set: a backup reads its tables with the module login role (docs/DEPLOY.md, \"Module SQL\")",
                        ids.join(", ")
                    )
                })?,
            };
            // The sessions the modules declare, as the serving pool opens it: a database of a
            // locale a module did not declare is refused here too.
            let pool = ModuleSqlPool::open_with(&cfg, &self.sql_sessions())
                .map_err(|e| format!("module {}: {e}", ids.join(", ")))?;
            mb = mb.with_pool(pool);
        }
        Ok(Some(mb))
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
            .with_module_login(module_login_from_env()))
    }

    /// The session each module declares for its SQL is one that can be written into a statement,
    /// and only a module that owns SQL declares one. Needs no database. `obop modules sql
    /// provision --dry-run` asks only this before it prints the declarations, so that a defect of
    /// something else in the build (a step the lint refuses) does not hide the script.
    pub(crate) fn check_sessions(&self) -> Result<(), BuildError> {
        for m in &self.modules {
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
        self.module_steps()?;
        self.check_sessions()?;
        for m in &self.modules {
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
        for m in &self.modules {
            let module = m.module();
            let wrote = m.native_api();
            lines.push(format!(
                "module: {} {} (customer; author {}; licence {}{})",
                clean(&module.id),
                clean(&module.meta.version),
                clean(&module.meta.author),
                clean(&module.meta.license),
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
    pub(crate) fn register_native(
        &self,
        ctx: &Ctx,
        modules: &mut Vec<Module>,
        sql: &BTreeMap<String, ModuleSql>,
    ) -> Result<(), BuildError> {
        self.check()?;
        let d: &Arc<Dispatcher> = &ctx.dispatcher;
        for native in &self.modules {
            let mut m = native.module();
            let id = m.id.clone();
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
            if modules.iter().any(|x| x.id == id) || d.module_ids().contains(&id) {
                return refuse("another module already has this id".into());
            }
            let taken: BTreeSet<String> = modules
                .iter()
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
            for (dep, req) in &m.meta.dependencies {
                let have = modules.iter().find(|x| &x.id == dep);
                let Some(have) = have else {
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
                .map(|x| x.id.clone())
                .chain(d.module_ids())
                .collect();
            for g in m.permission_groups() {
                if let Some((ns, _)) = g.split_once('.')
                    && ns != id
                    && namespaces.contains(ns)
                    && !known.contains(g)
                {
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
            // and the handle of its own SQL, which no other module is given.
            let own = Ctx::new(
                ctx.dispatcher.clone(),
                ctx.store.clone(),
                ctx.connectors.clone(),
            )
            .with_sql(sql.get(&id).cloned());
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
            modules.push(m);
        }
        Ok(())
    }
}
