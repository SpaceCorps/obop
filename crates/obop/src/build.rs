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

use obop_commands::Dispatcher;
use obop_native::{Ctx, NATIVE_API_VERSION, NativeModule};
use obop_pkg::semver::{Req, Version};
use obop_registry::{Module, Origin};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The environment variable that names the optional modules an instance switches on (D98 C3):
/// ids separated by commas. It is read when an app is made (so a change needs a restart) and
/// nowhere else.
const OPTIONAL_MODULES_ENV: &str = "OBOP_OPTIONAL_MODULES";

/// A compiled-in module and whether it is switched on only by name.
#[derive(Clone)]
struct Entry {
    module: Arc<dyn NativeModule>,
    optional: bool,
}

/// The modules a binary is built with and the name it gives itself.
#[derive(Clone, Default)]
pub struct Build {
    modules: Vec<Entry>,
    identity: Option<(String, String)>,
    /// A list of optional modules that replaces the environment (a test, a test kit).
    switched_on: Option<String>,
}

/// What registering the native modules of a build left: the ones that are on, which the app keeps
/// for their demo data, and the metadata of the optional ones that are off, which the app keeps
/// out of the surfaces and reserves against the package installer.
pub(crate) struct Registered {
    pub(crate) on: Vec<Arc<dyn NativeModule>>,
    pub(crate) off: Vec<Module>,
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

    /// The build that lists no module and gives no identity.
    pub fn is_stock(&self) -> bool {
        self.modules.is_empty() && self.identity.is_none()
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

    /// The checks that need no app: the identity, and the native API each module states.
    fn check(&self) -> Result<(), BuildError> {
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
    ) -> Result<Registered, BuildError> {
        self.check()?;
        let built_in: Vec<String> = modules.iter().map(|m| m.id.clone()).collect();
        let on_ids = self.switched_on(&built_in)?;
        let d: &Arc<Dispatcher> = &ctx.dispatcher;
        let mut on: Vec<Arc<dyn NativeModule>> = Vec::new();
        let mut off: Vec<Module> = Vec::new();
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
            native.register(ctx);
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
            on.push(native.clone());
        }
        Ok(Registered { on, off })
    }
}
